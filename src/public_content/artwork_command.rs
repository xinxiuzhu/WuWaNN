use super::{ContentQuery, PublicContentServiceHandle};
use crate::{
    native_delivery::NativeNotificationTarget,
    up::{PoolKind, PoolQuery},
};
use anyhow::{Result, anyhow};
use nuono_plugin::{CommandHandler, prelude::*};
use std::sync::Arc;

struct RefreshArtworkHandler {
    service: PublicContentServiceHandle,
    query: ContentQuery,
}
#[async_trait]
impl CommandHandler for RefreshArtworkHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, _data: MatchData) -> Result<()> {
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("公开图片服务尚未初始化或已停用"))?;
        let target = NativeNotificationTarget::from_event(event)?;
        let bot_notice = bot.clone();
        let notice_target = target.clone();
        service
            .send(async move {
                bot_notice
                    .send_native_routed_notify(
                        &notice_target.route,
                        &notice_target.target,
                        "开始刷新公开图片：最多8张、串行下载、遇限流停止；查询不会自动下载图片。",
                    )
                    .await?;
                Ok(())
            })
            .await?;
        let text = match service.refresh_artwork(self.query.clone()).await {
            Ok(text) => text,
            Err(error) => crate::utils::error_reply::public_error_message_with_prefix(
                &error,
                event.command_prefix(),
            )
            .unwrap_or_else(|| {
                tracing::warn!("公开图片刷新未完成");
                "公开图片刷新未完成；成功写入资源保留，请检查公开来源和本地受管资源。".into()
            }),
        };
        let bot = bot.clone();
        service
            .send(async move {
                bot.send_native_routed_notify(&target.route, &target.target, text)
                    .await?;
                Ok(())
            })
            .await
    }
}
pub fn commands(service: PublicContentServiceHandle) -> Vec<Command> {
    [
        ("刷新日历图片", ContentQuery::Calendar),
        (
            "刷新角色卡池图片",
            ContentQuery::Pools(PoolQuery {
                kind: PoolKind::Characters,
                star: 5,
            }),
        ),
        (
            "刷新武器卡池图片",
            ContentQuery::Pools(PoolQuery {
                kind: PoolKind::Weapons,
                star: 5,
            }),
        ),
    ]
    .into_iter()
    .map(|(name, query)| {
        Command::new(
            name,
            Arc::new(RefreshArtworkHandler {
                service: service.clone(),
                query,
            }),
        )
        .permission(PermissionLevel::BotAdmin)
        .match_type(TriggerType::FullMatch)
        .priority(12)
        .block(true)
        .usage(format!("ww{name}"))
        .description("管理员显式更新固定公开CDN的活动图片；串行、限体积、禁重定向、校验后原子写入")
    })
    .collect()
}
