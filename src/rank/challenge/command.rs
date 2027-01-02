use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, TriggerType};
use std::sync::Arc;

use super::{
    ChallengeRankQuery, ChallengeRankServiceHandle, ChallengeRankUserError, ChallengeScope,
};
use crate::{
    database::challenge_rank::{ChallengeRankKind, ChallengeRankPeriod, ChallengeRankSelection},
    native_delivery::NativeNotificationTarget,
};

pub fn request_from_match(data: &MatchData) -> Result<ChallengeRankQuery> {
    let view = data.named("view").unwrap_or("");
    let params = data.named("params").unwrap_or("");
    ensure!(
        params.len() <= 512,
        ChallengeRankUserError("挑战排行参数过长。".into())
    );
    let kind = if view.starts_with("矩阵") {
        ChallengeRankKind::Matrix
    } else if ["无尽", "冥海", "海墟"]
        .iter()
        .any(|name| view.starts_with(name))
    {
        ChallengeRankKind::Endless
    } else {
        return Err(ChallengeRankUserError("未知挑战排行入口。".into()).into());
    };
    let view_lower = view.to_ascii_lowercase();
    let mut scope = view
        .contains('总')
        .then_some(ChallengeScope::Global)
        .or_else(|| {
            (view_lower.contains("bot") || view.contains("机器人")).then_some(ChallengeScope::Bot)
        })
        .or_else(|| view.contains('群').then_some(ChallengeScope::Group));
    let mut period = None;
    let mut remote_page = data
        .named("legacy")
        .filter(|p| !p.is_empty())
        .map(|p| {
            p.parse::<u8>()
                .map_err(|_| ChallengeRankUserError("远端排行页参数只支持1–5。".into()))
        })
        .transpose()?;
    for parameter in params.split_whitespace() {
        match parameter {
            "上期" | "本期" | "当前" => {
                ensure!(period.is_none(), ChallengeRankUserError("期次参数不能重复。".into()));
                period = Some(if parameter == "上期" { ChallengeRankPeriod::Previous } else { ChallengeRankPeriod::Current });
            }
            _ if parameter.eq_ignore_ascii_case("bot")
                || parameter.eq_ignore_ascii_case("本bot")
                || parameter == "机器人"
                || parameter == "群" =>
            {
                ensure!(scope.is_none(), ChallengeRankUserError("群/bot范围不能重复。".into()));
                scope = Some(if parameter == "群" { ChallengeScope::Group } else { ChallengeScope::Bot });
            }
            _ if parameter.starts_with("期次=") || parameter.starts_with("版本=") => {
                ensure!(period.is_none(), ChallengeRankUserError("期次参数不能重复。".into()));
                let (_, value) = parameter.split_once('=').expect("checked key separator");
                period = Some(ChallengeRankPeriod::Explicit(value.into()));
            }
            _ if parameter.bytes().all(|b| b.is_ascii_digit()) => {
                ensure!(remote_page.is_none(), ChallengeRankUserError("远端页参数不能重复。".into()));
                remote_page = Some(parameter.parse::<u8>().map_err(|_| ChallengeRankUserError("远端页参数只支持1–5。".into()))?);
            }
            _ if parameter.starts_with('第') && parameter.ends_with('页') => {
                ensure!(remote_page.is_none(), ChallengeRankUserError("远端页参数不能重复。".into()));
                remote_page = Some(parameter.strip_prefix('第').and_then(|s| s.strip_suffix('页')).and_then(|s| s.parse::<u8>().ok()).ok_or_else(|| ChallengeRankUserError("远端排行页参数只支持第1页至第5页。".into()))?);
            }
            _ => return Err(ChallengeRankUserError("用法：无尽群排行 / 无尽bot排行 [上期|期次=小时编号]；矩阵群排行 / 矩阵bot排行 [1–5] [上期|版本=3.7]；无尽/冥海/海墟总排行或矩阵总排行 [1–5]。完整图片明细自动分页；总榜不支持上期。".into()).into()),
        }
    }
    let scope_explicit = scope.is_some();
    let query = ChallengeRankQuery {
        scope: scope.unwrap_or(ChallengeScope::Group),
        scope_explicit,
        selection: ChallengeRankSelection {
            kind,
            period: period.unwrap_or(ChallengeRankPeriod::Current),
        },
        legacy_remote_page: remote_page,
    };
    query.validate()?;
    Ok(query)
}

struct ChallengeRankHandler {
    service: ChallengeRankServiceHandle,
}
#[async_trait]
impl CommandHandler for ChallengeRankHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("挑战排行服务尚未初始化或已停用"))?;
        let target = NativeNotificationTarget::from_event(event)?;
        let result = match request_from_match(&data) {
            Ok(query) => match service.query(bot, event, query).await {
                Ok(pages) => service.deliver(bot.clone(), target.clone(), pages).await,
                Err(error) => Err(error),
            },
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            let message = crate::utils::error_reply::public_error_message_with_prefix(&error, event.command_prefix()).unwrap_or_else(|| {
                tracing::warn!("挑战排行未能完整查询或发送");
                "挑战排行未能完整查询或发送，请稍后重试；未刷新或上传账号资料，已保存成绩请以重新查询为准。".into()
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
pub fn commands(service: ChallengeRankServiceHandle) -> Vec<Command> {
    vec![Command::new(r"^(?i:(?P<view>(?:无尽|冥海|海墟)(?:群|本bot|bot|机器人|总)?排(?:行|名)|矩阵(?:群|本bot|bot|机器人|总)?排(?:行|名)))(?P<legacy>[0-9]+)?(?P<params>[\s\S]*)$", Arc::new(ChallengeRankHandler { service }))
        .match_type(TriggerType::Regex).priority(22).block(true)
        .display_name("海墟 / 矩阵排行")
        .description("海墟无尽与终焉矩阵的本群、本机 Bot 及全服榜单")
        .usage("ww无尽排行 / ww矩阵排行 / ww矩阵bot排行")]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn matched(view: &str, params: &str) -> MatchData {
        MatchData::new(format!("{view}{params}")).with_named_groups(HashMap::from([
            ("view".to_owned(), view.to_owned()),
            ("params".to_owned(), params.to_owned()),
        ]))
    }

    #[test]
    fn parses_challenge_rank_bot_variants_case_insensitively() {
        let q1 = request_from_match(&matched("矩阵BOT排行", "")).unwrap();
        assert_eq!(q1.scope, ChallengeScope::Bot);
        assert!(q1.scope_explicit);

        let q2 = request_from_match(&matched("海墟机器人排行", "")).unwrap();
        assert_eq!(q2.scope, ChallengeScope::Bot);
        assert!(q2.scope_explicit);

        let q3 = request_from_match(&matched("矩阵排行", "")).unwrap();
        assert_eq!(q3.scope, ChallengeScope::Group);
        assert!(!q3.scope_explicit);

        let q4 = request_from_match(&matched("矩阵群排行", "")).unwrap();
        assert_eq!(q4.scope, ChallengeScope::Group);
        assert!(q4.scope_explicit);

        let q5 = request_from_match(&matched("无尽排行", " 本BOT")).unwrap();
        assert_eq!(q5.scope, ChallengeScope::Bot);
        assert!(q5.scope_explicit);
    }
}
