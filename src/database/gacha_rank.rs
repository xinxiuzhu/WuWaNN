//! Bounded rank projections over framework-owned players and canonical memberships.
use super::{
    WwRepository, aggregate_bindings::bindings, aggregate_gacha::records,
    aggregate_group_members::entity as memberships, groups,
};
use crate::{
    gachalog::model::{MAX_PULLS, NormalizedPull},
    identity::ResolvedOwner,
    native_delivery::NativeNotificationTarget,
};
use anyhow::{Result, anyhow, ensure};
use chrono::{DateTime, Utc};
use nuono_plugin::RuntimeBotRoute;
use nuono_plugin_orm::{
    DatabaseOrmExt,
    sea_orm::{
        self, ColumnTrait, EntityTrait, FromQueryResult, QueryFilter, QueryOrder, QuerySelect,
        sea_query::Query,
    },
};
use serde::Serialize;
use sha2::{Digest, Sha256};
pub const MAX_GACHA_RANK_CANDIDATES: usize = 2048;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GachaRankDataset {
    pub binding_id: i64,
    pub dataset_key: String,
    pub revision: i64,
    pub updated_at: DateTime<Utc>,
}
#[derive(Clone, Debug)]
pub struct GachaRankCandidate {
    pub owner: ResolvedOwner,
    pub game_uid: String,
    pub server_id: Option<String>,
    pub dataset: Option<GachaRankDataset>,
}
#[derive(Clone, Debug)]
pub struct GachaRankCandidates {
    pub candidates: Vec<GachaRankCandidate>,
    pub fingerprint: String,
}

#[derive(FromQueryResult)]
struct PullRow {
    sequence: i64,
    position: i64,
    pool_id: i16,
    resource_id: i64,
    quality_level: i16,
    resource_type: String,
    name: String,
    item_count: i64,
    pulled_at: String,
    timezone_offset_minutes: Option<i64>,
    external_id: Option<String>,
    id_namespace: Option<String>,
    gacha_id: Option<String>,
    source: String,
    source_order: i64,
    extra_json: crate::database::storage_scalars::JsonText,
}

