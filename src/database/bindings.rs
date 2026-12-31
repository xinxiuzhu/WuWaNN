use super::{WwRepository, aggregate_bindings::bindings as entity};
use crate::identity::ResolvedOwner;
use anyhow::{Result, anyhow, ensure};
use nuono_plugin_orm::DatabaseOrmExt;
use nuono_plugin_orm::TransactionOrmExt;
use nuono_plugin_orm::sea_orm::{
    ActiveValue::Set,
    ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
    sea_query::{Expr, OnConflict},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    pub owner_user_id: i64,
    pub game_uid: String,
    pub server_id: Option<String>,
    pub is_default: bool,
}
impl From<entity::Model> for Binding {
    fn from(row: entity::Model) -> Self {
        Self {
            owner_user_id: row.owner_user_id,
            game_uid: row.game_uid,
            server_id: Some(row.server_id),
            is_default: row.is_default,
        }
    }
}
impl WwRepository {
    /// A UID is not globally unique. Unqualified lookups must have exactly one match.
    pub(crate) async fn resolve_binding_on(
        db: &impl ConnectionTrait,
        owner: i64,
        uid: &str,
        server: Option<&str>,
    ) -> Result<Option<entity::Model>> {
        Self::resolve_binding_state_on(db, owner, uid, server, true).await
    }
    /// Historical imports retain their binding row after an explicit detach.
    pub(crate) async fn resolve_stored_binding_on(
        db: &impl ConnectionTrait,
        owner: i64,
        uid: &str,
        server: Option<&str>,
    ) -> Result<Option<entity::Model>> {
        Self::resolve_binding_state_on(db, owner, uid, server, false).await
    }
    async fn resolve_binding_state_on(
        db: &impl ConnectionTrait,
        owner: i64,
        uid: &str,
        server: Option<&str>,
        bound_only: bool,
    ) -> Result<Option<entity::Model>> {
        let (uid, selected_server) = uid
            .split_once('@')
            .map_or((uid, None), |(uid, server)| (uid, Some(server)));
        ensure!(
            server.is_none() || selected_server.is_none() || server == selected_server,
            "鸣潮区服选择不一致"
        );
        let server = server.or(selected_server);
        let mut query = entity::Entity::find()
            .filter(entity::Column::OwnerUserId.eq(owner))
            .filter(entity::Column::GameUid.eq(uid));
        if bound_only {
            query = query.filter(entity::Column::IsBound.eq(true));
        }
        if let Some(server) = server {
            ensure!(!server.trim().is_empty(), "请明确指定鸣潮区服");
            query = query.filter(entity::Column::ServerId.eq(server));
        }
        let mut rows = query.limit(2).all(db).await?;
        ensure!(
            rows.len() <= 1,
            "同一 UID 存在多个区服，请使用 UID@区服 或明确绑定 ID"
        );
        Ok(rows.pop())
    }
    pub(crate) async fn require_binding_on(
        db: &impl ConnectionTrait,
        binding: &Binding,
    ) -> Result<entity::Model> {
        Self::resolve_binding_on(
            db,
            binding.owner_user_id,
            &binding.game_uid,
            binding.server_id.as_deref(),
        )
        .await?
        .ok_or_else(|| anyhow!("尚未绑定该鸣潮 UID 与区服"))
    }
    pub async fn binding_for_owner(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
    ) -> Result<Option<Binding>> {
        self.binding_for_owner_on_server(owner, uid, None).await
    }
    pub async fn binding_for_owner_on_server(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        server: Option<&str>,
    ) -> Result<Option<Binding>> {
        self.ensure_owner_current(owner).await?;
        Ok(
            Self::resolve_binding_on(&self.db.orm(), owner.storage_key(), uid, server)
                .await?
                .map(Into::into),
        )
    }
    pub async fn binding_by_id_for_owner(
        &self,
        owner: &ResolvedOwner,
        id: i64,
    ) -> Result<Option<Binding>> {
        self.ensure_owner_current(owner).await?;
        Ok(entity::Entity::find_by_id(id)
            .filter(entity::Column::OwnerUserId.eq(owner.storage_key()))
            .filter(entity::Column::IsBound.eq(true))
            .one(&self.db.orm())
            .await?
            .map(Into::into))
    }
    pub async fn default_binding_for_owner(
        &self,
        owner: &ResolvedOwner,
    ) -> Result<Option<Binding>> {
        self.default_binding(owner).await
    }
    pub async fn bindings_for_owner(&self, owner: &ResolvedOwner) -> Result<Vec<Binding>> {
        self.ensure_owner_current(owner).await?;
        Ok(entity::Entity::find()
            .filter(entity::Column::OwnerUserId.eq(owner.storage_key()))
            .filter(entity::Column::IsBound.eq(true))
            .order_by_desc(entity::Column::IsDefault)
            .order_by_desc(entity::Column::UpdatedAt)
            .order_by_asc(entity::Column::ServerId)
            .order_by_asc(entity::Column::GameUid)
            .all(&self.db.orm())
            .await?
            .into_iter()
            .map(Into::into)
            .collect())
    }
    pub async fn set_default_binding(&self, owner: &ResolvedOwner, uid: &str) -> Result<()> {
        self.set_default_binding_in_group(owner, uid, None).await
    }
    pub async fn set_default_binding_in_group(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        target: Option<&crate::native_delivery::NativeNotificationTarget>,
    ) -> Result<()> {
        self.set_default_binding_on_server(owner, uid, None, target)
            .await
    }
    pub async fn set_default_binding_on_server(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        server: Option<&str>,
        target: Option<&crate::native_delivery::NativeNotificationTarget>,
    ) -> Result<()> {
        let group = if let Some(target) = target {
            super::groups::require_group_owner(owner, target)?;
            Some(self.ensure_group(target).await?)
        } else {
            None
        };
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        let row = Self::resolve_binding_on(&tx.orm(), owner.storage_key(), uid, server)
            .await?
            .ok_or_else(|| anyhow!("尚未绑定鸣潮 UID {uid}"))?;
        Self::clear_default(&tx.orm(), owner.storage_key()).await?;
        entity::Entity::update_many()
            .col_expr(entity::Column::IsDefault, Expr::value(true))
            .col_expr(
                entity::Column::UpdatedAt,
                Expr::value(super::storage_scalars::store_time(chrono::Utc::now())),
            )
            .filter(entity::Column::Id.eq(row.id))
            .exec(&tx.orm())
            .await?;
        if let Some(group) = group {
            tx.require_group(&group).await?;
            Self::save_group_binding_on(&tx.orm(), group.id, row.id, true).await?;
        }
        tx.commit().await?;
        Ok(())
    }
    pub async fn delete_binding(&self, owner: &ResolvedOwner, uid: &str) -> Result<()> {
        self.delete_binding_on_server(owner, uid, None).await
    }

