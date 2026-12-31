use super::*;
use nuono_plugin::{
    LocaleContext, LocaleSource,
    onebot::{Message, MessageSegment},
};
use nuono_plugin_test::{TestBot, platform_private_event, private_message};
use serde_json::json;

fn image_event(text: &str, raw_text: &str) -> Value {
    let mut raw = platform_private_event(
        "discord",
        "bot:wuwa",
        "user:alice",
        "message:card",
        raw_text,
    );
    raw["message"] = json!([
        {"type":"text","data":{"text":text}},
        {"type":"image","data":{"file":"https://example.invalid/card.png"}},
    ]);
    raw
}

#[test]
fn bilingual_command_parser_preserves_multiword_arguments_and_ascii_case() {
    for (input, action, args) in [
        ("分析", Action::Import, ""),
        ("分析 lang=zh-Hant", Action::Import, "lang=zh-Hant"),
        ("导入配装 lang=ko", Action::Import, "lang=ko"),
        ("AnALYZe lang=en", Action::Import, "lang=en"),
        ("ImPoRt lang=ja", Action::Import, "lang=ja"),
        ("配装 Xiangli Yao", Action::View, "Xiangli Yao"),
        (
            "IMPORTED Xiangli Yao server=asia uid=123456789",
            Action::View,
            "Xiangli Yao server=asia uid=123456789",
        ),
        (
            "edit a@1 weapon Unflickering Valor",
            Action::Edit,
            "a@1 weapon Unflickering Valor",
        ),
        (
            "配装修正 a@1 echo1.sub Crit. Rate=8.7%;ATK=40",
            Action::Edit,
            "a@1 echo1.sub Crit. Rate=8.7%;ATK=40",
        ),
        ("review a@1", Action::Review, "a@1"),
        ("配装复核 saved-id", Action::Revise, "saved-id"),
        ("confirm a@1 asia", Action::Confirm, "a@1 asia"),
        ("IMPORTS", Action::List, ""),
        ("import-help", Action::Help, ""),
        ("配装评分 布蘭特", Action::Score, "布蘭特"),
    ] {
        assert_eq!(
            parse_command(input).unwrap(),
            (action, args.to_owned()),
            "{input}"
        );
    }
    for input in [
        "",
        "analyzeevil",
        "importedness",
        "importsX",
        "分析失敗",
        "配装核对x",
        "ww analyze",
        "analyze[图片]",
    ] {
        assert!(
            parse_command(input).is_err(),
            "unexpectedly valid command: {input}"
        );
    }
}

#[test]
fn request_language_validation_is_independent_of_event_reply_locale() {
    for language in ["auto", "zh-CN", "zh-Hant", "en", "ja", "ko"] {
        let text = format!("WW AnALYZe lang={language}");
        let raw = image_event(&text, &format!("{text}[图片]"));
        let event = Event::new(&raw)
            .with_command_context("ww", "AnALYZe [图片]")
            .with_locale_context(LocaleContext {
                locale: Locale::Ja,
                source: LocaleSource::User,
            });
        let (_, args) = parse_command(&command_text(&event).unwrap()).unwrap();
        let selected = args.strip_prefix("lang=").unwrap();
        assert!(config::settings(&json!({}), Some(selected)).is_ok());
        assert_eq!(event.locale(), Locale::Ja);
        assert_eq!(event.user_id_str().as_deref(), Some("user:alice"));
    }
    for language in ["de", "unknown", "en lang=ko", "en server=asia"] {
        assert!(
            config::settings(&json!({}), Some(language)).is_err(),
            "{language}"
        );
    }
}

#[test]
fn text_segment_extraction_removes_media_placeholders_and_keeps_source_event() {
    for (prefix, text, raw_text, expected) in [
        ("ww", "ww分析", "ww分析[图片]", "分析"),
        (
            "ww",
            "WW analyze lang=en",
            "WW analyze lang=en[图片]",
            "analyze lang=en",
        ),
        (
            "鸣潮/",
            "鸣潮/分析 lang=zh-Hant",
            "鸣潮/分析 lang=zh-Hant[image]",
            "分析 lang=zh-Hant",
        ),
        (
            "",
            "analyze lang=ko",
            "analyze lang=ko[图片]",
            "analyze lang=ko",
        ),
    ] {
        let raw = image_event(text, raw_text);
        let original = raw.clone();
        let event = Event::new(&raw)
            .with_command_context(prefix, "host body with a media placeholder")
            .with_locale_context(LocaleContext {
                locale: Locale::Ko,
                source: LocaleSource::User,
            });
        assert_eq!(command_text(&event).unwrap(), expected);
        assert_eq!(
            image_source(&event).unwrap().as_deref(),
            Some("https://example.invalid/card.png")
        );
        assert_eq!(event.locale(), Locale::Ko);
        assert_eq!(event.text(), raw_text);
        assert_eq!(raw, original);
    }
    let raw = image_event("other analyze", "other analyze[图片]");
    assert!(command_text(&Event::new(&raw).with_command_context("ww", "analyze")).is_err());
}

