//! Persist native notification sessions separately from credential ownership.
use anyhow::{Result, anyhow, ensure};
use nuono_plugin::{
    Bot, Event, NativeMessage, PluginTaskScope, RuntimeBotRoute, RuntimeMessageTarget,
    RuntimeTargetKind, Subscription, SubscriptionTarget, SubscriptionTargetKind,
    domain::{
        ConversationRef, DeliveryTarget, IdentityKind, IdentityRef, IdentityScheme, Platform,
    },
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::{
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::oneshot;

use crate::identity::{NativeOwner, ResolvedOwner};

/// Once the platform confirms an image, failure of an optional paging message
/// must not change that successful delivery into an image failure.
pub(crate) async fn managed_delivery<F>(
    tasks: &Arc<PluginTaskScope>,
    name: &'static str,
    delivery: F,
    image_confirmed: Option<Arc<AtomicBool>>,
) -> Result<()>
where
    F: Future<Output = Result<()>> + Send + 'static,
{
    let (mut send, receive) = oneshot::channel();
    let confirmed = image_confirmed.clone();
    ensure!(
        tasks.try_spawn(name, async move {
            let mut result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(60), delivery) => {
                    result.unwrap_or_else(|_| Err(anyhow!("报告发送未能确认完成")))
                }
            };
            if result.is_err()
                && confirmed
                    .as_ref()
                    .is_some_and(|flag| flag.load(Ordering::Acquire))
            {
                tracing::warn!("报告图片已确认发送，后续分页提示未完成");
                result = Ok(());
            }
            let _ = send.send(result);
        }),
        "鸣潮插件已停用"
    );
    let result = receive
        .await
        .unwrap_or_else(|_| Err(anyhow!("报告发送已取消")));
    if result.is_err()
        && image_confirmed
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    {
        return Ok(());
    }
    result
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NativeNotificationTarget {
    pub route: RuntimeBotRoute,
    pub target: DeliveryTarget,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeNotificationTargetWire {
    route: RuntimeBotRoute,
    target: DeliveryTarget,
}

impl<'de> Deserialize<'de> for NativeNotificationTarget {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let wire = NativeNotificationTargetWire::deserialize(deserializer)?;
        Self::new(wire.route, wire.target).map_err(serde::de::Error::custom)
    }
}

impl NativeNotificationTarget {
    pub fn new(route: RuntimeBotRoute, target: DeliveryTarget) -> Result<Self> {
        ensure!(
            !route.platform.trim().is_empty()
                && !route.instance_id.trim().is_empty()
                && !route.bot_self_id.trim().is_empty(),
            "通知目标缺少机器人路由"
        );
        let platform = match route.platform.to_ascii_lowercase().as_str() {
            "onebot" | "onebot v11" => Platform::OneBot,
            "telegram" => Platform::Telegram,
            "discord" => Platform::Discord,
            "qq" | "qq_official" => Platform::QqOfficial,
            "feishu" => Platform::Feishu,
            _ => anyhow::bail!("通知目标的平台不支持原生投递"),
        };
        ensure!(target.platform() == &platform, "通知目标与机器人平台不一致");
        // Reconstruct through the domain's checked deserializer even for public-field inputs.
        let target = serde_json::from_value(serde_json::to_value(target)?)?;
        Ok(Self { route, target })
    }

    pub fn from_event(event: &Event<'_>) -> Result<Self> {
        let owner = NativeOwner::from_event(event)?;
        if let Some(domain) = event.native_domain_event()? {
            let target = match &domain.conversation {
                Some(ConversationRef::Direct { participant, .. }) => {
                    ensure!(
                        participant == owner.identity(),
                        "单聊会话与原生发送者不一致"
                    );
                    ensure!(event.is_private(), "单聊原生会话与事件类型不一致");
                    DeliveryTarget::conversation(domain.conversation.clone().unwrap())?
                }
                Some(conversation) => {
                    ensure!(!event.is_private(), "群聊原生会话与事件类型不一致");
                    let projected = event.message_target()?;
                    let consistent = match (conversation, &projected.kind) {
                        (
                            ConversationRef::Group { group },
                            RuntimeTargetKind::Group { group_id },
                        ) => group.value().as_str() == group_id,
                        (
                            ConversationRef::Channel { channel, parent },
                            RuntimeTargetKind::Channel {
                                channel_id,
                                parent: projected_parent,
                            },
                        ) => {
                            channel.value().as_str() == channel_id
                                && parent.as_ref().map(|p| p.value().as_str())
                                    == projected_parent.as_deref()
                        }
                        // Discord's compatibility message projection calls a text channel a group.
                        (
                            ConversationRef::Channel { channel, .. },
                            RuntimeTargetKind::Group { group_id },
                        ) if *owner.identity().platform() == Platform::Discord => {
                            channel.value().as_str() == group_id
                        }
                        _ => false,
                    };
                    ensure!(consistent, "原生会话与事件目标不一致");
                    DeliveryTarget::conversation(conversation.clone())?
                }
                None => {
                    ensure!(event.is_private(), "群聊缺少完整原生会话，不能创建通知目标");
                    DeliveryTarget::actor(owner.identity().clone())?
                }
            };
            let target = Self::new(owner.route().clone(), target)?;
            target.validate_native_owner(&owner)?;
            Ok(target)
        } else {
            Self::legacy_target(&owner, &event.message_target()?)?
                .ok_or_else(|| anyhow::anyhow!("消息缺少可证明的原生通知会话"))
        }
    }

    pub fn from_legacy(
        owner: &ResolvedOwner,
        target: &RuntimeMessageTarget,
    ) -> Result<Option<Self>> {
        Self::legacy_target(owner.native(), target)
    }

    pub fn private_for_owner(owner: &ResolvedOwner) -> Result<Self> {
        Self::private_for_native(owner.native())
    }

    fn private_for_native(native: &NativeOwner) -> Result<Self> {
        if *native.identity().platform() == Platform::QqOfficial {
            ensure!(
                *native.identity().scheme() == IdentityScheme::OpenId
                    && native
                        .identity()
                        .namespace()
                        .as_ref()
                        .is_some_and(|namespace| { !namespace.as_str().contains("/groups/") }),
                "QQ 群成员身份不能作为私聊收件人，请在私聊中发起登录"
            );
        }
        Self::new(
            native.route().clone(),
            DeliveryTarget::actor(native.identity().clone())?,
        )
    }

    pub fn from_stored_value(value: &Value, owner: &ResolvedOwner) -> Result<Option<Self>> {
        let target: Self = serde_json::from_value(value.clone())?;
        target.validate_for_owner(owner)?;
        Ok(Some(target))
    }

    pub fn validate_for_owner(&self, owner: &ResolvedOwner) -> Result<()> {
        Self::new(self.route.clone(), self.target.clone())?;
        // Framework bindings define cross-platform ownership; the selected delivery bot is
        // a route, never the owner of the personal data.
        for identity in &owner.access.bound_identities {
            if let Ok(native) = NativeOwner::new(self.route.clone(), identity.clone())
                && self.validate_native_owner(&native).is_ok()
            {
                return Ok(());
            }
        }
        anyhow::bail!("通知目标不再属于当前账号的已验证平台身份")
    }

    pub fn validate_for_gacha_owner(&self, owner: &crate::database::GachaOwner) -> Result<()> {
        let native = NativeOwner::new(owner.route.clone(), owner.identity.clone())?;
        self.validate_native_owner(&native)
    }

    pub fn from_gacha_stored_value(
        value: &Value,
        owner: &crate::database::GachaOwner,
    ) -> Result<Option<Self>> {
        let target: Self = serde_json::from_value(value.clone())?;
        target.validate_for_gacha_owner(owner)?;
        Ok(Some(target))
    }

    fn validate_native_owner(&self, owner: &NativeOwner) -> Result<()> {
        Self::new(self.route.clone(), self.target.clone())?;
        ensure!(
            &self.route == owner.route(),
            "通知目标与所有者机器人实例不一致"
        );
        ensure!(
            self.target.platform() == owner.identity().platform(),
            "通知目标与所有者平台不一致"
        );
        match &self.target {
            DeliveryTarget::Actor { actor }
            | DeliveryTarget::Conversation {
                conversation:
                    ConversationRef::Direct {
                        participant: actor, ..
                    },
            } => {
                ensure!(actor == owner.identity(), "单聊通知目标不是当前原生所有者");
            }
            _ => {}
        }
        if *owner.identity().platform() == Platform::Feishu {
            let namespace = owner
                .identity()
                .namespace()
                .ok_or_else(|| anyhow::anyhow!("飞书所有者缺少应用命名空间"))?;
            let same_app = |identity: &IdentityRef| -> Result<()> {
                ensure!(
                    identity.namespace() == Some(namespace),
                    "飞书通知目标与所有者应用不一致"
                );
                Ok(())
            };
            match &self.target {
                DeliveryTarget::Actor { actor } => same_app(actor)?,
                DeliveryTarget::Conversation { conversation } => match conversation {
                    ConversationRef::Direct {
                        participant,
                        conversation,
                    } => {
                        same_app(participant)?;
                        if let Some(chat) = conversation {
                            same_app(chat)?;
                        }
                    }
                    ConversationRef::Group { group } => same_app(group)?,
                    ConversationRef::Channel { channel, parent } => {
                        same_app(channel)?;
                        if let Some(parent) = parent {
                            same_app(parent)?;
                        }
                    }
                    _ => anyhow::bail!("飞书通知暂不支持该会话目标类型"),
                },
                DeliveryTarget::Channel { channel, parent } => {
                    same_app(channel)?;
                    if let Some(parent) = parent {
                        same_app(parent)?;
                    }
                }
                _ => anyhow::bail!("飞书通知暂不支持该投递目标类型"),
            }
        }
        if *owner.identity().platform() == Platform::QqOfficial {
            ensure!(
                *owner.identity().scheme() == IdentityScheme::OpenId,
                "QQ 所有者的身份类型不支持通知"
            );
            let namespace = owner
                .identity()
                .namespace()
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("QQ 所有者缺少应用命名空间"))?
                .as_str();
            match &self.target {
                DeliveryTarget::Actor { .. }
                | DeliveryTarget::Conversation {
                    conversation: ConversationRef::Direct { .. },
                } => {
                    ensure!(
                        !namespace.contains("/groups/"),
                        "QQ 群成员身份不能作为私聊收件人"
                    );
                }
                DeliveryTarget::Conversation {
                    conversation: ConversationRef::Group { group },
                } => {
                    let (app, group_id) = namespace
                        .split_once("/groups/")
                        .ok_or_else(|| anyhow::anyhow!("QQ 群通知缺少该群原生成员身份"))?;
                    ensure!(
                        *group.scheme() == IdentityScheme::OpenId
                            && group
                                .namespace()
                                .as_ref()
                                .is_some_and(|namespace| namespace.as_str() == app)
                            && group.value().as_str() == group_id,
                        "QQ 群通知目标与原生成员命名空间不一致"
                    );
                }
                _ => anyhow::bail!("QQ 通知暂不支持频道目标"),
            }
        }
        Ok(())
    }

    pub fn is_private(&self) -> bool {
        matches!(
            self.target,
            DeliveryTarget::Actor { .. }
                | DeliveryTarget::Conversation {
                    conversation: ConversationRef::Direct { .. }
                }
        )
    }

    /// 转换为宿主统一订阅目标及可选领域会话引用（保留平台、命名空间、父级频道与首选路由提示）。
    pub fn to_subscription_target(&self) -> Result<(SubscriptionTarget, Option<ConversationRef>)> {
        let (target, conversation) = match &self.target {
            DeliveryTarget::Actor { actor } => (
                SubscriptionTarget::private(
                    actor.platform().as_str(),
                    actor.namespace().map_or("", |ns| ns.as_str()),
                    actor.value().as_str(),
                ),
                None,
            ),
            DeliveryTarget::Conversation { conversation } => match conversation {
                ConversationRef::Direct { participant, .. } => (
                    SubscriptionTarget::private(
                        participant.platform().as_str(),
                        participant.namespace().map_or("", |ns| ns.as_str()),
                        participant.value().as_str(),
                    ),
                    Some(conversation.clone()),
                ),
                ConversationRef::Group { group } => (
                    SubscriptionTarget::group(
                        group.platform().as_str(),
                        group.namespace().map_or("", |ns| ns.as_str()),
                        group.value().as_str(),
                    ),
                    Some(conversation.clone()),
                ),
                ConversationRef::Channel { channel, parent } => (
                    SubscriptionTarget::channel(
                        channel.platform().as_str(),
                        channel.namespace().map_or("", |ns| ns.as_str()),
                        channel.value().as_str(),
                        parent.as_ref().map(|p| p.value().as_str().to_owned()),
                    ),
                    Some(conversation.clone()),
                ),
                _ => anyhow::bail!("不支持的会话投递目标类型"),
            },
            DeliveryTarget::Channel { channel, parent } => (
                SubscriptionTarget::channel(
                    channel.platform().as_str(),
                    channel.namespace().map_or("", |ns| ns.as_str()),
                    channel.value().as_str(),
                    parent.as_ref().map(|p| p.value().as_str().to_owned()),
                ),
                Some(ConversationRef::channel(channel.clone(), parent.clone())?),
            ),
            _ => anyhow::bail!("不支持的投递目标类型"),
        };
        Ok((target.with_preferred_route(&self.route), conversation))
    }

    /// 构造与订阅目标对应的原生投递结构（用于后台一键开启、未保存 `native_target` 时的通用回退）。
    pub fn from_subscription(subscription: &Subscription) -> Result<Self> {
        let route = subscription
            .resolved_target
            .as_ref()
            .map(|resolved| resolved.route.clone())
            .ok_or_else(|| anyhow!("当前无可用的在线 Bot 路由可投递该订阅"))?;
        let target = delivery_target_from_subscription(&subscription.target)?;
        Self::new(route, target)
    }

    fn legacy_target(owner: &NativeOwner, target: &RuntimeMessageTarget) -> Result<Option<Self>> {
        target.validate()?;
        if &target.route != owner.route()
            || owner.identity().namespace().is_some()
            || !matches!(
                (owner.identity().platform(), owner.identity().scheme()),
                (Platform::OneBot, IdentityScheme::Native)
                    | (Platform::Telegram, IdentityScheme::Numeric)
                    | (Platform::Discord, IdentityScheme::Snowflake)
            )
        {
            return Ok(None);
        }
        let identity = |kind, value: &str| {
            IdentityRef::new(
                owner.identity().platform().clone(),
                kind,
                owner.identity().scheme().clone(),
                value,
                None::<String>,
            )
        };
        let native = match &target.kind {
            RuntimeTargetKind::Private { user_id } => {
                if user_id != owner.identity().value().as_str() {
                    return Ok(None);
                }
                DeliveryTarget::actor(owner.identity().clone())?
            }
            RuntimeTargetKind::Group { group_id }
                if *owner.identity().platform() == Platform::Discord =>
            {
                // Old Discord "group" projections were channels; the missing parent is not guessed.
                DeliveryTarget::channel(identity(IdentityKind::Channel, group_id)?, None)?
            }
            RuntimeTargetKind::Group { group_id } => DeliveryTarget::conversation(
                ConversationRef::group(identity(IdentityKind::Group, group_id)?)?,
            )?,
            RuntimeTargetKind::Channel { channel_id, parent } => {
                if *owner.identity().platform() == Platform::OneBot {
                    return Ok(None);
                }
                DeliveryTarget::channel(
                    identity(IdentityKind::Channel, channel_id)?,
                    parent
                        .as_deref()
                        .map(|value| identity(IdentityKind::Group, value))
                        .transpose()?,
                )?
            }
            _ => return Ok(None),
        };
        Self::new(target.route.clone(), native).map(Some)
    }
}

