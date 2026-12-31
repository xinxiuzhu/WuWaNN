//! 鸣潮角色绑定与外部库洛账号锚点（`wuwa_bindings.kuro_account_id`）的关联读写。
//!
//! `kuro_account_id` 统一存放库洛侧稳定的外部 `userId`（TEXT），绝不存放 `kurohead` 内部自增主键。
use nuono_plugin_orm::DatabaseOrmExt;
use nuono_plugin_orm::TransactionOrmExt;

use super::{Account, Binding, WwRepository, action_state, aggregate_bindings::bindings};
use crate::identity::ResolvedOwner;
use crate::integrations::kuro::KuroRoleSummary;
use anyhow::{Result, ensure};
use nuono_plugin_orm::sea_orm::{
    ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, sea_query::Expr,
};
use std::collections::BTreeSet;

const DETACHED_KURO_ACCOUNTS_COLLECTION: &str = "detached_kuro_accounts";
const DETACHED_KURO_ACCOUNTS_KEY: &str = "ids";
const DETACHED_ROLES_COLLECTION: &str = "detached_roles";
const DETACHED_ROLES_KEY: &str = "keys";
const ROLE_LEVEL_PROFILE_COLLECTION: &str = "role_level_profile";
const OWNER_DISPLAY_NAME_COLLECTION: &str = "owner_display_name";
const OWNER_DISPLAY_NAME_KEY: &str = "nick";

/// 账号级缓存的联觉等级与世界等级（供角色面板与刷新总览顶栏复用，避免每次查图额外打库街区接口）。
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub struct RoleLevelProfile {
    pub union_level: Option<u32>,
    pub world_level: Option<u32>,
    pub updated_at_ms: i64,
}

/// 从 `kurohead` 同步角色到 `wuwa_bindings` 时对已主动删除角色的处理策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoleSyncMode {
    /// 主动登录（`ww登录`）：重新启用全部角色绑定。
    IncludeDetached,
    /// 被动补齐（`ww查看` / `ww体力`）：跳过用户已主动删除的角色，绝不自动复活。
    SkipDetached,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundAccount {
    pub binding: Binding,
    pub account: Account,
    pub verified: bool,
}

impl WwRepository {
    pub async fn bound_account(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
    ) -> Result<Option<BoundAccount>> {
        self.bound_account_on_server(owner, uid, None).await
    }

    pub async fn bound_account_on_server(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        server: Option<&str>,
    ) -> Result<Option<BoundAccount>> {
        self.ensure_owner_current(owner).await?;
        let Some(binding) =
            Self::resolve_binding_on(&self.db.orm(), owner.storage_key(), uid, server).await?
        else {
            return Ok(None);
        };
        Ok(Self::bound_account_row(binding))
    }

    /// 返回当前用户已绑定且已锚定到外部库洛账号的去重 `kuro_account_id` 集合（纯本地查询）。
    pub async fn linked_kuro_account_ids(&self, owner: &ResolvedOwner) -> Result<BTreeSet<String>> {
        self.ensure_owner_current(owner).await?;
        let rows = bindings::Entity::find()
            .filter(bindings::Column::OwnerUserId.eq(owner.storage_key()))
            .filter(bindings::Column::IsBound.eq(true))
            .filter(bindings::Column::KuroAccountId.is_not_null())
            .all(&self.db.orm())
            .await?;
        Ok(rows
            .into_iter()
            .filter_map(|row| row.kuro_account_id)
            .collect())
    }

    /// 读取当前用户曾通过 `ww删除` 主动解绑的库洛外部账号 ID 集合，避免被动同步重复拉取或复活。
    pub async fn detached_kuro_account_ids(
        &self,
        owner: &ResolvedOwner,
    ) -> Result<BTreeSet<String>> {
        self.ensure_owner_current(owner).await?;
        let collection = action_state::account_collection(
            DETACHED_KURO_ACCOUNTS_COLLECTION,
            owner.storage_key(),
        )?;
        let Some(record) = self
            .db
            .state_record(&collection, DETACHED_KURO_ACCOUNTS_KEY)
            .await?
        else {
            return Ok(BTreeSet::new());
        };
        Ok(serde_json::from_value(record.value).unwrap_or_default())
    }

