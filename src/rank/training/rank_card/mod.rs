//! 练度排行（`ww练度排行` 群/本机榜单 与 `ww练度总排行` 全服总榜）
//! 统一高定数据画册绘制器（纯 `nuono-canvas`）。
//!
//! 视觉与排版规范（1020px 紧凑画幅一图全览，彻底告别纯文本分页）：
//! - 顶栏 Hero 横幅：官方金色殿堂实景暗底（`bg_rank_hero.jpg`）+ 鎏金星耀徽标 + 榜型胶囊
//!   + 计分规则提示 + 本人对比遥测条（我的排名 / 高于或低于均线 / 距前一名差值）
//!   + 右翼悬浮磨砂黑曜石三指标仪表（榜首练度总分 + 平均练度总分 + 平均达标角色数）
//! - 主榜矩阵：黑曜石鎏金表头 + 前三名金/银/铜荣誉大行（114/108px）+ 第 4 名起 104px 清爽亮卡
//! - 每行完整呈献：金属名次徽（无左侧冲突竖条）+ 圆形玩家头像（前三名金/银/铜双环，榜首冠冕微标；
//!   无头像时降级为渐变首字徽）+ 玩家名/UID/`本人`微标/`达标 N 名`胶囊
//!   + 至多 6 枚 64×64 圆角主力角色大头像与色阶评分胶囊（超出 6 名时末位呈现 `+N 其余达标`）
//!   + 巨幅千分位练度总分 + 相对榜首进度条 + 均线差值对比
//! - 若群排行中本人在 20 名开外，榜尾单独附挂「我的当前排名」鎏金行
//! - 严格分字族排版：全部数字、UID、百分比与排名用 `Saira`，全部中文标题与昵称用 `MiSans`

mod draw;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    catalog::{Catalog, CatalogKind},
    database::training::{TrainingRankRead, TrainingSubmission},
    rank::{
        card_common::{clean_bot_alias, valid_remote_qq_id},
        total::model::TotalRankReport,
        training::TrainingScope,
    },
};

pub(crate) use draw::render_training_rank_card_with_output;
#[cfg(test)]
use draw::{CANVAS_WIDTH, render_training_rank_card_rgba};

/// 达标计入总分的声骸评分阈值。
pub(super) const QUALIFIED_SCORE_THRESHOLD: f64 = 175.0;
/// 每行最多展示的主力角色格子数（与原版一致展示前 10 名最强角色，超出时末格转为 `+N` 汇总卡）。
pub(super) const MAX_ROLE_SLOTS: usize = 10;

pub(super) fn visible_role_count(roles_len: usize, qualified_count: usize) -> usize {
    let total = qualified_count.max(roles_len);
    if total > MAX_ROLE_SLOTS {
        (MAX_ROLE_SLOTS - 1).min(roles_len)
    } else {
        MAX_ROLE_SLOTS.min(roles_len)
    }
}

/// 练度榜单范围：群榜、本机榜、全服总榜。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrainingRankCardScope {
    Group,
    Bot,
    Global { page: u32 },
}

/// 单个主力角色的展示条目。
#[derive(Debug, Clone)]
pub(crate) struct TrainingRankRoleTile {
    pub role_id: u32,
    pub name: String,
    pub attribute_id: u32,
    pub score: f64,
    pub chain: Option<u8>,
}

/// 单个上榜玩家的渲染视图模型。
#[derive(Debug, Clone)]
pub(crate) struct TrainingRankRowView {
    pub avatar_key: String,
    pub rank: u32,
    pub is_self: bool,
    pub display_name: Option<String>,
    pub uid: String,
    pub bot_alias: Option<String>,
    pub remote_user_id: Option<String>,
    pub total_score: f64,
    /// 最强单角色声骸评分（与原版「最高分」列对齐）。
    pub best_role_score: Option<f64>,
    /// 计入总分的高分达标角色总数（≥ 175 分；全服接口按返回明细计数）。
    pub qualified_count: usize,
    /// 按评分降序排列的主力角色列表（绘图层最多取前 10 枚）。
    pub top_roles: Vec<TrainingRankRoleTile>,
}

/// 本人排名遥测洞察。
#[derive(Debug, Clone, Copy)]
pub(super) struct SelfInsight {
    pub(super) rank: u32,
    pub(super) delta_vs_avg_pct: Option<f64>,
    pub(super) gap_to_prev: Option<f64>,
}

/// 练度排行画册完整渲染数据模型（群/本机/全服共用）。
#[derive(Debug, Clone)]
pub(crate) struct TrainingRankCardData {
    pub scope: TrainingRankCardScope,
    pub candidate_count: Option<usize>,
    pub positive_count: Option<usize>,
    pub self_prev_gap: Option<f64>,
    pub rows: Vec<TrainingRankRowView>,
    pub self_row: Option<TrainingRankRowView>,
    pub footer_note: Option<String>,
}

