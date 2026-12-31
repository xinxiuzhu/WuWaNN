use std::sync::Arc;

use anyhow::{Result, anyhow};
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, TriggerType};

use super::{
    model::{PeriodRequest, PeriodSelector, PeriodUserError},
    service::PeriodServiceHandle,
};
use crate::{native_delivery::NativeNotificationTarget, render::document::RenderedPage};

fn user_error(message: &str) -> anyhow::Error {
    PeriodUserError(message.into()).into()
}

struct ParsedRequest {
    request: PeriodRequest,
    selector_text: String,
}

pub fn request_from_match(data: &MatchData) -> Result<PeriodRequest> {
    parse_request(data).map(|parsed| parsed.request)
}

fn parse_request(data: &MatchData) -> Result<ParsedRequest> {
    let view = data.named("view").unwrap_or("");
    if !matches!(view, "星声" | "星声统计" | "简报" | "资源简报") {
        return Err(user_error("资源简报指令无效。"));
    }
    let parameters = data.named("params").unwrap_or("");
    if parameters.len() > 2048 {
        return Err(user_error(
            "参数过长；支持 [期次] [第N页] [UID=已绑定UID]。",
        ));
    }

    let mut page = None;
    let mut uid = None;
    let mut removed = Vec::new();
    let mut search_offset = 0;
    for parameter in parameters.split_whitespace() {
        let start = search_offset
            + parameters[search_offset..]
                .find(parameter)
                .ok_or_else(|| user_error("资源简报参数格式无效。"))?;
        let end = start + parameter.len();
        search_offset = end;
        if let Some((name, value)) = parameter.split_once('=') {
            if !name.eq_ignore_ascii_case("UID") {
                return Err(user_error("未知参数；UID 请写作 UID=已绑定UID。"));
            }
            if uid.is_some() {
                return Err(user_error("UID 参数不能重复指定。"));
            }
            if !(1..=20).contains(&value.len()) || !value.bytes().all(|byte| byte.is_ascii_digit())
            {
                return Err(user_error("UID 必须是 1–20 位纯数字，请写作 UID=你的UID。"));
            }
            uid = Some(value.to_owned());
            removed.push((start, end));
        } else if let Some(number) = parameter
            .strip_prefix('第')
            .and_then(|value| value.strip_suffix('页'))
        {
            if page.is_some() {
                return Err(user_error("页码不能重复指定。"));
            }
            if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(user_error("页码请写「第N页」，N 为 1–128 的数字。"));
            }
            let number = number
                .parse::<usize>()
                .map_err(|_| user_error("页码必须在 1–128 之间。"))?;
            if !(1..=128).contains(&number) {
                return Err(user_error("页码必须在 1–128 之间。"));
            }
            page = Some(number);
            removed.push((start, end));
        }
    }

    // Remove only the explicit option tokens. Preserve all other characters,
    // including internal spaces in the actual server-provided period title.
    let mut selector_text = String::new();
    let mut cursor = 0;
    for (start, end) in removed {
        selector_text.push_str(&parameters[cursor..start]);
        cursor = end;
    }
    selector_text.push_str(&parameters[cursor..]);
    let selector_text = selector_text.trim().to_owned();
    let selector = PeriodSelector::parse(&selector_text)?;
    Ok(ParsedRequest {
        request: PeriodRequest {
            selector,
            page: page.unwrap_or(1),
            uid,
        },
        selector_text,
    })
}

fn continuation(prefix: &str, view: &str, parsed: &ParsedRequest, page: &RenderedPage) -> String {
    if page.total_pages <= 1 {
        return String::new();
    }
    let mut text = format!("第 {}/{} 页", page.page, page.total_pages);
    if page.page < page.total_pages {
        text.push_str(&format!("\n下一页：{prefix}{view}"));
        if !parsed.selector_text.is_empty() {
            text.push(' ');
            text.push_str(&parsed.selector_text);
        }
        text.push_str(&format!(" 第{}页", page.page + 1));
        if let Some(uid) = &parsed.request.uid {
            text.push_str(&format!(" UID={uid}"));
        }
    }
    text
}

struct PeriodHandler {
    service: PeriodServiceHandle,
}

#[async_trait]
impl CommandHandler for PeriodHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let target = NativeNotificationTarget::from_event(event)?;
        let prefix = event
            .text()
            .trim()
            .strip_suffix(data.full_match.trim())
            .unwrap_or("")
            .to_owned();
        let view = data.named("view").unwrap_or("资源简报").to_owned();
        let service = self
            .service
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("资源简报尚未初始化或已停用"))?;
        let result = match parse_request(&data) {
            Ok(parsed) => service
                .query(bot, event, parsed.request.clone())
                .await
                .map(|page| (parsed, page)),
            Err(error) => Err(error),
        };
        let failure = match result {
            Ok((parsed, page)) => {
                let text = continuation(&prefix, &view, &parsed, &page.rendered);
                service
                    .deliver(bot.clone(), target.clone(), page, text)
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
                tracing::warn!("资源简报操作未完成");
                "资源简报操作未完成，请稍后重试。".into()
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

pub fn commands(service: PeriodServiceHandle) -> Vec<Command> {
    vec![
        Command::new(
            r"^(?P<view>星声统计|资源简报|星声|简报)(?P<params>[\s\S]*)$",
            Arc::new(PeriodHandler { service }),
        )
        .match_type(TriggerType::Regex)
        .display_name("星声资源简报")
        .usage("ww星声 [版本/本月]")
        .description("查询本人资源简报与星声折合抽数（默认最新版本，支持 上版本/3.8版本/本月/上月/本周/上周）")
        .priority(24),
    ]
}