    /// 将主动解绑的库洛外部账号 ID 记入跳过列表（仅在解绑后该账号下已无任何有效绑定时调用）。
    pub(super) async fn mark_kuro_accounts_detached(
        &self,
        owner: &ResolvedOwner,
        account_ids: impl IntoIterator<Item = String>,
    ) {
        let to_add: Vec<String> = account_ids
            .into_iter()
            .filter(|id| !id.trim().is_empty())
            .collect();
        if to_add.is_empty() {
            return;
        }
        let Ok(collection) = action_state::account_collection(
            DETACHED_KURO_ACCOUNTS_COLLECTION,
            owner.storage_key(),
        ) else {
            return;
        };
        let mut current: BTreeSet<String> = self
            .db
            .state_record(&collection, DETACHED_KURO_ACCOUNTS_KEY)
            .await
            .ok()
            .flatten()
            .and_then(|r| serde_json::from_value(r.value).ok())
            .unwrap_or_default();
        current.extend(to_add);
        if let Ok(value) = serde_json::to_value(&current) {
            crate::web::upsert_state_record(
                &self.db,
                &collection,
                DETACHED_KURO_ACCOUNTS_KEY,
                value,
                None,
            )
            .await;
        }
    }

    /// 主动登录或手动重新绑定后，移除该库洛外部账号的解绑跳过标记。
    async fn clear_detached_kuro_account(&self, owner: &ResolvedOwner, account_id: &str) {
        let Ok(collection) = action_state::account_collection(
            DETACHED_KURO_ACCOUNTS_COLLECTION,
            owner.storage_key(),
        ) else {
            return;
        };
        let Ok(Some(record)) = self
            .db
            .state_record(&collection, DETACHED_KURO_ACCOUNTS_KEY)
            .await
        else {
            return;
        };
        let stamp = record.stamp();
        let mut current: BTreeSet<String> =
            serde_json::from_value(record.value).unwrap_or_default();
        if !current.remove(account_id) {
            return;
        }
        if current.is_empty() {
            let _ = self
                .db
                .state_delete_if(&collection, DETACHED_KURO_ACCOUNTS_KEY, &stamp)
                .await;
        } else if let Ok(value) = serde_json::to_value(&current) {
            let _ = self
                .db
                .state_compare_exchange(
                    &collection,
                    DETACHED_KURO_ACCOUNTS_KEY,
                    &stamp,
                    1,
                    value,
                    None,
                )
                .await;
        }
    }

    /// 读取当前用户曾通过 `ww删除` 主动删除的角色标识集合，避免同库洛账号下其他角色触发被动同步时复活。
    pub async fn detached_role_keys(&self, owner: &ResolvedOwner) -> Result<BTreeSet<String>> {
        self.ensure_owner_current(owner).await?;
        let collection =
            action_state::account_collection(DETACHED_ROLES_COLLECTION, owner.storage_key())?;
        let Some(record) = self
            .db
            .state_record(&collection, DETACHED_ROLES_KEY)
            .await?
        else {
            return Ok(BTreeSet::new());
        };
        Ok(serde_json::from_value(record.value).unwrap_or_default())
    }

    /// 记录用户主动删除的鸣潮角色（`uid@server`），防止被动同步自动拉回。
    pub(super) async fn mark_roles_detached(
        &self,
        owner: &ResolvedOwner,
        roles: impl IntoIterator<Item = (String, String)>,
    ) {
        let to_add: Vec<String> = roles
            .into_iter()
            .filter(|(uid, _)| !uid.trim().is_empty())
            .map(|(uid, server)| Self::role_level_profile_key(&uid, Some(&server)))
            .collect();
        if to_add.is_empty() {
            return;
        }
        let Ok(collection) =
            action_state::account_collection(DETACHED_ROLES_COLLECTION, owner.storage_key())
        else {
            return;
        };
        let mut current: BTreeSet<String> = self
            .db
            .state_record(&collection, DETACHED_ROLES_KEY)
            .await
            .ok()
            .flatten()
            .and_then(|r| serde_json::from_value(r.value).ok())
            .unwrap_or_default();
        current.extend(to_add);
        if let Ok(value) = serde_json::to_value(&current) {
            crate::web::upsert_state_record(&self.db, &collection, DETACHED_ROLES_KEY, value, None)
                .await;
        }
    }