#[tokio::test]
async fn attached_image_commands_match_real_registered_triggers_and_reach_event_handler() {
    for (name, full_text, body, locale) in [
        ("分析", "ww分析", "分析", Locale::ZhCn),
        ("analyze", "ww analyze", "analyze", Locale::En),
    ] {
        let command = commands(Arc::new(Mutex::new(None)))
            .into_iter()
            .find(|c| c.name == name)
            .unwrap();
        let trigger = command.to_triggers().remove(0);
        let mut projected = private_message(100, &format!("{body}[图片]"));
        let segments: Vec<MessageSegment> = serde_json::from_value(json!([
            {"type":"text","data":{"text":body}},
            {"type":"image","data":{"file":"https://example.invalid/card.png"}},
        ]))
        .unwrap();
        match &mut projected {
            Message::PrivateMessage(message) => message.message = segments,
            _ => unreachable!(),
        }
        let matched = trigger
            .matches(&projected)
            .expect("host-stripped command plus image must reach the import handler");
        let raw = image_event(full_text, &format!("{full_text}[图片]"));
        let business = format!("{body}[图片]");
        let event = Event::new(&raw)
            .with_command_context("ww", &business)
            .with_locale_context(LocaleContext {
                locale,
                source: LocaleSource::User,
            });
        let test = TestBot::new().in_private(100);
        trigger
            .handler
            .handle(test.bot(), &event, matched)
            .await
            .unwrap();
        let sent = test.sent_texts().join("\n");
        assert!(sent.contains("WuWaNN is not loaded"));
        assert_eq!(
            test.actions().len(),
            1,
            "unloaded handler must not make any OCR or download request"
        );
    }
}

#[test]
fn import_trigger_cannot_bypass_other_commands_independent_switches() {
    let registered = commands(Arc::new(Mutex::new(None)));
    let import = registered
        .iter()
        .find(|c| c.name == "import")
        .unwrap()
        .to_triggers()
        .remove(0);
    for body in ["imports", "imported Brant", "import-help", "importevil"] {
        assert!(
            import.matches(&private_message(100, body)).is_none(),
            "import must not claim {body}"
        );
    }
    assert!(
        import
            .matches(&private_message(100, "import [图片]"))
            .is_some()
    );
    for name in ["analyze", "分析"] {
        let trigger = registered
            .iter()
            .find(|c| c.name == name)
            .unwrap()
            .to_triggers()
            .remove(0);
        let body = format!("{name}evil[图片]");
        assert!(trigger.matches(&private_message(100, &body)).is_some());
        let text = format!("ww {name}evil");
        let raw = image_event(&text, &format!("{text}[图片]"));
        let event = Event::new(&raw).with_command_context("ww", &body);
        assert!(
            parse_command(&command_text(&event).unwrap()).is_err(),
            "invalid prefix suffix must be rejected before importing"
        );
    }
}

#[test]
fn only_one_well_formed_attachment_is_accepted() {
    let mut raw = image_event("ww分析", "ww分析[图片]");
    raw["message"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"image","data":{"url":"https://example.invalid/second.png"}}));
    assert!(image_source(&Event::new(&raw)).is_err());
    raw["message"] = json!([{"type":"image","data":{}}]);
    assert!(image_source(&Event::new(&raw)).is_err());
    raw["message"] = json!([{"type":"text","data":{"text":"ww分析"}}]);
    assert!(image_source(&Event::new(&raw)).unwrap().is_none());
}

#[test]
fn review_revision_tokens_reject_missing_or_invalid_versions() {
    const ID: &str = "61dc091e-4d8c-4381-82c9-76b73bedc8bb";
    assert_eq!(token(&format!("{ID}@3")).unwrap(), (ID, 3));
    for text in [
        ID.to_owned(),
        format!("{ID}@0"),
        format!("{ID}@-1"),
        format!("{ID}@abc"),
        "other@1".into(),
    ] {
        assert!(token(&text).is_err(), "{text}");
    }
}
