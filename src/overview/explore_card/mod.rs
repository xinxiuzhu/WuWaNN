//! 新版白瓷轻奢「索拉里斯探索图鉴 (`ww探索`)」全量实景画册绘制器（纯 `nuono-canvas`）。
//!
//! 充分利用库洛 `exploreIndex` 接口自带的全部官方视觉素材（自动落盘缓存到 `data/wuwann/assets/explore/`）：
//! - 默认 `ww探索`（全境总览模式）：顶部「索拉里斯五洲星盘」+ 五大洲实景章节横幅 + 全员 5 列高清风景邮票墙
//!   （探索中带底部发光进度轨与百分比徽章 / 满探 100% 烫金勋章 / 0% 迷雾未启雾化质感），极致紧凑不刷屏
//! - 单区 `ww探索 <大区名>`（深度精查模式）：单区实景聚焦卡 + 3 列高清实景明信片（双列官方发光图标子项胶囊，含已满项）+ 5 列满探/迷雾邮票墙

mod draw;
mod projection;
#[cfg(test)]
mod tests;

use nuono_canvas::{Color, Image};

use crate::render::theme::PlayerCapsuleInfo;

pub(crate) use draw::render_explore_card_with_output;
#[cfg(test)]
use draw::{CANVAS_WIDTH, render_explore_card_rgba};
pub(crate) use projection::{
    build_explore_card_data, collect_explore_asset_urls, decode_explore_images,
    prepare_explore_images,
};

pub(super) const MAX_VISIBLE_ITEMS_GLOBAL: usize = 10;
pub(super) const MAX_VISIBLE_ITEMS_SINGLE: usize = 16;

/// 大区官方主题色板。
#[derive(Debug, Clone, Copy)]
pub(crate) struct RegionTheme {
    pub bg: Color,
    pub dark: Color,
    pub light: Color,
    pub progress: Color,
}

/// 单个探索子项视图。
#[derive(Debug, Clone)]
pub(crate) struct ExploreSubItemView {
    pub name: String,
    pub progress: f64,
    pub icon: Option<Image>,
}

/// 单个区域的实景视图。
#[derive(Debug, Clone)]
pub(crate) struct ExploreAreaView {
    pub name: String,
    pub progress: f64,
    pub photo: Option<Image>,
    pub items: Vec<ExploreSubItemView>,
    pub total_uncompleted: usize,
}

/// 单个大区的汇总视图。
#[derive(Debug, Clone)]
pub(crate) struct ExploreRegionView {
    /// 主线推进顺位动态编号（`1..=N`），未来新增大区按官方 `countryId` 自动顺延无需维护。
    pub index: usize,
    pub name: String,
    pub progress: f64,
    pub theme: RegionTheme,
    pub crest: Option<Image>,
    pub compass: Option<Image>,
    pub banner_photo: Option<Image>,
    pub full_areas: Vec<ExploreAreaView>,
    pub partial_areas: Vec<ExploreAreaView>,
    pub zero_areas: Vec<ExploreAreaView>,
}

impl ExploreRegionView {
    fn total_area_count(&self) -> usize {
        self.full_areas.len() + self.partial_areas.len() + self.zero_areas.len()
    }
}

/// 探索画布完整输入数据。
#[derive(Debug, Clone)]
pub(crate) struct ExploreCardData {
    pub player: PlayerCapsuleInfo,
    pub is_visitor: bool,
    pub open_flag: Option<bool>,
    pub single_region_mode: bool,
    pub regions: Vec<ExploreRegionView>,
}