    /// 主动登录或重新绑定后，移除对应角色的删除跳过标记。
    pub(super) async fn clear_detached_roles(
        &self,
        owner: &ResolvedOwner,
        roles: impl IntoIterator<Item = (String, Option<String>)>,
    ) {
        let keys_to_remove: Vec<String> = roles
            .into_iter()
            .filter(|(uid, _)| !uid.trim().is_empty())
            .flat_map(|(uid, server)| {
                let mut keys = vec![Self::role_level_profile_key(&uid, server.as_deref())];
                if server.is_some() {
                    keys.push(uid);
                }
                keys
            })
            .collect();
        if keys_to_remove.is_empty() {
            return;
        }
        let Ok(collection) =
            action_state::account_collection(DETACHED_ROLES_COLLECTION, owner.storage_key())
        else {
            return;
        };
        let Ok(Some(record)) = self.db.state_record(&collection, DETACHED_ROLES_KEY).await else {
            return;
        };
        let stamp = record.stamp();
        let mut current: BTreeSet<String> =
            serde_json::from_value(record.value).unwrap_or_default();
        let mut changed = false;
        for key in keys_to_remove {
            if current.remove(&key) {
                changed = true;
            }
        }
        if !changed {
            return;
        }
        if current.is_empty() {
            let _ = self
                .db
                .state_delete_if(&collection, DETACHED_ROLES_KEY, &stamp)
                .await;
        } else if let Ok(value) = serde_json::to_value(&current) {
            let _ = self
                .db
                .state_compare_exchange(&collection, DETACHED_ROLES_KEY, &stamp, 1, value, None)
                .await;
        }
    }

    /// 删除指定角色本地缓存的联觉等级与世界等级。
    pub(super) async fn delete_role_level_profile(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        server_id: Option<&str>,
    ) {
        let Ok(collection) =
            action_state::account_collection(ROLE_LEVEL_PROFILE_COLLECTION, owner.storage_key())
        else {
            return;
        };
        let key = Self::role_level_profile_key(uid, server_id);
        if let Ok(Some(record)) = self.db.state_record(&collection, &key).await {
            let _ = self
                .db
                .state_delete_if(&collection, &key, &record.stamp())
                .await;
        }
        if server_id.is_some()
            && let Ok(Some(record)) = self.db.state_record(&collection, uid).await
        {
            let _ = self
                .db
                .state_delete_if(&collection, uid, &record.stamp())
                .await;
        }
    }

    pub async fn default_bound_account(
        &self,
        owner: &ResolvedOwner,
    ) -> Result<Option<BoundAccount>> {
        self.ensure_owner_current(owner).await?;
        let Some(binding) = bindings::Entity::find()
            .filter(bindings::Column::OwnerUserId.eq(owner.storage_key()))
            .filter(bindings::Column::IsBound.eq(true))
            .filter(bindings::Column::IsDefault.eq(true))
            .one(&self.db.orm())
            .await?
        else {
            return Ok(None);
        };
        Ok(Self::bound_account_row(binding))
    }

    fn bound_account_row(binding: bindings::Model) -> Option<BoundAccount> {
        let account_id = binding.kuro_account_id.clone()?;
        let verified = binding.verified;
        let owner_user_id = binding.owner_user_id;
        Some(BoundAccount {
            binding: binding.into(),
            account: Account {
                owner_user_id,
                kuro_account_id: account_id,
                display_name: None,
            },
            verified,
        })
    }

    /// 核实同一 UID/区服归属于指定库洛外部账号 `kuro_user_id`。
    pub async fn verify_bound_account(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        expected_account_id: &str,
        server: Option<&str>,
    ) -> Result<bool> {
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        let Some(binding) =
            Self::resolve_binding_on(&tx.orm(), owner.storage_key(), uid, server).await?
        else {
            return Ok(false);
        };
        let changed = bindings::Entity::update_many()
            .col_expr(bindings::Column::Verified, Expr::value(true))
            .filter(bindings::Column::Id.eq(binding.id))
            .filter(bindings::Column::KuroAccountId.eq(expected_account_id))
            .exec(&tx.orm())
            .await?;
        tx.commit().await?;
        Ok(changed.rows_affected == 1)
    }

    pub async fn bind_account_role(
        &self,
        owner: &ResolvedOwner,
        account: &Account,
        binding: &Binding,
    ) -> Result<()> {
        self.bind_account_role_in_group(owner, account, binding, None)
            .await
    }

