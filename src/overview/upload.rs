//! Explicit personal uploads, owned by the caller's managed overview task.
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use anyhow::{Result, anyhow, ensure};
use nuono_plugin::{PluginConfigHandle, PluginHttpClient, PluginTaskScope};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use super::{
    OverviewProof,
    service::OverviewUserError,
    upload_projection::{self, ChallengeUploadPayload},
};
use crate::{
    abyss::model::ChallengeSnapshot,
    bind::LoginService,
    charinfo::CharacterSummary,
    identity::ResolvedOwner,
    integrations::public_content::{
        challenge_rank::ChallengeRankClient,
        character_rank::validate_source,
    },
};

pub(crate) struct UploadSourceProof {
    base: String,
    token_digest: String,
}

pub(crate) struct ChallengeUploadService {
    login: Arc<LoginService>,
    http: PluginHttpClient,
    config: PluginConfigHandle,
    tasks: Arc<PluginTaskScope>,
    permits: Arc<Semaphore>,
    queued: Arc<AtomicUsize>,
}

struct UploadSlot(Arc<AtomicUsize>);
impl Drop for UploadSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl ChallengeUploadService {
    pub(crate) fn new(
        login: Arc<LoginService>,
        http: PluginHttpClient,
        config: PluginConfigHandle,
        tasks: Arc<PluginTaskScope>,
    ) -> Arc<Self> {
        Arc::new(Self {
            login,
            http,
            config,
            tasks,
            permits: Arc::new(Semaphore::new(2)),
            queued: Arc::new(AtomicUsize::new(0)),
        })
    }

    fn base(&self) -> Result<String> {
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        let config = self.config.snapshot();
        ensure!(
            config
                .get("rank_upload_enabled")
                .and_then(serde_json::Value::as_bool)
                == Some(true),
            OverviewUserError(
                "管理员尚未允许成绩上传；需开启 rank_upload_enabled，普通战绩查询仍可使用。".into()
            )
        );
        let base = config
            .get("rank_base_url")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| OverviewUserError("暂未开启成绩上传服务，请联系管理员开启。".into()))?;
        validate_source(base)
    }

    async fn token(&self) -> Result<String> {
        self.config
            .snapshot()
            .get("rank_service_token")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .map(ToOwned::to_owned)
            .ok_or_else(|| {
                OverviewUserError("暂未开启成绩上传服务，请联系管理员开启。".into()).into()
            })
    }

    pub(crate) async fn capture_source(&self) -> Result<UploadSourceProof> {
        let base = self.base()?;
        let token_digest = digest(self.token().await?.as_bytes());
        Ok(UploadSourceProof { base, token_digest })
    }

    async fn source_current(&self, source: &UploadSourceProof) -> Result<()> {
        ensure!(
            self.base()? == source.base
                && digest(self.token().await?.as_bytes()) == source.token_digest,
            "成绩上传来源或授权已变化"
        );
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn upload(
        &self,
        owner: &ResolvedOwner,
        requested_uid: Option<&str>,
        proof: &OverviewProof,
        source: &UploadSourceProof,
        snapshot: &ChallengeSnapshot,
        roster: &[CharacterSummary],
        chains: &BTreeMap<u32, u8>,
    ) -> Result<String> {
        self.login
            .ensure_overview_current(owner, requested_uid, proof)
            .await?;
        self.source_current(source).await?;
        let payload = match upload_projection::project(&proof.uid, snapshot, roster, chains) {
            Ok(payload) => payload,
            Err(error) => return Ok(error.to_string()), // Only local static projection diagnostics.
        };
        let payload_digest = digest(&payload.bytes()?);
        let description = payload.description();
        self.queued
            .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < 8).then_some(count + 1)
            })
            .map_err(|_| OverviewUserError("成绩上传队列已满，本次未进入上传队列。".into()))?;
        let _slot = UploadSlot(self.queued.clone());
        let _permit =
            tokio::time::timeout(Duration::from_secs(5), self.permits.clone().acquire_owned())
                .await
                .map_err(|_| OverviewUserError("成绩上传繁忙，本次未开始上传。".into()))?
                .map_err(|_| anyhow!("成绩上传已关闭"))?;
        // Queue entries carry only owner/account references and typed score
        // data. Read the third-party secret after waiting, never player tokens.
        self.login
            .ensure_overview_current(owner, requested_uid, proof)
            .await?;
        ensure!(self.base()? == source.base, "成绩上传来源已变化");
        let token = self.token().await?;
        ensure!(
            digest(token.as_bytes()) == source.token_digest,
            "成绩上传授权已变化"
        );
        ensure!(
            digest(&payload.bytes()?) == payload_digest,
            "成绩上传内容已变化"
        );
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        let client = ChallengeRankClient::new(self.http.clone(), source.base.clone())?;
        client.ensure_upload_ready()?;
        // No automatic retry: a cancelled/failed POST may have been received.
        let response = match &payload {
            ChallengeUploadPayload::Slash(request) => client.upload_slash(request, &token).await,
            ChallengeUploadPayload::Matrix(request) => client.upload_matrix(request, &token).await,
            ChallengeUploadPayload::Abyss(request) => client.upload_abyss(request, &token).await,
        };
        let outcome = match response {
            Ok(outcome) => outcome,
            Err(_) => {
                return Ok(format!(
                    "{description}上传失败，请稍后在榜单确认是否已更新后再决定是否重试。"
                ));
            }
        };
        self.login
            .ensure_overview_current(owner, requested_uid, proof)
            .await?;
        if self.source_current(source).await.is_err() {
            return Ok("上传期间排行服务配置已更新，请稍后在榜单确认结果。".into());
        }
        if (200..300).contains(&outcome.http_status) {
            Ok(format!("{description}已提交，请稍后查看榜单确认。"))
        } else {
            Ok(format!(
                "{description}上传失败（服务返回 {}），请稍后再试。",
                outcome.http_status
            ))
        }
    }
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
