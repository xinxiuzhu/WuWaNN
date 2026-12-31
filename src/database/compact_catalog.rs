//! 角色别名、分类别名与评分规则的结构化 KV 存储（带独立乐观锁版本号与内容校验，不再暴露为后台表单项）。

use anyhow::{Context, Result, anyhow, ensure};
use nuono_plugin::{
    Database,
    db::{PluginStateRecord, Transaction},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::action_state::collection;

pub(crate) const CHARACTER_ALIASES: &str = "character_aliases";
pub(crate) const SCORING_CONFIG: &str = "scoring_config";

const COLLECTION_NAME: &str = "catalog_resources";
const MAX_RESOURCE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(crate) struct Resource<T> {
    pub revision: i64,
    pub value: T,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredResource {
    revision: i64,
    value: Value,
}

fn validate_kind(kind: &str, value: &Value) -> Result<()> {
    ensure!(
        serde_json::to_vec(value)?.len() <= MAX_RESOURCE_BYTES,
        "目录资源 {kind} 超过 8 MiB 限制"
    );
    match kind {
        CHARACTER_ALIASES => super::character_aliases::validate_resource(value),
        SCORING_CONFIG => super::scoring_config::validate_resource(value),
        _ => anyhow::bail!("未知目录资源键：{kind}"),
    }
}

#[async_trait::async_trait]
pub(crate) trait CatalogConnection {
    async fn catalog_record(&self, key: &str) -> Result<Option<PluginStateRecord>>;
}

#[async_trait::async_trait]
impl CatalogConnection for Database {
    async fn catalog_record(&self, key: &str) -> Result<Option<PluginStateRecord>> {
        Ok(self
            .state_record(&collection(COLLECTION_NAME)?, key)
            .await?)
    }
}

#[async_trait::async_trait]
impl CatalogConnection for Transaction {
    async fn catalog_record(&self, key: &str) -> Result<Option<PluginStateRecord>> {
        Ok(self
            .state_record(&collection(COLLECTION_NAME)?, key)
            .await?)
    }
}

pub(crate) async fn read_resource<T: DeserializeOwned + Default>(
    db: &impl CatalogConnection,
    kind: &str,
) -> Result<Resource<T>> {
    let Some(record) = db.catalog_record(kind).await? else {
        return Ok(Resource {
            revision: 0,
            value: T::default(),
        });
    };
    let stored: StoredResource = serde_json::from_value(record.value)?;
    ensure!(stored.revision >= 0, "目录资源版本无效");
    validate_kind(kind, &stored.value)?;
    Ok(Resource {
        revision: stored.revision,
        value: serde_json::from_value(stored.value)?,
    })
}

pub(crate) async fn resource_version(db: &impl CatalogConnection, kind: &str) -> Result<i64> {
    let Some(record) = db.catalog_record(kind).await? else {
        return Ok(0);
    };
    let stored: StoredResource = serde_json::from_value(record.value)?;
    ensure!(stored.revision >= 0, "目录资源版本无效");
    Ok(stored.revision)
}

/// 在事务内读取当前目录资源版本，用于与评分规则变更做一致性比对。
pub(crate) async fn lock_resource_version(db: &impl CatalogConnection, kind: &str) -> Result<i64> {
    resource_version(db, kind).await
}

pub(crate) async fn save_resource(
    tx: &Transaction,
    kind: &str,
    expected_revision: i64,
    value: &impl Serialize,
) -> Result<i64> {
    ensure!(expected_revision >= 0, "目录资源期望版本无效");
    let raw = serde_json::to_value(value)?;
    validate_kind(kind, &raw)?;
    let col = collection(COLLECTION_NAME)?;
    let existing = tx.state_record(&col, kind).await?;
    match existing {
        None => {
            ensure!(expected_revision == 0, "目录资源版本已变化，请重试");
            let next_revision = 1;
            let payload = serde_json::to_value(StoredResource {
                revision: next_revision,
                value: raw,
            })?;
            tx.state_create(&col, kind, 1, payload, None)
                .await?
                .ok_or_else(|| anyhow!("目录资源已被并发修改，请重试"))?;
            Ok(next_revision)
        }
        Some(record) => {
            let stored: StoredResource = serde_json::from_value(record.value.clone())?;
            ensure!(
                stored.revision == expected_revision,
                "目录资源版本已变化，请重试"
            );
            let next_revision = stored.revision.checked_add(1).context("目录资源版本溢出")?;
            let payload = serde_json::to_value(StoredResource {
                revision: next_revision,
                value: raw,
            })?;
            tx.state_compare_exchange(&col, kind, &record.stamp(), 1, payload, None)
                .await?
                .ok_or_else(|| anyhow!("目录资源已被并发修改，请重试"))?;
            Ok(next_revision)
        }
    }
}

#[cfg(test)]
pub(crate) fn test_database(host: nuono_storage::Database) -> Database {
    use nuono_host_ext::configuration::{
        ConfigurationResource, ConfigurationResourceDefinition, OverridePatch,
        PluginConfigurationSnapshot,
    };
    use nuono_plugin::Plugin;
    use nuono_plugin::db::PluginDataStore;
    use nuono_plugin::error::{NuonoError, Result as HostResult};
    use nuono_plugin::identity::{CanonicalGroup, IdentityAccess};
    use nuono_storage::plugin_overrides::OverrideTarget;
    struct Configuration {
        host: nuono_storage::Database,
    }
    impl Configuration {
        async fn snapshot(
            &self,
            group: &CanonicalGroup,
            actor: Option<&IdentityAccess>,
        ) -> HostResult<PluginConfigurationSnapshot> {
            PluginDataStore::require_group(&self.host, group).await?;
            if let Some(actor) = actor {
                self.host.require_plugin_identity(actor).await?;
            }
            let (policy, _field_policy, global, _scope, row) = self
                .host
                .plugin_configuration_snapshot("wuwann", Some(OverrideTarget::Group(group.id)))
                .await?;
            let mut values: serde_json::Map<String, serde_json::Value> = crate::WuWaNNPlugin
                .describe()
                .config_fields
                .into_iter()
                .map(|f| (f.key, f.default))
                .collect();
            values.extend(global.values);
            let permitted = row.as_ref().filter(|_| policy.allow_group_overrides);
            if let Some(row) = permitted {
                let patch: serde_json::Map<String, serde_json::Value> =
                    serde_json::from_str(&row.config_patch_json)?;
                values.extend(patch);
            }
            let can_configure = if let Some(actor) = actor {
                let tx = PluginDataStore::begin_for_plugin(&self.host, "wuwann").await?;
                let allowed = tx
                    .require_group_configuration(actor, group, None)
                    .await
                    .is_ok();
                tx.rollback().await?;
                allowed
            } else {
                false
            };
            PluginDataStore::require_group(&self.host, group).await?;
            Ok(PluginConfigurationSnapshot {
                values: values.into(),
                enabled: policy.enabled && permitted.and_then(|r| r.enabled).unwrap_or(true),
                can_configure,
                override_id: row.as_ref().map(|r| r.id),
                revision: row.as_ref().map_or(0, |r| r.revision),
                config_version: policy.config_version,
            })
        }
    }
    #[async_trait::async_trait]
    impl nuono_host_ext::configuration::PluginConfigurationAccess for Configuration {
        async fn configuration_resource_snapshot(
            &self,
            _key: &str,
        ) -> HostResult<ConfigurationResource> {
            Err(NuonoError::ConfigValidation(
                "鸣潮目录资源已迁入插件 KV 存储".into(),
            ))
        }
        async fn configuration_resource_definition(
            &self,
            _key: &str,
        ) -> HostResult<ConfigurationResourceDefinition> {
            Err(NuonoError::ConfigValidation(
                "鸣潮目录资源已迁入插件 KV 存储".into(),
            ))
        }
        async fn verify_group_role(
            &self,
            _candidates: nuono_host_ext::configuration::GroupConfigurationCandidates,
        ) -> HostResult<Option<nuono_host_ext::configuration::PlatformRoleProof>> {
            Ok(None)
        }
        async fn group_configuration_for_task(
            &self,
            group: &CanonicalGroup,
        ) -> HostResult<PluginConfigurationSnapshot> {
            self.snapshot(group, None).await
        }
        async fn group_configuration(
            &self,
            actor: &IdentityAccess,
            group: &CanonicalGroup,
        ) -> HostResult<PluginConfigurationSnapshot> {
            self.snapshot(group, Some(actor)).await
        }
        async fn save_group_configuration(
            &self,
            access: &IdentityAccess,
            group: &CanonicalGroup,
            patch: OverridePatch,
        ) -> HostResult<PluginConfigurationSnapshot> {
            let fields = crate::WuWaNNPlugin.describe().config_fields;
            for key in patch.set_config.keys().chain(patch.remove_config.iter()) {
                let field = fields
                    .iter()
                    .find(|field| field.key == *key && field.group_scoped)
                    .ok_or_else(|| NuonoError::ConfigValidation("字段不允许群覆盖".into()))?;
                if let Some(value) = patch.set_config.get(key) {
                    nuono_app::config_validation::validate_config_field_value(key, value, field)
                        .map_err(NuonoError::ConfigValidation)?;
                }
            }
            if !patch.set_service.is_empty() || !patch.remove_service.is_empty() {
                return Err(NuonoError::ConfigValidation(
                    "fixture未声明群服务覆盖".into(),
                ));
            }
            let user_id = access
                .active_registered_user_id()?
                .ok_or_else(|| NuonoError::PermissionDenied("请先绑定框架账号".into()))?;
            let actor = nuono_app::configuration::ConfigurationActor {
                user_id,
                mode: nuono_app::configuration::ConfigurationMode::VerifiedIdentity {
                    access: Box::new(access.clone()),
                    group: Box::new(group.clone()),
                    role: None,
                },
            };
            self.host
                .save_plugin_override(&actor, "wuwann", OverrideTarget::Group(group.id), patch)
                .await?;
            self.snapshot(group, Some(access)).await
        }
    }
    Database::for_plugin(host.clone(), "wuwann")
        .with_configuration_access(std::sync::Arc::new(Configuration { host }))
}

#[cfg(test)]
pub(crate) async fn test_fixture(
    namespace: &str,
) -> (
    nuono_storage::Database,
    super::WwRepository,
    crate::identity::ResolvedOwner,
) {
    use nuono_plugin::{
        RuntimeBotRoute,
        domain::{IdentityKind, IdentityRef, IdentityScheme, Platform},
    };
    let host = nuono_storage::test_support::test_db(4).await;
    super::register_test_storage(&host).await;
    let repository = super::WwRepository::new(test_database(host.clone())).with_subscriptions(
        nuono_plugin_test::sqlite_subscriptions(host.clone(), "wuwann"),
    );
    let native = crate::identity::NativeOwner::new(
        RuntimeBotRoute::new("onebot", namespace, "bot"),
        IdentityRef::new(
            Platform::OneBot,
            IdentityKind::User,
            IdentityScheme::Native,
            "catalog-fixture",
            None::<String>,
        )
        .unwrap(),
    )
    .unwrap();
    let account = host
        .create_user(nuono_storage::db::NewUser {
            username: "catalog_admin".into(),
            email: None,
            password: "catalog-fixture-password".into(),
            role: "owner".into(),
            status: "active".into(),
            email_verified: false,
        })
        .await
        .unwrap();
    let identity = host
        .resolve_plugin_identity(native.identity())
        .await
        .unwrap();
    use nuono_plugin_orm::sea_orm::ConnectionTrait;
    host.orm().execute_raw(nuono_plugin_orm::sea_orm::Statement::from_sql_and_values(host.backend(),"UPDATE nuono_platform_identities SET user_id=$1,verified_at_ms=$2,revision=revision+1 WHERE id=$3",[account.id.into(),chrono::Utc::now().timestamp_millis().into(),identity.identity_id.into()])).await.unwrap();
    let owner = repository.resolve_owner(&native).await.unwrap();
    (host, repository, owner)
}
