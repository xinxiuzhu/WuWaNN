//! 新版白瓷轻奢「角色练度统计 (`ww练度`)」全量卡片绘制器（纯 `nuono-canvas` + 矢量 SVG）。
//!
//! 与角色单卡（`panel_v2`）和六列刷新面板（`refresh_card`）共用统一的 `1200px` 画布宽度、
//! 珍珠白底、玩家胶囊顶栏、`MiSans + Saira` 字体体系、声波棱镜评级徽章、高清无框六属性标、
//! 圆形头像 + 六段弧形共鸣链刻度与 `nuono` 品牌页脚。
//! 取消翻页，一图以单列横排或双列网格展示全部已保存角色的练度、核心技能与装备武器。

use crate::render::theme::FastCanvasText;
use std::collections::BTreeMap;

use anyhow::Result;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, SvgIcon, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use super::model::{TrainingAccount, TrainingInventory, TrainingLayout, TrainingRole};
use crate::{
    catalog::Catalog,
    graphics::{encode_canvas, panel_icons::skill_tree_id},
    render::theme::{
        ElementPalette, NUM_FONT_FAMILY, PlayerCapsuleInfo, draw_atmospheric_background,
        draw_chain_arc_gauge, draw_glass_panel, draw_grade_medallion, draw_nuono_footer,
        draw_player_capsule_header, draw_section_header, draw_vertical_refinement_gauge,
        element_badge_image, grade_palette, player_capsule_header_height, wuwann_font_book,
    },
};

/// 统一 1200px 竖版画布宽度与左右页边距（兼顾手机清晰阅读与字号放大）。
const CANVAS_WIDTH: u32 = 1200;
const MARGIN_X: f32 = 30.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

/// 双列角色练度卡网格尺寸（`1140 = 562 * 2 + 16`）。
const GRID_GAP_X: f32 = 16.0;
const GRID_GAP_Y: f32 = 14.0;
const CARD_W: f32 = (CONTENT_W - GRID_GAP_X) / 2.0;
const CARD_H: f32 = 194.0;

/// 单列角色练度横条尺寸（默认 `ww练度`，每行 `1140 × 128px`，放大字号与图标优先看清）。
const SINGLE_ROW_H: f32 = 128.0;
const SINGLE_ROW_GAP: f32 = 10.0;

/// 技能圆章在不同排布模式下的几何与字号参数。
struct SkillBadgeMetrics {
    icon_r: f32,
    icon_px: u32,
    icon_cy_offset: f32,
    glyph_font: f32,
    pill_w: f32,
    pill_h: f32,
    pill_y_offset: f32,
    level_font: f32,
    label_y_offset: f32,
    label_font: f32,
}

impl SkillBadgeMetrics {
    const SINGLE: Self = Self {
        icon_r: 25.0,
        icon_px: 38,
        icon_cy_offset: 37.0,
        glyph_font: 19.0,
        pill_w: 48.0,
        pill_h: 26.0,
        pill_y_offset: 66.0,
        level_font: 19.5,
        label_y_offset: 109.0,
        label_font: 15.5,
    };

    const DUAL: Self = Self {
        icon_r: 21.5,
        icon_px: 32,
        icon_cy_offset: 25.5,
        glyph_font: 17.0,
        pill_w: 42.0,
        pill_h: 22.5,
        pill_y_offset: 49.5,
        level_font: 16.5,
        label_y_offset: 84.0,
        label_font: 14.0,
    };
}

/// 武器区块在不同排布模式下的几何与字号参数。
struct WeaponBlockMetrics {
    box_size: f32,
    icon_px: u32,
    radius: f32,
    initial_font: f32,
    gauge_gap: f32,
    text_gap: f32,
    name_y_offset: f32,
    name_font: f32,
    pills_y_offset: f32,
    lv_pill_w: f32,
    pill_h: f32,
    lv_font: f32,
    rank_gap: f32,
    rank_pill_w: f32,
    rank_font: f32,
}

impl WeaponBlockMetrics {
    const SINGLE: Self = Self {
        box_size: 76.0,
        icon_px: 66,
        radius: 13.0,
        initial_font: 28.0,
        gauge_gap: 6.0,
        text_gap: 13.0,
        name_y_offset: 21.0,
        name_font: 20.5,
        pills_y_offset: 57.0,
        lv_pill_w: 66.0,
        pill_h: 26.0,
        lv_font: 15.5,
        rank_gap: 6.0,
        rank_pill_w: 50.0,
        rank_font: 15.0,
    };

    const DUAL: Self = Self {
        box_size: 64.0,
        icon_px: 56,
        radius: 12.0,
        initial_font: 24.0,
        gauge_gap: 5.5,
        text_gap: 12.0,
        name_y_offset: 17.5,
        name_font: 18.5,
        pills_y_offset: 48.0,
        lv_pill_w: 58.0,
        pill_h: 23.0,
        lv_font: 14.0,
        rank_gap: 6.0,
        rank_pill_w: 44.0,
        rank_font: 13.5,
    };
}

/// 练度卡片模式（区分本人完整练度 / 原生@目标缓存 / 官方访客只读）。
#[derive(Debug, Clone)]
pub(crate) enum TrainingCardMode {
    /// 本人已保存面板全量练度统计。
    Personal { peek: bool },
    /// 原生提及查看目标已存缓存。
    NativeMention,
    /// 官方访客可见范围即时练度。
    PublicGuest { server_label: Option<String> },
}

/// 练度卡中单个核心技能槽位。
#[derive(Debug, Clone)]
pub(crate) struct TrainingSkillSlot {
    /// 紧凑中文短名（`普攻` / `技能` / `回路` / `解放` / `变奏`）。
    pub short_label: &'static str,
    /// 缺失图标时的单字占位符（`普` / `技` / `回` / `解` / `变`）。
    pub glyph: &'static str,
    /// 技能等级（`1..=10`）。
    pub level: u32,
    /// 官方技能透明图标（可选）。
    pub icon: Option<Image>,
}

/// 练度卡中的武器展示模型。
#[derive(Debug, Clone)]
pub(crate) struct TrainingWeaponView {
    pub name: String,
    pub star_level: u32,
    pub level: u32,
    pub reson_level: Option<u32>,
    pub icon: Option<Image>,
}

/// 单个双列角色练度卡片数据模型。
#[derive(Debug, Clone)]
pub(crate) struct TrainingRowCard {
    pub name: String,
    pub level: u32,
    pub stars: u32,
    pub attribute_id: u32,
    pub chain_count: u32,
    pub echo_score: Option<f64>,
    pub echo_grade: Option<String>,
    pub skills: Vec<TrainingSkillSlot>,
    pub weapon: Option<TrainingWeaponView>,
    pub avatar: Option<Image>,
}

/// 练度卡片预加载媒体资源表。
#[derive(Default)]
pub(crate) struct TrainingMediaMap {
    pub avatars: BTreeMap<u32, Image>,
    pub weapons: BTreeMap<u32, Image>,
    /// 键为 `(role_id, skill_tree_id)`。
    pub skills: BTreeMap<(u32, u32), Image>,
}

/// 练度统计卡片顶层汇总统计。
#[derive(Debug, Clone, Default)]
pub(crate) struct TrainingSummaryStats {
    pub total_score: f64,
    pub limited_five_star: usize,
    pub high_trained: usize,
    pub full_chain_five: usize,
    pub full_chain_four: usize,
    pub five_star: usize,
    pub four_star: usize,
    pub total_roles: usize,
}

/// 练度总览整卡完整输入数据。
#[derive(Debug, Clone)]
pub(crate) struct TrainingOverviewData {
    pub player: PlayerCapsuleInfo,
    pub mode: TrainingCardMode,
    pub layout: TrainingLayout,
    pub stats: TrainingSummaryStats,
    pub uncached_count: usize,
    pub failed_count: usize,
    pub rows: Vec<TrainingRowCard>,
}

