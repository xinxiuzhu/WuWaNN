//! 鸣潮数据归属解析：直接以 Nuono 内部 64 位 `user_id` 作为业务主键，不再维护冗余的 `ww_players` 表。
//!
//! 后台主动推送所需的原生机器人路由快照保存在宿主 `nuono_plugin_kv`（`owner_routes` 集合），
//! 并在账号合并时随 `IdentityParticipant` 一并迁移。

use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use chrono::Utc;
use nuono_plugin::{Database, RuntimeBotRoute, db::Transaction, identity::IdentityAccess};
use nuono_plugin_orm::{
    DatabaseOrmExt, OrmDatabase, OrmTransaction, TransactionOrmExt,
    sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, Statement},
};
use serde::{Deserialize, Serialize};

use super::{WwRepository, action_state::account_collection, aggregate_bindings::bindings};
use crate::identity::{NativeOwner, ResolvedOwner};

pub(crate) const OWNER_ROUTES_COLLECTION: &str = "owner_routes";
pub(crate) const OWNER_ROUTES_KEY: &str = "routes";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnerRouteBook {
    pub schema_version: u32,
    pub routes: BTreeMap<i64, RuntimeBotRoute>,
}

#[async_trait::async_trait]
pub(crate) trait OwnerConnection: Send + Sync {
    type Orm<'a>: ConnectionTrait + 'a
    where
        Self: 'a;

    fn orm_conn(&self) -> Self::Orm<'_>;
    async fn require_access(&self, access: &IdentityAccess) -> Result<()>;
    async fn identity_access(&self, id: i64) -> Result<IdentityAccess>;
    async fn load_route_book(&self, user_id: i64) -> Result<Option<OwnerRouteBook>>;
}

#[async_trait::async_trait]
impl OwnerConnection for Database {
    type Orm<'a> = OrmDatabase<'a>;

    fn orm_conn(&self) -> Self::Orm<'_> {
        self.orm()
    }
    async fn require_access(&self, access: &IdentityAccess) -> Result<()> {
        Ok(self.require_identity(access).await?)
    }
    async fn identity_access(&self, id: i64) -> Result<IdentityAccess> {
        Ok(self.identity_access_by_id(id).await?)
    }
    async fn load_route_book(&self, user_id: i64) -> Result<Option<OwnerRouteBook>> {
        let Some(record) = self
            .state_record(
                &account_collection(OWNER_ROUTES_COLLECTION, user_id)?,
                OWNER_ROUTES_KEY,
            )
            .await?
        else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_value(record.value)?))
    }
}

#[async_trait::async_trait]
impl OwnerConnection for Transaction {
    type Orm<'a> = OrmTransaction<'a>;

    fn orm_conn(&self) -> Self::Orm<'_> {
        self.orm()
    }
    async fn require_access(&self, access: &IdentityAccess) -> Result<()> {
        Ok(self.require_identity(access).await?)
    }
    async fn identity_access(&self, id: i64) -> Result<IdentityAccess> {
        Ok(self.identity_access_by_id(id).await?)
    }
    async fn load_route_book(&self, user_id: i64) -> Result<Option<OwnerRouteBook>> {
        let Some(record) = self
            .state_record(
                &account_collection(OWNER_ROUTES_COLLECTION, user_id)?,
                OWNER_ROUTES_KEY,
            )
            .await?
        else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_value(record.value)?))
    }
}

impl WwRepository {
    pub async fn ensure_administrator(&self, owner: &ResolvedOwner) -> anyhow::Result<()> {
        self.ensure_owner_current(owner).await?;
        anyhow::ensure!(
            self.db.is_administrator(&owner.access).await?,
            "抱歉，该功能仅限管理员使用。"
        );
        self.ensure_owner_current(owner).await
    }

    /// 仅读取已有归属快照（不主动写入路由记录），避免公开访客查询产生多余副作用。
    pub async fn owner_for_native(&self, native: &NativeOwner) -> Result<Option<ResolvedOwner>> {
        let access = self.db.resolve_identity(native.identity()).await?;
        let user_id = access.active_user_id()?;
        let has_routes = self.db.load_route_book(user_id).await?.is_some();
        let has_bindings = if has_routes {
            true
        } else {
            bindings::Entity::find()
                .filter(bindings::Column::OwnerUserId.eq(user_id))
                .one(&self.db.orm())
                .await?
                .is_some()
        };
        if !has_bindings {
            return Ok(None);
        }
        Ok(Some(ResolvedOwner {
            native: native.clone(),
            storage_key: user_id,
            revision: access.revision,
            access,
        }))
    }

