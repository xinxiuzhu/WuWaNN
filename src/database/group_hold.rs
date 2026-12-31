//! Group-scoped aggregate reads. No credential or complete character payload is read.
use nuono_plugin_orm::DatabaseOrmExt;
use std::collections::{BTreeMap, BTreeSet};

use crate::native_delivery::NativeNotificationTarget;
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use nuono_plugin_orm::sea_orm;
use sea_orm::{ColumnTrait, EntityTrait, FromQueryResult, QueryFilter, QueryOrder, QuerySelect};
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{
    GroupMember, GroupPolicy, WwRepository,
    aggregate_bindings::{bindings, characters},
    groups::require_group_owner,
};
use crate::{
    charinfo::model::{NORMALIZATION_RULE_VERSION, SNAPSHOT_SCHEMA_VERSION},
    identity::ResolvedOwner,
    rank::group_hold::GroupHoldUserError,
};

const MAX_MEMBERS: usize = 10_000;
const MAX_RECORDS: usize = 65_536;
const MAX_ROLES: usize = 2_048;
const MAX_READ_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GroupHoldProof {
    pub target: NativeNotificationTarget,
    pub global_requires_login: bool,
    digest: String,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct GroupRoleHold {
    pub role_id: i64,
    pub players: u64,
    pub chains: [u64; 7],
    pub unknown_chains: u64,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct GroupHoldStatistics {
    pub member_links: usize,
    pub eligible_uid_count: usize,
    pub sample_count: usize,
    pub missing_cache_uids: usize,
    pub excluded_identity_links: usize,
    pub duplicate_uid_links: usize,
    pub incompatible_snapshots: usize,
    pub conflicting_chains: usize,
    pub historical_entries: usize,
    pub roles: Vec<GroupRoleHold>,
    pub roster_only_roles: BTreeMap<i64, u64>,
    pub first_checked_at: Option<DateTime<Utc>>,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub requires_login: bool,
}
pub(crate) struct GroupHoldRead {
    pub statistics: GroupHoldStatistics,
    pub proof: GroupHoldProof,
}

#[derive(Default)]
struct Sample {
    cached: BTreeMap<i64, ChainEvidence>,
    empty_cache_known: bool,
    active: BTreeSet<i64>,
    roster_known: bool,
}
struct ChainEvidence {
    chain: Option<u8>,
    conflict: bool,
}
#[derive(Serialize, FromQueryResult)]
struct SnapshotRow {
    binding_id: i64,
    character_id: i64,
    server_id: String,
    schema_version: i64,
    rules_version: i64,
    resource_version: String,
    revision: i64,
    refresh_revision: i64,
    content_hash: String,
    checked_at: crate::database::storage_scalars::UtcMillis,
    changed_at: crate::database::storage_scalars::UtcMillis,
    chain_unlocked: Option<i16>,
}

fn chain_count(row: &SnapshotRow) -> Option<u8> {
    if row.schema_version != SNAPSHOT_SCHEMA_VERSION
        || !(1..=NORMALIZATION_RULE_VERSION).contains(&row.rules_version)
    {
        return None;
    }
    row.chain_unlocked
        .filter(|count| (0..=6).contains(count))
        .map(|count| count as u8)
}
struct ReadBudget {
    digest: Sha256,
    bytes: usize,
    records: usize,
}
impl ReadBudget {
    fn new() -> Self {
        Self {
            digest: Sha256::new(),
            bytes: 0,
            records: 0,
        }
    }
    fn observe(&mut self, value: &impl Serialize) -> Result<()> {
        let data = serde_json::to_vec(value)?;
        self.bytes = self.bytes.saturating_add(data.len());
        ensure!(
            self.bytes <= MAX_READ_BYTES,
            GroupHoldUserError("群统计数据超过安全容量，请缩小已纳入的群账号范围后重试。".into())
        );
        self.digest.update((data.len() as u64).to_le_bytes());
        self.digest.update(data);
        Ok(())
    }
    fn record(&mut self) -> Result<()> {
        self.records += 1;
        ensure!(
            self.records <= MAX_RECORDS,
            GroupHoldUserError("群统计角色记录过多，无法完整生成报告。".into())
        );
        Ok(())
    }
}

fn member_server(member: &GroupMember) -> &str {
    member.server_id.as_deref().unwrap_or_default()
}
impl WwRepository {
    pub(crate) async fn group_hold_read(
        &self,
        owner: &ResolvedOwner,
        target: &NativeNotificationTarget,
        global_requires_login: bool,
    ) -> Result<GroupHoldRead> {
        require_group_owner(owner, target)?;
        self.ensure_owner_current(owner).await?;
        let initial_policy = self.group_policy(target).await?;
        ensure!(
            initial_policy.target == *target,
            GroupHoldUserError("群或频道的完整身份已变化，请重新查询。".into())
        );
        let mut budget = ReadBudget::new();
        observe_policy(&mut budget, &initial_policy, global_requires_login)?;
        let mut statistics = GroupHoldStatistics {
            requires_login: initial_policy.requires_login(global_requires_login),
            ..Default::default()
        };
        let mut samples: BTreeMap<(String, String), Sample> = BTreeMap::new();
        let mut after_member = 0;
        loop {
            let page = self
                .group_member_page(target, after_member, 128, global_requires_login)
                .await?;
            if page.is_empty() {
                break;
            }
            after_member = page.last().expect("nonempty page").id;
            statistics.member_links += page.len();
            ensure!(
                statistics.member_links <= MAX_MEMBERS,
                GroupHoldUserError("群账号关联过多，无法完整生成报告。".into())
            );
            let mut valid = Vec::new();
            for member in page {
                budget.observe(&(
                    "member",
                    member.id,
                    member.binding_id,
                    member.owner_user_id,
                    &member.game_uid,
                    &member.server_id,
                    member.verified,
                ))?;
                let native = self.owner_for_key(member.owner_user_id).await?;
                let Some(native) = native else {
                    statistics.excluded_identity_links += 1;
                    continue;
                };
                budget.observe(&(
                    "owner",
                    native.storage_key(),
                    native.revision(),
                    &native.access.bindings_revision,
                ))?;
                if require_group_owner(&native, target).is_err()
                    || member.game_uid.is_empty()
                    || member.game_uid.len() > 32
                    || !member.game_uid.bytes().all(|b| b.is_ascii_digit())
                    || member_server(&member).len() > 128
                {
                    statistics.excluded_identity_links += 1;
                    continue;
                }
                let key = (member.game_uid.clone(), member_server(&member).into());
                if samples.contains_key(&key) {
                    statistics.duplicate_uid_links += 1;
                }
                samples.entry(key).or_default();
                valid.push(member);
            }
            for members in valid.chunks(64) {
                self.group_hold_batch(members, &mut budget, &mut samples, &mut statistics)
                    .await?;
            }
        }
        let final_policy = self.group_policy(target).await?;
        ensure!(
            final_policy == initial_policy,
            GroupHoldUserError("群统计设置已变化，请重新查询。".into())
        );
        self.ensure_owner_current(owner).await?;
        statistics.eligible_uid_count = samples.len();
        let mut totals: BTreeMap<i64, GroupRoleHold> = BTreeMap::new();
        for sample in samples.into_values() {
            if sample.cached.is_empty() && !sample.empty_cache_known {
                statistics.missing_cache_uids += 1;
            } else {
                statistics.sample_count += 1;
            }
            for id in sample
                .active
                .difference(&sample.cached.keys().copied().collect())
            {
                *statistics.roster_only_roles.entry(*id).or_default() += 1;
            }
            for (id, evidence) in sample.cached {
                let role = totals.entry(id).or_insert_with(|| GroupRoleHold {
                    role_id: id,
                    ..Default::default()
                });
                role.players += 1;
                if evidence.conflict {
                    statistics.conflicting_chains += 1;
                }
                match evidence.chain {
                    Some(chain) if !evidence.conflict => role.chains[chain as usize] += 1,
                    _ => role.unknown_chains += 1,
                }
                if sample.roster_known && !sample.active.contains(&id) {
                    statistics.historical_entries += 1;
                }
            }
        }
        ensure!(
            totals.len() + statistics.roster_only_roles.len() <= MAX_ROLES,
            GroupHoldUserError("群统计含过多不同角色编码，无法完整显示。".into())
        );
        statistics.roles = totals.into_values().collect();
        statistics.roles.sort_by(|left, right| {
            right
                .players
                .cmp(&left.players)
                .then(left.role_id.cmp(&right.role_id))
        });
        Ok(GroupHoldRead {
            statistics,
            proof: GroupHoldProof {
                target: target.clone(),
                global_requires_login,
                digest: format!("{:x}", budget.digest.finalize()),
            },
        })
    }

    async fn group_hold_batch(
        &self,
        members: &[GroupMember],
        budget: &mut ReadBudget,
        samples: &mut BTreeMap<(String, String), Sample>,
        statistics: &mut GroupHoldStatistics,
    ) -> Result<()> {
        for member in members {
            let Some(context) = bindings::Entity::find_by_id(member.binding_id)
                .one(&self.db.orm())
                .await?
            else {
                continue;
            };
            ensure!(
                context.owner_user_id == member.owner_user_id
                    && context.game_uid == member.game_uid
                    && context.server_id == member_server(member),
                "群角色绑定已变化"
            );
            budget.observe(&(
                "context",
                context.id,
                context.panel_revision,
                context.panel_roster_revision,
                &context.panel_account_id,
                &context.kuro_account_id,
                &context.panel_refresh_key,
                &context.server_id,
                context.panel_empty_cached_at,
            ))?;
            let sample = samples
                .get_mut(&(member.game_uid.clone(), member_server(member).into()))
                .expect("scoped sample");
            sample.roster_known |= context.panel_roster_revision > 0;
            if let Some(cached_at) = context
                .panel_empty_cached_at
                .filter(|_| context.panel_account_id == context.kuro_account_id)
            {
                let cached_at = cached_at.as_datetime();
                sample.empty_cache_known = true;
                statistics.first_checked_at = Some(
                    statistics
                        .first_checked_at
                        .map_or(cached_at, |v| v.min(cached_at)),
                );
                statistics.last_checked_at = Some(
                    statistics
                        .last_checked_at
                        .map_or(cached_at, |v| v.max(cached_at)),
                );
            }
            let mut after = 0;
            loop {
                let rows = characters::Entity::find()
                    .select_only()
                    .columns([
                        characters::Column::BindingId,
                        characters::Column::CharacterId,
                    ])
                    .column_as(characters::Column::PanelServerId, "server_id")
                    .column_as(characters::Column::PanelSchemaVersion, "schema_version")
                    .column_as(characters::Column::PanelRulesVersion, "rules_version")
                    .column_as(characters::Column::PanelResourceVersion, "resource_version")
                    .column_as(characters::Column::PanelRevision, "revision")
                    .column_as(characters::Column::PanelRefreshRevision, "refresh_revision")
                    .column_as(characters::Column::PanelHash, "content_hash")
                    .column_as(characters::Column::PanelCheckedAt, "checked_at")
                    .column_as(characters::Column::PanelChangedAt, "changed_at")
                    .column(characters::Column::ChainUnlocked)
                    .filter(characters::Column::BindingId.eq(member.binding_id))
                    .filter(characters::Column::PanelRevision.is_not_null())
                    .filter(characters::Column::CharacterId.gt(after))
                    .order_by_asc(characters::Column::CharacterId)
                    .limit(256)
                    .into_model::<SnapshotRow>()
                    .all(&self.db.orm())
                    .await?;
                if rows.is_empty() {
                    break;
                }
                for row in rows {
                    after = row.character_id;
                    budget.record()?;
                    budget.observe(&("snapshot", &row))?;
                    let chain = chain_count(&row);
                    if row.schema_version != SNAPSHOT_SCHEMA_VERSION
                        || !(1..=NORMALIZATION_RULE_VERSION).contains(&row.rules_version)
                    {
                        statistics.incompatible_snapshots += 1;
                    }
                    let sample = samples
                        .get_mut(&(member.game_uid.clone(), member_server(member).into()))
                        .expect("scoped sample");
                    match sample.cached.get_mut(&row.character_id) {
                        None => {
                            sample.cached.insert(
                                row.character_id,
                                ChainEvidence {
                                    chain,
                                    conflict: false,
                                },
                            );
                        }
                        Some(previous) if previous.chain != chain => {
                            previous.chain = None;
                            previous.conflict = true;
                        }
                        Some(_) => {}
                    }
                    statistics.first_checked_at = Some(
                        statistics
                            .first_checked_at
                            .map_or(row.checked_at.as_datetime(), |value| {
                                std::cmp::min(value, row.checked_at.as_datetime())
                            }),
                    );
                    statistics.last_checked_at = Some(
                        statistics
                            .last_checked_at
                            .map_or(row.checked_at.as_datetime(), |value| {
                                std::cmp::max(value, row.checked_at.as_datetime())
                            }),
                    );
                }
            }
            let active = characters::Entity::find()
                .select_only()
                .column(characters::Column::CharacterId)
                .filter(characters::Column::BindingId.eq(member.binding_id))
                .filter(characters::Column::RosterRevision.eq(context.panel_roster_revision))
                .filter(characters::Column::RosterRevision.gt(0))
                .order_by_asc(characters::Column::CharacterId)
                .limit(MAX_RECORDS as u64 + 1)
                .into_tuple::<i64>()
                .all(&self.db.orm())
                .await?;
            for id in active {
                budget.record()?;
                budget.observe(&(
                    "roster",
                    member.binding_id,
                    id,
                    context.panel_roster_revision,
                ))?;
                samples
                    .get_mut(&(member.game_uid.clone(), member_server(member).into()))
                    .expect("scoped sample")
                    .active
                    .insert(id);
            }
        }
        Ok(())
    }

    pub(crate) async fn ensure_group_hold_current(
        &self,
        owner: &ResolvedOwner,
        proof: &GroupHoldProof,
        global_requires_login: bool,
    ) -> Result<()> {
        ensure!(
            proof.global_requires_login == global_requires_login,
            GroupHoldUserError("群统计登录设置已变化，请重新查询。".into())
        );
        let current = self
            .group_hold_read(owner, &proof.target, global_requires_login)
            .await?;
        ensure!(
            current.proof == *proof,
            GroupHoldUserError("群成员、绑定或面板已更新，请重新查询。".into())
        );
        Ok(())
    }
}
fn observe_policy(budget: &mut ReadBudget, policy: &GroupPolicy, global: bool) -> Result<()> {
    budget.observe(&(
        "group-hold-v2",
        &policy.target,
        policy.group_id,
        policy.group_revision,
        policy.rank_requires_login,
        policy.revision,
        global,
    ))
}

#[cfg(test)]
mod tests;