impl WwRepository {
    pub async fn gacha_rank_candidates(
        &self,
        route: &RuntimeBotRoute,
        target: Option<&NativeNotificationTarget>,
        requires_login: bool,
    ) -> Result<GachaRankCandidates> {
        let policy = match target {
            Some(target) => {
                ensure!(&target.route == route, "群排行路由不一致");
                Some(self.group_policy(target).await?)
            }
            None => None,
        };
        let login = policy
            .as_ref()
            .map_or(requires_login, |p| p.requires_login(requires_login));
        let mut after = 0_i64;
        let mut candidates = Vec::new();
        let mut observations = Vec::new();
        let mut examined = 0;
        loop {
            let mut query = bindings::Entity::find()
                .filter(bindings::Column::IsBound.eq(true))
                .filter(bindings::Column::Id.gt(after))
                .order_by_asc(bindings::Column::Id)
                .limit(128);
            if login {
                query = query
                    .filter(bindings::Column::Verified.eq(true))
                    .filter(bindings::Column::KuroAccountId.is_not_null());
            }
            if let Some(policy) = &policy {
                let members = Query::select()
                    .column(memberships::Column::BindingId)
                    .from(memberships::Entity)
                    .and_where(memberships::Column::GroupId.eq(policy.group_id))
                    .and_where(memberships::Column::Enabled.eq(true))
                    .to_owned();
                query = query.filter(bindings::Column::Id.in_subquery(members));
            }
            let rows = query.all(&self.db.orm()).await?;
            if rows.is_empty() {
                break;
            }
            for row in rows {
                after = row.id;
                examined += 1;
                ensure!(examined <= 65536, "抽卡排行扫描范围过大，请缩小范围");
                let owner = if target.is_some() {
                    self.owner_for_key(row.owner_user_id).await?
                } else {
                    self.owner_for_route(row.owner_user_id, route).await?
                };
                let Some(owner) = owner else { continue };
                if let Some(target) = target
                    && groups::require_group_owner(&owner, target).is_err()
                {
                    continue;
                }
                observations.push((
                    row.id,
                    row.owner_user_id,
                    owner.revision(),
                    owner.access.bindings_revision.clone(),
                    row.game_uid.clone(),
                    row.server_id.clone(),
                    row.is_default,
                    row.verified,
                    row.kuro_account_id.clone(),
                    row.gacha_revision,
                    row.gacha_next_sequence,
                ));
                ensure!(
                    candidates.len() < MAX_GACHA_RANK_CANDIDATES,
                    "排行范围超过2048个绑定UID，请缩小范围；未截断数据"
                );
                let dataset = if row.gacha_revision > 0 {
                    Some(GachaRankDataset {
                        binding_id: row.id,
                        dataset_key: super::gacha::dataset_key(row.id)?,
                        revision: row.gacha_revision,
                        updated_at: row.updated_at.into(),
                    })
                } else {
                    None
                };
                candidates.push(GachaRankCandidate {
                    owner,
                    game_uid: row.game_uid,
                    server_id: Some(row.server_id),
                    dataset,
                });
            }
        }
        if let Some(target) = target {
            ensure!(
                self.group_policy(target).await?
                    == policy.clone().ok_or_else(|| anyhow!("群策略缺失"))?,
                "群排行策略已变化，请重试"
            );
        }
        let policy_stamp = policy.as_ref().map(|p| {
            (
                p.group_id,
                p.group_revision,
                p.rank_requires_login,
                p.revision,
            )
        });
        Ok(GachaRankCandidates {
            candidates,
            fingerprint: fingerprint(&(route, target, login, policy_stamp, observations))?,
        })
    }
    pub async fn gacha_rank_pulls(
        &self,
        candidate: &GachaRankCandidate,
    ) -> Result<(Vec<NormalizedPull>, usize)> {
        self.ensure_owner_current(&candidate.owner).await?;
        let Some(dataset) = &candidate.dataset else {
            return Ok((vec![], 0));
        };
        let before = bindings::Entity::find_by_id(dataset.binding_id)
            .one(&self.db.orm())
            .await?
            .ok_or_else(|| anyhow!("抽卡记录已变化，请重试"))?;
        ensure!(
            before.owner_user_id == candidate.owner.storage_key()
                && before.game_uid == candidate.game_uid
                && Some(before.server_id.as_str()) == candidate.server_id.as_deref()
                && before.gacha_revision == dataset.revision,
            "抽卡记录已变化，请重试"
        );
        let mut values = Vec::new();
        let mut cursor = 0;
        let mut bytes = 0_usize;
        loop {
            let rows = records::Entity::find()
                .select_only()
                .columns([
                    records::Column::Sequence,
                    records::Column::Position,
                    records::Column::PoolId,
                    records::Column::ResourceId,
                    records::Column::QualityLevel,
                    records::Column::ResourceType,
                    records::Column::Name,
                    records::Column::ItemCount,
                    records::Column::PulledAt,
                    records::Column::TimezoneOffsetMinutes,
                    records::Column::ExternalId,
                    records::Column::IdNamespace,
                    records::Column::GachaId,
                    records::Column::Source,
                    records::Column::SourceOrder,
                    records::Column::ExtraJson,
                ])
                .filter(records::Column::BindingId.eq(dataset.binding_id))
                .filter(records::Column::Sequence.gt(cursor))
                .filter(records::Column::Deleted.eq(false))
                .order_by_asc(records::Column::Sequence)
                .limit(500)
                .into_model::<PullRow>()
                .all(&self.db.orm())
                .await?;
            if rows.is_empty() {
                break;
            }
            for row in rows {
                cursor = row.sequence;
                let row_bytes = super::gacha::estimated_row_bytes(
                    &row.name,
                    &row.resource_type,
                    &row.pulled_at,
                    row.external_id.as_deref(),
                    row.id_namespace.as_deref(),
                    row.gacha_id.as_deref(),
                    &row.source,
                    &row.extra_json,
                    None,
                )?;
                bytes = bytes
                    .checked_add(row_bytes)
                    .ok_or_else(|| anyhow!("抽卡排行预算溢出"))?;
                ensure!(
                    bytes <= 64 * 1024 * 1024 && values.len() < MAX_PULLS,
                    "抽卡记录超过完整排行预算；未截断数据"
                );
                let pull = super::gacha::pull_from_columns(
                    row.pool_id,
                    row.resource_id,
                    row.quality_level,
                    row.resource_type,
                    row.name,
                    row.item_count,
                    row.pulled_at,
                    row.timezone_offset_minutes,
                    row.external_id,
                    row.id_namespace,
                    row.gacha_id,
                    row.source,
                    row.source_order,
                    row.extra_json,
                )?;
                values.push((row.pool_id, row.position, row.sequence, pull));
            }
        }
        let after = bindings::Entity::find_by_id(dataset.binding_id)
            .one(&self.db.orm())
            .await?;
        ensure!(
            after.is_some_and(|r| r.owner_user_id == before.owner_user_id
                && r.game_uid == before.game_uid
                && r.server_id == before.server_id
                && r.gacha_revision == dataset.revision),
            "抽卡记录已变化，请重试"
        );
        self.ensure_owner_current(&candidate.owner).await?;
        values.sort_by_key(|v| (v.0, v.1, v.2));
        Ok((values.into_iter().map(|v| v.3).collect(), bytes))
    }
}
fn fingerprint<T: Serialize>(value: &T) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}
