//! 有界装备面板读取与声骸排行一致性校验。
use super::{
    Binding, WwRepository,
    aggregate_bindings::{bindings, character_echoes, characters},
    owners::OwnerConnection,
    panels::{detail_from_rows, load_echoes_map},
    storage_scalars::UtcMillis,
};
use crate::{charinfo::model::CharacterDetail, identity::ResolvedOwner};
use anyhow::{Context, Result, ensure};
use nuono_plugin_orm::DatabaseOrmExt;
use nuono_plugin_orm::sea_orm;
use nuono_plugin_orm::sea_orm::{
    ColumnTrait, ConnectionTrait, EntityTrait, FromQueryResult, QueryFilter, QueryOrder,
    QuerySelect,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct EchoPanelContext {
    binding_id: i64,
    revision: i64,
    roster_revision: i64,
    account_id: Option<String>,
    refresh_key: Option<String>,
    empty_cached_at: Option<UtcMillis>,
}
impl From<&bindings::Model> for EchoPanelContext {
    fn from(row: &bindings::Model) -> Self {
        Self {
            binding_id: row.id,
            revision: row.panel_revision,
            roster_revision: row.panel_roster_revision,
            account_id: row.panel_account_id.clone(),
            refresh_key: row.panel_refresh_key.clone(),
            empty_cached_at: row.panel_empty_cached_at,
        }
    }
}
#[derive(Clone, Debug)]
pub(crate) struct EchoRosterProof {
    pub(super) context: Option<EchoPanelContext>,
    pub(super) active_ids: Vec<u32>,
    pub role_ids: Vec<u32>,
}
#[derive(Clone, Debug, PartialEq, Eq, FromQueryResult, Serialize, Deserialize)]
pub(crate) struct EchoSnapshotStamp {
    pub character_id: i64,
    pub schema_version: i64,
    pub rules_version: i64,
    pub resource_version: String,
    pub panel_source: String,
    pub revision: i64,
    pub refresh_revision: i64,
    pub content_hash: String,
    pub checked_at: UtcMillis,
    pub changed_at: UtcMillis,
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct EchoRoleProof {
    pub role_id: u32,
    pub stamp: Option<EchoSnapshotStamp>,
}
/// 角色面板只读快照投影，隔离无关的绑定展示偏好。
#[derive(Clone, Debug)]
pub(crate) struct SnapshotRow {
    pub character_id: i64,
    pub schema_version: i64,
    pub rules_version: i64,
    pub resource_version: String,
    pub panel_source: String,
    pub revision: i64,
    pub refresh_revision: i64,
    pub content_hash: String,
    pub detail: CharacterDetail,
    pub checked_at: UtcMillis,
    pub changed_at: UtcMillis,
}
impl SnapshotRow {
    fn from_parts(row: characters::Model, echoes: &[character_echoes::Model]) -> Result<Self> {
        let detail = detail_from_rows(&row, echoes)?;
        Ok(Self {
            character_id: row.character_id,
            schema_version: row.panel_schema_version.context("面板版本缺失")?,
            rules_version: row.panel_rules_version.context("面板规则版本缺失")?,
            resource_version: row.panel_resource_version.context("面板资源版本缺失")?,
            panel_source: row.panel_source.context("面板数据来源缺失")?,
            revision: row.panel_revision.context("面板修订缺失")?,
            refresh_revision: row.panel_refresh_revision.context("面板刷新版本缺失")?,
            content_hash: row.panel_hash.context("面板摘要缺失")?,
            detail,
            checked_at: row.panel_checked_at.context("面板检查时间缺失")?,
            changed_at: row.panel_changed_at.context("面板更新时间缺失")?,
        })
    }
}
pub(crate) struct EchoCachedRole {
    pub role_id: u32,
    pub name: String,
    pub current_roster: bool,
    pub snapshot: Option<SnapshotRow>,
}
pub(crate) struct EchoReadBatch {
    pub roles: Vec<EchoCachedRole>,
    pub proofs: Vec<EchoRoleProof>,
}
fn stamp(row: &SnapshotRow) -> EchoSnapshotStamp {
    EchoSnapshotStamp {
        character_id: row.character_id,
        schema_version: row.schema_version,
        rules_version: row.rules_version,
        resource_version: row.resource_version.clone(),
        panel_source: row.panel_source.clone(),
        revision: row.revision,
        refresh_revision: row.refresh_revision,
        content_hash: row.content_hash.clone(),
        checked_at: row.checked_at,
        changed_at: row.changed_at,
    }
}
fn active(binding: &bindings::Model) -> nuono_plugin_orm::sea_orm::Select<characters::Entity> {
    characters::Entity::find()
        .filter(characters::Column::BindingId.eq(binding.id))
        .filter(characters::Column::RosterRevision.eq(binding.panel_roster_revision))
        .filter(characters::Column::RosterRevision.is_not_null())
}
fn panels(binding: &bindings::Model) -> nuono_plugin_orm::sea_orm::Select<characters::Entity> {
    characters::Entity::find()
        .filter(characters::Column::BindingId.eq(binding.id))
        .filter(characters::Column::PanelServerId.eq(&binding.server_id))
        .filter(characters::Column::PanelRevision.is_not_null())
}
fn stamp_query(binding: &bindings::Model) -> nuono_plugin_orm::sea_orm::Select<characters::Entity> {
    panels(binding)
        .select_only()
        .column(characters::Column::CharacterId)
        .column_as(characters::Column::PanelSchemaVersion, "schema_version")
        .column_as(characters::Column::PanelRulesVersion, "rules_version")
        .column_as(characters::Column::PanelResourceVersion, "resource_version")
        .column_as(characters::Column::PanelSource, "panel_source")
        .column_as(characters::Column::PanelRevision, "revision")
        .column_as(characters::Column::PanelRefreshRevision, "refresh_revision")
        .column_as(characters::Column::PanelHash, "content_hash")
        .column_as(characters::Column::PanelCheckedAt, "checked_at")
        .column_as(characters::Column::PanelChangedAt, "changed_at")
}
impl WwRepository {
    pub(crate) async fn echo_roster_proof(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
    ) -> Result<EchoRosterProof> {
        Self::echo_roster_proof_on(&self.db, owner, binding).await
    }
    pub(crate) async fn echo_roster_proof_on(
        db: &impl OwnerConnection,
        owner: &ResolvedOwner,
        binding: &Binding,
    ) -> Result<EchoRosterProof> {
        Self::ensure_owner_on(db, owner).await?;
        ensure!(
            binding.owner_user_id == owner.storage_key(),
            "声骸排行所有者不匹配"
        );
        let row = Self::require_binding_on(&db.orm_conn(), binding).await?;
        let active_ids = active(&row)
            .select_only()
            .column(characters::Column::CharacterId)
            .order_by_asc(characters::Column::CharacterId)
            .limit(1001)
            .into_tuple::<i64>()
            .all(&db.orm_conn())
            .await?;
        ensure!(active_ids.len() <= 1000, "角色面板数量超过声骸排行预算");
        let active_ids = active_ids
            .into_iter()
            .map(u32::try_from)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let cached_ids = panels(&row)
            .select_only()
            .column(characters::Column::CharacterId)
            .order_by_asc(characters::Column::CharacterId)
            .limit(1001)
            .into_tuple::<i64>()
            .all(&db.orm_conn())
            .await?;
        ensure!(cached_ids.len() <= 1000, "已存角色面板数量超过声骸排行预算");
        let mut all: BTreeSet<_> = active_ids.iter().copied().collect();
        for id in cached_ids {
            all.insert(u32::try_from(id)?);
        }
        ensure!(all.len() <= 1000, "角色面板数量超过声骸排行预算");
        Ok(EchoRosterProof {
            context: Some((&row).into()),
            active_ids,
            role_ids: all.into_iter().collect(),
        })
    }
    pub(crate) async fn echo_snapshot_batch(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        ids: &[u32],
    ) -> Result<EchoReadBatch> {
        self.ensure_owner_current(owner).await?;
        ensure!(
            binding.owner_user_id == owner.storage_key() && !ids.is_empty() && ids.len() <= 64,
            "声骸面板读取范围无效"
        );
        let binding = Self::require_binding_on(&self.db.orm(), binding).await?;
        let id_list: Vec<i64> = ids.iter().copied().map(i64::from).collect();
        let mut rows: BTreeMap<_, _> = characters::Entity::find()
            .filter(characters::Column::BindingId.eq(binding.id))
            .filter(characters::Column::CharacterId.is_in(id_list.iter().copied()))
            .all(&self.db.orm())
            .await?
            .into_iter()
            .map(|row| (row.character_id, row))
            .collect();
        let echoes_map = load_echoes_map(&self.db.orm(), binding.id, &id_list).await?;
        let mut roles = Vec::with_capacity(ids.len());
        let mut proofs = Vec::with_capacity(ids.len());
        for &role_id in ids {
            let row = rows
                .remove(&i64::from(role_id))
                .context("角色面板或列表已变化，请重新查询声骸排行")?;
            let current_roster = row.roster_revision == Some(binding.panel_roster_revision)
                && row.roster_revision.is_some();
            let raw_name = row.role_name.clone();
            let has_panel = row.panel_revision.is_some()
                && row.panel_server_id.as_deref() == Some(binding.server_id.as_str());
            ensure!(
                current_roster || has_panel,
                "角色面板或列表已变化，请重新查询声骸排行"
            );
            let snapshot = if has_panel {
                let echoes = echoes_map
                    .get(&row.character_id)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                Some(SnapshotRow::from_parts(row, echoes)?)
            } else {
                None
            };
            let name = if !raw_name.is_empty()
                && raw_name.len() <= 512
                && !raw_name.chars().any(char::is_control)
            {
                raw_name
            } else {
                format!("角色 ID {role_id}")
            };
            proofs.push(EchoRoleProof {
                role_id,
                stamp: snapshot.as_ref().map(stamp),
            });
            roles.push(EchoCachedRole {
                role_id,
                name,
                current_roster,
                snapshot,
            });
        }
        Ok(EchoReadBatch { roles, proofs })
    }
    async fn echo_snapshot_proofs_on(
        db: &impl ConnectionTrait,
        binding: &bindings::Model,
        ids: &[u32],
    ) -> Result<Vec<EchoRoleProof>> {
        let mut result = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(64) {
            let mut rows: BTreeMap<_, _> = stamp_query(binding)
                .filter(characters::Column::CharacterId.is_in(chunk.iter().copied().map(i64::from)))
                .into_model::<EchoSnapshotStamp>()
                .all(db)
                .await?
                .into_iter()
                .map(|stamp| (stamp.character_id, stamp))
                .collect();
            for &role_id in chunk {
                result.push(EchoRoleProof {
                    role_id,
                    stamp: rows.remove(&i64::from(role_id)),
                });
            }
        }
        Ok(result)
    }
    pub(crate) async fn echo_snapshot_proofs(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        ids: &[u32],
    ) -> Result<Vec<EchoRoleProof>> {
        self.ensure_owner_current(owner).await?;
        ensure!(
            binding.owner_user_id == owner.storage_key() && ids.len() <= 1000,
            "面板元数据读取范围无效"
        );
        let row = Self::require_binding_on(&self.db.orm(), binding).await?;
        let proofs = Self::echo_snapshot_proofs_on(&self.db.orm(), &row, ids).await?;
        self.ensure_owner_current(owner).await?;
        Ok(proofs)
    }
    pub(crate) async fn ensure_echo_read_current(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        roster: &EchoRosterProof,
        proofs: &[EchoRoleProof],
        default_selected: bool,
    ) -> Result<()> {
        Self::ensure_echo_read_current_on(
            &self.db,
            owner,
            binding,
            roster,
            proofs,
            default_selected,
        )
        .await
    }
    pub(crate) async fn ensure_echo_read_current_on(
        db: &impl OwnerConnection,
        owner: &ResolvedOwner,
        binding: &Binding,
        roster: &EchoRosterProof,
        proofs: &[EchoRoleProof],
        default_selected: bool,
    ) -> Result<()> {
        Self::ensure_owner_on(db, owner).await?;
        let row = Self::require_binding_on(&db.orm_conn(), binding).await?;
        ensure!(!default_selected || row.is_default, "默认鸣潮 UID 已变化");
        let current = Self::echo_roster_proof_on(db, owner, binding).await?;
        ensure!(
            current.context == roster.context
                && current.active_ids == roster.active_ids
                && current.role_ids == roster.role_ids,
            "角色列表或刷新状态已变化，请重新查询声骸排行"
        );
        let mut ids = proofs.iter().map(|p| p.role_id).collect::<Vec<_>>();
        ids.sort_unstable();
        ensure!(ids == roster.role_ids, "声骸排行面板证明不完整");
        let expected: BTreeMap<_, _> = proofs
            .iter()
            .map(|p| (p.role_id, p.stamp.as_ref()))
            .collect();
        let fresh = Self::echo_snapshot_proofs_on(&db.orm_conn(), &row, &ids).await?;
        ensure!(
            fresh
                .iter()
                .all(|p| expected.get(&p.role_id) == Some(&p.stamp.as_ref())),
            "角色面板已刷新、删除或新增，请重新查询声骸排行"
        );
        Self::ensure_owner_on(db, owner).await?;
        let after = Self::require_binding_on(&db.orm_conn(), binding).await?;
        ensure!(
            (!default_selected || after.is_default)
                && Some(EchoPanelContext::from(&after)) == roster.context,
            "本人 UID 或角色刷新状态已变化，请重新查询声骸排行"
        );
        Ok(())
    }
}