/// 从 `TrainingInventory` 组装全量角色的渲染模型（支持默认单列与双列网格）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_training_overview(
    uid: &str,
    account: Option<&TrainingAccount>,
    inventory: &TrainingInventory,
    catalog: &Catalog,
    mode: TrainingCardMode,
    layout: TrainingLayout,
    media: &TrainingMediaMap,
    player_avatar: Option<Image>,
) -> Result<TrainingOverviewData> {
    let counts = inventory.counts();
    let total_score = if inventory.cached_count == 0 {
        0.0
    } else {
        inventory.total().unwrap_or(0.0)
    };

    let rows: Vec<TrainingRowCard> = inventory
        .roles
        .iter()
        .filter(|r| r.checked_at.is_some())
        .map(|role| build_row_card(role, catalog, media))
        .collect();

    let nickname = account
        .and_then(|a| a.name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("漂泊者")
        .to_owned();

    Ok(TrainingOverviewData {
        player: PlayerCapsuleInfo {
            nickname,
            uid: uid.to_owned(),
            region_badge: match &mode {
                TrainingCardMode::PublicGuest { server_label } => server_label.clone(),
                _ => None,
            },
            union_level: account.and_then(|a| a.level),
            world_level: account.and_then(|a| a.world_level),
            avatar: player_avatar,
        },
        mode,
        layout,
        stats: TrainingSummaryStats {
            total_score,
            limited_five_star: counts.limited_five_star,
            high_trained: counts.high_trained,
            full_chain_five: counts.full_chain_five,
            full_chain_four: counts.full_chain_four,
            five_star: counts.five_star,
            four_star: counts.four_star,
            total_roles: counts.cached,
        },
        uncached_count: inventory.uncached_count,
        failed_count: inventory.failed_count,
        rows,
    })
}

fn build_row_card(
    role: &TrainingRole,
    catalog: &Catalog,
    media: &TrainingMediaMap,
) -> TrainingRowCard {
    let Some(detail) = &role.detail else {
        return TrainingRowCard {
            name: role.name.clone(),
            level: 0,
            stars: 5,
            attribute_id: 0,
            chain_count: 0,
            echo_score: role.score,
            echo_grade: role.grade.as_deref().map(str::to_ascii_uppercase),
            skills: Vec::new(),
            weapon: None,
            avatar: media.avatars.get(&role.role_id).cloned(),
        };
    };

    let skills = extract_core_skills(detail, catalog, media);
    let weapon = Some(TrainingWeaponView {
        name: detail.weapon_data.weapon.weapon_name.clone(),
        star_level: detail.weapon_data.weapon.weapon_star_level.clamp(1, 5),
        level: detail.weapon_data.level,
        reson_level: detail.weapon_data.reson_level,
        icon: media
            .weapons
            .get(&detail.weapon_data.weapon.weapon_id)
            .cloned(),
    });

    TrainingRowCard {
        name: role.name.clone(),
        level: detail.level,
        stars: detail.role.star_level.clamp(1, 5),
        attribute_id: detail.role.attribute_id,
        chain_count: u32::from(role.chain().unwrap_or(0)),
        echo_score: role.score,
        echo_grade: role.grade.as_deref().map(str::to_ascii_uppercase),
        skills,
        weapon,
        avatar: media.avatars.get(&role.role_id).cloned(),
    }
}

/// 固定按「普攻 / 共鸣技能 / 共鸣回路 / 共鸣解放 / 变奏技能」顺序提取 5 大核心技能。
fn extract_core_skills(
    detail: &crate::charinfo::model::CharacterDetail,
    catalog: &Catalog,
    media: &TrainingMediaMap,
) -> Vec<TrainingSkillSlot> {
    const CORE_ORDER: [(&str, &str, &str); 5] = [
        ("常态攻击", "普攻", "普"),
        ("共鸣技能", "技能", "技"),
        ("共鸣回路", "回路", "回"),
        ("共鸣解放", "解放", "解"),
        ("变奏技能", "变奏", "变"),
    ];
    let role_id = detail.role.role_id;
    let mut out = Vec::with_capacity(5);
    for (kind, short_label, glyph) in CORE_ORDER {
        if let Some(entry) = detail.skill_list.iter().find(|s| s.skill.kind == kind) {
            let icon = skill_tree_id(catalog, role_id, &entry.skill)
                .and_then(|sid| media.skills.get(&(role_id, sid)).cloned());
            out.push(TrainingSkillSlot {
                short_label,
                glyph,
                level: entry.level,
                icon,
            });
        }
    }
    out
}

/// 渲染并按宿主配置编码新版全量双列练度长图。
pub(crate) fn render_training_overview_with_output(
    data: &TrainingOverviewData,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_training_overview(data)?;
    encode_canvas(canvas, output)
}

/// 渲染 `1200px` 白瓷轻奢全量「角色练度统计」画布（支持默认单列 `ww练度` 与双列 `ww练度双列`）。
pub(crate) fn render_training_overview(data: &TrainingOverviewData) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(4);

    let header_top = 34.0;
    let banner_y = header_top + player_capsule_header_height(CONTENT_W);
    let banner_h = 138.0;
    let section_y = banner_y + banner_h + 28.0;

    let rows_h = if data.rows.is_empty() {
        120.0
    } else {
        match data.layout {
            TrainingLayout::Single => {
                data.rows.len() as f32 * SINGLE_ROW_H
                    + data.rows.len().saturating_sub(1) as f32 * SINGLE_ROW_GAP
            }
            TrainingLayout::Dual => {
                let grid_rows = data.rows.len().div_ceil(2);
                grid_rows as f32 * CARD_H + grid_rows.saturating_sub(1) as f32 * GRID_GAP_Y
            }
        }
    };
    let footer_y = section_y + 76.0 + rows_h + 28.0;
    let total_height = (footer_y + 84.0).ceil() as u32;

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_height, palette.bg_bottom)?;
    draw_atmospheric_background(&mut canvas, &palette);

    // 1. 顶部纯白胶囊玩家信息 + 官方鸣潮 Logo
    let _ = draw_player_capsule_header(
        &mut canvas,
        fonts,
        &palette,
        &data.player,
        MARGIN_X,
        header_top,
        CONTENT_W,
    );

    // 2. 顶部练度总览焦点横条（总练度分 + UP/高练/满链 5 项 KPI）
    draw_training_summary_banner(
        &mut canvas,
        fonts,
        &palette,
        data,
        Rect::new(MARGIN_X, banner_y, CONTENT_W, banner_h),
    );

    // 3. 全量角色练度明细（单列横排 / 双列网格）
    let section_note = format!("共 {} 位 · 按声骸总分排序", data.rows.len());
    let list_y = draw_section_header(
        &mut canvas,
        fonts,
        &palette,
        MARGIN_X,
        section_y,
        CONTENT_W,
        "角色练度明细",
        Some(&section_note),
        None,
        false,
    );

    if data.rows.is_empty() {
        draw_empty_training_notice(&mut canvas, fonts, &palette, list_y);
    } else {
        match data.layout {
            TrainingLayout::Single => {
                for (idx, row) in data.rows.iter().enumerate() {
                    let y = list_y + idx as f32 * (SINGLE_ROW_H + SINGLE_ROW_GAP);
                    draw_single_col_training_row(
                        &mut canvas,
                        fonts,
                        &palette,
                        row,
                        Rect::new(MARGIN_X, y, CONTENT_W, SINGLE_ROW_H),
                    );
                }
            }
            TrainingLayout::Dual => {
                for (idx, row) in data.rows.iter().enumerate() {
                    let col = idx % 2;
                    let r = idx / 2;
                    let x = MARGIN_X + col as f32 * (CARD_W + GRID_GAP_X);
                    let y = list_y + r as f32 * (CARD_H + GRID_GAP_Y);
                    draw_training_card(
                        &mut canvas,
                        fonts,
                        &palette,
                        row,
                        Rect::new(x, y, CARD_W, CARD_H),
                    );
                }
            }
        }
    }

    // 4. 统一 nuono 品牌页脚
    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, footer_y, CONTENT_W);

    Ok(canvas)
}

/// 顶部练度焦点横条的视觉主题配置。
struct TrainingBannerTheme {
    title: &'static str,
    title_color: Color,
    accent_color: Color,
    accent_hex: &'static str,
    wash_start: Color,
    border_color: Color,
    medallion_bg_hex: &'static str,
    pill_label: String,
    pill_bg: Color,
    pill_border: Color,
    pill_dot: Color,
    pill_fg: Color,
    kpi_bg: Color,
    kpi_border: Color,
    kpi_num_color: Color,
    subtitle_prefix: &'static str,
    subtitle_highlight: &'static str,
    subtitle_suffix: &'static str,
}

