use std::sync::Arc;

use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, TriggerType};

use super::{
    TrainingLayout, TrainingQuery, TrainingScope, TrainingServiceHandle, TrainingUserError,
};
use crate::{
    cached_target::{self, CachedTargetError},
    native_delivery::NativeNotificationTarget,
};

fn user_error(message: &str) -> anyhow::Error {
    TrainingUserError(message.into()).into()
}

pub fn request_from_match(data: &MatchData) -> Result<TrainingQuery> {
    let view = data.named("view").unwrap_or("");
    let params = data.named("params").unwrap_or("");
    let raw_uid = data.named("uid").filter(|value| !value.is_empty());
    ensure!(
        params.len() + raw_uid.map_or(0, str::len) <= 256,
        user_error("练度参数过长。")
    );
    let view_lower = view.to_ascii_lowercase();
    if view.starts_with("练度") && (view.ends_with("排行") || view.ends_with("排名")) {
        let mut explicit_scope = if view_lower.contains("bot") || view.contains("机器人") {
            Some(TrainingScope::Bot)
        } else if view.contains('群') {
            Some(TrainingScope::Group)
        } else {
            None
        };
        let parameter = params.trim();
        let param_scope = if parameter.is_empty() {
            None
        } else if parameter == "群" || parameter.eq_ignore_ascii_case("group") {
            Some(TrainingScope::Group)
        } else if parameter.eq_ignore_ascii_case("bot")
            || parameter.eq_ignore_ascii_case("本bot")
            || parameter == "机器人"
        {
            Some(TrainingScope::Bot)
        } else {
            return Err(user_error(
                "用法：ww练度排行 / ww练度bot排行；一图展示前20名及本人练度。",
            ));
        };
        if let Some(ps) = param_scope {
            ensure!(
                explicit_scope.is_none(),
                user_error("练度排行范围不能重复或冲突指定。")
            );
            explicit_scope = Some(ps);
        }
        return Ok(TrainingQuery::Rank {
            scope: explicit_scope.unwrap_or(TrainingScope::Group),
            scope_explicit: explicit_scope.is_some(),
        });
    }
    ensure!(
        matches!(
            view,
            "练度统计"
                | "刷新练度统计"
                | "练度"
                | "刷新练度"
                | "角色列表"
                | "刷新角色列表"
                | "练度统计双列"
                | "刷新练度统计双列"
                | "练度双列"
                | "刷新练度双列"
                | "角色列表双列"
                | "刷新角色列表双列"
                | "双列练度"
                | "刷新双列练度"
        ),
        user_error("未知练度查询入口。")
    );
    let mut layout = if view.contains("双列") {
        TrainingLayout::Dual
    } else {
        TrainingLayout::Single
    };
    let mut uid = raw_uid.map(str::to_owned);
    if let Some(uid) = &uid {
        ensure!(
            uid.len() == 9 && uid.bytes().all(|byte| byte.is_ascii_digit()),
            user_error("UID 必须是 9 位纯数字，也可以写作 UID=你的UID。")
        );
    }
    for parameter in params.split_whitespace() {
        if parameter == "双列" {
            layout = TrainingLayout::Dual;
            continue;
        }
        let Some((key, value)) = parameter.split_once('=') else {
            return Err(user_error(
                "用法：ww练度 / ww练度双列 [UID=对方UID] / @对方。",
            ));
        };
        ensure!(
            key.eq_ignore_ascii_case("UID") && uid.is_none(),
            user_error("仅支持指定一个 UID。")
        );
        ensure!(
            (1..=20).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit()),
            user_error("UID 必须是 1–20 位纯数字。")
        );
        uid = Some(value.into());
    }
    Ok(TrainingQuery::Personal {
        uid,
        refresh: view.starts_with("刷新"),
        layout,
    })
}