    pub async fn bind_account_role_in_group(
        &self,
        owner: &ResolvedOwner,
        account: &Account,
        binding: &Binding,
        target: Option<&crate::native_delivery::NativeNotificationTarget>,
    ) -> Result<()> {
        ensure!(
            account.owner_user_id == owner.storage_key()
                && account.owner_user_id == binding.owner_user_id,
            "鸣潮外部账号锚点与角色绑定的所有者不匹配"
        );
        let group = if let Some(target) = target {
            super::groups::require_group_owner(owner, target)?;
            Some(self.ensure_group(target).await?)
        } else {
            None
        };
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        if binding.is_default {
            Self::clear_default(&tx.orm(), binding.owner_user_id).await?;
        }
        let binding_id = Self::save_binding(&tx.orm(), binding).await?;
        Self::save_binding_account(&tx.orm(), binding, &account.kuro_account_id).await?;
        if let Some(group) = group {
            tx.require_group(&group).await?;
            Self::save_group_binding_on(&tx.orm(), group.id, binding_id, true).await?;
        }
        tx.commit().await?;
        self.clear_detached_kuro_account(owner, &account.kuro_account_id)
            .await;
        self.clear_detached_roles(
            owner,
            [(binding.game_uid.clone(), binding.server_id.clone())],
        )
        .await;
        Ok(())
    }

    /// 将 `kurohead` 查询到的鸣潮角色列表同步到 `wuwa_bindings`（主动登录路径，重新启用已解绑角色）。
    pub async fn sync_kuro_roles(
        &self,
        owner: &ResolvedOwner,
        kuro_user_id: &str,
        roles: &[KuroRoleSummary],
        target: Option<&crate::native_delivery::NativeNotificationTarget>,
    ) -> Result<Vec<Binding>> {
        self.sync_kuro_roles_with_mode(
            owner,
            kuro_user_id,
            roles,
            target,
            RoleSyncMode::IncludeDetached,
        )
        .await
    }

    /// 按指定策略将 `kurohead` 查询到的鸣潮角色列表同步到 `wuwa_bindings`，锚定到外部库洛 `kuro_user_id`。
    pub async fn sync_kuro_roles_with_mode(
        &self,
        owner: &ResolvedOwner,
        kuro_user_id: &str,
        roles: &[KuroRoleSummary],
        target: Option<&crate::native_delivery::NativeNotificationTarget>,
        mode: RoleSyncMode,
    ) -> Result<Vec<Binding>> {
        ensure!(!kuro_user_id.trim().is_empty(), "库洛外部账号 ID 不能为空");
        let group = if let Some(target) = target {
            super::groups::require_group_owner(owner, target)?;
            Some(self.ensure_group(target).await?)
        } else {
            None
        };
        let detached_roles = if mode == RoleSyncMode::SkipDetached {
            self.detached_role_keys(owner).await?
        } else {
            BTreeSet::new()
        };
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        let has_default = bindings::Entity::find()
            .filter(bindings::Column::OwnerUserId.eq(owner.storage_key()))
            .filter(bindings::Column::IsBound.eq(true))
            .filter(bindings::Column::IsDefault.eq(true))
            .one(&tx.orm())
            .await?
            .is_some();
        let mut synced = Vec::with_capacity(roles.len());
        for role in roles {
            if mode == RoleSyncMode::SkipDetached {
                let role_key = Self::role_level_profile_key(&role.uid, role.server_id.as_deref());
                if detached_roles.contains(&role_key) || detached_roles.contains(&role.uid) {
                    continue;
                }
                if let Some(existing) = Self::resolve_stored_binding_on(
                    &tx.orm(),
                    owner.storage_key(),
                    &role.uid,
                    role.server_id.as_deref(),
                )
                .await?
                    && !existing.is_bound
                {
                    continue;
                }
            }
            let binding = Binding {
                owner_user_id: owner.storage_key(),
                game_uid: role.uid.clone(),
                server_id: role.server_id.clone(),
                is_default: !has_default && synced.is_empty(),
            };
            let binding_id = Self::save_binding(&tx.orm(), &binding).await?;
            Self::save_binding_account(&tx.orm(), &binding, kuro_user_id).await?;
            if let Some(group) = &group {
                tx.require_group(group).await?;
                Self::save_group_binding_on(&tx.orm(), group.id, binding_id, false).await?;
            }
            synced.push(binding);
        }
        tx.commit().await?;
        for role in &synced {
            if let Some(src) = roles
                .iter()
                .find(|r| r.uid == role.game_uid && r.server_id == role.server_id)
            {
                let union_level = (src.level > 0).then_some(src.level);
                let world_level = (src.world_level > 0).then_some(src.world_level);
                if union_level.is_some() || world_level.is_some() {
                    self.save_role_level_profile(
                        owner,
                        &src.uid,
                        src.server_id.as_deref(),
                        union_level,
                        world_level,
                    )
                    .await;
                }
            }
        }
        if mode == RoleSyncMode::IncludeDetached {
            self.clear_detached_kuro_account(owner, kuro_user_id).await;
            self.clear_detached_roles(
                owner,
                roles
                    .iter()
                    .map(|role| (role.uid.clone(), role.server_id.clone())),
            )
            .await;
        }
        Ok(synced)
    }

