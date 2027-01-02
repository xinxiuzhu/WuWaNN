//! 终焉矩阵 · 奇点扩张（`ww矩阵` / `ww奇点`）单列横条战绩画册绘制器（纯 `nuono-canvas`）。
//!
//! 面向鸣潮高难终极玩法「终焉矩阵 · 奇点扩张」打造的 1200px 逐队实录画册，一条挑战记录一行，
//! 兼顾手机竖屏直读体验与大佬推进 7～8 轮乃至 12+ 支编队的清晰展示。

mod draw;
mod projection;
#[cfg(test)]
mod tests;

use std::collections::HashSet;

use nuono_canvas::{Color, Image};

use crate::render::theme::PlayerCapsuleInfo;

#[cfg(test)]
pub(super) use draw::render_matrix_card_rgba;
pub(crate) use draw::{art_matrix_rank_seal, render_matrix_card_with_output};
pub(crate) use projection::{
    build_matrix_card_data, collect_matrix_asset_urls, decode_matrix_images, prepare_matrix_images,
};

/// 奇点扩张模式 ID（库洛接口固定为 1）。
pub(super) const SINGULARITY_MODE_ID: u32 = 1;

/// 全插件竖版统一 1200px 单列横条画幅：一条挑战记录一行，手机竖屏阅读免缩放。
pub(super) const CANVAS_WIDTH: u32 = 1200;
pub(super) const MARGIN_X: f32 = 28.0;
pub(super) const TOP_Y: f32 = 24.0;
pub(super) const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

pub(super) const HERO_H: f32 = 236.0;
pub(super) const SECTION_HEADER_H: f32 = 44.0;
pub(super) const CARD_H: f32 = 150.0;
pub(super) const CARD_GAP: f32 = 14.0;
pub(super) const NOTICE_RIBBON_H: f32 = 96.0;
pub(super) const EMPTY_PANEL_H: f32 = 176.0;

pub(super) const MAX_MATRIX_ASSET_URLS: usize = 200;

/// 免费主角「漂泊者」全属性形态的角色 ID，统计限定金数时不计入。
pub(super) const ROVER_ROLE_IDS: &[u32] = &[1309, 1310, 1406, 1408, 1501, 1502, 1604, 1605];

/// 常驻五星角色 ID（凌阳、安可、卡卡罗、鉴心、维里奈），统计限定金数时不计入。
pub(super) const STANDARD_FIVE_STAR_ROLE_IDS: &[u32] = &[1104, 1203, 1301, 1405, 1503];