/// 绘制顶部练度总览焦点横条（第一视觉重点：柔光底纹 + 徽标 + 总练度分与 4 项分布指标）。
fn draw_training_summary_banner(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &TrainingOverviewData,
    rect: Rect,
) {
    let total_shown = data.rows.len();
    let theme = match &data.mode {
        TrainingCardMode::PublicGuest { .. } => TrainingBannerTheme {
            title: "访客可见练度",
            title_color: Color::from_hex(0x125D70),
            accent_color: Color::from_hex(0x1E8CA3),
            accent_hex: "#1E8CA3",
            wash_start: Color::from_hex(0xE4F5F9),
            border_color: Color::from_hex(0x9ECEDB),
            medallion_bg_hex: "#DDF1F6",
            pill_label: format!("官方访客只读 · 共 {total_shown} 位"),
            pill_bg: Color::from_hex(0xE8F5F8),
            pill_border: Color::from_hex(0x98CBD8),
            pill_dot: Color::from_hex(0x1F8DA4),
            pill_fg: Color::from_hex(0x16687A),
            kpi_bg: Color::from_hex(0xEBF7FA),
            kpi_border: Color::from_hex(0xA4D2DF),
            kpi_num_color: Color::from_hex(0x16748A),
            subtitle_prefix: "仅统计对方公开展示角色 · ",
            subtitle_highlight: "≥175分",
            subtitle_suffix: " 计入练度总分",
        },
        TrainingCardMode::NativeMention => TrainingBannerTheme {
            title: "目标缓存练度",
            title_color: Color::from_hex(0x5E3D88),
            accent_color: Color::from_hex(0x8858BE),
            accent_hex: "#8858BE",
            wash_start: Color::from_hex(0xF3ECFA),
            border_color: Color::from_hex(0xCBB4E6),
            medallion_bg_hex: "#EAE0F6",
            pill_label: format!("缓存只读 · 共 {total_shown} 位"),
            pill_bg: Color::from_hex(0xF2EBFA),
            pill_border: Color::from_hex(0xC7B0E2),
            pill_dot: Color::from_hex(0x8250BA),
            pill_fg: Color::from_hex(0x5D358A),
            kpi_bg: Color::from_hex(0xF5EFFB),
            kpi_border: Color::from_hex(0xCDB7E8),
            kpi_num_color: Color::from_hex(0x6D3CA6),
            subtitle_prefix: "仅展示对方已保存面板 · ",
            subtitle_highlight: "≥175分",
            subtitle_suffix: " 计入练度总分",
        },
        TrainingCardMode::Personal { peek } => {
            let (pill_label, pill_bg, pill_border, pill_dot, pill_fg) = if *peek {
                (
                    format!("指定UID只读 · 共 {total_shown} 位"),
                    Color::from_hex(0xF5F1E7),
                    Color::from_hex(0xD8C69F),
                    Color::from_hex(0xB8892E),
                    Color::from_hex(0x7D5B17),
                )
            } else if data.failed_count > 0 || data.uncached_count > 0 {
                (
                    format!(
                        "待补全 {} 位 · 已录 {total_shown} 位",
                        data.uncached_count + data.failed_count
                    ),
                    Color::from_hex(0xFDF3E1),
                    Color::from_hex(0xE4BE80),
                    Color::from_hex(0xCC7B14),
                    Color::from_hex(0x945308),
                )
            } else {
                (
                    format!("全量练度总览 · 共 {total_shown} 位"),
                    Color::from_hex(0xEAF7F0),
                    Color::from_hex(0x9ED4B8),
                    Color::from_hex(0x239A5F),
                    Color::from_hex(0x1B6E44),
                )
            };
            TrainingBannerTheme {
                title: "角色练度统计",
                title_color: palette.text_primary,
                accent_color: Color::from_hex(0xC89328),
                accent_hex: "#C89328",
                wash_start: Color::from_hex(0xFAF2DF),
                border_color: Color::from_hex(0xDEC184),
                medallion_bg_hex: "#F5E7C6",
                pill_label,
                pill_bg,
                pill_border,
                pill_dot,
                pill_fg,
                kpi_bg: Color::from_hex(0xFBF5E6),
                kpi_border: Color::from_hex(0xDFC48A),
                kpi_num_color: Color::from_hex(0xB67F18),
                subtitle_prefix: "≥175 分计入总分 · 发送 ",
                subtitle_highlight: "ww刷新全部面板",
                subtitle_suffix: " 同步装备",
            }
        }
    };

    // 1. 柔光底座 + 原生离屏画布渐变底纹、同心声波细环与左侧 7px 状态彩条
    draw_glass_panel(canvas, rect, 18.0, palette, true);
    let bw = rect.width.round() as u32;
    let bh = rect.height.round() as u32;
    if let Ok(mut bg) = Canvas::new(bw, bh, Color::WHITE) {
        let grad =
            LinearGradient::horizontal(0.0, rect.width * 0.56, theme.wash_start, Color::WHITE);
        bg.fill_linear_gradient(
            Rect::new(0.0, 0.0, rect.width, rect.height),
            Radius::ZERO,
            &grad,
        );
        let ring_cy = rect.height / 2.0;
        bg.stroke_circle(
            56.0,
            ring_cy,
            64.0,
            Stroke::new(1.2, theme.accent_color.with_alpha(30)),
        );
        bg.stroke_circle(
            56.0,
            ring_cy,
            96.0,
            Stroke::new(1.0, theme.accent_color.with_alpha(18)),
        );
        bg.fill_rounded_rect(
            Rect::new(0.0, 0.0, 7.0, rect.height),
            Radius::ZERO,
            theme.accent_color,
        );
        bg.round_corners(Radius::uniform(18.0));
        let bg_img = bg.into_image();
        canvas.paste(&bg_img, rect.x.round() as i32, rect.y.round() as i32);
    }
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(18.0),
        Stroke::new(1.5, theme.border_color),
    );

    // 2. 左侧 58×58 练度成长阶梯圆章
    draw_training_medallion(
        canvas,
        rect.x + 54.0,
        rect.y + rect.height / 2.0,
        theme.accent_hex,
        theme.medallion_bg_hex,
    );

    // 3. 中部主标题 + 模式胶囊 + 说明行
    let text_x = rect.x + 98.0;
    let title_metrics = canvas.draw_text_fast(
        fonts,
        theme.title,
        text_x,
        rect.y + 26.0,
        &TextStyle::new(33.0, theme.title_color).weight(FontWeight::Bold),
    );

    let pill_x = text_x + title_metrics.width + 14.0;
    let pill_y = rect.y + 31.0;
    let pill_h = 30.0;
    let pill_text_w: f32 = theme
        .pill_label
        .chars()
        .map(|c| {
            if c.is_ascii() || c == '·' || c == '/' {
                8.0
            } else {
                15.0
            }
        })
        .sum();
    let pill_w = (pill_text_w + 28.0).max(122.0);
    canvas.fill_rounded_rect(
        Rect::new(pill_x, pill_y, pill_w, pill_h),
        Radius::uniform(15.0),
        theme.pill_bg,
    );
    canvas.stroke_rounded_rect(
        Rect::new(pill_x, pill_y, pill_w, pill_h),
        Radius::uniform(15.0),
        Stroke::new(1.1, theme.pill_border),
    );
    canvas.fill_circle(pill_x + 13.5, pill_y + pill_h / 2.0, 4.0, theme.pill_dot);
    canvas.draw_text_fast(
        fonts,
        &theme.pill_label,
        pill_x + 23.0,
        pill_y + pill_h / 2.0,
        &TextStyle::new(15.0, theme.pill_fg)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );

    let hint_y = rect.y + 87.0;
    let m1 = canvas.draw_text_fast(
        fonts,
        theme.subtitle_prefix,
        text_x,
        hint_y,
        &TextStyle::new(18.0, palette.text_muted),
    );
    let m2 = canvas.draw_text_fast(
        fonts,
        theme.subtitle_highlight,
        text_x + m1.width,
        hint_y,
        &TextStyle::new(18.0, theme.kpi_num_color).weight(FontWeight::Bold),
    );
    canvas.draw_text_fast(
        fonts,
        theme.subtitle_suffix,
        text_x + m1.width + m2.width,
        hint_y,
        &TextStyle::new(18.0, palette.text_muted),
    );

    // 4. 右侧 5 项练度 KPI：主焦点「练度总分」卡 + 4 项分母分布指标
    let focus_w = 160.0;
    let sec_w = 94.0;
    let focus_x = rect.x + rect.width - focus_w - sec_w * 4.0 - 20.0;
    let focus_rect = Rect::new(focus_x, rect.y + 20.0, focus_w, rect.height - 40.0);
    canvas.fill_rounded_rect(focus_rect, Radius::uniform(13.0), theme.kpi_bg);
    canvas.stroke_rounded_rect(
        focus_rect,
        Radius::uniform(13.0),
        Stroke::new(1.3, theme.kpi_border),
    );
    let focus_cx = focus_rect.x + focus_rect.width / 2.0;
    canvas.draw_text_fast(
        fonts,
        "练度总分",
        focus_cx,
        focus_rect.y + 12.0,
        &TextStyle::new(16.0, theme.title_color)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::CenterTop),
    );
    let total_text = if data.stats.total_roles == 0 {
        "--".to_owned()
    } else {
        format!("{:.1}", data.stats.total_score)
    };
    canvas.draw_text_fast(
        fonts,
        &total_text,
        focus_cx,
        focus_rect.y + 41.0,
        &TextStyle::new(35.0, theme.kpi_num_color)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::CenterTop),
    );

    struct RatioKpi {
        label: &'static str,
        num: usize,
        den: usize,
        color: Color,
    }
    let ratio_kpis = [
        RatioKpi {
            label: "UP角色",
            num: data.stats.limited_five_star,
            den: data.stats.total_roles,
            color: palette.text_primary,
        },
        RatioKpi {
            label: "高练角色",
            num: data.stats.high_trained,
            den: data.stats.total_roles,
            color: palette.gold_bright,
        },
        RatioKpi {
            label: "满链5★",
            num: data.stats.full_chain_five,
            den: data.stats.five_star,
            color: Color::from_hex(0xB8392E),
        },
        RatioKpi {
            label: "满链4★",
            num: data.stats.full_chain_four,
            den: data.stats.four_star,
            color: Color::from_hex(0x7844B4),
        },
    ];

    let sec_start_x = focus_x + focus_w + 8.0;
    for (idx, item) in ratio_kpis.iter().enumerate() {
        let col_x = sec_start_x + idx as f32 * sec_w;
        if idx > 0 {
            canvas.stroke_line(
                Point::new(col_x, rect.y + 32.0),
                Point::new(col_x, rect.y + rect.height - 32.0),
                Stroke::new(1.0, Color::rgba(184, 146, 82, 50)),
            );
        }
        let cx = col_x + sec_w / 2.0;
        canvas.draw_text_fast(
            fonts,
            item.label,
            cx,
            rect.y + 33.0,
            &TextStyle::new(16.0, palette.text_muted).anchor(TextAnchor::CenterTop),
        );
        let num_str = item.num.to_string();
        let den_str = format!("/{}", item.den);
        let num_w = num_str.len() as f32 * 17.0;
        let den_w = den_str.len() as f32 * 9.8;
        let start_x = cx - (num_w + den_w) / 2.0;
        let m_num = canvas.draw_text_fast(
            fonts,
            &num_str,
            start_x,
            rect.y + 65.0,
            &TextStyle::new(29.0, item.color)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold),
        );
        canvas.draw_text_fast(
            fonts,
            &den_str,
            start_x + m_num.width + 1.5,
            rect.y + 75.5,
            &TextStyle::new(16.5, palette.text_muted)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::SemiBold),
        );
    }
}

