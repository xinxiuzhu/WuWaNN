//! 新版白瓷轻奢「鸣潮活动日历 (`ww日历`)」一图全景海报绘制器（纯 `nuono-canvas`）。
//!
//! 直接使用库洛公开 Wiki 首页接口 (`homepage/getPage`) 与词条详情返回的官方原图（自动落盘缓存到
//! `data/wuwann/assets/calendar/`）：
//! - 顶栏报头：珍珠白瓷画布 + 实时北京时间徽章 + 官方鸣潮标志
//! - 双列主视觉区：左侧 16:9 完整无裁剪官方版本/攻略封面 + 右侧本期速览与「逆境深塔 / 冥歌海墟」28 日周期倒计时
//! - 当期唤取卡池：角色活动唤取（完整 `416×568` 官方五星角色立绘卡 + 去重陪跑四星阵容）与武器活动唤取（五星专武与四星陪跑纵向精确对齐）
//! - 版本限时活动：双列编辑级日程卡片（官方活动封面 + 剩余时间/开启倒计时 + 进度轨，临期红橙警示）
//! - 版本常驻与玩法：4 列紧凑常驻徽章条（自动承接无结束时间的版本常驻内容与终焉矩阵）

mod draw;
mod projection;
#[cfg(test)]
mod tests;

use chrono::{DateTime, Utc};
use nuono_canvas::{Color, Image};

pub(crate) use draw::render_calendar_card_with_output;
#[cfg(test)]
use draw::{CANVAS_WIDTH, render_calendar_card_rgba};
pub(crate) use projection::{
    build_calendar_card_data, collect_calendar_asset_urls, decode_calendar_images,
    prepare_calendar_images,
};

/// 活动时间状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimePhase {
    Active,
    Upcoming,
    Ended,
    Permanent,
}

/// 卡池中的单个角色或武器条目。
#[derive(Debug, Clone)]
pub(crate) struct GachaItemView {
    pub name: String,
    pub image: Option<Image>,
    /// 是否使用词条详情提取的高清透明底武器特写图（否则为卡池列表自带的方形成品图）。
    pub is_transparent_cutout: bool,
    pub weapon_type: Option<String>,
}

/// 单个卡池页签视图。
#[derive(Debug, Clone)]
pub(crate) struct GachaPoolView {
    pub pool_name: String,
    pub range: Option<(DateTime<Utc>, DateTime<Utc>)>,
    pub phase: TimePhase,
    pub five_star: Option<GachaItemView>,
    pub four_stars: Vec<GachaItemView>,
}

/// 周期挑战（逆境深塔 / 冥歌海墟）视图。
#[derive(Debug, Clone)]
pub(crate) struct CycleChallengeView {
    pub title: String,
    pub subtitle: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub accent: Color,
    pub accent_light: Color,
    pub is_tower: bool,
}

/// 版本活动视图。
#[derive(Debug, Clone)]
pub(crate) struct EventView {
    pub title: String,
    pub image: Option<Image>,
    pub range: Option<(DateTime<Utc>, DateTime<Utc>)>,
    pub phase: TimePhase,
}

/// 活动日历画布完整输入数据。
#[derive(Debug, Clone)]
pub(crate) struct CalendarCardData {
    pub now: DateTime<Utc>,
    pub hero_caption: String,
    pub hero_image: Option<Image>,
    pub cycles: Vec<CycleChallengeView>,
    pub char_pools: Vec<GachaPoolView>,
    pub weapon_pools: Vec<GachaPoolView>,
    pub timed_events: Vec<EventView>,
    pub permanent_events: Vec<EventView>,
}
