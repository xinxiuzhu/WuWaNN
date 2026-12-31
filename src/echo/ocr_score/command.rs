//! 声骸截图 OCR 评分指令：`ww<角色>评分`、`ww<角色>[1/3/4]c`。

use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, ImageSource, MatchData, TriggerType};

use super::service::EchoOcrScoreServiceHandle;
use crate::{
    native_delivery::NativeNotificationTarget, utils::error_reply::reply_text_with_prefix,
};

/// 匹配 `ww今汐评分`、`ww今汐6链评分`、`ww今汐4c`、`ww长离2链3c评分`、`ww暗主1C`（允许同条消息后附图片占位符）。
const ECHO_OCR_SCORE_PATTERN: &str = r"^(?P<char>[^\s\[\]]+?)\s*(?:(?P<chain>[0-6])链\s*)?(?:(?P<cost>[134])[cC](?:评分)?|评分)(?:\s*(?:\[[^\]]+\]|<[^>]+>))*\s*$";

struct EchoOcrScoreHandler {
    service: EchoOcrScoreServiceHandle,
}

#[async_trait]
impl CommandHandler for EchoOcrScoreHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let char_query = data
            .regex_named_groups
            .get("char")
            .map(String::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        let chain_hint = data
            .regex_named_groups
            .get("chain")
            .and_then(|v| v.parse::<u8>().ok())
            .filter(|c| *c <= 6);
        let cost_hint = data
            .regex_named_groups
            .get("cost")
            .and_then(|v| v.parse::<u8>().ok())
            .filter(|c| matches!(c, 1 | 3 | 4));

        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let Some(service) = service else {
            bot.send("声骸识图评分服务暂未就绪，请稍后再试。").await?;
            return Ok(());
        };

        let target = NativeNotificationTarget::from_event(event)?;
        match service
            .score_from_event(bot, event, &char_query, chain_hint, cost_hint)
            .await
        {
            Ok(bytes) => {
                let seg = ImageSource::bytes(bytes).into_native_segment().await?;
                bot.send_native_routed_notify(&target.route, &target.target, vec![seg])
                    .await?;
            }
            Err(error) => {
                let text = reply_text_with_prefix(
                    &error,
                    event.command_prefix(),
                    "声骸识图评分未完成，请稍后重试。",
                );
                bot.send_native_routed_notify(&target.route, &target.target, text)
                    .await?;
            }
        }
        Ok(())
    }
}

pub fn commands(service: EchoOcrScoreServiceHandle) -> Vec<Command> {
    vec![
        Command::new(
            ECHO_OCR_SCORE_PATTERN,
            Arc::new(EchoOcrScoreHandler { service }),
        )
        .match_type(TriggerType::Regex)
        .display_name("声骸识图评分")
        .description("发声骸截图或回复带图消息，自动识别 Cost 与词条并按角色权重评分")
        .usage("ww今汐评分 / ww长离3c [附图]")
        .priority(15)
        .block(true),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_echo_ocr_score_triggers_without_colliding_with_ranks() {
        let cmds = commands(Arc::new(std::sync::Mutex::new(None)));
        let trigger = &cmds[0].to_triggers()[0];

        for (input, expected_char, expected_chain, expected_cost) in [
            ("今汐评分", "今汐", None, None),
            ("今汐评分[图片]", "今汐", None, None),
            ("今汐6链评分", "今汐", Some("6"), None),
            ("今汐4c", "今汐", None, Some("4")),
            ("长离3C[图片]", "长离", None, Some("3")),
            ("长离2链3c", "长离", Some("2"), Some("3")),
            ("暗主1c评分", "暗主", None, Some("1")),
            ("卡卡罗 3c", "卡卡罗", None, Some("3")),
        ] {
            let data = trigger
                .matches(&nuono_plugin_test::private_message(123, input))
                .unwrap_or_else(|| panic!("应命中声骸识图评分：{input}"));
            assert_eq!(data.named("char"), Some(expected_char));
            assert_eq!(data.named("chain"), expected_chain);
            assert_eq!(data.named("cost"), expected_cost);
        }

        for excluded in [
            "卡提希娅评分排行",
            "卡提希娅评分总排行",
            "评分配置",
            "今汐面板",
            "今汐权重",
        ] {
            assert!(
                trigger
                    .matches(&nuono_plugin_test::private_message(123, excluded))
                    .is_none(),
                "不应误命中其他指令：{excluded}"
            );
        }
    }
}
