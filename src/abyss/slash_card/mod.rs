//! 冥歌海墟（`ww海墟`）与无尽湍渊（`ww无尽`）官方美术套件版战绩画册绘制器（纯 `nuono-canvas`）。
//!
//! 全面换装官方冥歌海墟专属 UI 素材与评级印章，彻底区分于角色面板晶钻评级：
//! - 官方浅调建筑级顶横幅（`hero_sea_light.png` 蔚蓝船首舵轮 / `hero_endless_light.png` 绯红残舰舵轮，1420×232 原生比例无裁切失真）
//! - 官方海墟双锚评级印章（`rank_sss / ss / s / a / b.png`，告别全插件千篇一律的晶钻 S）
//! - 官方关卡实景冠栏（`stage_sea_header.png` 幽蓝海浪船首 / `stage_endless_header.png` 绯红幽灵巨舰 + `icon_endless_inf.png` 绯红无限徽标）
//! - 两大专属画幅：
//!   1. **`ww无尽`（第 12 层无尽湍渊专属海报）**：绯红船首主视觉 + 绯红巨舰全宽冠栏 + 上下半场得分占比条 + 左右并排超大 `176×176` 正方圆角角色展柜与通栏信物展台
//!   2. **`ww海墟`（再生海域 7–12 层全景画报）**：蔚蓝船首主视觉 + 顶部「无尽湍渊」绯红主舞台 + 海隙常规层双栏杂志画报（奇数层首层置顶全宽、其余严格双栏对齐）
//! - 严格分字族排版：所有纯数字/评级字母用 `Saira`，所有中文标题/单位/标签用 `MiSans`

mod draw;
mod projection;
#[cfg(test)]
mod tests;

use nuono_canvas::Image;

use super::SlashFilter;
use crate::render::theme::PlayerCapsuleInfo;

pub(crate) use draw::render_slash_card_with_output;
#[cfg(test)]
use draw::{CANVAS_WIDTH, render_slash_card_rgba};
pub(crate) use projection::{
    build_slash_card_data, collect_slash_asset_urls, decode_slash_images, prepare_slash_images,
};

#[derive(Debug, Clone)]
pub(crate) struct SlashRoleSlot {
    pub name: String,
    pub level: Option<u32>,
    pub star_level: u32,
    pub chain: Option<u8>,
    pub weapon_resonance: Option<u8>,
    pub portrait: Option<Image>,
}

#[derive(Debug, Clone)]
pub(crate) struct SlashHalfView {
    pub score: Option<u64>,
    pub buff_name: Option<String>,
    pub buff_quality: Option<u32>,
    pub buff_icon: Option<Image>,
    pub roles: Vec<SlashRoleSlot>,
}

#[derive(Debug, Clone)]
pub(crate) struct SlashFloorView {
    pub challenge_id: u32,
    pub challenge_name: String,
    pub difficulty_name: String,
    pub is_endless: bool,
    pub score: u64,
    pub rank: Option<String>,
    pub halves: Vec<SlashHalfView>,
}

impl SlashFloorView {
    pub(super) fn has_record(&self) -> bool {
        self.score > 0 || !self.halves.is_empty()
    }
}

#[derive(Debug, Clone)]
pub(crate) struct SlashCardData {
    pub player: PlayerCapsuleInfo,
    pub filter: SlashFilter,
    pub is_unlock: Option<bool>,
    pub season_remaining_ms: Option<i64>,
    pub sea_all_score: u64,
    pub sea_max_score: u64,
    pub endless_all_score: u64,
    pub endless_max_score: u64,
    pub endless_floor: Option<SlashFloorView>,
    pub cleared_floors: Vec<SlashFloorView>,
    pub uncleared_floors: Vec<SlashFloorView>,
}

impl SlashCardData {
    pub(super) fn is_endless_only(&self) -> bool {
        self.filter == SlashFilter::Floor(12)
    }

    pub(super) fn title_suffix(&self) -> String {
        match self.filter {
            SlashFilter::Regeneration => "再生海域".to_owned(),
            SlashFilter::Floor(12) => "无尽湍渊".to_owned(),
            SlashFilter::Floor(n) => format!("第 {n} 层"),
        }
    }

    pub(super) fn total_selected_floors(&self) -> usize {
        self.endless_floor.iter().count() + self.cleared_floors.len() + self.uncleared_floors.len()
    }

    pub(super) fn cleared_floor_count(&self) -> usize {
        let endless_ok = usize::from(self.endless_floor.as_ref().is_some_and(|f| f.has_record()));
        endless_ok + self.cleared_floors.len()
    }

    pub(super) fn hero_scores(&self) -> (u64, u64, &'static str) {
        match self.filter {
            SlashFilter::Regeneration => (
                self.sea_all_score + self.endless_all_score,
                self.sea_max_score + self.endless_max_score,
                "本期再生总分",
            ),
            SlashFilter::Floor(12) => {
                let score = self
                    .endless_floor
                    .as_ref()
                    .map(|f| f.score)
                    .unwrap_or(self.endless_all_score);
                (score, self.endless_max_score.max(4500), "无尽湍渊总分")
            }
            SlashFilter::Floor(_) => {
                let score = self.cleared_floors.first().map(|f| f.score).unwrap_or(0);
                (score, 0, "本层最高得分")
            }
        }
    }

    pub(super) fn best_rank(&self) -> Option<&str> {
        let order = |r: &str| match r {
            "SSS" => 6,
            "SS" => 5,
            "S" => 4,
            "A" => 3,
            "B" => 2,
            "C" => 1,
            _ => 0,
        };
        self.endless_floor
            .iter()
            .chain(self.cleared_floors.iter())
            .filter_map(|f| f.rank.as_deref())
            .max_by_key(|r| order(r))
    }
}
