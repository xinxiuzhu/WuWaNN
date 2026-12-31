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
    let scope = match data.named("scope") {
        Some("总排行") => CharacterRankScope::All,
        Some("排行") => CharacterRankScope::Group,
        _ => {
            return Err(CharacterRankUserError(
                "角色榜仅支持 排行 / 评分排行 / 总排行 / 评分总排行".into(),
            )
            .into());
        }
    };
    let (character, metric) = if let Some(stripped) = raw.strip_suffix("评分") {
        (stripped.trim().to_owned(), CharacterRankMetric::Score)
    } else {
        (raw.to_owned(), CharacterRankMetric::Damage)
    };
    let raw_page = data.named("params").unwrap_or("").trim();
    ensure!(
        raw_page.len() <= 32,
        CharacterRankUserError("页码参数过长".into())
    );
    let number = raw_page
        .strip_prefix('第')
        .and_then(|s| s.strip_suffix('页'))
        .unwrap_or(raw_page)
        .trim();
    let page = if raw_page.is_empty() {
        1
    } else {
        ensure!(
            !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()),
            CharacterRankUserError("角色总排行页码请写作1–5或第N页".into())
        );
        number
            .parse::<u8>()
            .map_err(|_| CharacterRankUserError("角色总排行页码支持1–5".into()))?
    };
    let query = CharacterRankQuery {
        character,
        scope,
        metric,
        page,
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
            r"^(?P<character>.+?)(?P<scope>总排行|排行)(?P<params>[\s\S]*)$",
            Arc::new(CharacterRankHandler { service }),
        )
        .match_type(TriggerType::Regex)
        .priority(30)
        .block(true)
        .display_name("角色伤害 / 评分榜")
        .description("角色群排行与全服总排行（默认伤害，加「评分」查声骸评分）")
        .usage("ww今汐排行 / ww今汐总排行"),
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
    fn parses_exact_four_rank_commands_only() {
        let q1 = request_from_match(&matched("卡提希娅", "排行", "")).unwrap();
        assert_eq!(q1.character, "卡提希娅");
        assert_eq!(q1.scope, CharacterRankScope::Group);
        assert_eq!(q1.metric, CharacterRankMetric::Damage);

        let q2 = request_from_match(&matched("卡提希娅评分", "排行", "")).unwrap();
        assert_eq!(q2.character, "卡提希娅");
        assert_eq!(q2.scope, CharacterRankScope::Group);
        assert_eq!(q2.metric, CharacterRankMetric::Score);

        let q3 = request_from_match(&matched("卡提希娅", "总排行", "2")).unwrap();
        assert_eq!(q3.character, "卡提希娅");
        assert_eq!(q3.scope, CharacterRankScope::All);
        assert_eq!(q3.metric, CharacterRankMetric::Damage);
        assert_eq!(q3.page, 2);

        let q4 = request_from_match(&matched("卡提希娅评分", "总排行", "第3页")).unwrap();
        assert_eq!(q4.character, "卡提希娅");
        assert_eq!(q4.scope, CharacterRankScope::All);
        assert_eq!(q4.metric, CharacterRankMetric::Score);
        assert_eq!(q4.page, 3);

        assert!(request_from_match(&matched("卡提希娅", "群排行", "")).is_err());
        assert!(request_from_match(&matched("卡提希娅", "排名", "")).is_err());
        assert!(request_from_match(&matched("卡提希娅", "总排名", "")).is_err());
    }
}