    /// 彻底删除指定鸣潮 UID 及其全部本地数据（面板、声骸、抽卡、排行、群关联与推送订阅）。
    pub async fn delete_binding_on_server(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        server: Option<&str>,
    ) -> Result<()> {
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        let row = Self::resolve_binding_on(&tx.orm(), owner.storage_key(), uid, server)
            .await?
            .ok_or_else(|| anyhow!("尚未绑定鸣潮 UID {uid}"))?;
        let detached_kuro_id = row.kuro_account_id.clone();
        Self::delete_bindings_and_children_on(&tx.orm(), &[row.id]).await?;
        if row.is_default
            && let Some(next) = entity::Entity::find()
                .filter(entity::Column::OwnerUserId.eq(owner.storage_key()))
                .filter(entity::Column::IsBound.eq(true))
                .order_by_desc(entity::Column::UpdatedAt)
                .order_by_asc(entity::Column::Id)
                .one(&tx.orm())
                .await?
        {
            entity::Entity::update_many()
                .col_expr(entity::Column::IsDefault, Expr::value(true))
                .filter(entity::Column::Id.eq(next.id))
                .exec(&tx.orm())
                .await?;
        }
        let still_linked = if let Some(kuro_id) = detached_kuro_id.as_deref() {
            entity::Entity::find()
                .filter(entity::Column::OwnerUserId.eq(owner.storage_key()))
                .filter(entity::Column::IsBound.eq(true))
                .filter(entity::Column::KuroAccountId.eq(kuro_id))
                .one(&tx.orm())
                .await?
                .is_some()
        } else {
            true
        };
        tx.commit().await?;
        if let Some(kuro_id) = detached_kuro_id
            && !still_linked
        {
            self.mark_kuro_accounts_detached(owner, [kuro_id]).await;
        }
        self.mark_roles_detached(owner, [(row.game_uid.clone(), row.server_id.clone())])
            .await;
        self.delete_role_level_profile(owner, &row.game_uid, Some(&row.server_id))
            .await;
        if self.subscriptions.is_configured() {
            let subject = super::subscriptions::role_subject_key(&row.game_uid, &row.server_id);
            let _ = self
                .subscriptions
                .remove_by_subject(None, &subject, Some(owner.storage_key()))
                .await;
        }
        Ok(())
    }

