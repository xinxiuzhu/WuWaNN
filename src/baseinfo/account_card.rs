//! 新版白瓷轻奢「漂泊者名片 (`ww卡片` / `ww查询`)」高密度展示卡绘制器（纯 `nuono-canvas`）。
//!
//! 延续 `1080px` 紧凑珍珠白瓷底、等比玩家胶囊顶栏、`MiSans + Saira` 字体系与 `nuono` 页脚：
//! - 顶部玩家胶囊 + 对称香槟金分节线（`◇ 基本信息 ◇` / `◇ 角色信息 ◇`）
//! - 统一 6 列白瓷磨砂玻璃矩阵收纳全部基础指标、数据坞、信标与奇藏/潮汐之遗
//! - 5 列大画幅裸绘 Box 展示卡（无圆框大头像 + 无框高清属性标 + 大号裸绘武器 + 5 段微型精炼刻度 + 高对比底条链数/等级）

use crate::render::theme::FastCanvasText;
use std::collections::BTreeMap;

use anyhow::Result;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use super::overview::AccountProfileSnapshot;
use crate::{
    graphics::encode_canvas,
    integrations::kuro::{KuroCalabashInfo, KuroCompanionAccountInfo},
    public_visitor::VisitorAccount,
    render::theme::{
        ElementPalette, NUM_FONT_FAMILY, PlayerCapsuleInfo, draw_atmospheric_background,
        draw_diamond, draw_glass_panel, draw_nuono_footer,
        draw_player_capsule_header_without_divider, draw_vertical_refinement_gauge,
        element_badge_image, wuwann_font_book,
    },
};

/// 紧凑名片画布宽度与页边距（与新版 `ww练度` 完全统一）。
const CANVAS_WIDTH: u32 = 1080;
const MARGIN_X: f32 = 30.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

/// 基本信息 6 列统一玻璃宫格尺寸（`1020 = 170 * 6` 精确整像素）。
const STAT_COLS: usize = 6;
const STAT_CELL_W: f32 = CONTENT_W / STAT_COLS as f32;
const STAT_CELL_H: f32 = 90.0;

/// 角色信息 5 列大画幅展示格尺寸（`1020 = 192 * 5 + 15 * 4` 精确整像素）。
const ROLE_COLS: usize = 5;
const ROLE_GAP_X: f32 = 15.0;
const ROLE_GAP_Y: f32 = 14.0;
const ROLE_CARD_W: u32 = 192;
const ROLE_CARD_H: u32 = 160;
const ROLE_FOOTER_H: f32 = 32.0;
const ROLE_CARD_RADIUS: f32 = 14.0;

/// 居中分节标题带高度。
const SECTION_DIVIDER_H: f32 = 34.0;

/// 常驻五星与漂泊者名单（用于精准统计限定 UP 角色数量）。
const NORMAL_ROLE_NAMES: &[&str] = &[
    "凌阳",
    "安可",
    "卡卡罗",
    "鉴心",
    "维里奈",
    "漂泊者",
    "漂泊者·衍射",
    "漂泊者·湮灭",
    "漂泊者·气动",
];

/// 漂泊者各形态角色 ID（缓存面板按任一形态命中时可联动匹配武器与链数）。
const ROVER_ROLE_IDS: &[u32] = &[1501, 1502, 1604, 1605, 1406, 1408];

/// 账号名片展示模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccountCardMode {
    /// 本人完整登录档案（含已缓存的共鸣链与武器）。
    Personal,
    /// 库街区官方访客公开档案（仅展示对方公开字段，不读取私有面板）。
    PublicVisitor,
}

/// 基本信息单格的视觉强调档位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatHighlight {
    /// 常规白瓷格。
    Plain,
    /// 重点大指标着主色（活跃天数金、UP 角色翠、成就紫）。
    Primary(Color),
    /// 奇藏/收集物仅在格子底部以极细色条提示品质，不抢数字主次。
    TierBar(Color),
}

/// 基本信息宫格单个统计项。
#[derive(Debug, Clone)]
pub(crate) struct AccountStatCell {
    pub label: String,
    pub value: String,
    pub highlight: StatHighlight,
}

/// 角色展示格中的武器视图。
#[derive(Debug, Clone)]
pub(crate) struct AccountWeaponView {
    pub star_level: u32,
    pub reson_level: Option<u32>,
    pub icon: Option<Image>,
}

/// 5 列 Box 展示格单个角色数据。
#[derive(Debug, Clone)]
pub(crate) struct AccountRoleTile {
    pub name: String,
    pub level: u32,
    pub stars: u32,
    pub attribute_id: u32,
    /// `None` 表示尚未缓存面板且官方接口未返回链数。
    pub chain_count: Option<u32>,
    pub weapon: Option<AccountWeaponView>,
    pub avatar: Option<Image>,
}

/// 账号名片预加载媒体表。
#[derive(Default)]
pub(crate) struct AccountCardMedia {
    pub avatars: BTreeMap<u32, Image>,
    pub weapons: BTreeMap<u32, Image>,
}

/// 新版高密度白瓷轻奢 `ww卡片` 渲染输入。
#[derive(Debug, Clone)]
pub(crate) struct AccountCardData {
    pub player: PlayerCapsuleInfo,
    pub mode: AccountCardMode,
    /// 库街区是否返回了完整基础统计（访客未公开统计时为 `false`）。
    pub has_full_stats: bool,
    pub stats: Vec<AccountStatCell>,
    pub roles: Vec<AccountRoleTile>,
    /// 角色列表是否公开可见（本人始终为 `true`；访客未开启展示时为 `false`）。
    pub roles_visible: bool,
}

