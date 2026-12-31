//! 新版修长竖版鸣潮角色面板绘制器（暗透液态玻璃 × 属性丝绸底，纯 `nuono-canvas` + 矢量 SVG）。
//!
//! 严格对齐移动端高清晰竖图比例（基准宽 `1200`，左侧标准 `9:16` 角色立绘相框 `495 × 880`），
//! 融汇无外框影棚暗角与立绘环境光漫反射、一凸一凹厚切液态玻璃卡片、浅拱六链与发光星轨、1+4 无框悬浮声骸、
//! 极简液态玻璃玩家顶栏与统一 `nuono` 品牌页脚；同时兼容玩家 `ww上传<角色>面板图` 上传的全出血竖图与官方透明立绘。

mod draw;
mod projection;
#[cfg(test)]
mod tests;

use anyhow::Result;
use image::RgbaImage;
use nuono_canvas::Image;
use nuono_plugin::ImageOutputSettings;

use crate::{
    catalog::Catalog,
    charinfo::{card::PanelProjection, damage::PanelDamageItem},
    database::CharacterSnapshot,
    graphics::panel_icons::PanelIcons,
    integrations::public_content::personal_rank::PersonalRankDisplay,
    render::{
        card_primitives::encode_canvas_with_output,
        theme::{PlayerCapsuleInfo, StatGlyph},
    },
};

pub(crate) use crate::render::card_primitives::SubstatTier;
pub(crate) use draw::render_character_panel_v2;
#[cfg(test)]
pub(super) use draw::render_character_panel_v2_with_fonts;

/// 基准画布宽度与左右页边距（竖图统一封顶 `1200px`，内容区 `1140px`，兼顾手机一屏阅读与出图性能）。
pub(super) const CANVAS_WIDTH: u32 = 1200;
pub(super) const MARGIN_X: f32 = 30.0;
pub(super) const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

/// 角色核心属性单行。
#[derive(Debug, Clone)]
pub(crate) struct StatRow {
    pub label: String,
    pub value: String,
    pub glyph: StatGlyph,
    /// 该属性在当前角色评分模板下的有效权重等级（控制共鸣属性行的高亮着色）。
    pub tier: SubstatTier,
}

/// 武器信息卡片数据。
#[derive(Debug, Clone)]
pub(crate) struct WeaponPanelInfo {
    pub name: String,
    pub level: u32,
    pub max_level: u32,
    pub stars: u32,
    pub refinement: u32,
    pub main_stat_label: String,
    pub main_stat_value: String,
    pub sub_stat_label: String,
    pub sub_stat_value: String,
    pub icon: Option<Image>,
}

/// 单条声骸主/副词条。
#[derive(Debug, Clone)]
pub(crate) struct EchoStatItem {
    pub label: String,
    pub value: String,
    pub tier: SubstatTier,
    /// 是否为有效词条的最高档满值（为 `true` 时右侧数值以朱砂红高亮）。
    pub max_roll: bool,
}

/// 单个声骸卡片数据（支持左侧 `01` 首位大卡与右侧 `2×2` 紧凑卡）。
#[derive(Debug, Clone)]
pub(crate) struct EchoCardData {
    pub name: String,
    pub cost: u32,
    pub level: u32,
    pub stars: u32,
    pub score: f64,
    pub grade: String,
    pub main_stats: Vec<EchoStatItem>,
    pub sub_stats: Vec<EchoStatItem>,
    pub icon: Option<Image>,
    pub sonata_icon: Option<Image>,
}

/// 声骸属性汇总单格。
#[derive(Debug, Clone)]
pub(crate) struct EchoSummaryStat {
    pub label: String,
    pub value: String,
    /// 该汇总属性在当前角色评分模板下的权重等级（与共鸣属性、声骸副词条共用同一色阶）。
    pub tier: SubstatTier,
}

/// 共鸣链节点数据（1..=6）。
#[derive(Debug, Clone)]
pub(crate) struct ChainNodeData {
    pub order: u32,
    pub name: String,
    pub unlocked: bool,
    pub icon: Option<Image>,
}