    /// 解析当前发送者的 Nuono 内部 `user_id`，并登记其平台投递路由供后台提醒复用。
    pub async fn resolve_owner(&self, native: &NativeOwner) -> Result<ResolvedOwner> {
        let access = self.db.resolve_identity(native.identity()).await?;
        let user_id = access.active_user_id()?;
        let routes_col = account_collection(OWNER_ROUTES_COLLECTION, user_id)?;
        let key = OWNER_ROUTES_KEY;

        for _ in 0..5 {
            let tx = self.db.begin().await?;
            tx.require_identity(&access).await?;
            let existing = tx.state_record(&routes_col, key).await?;
            match existing {
                Some(record) => {
                    let mut book: OwnerRouteBook = serde_json::from_value(record.value.clone())?;
                    if book.routes.get(&access.identity_id) == Some(native.route()) {
                        tx.commit().await?;
                        break;
                    }
                    book.routes
                        .insert(access.identity_id, native.route().clone());
                    ensure!(book.routes.len() <= 128, "鸣潮投递路由数量超过限制");
                    let updated = tx
                        .state_compare_exchange(
                            &routes_col,
                            key,
                            &record.stamp(),
                            1,
                            serde_json::to_value(&book)?,
                            None,
                        )
                        .await?;
                    if updated.is_some() {
                        tx.commit().await?;
                        break;
                    }
                }
                None => {
                    let mut routes = BTreeMap::new();
                    routes.insert(access.identity_id, native.route().clone());
                    let book = OwnerRouteBook {
                        schema_version: 1,
                        routes,
                    };
                    let created = tx
                        .state_create(&routes_col, key, 1, serde_json::to_value(&book)?, None)
                        .await?;
                    if created.is_some() {
                        tx.commit().await?;
                        break;
                    }
                }
            }
        }

        Ok(ResolvedOwner {
            native: native.clone(),
            storage_key: user_id,
            revision: access.revision,
            access,
        })
    }

    pub async fn owner_for_key(&self, user_id: i64) -> Result<Option<ResolvedOwner>> {
        Self::owner_on(&self.db, user_id).await
    }

    pub async fn resolve_stored_owner(&self, user_id: i64) -> Result<Option<ResolvedOwner>> {
        self.owner_for_key(user_id).await
    }

    pub(crate) async fn owner_on(
        db: &impl OwnerConnection,
        user_id: i64,
    ) -> Result<Option<ResolvedOwner>> {
        let Some(book) = db.load_route_book(user_id).await? else {
            return Ok(None);
        };
        for (identity_id, route) in book.routes {
            let access = match db.identity_access(identity_id).await {
                Ok(value) => value,
                Err(_) => continue,
            };
            if access.active_user_id().ok() != Some(user_id) {
                continue;
            }
            let native = NativeOwner::new(route, access.identity.clone())?;
            return Ok(Some(ResolvedOwner {
                native,
                storage_key: user_id,
                revision: access.revision,
                access,
            }));
        }
        Ok(None)
    }

    pub(crate) async fn owner_for_route(
        &self,
        user_id: i64,
        route: &RuntimeBotRoute,
    ) -> Result<Option<ResolvedOwner>> {
        let Some(book) = self.db.load_route_book(user_id).await? else {
            return Ok(None);
        };
        for (identity_id, saved_route) in book.routes {
            if &saved_route != route {
                continue;
            }
            let access = match self.db.identity_access_by_id(identity_id).await {
                Ok(value) => value,
                Err(_) => continue,
            };
            if access.active_user_id().ok() != Some(user_id) {
                continue;
            }
            return Ok(Some(ResolvedOwner {
                native: NativeOwner::new(saved_route, access.identity.clone())?,
                storage_key: user_id,
                revision: access.revision,
                access,
            }));
        }
        Ok(None)
    }

    pub async fn ensure_owner_current(&self, owner: &ResolvedOwner) -> Result<()> {
        Self::ensure_owner_on(&self.db, owner).await
    }

    pub(crate) async fn ensure_owner_on(
        db: &impl OwnerConnection,
        owner: &ResolvedOwner,
    ) -> Result<()> {
        db.require_access(&owner.access).await?;
        let active = owner.access.active_user_id()?;
        ensure!(
            active == owner.storage_key() && owner.access.revision == owner.revision(),
            "鸣潮数据归属已变化"
        );
        Ok(())
    }

