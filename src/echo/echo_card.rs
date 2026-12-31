//! 新版白瓷轻奢「全角色声骸排行 (`ww声骸`)」4 列高清展示卡绘制器（纯 `nuono-canvas`）。
//!
//! 延续 `1200px` 珍珠白瓷底、标准玩家胶囊顶栏、`MiSans + Saira` 字体系、
//! `panel_v2` 同源声骸评级配色与 S/A/B/满值四阶词条着色，每张逻辑页（至多 24 件，4 列 × 6 行）
//! 一图完整输出，彻底取消旧版纯文本表格与二级图片分页。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::collections::BTreeMap;

use anyhow::Result;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, SvgIcon, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use super::model::{EchoInventory, EchoItem, LOGICAL_PAGE_SIZE};
use crate::{
    charinfo::scoring::{PropertyGrade, PropertySource},
    graphics::encode_canvas,
    render::{
        card_primitives::{
            MUTED_STAT_ICON, MUTED_STAT_TEXT, SUBSTAT_MAX_ROLL_COLOR, SubstatTier,
            short_stat_label, substat_tier_accent,
        },
        theme::{
            ElementPalette, NUM_FONT_FAMILY, PlayerCapsuleInfo, draw_atmospheric_background,
            draw_glass_panel, draw_nuono_footer, draw_player_capsule_header, draw_stat_glyph,
            echo_frame_palette, glyph_for_stat_name, grade_palette, player_capsule_header_height,
            wuwann_font_book,
        },
    },
};

/// 4 列声骸排行画布宽度与页边距（`1140 = 276 * 4 + 12 * 3` 精确整像素）。
const CANVAS_WIDTH: u32 = 1200;
const MARGIN_X: f32 = 30.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

const ECHO_COLS: usize = 4;
const ECHO_GAP_X: f32 = 12.0;
const ECHO_GAP_Y: f32 = 16.0;
const ECHO_CARD_W: f32 = (CONTENT_W - ECHO_GAP_X * (ECHO_COLS as f32 - 1.0)) / ECHO_COLS as f32;
const ECHO_CARD_H: f32 = 342.0;

const BANNER_H: f32 = 114.0;

/// 声骸排行展示来源模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EchoCardMode {
    /// 本人已保存面板缓存。
    Personal,
    /// 原生提及目标已保存面板缓存。
    NativeMention,
    /// 库街区官方访客当前公开角色装备。
    PublicGuest,
}

/// 单条主/副词条渲染项。
#[derive(Debug, Clone)]
pub(crate) struct EchoCardStat {
    pub label: String,
    pub value: String,
    pub tier: SubstatTier,
    pub max_roll: bool,
}

/// 4 列网格中单张声骸排行卡数据。
#[derive(Debug, Clone)]
pub(crate) struct EchoRankTile {
    pub rank: usize,
    pub echo_name: String,
    pub role_name: String,
    pub level: u32,
    pub cost: u32,
    pub score: f64,
    pub grade: String,
    pub main_stats: Vec<EchoCardStat>,
    pub sub_stats: Vec<EchoCardStat>,
    pub echo_icon: Option<Image>,
    pub sonata_icon: Option<Image>,
    pub role_avatar: Option<Image>,
}

/// 声骸排行预加载媒体表。
#[derive(Default)]
pub(crate) struct EchoCardMedia {
    pub echoes: BTreeMap<u32, Image>,
    pub avatars: BTreeMap<u32, Image>,
    pub sonatas: BTreeMap<String, Image>,
}

/// 声骸排行总览卡完整输入数据。
#[derive(Debug, Clone)]
pub(crate) struct EchoRankingCardData {
    pub player: PlayerCapsuleInfo,
    pub mode: EchoCardMode,
    pub logical_page: usize,
    pub logical_pages: usize,
    pub total_roles: usize,
    pub total_ranked: usize,
    pub high_grade_count: usize,
    pub top_score: Option<f64>,
    pub top_caption: Option<String>,
    pub tiles: Vec<EchoRankTile>,
}

