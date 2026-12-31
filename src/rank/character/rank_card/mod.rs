//! 角色排行（`ww<角色>排行` 群排行 / `ww<角色>总排行` 全服总榜，支持伤害榜与评分榜）
//! 高定数据画册绘制器（纯 `nuono-canvas`）。
//!
//! 视觉与排版规范（980px 紧凑画幅一图全览，取消翻页拆图）：
//! - 顶栏 Hero 横幅：暖金声波光斑暗底（`bg_rank_hero.jpg`）+ 角色高清立绘柔边羽化 + 属性标 + 榜型徽章
//!   + 本人遥测胶囊（排名 / 高于或低于群均百分比 / 距前一名差值）+ 右翼三指标仪表（榜首基准 + 平均声骸分 + 平均期望伤害）
//! - 主榜矩阵：黑曜石表头（当前排序指标列鎏金高亮）+ 前三名金/银/铜荣誉大行（112/106px）+ 第 4 名起 98px 清爽亮卡
//! - 每行完整呈献：金属名次徽 + 圆形玩家头像与 6 段弧形共鸣链刻度（前三名金/银/铜段位外环，榜首冠冕微标；无头像时降级为渐变首字徽）
//!   + 玩家名/UID/等级/`本人`微标 + 方形圆角武器大图与 5 段竖向精炼刻度
//!   + 官方高清合鸣套装直贴图标与名称 + 官方高精棱镜评级标与评分 + 千分位期望伤害与相对榜首进度条/均线对比
//! - 若群排行中本人在 20 名开外，榜尾以鎏金边框单独附挂「我的当前排名」并标出距前一名差值
//! - 严格分字族排版：全部数字、UID、百分比与排名用 `Saira`，全部中文标题、昵称、武器与套装名用 `MiSans`

mod draw;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

use super::model::{CharacterRankMetric, CharacterRankScope, RankReport, RankRow};
use crate::{
    catalog::{Catalog, CatalogKind},
    rank::card_common::{clean_bot_alias, valid_remote_qq_id},
};

pub(crate) use draw::render_character_rank_card_with_output;
#[cfg(test)]
use draw::{CANVAS_WIDTH, render_character_rank_card_rgba};

/// 单个上榜条目的渲染视图模型。
#[derive(Debug, Clone)]
pub(crate) struct CharacterRankRowView {
    pub avatar_key: String,
    pub rank: u32,
    pub is_self: bool,
    pub display_name: Option<String>,
    pub uid: String,
    pub bot_alias: Option<String>,
    pub remote_user_id: Option<String>,
    pub level: Option<u32>,
    pub chain: Option<u32>,
    pub weapon_id: Option<u32>,
    pub weapon_name: String,
    pub weapon_star: u32,
    pub weapon_level: Option<u32>,
    pub weapon_rank: Option<u32>,
    pub sonata: Option<String>,
    pub score: Option<f64>,
    pub grade: Option<String>,
    pub expected: Option<f64>,
    pub expected_name: Option<String>,
}

/// 本人排名洞察（排名、与均线的百分比差、与前一名的差值）。
#[derive(Debug, Clone, Copy)]
pub(super) struct SelfInsight {
    pub(super) rank: u32,
    pub(super) delta_vs_avg_pct: Option<f64>,
    pub(super) gap_to_prev: Option<f64>,
}

/// 角色排行完整画册渲染数据模型（群排行与全服总榜共用）。
#[derive(Debug, Clone)]
pub(crate) struct CharacterRankCardData {
    pub role_id: u32,
    pub character_name: String,
    pub attribute_id: u32,
    pub scope: CharacterRankScope,
    pub metric: CharacterRankMetric,
    pub page: u8,
    pub expected_label: Option<String>,
    pub candidate_count: Option<usize>,
    pub avg_score: Option<f64>,
    pub avg_expected: Option<f64>,
    pub self_prev_gap: Option<f64>,
    pub rows: Vec<CharacterRankRowView>,
    pub self_row: Option<CharacterRankRowView>,
    pub issue_summary: Option<String>,
}

impl CharacterRankCardData {
    pub(crate) fn weapon_icon_requests(&self) -> Vec<(u32, String)> {
        let mut items = Vec::new();
        for row in self.rows.iter().chain(self.self_row.iter()) {
            if let Some(wid) = row.weapon_id.filter(|&id| id > 0) {
                items.push((wid, row.weapon_name.clone()));
            }
        }
        items
    }

