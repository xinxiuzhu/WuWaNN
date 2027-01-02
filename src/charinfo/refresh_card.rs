//! 新版白调轻奢「刷新面板 / 角色面板总览」六列卡片绘制器（纯 `nuono-canvas` + 矢量 SVG）。
//!
//! 与角色单卡（`panel_v2`）共享完全一致的 `1200px` 画布宽度、珍珠白底、纯白胶囊玩家顶栏、
//! `MiSans + Saira` 字体体系、中心光源柔和阴影、`C ~ ACE` 声波棱镜评级标与 `nuono` 页脚。
//! 每行固定展示 6 张角色卡片，既能容纳不断增长的角色池，又保持清晰可读。

use crate::render::theme::FastCanvasText;
use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, SvgIcon, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use crate::{
    charinfo::{card::ScoreView, scoring::ScoringArchive},
    database::{RosterEntry, RosterPage},
    render::theme::{
        ElementPalette, NUM_FONT_FAMILY, PlayerCapsuleInfo, draw_atmospheric_background,
        draw_chain_arc_gauge, draw_diamond, draw_glass_panel, draw_grade_medallion,
        draw_nuono_footer, draw_player_capsule_header, draw_section_header, grade_palette,
        player_capsule_header_height, wuwann_font_book,
    },
    scoring_config::ScoringConfigSnapshot,
    utils::graphics::encode_canvas,
};

/// 基准画布宽度与左右页边距（与 `panel_v2` 保持完全一致，竖图封顶 `1200px`）。
const CANVAS_WIDTH: u32 = 1200;
const MARGIN_X: f32 = 30.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

/// 六列角色网格几何参数（`6 × 178 + 5 × 14.4 = 1140`；紧凑高度确保 48 角色依然利落易读）。
pub(crate) const REFRESH_GRID_COLS: usize = 6;
pub(crate) const REFRESH_ROLES_PER_PAGE: usize = 48;
const CARD_W: f32 = 178.0;
const CARD_H: f32 = 222.0;
const GAP_X: f32 = 14.4;
const GAP_Y: f32 = 14.0;

/// 刷新 / 总览卡片顶部的登录与数据源状态标识。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefreshAuthStatus {
    /// 国服库街区已登录账号。
    KuroLoggedIn,
    /// 国际服 PCAP 基准快照。
    OverseasPcap { server_label: String },
    /// 未登录或仅展示本地访客缓存。
    GuestOrUnlogged,
}

impl RefreshAuthStatus {
    fn visual_style(&self) -> (String, Color, Color, Color, Color) {
        match self {
            Self::KuroLoggedIn => (
                "国服 · 库街区已登录".to_owned(),
                Color::from_hex(0xEAF7F0),
                Color::from_hex(0x9ED4B8),
                Color::from_hex(0x239A5F),
                Color::from_hex(0x1B6E44),
            ),
            Self::OverseasPcap { server_label } => (
                format!("国际服 · {server_label}抓包"),
                Color::from_hex(0xE8F5F8),
                Color::from_hex(0x98CBD8),
                Color::from_hex(0x1F8DA4),
                Color::from_hex(0x16687A),
            ),
            Self::GuestOrUnlogged => (
                "未登录 · 访客缓存".to_owned(),
                Color::from_hex(0xFDF0EE),
                Color::from_hex(0xE5AAA4),
                Color::from_hex(0xC83A2F),
                Color::from_hex(0x9E2B22),
            ),
        }
    }
}

/// 刷新总览图工作模式。
#[derive(Debug, Clone)]
pub(crate) enum RefreshCardMode {
    /// `ww刷新面板` 执行后展示刷新结果。
    Refresh {
        updated_count: usize,
        failed_count: usize,
        is_overseas_restore: bool,
        page: usize,
        total_pages: usize,
    },
    /// `ww面板列表` 纯离线查看已收录角色总览。
    RosterList { page: u64, total_pages: u64 },
}

/// 单个角色网格卡片数据。
#[derive(Debug, Clone)]
pub(crate) struct RefreshRoleCard {
    pub role_id: u32,
    pub name: String,
    pub level: u32,
    pub stars: u32,
    pub chain_count: u32,
    pub echo_score: Option<f64>,
    pub echo_grade: Option<String>,
    pub updated: bool,
    pub failed: bool,
    pub avatar: Option<Image>,
    pub element_icon: Option<Image>,
}

/// 刷新总览整图输入数据。
#[derive(Debug, Clone)]
pub(crate) struct RefreshOverviewData {
    pub player: PlayerCapsuleInfo,
    pub auth_status: RefreshAuthStatus,
    pub mode: RefreshCardMode,
    pub total_roles: usize,
    pub s_plus_count: usize,
    pub top_score: Option<f64>,
    pub featured_hint_name: Option<String>,
    pub roles: Vec<RefreshRoleCard>,
}

/// 用于把真实仓储记录转换为可渲染角色卡片的输入集合。
pub(crate) struct RefreshEntriesInput<'a> {
    pub uid: &'a str,
    pub nickname: Option<&'a str>,
    pub union_level: Option<u32>,
    pub world_level: Option<u32>,
    pub player_avatar: Option<Image>,
    pub auth_status: RefreshAuthStatus,
    pub entries: &'a [RosterEntry],
    pub updated_ids: &'a BTreeSet<u32>,
    pub failed_ids: &'a BTreeSet<u32>,
    pub scoring: &'a ScoringArchive,
    pub scoring_config: &'a ScoringConfigSnapshot,
    pub avatars: &'a BTreeMap<u32, Image>,
    pub element_icons: &'a BTreeMap<u32, Image>,
    pub is_overseas_restore: bool,
}

impl RefreshOverviewData {
    /// 从全量 `RosterEntry` 构建按 `REFRESH_ROLES_PER_PAGE` 切分的渲染页列表（绝大多数账号仅 1 页）。
    pub(crate) fn pages_from_refresh(input: &RefreshEntriesInput<'_>) -> Vec<Self> {
        let mut cards = build_sorted_role_cards(
            input.entries,
            input.updated_ids,
            input.failed_ids,
            input.scoring,
            input.scoring_config,
            input.avatars,
            input.element_icons,
        );
        let total_roles = cards.len();
        let s_plus_count = cards
            .iter()
            .filter(|c| is_s_or_above(c.echo_grade.as_deref()))
            .count();
        let top_score = cards.iter().filter_map(|c| c.echo_score).reduce(f64::max);
        let featured_hint_name = cards.first().map(|c| c.name.clone());
        let updated_count = input.updated_ids.len();
        let failed_count = input.failed_ids.len();

        if cards.is_empty() {
            return vec![Self {
                player: build_player_capsule(
                    input.uid,
                    input.nickname,
                    input.union_level,
                    input.world_level,
                    input.player_avatar.clone(),
                ),
                auth_status: input.auth_status.clone(),
                mode: RefreshCardMode::Refresh {
                    updated_count,
                    failed_count,
                    is_overseas_restore: input.is_overseas_restore,
                    page: 1,
                    total_pages: 1,
                },
                total_roles: 0,
                s_plus_count: 0,
                top_score: None,
                featured_hint_name: None,
                roles: Vec::new(),
            }];
        }

        let total_pages = cards.len().div_ceil(REFRESH_ROLES_PER_PAGE).max(1);
        let mut pages = Vec::with_capacity(total_pages);
        let mut page_index = 1usize;
        while !cards.is_empty() {
            let split_at = cards.len().min(REFRESH_ROLES_PER_PAGE);
            let rest = cards.split_off(split_at);
            let chunk = std::mem::replace(&mut cards, rest);
            pages.push(Self {
                player: build_player_capsule(
                    input.uid,
                    input.nickname,
                    input.union_level,
                    input.world_level,
                    input.player_avatar.clone(),
                ),
                auth_status: input.auth_status.clone(),
                mode: RefreshCardMode::Refresh {
                    updated_count,
                    failed_count,
                    is_overseas_restore: input.is_overseas_restore,
                    page: page_index,
                    total_pages,
                },
                total_roles,
                s_plus_count,
                top_score,
                featured_hint_name: featured_hint_name.clone(),
                roles: chunk,
            });
            page_index += 1;
        }
        pages
    }

