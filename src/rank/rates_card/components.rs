//! 持有率与出场率统计卡片共用的版式常量、内置纹章与行/表头/胶囊基础绘制组件。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use chrono::{DateTime, FixedOffset, Utc};
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, TextAnchor, TextOverflow, TextStyle,
};

use super::super::model::HoldFilter;
use crate::render::theme::{
    ElementPalette, NUM_FONT_FAMILY, draw_diamond, draw_glass_panel, element_badge_image,
};

/// 1200px 竖版统计画幅：全系列统计卡统一尺寸，手机竖屏免缩放清晰可读。
pub(super) const CANVAS_WIDTH: u32 = 1200;
pub(super) const MARGIN_X: f32 = 30.0;
pub(super) const TOP_Y: f32 = 24.0;
pub(super) const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

pub(super) const MASTHEAD_H: f32 = 176.0;
pub(super) const SECTION_H: f32 = 44.0;
pub(super) const TABLE_HEADER_H: f32 = 46.0;
pub(super) const ROW_H_TOP3: f32 = 108.0;
pub(super) const ROW_H: f32 = 96.0;
pub(super) const ROW_GAP: f32 = 8.0;
pub(super) const DOUBLE_COL_GAP_X: f32 = 16.0;
pub(super) const EMPTY_PANEL_H: f32 = 172.0;

pub(super) fn radiant_tide_emblem() -> Option<&'static Image> {
    crate::render::theme::radiant_tide_icon()
}

pub(super) fn tower_official_emblem() -> Option<&'static Image> {
    crate::render::theme::tower_emblem_icon()
}

pub(super) fn slash_official_emblem() -> Option<&'static Image> {
    crate::render::theme::shenhai_emblem_icon()
}

pub(super) fn row_height_for_rank(rank: usize) -> f32 {
    if rank <= 3 { ROW_H_TOP3 } else { ROW_H }
}

pub(super) fn total_rows_height(count: usize) -> f32 {
    if count == 0 {
        return 0.0;
    }
    let top3 = count.min(3);
    let rest = count.saturating_sub(3);
    top3 as f32 * ROW_H_TOP3 + rest as f32 * ROW_H + count.saturating_sub(1) as f32 * ROW_GAP
}

#[derive(Clone, Copy)]
pub(super) enum MastheadEmblemKind {
    Hold,
    Tower,
    Slash,
}

