use std::sync::Arc;

use anyhow::{Result, anyhow};
use nuono_plugin::{CommandHandler, prelude::*};

use super::{ResourceMode, ResourceServiceHandle};
use crate::native_delivery::NativeNotificationTarget;

struct ResourceHandler {
    service: ResourceServiceHandle,
    mode: ResourceMode,
}
#[async_trait]
impl CommandHandler for ResourceHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, _data: MatchData) -> Result<()> {
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("资源服务尚未初始化或已停用"))?;
        let target = NativeNotificationTarget::from_event(event)?;
        service
            .notify(
                bot.clone(),
                target.clone(),
                match self.mode {
                    ResourceMode::CoreSupplement | ResourceMode::FullSupplement => {
                        format!("开始检查并补齐{}。", self.mode.scope_label())
                    }
                    ResourceMode::CoreRefresh | ResourceMode::FullRefresh => {
                        format!(
                            "开始强制刷新{}，已存在文件会在新图校验通过后原子替换。",
                            self.mode.scope_label()
                        )
                    }
                },
            )
            .await?;
        let message = match service.update(self.mode).await {
            Ok(report) => report.message(),
            Err(error) => {
                // 不向用户暴露完整 URL、凭据或原始响应正文。
                tracing::warn!("公开资源任务未完成");
                crate::utils::error_reply::reply_text_with_prefix(
                    &error,
                    event.command_prefix(),
                    "资源任务未完成；已写入文件保留，请检查公开资源来源和本地资源目录后重试。",
                )
            }
        };
        service.notify(bot.clone(), target, message).await
    }
}
pub fn commands(service: ResourceServiceHandle) -> Vec<Command> {
    [
        (
            "补充资源",
            ResourceMode::CoreSupplement,
            "增量补齐核心 7 类渲染素材（头像/立绘/武器/声骸/技能共鸣链/怪物/材料，约 23 MiB）",
        ),
        (
            "下载核心资源",
            ResourceMode::CoreSupplement,
            "增量补齐核心 7 类渲染素材（约 23 MiB，12 路并发高速同步）",
        ),
        (
            "更新资源",
            ResourceMode::CoreRefresh,
            "强制刷新核心 7 类渲染素材，校验通过后原子替换",
        ),
        (
            "刷新补充资源",
            ResourceMode::CoreRefresh,
            "强制刷新核心 7 类渲染素材，校验通过后原子替换",
        ),
        (
            "下载全部资源",
            ResourceMode::FullSupplement,
            "增量补齐全部 11 类公开素材（含攻略大图、分享底图与皮肤）",
        ),
        (
            "刷新全部资源",
            ResourceMode::FullRefresh,
            "强制刷新全部 11 类公开素材（含攻略大图、分享底图与皮肤）",
        ),
    ]
    .into_iter()
    .map(|(name, mode, desc)| {
        Command::new(
            name,
            Arc::new(ResourceHandler {
                service: service.clone(),
                mode,
            }),
        )
        .permission(PermissionLevel::BotAdmin)
        .match_type(TriggerType::FullMatch)
        .priority(12)
        .block(true)
        .usage(format!("ww{name}"))
        .description(desc)
    })
    .collect()
}