    /// 从单页 `RosterPage` 构建 `ww面板列表` 渲染数据。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_roster_page(
        roster: &RosterPage,
        nickname: Option<&str>,
        union_level: Option<u32>,
        world_level: Option<u32>,
        player_avatar: Option<Image>,
        page_size: u64,
        auth_status: RefreshAuthStatus,
        scoring: &ScoringArchive,
        scoring_config: &ScoringConfigSnapshot,
        avatars: &BTreeMap<u32, Image>,
        element_icons: &BTreeMap<u32, Image>,
    ) -> Self {
        let empty = BTreeSet::new();
        let cards = build_sorted_role_cards(
            &roster.entries,
            &empty,
            &empty,
            scoring,
            scoring_config,
            avatars,
            element_icons,
        );
        let s_plus_count = cards
            .iter()
            .filter(|c| is_s_or_above(c.echo_grade.as_deref()))
            .count();
        let top_score = cards.iter().filter_map(|c| c.echo_score).reduce(f64::max);
        let featured_hint_name = cards.first().map(|c| c.name.clone());
        let total_pages = roster.total.div_ceil(page_size.max(1)).max(1);
        Self {
            player: build_player_capsule(
                &roster.game_uid,
                nickname,
                union_level,
                world_level,
                player_avatar,
            ),
            auth_status,
            mode: RefreshCardMode::RosterList {
                page: roster.page.max(1),
                total_pages,
            },
            total_roles: roster.total as usize,
            s_plus_count,
            top_score,
            featured_hint_name,
            roles: cards,
        }
    }
}

fn build_player_capsule(
    uid: &str,
    nickname: Option<&str>,
    union_level: Option<u32>,
    world_level: Option<u32>,
    avatar: Option<Image>,
) -> PlayerCapsuleInfo {
    PlayerCapsuleInfo {
        nickname: nickname
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("漂泊者")
            .to_owned(),
        uid: uid.to_owned(),
        region_badge: None,
        union_level,
        world_level,
        avatar,
    }
}

fn build_sorted_role_cards(
    entries: &[RosterEntry],
    updated_ids: &BTreeSet<u32>,
    failed_ids: &BTreeSet<u32>,
    scoring: &ScoringArchive,
    scoring_config: &ScoringConfigSnapshot,
    avatars: &BTreeMap<u32, Image>,
    element_icons: &BTreeMap<u32, Image>,
) -> Vec<RefreshRoleCard> {
    let mut cards: Vec<RefreshRoleCard> = entries
        .iter()
        .map(|entry| {
            let role_id = entry.summary.role_id;
            let chain_count = entry
                .snapshot
                .as_ref()
                .map(|snap| snap.detail.chain_count() as u32)
                .or(entry.summary.chain_unlock_num)
                .unwrap_or(0);
            let (echo_score, echo_grade) = entry
                .snapshot
                .as_ref()
                .and_then(|snap| {
                    match ScoreView::calculate_with_configuration(
                        scoring,
                        &snap.detail,
                        scoring_config,
                    ) {
                        ScoreView::Available(proj) if proj.total_score > 0.0 => {
                            let grade = proj.total_grade.label().to_owned();
                            Some((Some(proj.total_score), Some(grade)))
                        }
                        _ => None,
                    }
                })
                .unwrap_or((None, None));
            RefreshRoleCard {
                role_id,
                name: entry.summary.role_name.clone(),
                level: entry.summary.level,
                stars: entry.summary.star_level,
                chain_count,
                echo_score,
                echo_grade,
                updated: updated_ids.contains(&role_id),
                failed: failed_ids.contains(&role_id),
                avatar: avatars.get(&role_id).cloned(),
                element_icon: element_icons.get(&entry.summary.attribute_id).cloned(),
            }
        })
        .collect();

    // 排序规则：本次更新置顶 -> 有声骸评分优先且高分在前 -> 等级高在前 -> 星级高在前 -> 角色 ID 升序
    cards.sort_by(|a, b| {
        b.updated
            .cmp(&a.updated)
            .then_with(|| {
                let sa = a.echo_score.unwrap_or(-1.0);
                let sb = b.echo_score.unwrap_or(-1.0);
                sb.total_cmp(&sa)
            })
            .then_with(|| b.level.cmp(&a.level))
            .then_with(|| b.stars.cmp(&a.stars))
            .then_with(|| a.role_id.cmp(&b.role_id))
    });
    cards
}

fn is_s_or_above(grade: Option<&str>) -> bool {
    matches!(grade, Some("S" | "SS" | "SSS" | "ACE"))
}

/// 渲染并按宿主图片输出设置编码刷新总览图。
pub(crate) fn render_refresh_overview_with_output(
    data: &RefreshOverviewData,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_refresh_overview(data)?;
    encode_canvas(canvas, output)
}

/// 渲染刷新面板 / 角色面板总览六列白瓷轻奢画布。
pub(crate) fn render_refresh_overview(data: &RefreshOverviewData) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    // 使用中性温暖香槟金色板，确保不同属性角色同屏时不偏色、不抢戏
    let palette = ElementPalette::for_attribute(4);

    let header_top = 34.0;
    let banner_y = header_top + player_capsule_header_height(CONTENT_W);
    let banner_h = 134.0;
    let guide_y = banner_y + banner_h + 16.0;
    let guide_h = 56.0;
    let sections_start_y = guide_y + guide_h + 26.0;

    // 切分「本次更新」与「其余已收录角色」两组（仅当刷新模式且两组皆非空时分区展示）
    let (updated_roles, rest_roles): (Vec<&RefreshRoleCard>, Vec<&RefreshRoleCard>) =
        if matches!(data.mode, RefreshCardMode::Refresh { .. }) {
            let upd: Vec<_> = data.roles.iter().filter(|r| r.updated).collect();
            let rest: Vec<_> = data.roles.iter().filter(|r| !r.updated).collect();
            if !upd.is_empty() && !rest.is_empty() {
                (upd, rest)
            } else {
                (Vec::new(), data.roles.iter().collect())
            }
        } else {
            (Vec::new(), data.roles.iter().collect())
        };

    let grid_height_for = |count: usize| -> f32 {
        if count == 0 {
            return 120.0;
        }
        let rows = count.div_ceil(REFRESH_GRID_COLS);
        rows as f32 * CARD_H + rows.saturating_sub(1) as f32 * GAP_Y
    };

    let mut cursor_y = sections_start_y;
    if !updated_roles.is_empty() {
        cursor_y += 78.0 + grid_height_for(updated_roles.len()) + 34.0;
    }
    cursor_y += 78.0 + grid_height_for(rest_roles.len()) + 28.0;

    let footer_y = cursor_y;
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

    // 2. 刷新状态与登录态摘要条
    draw_refresh_summary_banner(
        &mut canvas,
        fonts,
        &palette,
        data,
        Rect::new(MARGIN_X, banner_y, CONTENT_W, banner_h),
    );

    // 2.5 下一步操作指引条（醒目展示推荐面板指令与常用快捷入口）
    draw_next_step_guide_bar(
        &mut canvas,
        fonts,
        &palette,
        data,
        Rect::new(MARGIN_X, guide_y, CONTENT_W, guide_h),
    );

    // 3. 角色六列卡片矩阵
    let mut y = sections_start_y;
    if !updated_roles.is_empty() {
        let note = format!("共 {} 位 · 按声骸评分排序", updated_roles.len());
        let grid_y = draw_section_header(
            &mut canvas,
            fonts,
            &palette,
            MARGIN_X,
            y,
            CONTENT_W,
            "本次已更新",
            Some(&note),
            None,
            false,
        );
        draw_role_grid(&mut canvas, fonts, &palette, &updated_roles, grid_y);
        y = grid_y + grid_height_for(updated_roles.len()) + 34.0;

        let rest_note = format!("共 {} 位 · 沿用已有面板", rest_roles.len());
        let rest_grid_y = draw_section_header(
            &mut canvas,
            fonts,
            &palette,
            MARGIN_X,
            y,
            CONTENT_W,
            "未变动角色",
            Some(&rest_note),
            None,
            false,
        );
        draw_role_grid(&mut canvas, fonts, &palette, &rest_roles, rest_grid_y);
    } else {
        let (title, note) = match &data.mode {
            RefreshCardMode::Refresh {
                page, total_pages, ..
            } => {
                let page_suffix = if *total_pages > 1 {
                    format!(" · 第 {page}/{total_pages} 页")
                } else {
                    String::new()
                };
                (
                    "已保存角色面板",
                    format!("共 {} 位 · 按声骸评分排序{page_suffix}", rest_roles.len()),
                )
            }
            RefreshCardMode::RosterList { page, total_pages } => (
                "全部角色面板",
                format!(
                    "第 {page}/{total_pages} 页 · 共 {} 位角色",
                    data.total_roles
                ),
            ),
        };
        let grid_y = draw_section_header(
            &mut canvas,
            fonts,
            &palette,
            MARGIN_X,
            y,
            CONTENT_W,
            title,
            Some(&note),
            None,
            false,
        );
        if rest_roles.is_empty() {
            draw_empty_roster_notice(&mut canvas, fonts, &palette, grid_y);
        } else {
            draw_role_grid(&mut canvas, fonts, &palette, &rest_roles, grid_y);
        }
    }

    // 4. 统一 nuono 品牌页脚
    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, footer_y, CONTENT_W);

    Ok(canvas)
}

