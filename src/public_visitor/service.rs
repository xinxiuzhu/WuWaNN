use super::{
    GuestEquipmentBatch, VisitorKind, VisitorProof, VisitorReadTarget, VisitorUserError, error,
};
use crate::{
    bind::LoginService,
    database::{AtDelegateMode, WwRepository},
    graphics::CardRenderer,
    identity::{NativeOwner, ResolvedOwner},
    native_delivery::{NativeNotificationTarget, managed_delivery},
    overview::{OverviewData, OverviewKind},
    render::document::RenderedPage,
};
use anyhow::{Result, ensure};
use nuono_plugin::{Bot, Event, ImageSource, MatchData, PluginConfigHandle, PluginTaskScope};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

/// `@他人` 完整代查结果复用窗口：同一目标在冷却内复用上次成图，避免连环 `@` 刷库街区接口。
const DELEGATED_CACHE_TTL: Duration = Duration::from_secs(60);
const MAX_DELEGATED_CACHE_ENTRIES: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct DelegatedCacheKey {
    target_user_id: i64,
    uid: String,
    kind: String,
    region_filter: Option<String>,
}

#[derive(Clone)]
struct DelegatedCacheEntry {
    rendered: RenderedPage,
    cached_at: Instant,
}

enum Selection {
    Uid(String),
    User(NativeOwner),
}

enum VisitorPageProof {
    Public(VisitorProof),
    Delegated {
        caller: ResolvedOwner,
        target: VisitorReadTarget,
    },
}

impl VisitorPageProof {
    fn caller(&self) -> &ResolvedOwner {
        match self {
            Self::Public(proof) => &proof.caller,
            Self::Delegated { caller, .. } => caller,
        }
    }
}

pub struct VisitorPage {
    pub rendered: RenderedPage,
    /// Explicit UID is retained for continuation, including a mention target.
    pub uid: String,
    proof: VisitorPageProof,
}

pub struct VisitorService {
    repository: WwRepository,
    login: Arc<LoginService>,
    renderer: Arc<CardRenderer>,
    config: PluginConfigHandle,
    tasks: Arc<PluginTaskScope>,
    avatars: Mutex<Option<crate::user_avatar::AvatarStoreHandle>>,
    delegated_cache: Mutex<HashMap<DelegatedCacheKey, DelegatedCacheEntry>>,
}

impl VisitorService {
    pub fn new(
        repository: WwRepository,
        login: Arc<LoginService>,
        renderer: Arc<CardRenderer>,
        config: PluginConfigHandle,
        tasks: Arc<PluginTaskScope>,
    ) -> Arc<Self> {
        Arc::new(Self {
            repository,
            login,
            renderer,
            config,
            tasks,
            avatars: Mutex::new(None),
            delegated_cache: Mutex::new(HashMap::new()),
        })
    }

    pub fn with_avatars(
        self: Arc<Self>,
        avatars: crate::user_avatar::AvatarStoreHandle,
    ) -> Arc<Self> {
        *self.avatars.lock().unwrap_or_else(|p| p.into_inner()) = Some(avatars);
        self
    }