    pub(crate) fn sonata_names(&self) -> Vec<String> {
        let mut names = BTreeSet::new();
        for row in self.rows.iter().chain(self.self_row.iter()) {
            if let Some(name) = row
                .sonata
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != "散件")
            {
                names.insert(name.to_owned());
            }
        }
        names.into_iter().collect()
    }

    /// 收集第三方全服总榜中可公开读取 QQ 头像的 `(avatar_key, qq_id)` 清单。
    pub(crate) fn remote_qq_avatar_requests(&self) -> Vec<(String, String)> {
        self.rows
            .iter()
            .chain(self.self_row.iter())
            .filter_map(|row| {
                let qq = row.remote_user_id.as_ref()?;
                Some((row.avatar_key.clone(), qq.clone()))
            })
            .collect()
    }

    pub(super) fn top_expected(&self) -> f64 {
        self.rows
            .iter()
            .filter_map(|r| r.expected)
            .fold(0.0f64, f64::max)
    }

    pub(super) fn top_score(&self) -> f64 {
        self.rows
            .iter()
            .filter_map(|r| r.score)
            .fold(0.0f64, f64::max)
    }

    pub(super) fn effective_avg_score(&self) -> Option<f64> {
        self.avg_score.or_else(|| {
            let (sum, cnt) = self
                .rows
                .iter()
                .filter_map(|r| r.score)
                .fold((0.0f64, 0usize), |(s, c), v| (s + v, c + 1));
            (cnt > 0).then_some(sum / cnt as f64)
        })
    }

    pub(super) fn effective_avg_expected(&self) -> Option<f64> {
        self.avg_expected.or_else(|| {
            let (sum, cnt) = self
                .rows
                .iter()
                .filter_map(|r| r.expected)
                .fold((0.0f64, 0usize), |(s, c), v| (s + v, c + 1));
            (cnt > 0).then_some(sum / cnt as f64)
        })
    }

    pub(super) fn self_insight(&self) -> Option<SelfInsight> {
        let avg = match self.metric {
            CharacterRankMetric::Damage => self.effective_avg_expected(),
            CharacterRankMetric::Score => self.effective_avg_score(),
        };

        if let Some((idx, row)) = self.rows.iter().enumerate().find(|(_, r)| r.is_self) {
            let my_val = match self.metric {
                CharacterRankMetric::Damage => row.expected,
                CharacterRankMetric::Score => row.score,
            };
            let delta_vs_avg_pct = my_val
                .zip(avg)
                .and_then(|(v, a)| (a > 0.0).then_some(((v - a) / a) * 100.0));
            let gap_to_prev = self.self_prev_gap.or_else(|| {
                if idx == 0 {
                    return None;
                }
                let prev = &self.rows[idx - 1];
                match self.metric {
                    CharacterRankMetric::Damage => prev
                        .expected
                        .zip(row.expected)
                        .map(|(p, c)| (p - c).max(0.0)),
                    CharacterRankMetric::Score => {
                        prev.score.zip(row.score).map(|(p, c)| (p - c).max(0.0))
                    }
                }
            });
            return Some(SelfInsight {
                rank: row.rank,
                delta_vs_avg_pct,
                gap_to_prev,
            });
        }

        let self_row = self.self_row.as_ref()?;
        let my_val = match self.metric {
            CharacterRankMetric::Damage => self_row.expected,
            CharacterRankMetric::Score => self_row.score,
        };
        let delta_vs_avg_pct = my_val
            .zip(avg)
            .and_then(|(v, a)| (a > 0.0).then_some(((v - a) / a) * 100.0));
        Some(SelfInsight {
            rank: self_row.rank,
            delta_vs_avg_pct,
            gap_to_prev: self.self_prev_gap,
        })
    }
}