/// 顶栏左侧官方纹章：使用鸣潮游戏原版高清图标（浮金波纹 / 逆境深塔 / 冥歌海墟）。
pub(super) fn draw_official_masthead_emblem(
    canvas: &mut Canvas,
    rect: Rect,
    kind: MastheadEmblemKind,
) {
    let cx = rect.x + rect.width * 0.5;
    let cy = rect.y + rect.height * 0.5;
    let radius = rect.width * 0.5;

    match kind {
        MastheadEmblemKind::Hold => {
            canvas.fill_circle(cx, cy, radius, Color::rgba(232, 184, 86, 36));
            canvas.fill_circle(cx, cy, radius - 4.0, Color::from_hex(0xFFFBF0));
            canvas.stroke_circle(
                cx,
                cy,
                radius - 1.0,
                Stroke::new(1.5, Color::rgba(216, 154, 34, 155)),
            );
            canvas.stroke_circle(
                cx,
                cy,
                radius - 6.0,
                Stroke::new(0.9, Color::rgba(216, 154, 34, 65)),
            );
            if let Some(img) = radiant_tide_emblem()
                && let Ok(resized) =
                    img.resize_fit(78, 78, FitMode::Contain, ResizeFilter::Lanczos3)
            {
                let px = (cx - resized.width() as f32 * 0.5).round() as i32;
                let py = (cy - resized.height() as f32 * 0.5).round() as i32;
                canvas.paste(&resized, px, py);
            }
        }
        MastheadEmblemKind::Tower => {
            canvas.fill_circle(cx, cy, radius, Color::rgba(47, 116, 208, 30));
            canvas.fill_circle(cx, cy, radius - 4.0, Color::from_hex(0xF2F7FF));
            canvas.stroke_circle(
                cx,
                cy,
                radius - 1.0,
                Stroke::new(1.5, Color::rgba(47, 116, 208, 145)),
            );
            canvas.stroke_circle(
                cx,
                cy,
                radius - 6.0,
                Stroke::new(0.9, Color::rgba(47, 116, 208, 60)),
            );
            if let Some(img) = tower_official_emblem()
                && let Ok(resized) =
                    img.resize_fit(72, 72, FitMode::Contain, ResizeFilter::Lanczos3)
            {
                let px = (cx - resized.width() as f32 * 0.5).round() as i32;
                let py = (cy - resized.height() as f32 * 0.5 - 1.0).round() as i32;
                canvas.paste(&resized, px, py);
            }
        }
        MastheadEmblemKind::Slash => {
            let seal_bg = LinearGradient::vertical(
                rect.y,
                rect.y + rect.height,
                Color::from_hex(0x3B162C),
                Color::from_hex(0x160C1B),
            );
            canvas.fill_linear_gradient(rect, Radius::uniform(radius), &seal_bg);
            canvas.stroke_circle(
                cx,
                cy,
                radius - 1.0,
                Stroke::new(1.6, Color::rgba(224, 96, 134, 185)),
            );
            canvas.stroke_circle(
                cx,
                cy,
                radius - 6.0,
                Stroke::new(0.9, Color::rgba(255, 202, 218, 70)),
            );
            if let Some(img) = slash_official_emblem()
                && let Ok(resized) =
                    img.resize_fit(72, 72, FitMode::Contain, ResizeFilter::Lanczos3)
            {
                let px = (cx - resized.width() as f32 * 0.5).round() as i32;
                let py = (cy - resized.height() as f32 * 0.5).round() as i32;
                canvas.paste(&resized, px, py);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_pill_tag(
    canvas: &mut Canvas,
    fonts: &FontBook,
    text: &str,
    x: f32,
    y: f32,
    height: f32,
    font_size: f32,
    fg: Color,
    bg: Color,
    bd: Color,
) -> f32 {
    let style = TextStyle::new(font_size, fg)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let w = fonts.measure_fast(text, &style).width + 26.0;
    let rect = Rect::new(x, y, w, height);
    canvas.fill_rounded_rect(rect, Radius::uniform(height * 0.5), bg);
    canvas.stroke_rounded_rect(rect, Radius::uniform(height * 0.5), Stroke::new(1.0, bd));
    canvas.draw_text_fast(fonts, text, rect.x + w * 0.5, rect.y + height * 0.5, &style);
    w
}

pub(super) fn draw_obsidian_summary_wing(
    canvas: &mut Canvas,
    fonts: &FontBook,
    wing_rect: Rect,
    kpi1: (&str, &str, &str),
    kpi2: (&str, &str, &str),
    checked_at: Option<DateTime<Utc>>,
    accent: Color,
) {
    let right_r = Radius::new(0.0, 22.0, 22.0, 0.0);
    let wing_bg = LinearGradient::horizontal(
        wing_rect.x,
        wing_rect.x + wing_rect.width,
        Color::from_hex(0x1B2336),
        Color::from_hex(0x0F1524),
    );
    canvas.fill_linear_gradient(wing_rect, right_r, &wing_bg);
    canvas.stroke_line(
        Point::new(wing_rect.x, wing_rect.y + 16.0),
        Point::new(wing_rect.x, wing_rect.y + wing_rect.height - 16.0),
        Stroke::new(1.8, accent.with_opacity(0.65)),
    );

    let k1_x = wing_rect.x + 24.0;
    let k2_x = wing_rect.x + 214.0;
    let k_label_y = wing_rect.y + 34.0;
    let k_val_y = wing_rect.y + 76.0;

    canvas.draw_text_fast(
        fonts,
        kpi1.0,
        k1_x,
        k_label_y,
        &TextStyle::new(13.5, Color::rgba(202, 214, 236, 215))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );
    draw_num_then_unit_left(
        canvas,
        fonts,
        kpi1.1,
        kpi1.2,
        k1_x,
        k_val_y,
        32.0,
        14.5,
        Color::from_hex(0xFFE292),
        Color::rgba(220, 228, 244, 210),
    );

    canvas.stroke_line(
        Point::new(k2_x - 18.0, wing_rect.y + 28.0),
        Point::new(k2_x - 18.0, wing_rect.y + 98.0),
        Stroke::new(1.0, Color::rgba(255, 255, 255, 34)),
    );

    canvas.draw_text_fast(
        fonts,
        kpi2.0,
        k2_x,
        k_label_y,
        &TextStyle::new(13.5, Color::rgba(202, 214, 236, 215))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );
    draw_num_then_unit_left(
        canvas,
        fonts,
        kpi2.1,
        kpi2.2,
        k2_x,
        k_val_y,
        32.0,
        14.5,
        Color::WHITE,
        Color::rgba(220, 228, 244, 210),
    );

    let pill = Rect::new(
        wing_rect.x + 20.0,
        wing_rect.y + 120.0,
        wing_rect.width - 40.0,
        32.0,
    );
    canvas.fill_rounded_rect(pill, Radius::uniform(16.0), Color::rgba(255, 255, 255, 20));
    canvas.stroke_rounded_rect(
        pill,
        Radius::uniform(16.0),
        Stroke::new(0.95, accent.with_opacity(0.45)),
    );
    let time_str = checked_at
        .map(|ts| {
            let bj = FixedOffset::east_opt(8 * 3600).expect("fixed Beijing offset");
            ts.with_timezone(&bj).format("%Y-%m-%d %H:%M").to_string()
        })
        .unwrap_or_else(|| "实时样本".to_owned());
    draw_zh_then_num_left(
        canvas,
        fonts,
        "数据时间",
        &time_str,
        pill.x + 14.0,
        pill.y + 16.0,
        12.5,
        13.5,
        Color::rgba(208, 218, 236, 215),
        Color::from_hex(0xFFE5A4),
    );
}

pub(super) fn draw_section_bar(
    canvas: &mut Canvas,
    fonts: &FontBook,
    accent: Color,
    title: &str,
    right_note: &str,
    y: f32,
) {
    let cy = y + 18.0;
    canvas.fill_rounded_rect(
        Rect::new(MARGIN_X, y + 5.0, 6.0, 26.0),
        Radius::uniform(3.0),
        accent,
    );
    canvas.draw_text_fast(
        fonts,
        title,
        MARGIN_X + 16.0,
        cy,
        &TextStyle::new(23.0, Color::from_hex(0x162033))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        right_note,
        MARGIN_X + CONTENT_W,
        cy,
        &TextStyle::new(14.0, Color::from_hex(0x6B788E))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::RightCenter),
    );
}

pub(super) fn draw_obsidian_header_bar(canvas: &mut Canvas, rect: Rect, border_col: Color) {
    let bg = LinearGradient::horizontal(
        rect.x,
        rect.x + rect.width,
        Color::from_hex(0x1C2438),
        Color::from_hex(0x141B2B),
    );
    canvas.fill_linear_gradient(rect, Radius::uniform(13.0), &bg);
    canvas.stroke_rounded_rect(rect, Radius::uniform(13.0), Stroke::new(1.0, border_col));
}

pub(super) fn draw_row_shell(canvas: &mut Canvas, rect: Rect, rank: usize) {
    let is_top3 = rank <= 3;
    let accent = match rank {
        1 => Color::from_hex(0xD89618),
        2 => Color::from_hex(0x6D82A0),
        3 => Color::from_hex(0xB86D3A),
        _ => Color::rgba(28, 42, 68, 26),
    };
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.5, rect.y + 4.0, rect.width, rect.height),
        Radius::uniform(16.0),
        if rank == 1 {
            Color::rgba(196, 134, 18, 26)
        } else {
            Color::rgba(18, 26, 44, 16)
        },
    );
    let bg = match rank {
        1 => Color::from_hex(0xFFFCF4),
        2 => Color::from_hex(0xF9FBFF),
        3 => Color::from_hex(0xFFFBF7),
        _ if rank.is_multiple_of(2) => Color::from_hex(0xFBFBFD),
        _ => Color::WHITE,
    };
    canvas.fill_rounded_rect(rect, Radius::uniform(16.0), bg);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(16.0),
        Stroke::new(
            if rank == 1 {
                1.7
            } else if is_top3 {
                1.4
            } else {
                0.95
            },
            if is_top3 {
                accent.with_opacity(if rank == 1 { 0.72 } else { 0.55 })
            } else {
                Color::rgba(28, 42, 68, 24)
            },
        ),
    );
    if is_top3 {
        canvas.fill_rounded_rect(
            Rect::new(rect.x + 5.0, rect.y + 14.0, 5.5, rect.height - 28.0),
            Radius::uniform(2.75),
            accent,
        );
    }
}