/// 技能节点数据（5 项核心技能或 2 项固有技能）。
#[derive(Debug, Clone)]
pub(crate) struct SkillNodeData {
    pub category: String,
    pub level: Option<u32>,
    pub unlocked: bool,
    pub icon: Option<Image>,
}

/// 伤害参考单行。
#[derive(Debug, Clone)]
pub(crate) struct DamageRowData {
    pub label: String,
    pub crit_value: u64,
    pub expected_value: u64,
    /// 是否作为核心循环/合轴行以金色高亮展示。
    pub highlight: bool,
}

/// 可选底部排行条。
#[derive(Debug, Clone)]
pub(crate) struct RankingStripData {
    pub score_rank: String,
    pub damage_rank: String,
}

/// 面板顶栏数据新鲜度状态徽章（区分刚刚实时刷新与离线缓存）。
#[derive(Debug, Clone)]
pub(crate) struct PanelFreshnessBadge {
    pub freshly_refreshed: bool,
    pub label: String,
}

/// 声骸配装标题栏展示的单个合鸣套装条目（支持 5 件单套与 2+2 / 3+2 散件双套各自配图标）。
#[derive(Debug, Clone)]
pub(crate) struct EchoSetBadge {
    pub label: String,
    pub icon: Option<Image>,
}

/// 新版竖版角色面板完整渲染入参。
#[derive(Debug, Clone)]
pub(crate) struct CharacterPanelData {
    pub player: PlayerCapsuleInfo,
    pub freshness_badge: Option<PanelFreshnessBadge>,
    pub character_name: String,
    pub character_subtitle: String,
    pub level: u32,
    pub stars: u32,
    pub attribute_id: u32,
    pub weapon_type_name: String,
    /// 角色立绘（玩家自定义 `9:16` 面板图或官方透明立绘）。
    pub portrait: Option<Image>,
    /// 是否为玩家上传的全出血竖图（`true` 时按 `Cover` 铺满 `9:16` 相框；`false` 时叠加浅色属性星环底图）。
    pub portrait_is_full_bleed: bool,
    /// 官方属性图标（仅显示在右侧「共鸣属性」标题栏，不再在左侧立绘右上角重复叠加）。
    pub element_icon: Option<Image>,
    pub stats: Vec<StatRow>,
    pub weapon: WeaponPanelInfo,
    /// 声骸总评与评级。
    pub echo_total_score: f64,
    pub echo_total_grade: String,
    pub echo_sets: Vec<EchoSetBadge>,
    pub echo_summary_stats: Vec<EchoSummaryStat>,
    pub echoes: Vec<EchoCardData>,
    /// 共鸣链与技能树。
    pub chains: Vec<ChainNodeData>,
    pub core_skills: Vec<SkillNodeData>,
    pub inherent_skills: Vec<SkillNodeData>,
    /// 伤害参考。
    pub damage_rows: Vec<DamageRowData>,
    pub damage_note: String,
    /// 可选排名条。
    pub ranking: Option<RankingStripData>,
}

/// 在线 `ww面板` 组装新版 `panel_v2` 所需的全部真实输入。
pub(crate) struct LivePanelInput<'a> {
    pub uid: &'a str,
    pub player_nickname: Option<&'a str>,
    pub player_avatar: Option<&'a crate::user_avatar::AvatarFrame>,
    pub player_union_level: Option<u32>,
    pub player_world_level: Option<u32>,
    pub snapshot: &'a CharacterSnapshot,
    pub projection: &'a PanelProjection,
    pub damage_items: &'a [PanelDamageItem],
    pub icons: &'a PanelIcons,
    pub catalog: &'a Catalog,
    pub portrait: Option<&'a RgbaImage>,
    pub portrait_is_full_bleed: bool,
    pub freshly_refreshed: bool,
    pub personal_rank: Option<&'a PersonalRankDisplay>,
}

/// 将在线角色面板数据渲染为新版 `panel_v2` 图片字节（遵循宿主 `ImageOutputSettings` 编码策略）。
pub(crate) fn render_live_character_panel_with_output(
    input: &LivePanelInput<'_>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let data = CharacterPanelData::from_live(input);
    let canvas = render_character_panel_v2(&data)?;
    encode_canvas_with_output(canvas, output)
}