/// 判断两条宿主订阅目标是否指向同一会话（忽略具体首选 Bot 实例）。
pub(crate) fn same_subscription_target(a: &SubscriptionTarget, b: &SubscriptionTarget) -> bool {
    a.kind == b.kind
        && a.platform.eq_ignore_ascii_case(&b.platform)
        && a.namespace == b.namespace
        && a.native_parent_id == b.native_parent_id
        && a.native_target_id == b.native_target_id
}

/// 将宿主订阅目标还原为领域 [`DeliveryTarget`]（支持 OneBot、QQ 官方、飞书、Telegram 与 Discord）。
pub(crate) fn delivery_target_from_subscription(
    target: &SubscriptionTarget,
) -> Result<DeliveryTarget> {
    let platform = Platform::parse(&target.platform);
    let namespace = (!target.namespace.trim().is_empty()).then_some(target.namespace.as_str());
    let scheme_for = |kind: IdentityKind| match (&platform, kind) {
        (Platform::Telegram, _) => IdentityScheme::Numeric,
        (Platform::Discord, _) => IdentityScheme::Snowflake,
        (Platform::QqOfficial, _) => IdentityScheme::OpenId,
        (Platform::Feishu, IdentityKind::User) => IdentityScheme::OpenId,
        (Platform::Feishu, _) => IdentityScheme::ChatId,
        _ => IdentityScheme::Native,
    };
    match target.kind {
        SubscriptionTargetKind::Private => {
            let actor = IdentityRef::new(
                platform.clone(),
                IdentityKind::User,
                scheme_for(IdentityKind::User),
                &target.native_target_id,
                namespace,
            )?;
            Ok(DeliveryTarget::actor(actor)?)
        }
        SubscriptionTargetKind::Group => {
            let group = IdentityRef::new(
                platform.clone(),
                IdentityKind::Group,
                scheme_for(IdentityKind::Group),
                &target.native_target_id,
                namespace,
            )?;
            Ok(DeliveryTarget::conversation(ConversationRef::group(
                group,
            )?)?)
        }
        SubscriptionTargetKind::Channel => {
            let channel = IdentityRef::new(
                platform.clone(),
                IdentityKind::Channel,
                scheme_for(IdentityKind::Channel),
                &target.native_target_id,
                namespace,
            )?;
            let parent = (!target.native_parent_id.trim().is_empty())
                .then(|| {
                    IdentityRef::new(
                        platform.clone(),
                        IdentityKind::Group,
                        scheme_for(IdentityKind::Group),
                        &target.native_parent_id,
                        namespace,
                    )
                })
                .transpose()?;
            Ok(DeliveryTarget::channel(channel, parent)?)
        }
        _ => anyhow::bail!("不支持的订阅目标类型"),
    }
}

