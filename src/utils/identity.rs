//! Full native identity and repository-issued business scope.
use anyhow::{Result, anyhow, bail, ensure};
use nuono_plugin::{
    Event, RuntimeBotRoute,
    domain::{IdentityKind, IdentityRef, IdentityScheme, Platform},
};
use serde::{Deserialize, Deserializer, Serialize};

/// A route and native user identity. Construction always validates the complete scope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NativeOwner {
    route: RuntimeBotRoute,
    identity: IdentityRef,
}

impl<'de> Deserialize<'de> for NativeOwner {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            route: RuntimeBotRoute,
            identity: IdentityRef,
        }
        let input = Input::deserialize(deserializer)?;
        Self::new(input.route, input.identity).map_err(serde::de::Error::custom)
    }
}

impl NativeOwner {
    pub fn new(route: RuntimeBotRoute, identity: IdentityRef) -> Result<Self> {
        let value = Self { route, identity };
        // Validate the message route independently of persistent account ownership.
        value.key()?;
        let identity = value.identity();
        let namespace = identity.namespace().as_ref().map(|native| native.as_str());
        match (&identity.platform(), &identity.scheme()) {
            (Platform::QqOfficial, IdentityScheme::OpenId) => {
                let app = value.route().bot_self_id.as_str();
                let group_prefix = format!("{app}/groups/");
                ensure!(
                    namespace == Some(app)
                        || namespace.is_some_and(|scope| scope
                            .strip_prefix(&group_prefix)
                            .is_some_and(|group| !group.is_empty())),
                    "QQ 用户原生应用或群作用域与机器人不一致"
                );
            }
            (
                Platform::Feishu,
                IdentityScheme::OpenId | IdentityScheme::UserId | IdentityScheme::UnionId,
            ) => {
                ensure!(
                    namespace == Some(value.route().bot_self_id.as_str()),
                    "飞书用户原生应用作用域与机器人不一致"
                );
            }
            (Platform::OneBot, IdentityScheme::Native) => {
                ensure!(namespace.is_none(), "OneBot 用户不支持附加命名空间")
            }
            (Platform::Telegram, IdentityScheme::Numeric) => {
                ensure!(
                    namespace.is_none()
                        && identity
                            .value()
                            .as_str()
                            .parse::<i64>()
                            .ok()
                            .is_some_and(|number| number > 0),
                    "Telegram 原生用户必须是无命名空间的正整数"
                );
            }
            (Platform::Discord, IdentityScheme::Snowflake) => {
                ensure!(
                    namespace.is_none()
                        && identity
                            .value()
                            .as_str()
                            .parse::<u64>()
                            .ok()
                            .is_some_and(|number| number > 0),
                    "Discord 原生用户必须是无命名空间的正整数"
                );
            }
            _ => bail!("当前平台或身份规则不支持原生业务所有者"),
        }
        Ok(value)
    }
    pub fn route(&self) -> &RuntimeBotRoute {
        &self.route
    }
    pub fn identity(&self) -> &IdentityRef {
        &self.identity
    }
    pub fn key(&self) -> Result<String> {
        crate::database::GachaOwner {
            route: self.route.clone(),
            identity: self.identity.clone(),
        }
        .key()
    }
    pub fn from_event(event: &Event<'_>) -> Result<Self> {
        let route = event
            .route()
            .ok_or_else(|| anyhow!("当前消息缺少机器人路由"))?;
        let domain = event.native_domain_event()?;
        let identity = if let Some(domain) = domain.as_deref() {
            ensure!(
                domain.bot.instance_id.as_str() == route.instance_id
                    && domain.bot.account_id.value().as_str() == route.bot_self_id,
                "事件与机器人路由不一致"
            );
            let actor = domain
                .actor
                .clone()
                .ok_or_else(|| anyhow!("当前消息缺少原生发送者"))?;
            ensure!(
                *actor.kind() == IdentityKind::User,
                "业务所有者必须是原生用户"
            );
            ensure!(
                actor.platform() == domain.bot.account_id.platform(),
                "事件平台身份不一致"
            );
            if let Some(projected) = event.user_id_str() {
                ensure!(projected == actor.value().as_str(), "事件发送者身份不一致");
            }
            actor
        } else {
            let value = event
                .user_id_str()
                .ok_or_else(|| anyhow!("当前消息缺少发送者"))?;
            let (platform, scheme) = match route.platform.to_ascii_lowercase().as_str() {
                "onebot" | "onebot v11" => (Platform::OneBot, IdentityScheme::Native),
                "telegram" => (Platform::Telegram, IdentityScheme::Numeric),
                "discord" => (Platform::Discord, IdentityScheme::Snowflake),
                _ => bail!("当前事件缺少带应用命名空间的原生发送者身份"),
            };
            IdentityRef::new(platform, IdentityKind::User, scheme, value, None::<String>)?
        };
        Self::new(route, identity)
    }
}

/// No public constructor or serde input: only the repository can issue a business scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedOwner {
    pub(crate) native: NativeOwner,
    pub(crate) storage_key: i64,
    pub(crate) access: nuono_plugin::identity::IdentityAccess,
    pub(crate) revision: i64,
}
impl ResolvedOwner {
    pub fn native(&self) -> &NativeOwner {
        &self.native
    }
    pub fn storage_key(&self) -> i64 {
        self.storage_key
    }
    pub fn revision(&self) -> i64 {
        self.revision
    }
    pub fn key(&self) -> Result<i64> {
        Ok(self.storage_key)
    }
}
