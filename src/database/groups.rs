use std::collections::{BTreeMap, BTreeSet};

use super::{
    WwRepository, aggregate_bindings::bindings, aggregate_group_members::entity as members,
};
use crate::{
    identity::ResolvedOwner,
    native_delivery::NativeNotificationTarget,
    utils::error_reply::{user_ensure, user_error},
};
use anyhow::{Result, anyhow, ensure};
use chrono::Utc;
use nuono_host_ext::configuration::OverridePatch;
use nuono_plugin::{
    domain::{ConversationRef, DeliveryTarget},
    identity::CanonicalGroup,
};
use nuono_plugin_orm::{DatabaseOrmExt, TransactionOrmExt, sea_orm};
use sea_orm::{
    ActiveValue::Set,
    ColumnTrait, ConnectionTrait, EntityTrait, FromQueryResult, QueryFilter, QueryOrder,
    QuerySelect,
    sea_query::{Expr, ExprTrait, JoinType, OnConflict, Query},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupPolicy {
    pub target: NativeNotificationTarget,
    pub group_id: i64,
    pub group_revision: i64,
    pub rank_requires_login: Option<bool>,
    pub revision: i64,
}
impl GroupPolicy {
    pub fn requires_login(&self, global: bool) -> bool {
        self.rank_requires_login.unwrap_or(global)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, FromQueryResult)]
pub struct GroupMember {
    pub id: i64,
    pub binding_id: i64,
    pub owner_user_id: i64,
    pub game_uid: String,
    pub server_id: Option<String>,
    pub verified: bool,
}

pub(crate) fn group_conversation(target: &NativeNotificationTarget) -> Result<ConversationRef> {
    match &target.target {
        DeliveryTarget::Conversation { conversation }
            if !matches!(conversation, ConversationRef::Direct { .. }) =>
        {
            Ok(conversation.clone())
        }
        DeliveryTarget::Channel { channel, parent } => {
            Ok(ConversationRef::channel(channel.clone(), parent.clone())?)
        }
        _ => Err(user_error("请在群聊或频道中使用该指令。")),
    }
}
pub(crate) fn require_group_owner(
    owner: &ResolvedOwner,
    target: &NativeNotificationTarget,
) -> Result<()> {
    group_conversation(target)?;
    target.validate_for_owner(owner)
}

impl WwRepository {
    pub async fn ensure_group(&self, target: &NativeNotificationTarget) -> Result<CanonicalGroup> {
        let group = self
            .db
            .resolve_group(&group_conversation(target)?)
            .await?
            .ok_or_else(|| anyhow!("群会话尚未登记"))?;
        user_ensure!(group.enabled, "该群已停用。");
        Ok(group)
    }
    pub(crate) async fn find_native_group(
        &self,
        target: &NativeNotificationTarget,
    ) -> Result<Option<CanonicalGroup>> {
        Ok(self.db.find_group(&group_conversation(target)?).await?)
    }
    pub async fn group_policy(&self, target: &NativeNotificationTarget) -> Result<GroupPolicy> {
        let group = self.ensure_group(target).await?;
        let config = self.db.group_configuration_for_task(&group).await?;
        user_ensure!(config.enabled, "本群已停用鸣潮插件。");
        Ok(GroupPolicy {
            target: target.clone(),
            group_id: group.id,
            group_revision: group.revision,
            rank_requires_login: config
                .values
                .get("rank_requires_login")
                .and_then(serde_json::Value::as_bool),
            revision: config.revision,
        })
    }
    pub async fn set_group_rank_policy(
        &self,
        owner: &ResolvedOwner,
        target: &NativeNotificationTarget,
        requires_login: Option<bool>,
    ) -> Result<()> {
        require_group_owner(owner, target)?;
        self.ensure_owner_current(owner).await?;
        let group = self.ensure_group(target).await?;
        let current = self.db.group_configuration(&owner.access, &group).await?;
        user_ensure!(
            current.can_configure,
            "抱歉，你没有配置本群鸣潮功能的权限。"
        );
        let mut patch = OverridePatch {
            expected_id: current.override_id,
            expected_revision: current.revision,
            config_version: current.config_version,
            ..Default::default()
        };
        if let Some(value) = requires_login {
            patch
                .set_config
                .insert("rank_requires_login".into(), value.into());
        } else {
            patch.remove_config.push("rank_requires_login".into());
        }
        self.db
            .save_group_configuration(&owner.access, &group, patch)
            .await?;
        Ok(())
    }
    pub(crate) async fn require_group_configurator(
        &self,
        owner: &ResolvedOwner,
        target: &NativeNotificationTarget,
    ) -> Result<CanonicalGroup> {
        require_group_owner(owner, target)?;
        self.ensure_owner_current(owner).await?;
        let group = self.ensure_group(target).await?;
        user_ensure!(
            self.db
                .group_configuration(&owner.access, &group)
                .await?
                .can_configure,
            "抱歉，你没有配置本群鸣潮功能的权限。"
        );
        Ok(group)
    }
    /// Automatic enrollment retains an explicit leave. Only an explicit join can reactivate it.
    pub(crate) async fn save_group_binding_on(
        db: &impl ConnectionTrait,
        group_id: i64,
        binding_id: i64,
        reactivate: bool,
    ) -> Result<u64> {
        Self::save_group_binding_state_on(db, group_id, binding_id, true, reactivate).await
    }
    async fn save_group_binding_state_on(
        db: &impl ConnectionTrait,
        group_id: i64,
        binding_id: i64,
        enabled: bool,
        replace: bool,
    ) -> Result<u64> {
        ensure!(
            bindings::Entity::find_by_id(binding_id)
                .filter(bindings::Column::IsBound.eq(true))
                .one(db)
                .await?
                .is_some(),
            "群关系所引用的 UID 绑定已解除"
        );
        let now = super::storage_scalars::store_time(Utc::now());
        let inserted = members::Entity::insert(members::ActiveModel {
            group_id: Set(group_id),
            binding_id: Set(binding_id),
            enabled: Set(enabled),
            revision: Set(1),
            created_at: Set(now),
            updated_at: Set(now),
            ..Default::default()
        })
        .on_conflict(OnConflict::new().do_nothing().to_owned())
        .exec_without_returning(db)
        .await?;
        if inserted == 0 && replace {
            members::Entity::update_many()
                .col_expr(members::Column::Enabled, Expr::value(enabled))
                .col_expr(
                    members::Column::Revision,
                    Expr::col(members::Column::Revision).add(1),
                )
                .col_expr(members::Column::UpdatedAt, Expr::value(now))
                .filter(members::Column::GroupId.eq(group_id))
                .filter(members::Column::BindingId.eq(binding_id))
                .exec(db)
                .await?;
        }
        Ok(inserted)
    }
    pub async fn join_group_binding(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        target: &NativeNotificationTarget,
    ) -> Result<()> {
        require_group_owner(owner, target)?;
        let group = self.ensure_group(target).await?;
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        tx.require_group(&group).await?;
        let binding = Self::resolve_binding_on(&tx.orm(), owner.storage_key(), uid, None)
            .await?
            .ok_or_else(|| anyhow!("尚未绑定鸣潮 UID {uid}"))?;
        Self::save_group_binding_on(&tx.orm(), group.id, binding.id, true).await?;
        tx.commit().await?;
        Ok(())
    }

    /// 静默将当前用户在群内拥有的全部有效绑定登记进本群排行成员表；若用户曾主动退出群排行则保持退出状态。
    pub async fn auto_enroll_owner_bindings_in_group(
        &self,
        owner: &ResolvedOwner,
        target: &NativeNotificationTarget,
    ) -> Result<usize> {
        if require_group_owner(owner, target).is_err() {
            return Ok(0);
        }
        let Ok(group) = self.ensure_group(target).await else {
            return Ok(0);
        };
        let existing_subquery = Query::select()
            .column(members::Column::BindingId)
            .from(members::Entity)
            .and_where(members::Column::GroupId.eq(group.id))
            .to_owned();
        let pending = bindings::Entity::find()
            .filter(bindings::Column::OwnerUserId.eq(owner.storage_key()))
            .filter(bindings::Column::IsBound.eq(true))
            .filter(bindings::Column::Id.not_in_subquery(existing_subquery))
            .all(&self.db.orm())
            .await?;
        if pending.is_empty() {
            return Ok(0);
        }
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        tx.require_group(&group).await?;
        let mut enrolled = 0usize;
        for row in pending {
            if Self::save_group_binding_on(&tx.orm(), group.id, row.id, false).await? > 0 {
                enrolled += 1;
            }
        }
        tx.commit().await?;
        Ok(enrolled)
    }

    /// 根据本群当前平台成员 ID 列表，将已在机器人绑定过鸣潮但尚未登记到本群的群友自动纳入群排行。
    ///
    /// 仅匹配尚未存在于 `wuwa_group_members` 的绑定记录，绝不重新激活已主动退出群排行（`enabled = false`）的成员。
    pub async fn sync_group_members_from_platform_ids(
        &self,
        actor: &ResolvedOwner,
        target: &NativeNotificationTarget,
        platform_user_ids: &BTreeSet<String>,
    ) -> Result<usize> {
        if platform_user_ids.is_empty() || require_group_owner(actor, target).is_err() {
            return Ok(0);
        }
        let Ok(group) = self.ensure_group(target).await else {
            return Ok(0);
        };
        let platform = target.target.platform();
        let mut by_owner = BTreeMap::<i64, Vec<i64>>::new();
        let mut cursor = 0_i64;
        let mut scanned = 0usize;
        loop {
            let existing_subquery = Query::select()
                .column(members::Column::BindingId)
                .from(members::Entity)
                .and_where(members::Column::GroupId.eq(group.id))
                .to_owned();
            let page = bindings::Entity::find()
                .select_only()
                .columns([bindings::Column::Id, bindings::Column::OwnerUserId])
                .filter(bindings::Column::IsBound.eq(true))
                .filter(bindings::Column::Id.gt(cursor))
                .filter(bindings::Column::Id.not_in_subquery(existing_subquery))
                .order_by_asc(bindings::Column::Id)
                .limit(256)
                .into_tuple::<(i64, i64)>()
                .all(&self.db.orm())
                .await?;
            if page.is_empty() {
                break;
            }
            for (binding_id, owner_user_id) in page {
                cursor = binding_id;
                scanned += 1;
                by_owner.entry(owner_user_id).or_default().push(binding_id);
            }
            if scanned >= 4096 {
                break;
            }
        }
        if by_owner.is_empty() {
            return Ok(0);
        }
        let mut matched_binding_ids = Vec::new();
        for (owner_user_id, binding_ids) in by_owner {
            let Ok(Some(owner)) = self.owner_for_key(owner_user_id).await else {
                continue;
            };
            let in_group = owner.access.bound_identities.iter().any(|identity| {
                identity.platform() == platform
                    && platform_user_ids.contains(identity.value().as_str())
            });
            if in_group {
                matched_binding_ids.extend(binding_ids);
            }
        }
        if matched_binding_ids.is_empty() {
            return Ok(0);
        }
        let tx = self.db.begin().await?;
        tx.require_group(&group).await?;
        let mut enrolled = 0usize;
        for binding_id in matched_binding_ids {
            if Self::save_group_binding_on(&tx.orm(), group.id, binding_id, false)
                .await
                .unwrap_or(0)
                > 0
            {
                enrolled += 1;
            }
        }
        tx.commit().await?;
        Ok(enrolled)
    }
    pub async fn leave_group_bindings(
        &self,
        owner: &ResolvedOwner,
        uid: Option<&str>,
        target: &NativeNotificationTarget,
    ) -> Result<u64> {
        require_group_owner(owner, target)?;
        let group = self.ensure_group(target).await?;
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        tx.require_group(&group).await?;
        let bindings = if let Some(uid) = uid {
            vec![
                Self::resolve_binding_on(&tx.orm(), owner.storage_key(), uid, None)
                    .await?
                    .ok_or_else(|| anyhow!("尚未绑定鸣潮 UID {uid}"))?,
            ]
        } else {
            bindings::Entity::find()
                .filter(bindings::Column::IsBound.eq(true))
                .filter(bindings::Column::OwnerUserId.eq(owner.storage_key()))
                .all(&tx.orm())
                .await?
        };
        let mut removed = 0;
        for binding in bindings {
            let changed = members::Entity::update_many()
                .col_expr(members::Column::Enabled, Expr::value(false))
                .col_expr(
                    members::Column::Revision,
                    Expr::col(members::Column::Revision).add(1),
                )
                .col_expr(
                    members::Column::UpdatedAt,
                    Expr::value(super::storage_scalars::store_time(Utc::now())),
                )
                .filter(members::Column::GroupId.eq(group.id))
                .filter(members::Column::BindingId.eq(binding.id))
                .filter(members::Column::Enabled.eq(true))
                .exec(&tx.orm())
                .await?;
            removed += changed.rows_affected;
            Self::save_group_binding_state_on(&tx.orm(), group.id, binding.id, false, false)
                .await?;
        }
        tx.commit().await?;
        Ok(removed)
    }
    pub async fn remove_group_uid(
        &self,
        owner: &ResolvedOwner,
        target: &NativeNotificationTarget,
        uid: &str,
    ) -> Result<u64> {
        let group = self.require_group_configurator(owner, target).await?;
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        tx.require_group_configuration(&owner.access, &group)
            .await?;
        let (uid, server) = uid
            .split_once('@')
            .map_or((uid, None), |(uid, server)| (uid, Some(server)));
        let mut select = Query::select()
            .column(bindings::Column::Id)
            .from(bindings::Entity)
            .and_where(bindings::Column::GameUid.eq(uid))
            .to_owned();
        if let Some(server) = server {
            select.and_where(bindings::Column::ServerId.eq(server));
        }
        let changed = members::Entity::update_many()
            .col_expr(members::Column::Enabled, Expr::value(false))
            .col_expr(
                members::Column::Revision,
                Expr::col(members::Column::Revision).add(1),
            )
            .col_expr(
                members::Column::UpdatedAt,
                Expr::value(super::storage_scalars::store_time(Utc::now())),
            )
            .filter(members::Column::GroupId.eq(group.id))
            .filter(members::Column::BindingId.in_subquery(select))
            .filter(members::Column::Enabled.eq(true))
            .exec(&tx.orm())
            .await?
            .rows_affected;
        tx.commit().await?;
        Ok(changed)
    }
    pub async fn own_group_uids(
        &self,
        owner: &ResolvedOwner,
        target: &NativeNotificationTarget,
    ) -> Result<Vec<String>> {
        require_group_owner(owner, target)?;
        self.ensure_owner_current(owner).await?;
        let group = self.ensure_group(target).await?;
        let query = Query::select()
            .column((bindings::Entity, bindings::Column::GameUid))
            .from(members::Entity)
            .join(
                JoinType::InnerJoin,
                bindings::Entity,
                Expr::col((bindings::Entity, bindings::Column::Id))
                    .equals((members::Entity, members::Column::BindingId)),
            )
            .and_where(Expr::col((members::Entity, members::Column::GroupId)).eq(group.id))
            .and_where(Expr::col((members::Entity, members::Column::Enabled)).eq(true))
            .and_where(Expr::col((bindings::Entity, bindings::Column::IsBound)).eq(true))
            .and_where(
                Expr::col((bindings::Entity, bindings::Column::OwnerUserId))
                    .eq(owner.storage_key()),
            )
            .order_by(
                (bindings::Entity, bindings::Column::GameUid),
                sea_orm::Order::Asc,
            )
            .to_owned();
        Ok(self
            .db
            .orm()
            .query_all_raw(self.db.orm().get_database_backend().build(&query))
            .await?
            .iter()
            .map(|r| r.try_get("", "game_uid"))
            .collect::<std::result::Result<Vec<String>, _>>()?)
    }
    pub async fn group_member_page(
        &self,
        target: &NativeNotificationTarget,
        after: i64,
        limit: u64,
        global_requires_login: bool,
    ) -> Result<Vec<GroupMember>> {
        ensure!(
            after >= 0 && (1..=128).contains(&limit),
            "群关系分页参数无效"
        );
        let policy = self.group_policy(target).await?;
        let mut query = Query::select()
            .column((members::Entity, members::Column::Id))
            .column((members::Entity, members::Column::BindingId))
            .columns([
                (bindings::Entity, bindings::Column::OwnerUserId),
                (bindings::Entity, bindings::Column::GameUid),
                (bindings::Entity, bindings::Column::ServerId),
                (bindings::Entity, bindings::Column::Verified),
            ])
            .from(members::Entity)
            .join(
                JoinType::InnerJoin,
                bindings::Entity,
                Expr::col((members::Entity, members::Column::BindingId))
                    .equals((bindings::Entity, bindings::Column::Id)),
            )
            .and_where(Expr::col((members::Entity, members::Column::GroupId)).eq(policy.group_id))
            .and_where(Expr::col((members::Entity, members::Column::Enabled)).eq(true))
            .and_where(Expr::col((bindings::Entity, bindings::Column::IsBound)).eq(true))
            .and_where(Expr::col((members::Entity, members::Column::Id)).gt(after))
            .order_by((members::Entity, members::Column::Id), sea_orm::Order::Asc)
            .limit(limit)
            .to_owned();
        if policy.requires_login(global_requires_login) {
            query.and_where(Expr::col((bindings::Entity, bindings::Column::Verified)).eq(true));
        }
        Ok(
            GroupMember::find_by_statement(self.db.orm().get_database_backend().build(&query))
                .all(&self.db.orm())
                .await?,
        )
    }
}

#[cfg(test)]
mod aggregate_tests {
    use super::*;
    use nuono_plugin::{
        Database, RuntimeBotRoute,
        domain::{IdentityKind, IdentityRef, IdentityScheme, Platform},
    };
    #[tokio::test]
    #[ignore = "requires SQLite test backend or isolated PostgreSQL"]
    async fn canonical_membership_survives_bot_route_change_and_automatic_enrollment_respects_leave()
     {
        let host = nuono_storage::test_support::test_db(4).await;
        crate::database::register_test_storage(&host).await;
        let repo = WwRepository::new(Database::for_plugin(host.clone(), "wuwann"));
        let route = RuntimeBotRoute::new("onebot", "membership-a", "bot-a");
        let identity = IdentityRef::new(
            Platform::OneBot,
            IdentityKind::User,
            IdentityScheme::Native,
            "membership-user",
            None::<String>,
        )
        .unwrap();
        let native = crate::identity::NativeOwner::new(route.clone(), identity.clone()).unwrap();
        let owner = repo.resolve_owner(&native).await.unwrap();
        let conversation = ConversationRef::group(
            IdentityRef::new(
                Platform::OneBot,
                IdentityKind::Group,
                IdentityScheme::Native,
                "membership-group",
                None::<String>,
            )
            .unwrap(),
        )
        .unwrap();
        let target = NativeNotificationTarget::new(
            route,
            DeliveryTarget::conversation(conversation.clone()).unwrap(),
        )
        .unwrap();
        let group = repo.ensure_group(&target).await.unwrap();
        let binding = super::super::Binding {
            owner_user_id: owner.storage_key(),
            game_uid: "123456789".into(),
            server_id: Some("server-a".into()),
            is_default: true,
        };
        let id = WwRepository::save_binding(&repo.db.orm(), &binding)
            .await
            .unwrap();
        repo.join_group_binding(&owner, &binding.game_uid, &target)
            .await
            .unwrap();
        assert_eq!(
            repo.leave_group_bindings(&owner, Some(&binding.game_uid), &target)
                .await
                .unwrap(),
            1
        );
        WwRepository::save_group_binding_on(&repo.db.orm(), group.id, id, false)
            .await
            .unwrap();
        assert!(
            repo.own_group_uids(&owner, &target)
                .await
                .unwrap()
                .is_empty()
        );
        let new_route = RuntimeBotRoute::new("onebot", "membership-b", "bot-b");
        let new_owner = repo
            .resolve_owner(&crate::identity::NativeOwner::new(new_route.clone(), identity).unwrap())
            .await
            .unwrap();
        let new_target = NativeNotificationTarget::new(
            new_route,
            DeliveryTarget::conversation(conversation).unwrap(),
        )
        .unwrap();
        assert_eq!(repo.ensure_group(&new_target).await.unwrap().id, group.id);
        repo.join_group_binding(&new_owner, &binding.game_uid, &new_target)
            .await
            .unwrap();
        assert_eq!(
            repo.own_group_uids(&owner, &target).await.unwrap(),
            vec![binding.game_uid]
        );
        host.shutdown().await.unwrap();
    }
}