impl TrainingRankCardData {
    /// 收集画册中实际需要渲染头像的角色 `(char_id, name)` 清单（仅限每行前 10 格）。
    pub(crate) fn portrait_requests(&self) -> Vec<(u32, String)> {
        let mut seen = BTreeSet::new();
        let mut items = Vec::new();
        for row in self.rows.iter().chain(self.self_row.iter()) {
            let take_n = visible_role_count(row.top_roles.len(), row.qualified_count);
            for role in row.top_roles.iter().take(take_n) {
                if role.role_id > 0 && seen.insert(role.role_id) {
                    items.push((role.role_id, role.name.clone()));
                }
            }
        }
        items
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

    pub(super) fn top_score(&self) -> f64 {
        self.rows
            .iter()
            .map(|r| r.total_score)
            .filter(|v| v.is_finite() && *v > 0.0)
            .fold(0.0f64, f64::max)
    }

    pub(super) fn avg_total_score(&self) -> Option<f64> {
        let (sum, cnt) = self
            .rows
            .iter()
            .filter(|r| r.total_score.is_finite() && r.total_score > 0.0)
            .fold((0.0f64, 0usize), |(s, c), r| (s + r.total_score, c + 1));
        (cnt > 0).then_some(sum / cnt as f64)
    }

    pub(super) fn avg_qualified_roles(&self) -> Option<f64> {
        let (sum, cnt) = self
            .rows
            .iter()
            .filter(|r| r.qualified_count > 0)
            .fold((0usize, 0usize), |(s, c), r| (s + r.qualified_count, c + 1));
        (cnt > 0).then_some(sum as f64 / cnt as f64)
    }

    pub(super) fn self_insight(&self) -> Option<SelfInsight> {
        let avg = self.avg_total_score();

        if let Some((idx, row)) = self.rows.iter().enumerate().find(|(_, r)| r.is_self) {
            let delta_vs_avg_pct = avg
                .filter(|&a| a > 0.0)
                .map(|a| ((row.total_score - a) / a) * 100.0);
            let gap_to_prev = self.self_prev_gap.or_else(|| {
                if idx == 0 {
                    return None;
                }
                let prev = &self.rows[idx - 1];
                Some((prev.total_score - row.total_score).max(0.0))
            });
            return Some(SelfInsight {
                rank: row.rank,
                delta_vs_avg_pct,
                gap_to_prev,
            });
        }

        let self_row = self.self_row.as_ref()?;
        let delta_vs_avg_pct = avg
            .filter(|&a| a > 0.0)
            .map(|a| ((self_row.total_score - a) / a) * 100.0);
        Some(SelfInsight {
            rank: self_row.rank,
            delta_vs_avg_pct,
            gap_to_prev: self.self_prev_gap,
        })
    }
}

/// 从本地群/本机练度榜读取结果组装画册数据。
pub(crate) fn build_local_training_rank_data(
    scope: TrainingScope,
    read: &TrainingRankRead,
    catalog: &Catalog,
    self_owner_key: i64,
    group_nicknames: &BTreeMap<String, String>,
    caller_name: Option<&str>,
) -> TrainingRankCardData {
    let card_scope = match scope {
        TrainingScope::Group => TrainingRankCardScope::Group,
        TrainingScope::Bot => TrainingRankCardScope::Bot,
    };

    let rows: Vec<TrainingRankRowView> = read
        .rows
        .iter()
        .enumerate()
        .map(|(idx, sub)| {
            build_local_row_view(
                sub,
                idx as u32 + 1,
                catalog,
                sub.owner_key == self_owner_key,
                group_nicknames,
                caller_name,
            )
        })
        .collect();

    let self_row = read.self_row.as_ref().map(|sub| {
        build_local_row_view(
            sub,
            sub.rank.and_then(|r| u32::try_from(r).ok()).unwrap_or(21),
            catalog,
            true,
            group_nicknames,
            caller_name,
        )
    });

    let footer_note = if read.positive_submission_count < read.candidate_count {
        let missing = read
            .candidate_count
            .saturating_sub(read.positive_submission_count);
        Some(format!(
            "另有 {missing} 位候选成员尚未提交有效练度（发送 ww练度 即可自动入榜）"
        ))
    } else {
        None
    };

    TrainingRankCardData {
        scope: card_scope,
        candidate_count: Some(read.candidate_count),
        positive_count: Some(read.positive_submission_count),
        self_prev_gap: read.self_prev_gap,
        rows,
        self_row,
        footer_note,
    }
}

fn build_local_row_view(
    sub: &TrainingSubmission,
    fallback_rank: u32,
    catalog: &Catalog,
    is_self: bool,
    group_nicknames: &BTreeMap<String, String>,
    caller_name: Option<&str>,
) -> TrainingRankRowView {
    let rank = sub
        .rank
        .and_then(|r| u32::try_from(r).ok())
        .filter(|&r| r > 0)
        .unwrap_or(fallback_rank.max(1));

    // 昵称优先级：库洛角色名 > 本群群名片/昵称 > 触发者本人昵称
    let group_name = sub
        .avatar_subject
        .as_ref()
        .and_then(|s| group_nicknames.get(s.identity.value().as_str()))
        .cloned();
    let display_name = sub
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or(group_name)
        .or_else(|| {
            if is_self {
                caller_name
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            } else {
                None
            }
        });

    let mut qualified: Vec<TrainingRankRoleTile> = sub
        .roles
        .iter()
        .filter(|r| r.score.is_finite() && r.score >= QUALIFIED_SCORE_THRESHOLD)
        .map(|r| {
            let (name, attribute_id) = lookup_character_meta(catalog, r.role_id);
            TrainingRankRoleTile {
                role_id: r.role_id,
                name,
                attribute_id,
                score: r.score,
                chain: r.chain.filter(|&c| c <= 6),
            }
        })
        .collect();
    qualified.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.role_id.cmp(&b.role_id))
    });
    let best_role_score = qualified.first().map(|r| r.score);
    let qualified_count = qualified.len();

    TrainingRankRowView {
        avatar_key: format!("r{rank}:{}", sub.game_uid),
        rank,
        is_self,
        display_name,
        uid: sub.game_uid.clone(),
        bot_alias: None,
        remote_user_id: None,
        total_score: sub.total_score,
        best_role_score,
        qualified_count,
        top_roles: qualified,
    }
}

