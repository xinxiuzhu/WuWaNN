//! 公开/本群角色持有率与深塔/无尽出场率（`ww持有率` / `ww群持有率` / `ww深塔出场率` / `ww无尽出场率`）
//! 统一高定数据画册绘制器（纯 `nuono-canvas`）。
//!
//! 全系列 4 组统计指令共用同一套 1200px 白瓷轻奢 × 曜石鎏金视觉语言，一图全览、取消翻页：
//! 1. **角色持有率 / 群持有率**（`render_hold_rate_card_rgba`）：
//!    - 顶栏白瓷标题区（鸣潮原版浮金波纹圆印）+ 0～6 链热力色阶图例 + 右侧曜石黑金样本总览翼（明确标注「仅供参考」，不展示单角色具体人数）
//!    - 全角色 0～6 链热力矩阵列表（前三名 108px 榜首大行 + 第 4 名起 96px 大行，峰值链段描边高亮，6 链专栏鎏金着染）
//! 2. **深塔出场率 / 无尽出场率**（`render_appear_rate_card_rgba`）：
//!    - 顶栏配原版逆境深塔 / 冥歌海墟高清纹章，多区对比直接放大主表并在分区榜首标注 `TOP 1`
//!    - 单区/总榜视图采用双列大字榜单
//! - 严格分字族排版：全部数字、百分比与排名编号用 `Saira`，全部中文标题、角色名与说明用 `MiSans`

mod appear;
mod components;
mod hold;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use nuono_canvas::Color;

use super::model::{HoldFilter, SlashFilter, TowerFilter};
use crate::{
    catalog::{Catalog, CatalogKind},
    database::group_hold::GroupHoldStatistics,
    integrations::public_content::rank::{
        CharacterHoldRate, HoldRates, RateGroup, SlashRates, TowerRates,
    },
};

#[cfg(test)]
use appear::render_appear_rate_card_rgba;
pub(crate) use appear::render_appear_rate_card_with_output;
#[cfg(test)]
use components::CANVAS_WIDTH;
#[cfg(test)]
use hold::render_hold_rate_card_rgba;
pub(crate) use hold::render_hold_rate_card_with_output;

/// 限定 UP 筛选排除的常驻五星与免费主角漂泊者 ID。
const NON_UP_FIVE_STAR_IDS: &[u32] = &[
    1104, 1203, 1301, 1405, 1503, 1501, 1502, 1604, 1605, 1406, 1408, 1309, 1310,
];

/// 持有率统计口径（全服公开样本 / 本群面板样本）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HoldRateScope {
    PublicGlobal,
    GroupLocal,
}

impl HoldRateScope {
    pub(super) fn badge_label(self) -> &'static str {
        match self {
            Self::PublicGlobal => "全服公开样本",
            Self::GroupLocal => "本群面板样本",
        }
    }

    pub(super) fn title_prefix(self) -> &'static str {
        match self {
            Self::PublicGlobal => "角色持有率",
            Self::GroupLocal => "群角色持有率",
        }
    }

    pub(super) fn sample_label(self) -> &'static str {
        match self {
            Self::PublicGlobal => "公开样本量",
            Self::GroupLocal => "本群有效样本",
        }
    }

    pub(super) fn subtitle_note(self) -> &'static str {
        match self {
            Self::PublicGlobal => {
                "数据源自公开统计样本，仅供参考，不代表官方全服数据 · 链占比以持有者为分母"
            }
            Self::GroupLocal => {
                "仅统计本群已保存的角色面板缓存，仅供参考 · 共鸣链占比以该角色持有者为分母"
            }
        }
    }
}

/// 单个角色的持有率与 0～6 链分布数据行（仅展示百分比，不渲染单角色具体人数）。
#[derive(Debug, Clone)]
pub(crate) struct HoldRateRow {
    pub char_id: u32,
    pub name: String,
    pub star_level: u32,
    pub attribute_id: u32,
    /// 持有率百分数（`0.0..=100.0`）。
    pub hold_rate: Option<f64>,
    /// 0～6 共鸣链在持有者中的占比（`0.0..=100.0`）。
    pub chains: [Option<f64>; 7],
}

