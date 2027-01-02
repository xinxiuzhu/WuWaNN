use super::{
    TeamConfigQuery, TeamConfigRequest, TeamConfigUserError, service::TeamConfigServiceHandle,
};
use crate::native_delivery::NativeNotificationTarget;
use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, PermissionLevel, TriggerType};
use std::sync::Arc;

pub fn request_from_match(data: &MatchData) -> Result<TeamConfigRequest> {
    let query = data.named("query").unwrap_or("").trim();
    ensure!(
        query.len() <= 256,
        TeamConfigUserError("队友配置参数过长".into())
    );
    let query = match query {
        "" => TeamConfigQuery::Overview,
        "装备" => TeamConfigQuery::Equipment,
        name => TeamConfigQuery::Character(name.to_owned()),
    };
    let page = data.named("page").map_or(Ok(1), |value| {
        value
            .parse::<usize>()
            .map_err(|_| TeamConfigUserError("页码必须在1–128之间".into()))
    })?;
    ensure!(
        (1..=128).contains(&page),
        TeamConfigUserError("页码必须在1–128之间".into())
    );
    Ok(TeamConfigRequest { query, page })
}

struct TeamConfigHandler {
    service: TeamConfigServiceHandle,
}

#[async_trait]
impl CommandHandler for TeamConfigHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let target = NativeNotificationTarget::from_event(event)?;
        let prefix = event
            .text()
            .trim()
            .strip_suffix(data.full_match.trim())
            .unwrap_or("")
            .to_owned();
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("队友配置资料尚未初始化或已停用"))?;
        let result = match request_from_match(&data) {
            Ok(request) => {
                let query = request.query.clone();
                service.query(request).await.map(|page| (query, page))
            }
            Err(error) => Err(error),
        };
        let failure = match result {
            Ok((query, page)) => {
                let continuation = if page.total_pages > 1 {
                    let mut text = format!("第 {}/{} 页", page.page, page.total_pages);
                    if page.page < page.total_pages {
                        let suffix = match query {
                            TeamConfigQuery::Overview => String::new(),
                            TeamConfigQuery::Equipment => "装备".into(),
                            TeamConfigQuery::Character(name) => name,
                        };
                        text.push_str(&format!(
                            "\n下一页：{prefix}队友配置{suffix} 第{}页",
                            page.page + 1
                        ));
                    }
                    text
                } else {
                    String::new()
                };
                service
                    .deliver(bot.clone(), target.clone(), page, continuation)
                    .await
                    .err()
            }
            Err(error) => Some(error),
        };
        if let Some(error) = failure {
            let message = crate::utils::error_reply::public_error_message_with_prefix(
                &error,
                event.command_prefix(),
            )
            .unwrap_or_else(|| {
                tracing::warn!("鸣潮队友配置资料查询未完成");
                "队友配置资料查询未完成，请稍后重试。".into()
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

pub fn commands(service: TeamConfigServiceHandle) -> Vec<Command> {
    vec![
        Command::new(
            r"^队友配置(?P<query>[\s\S]*?)(?:\s*第(?P<page>[0-9]+)页)?$",
            Arc::new(TeamConfigHandler { service }),
        )
        .match_type(TriggerType::Regex)
        .priority(3)
        .block(true)
        .usage("ww队友配置 [第N页] / ww队友配置装备 [第N页] / ww队友配置<角色或ID> [第N页]")
        .description("完整原版队友声明、状态与装备目录；明确区分当前计算支持范围")
        .hide_from_help()
        .permission(PermissionLevel::Everyone),
    ]
}
