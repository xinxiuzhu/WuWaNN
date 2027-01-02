use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};

use crate::{
    charinfo::{
        model::{CharacterDetail, NORMALIZATION_RULE_VERSION, SNAPSHOT_SCHEMA_VERSION},
        scoring::ScoringArchive,
    },
    database::{echoes::EchoCachedRole, panels::canonical_panel_hash},
    overview::OverviewProof,
    scoring_config::ScoringConfigSnapshot,
};

const SOURCE_NORMAL_NAMES: &[&str] = &[
    "凌阳",
    "安可",
    "卡卡罗",
    "鉴心",
    "维里奈",
    "漂泊者",
    "漂泊者·衍射",
    "漂泊者·湮灭",
    "漂泊者·气动",
    "千古洑流",
    "停驻之烟",
    "擎渊怒涛",
    "漪澜浮录",
    "浩境粼光",
    "源能机锋",
    "镭射切变",
    "相位涟漪",
    "脉冲协臂",
    "玻色星仪",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrainingScope {
    Group,
    Bot,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrainingLayout {
    /// 默认单列横排明细（`ww练度`）。
    #[default]
    Single,
    /// 双列紧凑网格明细（`ww练度双列`）。
    Dual,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrainingQuery {
    Personal {
        uid: Option<String>,
        refresh: bool,
        layout: TrainingLayout,
    },
    Rank {
        scope: TrainingScope,
        scope_explicit: bool,
    },
}

pub use crate::utils::error_reply::UserError as TrainingUserError;

pub(crate) struct TrainingAccount {
    pub name: Option<String>,
    pub level: Option<u32>,
    pub world_level: Option<u32>,
    pub proof: OverviewProof,
}

pub(crate) struct TrainingRole {
    pub role_id: u32,
    pub name: String,
    pub current_roster: bool,
    pub checked_at: Option<DateTime<Utc>>,
    pub detail: Option<CharacterDetail>,
    pub score: Option<f64>,
    pub grade: Option<String>,
    pub template: Option<String>,
    pub echo_scores: Vec<(usize, f64)>,
    pub notes: Vec<String>,
    pub issue: Option<&'static str>,
}
impl TrainingRole {
    pub fn chain(&self) -> Option<u8> {
        self.detail
            .as_ref()
            .map(|d| d.chain_list.iter().filter(|c| c.unlocked).count().min(6) as u8)
    }
    pub fn sonata(&self) -> Option<String> {
        let slots = self
            .detail
            .as_ref()?
            .phantom_data
            .as_ref()?
            .equip_phantom_list
            .as_ref()?;
        let mut groups = Vec::<(String, usize)>::new();
        for echo in slots.iter().flatten() {
            if let Some((_, count)) = groups
                .iter_mut()
                .find(|(n, _)| n == &echo.fetter_detail.name)
            {
                *count += 1;
            } else {
                groups.push((echo.fetter_detail.name.clone(), 1));
            }
        }
        let full = groups
            .into_iter()
            .filter(|(_, n)| *n == 5)
            .map(|(n, _)| n)
            .collect::<Vec<_>>();
        Some(if full.is_empty() {
            "未组成五件同名合鸣（不影响练度准入）".into()
        } else {
            full.join("、")
        })
    }
}

#[derive(Default)]
pub(crate) struct TrainingInventory {
    pub roles: Vec<TrainingRole>,
    pub payload_bytes: usize,
    pub uncached_count: usize,
    pub cached_count: usize,
    pub failed_count: usize,
    pub notes: Vec<String>,
}
impl TrainingInventory {
    pub fn merge(&mut self, mut batch: Self) -> Result<()> {
        self.payload_bytes = self
            .payload_bytes
            .checked_add(batch.payload_bytes)
            .ok_or_else(|| anyhow::anyhow!("练度读取预算溢出"))?;
        ensure!(
            self.payload_bytes <= 64 * 1024 * 1024,
            "练度面板合计超过64MiB预算，未截断报告"
        );
        self.uncached_count += batch.uncached_count;
        self.cached_count += batch.cached_count;
        self.failed_count += batch.failed_count;
        self.roles.append(&mut batch.roles);
        Ok(())
    }
    pub fn complete(&self) -> bool {
        self.cached_count > 0 && self.roles.iter().any(|r| r.score.is_some())
    }
    pub fn total(&self) -> Result<f64> {
        let sum: f64 = self
            .roles
            .iter()
            .filter_map(|r| r.score)
            .filter(|s| *s >= 175.0)
            .sum();
        ensure!(
            sum.is_finite() && (0.0..=1_000_000_000_000.0).contains(&sum),
            "练度合计超过可靠数值范围"
        );
        Ok(sum)
    }
    pub fn sort(&mut self) {
        self.roles.sort_by(|a, b| {
            b.score
                .zip(a.score)
                .map_or_else(
                    || b.score.is_some().cmp(&a.score.is_some()),
                    |(b, a)| b.total_cmp(&a),
                )
                .then_with(|| {
                    b.detail
                        .as_ref()
                        .map(|d| d.role.star_level)
                        .cmp(&a.detail.as_ref().map(|d| d.role.star_level))
                })
                .then_with(|| {
                    b.detail
                        .as_ref()
                        .map(|d| d.level)
                        .cmp(&a.detail.as_ref().map(|d| d.level))
                })
                .then_with(|| b.chain().cmp(&a.chain()))
                .then_with(|| b.role_id.cmp(&a.role_id))
        });
    }
    pub fn counts(&self) -> TrainingCounts {
        let mut c = TrainingCounts::default();
        for role in &self.roles {
            let Some(d) = &role.detail else { continue };
            c.cached += 1;
            if d.role.star_level == 5 {
                c.five_star += 1;
            }
            if d.role.star_level == 5 && !SOURCE_NORMAL_NAMES.contains(&d.role.role_name.as_str()) {
                c.limited_five_star += 1;
            }
            if role.score.is_some_and(|s| s >= 175.0)
                && role
                    .grade
                    .as_deref()
                    .is_some_and(|g| matches!(g, "s" | "ss" | "sss" | "ace"))
            {
                c.high_trained += 1;
            }
            if role.chain() == Some(6) {
                if d.role.star_level == 5 {
                    c.full_chain_five += 1;
                } else if d.role.star_level == 4 {
                    c.full_chain_four += 1;
                }
            }
            if d.role.star_level == 4 {
                c.four_star += 1;
            }
        }
        c
    }
}
#[derive(Default)]
pub(crate) struct TrainingCounts {
    pub cached: usize,
    pub five_star: usize,
    pub four_star: usize,
    pub limited_five_star: usize,
    pub high_trained: usize,
    pub full_chain_four: usize,
    pub full_chain_five: usize,
}

pub(crate) fn score_batch(
    archive: &ScoringArchive,
    configuration: &ScoringConfigSnapshot,
    roles: Vec<EchoCachedRole>,
) -> Result<TrainingInventory> {
    let mut result = TrainingInventory::default();
    for role in roles {
        let mut entry = TrainingRole {
            role_id: role.role_id,
            name: role.name,
            current_roster: role.current_roster,
            checked_at: None,
            detail: None,
            score: None,
            grade: None,
            template: None,
            echo_scores: vec![],
            notes: vec![],
            issue: None,
        };
        let Some(snapshot) = role.snapshot else {
            entry.issue = Some(
                "当前列表有此角色，但没有本区服已存面板；不计入缓存练度，也不推定未拥有或零分。",
            );
            result.uncached_count += 1;
            result.roles.push(entry);
            continue;
        };
        result.cached_count += 1;
        entry.checked_at = Some(snapshot.checked_at.into());
        let (hash, byte_len) = canonical_panel_hash(&snapshot.detail)?;
        result.payload_bytes = result
            .payload_bytes
            .checked_add(byte_len)
            .ok_or_else(|| anyhow::anyhow!("练度面板读取预算溢出"))?;
        ensure!(
            result.payload_bytes <= 32 * 1024 * 1024,
            "本批练度面板超过32MiB预算"
        );
        if snapshot.schema_version != SNAPSHOT_SCHEMA_VERSION
            || snapshot.rules_version != NORMALIZATION_RULE_VERSION
            || hash != snapshot.content_hash
        {
            entry.issue = Some("已存面板版本或内容校验不兼容，评分未知；本次不提交练度。");
        } else if snapshot.detail.role.role_id == entry.role_id {
            score_detail(archive, configuration, snapshot.detail, &mut entry);
        } else {
            entry.issue = Some("已存面板无法可靠解析或角色ID不一致，评分未知；本次不提交练度。");
        }
        if entry.score.is_none() {
            result.failed_count += 1;
        }
        result.roles.push(entry);
    }
    Ok(result)
}

/// Scores normalized fresh details without creating cache records or stamp proofs.
pub(crate) fn score_details(
    archive: &ScoringArchive,
    configuration: &ScoringConfigSnapshot,
    details: Vec<CharacterDetail>,
    queried_at: DateTime<Utc>,
) -> Result<TrainingInventory> {
    ensure!(details.len() <= 64, "访客角色数量超过64项预算");
    let mut result = TrainingInventory::default();
    for detail in details {
        result.payload_bytes = result
            .payload_bytes
            .checked_add(serde_json::to_vec(&detail)?.len())
            .ok_or_else(|| anyhow::anyhow!("访客练度读取预算溢出"))?;
        ensure!(
            result.payload_bytes <= 32 * 1024 * 1024,
            "访客练度资料超过32MiB预算"
        );
        let mut entry = TrainingRole {
            role_id: detail.role.role_id,
            name: detail.role.role_name.clone(),
            current_roster: true,
            checked_at: Some(queried_at),
            detail: None,
            score: None,
            grade: None,
            template: None,
            echo_scores: vec![],
            notes: vec![],
            issue: None,
        };
        let expected_echoes = detail
            .phantom_data
            .as_ref()
            .and_then(|loadout| loadout.equip_phantom_list.as_ref())
            .map(|slots| slots.iter().flatten().count());
        score_detail(archive, configuration, detail, &mut entry);
        ensure!(
            entry.score.is_some_and(f64::is_finite)
                && expected_echoes == Some(entry.echo_scores.len()),
            "访客角色的装备或评分无法完整确认，整次练度报告停止"
        );
        result.cached_count += 1;
        result.roles.push(entry);
    }
    Ok(result)
}

fn score_detail(
    archive: &ScoringArchive,
    configuration: &ScoringConfigSnapshot,
    detail: CharacterDetail,
    entry: &mut TrainingRole,
) {
    let known = detail
        .phantom_data
        .as_ref()
        .and_then(|p| p.equip_phantom_list.as_ref());
    // 库街区未调谐（+0）声骸的 subProps 为 null，属于正常的 0 条副词条；仅主词条缺失视为数据不完整。
    let missing_main_props =
        known.is_some_and(|slots| slots.iter().flatten().any(|e| e.main_props.is_none()));
    if missing_main_props {
        entry.issue =
            Some("声骸主词条没有完整返回，评分未知；已返回明细保留，本次不提交该角色练度。");
    } else {
        match archive.calculate_with_configuration(&detail, configuration) {
            Ok(projection) => {
                entry.score = Some(projection.total_score);
                entry.grade = Some(projection.total_grade.as_str().into());
                entry.template = Some(projection.template_name.clone());
                entry.notes = projection.notes();
                entry.echo_scores = projection
                    .echoes
                    .into_iter()
                    .map(|s| (s.slot, s.normalized_score))
                    .collect();
            }
            Err(_) => {
                entry.issue = Some(
                    "角色、装备或评分条件所需资料不完整或未适配，评分未知；本次不提交该角色练度。",
                )
            }
        }
    }
    entry.detail = Some(detail);
}