/// 在顶部焦点横条左侧绘制 58×58 练度成长阶梯圆章。
fn draw_training_medallion(canvas: &mut Canvas, cx: f32, cy: f32, accent_hex: &str, bg_hex: &str) {
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 58 58" width="58" height="58">
  <circle cx="29" cy="29" r="27" fill="{bg_hex}"/>
  <circle cx="29" cy="29" r="27" fill="none" stroke="{accent_hex}" stroke-opacity="0.34" stroke-width="1.6"/>
  <circle cx="29" cy="29" r="23.5" fill="none" stroke="#FFFFFF" stroke-opacity="0.78" stroke-width="1.1"/>
  <rect x="16.5" y="31" width="6.2" height="10" rx="2" fill="{accent_hex}" fill-opacity="0.58"/>
  <rect x="25.9" y="24" width="6.2" height="17" rx="2" fill="{accent_hex}" fill-opacity="0.82"/>
  <rect x="35.3" y="17" width="6.2" height="24" rx="2" fill="{accent_hex}"/>
</svg>"##
    );
    if let Ok(icon) = SvgIcon::from_viewbox_padded(svg.as_bytes(), 58, 58, 0.0) {
        canvas.paste_svg(
            &icon,
            (cx - 29.0).round() as i32,
            (cy - 29.0).round() as i32,
        );
    }
}

