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
        Action::List => {
            format!("{prefix}<角色名>{noun}列表 [页码]（如 {prefix}{example}{noun}列表）")
        }
        Action::Delete => format!("{prefix}删除<角色名>{noun} <序号或短编号>"),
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
            (format!("^删除.+?{noun}\\s*#?[0-9a-fA-F]+"), Action::Delete),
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
    let mut images = Vec::new();
    if let Some(segments) = event.message().and_then(|value| value.as_array()) {
        for segment in segments {
            if matches!(segment["type"].as_str(), Some("image" | "file")) {
                let source = ["url", "file"]
                    .into_iter()
                    .filter_map(|key| segment["data"][key].as_str())
                    .find(|value| !value.trim().is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| anyhow!("图片段缺少来源，请重新发送"))?;
                images.push(source);
            }
        }
    }
    ensure!(
        !images.is_empty() && images.len() <= MAX_UPLOAD_IMAGES,
        "请在同一条上传命令中附上 1–8 张图片，或回复包含图片的消息"
    );
    Ok(images)
}

/// 收集上传图片来源：优先当前消息附带的图片/文件；若无则自动提取被回复消息中的图片。
async fn resolve_upload_sources(
    bot: &Bot,
    route: &nuono_plugin::RuntimeBotRoute,
    event: &Event<'_>,
) -> Result<(Vec<String>, Option<String>)> {
    if let Ok(sources) = image_sources(event) {
        return Ok((sources, event.message_id_str()));
    }

    // 优先读取事件内嵌的被回复消息图片（QQ 官方 / Telegram / Discord 等平台自带）。
    let embedded: Vec<String> = event
        .all_inbound_images()
        .into_iter()
        .map(|img| img.source().trim().to_owned())
        .filter(|src| !src.is_empty())
        .take(MAX_UPLOAD_IMAGES)
        .collect();
    if !embedded.is_empty() {
        return Ok((
            embedded,
            event.reply_id().or_else(|| event.message_id_str()),
        ));
    }

    // OneBot 等平台未在事件中内嵌被回复消息图片时，调用 get_message 反查被回复消息。
    if let Some(reply_id) = event.reply_id()
        && let Ok(nuono_plugin::MessageLookup::Available(msg)) =
            bot.get_message(route, &reply_id).await
    {
        let mut reply_sources = Vec::new();
        for segment in msg.segments {
            if reply_sources.len() >= MAX_UPLOAD_IMAGES {
                break;
            }
            let raw = match segment {
                nuono_plugin::domain::MessageSegment::Image { source, .. }
                | nuono_plugin::domain::MessageSegment::File { source, .. } => {
                    source.as_str().trim().to_owned()
                }
                _ => continue,
            };
            if !raw.is_empty() {
                reply_sources.push(raw);
            }
        }
        if !reply_sources.is_empty() {
            return Ok((reply_sources, Some(reply_id)));
        }
    }

    Err(anyhow!(
        "请在同一条上传命令中附上 1–8 张图片，或直接回复包含图片的消息"
    ))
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
                Action::List => {
                    let tail = text.strip_suffix(&format!("{noun}列表")).or_else(|| {
                        let (left, right) = text.split_once(&format!("{noun}列表"))?;
                        let right = right.trim();
                        if right.is_empty() {
                            Some(left)
                        } else {
                            return None;
                        }
                    });
                    if let Some(character) = tail {
                        Some(character)
                    } else if let Some((left, right)) = text.split_once(&format!("{noun}列表")) {
                        let character = left.trim();
                        let page = right.trim();
                        ensure!(!character.is_empty(), "请提供角色名");
                        return Ok(vec![character.into(), page.into()]);
                    } else {
                        None
                    }
                }
                Action::DeleteAll => text
                    .strip_prefix("删除全部")
                    .and_then(|s| s.strip_suffix(noun)),
                Action::Delete => {
                    let (character, id) = text
                        .strip_prefix("删除")
                        .and_then(|s| s.split_once(noun))
                        .ok_or_else(|| {
                            anyhow!("用法：{prefix}删除<角色名>{noun} <序号或短编号>")
                        })?;
                    let character = character.trim();
                    let id = id.trim();
                    ensure!(!character.is_empty(), "请提供角色名");
                    ensure!(!id.is_empty(), "请提供要删除的图片序号或短编号");
                    return Ok(vec![character.into(), id.into()]);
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
        // 男漂/女漂全属性通用图库池优先直达，无需指定元素或背角色 ID。
        if let Some(pool_id) = crate::artwork::parse_traveler_pool_query(query) {
            return Ok(i64::from(pool_id));
        }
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
        if let Some(pool_id) = crate::artwork::parse_traveler_pool_query(query) {
            return Ok(i64::from(pool_id));
        }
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
        if ids.len() > 1
            && ids
                .iter()
                .all(|&id| crate::artwork::traveler_gender_for_role(id).is_some())
        {
            return Err(crate::utils::error_reply::user_error(
                "漂泊者请指定性别：日常推荐全属性通用的「女漂 / 男漂」（上传一次全元素生效）；如需单独覆盖某元素请写「女暗主 / 男风主」等。",
            ));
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
                    "用法：{prefix}<角色名>{noun}列表 [页码]，例如：{prefix}{example}{noun}列表"
                ),
                Action::Delete => format!(
                    "用法：{prefix}删除<角色名>{noun} <序号或短编号>，例如：{prefix}删除{example}{noun} 1"
                ),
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
                let route = event
                    .route()
                    .ok_or_else(|| anyhow!("当前消息环境异常，请稍后再试"))?;
                let (sources, source_message_id) =
                    resolve_upload_sources(bot, &route, event).await?;
                let actor = service.actor_for_event(event).await?;
                let progress = service
                    .upload(
                        bot.clone(),
                        route,
                        source_message_id,
                        self.kind,
                        character_id.unwrap(),
                        sources,
                        Some(actor),
                    )
                    .await?;
                let mut text = format!("已上传 {} 张{noun}。", progress.artworks.len());
                if !progress.failed_images.is_empty() {
                    text.push_str(&format!(
                        "\n第 {} 张未保存成功，请重试（支持 PNG/JPEG/WebP/GIF，单张不超过 15 MiB，大图会自动缩放压缩）。",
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
                const PAGE_SIZE: usize = 12;
                let id = character_id.unwrap();
                let page = match args.get(1) {
                    Some(raw) => raw
                        .trim()
                        .parse::<usize>()
                        .ok()
                        .filter(|&n| n >= 1)
                        .ok_or_else(|| {
                            anyhow!("页码请填写正整数，例如：{prefix}{example}{noun}列表 2")
                        })?,
                    None => 1,
                };
                let (total, current_page, total_pages, records) =
                    service.list_page(self.kind, id, page, PAGE_SIZE).await?;
                if total == 0 || records.is_empty() {
                    let (name, _) = service.character_meta(id);
                    bot.send(format!(
                        "{name} 还没有共享{noun}，可发送 {prefix}上传{name}{noun}（或回复图片）上传。"
                    ))
                    .await?;
                    return Ok(());
                }
                let card = service
                    .render_gallery(
                        self.kind,
                        id,
                        prefix,
                        current_page,
                        total_pages,
                        total,
                        PAGE_SIZE,
                        &records,
                    )
                    .await?;
                bot.send_image(card).await?;
            }
            Action::Delete => {
                let id = character_id.unwrap();
                let (name, _) = service.character_meta(id);
                let deleted = service.delete(self.kind, id, &args[1]).await?;
                bot.send(if deleted {
                    format!("已删除 {name} 的该张共享{noun}。")
                } else {
                    format!("未找到 {name} 对应的共享{noun}（可能已删除），可先发 {prefix}{name}{noun}列表 查看编号。")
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
                .contains("女漂 / 男漂")
        );
        assert_eq!(
            GalleryHandler::select_character("女漂", &[]).unwrap(),
            i64::from(crate::artwork::TRAVELER_FEMALE_POOL_ID)
        );
        assert_eq!(
            GalleryHandler::select_character("男漂", &[]).unwrap(),
            i64::from(crate::artwork::TRAVELER_MALE_POOL_ID)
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