/// 从第三方全服练度总排行报告组装画册数据（支持第 21 条本人排名自动拆至榜尾）。
pub(crate) fn build_global_training_rank_data(
    report: &TotalRankReport,
    catalog: &Catalog,
) -> TrainingRankCardData {
    let page = report.query.page;
    let start_rank = page.saturating_sub(1).saturating_mul(20) + 1;
    let end_rank = start_rank + 19;

    let mut rows: Vec<TrainingRankRowView> = report
        .data
        .score_details
        .iter()
        .enumerate()
        .map(|(idx, row)| {
            let rank = row
                .rank
                .and_then(|r| u32::try_from(r).ok())
                .filter(|&r| r > 0)
                .unwrap_or(start_rank + idx as u32);
            let uid = row
                .waves_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("--")
                .to_owned();
            let is_self = report
                .self_uid
                .as_deref()
                .is_some_and(|su| !su.is_empty() && row.waves_id.as_deref() == Some(su));
            let display_name = row
                .kuro_name
                .as_deref()
                .or(row.username.as_deref())
                .or(row.alias_name.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let bot_alias = clean_bot_alias(row.alias_name.as_deref());
            let remote_user_id = valid_remote_qq_id(row.user_id.as_deref());

            let mut roles: Vec<TrainingRankRoleTile> = row
                .char_score_details
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .filter_map(|d| {
                    let char_id = d.char_id.filter(|&id| id > 0)?;
                    let score = d.phantom_score.filter(|s| s.is_finite() && *s > 0.0)?;
                    let (name, attribute_id) = lookup_character_meta(catalog, char_id);
                    Some(TrainingRankRoleTile {
                        role_id: char_id,
                        name,
                        attribute_id,
                        score,
                        chain: None,
                    })
                })
                .collect();
            roles.sort_by(|a, b| {
                b.score
                    .total_cmp(&a.score)
                    .then_with(|| a.role_id.cmp(&b.role_id))
            });
            let best_role_score = roles.first().map(|r| r.score);
            let qualified_count = roles.len();

            TrainingRankRowView {
                avatar_key: format!("r{rank}:{uid}"),
                rank,
                is_self,
                display_name,
                uid,
                bot_alias,
                remote_user_id,
                total_score: row
                    .total_score
                    .filter(|s| s.is_finite() && *s >= 0.0)
                    .unwrap_or(0.0),
                best_role_score,
                qualified_count,
                top_roles: roles,
            }
        })
        .collect();

    // 上游在本人未进入当前页前 20 名时，会将本人附在列表第 21 条返回，拆分到榜尾专属行。
    let mut self_row = None;
    if rows.len() > 20 {
        if let Some(mut extra) = rows.pop() {
            extra.is_self = true;
            self_row = Some(extra);
        }
    } else if let Some(last) = rows.last() {
        let off_page = last.rank < start_rank || last.rank > end_rank;
        if off_page && last.is_self {
            self_row = rows.pop();
        }
    }

    TrainingRankCardData {
        scope: TrainingRankCardScope::Global { page },
        candidate_count: None,
        positive_count: None,
        self_prev_gap: None,
        rows,
        self_row,
        footer_note: None,
    }
}

fn lookup_character_meta(catalog: &Catalog, role_id: u32) -> (String, u32) {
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
    (format!("角色{role_id}"), 5)
}