    pub(crate) fn mentions_enabled(&self) -> bool {
        self.config
            .snapshot()
            .get("at_check")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true)
    }

    pub(crate) fn delegate_mode(&self) -> AtDelegateMode {
        AtDelegateMode::from_config(&self.config)
    }

    pub(crate) fn repository(&self) -> &WwRepository {
        &self.repository
    }

    /// 清除指定目标用户在冷却窗口内的全部代查缓存（个人切换隐私设置时立即生效）。
    pub(crate) fn clear_delegated_cache_for_user(&self, user_id: i64) {
        let mut cache = self
            .delegated_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        cache.retain(|key, _| key.target_user_id != user_id);
    }

    pub(crate) fn other_mention(&self, event: &Event<'_>) -> Result<Option<NativeOwner>> {
        let native = NativeOwner::from_event(event)?;
        let mentions = event.native_user_mentions()?;
        ensure!(
            mentions.len() <= 1,
            VisitorUserError("公开查询只能指定一个原生用户".into())
        );
        let mentioned = mentions
            .into_iter()
            .next()
            .map(|identity| NativeOwner::new(native.route().clone(), identity))
            .transpose()?
            .filter(|target| target != &native);
        ensure!(
            mentioned.is_none() || self.mentions_enabled(),
            VisitorUserError("管理员已关闭 @他人 查询，请直接填写对方 UID 查询".into())
        );
        Ok(mentioned)
    }

    /// None means the existing own-account path should handle the request.
    /// A self mention and an explicitly own bound UID remain private own reads.
    pub async fn query_if_public(
        self: &Arc<Self>,
        bot: &Bot,
        event: &Event<'_>,
        kind: VisitorKind,
        uid: Option<&str>,
        page: usize,
        region_filter: Option<&str>,
    ) -> Result<Option<VisitorPage>> {
        ensure!(
            (1..=128).contains(&page),
            VisitorUserError("页码必须在1–128之间".into())
        );
        let native = NativeOwner::from_event(event)?;
        let mentioned = self.other_mention(event)?;
        ensure!(
            uid.is_none() || mentioned.is_none(),
            VisitorUserError("UID 和 @对方 不能同时使用".into())
        );
        let selection = if let Some(uid) = uid {
            Some(Selection::Uid(uid.into()))
        } else {
            mentioned.map(Selection::User)
        };
        let Some(selection) = selection else {
            return Ok(None);
        };
        let delivery = NativeNotificationTarget::from_event(event)?;
        let service = self.clone();
        let bot = bot.clone();
        let region_filter = region_filter.map(str::to_owned);
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("public-visitor-query", async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(60), service.run(bot, native, delivery, selection, kind, page, region_filter.as_deref())) => result.unwrap_or_else(|_| Err(error("公开访客查询超时，请稍后重试"))),
            };
            let _ = send.send(result);
        }), VisitorUserError("鸣潮插件已停用".into()));
        receive.await.map_err(|_| error("公开访客查询已取消"))?
    }

    /// None is reserved for the caller's own path, never an unavailable guest
    /// scope. Foreign UID/native targets obtain one complete, fresh batch.
    pub async fn equipment_if_public(
        self: &Arc<Self>,
        event: &Event<'_>,
        uid: Option<&str>,
    ) -> Result<Option<GuestEquipmentBatch>> {
        let native = NativeOwner::from_event(event)?;
        let mentioned = self.other_mention(event)?;
        ensure!(
            uid.is_none() || mentioned.is_none(),
            VisitorUserError("UID 和 @对方 不能同时使用".into())
        );
        let selection = if let Some(uid) = uid {
            Some(Selection::Uid(uid.into()))
        } else {
            mentioned.map(Selection::User)
        };
        let Some(selection) = selection else {
            return Ok(None);
        };
        let delivery = NativeNotificationTarget::from_event(event)?;
        let service = self.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("public-guest-equipment-query", async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(180), service.run_equipment(native, delivery, selection)) => result.unwrap_or_else(|_| Err(error("公开装备查询超过180秒，本次未完成，不生成残缺排行"))),
            };
            let _ = send.send(result);
        }), VisitorUserError("鸣潮插件已停用".into()));
        receive
            .await
            .map_err(|_| error("公开装备查询已取消，本次未完成"))?
    }

    async fn run_equipment(
        &self,
        native: NativeOwner,
        delivery: NativeNotificationTarget,
        selection: Selection,
    ) -> Result<Option<GuestEquipmentBatch>> {
        let caller = self.login.owner_for_native(&native).await?;
        delivery.validate_for_owner(&caller)?;
        let target = match selection {
            Selection::Uid(uid) => {
                let target = VisitorReadTarget::uid_only(uid)?;
                if self
                    .repository
                    .binding_for_owner(&caller, target.uid())
                    .await?
                    .is_some()
                {
                    return Ok(None);
                }
                target
            }
            Selection::User(native) => {
                ensure!(
                    native.route() == caller.native().route(),
                    VisitorUserError("当前聊天渠道不匹配，请重新查询".into())
                );
                let owner = self
                    .repository
                    .owner_for_native(&native)
                    .await?
                    .ok_or_else(|| error("对方还没绑定鸣潮账号，请直接填写对方 UID 查询"))?;
                ensure!(
                    owner.native() == &native,
                    VisitorUserError("对方账号信息校验失败，请重试".into())
                );
                let binding = self
                    .repository
                    .default_binding_for_owner(&owner)
                    .await?
                    .ok_or_else(|| error("对方还没设置默认鸣潮账号，请直接填写对方 UID 查询"))?;
                VisitorReadTarget::mentioned(owner, binding)?
            }
        };
        target.ensure_current(&self.repository, &caller).await?;
        if let Some((target_owner, _)) = target.mentioned_owner()
            && self
                .repository
                .peer_lookup_preference(target_owner)
                .await?
                == Some(false)
        {
            return Err(error("对方已开启防被查（ww禁止被查），无法通过 @ 查看对方资料"));
        }
        let snapshot = self
            .login
            .guest_equipment_for_owner(&caller, &target)
            .await
            .map_err(|error| {
                if error.downcast_ref::<VisitorUserError>().is_some() {
                    error
                } else {
                    let text = if error
                        .downcast_ref::<crate::integrations::kuro::KuroAccessLimited>()
                        .is_some()
                    {
                        "库街区当前限制访问，请稍后再试"
                    } else {
                        "暂时无法读取对方的公开面板，请稍后重试"
                    };
                    error.context(VisitorUserError(text.into()))
                }
            })?
            .ok_or_else(|| error("查询他人公开资料需要先登录自己的账号，请先发送 ww登录"))?;
        let batch = GuestEquipmentBatch::new(snapshot, delivery)?;
        self.ensure_equipment_current(&batch).await?;
        Ok(Some(batch))
    }

    /// Local proof verification only. Initial/final official visibility reads
    /// are retained in the batch; sending multiple pages adds no HTTP requests.
    pub async fn ensure_equipment_current(&self, batch: &GuestEquipmentBatch) -> Result<()> {
        batch.validate()?;
        self.ensure_current(batch.proof()).await
    }

    pub async fn deliver_equipment(
        self: &Arc<Self>,
        batch: GuestEquipmentBatch,
        rendered: RenderedPage,
        bot: Bot,
        target: NativeNotificationTarget,
        continuation: String,
    ) -> Result<()> {
        batch.validate_delivery_target(&target)?;
        let service = self.clone();
        let confirmed = Arc::new(AtomicBool::new(false));
        let delivered = confirmed.clone();
        managed_delivery(
            &self.tasks,
            "public-guest-equipment-delivery",
            async move {
                let segment = ImageSource::bytes(rendered.bytes)
                    .into_native_segment()
                    .await?;
                batch.validate_delivery_target(&target)?;
                service.ensure_equipment_current(&batch).await?;
                bot.send_native_routed_notify(&target.route, &target.target, vec![segment])
                    .await?;
                delivered.store(true, Ordering::Release);
                if service.ensure_equipment_current(&batch).await.is_ok() {
                    batch.validate_delivery_target(&target)?;
                    if bot
                        .send_native_routed_notify(&target.route, &target.target, continuation)
                        .await
                        .is_err()
                    {
                        tracing::warn!("公开装备报告已发送，分页提示未完成");
                    }
                }
                Ok(())
            },
            Some(confirmed),
        )
        .await
    }

    async fn run(
        &self,
        bot: Bot,
        native: NativeOwner,
        delivery: NativeNotificationTarget,
        selection: Selection,
        kind: VisitorKind,
        _page: usize,
        region_filter: Option<&str>,
    ) -> Result<Option<VisitorPage>> {
        let caller = self.login.owner_for_native(&native).await?;
        delivery.validate_for_owner(&caller)?;
        let target = match selection {
            Selection::Uid(uid) => {
                let target = VisitorReadTarget::uid_only(uid)?;
                if self
                    .repository
                    .binding_for_owner(&caller, target.uid())
                    .await?
                    .is_some()
                {
                    return Ok(None);
                }
                target
            }
            Selection::User(native) => {
                ensure!(
                    native.route() == caller.native().route(),
                    VisitorUserError("当前聊天渠道不匹配，请重新查询".into())
                );
                let owner = self
                    .repository
                    .owner_for_native(&native)
                    .await?
                    .ok_or_else(|| error("对方还没绑定鸣潮账号，请直接填写对方 UID 查询"))?;
                ensure!(
                    owner.native() == &native,
                    VisitorUserError("对方账号信息校验失败，请重试".into())
                );
                let binding = self
                    .repository
                    .default_binding_for_owner(&owner)
                    .await?
                    .ok_or_else(|| error("对方还没设置默认鸣潮账号，请直接填写对方 UID 查询"))?;
                VisitorReadTarget::mentioned(owner, binding)?
            }
        };
        target.ensure_current(&self.repository, &caller).await?;
        if let Some((target_owner, _)) = target.mentioned_owner() {
            let target_pref = self
                .repository
                .peer_lookup_preference(target_owner)
                .await?;
            ensure!(
                target_pref != Some(false),
                VisitorUserError("对方已开启防被查（ww禁止被查），无法通过 @ 查看对方战绩".into())
            );
            if self.delegate_mode().allows_delegated_lookup(target_pref)
                && let Some(page) = self
                    .try_delegated_lookup(&bot, &caller, &target, target_owner, kind, region_filter)
                    .await?
            {
                return Ok(Some(page));
            }
        }
        let snapshot = self
            .login
            .public_visitor_for_owner(&caller, &target, kind)
            .await?
            .ok_or_else(|| error("查询他人公开资料需要先登录自己的账号，请先发送 ww登录"))?;
        let proof = snapshot.proof;
        let uid = target.uid().to_owned();
        let rendered = match snapshot.data {
            super::VisitorData::Account(info) => {
                self.renderer.visitor_account_card(&uid, &info).await?
            }
            super::VisitorData::Explore(info) => {
                self.renderer
                    .explore_card(&uid, &info, None, true, region_filter, None)
                    .await?
            }
            super::VisitorData::Skins(info) => {
                self.renderer
                    .skin_card(&uid, &info, None, true, None)
                    .await?
            }
            super::VisitorData::More(info) => {
                self.renderer
                    .poker_card(&uid, &info, None, true, None)
                    .await?
            }
            super::VisitorData::Challenge(crate::abyss::model::ChallengeSnapshot::Tower {
                region,
                record,
            }) => {
                self.renderer
                    .tower_card(
                        &uid,
                        region,
                        &record,
                        &[],
                        &std::collections::BTreeMap::new(),
                        None,
                        true,
                        None,
                    )
                    .await?
            }
            super::VisitorData::Challenge(crate::abyss::model::ChallengeSnapshot::Hologram(
                record,
            )) => {
                self.renderer
                    .hologram_card(
                        &uid,
                        &record,
                        &[],
                        &std::collections::BTreeMap::new(),
                        None,
                        true,
                        None,
                    )
                    .await?
            }
            super::VisitorData::Challenge(crate::abyss::model::ChallengeSnapshot::Slash {
                filter,
                record,
            }) => {
                self.renderer
                    .slash_card(
                        &uid,
                        filter,
                        &record,
                        &[],
                        &std::collections::BTreeMap::new(),
                        None,
                        true,
                        None,
                    )
                    .await?
            }
            super::VisitorData::Challenge(crate::abyss::model::ChallengeSnapshot::Matrix(
                record,
            )) => {
                self.renderer
                    .matrix_card(
                        &uid,
                        &record,
                        &[],
                        &std::collections::BTreeMap::new(),
                        None,
                        true,
                        None,
                    )
                    .await?
            }
        };
        let proof = VisitorPageProof::Public(proof);
        self.ensure_page_current(&proof).await?;
        Ok(Some(VisitorPage {
            rendered,
            uid,
            proof,
        }))
    }

    /// 在策略与目标个人偏好均允许的前提下，使用被 `@` 用户的绑定会话拉取完整战绩与展柜；
    /// 若对方未登录库街区或登录已失效，返回 `Ok(None)` 自动回退到公开访客接口。
    async fn try_delegated_lookup(
        &self,
        bot: &Bot,
        caller: &ResolvedOwner,
        target: &VisitorReadTarget,
        target_owner: &ResolvedOwner,
        kind: VisitorKind,
        region_filter: Option<&str>,
    ) -> Result<Option<VisitorPage>> {
        let uid = target.uid().to_owned();
        let cache_key = DelegatedCacheKey {
            target_user_id: target_owner.storage_key(),
            uid: uid.clone(),
            kind: delegated_kind_key(kind),
            region_filter: region_filter.map(str::to_owned),
        };
        if let Some(rendered) = self.cached_delegated_page(&cache_key) {
            let proof = VisitorPageProof::Delegated {
                caller: caller.clone(),
                target: target.clone(),
            };
            self.ensure_page_current(&proof).await?;
            return Ok(Some(VisitorPage {
                rendered,
                uid,
                proof,
            }));
        }

        let rendered = match kind {
            VisitorKind::Account => {
                let snapshot = match self.login.account_profile(target_owner, Some(&uid)).await {
                    Ok(Some(snapshot)) => snapshot,
                    Ok(None) => return Ok(None),
                    Err(err) if crate::integrations::kuro::is_kuro_unauthorized(&err) => {
                        tracing::debug!(uid = %uid, "被提及用户库街区登录态已失效，回退公开访客查询");
                        return Ok(None);
                    }
                    Err(err) => return Err(err),
                };
                let avatar = self.avatar_for_owner(bot, target_owner).await;
                self.renderer.account_card(&snapshot, avatar).await?
            }
            VisitorKind::Explore
            | VisitorKind::Skins
            | VisitorKind::More
            | VisitorKind::Challenge(_) => {
                let overview_kind = match kind {
                    VisitorKind::Explore => OverviewKind::Explore,
                    VisitorKind::Skins => OverviewKind::Skins,
                    VisitorKind::More => OverviewKind::More,
                    VisitorKind::Challenge(query) => OverviewKind::Challenge(query),
                    VisitorKind::Account => unreachable!(),
                };
                let snapshot = match self
                    .login
                    .overview_for_owner(target_owner, Some(&uid), overview_kind)
                    .await
                {
                    Ok(Some(snapshot)) => snapshot,
                    Ok(None) => return Ok(None),
                    Err(err) if crate::integrations::kuro::is_kuro_unauthorized(&err) => {
                        tracing::debug!(uid = %uid, "被提及用户库街区登录态已失效，回退公开访客查询");
                        return Ok(None);
                    }
                    Err(err) => return Err(err),
                };
                let avatar = self.avatar_for_owner(bot, target_owner).await;
                let report_roster = snapshot
                    .challenge_rank
                    .as_ref()
                    .map(|ctx| ctx.roster.clone())
                    .unwrap_or_default();
                let player_profile = snapshot.player_profile;
                let cached_role_gear = snapshot.cached_role_gear;
                match snapshot.data {
                    OverviewData::Explore(info) => {
                        self.renderer
                            .explore_card(&uid, &info, player_profile, false, region_filter, avatar)
                            .await?
                    }
                    OverviewData::Skins(info) => {
                        self.renderer
                            .skin_card(&uid, &info, player_profile, false, avatar)
                            .await?
                    }
                    OverviewData::More(info) => {
                        self.renderer
                            .poker_card(&uid, &info, player_profile, false, avatar)
                            .await?
                    }
                    OverviewData::Challenge(crate::abyss::model::ChallengeSnapshot::Tower {
                        region,
                        record,
                    }) => {
                        self.renderer
                            .tower_card(
                                &uid,
                                region,
                                &record,
                                &report_roster,
                                &cached_role_gear,
                                player_profile,
                                false,
                                avatar,
                            )
                            .await?
                    }
                    OverviewData::Challenge(crate::abyss::model::ChallengeSnapshot::Hologram(
                        record,
                    )) => {
                        self.renderer
                            .hologram_card(
                                &uid,
                                &record,
                                &report_roster,
                                &cached_role_gear,
                                player_profile,
                                false,
                                avatar,
                            )
                            .await?
                    }
                    OverviewData::Challenge(crate::abyss::model::ChallengeSnapshot::Slash {
                        filter,
                        record,
                    }) => {
                        self.renderer
                            .slash_card(
                                &uid,
                                filter,
                                &record,
                                &report_roster,
                                &cached_role_gear,
                                player_profile,
                                false,
                                avatar,
                            )
                            .await?
                    }
                    OverviewData::Challenge(crate::abyss::model::ChallengeSnapshot::Matrix(
                        record,
                    )) => {
                        self.renderer
                            .matrix_card(
                                &uid,
                                &record,
                                &report_roster,
                                &cached_role_gear,
                                player_profile,
                                false,
                                avatar,
                            )
                            .await?
                    }
                    OverviewData::Companion(_) => return Ok(None),
                }
            }
        };

        let proof = VisitorPageProof::Delegated {
            caller: caller.clone(),
            target: target.clone(),
        };
        self.ensure_page_current(&proof).await?;
        self.store_delegated_page(cache_key, rendered.clone());
        Ok(Some(VisitorPage {
            rendered,
            uid,
            proof,
        }))
    }

    async fn avatar_for_owner(
        &self,
        bot: &Bot,
        owner: &ResolvedOwner,
    ) -> Option<crate::user_avatar::AvatarFrame> {
        let store = self
            .avatars
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .and_then(|handle| handle.lock().unwrap_or_else(|p| p.into_inner()).clone());
        match store {
            Some(store) => store.for_native_owner(bot, owner.native(), false).await.ok(),
            None => None,
        }
    }

    fn cached_delegated_page(&self, key: &DelegatedCacheKey) -> Option<RenderedPage> {
        let mut cache = self
            .delegated_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        cache.retain(|_, entry| now.duration_since(entry.cached_at) < DELEGATED_CACHE_TTL);
        cache.get(key).map(|entry| entry.rendered.clone())
    }

    fn store_delegated_page(&self, key: DelegatedCacheKey, rendered: RenderedPage) {
        let mut cache = self
            .delegated_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        cache.retain(|_, entry| now.duration_since(entry.cached_at) < DELEGATED_CACHE_TTL);
        if cache.len() >= MAX_DELEGATED_CACHE_ENTRIES
            && let Some(oldest) = cache
                .iter()
                .min_by_key(|(_, entry)| entry.cached_at)
                .map(|(k, _)| k.clone())
        {
            cache.remove(&oldest);
        }
        cache.insert(
            key,
            DelegatedCacheEntry {
                rendered,
                cached_at: now,
            },
        );
    }

    async fn ensure_page_current(&self, proof: &VisitorPageProof) -> Result<()> {
        match proof {
            VisitorPageProof::Public(public_proof) => self.ensure_current(public_proof).await,
            VisitorPageProof::Delegated { caller, target } => {
                ensure!(
                    !self.tasks.is_closed(),
                    VisitorUserError("鸣潮插件已停用".into())
                );
                ensure!(
                    self.mentions_enabled(),
                    VisitorUserError("@他人 查询功能已关闭，请改用对方 UID 查询".into())
                );
                target.ensure_current(&self.repository, caller).await?;
                if let Some((target_owner, _)) = target.mentioned_owner() {
                    let pref = self
                        .repository
                        .peer_lookup_preference(target_owner)
                        .await?;
                    ensure!(
                        pref != Some(false) && self.delegate_mode().allows_delegated_lookup(pref),
                        VisitorUserError("对方已关闭允许被 @ 查询，本次结果已取消发送".into())
                    );
                }
                Ok(())
            }
        }
    }

    async fn ensure_current(&self, proof: &VisitorProof) -> Result<()> {
        ensure!(
            !self.tasks.is_closed(),
            VisitorUserError("鸣潮插件已停用".into())
        );
        ensure!(
            !proof.target.is_native_mention() || self.mentions_enabled(),
            VisitorUserError("@他人 查询功能已关闭，请改用对方 UID 查询".into())
        );
        self.login
            .ensure_public_visitor_current(&proof.caller, proof)
            .await
    }

    pub async fn deliver(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        page: VisitorPage,
        continuation: String,
    ) -> Result<()> {
        let service = self.clone();
        let confirmed = Arc::new(AtomicBool::new(false));
        let delivered = confirmed.clone();
        managed_delivery(
            &self.tasks,
            "public-visitor-delivery",
            async move {
                let segment = ImageSource::bytes(page.rendered.bytes)
                    .into_native_segment()
                    .await?;
                target.validate_for_owner(page.proof.caller())?;
                service.ensure_page_current(&page.proof).await?;
                bot.send_native_routed_notify(&target.route, &target.target, vec![segment])
                    .await?;
                delivered.store(true, Ordering::Release);
                if !continuation.is_empty() && service.ensure_page_current(&page.proof).await.is_ok()
                {
                    target.validate_for_owner(page.proof.caller())?;
                    if bot
                        .send_native_routed_notify(&target.route, &target.target, continuation)
                        .await
                        .is_err()
                    {
                        tracing::warn!("公开报告已发送，分页提示未完成");
                    }
                }
                Ok(())
            },
            Some(confirmed),
        )
        .await
    }
}

