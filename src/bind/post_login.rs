//! 库洛网页登录完成后的自动后置处理：
//! 订阅 `kurohead` 发出的 `kuro.login_completed` 事件，自动同步鸣潮角色绑定；
//! 国服立即执行全角色面板刷新并缓存，随后向发起 `ww登录` 的会话推送 `ww刷新面板` 总览图；
//! 国际服同步全部大区角色绑定，若已有抓包基准快照则自动复原并推图，否则发送绑定成功与抓包指引。

use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use nuono_plugin::{
    Bot, BusEvent, EventType,
    core::event_bus::{EventHandler, EventResult},
    domain::MessageSegment,
};

use crate::charinfo::PanelService;
use crate::database::{AvatarIdentity, Binding, WwRepository};
use crate::graphics::{CardRenderer, PanelPlayerProfile};
use crate::identity::ResolvedOwner;
use crate::integrations::kuro::{
    EVENT_LOGIN_COMPLETED, KuroLoginCompletedEvent, KuroRegion, KuroRoleSummary,
    overseas_server_label,
};
use crate::native_delivery::NativeNotificationTarget;
use crate::user_avatar::AvatarStore;
use crate::utils::error_reply::reply_text;

/// 订阅 `kurohead` 登录完成事件，自动完成角色绑定、全角色刷新缓存与总览图回执。
#[derive(Clone)]
pub struct PostLoginRefreshHandler {
    repository: WwRepository,
    panel_service: Arc<PanelService>,
    renderer: Arc<CardRenderer>,
    avatars: Option<Arc<AvatarStore>>,
    bot: Option<Bot>,
}

impl PostLoginRefreshHandler {
    pub fn new(
        repository: WwRepository,
        panel_service: Arc<PanelService>,
        renderer: Arc<CardRenderer>,
        bot: Option<Bot>,
    ) -> Self {
        Self {
            repository,
            panel_service,
            renderer,
            avatars: None,
            bot,
        }
    }

    pub fn with_avatars(mut self, avatars: Arc<AvatarStore>) -> Self {
        self.avatars = Some(avatars);
        self
    }

    /// 组装登录完成回调出图用的玩家昵称与平台头像（复用 `ww登录` 时预热的本地缓存，未命中时按原生账号现拉）。
    async fn resolve_player_profile(&self, bot: &Bot, owner: &ResolvedOwner) -> PanelPlayerProfile {
        let nickname = self.repository.cached_owner_display_name(owner).await;
        let avatar = if let Some(store) = &self.avatars {
            let subject = AvatarIdentity {
                route: owner.native().route().clone(),
                identity: owner.native().identity().clone(),
            };
            store.read(bot, subject, None, false).await.ok()
        } else {
            None
        };
        PanelPlayerProfile {
            nickname,
            avatar,
            ..Default::default()
        }
    }

    /// 处理单次库洛登录完成事件（公开供端到端集成测试直接复用与验证）。
    pub async fn process_event(&self, event: KuroLoginCompletedEvent) -> Result<()> {
        let roles = event.ww_role_summaries();
        let is_ww_login = event.preferred_game.as_deref() == Some("wuthering_waves");
        if roles.is_empty() && !is_ww_login {
            return Ok(());
        }

        let raw_target = event
            .notification_target_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<NativeNotificationTarget>(raw).ok());

        let owner = match &raw_target {
            Some(target) => match self
                .repository
                .owner_for_route(event.user_id, &target.route)
                .await?
            {
                Some(owner) => Some(owner),
                None => self.repository.owner_for_key(event.user_id).await?,
            },
            None => self.repository.owner_for_key(event.user_id).await?,
        };
        let Some(owner) = owner else {
            tracing::debug!(
                user_id = event.user_id,
                "登录完成事件对应的鸣潮用户尚无原生路由记录，跳过自动刷新"
            );
            return Ok(());
        };

