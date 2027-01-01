use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, TriggerType};
use std::sync::Arc;

use super::{super::HoldFilter, GroupHoldRequest, GroupHoldServiceHandle, GroupHoldUserError};
use crate::native_delivery::NativeNotificationTarget;

pub fn request_from_match(data: &MatchData) -> Result<GroupHoldRequest> {
    let view = data.named("view").unwrap_or("");
    ensure!(
        matches!(view, "群角色持有率" | "群角色持有率列表" | "群持有率"),
        GroupHoldUserError("群持有率指令无效。".into())
    );
    let mut params = data.named("params").unwrap_or("");
    ensure!(
        params.len() <= 1024,
        GroupHoldUserError("群持有率参数过长。".into())
    );
    let mut filter = None;
    while !params.trim_start().is_empty() {
        params = params.trim_start();
        let token = [
            "全部", "所有", "4星", "5星", "四星", "五星", "all", "ALL", "UP", "up", "四", "五",
            "4", "5", "全",
        ]
        .into_iter()
        .find(|token| params.starts_with(token))
        .ok_or_else(|| GroupHoldUserError("支持 4星、5星、UP、全部筛选。".into()))?;
        ensure!(
            filter.is_none(),
            GroupHoldUserError("星级范围不能重复指定。".into())
        );
        filter = Some(match token {
            "4星" | "四星" | "四" | "4" => HoldFilter::Four,
            "5星" | "五星" | "五" | "5" => HoldFilter::Five,
            "UP" | "up" => HoldFilter::Up,
            _ => HoldFilter::All,
        });
        params = &params[token.len()..];
    }
    Ok(GroupHoldRequest {
        filter: filter.unwrap_or(HoldFilter::Five),
    })
}

struct GroupHoldHandler {
    service: GroupHoldServiceHandle,
}
#[async_trait]
impl CommandHandler for GroupHoldHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let target = NativeNotificationTarget::from_event(event)?;
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("群持有率服务尚未初始化或已停用"))?;
        let result = match request_from_match(&data) {
            Ok(request) => service.query(bot, event, request).await,
            Err(error) => Err(error),
        };
        let failed = match result {
            Ok(page) => service
                .deliver(bot.clone(), target.clone(), page)
                .await
                .err(),
            Err(error) => Some(error),
        };
        if let Some(error) = failed {
            let message = crate::utils::error_reply::public_error_message_with_prefix(
                &error,
                event.command_prefix(),
            )
            .unwrap_or_else(|| {
                tracing::warn!("群持有率查询未完成");
                "群持有率暂不可用，请稍后重试。".into()
            });
            let bot = bot.clone();
            service
                .send(async move {
                    bot.send_native_routed_notify(&target.route, &target.target, message)
                        .await?;
                    Ok(())
                })
                .await?;
        }
        Ok(())
    }
}
pub fn commands(service: GroupHoldServiceHandle) -> Vec<Command> {
    vec![
        Command::new(
            r"^(?P<view>群角色持有率列表|群角色持有率|群持有率)(?P<params>[\s\S]*)$",
            Arc::new(GroupHoldHandler { service }),
        )
        .match_type(TriggerType::Regex)
        .display_name("本群角色持有率")
        .priority(22)
        .block(true)
        .description("本群已保存面板的角色持有率与共鸣链分布")
        .usage("ww群持有率 [4星/5星/UP]"),
    ]
}
