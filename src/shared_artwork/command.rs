use std::sync::{Arc, Mutex};

use anyhow::Result;
use nuono_plugin::{CommandHandler, prelude::*};

use super::{SharedArtworkService, service::MAX_UPLOAD_IMAGES};
use crate::{
    database::ArtworkKind,
    utils::error_reply::{reply_text_with_prefix, user_anyhow as anyhow, user_ensure as ensure},
};

pub type SharedArtworkHandle = Arc<Mutex<Option<Arc<SharedArtworkService>>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Upload,
    List,
    Delete,
    DeleteAll,
    Compress,
}

struct GalleryHandler {
    service: SharedArtworkHandle,
    kind: ArtworkKind,
    action: Action,
    legacy: bool,
}

fn label(kind: ArtworkKind) -> &'static str {
    match kind {
        ArtworkKind::Panel => "面板图",
        ArtworkKind::Stamina => "体力图",
    }
}

fn command_name(kind: ArtworkKind, action: Action) -> String {
    let noun = label(kind);
    match action {
        Action::Upload => format!("上传{noun}"),
        Action::List => format!("{noun}列表"),
        Action::Delete => format!("删除{noun}"),
        Action::DeleteAll => format!("删除全部{noun}"),
        Action::Compress => format!("压缩{noun}"),
    }
}

fn example_character(kind: ArtworkKind) -> &'static str {
    match kind {
        ArtworkKind::Panel => "爱弥斯",
        ArtworkKind::Stamina => "守岸人",
    }
}

fn usage_text(kind: ArtworkKind, action: Action, prefix: &str) -> String {
    let noun = label(kind);
    let example = example_character(kind);
    match action {
        Action::Upload => format!("{prefix}上传<角色名>{noun}（如 {prefix}上传{example}{noun}）"),
        Action::List => format!("{prefix}<角色名>{noun}列表（如 {prefix}{example}{noun}列表）"),
        Action::Delete => format!("{prefix}删除<角色名>{noun}<编号>"),
        Action::DeleteAll => format!("{prefix}删除全部<角色名>{noun}"),
        Action::Compress => format!("{prefix}压缩{noun} [角色名/全部]"),
    }
}

pub fn commands(service: SharedArtworkHandle) -> Vec<Command> {
    let mut commands = Vec::new();
    for kind in [ArtworkKind::Panel, ArtworkKind::Stamina] {
        let noun = label(kind);
        for action in [
            Action::Upload,
            Action::List,
            Action::Delete,
            Action::DeleteAll,
            Action::Compress,
        ] {
            let name = command_name(kind, action);
            commands.push(
                Command::new(
                    &name,
                    Arc::new(GalleryHandler {
                        service: service.clone(),
                        kind,
                        action,
                        legacy: false,
                    }),
                )
                .permission(PermissionLevel::BotAdmin)
                .match_type(TriggerType::Prefix)
                .usage(usage_text(kind, action, "ww"))
                .description(format!("按角色管理共享{noun}，仅管理员可用"))
                .priority(20),
            );
        }
        for (pattern, action) in [
            (format!("^上传.+?{noun}"), Action::Upload),
            (format!("^.+?{noun}列表(?:\\s|$)"), Action::List),
            (format!("^删除.+?{noun}[0-9a-f]"), Action::Delete),
            (format!("^删除全部.+?{noun}(?:\\s|$)"), Action::DeleteAll),
        ] {
            commands.push(
                Command::new(
                    pattern,
                    Arc::new(GalleryHandler {
                        service: service.clone(),
                        kind,
                        action,
                        legacy: true,
                    }),
                )
                .permission(PermissionLevel::BotAdmin)
                .match_type(TriggerType::Regex)
                .usage(usage_text(kind, action, "ww"))
                .description(format!("按角色管理共享{noun}，仅管理员可用"))
                .hide_from_help()
                .priority(15),
            );
        }
    }
    commands
}

