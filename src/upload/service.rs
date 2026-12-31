use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use chrono::{TimeZone, Utc};
use nuono_plugin::{Bot, Event, PluginConfigHandle, PluginHttpClient, PluginTaskScope};
use sha2::{Digest, Sha256};
use tokio::sync::{Semaphore, oneshot};

use super::{UploadKind, UploadRequest, UploadUserError, projection};
use crate::{
    character_aliases::CharacterNameResolver,
    charinfo::model::{NORMALIZATION_RULE_VERSION, SNAPSHOT_SCHEMA_VERSION},
    database::{
        Binding, BoundAccount, GachaOwner, WwRepository,
        echoes::{EchoRoleProof, EchoRosterProof},
    },
    gachalog::analysis::analyze_pulls,
    graphics::CardRenderer,
    identity::{NativeOwner, ResolvedOwner},
    integrations::public_content::{
        character_rank::validate_source,
        private_upload::{
            CharacterUploadRequest, GachaUploadRequest, PersonalUploadClient,
            PersonalUploadPayload, UploadReceipt,
        },
    },
    native_delivery::{NativeNotificationTarget, managed_delivery},
    rank::SOURCE_RANK_VERSION,
    scoring_config::{ScoringConfigService, ScoringConfigSnapshot},
};

pub type PersonalUploadServiceHandle = Arc<Mutex<Option<Arc<PersonalUploadService>>>>;

