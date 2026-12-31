use super::{
    GuestEquipmentBatch, VisitorKind, VisitorProof, VisitorReadTarget, VisitorUserError, error,
};
use crate::{
    bind::LoginService,
    database::WwRepository,
    graphics::CardRenderer,
    identity::NativeOwner,
    native_delivery::{NativeNotificationTarget, managed_delivery},
    render::document::RenderedPage,
};
use anyhow::{Result, ensure};
use nuono_plugin::{Bot, Event, ImageSource, MatchData, PluginConfigHandle, PluginTaskScope};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::oneshot;

enum Selection {
    Uid(String),
    User(NativeOwner),
}

pub struct VisitorPage {
    pub rendered: RenderedPage,
    /// Explicit UID is retained for continuation, including a mention target.
    pub uid: String,
    proof: VisitorProof,
}

pub struct VisitorService {
    repository: WwRepository,
    login: Arc<LoginService>,
    renderer: Arc<CardRenderer>,
    config: PluginConfigHandle,
    tasks: Arc<PluginTaskScope>,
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
        })
    }

    pub(crate) fn mentions_enabled(&self) -> bool {
        self.config
            .snapshot()
            .get("at_check")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true)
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
        let region_filter = region_filter.map(str::to_owned);
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("public-visitor-query", async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(60), service.run(native, delivery, selection, kind, page, region_filter.as_deref())) => result.unwrap_or_else(|_| Err(error("公开访客查询超时，请稍后重试"))),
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
        self.ensure_current(&proof).await?;
        Ok(Some(VisitorPage {
            rendered,
            uid,
            proof,
        }))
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
                target.validate_for_owner(&page.proof.caller)?;
                service.ensure_current(&page.proof).await?;
                bot.send_native_routed_notify(&target.route, &target.target, vec![segment])
                    .await?;
                delivered.store(true, Ordering::Release);
                if !continuation.is_empty() && service.ensure_current(&page.proof).await.is_ok() {
                    target.validate_for_owner(&page.proof.caller)?;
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