/// 顶部刷新状态焦点横条的视觉主题规格。
struct BannerTheme {
    title: &'static str,
    title_color: Color,
    accent_color: Color,
    accent_hex: &'static str,
    wash_start: Color,
    border_color: Color,
    medallion_bg_hex: &'static str,
    kpi_bg: Color,
    kpi_border: Color,
    kpi_num_color: Color,
    glyph_kind: BannerGlyph,
    subtitle_prefix: String,
    subtitle_suffix: &'static str,
}

#[derive(Clone, Copy)]
enum BannerGlyph {
    Success,
    Unchanged,
    PartialError,
    Failed,
    OverseasRestore,
    RosterOverview,
}

/// 绘制顶部刷新结果与登录态焦点横条（第一视觉重点：柔光主题底纹 + 状态圆形徽标 + 主次分明 KPI 卡）。
fn draw_refresh_summary_banner(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &RefreshOverviewData,
    rect: Rect,
) {
    let theme = match &data.mode {
        RefreshCardMode::Refresh {
            updated_count,
            failed_count,
            is_overseas_restore,
            ..
        } => {
            if *is_overseas_restore {
                BannerTheme {
                    title: "抓包面板已恢复",
                    title_color: Color::from_hex(0x125D70),
                    accent_color: Color::from_hex(0x1E8CA3),
                    accent_hex: "#1E8CA3",
                    wash_start: Color::from_hex(0xE4F5F9),
                    border_color: Color::from_hex(0x9ECEDB),
                    medallion_bg_hex: "#DDF1F6",
                    kpi_bg: Color::from_hex(0xEBF7FA),
                    kpi_border: Color::from_hex(0xA4D2DF),
                    kpi_num_color: Color::from_hex(0x16748A),
                    glyph_kind: BannerGlyph::OverseasRestore,
                    subtitle_prefix: "已从国际服抓包数据恢复 · 发送 ".to_owned(),
                    subtitle_suffix: " 查看角色完整详情",
                }
            } else if *failed_count > 0 && *updated_count > 0 {
                BannerTheme {
                    title: "部分刷新异常",
                    title_color: Color::from_hex(0x9A5608),
                    accent_color: Color::from_hex(0xD48218),
                    accent_hex: "#D48218",
                    wash_start: Color::from_hex(0xFDF2DF),
                    border_color: Color::from_hex(0xE5C083),
                    medallion_bg_hex: "#FAE8C8",
                    kpi_bg: Color::from_hex(0xFDF4E5),
                    kpi_border: Color::from_hex(0xE4BE80),
                    kpi_num_color: Color::from_hex(0xB8620B),
                    glyph_kind: BannerGlyph::PartialError,
                    subtitle_prefix: format!(
                        "{failed_count} 位拉取异常、{updated_count} 位已更新 · 发送 "
                    ),
                    subtitle_suffix: " 查看详情",
                }
            } else if *failed_count > 0 {
                BannerTheme {
                    title: "面板刷新失败",
                    title_color: Color::from_hex(0xAC2B22),
                    accent_color: Color::from_hex(0xC83A2F),
                    accent_hex: "#C83A2F",
                    wash_start: Color::from_hex(0xFCEAE7),
                    border_color: Color::from_hex(0xE6A8A2),
                    medallion_bg_hex: "#F8DAD5",
                    kpi_bg: Color::from_hex(0xFDF0EE),
                    kpi_border: Color::from_hex(0xE5ABA5),
                    kpi_num_color: Color::from_hex(0xBD2F25),
                    glyph_kind: BannerGlyph::Failed,
                    subtitle_prefix: "拉取失败，请检查登录态或稍后重试 · 发送 ".to_owned(),
                    subtitle_suffix: " 查看缓存",
                }
            } else if *updated_count > 0 {
                BannerTheme {
                    title: "面板刷新完成",
                    title_color: palette.text_primary,
                    accent_color: Color::from_hex(0xC89328),
                    accent_hex: "#C89328",
                    wash_start: Color::from_hex(0xFAF2DF),
                    border_color: Color::from_hex(0xDEC184),
                    medallion_bg_hex: "#F5E7C6",
                    kpi_bg: Color::from_hex(0xFBF5E6),
                    kpi_border: Color::from_hex(0xDFC48A),
                    kpi_num_color: Color::from_hex(0xB67F18),
                    glyph_kind: BannerGlyph::Success,
                    subtitle_prefix: format!("本次同步 {updated_count} 位角色变动 · 发送 "),
                    subtitle_suffix: " 查看完整声骸详情",
                }
            } else {
                BannerTheme {
                    title: "数据未更新",
                    title_color: Color::from_hex(0xB22D23),
                    accent_color: Color::from_hex(0xCC3C31),
                    accent_hex: "#CC3C31",
                    wash_start: Color::from_hex(0xFDECE8),
                    border_color: Color::from_hex(0xE7ACA6),
                    medallion_bg_hex: "#F9DCD7",
                    kpi_bg: Color::from_hex(0xFDF1EF),
                    kpi_border: Color::from_hex(0xE6AEA8),
                    kpi_num_color: Color::from_hex(0xBD2F25),
                    glyph_kind: BannerGlyph::Unchanged,
                    subtitle_prefix: "未检测到新变动 · 发送 ".to_owned(),
                    subtitle_suffix: " 查看已有面板，换装后稍候再试",
                }
            }
        }
        RefreshCardMode::RosterList { .. } => BannerTheme {
            title: "角色面板总览",
            title_color: palette.text_primary,
            accent_color: Color::from_hex(0xB88C3B),
            accent_hex: "#B88C3B",
            wash_start: Color::from_hex(0xF5F0E4),
            border_color: Color::from_hex(0xD9C7A1),
            medallion_bg_hex: "#EFE6D2",
            kpi_bg: Color::from_hex(0xF8F4EA),
            kpi_border: Color::from_hex(0xDACAA6),
            kpi_num_color: palette.text_primary,
            glyph_kind: BannerGlyph::RosterOverview,
            subtitle_prefix: "发送 ".to_owned(),
            subtitle_suffix: " 可查看该角色的完整面板与声骸详情",
        },
    };

    // 1. 底座柔影 + 原生离屏画布渲染状态主题柔光渐变、声波同心细环与左侧状态彩条（严丝合缝贴齐圆角边缘）
    draw_glass_panel(canvas, rect, 18.0, palette, true);
    let bw = rect.width.round() as u32;
    let bh = rect.height.round() as u32;
    if let Ok(mut bg) = Canvas::new(bw, bh, Color::WHITE) {
        let grad =
            LinearGradient::horizontal(0.0, rect.width * 0.62, theme.wash_start, Color::WHITE);
        bg.fill_linear_gradient(
            Rect::new(0.0, 0.0, rect.width, rect.height),
            Radius::ZERO,
            &grad,
        );
        // 围绕左侧状态徽标铺设极淡同心声波细环，呼应鸣潮声波视觉语言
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
        // 左侧紧贴圆角边界的 7px 状态色竖条，一眼锚定当前状态语义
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

    // 2. 左侧 58×58 圆形状态徽章（视觉第一锚点）
    draw_banner_status_medallion(
        canvas,
        rect.x + 56.0,
        rect.y + rect.height / 2.0,
        theme.glyph_kind,
        theme.accent_hex,
        theme.medallion_bg_hex,
    );

    // 3. 中部主标题 + 3 态登录胶囊 + 场景化操作说明
    let text_x = rect.x + 102.0;
    let title_metrics = canvas.draw_text_fast(
        fonts,
        theme.title,
        text_x,
        rect.y + 24.0,
        &TextStyle::new(35.0, theme.title_color).weight(FontWeight::Bold),
    );

    let (auth_label, pill_bg, pill_border, dot_color, pill_fg) = data.auth_status.visual_style();
    let pill_x = text_x + title_metrics.width + 18.0;
    let pill_y = rect.y + 30.0;
    let pill_h = 31.0;
    let text_w: f32 = auth_label
        .chars()
        .map(|c| if c.is_ascii() || c == '·' { 7.5 } else { 15.5 })
        .sum();
    let pill_w = (text_w + 38.0).max(132.0);
    canvas.fill_rounded_rect(
        Rect::new(pill_x, pill_y, pill_w, pill_h),
        Radius::uniform(15.5),
        pill_bg,
    );
    canvas.stroke_rounded_rect(
        Rect::new(pill_x, pill_y, pill_w, pill_h),
        Radius::uniform(15.5),
        Stroke::new(1.2, pill_border),
    );
    canvas.fill_circle(pill_x + 15.0, pill_y + pill_h / 2.0, 4.3, dot_color);
    canvas.draw_text_fast(
        fonts,
        &auth_label,
        pill_x + 26.0,
        pill_y + pill_h / 2.0,
        &TextStyle::new(15.5, pill_fg)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );

    // 底部场景指引行（放大字号，突出快捷面板指令）
    let hint_name = data.featured_hint_name.as_deref().unwrap_or("卡提希娅");
    let hint_y = rect.y + 82.0;
    let m1 = canvas.draw_text_fast(
        fonts,
        &theme.subtitle_prefix,
        text_x,
        hint_y,
        &TextStyle::new(19.0, palette.text_muted),
    );
    let cmd_text = format!("ww{hint_name}面板");
    let m2 = canvas.draw_text_fast(
        fonts,
        &cmd_text,
        text_x + m1.width,
        hint_y,
        &TextStyle::new(19.0, palette.gold_bright).weight(FontWeight::Bold),
    );
    canvas.draw_text_fast(
        fonts,
        theme.subtitle_suffix,
        text_x + m1.width + m2.width,
        hint_y,
        &TextStyle::new(19.0, palette.text_muted),
    );

    // 4. 右侧主次分明 KPI 指标组：首项放入状态柔色焦点卡，后两项以清爽竖线分隔
    struct BannerKpi {
        label: &'static str,
        value: String,
        color: Color,
    }
    let kpi = |label: &'static str, value: String, color: Color| BannerKpi {
        label,
        value,
        color,
    };
    let (primary_kpi, secondary_kpis): (BannerKpi, [BannerKpi; 2]) = match &data.mode {
        RefreshCardMode::Refresh {
            updated_count,
            failed_count,
            ..
        } => {
            if *failed_count > 0 {
                (
                    kpi("刷新异常", failed_count.to_string(), theme.kpi_num_color),
                    [
                        kpi(
                            "本次更新",
                            updated_count.to_string(),
                            if *updated_count > 0 {
                                palette.gold_bright
                            } else {
                                palette.text_muted
                            },
                        ),
                        kpi(
                            "已保存角色",
                            data.total_roles.to_string(),
                            palette.text_primary,
                        ),
                    ],
                )
            } else {
                (
                    kpi("本次更新", updated_count.to_string(), theme.kpi_num_color),
                    [
                        kpi(
                            "已保存角色",
                            data.total_roles.to_string(),
                            palette.text_primary,
                        ),
                        kpi(
                            "S级及以上",
                            data.s_plus_count.to_string(),
                            palette.gold_bright,
                        ),
                    ],
                )
            }
        }
        RefreshCardMode::RosterList { .. } => (
            kpi(
                "已保存角色",
                data.total_roles.to_string(),
                theme.kpi_num_color,
            ),
            [
                kpi(
                    "S级及以上",
                    data.s_plus_count.to_string(),
                    palette.gold_bright,
                ),
                kpi(
                    "最高声骸分",
                    data.top_score
                        .map(|s| format!("{s:.1}"))
                        .unwrap_or_else(|| "--".to_owned()),
                    palette.gold_bright,
                ),
            ],
        ),
    };

    let focus_w = 126.0;
    let sec_w = 122.0;
    let focus_x = rect.x + rect.width - focus_w - sec_w * 2.0 - 20.0;
    let focus_rect = Rect::new(focus_x, rect.y + 21.0, focus_w, rect.height - 42.0);
    canvas.fill_rounded_rect(focus_rect, Radius::uniform(13.0), theme.kpi_bg);
    canvas.stroke_rounded_rect(
        focus_rect,
        Radius::uniform(13.0),
        Stroke::new(1.3, theme.kpi_border),
    );
    let focus_cx = focus_rect.x + focus_rect.width / 2.0;
    canvas.draw_text_fast(
        fonts,
        primary_kpi.label,
        focus_cx,
        focus_rect.y + 13.0,
        &TextStyle::new(16.5, theme.title_color)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::CenterTop),
    );
    canvas.draw_text_fast(
        fonts,
        &primary_kpi.value,
        focus_cx,
        focus_rect.y + 39.0,
        &TextStyle::new(40.0, primary_kpi.color)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::CenterTop),
    );

    let sec_start_x = focus_x + focus_w + 8.0;
    for (idx, item) in secondary_kpis.iter().enumerate() {
        let col_x = sec_start_x + idx as f32 * sec_w;
        if idx > 0 {
            canvas.stroke_line(
                Point::new(col_x, rect.y + 32.0),
                Point::new(col_x, rect.y + rect.height - 32.0),
                Stroke::new(1.1, Color::rgba(184, 146, 82, 54)),
            );
        }
        let cx = col_x + sec_w / 2.0;
        canvas.draw_text_fast(
            fonts,
            item.label,
            cx,
            rect.y + 34.0,
            &TextStyle::new(16.5, palette.text_muted).anchor(TextAnchor::CenterTop),
        );
        canvas.draw_text_fast(
            fonts,
            &item.value,
            cx,
            rect.y + 62.0,
            &TextStyle::new(34.0, item.color)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::CenterTop),
        );
    }
}