/// 从 `RankReport` 组装角色排行卡片渲染模型。
pub(crate) fn build_character_rank_card_data(
    report: &RankReport,
    catalog: &Catalog,
    self_uid: Option<&str>,
) -> CharacterRankCardData {
    let primary_role_id = report
        .role_ids
        .first()
        .copied()
        .or_else(|| report.rows.first().and_then(|r| r.role_id))
        .unwrap_or(0);

    let (character_name, attribute_id) =
        lookup_character_meta(catalog, primary_role_id, &report.query.character);

    let expected_label = report
        .rows
        .iter()
        .chain(report.self_row.iter())
        .find_map(|r| {
            r.expected_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        });

    let rows: Vec<CharacterRankRowView> = report
        .rows
        .iter()
        .enumerate()
        .map(|(idx, row)| build_row_view(row, idx as u32 + 1, catalog, self_uid, false))
        .collect();

    let self_row = report
        .self_row
        .as_ref()
        .map(|row| build_row_view(row, 0, catalog, self_uid, true));

    let mut footer_notes = Vec::new();
    if report.missing_snapshots > 0 {
        footer_notes.push(format!(
            "另有 {} 个已绑定 UID 尚未刷新该角色面板缓存",
            report.missing_snapshots
        ));
    }
    if report.skipped_count > 0 {
        footer_notes.push(format!(
            "{} 份面板因资料不足或未适配期望计算暂未入榜",
            report.skipped_count
        ));
    }
    let issue_summary = (!footer_notes.is_empty()).then(|| footer_notes.join(" · "));

    CharacterRankCardData {
        role_id: primary_role_id,
        character_name,
        attribute_id,
        scope: report.query.scope,
        metric: report.query.metric,
        page: report.query.page,
        expected_label,
        candidate_count: report.candidate_count,
        avg_score: report.avg_score,
        avg_expected: report.avg_expected,
        self_prev_gap: report.self_prev_gap,
        rows,
        self_row,
        issue_summary,
    }
}

fn build_row_view(
    row: &RankRow,
    fallback_rank: u32,
    catalog: &Catalog,
    self_uid: Option<&str>,
    force_self: bool,
) -> CharacterRankRowView {
    let rank = row
        .rank
        .and_then(|r| u32::try_from(r).ok())
        .filter(|&r| r > 0)
        .unwrap_or(fallback_rank.max(1));

    let uid = row
        .uid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("--")
        .to_owned();

    let is_self =
        force_self || self_uid.is_some_and(|su| !su.is_empty() && row.uid.as_deref() == Some(su));

    let display_name = row
        .kuro_name
        .as_deref()
        .or(row.username.as_deref())
        .or(row.alias_name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let (weapon_name, weapon_star) = lookup_weapon_meta(catalog, row.weapon_id);
    let sonata = row
        .sonata
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let grade = row
        .grade
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(normalize_grade)
        .or_else(|| row.score.map(derive_grade_from_score));

    let bot_alias = clean_bot_alias(row.alias_name.as_deref());
    let remote_user_id = valid_remote_qq_id(row.remote_user_id.as_deref());
    let expected_name = row
        .expected_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    CharacterRankRowView {
        avatar_key: format!("r{rank}:{uid}"),
        rank,
        is_self,
        display_name,
        uid,
        bot_alias,
        remote_user_id,
        level: row.level.filter(|&lv| lv > 0),
        chain: row.chain.filter(|&c| c <= 6),
        weapon_id: row.weapon_id.filter(|&id| id > 0),
        weapon_name,
        weapon_star,
        weapon_level: row.weapon_level.filter(|&lv| lv > 0),
        weapon_rank: row.weapon_rank.filter(|&r| (1..=5).contains(&r)),
        sonata,
        score: row.score.filter(|s| s.is_finite() && *s >= 0.0),
        grade,
        expected: row.expected.filter(|v| v.is_finite() && *v >= 0.0),
        expected_name,
    }
}

fn lookup_character_meta(catalog: &Catalog, role_id: u32, fallback_name: &str) -> (String, u32) {
    if role_id > 0
        && let Some(entry) = catalog.entry_for(CatalogKind::Character, role_id)
    {
        let attr = entry
            .data
            .get("attributeId")
            .and_then(serde_json::Value::as_u64)
            .map(|v| v as u32)
            .unwrap_or(5);
        return (entry.name.clone(), attr);
    }
    (fallback_name.trim().to_owned(), 5)
}

fn lookup_weapon_meta(catalog: &Catalog, weapon_id: Option<u32>) -> (String, u32) {
    if let Some(id) = weapon_id.filter(|&v| v > 0)
        && let Some(entry) = catalog.entry_for(CatalogKind::Weapon, id)
    {
        let star = entry
            .data
            .get("starLevel")
            .and_then(serde_json::Value::as_u64)
            .map(|v| v as u32)
            .unwrap_or(5);
        return (entry.name.clone(), star);
    }
    ("未知武器".to_owned(), 4)
}

fn normalize_grade(raw: &str) -> String {
    raw.trim().to_ascii_uppercase()
}

fn derive_grade_from_score(score: f64) -> String {
    if score >= 245.0 {
        "ACE".to_owned()
    } else if score >= 215.0 {
        "SSS".to_owned()
    } else if score >= 195.0 {
        "SS".to_owned()
    } else if score >= 175.0 {
        "S".to_owned()
    } else if score >= 150.0 {
        "A".to_owned()
    } else if score >= 120.0 {
        "B".to_owned()
    } else {
        "C".to_owned()
    }
}