struct TrainingHandler {
    service: TrainingServiceHandle,
}
#[async_trait]
impl CommandHandler for TrainingHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let service = self
            .service
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("练度服务尚未初始化或已停用"))?;
        let target = NativeNotificationTarget::from_event(event)?;
        let caller = service.owner_for_event(event).await?;
        target.validate_for_owner(&caller)?;
        let parsed =
            cached_target::clean_match(event, data).and_then(|data| request_from_match(&data));
        let failed = match parsed {
            Ok(query) => match service.query(bot, event, query).await {
                Ok(pages) => service
                    .deliver(bot.clone(), target.clone(), pages)
                    .await
                    .err(),
                Err(error) => Some(error),
            },
            Err(error) => Some(error),
        };
        if let Some(error) = failed {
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
                tracing::warn!("练度查询或完整发送未完成");
                "练度查询暂时失败，请稍后重试。".into()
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

pub fn commands(service: TrainingServiceHandle) -> Vec<Command> {
    let handler = Arc::new(TrainingHandler { service });
    const VIEW_PATTERN: &str = r"刷新练度统计双列|刷新角色列表双列|刷新练度双列|刷新双列练度|练度统计双列|角色列表双列|练度双列|双列练度|刷新练度统计|刷新角色列表|刷新练度|练度统计|角色列表|练度";
    vec![
        Command::new(
            format!(r"^(?P<uid>[0-9]+)?(?P<view>{VIEW_PATTERN})(?P<params>\s+[\s\S]*)?$"),
            handler.clone(),
        )
        .match_type(TriggerType::Regex)
        .display_name("角色练度总览")
        .priority(22)
        .block(true)
        .description("展示全部已保存角色的练度总览（默认单列，支持双列模式）")
        .usage("ww练度 / ww练度双列"),
        Command::new(
            r"^(?i:(?P<view>练度(?:群|本bot|bot|机器人)?排(?:行|名)))(?P<params>[\s\S]*)$",
            handler.clone(),
        )
        .match_type(TriggerType::Regex)
        .display_name("练度排行")
        .priority(22)
        .block(true)
        .description("本群或本机 Bot 练度排行画册，展示前20名与本人排名")
        .usage("ww练度排行 / ww练度bot排行"),
        Command::new(
            format!(r"^(?P<uid>[0-9]+)?(?P<view>{VIEW_PATTERN})(?P<params>[\s\S]*)$"),
            handler,
        )
        .match_type(TriggerType::Regex)
        .priority(40)
        .block(true)
        .hide_from_help()
        .description("带原生提及的目标已存缓存全量练度（支持单列与双列）；清理原消息提及后生成总览，不刷新或提交"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn match_with(view: &str, params: &str) -> MatchData {
        let mut named = HashMap::new();
        named.insert("view".to_owned(), view.to_owned());
        named.insert("params".to_owned(), params.to_owned());
        MatchData {
            full_match: format!("{view}{params}"),
            args: params.to_owned(),
            regex_groups: Vec::new(),
            regex_named_groups: named,
        }
    }

    #[test]
    fn parses_single_and_dual_training_layouts() -> Result<()> {
        assert_eq!(
            request_from_match(&match_with("练度", ""))?,
            TrainingQuery::Personal {
                uid: None,
                refresh: false,
                layout: TrainingLayout::Single,
            }
        );
        assert_eq!(
            request_from_match(&match_with("练度双列", ""))?,
            TrainingQuery::Personal {
                uid: None,
                refresh: false,
                layout: TrainingLayout::Dual,
            }
        );
        assert_eq!(
            request_from_match(&match_with("刷新练度双列", " UID=102308639"))?,
            TrainingQuery::Personal {
                uid: Some("102308639".to_owned()),
                refresh: true,
                layout: TrainingLayout::Dual,
            }
        );
        assert_eq!(
            request_from_match(&match_with("练度", " 双列 UID=102308639"))?,
            TrainingQuery::Personal {
                uid: Some("102308639".to_owned()),
                refresh: false,
                layout: TrainingLayout::Dual,
            }
        );
        Ok(())
    }

    #[test]
    fn parses_training_rank_group_and_bot_variants() -> Result<()> {
        assert_eq!(
            request_from_match(&match_with("练度排行", ""))?,
            TrainingQuery::Rank {
                scope: TrainingScope::Group,
                scope_explicit: false,
            }
        );
        assert_eq!(
            request_from_match(&match_with("练度群排行", ""))?,
            TrainingQuery::Rank {
                scope: TrainingScope::Group,
                scope_explicit: true,
            }
        );
        assert_eq!(
            request_from_match(&match_with("练度bot排行", ""))?,
            TrainingQuery::Rank {
                scope: TrainingScope::Bot,
                scope_explicit: true,
            }
        );
        assert_eq!(
            request_from_match(&match_with("练度BOT排行", ""))?,
            TrainingQuery::Rank {
                scope: TrainingScope::Bot,
                scope_explicit: true,
            }
        );
        assert_eq!(
            request_from_match(&match_with("练度机器人排行", ""))?,
            TrainingQuery::Rank {
                scope: TrainingScope::Bot,
                scope_explicit: true,
            }
        );
        assert_eq!(
            request_from_match(&match_with("练度排行", " 本bot"))?,
            TrainingQuery::Rank {
                scope: TrainingScope::Bot,
                scope_explicit: true,
            }
        );
        assert!(request_from_match(&match_with("练度群排行", " bot")).is_err());
        Ok(())
    }
}
