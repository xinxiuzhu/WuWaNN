//! 海墟与深塔截图上传、本地战绩清理指令处理器。

use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, ImageSource, MatchData, TriggerType};

use super::service::{AbyssImportOutcome, AbyssImportServiceHandle};
use crate::{
    database::LocalChallengeKind,
    native_delivery::NativeNotificationTarget,
    utils::error_reply::public_error_message_with_prefix,
};

#[derive(Clone, Copy)]
enum AbyssImportAction {
    ImportSlash,
    ImportTower,
    ImportMatrix,
    DeleteSlash,
    DeleteTower,
    DeleteMatrix,
}

struct AbyssImportHandler {
    service: AbyssImportServiceHandle,
    action: AbyssImportAction,
}

#[async_trait]
impl CommandHandler for AbyssImportHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, _data: MatchData) -> Result<()> {
        let Some(service) = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
        else {
            bot.send("挑战截图识别尚未初始化或已停用。").await?;
            return Ok(());
        };

        let target = NativeNotificationTarget::from_event(event)?;
        let result = match self.action {
            AbyssImportAction::ImportSlash => service.import_slash(bot, event).await,
            AbyssImportAction::ImportTower => service.import_tower(bot, event).await,
            AbyssImportAction::ImportMatrix => service.import_matrix(bot, event).await,
            AbyssImportAction::DeleteSlash => {
                return match service.delete_local(event, LocalChallengeKind::Slash).await {
                    Ok(msg) => {
                        bot.send_native_routed_notify(&target.route, &target.target, msg)
                            .await?;
                        Ok(())
                    }
                    Err(err) => send_error(bot, event, &target, &err).await,
                };
            }
            AbyssImportAction::DeleteTower => {
                return match service.delete_local(event, LocalChallengeKind::Tower).await {
                    Ok(msg) => {
                        bot.send_native_routed_notify(&target.route, &target.target, msg)
                            .await?;
                        Ok(())
                    }
                    Err(err) => send_error(bot, event, &target, &err).await,
                };
            }
            AbyssImportAction::DeleteMatrix => {
                return match service.delete_local(event, LocalChallengeKind::Matrix).await {
                    Ok(msg) => {
                        bot.send_native_routed_notify(&target.route, &target.target, msg)
                            .await?;
                        Ok(())
                    }
                    Err(err) => send_error(bot, event, &target, &err).await,
                };
            }
        };

        match result {
            Ok(AbyssImportOutcome::Rendered { bytes, notice }) => {
                let seg = ImageSource::bytes(bytes).into_native_segment().await?;
                bot.send_native_routed_notify(&target.route, &target.target, vec![seg])
                    .await?;
                if let Some(text) = notice {
                    let _ = bot
                        .send_native_routed_notify(&target.route, &target.target, text)
                        .await;
                }
            }
            Err(err) => {
                send_error(bot, event, &target, &err).await?;
            }
        }
        Ok(())
    }
}

async fn send_error(
    bot: &Bot,
    event: &Event<'_>,
    target: &NativeNotificationTarget,
    err: &anyhow::Error,
) -> Result<()> {
    let msg = public_error_message_with_prefix(err, event.command_prefix()).unwrap_or_else(|| {
        tracing::warn!(%err, "挑战截图识别处理失败");
        "挑战截图识别失败，请确认发送的是完整的游戏内分享图后重试。".to_owned()
    });
    bot.send_native_routed_notify(&target.route, &target.target, msg)
        .await?;
    Ok(())
}

