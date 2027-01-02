//! 账号级 `@他人` 被查隐私偏好与插件代查策略。

use anyhow::{Result, ensure};
use chrono::Utc;
use nuono_plugin::PluginConfigHandle;
use serde::{Deserialize, Serialize};

use super::{WwRepository, action_state::account_collection};
use crate::identity::ResolvedOwner;

/// 插件配置项：控制 `@他人` 时是否允许使用对方已绑定账号代查完整战绩与展柜。
pub const CONFIG_AT_DELEGATE_MODE: &str = "at_delegate_mode";

/// 账号级隐私偏好所在 KV 集合名。
pub(crate) const PRIVACY_SETTINGS_COLLECTION: &str = "privacy_settings";
/// 个人是否允许被他人 `@` 查询的 KV 键名。
pub(crate) const PEER_LOOKUP_KEY: &str = "peer_lookup";

/// 管理员配置的 `@他人` 完整代查策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AtDelegateMode {
    /// 关闭代查：所有 `@他人` 仅走库街区公开访客接口。
    Off,
    /// 默认允许：已绑定用户默认可被 `@` 代查完整战绩，个人可通过指令关闭。
    AllowOptOut,
    /// 默认关闭：默认只走公开访客接口，个人显式开启后才允许代查完整战绩。
    DenyOptIn,
}

impl AtDelegateMode {
    pub fn from_config_str(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some("off") => Self::Off,
            Some("deny_opt_in") => Self::DenyOptIn,
            _ => Self::AllowOptOut,
        }
    }

    pub fn from_config(config: &PluginConfigHandle) -> Self {
        let snapshot = config.snapshot();
        Self::from_config_str(
            snapshot
                .get(CONFIG_AT_DELEGATE_MODE)
                .and_then(|v| v.as_str()),
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "仅公开访客（已关闭代查）",
            Self::AllowOptOut => "默认允许（个人可关）",
            Self::DenyOptIn => "默认关闭（需个人开启）",
        }
    }

    /// 结合全局策略与被查用户的个人偏好，判断本次是否允许使用对方绑定账号代查完整战绩。
    pub fn allows_delegated_lookup(self, preference: Option<bool>) -> bool {
        match self {
            Self::Off => false,
            Self::AllowOptOut => preference.unwrap_or(true),
            Self::DenyOptIn => preference.unwrap_or(false),
        }
    }
}

/// 个人被查偏好持久化结构（存于账号级 `nuono_plugin_kv`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerLookupPreference {
    pub schema_version: u32,
    /// `Some(true)` 表示显式允许被 `@` 查，`Some(false)` 表示显式禁止被 `@` 查，`None` 表示跟随默认策略。
    pub allow_peer_lookup: Option<bool>,
    pub updated_at_ms: i64,
}

impl WwRepository {
    /// 读取指定用户的个人被查偏好；未设置过时返回 `None`。
    pub async fn peer_lookup_preference(&self, owner: &ResolvedOwner) -> Result<Option<bool>> {
        let col = account_collection(PRIVACY_SETTINGS_COLLECTION, owner.storage_key())?;
        let Some(record) = self.db.state_record(&col, PEER_LOOKUP_KEY).await? else {
            return Ok(None);
        };
        let pref: PeerLookupPreference = serde_json::from_value(record.value)?;
        Ok(pref.allow_peer_lookup)
    }

