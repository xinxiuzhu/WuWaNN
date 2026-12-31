//! Shared native login events, with no database or network dependency.
use chrono::Utc;
use nuono_plugin::{
    RuntimeBotRoute,
    domain::{
        BotIdentity, ConversationRef, DomainEvent, DomainEventKind, DomainMessage, IdentityKind,
        IdentityRef, IdentityScheme, Platform,
    },
};
use nuono_plugin_test::{platform_group_event, platform_private_event};
use serde_json::{Value, json};

fn identity(
    platform: Platform,
    kind: IdentityKind,
    scheme: IdentityScheme,
    value: &str,
    namespace: Option<&str>,
) -> IdentityRef {
    IdentityRef::new(platform, kind, scheme, value, namespace).unwrap()
}

fn login_event(
    route: RuntimeBotRoute,
    actor: IdentityRef,
    conversation: ConversationRef,
) -> (Value, DomainEvent) {
    let private = matches!(conversation, ConversationRef::Direct { .. });
    let mut raw = if private {
        platform_private_event(
            &route.platform,
            &route.bot_self_id,
            actor.value().as_str(),
            "message",
            "ww登录",
        )
    } else {
        platform_group_event(
            &route.platform,
            &route.bot_self_id,
            actor.value().as_str(),
            conversation.identity().value().as_str(),
            "message",
            "ww登录",
        )
    };
    raw["route"] = serde_json::to_value(&route).unwrap();
    if let ConversationRef::Channel { channel, parent } = &conversation {
        raw["message_type"] = json!("channel");
        raw["channel_id"] = json!(channel.value());
        raw["guild_id"] = parent
            .as_ref()
            .map(|parent| json!(parent.value()))
            .unwrap_or(Value::Null);
        raw.as_object_mut().unwrap().remove("group_id");
    }
    let bot = BotIdentity::new(
        &route.instance_id,
        identity(
            actor.platform().clone(),
            IdentityKind::Bot,
            IdentityScheme::Native,
            &route.bot_self_id,
            None,
        ),
        None,
    )
    .unwrap();
    let now = Utc::now();
    let domain = DomainEvent::new(
        "event",
        now,
        now,
        bot,
        Some(actor.clone()),
        Some(conversation),
        DomainEventKind::Message(
            DomainMessage::new("message", vec![], actor, Value::Null).unwrap(),
        ),
        Value::Null,
    )
    .unwrap();
    (raw, domain)
}

pub fn cases() -> Vec<(Value, DomainEvent)> {
    let onebot = RuntimeBotRoute::new("onebot", "login-onebot", "10000");
    let user = identity(
        Platform::OneBot,
        IdentityKind::User,
        IdentityScheme::Native,
        "060003",
        None,
    );
    vec![
        login_event(
            onebot.clone(),
            user.clone(),
            ConversationRef::group(identity(
                Platform::OneBot,
                IdentityKind::Group,
                IdentityScheme::Native,
                "00099901",
                None,
            ))
            .unwrap(),
        ),
        login_event(
            onebot,
            user.clone(),
            ConversationRef::direct(user, None).unwrap(),
        ),
        login_event(
            RuntimeBotRoute::new("qq_official", "login-qq", "qq-app"),
            identity(
                Platform::QqOfficial,
                IdentityKind::User,
                IdentityScheme::OpenId,
                "member.openid",
                Some("qq-app/groups/group.openid"),
            ),
            ConversationRef::group(identity(
                Platform::QqOfficial,
                IdentityKind::Group,
                IdentityScheme::OpenId,
                "group.openid",
                Some("qq-app"),
            ))
            .unwrap(),
        ),
        login_event(
            RuntimeBotRoute::new("feishu", "login-feishu", "feishu-app"),
            identity(
                Platform::Feishu,
                IdentityKind::User,
                IdentityScheme::OpenId,
                "ou.member",
                Some("feishu-app"),
            ),
            ConversationRef::group(identity(
                Platform::Feishu,
                IdentityKind::Group,
                IdentityScheme::ChatId,
                "oc.group",
                Some("feishu-app"),
            ))
            .unwrap(),
        ),
        login_event(
            RuntimeBotRoute::new("discord", "login-discord", "10000"),
            identity(
                Platform::Discord,
                IdentityKind::User,
                IdentityScheme::Snowflake,
                "18446744073709551615",
                None,
            ),
            ConversationRef::channel(
                identity(
                    Platform::Discord,
                    IdentityKind::Channel,
                    IdentityScheme::Snowflake,
                    "18446744073709551614",
                    None,
                ),
                Some(identity(
                    Platform::Discord,
                    IdentityKind::Group,
                    IdentityScheme::Snowflake,
                    "9001",
                    None,
                )),
            )
            .unwrap(),
        ),
        login_event(
            RuntimeBotRoute::new("telegram", "login-telegram", "10000"),
            identity(
                Platform::Telegram,
                IdentityKind::User,
                IdentityScheme::Numeric,
                "60003",
                None,
            ),
            ConversationRef::group(identity(
                Platform::Telegram,
                IdentityKind::Group,
                IdentityScheme::Numeric,
                "-1009876",
                None,
            ))
            .unwrap(),
        ),
    ]
}