/// 绘制刷新状态条下方的快捷操作引导条，明确提示用户下一步可发送的指令。
fn draw_next_step_guide_bar(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &RefreshOverviewData,
    rect: Rect,
) {
    draw_glass_panel(canvas, rect, 14.0, palette, false);

    let cy = rect.y + rect.height / 2.0;
    draw_diamond(canvas, rect.x + 24.0, cy, 4.2, palette.gold_bright);

    let mut x = rect.x + 40.0;
    let lead = canvas.draw_text_fast(
        fonts,
        "可发送",
        x,
        cy,
        &TextStyle::new(21.0, palette.text_secondary)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );
    x += lead.width + 12.0;

    let hint_name = data.featured_hint_name.as_deref().unwrap_or("卡提希娅");
    let primary_cmd = format!("ww{hint_name}面板");
    let primary_text_w: f32 = primary_cmd
        .chars()
        .map(|c| if c.is_ascii() { 11.5 } else { 21.5 })
        .sum();
    let pill_h = 36.0;
    let pill_w = (primary_text_w + 28.0).max(132.0);
    let primary_pill = Rect::new(x, cy - pill_h / 2.0, pill_w, pill_h);
    canvas.fill_rounded_rect(
        primary_pill,
        Radius::uniform(18.0),
        Color::rgba(184, 146, 82, 28),
    );
    canvas.stroke_rounded_rect(
        primary_pill,
        Radius::uniform(18.0),
        Stroke::new(1.2, Color::rgba(184, 146, 82, 118)),
    );
    canvas.draw_text_fast(
        fonts,
        &primary_cmd,
        primary_pill.x + primary_pill.width / 2.0,
        cy,
        &TextStyle::new(21.0, palette.gold_bright)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    x += pill_w + 12.0;

    canvas.draw_text_fast(
        fonts,
        "查看该角色具体面板与伤害",
        x,
        cy,
        &TextStyle::new(21.0, palette.text_secondary)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    // 右侧并列展示常用快捷入口胶囊
    let chips = ["ww帮助", "ww深塔", "ww体力"];
    let mut right_x = rect.x + rect.width - 20.0;
    for chip in chips {
        let chip_text_w: f32 = chip
            .chars()
            .map(|c| if c.is_ascii() { 10.5 } else { 19.0 })
            .sum();
        let chip_w = (chip_text_w + 26.0).max(88.0);
        let chip_h = 34.0;
        let chip_rect = Rect::new(right_x - chip_w, cy - chip_h / 2.0, chip_w, chip_h);
        canvas.fill_rounded_rect(
            chip_rect,
            Radius::uniform(17.0),
            Color::rgba(244, 241, 234, 235),
        );
        canvas.stroke_rounded_rect(
            chip_rect,
            Radius::uniform(17.0),
            Stroke::new(1.1, Color::rgba(184, 146, 82, 76)),
        );
        canvas.draw_text_fast(
            fonts,
            chip,
            chip_rect.x + chip_rect.width / 2.0,
            cy,
            &TextStyle::new(19.0, palette.text_secondary)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::Center),
        );
        right_x = chip_rect.x - 10.0;
    }
}

/// 在顶部状态条左侧绘制 58×58 圆形矢量状态徽章。
fn draw_banner_status_medallion(
    canvas: &mut Canvas,
    cx: f32,
    cy: f32,
    kind: BannerGlyph,
    accent_hex: &str,
    bg_hex: &str,
) {
    let glyph = match kind {
        BannerGlyph::Success => format!(
            r##"<path d="M 19 30.5 L 26.5 38 L 40 22.5" fill="none" stroke="{accent_hex}" stroke-width="4.2" stroke-linecap="round" stroke-linejoin="round"/>"##
        ),
        BannerGlyph::Unchanged => format!(
            r##"<line x1="29" y1="18.5" x2="29" y2="32.5" stroke="{accent_hex}" stroke-width="4.4" stroke-linecap="round"/>
<circle cx="29" cy="40.5" r="2.7" fill="{accent_hex}"/>"##
        ),
        BannerGlyph::PartialError => format!(
            r##"<path d="M 29 16.5 L 42 39.5 L 16 39.5 Z" fill="none" stroke="{accent_hex}" stroke-width="3.2" stroke-linejoin="round"/>
<line x1="29" y1="24.5" x2="29" y2="32.0" stroke="{accent_hex}" stroke-width="3.0" stroke-linecap="round"/>
<circle cx="29" cy="36.0" r="1.8" fill="{accent_hex}"/>"##
        ),
        BannerGlyph::Failed => format!(
            r##"<line x1="20.5" y1="20.5" x2="37.5" y2="37.5" stroke="{accent_hex}" stroke-width="4.2" stroke-linecap="round"/>
<line x1="37.5" y1="20.5" x2="20.5" y2="37.5" stroke="{accent_hex}" stroke-width="4.2" stroke-linecap="round"/>"##
        ),
        BannerGlyph::OverseasRestore => format!(
            r##"<path d="M 38.5 26.5 A 10.5 10.5 0 1 0 36.5 36.0" fill="none" stroke="{accent_hex}" stroke-width="3.6" stroke-linecap="round"/>
<path d="M 39.5 19.0 L 39.5 27.5 L 31.0 27.5" fill="none" stroke="{accent_hex}" stroke-width="3.4" stroke-linecap="round" stroke-linejoin="round"/>"##
        ),
        BannerGlyph::RosterOverview => format!(
            r##"<rect x="18.5" y="18.5" width="8.5" height="8.5" rx="2.2" fill="{accent_hex}"/>
<rect x="31.0" y="18.5" width="8.5" height="8.5" rx="2.2" fill="{accent_hex}" fill-opacity="0.72"/>
<rect x="18.5" y="31.0" width="8.5" height="8.5" rx="2.2" fill="{accent_hex}" fill-opacity="0.72"/>
<rect x="31.0" y="31.0" width="8.5" height="8.5" rx="2.2" fill="{accent_hex}"/>"##
        ),
    };

    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 58 58" width="58" height="58">
  <circle cx="29" cy="29" r="27" fill="{bg_hex}"/>
  <circle cx="29" cy="29" r="27" fill="none" stroke="{accent_hex}" stroke-opacity="0.34" stroke-width="1.6"/>
  <circle cx="29" cy="29" r="23.5" fill="none" stroke="#FFFFFF" stroke-opacity="0.75" stroke-width="1.1"/>
  {glyph}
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

/// 绘制六列角色网格。
fn draw_role_grid(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    roles: &[&RefreshRoleCard],
    start_y: f32,
) {
    for (idx, role) in roles.iter().enumerate() {
        let col = idx % REFRESH_GRID_COLS;
        let row = idx / REFRESH_GRID_COLS;
        let x = MARGIN_X + col as f32 * (CARD_W + GAP_X);
        let y = start_y + row as f32 * (CARD_H + GAP_Y);
        draw_role_tile(
            canvas,
            fonts,
            palette,
            role,
            Rect::new(x, y, CARD_W, CARD_H),
        );
    }
}

/// 绘制单张 `178 × 222` 白瓷轻奢角色卡（圆形头像 + 右侧六段弧形共鸣链刻度 + 声骸总分与声波棱镜评级标）。
fn draw_role_tile(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    role: &RefreshRoleCard,
    rect: Rect,
) {
    let radius = 14.0;
    let is_five_star = role.stars >= 5;
    draw_glass_panel(canvas, rect, radius, palette, role.updated && is_five_star);

    // 1. 上半部圆形头像舞台（圆心略向左微移 6px，为右侧 6 段弧形共鸣链刻度留出均衡呼吸感）
    let avatar_cx = rect.x + rect.width / 2.0 - 6.0;
    let avatar_cy = rect.y + 70.0;
    let avatar_r = 52.0_f32;
    let avatar_d = (avatar_r * 2.0).round() as u32;

    // 圆形头像柔和星级底衬（5★ 暖香槟金 / 4★ 柔和曜紫）
    let (ring_color, aura_hex) = if role.stars >= 5 {
        (Color::from_hex(0xD2A74E), "#DFB968")
    } else {
        (Color::from_hex(0x9A68C8), "#A97CD6")
    };
    let aura_svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 166 136" width="166" height="136">
  <defs>
    <radialGradient id="ra" cx="46%" cy="52%" r="52%">
      <stop offset="0%" stop-color="{aura_hex}" stop-opacity="0.22"/>
      <stop offset="68%" stop-color="{aura_hex}" stop-opacity="0.06"/>
      <stop offset="100%" stop-color="{aura_hex}" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect width="166" height="136" fill="url(#ra)"/>
</svg>"##
    );
    if let Ok(aura_icon) = SvgIcon::from_viewbox_padded(aura_svg.as_bytes(), 166, 136, 0.0) {
        canvas.paste_svg(
            &aura_icon,
            (rect.x + 6.0).round() as i32,
            (rect.y + 2.0).round() as i32,
        );
    }

    // 圆形头像内容（裁切为正圆后居中贴入）
    if let Ok(mut circle_box) = Canvas::new(avatar_d, avatar_d, Color::from_hex(0xFAF6EC)) {
        let (bg_top, bg_bot) = if role.stars >= 5 {
            (Color::from_hex(0xFCF8EE), Color::from_hex(0xEFE1C2))
        } else {
            (Color::from_hex(0xF6F2FA), Color::from_hex(0xE2D5F0))
        };
        let bg_grad = LinearGradient::vertical(0.0, avatar_d as f32, bg_top, bg_bot);
        circle_box.fill_linear_gradient(
            Rect::new(0.0, 0.0, avatar_d as f32, avatar_d as f32),
            Radius::ZERO,
            &bg_grad,
        );
        if let Some(avatar) = &role.avatar {
            if let Ok(fitted) =
                avatar.resize_fit(avatar_d, avatar_d, FitMode::Cover, ResizeFilter::Lanczos3)
            {
                circle_box.paste(&fitted, 0, 0);
            }
        } else {
            let initial: String = role.name.chars().take(1).collect();
            circle_box.draw_text_fast(
                fonts,
                &initial,
                avatar_r,
                avatar_r,
                &TextStyle::new(42.0, Color::rgba(140, 120, 86, 130))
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

    // 头像精致星级细环（内白高光 + 外星级色环）
    canvas.stroke_circle(avatar_cx, avatar_cy, avatar_r, Stroke::new(2.1, ring_color));
    canvas.stroke_circle(
        avatar_cx,
        avatar_cy,
        avatar_r - 2.0,
        Stroke::new(1.0, Color::rgba(255, 255, 255, 185)),
    );

    // 2. 右侧 6 段弧形共鸣链刻度（紧贴圆形头像右弧线，自上而下依次点亮 1~6 链）
    draw_chain_arc_gauge(
        canvas,
        avatar_cx,
        avatar_cy,
        avatar_r + 9.5,
        4.4,
        role.chain_count,
    );

    // 左上角高清彩色属性图标（无黑灰圆底，直接清晰直贴）
    if let Some(elem) = &role.element_icon
        && let Ok(resized) = elem.resize_fit(28, 28, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let badge_cx = rect.x + 22.0;
        let badge_cy = rect.y + 22.0;
        canvas.paste(
            &resized,
            (badge_cx - resized.width() as f32 / 2.0).round() as i32,
            (badge_cy - resized.height() as f32 / 2.0).round() as i32,
        );
    }

    // 本次更新 / 刷新异常左下角轻巧角标（浮于头像左下侧，不压脸）
    if role.updated {
        let pill = Rect::new(rect.x + 9.0, rect.y + 104.0, 46.0, 19.0);
        canvas.fill_rounded_rect(pill, Radius::uniform(6.0), Color::from_hex(0xCE8E1C));
        canvas.draw_text_fast(
            fonts,
            "已更新",
            pill.x + pill.width / 2.0,
            pill.y + pill.height / 2.0,
            &TextStyle::new(12.0, Color::WHITE)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    } else if role.failed {
        let pill = Rect::new(rect.x + 9.0, rect.y + 104.0, 46.0, 19.0);
        canvas.fill_rounded_rect(pill, Radius::uniform(6.0), Color::from_hex(0xB8392E));
        canvas.draw_text_fast(
            fonts,
            "未刷新",
            pill.x + pill.width / 2.0,
            pill.y + pill.height / 2.0,
            &TextStyle::new(12.0, Color::WHITE)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }

    // 3. 下半部纯白信息区：角色名 + 右侧 Lv.90 + 细金分隔线 + 声骸总分 & 微型声波棱镜评级标
    let name_y = rect.y + 145.0;
    canvas.draw_text_fast(
        fonts,
        &role.name,
        rect.x + 12.0,
        name_y,
        &TextStyle::new(18.5, palette.text_primary)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter)
            .max_width(rect.width - 68.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("Lv.{}", role.level),
        rect.x + rect.width - 12.0,
        name_y + 0.5,
        &TextStyle::new(14.5, palette.text_muted)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::RightCenter),
    );

    let divider_color = if is_five_star {
        Color::rgba(184, 146, 82, 48)
    } else {
        Color::rgba(154, 104, 200, 62)
    };
    canvas.stroke_line(
        Point::new(rect.x + 12.0, rect.y + 163.0),
        Point::new(rect.x + rect.width - 12.0, rect.y + 163.0),
        Stroke::new(1.0, divider_color),
    );

    let score_cy = rect.y + 193.0;
    if let (Some(score), Some(grade)) = (role.echo_score, role.echo_grade.as_deref()) {
        let (_, _, score_color) = grade_palette(grade, palette);
        canvas.draw_text_fast(
            fonts,
            &format!("{score:.2}"),
            rect.x + 12.0,
            score_cy,
            &TextStyle::new(24.0, score_color)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        // 右下角复用声波棱镜透明评级标（微缩呈现）
        draw_grade_medallion(
            canvas,
            fonts,
            palette,
            rect.x + rect.width - 28.0,
            score_cy - 1.0,
            18.0,
            grade,
        );
    } else {
        canvas.draw_text_fast(
            fonts,
            "暂未评分",
            rect.x + 12.0,
            score_cy,
            &TextStyle::new(15.0, palette.text_muted).anchor(TextAnchor::LeftCenter),
        );
    }

    // 按角色星级区分卡片外框色：五星鎏金、四星曜紫（本次刚更新时描边更醒目）
    if is_five_star {
        if role.updated {
            canvas.stroke_rounded_rect(
                rect,
                Radius::uniform(radius),
                Stroke::new(1.9, Color::from_hex(0xD09D3E)),
            );
        }
    } else {
        let (stroke_w, stroke_color) = if role.updated {
            (1.9, Color::from_hex(0x9A68C8))
        } else {
            (1.4, Color::from_hex(0xB993DE))
        };
        canvas.stroke_rounded_rect(
            rect,
            Radius::uniform(radius),
            Stroke::new(stroke_w, stroke_color),
        );
    }
}

fn draw_empty_roster_notice(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    y: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, 110.0);
    draw_glass_panel(canvas, rect, 14.0, palette, false);
    canvas.draw_text_fast(
        fonts,
        "当前尚无已保存的角色面板，请先登录并发送 ww刷新全部面板",
        rect.x + rect.width / 2.0,
        rect.y + rect.height / 2.0,
        &TextStyle::new(22.0, palette.text_muted).anchor(TextAnchor::Center),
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
    fn render_refresh_overview_preview() -> Result<()> {
        let local_res =
            Path::new("data/wuwann/resources");
        let kit_assets = Path::new("/Users/nuono/nuonobot/ww-panel-arc-orbit-kit/assets");
        let load_elem = crate::render::theme::element_badge_image;
        let load_avatar = |id: u32| -> Option<Image> {
            load_optional_image(local_res.join(format!("waves_avatar/role_head_{id}.png")))
        };

        struct SampleRole {
            id: u32,
            name: &'static str,
            level: u32,
            stars: u32,
            attr: u32,
            chain: u32,
            score: Option<f64>,
            updated: bool,
        }
        let sample_defs = [
            // 本次更新（6 位，覆盖 ACE / SSS / SS / S / A）
            SampleRole {
                id: 1409,
                name: "卡提希娅",
                level: 90,
                stars: 5,
                attr: 4,
                chain: 3,
                score: Some(223.45),
                updated: true,
            },
            SampleRole {
                id: 1603,
                name: "椿",
                level: 90,
                stars: 5,
                attr: 6,
                chain: 6,
                score: Some(212.80),
                updated: true,
            },
            SampleRole {
                id: 1304,
                name: "今汐",
                level: 90,
                stars: 5,
                attr: 5,
                chain: 2,
                score: Some(196.40),
                updated: true,
            },
            SampleRole {
                id: 1205,
                name: "长离",
                level: 90,
                stars: 5,
                attr: 2,
                chain: 1,
                score: Some(182.15),
                updated: true,
            },
            SampleRole {
                id: 1107,
                name: "珂莱塔",
                level: 90,
                stars: 5,
                attr: 1,
                chain: 0,
                score: Some(179.27),
                updated: true,
            },
            SampleRole {
                id: 1505,
                name: "守岸人",
                level: 90,
                stars: 5,
                attr: 5,
                chain: 2,
                score: Some(152.60),
                updated: true,
            },
            // 其余已收录角色（12 位，覆盖 S / A / B / C / 未评分）
            SampleRole {
                id: 1506,
                name: "菲比",
                level: 90,
                stars: 5,
                attr: 5,
                chain: 1,
                score: Some(186.90),
                updated: false,
            },
            SampleRole {
                id: 1206,
                name: "布兰特",
                level: 90,
                stars: 5,
                attr: 2,
                chain: 0,
                score: Some(176.30),
                updated: false,
            },
            SampleRole {
                id: 1606,
                name: "坎特蕾拉",
                level: 90,
                stars: 5,
                attr: 6,
                chain: 4,
                score: Some(168.50),
                updated: false,
            },
            SampleRole {
                id: 1507,
                name: "赞妮",
                level: 90,
                stars: 5,
                attr: 5,
                chain: 0,
                score: Some(158.42),
                updated: false,
            },
            SampleRole {
                id: 1407,
                name: "夏空",
                level: 90,
                stars: 5,
                attr: 4,
                chain: 0,
                score: Some(149.10),
                updated: false,
            },
            SampleRole {
                id: 1207,
                name: "露帕",
                level: 90,
                stars: 5,
                attr: 2,
                chain: 0,
                score: Some(142.85),
                updated: false,
            },
            SampleRole {
                id: 1105,
                name: "折枝",
                level: 90,
                stars: 5,
                attr: 1,
                chain: 0,
                score: Some(136.20),
                updated: false,
            },
            SampleRole {
                id: 1404,
                name: "忌炎",
                level: 90,
                stars: 5,
                attr: 4,
                chain: 1,
                score: Some(124.75),
                updated: false,
            },
            SampleRole {
                id: 1305,
                name: "相里要",
                level: 90,
                stars: 5,
                attr: 3,
                chain: 0,
                score: Some(112.40),
                updated: false,
            },
            SampleRole {
                id: 1102,
                name: "散华",
                level: 80,
                stars: 4,
                attr: 1,
                chain: 6,
                score: Some(94.60),
                updated: false,
            },
            SampleRole {
                id: 1503,
                name: "维里奈",
                level: 80,
                stars: 5,
                attr: 5,
                chain: 6,
                score: Some(78.30),
                updated: false,
            },
            SampleRole {
                id: 1405,
                name: "鉴心",
                level: 70,
                stars: 5,
                attr: 4,
                chain: 2,
                score: None,
                updated: false,
            },
        ];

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

        let roles: Vec<RefreshRoleCard> = sample_defs
            .iter()
            .map(|r| RefreshRoleCard {
                role_id: r.id,
                name: r.name.to_owned(),
                level: r.level,
                stars: r.stars,
                chain_count: r.chain,
                echo_score: r.score,
                echo_grade: r.score.map(|s| sample_grade(s).to_owned()),
                updated: r.updated,
                failed: false,
                avatar: load_avatar(r.id),
                element_icon: load_elem(r.attr),
            })
            .collect();

        let s_plus_count = roles
            .iter()
            .filter(|r| is_s_or_above(r.echo_grade.as_deref()))
            .count();
        let top_score = roles.iter().filter_map(|r| r.echo_score).reduce(f64::max);

        let player_avatar = load_optional_image(kit_assets.join("qq-avatar-reference.png"))
            .or_else(|| load_avatar(1409));

        let data = RefreshOverviewData {
            player: PlayerCapsuleInfo {
                nickname: "千秋".to_owned(),
                uid: "102308639".to_owned(),
                region_badge: None,
                union_level: Some(80),
                world_level: Some(8),
                avatar: player_avatar,
            },
            auth_status: RefreshAuthStatus::KuroLoggedIn,
            mode: RefreshCardMode::Refresh {
                updated_count: 6,
                failed_count: 0,
                is_overseas_restore: false,
                page: 1,
                total_pages: 1,
            },
            total_roles: roles.len(),
            s_plus_count,
            top_score,
            featured_hint_name: Some("卡提希娅".to_owned()),
            roles,
        };

        let canvas = render_refresh_overview(&data)?;
        let png = canvas.encode_png()?;
        assert!(!png.is_empty());
        assert_eq!(canvas.width(), CANVAS_WIDTH);

        if let Ok(out) = std::env::var("WUWANN_REFRESH_PREVIEW_OUT")
            && !out.trim().is_empty()
        {
            std::fs::write(out, &png)?;
        }
        Ok(())
    }

    #[test]
    fn render_refresh_overview_48_preview() -> Result<()> {
        let local_res =
            Path::new("data/wuwann/resources");
        let kit_assets = Path::new("/Users/nuono/nuonobot/ww-panel-arc-orbit-kit/assets");
        let catalog = crate::utils::catalog::Catalog::bundled()?;

        let load_elem = crate::render::theme::element_badge_image;
        let load_avatar = |id: u32| -> Option<Image> {
            load_optional_image(local_res.join(format!("waves_avatar/role_head_{id}.png")))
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

        // 顶部 6 位本次更新角色（覆盖 0~6 链不同形态与 ACE/SSS/SS/S/A 评级）
        let featured: &[(u32, u32, u32, Option<f64>)] = &[
            (1409, 90, 3, Some(223.45)), // 卡提希娅 3链 ACE
            (1603, 90, 6, Some(212.80)), // 椿 6链 SSS
            (1304, 90, 2, Some(196.40)), // 今汐 2链 SS
            (1205, 90, 1, Some(182.15)), // 长离 1链 S
            (1107, 90, 0, Some(179.27)), // 珂莱塔 0链 S
            (1505, 90, 5, Some(152.60)), // 守岸人 5链 A
        ];
        let featured_ids: BTreeSet<u32> = featured.iter().map(|(id, ..)| *id).collect();

        let mut catalog_by_id: BTreeMap<u32, (String, u32, u32)> = BTreeMap::new();
        for (id, entry) in catalog.iter_entries(crate::utils::catalog::CatalogKind::Character) {
            let stars = entry
                .data
                .get("starLevel")
                .and_then(|v| v.as_u64())
                .unwrap_or(5) as u32;
            let attr = entry
                .data
                .get("attributeId")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            catalog_by_id.insert(id, (entry.name.clone(), stars, attr));
        }

        let mut roles: Vec<RefreshRoleCard> = Vec::with_capacity(REFRESH_ROLES_PER_PAGE);
        for &(id, level, chain, score) in featured {
            let (name, stars, attr) = catalog_by_id
                .get(&id)
                .cloned()
                .unwrap_or_else(|| (format!("角色{id}"), 5, 4));
            roles.push(RefreshRoleCard {
                role_id: id,
                name,
                level,
                stars,
                chain_count: chain,
                echo_score: score,
                echo_grade: score.map(|s| sample_grade(s).to_owned()),
                updated: true,
                failed: false,
                avatar: load_avatar(id),
                element_icon: load_elem(attr),
            });
        }

        let has_avatar = |id: u32| -> bool {
            local_res
                .join(format!("waves_avatar/role_head_{id}.png"))
                .exists()
        };
        // 其余 42 位已收录角色：优先挑选有本地头像的角色，若在无素材的 CI 环境运行则自动回退到全量图鉴
        let mut remaining_ids: Vec<u32> = catalog_by_id
            .keys()
            .copied()
            .filter(|id| !featured_ids.contains(id))
            .collect();
        // 按 有头像优先 → 5★ 优先 → ID 倒序排列，更贴近真实老玩家高频角色在前、四星在后的视觉层次
        remaining_ids.sort_by(|a, b| {
            let ha = has_avatar(*a);
            let hb = has_avatar(*b);
            let sa = catalog_by_id.get(a).map(|v| v.1).unwrap_or(4);
            let sb = catalog_by_id.get(b).map(|v| v.1).unwrap_or(4);
            hb.cmp(&ha).then_with(|| sb.cmp(&sa)).then_with(|| b.cmp(a))
        });

        let score_curve: [Option<f64>; 42] = [
            Some(214.20),
            Some(201.35),
            Some(195.80),
            Some(189.40),
            Some(186.90),
            Some(181.25),
            Some(178.60),
            Some(176.30),
            Some(171.85),
            Some(168.50),
            Some(164.10),
            Some(158.42),
            Some(154.90),
            Some(151.30),
            Some(149.10),
            Some(146.75),
            Some(142.85),
            Some(138.40),
            Some(136.20),
            Some(131.65),
            Some(128.90),
            Some(124.75),
            Some(121.30),
            Some(118.45),
            Some(115.20),
            Some(112.40),
            Some(108.60),
            Some(104.25),
            Some(99.80),
            Some(96.40),
            Some(94.60),
            Some(91.15),
            Some(87.30),
            Some(84.50),
            Some(78.30),
            Some(72.60),
            Some(66.40),
            None,
            None,
            None,
            None,
            None,
        ];
        let chain_pattern: [u32; 12] = [6, 4, 2, 1, 0, 3, 5, 0, 2, 6, 1, 6];
        let level_pattern: [u32; 8] = [90, 90, 90, 90, 80, 80, 70, 60];

        for (idx, id) in remaining_ids
            .into_iter()
            .take(REFRESH_ROLES_PER_PAGE - roles.len())
            .enumerate()
        {
            let (name, stars, attr) = catalog_by_id
                .get(&id)
                .cloned()
                .unwrap_or_else(|| (format!("角色{id}"), 4, 1));
            let score = score_curve.get(idx).copied().flatten();
            let chain = if stars <= 4 {
                6
            } else {
                chain_pattern[idx % chain_pattern.len()]
            };
            let level = if idx < 24 {
                90
            } else {
                level_pattern[idx % level_pattern.len()]
            };
            roles.push(RefreshRoleCard {
                role_id: id,
                name,
                level,
                stars,
                chain_count: chain,
                echo_score: score,
                echo_grade: score.map(|s| sample_grade(s).to_owned()),
                updated: false,
                failed: false,
                avatar: load_avatar(id),
                element_icon: load_elem(attr),
            });
        }

        assert_eq!(roles.len(), REFRESH_ROLES_PER_PAGE);

        let s_plus_count = roles
            .iter()
            .filter(|r| is_s_or_above(r.echo_grade.as_deref()))
            .count();
        let top_score = roles.iter().filter_map(|r| r.echo_score).reduce(f64::max);

        let player_avatar = load_optional_image(kit_assets.join("qq-avatar-reference.png"))
            .or_else(|| load_avatar(1409));

        let data = RefreshOverviewData {
            player: PlayerCapsuleInfo {
                nickname: "千秋".to_owned(),
                uid: "102308639".to_owned(),
                region_badge: None,
                union_level: Some(80),
                world_level: Some(8),
                avatar: player_avatar,
            },
            auth_status: RefreshAuthStatus::KuroLoggedIn,
            mode: RefreshCardMode::Refresh {
                updated_count: 6,
                failed_count: 0,
                is_overseas_restore: false,
                page: 1,
                total_pages: 1,
            },
            total_roles: roles.len(),
            s_plus_count,
            top_score,
            featured_hint_name: Some("卡提希娅".to_owned()),
            roles,
        };

        let canvas = render_refresh_overview(&data)?;
        let png = canvas.encode_png()?;
        assert!(!png.is_empty());
        assert_eq!(canvas.width(), CANVAS_WIDTH);

        if let Ok(out) = std::env::var("WUWANN_REFRESH_48_PREVIEW_OUT")
            && !out.trim().is_empty()
        {
            std::fs::write(out, &png)?;
        }
        Ok(())
    }

    #[test]
    fn render_refresh_banner_states_preview() -> Result<()> {
        let fonts = wuwann_font_book();
        let palette = ElementPalette::for_attribute(4);

        let dummy_player = PlayerCapsuleInfo {
            nickname: "千秋".to_owned(),
            uid: "102308639".to_owned(),
            region_badge: None,
            union_level: Some(80),
            world_level: Some(8),
            avatar: None,
        };

        let cases: Vec<(&str, RefreshOverviewData)> = vec![
            (
                "① 面板刷新完成 + 国服库街区已登录",
                RefreshOverviewData {
                    player: dummy_player.clone(),
                    auth_status: RefreshAuthStatus::KuroLoggedIn,
                    mode: RefreshCardMode::Refresh {
                        updated_count: 6,
                        failed_count: 0,
                        is_overseas_restore: false,
                        page: 1,
                        total_pages: 1,
                    },
                    total_roles: 48,
                    s_plus_count: 13,
                    top_score: Some(223.45),
                    featured_hint_name: Some("卡提希娅".to_owned()),
                    roles: Vec::new(),
                },
            ),
            (
                "② 数据未更新（0 角色变更）+ 国服库街区已登录",
                RefreshOverviewData {
                    player: dummy_player.clone(),
                    auth_status: RefreshAuthStatus::KuroLoggedIn,
                    mode: RefreshCardMode::Refresh {
                        updated_count: 0,
                        failed_count: 0,
                        is_overseas_restore: false,
                        page: 1,
                        total_pages: 1,
                    },
                    total_roles: 48,
                    s_plus_count: 13,
                    top_score: Some(223.45),
                    featured_hint_name: Some("卡提希娅".to_owned()),
                    roles: Vec::new(),
                },
            ),
            (
                "③ 部分刷新异常 + 国服库街区已登录",
                RefreshOverviewData {
                    player: dummy_player.clone(),
                    auth_status: RefreshAuthStatus::KuroLoggedIn,
                    mode: RefreshCardMode::Refresh {
                        updated_count: 4,
                        failed_count: 2,
                        is_overseas_restore: false,
                        page: 1,
                        total_pages: 1,
                    },
                    total_roles: 48,
                    s_plus_count: 13,
                    top_score: Some(223.45),
                    featured_hint_name: Some("卡提希娅".to_owned()),
                    roles: Vec::new(),
                },
            ),
            (
                "④ 基准快照复原完成 + 国际服亚服快照",
                RefreshOverviewData {
                    player: dummy_player.clone(),
                    auth_status: RefreshAuthStatus::OverseasPcap {
                        server_label: "亚服".to_owned(),
                    },
                    mode: RefreshCardMode::Refresh {
                        updated_count: 18,
                        failed_count: 0,
                        is_overseas_restore: true,
                        page: 1,
                        total_pages: 1,
                    },
                    total_roles: 18,
                    s_plus_count: 7,
                    top_score: Some(212.80),
                    featured_hint_name: Some("椿".to_owned()),
                    roles: Vec::new(),
                },
            ),
            (
                "⑤ 角色面板总览（ww面板列表）+ 未登录访客缓存",
                RefreshOverviewData {
                    player: dummy_player,
                    auth_status: RefreshAuthStatus::GuestOrUnlogged,
                    mode: RefreshCardMode::RosterList {
                        page: 1,
                        total_pages: 1,
                    },
                    total_roles: 48,
                    s_plus_count: 13,
                    top_score: Some(223.45),
                    featured_hint_name: Some("卡提希娅".to_owned()),
                    roles: Vec::new(),
                },
            ),
        ];

        let row_h = 176.0;
        let total_h = (48.0 + cases.len() as f32 * row_h + 24.0).ceil() as u32;
        let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_bottom)?;
        draw_atmospheric_background(&mut canvas, &palette);

        for (idx, (caption, data)) in cases.iter().enumerate() {
            let top = 34.0 + idx as f32 * row_h;
            canvas.draw_text_fast(
                fonts,
                caption,
                MARGIN_X + 6.0,
                top,
                &TextStyle::new(16.5, palette.text_muted).weight(FontWeight::SemiBold),
            );
            draw_refresh_summary_banner(
                &mut canvas,
                fonts,
                &palette,
                data,
                Rect::new(MARGIN_X, top + 28.0, CONTENT_W, 134.0),
            );
        }

        let png = canvas.encode_png()?;
        assert!(!png.is_empty());
        if let Ok(out) = std::env::var("WUWANN_REFRESH_BANNER_STATES_OUT")
            && !out.trim().is_empty()
        {
            std::fs::write(out, &png)?;
        }
        Ok(())
    }
}
