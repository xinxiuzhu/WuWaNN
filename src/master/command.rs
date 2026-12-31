use super::MasterNotificationServiceHandle;
use crate::{
    database::master_notifications::validate_master_native, identity::NativeOwner,
    native_delivery::NativeNotificationTarget,
};
use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, PermissionLevel, TriggerType};
use std::sync::Arc;

#[derive(Clone, Copy)]
enum Action {
    Subscribe,
    Unsubscribe,
    Status,
}

struct Handler {
    service: MasterNotificationServiceHandle,
    action: Action,
}
#[async_trait]
impl CommandHandler for Handler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("主人异常通知服务尚未初始化或已停用"))?;
        ensure!(
            data.args.trim().is_empty(),
            "主人异常通知命令不接受额外参数"
        );
        let native = NativeOwner::from_event(event)?;
        validate_master_native(&native)?;
        let target = NativeNotificationTarget::from_event(event)?;
        if !target.is_private() {
            bot.send("请管理员私聊发送 ww联系主人、ww取消联系主人 或 ww主人通知状态。异常通知只发到显式订阅的本人私聊。").await?;
            return Ok(());
        }
        let message = match self.action {
            Action::Subscribe => service.subscribe(&native, &target).await?,
            Action::Unsubscribe => service.unsubscribe(&native, &target).await?,
            Action::Status => service.status(&native, &target).await?,
        };
        service.reply(bot.clone(), native, target, message).await
    }
}

pub fn commands(service: MasterNotificationServiceHandle) -> Vec<Command> {
    [
        ("联系主人", Action::Subscribe),
        ("取消联系主人", Action::Unsubscribe),
        ("主人通知状态", Action::Status),
    ]
    .into_iter()
    .map(|(name, action)| {
        Command::new(
            name,
            Arc::new(Handler {
                service: service.clone(),
                action,
            }),
        )
        .permission(PermissionLevel::BotAdmin)
        .match_type(TriggerType::FullMatch)
        .priority(25)
        .block(true)
        .usage(format!("ww{name}（OneBot 管理员私聊）"))
        .description("管理员私聊订阅库街区异常类型、计数与接口标识；五分钟合并")
    })
    .collect()
}
