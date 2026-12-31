use super::AnnouncementServiceHandle;
use crate::utils::error_reply::{reply_text_with_prefix, user_error};
use anyhow::Result;
use nuono_plugin::{CommandHandler, prelude::*};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub enum AnnouncementAction {
    Query,
    Subscribe,
    Unsubscribe,
    Status,
}

pub struct AnnouncementCommandHandler {
    service: AnnouncementServiceHandle,
    action: AnnouncementAction,
}

impl AnnouncementCommandHandler {
    pub fn new(service: AnnouncementServiceHandle, action: AnnouncementAction) -> Self {
        Self { service, action }
    }
}

#[async_trait]
impl CommandHandler for AnnouncementCommandHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let Some(service) = service else {
            bot.send("鸣潮公告服务尚未初始化").await?;
            return Ok(());
        };
        let result = async {
            if matches!(self.action, AnnouncementAction::Query) {
                super::service::parse_query(&data.args)
                    .map_err(|_| user_error("公告编号格式无效，请使用公告或公告#编号查询。"))?;
                let target = crate::native_delivery::NativeNotificationTarget::from_event(event)?;
                for message in service.query(&data.args).await? {
                    bot.send_native_routed_notify(&target.route, &target.target, message)
                        .await?;
                }
            } else {
                anyhow::ensure!(
                    data.args.trim().is_empty(),
                    user_error("订阅设置命令不接受额外参数")
                );
                let target = crate::native_delivery::NativeNotificationTarget::from_event(event)?;
                let native = crate::identity::NativeOwner::from_event(event)?;
                let is_group_admin = matches!(event.sender_role(), "owner" | "admin");
                let reply = match self.action {
                    AnnouncementAction::Subscribe => {
                        service.subscribe(&native, &target, is_group_admin).await?
                    }
                    AnnouncementAction::Unsubscribe => {
                        service
                            .unsubscribe(&native, &target, is_group_admin)
                            .await?
                    }
                    AnnouncementAction::Status => service.status(&target).await?,
                    AnnouncementAction::Query => unreachable!(),
                };
                bot.send(reply).await?;
            }
            Ok::<(), anyhow::Error>(())
        }
        .await;
        if let Err(error) = result {
            tracing::warn!(%error, "鸣潮公告操作失败");
            bot.send(reply_text_with_prefix(
                &error,
                event.command_prefix(),
                "公告操作未完成，请稍后重试。",
            ))
            .await?;
        }
        Ok(())
    }
}

pub fn commands(service: AnnouncementServiceHandle) -> Vec<Command> {
    use AnnouncementAction::*;
    [
        ("公告", Query, PermissionLevel::Everyone),
        ("订阅公告", Subscribe, PermissionLevel::Everyone),
        ("取消订阅公告", Unsubscribe, PermissionLevel::Everyone),
        ("公告订阅状态", Status, PermissionLevel::Everyone),
    ]
    .into_iter()
    .map(|(name, action, permission)| {
        let mut command = Command::new(
            name,
            Arc::new(AnnouncementCommandHandler::new(service.clone(), action)),
        )
        .description("公开公告查询与本群公告订阅")
        .usage(if matches!(action, Query) {
            "ww公告 / ww订阅公告"
        } else {
            name
        })
        .permission(permission)
        .priority(if matches!(action, Query) { 10 } else { 20 })
        .match_type(if matches!(action, Query) {
            TriggerType::Prefix
        } else {
            TriggerType::FullMatch
        })
        .block(true);
        if matches!(action, Query) {
            command = command.display_name("官方公告");
        } else {
            command = command.hide_from_help();
        }
        if matches!(action, Unsubscribe) {
            command = command.alias("取消公告").alias("退订公告");
        }
        command
    })
    .collect()
}