/// 从本人 `AccountProfileSnapshot` 组装 `ww卡片` 数据。
pub(crate) fn build_personal_account_card(
    snapshot: &AccountProfileSnapshot,
    media: &AccountCardMedia,
    player_avatar: Option<Image>,
) -> AccountCardData {
    let cached: BTreeMap<_, _> = snapshot
        .cached_roles
        .iter()
        .map(|r| (r.role_id, r))
        .collect();

    let mut raw_roles: Vec<_> = snapshot.roles.role_list.iter().collect();
    raw_roles.sort_by_key(|r| std::cmp::Reverse((r.level, r.star_level, r.role_id)));

    let up_roles = raw_roles
        .iter()
        .filter(|r| r.star_level == 5 && !NORMAL_ROLE_NAMES.contains(&r.role_name.as_str()))
        .count();

    let roles: Vec<AccountRoleTile> = raw_roles
        .into_iter()
        .map(|role| {
            let panel = lookup_cached_role(&cached, role.role_id);
            let weapon = panel.map(|p| AccountWeaponView {
                star_level: p.weapon_star_level.clamp(1, 5),
                reson_level: p.weapon_resonance,
                icon: media.weapons.get(&p.weapon_id).cloned(),
            });
            AccountRoleTile {
                name: role.role_name.clone(),
                level: role.level,
                stars: role.star_level.clamp(1, 5),
                attribute_id: role.attribute_id,
                chain_count: panel.map(|p| p.chain_count).or(role.chain_unlock_num),
                weapon,
                avatar: media.avatars.get(&role.role_id).cloned(),
            }
        })
        .collect();

    let has_full_stats = snapshot.account.creat_time.is_some();
    let stats = if has_full_stats {
        build_base_info_cells(
            &snapshot.account,
            Some(&snapshot.calabash),
            roles.len(),
            up_roles,
        )
    } else {
        Vec::new()
    };

    let nickname = snapshot
        .account
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("漂泊者")
        .to_owned();

    AccountCardData {
        player: PlayerCapsuleInfo {
            nickname,
            uid: snapshot.proof.uid.clone(),
            region_badge: None,
            union_level: snapshot.account.level,
            world_level: snapshot.account.world_level,
            avatar: player_avatar,
        },
        mode: AccountCardMode::Personal,
        has_full_stats,
        stats,
        roles,
        roles_visible: true,
    }
}

/// 从官方访客 `VisitorAccount` 组装只读公开 `ww卡片` 数据。
pub(crate) fn build_visitor_account_card(
    uid: &str,
    info: &VisitorAccount,
    media: &AccountCardMedia,
) -> AccountCardData {
    let roles_visible = info.roles.show_to_guest;
    let mut raw_roles: Vec<_> = if roles_visible {
        info.roles.role_list.iter().collect()
    } else {
        Vec::new()
    };
    raw_roles.sort_by_key(|r| std::cmp::Reverse((r.level, r.star_level, r.role_id)));

    let up_roles = raw_roles
        .iter()
        .filter(|r| r.star_level == 5 && !NORMAL_ROLE_NAMES.contains(&r.role_name.as_str()))
        .count();

    let roles: Vec<AccountRoleTile> = raw_roles
        .into_iter()
        .map(|role| AccountRoleTile {
            name: role.role_name.clone(),
            level: role.level,
            stars: role.star_level.clamp(1, 5),
            attribute_id: role.attribute_id,
            chain_count: role.chain_unlock_num,
            weapon: None,
            avatar: media.avatars.get(&role.role_id).cloned(),
        })
        .collect();

    let has_full_stats = info.account.creat_time.is_some();
    let stats = if has_full_stats {
        build_base_info_cells(&info.account, info.calabash.as_ref(), roles.len(), up_roles)
    } else {
        Vec::new()
    };

    let nickname = info
        .account
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("漂泊者")
        .to_owned();

    AccountCardData {
        player: PlayerCapsuleInfo {
            nickname,
            uid: uid.to_owned(),
            region_badge: Some("访客".to_owned()),
            union_level: info.account.level,
            world_level: info.account.world_level,
            avatar: None,
        },
        mode: AccountCardMode::PublicVisitor,
        has_full_stats,
        stats,
        roles,
        roles_visible,
    }
}

/// 按角色 ID 查找已缓存面板，漂泊者形态在精确匹配缺失时兼容其他形态缓存。
fn lookup_cached_role<'a>(
    cached: &'a BTreeMap<u32, &'a super::overview::AccountProfileRoleCache>,
    role_id: u32,
) -> Option<&'a super::overview::AccountProfileRoleCache> {
    if let Some(found) = cached.get(&role_id).copied() {
        return Some(found);
    }
    if ROVER_ROLE_IDS.contains(&role_id) {
        return ROVER_ROLE_IDS.iter().find_map(|id| cached.get(id).copied());
    }
    None
}