/// 从 `EchoInventory` 组装指定逻辑页的 `ww声骸` 渲染模型。
pub(crate) fn build_echo_ranking_card(
    uid: &str,
    mode: EchoCardMode,
    inventory: &EchoInventory,
    logical_page: usize,
    media: &EchoCardMedia,
    player_nickname: Option<&str>,
    player_avatar: Option<Image>,
) -> EchoRankingCardData {
    let logical_pages = inventory.ranked.len().div_ceil(LOGICAL_PAGE_SIZE).max(1);
    let page = logical_page.clamp(1, logical_pages);
    let start = (page - 1) * LOGICAL_PAGE_SIZE;
    let end = (start + LOGICAL_PAGE_SIZE).min(inventory.ranked.len());

    let high_grade_count = inventory
        .ranked
        .iter()
        .filter(|item| {
            item.score.as_ref().is_some_and(|s| {
                matches!(
                    s.grade.label().to_ascii_uppercase().as_str(),
                    "S" | "SS" | "SSS" | "ACE"
                )
            })
        })
        .count();

    let (top_score, top_caption) = inventory
        .ranked
        .first()
        .and_then(|first| {
            first.score.as_ref().map(|s| {
                (
                    s.normalized_score,
                    format!("{} · {}", first.role_name, first.echo_name),
                )
            })
        })
        .map_or((None, None), |(score, cap)| (Some(score), Some(cap)));

    let tiles = if start < inventory.ranked.len() {
        inventory.ranked[start..end]
            .iter()
            .enumerate()
            .map(|(offset, item)| build_tile(start + offset + 1, item, media))
            .collect()
    } else {
        Vec::new()
    };

    let resolved_nick = player_nickname.map(str::trim).filter(|s| !s.is_empty());
    let (nickname, badge, avatar) = match mode {
        EchoCardMode::Personal => (
            resolved_nick.unwrap_or("声骸档案馆").to_owned(),
            None,
            player_avatar,
        ),
        EchoCardMode::NativeMention => ("好友声骸库".to_owned(), Some("缓存".to_owned()), None),
        EchoCardMode::PublicGuest => ("公开访客".to_owned(), Some("访客".to_owned()), None),
    };

    EchoRankingCardData {
        player: PlayerCapsuleInfo {
            nickname,
            uid: uid.to_owned(),
            region_badge: badge,
            union_level: None,
            world_level: None,
            avatar,
        },
        mode,
        logical_page: page,
        logical_pages,
        total_roles: inventory.role_count,
        total_ranked: inventory.ranked.len(),
        high_grade_count,
        top_score,
        top_caption,
        tiles,
    }
}

fn build_tile(rank: usize, item: &EchoItem, media: &EchoCardMedia) -> EchoRankTile {
    let (score_val, grade) = match &item.score {
        Some(es) => (es.normalized_score, es.grade.label().to_ascii_uppercase()),
        None => (0.0, "C".to_owned()),
    };

    let mut main_stats = Vec::with_capacity(2);
    let mut sub_stats = Vec::with_capacity(5);
    if let Some(es) = &item.score {
        for entry in &es.entries {
            let label = short_stat_label(&entry.attribute_name);
            let value = entry.original_value.clone();
            match entry.source {
                PropertySource::Main => {
                    if main_stats.len() < 2 {
                        main_stats.push(EchoCardStat {
                            label,
                            value,
                            tier: SubstatTier::Muted,
                            max_roll: false,
                        });
                    }
                }
                PropertySource::Sub => {
                    if sub_stats.len() < 5 {
                        let tier = match entry.grade_hint.grade {
                            Some(PropertyGrade::S) => SubstatTier::GradeS,
                            Some(PropertyGrade::A) => SubstatTier::GradeA,
                            Some(PropertyGrade::B) => SubstatTier::GradeB,
                            None => SubstatTier::Muted,
                        };
                        sub_stats.push(EchoCardStat {
                            label,
                            value,
                            tier,
                            max_roll: entry.grade_hint.maximum_roll,
                        });
                    }
                }
            }
        }
    } else {
        for prop in &item.properties {
            let stat = EchoCardStat {
                label: short_stat_label(&prop.name),
                value: prop.value.clone(),
                tier: SubstatTier::Muted,
                max_roll: false,
            };
            if prop.source == "主词条" {
                if main_stats.len() < 2 {
                    main_stats.push(stat);
                }
            } else if sub_stats.len() < 5 {
                sub_stats.push(stat);
            }
        }
    }

    EchoRankTile {
        rank,
        echo_name: item.echo_name.clone(),
        role_name: item.role_name.clone(),
        level: item.level,
        cost: item.cost,
        score: score_val,
        grade,
        main_stats,
        sub_stats,
        echo_icon: media.echoes.get(&item.echo_id).cloned(),
        sonata_icon: media.sonatas.get(&item.sonata).cloned(),
        role_avatar: media.avatars.get(&item.role_id).cloned(),
    }
}

/// 渲染新版 4 列白瓷轻奢 `ww声骸` 排行画布。
pub(crate) fn render_echo_ranking(data: &EchoRankingCardData) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(4);

    let header_top = 32.0_f32;
    let banner_y = header_top + player_capsule_header_height(CONTENT_W);
    let grid_y = banner_y + BANNER_H + 24.0;

    let grid_h = if data.tiles.is_empty() {
        112.0
    } else {
        let rows = data.tiles.len().div_ceil(ECHO_COLS);
        rows as f32 * ECHO_CARD_H + (rows.saturating_sub(1)) as f32 * ECHO_GAP_Y
    };

    let footer_y = grid_y + grid_h + 28.0;
    let total_h = (footer_y + 84.0).ceil() as u32;

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_bottom)?;
    draw_atmospheric_background(&mut canvas, &palette);

    // 1. 顶部纯白胶囊玩家信息 + 官方鸣潮 Logo + 等距香槟金分割线
    let _ = draw_player_capsule_header(
        &mut canvas,
        fonts,
        &palette,
        &data.player,
        MARGIN_X,
        header_top,
        CONTENT_W,
    );

    // 2. 声骸排行总览焦点横条
    draw_echo_summary_banner(
        &mut canvas,
        fonts,
        &palette,
        data,
        Rect::new(MARGIN_X, banner_y, CONTENT_W, BANNER_H),
    );

    // 3. 4 列声骸评分排行卡片网格
    if data.tiles.is_empty() {
        draw_empty_echo_notice(
            &mut canvas,
            fonts,
            &palette,
            Rect::new(MARGIN_X, grid_y, CONTENT_W, 112.0),
            data.mode,
        );
    } else {
        for (idx, tile) in data.tiles.iter().enumerate() {
            let row = idx / ECHO_COLS;
            let col = idx % ECHO_COLS;
            let x = MARGIN_X + col as f32 * (ECHO_CARD_W + ECHO_GAP_X);
            let y = grid_y + row as f32 * (ECHO_CARD_H + ECHO_GAP_Y);
            draw_echo_rank_tile(
                &mut canvas,
                fonts,
                &palette,
                tile,
                Rect::new(x, y, ECHO_CARD_W, ECHO_CARD_H),
            );
        }
    }

    // 4. 底部统一 nuono 品牌页脚
    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, footer_y, CONTENT_W);

    Ok(canvas)
}

