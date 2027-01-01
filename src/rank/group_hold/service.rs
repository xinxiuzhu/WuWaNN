use anyhow::{Result, anyhow, ensure};
use nuono_plugin::{Bot, Event, ImageSource, PluginConfigHandle, PluginTaskScope};
use std::{
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::oneshot;

use super::{GroupHoldRequest, GroupHoldUserError};
use crate::{
    database::{
        WwRepository,
        group_hold::{GroupHoldProof, GroupHoldRead},
    },
    graphics::CardRenderer,
    identity::{NativeOwner, ResolvedOwner},
    native_delivery::{NativeNotificationTarget, managed_delivery},
    rank::rates_card,
    render::document::RenderedPage,
};

pub type GroupHoldServiceHandle = Arc<Mutex<Option<Arc<GroupHoldService>>>>;
pub struct GroupHoldPage {
    pub rendered: RenderedPage,
    owner: ResolvedOwner,
    native_target: NativeNotificationTarget,
    proof: GroupHoldProof,
}
pub struct GroupHoldService {
    repository: WwRepository,
    renderer: Arc<CardRenderer>,
    tasks: Arc<PluginTaskScope>,
    config: Option<PluginConfigHandle>,
}
impl GroupHoldService {
    pub fn new(
        repository: WwRepository,
        renderer: Arc<CardRenderer>,
        tasks: Arc<PluginTaskScope>,
        config: Option<PluginConfigHandle>,
    ) -> Arc<Self> {
        Arc::new(Self {
            repository,
            renderer,
            tasks,
            config,
        })
    }
    fn global_requires_login(&self) -> bool {
        self.config
            .as_ref()
            .map(PluginConfigHandle::snapshot)
            .as_ref()
            .and_then(|value| value.get("rank_requires_login"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    }
    fn ensure_global_policy_current(&self, proof: &GroupHoldProof) -> Result<()> {
        ensure!(
            self.global_requires_login() == proof.global_requires_login,
            GroupHoldUserError("群统计登录设置已变化，请重新查询。".into())
        );
        Ok(())
    }
    pub async fn query(
        self: &Arc<Self>,
        bot: &Bot,
        event: &Event<'_>,
        request: GroupHoldRequest,
    ) -> Result<GroupHoldPage> {
        let group = NativeNotificationTarget::from_event(event)?;
        ensure!(
            crate::database::group_conversation(&group).is_ok(),
            GroupHoldUserError("群持有率请在群聊或频道中查询。".into())
        );
        let native = NativeOwner::from_event(event)?;
        let target = NativeNotificationTarget::from_event(event)?;
        let group_id = event.group_id();
        let service = self.clone();
        let bot = bot.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("group-character-hold-query", async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(60), service.run(bot, native, target, group, group_id, request)) => result.unwrap_or_else(|_| Err(GroupHoldUserError("群持有率查询超时，请稍后重试。".into()).into())),
            };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("群持有率查询已取消"))?
    }
    async fn run(
        &self,
        bot: Bot,
        native: NativeOwner,
        native_target: NativeNotificationTarget,
        group: NativeNotificationTarget,
        group_id: Option<i64>,
        request: GroupHoldRequest,
    ) -> Result<GroupHoldPage> {
        let owner = self.repository.resolve_owner(&native).await?;
        native_target.validate_for_owner(&owner)?;
        let _ = self
            .repository
            .auto_enroll_owner_bindings_in_group(&owner, &group)
            .await;
        let directory = crate::rank::fetch_group_member_directory(&bot, group_id).await;
        let _ = self
            .repository
            .sync_group_members_from_platform_ids(&owner, &group, &directory.user_ids)
            .await;
        let GroupHoldRead { statistics, proof } = self
            .repository
            .group_hold_read(&owner, &group, self.global_requires_login())
            .await?;
        let catalog = self.renderer.catalog();
        let data = rates_card::build_group_hold_rate_data(&statistics, request.filter, &catalog);
        let rendered =
            self.renderer
                .hold_rate_card(data)
                .await
                .map_err(|error| -> anyhow::Error {
                    tracing::warn!("群持有率卡片渲染失败: {error:#}");
                    GroupHoldUserError(
                        "群持有率报告未能完整生成，请稍后重试或缩小已纳入的账号范围。".into(),
                    )
                    .into()
                })?;
        self.repository
            .ensure_group_hold_current(&owner, &proof, self.global_requires_login())
            .await?;
        self.ensure_global_policy_current(&proof)?;
        Ok(GroupHoldPage {
            rendered,
            owner,
            native_target,
            proof,
        })
    }
    async fn ensure_current(
        &self,
        target: &NativeNotificationTarget,
        page: &GroupHoldPage,
    ) -> Result<()> {
        ensure!(*target == page.native_target, "群持有率通知目标发生变化");
        target.validate_for_owner(&page.owner)?;
        self.repository
            .ensure_group_hold_current(&page.owner, &page.proof, self.global_requires_login())
            .await?;
        self.ensure_global_policy_current(&page.proof)
    }
    pub async fn deliver(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        mut page: GroupHoldPage,
    ) -> Result<()> {
        let service = self.clone();
        let confirmed = Arc::new(AtomicBool::new(false));
        let delivered = confirmed.clone();
        managed_delivery(
            &self.tasks,
            "group-character-hold-delivery",
            async move {
                let segment = ImageSource::bytes(std::mem::take(&mut page.rendered.bytes))
                    .into_native_segment()
                    .await?;
                service.ensure_current(&target, &page).await?;
                bot.send_native_routed_notify(&target.route, &target.target, vec![segment])
                    .await?;
                delivered.store(true, Ordering::Release);
                Ok(())
            },
            Some(confirmed),
        )
        .await
    }
    pub async fn send<F>(&self, delivery: F) -> Result<()>
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        managed_delivery(&self.tasks, "group-character-hold-reply", delivery, None).await
    }
}