/// 按 6 列宫格顺序汇总基本信息（活跃天数、角色、数据坞、成就、信标、奇藏与潮汐之遗）。
fn build_base_info_cells(
    account: &KuroCompanionAccountInfo,
    calabash: Option<&KuroCalabashInfo>,
    unlocked_roles: usize,
    up_roles: usize,
) -> Vec<AccountStatCell> {
    let calabash_lv = match calabash {
        Some(c) if c.is_unlock == Some(false) => "0".to_owned(),
        Some(c) => c
            .level
            .map(|v| v.to_string())
            .unwrap_or_else(|| "--".to_owned()),
        None => "--".to_owned(),
    };
    let role_total = account
        .role_num
        .map(|v| v.to_string())
        .unwrap_or_else(|| unlocked_roles.to_string());

    let mut cells = vec![
        AccountStatCell {
            label: "活跃天数".to_owned(),
            value: opt_u32(account.active_days),
            highlight: StatHighlight::Primary(Color::from_hex(0xB87E16)),
        },
        AccountStatCell {
            label: "解锁角色".to_owned(),
            value: role_total,
            highlight: StatHighlight::Plain,
        },
        AccountStatCell {
            label: "UP角色".to_owned(),
            value: up_roles.to_string(),
            highlight: StatHighlight::Primary(Color::from_hex(0x14825D)),
        },
        AccountStatCell {
            label: "数据坞等级".to_owned(),
            value: calabash_lv,
            highlight: StatHighlight::Plain,
        },
        AccountStatCell {
            label: "已达成成就".to_owned(),
            value: opt_u32(account.achievement_count),
            highlight: StatHighlight::Primary(Color::from_hex(0x7042B8)),
        },
        AccountStatCell {
            label: "成就星数".to_owned(),
            value: opt_u32(account.achievement_star),
            highlight: StatHighlight::Plain,
        },
        AccountStatCell {
            label: "小型信标".to_owned(),
            value: opt_u32(account.small_count),
            highlight: StatHighlight::Plain,
        },
        AccountStatCell {
            label: "中枢信标".to_owned(),
            value: opt_u32(account.big_count),
            highlight: StatHighlight::Plain,
        },
    ];

    if let Some(items) = &account.treasure_box_list {
        for item in items.iter().flatten() {
            let Some(name) = item
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            cells.push(AccountStatCell {
                label: name.to_owned(),
                value: opt_u32(item.num),
                highlight: StatHighlight::TierBar(tier_accent_color(name)),
            });
        }
    }

    if let Some(items) = &account.phantom_box_list {
        for item in items.iter().flatten() {
            let Some(raw) = item
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let cleaned = raw.replace('·', "");
            cells.push(AccountStatCell {
                label: cleaned.clone(),
                value: opt_u32(item.num),
                highlight: StatHighlight::TierBar(tier_accent_color(&cleaned)),
            });
        }
    }

    cells
}

fn opt_u32(value: Option<u32>) -> String {
    value
        .map(|v| v.to_string())
        .unwrap_or_else(|| "--".to_owned())
}

/// 奇藏箱与潮汐之遗品质色。
fn tier_accent_color(name: &str) -> Color {
    if name.contains("辉光") || name.contains("金") {
        Color::from_hex(0xD49622)
    } else if name.contains("精密") || name.contains("紫") {
        Color::from_hex(0x8852C8)
    } else if name.contains("基准") || name.contains("绿") {
        Color::from_hex(0x22966B)
    } else if name.contains("朴素") {
        Color::from_hex(0x7B8898)
    } else {
        Color::from_hex(0x3B82B8)
    }
}