fn message_text(event: &Event<'_>) -> String {
    if let Some(segments) = event.message().and_then(|value| value.as_array()) {
        return segments
            .iter()
            .filter(|segment| segment["type"] == "text")
            .filter_map(|segment| segment["data"]["text"].as_str())
            .collect();
    }
    event.text().to_owned()
}

fn image_sources(event: &Event<'_>) -> Result<Vec<String>> {
    let segments = event
        .message()
        .and_then(|value| value.as_array())
        .ok_or_else(|| anyhow!("请在同一条上传命令中附上图片"))?;
    let images = segments
        .iter()
        .filter(|segment| matches!(segment["type"].as_str(), Some("image" | "file")))
        .map(|segment| {
            ["url", "file"]
                .into_iter()
                .filter_map(|key| segment["data"][key].as_str())
                .find(|value| !value.trim().is_empty())
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("图片段缺少来源，请重新发送"))
        })
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        !images.is_empty() && images.len() <= MAX_UPLOAD_IMAGES,
        "请在同一条上传命令中附上 1–8 张图片"
    );
    Ok(images)
}

impl GalleryHandler {
    fn arguments(&self, event: &Event<'_>) -> Result<Vec<String>> {
        // Native adapters project images as placeholders in raw_message. Parse only Text segments.
        let text = message_text(event);
        let text = text.trim();
        let prefix = event.command_prefix();
        let text = text
            .get(..prefix.len())
            .filter(|start| start.eq_ignore_ascii_case(prefix))
            .and_then(|_| text.get(prefix.len()..))
            .ok_or_else(|| anyhow!("指令格式不正确，请重试。"))?
            .trim();
        let args = if self.legacy {
            let noun = label(self.kind);
            match self.action {
                Action::Upload => text.strip_prefix("上传").and_then(|s| s.strip_suffix(noun)),
                Action::List => text.strip_suffix(&format!("{noun}列表")),
                Action::DeleteAll => text
                    .strip_prefix("删除全部")
                    .and_then(|s| s.strip_suffix(noun)),
                Action::Delete => {
                    let (character, id) = text
                        .strip_prefix("删除")
                        .and_then(|s| s.split_once(noun))
                        .ok_or_else(|| anyhow!("用法：ww删除<角色名>{noun}<编号>"))?;
                    ensure!(!character.trim().is_empty(), "请提供角色名");
                    return Ok(vec![character.trim().into(), id.trim().into()]);
                }
                Action::Compress => None,
            }
            .ok_or_else(|| anyhow!("图库命令格式无效，请将图片与上传命令放在同一条消息中"))?
        } else {
            text.strip_prefix(&command_name(self.kind, self.action))
                .ok_or_else(|| anyhow!("图库命令格式无效"))?
        };
        Ok(args.split_whitespace().map(str::to_owned).collect())
    }

    async fn character(service: &SharedArtworkService, query: &str) -> Result<i64> {
        // Numeric future character IDs remain usable before the static catalog updates.
        let male = query.contains('男');
        let female = query.contains('女');
        let normalized = query.replace(['男', '女'], "");
        let normalized = normalized.trim().trim_matches('·');
        let ids = match service.resolve_character(query).await {
            Ok(ids) => ids,
            Err(_) if male || female => {
                ensure!(!(male && female), "请只指定一种漂泊者性别");
                service.resolve_character(normalized).await?
            }
            Err(error) => return Err(error),
        };
        Self::select_character(query, &ids)
    }