        // 仅在投递目标仍归属于当前用户时才回推消息，避免跨账号或过期会话误发。
        let target = raw_target.filter(|t| t.validate_for_owner(&owner).is_ok());
        // 群会话若未登记或已停用，仅跳过自动入群与群内回推，不阻断用户自身角色绑定与面板缓存。
        let group_target = match target.as_ref().filter(|t| !t.is_private()) {
            Some(gt) if self.repository.ensure_group(gt).await.is_ok() => Some(gt),
            _ => None,
        };
        let delivery_target = target
            .as_ref()
            .filter(|t| t.is_private() || group_target.is_some());

        if roles.is_empty() {
            if let (Some(bot), Some(dest)) = (&self.bot, delivery_target) {
                self.send_text(
                    bot,
                    dest,
                    &owner,
                    "鸣潮登录成功，但暂未查到角色信息；若刚创建角色可稍后发送 ww查看 或 ww刷新全部面板。",
                )
                .await;
            }
            return Ok(());
        }

        let synced = self
            .repository
            .sync_kuro_roles(&owner, &event.kuro_user_id, &roles, group_target)
            .await?;
        let Some(binding) = self.pick_binding_to_refresh(&owner, &synced).await? else {
            return Ok(());
        };

        match event.region {
            KuroRegion::Cn => {
                self.handle_cn_post_login(&owner, &binding, delivery_target)
                    .await?;
            }
            KuroRegion::Overseas => {
                self.handle_overseas_post_login(&owner, &binding, &roles, delivery_target)
                    .await?;
            }
        }
        Ok(())
    }

    async fn pick_binding_to_refresh(
        &self,
        owner: &ResolvedOwner,
        synced: &[Binding],
    ) -> Result<Option<Binding>> {
        if synced.is_empty() {
            return Ok(None);
        }
        if let Some(default) = self.repository.default_binding(owner).await?
            && synced.iter().any(|item| {
                item.game_uid == default.game_uid && item.server_id == default.server_id
            })
        {
            return Ok(Some(default));
        }
        let first = &synced[0];
        let fresh = self
            .repository
            .binding_for_owner_on_server(owner, &first.game_uid, first.server_id.as_deref())
            .await?;
        Ok(fresh.or_else(|| Some(first.clone())))
    }

    async fn handle_cn_post_login(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        target: Option<&NativeNotificationTarget>,
    ) -> Result<()> {
        match self
            .panel_service
            .refresh_without_cooldown(owner, &binding.game_uid, None)
            .await
        {
            Ok(report) => {
                let Some((bot, dest)) = self.bot.as_ref().zip(target) else {
                    return Ok(());
                };
                if report.superseded {
                    return Ok(());
                }
                let overview = self
                    .panel_service
                    .prepare_roster_overview(owner, binding)
                    .await?;
                if overview.pages.iter().all(|page| page.entries.is_empty()) {
                    self.send_text(
                        bot,
                        dest,
                        owner,
                        &format!(
                            "鸣潮登录成功（UID {}），当前账号暂无可展示的角色面板。",
                            binding.game_uid
                        ),
                    )
                    .await;
                    return Ok(());
                }
                let player = self.resolve_player_profile(bot, owner).await;
                let pages = self
                    .panel_service
                    .render_refresh_overview_pages(&self.renderer, &overview, &report, player)
                    .await?;
                let prefix = Self::mention_prefix(dest, owner);
                self.panel_service
                    .deliver_roster_overview_with_prefix(
                        bot.clone(),
                        dest.clone(),
                        overview,
                        pages,
                        prefix,
                    )
                    .await?;
            }
            Err(err) => {
                tracing::warn!(
                    uid = %binding.game_uid,
                    error = %err,
                    "国服登录后自动全角色面板刷新未完成"
                );
                if let (Some(bot), Some(dest)) = (&self.bot, target) {
                    let reason = reply_text(&err, "请稍后发送 ww刷新全部面板 手动重试");
                    self.send_text(
                        bot,
                        dest,
                        owner,
                        &format!(
                            "鸣潮登录成功（已绑定 UID {}），但自动刷新角色面板未完成：{reason}",
                            binding.game_uid
                        ),
                    )
                    .await;
                }
            }
        }
        Ok(())
    }

    async fn handle_overseas_post_login(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        roles: &[KuroRoleSummary],
        target: Option<&NativeNotificationTarget>,
    ) -> Result<()> {
        if let Ok(Some(report)) = self
            .panel_service
            .restore_overseas_from_pcap(owner, binding, None)
            .await
            && let Some((bot, dest)) = self.bot.as_ref().zip(target)
        {
            let overview = self
                .panel_service
                .prepare_roster_overview(owner, binding)
                .await?;
            if !overview.pages.iter().all(|page| page.entries.is_empty()) {
                let player = self.resolve_player_profile(bot, owner).await;
                let pages = self
                    .panel_service
                    .render_refresh_overview_pages(&self.renderer, &overview, &report, player)
                    .await?;
                let prefix = Self::mention_prefix(dest, owner);
                self.panel_service
                    .deliver_roster_overview_with_prefix(
                        bot.clone(),
                        dest.clone(),
                        overview,
                        pages,
                        prefix,
                    )
                    .await?;
                return Ok(());
            }
        }

        if let (Some(bot), Some(dest)) = (&self.bot, target) {
            let role_list = roles
                .iter()
                .map(|r| {
                    let server = r
                        .server_id
                        .as_deref()
                        .map(overseas_server_label)
                        .unwrap_or("国际服");
                    format!("{server} · UID {}", r.uid)
                })
                .collect::<Vec<_>>()
                .join("、");
            self.send_text(
                bot,
                dest,
                owner,
                &format!(
                    "鸣潮国际服登录成功！已绑定角色：{role_list}。\n现可直接查询 ww体力、ww账号总览；如需角色面板与练度分析，请发送 ww上传pcap 上传抓包文件（或私聊直传 .pcap）。"
                ),
            )
            .await;
        }
        Ok(())
    }

    /// 群聊发图时仅保留 @ 提醒以指明归属，不附加多余文字；私聊直接纯图。
    fn mention_prefix(
        target: &NativeNotificationTarget,
        owner: &ResolvedOwner,
    ) -> Vec<MessageSegment> {
        if target.is_private() {
            Vec::new()
        } else {
            vec![MessageSegment::At {
                user_id: owner.native().identity().value().to_string(),
            }]
        }
    }

    fn reply_prefix(
        target: &NativeNotificationTarget,
        owner: &ResolvedOwner,
    ) -> Vec<MessageSegment> {
        if target.is_private() {
            Vec::new()
        } else {
            vec![
                MessageSegment::At {
                    user_id: owner.native().identity().value().to_string(),
                },
                MessageSegment::text(" "),
            ]
        }
    }

    async fn send_text(
        &self,
        bot: &Bot,
        target: &NativeNotificationTarget,
        owner: &ResolvedOwner,
        text: &str,
    ) {
        let mut segments = Self::reply_prefix(target, owner);
        segments.push(MessageSegment::text(text.to_owned()));
        if let Err(err) = bot
            .send_native_routed_notify(&target.route, &target.target, segments)
            .await
        {
            tracing::warn!(error = %err, "登录完成回执发送失败");
        }
    }
}

#[async_trait]
impl EventHandler for PostLoginRefreshHandler {
    async fn handle(&self, event: &BusEvent) -> Result<EventResult> {
        let payload: KuroLoginCompletedEvent = match serde_json::from_value(event.data.clone()) {
            Ok(parsed) => parsed,
            Err(err) => {
                tracing::warn!(error = %err, "无法解析 kuro.login_completed 事件载荷");
                return Ok(EventResult::Continue);
            }
        };
        if let Err(err) = self.process_event(payload).await {
            tracing::warn!(error = %err, "处理库洛登录完成后的自动面板刷新失败");
        }
        Ok(EventResult::Continue)
    }

    fn event_types(&self) -> Vec<EventType> {
        vec![EventType::PluginEvent(EVENT_LOGIN_COMPLETED.to_owned())]
    }
}
