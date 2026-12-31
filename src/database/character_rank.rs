//! Native group ranking reads. Small relational proofs never load player secrets.
use super::{
    Binding, CharacterSnapshot, WwRepository,
    aggregate_bindings::{bindings, characters},
    groups::require_group_owner,
    panels::canonical_panel_hash,
};
use crate::native_delivery::NativeNotificationTarget;
use crate::{
    charinfo::model::{NORMALIZATION_RULE_VERSION, SNAPSHOT_SCHEMA_VERSION},
    identity::ResolvedOwner,
};
use anyhow::{Result, anyhow, ensure};
use nuono_plugin_orm::DatabaseOrmExt;
use nuono_plugin_orm::sea_orm;
use sea_orm::{ColumnTrait, EntityTrait, FromQueryResult, QueryFilter, QueryOrder, QuerySelect};
use serde::Serialize;
use sha2::{Digest, Sha256};

const MAX_MEMBERS: usize = 2048;
const MAX_ENTRIES: usize = 16_384;
const MAX_BYTES: usize = 32 * 1024 * 1024;
#[derive(Clone, Debug)]
pub(crate) struct ScopedCharacterSnapshot {
    pub owner: ResolvedOwner,
    pub binding: Binding,
    pub snapshot: CharacterSnapshot,
    pub current_roster: bool,
}
#[derive(Clone, Debug)]
pub(crate) struct CharacterRankProof {
    target: NativeNotificationTarget,
    ids: Option<Vec<u32>>,
    global_requires_login: bool,
    digest: String,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct CharacterRankCoverage {
    pub member_links: usize,
    pub excluded_identity_links: usize,
    pub missing_snapshots: usize,
    pub incompatible_snapshots: usize,
    pub historical_snapshots: usize,
}
pub(crate) struct CharacterRankRead {
    pub entries: Vec<ScopedCharacterSnapshot>,
    pub coverage: CharacterRankCoverage,
    pub proof: CharacterRankProof,
}
#[derive(Clone, Serialize, FromQueryResult)]
struct SnapshotStamp {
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
}
struct Candidate {
    owner: ResolvedOwner,
    binding: Binding,
    snapshots: Vec<SnapshotStamp>,
}
struct Metadata {
    candidates: Vec<Candidate>,
    coverage: CharacterRankCoverage,
    digest: String,
}
struct Budget {
    bytes: usize,
    rows: usize,
    digest: Sha256,
}
impl Budget {
    fn new() -> Self {
        Self {
            bytes: 0,
            rows: 0,
            digest: Sha256::new(),
        }
    }
    fn observe(&mut self, value: &impl Serialize) -> Result<()> {
        let bytes = serde_json::to_vec(value)?;
        self.bytes = self.bytes.saturating_add(bytes.len());
        self.rows += 1;
        ensure!(
            self.bytes <= MAX_BYTES && self.rows <= 65_536,
            "群排行的完整元数据超过容量，未截断数据"
        );
        self.digest.update((bytes.len() as u64).to_le_bytes());
        self.digest.update(bytes);
        Ok(())
    }
}
impl WwRepository {
    /// None is a bounded all-character read for future consumers of this same scope.
    pub(crate) async fn character_rank_read(
        &self,
        owner: &ResolvedOwner,
        target: &NativeNotificationTarget,
        ids: Option<&[u32]>,
        global_requires_login: bool,
    ) -> Result<CharacterRankRead> {
        self.ensure_owner_current(owner).await?;
        require_group_owner(owner, target)?;
        let mut metadata = self
            .character_rank_metadata(target, ids, global_requires_login)
            .await?;
        let mut entries = Vec::new();
        let mut bytes = 0usize;
        for candidate in metadata.candidates {
            let selected_ids: Vec<u32> = candidate
                .snapshots
                .iter()
                .filter_map(|s| u32::try_from(s.character_id).ok())
                .collect();
            if selected_ids.is_empty() {
                continue;
            }
            // This reader includes same-owner/server historical caches without
            // copying the latest roster's chains or equipment into old details.
            for ids in selected_ids.chunks(64) {
                let batch = self
                    .echo_snapshot_batch(&candidate.owner, &candidate.binding, ids)
                    .await?;
                for role in batch.roles {
                    let Some(row) = role.snapshot else {
                        return Err(anyhow!("群角色面板读取期间已删除，请重试"));
                    };
                    let Some(stamp) = candidate
                        .snapshots
                        .iter()
                        .find(|s| s.character_id == row.character_id)
                    else {
                        return Err(anyhow!("群角色面板范围已变化，请重试"));
                    };
                    let (hash, payload_len) = canonical_panel_hash(&row.detail)?;
                    bytes = bytes.saturating_add(payload_len);
                    ensure!(
                        bytes <= MAX_BYTES && entries.len() < MAX_ENTRIES,
                        "群角色排行完整缓存超过32MiB或16384项，未截断数据"
                    );
                    ensure!(
                        stamp.revision == row.revision
                            && stamp.refresh_revision == row.refresh_revision
                            && stamp.checked_at == row.checked_at
                            && stamp.changed_at == row.changed_at
                            && stamp.resource_version == row.resource_version
                            && stamp.content_hash == row.content_hash,
                        "群角色面板读取期间已变化，请重试"
                    );
                    if stamp.content_hash != hash
                        || i64::from(row.detail.role.role_id) != row.character_id
                    {
                        metadata.coverage.incompatible_snapshots += 1;
                        continue;
                    }
                    let snapshot = CharacterSnapshot {
                        detail: row.detail,
                        source: crate::database::PanelDataSource::parse(&row.panel_source)?,
                        revision: row.revision,
                        refresh_revision: row.refresh_revision,
                        resource_version: row.resource_version,
                        checked_at: crate::database::storage_scalars::application_time(
                            row.checked_at,
                        ),
                        changed_at: crate::database::storage_scalars::application_time(
                            row.changed_at,
                        ),
                    };
                    if !role.current_roster {
                        metadata.coverage.historical_snapshots += 1;
                    }
                    entries.push(ScopedCharacterSnapshot {
                        owner: candidate.owner.clone(),
                        binding: candidate.binding.clone(),
                        snapshot,
                        current_roster: role.current_roster,
                    });
                }
            }
        }
        let proof = CharacterRankProof {
            target: target.clone(),
            ids: ids.map(<[u32]>::to_vec),
            global_requires_login,
            digest: metadata.digest,
        };
        self.ensure_character_rank_current(owner, &proof, global_requires_login)
            .await?;
        Ok(CharacterRankRead {
            entries,
            coverage: metadata.coverage,
            proof,
        })
    }
    pub(crate) async fn ensure_character_rank_current(
        &self,
        owner: &ResolvedOwner,
        proof: &CharacterRankProof,
        global_requires_login: bool,
    ) -> Result<()> {
        self.ensure_owner_current(owner).await?;
        require_group_owner(owner, &proof.target)?;
        ensure!(
            global_requires_login == proof.global_requires_login,
            "群排行登录策略已变化，请重新查询"
        );
        let metadata = self
            .character_rank_metadata(&proof.target, proof.ids.as_deref(), global_requires_login)
            .await?;
        ensure!(
            metadata.digest == proof.digest,
            "群成员、归属、绑定或角色缓存已变化，请重新查询"
        );
        self.ensure_owner_current(owner).await?;
        Ok(())
    }
    async fn character_rank_metadata(
        &self,
        target: &NativeNotificationTarget,
        ids: Option<&[u32]>,
        global_requires_login: bool,
    ) -> Result<Metadata> {
        if let Some(ids) = ids {
            ensure!(
                !ids.is_empty() && ids.len() <= 64 && ids.iter().all(|id| *id > 0),
                "排行角色范围无效"
            );
        }
        let policy = self.group_policy(target).await?;
        let mut budget = Budget::new();
        budget.observe(&(
            "character-rank-v2",
            target,
            policy.group_id,
            policy.group_revision,
            policy.rank_requires_login,
            policy.revision,
            global_requires_login,
            ids,
        ))?;
        let mut coverage = CharacterRankCoverage::default();
        let mut candidates = Vec::new();
        let mut after = 0;
        let mut entry_count = 0;
        loop {
            let members = self
                .group_member_page(target, after, 128, global_requires_login)
                .await?;
            if members.is_empty() {
                break;
            }
            after = members.last().expect("nonempty members").id;
            coverage.member_links += members.len();
            ensure!(
                coverage.member_links <= MAX_MEMBERS,
                "群排行超过2048个账号关联，未截断数据"
            );
            for member in members {
                budget.observe(&(
                    "member",
                    member.id,
                    member.binding_id,
                    member.owner_user_id,
                    &member.game_uid,
                    &member.server_id,
                    member.verified,
                ))?;
                let Some(owner) = self.owner_for_key(member.owner_user_id).await? else {
                    coverage.excluded_identity_links += 1;
                    continue;
                };
                budget.observe(&(
                    "owner",
                    owner.storage_key(),
                    owner.revision(),
                    &owner.access.bindings_revision,
                ))?;
                if require_group_owner(&owner, target).is_err() {
                    coverage.excluded_identity_links += 1;
                    continue;
                }
                let row = bindings::Entity::find_by_id(member.binding_id)
                    .one(&self.db.orm())
                    .await?
                    .ok_or_else(|| anyhow!("群绑定已变化"))?;
                ensure!(
                    row.owner_user_id == member.owner_user_id
                        && row.game_uid == member.game_uid
                        && Some(row.server_id.as_str()) == member.server_id.as_deref(),
                    "群区服绑定已变化"
                );
                budget.observe(&(
                    "context",
                    row.id,
                    row.panel_revision,
                    row.panel_roster_revision,
                    &row.panel_account_id,
                    &row.panel_refresh_key,
                    &row.server_id,
                ))?;
                let mut query = characters::Entity::find()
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
                    .filter(characters::Column::BindingId.eq(row.id))
                    .filter(characters::Column::PanelRevision.is_not_null());
                let mut active = characters::Entity::find()
                    .select_only()
                    .column(characters::Column::CharacterId)
                    .filter(characters::Column::BindingId.eq(row.id))
                    .filter(characters::Column::RosterRevision.eq(row.panel_roster_revision))
                    .filter(characters::Column::RosterRevision.gt(0));
                if let Some(ids) = ids {
                    query = query.filter(
                        characters::Column::CharacterId.is_in(ids.iter().copied().map(i64::from)),
                    );
                    active = active.filter(
                        characters::Column::CharacterId.is_in(ids.iter().copied().map(i64::from)),
                    );
                }
                let all = query
                    .order_by_asc(characters::Column::CharacterId)
                    .limit(MAX_ENTRIES as u64 + 1)
                    .into_model::<SnapshotStamp>()
                    .all(&self.db.orm())
                    .await?;
                let mut found = Vec::new();
                for stamp in all {
                    budget.observe(&("snapshot", &stamp))?;
                    entry_count += 1;
                    ensure!(
                        entry_count <= MAX_ENTRIES,
                        "群排行全量角色元数据超过16384项"
                    );
                    if stamp.server_id != row.server_id
                        || stamp.schema_version != SNAPSHOT_SCHEMA_VERSION
                        || !(1..=NORMALIZATION_RULE_VERSION).contains(&stamp.rules_version)
                    {
                        coverage.incompatible_snapshots += 1;
                        continue;
                    }
                    found.push(stamp);
                }
                let active = active
                    .order_by_asc(characters::Column::CharacterId)
                    .limit(MAX_ENTRIES as u64 + 1)
                    .into_tuple::<i64>()
                    .all(&self.db.orm())
                    .await?;
                ensure!(active.len() <= MAX_ENTRIES, "群角色元数据超过完整容量");
                for id in active {
                    budget.observe(&("roster", row.id, id, row.panel_roster_revision))?;
                    if !found.iter().any(|s| s.character_id == id) {
                        coverage.missing_snapshots += 1;
                    }
                }
                if found.is_empty() {
                    coverage.missing_snapshots += 1;
                }
                candidates.push(Candidate {
                    owner,
                    binding: row.into(),
                    snapshots: found,
                });
            }
        }
        ensure!(
            self.group_policy(target).await? == policy,
            "群排行策略已变化，请重试"
        );
        Ok(Metadata {
            candidates,
            coverage,
            digest: format!("{:x}", budget.digest.finalize()),
        })
    }
}
