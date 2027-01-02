use super::{
    CharacterRankMetric, CharacterRankQuery, CharacterRankScope, CharacterRankServiceHandle,
    CharacterRankUserError,
};
use crate::native_delivery::NativeNotificationTarget;
use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, TriggerType};
use std::sync::Arc;

pub fn request_from_match(data: &MatchData) -> Result<CharacterRankQuery> {
    let raw = data.named("character").unwrap_or("").trim();
    let raw_scope = data
        .named("scope")
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let (mut scope, mut scope_explicit) = match raw_scope.as_str() {
        "总排行" => (CharacterRankScope::All, true),
        "群排行" => (CharacterRankScope::Group, true),
        "bot排行" | "本bot排行" | "机器人排行" => (CharacterRankScope::Bot, true),
        "排行" => (CharacterRankScope::Group, false),
        _ => {
            return Err(CharacterRankUserError(
                "角色榜仅支持 排行 / 群排行 / bot排行 / 总排行（可加「评分」查声骸评分）".into(),
            )
            .into());
        }
    };
    let (character, metric) = if let Some(stripped) = raw.strip_suffix("评分") {
        (stripped.trim().to_owned(), CharacterRankMetric::Score)
    } else {
        (raw.to_owned(), CharacterRankMetric::Damage)
    };
    let raw_params = data.named("params").unwrap_or("").trim();
    ensure!(
        raw_params.len() <= 64,
        CharacterRankUserError("排行参数过长".into())
    );
    let mut page: Option<u8> = None;
    for token in raw_params.split_whitespace() {
        let lower = token.to_ascii_lowercase();
        match lower.as_str() {
            "bot" | "本bot" | "机器人" => {
                ensure!(
                    !scope_explicit,
                    CharacterRankUserError("排行范围不能重复或冲突指定".into())
                );
                scope = CharacterRankScope::Bot;
                scope_explicit = true;
            }
            "群" | "group" => {
                ensure!(
                    !scope_explicit,
                    CharacterRankUserError("排行范围不能重复或冲突指定".into())
                );
                scope = CharacterRankScope::Group;
                scope_explicit = true;
            }
            _ => {
                let number = token
                    .strip_prefix('第')
                    .and_then(|s| s.strip_suffix('页'))
                    .unwrap_or(token)
                    .trim();
                ensure!(
                    page.is_none()
                        && !number.is_empty()
                        && number.bytes().all(|b| b.is_ascii_digit()),
                    CharacterRankUserError(
                        "角色总排行页码请写作1–5或第N页；查本机榜请加 bot".into()
                    )
                );
                page = Some(
                    number
                        .parse::<u8>()
                        .map_err(|_| CharacterRankUserError("角色总排行页码支持1–5".into()))?,
                );
            }
        }
    }
    let query = CharacterRankQuery {
        character,
        scope,
        scope_explicit,
        metric,
        page: page.unwrap_or(1),
    };
    query.validate()?;
    Ok(query)
}
struct CharacterRankHandler {
    service: CharacterRankServiceHandle,
}
#[async_trait]
impl CommandHandler for CharacterRankHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("角色排行尚未初始化或已停用"))?;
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
                tracing::warn!("角色排行未能完整查询或发送");
                "角色排行未能完整查询或发送，请稍后重试；未刷新或上传本人资料。".into()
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
pub fn commands(service: CharacterRankServiceHandle) -> Vec<Command> {
    vec![
        Command::new(
            r"^(?i:(?P<character>.+?)(?P<scope>总排行|群排行|本bot排行|bot排行|机器人排行|排行))(?P<params>[\s\S]*)$",
            Arc::new(CharacterRankHandler { service }),
        )
        .match_type(TriggerType::Regex)
        .priority(30)
        .block(true)
        .display_name("角色伤害 / 评分榜")
        .description("角色群排行、本机 Bot 排行与全服总排行（默认伤害，加「评分」查声骸评分）")
        .usage("ww今汐排行 / ww今汐bot排行 / ww今汐总排行"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn matched(character: &str, scope: &str, params: &str) -> MatchData {
        MatchData::new(format!("{character}{scope}{params}")).with_named_groups(HashMap::from([
            ("character".to_owned(), character.to_owned()),
            ("scope".to_owned(), scope.to_owned()),
            ("params".to_owned(), params.to_owned()),
        ]))
    }

    #[test]
    fn parses_character_rank_group_bot_and_all_scopes() {
        let q1 = request_from_match(&matched("卡提希娅", "排行", "")).unwrap();
        assert_eq!(q1.character, "卡提希娅");
        assert_eq!(q1.scope, CharacterRankScope::Group);
        assert!(!q1.scope_explicit);
        assert_eq!(q1.metric, CharacterRankMetric::Damage);

        let q2 = request_from_match(&matched("卡提希娅评分", "排行", "")).unwrap();
        assert_eq!(q2.character, "卡提希娅");
        assert_eq!(q2.scope, CharacterRankScope::Group);
        assert_eq!(q2.metric, CharacterRankMetric::Score);

        let q3 = request_from_match(&matched("卡提希娅", "总排行", "2")).unwrap();
        assert_eq!(q3.character, "卡提希娅");
        assert_eq!(q3.scope, CharacterRankScope::All);
        assert!(q3.scope_explicit);
        assert_eq!(q3.metric, CharacterRankMetric::Damage);
        assert_eq!(q3.page, 2);

        let q4 = request_from_match(&matched("卡提希娅评分", "总排行", "第3页")).unwrap();
        assert_eq!(q4.character, "卡提希娅");
        assert_eq!(q4.scope, CharacterRankScope::All);
        assert_eq!(q4.metric, CharacterRankMetric::Score);
        assert_eq!(q4.page, 3);

        let q5 = request_from_match(&matched("卡提希娅", "BOT排行", "")).unwrap();
        assert_eq!(q5.character, "卡提希娅");
        assert_eq!(q5.scope, CharacterRankScope::Bot);
        assert!(q5.scope_explicit);
        assert_eq!(q5.metric, CharacterRankMetric::Damage);

        let q6 = request_from_match(&matched("卡提希娅评分", "排行", " bot")).unwrap();
        assert_eq!(q6.character, "卡提希娅");
        assert_eq!(q6.scope, CharacterRankScope::Bot);
        assert!(q6.scope_explicit);
        assert_eq!(q6.metric, CharacterRankMetric::Score);

        let q7 = request_from_match(&matched("卡提希娅", "群排行", "")).unwrap();
        assert_eq!(q7.scope, CharacterRankScope::Group);
        assert!(q7.scope_explicit);

        assert!(request_from_match(&matched("卡提希娅", "总排行", "bot")).is_err());
        assert!(request_from_match(&matched("卡提希娅", "bot排行", "2")).is_err());
        assert!(request_from_match(&matched("卡提希娅", "排名", "")).is_err());
        assert!(request_from_match(&matched("卡提希娅", "总排名", "")).is_err());
    }
}
