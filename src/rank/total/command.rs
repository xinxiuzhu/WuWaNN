use super::{TotalRankQuery, TotalRankServiceHandle, TotalRankUserError};
use crate::native_delivery::NativeNotificationTarget;
use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, TriggerType};
use std::sync::Arc;

pub fn request_from_match(data: &MatchData) -> Result<TotalRankQuery> {
    let raw = data.named("params").unwrap_or("").trim();
    ensure!(
        raw.len() <= 64,
        TotalRankUserError("练度总排行参数过长".into())
    );
    let number = raw
        .strip_prefix('第')
        .and_then(|value| value.strip_suffix('页'))
        .unwrap_or(raw)
        .trim();
    let page = if raw.is_empty() {
        1
    } else {
        ensure!(
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()),
            TotalRankUserError("页码请写作N或第N页；总页数由接口未知".into())
        );
        number
            .parse::<u32>()
            .map_err(|_| TotalRankUserError("练度总排行页码超出范围".into()))?
    };
    let query = TotalRankQuery { page };
    query.validate()?;
    Ok(query)
}

struct TotalRankHandler {
    service: TotalRankServiceHandle,
}

#[async_trait]
impl CommandHandler for TotalRankHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let service = self
            .service
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("练度总排行尚未初始化或已停用"))?;
        let target = NativeNotificationTarget::from_event(event)?;
        let result = match request_from_match(&data) {
            Ok(query) => match service.query(bot, event, query).await {
                Ok(pages) => service.deliver(bot.clone(), target.clone(), pages).await,
                Err(error) => Err(error),
            },
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            let message = crate::utils::error_reply::public_error_message_with_prefix(
                &error,
                event.command_prefix(),
            )
            .unwrap_or_else(|| {
                tracing::warn!("练度总排行未能完整查询或发送");
                "练度总排行未能完整查询或发送，请稍后重试。".into()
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

pub fn commands(service: TotalRankServiceHandle) -> Vec<Command> {
    vec![
        Command::new(
            r"^(?P<view>练度总排行|练度总排名)(?P<params>[\s\S]*)$",
            Arc::new(TotalRankHandler { service }),
        )
        .match_type(TriggerType::Regex)
        .priority(22)
        .block(true)
        .display_name("全服练度总榜")
        .description("查询全服练度总排行画册，展示高分主力角色与总分")
        .usage("ww练度总排行 [页码]"),
    ]
}
