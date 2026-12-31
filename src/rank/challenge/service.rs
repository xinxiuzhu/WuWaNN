use anyhow::{Result, anyhow, ensure};
use chrono::{DateTime, Utc};
use nuono_plugin::{
    Bot, Event, ImageSource, PluginConfigHandle, PluginHttpClient, PluginTaskScope,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Semaphore, oneshot};

use super::{
    model::{
        ChallengeRankQuery, ChallengeRankUserError, ChallengeScope, PersonalProjection,
        save_projection,
    },
    rank_card::{self, ChallengeRankCardData},
    remote::{RemoteChallengeData, RemoteChallengeReport, merge_matrix},
};
use crate::{
    abyss::model::ChallengeSnapshot,
    bind::LoginService,
    charinfo::model::CharacterSummary,
    database::{
        AvatarIdentity, Binding, WwRepository,
        challenge_rank::{
            ChallengeAuthorizedCandidateProof, ChallengeRankKind, ChallengeRankPeriod,
            ChallengeRankProof, ChallengeRankSaveOutcome, ChallengeRankScope,
        },
    },
    graphics::CardRenderer,
    identity::{NativeOwner, ResolvedOwner},
    integrations::public_content::challenge_rank::{
        ChallengeRankClient, MatrixRankRequest, SlashRankRequest, validate_source,
    },
    native_delivery::{NativeNotificationTarget, managed_delivery},
    overview::OverviewProof,
    rank::SOURCE_RANK_VERSION,
    render::document::RenderedPage,
    user_avatar::AvatarStoreHandle,
};

pub type ChallengeRankServiceHandle = Arc<Mutex<Option<Arc<ChallengeRankService>>>>;