/// 注册国际服海墟、深塔与矩阵截图导入及本地记录删除指令（优先级高于 `overview` 与面板查询）。
///
/// 注：`ww上传无尽`、`ww上传深塔`、`ww上传矩阵` 已由 `overview::command` 在附带图片或引用消息时无缝转交本服务处理。
pub fn commands(service: AbyssImportServiceHandle) -> Vec<Command> {
    let specs: [(&str, &str, &str, &str, AbyssImportAction, bool); 6] = [
        (
            r"^(?:上传(?:海墟|冥歌海墟|冥海|无尽深渊|无尽湍渊|湍渊)|(?:海墟|无尽|冥海|湍渊)上传)(?:\s*(?:\[[^\]]+\]|<[^>]+>))*\s*$",
            "截图上传海墟",
            "ww上传海墟 [附分享图或回复图]",
            "国际服识别游戏内海墟分享图，生成本地战绩卡片并加入本群与 Bot 排行（不上报总榜）",
            AbyssImportAction::ImportSlash,
            false,
        ),
        (
            r"^(?:上传(?:高塔|深渊)|(?:深塔|高塔|深渊)上传)(?:\s*(?:\[[^\]]+\]|<[^>]+>))*\s*$",
            "截图上传深塔",
            "ww上传深塔 [附分享图或回复图]",
            "国际服识别游戏内深塔分享图，生成本地深境区战绩卡片（支持离线识图）",
            AbyssImportAction::ImportTower,
            false,
        ),
        (
            r"^(?:上传(?:奇点|奇点扩张|终焉矩阵)|(?:矩阵|奇点|奇点扩张)上传)(?:\s*(?:\[[^\]]+\]|<[^>]+>))*\s*$",
            "截图上传矩阵",
            "ww上传矩阵 [附1–6张截图或回复图]",
            "国际服识别终焉矩阵奇点扩张多张截图，增量合并队伍并加入本群与 Bot 排行（不上报总榜）",
            AbyssImportAction::ImportMatrix,
            false,
        ),
        (
            r"^删除(?:海墟|无尽|冥海|冥歌海墟|湍渊|无尽湍渊)(?:\s*(?:\[[^\]]+\]|<[^>]+>))*\s*$",
            "删除本地海墟",
            "ww删除海墟",
            "删除当前绑定 UID 通过截图录入的本地海墟记录与本地榜单成绩",
            AbyssImportAction::DeleteSlash,
            true,
        ),
        (
            r"^删除(?:深塔|高塔|深渊)(?:\s*(?:\[[^\]]+\]|<[^>]+>))*\s*$",
            "删除本地深塔",
            "ww删除深塔",
            "删除当前绑定 UID 通过截图录入的本地深塔记录",
            AbyssImportAction::DeleteTower,
            true,
        ),
        (
            r"^删除(?:矩阵|奇点|奇点扩张|终焉矩阵)(?:\s*(?:\[[^\]]+\]|<[^>]+>))*\s*$",
            "删除本地矩阵",
            "ww删除矩阵",
            "删除当前绑定 UID 通过截图录入的本地矩阵记录与本地榜单成绩",
            AbyssImportAction::DeleteMatrix,
            true,
        ),
    ];

    specs
        .into_iter()
        .map(|(pattern, title, usage, description, action, hidden)| {
            let mut cmd = Command::new(
                pattern,
                Arc::new(AbyssImportHandler {
                    service: service.clone(),
                    action,
                }),
            )
            .match_type(TriggerType::Regex)
            .display_name(title)
            .usage(usage)
            .description(description)
            .priority(20);
            if hidden {
                cmd = cmd.hide_from_help();
            }
            cmd
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_abyss_import_and_delete_commands_including_inline_image_tags() {
        let cmds = commands(Arc::new(std::sync::Mutex::new(None)));
        let slash_tr = &cmds[0].to_triggers()[0];
        let tower_tr = &cmds[1].to_triggers()[0];
        let matrix_tr = &cmds[2].to_triggers()[0];
        let del_slash_tr = &cmds[3].to_triggers()[0];
        let del_tower_tr = &cmds[4].to_triggers()[0];
        let del_matrix_tr = &cmds[5].to_triggers()[0];

        for text in ["上传海墟", "上传海墟 [CQ:image,url=abc]", "海墟上传", "无尽上传"] {
            assert!(
                slash_tr
                    .matches(&nuono_plugin_test::private_message(123, text))
                    .is_some(),
                "海墟上传指令应命中：{text}"
            );
        }
        for text in ["上传深渊", "深塔上传 [CQ:image,url=abc]", "高塔上传"] {
            assert!(
                tower_tr
                    .matches(&nuono_plugin_test::private_message(123, text))
                    .is_some(),
                "深塔上传指令应命中：{text}"
            );
        }
        for text in ["上传奇点", "矩阵上传 [CQ:image,url=abc]", "上传终焉矩阵"] {
            assert!(
                matrix_tr
                    .matches(&nuono_plugin_test::private_message(123, text))
                    .is_some(),
                "矩阵上传指令应命中：{text}"
            );
        }
        for text in ["删除海墟", "删除无尽", "删除冥歌海墟"] {
            assert!(
                del_slash_tr
                    .matches(&nuono_plugin_test::private_message(123, text))
                    .is_some(),
                "删除海墟指令应命中：{text}"
            );
        }
        for text in ["删除深塔", "删除高塔", "删除深渊"] {
            assert!(
                del_tower_tr
                    .matches(&nuono_plugin_test::private_message(123, text))
                    .is_some(),
                "删除深塔指令应命中：{text}"
            );
        }
        for text in ["删除矩阵", "删除奇点", "删除终焉矩阵"] {
            assert!(
                del_matrix_tr
                    .matches(&nuono_plugin_test::private_message(123, text))
                    .is_some(),
                "删除矩阵指令应命中：{text}"
            );
        }
        // 不应拦截普通的库街区查询或 overview 原生上传指令
        for text in ["海墟", "上传无尽"] {
            assert!(
                slash_tr
                    .matches(&nuono_plugin_test::private_message(123, text))
                    .is_none(),
                "海墟上传指令不应误命中：{text}"
            );
        }
        for text in ["深塔", "上传深塔"] {
            assert!(
                tower_tr
                    .matches(&nuono_plugin_test::private_message(123, text))
                    .is_none(),
                "深塔上传指令不应误命中：{text}"
            );
        }
        for text in ["矩阵", "上传矩阵"] {
            assert!(
                matrix_tr
                    .matches(&nuono_plugin_test::private_message(123, text))
                    .is_none(),
                "矩阵上传指令不应误命中：{text}"
            );
        }
    }

    #[test]
    fn blocks_cn_uids_and_allows_overseas_uids() {
        use super::super::service::{is_cn_binding, is_cn_uid};
        use crate::database::Binding;

        assert!(is_cn_uid("100123456"));
        assert!(is_cn_uid("119876543"));
        assert!(!is_cn_uid("501234567"));
        assert!(!is_cn_uid("712195079"));
        assert!(!is_cn_uid("801795693"));
        assert!(!is_cn_uid("906205758"));

        let cn_official = Binding {
            owner_user_id: 1,
            game_uid: "100123456".into(),
            server_id: Some("76402e5b20be2c39f095a152090afddc".into()),
            is_default: true,
        };
        let cn_manual = Binding {
            owner_user_id: 1,
            game_uid: "101234567".into(),
            server_id: None,
            is_default: true,
        };
        let overseas = Binding {
            owner_user_id: 1,
            game_uid: "801795693".into(),
            server_id: Some("hmt".into()),
            is_default: true,
        };
        assert!(is_cn_binding(&cn_official));
        assert!(is_cn_binding(&cn_manual));
        assert!(!is_cn_binding(&overseas));
    }
}