/// 绘制单张 `562 × 194` 双列角色练度卡（上层头像链+身份+大号声骸总评，下层大号五核心技能+武器精炼）。
fn draw_training_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    row: &TrainingRowCard,
    rect: Rect,
) {
    let is_high = row.echo_score.is_some_and(|s| s >= 175.0);
    draw_glass_panel(canvas, rect, 14.0, palette, is_high);

    // 1. 上层左：圆形头像（5★ 鎏金环 / 4★ 曜紫环）+ 右侧 6 段弧形共鸣链刻度
    let upper_mid_y = rect.y + 47.0;
    let avatar_cx = rect.x + 48.0;
    let avatar_cy = upper_mid_y;
    let avatar_r = 35.0_f32;
    let avatar_d = (avatar_r * 2.0).round() as u32;
    let (ring_color, bg_top, bg_bot) = if row.stars >= 5 {
        (
            Color::from_hex(0xD2A74E),
            Color::from_hex(0xFCF8EE),
            Color::from_hex(0xEFE1C2),
        )
    } else {
        (
            Color::from_hex(0x9A68C8),
            Color::from_hex(0xF6F2FA),
            Color::from_hex(0xE2D5F0),
        )
    };

    if let Ok(mut circle_box) = Canvas::new(avatar_d, avatar_d, bg_top) {
        let bg_grad = LinearGradient::vertical(0.0, avatar_d as f32, bg_top, bg_bot);
        circle_box.fill_linear_gradient(
            Rect::new(0.0, 0.0, avatar_d as f32, avatar_d as f32),
            Radius::ZERO,
            &bg_grad,
        );
        if let Some(avatar) = &row.avatar {
            if let Ok(fitted) =
                avatar.resize_fit(avatar_d, avatar_d, FitMode::Cover, ResizeFilter::Lanczos3)
            {
                circle_box.paste(&fitted, 0, 0);
            }
        } else {
            let initial: String = row.name.chars().take(1).collect();
            circle_box.draw_text_fast(
                fonts,
                &initial,
                avatar_r,
                avatar_r,
                &TextStyle::new(27.0, Color::rgba(140, 120, 86, 135))
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }
        circle_box.round_corners(Radius::uniform(avatar_r));
        let circle_img = circle_box.into_image();
        canvas.paste(
            &circle_img,
            (avatar_cx - avatar_r).round() as i32,
            (avatar_cy - avatar_r).round() as i32,
        );
    }
    canvas.stroke_circle(avatar_cx, avatar_cy, avatar_r, Stroke::new(1.8, ring_color));
    canvas.stroke_circle(
        avatar_cx,
        avatar_cy,
        avatar_r - 1.7,
        Stroke::new(0.9, Color::rgba(255, 255, 255, 190)),
    );
    draw_chain_arc_gauge(
        canvas,
        avatar_cx,
        avatar_cy,
        avatar_r + 6.5,
        3.4,
        row.chain_count,
    );

    // 2. 上层中：高清无框属性标 + 角色名 + 等级与共鸣链胶囊
    let info_x = rect.x + 100.0;
    let name_y = rect.y + 32.0;
    let mut name_x = info_x;
    if let Some(elem) = element_badge_image(row.attribute_id)
        && let Ok(resized) = elem.resize_fit(24, 24, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(
            &resized,
            info_x.round() as i32,
            (name_y - resized.height() as f32 / 2.0).round() as i32,
        );
        name_x = info_x + 28.0;
    }
    canvas.draw_text_fast(
        fonts,
        &row.name,
        name_x,
        name_y,
        &TextStyle::new(24.0, palette.text_primary)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter)
            .max_width(rect.x + 286.0 - name_x)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    let sub_y = rect.y + 66.0;
    let lv_rect = Rect::new(info_x, sub_y - 12.5, 64.0, 25.0);
    canvas.fill_rounded_rect(lv_rect, Radius::uniform(6.5), Color::from_hex(0xF3F0E8));
    canvas.stroke_rounded_rect(
        lv_rect,
        Radius::uniform(6.5),
        Stroke::new(0.9, Color::from_hex(0xDDD5C4)),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("Lv.{}", row.level),
        lv_rect.x + lv_rect.width / 2.0,
        sub_y,
        &TextStyle::new(14.5, Color::from_hex(0x5E5A50))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );

    let (chain_text, ch_bg, ch_border, ch_fg) = if row.chain_count >= 6 {
        (
            "满链".to_owned(),
            Color::from_hex(0xCE901E),
            Color::from_hex(0xB87A10),
            Color::WHITE,
        )
    } else if row.chain_count > 0 {
        (
            format!("{}链", row.chain_count),
            Color::from_hex(0xFBF4E3),
            Color::from_hex(0xDFC186),
            Color::from_hex(0x9A6914),
        )
    } else {
        (
            "0链".to_owned(),
            Color::from_hex(0xF5F3EE),
            Color::from_hex(0xE0DCD2),
            Color::from_hex(0x88847B),
        )
    };
    let ch_rect = Rect::new(info_x + 72.0, sub_y - 12.5, 52.0, 25.0);
    canvas.fill_rounded_rect(ch_rect, Radius::uniform(6.5), ch_bg);
    canvas.stroke_rounded_rect(ch_rect, Radius::uniform(6.5), Stroke::new(0.9, ch_border));
    canvas.draw_text_fast(
        fonts,
        &chain_text,
        ch_rect.x + ch_rect.width / 2.0,
        sub_y,
        &TextStyle::new(14.0, ch_fg)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );

    // 3. 上层右：放大版评级徽章 + 直出大号声骸总分（去掉重复小字标签）
    canvas.stroke_line(
        Point::new(rect.x + 292.0, rect.y + 15.0),
        Point::new(rect.x + 292.0, rect.y + 79.0),
        Stroke::new(1.0, Color::rgba(184, 146, 82, 46)),
    );
    if let (Some(score), Some(grade)) = (row.echo_score, row.echo_grade.as_deref()) {
        let (_, _, score_color) = grade_palette(grade, palette);
        draw_grade_medallion(
            canvas,
            fonts,
            palette,
            rect.x + 350.0,
            upper_mid_y,
            37.0,
            grade,
        );
        canvas.draw_text_fast(
            fonts,
            &format!("{score:.2}"),
            rect.x + 402.0,
            upper_mid_y,
            &TextStyle::new(36.0, score_color)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
    } else {
        canvas.draw_text_fast(
            fonts,
            "暂未评分",
            rect.x + 427.0,
            upper_mid_y,
            &TextStyle::new(18.0, palette.text_muted)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::Center),
        );
    }

    // 上下层香槟金发丝分隔线
    canvas.stroke_line(
        Point::new(rect.x + 14.0, rect.y + 94.0),
        Point::new(rect.x + rect.width - 14.0, rect.y + 94.0),
        Stroke::new(1.0, Color::rgba(184, 146, 82, 42)),
    );

    // 4. 下层左：大号 5 大核心技能横排
    let skills_start_x = rect.x + 10.0;
    let slot_w = 62.0;
    if row.skills.is_empty() {
        canvas.draw_text_fast(
            fonts,
            "暂无核心技能数据",
            skills_start_x + slot_w * 2.5,
            rect.y + 144.0,
            &TextStyle::new(15.0, palette.text_muted).anchor(TextAnchor::Center),
        );
    } else {
        for (idx, skill) in row.skills.iter().take(5).enumerate() {
            let sx = skills_start_x + idx as f32 * slot_w + slot_w / 2.0;
            draw_skill_badge(
                canvas,
                fonts,
                palette,
                sx,
                rect.y + 96.0,
                skill,
                &SkillBadgeMetrics::DUAL,
            );
        }
    }

    // 下层中分隔线
    canvas.stroke_line(
        Point::new(rect.x + 328.0, rect.y + 106.0),
        Point::new(rect.x + 328.0, rect.y + rect.height - 12.0),
        Stroke::new(1.0, Color::rgba(184, 146, 82, 46)),
    );

    // 5. 下层右：正方圆角武器图标 + 右侧 5 段竖向精炼刻度 + 武器名与等级
    if let Some(weapon) = &row.weapon {
        draw_weapon_block(
            canvas,
            fonts,
            palette,
            rect.x + 338.0,
            rect.y + 95.0,
            rect.height - 96.0,
            rect.x + rect.width - 12.0,
            weapon,
            &WeaponBlockMetrics::DUAL,
        );
    } else {
        canvas.draw_text_fast(
            fonts,
            "未装备武器",
            rect.x + 445.0,
            rect.y + 144.0,
            &TextStyle::new(15.5, palette.text_muted).anchor(TextAnchor::Center),
        );
    }
}

/// 绘制单个核心技能圆章 + 分级等级胶囊 + 清晰技能短名。
fn draw_skill_badge(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    cx: f32,
    band_y: f32,
    skill: &TrainingSkillSlot,
    m: &SkillBadgeMetrics,
) {
    let icon_cy = band_y + m.icon_cy_offset;

    canvas.fill_circle(cx, icon_cy, m.icon_r, Color::from_hex(0x252D3A));
    let ring_color = if skill.level >= 10 {
        Color::from_hex(0xD89B26)
    } else if skill.level >= 8 {
        Color::from_hex(0x8D66C6)
    } else {
        Color::rgba(184, 174, 152, 135)
    };
    canvas.stroke_circle(
        cx,
        icon_cy,
        m.icon_r,
        Stroke::new(if skill.level >= 10 { 2.2 } else { 1.4 }, ring_color),
    );

    if let Some(img) = &skill.icon
        && let Ok(resized) = img.resize_fit(
            m.icon_px,
            m.icon_px,
            FitMode::Contain,
            ResizeFilter::Lanczos3,
        )
    {
        canvas.paste(
            &resized,
            (cx - resized.width() as f32 / 2.0).round() as i32,
            (icon_cy - resized.height() as f32 / 2.0).round() as i32,
        );
    } else {
        canvas.draw_text_fast(
            fonts,
            skill.glyph,
            cx,
            icon_cy,
            &TextStyle::new(m.glyph_font, Color::rgba(244, 240, 230, 235))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }

    let (pill_bg, pill_border, pill_fg) = if skill.level >= 10 {
        (
            Color::from_hex(0xCE901E),
            Color::from_hex(0xB87A10),
            Color::WHITE,
        )
    } else if skill.level >= 8 {
        (
            Color::from_hex(0xF1E9FA),
            Color::from_hex(0xC6A9E8),
            Color::from_hex(0x6D39AE),
        )
    } else if skill.level >= 6 {
        (
            Color::from_hex(0xE8F6F1),
            Color::from_hex(0xA4D6C4),
            Color::from_hex(0x1D7757),
        )
    } else {
        (
            Color::from_hex(0xF3F1EC),
            Color::from_hex(0xDCD8CE),
            Color::from_hex(0x706D66),
        )
    };
    let pill = Rect::new(
        cx - m.pill_w / 2.0,
        band_y + m.pill_y_offset,
        m.pill_w,
        m.pill_h,
    );
    canvas.fill_rounded_rect(pill, Radius::uniform(m.pill_h / 2.0), pill_bg);
    canvas.stroke_rounded_rect(
        pill,
        Radius::uniform(m.pill_h / 2.0),
        Stroke::new(1.0, pill_border),
    );
    canvas.draw_text_fast(
        fonts,
        &skill.level.to_string(),
        cx,
        pill.y + pill.height / 2.0,
        &TextStyle::new(m.level_font, pill_fg)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );

    canvas.draw_text_fast(
        fonts,
        skill.short_label,
        cx,
        band_y + m.label_y_offset,
        &TextStyle::new(m.label_font, palette.text_secondary.with_alpha(235))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::Center),
    );
}

/// 绘制装备武器块（正方圆角星级武器框 + 右侧 5 段竖向精炼刻度 + 武器名与等级）。
#[allow(clippy::too_many_arguments)]
fn draw_weapon_block(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    start_x: f32,
    band_y: f32,
    band_h: f32,
    right_edge: f32,
    weapon: &TrainingWeaponView,
    m: &WeaponBlockMetrics,
) {
    let box_rect = Rect::new(
        start_x,
        band_y + (band_h - m.box_size) / 2.0,
        m.box_size,
        m.box_size,
    );
    let (bg_top, bg_bot, border_color) = match weapon.star_level {
        5 => (
            Color::from_hex(0xFCF7EA),
            Color::from_hex(0xEDD8AE),
            Color::from_hex(0xD3A64E),
        ),
        4 => (
            Color::from_hex(0xF6F0FA),
            Color::from_hex(0xDFCCF0),
            Color::from_hex(0x9C6EC8),
        ),
        _ => (
            Color::from_hex(0xEFF6FC),
            Color::from_hex(0xCFE2F3),
            Color::from_hex(0x5E98CC),
        ),
    };

    let grad = LinearGradient::vertical(box_rect.y, box_rect.y + m.box_size, bg_top, bg_bot);
    canvas.fill_linear_gradient(box_rect, Radius::uniform(m.radius), &grad);
    if let Some(icon) = &weapon.icon
        && let Ok(resized) = icon.resize_fit(
            m.icon_px,
            m.icon_px,
            FitMode::Contain,
            ResizeFilter::Lanczos3,
        )
    {
        canvas.paste(
            &resized,
            (box_rect.x + (m.box_size - resized.width() as f32) / 2.0).round() as i32,
            (box_rect.y + (m.box_size - resized.height() as f32) / 2.0).round() as i32,
        );
    } else {
        let initial: String = weapon.name.chars().take(1).collect();
        canvas.draw_text_fast(
            fonts,
            &initial,
            box_rect.x + m.box_size / 2.0,
            box_rect.y + m.box_size / 2.0,
            &TextStyle::new(m.initial_font, Color::rgba(140, 120, 86, 130))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }
    canvas.stroke_rounded_rect(
        box_rect,
        Radius::uniform(m.radius),
        Stroke::new(1.5, border_color),
    );
    canvas.stroke_rounded_rect(
        Rect::new(
            box_rect.x + 1.4,
            box_rect.y + 1.4,
            m.box_size - 2.8,
            m.box_size - 2.8,
        ),
        Radius::uniform(m.radius - 1.2),
        Stroke::new(0.8, Color::rgba(255, 255, 255, 185)),
    );

    // 方框右侧 5 段竖向精炼刻度（与圆角方块自然齐高）
    let gauge_x = box_rect.x + m.box_size + m.gauge_gap;
    draw_vertical_refinement_gauge(
        canvas,
        gauge_x,
        box_rect.y + 3.0,
        m.box_size - 6.0,
        weapon.reson_level.unwrap_or(1),
    );

    let text_x = gauge_x + m.text_gap;
    let top_y = box_rect.y + m.name_y_offset;
    canvas.draw_text_fast(
        fonts,
        &weapon.name,
        text_x,
        top_y,
        &TextStyle::new(m.name_font, palette.text_primary)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter)
            .max_width((right_edge - text_x).max(88.0))
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    let bot_y = box_rect.y + m.pills_y_offset;
    let lv_pill = Rect::new(text_x, bot_y - m.pill_h / 2.0, m.lv_pill_w, m.pill_h);
    canvas.fill_rounded_rect(lv_pill, Radius::uniform(6.5), Color::from_hex(0xF3F0E8));
    canvas.stroke_rounded_rect(
        lv_pill,
        Radius::uniform(6.5),
        Stroke::new(0.9, Color::from_hex(0xDDD5C4)),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("Lv.{}", weapon.level),
        lv_pill.x + lv_pill.width / 2.0,
        bot_y,
        &TextStyle::new(m.lv_font, Color::from_hex(0x5E5A50))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );

    if let Some(rank) = weapon.reson_level {
        let (r_bg, r_border, r_fg) = if rank >= 5 {
            (
                Color::from_hex(0xCE901E),
                Color::from_hex(0xB87A10),
                Color::WHITE,
            )
        } else if rank >= 2 {
            (
                Color::from_hex(0xFBF4E3),
                Color::from_hex(0xDFC186),
                Color::from_hex(0x9A6914),
            )
        } else {
            (
                Color::from_hex(0xF5F3EE),
                Color::from_hex(0xE0DCD2),
                Color::from_hex(0x7C776D),
            )
        };
        let rank_pill = Rect::new(
            text_x + m.lv_pill_w + m.rank_gap,
            bot_y - m.pill_h / 2.0,
            m.rank_pill_w,
            m.pill_h,
        );
        canvas.fill_rounded_rect(rank_pill, Radius::uniform(6.5), r_bg);
        canvas.stroke_rounded_rect(rank_pill, Radius::uniform(6.5), Stroke::new(0.9, r_border));
        canvas.draw_text_fast(
            fonts,
            &format!("精{rank}"),
            rank_pill.x + rank_pill.width / 2.0,
            bot_y,
            &TextStyle::new(m.rank_font, r_fg)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }
}

/// 绘制默认单列 `1140 × 128` 横排角色练度卡（满铺大字高清晰版：大头像链 + 直出大总评 + 大号五技能 + 大武器精炼）。
fn draw_single_col_training_row(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    row: &TrainingRowCard,
    rect: Rect,
) {
    let is_high = row.echo_score.is_some_and(|s| s >= 175.0);
    draw_glass_panel(canvas, rect, 14.0, palette, is_high);

    let mid_y = rect.y + rect.height / 2.0;

    // 1. 大号头像（84×84）+ 6 段加粗弧形共鸣链刻度
    let avatar_cx = rect.x + 54.0;
    let avatar_r = 42.0_f32;
    let avatar_d = (avatar_r * 2.0).round() as u32;
    let (ring_color, bg_top, bg_bot) = if row.stars >= 5 {
        (
            Color::from_hex(0xD2A74E),
            Color::from_hex(0xFCF8EE),
            Color::from_hex(0xEFE1C2),
        )
    } else {
        (
            Color::from_hex(0x9A68C8),
            Color::from_hex(0xF6F2FA),
            Color::from_hex(0xE2D5F0),
        )
    };
    if let Ok(mut circle_box) = Canvas::new(avatar_d, avatar_d, bg_top) {
        let bg_grad = LinearGradient::vertical(0.0, avatar_d as f32, bg_top, bg_bot);
        circle_box.fill_linear_gradient(
            Rect::new(0.0, 0.0, avatar_d as f32, avatar_d as f32),
            Radius::ZERO,
            &bg_grad,
        );
        if let Some(avatar) = &row.avatar
            && let Ok(fitted) =
                avatar.resize_fit(avatar_d, avatar_d, FitMode::Cover, ResizeFilter::Lanczos3)
        {
            circle_box.paste(&fitted, 0, 0);
        } else {
            let initial: String = row.name.chars().take(1).collect();
            circle_box.draw_text_fast(
                fonts,
                &initial,
                avatar_r,
                avatar_r,
                &TextStyle::new(32.0, Color::rgba(140, 120, 86, 135))
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }
        circle_box.round_corners(Radius::uniform(avatar_r));
        let circle_img = circle_box.into_image();
        canvas.paste(
            &circle_img,
            (avatar_cx - avatar_r).round() as i32,
            (mid_y - avatar_r).round() as i32,
        );
    }
    canvas.stroke_circle(avatar_cx, mid_y, avatar_r, Stroke::new(2.0, ring_color));
    canvas.stroke_circle(
        avatar_cx,
        mid_y,
        avatar_r - 1.8,
        Stroke::new(0.9, Color::rgba(255, 255, 255, 190)),
    );
    draw_chain_arc_gauge(
        canvas,
        avatar_cx,
        mid_y,
        avatar_r + 6.5,
        3.8,
        row.chain_count,
    );

    // 身份文字：无框属性标 + 大号角色名 + 大号 Lv 与链数胶囊
    let info_x = rect.x + 112.0;
    let name_y = rect.y + 42.0;
    let mut name_x = info_x;
    if let Some(elem) = element_badge_image(row.attribute_id)
        && let Ok(resized) = elem.resize_fit(26, 26, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(
            &resized,
            info_x.round() as i32,
            (name_y - resized.height() as f32 / 2.0).round() as i32,
        );
        name_x = info_x + 30.0;
    }
    canvas.draw_text_fast(
        fonts,
        &row.name,
        name_x,
        name_y,
        &TextStyle::new(26.0, palette.text_primary)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter)
            .max_width(rect.x + 284.0 - name_x)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    let sub_y = rect.y + 85.0;
    let lv_rect = Rect::new(info_x, sub_y - 14.0, 72.0, 28.0);
    canvas.fill_rounded_rect(lv_rect, Radius::uniform(7.0), Color::from_hex(0xF3F0E8));
    canvas.stroke_rounded_rect(
        lv_rect,
        Radius::uniform(7.0),
        Stroke::new(0.95, Color::from_hex(0xDDD5C4)),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("Lv.{}", row.level),
        lv_rect.x + lv_rect.width / 2.0,
        sub_y,
        &TextStyle::new(16.5, Color::from_hex(0x5E5A50))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    let (chain_text, ch_bg, ch_border, ch_fg) = if row.chain_count >= 6 {
        (
            "满链".to_owned(),
            Color::from_hex(0xCE901E),
            Color::from_hex(0xB87A10),
            Color::WHITE,
        )
    } else if row.chain_count > 0 {
        (
            format!("{}链", row.chain_count),
            Color::from_hex(0xFBF4E3),
            Color::from_hex(0xDFC186),
            Color::from_hex(0x9A6914),
        )
    } else {
        (
            "0链".to_owned(),
            Color::from_hex(0xF5F3EE),
            Color::from_hex(0xE0DCD2),
            Color::from_hex(0x88847B),
        )
    };
    let ch_rect = Rect::new(info_x + 80.0, sub_y - 14.0, 58.0, 28.0);
    canvas.fill_rounded_rect(ch_rect, Radius::uniform(7.0), ch_bg);
    canvas.stroke_rounded_rect(ch_rect, Radius::uniform(7.0), Stroke::new(0.95, ch_border));
    canvas.draw_text_fast(
        fonts,
        &chain_text,
        ch_rect.x + ch_rect.width / 2.0,
        sub_y,
        &TextStyle::new(16.0, ch_fg)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );

    // 分隔线 1
    canvas.stroke_line(
        Point::new(rect.x + 290.0, rect.y + 18.0),
        Point::new(rect.x + 290.0, rect.y + rect.height - 18.0),
        Stroke::new(1.0, Color::rgba(184, 146, 82, 46)),
    );

    // 2. 大号声波棱镜总评徽章 + 直出超大 Saira 总分（精简重复小字标签）
    if let (Some(score), Some(grade)) = (row.echo_score, row.echo_grade.as_deref()) {
        let (_, _, score_color) = grade_palette(grade, palette);
        draw_grade_medallion(canvas, fonts, palette, rect.x + 342.0, mid_y, 41.0, grade);
        canvas.draw_text_fast(
            fonts,
            &format!("{score:.2}"),
            rect.x + 394.0,
            mid_y,
            &TextStyle::new(38.0, score_color)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
    } else {
        canvas.draw_text_fast(
            fonts,
            "暂未评分",
            rect.x + 409.0,
            mid_y,
            &TextStyle::new(20.0, palette.text_muted)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::Center),
        );
    }

    // 分隔线 2
    canvas.stroke_line(
        Point::new(rect.x + 528.0, rect.y + 18.0),
        Point::new(rect.x + 528.0, rect.y + rect.height - 18.0),
        Stroke::new(1.0, Color::rgba(184, 146, 82, 46)),
    );

    // 3. 超大五大核心技能
    let skills_start_x = rect.x + 536.0;
    let slot_w = 67.6;
    if row.skills.is_empty() {
        canvas.draw_text_fast(
            fonts,
            "暂无核心技能数据",
            skills_start_x + slot_w * 2.5,
            mid_y,
            &TextStyle::new(16.0, palette.text_muted).anchor(TextAnchor::Center),
        );
    } else {
        for (idx, skill) in row.skills.iter().take(5).enumerate() {
            let sx = skills_start_x + idx as f32 * slot_w + slot_w / 2.0;
            draw_skill_badge(
                canvas,
                fonts,
                palette,
                sx,
                rect.y,
                skill,
                &SkillBadgeMetrics::SINGLE,
            );
        }
    }

    // 分隔线 3
    canvas.stroke_line(
        Point::new(rect.x + 882.0, rect.y + 18.0),
        Point::new(rect.x + 882.0, rect.y + rect.height - 18.0),
        Stroke::new(1.0, Color::rgba(184, 146, 82, 46)),
    );

    // 4. 大号正方圆角武器（76×76）+ 5 段竖向精炼刻度 + 大号武器名与等级
    if let Some(weapon) = &row.weapon {
        draw_weapon_block(
            canvas,
            fonts,
            palette,
            rect.x + 894.0,
            rect.y + 8.0,
            rect.height - 16.0,
            rect.x + rect.width - 12.0,
            weapon,
            &WeaponBlockMetrics::SINGLE,
        );
    } else {
        canvas.draw_text_fast(
            fonts,
            "未装备武器",
            rect.x + 1010.0,
            mid_y,
            &TextStyle::new(17.0, palette.text_muted).anchor(TextAnchor::Center),
        );
    }
}

fn draw_empty_training_notice(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    y: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, 112.0);
    draw_glass_panel(canvas, rect, 14.0, palette, false);
    canvas.draw_text_fast(
        fonts,
        "当前尚无已保存的角色面板，请先发送 ww刷新全部面板 后再查看练度统计",
        rect.x + rect.width / 2.0,
        rect.y + rect.height / 2.0,
        &TextStyle::new(21.0, palette.text_muted).anchor(TextAnchor::Center),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn load_optional_image(path: impl AsRef<Path>) -> Option<Image> {
        let bytes = std::fs::read(path).ok()?;
        Image::decode(&bytes).ok()
    }

    #[test]
    fn render_training_overview_preview() -> Result<()> {
        let gsuid_res =
            Path::new("/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource");
        let kit_assets = Path::new("/Users/nuono/nuonobot/ww-panel-arc-orbit-kit/assets");
        let catalog = Catalog::bundled()?;

        let load_avatar = |id: u32| -> Option<Image> {
            load_optional_image(gsuid_res.join(format!("waves_avatar/role_head_{id}.png")))
        };
        let load_weapon = |id: u32| -> Option<Image> {
            load_optional_image(gsuid_res.join(format!("waves_weapon/weapon_{id}.png")))
        };
        let load_core_skills = |role_id: u32, levels: [u32; 5]| -> Vec<TrainingSkillSlot> {
            const CORE_ORDER: [(&str, &str, &str); 5] = [
                ("常态攻击", "普攻", "普"),
                ("共鸣技能", "技能", "技"),
                ("共鸣回路", "回路", "回"),
                ("共鸣解放", "解放", "解"),
                ("变奏技能", "变奏", "变"),
            ];
            let entry = catalog.entry("characters", &role_id.to_string());
            CORE_ORDER
                .iter()
                .enumerate()
                .map(|(idx, &(kind, short_label, glyph))| {
                    let icon = entry
                        .and_then(|e| e.data["skillTree"].as_object())
                        .and_then(|tree| {
                            tree.values().find_map(|node| {
                                let sk = &node["skill"];
                                (sk["type"].as_str() == Some(kind))
                                    .then(|| sk["name"].as_str())
                                    .flatten()
                            })
                        })
                        .and_then(|skill_name| {
                            load_optional_image(gsuid_res.join(format!(
                                "role_detail/skill/{role_id}/skill_{skill_name}.png"
                            )))
                        });
                    TrainingSkillSlot {
                        short_label,
                        glyph,
                        level: levels[idx],
                        icon,
                    }
                })
                .collect()
        };

        let sample_grade = |score: f64| -> &'static str {
            if score >= 250.0 {
                "ACE"
            } else if score >= 210.0 {
                "SSS"
            } else if score >= 195.0 {
                "SS"
            } else if score >= 175.0 {
                "S"
            } else if score >= 150.0 {
                "A"
            } else if score >= 120.0 {
                "B"
            } else {
                "C"
            }
        };

        struct SampleTraining {
            role_id: u32,
            level: u32,
            chain: u32,
            score: Option<f64>,
            skills: [u32; 5],
            weapon_id: u32,
            weapon_name: &'static str,
            weapon_star: u32,
            weapon_lv: u32,
            weapon_rank: u32,
        }

        let samples = [
            SampleTraining {
                role_id: 1409, // 卡提希娅
                level: 90,
                chain: 3,
                score: Some(250.00),
                skills: [10, 10, 10, 10, 8],
                weapon_id: 21020056,
                weapon_name: "不屈命定之冠",
                weapon_star: 5,
                weapon_lv: 90,
                weapon_rank: 1,
            },
            SampleTraining {
                role_id: 1603, // 椿
                level: 90,
                chain: 6,
                score: Some(212.80),
                skills: [10, 10, 10, 10, 10],
                weapon_id: 21020026,
                weapon_name: "裁春",
                weapon_star: 5,
                weapon_lv: 90,
                weapon_rank: 5,
            },
            SampleTraining {
                role_id: 1304, // 今汐
                level: 90,
                chain: 2,
                score: Some(196.40),
                skills: [8, 10, 10, 10, 6],
                weapon_id: 21010026,
                weapon_name: "时和岁稔",
                weapon_star: 5,
                weapon_lv: 90,
                weapon_rank: 1,
            },
            SampleTraining {
                role_id: 1506, // 菲比
                level: 90,
                chain: 1,
                score: Some(186.90),
                skills: [8, 10, 10, 9, 6],
                weapon_id: 21050046,
                weapon_name: "和光回唱",
                weapon_star: 5,
                weapon_lv: 90,
                weapon_rank: 1,
            },
            SampleTraining {
                role_id: 1205, // 长离
                level: 90,
                chain: 1,
                score: Some(182.15),
                skills: [8, 10, 10, 10, 6],
                weapon_id: 21020016,
                weapon_name: "赫奕流明",
                weapon_star: 5,
                weapon_lv: 90,
                weapon_rank: 2,
            },
            SampleTraining {
                role_id: 1107, // 珂莱塔
                level: 90,
                chain: 0,
                score: Some(179.27),
                skills: [7, 10, 10, 10, 6],
                weapon_id: 21030026,
                weapon_name: "死与舞",
                weapon_star: 5,
                weapon_lv: 90,
                weapon_rank: 1,
            },
            SampleTraining {
                role_id: 1206, // 布兰特
                level: 90,
                chain: 0,
                score: Some(176.30),
                skills: [8, 9, 10, 9, 6],
                weapon_id: 21020046,
                weapon_name: "不灭航路",
                weapon_star: 5,
                weapon_lv: 90,
                weapon_rank: 1,
            },
            SampleTraining {
                role_id: 1404, // 忌炎
                level: 90,
                chain: 1,
                score: Some(172.80),
                skills: [7, 9, 10, 10, 6],
                weapon_id: 21010016,
                weapon_name: "苍鳞千嶂",
                weapon_star: 5,
                weapon_lv: 90,
                weapon_rank: 1,
            },
            SampleTraining {
                role_id: 1606, // 洛可可
                level: 90,
                chain: 4,
                score: Some(168.50),
                skills: [7, 9, 10, 9, 6],
                weapon_id: 21050056,
                weapon_name: "海的呢喃",
                weapon_star: 5,
                weapon_lv: 90,
                weapon_rank: 1,
            },
            SampleTraining {
                role_id: 1507, // 赞妮
                level: 90,
                chain: 0,
                score: Some(158.42),
                skills: [6, 9, 9, 10, 6],
                weapon_id: 21040036,
                weapon_name: "焰光裁定",
                weapon_star: 5,
                weapon_lv: 90,
                weapon_rank: 1,
            },
            SampleTraining {
                role_id: 1505, // 守岸人
                level: 90,
                chain: 2,
                score: Some(152.60),
                skills: [6, 8, 8, 10, 8],
                weapon_id: 21050036,
                weapon_name: "星序协响",
                weapon_star: 5,
                weapon_lv: 90,
                weapon_rank: 1,
            },
            SampleTraining {
                role_id: 1407, // 夏空
                level: 90,
                chain: 0,
                score: Some(149.10),
                skills: [6, 8, 9, 8, 6],
                weapon_id: 21030015,
                weapon_name: "停驻之烟",
                weapon_star: 5,
                weapon_lv: 90,
                weapon_rank: 1,
            },
            SampleTraining {
                role_id: 1105, // 折枝
                level: 90,
                chain: 0,
                score: Some(136.20),
                skills: [6, 8, 8, 9, 6],
                weapon_id: 21050026,
                weapon_name: "琼枝冰绡",
                weapon_star: 5,
                weapon_lv: 80,
                weapon_rank: 1,
            },
            SampleTraining {
                role_id: 1305, // 相里要
                level: 90,
                chain: 0,
                score: Some(124.75),
                skills: [6, 8, 8, 9, 5],
                weapon_id: 21040016,
                weapon_name: "诸方玄枢",
                weapon_star: 5,
                weapon_lv: 90,
                weapon_rank: 1,
            },
            SampleTraining {
                role_id: 1102, // 散华
                level: 80,
                chain: 6,
                score: Some(108.40),
                skills: [6, 8, 8, 8, 6],
                weapon_id: 21020015,
                weapon_name: "千古洑流",
                weapon_star: 5,
                weapon_lv: 80,
                weapon_rank: 3,
            },
            SampleTraining {
                role_id: 1503, // 维里奈
                level: 80,
                chain: 4,
                score: None,
                skills: [4, 6, 7, 7, 4],
                weapon_id: 21050044,
                weapon_name: "奇幻变奏",
                weapon_star: 4,
                weapon_lv: 70,
                weapon_rank: 5,
            },
        ];

        let rows: Vec<TrainingRowCard> = samples
            .iter()
            .map(|s| {
                let entry = catalog.entry("characters", &s.role_id.to_string());
                let name = entry
                    .map(|e| e.name.clone())
                    .unwrap_or_else(|| format!("角色{}", s.role_id));
                let stars = entry
                    .and_then(|e| e.data.get("starLevel").and_then(|v| v.as_u64()))
                    .unwrap_or(5) as u32;
                let attr = entry
                    .and_then(|e| e.data.get("attributeId").and_then(|v| v.as_u64()))
                    .unwrap_or(4) as u32;
                TrainingRowCard {
                    name,
                    level: s.level,
                    stars,
                    attribute_id: attr,
                    chain_count: s.chain,
                    echo_score: s.score,
                    echo_grade: s.score.map(|sc| sample_grade(sc).to_owned()),
                    skills: load_core_skills(s.role_id, s.skills),
                    weapon: Some(TrainingWeaponView {
                        name: s.weapon_name.to_owned(),
                        star_level: s.weapon_star,
                        level: s.weapon_lv,
                        reson_level: Some(s.weapon_rank),
                        icon: load_weapon(s.weapon_id),
                    }),
                    avatar: load_avatar(s.role_id),
                }
            })
            .collect();

        let total_score: f64 = rows
            .iter()
            .filter_map(|r| r.echo_score)
            .filter(|sc| *sc >= 175.0)
            .sum();

        let player_avatar = load_optional_image(kit_assets.join("qq-avatar-reference.png"))
            .or_else(|| load_avatar(1409));

        let data = TrainingOverviewData {
            player: PlayerCapsuleInfo {
                nickname: "千秋".to_owned(),
                uid: "102308639".to_owned(),
                region_badge: None,
                union_level: Some(80),
                world_level: Some(8),
                avatar: player_avatar,
            },
            mode: TrainingCardMode::Personal { peek: false },
            layout: TrainingLayout::Dual,
            stats: TrainingSummaryStats {
                total_score,
                limited_five_star: 13,
                high_trained: 7,
                full_chain_five: 1,
                full_chain_four: 1,
                five_star: 15,
                four_star: 1,
                total_roles: rows.len(),
            },
            uncached_count: 0,
            failed_count: 0,
            rows,
        };

        let canvas = render_training_overview(&data)?;
        let png = canvas.encode_png()?;
        assert!(!png.is_empty());
        assert_eq!(canvas.width(), CANVAS_WIDTH);

        if let Ok(out) = std::env::var("WUWANN_TRAINING_PREVIEW_OUT")
            && !out.trim().is_empty()
        {
            std::fs::write(out, &png)?;
        }
        Ok(())
    }

    #[test]
    fn render_training_overview_single_col_40_preview() -> Result<()> {
        let gsuid_res =
            Path::new("/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource");
        let kit_assets = Path::new("/Users/nuono/nuonobot/ww-panel-arc-orbit-kit/assets");
        let catalog = Catalog::bundled()?;

        let load_avatar = |id: u32| -> Option<Image> {
            load_optional_image(gsuid_res.join(format!("waves_avatar/role_head_{id}.png")))
        };
        let load_weapon = |id: u32| -> Option<Image> {
            load_optional_image(gsuid_res.join(format!("waves_weapon/weapon_{id}.png")))
        };
        let load_core_skills = |role_id: u32, levels: [u32; 5]| -> Vec<TrainingSkillSlot> {
            const CORE_ORDER: [(&str, &str, &str); 5] = [
                ("常态攻击", "普攻", "普"),
                ("共鸣技能", "技能", "技"),
                ("共鸣回路", "回路", "回"),
                ("共鸣解放", "解放", "解"),
                ("变奏技能", "变奏", "变"),
            ];
            let entry = catalog.entry("characters", &role_id.to_string());
            CORE_ORDER
                .iter()
                .enumerate()
                .map(|(idx, &(kind, short_label, glyph))| {
                    let icon = entry
                        .and_then(|e| e.data["skillTree"].as_object())
                        .and_then(|tree| {
                            tree.values().find_map(|node| {
                                let sk = &node["skill"];
                                (sk["type"].as_str() == Some(kind))
                                    .then(|| sk["name"].as_str())
                                    .flatten()
                            })
                        })
                        .and_then(|skill_name| {
                            load_optional_image(gsuid_res.join(format!(
                                "role_detail/skill/{role_id}/skill_{skill_name}.png"
                            )))
                        });
                    TrainingSkillSlot {
                        short_label,
                        glyph,
                        level: levels[idx],
                        icon,
                    }
                })
                .collect()
        };
        let sample_grade = |score: f64| -> &'static str {
            if score >= 250.0 {
                "ACE"
            } else if score >= 210.0 {
                "SSS"
            } else if score >= 195.0 {
                "SS"
            } else if score >= 175.0 {
                "S"
            } else if score >= 150.0 {
                "A"
            } else if score >= 120.0 {
                "B"
            } else {
                "C"
            }
        };

        // 40 位真实本地角色 ID（覆盖全部五星与四星热门角色）
        let role_ids: [u32; 40] = [
            1409, 1603, 1304, 1506, 1205, 1107, 1206, 1404, 1606, 1507, 1505, 1407, 1105, 1305,
            1302, 1203, 1301, 1405, 1503, 1104, 1602, 1607, 1207, 1410, 1508, 1608, 1306, 1102,
            1204, 1402, 1403, 1103, 1303, 1202, 1504, 1601, 1106, 1406, 1502, 1604,
        ];
        let weapon_for_type = |wt: u64, idx: usize| -> (u32, &'static str, u32) {
            match wt {
                1 => {
                    if idx % 3 == 0 {
                        (21010026, "时和岁稔", 5)
                    } else if idx % 3 == 1 {
                        (21010016, "苍鳞千嶂", 5)
                    } else {
                        (21010015, "浩境粼光", 5)
                    }
                }
                2 => {
                    if idx == 0 {
                        (21020056, "不屈命定之冠", 5)
                    } else if idx % 3 == 1 {
                        (21020026, "裁春", 5)
                    } else if idx % 3 == 2 {
                        (21020016, "赫奕流明", 5)
                    } else {
                        (21020015, "千古洑流", 5)
                    }
                }
                3 => {
                    if idx % 2 == 0 {
                        (21030026, "死与舞", 5)
                    } else {
                        (21030015, "停驻之烟", 5)
                    }
                }
                4 => {
                    if idx % 2 == 0 {
                        (21040036, "焰光裁定", 5)
                    } else {
                        (21040016, "诸方玄枢", 5)
                    }
                }
                _ => {
                    if idx % 3 == 0 {
                        (21050046, "和光回唱", 5)
                    } else if idx % 3 == 1 {
                        (21050036, "星序协响", 5)
                    } else {
                        (21050044, "奇幻变奏", 4)
                    }
                }
            }
        };

        let mut rows = Vec::with_capacity(40);
        for (idx, &role_id) in role_ids.iter().enumerate() {
            let entry = catalog.entry("characters", &role_id.to_string());
            let name = entry
                .map(|e| e.name.clone())
                .unwrap_or_else(|| format!("角色{role_id}"));
            let stars = entry
                .and_then(|e| e.data.get("starLevel").and_then(|v| v.as_u64()))
                .unwrap_or(5) as u32;
            let attr = entry
                .and_then(|e| e.data.get("attributeId").and_then(|v| v.as_u64()))
                .unwrap_or(4) as u32;
            let wt = entry
                .and_then(|e| e.data.get("weaponTypeId").and_then(|v| v.as_u64()))
                .unwrap_or(2);

            let score = match idx {
                0 => Some(250.00),
                1 => Some(223.45),
                2 => Some(212.80),
                3..=5 => Some(206.5 - (idx as f64 - 3.0) * 4.2),
                6..=13 => Some(192.4 - (idx as f64 - 6.0) * 2.3),
                14..=22 => Some(171.8 - (idx as f64 - 14.0) * 2.5),
                23..=30 => Some(146.5 - (idx as f64 - 23.0) * 3.2),
                31..=36 => Some(115.4 - (idx as f64 - 31.0) * 4.8),
                _ => None,
            };
            let chain = if stars == 4 {
                if idx % 3 == 0 { 6 } else { 4 }
            } else {
                match idx {
                    0 => 3,
                    1 => 6,
                    2 | 10 => 2,
                    3 | 4 | 7 => 1,
                    8 => 6,
                    _ => 0,
                }
            };
            let lv = if idx < 28 {
                90
            } else if idx < 35 {
                80
            } else {
                70
            };
            let skills = if idx < 4 {
                [10, 10, 10, 10, 9]
            } else if idx < 14 {
                [8, 10, 10, 10, 6]
            } else if idx < 26 {
                [6, 8, 9, 9, 6]
            } else {
                [5, 6, 7, 7, 4]
            };
            let (wid, wname, wstar) = weapon_for_type(wt, idx);
            let wrank = if wstar == 4 || idx == 1 {
                5
            } else if idx % 7 == 0 {
                3
            } else if idx % 5 == 0 {
                2
            } else {
                1
            };
            let wlv = if idx < 30 { 90 } else { 80 };

            rows.push(TrainingRowCard {
                name,
                level: lv,
                stars,
                attribute_id: attr,
                chain_count: chain,
                echo_score: score,
                echo_grade: score.map(|sc| sample_grade(sc).to_owned()),
                skills: load_core_skills(role_id, skills),
                weapon: Some(TrainingWeaponView {
                    name: wname.to_owned(),
                    star_level: wstar,
                    level: wlv,
                    reson_level: Some(wrank),
                    icon: load_weapon(wid),
                }),
                avatar: load_avatar(role_id),
            });
        }

        let total_score: f64 = rows
            .iter()
            .filter_map(|r| r.echo_score)
            .filter(|sc| *sc >= 175.0)
            .sum();
        let high_trained = rows
            .iter()
            .filter(|r| r.echo_score.is_some_and(|sc| sc >= 175.0))
            .count();
        let five_star = rows.iter().filter(|r| r.stars >= 5).count();
        let four_star = rows.iter().filter(|r| r.stars == 4).count();
        let full_chain_five = rows
            .iter()
            .filter(|r| r.stars >= 5 && r.chain_count >= 6)
            .count();
        let full_chain_four = rows
            .iter()
            .filter(|r| r.stars == 4 && r.chain_count >= 6)
            .count();

        let player_avatar = load_optional_image(kit_assets.join("qq-avatar-reference.png"))
            .or_else(|| load_avatar(1409));

        let data = TrainingOverviewData {
            player: PlayerCapsuleInfo {
                nickname: "千秋".to_owned(),
                uid: "102308639".to_owned(),
                region_badge: None,
                union_level: Some(80),
                world_level: Some(8),
                avatar: player_avatar,
            },
            mode: TrainingCardMode::Personal { peek: false },
            layout: TrainingLayout::Single,
            stats: TrainingSummaryStats {
                total_score,
                limited_five_star: five_star.saturating_sub(5),
                high_trained,
                full_chain_five,
                full_chain_four,
                five_star,
                four_star,
                total_roles: rows.len(),
            },
            uncached_count: 0,
            failed_count: 0,
            rows,
        };

        let canvas = render_training_overview(&data)?;
        let png = canvas.encode_png()?;
        assert!(!png.is_empty());
        assert_eq!(canvas.width(), CANVAS_WIDTH);

        if let Ok(out) = std::env::var("WUWANN_TRAINING_SINGLE_40_OUT")
            && !out.trim().is_empty()
        {
            std::fs::write(out, &png)?;
        }
        Ok(())
    }
}