/// 渲染高密度白瓷轻奢 `ww卡片` 为 `Canvas`。
pub(crate) fn render_account_card(data: &AccountCardData) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(4);

    let header_top = 28.0_f32;
    // 紧凑顶栏胶囊高 104px + 18px 留白后直接衔接居中 `◇ 基本信息 ◇` 分节线，避免双金线叠压
    let header_after_gap = 104.0 + 18.0;

    let stats_section_h = if data.has_full_stats && !data.stats.is_empty() {
        let stat_rows = data.stats.len().div_ceil(STAT_COLS);
        SECTION_DIVIDER_H + 12.0 + stat_rows as f32 * STAT_CELL_H + 22.0
    } else if data.mode == AccountCardMode::PublicVisitor {
        SECTION_DIVIDER_H + 12.0 + 76.0 + 22.0
    } else {
        0.0
    };

    let roles_body_h = if !data.roles_visible || data.roles.is_empty() {
        92.0
    } else {
        let rows = data.roles.len().div_ceil(ROLE_COLS);
        rows as f32 * ROLE_CARD_H as f32 + (rows.saturating_sub(1)) as f32 * ROLE_GAP_Y
    };
    let roles_section_h = SECTION_DIVIDER_H + 12.0 + roles_body_h;

    let footer_gap = 28.0_f32;
    let footer_y = header_top + header_after_gap + stats_section_h + roles_section_h + footer_gap;
    let total_h = (footer_y + 80.0).ceil() as u32;

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_bottom)?;
    draw_atmospheric_background(&mut canvas, &palette);

    // 1. 顶部紧凑玩家胶囊 + 鸣潮 Logo（下方直接由居中香槟金分节线承接）
    let capsule_bottom = draw_player_capsule_header_without_divider(
        &mut canvas,
        fonts,
        &palette,
        &data.player,
        MARGIN_X,
        header_top,
        CONTENT_W,
    );

    let mut cursor_y = capsule_bottom + 18.0;

    // 2. 基本信息 6 列统一玻璃宫格
    if data.has_full_stats && !data.stats.is_empty() {
        draw_centered_section_divider(
            &mut canvas,
            fonts,
            &palette,
            MARGIN_X,
            cursor_y,
            CONTENT_W,
            "基本信息",
        );
        cursor_y += SECTION_DIVIDER_H + 12.0;
        let matrix_h = draw_base_info_matrix(
            &mut canvas,
            fonts,
            &palette,
            MARGIN_X,
            cursor_y,
            &data.stats,
        );
        cursor_y += matrix_h + 22.0;
    } else if data.mode == AccountCardMode::PublicVisitor {
        draw_centered_section_divider(
            &mut canvas,
            fonts,
            &palette,
            MARGIN_X,
            cursor_y,
            CONTENT_W,
            "基本信息",
        );
        cursor_y += SECTION_DIVIDER_H + 12.0;
        draw_notice_strip(
            &mut canvas,
            fonts,
            &palette,
            Rect::new(MARGIN_X, cursor_y, CONTENT_W, 76.0),
            "对方未在库街区公开账号统计与奇藏数据，基础信息保持隐藏",
        );
        cursor_y += 76.0 + 22.0;
    }

    // 3. 角色信息 5 列大画幅裸绘 Box 展示格
    let role_section_title = if data.roles_visible && !data.roles.is_empty() {
        format!("角色信息 · 共 {} 位", data.roles.len())
    } else {
        "角色信息".to_owned()
    };
    draw_centered_section_divider(
        &mut canvas,
        fonts,
        &palette,
        MARGIN_X,
        cursor_y,
        CONTENT_W,
        &role_section_title,
    );
    cursor_y += SECTION_DIVIDER_H + 12.0;

    if !data.roles_visible {
        draw_notice_strip(
            &mut canvas,
            fonts,
            &palette,
            Rect::new(MARGIN_X, cursor_y, CONTENT_W, 92.0),
            "对方未开启库街区角色对外展示，角色名册保持隐藏",
        );
    } else if data.roles.is_empty() {
        draw_notice_strip(
            &mut canvas,
            fonts,
            &palette,
            Rect::new(MARGIN_X, cursor_y, CONTENT_W, 92.0),
            "暂无角色记录，请先登录游戏或执行 ww刷新全部面板 同步共鸣者档案",
        );
    } else {
        let mut element_icons = BTreeMap::new();
        for attr in 1..=6 {
            if let Some(img) = element_badge_image(attr) {
                element_icons.insert(attr, img);
            }
        }
        for (idx, role) in data.roles.iter().enumerate() {
            let row = idx / ROLE_COLS;
            let col = idx % ROLE_COLS;
            let cx = MARGIN_X + col as f32 * (ROLE_CARD_W as f32 + ROLE_GAP_X);
            let cy = cursor_y + row as f32 * (ROLE_CARD_H as f32 + ROLE_GAP_Y);
            draw_role_showcase_tile(&mut canvas, fonts, cx, cy, role, &element_icons)?;
        }
    }

    // 4. 底部统一 nuono 品牌页脚
    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, footer_y, CONTENT_W);

    Ok(canvas)
}

/// 渲染 `ww卡片` 并按宿主输出策略编码。
pub(crate) fn render_account_card_with_output(
    data: &AccountCardData,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_account_card(data)?;
    encode_canvas(canvas, output)
}

/// 绘制居中仪式感香槟金菱形分节标题（`──── ◇ 基本信息 ◇ ────`）。
fn draw_centered_section_divider(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    x: f32,
    y: f32,
    width: f32,
    title: &str,
) {
    let center_x = x + width * 0.5;
    let mid_y = y + SECTION_DIVIDER_H * 0.5;

    let metrics = canvas.draw_text_fast(
        fonts,
        title,
        center_x,
        mid_y,
        &TextStyle::new(18.0, Color::from_hex(0x2B303A))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );

    let half_span = metrics.width * 0.5 + 22.0;

    // 两侧渐隐香槟金细线
    let left_end = (center_x - half_span - 10.0).max(x + 8.0);
    if left_end > x + 8.0 {
        let left_grad = LinearGradient::new(Point::new(x, mid_y), Point::new(left_end, mid_y))
            .stop(0.0, Color::rgba(208, 178, 114, 0))
            .stop(1.0, Color::rgba(196, 156, 78, 165));
        canvas.fill_linear_gradient(
            Rect::new(x, mid_y - 0.75, left_end - x, 1.5),
            Radius::uniform(0.75),
            &left_grad,
        );
    }
    let right_start = (center_x + half_span + 10.0).min(x + width - 8.0);
    if x + width > right_start + 8.0 {
        let right_grad =
            LinearGradient::new(Point::new(right_start, mid_y), Point::new(x + width, mid_y))
                .stop(0.0, Color::rgba(196, 156, 78, 165))
                .stop(1.0, Color::rgba(208, 178, 114, 0));
        canvas.fill_linear_gradient(
            Rect::new(right_start, mid_y - 0.75, x + width - right_start, 1.5),
            Radius::uniform(0.75),
            &right_grad,
        );
    }

    // 标题左右对称香槟金小菱形
    for dx in [center_x - half_span, center_x + half_span] {
        draw_diamond(canvas, dx, mid_y, 4.2, palette.gold);
    }
}