/// 常驻五星角色名称（当接口仅返回图标/名称而缺少角色 ID 时兜底识别）。
pub(super) const STANDARD_FIVE_STAR_NAMES: &[&str] = &["凌阳", "安可", "卡卡罗", "鉴心", "维里奈"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MatrixRank {
    KingColor,
    KingGold,
    Sss,
    Ss,
    S,
    A,
    B,
    Empty,
}

impl MatrixRank {
    /// 按奇点扩张 S3「心明魇灭」现行官方段位线判定评级（与 `ScoreLevelRule` 对齐）。
    pub(crate) fn from_score(score: u64) -> Self {
        if score >= 73_000 {
            Self::KingColor
        } else if score >= 56_000 {
            Self::KingGold
        } else if score >= 46_000 {
            Self::Sss
        } else if score >= 36_000 {
            Self::Ss
        } else if score >= 26_000 {
            Self::S
        } else if score >= 18_000 {
            Self::A
        } else if score >= 12_000 {
            Self::B
        } else {
            Self::Empty
        }
    }

    fn badge_label(self) -> &'static str {
        match self {
            Self::KingColor => "极渊彩冠",
            Self::KingGold => "鎏金王冠",
            Self::Sss => "SSS 评级",
            Self::Ss => "SS 评级",
            Self::S => "S 评级",
            Self::A => "A 评级",
            Self::B => "B 评级",
            Self::Empty => "未达评级",
        }
    }

    fn score_color(self) -> Color {
        match self {
            Self::KingColor => Color::from_hex(0xF6C6FF),
            Self::KingGold => Color::from_hex(0xFFE696),
            Self::Sss => Color::from_hex(0xFFD27D),
            Self::Ss => Color::from_hex(0xFFC272),
            Self::S => Color::from_hex(0xFFE09E),
            Self::A => Color::from_hex(0x8BE8FF),
            Self::B => Color::from_hex(0x8EF5D4),
            Self::Empty => Color::from_hex(0xB8C3D4),
        }
    }

    fn pill_colors(self) -> (Color, Color, Color) {
        match self {
            Self::KingColor => (
                Color::from_hex(0xFFF6FF),
                Color::from_hex(0x7D2DA8),
                Color::rgba(228, 150, 255, 215),
            ),
            Self::KingGold => (
                Color::from_hex(0x281B04),
                Color::from_hex(0xF3CB66),
                Color::from_hex(0xC68E1E),
            ),
            Self::Sss => (
                Color::from_hex(0xFFFFFF),
                Color::from_hex(0xC24A1A),
                Color::rgba(255, 198, 140, 200),
            ),
            Self::Ss => (
                Color::from_hex(0xFFFFFF),
                Color::from_hex(0xC86B14),
                Color::rgba(255, 210, 148, 200),
            ),
            Self::S => (
                Color::from_hex(0x2B1D04),
                Color::from_hex(0xF7D77E),
                Color::from_hex(0xC68C1E),
            ),
            Self::A => (
                Color::from_hex(0x0B3850),
                Color::from_hex(0xD8F5FF),
                Color::rgba(46, 160, 212, 165),
            ),
            Self::B => (
                Color::from_hex(0x0C4535),
                Color::from_hex(0xD8F9EC),
                Color::rgba(42, 174, 134, 160),
            ),
            Self::Empty => (
                Color::from_hex(0x526072),
                Color::from_hex(0xEAEEF4),
                Color::rgba(130, 144, 164, 110),
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct MatrixRoleSlot {
    pub role_id: u32,
    pub name: Option<String>,
    pub star_level: u32,
    pub chain: Option<u8>,
    pub portrait: Option<Image>,
}

impl MatrixRoleSlot {
    /// 是否为免费主角「漂泊者」或常驻五星角色（统计限定金数时不计入）。
    fn is_rover_or_standard(&self) -> bool {
        if ROVER_ROLE_IDS.contains(&self.role_id)
            || STANDARD_FIVE_STAR_ROLE_IDS.contains(&self.role_id)
        {
            return true;
        }
        self.name.as_deref().is_some_and(|raw| {
            let name = raw.trim();
            name.starts_with("漂泊者") || STANDARD_FIVE_STAR_NAMES.contains(&name)
        })
    }

    /// 是否计入限定 5 星角色统计（排除免费漂泊者、常驻五星与 4 星角色）。
    fn is_counted_five_star(&self) -> bool {
        self.star_level >= 5 && !self.is_rover_or_standard()
    }

    /// 计算单名角色的限定金数：
    /// - 限定 5 星角色：本体 1 金 + 已解锁共鸣链数（如 0 链 = 1 金，6 链 = 7 金）
    /// - 4 星角色、常驻 5 星与免费主角「漂泊者」均不计金（因库洛矩阵接口不返回实战武器，不统计武器金数）
    fn gold_cost(&self) -> u32 {
        if self.is_counted_five_star() {
            1 + u32::from(self.chain.unwrap_or(0))
        } else {
            0
        }
    }

    fn dedup_key(&self) -> String {
        if self.role_id > 0 {
            format!("id:{}", self.role_id)
        } else if let Some(name) = &self.name {
            format!("name:{name}")
        } else {
            String::new()
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct MatrixBuffView {
    pub name: String,
    pub desc: Option<String>,
    pub icon: Option<Image>,
}

#[derive(Debug, Clone)]
pub(crate) struct MatrixTeamView {
    pub index: usize,
    pub score: u64,
    pub round: Option<u32>,
    pub pass_boss: Option<u32>,
    pub boss_count: Option<u32>,
    pub roles: Vec<MatrixRoleSlot>,
    pub buffs: Vec<MatrixBuffView>,
}

impl MatrixTeamView {
    fn gold_cost(&self) -> u32 {
        self.roles.iter().map(MatrixRoleSlot::gold_cost).sum()
    }
}

#[derive(Debug, Clone)]
pub(crate) struct MatrixSingularityView {
    pub is_unlock: Option<bool>,
    pub has_record: bool,
    pub score: u64,
    pub round: Option<u32>,
    pub pass_boss: Option<u32>,
    pub boss_count: Option<u32>,
    pub teams: Vec<MatrixTeamView>,
}

impl MatrixSingularityView {
    fn rank(&self) -> MatrixRank {
        if !self.has_record && self.score == 0 {
            MatrixRank::Empty
        } else {
            MatrixRank::from_score(self.score)
        }
    }

    fn effective_round(&self) -> Option<u32> {
        let team_max = self.teams.iter().filter_map(|t| t.round).max();
        match (self.round.filter(|&r| r > 0), team_max) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    fn mvp_team_index(&self) -> Option<usize> {
        self.teams
            .iter()
            .enumerate()
            .max_by_key(|(_, t)| t.score)
            .filter(|(_, t)| t.score > 0)
            .map(|(i, _)| i)
    }

    fn max_team_score(&self) -> u64 {
        self.teams.iter().map(|t| t.score).max().unwrap_or(0)
    }

    fn total_team_score(&self) -> u64 {
        let sum: u64 = self.teams.iter().map(|t| t.score).sum();
        sum.max(self.score)
    }

    /// 统计全场去重后的总限定金数与出战限定 5 星角色数（不含常驻五星、漂泊者与 4 星角色）。
    fn total_gold_and_five_stars(&self) -> (u32, usize) {
        let mut seen = HashSet::new();
        let mut total_gold = 0u32;
        let mut five_stars = 0usize;
        for team in &self.teams {
            for role in &team.roles {
                let key = role.dedup_key();
                if !key.is_empty() && !seen.insert(key) {
                    continue;
                }
                total_gold += role.gold_cost();
                if role.is_counted_five_star() {
                    five_stars += 1;
                }
            }
        }
        (total_gold, five_stars)
    }

    /// 检查是否存在同一轮出战多队的情况，用于决定是否在轮次旁标注 `#序号`。
    fn has_duplicate_rounds(&self) -> bool {
        let mut seen = HashSet::new();
        for t in &self.teams {
            if let Some(r) = t.round
                && !seen.insert(r)
            {
                return true;
            }
        }
        false
    }
}

#[derive(Debug, Clone)]
pub(crate) struct MatrixCardData {
    pub player: PlayerCapsuleInfo,
    pub is_visitor: bool,
    pub is_unlock: Option<bool>,
    pub singularity: MatrixSingularityView,
}