impl HoldRateRow {
    fn peak_chain(&self) -> Option<(usize, f64)> {
        self.chains
            .iter()
            .enumerate()
            .filter_map(|(idx, v)| v.filter(|&val| val > 0.05).map(|val| (idx, val)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
    }
}

/// 持有率卡片渲染模型（全服与本群共用）。
#[derive(Debug, Clone)]
pub(crate) struct HoldRateCardData {
    pub scope: HoldRateScope,
    pub filter: HoldFilter,
    pub total_players: Option<u64>,
    pub checked_at: Option<DateTime<Utc>>,
    pub rows: Vec<HoldRateRow>,
    pub footer_note: Option<String>,
}

impl HoldRateCardData {
    pub(crate) fn portrait_requests(&self) -> Vec<(u32, String)> {
        self.rows
            .iter()
            .filter(|r| r.char_id > 0)
            .map(|r| (r.char_id, r.name.clone()))
            .collect()
    }
}

/// 从全服公开持有率快照组装渲染模型。
pub(crate) fn build_public_hold_rate_data(
    data: &HoldRates,
    filter: HoldFilter,
    checked_at: DateTime<Utc>,
    catalog: &Catalog,
) -> HoldRateCardData {
    let mut records: Vec<&CharacterHoldRate> = data
        .char_hold_rate
        .as_deref()
        .unwrap_or_default()
        .iter()
        .collect();
    records.sort_by(|left, right| match (left.hold_rate, right.hold_rate) {
        (Some(l), Some(r)) => r.total_cmp(&l),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => left.char_id.cmp(&right.char_id),
    });

    let mut rows = Vec::new();
    for item in records {
        let char_id = item.char_id.unwrap_or(0);
        let (name, star_level, attribute_id) = lookup_character_meta(catalog, char_id);
        if !matches_hold_filter(filter, char_id, star_level) {
            continue;
        }
        let mut chains = [None; 7];
        if let Some(map) = &item.chain_hold_rate {
            for (idx, slot) in chains.iter_mut().enumerate() {
                *slot = map.get(&idx.to_string()).copied().flatten();
            }
        }
        rows.push(HoldRateRow {
            char_id,
            name,
            star_level,
            attribute_id,
            hold_rate: item.hold_rate,
            chains,
        });
    }

    HoldRateCardData {
        scope: HoldRateScope::PublicGlobal,
        filter,
        total_players: data.total_player_count,
        checked_at: Some(checked_at),
        rows,
        footer_note: None,
    }
}

/// 从本群面板样本统计组装渲染模型（完全复用同一套持有率画册 UI）。
pub(crate) fn build_group_hold_rate_data(
    statistics: &GroupHoldStatistics,
    filter: HoldFilter,
    catalog: &Catalog,
) -> HoldRateCardData {
    let total = statistics.sample_count;
    let mut rows = Vec::new();

    for role in &statistics.roles {
        let char_id = u32::try_from(role.role_id).unwrap_or(0);
        let (name, star_level, attribute_id) = lookup_character_meta(catalog, char_id);
        if !matches_hold_filter(filter, char_id, star_level) {
            continue;
        }
        let hold_rate = (total > 0).then_some(role.players as f64 / total as f64 * 100.0);
        let mut chains = [None; 7];
        if role.players > 0 {
            for (idx, count) in role.chains.iter().enumerate().take(7) {
                chains[idx] = Some(*count as f64 / role.players as f64 * 100.0);
            }
        }
        rows.push(HoldRateRow {
            char_id,
            name,
            star_level,
            attribute_id,
            hold_rate,
            chains,
        });
    }

    rows.sort_by(|left, right| match (left.hold_rate, right.hold_rate) {
        (Some(l), Some(r)) => r.total_cmp(&l),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => left.char_id.cmp(&right.char_id),
    });

    let mut notes = Vec::new();
    if statistics.requires_login {
        notes.push("当前已开启登录校验，仅计入已登录库街区的群成员".to_owned());
    }
    if statistics.missing_cache_uids > 0 {
        notes.push(format!(
            "另有 {} 个已绑定 UID 尚未刷新面板缓存，暂未计入分母",
            statistics.missing_cache_uids
        ));
    }
    let footer_note = (!notes.is_empty()).then(|| notes.join(" · "));

    HoldRateCardData {
        scope: HoldRateScope::GroupLocal,
        filter,
        total_players: Some(total as u64),
        checked_at: statistics.last_checked_at,
        rows,
        footer_note,
    }
}

// ════════════════════════════ 出场率数据模型（深塔 / 冥海无尽） ════════════════════════════

/// 出场率玩法主题（深塔 / 冥歌海墟）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppearMode {
    Tower,
    Slash,
}

impl AppearMode {
    fn title(self) -> &'static str {
        match self {
            Self::Tower => "逆境深塔 · 出场率",
            Self::Slash => "无尽湍渊 · 出场率",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Self::Tower => "数据源自公开统计样本，仅供参考 · 展示各塔层通关编队中的角色登场比例",
            Self::Slash => "数据源自公开统计样本，仅供参考 · 展示无尽湍渊通关编队中的角色登场比例",
        }
    }

    fn accent(self) -> Color {
        match self {
            Self::Tower => Color::from_hex(0x2F74D0),
            Self::Slash => Color::from_hex(0xB82848),
        }
    }
}