/// 绘制统一 6 列白瓷磨砂玻璃「基本信息」大矩阵，返回矩阵高度。
fn draw_base_info_matrix(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    x: f32,
    y: f32,
    stats: &[AccountStatCell],
) -> f32 {
    let rows = stats.len().div_ceil(STAT_COLS);
    let total_h = rows as f32 * STAT_CELL_H;

    // 整体一张白瓷磨砂玻璃底板（消除分散碎片感）
    draw_glass_panel(
        canvas,
        Rect::new(x, y, CONTENT_W, total_h),
        16.0,
        palette,
        true,
    );

    // 内部柔和香槟细网格线
    let grid_color = Color::rgba(218, 204, 174, 96);
    for r in 1..rows {
        let ly = y + r as f32 * STAT_CELL_H;
        canvas.fill_rect(Rect::new(x + 14.0, ly, CONTENT_W - 28.0, 1.0), grid_color);
    }
    for c in 1..STAT_COLS {
        let lx = x + c as f32 * STAT_CELL_W;
        canvas.fill_rect(Rect::new(lx, y + 12.0, 1.0, total_h - 24.0), grid_color);
    }

    // 逐格填充居中大数字 + 下方标签
    for (idx, cell) in stats.iter().enumerate() {
        let row = idx / STAT_COLS;
        let col = idx % STAT_COLS;
        let cx = x + col as f32 * STAT_CELL_W;
        let cy = y + row as f32 * STAT_CELL_H;
        let center_x = cx + STAT_CELL_W * 0.5;

        let value_color = match cell.highlight {
            StatHighlight::Plain => Color::from_hex(0x1E232C),
            StatHighlight::Primary(accent) => {
                // 重点指标顶部极轻暖晕 + 短香槟色饰条
                let tint = LinearGradient::vertical(
                    cy + 4.0,
                    cy + STAT_CELL_H - 4.0,
                    accent.with_alpha(26),
                    accent.with_alpha(4),
                );
                canvas.fill_linear_gradient(
                    Rect::new(cx + 6.0, cy + 4.0, STAT_CELL_W - 12.0, STAT_CELL_H - 8.0),
                    Radius::uniform(10.0),
                    &tint,
                );
                canvas.fill_rounded_rect(
                    Rect::new(center_x - 18.0, cy + 7.0, 36.0, 3.0),
                    Radius::uniform(1.5),
                    accent.with_alpha(195),
                );
                accent
            }
            StatHighlight::TierBar(accent) => {
                // 奇藏箱/潮汐之遗底部极细品质色线
                canvas.fill_rounded_rect(
                    Rect::new(center_x - 14.0, cy + STAT_CELL_H - 9.0, 28.0, 2.5),
                    Radius::uniform(1.25),
                    accent.with_alpha(185),
                );
                Color::from_hex(0x232933)
            }
        };

        canvas.draw_text_fast(
            fonts,
            &cell.value,
            center_x,
            cy + 34.0,
            &TextStyle::new(31.0, value_color)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center)
                .max_width(STAT_CELL_W - 16.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );

        canvas.draw_text_fast(
            fonts,
            &cell.label,
            center_x,
            cy + 65.0,
            &TextStyle::new(13.5, Color::from_hex(0x667080))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center)
                .max_width(STAT_CELL_W - 14.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
    }

    total_h
}

/// 绘制 5 列大画幅裸绘角色展示格（`192 × 160px`）。
fn draw_role_showcase_tile(
    canvas: &mut Canvas,
    fonts: &FontBook,
    x: f32,
    y: f32,
    role: &AccountRoleTile,
    element_icons: &BTreeMap<u32, Image>,
) -> Result<()> {
    let w = ROLE_CARD_W as f32;
    let h = ROLE_CARD_H as f32;
    let stage_h = h - ROLE_FOOTER_H;
    let is_five_star = role.stars >= 5;

    // 1. 主画布柔和投影（白瓷卡片立体悬浮感）
    canvas.fill_rounded_rect(
        Rect::new(x, y + 4.0, w, h),
        Radius::uniform(ROLE_CARD_RADIUS),
        Color::rgba(28, 34, 48, 18),
    );
    canvas.fill_rounded_rect(
        Rect::new(x, y + 2.0, w, h),
        Radius::uniform(ROLE_CARD_RADIUS),
        Color::rgba(28, 34, 48, 12),
    );

    // 2. 独立离屏卡面渲染，末尾统一做 14px 抗锯齿圆角裁切，保证人物胸像与深色底栏丝滑贴合
    let mut card = Canvas::transparent(ROLE_CARD_W, ROLE_CARD_H)?;

    // 上半区：星级微光白瓷底板
    let (stage_top, stage_bot) = if is_five_star {
        (Color::from_hex(0xFFFFFF), Color::from_hex(0xF7EFE0))
    } else {
        (Color::from_hex(0xFFFFFF), Color::from_hex(0xF1ECF9))
    };
    let stage_grad = LinearGradient::new(Point::new(0.0, 0.0), Point::new(w * 0.65, stage_h))
        .stop(0.0, stage_top)
        .stop(1.0, stage_bot);
    card.fill_linear_gradient(Rect::new(0.0, 0.0, w, stage_h), Radius::ZERO, &stage_grad);

    // 左上角极轻星级氛围柔光
    let star_glow = if is_five_star {
        Color::rgba(232, 192, 112, 34)
    } else {
        Color::rgba(164, 128, 224, 32)
    };
    card.fill_circle(56.0, 58.0, 66.0, star_glow);

    // 武器柔和底晕（让银白武器在白瓷卡面上也拥有锐利剪影与层次）
    if let Some(weapon) = &role.weapon {
        let wp_halo = if weapon.star_level >= 5 {
            Color::rgba(218, 186, 124, 48)
        } else if weapon.star_level == 4 {
            Color::rgba(162, 134, 214, 44)
        } else {
            Color::rgba(148, 163, 184, 36)
        };
        card.fill_circle(147.0, 86.0, 34.0, wp_halo);
    }

    // 左侧大画幅裸绘角色胸像（118×118 贴左坐落于深色底栏，给右侧武器留出舒展空间）
    if let Some(avatar) = &role.avatar
        && let Ok(fitted) = avatar.resize_fit(118, 118, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        card.paste(&fitted, 0, (stage_h - 118.0).round() as i32);
    } else {
        // 无本地头像时优雅绘制首字占位圆章
        card.fill_circle(59.0, 68.0, 38.0, Color::rgba(216, 202, 174, 85));
        let initial = role.name.chars().next().unwrap_or('鸣').to_string();
        card.draw_text_fast(
            fonts,
            &initial,
            59.0,
            69.0,
            &TextStyle::new(30.0, Color::from_hex(0x6E5B3A))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }

    // 右侧大画幅裸绘武器图（72×72 靠右排布，与人物肩部拉开间距；最右侧紧贴 5 段微型精炼金点）
    if let Some(weapon) = &role.weapon {
        if let Some(icon) = &weapon.icon
            && let Ok(fitted) = icon.resize_fit(72, 72, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            card.paste(&fitted, 110, 50);
        }
        if let Some(reson) = weapon.reson_level {
            draw_vertical_refinement_gauge(&mut card, 185.0, 86.0, 34.0, reson);
        }
    }

    // 右上角高清无框属性标（26×26）
    if let Some(attr_img) = element_icons.get(&role.attribute_id)
        && let Ok(fitted) = attr_img.resize_fit(26, 26, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        card.paste(&fitted, (w - 34.0).round() as i32, 8);
    }

    // 底部高对比曜石暖炭信息栏（y = 128..160）
    let footer_grad = LinearGradient::vertical(
        stage_h,
        h,
        Color::from_hex(0x282E3A),
        Color::from_hex(0x1C2029),
    );
    card.fill_linear_gradient(
        Rect::new(0.0, stage_h, w, ROLE_FOOTER_H),
        Radius::ZERO,
        &footer_grad,
    );
    // 底栏顶边星级高光线（5★ 香槟流金 / 4★ 典雅紫晶）
    let bar_accent = if is_five_star {
        Color::from_hex(0xE0B150)
    } else {
        Color::from_hex(0xA47AE0)
    };
    card.fill_rect(Rect::new(0.0, stage_h, w, 2.0), bar_accent);

    let footer_mid_y = stage_h + ROLE_FOOTER_H * 0.5 + 1.0;

    // 底部左侧：共鸣链分层着色徽章（无链数数据时优雅显示短角色名）
    if let Some(chain) = role.chain_count {
        let (pill_bg, pill_fg) = chain_badge_colors(chain);
        let pill_rect = Rect::new(9.0, stage_h + 6.0, 50.0, 20.0);
        if chain >= 6 {
            let gold_grad = LinearGradient::new(
                Point::new(9.0, stage_h + 6.0),
                Point::new(59.0, stage_h + 26.0),
            )
            .stop(0.0, Color::from_hex(0xF3CB68))
            .stop(1.0, Color::from_hex(0xD39622));
            card.fill_linear_gradient(pill_rect, Radius::uniform(5.5), &gold_grad);
        } else {
            card.fill_rounded_rect(pill_rect, Radius::uniform(5.5), pill_bg);
        }
        card.draw_text_fast(
            fonts,
            chain_cn_label(chain),
            34.0,
            footer_mid_y,
            &TextStyle::new(13.0, pill_fg)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    } else {
        card.draw_text_fast(
            fonts,
            &role.name,
            10.0,
            footer_mid_y,
            &TextStyle::new(13.0, Color::from_hex(0xDCE3EC))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter)
                .max_width(100.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
    }

    // 底部右侧：锐利 Saira Bold 等级（LV.90）
    card.draw_text_fast(
        fonts,
        &format!("LV.{}", role.level),
        w - 10.0,
        footer_mid_y,
        &TextStyle::new(17.0, Color::from_hex(0xF8FAFC))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter),
    );

    // 统一圆角裁切并贴回主画布
    card.round_corners(Radius::uniform(ROLE_CARD_RADIUS));
    let card_img = card.into_image();
    canvas.paste(&card_img, x.round() as i32, y.round() as i32);

    // 外圈精致星级细边框
    let border_color = if is_five_star {
        Color::rgba(218, 190, 130, 195)
    } else {
        Color::rgba(186, 162, 224, 185)
    };
    canvas.stroke_rounded_rect(
        Rect::new(x + 0.5, y + 0.5, w - 1.0, h - 1.0),
        Radius::uniform(ROLE_CARD_RADIUS),
        Stroke::new(1.25, border_color),
    );
    Ok(())
}

/// 共鸣链中文短标（与原版卡片习惯完全一致）。
fn chain_cn_label(chain: u32) -> &'static str {
    match chain {
        0 => "零链",
        1 => "一链",
        2 => "二链",
        3 => "三链",
        4 => "四链",
        5 => "五链",
        _ => "六链",
    }
}

/// 共鸣链分级徽章配色（零链克制灰蓝 → 一二链青蓝 → 三至五链典雅紫 → 六链流金）。
fn chain_badge_colors(chain: u32) -> (Color, Color) {
    match chain {
        0 => (Color::from_hex(0x3D4556), Color::from_hex(0xE2E8F0)),
        1 | 2 => (Color::from_hex(0x286C8E), Color::from_hex(0xFFFFFF)),
        3..=5 => (Color::from_hex(0x7B3FB4), Color::from_hex(0xFFFFFF)),
        _ => (Color::from_hex(0xE6B546), Color::from_hex(0x1B1406)),
    }
}

/// 绘制访客隐藏或空状态提示横条。
fn draw_notice_strip(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    rect: Rect,
    message: &str,
) {
    draw_glass_panel(canvas, rect, 14.0, palette, false);
    canvas.draw_text_fast(
        fonts,
        message,
        rect.x + rect.width * 0.5,
        rect.y + rect.height * 0.5,
        &TextStyle::new(16.0, Color::from_hex(0x64748B))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::catalog::Catalog;

    fn load_optional_image(path: impl AsRef<Path>) -> Option<Image> {
        let bytes = std::fs::read(path).ok()?;
        Image::decode(&bytes).ok()
    }

    #[test]
    fn render_account_card_preview() -> Result<()> {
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

        // 46 位真实角色 + 真实专武/常用武器样例，正面模拟真实重度玩家全 Box 展示效果
        type SampleRow = (u32, u32, u32, Option<(u32, u32, u32)>);
        let samples: &[SampleRow] = &[
            (1409, 90, 3, Some((21020056, 5, 1))),
            (1603, 90, 6, Some((21020026, 5, 5))),
            (1304, 90, 2, Some((21010026, 5, 1))),
            (1506, 90, 1, Some((21050046, 5, 1))),
            (1205, 90, 1, Some((21020016, 5, 2))),
            (1107, 90, 0, Some((21030026, 5, 1))),
            (1206, 90, 0, Some((21020046, 5, 1))),
            (1404, 90, 1, Some((21010016, 5, 1))),
            (1606, 90, 4, Some((21050056, 5, 1))),
            (1507, 90, 0, Some((21040036, 5, 1))),
            (1505, 90, 2, Some((21050036, 5, 1))),
            (1407, 90, 0, Some((21030015, 5, 1))),
            (1105, 90, 0, Some((21050026, 5, 1))),
            (1305, 90, 0, Some((21040016, 5, 1))),
            (1203, 90, 2, Some((21050046, 5, 1))),
            (1503, 90, 6, Some((21050044, 4, 5))),
            (1607, 90, 0, Some((21020066, 5, 1))),
            (1608, 90, 0, Some((21050066, 5, 1))),
            (1306, 90, 0, Some((21010046, 5, 1))),
            (1410, 90, 0, Some((21040046, 5, 1))),
            (1207, 90, 0, Some((21010036, 5, 1))),
            (1208, 90, 0, Some((21030036, 5, 1))),
            (1301, 90, 3, Some((21010015, 5, 2))),
            (1405, 90, 2, Some((21040015, 5, 1))),
            (1104, 90, 1, Some((21040015, 5, 1))),
            (1601, 90, 0, Some((21020015, 5, 1))),
            (1602, 90, 6, Some((21020015, 5, 3))),
            (1502, 90, 6, Some((21020015, 5, 1))),
            (1408, 90, 2, Some((21020015, 5, 1))),
            (1102, 90, 6, Some((21020015, 5, 1))),
            (1204, 80, 6, Some((21030015, 5, 1))),
            (1402, 80, 6, Some((21020044, 4, 5))),
            (1103, 80, 6, Some((21050044, 4, 5))),
            (1302, 70, 6, Some((21040044, 4, 4))),
            (1202, 70, 6, Some((21030044, 4, 3))),
            (1303, 60, 6, Some((21040044, 4, 2))),
            (1403, 60, 6, Some((21030044, 4, 5))),
            (1504, 50, 6, Some((21050044, 4, 2))),
            (1605, 50, 4, Some((21020044, 4, 1))),
            (1106, 40, 6, Some((21040044, 4, 3))),
            (1209, 40, 0, Some((21010056, 5, 1))),
            (1108, 40, 0, Some((21020076, 5, 1))),
            (1411, 40, 0, Some((21030046, 5, 1))),
            (1307, 1, 6, Some((21050034, 4, 1))),
            (1109, 1, 0, Some((21020086, 5, 1))),
            (1412, 1, 0, None),
        ];

        let roles: Vec<AccountRoleTile> = samples
            .iter()
            .map(|&(id, lv, chain, weapon)| {
                let entry = catalog.entry("characters", &id.to_string());
                let name = entry
                    .map(|e| e.name.clone())
                    .unwrap_or_else(|| format!("角色{id}"));
                let stars = entry
                    .and_then(|e| e.data.get("starLevel").and_then(|v| v.as_u64()))
                    .unwrap_or(5) as u32;
                let attr = entry
                    .and_then(|e| e.data.get("attributeId").and_then(|v| v.as_u64()))
                    .unwrap_or(4) as u32;
                AccountRoleTile {
                    name,
                    level: lv,
                    stars,
                    attribute_id: attr,
                    chain_count: Some(chain),
                    weapon: weapon.map(|(wid, wstar, wrank)| AccountWeaponView {
                        star_level: wstar,
                        reson_level: Some(wrank),
                        icon: load_weapon(wid),
                    }),
                    avatar: load_avatar(id),
                }
            })
            .collect();

        let up_roles = roles
            .iter()
            .filter(|r| r.stars == 5 && !NORMAL_ROLE_NAMES.contains(&r.name.as_str()))
            .count();

        let stats = vec![
            AccountStatCell {
                label: "活跃天数".to_owned(),
                value: "853".to_owned(),
                highlight: StatHighlight::Primary(Color::from_hex(0xB87E16)),
            },
            AccountStatCell {
                label: "解锁角色".to_owned(),
                value: roles.len().to_string(),
                highlight: StatHighlight::Plain,
            },
            AccountStatCell {
                label: "UP角色".to_owned(),
                value: up_roles.to_string(),
                highlight: StatHighlight::Primary(Color::from_hex(0x14825D)),
            },
            AccountStatCell {
                label: "数据坞等级".to_owned(),
                value: "30".to_owned(),
                highlight: StatHighlight::Plain,
            },
            AccountStatCell {
                label: "已达成成就".to_owned(),
                value: "796".to_owned(),
                highlight: StatHighlight::Primary(Color::from_hex(0x7042B8)),
            },
            AccountStatCell {
                label: "成就星数".to_owned(),
                value: "1073".to_owned(),
                highlight: StatHighlight::Plain,
            },
            AccountStatCell {
                label: "小型信标".to_owned(),
                value: "260".to_owned(),
                highlight: StatHighlight::Plain,
            },
            AccountStatCell {
                label: "中枢信标".to_owned(),
                value: "53".to_owned(),
                highlight: StatHighlight::Plain,
            },
            AccountStatCell {
                label: "朴素奇藏箱".to_owned(),
                value: "635".to_owned(),
                highlight: StatHighlight::TierBar(tier_accent_color("朴素奇藏箱")),
            },
            AccountStatCell {
                label: "基准奇藏箱".to_owned(),
                value: "781".to_owned(),
                highlight: StatHighlight::TierBar(tier_accent_color("基准奇藏箱")),
            },
            AccountStatCell {
                label: "精密奇藏箱".to_owned(),
                value: "339".to_owned(),
                highlight: StatHighlight::TierBar(tier_accent_color("精密奇藏箱")),
            },
            AccountStatCell {
                label: "辉光奇藏箱".to_owned(),
                value: "74".to_owned(),
                highlight: StatHighlight::TierBar(tier_accent_color("辉光奇藏箱")),
            },
            AccountStatCell {
                label: "潮汐之遗绿".to_owned(),
                value: "187".to_owned(),
                highlight: StatHighlight::TierBar(tier_accent_color("潮汐之遗绿")),
            },
            AccountStatCell {
                label: "潮汐之遗紫".to_owned(),
                value: "157".to_owned(),
                highlight: StatHighlight::TierBar(tier_accent_color("潮汐之遗紫")),
            },
            AccountStatCell {
                label: "潮汐之遗金".to_owned(),
                value: "168".to_owned(),
                highlight: StatHighlight::TierBar(tier_accent_color("潮汐之遗金")),
            },
        ];

        let player_avatar = load_optional_image(kit_assets.join("qq-avatar-reference.png"))
            .or_else(|| load_avatar(1409));

        let data = AccountCardData {
            player: PlayerCapsuleInfo {
                nickname: "千秋".to_owned(),
                uid: "102308639".to_owned(),
                region_badge: None,
                union_level: Some(80),
                world_level: Some(8),
                avatar: player_avatar,
            },
            mode: AccountCardMode::Personal,
            has_full_stats: true,
            stats,
            roles,
            roles_visible: true,
        };

        let canvas = render_account_card(&data)?;
        let png = canvas.encode_png()?;
        assert!(!png.is_empty());
        assert_eq!(canvas.width(), CANVAS_WIDTH);

        if let Ok(out) = std::env::var("WUWANN_ACCOUNT_CARD_PREVIEW_OUT")
            && !out.trim().is_empty()
        {
            std::fs::write(out, &png)?;
        }
        Ok(())
    }

    #[test]
    fn renders_public_visitor_compact_and_hidden_modes() -> Result<()> {
        let base_player = PlayerCapsuleInfo {
            nickname: "公开漂泊者".to_owned(),
            uid: "109876543".to_owned(),
            region_badge: Some("访客".to_owned()),
            union_level: Some(72),
            world_level: Some(8),
            avatar: None,
        };
        let visible = AccountCardData {
            player: base_player.clone(),
            mode: AccountCardMode::PublicVisitor,
            has_full_stats: true,
            stats: vec![AccountStatCell {
                label: "活跃天数".to_owned(),
                value: "210".to_owned(),
                highlight: StatHighlight::Primary(Color::from_hex(0xB87E16)),
            }],
            roles: vec![
                AccountRoleTile {
                    name: "卡提希娅".to_owned(),
                    level: 90,
                    stars: 5,
                    attribute_id: 4,
                    chain_count: Some(3),
                    weapon: None,
                    avatar: None,
                },
                AccountRoleTile {
                    name: "椿".to_owned(),
                    level: 90,
                    stars: 5,
                    attribute_id: 6,
                    chain_count: None,
                    weapon: None,
                    avatar: None,
                },
            ],
            roles_visible: true,
        };
        let visible_canvas = render_account_card(&visible)?;
        assert_eq!(visible_canvas.width(), CANVAS_WIDTH);
        assert!(!visible_canvas.encode_png()?.is_empty());

        let hidden = AccountCardData {
            player: base_player,
            mode: AccountCardMode::PublicVisitor,
            has_full_stats: false,
            stats: Vec::new(),
            roles: Vec::new(),
            roles_visible: false,
        };
        let hidden_canvas = render_account_card(&hidden)?;
        assert_eq!(hidden_canvas.width(), CANVAS_WIDTH);
        assert!(!hidden_canvas.encode_png()?.is_empty());
        Ok(())
    }
}