    fn role_level_profile_key(uid: &str, server_id: Option<&str>) -> String {
        match server_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(server) => format!("{uid}@{server}"),
            None => uid.to_owned(),
        }
    }

    /// 读取本地缓存的鸣潮角色联觉等级与世界等级。
    pub async fn cached_role_level_profile(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        server_id: Option<&str>,
    ) -> Option<RoleLevelProfile> {
        let collection =
            action_state::account_collection(ROLE_LEVEL_PROFILE_COLLECTION, owner.storage_key())
                .ok()?;
        let key = Self::role_level_profile_key(uid, server_id);
        let record = match self.db.state_record(&collection, &key).await.ok().flatten() {
            Some(rec) => Some(rec),
            None if server_id.is_some() => {
                self.db.state_record(&collection, uid).await.ok().flatten()
            }
            None => None,
        }?;
        serde_json::from_value(record.value).ok()
    }

    /// 持久化缓存鸣潮角色的联觉等级与世界等级。
    pub async fn save_role_level_profile(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        server_id: Option<&str>,
        union_level: Option<u32>,
        world_level: Option<u32>,
    ) {
        if union_level.is_none() && world_level.is_none() {
            return;
        }
        let Ok(collection) =
            action_state::account_collection(ROLE_LEVEL_PROFILE_COLLECTION, owner.storage_key())
        else {
            return;
        };
        let profile = RoleLevelProfile {
            union_level,
            world_level,
            updated_at_ms: chrono::Utc::now().timestamp_millis(),
        };
        let Ok(value) = serde_json::to_value(profile) else {
            return;
        };
        let key = Self::role_level_profile_key(uid, server_id);
        crate::web::upsert_state_record(&self.db, &collection, &key, value, None).await;
    }

    /// 缓存用户在聊天事件中的最新展示昵称（供网页登录回调等无聊天事件场景出图复用）。
    pub async fn save_owner_display_name(&self, owner: &ResolvedOwner, nickname: &str) {
        let trimmed = nickname.trim();
        if trimmed.is_empty() {
            return;
        }
        let Ok(collection) =
            action_state::account_collection(OWNER_DISPLAY_NAME_COLLECTION, owner.storage_key())
        else {
            return;
        };
        crate::web::upsert_state_record(
            &self.db,
            &collection,
            OWNER_DISPLAY_NAME_KEY,
            serde_json::Value::String(trimmed.to_owned()),
            None,
        )
        .await;
    }

    /// 读取本地缓存的用户展示昵称。
    pub async fn cached_owner_display_name(&self, owner: &ResolvedOwner) -> Option<String> {
        let collection =
            action_state::account_collection(OWNER_DISPLAY_NAME_COLLECTION, owner.storage_key())
                .ok()?;
        let record = self
            .db
            .state_record(&collection, OWNER_DISPLAY_NAME_KEY)
            .await
            .ok()??;
        record
            .value
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    }

    pub(super) async fn save_binding_account(
        db: &impl ConnectionTrait,
        binding: &Binding,
        account_id: &str,
    ) -> Result<()> {
        ensure!(!account_id.trim().is_empty(), "库洛外部账号 ID 不能为空");
        let row = Self::require_binding_on(db, binding).await?;
        ensure!(
            row.server_id != "unassigned",
            "请先明确认领导入记录的区服，再关联库街区账号"
        );
        let changed = bindings::Entity::update_many()
            .col_expr(bindings::Column::KuroAccountId, Expr::value(account_id))
            .col_expr(bindings::Column::Verified, Expr::value(true))
            .filter(bindings::Column::Id.eq(row.id))
            .exec(db)
            .await?;
        ensure!(changed.rows_affected == 1, "鸣潮绑定已变化");
        Ok(())
    }
}