/// 出场率分区列定义（如 `残响之塔 · 左4`、`深境之塔 · 中4`、`无尽湍渊 · 上半`）。
#[derive(Debug, Clone)]
pub(crate) struct AppearColumn {
    pub label: String,
    pub short_label: String,
    pub accent: Color,
}

/// 单个角色的出场率汇总行（支持 1～3 个分区并排对比）。
#[derive(Debug, Clone)]
pub(crate) struct AppearRateRow {
    pub char_id: u32,
    pub name: String,
    pub star_level: u32,
    pub attribute_id: u32,
    /// 各分区出场率百分数（`0.0..=100.0`），与 `columns` 一一对应。
    pub rates: Vec<Option<f64>>,
    /// 排序与主展示用综合出场率（单区为该区值，多区为有效分区均值）。
    pub primary_rate: f64,
}

impl AppearRateRow {
    fn peak_column(&self) -> Option<usize> {
        self.rates
            .iter()
            .enumerate()
            .filter_map(|(idx, v)| v.filter(|&val| val > 0.05).map(|val| (idx, val)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(idx, _)| idx)
    }
}

/// 深塔 / 冥海出场率统一渲染模型。
#[derive(Debug, Clone)]
pub(crate) struct AppearRateCardData {
    pub mode: AppearMode,
    pub filter_badge: String,
    pub checked_at: DateTime<Utc>,
    pub columns: Vec<AppearColumn>,
    pub rows: Vec<AppearRateRow>,
}

impl AppearRateCardData {
    pub(crate) fn portrait_requests(&self) -> Vec<(u32, String)> {
        self.rows
            .iter()
            .filter(|r| r.char_id > 0)
            .map(|r| (r.char_id, r.name.clone()))
            .collect()
    }
}

/// 从深塔公开出场率快照组装渲染模型。
pub(crate) fn build_tower_appear_rate_data(
    data: &TowerRates,
    filter: TowerFilter,
    checked_at: DateTime<Utc>,
    catalog: &Catalog,
) -> AppearRateCardData {
    let filter_badge = match filter {
        TowerFilter::All => "全三塔对比",
        TowerFilter::Left => "残响之塔 · 左4",
        TowerFilter::Center => "深境之塔 · 中4",
        TowerFilter::Right => "回音之塔 · 右4",
    }
    .to_owned();

    let wanted: &[(&str, &str, &str, Color)] = match filter {
        TowerFilter::All => &[
            (
                "l4",
                "残响之塔 · 左4",
                "左4 · 残响",
                Color::from_hex(0x2E78D2),
            ),
            (
                "m4",
                "深境之塔 · 中4",
                "中4 · 深境",
                Color::from_hex(0x884AE0),
            ),
            (
                "r4",
                "回音之塔 · 右4",
                "右4 · 回音",
                Color::from_hex(0xD43D64),
            ),
        ],
        TowerFilter::Left => &[(
            "l4",
            "残响之塔 · 左4",
            "左4 · 残响",
            Color::from_hex(0x2E78D2),
        )],
        TowerFilter::Center => &[(
            "m4",
            "深境之塔 · 中4",
            "中4 · 深境",
            Color::from_hex(0x884AE0),
        )],
        TowerFilter::Right => &[(
            "r4",
            "回音之塔 · 右4",
            "右4 · 回音",
            Color::from_hex(0xD43D64),
        )],
    };

    let groups = data.appear_rate_list.as_deref().unwrap_or_default();
    let mut selected_groups: Vec<(AppearColumn, Option<&RateGroup>)> = Vec::new();
    for &(code, label, short_label, accent) in wanted {
        let matched = groups.iter().find(|g| g.area_type.as_deref() == Some(code));
        selected_groups.push((
            AppearColumn {
                label: label.to_owned(),
                short_label: short_label.to_owned(),
                accent,
            },
            matched,
        ));
    }

    build_appear_card_from_groups(
        AppearMode::Tower,
        filter_badge,
        checked_at,
        selected_groups,
        catalog,
    )
}

/// 从冥歌海墟 / 无尽湍渊公开出场率快照组装渲染模型。
pub(crate) fn build_slash_appear_rate_data(
    data: &SlashRates,
    filter: SlashFilter,
    checked_at: DateTime<Utc>,
    catalog: &Catalog,
) -> AppearRateCardData {
    let filter_badge = match filter {
        SlashFilter::Halves => "无尽 · 上下半对比",
        SlashFilter::Upper => "无尽湍渊 · 上半",
        SlashFilter::Lower => "无尽湍渊 · 下半",
        SlashFilter::All => "无尽湍渊 · 总出场率",
    }
    .to_owned();

    let selected_groups: Vec<(AppearColumn, Option<&RateGroup>)> = match filter {
        SlashFilter::All => {
            let list = data.appear_rate_list.as_deref().unwrap_or_default();
            vec![(
                AppearColumn {
                    label: "无尽湍渊 · 总出场率".to_owned(),
                    short_label: "总出场率".to_owned(),
                    accent: Color::from_hex(0xC22D54),
                },
                list.first(),
            )]
        }
        SlashFilter::Upper => {
            let list = data.half_rate_list.as_deref().unwrap_or_default();
            vec![(
                AppearColumn {
                    label: "无尽湍渊 · 上半".to_owned(),
                    short_label: "上半场".to_owned(),
                    accent: Color::from_hex(0x2E78D2),
                },
                list.first(),
            )]
        }
        SlashFilter::Lower => {
            let list = data.half_rate_list.as_deref().unwrap_or_default();
            vec![(
                AppearColumn {
                    label: "无尽湍渊 · 下半".to_owned(),
                    short_label: "下半场".to_owned(),
                    accent: Color::from_hex(0xB82848),
                },
                list.get(1),
            )]
        }
        SlashFilter::Halves => {
            let list = data.half_rate_list.as_deref().unwrap_or_default();
            vec![
                (
                    AppearColumn {
                        label: "无尽湍渊 · 上半".to_owned(),
                        short_label: "上半场".to_owned(),
                        accent: Color::from_hex(0x2E78D2),
                    },
                    list.first(),
                ),
                (
                    AppearColumn {
                        label: "无尽湍渊 · 下半".to_owned(),
                        short_label: "下半场".to_owned(),
                        accent: Color::from_hex(0xC22D54),
                    },
                    list.get(1),
                ),
            ]
        }
    };

    build_appear_card_from_groups(
        AppearMode::Slash,
        filter_badge,
        checked_at,
        selected_groups,
        catalog,
    )
}

fn build_appear_card_from_groups(
    mode: AppearMode,
    filter_badge: String,
    checked_at: DateTime<Utc>,
    selected_groups: Vec<(AppearColumn, Option<&RateGroup>)>,
    catalog: &Catalog,
) -> AppearRateCardData {
    let col_count = selected_groups.len();
    let columns: Vec<AppearColumn> = selected_groups.iter().map(|(c, _)| c.clone()).collect();
    let mut by_char: BTreeMap<u32, Vec<Option<f64>>> = BTreeMap::new();

    for (col_idx, (_, group_opt)) in selected_groups.iter().enumerate() {
        let Some(group) = group_opt else {
            continue;
        };
        for item in group.rates.as_deref().unwrap_or_default() {
            let Some(char_id) = item.char_id.filter(|&id| id > 0) else {
                continue;
            };
            let pct = item.rate.map(|r| (r * 100.0).clamp(0.0, 100.0));
            let entry = by_char
                .entry(char_id)
                .or_insert_with(|| vec![None; col_count]);
            entry[col_idx] = pct;
        }
    }

    let mut rows: Vec<AppearRateRow> = by_char
        .into_iter()
        .map(|(char_id, rates)| {
            let (name, star_level, attribute_id) = lookup_character_meta(catalog, char_id);
            let sum: f64 = rates.iter().filter_map(|&v| v).sum();
            let primary_rate = if col_count > 0 {
                sum / col_count as f64
            } else {
                0.0
            };
            AppearRateRow {
                char_id,
                name,
                star_level,
                attribute_id,
                rates,
                primary_rate,
            }
        })
        .collect();

    rows.sort_by(|a, b| {
        b.primary_rate
            .total_cmp(&a.primary_rate)
            .then_with(|| a.char_id.cmp(&b.char_id))
    });

    AppearRateCardData {
        mode,
        filter_badge,
        checked_at,
        columns,
        rows,
    }
}

// ════════════════════════════ 渲染入口 1：持有率长卡 ════════════════════════════

fn lookup_character_meta(catalog: &Catalog, char_id: u32) -> (String, u32, u32) {
    if char_id > 0
        && let Some(entry) = catalog.entry_for(CatalogKind::Character, char_id)
    {
        let star = entry
            .data
            .get("starLevel")
            .and_then(serde_json::Value::as_u64)
            .map(|v| v as u32)
            .unwrap_or(5);
        let attr = entry
            .data
            .get("attributeId")
            .and_then(serde_json::Value::as_u64)
            .map(|v| v as u32)
            .unwrap_or(0);
        return (entry.name.clone(), star, attr);
    }
    (format!("角色 {char_id}"), 5, 0)
}

fn matches_hold_filter(filter: HoldFilter, char_id: u32, star_level: u32) -> bool {
    match filter {
        HoldFilter::All => true,
        HoldFilter::Four => star_level == 4,
        HoldFilter::Five => star_level == 5,
        HoldFilter::Up => star_level == 5 && !NON_UP_FIVE_STAR_IDS.contains(&char_id),
    }
}
