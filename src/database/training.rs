//! Explicit complete cache samples and reviewed external training records.
use super::{
    AvatarIdentity, Binding, WwRepository,
    aggregate_bindings::bindings,
    aggregate_rankings::{self as rankings, entity as headers},
    echoes::{EchoRoleProof, EchoRosterProof, EchoSnapshotStamp},
    groups::require_group_owner,
    storage_scalars::{store_json, store_time},
};
use crate::{identity::ResolvedOwner, native_delivery::NativeNotificationTarget};
use anyhow::{Result, anyhow, ensure};
use chrono::{DateTime, Utc};
use nuono_plugin::{RuntimeBotRoute, db::Transaction};
use nuono_plugin_orm::{
    DatabaseOrmExt, TransactionOrmExt,
    sea_orm::{
        ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, sea_query::Expr,
    },
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
const MAX_ROLES: usize = 1000;
const MAX_DETAIL_BYTES: usize = 32 * 1024 * 1024;
const MAX_DOCUMENT_BYTES: usize = 8 * 1024 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TrainingRoleScore {
    pub role_id: u32,
    pub score: f64,
    pub grade: String,
    pub level: u32,
    pub star_level: u32,
    pub chain: u8,
    pub weapon_id: Option<u32>,
    pub weapon_level: Option<u32>,
    pub weapon_rank: Option<u32>,
    pub sonata: Option<String>,
    pub current_roster: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TrainingProvenance {
    CurrentCache,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TrainingStoredRole {
    pub role_id: u32,
    pub score: f64,
    pub grade: Option<String>,
    pub level: Option<u32>,
    pub star_level: Option<u32>,
    pub chain: Option<u8>,
    pub weapon_id: Option<u32>,
    pub weapon_level: Option<u32>,
    pub weapon_rank: Option<u32>,
    pub sonata: Option<String>,
    pub current_roster: Option<bool>,
}
impl From<TrainingRoleScore> for TrainingStoredRole {
    fn from(role: TrainingRoleScore) -> Self {
        Self {
            role_id: role.role_id,
            score: role.score,
            grade: Some(role.grade),
            level: Some(role.level),
            star_level: Some(role.star_level),
            chain: Some(role.chain),
            weapon_id: role.weapon_id,
            weapon_level: role.weapon_level,
            weapon_rank: role.weapon_rank,
            sonata: role.sonata,
            current_roster: Some(role.current_roster),
        }
    }
}
#[derive(Clone, Debug)]
pub struct TrainingSubmissionInput {
    pub roles: Vec<TrainingRoleScore>,
    pub name: Option<String>,
    pub scoring_revision: i64,
    pub complete: bool,
    /// None proves an absent row; it never bypasses compare-and-swap.
    pub expected_revision: Option<i64>,
    pub group_target: Option<NativeNotificationTarget>,
}
#[derive(Clone, Debug)]
pub struct TrainingSubmission {
    pub owner_key: i64,
    pub owner_user_id: i64,
    pub game_uid: String,
    pub server_id: Option<String>,
    pub name: Option<String>,
    pub revision: i64,
    pub scoring_revision: Option<i64>,
    pub submitted_at: Option<DateTime<Utc>>,
    pub total_score: f64,
    pub complete: bool,
    pub cache_digest: Option<String>,
    pub uncached_count: Option<usize>,
    pub metadata_known: bool,
    pub provenance: TrainingProvenance,
    pub roles: Vec<TrainingStoredRole>,
    pub rank: Option<usize>,
    /// 仅在群/机器人榜单读取时填充，供画册渲染拉取真实平台头像与群昵称。
    pub avatar_subject: Option<AvatarIdentity>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrainingSaveMode {
    SelfReport,
    GroupRefresh,
}
#[derive(Clone, Debug)]
pub enum TrainingSaveOutcome {
    Saved(TrainingSubmission),
    KeptExisting(Option<TrainingSubmission>),
}
#[derive(Clone, Debug, Serialize)]
pub enum TrainingRankScope {
    Group(Box<NativeNotificationTarget>),
    Bot(RuntimeBotRoute),
}
impl TrainingRankScope {
    fn route(&self) -> &RuntimeBotRoute {
        match self {
            Self::Group(target) => &target.route,
            Self::Bot(route) => route,
        }
    }
}
#[derive(Clone, Debug)]
pub struct TrainingRankProof {
    scope: TrainingRankScope,
    requires_login: bool,
    digest: String,
    authorization_digest: String,
    eligible_actor_binding: Option<Binding>,
}
pub struct TrainingRankRead {
    pub rows: Vec<TrainingSubmission>,
    pub self_row: Option<TrainingSubmission>,
    pub self_prev_gap: Option<f64>,
    pub eligible_actor_binding: Option<Binding>,
    /// 本次排行范围内已有面板缓存、但尚未生成或需要同步练度分的绑定列表。
    pub uncomputed_bindings: Vec<(ResolvedOwner, Binding)>,
    pub candidate_count: usize,
    pub positive_submission_count: usize,
    pub proof: TrainingRankProof,
}

pub(super) fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}
fn validate_role(role: &TrainingRoleScore) -> Result<()> {
    ensure!(
        role.role_id > 0
            && role.score.is_finite()
            && (0.0..=1e12).contains(&role.score)
            && matches!(
                role.grade.as_str(),
                "c" | "b" | "a" | "s" | "ss" | "sss" | "ace"
            )
            && role.chain <= 6,
        "练度角色评分字段无效"
    );
    if let Some(name) = &role.sonata {
        ensure!(
            name.len() <= 1024 && !name.chars().any(char::is_control),
            "练度合鸣文字无效"
        );
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TrainingDocument {
    pub schema_version: i64,
    pub name: Option<String>,
    pub scoring_revision: Option<i64>,
    pub complete: bool,
    pub cache_digest: Option<String>,
    pub uncached_count: Option<usize>,
    pub roles_digest: String,
    pub provenance: TrainingProvenance,
    pub roles: Vec<TrainingStoredRole>,
    pub stamps: Vec<EchoSnapshotStamp>,
}
pub(super) async fn find_on(
    db: &impl ConnectionTrait,
    binding: &Binding,
) -> Result<Option<headers::Model>> {
    rankings::find_on(db, binding, "training", "training").await
}
fn current_role(role: &TrainingStoredRole) -> Result<TrainingRoleScore> {
    Ok(TrainingRoleScore {
        role_id: role.role_id,
        score: role.score,
        grade: role
            .grade
            .clone()
            .ok_or_else(|| anyhow!("当前评分缺少评级"))?,
        level: role.level.ok_or_else(|| anyhow!("当前评分缺少等级"))?,
        star_level: role.star_level.ok_or_else(|| anyhow!("当前评分缺少星级"))?,
        chain: role.chain.ok_or_else(|| anyhow!("当前评分缺少共鸣链"))?,
        weapon_id: role.weapon_id,
        weapon_level: role.weapon_level,
        weapon_rank: role.weapon_rank,
        sonata: role.sonata.clone(),
        current_roster: role
            .current_roster
            .ok_or_else(|| anyhow!("当前评分缺少缓存范围"))?,
    })
}
pub(super) async fn read_submission_on(
    db: &impl ConnectionTrait,
    row: headers::Model,
) -> Result<TrainingSubmission> {
    ensure!(
        row.kind == "training"
            && row.record_key == "training"
            && row.period.is_empty()
            && row.region == 0
            && row.revision > 0
            && row.score_text.is_none(),
        "练度提交索引无效"
    );
    let binding = bindings::Entity::find_by_id(row.binding_id)
        .filter(bindings::Column::IsBound.eq(true))
        .one(db)
        .await?
        .ok_or_else(|| anyhow!("练度绑定已删除"))?;
    let data: TrainingDocument = serde_json::from_value(row.detail_json.into())?;
    ensure!(
        data.schema_version == 1
            && data.roles.len() <= MAX_ROLES
            && serde_json::to_vec(&data)?.len() <= MAX_DOCUMENT_BYTES,
        "练度资料版本或容量无效"
    );
    ensure!(digest(&data)? == row.content_digest, "练度完整资料校验失败");
    let current = matches!(data.provenance, TrainingProvenance::CurrentCache);
    ensure!(current, "练度来源不受支持");
    let total = row.score.ok_or_else(|| anyhow!("练度总分缺失"))?;
    ensure!(
        total.is_finite() && (0.0..=1e15).contains(&total),
        "练度总分无效"
    );
    let mut ids = BTreeSet::new();
    ensure!(
        row.source_kind == "current"
            && data.complete
            && !data.roles.is_empty()
            && data.scoring_revision.is_some_and(|v| v >= 0)
            && row.submitted_at.is_some()
            && data.cache_digest.is_some()
            && data.uncached_count.is_some()
            && data.stamps.len() == data.roles.len(),
        "练度当前元数据不完整"
    );
    let mut evidence = Vec::new();
    let mut sum = 0.0;
    for (role, stamp) in data.roles.iter().zip(&data.stamps) {
        let role = current_role(role)?;
        validate_role(&role)?;
        ensure!(
            ids.insert(role.role_id) && stamp.character_id == i64::from(role.role_id),
            "练度角色次序或来源不一致"
        );
        if role.score >= 175.0 {
            sum += role.score
        }
        evidence.push((role, stamp));
    }
    ensure!(
        sum == total && digest(&evidence)? == data.roles_digest,
        "练度总分或角色明细校验失败"
    );
    Ok(TrainingSubmission {
        owner_key: binding.owner_user_id,
        owner_user_id: binding.owner_user_id,
        game_uid: binding.game_uid,
        server_id: Some(binding.server_id),
        name: data.name,
        revision: row.revision,
        scoring_revision: data.scoring_revision,
        submitted_at: row.submitted_at.map(Into::into),
        total_score: total,
        complete: data.complete,
        cache_digest: data.cache_digest,
        uncached_count: data.uncached_count,
        metadata_known: current,
        provenance: data.provenance,
        roles: data.roles,
        rank: None,
        avatar_subject: None,
    })
}
pub(super) async fn lock_binding_on(
    db: &impl ConnectionTrait,
    owner: &ResolvedOwner,
    binding: &Binding,
    default_selected: bool,
) -> Result<()> {
    ensure!(
        binding.owner_user_id == owner.storage_key(),
        "练度绑定所有者不一致"
    );
    let row = WwRepository::require_binding_on(db, binding).await?;
    let mut update = bindings::Entity::update_many()
        .col_expr(
            bindings::Column::UpdatedAt,
            Expr::col(bindings::Column::UpdatedAt),
        )
        .filter(bindings::Column::Id.eq(row.id))
        .filter(bindings::Column::OwnerUserId.eq(owner.storage_key()));
    if default_selected {
        update = update.filter(bindings::Column::IsDefault.eq(true));
    }
    ensure!(
        update.exec(db).await?.rows_affected == 1,
        "鸣潮UID已解绑或默认绑定已变化"
    );
    Ok(())
}
async fn lock_scoring_on(db: &Transaction, expected: i64) -> Result<()> {
    ensure!(expected >= 0, "练度评分配置版本无效");
    let current =
        super::compact_catalog::lock_resource_version(db, super::compact_catalog::SCORING_CONFIG)
            .await?;
    ensure!(current == expected, "全局评分配置已变化，请重新计算练度");
    Ok(())
}
pub(super) async fn write_document_on(
    db: &impl ConnectionTrait,
    binding: &Binding,
    revision: i64,
    total: f64,
    submitted_at: Option<DateTime<Utc>>,
    data: TrainingDocument,
) -> Result<()> {
    let binding = WwRepository::require_binding_on(db, binding).await?;
    ensure!(
        serde_json::to_vec(&data)?.len() <= MAX_DOCUMENT_BYTES,
        "练度完整资料超过8MiB"
    );
    // PostgreSQL preserves negative zero, which portable snapshots cannot represent.
    // Normalize the indexed scalar while retaining the reviewed source document.
    let total = if total == 0.0 { 0.0 } else { total };
    rankings::save_on(
        db,
        headers::ActiveModel {
            binding_id: Set(binding.id),
            kind: Set("training".into()),
            period: Set(String::new()),
            region: Set(0),
            record_key: Set("training".into()),
            revision: Set(revision),
            score: Set(Some(total)),
            score_text: Set(None),
            observed_at: Set(None),
            submitted_at: Set(store_time(submitted_at)),
            source_kind: Set("current".into()),
            content_digest: Set(digest(&data)?),
            detail_json: Set(store_json(serde_json::to_value(data)?)),
            ..Default::default()
        },
    )
    .await
}
impl WwRepository {
    pub async fn training_submission(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
    ) -> Result<Option<TrainingSubmission>> {
        self.ensure_owner_current(owner).await?;
        ensure!(
            binding.owner_user_id == owner.storage_key(),
            "练度所有者不匹配"
        );
        let result = match find_on(&self.db.orm(), binding).await? {
            Some(row) => Some(read_submission_on(&self.db.orm(), row).await?),
            None => None,
        };
        self.ensure_owner_current(owner).await?;
        Ok(result)
    }
    pub async fn ensure_training_submission_current(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        revision: i64,
    ) -> Result<()> {
        self.ensure_owner_current(owner).await?;
        ensure!(
            binding.owner_user_id == owner.storage_key(),
            "练度所有者不匹配"
        );
        ensure!(
            find_on(&self.db.orm(), binding)
                .await?
                .is_some_and(|row| row.revision == revision),
            "练度提交已修改或删除，请重新查询"
        );
        self.ensure_owner_current(owner).await
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn save_training_submission(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        input: &TrainingSubmissionInput,
        roster: &EchoRosterProof,
        proofs: &[EchoRoleProof],
        default_selected: bool,
        mode: TrainingSaveMode,
        now: DateTime<Utc>,
    ) -> Result<TrainingSaveOutcome> {
        ensure!(
            mode == TrainingSaveMode::SelfReport,
            "群触发练度更新必须提供完整作用域证明"
        );
        self.save_training_on(
            owner,
            binding,
            input,
            roster,
            proofs,
            default_selected,
            mode,
            None,
            now,
        )
        .await
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn save_training_group_refresh(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        input: &TrainingSubmissionInput,
        roster: &EchoRosterProof,
        proofs: &[EchoRoleProof],
        rank_proof: &TrainingRankProof,
        requires_login: bool,
        now: DateTime<Utc>,
    ) -> Result<TrainingSaveOutcome> {
        ensure!(
            requires_login == rank_proof.requires_login
                && rank_proof.eligible_actor_binding.as_ref() == Some(binding),
            "触发者当前UID不在授权练度范围"
        );
        ensure!(
            input.group_target.is_none(),
            "群触发更新不能新增或重启成员关系"
        );
        self.save_training_on(
            owner,
            binding,
            input,
            roster,
            proofs,
            true,
            TrainingSaveMode::GroupRefresh,
            Some(rank_proof),
            now,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn save_training_on(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        input: &TrainingSubmissionInput,
        roster: &EchoRosterProof,
        proofs: &[EchoRoleProof],
        default_selected: bool,
        mode: TrainingSaveMode,
        rank_proof: Option<&TrainingRankProof>,
        now: DateTime<Utc>,
    ) -> Result<TrainingSaveOutcome> {
        ensure!(
            input.complete && !input.roles.is_empty() && input.roles.len() <= MAX_ROLES,
            "没有完整的已存缓存评分，练度提交保持不变"
        );
        if let Some(name) = &input.name {
            ensure!(
                name.len() <= 1024
                    && name.chars().count() <= 256
                    && !name.chars().any(char::is_control),
                "练度昵称无效"
            );
        }
        let stamps: BTreeMap<_, _> = proofs
            .iter()
            .filter_map(|p| p.stamp.clone().map(|s| (p.role_id, s)))
            .collect();
        ensure!(
            !input.roles.is_empty() && input.roles.len() <= stamps.len(),
            "练度提交必须基于当前已存面板缓存"
        );
        let mut ids = BTreeSet::new();
        let mut evidence = Vec::new();
        let mut total = 0.0;
        for role in &input.roles {
            validate_role(role)?;
            ensure!(ids.insert(role.role_id), "练度角色重复");
            let stamp = stamps
                .get(&role.role_id)
                .ok_or_else(|| anyhow!("练度角色缺少缓存证明"))?;
            ensure!(
                role.current_roster == roster.active_ids.contains(&role.role_id)
                    && stamp.character_id == i64::from(role.role_id),
                "练度来源不匹配"
            );
            if role.score >= 175.0 {
                total += role.score;
            }
            evidence.push((role.clone(), stamp.clone()));
        }
        ensure!(total.is_finite() && total <= 1e15, "练度总分超过可靠范围");
        let data = TrainingDocument {
            schema_version: 1,
            name: input.name.clone(),
            scoring_revision: Some(input.scoring_revision),
            complete: true,
            cache_digest: Some(digest(&(
                binding,
                &roster.context,
                &roster.active_ids,
                &roster.role_ids,
                proofs,
                input.scoring_revision,
            ))?),
            uncached_count: Some(proofs.iter().filter(|p| p.stamp.is_none()).count()),
            roles_digest: digest(&evidence)?,
            provenance: TrainingProvenance::CurrentCache,
            roles: input.roles.iter().cloned().map(Into::into).collect(),
            stamps: evidence.into_iter().map(|(_, stamp)| stamp).collect(),
        };
        if let Some(proof) = rank_proof {
            let current = rank_metadata_on(self, owner, &proof.scope, proof.requires_login).await?;
            ensure!(
                current.authorization_digest == proof.authorization_digest
                    && current.eligible_actor_binding.as_ref() == Some(binding),
                "群策略、成员或绑定已变化，练度更新取消"
            );
        }
        let group = match &input.group_target {
            Some(target) => {
                require_group_owner(owner, target)?;
                Some(self.ensure_group(target).await?)
            }
            None => None,
        };
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        lock_binding_on(&tx.orm(), owner, binding, default_selected).await?;
        lock_scoring_on(&tx, input.scoring_revision).await?;
        Self::ensure_echo_read_current_on(&tx, owner, binding, roster, proofs, default_selected)
            .await?;
        let old = find_on(&tx.orm(), binding).await?;
        ensure!(
            old.as_ref().map(|r| r.revision) == input.expected_revision,
            "练度提交已变化，请重新读取后提交"
        );
        if mode == TrainingSaveMode::GroupRefresh && total == 0.0 {
            let previous = match old {
                Some(row) => Some(read_submission_on(&tx.orm(), row).await?),
                None => None,
            };
            tx.commit().await?;
            return Ok(TrainingSaveOutcome::KeptExisting(previous));
        }
        let revision = old.map_or(Ok(1), |r| {
            r.revision
                .checked_add(1)
                .ok_or_else(|| anyhow!("练度版本已耗尽"))
        })?;
        write_document_on(&tx.orm(), binding, revision, total, Some(now), data).await?;
        if let Some(group) = group {
            tx.require_group(&group).await?;
            let current = Self::require_binding_on(&tx.orm(), binding).await?;
            Self::save_group_binding_on(&tx.orm(), group.id, current.id, false).await?;
        }
        let row = find_on(&tx.orm(), binding)
            .await?
            .ok_or_else(|| anyhow!("练度提交写入未确认"))?;
        let result = read_submission_on(&tx.orm(), row).await?;
        Self::ensure_owner_on(&tx, owner).await?;
        tx.commit().await?;
        Ok(TrainingSaveOutcome::Saved(result))
    }
}
struct Candidate {
    owner: ResolvedOwner,
    binding: bindings::Model,
    header: rankings::Header,
}
struct RankMetadata {
    candidates: Vec<Candidate>,
    candidate_count: usize,
    eligible_actor_binding: Option<Binding>,
    uncomputed_bindings: Vec<(ResolvedOwner, Binding)>,
    digest: String,
    authorization_digest: String,
}
async fn rank_metadata_on(
    repo: &WwRepository,
    actor: &ResolvedOwner,
    scope: &TrainingRankScope,
    requires_login: bool,
) -> Result<RankMetadata> {
    let target = match scope {
        TrainingRankScope::Group(t) => Some(t.as_ref()),
        TrainingRankScope::Bot(_) => None,
    };
    let authority =
        rankings::scope_bindings(repo, actor, scope.route(), target, requires_login).await?;
    let candidate_count = authority.rows.len();
    let mut candidates = Vec::new();
    let mut eligible = None;
    let mut uncomputed_bindings = Vec::new();
    let mut fingerprints = Vec::new();
    for row in authority.rows {
        if row.owner.storage_key() == actor.storage_key() && row.binding.is_default {
            eligible = Some(row.binding.clone().into());
        }
        let header = rankings::headers()
            .filter(headers::Column::BindingId.eq(row.binding.id))
            .filter(headers::Column::Kind.eq("training"))
            .filter(headers::Column::RecordKey.eq("training"))
            .into_model::<rankings::Header>()
            .one(&repo.db.orm())
            .await?;
        fingerprints.push((row.binding.id, header.clone()));
        let needs_compute = row.binding.panel_revision > 0
            && match &header {
                None => true,
                Some(existing) => existing
                    .submitted_at
                    .is_none_or(|submitted| row.binding.updated_at > submitted),
            };
        if needs_compute {
            uncomputed_bindings.push((row.owner.clone(), row.binding.clone().into()));
        }
        if let Some(header) = header {
            candidates.push(Candidate {
                owner: row.owner,
                binding: row.binding,
                header,
            });
        }
    }
    Ok(RankMetadata {
        candidates,
        candidate_count,
        eligible_actor_binding: eligible,
        uncomputed_bindings,
        digest: digest(&(&authority.digest, fingerprints))?,
        authorization_digest: authority.digest,
    })
}
impl WwRepository {
    pub async fn training_rank_read(
        &self,
        actor: &ResolvedOwner,
        scope: &TrainingRankScope,
        requires_login: bool,
    ) -> Result<TrainingRankRead> {
        let metadata = rank_metadata_on(self, actor, scope, requires_login).await?;
        let mut positive = metadata
            .candidates
            .iter()
            .filter(|r| r.header.score.is_some_and(|s| s.is_finite() && s > 0.0))
            .collect::<Vec<_>>();
        positive.sort_by(|a, b| {
            b.header
                .score
                .unwrap_or_default()
                .total_cmp(&a.header.score.unwrap_or_default())
                .then_with(|| a.binding.game_uid.cmp(&b.binding.game_uid))
                .then_with(|| a.binding.owner_user_id.cmp(&b.binding.owner_user_id))
        });
        let self_index = positive
            .iter()
            .position(|r| r.binding.owner_user_id == actor.storage_key() && r.binding.is_default);
        let mut selected = (0..positive.len().min(20)).collect::<Vec<_>>();
        if let Some(index) = self_index.filter(|v| *v >= 20) {
            selected.push(index)
        }
        let mut rows = Vec::new();
        let mut self_row = None;
        let mut bytes = 0usize;
        for index in selected {
            let candidate = positive[index];
            let row = headers::Entity::find_by_id(candidate.header.id)
                .one(&self.db.orm())
                .await?
                .ok_or_else(|| anyhow!("练度提交已删除"))?;
            ensure!(
                row.revision == candidate.header.revision
                    && row.content_digest == candidate.header.content_digest,
                "练度提交读取期间已变化"
            );
            let mut record = read_submission_on(&self.db.orm(), row).await?;
            bytes += serde_json::to_vec(&record.roles)?.len();
            ensure!(
                bytes <= MAX_DETAIL_BYTES,
                "练度榜全部角色资料超过32MiB，未截断"
            );
            record.rank = Some(index + 1);
            record.avatar_subject = Some(AvatarIdentity {
                route: candidate.owner.native().route().clone(),
                identity: candidate.owner.native().identity().clone(),
            });
            if index >= 20 {
                self_row = Some(record)
            } else {
                rows.push(record)
            }
        }
        let self_prev_gap = self_index.and_then(|idx| {
            if idx == 0 {
                return None;
            }
            let prev = positive[idx - 1].header.score?;
            let curr = positive[idx].header.score?;
            Some((prev - curr).max(0.0))
        });
        let proof = TrainingRankProof {
            scope: scope.clone(),
            requires_login,
            digest: metadata.digest,
            authorization_digest: metadata.authorization_digest,
            eligible_actor_binding: metadata.eligible_actor_binding.clone(),
        };
        self.ensure_training_rank_current(actor, &proof, requires_login)
            .await?;
        Ok(TrainingRankRead {
            rows,
            self_row,
            self_prev_gap,
            eligible_actor_binding: metadata.eligible_actor_binding,
            uncomputed_bindings: metadata.uncomputed_bindings,
            candidate_count: metadata.candidate_count,
            positive_submission_count: positive.len(),
            proof,
        })
    }
    pub async fn ensure_training_rank_current(
        &self,
        actor: &ResolvedOwner,
        proof: &TrainingRankProof,
        requires_login: bool,
    ) -> Result<()> {
        ensure!(requires_login == proof.requires_login, "练度登录策略已变化");
        let current = rank_metadata_on(self, actor, &proof.scope, requires_login).await?;
        ensure!(
            current.digest == proof.digest
                && current.eligible_actor_binding == proof.eligible_actor_binding,
            "练度成员、策略、绑定或提交记录已变化，请重新查询"
        );
        self.ensure_owner_current(actor).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn submitted_role_order_and_cache_evidence_survive_as_one_aggregate() {
        let (_host, repo, owner) =
            super::super::compact_catalog::test_fixture("training-aggregate").await;
        let binding = Binding {
            owner_user_id: owner.storage_key(),
            game_uid: "100000002".into(),
            server_id: Some("asia".into()),
            is_default: true,
        };
        repo.upsert_binding(&owner, &binding).await.unwrap();
        let now = Utc::now();
        let evidence = [1502, 1501]
            .into_iter()
            .map(|id| {
                let role = TrainingRoleScore {
                    role_id: id,
                    score: 180.0,
                    grade: "s".into(),
                    level: 90,
                    star_level: 5,
                    chain: 1,
                    weapon_id: Some(11),
                    weapon_level: Some(90),
                    weapon_rank: Some(1),
                    sonata: None,
                    current_roster: true,
                };
                let stamp = EchoSnapshotStamp {
                    character_id: i64::from(id),
                    schema_version: 1,
                    rules_version: 1,
                    resource_version: "test".into(),
                    panel_source: "kuro_api".into(),
                    revision: 1,
                    refresh_revision: 1,
                    content_hash: format!("{id:064}"),
                    checked_at: now.into(),
                    changed_at: now.into(),
                };
                (role, stamp)
            })
            .collect::<Vec<_>>();
        let data = TrainingDocument {
            schema_version: 1,
            name: None,
            scoring_revision: Some(1),
            complete: true,
            cache_digest: Some("a".repeat(64)),
            uncached_count: Some(0),
            roles_digest: digest(&evidence).unwrap(),
            provenance: TrainingProvenance::CurrentCache,
            roles: evidence
                .iter()
                .map(|(role, _)| role.clone().into())
                .collect(),
            stamps: evidence.iter().map(|(_, stamp)| stamp.clone()).collect(),
        };
        let tx = repo.db.begin().await.unwrap();
        WwRepository::lock_owner_on(&tx, &owner).await.unwrap();
        lock_binding_on(&tx.orm(), &owner, &binding, true)
            .await
            .unwrap();
        write_document_on(&tx.orm(), &binding, 1, 360.0, Some(now), data)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let saved = repo
            .training_submission(&owner, &binding)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            saved.roles.iter().map(|r| r.role_id).collect::<Vec<_>>(),
            vec![1502, 1501]
        );
        assert_eq!(saved.total_score, 360.0);
        let mut raw = find_on(&repo.db.orm(), &binding).await.unwrap().unwrap();
        let mut data: TrainingDocument = serde_json::from_value(raw.detail_json.into()).unwrap();
        data.roles.swap(0, 1);
        raw.detail_json = store_json(serde_json::to_value(&data).unwrap());
        raw.content_digest = digest(&data).unwrap();
        assert!(
            read_submission_on(&repo.db.orm(), raw).await.is_err(),
            "reordering roles without their cache evidence must be detected"
        );
    }
}