    /// 彻底删除名下全部已绑定鸣潮角色及其全部本地数据。
    pub async fn delete_all_bindings(&self, owner: &ResolvedOwner) -> Result<u64> {
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        let rows = entity::Entity::find()
            .select_only()
            .columns([
                entity::Column::Id,
                entity::Column::GameUid,
                entity::Column::ServerId,
                entity::Column::KuroAccountId,
            ])
            .filter(entity::Column::OwnerUserId.eq(owner.storage_key()))
            .filter(entity::Column::IsBound.eq(true))
            .into_tuple::<(i64, String, String, Option<String>)>()
            .all(&tx.orm())
            .await?;
        let ids: Vec<i64> = rows.iter().map(|(id, _, _, _)| *id).collect();
        let detached_kuro_ids: Vec<String> = rows
            .iter()
            .filter_map(|(_, _, _, kuro_id)| kuro_id.clone())
            .collect();
        Self::delete_bindings_and_children_on(&tx.orm(), &ids).await?;
        tx.commit().await?;
        self.mark_kuro_accounts_detached(owner, detached_kuro_ids)
            .await;
        self.mark_roles_detached(
            owner,
            rows.iter()
                .map(|(_, game_uid, server_id, _)| (game_uid.clone(), server_id.clone())),
        )
        .await;
        for (_, game_uid, server_id, _) in &rows {
            self.delete_role_level_profile(owner, game_uid, Some(server_id))
                .await;
            if self.subscriptions.is_configured() {
                let subject = super::subscriptions::role_subject_key(game_uid, server_id);
                let _ = self
                    .subscriptions
                    .remove_by_subject(None, &subject, Some(owner.storage_key()))
                    .await;
            }
        }
        Ok(ids.len() as u64)
    }

    /// 彻底清理绑定行及其关联的群成员、声骸、角色面板、排行与抽卡记录。
    async fn delete_bindings_and_children_on(tx: &impl ConnectionTrait, ids: &[i64]) -> Result<()> {
        use super::{
            aggregate_bindings::{character_echoes, characters},
            aggregate_gacha::records,
            aggregate_group_members::entity as group_members,
            aggregate_rankings::entity as rankings,
        };
        for ids in ids.chunks(200) {
            group_members::Entity::delete_many()
                .filter(group_members::Column::BindingId.is_in(ids.iter().copied()))
                .exec(tx)
                .await?;
            character_echoes::Entity::delete_many()
                .filter(character_echoes::Column::BindingId.is_in(ids.iter().copied()))
                .exec(tx)
                .await?;
            characters::Entity::delete_many()
                .filter(characters::Column::BindingId.is_in(ids.iter().copied()))
                .exec(tx)
                .await?;
            rankings::Entity::delete_many()
                .filter(rankings::Column::BindingId.is_in(ids.iter().copied()))
                .exec(tx)
                .await?;
            records::Entity::delete_many()
                .filter(records::Column::BindingId.is_in(ids.iter().copied()))
                .exec(tx)
                .await?;
            entity::Entity::delete_many()
                .filter(entity::Column::Id.is_in(ids.iter().copied()))
                .exec(tx)
                .await?;
        }
        Ok(())
    }

