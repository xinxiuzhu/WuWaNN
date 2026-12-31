//! 按用户与区服隔离的抽卡记录存储：保留原始观测与软删除墓碑，重复导入不复活已删记录。
use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use nuono_plugin::{
    RuntimeBotRoute,
    domain::{IdentityKind, IdentityRef, Platform},
};
use nuono_plugin_orm::{DatabaseOrmExt, TransactionOrmExt, sea_orm};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect, sea_query::Expr,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{WwRepository, aggregate_bindings::bindings, aggregate_gacha::records};
use crate::gachalog::{
    formats::{MergeEntry, merge_plan_with_aliases_and_local_anchors},
    model::{ImportDocument, LocalRecordRef, MAX_PULLS, NormalizedPull, validate_uid},
};

const SNAPSHOT_BYTES: usize = 192 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GachaOwner {
    pub route: RuntimeBotRoute,
    pub identity: IdentityRef,
}
impl GachaOwner {
    pub fn key(&self) -> Result<String> {
        for value in [
            &self.route.platform,
            &self.route.instance_id,
            &self.route.bot_self_id,
        ] {
            ensure!(
                !value.trim().is_empty()
                    && value.len() <= 512
                    && !value.chars().any(char::is_control),
                "抽卡记录机器人路由无效"
            );
        }
        let route = self.route.platform.to_ascii_lowercase();
        let platform_matches = match &self.identity.platform() {
            Platform::OneBot => matches!(route.as_str(), "onebot" | "onebot v11"),
            Platform::QqOfficial => matches!(route.as_str(), "qq" | "qq_official" | "qq official"),
            other => route == other.as_str().to_ascii_lowercase(),
        };
        ensure!(platform_matches, "抽卡记录身份平台与机器人路由不一致");
        let _: IdentityRef =
            serde_json::from_value(crate::database::storage_scalars::application_json(
                serde_json::to_value(&self.identity)?,
            ))?;
        ensure!(
            *self.identity.kind() == IdentityKind::User,
            "抽卡记录所有者必须是原生用户身份"
        );
        ensure!(
            serde_json::to_vec(&self.identity)?.len() <= 4096,
            "抽卡记录身份过长"
        );
        hash(&("gacha-owner-v1", self))
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GachaSourceAlias {
    pub id_namespace: String,
    pub external_id: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GachaRecord {
    pub record_id: String,
    /// Stable append-only identifier; never renumbered after an older import or deletion.
    pub sequence: i64,
    /// Ordering within the original pool's merged observation sequence.
    pub position: i64,
    pub origin: NormalizedPull,
    pub matching: NormalizedPull,
    pub pull: NormalizedPull,
    pub deleted: bool,
    pub aliases: Vec<GachaSourceAlias>,
}
impl GachaRecord {
    /// Export the edited gameplay fields while retaining enriched source metadata.
    pub fn export_pull(&self) -> NormalizedPull {
        let mut pull = self.pull.clone();
        pull.local_record_ref = None;
        if pull.external_id.is_none() {
            pull.external_id = self.matching.external_id.clone();
            pull.id_namespace = self.matching.id_namespace.clone();
        }
        if pull.timezone_offset_minutes.is_none() {
            pull.timezone_offset_minutes = self.matching.timezone_offset_minutes;
        }
        if pull.gacha_id.is_none() {
            pull.gacha_id = self.matching.gacha_id.clone();
        }
        pull
    }
    pub fn export_pull_with_ref(&self, binding_id: i64) -> Result<NormalizedPull> {
        ensure!(!self.deleted, "已删除的抽卡记录不能导出为有效本地引用");
        let mut pull = self.export_pull();
        pull.local_record_ref = Some(LocalRecordRef {
            dataset_key: dataset_key(binding_id)?,
            record_id: self.record_id.clone(),
            current_hash: pull.current_hash()?,
        });
        pull.validate()?;
        Ok(pull)
    }
}
#[derive(Clone, Debug)]
pub struct GachaSnapshot {
    pub binding_id: i64,
    pub server_id: String,
    access: crate::identity::ResolvedOwner,
    pub owner: GachaOwner,
    pub game_uid: String,
    pub revision: i64,
    pub records: Vec<GachaRecord>,
    pub include_deleted: bool,
    seal: String,
}
impl GachaSnapshot {
    fn seal(&self) -> Result<String> {
        hash(&(
            &self.owner,
            self.binding_id,
            &self.server_id,
            &self.game_uid,
            self.revision,
            &self.records,
            self.include_deleted,
        ))
    }
}
#[derive(Clone, Copy, Debug)]
pub struct GachaSnapshotBudget {
    pub max_records: usize,
    pub max_bytes: usize,
}
impl Default for GachaSnapshotBudget {
    fn default() -> Self {
        Self {
            max_records: MAX_PULLS,
            max_bytes: SNAPSHOT_BYTES,
        }
    }
}
#[derive(Clone, Debug)]
pub struct GachaPage {
    pub revision: i64,
    pub records: Vec<GachaRecord>,
    pub next_sequence: Option<i64>,
}
#[derive(Clone, Debug)]
pub struct GachaImportPlan {
    pub base_revision: i64,
    pub batch_hash: String,
    pub added: usize,
    pub matched: usize,
    pub protected: usize,
    snapshot: GachaSnapshot,
    document: ImportDocument,
    entries: Vec<MergeEntry>,
    source_hash: Option<String>,
    local_refs: HashSet<usize>,
    /// 本次导入真实记录后需同步清理的鸣潮工坊占位抽记录 ID。
    replaced_fillers: Vec<String>,
}
impl GachaImportPlan {
    pub fn with_source_hash(mut self, value: &str) -> Result<Self> {
        ensure!(digest(value), "抽卡导入原文件摘要无效");
        self.source_hash = Some(value.to_owned());
        Ok(self)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GachaImportOutcome {
    Applied {
        revision: i64,
        added: usize,
        matched: usize,
        protected: usize,
    },
    AlreadyApplied {
        revision: i64,
        added: usize,
        matched: usize,
        protected: usize,
    },
    Conflict {
        current_revision: i64,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum GachaEditDelta {
    Update {
        record_id: String,
        pull: NormalizedPull,
    },
    Delete {
        record_id: String,
    },
    Insert {
        pull: NormalizedPull,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GachaMutationOutcome {
    Applied { revision: i64, changed: usize },
    Conflict { current_revision: i64 },
}
struct DigestWriter {
    digest: Sha256,
    bytes: usize,
}
impl std::io::Write for DigestWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.digest.update(buf);
        self.bytes += buf.len();
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn hash(value: &impl Serialize) -> Result<String> {
    let mut writer = DigestWriter {
        digest: Sha256::new(),
        bytes: 0,
    };
    serde_json::to_writer(&mut writer, value)?;
    Ok(format!("{:x}", writer.digest.finalize()))
}
fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(crate) fn dataset_key(binding_id: i64) -> Result<String> {
    ensure!(binding_id > 0, "抽卡绑定标识无效");
    hash(&("gacha-binding-v1", binding_id))
}
/// 仅当记录被手动编辑或二次导入补全匹配元数据时写入 `origin_json`，未分歧的记录保持 NULL。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OriginSnapshot {
    origin: NormalizedPull,
    matching: NormalizedPull,
}

/// 将 `wuwa_gacha_records` 的结构化业务列还原为规范化抽卡记录。
#[allow(clippy::too_many_arguments)]
pub(crate) fn pull_from_columns(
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
) -> Result<NormalizedPull> {
    let pull = NormalizedPull {
        pool_id: u8::try_from(pool_id).context("抽卡卡池编号超出范围")?,
        resource_id,
        quality: u8::try_from(quality_level).context("抽卡星级超出范围")?,
        resource_type,
        name,
        count: u32::try_from(item_count).context("抽卡物品数量超出范围")?,
        time: pulled_at,
        timezone_offset_minutes: timezone_offset_minutes
            .map(i32::try_from)
            .transpose()
            .context("抽卡时区偏移超出范围")?,
        external_id,
        id_namespace,
        gacha_id,
        source,
        source_order: u64::try_from(source_order).context("抽卡来源序号不能为负数")?,
        extra: crate::database::storage_scalars::application_json(extra_json),
        local_record_ref: None,
    };
    pull.validate()?;
    Ok(pull)
}

/// 估算单条结构化抽卡行在快照预算中的字节占用，避免读取阶段重复序列化整行 JSON。
#[expect(
    clippy::too_many_arguments,
    reason = "直接按结构化抽卡列字段估算快照字节预算，避免构造临时包装体"
)]
pub(crate) fn estimated_row_bytes(
    name: &str,
    resource_type: &str,
    pulled_at: &str,
    external_id: Option<&str>,
    id_namespace: Option<&str>,
    gacha_id: Option<&str>,
    source: &str,
    extra_json: &crate::database::storage_scalars::JsonText,
    origin_json: Option<&crate::database::storage_scalars::JsonText>,
) -> Result<usize> {
    let mut bytes = 96_usize
        + name.len()
        + resource_type.len()
        + pulled_at.len()
        + source.len()
        + external_id.map_or(0, str::len)
        + id_namespace.map_or(0, str::len)
        + gacha_id.map_or(0, str::len)
        + serde_json::to_vec(extra_json)?.len();
    if let Some(origin) = origin_json {
        bytes += serde_json::to_vec(origin)?.len();
    }
    Ok(bytes)
}

fn decode(row: records::Model) -> Result<GachaRecord> {
    let origin_json = row.origin_json;
    let pull = pull_from_columns(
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
    let (origin, matching) = match origin_json {
        Some(raw) => {
            let snapshot: OriginSnapshot =
                serde_json::from_value(crate::database::storage_scalars::application_json(raw))?;
            snapshot.origin.validate()?;
            snapshot.matching.validate()?;
            ensure!(
                snapshot.origin.same_content(&snapshot.matching),
                "抽卡原始记录与匹配记录损坏"
            );
            (snapshot.origin, snapshot.matching)
        }
        None => (pull.clone(), pull.clone()),
    };
    let mut aliases = Vec::new();
    for candidate in [&pull, &matching] {
        if let Some((ns, ext)) = candidate.external_key() {
            let alias = GachaSourceAlias {
                id_namespace: ns.to_owned(),
                external_id: ext.to_owned(),
            };
            if !aliases.contains(&alias) {
                aliases.push(alias);
            }
        }
    }
    aliases.sort_by(|a, b| a.id_namespace.cmp(&b.id_namespace));
    Ok(GachaRecord {
        record_id: row.id,
        sequence: row.sequence,
        position: row.position,
        origin,
        matching,
        pull,
        deleted: row.deleted,
        aliases,
    })
}

fn is_mcgf_filler(pull: &NormalizedPull) -> bool {
    pull.source == "鸣潮工坊"
        && pull
            .extra
            .get("isFiller")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
}

/// 当真实官方/文件抽卡记录合并到已含「鸣潮工坊」占位抽的本地快照时，
/// 精准计算被真实记录覆盖的占位抽索引，保证先导入工坊再云鸣潮更新绝不重复累计抽数，且重复更新幂等。
fn select_superseded_mcgf_fillers(
    snapshot: &GachaSnapshot,
    document: &ImportDocument,
) -> HashSet<usize> {
    if document
        .info
        .get("source")
        .and_then(serde_json::Value::as_str)
        == Some("鸣潮工坊")
    {
        return HashSet::new();
    }

    struct ExCycle {
        five_idx: usize,
        fillers: Vec<usize>,
        existing_real_count: usize,
    }

    let mut superseded = HashSet::new();
    for pool_id in 1..=13u8 {
        let mut ex_old: Vec<usize> = snapshot
            .records
            .iter()
            .enumerate()
            .filter_map(|(i, r)| (!r.deleted && r.matching.pool_id == pool_id).then_some(i))
            .collect();
        ex_old.reverse();
        if !ex_old
            .iter()
            .any(|&i| is_mcgf_filler(&snapshot.records[i].matching))
        {
            continue;
        }

        let mut inc_old: Vec<usize> = document
            .pulls
            .iter()
            .enumerate()
            .filter_map(|(i, p)| (p.pool_id == pool_id && !is_mcgf_filler(p)).then_some(i))
            .collect();
        inc_old.reverse();
        if inc_old.is_empty() {
            continue;
        }

        let mut cycles = Vec::new();
        let mut pending_fillers = Vec::new();
        let mut pending_real = 0usize;
        for &idx in &ex_old {
            let pull = &snapshot.records[idx].matching;
            if pull.quality == 5 {
                cycles.push(ExCycle {
                    five_idx: idx,
                    fillers: std::mem::take(&mut pending_fillers),
                    existing_real_count: pending_real,
                });
                pending_real = 0;
            } else if is_mcgf_filler(pull) {
                pending_fillers.push(idx);
            } else {
                pending_real += 1;
            }
        }
        if cycles.is_empty() {
            continue;
        }

        let inc_fives: Vec<(usize, usize)> = inc_old
            .iter()
            .enumerate()
            .filter_map(|(pos, &doc_idx)| {
                (document.pulls[doc_idx].quality == 5).then_some((pos, doc_idx))
            })
            .collect();
        if inc_fives.is_empty() {
            continue;
        }

        // 寻找新导入记录中最早且能与本地五星对齐的锚点；若同秒同五星多次出现则从尾部倒推对齐。
        let mut anchor: Option<(usize, usize)> = None;
        for &(inc_pos, doc_idx) in &inc_fives {
            let target = &document.pulls[doc_idx];
            let matching_cycles: Vec<usize> = cycles
                .iter()
                .enumerate()
                .filter_map(|(c_idx, c)| {
                    snapshot.records[c.five_idx]
                        .matching
                        .same_content(target)
                        .then_some(c_idx)
                })
                .collect();
            if matching_cycles.is_empty() {
                continue;
            }
            let inc_same_cnt = inc_fives
                .iter()
                .filter(|&&(_, d_idx)| document.pulls[d_idx].same_content(target))
                .count();
            let chosen_cycle =
                matching_cycles[matching_cycles.len().saturating_sub(inc_same_cnt)];
            anchor = Some((chosen_cycle, inc_pos));
            break;
        }
        let Some((anchor_cycle_idx, first_inc_pos)) = anchor else {
            continue;
        };

        // 边界五星周期：仅抵消新补入的真实前置抽数（扣除本地已有的真实抽，确保多次同步幂等）。
        let boundary = &cycles[anchor_cycle_idx];
        let additional_real = first_inc_pos.saturating_sub(boundary.existing_real_count);
        let drop_count = boundary.fillers.len().min(additional_real);
        for &filler_idx in boundary.fillers.iter().rev().take(drop_count) {
            superseded.insert(filler_idx);
        }

        // 锚点之后的五星周期若落在新记录覆盖范围内，其工坊占位抽已完全被真实三四星替代，全部清理。
        let inc_newest_time = document.pulls[*inc_old.last().unwrap()].time.as_str();
        for cycle in &cycles[anchor_cycle_idx + 1..] {
            if snapshot.records[cycle.five_idx].matching.time.as_str() <= inc_newest_time {
                superseded.extend(cycle.fillers.iter().copied());
            }
        }
    }
    superseded
}

/// Merge preparation is pure and runs before taking the database writer lock.
/// Call with a complete bounded snapshot including tombstones.
pub fn prepare_gacha_import(
    snapshot: &GachaSnapshot,
    document: &ImportDocument,
) -> Result<GachaImportPlan> {
    snapshot.owner.key()?;
    ensure!(
        snapshot.seal == snapshot.seal()?,
        "抽卡快照已被调用方更改，请重新读取"
    );
    document.validate()?;
    let mut size = DigestWriter {
        digest: Sha256::new(),
        bytes: 0,
    };
    serde_json::to_writer(&mut size, document)?;
    ensure!(
        size.bytes <= SNAPSHOT_BYTES / 3,
        "单次抽卡导入规范化内容超过64MiB预算，请分批导入"
    );
    ensure!(
        snapshot.game_uid == document.uid && snapshot.include_deleted,
        "抽卡导入需要同 UID 的完整含删除标记快照"
    );
    ensure!(
        snapshot.records.len() <= MAX_PULLS,
        "抽卡历史超过合并快照预算，请使用分页读取"
    );
    let superseded = select_superseded_mcgf_fillers(snapshot, document);
    let mut replaced_fillers: Vec<String> = Vec::with_capacity(superseded.len());
    let mut kept_indices: Vec<usize> = Vec::with_capacity(snapshot.records.len());
    let mut old_to_kept: HashMap<usize, usize> = HashMap::with_capacity(snapshot.records.len());
    for (idx, record) in snapshot.records.iter().enumerate() {
        if superseded.contains(&idx) {
            replaced_fillers.push(record.record_id.clone());
        } else {
            old_to_kept.insert(idx, kept_indices.len());
            kept_indices.push(idx);
        }
    }
    let existing: Vec<_> = kept_indices
        .iter()
        .map(|&i| snapshot.records[i].matching.clone())
        .collect();
    let aliases: Vec<_> = kept_indices
        .iter()
        .map(|&i| {
            snapshot.records[i]
                .aliases
                .iter()
                .map(|alias| (alias.id_namespace.clone(), alias.external_id.clone()))
                .collect()
        })
        .collect();
    let key = dataset_key(snapshot.binding_id)?;
    let indices: HashMap<_, _> = snapshot
        .records
        .iter()
        .enumerate()
        .map(|(i, row)| (row.record_id.as_str(), i))
        .collect();
    let mut views = document.pulls.clone();
    let mut local_anchors = vec![None; views.len()];
    let mut local_refs = HashSet::new();
    for (index, incoming) in document.pulls.iter().enumerate() {
        if let Some(reference) = &incoming.local_record_ref {
            if reference.dataset_key != key {
                continue;
            }
            let old = *indices
                .get(reference.record_id.as_str())
                .context("本地抽卡引用记录不存在，请重新导出")?;
            let row = &snapshot.records[old];
            ensure!(
                !row.deleted
                    && incoming.current_hash()? == reference.current_hash
                    && row.export_pull().current_hash()? == reference.current_hash,
                "本地抽卡引用内容已变更或删除，请重新导出"
            );
            if let Some(&kept_pos) = old_to_kept.get(&old) {
                views[index] = row.matching.clone();
                local_anchors[index] = Some(kept_pos);
                local_refs.insert(index);
            }
        }
    }
    let mut merged =
        merge_plan_with_aliases_and_local_anchors(&existing, &views, &aliases, &local_anchors)?;
    for entry in &mut merged.entries {
        if let Some(kept_pos) = entry.existing {
            entry.existing = Some(kept_indices[kept_pos]);
        }
    }
    let mut matched = 0;
    let mut protected = 0;
    for entry in &merged.entries {
        if let (Some(old), Some(_)) = (entry.existing, entry.incoming) {
            matched += 1;
            let record = &snapshot.records[old];
            protected += usize::from(record.deleted || record.pull != record.origin);
        }
    }
    Ok(GachaImportPlan {
        base_revision: snapshot.revision,
        batch_hash: document.batch_hash()?,
        added: merged.added,
        matched,
        protected,
        snapshot: snapshot.clone(),
        document: document.clone(),
        entries: merged.entries,
        source_hash: None,
        local_refs,
        replaced_fillers,
    })
}

impl WwRepository {
    async fn gacha_binding(
        &self,
        owner: &GachaOwner,
        selector: &str,
    ) -> Result<(crate::identity::ResolvedOwner, bindings::Model)> {
        owner.key()?;
        crate::gachalog::model::validate_selector(selector)?;
        let (uid, server) = selector
            .split_once('@')
            .map_or((selector, None), |(uid, server)| (uid, Some(server)));
        validate_uid(uid)?;
        let native =
            crate::identity::NativeOwner::new(owner.route.clone(), owner.identity.clone())?;
        let access = self.resolve_owner(&native).await?;
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, &access).await?;
        let row =
            match Self::resolve_stored_binding_on(&tx.orm(), access.storage_key(), uid, server)
                .await?
            {
                Some(row) => row,
                None => {
                    // External formats can omit the server. Keep that absence explicit until the
                    // user supplies a server; never infer one from the UID's spelling.
                    let binding = super::Binding {
                        owner_user_id: access.storage_key(),
                        game_uid: uid.into(),
                        server_id: Some(server.unwrap_or("unassigned").into()),
                        is_default: false,
                    };
                    let id = Self::save_binding(&tx.orm(), &binding).await?;
                    bindings::Entity::update_many()
                        .col_expr(bindings::Column::IsBound, Expr::value(false))
                        .filter(bindings::Column::Id.eq(id))
                        .exec(&tx.orm())
                        .await?;
                    bindings::Entity::find_by_id(id)
                        .one(&tx.orm())
                        .await?
                        .context("抽卡绑定创建失败")?
                }
            };
        tx.commit().await?;
        Ok((access, row))
    }
    pub async fn gacha_snapshot(
        &self,
        owner: &GachaOwner,
        uid: &str,
        include_deleted: bool,
    ) -> Result<GachaSnapshot> {
        self.gacha_snapshot_with_budget(owner, uid, include_deleted, GachaSnapshotBudget::default())
            .await
    }
    pub async fn gacha_snapshot_with_budget(
        &self,
        owner: &GachaOwner,
        uid: &str,
        include_deleted: bool,
        budget: GachaSnapshotBudget,
    ) -> Result<GachaSnapshot> {
        ensure!(
            (1..=MAX_PULLS).contains(&budget.max_records)
                && (1..=SNAPSHOT_BYTES).contains(&budget.max_bytes),
            "抽卡快照预算无效"
        );
        let (access, binding) = self.gacha_binding(owner, uid).await?;
        let key = binding.id;
        for _ in 0..3 {
            self.ensure_owner_current(&access).await?;
            let before = bindings::Entity::find_by_id(key)
                .one(&self.db.orm())
                .await?
                .context("抽卡绑定已变化")?;
            ensure!(
                before.owner_user_id == access.storage_key(),
                "抽卡数据归属已变化"
            );
            let revision = before.gacha_revision;
            let mut items = Vec::new();
            let mut cursor = 0;
            let mut bytes = 0;
            loop {
                let mut query = records::Entity::find()
                    .filter(records::Column::BindingId.eq(key))
                    .filter(records::Column::Sequence.gt(cursor));
                if !include_deleted {
                    query = query.filter(records::Column::Deleted.eq(false));
                }
                let rows = query
                    .order_by_asc(records::Column::Sequence)
                    .limit(500)
                    .all(&self.db.orm())
                    .await?;
                if rows.is_empty() {
                    break;
                }
                for row in rows {
                    cursor = row.sequence;
                    bytes += estimated_row_bytes(
                        &row.name,
                        &row.resource_type,
                        &row.pulled_at,
                        row.external_id.as_deref(),
                        row.id_namespace.as_deref(),
                        row.gacha_id.as_deref(),
                        &row.source,
                        &row.extra_json,
                        row.origin_json.as_ref(),
                    )?;
                    ensure!(
                        bytes <= budget.max_bytes && items.len() < budget.max_records,
                        "抽卡历史超过完整快照预算，请分页读取；已有记录未删减"
                    );
                    items.push(decode(row)?);
                }
            }
            let after = bindings::Entity::find_by_id(key)
                .one(&self.db.orm())
                .await?
                .context("抽卡绑定已变化")?;
            self.ensure_owner_current(&access).await?;
            if after.gacha_revision == revision && after.owner_user_id == access.storage_key() {
                items.sort_by_key(|r| (r.origin.pool_id, r.position, r.sequence));
                let mut snapshot = GachaSnapshot {
                    binding_id: key,
                    server_id: after.server_id,
                    access,
                    owner: owner.clone(),
                    game_uid: after.game_uid,
                    revision,
                    records: items,
                    include_deleted,
                    seal: String::new(),
                };
                snapshot.seal = snapshot.seal()?;
                return Ok(snapshot);
            }
        }
        bail!("抽卡历史正在更新，无法取得一致快照，请重试")
    }
    pub async fn gacha_page(
        &self,
        owner: &GachaOwner,
        uid: &str,
        after_sequence: i64,
        limit: u64,
        include_deleted: bool,
    ) -> Result<GachaPage> {
        ensure!(
            after_sequence >= 0 && (1..=500).contains(&limit),
            "抽卡分页范围无效"
        );
        let (access, binding) = self.gacha_binding(owner, uid).await?;
        for _ in 0..3 {
            let before = bindings::Entity::find_by_id(binding.id)
                .one(&self.db.orm())
                .await?
                .context("抽卡绑定已变化")?;
            let mut query = records::Entity::find()
                .filter(records::Column::BindingId.eq(binding.id))
                .filter(records::Column::Sequence.gt(after_sequence));
            if !include_deleted {
                query = query.filter(records::Column::Deleted.eq(false));
            }
            let rows = query
                .order_by_asc(records::Column::Sequence)
                .limit(limit + 1)
                .all(&self.db.orm())
                .await?;
            let more = rows.len() > limit as usize;
            let items = rows
                .into_iter()
                .take(limit as usize)
                .map(decode)
                .collect::<Result<Vec<_>>>()?;
            let after = bindings::Entity::find_by_id(binding.id)
                .one(&self.db.orm())
                .await?
                .context("抽卡绑定已变化")?;
            self.ensure_owner_current(&access).await?;
            ensure!(
                after.owner_user_id == access.storage_key(),
                "抽卡数据归属已变化"
            );
            if before.gacha_revision == after.gacha_revision {
                return Ok(GachaPage {
                    revision: after.gacha_revision,
                    next_sequence: if more {
                        items.last().map(|r| r.sequence)
                    } else {
                        None
                    },
                    records: items,
                });
            }
        }
        bail!("抽卡分页读取时记录发生变化，请重试")
    }
    pub fn prepare_gacha_import(
        &self,
        snapshot: &GachaSnapshot,
        document: &ImportDocument,
    ) -> Result<GachaImportPlan> {
        prepare_gacha_import(snapshot, document)
    }
    pub async fn apply_gacha_import(
        &self,
        plan: &GachaImportPlan,
        base_revision: i64,
        now: DateTime<Utc>,
    ) -> Result<GachaImportOutcome> {
        ensure!(
            plan.snapshot.seal == plan.snapshot.seal()?
                && base_revision == plan.base_revision
                && base_revision == plan.snapshot.revision
                && plan.batch_hash == plan.document.batch_hash()?,
            "抽卡导入计划与审核版本不一致"
        );
        let added = plan.entries.iter().filter(|e| e.existing.is_none()).count();
        let matched = plan
            .entries
            .iter()
            .filter(|e| e.existing.is_some() && e.incoming.is_some())
            .count();
        let protected = plan
            .entries
            .iter()
            .filter(|e| e.incoming.is_some())
            .filter_map(|e| e.existing)
            .filter(|i| {
                let r = &plan.snapshot.records[*i];
                r.deleted || r.pull != r.origin
            })
            .count();
        ensure!(
            plan.added == added && plan.matched == matched && plan.protected == protected,
            "抽卡导入计划摘要已改变"
        );
        let key = plan.snapshot.binding_id;
        let tx = self.db.begin().await?;
        let parent = lock_dataset(&tx, &plan.snapshot.access, key).await?;
        if parent.gacha_revision != base_revision {
            return Ok(GachaImportOutcome::Conflict {
                current_revision: parent.gacha_revision,
            });
        }
        let mut next = parent.gacha_next_sequence;
        let mut positions = BTreeMap::<u8, i64>::new();
        let mut new_records = Vec::with_capacity(50);
        let mut mutated = false;
        if !plan.replaced_fillers.is_empty() {
            mutated = true;
            for ids in plan.replaced_fillers.chunks(200) {
                records::Entity::delete_many()
                    .filter(records::Column::BindingId.eq(key))
                    .filter(records::Column::Id.is_in(ids.iter().cloned()))
                    .exec(&tx.orm())
                    .await?;
            }
        }
        for entry in &plan.entries {
            let pool = entry
                .existing
                .map(|i| plan.snapshot.records[i].origin.pool_id)
                .or_else(|| entry.incoming.map(|i| plan.document.pulls[i].pool_id))
                .context("抽卡合并空项")?;
            let position = positions.entry(pool).or_default();
            if let Some(old) = entry.existing {
                let existing = &plan.snapshot.records[old];
                let mut matching = existing.matching.clone();
                if let Some(new) = entry.incoming.filter(|i| !plan.local_refs.contains(i)) {
                    let incoming = &plan.document.pulls[new];
                    if matching.timezone_offset_minutes.is_none() {
                        matching.timezone_offset_minutes = incoming.timezone_offset_minutes;
                    }
                    if matching.external_id.is_none() {
                        matching.external_id.clone_from(&incoming.external_id);
                        matching.id_namespace.clone_from(&incoming.id_namespace);
                    }
                    if matching.gacha_id.is_none() {
                        matching.gacha_id.clone_from(&incoming.gacha_id);
                    }
                }
                if existing.position != *position || matching != existing.matching {
                    mutated = true;
                    let mut update = records::Entity::update_many()
                        .col_expr(records::Column::Position, Expr::value(*position))
                        .col_expr(
                            records::Column::UpdatedAt,
                            Expr::value(super::storage_scalars::store_time(now)),
                        );
                    if matching != existing.matching {
                        let snapshot = OriginSnapshot {
                            origin: existing.origin.clone(),
                            matching,
                        };
                        update = update.col_expr(
                            records::Column::OriginJson,
                            Expr::value(super::storage_scalars::store_json(serde_json::to_value(
                                snapshot,
                            )?)),
                        );
                    }
                    update
                        .filter(records::Column::Id.eq(&existing.record_id))
                        .filter(records::Column::BindingId.eq(key))
                        .exec(&tx.orm())
                        .await?;
                }
            } else {
                mutated = true;
                let pull = &plan.document.pulls[entry.incoming.context("抽卡合并空项")?];
                let id = uuid::Uuid::new_v4().to_string();
                new_records.push(record_model(key, &id, next, *position, pull, now)?);
                if new_records.len() == 50 {
                    records::Entity::insert_many(std::mem::take(&mut new_records))
                        .exec_without_returning(&tx.orm())
                        .await?;
                }
                next = next.checked_add(1).context("抽卡序号溢出")?;
            }
            *position += 1;
        }
        if !new_records.is_empty() {
            records::Entity::insert_many(new_records)
                .exec_without_returning(&tx.orm())
                .await?;
        }
        if !mutated {
            tx.commit().await?;
            return Ok(GachaImportOutcome::AlreadyApplied {
                revision: parent.gacha_revision,
                added,
                matched,
                protected,
            });
        }
        let revision = parent
            .gacha_revision
            .checked_add(1)
            .context("抽卡版本溢出")?;
        finish_dataset(&tx.orm(), key, revision, next, now).await?;
        tx.commit().await?;
        Ok(GachaImportOutcome::Applied {
            revision,
            added,
            matched,
            protected,
        })
    }
    pub async fn mutate_gacha_records(
        &self,
        owner: &GachaOwner,
        uid: &str,
        base_revision: i64,
        changes: &[GachaEditDelta],
        now: DateTime<Utc>,
    ) -> Result<GachaMutationOutcome> {
        ensure!(
            base_revision >= 0 && !changes.is_empty() && changes.len() <= 1000,
            "抽卡编辑批次大小或版本无效"
        );
        let mut ids = HashSet::new();
        for change in changes {
            match change {
                GachaEditDelta::Update { record_id, pull } => {
                    pull.validate()?;
                    ensure!(ids.insert(record_id), "同一编辑批次不能重复操作记录");
                }
                GachaEditDelta::Delete { record_id } => {
                    ensure!(ids.insert(record_id), "同一编辑批次不能重复操作记录");
                }
                GachaEditDelta::Insert { pull } => pull.validate()?,
            }
        }
        let (access, binding) = self.gacha_binding(owner, uid).await?;
        let key = binding.id;
        let tx = self.db.begin().await?;
        let parent = lock_dataset(&tx, &access, key).await?;
        if parent.gacha_revision != base_revision {
            return Ok(GachaMutationOutcome::Conflict {
                current_revision: parent.gacha_revision,
            });
        }
        let mut next = parent.gacha_next_sequence;
        for change in changes {
            match change {
                GachaEditDelta::Update { record_id, pull } => {
                    let row = records::Entity::find_by_id(record_id)
                        .filter(records::Column::BindingId.eq(key))
                        .one(&tx.orm())
                        .await?
                        .context("抽卡记录不属于当前数据集")?;
                    ensure!(!row.deleted, "已删除的抽卡记录不能被编辑复活");
                    // 首次手动编辑时冻结原始观测快照，保证后续重复导入仍能识别并保护编辑结果。
                    let preserved_origin = match row.origin_json {
                        Some(existing) => existing,
                        None => {
                            let original = pull_from_columns(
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
                            let snapshot = OriginSnapshot {
                                origin: original.clone(),
                                matching: original,
                            };
                            super::storage_scalars::store_json(serde_json::to_value(snapshot)?)
                        }
                    };
                    let source_order =
                        i64::try_from(pull.source_order).context("抽卡来源序号超出范围")?;
                    records::Entity::update_many()
                        .col_expr(
                            records::Column::PoolId,
                            Expr::value(i16::from(pull.pool_id)),
                        )
                        .col_expr(records::Column::ResourceId, Expr::value(pull.resource_id))
                        .col_expr(
                            records::Column::QualityLevel,
                            Expr::value(i16::from(pull.quality)),
                        )
                        .col_expr(
                            records::Column::ResourceType,
                            Expr::value(pull.resource_type.clone()),
                        )
                        .col_expr(records::Column::Name, Expr::value(pull.name.clone()))
                        .col_expr(
                            records::Column::ItemCount,
                            Expr::value(i64::from(pull.count)),
                        )
                        .col_expr(records::Column::PulledAt, Expr::value(pull.time.clone()))
                        .col_expr(
                            records::Column::TimezoneOffsetMinutes,
                            Expr::value(pull.timezone_offset_minutes.map(i64::from)),
                        )
                        .col_expr(
                            records::Column::ExternalId,
                            Expr::value(pull.external_id.clone()),
                        )
                        .col_expr(
                            records::Column::IdNamespace,
                            Expr::value(pull.id_namespace.clone()),
                        )
                        .col_expr(records::Column::GachaId, Expr::value(pull.gacha_id.clone()))
                        .col_expr(records::Column::Source, Expr::value(pull.source.clone()))
                        .col_expr(records::Column::SourceOrder, Expr::value(source_order))
                        .col_expr(
                            records::Column::ExtraJson,
                            Expr::value(super::storage_scalars::store_json(pull.extra.clone())),
                        )
                        .col_expr(records::Column::OriginJson, Expr::value(preserved_origin))
                        .col_expr(
                            records::Column::UpdatedAt,
                            Expr::value(super::storage_scalars::store_time(now)),
                        )
                        .filter(records::Column::Id.eq(record_id))
                        .filter(records::Column::BindingId.eq(key))
                        .exec(&tx.orm())
                        .await?;
                }
                GachaEditDelta::Delete { record_id } => {
                    let changed = records::Entity::update_many()
                        .col_expr(records::Column::Deleted, Expr::value(true))
                        .col_expr(
                            records::Column::UpdatedAt,
                            Expr::value(super::storage_scalars::store_time(now)),
                        )
                        .filter(records::Column::Id.eq(record_id))
                        .filter(records::Column::BindingId.eq(key))
                        .exec(&tx.orm())
                        .await?;
                    ensure!(changed.rows_affected == 1, "抽卡记录不属于当前数据集");
                }
                GachaEditDelta::Insert { pull } => {
                    let last = records::Entity::find()
                        .filter(records::Column::BindingId.eq(key))
                        .filter(records::Column::PoolId.eq(i16::from(pull.pool_id)))
                        .order_by_desc(records::Column::Position)
                        .one(&tx.orm())
                        .await?;
                    let position =
                        last.map_or(Ok(0), |r| r.position.checked_add(1).context("抽卡排序溢出"))?;
                    insert_record(&tx.orm(), key, next, position, pull, now).await?;
                    next = next.checked_add(1).context("抽卡序号溢出")?;
                }
            }
        }
        let revision = parent
            .gacha_revision
            .checked_add(1)
            .context("抽卡版本溢出")?;
        finish_dataset(&tx.orm(), key, revision, next, now).await?;
        tx.commit().await?;
        Ok(GachaMutationOutcome::Applied {
            revision,
            changed: changes.len(),
        })
    }
}
async fn lock_dataset(
    tx: &nuono_plugin::db::Transaction,
    owner: &crate::identity::ResolvedOwner,
    key: i64,
) -> Result<bindings::Model> {
    WwRepository::lock_owner_on(tx, owner).await?;
    let changed = bindings::Entity::update_many()
        .col_expr(
            bindings::Column::GachaRevision,
            Expr::col(bindings::Column::GachaRevision),
        )
        .filter(bindings::Column::Id.eq(key))
        .filter(bindings::Column::OwnerUserId.eq(owner.storage_key()))
        .exec(&tx.orm())
        .await?;
    ensure!(changed.rows_affected == 1, "抽卡数据归属已变化");
    bindings::Entity::find_by_id(key)
        .one(&tx.orm())
        .await?
        .context("抽卡绑定不存在")
}
async fn finish_dataset(
    db: &impl ConnectionTrait,
    key: i64,
    revision: i64,
    next: i64,
    now: DateTime<Utc>,
) -> Result<()> {
    bindings::Entity::update_many()
        .col_expr(bindings::Column::GachaRevision, Expr::value(revision))
        .col_expr(bindings::Column::GachaNextSequence, Expr::value(next))
        .col_expr(
            bindings::Column::UpdatedAt,
            Expr::value(super::storage_scalars::store_time(now)),
        )
        .filter(bindings::Column::Id.eq(key))
        .exec(db)
        .await?;
    Ok(())
}
fn record_model(
    key: i64,
    id: &str,
    sequence: i64,
    position: i64,
    pull: &NormalizedPull,
    now: DateTime<Utc>,
) -> Result<records::ActiveModel> {
    let source_order = i64::try_from(pull.source_order).context("抽卡来源序号超出范围")?;
    Ok(records::ActiveModel {
        id: Set(id.into()),
        binding_id: Set(key),
        sequence: Set(sequence),
        pool_id: Set(i16::from(pull.pool_id)),
        position: Set(position),
        resource_id: Set(pull.resource_id),
        quality_level: Set(i16::from(pull.quality)),
        resource_type: Set(pull.resource_type.clone()),
        name: Set(pull.name.clone()),
        item_count: Set(i64::from(pull.count)),
        pulled_at: Set(pull.time.clone()),
        timezone_offset_minutes: Set(pull.timezone_offset_minutes.map(i64::from)),
        external_id: Set(pull.external_id.clone()),
        id_namespace: Set(pull.id_namespace.clone()),
        gacha_id: Set(pull.gacha_id.clone()),
        source: Set(pull.source.clone()),
        source_order: Set(source_order),
        extra_json: Set(super::storage_scalars::store_json(pull.extra.clone())),
        origin_json: Set(None),
        deleted: Set(false),
        created_at: Set(super::storage_scalars::store_time(now)),
        updated_at: Set(super::storage_scalars::store_time(now)),
    })
}
async fn insert_record(
    db: &impl ConnectionTrait,
    key: i64,
    sequence: i64,
    position: i64,
    pull: &NormalizedPull,
    now: DateTime<Utc>,
) -> Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    records::Entity::insert(record_model(key, &id, sequence, position, pull, now)?)
        .exec_without_returning(db)
        .await?;
    Ok(id)
}
