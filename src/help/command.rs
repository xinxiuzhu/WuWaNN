use super::{HelpQuery, HelpRequest, HelpSection, HelpUserError, service::HelpServiceHandle};
use crate::native_delivery::NativeNotificationTarget;
use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, PermissionLevel, TriggerType};
use std::sync::Arc;

pub fn request_from_match(data: &MatchData) -> Result<HelpRequest> {
    let view = data.named("view").unwrap_or("");
    let query = match view {
        "帮助" => HelpQuery::Commands(HelpSection::User),
        "群管理帮助" => HelpQuery::Commands(HelpSection::GroupAdmin),
        "管理帮助" | "主人帮助" => HelpQuery::Commands(HelpSection::SuperUser),
        "全部帮助" => HelpQuery::Commands(HelpSection::All),
        "更新记录" | "更新日志" => HelpQuery::Updates,
        "替换帮助" | "面板替换帮助" => HelpQuery::Replacement,
        _ if view.eq_ignore_ascii_case("help") => HelpQuery::Commands(HelpSection::User),
        _ => return Err(HelpUserError("帮助指令无效".into()).into()),
    };
    let params = data.named("params").unwrap_or("").trim();
    ensure!(params.len() <= 64, HelpUserError("帮助参数过长".into()));
    let page = if params.is_empty() {
        1
    } else {
        let number = params
            .strip_prefix('第')
            .and_then(|p| p.strip_suffix('页'))
            .unwrap_or(params);
        ensure!(
            !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()),
            HelpUserError("页码请写作第N页，范围1–128".into())
        );
        number
            .parse::<usize>()
            .map_err(|_| HelpUserError("页码必须在1–128之间".into()))?
    };
    ensure!(
        (1..=128).contains(&page),
        HelpUserError("页码必须在1–128之间".into())
    );
    Ok(HelpRequest { query, page })
}

struct HelpHandler {
    service: HelpServiceHandle,
}
#[async_trait]
impl CommandHandler for HelpHandler {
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
            .ok_or_else(|| anyhow!("鸣潮帮助尚未初始化或已停用"))?;
        let result = match request_from_match(&data) {
            Ok(request) => service
                .query(request, prefix.clone())
                .await
                .map(|page| (request, page)),
            Err(error) => Err(error),
        };
        let failure = match result {
            Ok((request, page)) => {
                let continuation = if page.total_pages > 1 {
                    let mut text = format!("第 {}/{} 页", page.page, page.total_pages);
                    if page.page < page.total_pages {
                        let command = match request.query {
                            HelpQuery::Commands(HelpSection::User) => "帮助",
                            HelpQuery::Commands(HelpSection::GroupAdmin) => "群管理帮助",
                            HelpQuery::Commands(HelpSection::SuperUser) => "主人帮助",
                            HelpQuery::Commands(HelpSection::All) => "全部帮助",
                            HelpQuery::Updates => "更新记录",
                            HelpQuery::Replacement => "替换帮助",
                        };
                        text.push_str(&format!(
                            "\n下一页：{prefix}{command} 第{}页",
                            page.page + 1
                        ));
                    }
                    Some(text)
                } else {
                    None
                };
                service
                    .deliver(bot.clone(), target.clone(), page, continuation)
                    .await
                    .err()
            }
            Err(error) => Some(error),
        };
        if let Some(error) = failure {
            let text = crate::utils::error_reply::public_error_message_with_prefix(
                &error,
                event.command_prefix(),
            )
            .unwrap_or_else(|| {
                tracing::warn!("鸣潮帮助或状态查询未完成");
                "帮助或状态查询未完成，请稍后重试。".into()
            });
            let bot = bot.clone();
            service
                .send(async move {
                    bot.send_native_routed_notify(&target.route, &target.target, text)
                        .await?;
                    Ok(())
                })
                .await?;
        }
        Ok(())
    }
}

pub fn commands(service: HelpServiceHandle) -> Vec<Command> {
    let handler = Arc::new(HelpHandler { service });
    [
        (
            r"^(?P<view>帮助|(?i:help))(?P<params>[\s\S]*)$",
            "普通用户帮助",
            "ww帮助",
            "普通用户命令帮助",
            PermissionLevel::Everyone,
            true,
        ),
        (
            r"^(?P<view>群管理帮助)(?P<params>[\s\S]*)$",
            "群管理帮助",
            "ww群管理帮助",
            "群管理命令说明",
            PermissionLevel::GroupAdmin,
            false,
        ),
        (
            r"^(?P<view>管理帮助|主人帮助|全部帮助)(?P<params>[\s\S]*)$",
            "主人 / 全部帮助",
            "ww主人帮助 / ww全部帮助",
            "主人命令与全部声明的分层帮助",
            PermissionLevel::BotAdmin,
            false,
        ),
        (
            r"^(?P<view>更新记录|更新日志)(?P<params>[\s\S]*)$",
            "插件更新记录",
            "ww更新记录",
            "查看当前 WuWaNN 构建的最近仓库更新记录",
            PermissionLevel::BotAdmin,
            false,
        ),
        (
            r"^(?P<view>面板替换帮助|替换帮助)(?P<params>[\s\S]*)$",
            "模拟 / 对比帮助",
            "ww替换帮助",
            "面板模拟换装、对比 PK 与极限面板用法",
            PermissionLevel::Everyone,
            false,
        ),
    ]
    .into_iter()
    .map(|(pattern, title, usage, description, permission, hidden)| {
        let mut cmd = Command::new(pattern, handler.clone())
            .match_type(TriggerType::Regex)
            .display_name(title)
            .priority(5)
            .usage(usage)
            .description(description)
            .permission(permission);
        if hidden {
            cmd = cmd.hide_from_help();
        }
        cmd
    })
    .collect()
}