/// 渲染 `ww声骸` 并按宿主配置编码输出。
pub(crate) fn render_echo_ranking_with_output(
    data: &EchoRankingCardData,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_echo_ranking(data)?;
    encode_canvas(canvas, output)
}

/// 绘制顶部声骸排行总览横条（1320 × 116px）。
fn draw_echo_summary_banner(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &EchoRankingCardData,
    rect: Rect,
) {
    draw_glass_panel(canvas, rect, 18.0, palette, true);

    // 左侧轻柔香槟金暖晕与左缘高亮竖条
    let wash = LinearGradient::new(
        Point::new(rect.x, rect.y),
        Point::new(rect.x + 560.0, rect.y),
    )
    .stop(0.0, Color::rgba(222, 184, 102, 42))
    .stop(1.0, Color::rgba(222, 184, 102, 0));
    canvas.fill_linear_gradient(
        Rect::new(rect.x + 1.0, rect.y + 1.0, 560.0, rect.height - 2.0),
        Radius::uniform(17.0),
        &wash,
    );
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.0, rect.y + 14.0, 5.0, rect.height - 28.0),
        Radius::uniform(2.5),
        Color::from_hex(0xC5902C),
    );

    // 左侧 1:1 声骸菱晶徽章（54×54）
    let icon_x = rect.x + 22.0;
    let icon_y = rect.y + (rect.height - 54.0) * 0.5;
    let prism_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 54 54" width="54" height="54">
  <circle cx="27" cy="27" r="25" fill="#FBF5E8" stroke="#D4A64A" stroke-width="1.6"/>
  <circle cx="27" cy="27" r="20.5" fill="none" stroke="#D4A64A" stroke-opacity="0.38" stroke-width="1.0" stroke-dasharray="2.5 2.5"/>
  <polygon points="27,12 37.5,27 27,42 16.5,27" fill="#D49A28" fill-opacity="0.22" stroke="#B67C14" stroke-width="2.0" stroke-linejoin="round"/>
  <polygon points="27,18.5 32.5,27 27,35.5 21.5,27" fill="#C48A1E"/>