    /// 更新当前用户的个人被查偏好（`Some(true)` 允许 / `Some(false)` 禁止 / `None` 跟随默认）。
    pub async fn set_peer_lookup_preference(
        &self,
        owner: &ResolvedOwner,
        allow: Option<bool>,
    ) -> Result<()> {
        let col = account_collection(PRIVACY_SETTINGS_COLLECTION, owner.storage_key())?;
        let next = PeerLookupPreference {
            schema_version: 1,
            allow_peer_lookup: allow,
            updated_at_ms: Utc::now().timestamp_millis(),
        };
        let value = serde_json::to_value(&next)?;
        for _ in 0..5 {
            let tx = self.db.begin().await?;
            tx.require_identity(&owner.access).await?;
            let existing = tx.state_record(&col, PEER_LOOKUP_KEY).await?;
            let saved = match existing {
                Some(record) => tx
                    .state_compare_exchange(
                        &col,
                        PEER_LOOKUP_KEY,
                        &record.stamp(),
                        1,
                        value.clone(),
                        None,
                    )
                    .await?
                    .is_some(),
                None => tx
                    .state_create(&col, PEER_LOOKUP_KEY, 1, value.clone(), None)
                    .await?
                    .is_some(),
            };
            if saved {
                tx.commit().await?;
                return Ok(());
            }
        }
        ensure!(false, "隐私偏好更新繁忙，请稍后重试");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delegate_mode_resolution_respects_policy_and_personal_preference() {
        assert_eq!(
            AtDelegateMode::from_config_str(None),
            AtDelegateMode::AllowOptOut
        );
        assert_eq!(
            AtDelegateMode::from_config_str(Some("off")),
            AtDelegateMode::Off
        );
        assert_eq!(
            AtDelegateMode::from_config_str(Some("deny_opt_in")),
            AtDelegateMode::DenyOptIn
        );
        assert_eq!(
            AtDelegateMode::from_config_str(Some("allow_opt_out")),
            AtDelegateMode::AllowOptOut
        );

        assert!(!AtDelegateMode::Off.allows_delegated_lookup(None));
        assert!(!AtDelegateMode::Off.allows_delegated_lookup(Some(true)));
        assert!(!AtDelegateMode::Off.allows_delegated_lookup(Some(false)));

        assert!(AtDelegateMode::AllowOptOut.allows_delegated_lookup(None));
        assert!(AtDelegateMode::AllowOptOut.allows_delegated_lookup(Some(true)));
        assert!(!AtDelegateMode::AllowOptOut.allows_delegated_lookup(Some(false)));

        assert!(!AtDelegateMode::DenyOptIn.allows_delegated_lookup(None));
        assert!(AtDelegateMode::DenyOptIn.allows_delegated_lookup(Some(true)));
        assert!(!AtDelegateMode::DenyOptIn.allows_delegated_lookup(Some(false)));
    }

    #[tokio::test]
    async fn peer_lookup_preference_persists_in_account_kv() {
        let host = nuono_storage::test_support::test_db(2).await;
        let db = crate::database::compact_catalog::test_database(host.clone());
        crate::database::register_test_storage(&host).await;
        let repo = WwRepository::new(db);
        let native = crate::identity::NativeOwner::new(
            nuono_plugin::RuntimeBotRoute::new("onebot", "privacy-test", "bot"),
            nuono_plugin::domain::IdentityRef::new(
                nuono_plugin::domain::Platform::OneBot,
                nuono_plugin::domain::IdentityKind::User,
                nuono_plugin::domain::IdentityScheme::Native,
                "privacy-user-1",
                None::<String>,
            )
            .unwrap(),
        )
        .unwrap();
        let owner = repo.resolve_owner(&native).await.unwrap();

        assert_eq!(repo.peer_lookup_preference(&owner).await.unwrap(), None);
        repo.set_peer_lookup_preference(&owner, Some(false))
            .await
            .unwrap();
        assert_eq!(
            repo.peer_lookup_preference(&owner).await.unwrap(),
            Some(false)
        );
        repo.set_peer_lookup_preference(&owner, Some(true))
            .await
            .unwrap();
        assert_eq!(
            repo.peer_lookup_preference(&owner).await.unwrap(),
            Some(true)
        );
        repo.set_peer_lookup_preference(&owner, None).await.unwrap();
        assert_eq!(repo.peer_lookup_preference(&owner).await.unwrap(), None);
    }
}
