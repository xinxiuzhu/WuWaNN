use super::{DevelopMode, DevelopRequest, DevelopUserError, service::DevelopServiceHandle};
use crate::native_delivery::NativeNotificationTarget;
use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, TriggerType};
use std::sync::Arc;

pub fn request_from_match(data: &MatchData) -> Result<DevelopRequest> {
    let names = data.named("names").unwrap_or("");
    let params = data.named("params").unwrap_or("");
    ensure!(
        names.len() <= 256 && params.len() <= 256,
        DevelopUserError("培养参数过长".into())
    );
    let names: Vec<_> = names.split_whitespace().map(str::to_owned).collect();
    ensure!(
        (1..=2).contains(&names.len()),
        DevelopUserError("一次可查询一至两个角色，角色名之间用空格分隔".into())
    );
    let mut page = None;
    let mut uid = None;
    let mut local = false;
    for part in params.split_whitespace() {
        if part == "本地" {
            ensure!(!local, DevelopUserError("本地参数不能重复".into()));
            local = true;
        } else if let Some((key, value)) = part.split_once('=') {
            ensure!(
                key.eq_ignore_ascii_case("UID") && uid.is_none(),
                DevelopUserError("仅支持一个 UID=已绑定UID 参数".into())
            );
            ensure!(
                (1..=20).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit()),
                DevelopUserError("UID 必须为 1–20 位数字".into())
            );
            uid = Some(value.to_owned());
        } else {
            let value = part
                .strip_prefix('第')
                .and_then(|p| p.strip_suffix('页'))
                .unwrap_or(part);
            ensure!(
                !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) && page.is_none(),
                DevelopUserError("支持 [第N页] [本地] [UID=已绑定UID]".into())
            );
            let value = value
                .parse::<usize>()
                .map_err(|_| DevelopUserError("页码必须在 1–128 之间".into()))?;
            ensure!(
                (1..=128).contains(&value),
                DevelopUserError("页码必须在 1–128 之间".into())
            );
            page = Some(value);
        }
    }
    Ok(DevelopRequest {
        names,
        uid,
        page: page.unwrap_or(1),
        mode: if local {
            DevelopMode::Local
        } else {
            DevelopMode::Automatic
        },
    })
}

struct DevelopHandler {
    service: DevelopServiceHandle,
}
#[async_trait]
impl CommandHandler for DevelopHandler {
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
            .ok_or_else(|| anyhow!("角色培养尚未初始化或已停用"))?;
        let result = match request_from_match(&data) {
            Ok(request) => service
                .query(event, request.clone())
                .await
                .map(|page| (request, page)),
            Err(error) => Err(error),
        };
        let failure = match result {
            Ok((request, page)) => {
                let continuation = if page.rendered.total_pages > 1 {
                    let mut text =
                        format!("第 {}/{} 页", page.rendered.page, page.rendered.total_pages);
                    if page.rendered.page < page.rendered.total_pages {
                        text.push_str(&format!(
                            "\n下一页：{prefix}{}培养 第{}页",
                            request.names.join(" "),
                            page.rendered.page + 1
                        ));
                        if request.mode == DevelopMode::Local {
                            text.push_str(" 本地");
                        }
                        if let Some(uid) = request.uid {
                            text.push_str(&format!(" UID={uid}"));
                        }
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
                tracing::warn!("角色培养查询未完成");
                "角色培养查询未完成，请稍后重试；可添加“本地”查询材料估算。".into()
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

pub fn commands(service: DevelopServiceHandle) -> Vec<Command> {
    vec![
        Command::new(
            r"^(?P<names>.+?)\s*(?P<view>培养成本|材料|养成|培养)(?P<params>[\s\S]*)$",
            Arc::new(DevelopHandler { service }),
        )
        .match_type(TriggerType::Regex)
        .display_name("角色养成材料")
        .priority(24)
        .usage("ww今汐养成 [本地]")
        .description("本人在线养成材料及库存缺口；查询失败时明确展示本地估算"),
    ]
}