</svg>"##;
    if let Ok(icon) = SvgIcon::from_viewbox_padded(prism_svg.as_bytes(), 54, 54, 0.0) {
        canvas.paste_svg(&icon, icon_x.round() as i32, icon_y.round() as i32);
    }

    // 标题 + 状态胶囊
    let text_x = icon_x + 64.0;
    let title = match data.mode {
        EchoCardMode::Personal => "全角色声骸排行",
        EchoCardMode::NativeMention => "好友声骸排行",
        EchoCardMode::PublicGuest => "公开声骸排行",
    };
    let title_metrics = canvas.draw_text_fast(
        fonts,
        title,
        text_x,
        rect.y + 24.0,
        &TextStyle::new(27.0, palette.text_primary).weight(FontWeight::Bold),
    );

    let (pill_text, pill_bg, pill_border, pill_fg) = match data.mode {
        EchoCardMode::Personal => (
            format!(
                "● 已存面板 · 第 {}/{} 页",
                data.logical_page, data.logical_pages
            ),
            Color::rgba(22, 134, 96, 22),
            Color::rgba(22, 134, 96, 95),
            Color::from_hex(0x137653),
        ),
        EchoCardMode::NativeMention => (
            format!(
                "● 好友缓存 · 第 {}/{} 页",
                data.logical_page, data.logical_pages
            ),
            Color::rgba(40, 108, 178, 22),
            Color::rgba(40, 108, 178, 95),
            Color::from_hex(0x215A96),
        ),
        EchoCardMode::PublicGuest => (
            format!(
                "● 官方访客只读 · 第 {}/{} 页",
                data.logical_page, data.logical_pages
            ),
            Color::rgba(130, 82, 198, 22),
            Color::rgba(130, 82, 198, 95),
            Color::from_hex(0x6D3DB0),
        ),
    };
    let pill_style = TextStyle::new(13.5, pill_fg)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let pill_w = fonts.measure_fast(&pill_text, &pill_style).width + 22.0;
    let pill_rect = Rect::new(
        text_x + title_metrics.width + 12.0,
        rect.y + 28.0,
        pill_w,
        26.0,
    );
    canvas.fill_rounded_rect(pill_rect, Radius::uniform(13.0), pill_bg);
    canvas.stroke_rounded_rect(
        pill_rect,
        Radius::uniform(13.0),
        Stroke::new(1.1, pill_border),
    );
    canvas.draw_text_fast(
        fonts,
        &pill_text,
        pill_rect.x + pill_rect.width * 0.5,
        pill_rect.y + pill_rect.height * 0.5,
        &pill_style,
    );

    // 右侧 4 项核心 KPI（最高单件分焦点盒 + 已评声骸 + 极品声骸 + 本页范围）
    let focus_w = 176.0;
    let kpi_w = 94.0;
    let focus_x = rect.x + rect.width - (focus_w + 12.0 + kpi_w * 3.0 + 12.0);

    let subtitle = if data.logical_page < data.logical_pages {
        format!(
            "按单件评分降序 · 每页至多 {} 件 · 发送 ww声骸{} 查看下一页",
            LOGICAL_PAGE_SIZE,
            data.logical_page + 1
        )
    } else if data.logical_pages > 1 {
        format!(
            "按单件评分降序 · 已到达第 {}/{} 末页 · 发送 ww声骸 返回首页",
            data.logical_page, data.logical_pages
        )
    } else {
        "按单件评分降序 · 已展示全部已评装备声骸 · 发送 ww刷新全部面板 同步最新词条".to_owned()
    };
    canvas.draw_text_fast(
        fonts,
        &subtitle,
        text_x,
        rect.y + 72.0,
        &TextStyle::new(13.5, palette.text_muted)
            .weight(FontWeight::Medium)
            .max_width((focus_x - text_x - 16.0).max(200.0))
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    let focus_rect = Rect::new(focus_x, rect.y + 14.0, focus_w, rect.height - 28.0);
    canvas.fill_rounded_rect(
        focus_rect,
        Radius::uniform(12.0),
        Color::rgba(248, 240, 222, 165),
    );
    canvas.stroke_rounded_rect(
        focus_rect,
        Radius::uniform(12.0),
        Stroke::new(1.2, Color::rgba(208, 166, 84, 150)),
    );
    let focus_cx = focus_rect.x + focus_rect.width * 0.5;
    canvas.draw_text_fast(
        fonts,
        "最高单件评分",
        focus_cx,
        focus_rect.y + 17.0,
        &TextStyle::new(13.0, Color::from_hex(0x6D5A36))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::Center),
    );
    let top_text = data
        .top_score
        .map_or_else(|| "--".to_owned(), |v| format!("{v:.2}"));
    canvas.draw_text_fast(
        fonts,
        &top_text,
        focus_cx,
        focus_rect.y + 45.0,
        &TextStyle::new(29.0, Color::from_hex(0xB87712))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    if let Some(cap) = &data.top_caption {
        canvas.draw_text_fast(
            fonts,
            cap,
            focus_cx,
            focus_rect.y + 71.0,
            &TextStyle::new(11.5, Color::from_hex(0x8C7449))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center)
                .max_width(focus_w - 14.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
    }

    let kpi_start_x = focus_rect.x + focus_rect.width + 12.0;
    let kpis = [
        (
            "已评声骸",
            data.total_ranked.to_string(),
            format!("{} 位角色", data.total_roles),
            Color::from_hex(0x1E232C),
        ),
        (
            "极品 S+",
            data.high_grade_count.to_string(),
            "高评毕业".to_owned(),
            Color::from_hex(0xB87712),
        ),
        (
            "本页展示",
            format!("{} 件", data.tiles.len()),
            format!("第 {}/{} 页", data.logical_page, data.logical_pages),
            Color::from_hex(0x7042B8),
        ),
    ];
    for (idx, (label, val, sub, color)) in kpis.iter().enumerate() {
        let kx = kpi_start_x + idx as f32 * kpi_w;
        if idx > 0 {
            canvas.stroke_line(
                Point::new(kx, rect.y + 24.0),
                Point::new(kx, rect.y + rect.height - 24.0),
                Stroke::new(1.0, Color::rgba(24, 28, 33, 20)),
            );
        }
        let cx = kx + kpi_w * 0.5;
        canvas.draw_text_fast(
            fonts,
            label,
            cx,
            rect.y + 29.0,
            &TextStyle::new(12.5, palette.text_muted)
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
        canvas.draw_text_fast(
            fonts,
            val,
            cx,
            rect.y + 60.0,
            &TextStyle::new(23.5, *color)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
        canvas.draw_text_fast(
            fonts,
            sub,
            cx,
            rect.y + 86.0,
            &TextStyle::new(12.0, Color::from_hex(0x8A94A3))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
    }
}

/// 绘制 4 列网格中单张声骸排行卡（`318 × 368px`）。
fn draw_echo_rank_tile(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    tile: &EchoRankTile,
    rect: Rect,
) {
    let is_high_grade = matches!(tile.grade.as_str(), "SSS" | "SS" | "S" | "ACE");
    draw_glass_panel(canvas, rect, 15.0, palette, is_high_grade);

    // Top 3 极品声骸顶部赋予柔和冠阶光晕
    if tile.rank <= 3 {
        let top_tint = match tile.rank {
            1 => Color::rgba(232, 184, 76, 44),
            2 => Color::rgba(148, 163, 184, 34),
            _ => Color::rgba(205, 133, 72, 34),
        };
        let grad = LinearGradient::vertical(
            rect.y + 1.0,
            rect.y + 56.0,
            top_tint,
            top_tint.with_alpha(0),
        );
        canvas.fill_linear_gradient(
            Rect::new(rect.x + 1.0, rect.y + 1.0, rect.width - 2.0, 55.0),
            Radius::uniform(14.0),
            &grad,
        );
    }

    let pad = 12.0;

    // 1. 顶行：排名徽标 + 声骸名称 + 右侧大号评级着色分数
    let rank_label = format!("#{}", tile.rank);
    let (rank_bg, rank_fg) = match tile.rank {
        1 => (Color::from_hex(0xE0A832), Color::from_hex(0x1C1404)),
        2 => (Color::from_hex(0x7D8C9E), Color::WHITE),
        3 => (Color::from_hex(0xBD7840), Color::WHITE),
        _ => (Color::from_hex(0xEFECE4), Color::from_hex(0x5E6878)),
    };
    let rank_w = if tile.rank >= 100 {
        40.0
    } else if tile.rank >= 10 {
        35.0
    } else {
        30.0
    };
    let rank_rect = Rect::new(rect.x + pad, rect.y + 14.0, rank_w, 22.0);
    canvas.fill_rounded_rect(rank_rect, Radius::uniform(6.0), rank_bg);
    canvas.draw_text_fast(
        fonts,
        &rank_label,
        rank_rect.x + rank_w * 0.5,
        rank_rect.y + 11.0,
        &TextStyle::new(13.0, rank_fg)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );

    let (_, _, score_color) = grade_palette(&tile.grade, palette);
    let score_text = format!("{:.2}", tile.score);
    let score_style = TextStyle::new(25.0, score_color)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::RightCenter);
    let score_w = fonts.measure_fast(&score_text, &score_style).width;
    canvas.draw_text_fast(
        fonts,
        &score_text,
        rect.x + rect.width - pad,
        rect.y + 25.0,
        &score_style,
    );

    let name_x = rank_rect.x + rank_w + 7.0;
    let name_max_w = (rect.x + rect.width - pad - score_w - 7.0 - name_x).max(56.0);
    canvas.draw_text_fast(
        fonts,
        &tile.echo_name,
        name_x,
        rect.y + 25.0,
        &TextStyle::new(17.0, palette.text_primary)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter)
            .max_width(name_max_w)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    // 2. 中部：左侧 80×80 声骸主框（含合鸣标与 COST 标）+ 右侧佩戴角色胶囊、等级与 2 条主词条
    let (frame_top, frame_bottom, frame_border, _) = echo_frame_palette(&tile.grade);
    let slot = Rect::new(rect.x + pad, rect.y + 48.0, 80.0, 80.0);
    let slot_grad = LinearGradient::vertical(slot.y, slot.y + slot.height, frame_top, frame_bottom);
    canvas.fill_linear_gradient(slot, Radius::uniform(11.0), &slot_grad);
    canvas.stroke_rounded_rect(slot, Radius::uniform(11.0), Stroke::new(1.5, frame_border));

    if let Some(icon) = &tile.echo_icon
        && let Ok(resized) = icon.resize_fit(72, 72, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(
            &resized,
            (slot.x + (slot.width - resized.width() as f32) * 0.5).round() as i32,
            (slot.y + (slot.height - resized.height() as f32) * 0.5).round() as i32,
        );
    }

    // 合鸣套装图标（贴声骸框左上角，自带圆框无需额外衬底）
    if let Some(sonata) = &tile.sonata_icon
        && let Ok(resized) = sonata.resize_fit(22, 22, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(
            &resized,
            (slot.x + 3.0).round() as i32,
            (slot.y + 3.0).round() as i32,
        );
    }

    // COST 角标（贴声骸框右下角）
    draw_cost_badge(
        canvas,
        fonts,
        slot.x + slot.width - 32.0,
        slot.y + slot.height - 20.0,
        tile.cost,
    );

    // 右栏：佩戴角色小胶囊 + 等级
    let right_x = slot.x + slot.width + 10.0;
    let right_end = rect.x + rect.width - pad;

    let lv_text = format!("Lv.{}", tile.level);
    let lv_style = TextStyle::new(14.5, palette.text_muted)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Medium)
        .anchor(TextAnchor::RightCenter);
    let lv_w = fonts.measure_fast(&lv_text, &lv_style).width;
    canvas.draw_text_fast(fonts, &lv_text, right_end, slot.y + 13.0, &lv_style);

    let owner_max_w = (right_end - lv_w - 6.0 - right_x).max(58.0);
    draw_owner_chip(
        canvas,
        fonts,
        right_x,
        slot.y,
        owner_max_w,
        &tile.role_name,
        tile.role_avatar.as_ref(),
    );

    // 2 条主词条
    for (idx, stat) in tile.main_stats.iter().take(2).enumerate() {
        let my = slot.y + 44.0 + idx as f32 * 27.0;
        draw_stat_glyph(
            canvas,
            glyph_for_stat_name(&stat.label),
            right_x,
            my - 7.5,
            15,
            if idx == 0 {
                palette.gold_bright
            } else {
                palette.text_muted
            },
        );
        canvas.draw_text_fast(
            fonts,
            &stat.label,
            right_x + 19.0,
            my,
            &TextStyle::new(14.5, palette.text_secondary)
                .weight(if idx == 0 {
                    FontWeight::SemiBold
                } else {
                    FontWeight::Medium
                })
                .anchor(TextAnchor::LeftCenter)
                .max_width(82.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
        canvas.draw_text_fast(
            fonts,
            &stat.value,
            right_end,
            my,
            &TextStyle::new(18.0, palette.text_primary)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter),
        );
    }

    // 3. 分割细线 + 5 条副词条（严格沿用 panel_v2 四阶权重着色与朱砂红满值）
    let div_y = rect.y + 142.0;
    canvas.stroke_line(
        Point::new(rect.x + pad, div_y),
        Point::new(right_end, div_y),
        Stroke::new(0.9, Color::rgba(24, 28, 33, 20)),
    );

    let sub_top = div_y + 10.0;
    for (idx, sub) in tile.sub_stats.iter().take(5).enumerate() {
        let sy = sub_top + idx as f32 * 34.0 + 14.0;
        draw_substat_row(canvas, fonts, sub, rect.x + pad, right_end, sy);
    }
}

/// 绘制佩戴角色微型胶囊（22px 圆形头像 + 角色短名）。
fn draw_owner_chip(
    canvas: &mut Canvas,
    fonts: &FontBook,
    x: f32,
    y: f32,
    max_w: f32,
    role_name: &str,
    avatar: Option<&Image>,
) {
    let chip_h = 26.0;
    let name_style = TextStyle::new(13.0, Color::from_hex(0x374151))
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::LeftCenter)
        .max_width((max_w - 36.0).max(28.0))
        .overflow(TextOverflow::Ellipsis { max_lines: 1 });
    let name_w = fonts
        .measure_fast(role_name, &name_style)
        .width
        .min((max_w - 36.0).max(28.0));
    let chip_w = (28.0 + name_w + 10.0).min(max_w);

    let chip_rect = Rect::new(x, y, chip_w, chip_h);
    canvas.fill_rounded_rect(chip_rect, Radius::uniform(13.0), Color::from_hex(0xF6F3EC));
    canvas.stroke_rounded_rect(
        chip_rect,
        Radius::uniform(13.0),
        Stroke::new(1.0, Color::rgba(202, 182, 138, 120)),
    );

    let av_d = 22u32;
    let av_x = x + 2.0;
    let av_y = y + 2.0;
    canvas.fill_circle(
        av_x + 11.0,
        av_y + 11.0,
        11.0,
        Color::rgba(218, 204, 174, 90),
    );
    if let Some(img) = avatar {
        let _ = canvas.paste_circle(img, av_x.round() as i32, av_y.round() as i32, av_d);
    } else {
        let ch = role_name.chars().next().unwrap_or('鸣').to_string();
        canvas.draw_text_fast(
            fonts,
            &ch,
            av_x + 11.0,
            av_y + 11.0,
            &TextStyle::new(11.0, Color::from_hex(0x7C6335))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }

    canvas.draw_text_fast(fonts, role_name, x + 28.0, y + chip_h * 0.5, &name_style);
}

/// 绘制 COST 紧凑角标（`4C` 鎏金 / `3C` 银蓝 / `1C` 浅银）。
fn draw_cost_badge(canvas: &mut Canvas, fonts: &FontBook, x: f32, y: f32, cost: u32) {
    let rect = Rect::new(x, y, 31.0, 18.0);
    canvas.fill_rounded_rect(rect, Radius::uniform(5.0), Color::rgba(24, 28, 36, 215));
    let fg = match cost {
        4 => Color::from_hex(0xF3CA62),
        3 => Color::from_hex(0xB8D8F8),
        _ => Color::from_hex(0xDCE3EC),
    };
    canvas.draw_text_fast(
        fonts,
        &format!("{cost}C"),
        rect.x + rect.width * 0.5,
        rect.y + rect.height * 0.5,
        &TextStyle::new(12.5, fg)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
}

/// 绘制单条声骸副词条（S 鎏金 / A 紫罗兰 / B 青翠 / 无效浅灰，满值数值单独标朱砂红）。
fn draw_substat_row(
    canvas: &mut Canvas,
    fonts: &FontBook,
    sub: &EchoCardStat,
    left_x: f32,
    right_x: f32,
    cy: f32,
) {
    let accent = substat_tier_accent(sub.tier);
    let (icon_color, label_color, base_val_color, weight) = if let Some(c) = accent {
        (c, c, c, FontWeight::Bold)
    } else {
        (
            MUTED_STAT_ICON,
            MUTED_STAT_TEXT,
            MUTED_STAT_TEXT,
            FontWeight::Medium,
        )
    };
    let val_color = if sub.max_roll && sub.tier != SubstatTier::Muted {
        SUBSTAT_MAX_ROLL_COLOR
    } else {
        base_val_color
    };

    let glyph_px = 16u32;
    draw_stat_glyph(
        canvas,
        glyph_for_stat_name(&sub.label),
        left_x,
        cy - glyph_px as f32 * 0.5,
        glyph_px,
        icon_color,
    );
    canvas.draw_text_fast(
        fonts,
        &sub.label,
        left_x + glyph_px as f32 + 7.0,
        cy,
        &TextStyle::new(16.0, label_color)
            .weight(weight)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        &sub.value,
        right_x,
        cy,
        &TextStyle::new(18.5, val_color)
            .family(NUM_FONT_FAMILY)
            .weight(weight)
            .anchor(TextAnchor::RightCenter),
    );
}

/// 无可排序声骸时的友好提示卡。
fn draw_empty_echo_notice(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    rect: Rect,
    mode: EchoCardMode,
) {
    draw_glass_panel(canvas, rect, 16.0, palette, false);
    let msg = match mode {
        EchoCardMode::Personal => {
            "暂无已评分的装备声骸，请先发送 ww刷新全部面板 同步角色面板后再查"
        }
        EchoCardMode::NativeMention => {
            "该用户暂无已存声骸评分，请由本人发送 ww刷新全部面板 后再查看"
        }
        EchoCardMode::PublicGuest => "对方当前公开展示的角色中未返回可评分的装备声骸",
    };
    canvas.draw_text_fast(
        fonts,
        msg,
        rect.x + rect.width * 0.5,
        rect.y + rect.height * 0.5,
        &TextStyle::new(18.0, palette.text_muted)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::graphics::panel_icons::PanelUi;
    use image::RgbaImage;

    fn load_optional_image(path: impl AsRef<Path>) -> Option<Image> {
        let bytes = std::fs::read(path).ok()?;
        Image::decode(&bytes).ok()
    }

    fn rgba_to_canvas(img: &RgbaImage) -> Option<Image> {
        Image::from_rgba8(img.width(), img.height(), img.as_raw().to_vec()).ok()
    }

    #[test]
    fn render_echo_ranking_preview() -> Result<()> {
        let gsuid_res =
            Path::new("/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource");
        let kit_assets = Path::new("/Users/nuono/nuonobot/ww-panel-arc-orbit-kit/assets");
        let panel_ui = PanelUi::bundled()?;

        let load_avatar = |id: u32| -> Option<Image> {
            load_optional_image(gsuid_res.join(format!("waves_avatar/role_head_{id}.png")))
        };
        let load_echo = |id: u32| -> Option<Image> {
            load_optional_image(gsuid_res.join(format!("phantom/phantom_{id}.png")))
        };
        let load_sonata = |name: &str| -> Option<Image> {
            panel_ui.sonata(name).as_deref().and_then(rgba_to_canvas)
        };

        // 构造满页 24 件（4 列 × 6 行）真实高/中/低分声骸样例，完整检验整页比例与视觉密度
        type SampleEcho<'a> = (&'a str, u32, &'a str, u32, u32, f64, &'a str, &'a str);
        let templates: &[SampleEcho<'_>] = &[
            (
                "芙露德莉斯",
                6000106,
                "卡提希娅",
                1409,
                4,
                46.82,
                "ACE",
                "愿戴荣光之旅",
            ),
            ("无妄者", 6000053, "椿", 1603, 4, 44.15, "SSS", "沉日劫明"),
            ("角", 6000054, "今汐", 1304, 4, 42.74, "SSS", "浮星祛暗"),
            (
                "赫卡忒",
                6000083,
                "珂莱塔",
                1107,
                4,
                40.91,
                "SS",
                "凌冽决断之心",
            ),
            (
                "燎照之骑",
                6000044,
                "长离",
                1205,
                4,
                39.48,
                "SS",
                "熔山裂谷",
            ),
            (
                "罗蕾莱",
                6000082,
                "菲比",
                1506,
                4,
                38.62,
                "SS",
                "此间永驻之光",
            ),
            (
                "叹息古龙",
                6000084,
                "布兰特",
                1206,
                4,
                37.35,
                "S",
                "无惧浪涛之勇",
            ),
            (
                "无归的谬误",
                6000060,
                "守岸人",
                1505,
                4,
                36.18,
                "S",
                "隐世回光",
            ),
            ("飞廉之猩", 6000045, "忌炎", 1404, 4, 35.04, "S", "啸谷长风"),
            (
                "朔雷之鳞",
                6000048,
                "相里要",
                1305,
                4,
                34.40,
                "S",
                "彻空冥雷",
            ),
            ("聚械机偶", 6000050, "折枝", 1105, 3, 33.86, "A", "凝夜白霜"),
            (
                "梦魇·云闪之鳞",
                6000049,
                "卡卡罗",
                1301,
                4,
                33.12,
                "A",
                "彻空冥雷",
            ),
            (
                "暗鬃狼",
                6000042,
                "洛可可",
                1606,
                3,
                32.65,
                "A",
                "幽夜隐匿之帷",
            ),
            (
                "游鳞机枢",
                6000043,
                "赞妮",
                1507,
                3,
                32.10,
                "A",
                "此间永驻之光",
            ),
            (
                "振铎乐师",
                6000046,
                "夏空",
                1407,
                3,
                31.48,
                "A",
                "愿戴荣光之旅",
            ),
            ("青羽鹭", 6000047, "安可", 1203, 3, 30.92, "A", "熔山裂谷"),
            ("紫羽鹭", 6000051, "散华", 1102, 3, 30.25, "A", "轻云出月"),
            (
                "磐石守卫",
                6000052,
                "维里奈",
                1503,
                3,
                29.74,
                "B",
                "隐世回光",
            ),
            ("火鬃狼", 6000055, "莫特斐", 1204, 3, 29.18, "B", "轻云出月"),
            ("热熔棱镜", 6000038, "长离", 1205, 1, 28.64, "B", "熔山裂谷"),
            (
                "冷凝棱镜",
                6000039,
                "珂莱塔",
                1107,
                1,
                28.12,
                "B",
                "凌冽决断之心",
            ),
            ("衍射棱镜", 6000040, "今汐", 1304, 1, 27.55, "B", "浮星祛暗"),
            ("湮灭棱镜", 6000041, "椿", 1603, 1, 26.90, "B", "沉日劫明"),
            ("阿嗞嗞", 6000056, "秧秧", 1402, 1, 24.30, "C", "啸谷长风"),
        ];

        let tiles: Vec<EchoRankTile> = templates
            .iter()
            .enumerate()
            .map(
                |(idx, &(ename, eid, rname, rid, cost, score, grade, sonata))| {
                    let main_stats = match cost {
                        4 => vec![
                            EchoCardStat {
                                label: "暴击伤害".to_owned(),
                                value: "44.0%".to_owned(),
                                tier: SubstatTier::Muted,
                                max_roll: false,
                            },
                            EchoCardStat {
                                label: "攻击".to_owned(),
                                value: "150".to_owned(),
                                tier: SubstatTier::Muted,
                                max_roll: false,
                            },
                        ],
                        3 => vec![
                            EchoCardStat {
                                label: "冷凝加成".to_owned(),
                                value: "30.0%".to_owned(),
                                tier: SubstatTier::Muted,
                                max_roll: false,
                            },
                            EchoCardStat {
                                label: "攻击".to_owned(),
                                value: "100".to_owned(),
                                tier: SubstatTier::Muted,
                                max_roll: false,
                            },
                        ],
                        _ => vec![
                            EchoCardStat {
                                label: "攻击".to_owned(),
                                value: "18.0%".to_owned(),
                                tier: SubstatTier::Muted,
                                max_roll: false,
                            },
                            EchoCardStat {
                                label: "生命".to_owned(),
                                value: "2280".to_owned(),
                                tier: SubstatTier::Muted,
                                max_roll: false,
                            },
                        ],
                    };
                    let sub_stats = vec![
                        EchoCardStat {
                            label: "暴击率".to_owned(),
                            value: if idx < 3 { "10.5%" } else { "8.7%" }.to_owned(),
                            tier: SubstatTier::GradeS,
                            max_roll: idx < 3,
                        },
                        EchoCardStat {
                            label: "暴击伤害".to_owned(),
                            value: if idx == 0 { "21.0%" } else { "17.4%" }.to_owned(),
                            tier: SubstatTier::GradeS,
                            max_roll: idx == 0,
                        },
                        EchoCardStat {
                            label: if rid == 1409 { "生命" } else { "攻击" }.to_owned(),
                            value: "9.4%".to_owned(),
                            tier: SubstatTier::GradeA,
                            max_roll: false,
                        },
                        EchoCardStat {
                            label: "共鸣效率".to_owned(),
                            value: "10.8%".to_owned(),
                            tier: SubstatTier::GradeB,
                            max_roll: false,
                        },
                        EchoCardStat {
                            label: "防御".to_owned(),
                            value: "50".to_owned(),
                            tier: SubstatTier::Muted,
                            max_roll: false,
                        },
                    ];

                    EchoRankTile {
                        rank: idx + 1,
                        echo_name: ename.to_owned(),
                        role_name: rname.to_owned(),
                        level: 25,
                        cost,
                        score,
                        grade: grade.to_owned(),
                        main_stats,
                        sub_stats,
                        echo_icon: load_echo(eid).or_else(|| load_echo(6000053)),
                        sonata_icon: load_sonata(sonata),
                        role_avatar: load_avatar(rid),
                    }
                },
            )
            .collect();

        let player_avatar = load_optional_image(kit_assets.join("qq-avatar-reference.png"))
            .or_else(|| load_avatar(1409));

        let data = EchoRankingCardData {
            player: PlayerCapsuleInfo {
                nickname: "千秋".to_owned(),
                uid: "102308639".to_owned(),
                region_badge: None,
                union_level: Some(80),
                world_level: Some(8),
                avatar: player_avatar,
            },
            mode: EchoCardMode::Personal,
            logical_page: 1,
            logical_pages: 9,
            total_roles: 46,
            total_ranked: 215,
            high_grade_count: 58,
            top_score: Some(46.82),
            top_caption: Some("卡提希娅 · 芙露德莉斯".to_owned()),
            tiles,
        };

        let canvas = render_echo_ranking(&data)?;
        let png = canvas.encode_png()?;
        assert!(!png.is_empty());
        assert_eq!(canvas.width(), CANVAS_WIDTH);

        if let Ok(out) = std::env::var("WUWANN_ECHO_CARD_PREVIEW_OUT")
            && !out.trim().is_empty()
        {
            std::fs::write(out, &png)?;
        }
        Ok(())
    }
}