    fn select_character(query: &str, ids: &[u32]) -> Result<i64> {
        let male = query.contains('男');
        let female = query.contains('女');
        if ids.len() > 1 && (male || female) {
            ensure!(!(male && female), "请只指定一种漂泊者性别");
            // Preserve the legacy SPECIAL_CHAR_ID mapping; Havoc cannot use odd/even IDs.
            let pair = match ids {
                [1501, 1502] => Some((1501, 1502)),
                [1604, 1605] => Some((1605, 1604)),
                [1406, 1408] => Some((1406, 1408)),
                [1309, 1310] => Some((1309, 1310)),
                _ => None,
            };
            if let Some((male_id, female_id)) = pair {
                return Ok(if male { male_id } else { female_id });
            }
        }
        ensure!(
            ids.len() == 1,
            "角色有多个形态，请使用角色 ID：{}",
            ids.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("、")
        );
        Ok(i64::from(ids[0]))
    }

    async fn execute(
        &self,
        bot: &Bot,
        event: &Event<'_>,
        service: &SharedArtworkService,
    ) -> Result<()> {
        let args = self.arguments(event)?;
        let valid = match self.action {
            Action::Upload | Action::DeleteAll => args.len() == 1,
            Action::List => matches!(args.len(), 1 | 2),
            Action::Delete => args.len() == 2,
            Action::Compress => args.len() <= 2,
        };
        let noun = label(self.kind);
        let example = example_character(self.kind);
        let prefix = event.command_prefix();
        ensure!(
            valid,
            "{}",
            match self.action {
                Action::Upload => format!(
                    "请指定角色并在同一条消息中附 1–8 张图片，例如：{prefix}上传{example}{noun}"
                ),
                Action::List => format!(
                    "用法：{prefix}<角色名>{noun}列表 [翻页编号]，例如：{prefix}{example}{noun}列表"
                ),
                Action::Delete => format!("用法：{prefix}删除<角色名>{noun}<编号>"),
                Action::DeleteAll => format!(
                    "用法：{prefix}删除全部<角色名>{noun}，例如：{prefix}删除全部{example}{noun}"
                ),
                Action::Compress => format!("用法：{prefix}压缩{noun} [角色名/全部] [翻页编号]"),
            }
        );
        let character_id =
            if self.action == Action::Compress && (args.is_empty() || args[0] == "全部") {
                None
            } else {
                Some(Self::character(service, &args[0]).await?)
            };
        let noun = label(self.kind);
        match self.action {
            Action::Upload => {
                let sources = image_sources(event)?;
                let route = event
                    .route()
                    .ok_or_else(|| anyhow!("当前消息环境异常，请稍后再试"))?;
                let actor = service.actor_for_event(event).await?;
                let progress = service
                    .upload(
                        bot.clone(),
                        route,
                        event.message_id_str(),
                        self.kind,
                        character_id.unwrap(),
                        sources,
                        Some(actor),
                    )
                    .await?;
                let mut text = format!("已上传 {} 张{noun}。", progress.artworks.len());
                if !progress.failed_images.is_empty() {
                    text.push_str(&format!(
                        "\n第 {} 张未保存成功，请重试（支持 PNG/JPEG/WebP/GIF，不超过 8 MiB 且边长不超过 4096）。",
                        progress
                            .failed_images
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join("、")
                    ));
                }
                bot.send(text).await?;
            }
            Action::List => {
                let id = character_id.unwrap();
                let (total, records) = service
                    .list(self.kind, id, args.get(1).map(String::as_str))
                    .await?;
                bot.send(format!(
                    "角色 {id} 的共享{noun}：共 {total} 张，本页最多显示 5 张。"
                ))
                .await?;
                let next = (records.len() > 5).then(|| records[4].id.clone());
                for record in records.into_iter().take(5) {
                    bot.send(format!(
                        "编号：{}\n{}×{}，{} 字节",
                        record.id, record.blob.width, record.blob.height, record.blob.bytes
                    ))
                    .await?;
                    match service.thumbnail(&record).await {
                        Ok(png) => bot.send_image(png).await?,
                        Err(_) => {
                            bot.send("该图片资产无法读取，可按编号删除后重新上传。")
                                .await?;
                        }
                    };
                }
                if let Some(next) = next {
                    bot.send(format!("下一页：ww{noun}列表 {id} {next}"))
                        .await?;
                }
            }
            Action::Delete => {
                let deleted = service
                    .delete(self.kind, character_id.unwrap(), &args[1])
                    .await?;
                bot.send(if deleted {
                    "已删除该共享图片"
                } else {
                    "图片不存在或已删除"
                })
                .await?;
            }
            Action::DeleteAll => {
                let count = service.delete_all(self.kind, character_id.unwrap()).await?;
                bot.send(format!(
                    "已删除 {count} 张共享{noun}。可手动重新上传恢复指定图片。"
                ))
                .await?;
            }
            Action::Compress => {
                bot.send("正在分批无损压缩共享图片…").await?;
                let progress = service
                    .compress(self.kind, character_id, args.get(1).cloned())
                    .await?;
                let mut text = format!(
                    "本批处理 {} 张：压缩 {} 张，原样保留 {} 张，因删除或修改跳过 {} 张，失败 {} 张；节省 {} 字节。图片编号保持不变。",
                    progress.processed,
                    progress.compressed,
                    progress.unchanged,
                    progress.stale,
                    progress.failed,
                    progress.saved_bytes
                );
                if let Some(next) = progress.next_cursor {
                    text.push_str(&format!(
                        "\n继续：ww压缩{noun} {} {next}",
                        character_id.map_or_else(|| "全部".into(), |id| id.to_string())
                    ));
                }
                bot.send(text).await?;
            }
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler for GalleryHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, _data: MatchData) -> Result<()> {
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let Some(service) = service else {
            bot.send("共享图库尚未初始化").await?;
            return Ok(());
        };
        if let Err(error) = self.execute(bot, event, &service).await {
            bot.send(reply_text_with_prefix(
                &error,
                event.command_prefix(),
                "图库操作失败，请先查看当前图片列表后再试。",
            ))
            .await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_text_segments_without_native_image_or_file_placeholders() {
        for (source, prefix, typed_prefix) in [
            ("file_id:telegram-native", "ww", "WW"),
            ("image_key:feishu-native", "自定义", "自定义"),
        ] {
            let raw = json!({"raw_message":format!("{typed_prefix}上传今汐面板图[图片][文件:a.png]"), "message":[
                {"type":"text","data":{"text":format!("{typed_prefix}上传今汐面板图")}},
                {"type":"image","data":{"file":source}},
                {"type":"file","data":{"file":"https://example.test/a.png","name":"a.png"}}
            ]});
            let event =
                Event::new(&raw).with_command_context(prefix, "上传今汐面板图[图片][文件:a.png]");
            let handler = GalleryHandler {
                service: Arc::new(Mutex::new(None)),
                kind: ArtworkKind::Panel,
                action: Action::Upload,
                legacy: true,
            };
            assert_eq!(handler.arguments(&event).unwrap(), ["今汐"]);
            assert_eq!(
                image_sources(&event).unwrap(),
                [source, "https://example.test/a.png"]
            );
        }
    }

    #[test]
    fn trailing_text_and_malformed_delete_are_not_silently_accepted() {
        let handler = GalleryHandler {
            service: Arc::new(Mutex::new(None)),
            kind: ArtworkKind::Panel,
            action: Action::Upload,
            legacy: true,
        };
        let raw = json!({"raw_message":"ww上传今汐面板图 然后乱写"});
        let error = handler
            .arguments(&Event::new(&raw).with_command_context("ww", "上传今汐面板图 然后乱写"))
            .unwrap_err();
        assert_eq!(
            reply_text_with_prefix(&error, "ww", "图库任务未完成"),
            "图库命令格式无效，请将图片与上传命令放在同一条消息中"
        );
        let error = GalleryHandler::select_character("漂泊者", &[1501, 1502]).unwrap_err();
        assert!(
            reply_text_with_prefix(&error, "ww", "图库任务未完成")
                .starts_with("角色有多个形态，请使用角色 ID：")
        );
        assert_eq!(
            reply_text_with_prefix(
                &anyhow::anyhow!("transport token=private-token"),
                "ww",
                "图库任务未完成",
            ),
            "图库任务未完成"
        );
        assert_eq!(
            GalleryHandler::select_character("1501", &[1501]).unwrap(),
            1501
        );
        for command in commands(Arc::new(Mutex::new(None))) {
            assert_eq!(command.permission, PermissionLevel::BotAdmin);
        }
    }

    #[test]
    fn legacy_upload_trigger_matches_adjacent_native_media_placeholder() {
        let raw = json!({"time":0,"self_id":1,"post_type":"message","message_type":"private",
            "sub_type":"friend","message_id":1,"user_id":1,"font":0,
            "sender":{"user_id":1,"nickname":"fixture"},
            "message":"上传今汐面板图[图片]","raw_message":"上传今汐面板图[图片]"});
        let message = nuono_plugin::onebot::parse_message(&raw.to_string()).unwrap();
        let commands = commands(Arc::new(Mutex::new(None)));
        let command = commands
            .iter()
            .find(|command| command.name == "^上传.+?面板图")
            .unwrap();
        assert!(command.to_triggers()[0].matches(&message).is_some());

        let raw = json!({"time":0,"self_id":1,"post_type":"message","message_type":"private",
            "sub_type":"friend","message_id":1,"user_id":1,"font":0,
            "sender":{"user_id":1,"nickname":"fixture"},
            "message":"上传守岸人体力图[图片]","raw_message":"上传守岸人体力图[图片]"});
        let stamina_message = nuono_plugin::onebot::parse_message(&raw.to_string()).unwrap();
        let stamina_command = commands
            .iter()
            .find(|command| command.name == "^上传.+?体力图")
            .unwrap();
        assert!(
            stamina_command.to_triggers()[0]
                .matches(&stamina_message)
                .is_some()
        );

        let stamina_raw = json!({"raw_message":"ww上传守岸人体力图[图片]", "message":[
            {"type":"text","data":{"text":"ww上传守岸人体力图"}},
            {"type":"image","data":{"url":"https://example.test/shorekeeper.png"}}
        ]});
        let stamina_event =
            Event::new(&stamina_raw).with_command_context("ww", "上传守岸人体力图[图片]");
        let stamina_handler = GalleryHandler {
            service: Arc::new(Mutex::new(None)),
            kind: ArtworkKind::Stamina,
            action: Action::Upload,
            legacy: true,
        };
        assert_eq!(
            stamina_handler.arguments(&stamina_event).unwrap(),
            ["守岸人"]
        );
        assert_eq!(
            image_sources(&stamina_event).unwrap(),
            ["https://example.test/shorekeeper.png"]
        );
    }

    #[test]
    fn gendered_traveler_aliases_preserve_legacy_element_and_gender_ids() {
        for (query, id) in [
            ("男光主", 1501),
            ("光主女", 1502),
            ("男暗主", 1605),
            ("女暗主", 1604),
            ("男风主", 1406),
            ("女风主", 1408),
            ("男雷主", 1309),
            ("女雷主", 1310),
            ("漂泊者·湮灭·男", 1605),
        ] {
            assert_eq!(
                GalleryHandler::select_character(
                    query,
                    &crate::catalog::Catalog::bundled()
                        .unwrap()
                        .resolve_character(&query.replace(['男', '女'], ""))
                        .unwrap()
                )
                .unwrap(),
                id,
                "{query}"
            );
        }
        assert!(GalleryHandler::select_character("光主", &[1501, 1502]).is_err());
        assert!(GalleryHandler::select_character("男女光主", &[1501, 1502]).is_err());
        assert_eq!(
            GalleryHandler::select_character("今汐", &[1304]).unwrap(),
            1304
        );
    }
}
