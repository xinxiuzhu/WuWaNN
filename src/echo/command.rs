use std::sync::Arc;

use anyhow::{Result, anyhow};
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, TriggerType};

use super::{EchoRequest, EchoServiceHandle, EchoUserError, service::EchoPage};
use crate::{
    cached_target::{self, CachedTargetError},
    native_delivery::NativeNotificationTarget,
};

fn error(message: &str) -> anyhow::Error {
    EchoUserError(message.into()).into()
}

fn logical_number(value: &str) -> Result<usize> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(error("页码必须是纯数字，每页最多显示 24 个声骸。"));
    }
    // Python's arbitrary-size N is clamped to the final logical page. Saturating
    // here retains that behavior for large but bounded command parameters.
    Ok(value
        .bytes()
        .fold(0usize, |number, byte| {
            number
                .saturating_mul(10)
                .saturating_add(usize::from(byte - b'0'))
        })
        .max(1))
}

pub fn request_from_match(data: &MatchData) -> Result<EchoRequest> {
    let params = data.named("params").unwrap_or("");
    let logical = data.named("logical").filter(|value| !value.is_empty());
    if params.len() + logical.map_or(0, str::len) > 256 {
        return Err(error("参数过长；用法为 ww声骸[页码] [UID=UID]。"));
    }
    let mut logical_page = logical.map(logical_number).transpose()?;
    let mut uid = None;
    for parameter in params.split_whitespace() {
        if let Some((key, value)) = parameter.split_once('=') {
            if !key.eq_ignore_ascii_case("UID") || uid.is_some() {
                return Err(error("仅支持一个 UID=UID 参数。"));
            }
            if !(1..=20).contains(&value.len()) || !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err(error("UID 必须是 1–20 位纯数字。"));
            }
            uid = Some(value.into());
        } else if parameter.bytes().all(|b| b.is_ascii_digit()) {
            if logical_page.is_some() {
                return Err(error("声骸页码不可重复；用法为 ww声骸[页码] [UID=UID]。"));
            }
            logical_page = Some(logical_number(parameter)?);
        } else {
            return Err(error("未知参数；用法为 ww声骸[页码] [UID=UID]。"));
        }
    }
    Ok(EchoRequest {
        uid,
        logical_page: logical_page.unwrap_or(1),
    })
}

fn continuation(prefix: &str, request: &EchoRequest, page: &EchoPage) -> String {
    if page.logical_page >= page.logical_pages {
        return String::new();
    }
    let uid = request
        .uid
        .as_ref()
        .map_or_else(String::new, |uid| format!(" UID={uid}"));
    let mention = if page.is_native_mention() {
        " @同一用户"
    } else {
        ""
    };
    format!(
        "第 {}/{} 页 · 下一页：{prefix}声骸{}{uid}{mention}",
        page.logical_page,
        page.logical_pages,
        page.logical_page + 1
    )
}

struct EchoHandler {
    service: EchoServiceHandle,
}
#[async_trait]
impl CommandHandler for EchoHandler {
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
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("声骸排行尚未初始化或已停用"))?;
        let caller = service.owner_for_event(event).await?;
        target.validate_for_owner(&caller)?;
        let parsed =
            cached_target::clean_match(event, data).and_then(|data| request_from_match(&data));
        let failure = match parsed {
            Ok(request) => match service.query(bot, event, request.clone()).await {
                Ok(page) => {
                    let text = continuation(&prefix, &request, &page);
                    service
                        .deliver(bot.clone(), target.clone(), page, text)
                        .await
                        .err()
                }
                Err(error) => Some(error),
            },
            Err(error) => Some(error),
        };
        if let Some(error) = failure {
            let message = crate::utils::error_reply::public_error_message_with_prefix(
                &error,
                event.command_prefix(),
            )
            .or_else(|| {
                error
                    .downcast_ref::<CachedTargetError>()
                    .map(ToString::to_string)
            })
            .unwrap_or_else(|| {
                tracing::warn!("声骸排行查询未完成");
                "声骸排行生成失败，请稍后重试。".into()
            });
            let bot = bot.clone();
            let proof = service.clone();
            service
                .send(async move {
                    proof.ensure_caller_current(&caller).await?;
                    target.validate_for_owner(&caller)?;
                    bot.send_native_routed_notify(&target.route, &target.target, message)
                        .await?;
                    Ok(())
                })
                .await?;
        }
        Ok(())
    }
}

pub fn commands(service: EchoServiceHandle) -> Vec<Command> {
    let handler = Arc::new(EchoHandler { service });
    vec![
        Command::new(
            r"^(?P<view>声骸)(?P<logical>[0-9]+)?(?P<params>\s+[\s\S]*)?$",
            handler.clone(),
        )
        .match_type(TriggerType::Regex)
        .display_name("声骸评分排行")
        .priority(24)
        .block(true)
        .usage("ww声骸 [页码]")
        .description("一图展示已存面板全角色声骸评分排行（每页至多 24 件，4 列白瓷轻奢卡）"),
        Command::new(r"^(?P<view>声骸)(?P<params>[\s\S]*)$", handler)
            .match_type(TriggerType::Regex)
            .priority(40)
            .block(true)
            .hide_from_help()
            .description("带原生提及的声骸缓存查询；由原消息证据清理提及后解析页码"),
    ]
}