struct SourceProof {
    base: String,
    token_digest: String,
}
enum DataProof {
    Characters {
        roster: Box<EchoRosterProof>,
        roles: Vec<EchoRoleProof>,
        account: BoundAccount,
        scoring: Arc<ScoringConfigSnapshot>,
    },
    Gacha {
        owner: GachaOwner,
        revision: i64,
    },
}
struct Proof {
    owner: ResolvedOwner,
    binding: Binding,
    default_selected: bool,
    target: NativeNotificationTarget,
    source: SourceProof,
    data: DataProof,
    payload_digest: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UploadStep {
    Character,
    GachaStatistics,
    GachaRegistration,
}
impl UploadStep {
    fn for_payload(payload: &PersonalUploadPayload) -> Self {
        match payload {
            PersonalUploadPayload::Character(_) => Self::Character,
            PersonalUploadPayload::Gacha(_) => Self::GachaStatistics,
            PersonalUploadPayload::GachaRegistration(_) => Self::GachaRegistration,
        }
    }
}
#[derive(Default)]
struct UploadProgressState {
    uid: Option<String>,
    started: bool,
    in_flight: Option<UploadStep>,
    receipts: Vec<(UploadStep, UploadReceipt)>,
}
#[derive(Default)]
struct UploadProgress {
    state: Mutex<UploadProgressState>,
}
impl UploadProgress {
    fn set_uid(&self, uid: &str) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).uid = Some(uid.into());
    }
    fn begin(&self, step: UploadStep) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.started = true;
        state.in_flight = Some(step);
    }
    fn acknowledge(&self, step: UploadStep, receipt: UploadReceipt) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.receipts.push((step, receipt));
        state.in_flight = None;
    }
    /// Keep acknowledged first-step facts outside the cancellable future.
    fn interrupted_message(&self, reason: &str) -> String {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let statistics = state
            .receipts
            .iter()
            .find_map(|(step, receipt)| (*step == UploadStep::GachaStatistics).then_some(receipt));
        if let Some(statistics) = statistics {
            let uid = state.uid.as_deref().unwrap_or("未知");
            let registration = state.receipts.iter().find_map(|(step, receipt)| {
                (*step == UploadStep::GachaRegistration).then_some(receipt)
            });
            if let Some(registration) = registration {
                return format!(
                    "{}结果返回{reason}；两步请求没有自动重试。",
                    gacha_receipt_message(uid, statistics, registration)
                );
            }
            let pending = if state.in_flight == Some(UploadStep::GachaRegistration) {
                format!("用户登记接收情况未知：{reason}，请勿直接重复提交")
            } else {
                format!("用户登记未发送：{reason}")
            };
            return gacha_partial_message(uid, statistics, &pending);
        }
        if state.started {
            format!("上传{reason}；服务接收情况未知，请勿直接重复提交。没有自动重试。")
        } else {
            format!("上传准备{reason}，本次未开始上传。")
        }
    }
}
pub struct PersonalUploadService {
    repository: WwRepository,
    client: PersonalUploadClient,
    config: PluginConfigHandle,
    names: Arc<CharacterNameResolver>,
    renderer: Arc<CardRenderer>,
    scoring: Arc<ScoringConfigService>,
    tasks: Arc<PluginTaskScope>,
    admission: Arc<Semaphore>,
}
impl PersonalUploadService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        repository: WwRepository,
        http: PluginHttpClient,
        config: PluginConfigHandle,
        names: Arc<CharacterNameResolver>,
        renderer: Arc<CardRenderer>,
        scoring: Arc<ScoringConfigService>,
        tasks: Arc<PluginTaskScope>,
    ) -> Arc<Self> {
        Arc::new(Self {
            repository,
            client: PersonalUploadClient::new(http),
            config,
            names,
            renderer,
            scoring,
            tasks,
            admission: Arc::new(Semaphore::new(8)),
        })
    }
    fn base(&self) -> Result<String> {
        ensure!(
            !self.tasks.is_closed(),
            UploadUserError("鸣潮插件已停用，本次未开始上传。".into())
        );
        let config = self.config.snapshot();
        ensure!(
            config
                .get("rank_upload_enabled")
                .and_then(serde_json::Value::as_bool)
                == Some(true),
            UploadUserError(
                "管理员尚未允许主动排行上传；需开启 rank_upload_enabled，普通查询仍可使用。".into()
            )
        );
        let base = config
            .get("rank_base_url")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| UploadUserError("暂未开启排行上传服务，请联系管理员开启。".into()))?;
        validate_source(base)
    }
    async fn token(&self) -> Result<String> {
        self.config
            .snapshot()
            .get("rank_service_token")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .ok_or_else(|| {
                UploadUserError("暂未开启排行上传服务，请联系管理员开启。".into()).into()
            })
    }
    pub async fn submit(
        self: &Arc<Self>,
        event: &Event<'_>,
        request: UploadRequest,
    ) -> Result<String> {
        let native = NativeOwner::from_event(event)?;
        let target = NativeNotificationTarget::from_event(event)?;
        validate_request(&request)?;
        // Admission is bounded before creating any background job.
        let admitted = self
            .admission
            .clone()
            .try_acquire_owned()
            .map_err(|_| UploadUserError("上传任务已满，本次未开始上传。".into()))?;
        let service = self.clone();
        let progress = Arc::new(UploadProgress::default());
        let observer = progress.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(
            self.tasks.try_spawn("personal-ranking-upload", async move {
                let _admitted = admitted;
                let result = tokio::select! {
                    biased;
                    _ = send.closed() => return,
                    result = tokio::time::timeout(Duration::from_secs(120),
                        service.run(native, target, request, progress.clone())) => {
                        result.unwrap_or_else(|_| Err(UploadUserError(
                            progress.interrupted_message("等待超时")
                        ).into()))
                    }
                };
                let _ = send.send(result);
            }),
            "鸣潮插件已停用"
        );
        receive.await.map_err(|_| {
            anyhow::Error::from(UploadUserError(observer.interrupted_message("任务已取消")))
        })?
    }
    async fn run(
        &self,
        native: NativeOwner,
        target: NativeNotificationTarget,
        request: UploadRequest,
        progress: Arc<UploadProgress>,
    ) -> Result<String> {
        let source = SourceProof {
            base: self.base()?,
            token_digest: digest(self.token().await?.as_bytes()),
        };
        let owner = self.repository.resolve_owner(&native).await?;
        target.validate_for_owner(&owner)?;
        let default_selected = request.uid.is_none();
        let binding = match request.uid.as_deref() {
            Some(uid) => self.repository.binding_for_owner(&owner, uid).await?,
            None => self.repository.default_binding_for_owner(&owner).await?,
        }
        .ok_or_else(|| UploadUserError("请先绑定本人 UID，指定 UID 也须属于本人绑定。".into()))?;
        crate::charinfo::simulation::validate_uid(&binding.game_uid)?;
        progress.set_uid(&binding.game_uid);
        let (payloads, data, description) = match request.kind {
            UploadKind::Characters { character } => {
                let account = self
                    .repository
                    .bound_account(&owner, &binding.game_uid)
                    .await?
                    .filter(|account| account.verified)
                    .ok_or_else(|| {
                        UploadUserError(
                            "面板排行上传需要此 UID 已核实的本人账号关联，请先登录并刷新面板。"
                                .into(),
                        )
                    })?;
                let roster = self.repository.echo_roster_proof(&owner, &binding).await?;
                ensure!(
                    !roster.role_ids.is_empty(),
                    UploadUserError("没有本人已存面板，本次未上传。".into())
                );
                let ids = match character.as_deref() {
                    Some(character) => Some(self.names.resolve(character).await.map_err(|_| {
                        UploadUserError("未能识别该角色名或别名，请核对后重试。".into())
                    })?),
                    None => None,
                };
                let mut roles = Vec::new();
                let mut details = Vec::new();
                let mut current_count = 0usize;
                let mut bytes = 0usize;
                for block in roster.role_ids.chunks(64) {
                    let batch = self
                        .repository
                        .echo_snapshot_batch(&owner, &binding, block)
                        .await?;
                    roles.extend(batch.proofs);
                    for cached in batch.roles {
                        if !cached.current_roster {
                            continue;
                        }
                        current_count += 1;
                        if ids
                            .as_ref()
                            .is_some_and(|ids| !ids.contains(&cached.role_id))
                        {
                            continue;
                        }
                        let role_name = self
                            .renderer
                            .catalog()
                            .entry_for(crate::catalog::CatalogKind::Character, cached.role_id)
                            .map(|entry| entry.name.clone())
                            .unwrap_or_else(|| "该角色".into());
                        let row = cached.snapshot.ok_or_else(|| UploadUserError(format!(
                            "{role_name}没有当前区服的完整缓存，本次未上传；请刷新面板或明确选择单角色。")))?;
                        ensure!(
                            row.panel_source == crate::database::PanelDataSource::KuroApi.as_str(),
                            UploadUserError(format!(
                                "{role_name}为外部导入面板，不可上传至全服排行。"
                            ))
                        );
                        let catalog_version = self.renderer.catalog().version().to_owned();
                        ensure!(
                            row.schema_version == SNAPSHOT_SCHEMA_VERSION
                                && row.rules_version == NORMALIZATION_RULE_VERSION
                                && (row.resource_version == catalog_version
                                    || row.resource_version.starts_with("legacy:")),
                            UploadUserError(format!(
                                "{role_name}缓存来源版本不兼容，本次未上传。"
                            ))
                        );
                        let (_, byte_len) =
                            crate::database::panels::canonical_panel_hash(&row.detail)?;
                        bytes = bytes
                            .checked_add(byte_len)
                            .context("面板上传来源预算溢出")?;
                        ensure!(bytes <= 32 * 1024 * 1024, "面板上传来源超过完整预算");
                        let detail = row.detail;
                        ensure!(
                            detail.role.role_id == cached.role_id,
                            "上传角色与原始缓存不一致"
                        );
                        details.push(detail);
                    }
                }
                ensure!(
                    !details.is_empty(),
                    UploadUserError("没有匹配的本人当前角色缓存，本次未上传。".into())
                );
                if ids.is_some() {
                    ensure!(
                        details.len() == 1,
                        UploadUserError("角色名对应多个当前面板，请使用更明确的角色名称。".into())
                    );
                } else {
                    ensure!(details.len() == current_count, "全量上传缓存证明不完整");
                }
                let scoring = self.scoring.snapshot().await?;
                let snap = self.renderer.runtime_data().snapshot();
                let score_archive = snap.scoring.clone();
                let damage_archive = snap.damage.clone();
                let catalog = snap.catalog.clone();
                let configuration = scoring.clone();
                let rows = self
                    .tasks
                    .render("personal-upload-panel-projection", move || {
                        projection::characters(
                            details,
                            &score_archive,
                            &damage_archive,
                            &catalog,
                            &configuration,
                        )
                    })
                    .await?;
                let description = format!("{}个本人角色排行摘要", rows.len());
                let payload = PersonalUploadPayload::Character(CharacterUploadRequest {
                    user_id: format!("nuono/{}", digest(&owner.key()?.to_be_bytes())),
                    waves_id: binding.game_uid.clone(),
                    kuro_name: request.nickname,
                    version: SOURCE_RANK_VERSION.into(),
                    char_info: rows,
                    role_num: current_count,
                    single_refresh: u8::from(ids.is_some()),
                });
                (
                    vec![payload],
                    DataProof::Characters {
                        roster: Box::new(roster),
                        roles,
                        account,
                        scoring,
                    },
                    description,
                )
            }
            UploadKind::Gacha => {
                let gacha_owner = GachaOwner {
                    route: native.route().clone(),
                    identity: native.identity().clone(),
                };
                let snapshot = self
                    .repository
                    .gacha_snapshot(&gacha_owner, &binding.game_uid, false)
                    .await?;
                ensure!(
                    !snapshot.records.is_empty(),
                    UploadUserError("本人已存抽卡记录为空，本次未上传。".into())
                );
                let revision = snapshot.revision;
                let pulls = snapshot
                    .records
                    .iter()
                    .map(|record| record.export_pull())
                    .collect::<Vec<_>>();
                let details = self
                    .tasks
                    .render("personal-upload-gacha-projection", move || {
                        projection::gacha(&analyze_pulls(&pulls)?)
                    })
                    .await?;
                let now = chrono_tz::Asia::Shanghai.from_utc_datetime(&Utc::now().naive_utc());
                (
                    vec![
                        PersonalUploadPayload::Gacha(GachaUploadRequest {
                            waves_id: binding.game_uid.clone(),
                            gacha_details: details,
                            datetime: now.format("%Y-%m-%dT%H:%M:%S").to_string(),
                        }),
                        PersonalUploadPayload::GachaRegistration(projection::gacha_registration(
                            format!("nuono/{}", digest(&owner.key()?.to_be_bytes())),
                            binding.game_uid.clone(),
                            request.nickname,
                        )),
                    ],
                    DataProof::Gacha {
                        owner: gacha_owner,
                        revision,
                    },
                    "本人四类抽卡统计".into(),
                )
            }
        };
        let proof = Proof {
            owner,
            binding,
            default_selected,
            target,
            source,
            data,
            payload_digest: payloads_digest(&payloads)?,
        };
        let permit = self
            .client
            .acquire()
            .await
            .map_err(|error| UploadUserError(error.to_string()))?;
        let mut receipts = Vec::with_capacity(payloads.len());
        for payload in &payloads {
            // Both payloads are sealed together. Revalidate every POST after
            // the previous response; changing context never replays step one.
            let token = match self.prepare_send(&proof, &payloads).await {
                Ok(token) => token,
                Err(error) if receipts.is_empty() => return Err(error),
                Err(_) => {
                    tracing::warn!("抽卡统计已响应，登记前上下文复核未完成，未自动重试");
                    return Ok(gacha_partial_message(
                        &proof.binding.game_uid,
                        &receipts[0],
                        "用户登记未发送：本人归属、UID、上传配置/授权或抽卡记录的上下文复核未完成",
                    ));
                }
            };
            let step = UploadStep::for_payload(payload);
            progress.begin(step);
            match self
                .client
                .send(&proof.source.base, &token, payload, &permit)
                .await
            {
                Ok(receipt) => {
                    // Persist acknowledgement synchronously before any next
                    // await so timeout/disable/cancellation retains this fact.
                    progress.acknowledge(step, receipt.clone());
                    if step == UploadStep::GachaStatistics
                        && receipt.response_code.is_some_and(|code| code != 0)
                    {
                        return Ok(gacha_partial_message(
                            &proof.binding.game_uid,
                            &receipt,
                            "排行服务返回异常，已跳过后续账号登记",
                        ));
                    }
                    receipts.push(receipt);
                }
                Err(error) => {
                    tracing::warn!("主动排行上传未确认完成，未自动重试");
                    let message = crate::utils::error_reply::reply_text(
                        &error,
                        "排行服务暂时无响应，请稍后重试",
                    );
                    if let Some(statistics) = receipts.first() {
                        return Ok(gacha_partial_message(
                            &proof.binding.game_uid,
                            statistics,
                            &format!("账号信息登记未完成：{message}"),
                        ));
                    }
                    return Ok(format!(
                        "UID {} 的{}上传未完成（{}），请稍后查看榜单后再决定是否重试。",
                        proof.binding.game_uid,
                        description,
                        message,
                    ));
                }
            }
        }
        if matches!(&proof.data, DataProof::Gacha { .. }) {
            ensure!(receipts.len() == 2, "抽卡上传两步回执不完整");
            Ok(gacha_receipt_message(
                &proof.binding.game_uid,
                &receipts[0],
                &receipts[1],
            ))
        } else {
            let receipt = receipts.into_iter().next().context("角色上传回执缺失")?;
            Ok(receipt_message(
                &description,
                &proof.binding.game_uid,
                receipt,
            ))
        }
    }
    async fn prepare_send(
        &self,
        proof: &Proof,
        payloads: &[PersonalUploadPayload],
    ) -> Result<String> {
        let token = self.token().await?;
        // No stale owner, UID, source, token, scoring or original cache version
        // is allowed across either POST boundary after concurrency/network waits.
        self.ensure_current(proof).await?;
        ensure!(
            payloads_digest(payloads)? == proof.payload_digest,
            "上传内容发生变化"
        );
        ensure!(
            digest(token.as_bytes()) == proof.source.token_digest,
            "上传授权已变化"
        );
        ensure!(self.base()? == proof.source.base, "上传来源或开关已变化");
        Ok(token)
    }
    async fn ensure_current(&self, proof: &Proof) -> Result<()> {
        proof.target.validate_for_owner(&proof.owner)?;
        self.repository.ensure_owner_current(&proof.owner).await?;
        self.ensure_binding_current(proof).await?;
        match &proof.data {
            DataProof::Characters {
                roster,
                roles,
                account,
                scoring,
            } => {
                ensure!(
                    self.repository
                        .bound_account(&proof.owner, &proof.binding.game_uid)
                        .await?
                        .as_ref()
                        .is_some_and(|current| {
                            current.verified == account.verified
                                && current.account == account.account
                                && current.binding.owner_user_id == account.binding.owner_user_id
                                && current.binding.game_uid == account.binding.game_uid
                                && current.binding.server_id == account.binding.server_id
                        }),
                    UploadUserError("本人账号关联已变化，本次未开始上传。".into())
                );
                self.repository
                    .ensure_echo_read_current(
                        &proof.owner,
                        &proof.binding,
                        roster,
                        roles,
                        proof.default_selected,
                    )
                    .await?;
                self.scoring.ensure_current(scoring).await?;
            }
            DataProof::Gacha { owner, revision } => {
                ensure!(
                    self.repository
                        .gacha_page(owner, &proof.binding.game_uid, 0, 1, false)
                        .await?
                        .revision
                        == *revision,
                    UploadUserError("本人抽卡记录已修改或导入，本次未开始上传。".into())
                );
            }
        }
        ensure!(
            self.base()? == proof.source.base
                && digest(self.token().await?.as_bytes()) == proof.source.token_digest,
            UploadUserError("上传来源、开关或授权已变化，本次未开始上传。".into())
        );
        self.repository.ensure_owner_current(&proof.owner).await?;
        self.ensure_binding_current(proof).await
    }
    async fn ensure_binding_current(&self, proof: &Proof) -> Result<()> {
        let current = if proof.default_selected {
            self.repository
                .default_binding_for_owner(&proof.owner)
                .await?
        } else {
            self.repository
                .binding_for_owner(&proof.owner, &proof.binding.game_uid)
                .await?
        };
        ensure!(
            current.as_ref().is_some_and(|binding| binding.owner_user_id
                == proof.binding.owner_user_id
                && binding.game_uid == proof.binding.game_uid
                && binding.server_id == proof.binding.server_id),
            UploadUserError("本人 UID 或区服已变化，本次未开始上传。".into())
        );
        Ok(())
    }
    pub async fn notify(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        message: String,
    ) -> Result<()> {
        managed_delivery(
            &self.tasks,
            "personal-upload-result",
            async move {
                bot.send_native_routed_notify(&target.route, &target.target, message)
                    .await?;
                Ok(())
            },
            None,
        )
        .await
    }
}