pub(super) fn draw_rank_cell(canvas: &mut Canvas, fonts: &FontBook, cx: f32, cy: f32, rank: usize) {
    if rank <= 3 {
        let (accent, mbg, fg, _) = podium_medal_style(rank - 1);
        let sz = 42.0;
        let mrect = Rect::new(cx - sz * 0.5, cy - sz * 0.5, sz, sz);
        canvas.fill_rounded_rect(mrect, Radius::uniform(12.0), mbg);
        canvas.stroke_rounded_rect(
            mrect,
            Radius::uniform(12.0),
            Stroke::new(1.25, accent.with_opacity(0.82)),
        );
        canvas.draw_text_fast(
            fonts,
            &rank.to_string(),
            cx,
            cy - 0.5,
            &TextStyle::new(22.0, fg)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    } else {
        canvas.draw_text_fast(
            fonts,
            &format!("{rank:02}"),
            cx,
            cy - 0.5,
            &TextStyle::new(21.0, Color::from_hex(0x55627A))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_character_identity_cell(
    canvas: &mut Canvas,
    fonts: &FontBook,
    x: f32,
    row_y: f32,
    row_h: f32,
    span_w: f32,
    name: &str,
    star_level: u32,
    attribute_id: u32,
    portrait: Option<&Image>,
    is_top3: bool,
) {
    let av_size = if is_top3 { 78.0 } else { 72.0 };
    let av_rect = Rect::new(x, row_y + (row_h - av_size) * 0.5, av_size, av_size);
    draw_portrait_square(
        canvas,
        fonts,
        av_rect,
        name,
        star_level,
        portrait,
        if is_top3 { 14.0 } else { 13.0 },
    );

    let info_x = av_rect.x + av_rect.width + 12.0;
    let mut name_x = info_x;
    let elem_sz = if is_top3 { 22u32 } else { 20u32 };
    let name_cy = row_y + row_h * 0.37;
    if let Some(elem) = element_badge_image(attribute_id)
        && let Ok(resized) =
            elem.resize_fit(elem_sz, elem_sz, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(
            &resized,
            name_x.round() as i32,
            (name_cy - elem_sz as f32 * 0.5).round() as i32,
        );
        name_x += elem_sz as f32 + 4.0;
    }
    canvas.draw_text_fast(
        fonts,
        name,
        name_x,
        name_cy,
        &TextStyle::new(if is_top3 { 21.5 } else { 20.0 }, Color::from_hex(0x141C2B))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter)
            .max_width((x + span_w - name_x).max(88.0))
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    let star_col = if star_level >= 5 {
        Color::from_hex(0xDC9822)
    } else {
        Color::from_hex(0x8858DA)
    };
    let stars = star_level.clamp(4, 5);
    let star_y = row_y + row_h * 0.69;
    for s_i in 0..stars {
        draw_diamond(
            canvas,
            info_x + 5.0 + s_i as f32 * 14.0,
            star_y,
            if is_top3 { 4.5 } else { 4.2 },
            star_col,
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_rate_bar_cell(
    canvas: &mut Canvas,
    fonts: &FontBook,
    x: f32,
    row_y: f32,
    row_h: f32,
    width: f32,
    rate_text: &str,
    rate_val: f64,
    rate_col: Color,
    is_top3: bool,
) {
    canvas.draw_text_fast(
        fonts,
        rate_text,
        x,
        row_y + row_h * 0.38,
        &TextStyle::new(if is_top3 { 29.0 } else { 26.0 }, rate_col)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );

    let bar_y = row_y + row_h * 0.68;
    let bar_h = if is_top3 { 10.5 } else { 9.5 };
    canvas.fill_rounded_rect(
        Rect::new(x, bar_y, width, bar_h),
        Radius::uniform(bar_h * 0.5),
        Color::rgba(28, 42, 68, 22),
    );
    if rate_val > 0.2 {
        let fw = (width * (rate_val as f32 / 100.0).clamp(0.02, 1.0)).max(10.0);
        let grad = LinearGradient::horizontal(x, x + fw, rate_col, rate_col.with_opacity(0.68));
        canvas.fill_linear_gradient(
            Rect::new(x, bar_y, fw, bar_h),
            Radius::uniform(bar_h * 0.5),
            &grad,
        );
    }
}

pub(super) fn draw_portrait_square(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    name: &str,
    star_level: u32,
    portrait: Option<&Image>,
    radius: f32,
) {
    let is_five = star_level >= 5;
    let star_accent = if is_five {
        Color::from_hex(0xDF9E2A)
    } else {
        Color::from_hex(0x8C5BE0)
    };
    let bg = LinearGradient::vertical(
        rect.y,
        rect.y + rect.height,
        if is_five {
            Color::from_hex(0xF8F1E3)
        } else {
            Color::from_hex(0xF0EBF9)
        },
        Color::from_hex(0xE8EDF6),
    );
    canvas.fill_linear_gradient(rect, Radius::uniform(radius), &bg);

    if let Some(img) = portrait {
        let w = rect.width.ceil().max(1.0) as u32;
        let h = rect.height.ceil().max(1.0) as u32;
        if let Ok(resized) = img.resize_fit(w, h, FitMode::Cover, ResizeFilter::Lanczos3) {
            canvas.paste_rounded(
                &resized,
                rect.x.round() as i32,
                rect.y.round() as i32,
                Radius::uniform(radius),
            );
        }
    } else if let Some(initial) = name.chars().next() {
        canvas.draw_text_fast(
            fonts,
            &initial.to_string(),
            rect.x + rect.width * 0.5,
            rect.y + rect.height * 0.5,
            &TextStyle::new(rect.width * 0.36, Color::from_hex(0x64728A))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }

    canvas.fill_rounded_rect(
        Rect::new(rect.x + 12.0, rect.y, rect.width - 24.0, 2.8),
        Radius::uniform(1.4),
        star_accent,
    );
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(radius),
        Stroke::new(1.1, star_accent.with_opacity(0.45)),
    );
}

pub(super) fn draw_empty_panel(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    rect: Rect,
    title: &str,
    desc: &str,
) {
    draw_glass_panel(canvas, rect, 20.0, palette, false);
    let cx = rect.x + rect.width * 0.5;
    canvas.draw_text_fast(
        fonts,
        title,
        cx,
        rect.y + 68.0,
        &TextStyle::new(22.0, Color::from_hex(0x182132))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        desc,
        cx,
        rect.y + 108.0,
        &TextStyle::new(15.0, Color::from_hex(0x687488))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
}

// ──────────────────────────── 元数据与配色辅助 ────────────────────────────

pub(super) fn filter_badge_label(filter: HoldFilter) -> &'static str {
    match filter {
        HoldFilter::Five => "五星角色",
        HoldFilter::Four => "四星角色",
        HoldFilter::Up => "限定 UP",
        HoldFilter::All => "全部角色",
    }
}

pub(super) fn filter_badge_colors(filter: HoldFilter) -> (Color, Color, Color) {
    match filter {
        HoldFilter::Five => (
            Color::from_hex(0x7A4B04),
            Color::from_hex(0xFDF0CC),
            Color::from_hex(0xD89A28),
        ),
        HoldFilter::Up => (
            Color::from_hex(0x981A3A),
            Color::from_hex(0xFDE6EE),
            Color::from_hex(0xD43E66),
        ),
        HoldFilter::Four => (
            Color::from_hex(0x5B2FA8),
            Color::from_hex(0xEFE8FC),
            Color::from_hex(0x8D5CE0),
        ),
        HoldFilter::All => (
            Color::from_hex(0x283854),
            Color::from_hex(0xE8EEF8),
            Color::from_hex(0x6D82A6),
        ),
    }
}

pub(super) fn podium_medal_style(idx: usize) -> (Color, Color, Color, &'static str) {
    match idx {
        0 => (
            Color::from_hex(0xD89618),
            Color::from_hex(0xF8D572),
            Color::from_hex(0x281902),
            "TOP 1",
        ),
        1 => (
            Color::from_hex(0x6D82A0),
            Color::from_hex(0xDCE4F0),
            Color::from_hex(0x1E2A3D),
            "TOP 2",
        ),
        _ => (
            Color::from_hex(0xB86D3A),
            Color::from_hex(0xF2CEB0),
            Color::from_hex(0x2E1606),
            "TOP 3",
        ),
    }
}

pub(super) fn rate_tier_color(rate: f64) -> Color {
    if rate >= 75.0 {
        Color::from_hex(0xC62C52)
    } else if rate >= 50.0 {
        Color::from_hex(0xC67B0C)
    } else if rate >= 25.0 {
        Color::from_hex(0x286AD0)
    } else {
        Color::from_hex(0x526480)
    }
}

pub(super) fn chain_accent_color(chain: usize) -> Color {
    match chain {
        0 => Color::from_hex(0x3B74D4),
        1 | 2 => Color::from_hex(0x168DC4),
        3..=5 => Color::from_hex(0x824CE0),
        _ => Color::from_hex(0xD89214),
    }
}

pub(super) fn chain_text_color(chain: usize) -> Color {
    match chain {
        0 => Color::from_hex(0x1A4999),
        1 | 2 => Color::from_hex(0x0B5F88),
        3..=5 => Color::from_hex(0x5625A8),
        _ => Color::from_hex(0x965802),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_num_then_unit_left(
    canvas: &mut Canvas,
    fonts: &FontBook,
    num: &str,
    unit: &str,
    x: f32,
    cy: f32,
    num_size: f32,
    unit_size: f32,
    num_col: Color,
    unit_col: Color,
) -> f32 {
    let nstyle = TextStyle::new(num_size, num_col)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, num, x, cy - 0.5, &nstyle);
    let nw = fonts.measure_fast(num, &nstyle).width;
    if unit.is_empty() {
        return nw;
    }
    let ustyle = TextStyle::new(unit_size, unit_col)
        .weight(FontWeight::Medium)
        .anchor(TextAnchor::LeftCenter);
    let gap = if num_size >= 24.0 { 4.0 } else { 2.5 };
    let y_off = if num_size >= 24.0 { 4.5 } else { 0.8 };
    canvas.draw_text_fast(fonts, unit, x + nw + gap, cy + y_off, &ustyle);
    nw + gap + fonts.measure_fast(unit, &ustyle).width
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_zh_then_num_left(
    canvas: &mut Canvas,
    fonts: &FontBook,
    label: &str,
    num: &str,
    x: f32,
    cy: f32,
    zh_size: f32,
    num_size: f32,
    zh_col: Color,
    num_col: Color,
) {
    let zstyle = TextStyle::new(zh_size, zh_col)
        .weight(FontWeight::Medium)
        .anchor(TextAnchor::LeftCenter);
    let zw = fonts.measure_fast(label, &zstyle).width;
    canvas.draw_text_fast(fonts, label, x, cy + 0.5, &zstyle);
    canvas.draw_text_fast(
        fonts,
        num,
        x + zw + 6.0,
        cy - 0.5,
        &TextStyle::new(num_size, num_col)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
}