    pub(crate) async fn lock_owner_on(
        db: &impl OwnerConnection,
        owner: &ResolvedOwner,
    ) -> Result<()> {
        Self::ensure_owner_on(db, owner).await
    }

    /// 校验群或个人 `nuono_entitlements` 准入权益（用于 `ww登录` 快捷入口透传前校验）。
    pub async fn verify_login_entitlement(
        &self,
        owner: &ResolvedOwner,
        group_target: Option<&crate::native_delivery::NativeNotificationTarget>,
    ) -> Result<()> {
        let now_ms = Utc::now().timestamp_millis();
        let backend = self.db.orm().get_database_backend();

        if let Some(target) = group_target {
            if let Ok(group) = self.ensure_group(target).await {
                let decision = nuono_host_ext::core_seams::check_group_entitlement(
                    &nuono_host_ext::core_seams::GroupEntitlementQuery::for_group(group.id)
                        .with_plugin("wuwann")
                        .with_feature("login"),
                )
                .await;
                if !decision.is_allowed() {
                    return Err(crate::utils::error_reply::user_error(
                        "当前群尚未开通机器人服务权益，请先开通群授权或私聊机器人使用登录功能。",
                    ));
                }

                // 若 `nuono_entitlements` 中存在本群的 `group:bot_access` 权益记录，必须至少有一条生效且未过期。
                let any_group_entitlement = self
                    .db
                    .orm()
                    .query_one_raw(Statement::from_sql_and_values(
                        backend,
                        "SELECT id FROM nuono_entitlements \
                         WHERE subject_type = 'group' AND subject_id = $1 AND feature_key = $2 \
                         LIMIT 1",
                        [
                            group.id.into(),
                            nuono_host_ext::core_seams::FEATURE_GROUP_BOT_ACCESS.into(),
                        ],
                    ))
                    .await?;
                if any_group_entitlement.is_some() {
                    let active_group_entitlement = self
                        .db
                        .orm()
                        .query_one_raw(Statement::from_sql_and_values(
                            backend,
                            "SELECT id FROM nuono_entitlements \
                             WHERE subject_type = 'group' AND subject_id = $1 AND feature_key = $2 \
                             AND status = 'active' AND starts_at_ms <= $3 \
                             AND (expires_at_ms IS NULL OR expires_at_ms > $3) \
                             LIMIT 1",
                            [
                                group.id.into(),
                                nuono_host_ext::core_seams::FEATURE_GROUP_BOT_ACCESS.into(),
                                now_ms.into(),
                            ],
                        ))
                        .await?;
                    if active_group_entitlement.is_none() {
                        return Err(crate::utils::error_reply::user_error(
                            "当前群的服务权益已过期或已撤销，暂不可在群内发起登录。",
                        ));
                    }
                }
            }
            return Ok(());
        }

        // 私聊场景：若部署要求个人授权，或用户存在已过期/撤销的 `user:private_bot` 记录则拦截。
        let user_id = owner.storage_key();
        let any_user_entitlement = self
            .db
            .orm()
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                "SELECT id FROM nuono_entitlements \
                 WHERE subject_type = 'user' AND subject_id = $1 AND feature_key = $2 \
                 LIMIT 1",
                [
                    user_id.into(),
                    nuono_host_ext::core_seams::FEATURE_USER_PRIVATE_BOT.into(),
                ],
            ))
            .await?;
        let requires_personal = nuono_host_ext::core_seams::requires_assistant_grant();
        if requires_personal || any_user_entitlement.is_some() {
            let active_user_entitlement = self
                .db
                .orm()
                .query_one_raw(Statement::from_sql_and_values(
                    backend,
                    "SELECT id FROM nuono_entitlements \
                     WHERE subject_type = 'user' AND subject_id = $1 AND feature_key = $2 \
                     AND status = 'active' AND starts_at_ms <= $3 \
                     AND (expires_at_ms IS NULL OR expires_at_ms > $3) \
                     LIMIT 1",
                    [
                        user_id.into(),
                        nuono_host_ext::core_seams::FEATURE_USER_PRIVATE_BOT.into(),
                        now_ms.into(),
                    ],
                ))
                .await?;
            if active_user_entitlement.is_none() {
                return Err(crate::utils::error_reply::user_error(
                    "当前账号尚未开通或已过期私聊服务权益，暂不可发起登录。",
                ));
            }
        }
        Ok(())
    }
}