    pub async fn upsert_binding(&self, owner: &ResolvedOwner, binding: &Binding) -> Result<()> {
        ensure!(
            binding.owner_user_id == owner.storage_key(),
            "鸣潮绑定所有者不匹配"
        );
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        if binding.is_default {
            Self::clear_default(&tx.orm(), binding.owner_user_id).await?;
        }
        Self::save_binding(&tx.orm(), binding).await?;
        tx.commit().await?;
        self.clear_detached_roles(
            owner,
            [(binding.game_uid.clone(), binding.server_id.clone())],
        )
        .await;
        Ok(())
    }
    pub(super) async fn clear_default(db: &impl ConnectionTrait, owner: i64) -> Result<()> {
        entity::Entity::update_many()
            .col_expr(entity::Column::IsDefault, Expr::value(false))
            .col_expr(
                entity::Column::UpdatedAt,
                Expr::value(super::storage_scalars::store_time(chrono::Utc::now())),
            )
            .filter(entity::Column::OwnerUserId.eq(owner))
            .filter(entity::Column::IsDefault.eq(true))
            .exec(db)
            .await?;
        Ok(())
    }
    pub(super) async fn save_binding(db: &impl ConnectionTrait, binding: &Binding) -> Result<i64> {
        let server = binding
            .server_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| anyhow!("绑定鸣潮 UID 前必须明确区服"))?;
        ensure!(
            binding.owner_user_id > 0 && !binding.game_uid.trim().is_empty(),
            "鸣潮绑定身份无效"
        );
        let now = super::storage_scalars::store_time(chrono::Utc::now());
        entity::Entity::insert(entity::ActiveModel {
            owner_user_id: Set(binding.owner_user_id),
            game_uid: Set(binding.game_uid.clone()),
            server_id: Set(server.to_owned()),
            is_default: Set(binding.is_default),
            is_bound: Set(true),
            created_at: Set(now),
            updated_at: Set(now),
            ..Default::default()
        })
        .on_conflict(
            OnConflict::columns([
                entity::Column::OwnerUserId,
                entity::Column::ServerId,
                entity::Column::GameUid,
            ])
            .update_columns([
                entity::Column::IsDefault,
                entity::Column::IsBound,
                entity::Column::UpdatedAt,
            ])
            .to_owned(),
        )
        .exec_without_returning(db)
        .await?;
        Ok(Self::require_binding_on(db, binding).await?.id)
    }
    pub async fn default_binding(&self, owner: &ResolvedOwner) -> Result<Option<Binding>> {
        self.ensure_owner_current(owner).await?;
        if let Some(default) = entity::Entity::find()
            .filter(entity::Column::OwnerUserId.eq(owner.storage_key()))
            .filter(entity::Column::IsBound.eq(true))
            .filter(entity::Column::IsDefault.eq(true))
            .one(&self.db.orm())
            .await?
        {
            return Ok(Some(default.into()));
        }
        // 兜底：若存在已绑定 UID 但暂无默认标记（如历史删除默认号或异常状态），自动取最近一条已绑定账号，避免误报未绑定。
        Ok(entity::Entity::find()
            .filter(entity::Column::OwnerUserId.eq(owner.storage_key()))
            .filter(entity::Column::IsBound.eq(true))
            .order_by_desc(entity::Column::UpdatedAt)
            .order_by_asc(entity::Column::ServerId)
            .order_by_asc(entity::Column::GameUid)
            .one(&self.db.orm())
            .await?
            .map(Into::into))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_delivery::NativeNotificationTarget;
    use nuono_plugin::domain::DeliveryTarget;

    #[tokio::test]
    async fn same_uid_servers_keep_preferences_jobs_and_subscription_cursors_separate() {
        let (_host, repository, owner) =
            super::super::compact_catalog::test_fixture("binding-scopes").await;
        let binding = |server: &str, is_default| Binding {
            owner_user_id: owner.storage_key(),
            game_uid: "100000001".into(),
            server_id: Some(server.into()),
            is_default,
        };
        repository
            .upsert_binding(&owner, &binding("asia", true))
            .await
            .unwrap();
        repository
            .upsert_binding(&owner, &binding("europe", false))
            .await
            .unwrap();
        assert!(
            repository
                .binding_for_owner(&owner, "100000001")
                .await
                .is_err()
        );
        assert!(
            repository
                .set_default_binding(&owner, "100000001")
                .await
                .is_err()
        );
        assert!(
            repository
                .delete_binding(&owner, "100000001")
                .await
                .is_err()
        );
        assert_eq!(
            repository.default_binding(&owner).await.unwrap(),
            Some(binding("asia", true))
        );
        let asia = repository
            .user_preferences(&owner, "100000001@asia")
            .await
            .unwrap();
        let europe = repository
            .user_preferences(&owner, "100000001@europe")
            .await
            .unwrap();
        assert_ne!(asia.binding_id, europe.binding_id);
        let now = chrono::Utc::now();
        repository
            .set_stamina_preferences(&owner, "100000001@asia", Some(200), None, now)
            .await
            .unwrap();
        assert_eq!(
            repository
                .user_preferences(&owner, "100000001@asia")
                .await
                .unwrap()
                .stamina_threshold,
            200
        );
        assert_eq!(
            repository
                .user_preferences(&owner, "100000001@europe")
                .await
                .unwrap()
                .stamina_threshold,
            235
        );
        let target = NativeNotificationTarget::new(
            owner.native().route().clone(),
            DeliveryTarget::actor(owner.native().identity().clone()).unwrap(),
        )
        .unwrap();
        repository
            .set_stamina_target(&owner, "100000001@asia", &target, true, now)
            .await
            .unwrap();
        assert_eq!(
            repository
                .stamina_targets(&owner, "100000001@asia", 0, 10)
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(
            repository
                .stamina_targets(&owner, "100000001@europe", 0, 10)
                .await
                .unwrap()
                .is_empty()
        );
        let stale_job = repository
            .stamina_job(&owner, "100000001@asia")
            .await
            .unwrap()
            .unwrap();
        repository
            .set_stamina_preferences(&owner, "100000001@asia", Some(210), None, now)
            .await
            .unwrap();
        assert!(
            repository
                .claim_stamina_job(&owner, &stale_job, now)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            !repository
                .save_stamina_observation(&owner, &stale_job, 220, Some("stale"), now)
                .await
                .unwrap()
        );
        let stamina = repository
            .stamina_targets(&owner, "100000001@asia", 0, 10)
            .await
            .unwrap()
            .pop()
            .unwrap();
        let job = repository
            .stamina_job(&owner, "100000001@asia")
            .await
            .unwrap()
            .unwrap();
        assert!(
            repository
                .mark_stamina_sent(&owner, &job, &stamina, "stamina-episode", now)
                .await
                .unwrap()
        );
        let current = repository
            .stamina_targets(&owner, "100000001@asia", 0, 10)
            .await
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(current.last_episode_key.as_deref(), Some("stamina-episode"));
        use super::super::aggregate_gacha::records;
        let at = super::super::storage_scalars::store_time(now);
        records::Entity::insert(records::ActiveModel {
            id: Set("retained-pull".into()),
            binding_id: Set(asia.binding_id),
            sequence: Set(1),
            pool_id: Set(1),
            position: Set(1),
            resource_id: Set(1512),
            quality_level: Set(5),
            resource_type: Set("角色".into()),
            name: Set("莉莉".into()),
            item_count: Set(1),
            pulled_at: Set("2026-11-12 09:03:32".into()),
            timezone_offset_minutes: Set(None),
            external_id: Set(None),
            id_namespace: Set(None),
            gacha_id: Set(None),
            source: Set("fixture".into()),
            source_order: Set(0),
            extra_json: Set(serde_json::json!({}).into()),
            origin_json: Set(None),
            deleted: Set(false),
            created_at: Set(at),
            updated_at: Set(at),
        })
        .exec_without_returning(&repository.db.orm())
        .await
        .unwrap();
        repository
            .delete_binding_on_server(&owner, "100000001", Some("asia"))
            .await
            .unwrap();
        assert_eq!(
            repository.bindings_for_owner(&owner).await.unwrap(),
            vec![binding("europe", true)]
        );
        assert!(
            repository
                .stamina_job(&owner, "100000001@europe")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            entity::Entity::find_by_id(asia.binding_id)
                .one(&repository.db.orm())
                .await
                .unwrap()
                .is_none(),
            "删除绑定后应彻底删除绑定记录"
        );
        assert!(
            records::Entity::find_by_id("retained-pull")
                .one(&repository.db.orm())
                .await
                .unwrap()
                .is_none(),
            "删除绑定后应同步删除名下抽卡记录"
        );
        assert!(
            repository
                .binding_for_owner_on_server(&owner, "100000001", Some("asia"))
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(repository.delete_all_bindings(&owner).await.unwrap(), 1);
        assert_eq!(repository.delete_all_bindings(&owner).await.unwrap(), 0);
        assert!(
            entity::Entity::find_by_id(europe.binding_id)
                .one(&repository.db.orm())
                .await
                .unwrap()
                .is_none(),
            "删除全部绑定后应彻底清理剩余绑定记录"
        );
        // 重新绑定后应恢复干净的新记录，不再复用旧缓存。
        repository
            .upsert_binding(&owner, &binding("asia", true))
            .await
            .unwrap();
        assert_ne!(
            repository
                .user_preferences(&owner, "100000001@asia")
                .await
                .unwrap()
                .binding_id,
            asia.binding_id
        );
        assert!(
            repository
                .stamina_targets(&owner, "100000001@asia", 0, 10)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn deleted_role_is_not_resurrected_by_passive_sync_until_relogin() {
        use crate::database::RoleSyncMode;
        use crate::integrations::kuro::KuroRoleSummary;

        let (_host, repository, owner) =
            super::super::compact_catalog::test_fixture("delete-no-resurrect").await;
        let roles = vec![
            KuroRoleSummary {
                uid: "115920443".into(),
                name: "大号".into(),
                server_id: Some("76402e5b20be2c39f095a152090afddc".into()),
                level: 80,
                world_level: 8,
            },
            KuroRoleSummary {
                uid: "137727981".into(),
                name: "小号".into(),
                server_id: Some("76402e5b20be2c39f095a152090afddc".into()),
                level: 60,
                world_level: 6,
            },
        ];
        repository
            .sync_kuro_roles(&owner, "kuro_u1", &roles, None)
            .await
            .unwrap();
        assert_eq!(
            repository.bindings_for_owner(&owner).await.unwrap().len(),
            2
        );

        // 同一库洛账号下删除小号，被动同步绝不能把它自动拉回。
        repository
            .delete_binding(&owner, "137727981")
            .await
            .unwrap();
        assert_eq!(
            repository.bindings_for_owner(&owner).await.unwrap().len(),
            1
        );
        assert!(
            repository
                .cached_role_level_profile(
                    &owner,
                    "137727981",
                    Some("76402e5b20be2c39f095a152090afddc")
                )
                .await
                .is_none()
        );

        let synced = repository
            .sync_kuro_roles_with_mode(&owner, "kuro_u1", &roles, None, RoleSyncMode::SkipDetached)
            .await
            .unwrap();
        assert_eq!(synced.len(), 1);
        assert_eq!(synced[0].game_uid, "115920443");
        assert_eq!(
            repository.bindings_for_owner(&owner).await.unwrap().len(),
            1
        );

        // 主动重新登录后才重新同步回来。
        repository
            .sync_kuro_roles(&owner, "kuro_u1", &roles, None)
            .await
            .unwrap();
        assert_eq!(
            repository.bindings_for_owner(&owner).await.unwrap().len(),
            2
        );
    }
}