/// 使用宿主动态解析的在线 Bot 路由发送原生消息段（保留聊天订阅保存的精细 `DeliveryTarget` 或自动兼容后台一键订阅）。
pub(crate) async fn send_subscription_native_notify(
    bot: &Bot,
    subscription: &Subscription,
    native_override: Option<&NativeNotificationTarget>,
    message: impl Into<NativeMessage>,
) -> Result<()> {
    let resolved = subscription
        .resolved_target
        .as_ref()
        .ok_or_else(|| anyhow!("当前无可用的在线 Bot 路由可投递该订阅"))?;
    let delivery_target = match native_override {
        Some(native) => native.target.clone(),
        None => delivery_target_from_subscription(&subscription.target)?,
    };
    bot.send_native_routed_notify(&resolved.route, &delivery_target, message)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use nuono_plugin::domain::{BotIdentity, DomainEvent, DomainEventKind, DomainMessage};
    use nuono_plugin_test::{platform_group_event, platform_private_event};

    fn owner(platform: Platform, scheme: IdentityScheme, namespace: Option<&str>) -> NativeOwner {
        NativeOwner::new(
            RuntimeBotRoute::new(platform.as_str(), "fixture", "app"),
            IdentityRef::new(
                platform.clone(),
                IdentityKind::User,
                scheme,
                if platform == Platform::Discord {
                    "18446744073709551615"
                } else {
                    "member"
                },
                namespace,
            )
            .unwrap(),
        )
        .unwrap()
    }

    fn conversation_event(
        owner: &NativeOwner,
        conversation: ConversationRef,
        private: bool,
    ) -> (Value, DomainEvent) {
        let route = owner.route();
        let mut raw = if private {
            platform_private_event(
                &route.platform,
                &route.bot_self_id,
                owner.identity().value().as_str(),
                "message",
                "",
            )
        } else {
            platform_group_event(
                &route.platform,
                &route.bot_self_id,
                owner.identity().value().as_str(),
                "group",
                "message",
                "",
            )
        };
        raw["route"] = serde_json::to_value(route).unwrap();
        match &conversation {
            ConversationRef::Group { group } => {
                raw["group_id"] = Value::String(group.value().as_str().into())
            }
            ConversationRef::Channel { channel, parent } => {
                raw["message_type"] = Value::String("channel".into());
                raw["channel_id"] = Value::String(channel.value().as_str().into());
                raw["guild_id"] = parent
                    .as_ref()
                    .map(|p| Value::String(p.value().as_str().into()))
                    .unwrap_or(Value::Null);
                raw.as_object_mut().unwrap().remove("group_id");
            }
            ConversationRef::Direct { .. } | _ => {}
        }
        let bot = BotIdentity::new(
            &route.instance_id,
            IdentityRef::new(
                owner.identity().platform().clone(),
                IdentityKind::Bot,
                IdentityScheme::Native,
                &route.bot_self_id,
                None::<String>,
            )
            .unwrap(),
            None,
        )
        .unwrap();
        let domain = DomainEvent::new(
            "event",
            Utc::now(),
            Utc::now(),
            bot,
            Some(owner.identity().clone()),
            Some(conversation),
            DomainEventKind::Message(
                DomainMessage::new("message", vec![], owner.identity().clone(), Value::Null)
                    .unwrap(),
            ),
            Value::Null,
        )
        .unwrap();
        (raw, domain)
    }

    #[test]
    fn native_group_projection_cannot_redirect_a_business_group_relation() {
        let owner = owner(Platform::Feishu, IdentityScheme::OpenId, Some("app"));
        let group = ConversationRef::group(
            IdentityRef::new(
                Platform::Feishu,
                IdentityKind::Group,
                IdentityScheme::ChatId,
                "native-chat",
                Some("app"),
            )
            .unwrap(),
        )
        .unwrap();
        let (mut raw, domain) = conversation_event(&owner, group, false);
        assert!(
            NativeNotificationTarget::from_event(&Event::with_domain(&raw, Some(&domain))).is_ok()
        );
        raw["group_id"] = Value::String("another-chat".into());
        assert!(
            NativeNotificationTarget::from_event(&Event::with_domain(&raw, Some(&domain))).is_err()
        );
    }

    #[test]
    fn qq_group_scope_is_bound_to_the_exact_group_and_cannot_become_c2c() {
        let owner = owner(
            Platform::QqOfficial,
            IdentityScheme::OpenId,
            Some("app/groups/group"),
        );
        let group = |value: &str, app: &str| {
            ConversationRef::group(
                IdentityRef::new(
                    Platform::QqOfficial,
                    IdentityKind::Group,
                    IdentityScheme::OpenId,
                    value,
                    Some(app),
                )
                .unwrap(),
            )
            .unwrap()
        };
        let (raw, domain) = conversation_event(&owner, group("group", "app"), false);
        let target =
            NativeNotificationTarget::from_event(&Event::with_domain(&raw, Some(&domain))).unwrap();
        assert!(!target.is_private());
        assert_eq!(target.route, owner.route().clone());
        let encoded = serde_json::to_value(&target).unwrap();
        assert_eq!(
            encoded["target"]["conversation"]["group"]["namespace"],
            "app"
        );
        for conversation in [
            group("different", "app"),
            group("group", "other-app"),
            ConversationRef::direct(owner.identity().clone(), None).unwrap(),
        ] {
            let private = matches!(conversation, ConversationRef::Direct { .. });
            let (raw, domain) = conversation_event(&owner, conversation, private);
            assert!(
                NativeNotificationTarget::from_event(&Event::with_domain(&raw, Some(&domain)))
                    .is_err()
            );
        }
        assert!(
            NativeNotificationTarget::legacy_target(
                &owner,
                &RuntimeMessageTarget::group(owner.route().clone(), "group")
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn feishu_direct_preserves_real_chat_and_rejects_another_application() {
        let owner = owner(Platform::Feishu, IdentityScheme::OpenId, Some("app"));
        let chat = |app: &str| {
            IdentityRef::new(
                Platform::Feishu,
                IdentityKind::Conversation,
                IdentityScheme::ChatId,
                "chat",
                Some(app),
            )
            .unwrap()
        };
        let (raw, domain) = conversation_event(
            &owner,
            ConversationRef::direct(owner.identity().clone(), Some(chat("app"))).unwrap(),
            true,
        );
        let target =
            NativeNotificationTarget::from_event(&Event::with_domain(&raw, Some(&domain))).unwrap();
        assert!(target.is_private());
        assert_eq!(
            target.target,
            DeliveryTarget::conversation(domain.conversation.clone().unwrap()).unwrap()
        );
        let encoded = serde_json::to_value(&target).unwrap();
        assert_eq!(
            serde_json::from_value::<NativeNotificationTarget>(encoded).unwrap(),
            target
        );
        let (raw, domain) = conversation_event(
            &owner,
            ConversationRef::direct(owner.identity().clone(), Some(chat("other-app"))).unwrap(),
            true,
        );
        assert!(
            NativeNotificationTarget::from_event(&Event::with_domain(&raw, Some(&domain))).is_err()
        );
        assert!(
            NativeNotificationTarget::legacy_target(
                &owner,
                &RuntimeMessageTarget::private(owner.route().clone(), "member")
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn legacy_unambiguous_targets_preserve_exact_route_and_discord_channel_kind() {
        let native = NativeOwner::new(
            RuntimeBotRoute::new("discord", "fixture", "100"),
            IdentityRef::new(
                Platform::Discord,
                IdentityKind::User,
                IdentityScheme::Snowflake,
                "18446744073709551615",
                None::<String>,
            )
            .unwrap(),
        )
        .unwrap();
        let legacy = RuntimeMessageTarget::group(native.route().clone(), "18446744073709551614");
        let target = NativeNotificationTarget::legacy_target(&native, &legacy)
            .unwrap()
            .unwrap();
        assert!(matches!(
            target.target,
            DeliveryTarget::Channel { parent: None, .. }
        ));
        assert_eq!(target.route, legacy.route);
        let mut changed = legacy.clone();
        changed.route.instance_id = "other".into();
        assert!(
            NativeNotificationTarget::legacy_target(&native, &changed)
                .unwrap()
                .is_none()
        );
        assert!(
            NativeNotificationTarget::legacy_target(
                &native,
                &RuntimeMessageTarget::private(native.route().clone(), "other-member")
            )
            .unwrap()
            .is_none()
        );
        let invalid = serde_json::json!({"route":legacy.route,"target":target.target,"unexpected":"ignored?"});
        assert!(serde_json::from_value::<NativeNotificationTarget>(invalid).is_err());
    }
}