fn delegated_kind_key(kind: VisitorKind) -> String {
    match kind {
        VisitorKind::Account => "account".into(),
        VisitorKind::Explore => "explore".into(),
        VisitorKind::Skins => "skins".into(),
        VisitorKind::More => "more".into(),
        VisitorKind::Challenge(query) => format!("{query:?}"),
    }
}

pub(crate) fn continuation(prefix: &str, kind: VisitorKind, page: &VisitorPage) -> String {
    if matches!(
        kind,
        VisitorKind::Account
            | VisitorKind::Explore
            | VisitorKind::Skins
            | VisitorKind::More
            | VisitorKind::Challenge(
                crate::abyss::ChallengeQuery::Tower(_)
                    | crate::abyss::ChallengeQuery::Hologram
                    | crate::abyss::ChallengeQuery::Slash(_)
                    | crate::abyss::ChallengeQuery::Matrix
            )
    ) {
        return String::new();
    }
    let mut text = format!(
        "公开UID {} · 第{}/{}页",
        page.uid, page.rendered.page, page.rendered.total_pages
    );
    if page.rendered.page < page.rendered.total_pages {
        let command = match kind {
            VisitorKind::Account => "查询".into(),
            VisitorKind::Explore => "探索".into(),
            VisitorKind::Skins => "皮肤收藏".into(),
            VisitorKind::More => "牌局".into(),
            VisitorKind::Challenge(crate::abyss::ChallengeQuery::Slash(_)) => "冥海 12".into(),
            VisitorKind::Challenge(query) => crate::abyss::command::continuation_command(query),
        };
        let next = if matches!(
            kind,
            VisitorKind::Explore | VisitorKind::Skins | VisitorKind::More
        ) {
            (page.rendered.page + 1).to_string()
        } else {
            format!("第{}页", page.rendered.page + 1)
        };
        text.push_str(&format!(
            "\n下一页：{prefix}{command} {next} UID={}",
            page.uid
        ));
    }
    text
}

/// Strip only positions proven by native message metadata. A text-only @name
/// cannot become a target or disappear from parameter validation.
pub(crate) fn clean_match(event: &Event<'_>, mut data: MatchData) -> Result<MatchData> {
    let clean = event.text_without_native_mentions_fragment(&data.full_match)?;
    let view = data
        .named("view")
        .ok_or_else(|| error("查询入口缺少视图"))?;
    let prefix = format!("{}{}", data.named("upload").unwrap_or(""), view);
    let params = clean
        .strip_prefix(&prefix)
        .ok_or_else(|| error("@对象 格式有误，请重新发送"))?
        .to_owned();
    data.regex_named_groups
        .insert("params".into(), params.clone());
    data.args = params;
    Ok(data)
}