pub(crate) struct ChallengeSubmissionProof {
    binding: Binding,
    default_selected: bool,
    kind: ChallengeRankKind,
    period: String,
    region: u32,
    revision: i64,
}
pub(crate) struct PersonalChallengeSubmission {
    pub proof: Option<ChallengeSubmissionProof>,
}
pub struct ChallengeRankPages {
    pub pages: Vec<RenderedPage>,
    owner: ResolvedOwner,
    target: NativeNotificationTarget,
    requires_login: bool,
    binding: Option<Binding>,
    proof: Option<ChallengeRankProof>,
    candidates: Option<ChallengeAuthorizedCandidateProof>,
    remote: Option<RemoteQueryProof>,
}
struct RemoteAccess {
    http: PluginHttpClient,
}
struct RemoteQueryProof {
    source: String,
    token_digest: Option<String>,
}
pub struct ChallengeRankService {
    repository: WwRepository,
    login: Arc<LoginService>,
    renderer: Arc<CardRenderer>,
    tasks: Arc<PluginTaskScope>,
    config: Option<PluginConfigHandle>,
    avatars: Mutex<Option<AvatarStoreHandle>>,
    permits: Semaphore,
    remote: Option<RemoteAccess>,
}
impl ChallengeRankService {
    pub fn new(
        repository: WwRepository,
        login: Arc<LoginService>,
        renderer: Arc<CardRenderer>,
        tasks: Arc<PluginTaskScope>,
        config: Option<PluginConfigHandle>,
    ) -> Arc<Self> {
        Arc::new(Self {
            repository,
            login,
            renderer,
            tasks,
            config,
            avatars: Mutex::new(None),
            permits: Semaphore::new(4),
            remote: None,
        })
    }
    /// Optional builder preserves the local/personal constructor and save API.
    pub fn with_remote(self: Arc<Self>, http: PluginHttpClient) -> Arc<Self> {
        let avatars = self
            .avatars
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        Arc::new(Self {
            repository: self.repository.clone(),
            login: self.login.clone(),
            renderer: self.renderer.clone(),
            tasks: self.tasks.clone(),
            config: self.config.clone(),
            avatars: Mutex::new(avatars),
            permits: Semaphore::new(4),
            remote: Some(RemoteAccess { http }),
        })
    }
    pub fn with_avatars(self: Arc<Self>, avatars: AvatarStoreHandle) -> Arc<Self> {
        *self.avatars.lock().unwrap_or_else(|p| p.into_inner()) = Some(avatars);
        self
    }
    fn optional_source(&self) -> Result<Option<String>> {
        let config = self.config.as_ref().map(PluginConfigHandle::snapshot);
        let Some(base) = config
            .as_ref()
            .and_then(|c| c.get("rank_base_url"))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(None);
        };
        Ok(Some(validate_source(base)?))
    }
    fn source(&self) -> Result<String> {
        self.optional_source()?.ok_or_else(|| {
            ChallengeRankUserError("暂未开启全服挑战排行，可以先查群榜。".into()).into()
        })
    }
    async fn token(&self) -> Result<Option<String>> {
        if self.remote.is_none() {
            return Ok(None);
        }
        Ok(self
            .config
            .as_ref()
            .map(PluginConfigHandle::snapshot)
            .and_then(|c| {
                c.get("rank_service_token")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(ToOwned::to_owned)
            }))
    }
    async fn remote_identity(&self) -> Result<RemoteQueryProof> {
        Ok(RemoteQueryProof {
            source: self.source()?,
            token_digest: self.token().await?.as_deref().map(token_digest),
        })
    }
    fn requires_login(&self) -> bool {
        self.config
            .as_ref()
            .map(PluginConfigHandle::snapshot)
            .and_then(|c| {
                c.get("rank_requires_login")
                    .and_then(serde_json::Value::as_bool)
            })
            .unwrap_or(false)
    }

    /// Called after a successfully encoded personal challenge page. Source
    /// record data is complete even when the user requests just one PNG page.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn submit_personal(
        &self,
        owner: &ResolvedOwner,
        requested_uid: Option<&str>,
        snapshot: &ChallengeSnapshot,
        overview: &OverviewProof,
        name: Option<String>,
        roster: &[CharacterSummary],
        observed_at: DateTime<Utc>,
        group: Option<NativeNotificationTarget>,
    ) -> Result<PersonalChallengeSubmission> {
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        self.login
            .ensure_overview_current(owner, requested_uid, overview)
            .await?;
        let snapshot = snapshot.clone();
        let roster = roster.to_vec();
        let projection = self
            .tasks
            .render("personal-challenge-submission", move || {
                save_projection(&snapshot, name, &roster, observed_at)
            })
            .await?;
        let mut input = match projection {
            PersonalProjection::Ready(input) => input,
            PersonalProjection::Unchanged => {
                return Ok(PersonalChallengeSubmission { proof: None });
            }
        };
        let binding = self
            .repository
            .binding_for_owner_on_server(owner, &overview.uid, overview.server_id.as_deref())
            .await?
            .ok_or_else(|| ChallengeRankUserError("本人绑定已变化，请重新查询战绩。".into()))?;
        ensure!(
            binding.server_id == overview.server_id,
            "本人挑战区服已变化"
        );
        let current = self
            .repository
            .challenge_rank_submission(owner, &binding, input.kind, &input.period, input.region)
            .await?;
        input.expected_revision = current.as_ref().map(|row| row.revision);
        self.login
            .ensure_overview_current(owner, requested_uid, overview)
            .await?;
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        let outcome = self
            .repository
            .save_challenge_rank_submission(
                owner,
                &binding,
                &overview.account,
                &input,
                requested_uid.is_none(),
                group.as_ref(),
                Utc::now(),
            )
            .await?;
        match outcome {
            ChallengeRankSaveOutcome::Saved(saved) => Ok(PersonalChallengeSubmission {
                proof: Some(ChallengeSubmissionProof {
                    binding,
                    default_selected: requested_uid.is_none(),
                    kind: saved.input.kind,
                    period: saved.input.period,
                    region: saved.input.region,
                    revision: saved.revision,
                }),
            }),
            ChallengeRankSaveOutcome::KeptExisting(_) => {
                Ok(PersonalChallengeSubmission { proof: None })
            }
        }
    }

    pub(crate) async fn ensure_personal_submission_current(
        &self,
        owner: &ResolvedOwner,
        proof: &ChallengeSubmissionProof,
    ) -> Result<()> {
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        self.repository.ensure_owner_current(owner).await?;
        let binding = if proof.default_selected {
            self.repository.default_binding_for_owner(owner).await?
        } else {
            self.repository
                .binding_for_owner_on_server(
                    owner,
                    &proof.binding.game_uid,
                    proof.binding.server_id.as_deref(),
                )
                .await?
        };
        ensure!(
            binding.as_ref() == Some(&proof.binding),
            "本人挑战绑定已变化"
        );
        self.repository
            .ensure_challenge_submission_current(
                owner,
                &proof.binding,
                proof.kind,
                &proof.period,
                proof.region,
                proof.revision,
            )
            .await?;
        self.repository.ensure_owner_current(owner).await
    }

    pub async fn query(
        self: &Arc<Self>,
        bot: &Bot,
        event: &Event<'_>,
        query: ChallengeRankQuery,
    ) -> Result<ChallengeRankPages> {
        query.validate()?;
        let native = NativeOwner::from_event(event)?;
        let target = NativeNotificationTarget::from_event(event)?;
        let group_id = event.group_id();
        let caller_name = event
            .sender()
            .and_then(|s| s.get("card").and_then(serde_json::Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| Some(event.sender_nick().trim()).filter(|s| !s.is_empty()))
            .map(ToOwned::to_owned);
        let scope = match query.scope {
            ChallengeScope::Group => {
                let group = target.clone();
                ensure!(
                    crate::database::group_conversation(&group).is_ok(),
                    ChallengeRankUserError("挑战群排行请在群聊或频道中使用。".into())
                );
                ChallengeRankScope::Group(Box::new(group))
            }
            ChallengeScope::Bot => ChallengeRankScope::Bot(native.route().clone()),
            // Global uses no local group read; this value only carries a route
            // through the managed query to the separate remote-only branch.
            ChallengeScope::Global => ChallengeRankScope::Bot(native.route().clone()),
        };
        let service = self.clone();
        let bot = bot.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("challenge-rank-query", async move {
            let result = tokio::select! { biased; _ = send.closed() => return, result = tokio::time::timeout(Duration::from_secs(60), service.run(bot, native, target, scope, query, group_id, caller_name)) => result.unwrap_or_else(|_| Err(ChallengeRankUserError("挑战排行查询超时，已保存成绩保留，请稍后重试。".into()).into())) };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("挑战排行查询已取消"))?
    }
    #[allow(clippy::too_many_arguments)]
    async fn run(
        &self,
        bot: Bot,
        native: NativeOwner,
        target: NativeNotificationTarget,
        scope: ChallengeRankScope,
        query: ChallengeRankQuery,
        group_id: Option<i64>,
        caller_name: Option<String>,
    ) -> Result<ChallengeRankPages> {
        let _permit = tokio::time::timeout(Duration::from_secs(5), self.permits.acquire())
            .await
            .map_err(|_| ChallengeRankUserError("挑战排行繁忙，请稍后重试。".into()))?
            .map_err(|_| anyhow!("挑战排行已关闭"))?;
        let owner = self.repository.resolve_owner(&native).await?;
        target.validate_for_owner(&owner)?;
        let binding = self.repository.default_binding_for_owner(&owner).await?;
        if query.scope == super::model::ChallengeScope::Global {
            return self.run_global(bot, owner, target, binding, query).await;
        }
        let requires_login = self.requires_login();
        if matches!(&scope, ChallengeRankScope::Group(_)) {
            // 群内查询无尽或矩阵排行时自动将触发者登记到本群成员表，不修改他人成绩。
            self.repository
                .auto_register_actor_challenge_group(&owner, &scope, requires_login)
                .await?;
        }
        let read = self
            .repository
            .challenge_rank_read(&owner, &scope, &query.selection, requires_login)
            .await?;
        let rank_proof = read.proof.clone();
        let current = SOURCE_RANK_VERSION
            .split('.')
            .take(2)
            .collect::<Vec<_>>()
            .join(".");
        let supplement_current = query.selection.kind == ChallengeRankKind::Matrix
            && match &query.selection.period {
                ChallengeRankPeriod::Current => true,
                ChallengeRankPeriod::Explicit(v) => v == &current,
                ChallengeRankPeriod::Previous => false,
            };
        let mut candidate_proof = None;
        let mut remote_proof = None;
        let group_nicknames = if query.scope == ChallengeScope::Group {
            fetch_group_nicknames(&bot, group_id).await
        } else {
            BTreeMap::new()
        };
        let card_data = if supplement_current {
            let candidates = self
                .repository
                .authorized_challenge_candidates(&owner, &scope, &query.selection, requires_login)
                .await?;
            ensure!(
                read.selected_period == candidates.selected_period
                    && binding == candidates.actor_default_binding,
                "挑战授权与本地期次在查询中已变化"
            );
            self.repository
                .ensure_challenge_rank_current(&owner, &rank_proof, requires_login)
                .await?;
            self.repository
                .ensure_authorized_challenge_candidates_current(
                    &owner,
                    &candidates.proof,
                    requires_login,
                )
                .await?;
            candidate_proof = Some(candidates.proof.clone());
            let page = query.legacy_remote_page.unwrap_or(1);
            let mut data = None;
            // 仅在配置了远端排行服务时拉取远端补充数据；未配置时直接按本群/本机本地成绩出图。
            if let (Some(remote), Some(source)) = (&self.remote, self.optional_source()?) {
                let token = self.token().await?;
                let identity = RemoteQueryProof {
                    source,
                    token_digest: token.as_deref().map(token_digest),
                };
                if let Some(token) = token
                    && !candidates.request_uids.is_empty()
                {
                    let request = MatrixRankRequest {
                        page,
                        page_num: 20,
                        version: SOURCE_RANK_VERSION.into(),
                        waves_id: binding
                            .as_ref()
                            .filter(|b| candidates.request_uids.contains(&b.game_uid))
                            .map(|b| b.game_uid.clone())
                            .unwrap_or_default(),
                        waves_id_list: Some(candidates.request_uids.clone()),
                    };
                    let client =
                        ChallengeRankClient::new(remote.http.clone(), identity.source.clone())?;
                    if let Ok(response) = client.matrix_rank(&request, &token).await {
                        data = Some(response);
                    }
                }
                remote_proof = Some(identity);
            }
            let catalog = self.renderer.catalog();
            let actor_key = owner.key()?;
            self.tasks
                .render("challenge-rank-matrix-merge", move || {
                    let supplement = merge_matrix(&read, &candidates, data, actor_key)?;
                    Ok(rank_card::build_matrix_supplement_rank_data(
                        &query,
                        &read,
                        &supplement,
                        &catalog,
                        &group_nicknames,
                        caller_name.as_deref(),
                    ))
                })
                .await?
        } else {
            let catalog = self.renderer.catalog();
            let actor_key = owner.storage_key();
            self.tasks
                .render("challenge-rank-view", move || {
                    Ok(rank_card::build_local_challenge_rank_data(
                        &query,
                        &read,
                        &catalog,
                        actor_key,
                        &group_nicknames,
                        caller_name.as_deref(),
                    ))
                })
                .await?
        };
        let player_avatars = self.load_rank_avatars(&bot, &owner, &card_data).await;
        let page = self
            .renderer
            .challenge_rank_card(card_data, player_avatars)
            .await?;
        let result = ChallengeRankPages {
            pages: vec![page],
            owner,
            target,
            requires_login,
            binding,
            proof: Some(rank_proof),
            candidates: candidate_proof,
            remote: remote_proof,
        };
        self.ensure_current(&result).await?;
        Ok(result)
    }
    async fn run_global(
        &self,
        bot: Bot,
        owner: ResolvedOwner,
        target: NativeNotificationTarget,
        binding: Option<Binding>,
        query: ChallengeRankQuery,
    ) -> Result<ChallengeRankPages> {
        let remote = self.remote.as_ref().ok_or_else(|| {
            ChallengeRankUserError("暂未开启全服挑战排行，可以先查群榜。".into())
        })?;
        let identity = self.remote_identity().await?;
        let token = self.token().await?.ok_or_else(|| {
            ChallengeRankUserError("暂未开启全服挑战排行，可以先查群榜。".into())
        })?;
        ensure!(
            identity.token_digest == Some(token_digest(&token)),
            "挑战排行授权在查询中已变化"
        );
        let client = ChallengeRankClient::new(remote.http.clone(), identity.source.clone())?;
        let page = query.legacy_remote_page.unwrap_or(1);
        let uid = binding
            .as_ref()
            .map(|b| b.game_uid.clone())
            .unwrap_or_default();
        let data = match query.selection.kind {
            ChallengeRankKind::Matrix => RemoteChallengeData::Matrix(
                client
                    .matrix_rank(
                        &MatrixRankRequest {
                            page,
                            page_num: 20,
                            waves_id: uid,
                            version: SOURCE_RANK_VERSION.into(),
                            waves_id_list: None,
                        },
                        &token,
                    )
                    .await
                    .map_err(|_| {
                        ChallengeRankUserError(
                            "矩阵总排行远端查询未完成，请稍后重试；未以本地成绩代替全服。".into(),
                        )
                    })?,
            ),
            ChallengeRankKind::Endless => RemoteChallengeData::Endless(
                client
                    .slash_rank(
                        &SlashRankRequest {
                            page,
                            page_num: 20,
                            waves_id: uid,
                            version: SOURCE_RANK_VERSION.into(),
                        },
                        &token,
                    )
                    .await
                    .map_err(|_| {
                        ChallengeRankUserError(
                            "无尽总排行远端查询未完成，请稍后重试；未以本地成绩代替全服。".into(),
                        )
                    })?,
            ),
        };
        drop(token);
        let mut result = ChallengeRankPages {
            pages: Vec::new(),
            owner,
            target,
            binding,
            requires_login: false,
            proof: None,
            candidates: None,
            remote: Some(identity),
        };
        self.ensure_current(&result).await?;
        let report = RemoteChallengeReport {
            data,
            requested_page: page,
            self_uid: result.binding.as_ref().map(|b| b.game_uid.clone()),
        };
        let catalog = self.renderer.catalog();
        let card_data = self
            .tasks
            .render("challenge-remote-view", move || {
                Ok(rank_card::build_remote_challenge_rank_data(
                    &report, &catalog,
                ))
            })
            .await?;
        let player_avatars = self
            .load_rank_avatars(&bot, &result.owner, &card_data)
            .await;
        let rendered = self
            .renderer
            .challenge_rank_card(card_data, player_avatars)
            .await?;
        result.pages = vec![rendered];
        self.ensure_current(&result).await?;
        Ok(result)
    }
    async fn load_rank_avatars(
        &self,
        bot: &Bot,
        caller: &ResolvedOwner,
        data: &ChallengeRankCardData,
    ) -> BTreeMap<String, nuono_canvas::Image> {
        let Some(store) = self
            .avatars
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .and_then(|h| h.lock().unwrap_or_else(|p| p.into_inner()).clone())
        else {
            return BTreeMap::new();
        };

        let caller_subject = AvatarIdentity {
            route: caller.native().route().clone(),
            identity: caller.native().identity().clone(),
        };
        let mut requests = Vec::new();
        for row in data.rows.iter().chain(data.self_row.iter()) {
            if let Some(subject) = &row.avatar_subject {
                requests.push((row.avatar_key.clone(), subject.clone()));
            } else if row.is_self {
                requests.push((row.avatar_key.clone(), caller_subject.clone()));
            }
        }
        if requests.is_empty() {
            return BTreeMap::new();
        }

        let mut set = tokio::task::JoinSet::new();
        for (avatar_key, subject) in requests {
            let store = store.clone();
            let bot = bot.clone();
            set.spawn(async move {
                let frame = store.read(&bot, subject, None, false).await.ok()?;
                let img = frame.real_image()?;
                let canvas_img = nuono_canvas::Image::from_rgba8(
                    img.width(),
                    img.height(),
                    img.as_raw().to_vec(),
                )
                .ok()?;
                Some((avatar_key, canvas_img))
            });
        }

        let mut avatars = BTreeMap::new();
        let _ = tokio::time::timeout(Duration::from_secs(4), async {
            while let Some(joined) = set.join_next().await {
                if let Ok(Some((key, img))) = joined {
                    avatars.insert(key, img);
                }
            }
        })
        .await;
        avatars
    }
    async fn ensure_current(&self, result: &ChallengeRankPages) -> Result<()> {
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        result.target.validate_for_owner(&result.owner)?;
        self.repository.ensure_owner_current(&result.owner).await?;
        ensure!(
            self.repository
                .default_binding_for_owner(&result.owner)
                .await?
                == result.binding,
            "挑战排行默认绑定已变化"
        );
        if let Some(proof) = &result.proof {
            ensure!(
                self.requires_login() == result.requires_login,
                "挑战排行登录设置已变化"
            );
            self.repository
                .ensure_challenge_rank_current(&result.owner, proof, result.requires_login)
                .await?;
        }
        if let Some(proof) = &result.candidates {
            self.repository
                .ensure_authorized_challenge_candidates_current(
                    &result.owner,
                    proof,
                    result.requires_login,
                )
                .await?;
        }
        if let Some(proof) = &result.remote {
            ensure!(
                self.source()? == proof.source
                    && self.token().await?.as_deref().map(token_digest) == proof.token_digest,
                "挑战远端来源或授权已变化"
            );
        }
        self.repository.ensure_owner_current(&result.owner).await?;
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        Ok(())
    }
    pub async fn deliver(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        mut result: ChallengeRankPages,
    ) -> Result<()> {
        ensure!(target == result.target, "挑战排行通知目标不一致");
        let service = self.clone();
        let required = result.pages.len();
        let count = Arc::new(AtomicUsize::new(0));
        let sent = count.clone();
        let complete = Arc::new(AtomicBool::new(false));
        let confirmed = complete.clone();
        let delivered = managed_delivery(
            &self.tasks,
            "challenge-rank-delivery",
            async move {
                for index in 0..result.pages.len() {
                    let segment =
                        ImageSource::bytes(std::mem::take(&mut result.pages[index].bytes))
                            .into_native_segment()
                            .await?;
                    service.ensure_current(&result).await?;
                    bot.send_native_routed_notify(&target.route, &target.target, vec![segment])
                        .await?;
                    sent.fetch_add(1, Ordering::AcqRel);
                }
                confirmed.store(true, Ordering::Release);
                Ok(())
            },
            Some(complete),
        )
        .await;
        if delivered.is_err() && count.load(Ordering::Acquire) > 0 {
            return Err(ChallengeRankUserError(format!(
                "已发送 {}/{} 张排行图，其余发送失败，请稍后重试。",
                count.load(Ordering::Acquire),
                required
            ))
            .into());
        }
        delivered
    }
    pub async fn send<F>(&self, delivery: F) -> Result<()>
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        managed_delivery(&self.tasks, "challenge-rank-message", delivery, None).await
    }
}

fn token_digest(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}

async fn fetch_group_nicknames(bot: &Bot, group_id: Option<i64>) -> BTreeMap<String, String> {
    let mut names = BTreeMap::new();
    let Some(gid) = group_id else {
        return names;
    };
    let Ok(Ok(members)) =
        tokio::time::timeout(Duration::from_secs(2), bot.get_group_member_list(gid)).await
    else {
        return names;
    };
    for member in members {
        let uid = match member.get("user_id") {
            Some(serde_json::Value::Number(n)) => n.to_string(),
            Some(serde_json::Value::String(s)) if !s.trim().is_empty() => s.trim().to_owned(),
            _ => continue,
        };
        let display = member
            .get("card")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                member
                    .get("nickname")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            });
        if let Some(name) = display {
            names.insert(uid, name.to_owned());
        }
    }
    names
}