fn validate_request(request: &UploadRequest) -> Result<()> {
    if let Some(uid) = &request.uid {
        crate::charinfo::simulation::validate_uid(uid)?;
    }
    ensure!(
        request.nickname.len() <= 256 && !request.nickname.chars().any(char::is_control),
        UploadUserError("上传昵称最长256字节且不能包含控制字符。".into())
    );
    if let UploadKind::Characters {
        character: Some(character),
    } = &request.kind
    {
        ensure!(
            !character.trim().is_empty()
                && character.len() <= 256
                && !character.chars().any(char::is_control),
            UploadUserError("请提供明确角色名或 ID。".into())
        );
    }
    Ok(())
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn payloads_digest(payloads: &[PersonalUploadPayload]) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(b"ww-personal-upload-plan-v2\0");
    hash.update((payloads.len() as u64).to_be_bytes());
    for payload in payloads {
        let kind: &[u8] = match payload {
            PersonalUploadPayload::Character(_) => b"character\0",
            PersonalUploadPayload::Gacha(_) => b"gacha-statistics\0",
            PersonalUploadPayload::GachaRegistration(_) => b"gacha-registration\0",
        };
        let bytes = payload.bytes()?;
        hash.update(kind);
        hash.update((bytes.len() as u64).to_be_bytes());
        hash.update(bytes);
    }
    Ok(format!("{:x}", hash.finalize()))
}
fn receipt_detail(receipt: &UploadReceipt) -> String {
    let code = receipt
        .response_code
        .map_or("响应未声明结果码".into(), |code| {
            format!("结果码{code}")
        });
    let outcome = if receipt.response_code.is_some_and(|code| code != 0) {
        "服务返回拒绝或失败结果"
    } else {
        "服务已返回响应"
    };
    format!("{outcome}（HTTP {}，{code}）", receipt.http_status)
}
fn receipt_message(description: &str, uid: &str, receipt: UploadReceipt) -> String {
    format!(
        "UID {uid} 的{description}已提交（{}），请稍后查看榜单确认。",
        receipt_detail(&receipt)
    )
}
fn gacha_partial_message(uid: &str, statistics: &UploadReceipt, registration: &str) -> String {
    format!(
        "UID {uid} 的抽卡统计已提交（{}），但{registration}；请稍后查看榜单确认。",
        receipt_detail(statistics)
    )
}
fn gacha_receipt_message(
    uid: &str,
    statistics: &UploadReceipt,
    registration: &UploadReceipt,
) -> String {
    format!(
        "UID {uid} 的抽卡统计（{}）与账号登记（{}）均已提交，请稍后查看榜单确认。",
        receipt_detail(statistics),
        receipt_detail(registration)
    )
}
