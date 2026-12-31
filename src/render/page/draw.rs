//! 通用分页卡片的画布绘制与头图合成模块。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::sync::{Arc, OnceLock};

use anyhow::{Result, ensure};
use image::{RgbaImage, imageops};
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Radius, Rect,
    ResizeFilter, Stroke, TextAnchor, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use super::super::{document::RenderedPage, icons::DocumentIcons, rich_text::highlight_buff_spans};
use super::{
    CARD_PAD_X, CARD_TOP_Y, CELL_PADDING, DrawOp, FOOTER_H, HEADING_INK, INK, MARGIN, OUTER_X,
    PAGE_HEIGHT, PAGE_WIDTH, ROW_ICON_INDENT, ROW_ICON_SIZE, SUBTITLE_LINE, SUBTITLE_SIZE,
    TABLE_LINE, TABLE_SIZE, TITLE_LINE, TITLE_SIZE, WIDTH, WikiLayout,
};
use crate::{
    graphics::encode_canvas,
    render::theme::{
        ElementPalette, NUM_FONT_FAMILY, draw_apple_glass_sheen, draw_nuono_footer,
        prepare_apple_hero_backdrop, wuwa_official_logo, wuwann_font_book,
    },
};

fn wiki_hero_bg() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| Image::decode(include_bytes!("../../../assets/wiki/bg_wiki_hero.jpg")).ok())
        .as_ref()
}

pub(crate) fn render_page_with_output(
    layout: WikiLayout,
    page: usize,
    portrait: Option<Arc<RgbaImage>>,
    output: &ImageOutputSettings,
) -> Result<RenderedPage> {
    render_page_with_icons_with_output(layout, page, portrait, &DocumentIcons::default(), output)
}

pub(crate) fn render_page_with_icons_with_output(
    layout: WikiLayout,
    page: usize,
    portrait: Option<Arc<RgbaImage>>,
    icons: &DocumentIcons,
    output: &ImageOutputSettings,
) -> Result<RenderedPage> {
    render_page_inner(layout, page, portrait, icons, None, output)
}

fn draw_soft_shadow(canvas: &mut Canvas, rect: Rect, radius: f32) {
    for (spread, alpha) in [
        (12.0_f32, 3u8),
        (9.0, 4u8),
        (6.0, 6u8),
        (3.5, 8u8),
        (1.5, 10u8),
    ] {
        canvas.fill_rounded_rect(
            Rect::new(
                rect.x - spread * 0.5,
                rect.y - spread * 0.25,
                rect.width + spread,
                rect.height + spread * 0.85,
            ),
            Radius::uniform(radius + spread * 0.5),
            Color::rgba(18, 28, 48, alpha),
        );
    }
}

fn render_page_inner(
    layout: WikiLayout,
    page: usize,
    portrait: Option<Arc<RgbaImage>>,
    icons: &DocumentIcons,
    report: Option<(usize, usize)>,
    output: &ImageOutputSettings,
) -> Result<RenderedPage> {
    ensure!(
        page > 0 && page <= layout.pages.len(),
        "当前报告共有 {} 页，请选择有效页码",
        layout.pages.len()
    );
    let total_pages = layout.pages.len();
    if let Some((report_page, report_total)) = report {
        ensure!(
            report_total >= total_pages
                && report_total <= 256
                && report_total - total_pages <= 128
                && report_page == report_total - total_pages + page,
            "完整公开报告页码与文字页不一致"
        );
    }

    let fonts = wuwann_font_book();
    let page_data = &layout.pages[page - 1];
    let card_w = PAGE_WIDTH - OUTER_X * 2;
    let content_end_y = page_data.y.max(layout.header_height + 40);
    let final_height = (content_end_y + FOOTER_H + 14).clamp(360, PAGE_HEIGHT);
    let card_h = final_height.saturating_sub(CARD_TOP_Y + FOOTER_H);
    ensure!(
        u64::from(PAGE_WIDTH) * u64::from(final_height) <= 3 * 1024 * 1024,
        "报告画布超过像素限制"
    );

    // 1. 先在卡片内画布（原点对应卡片左上角）绘制顶栏与全部正文内容
    let mut card_canvas = Canvas::new(card_w, card_h, Color::WHITE)
        .map_err(|e| anyhow::anyhow!("创建图鉴卡片画布失败: {e}"))?;
    draw_hero_header(
        &mut card_canvas,
        fonts,
        &layout,
        page,
        total_pages,
        portrait.as_deref(),
        icons,
    );

    let ox = OUTER_X as i32;
    let oy = CARD_TOP_Y as i32;
    let accent = layout.theme.accent;

    for op in &page_data.ops {
        match op {
            DrawOp::Rule(y) => {
                let ly = (*y as i32 - oy) as f32;
                let rule_grad = LinearGradient::horizontal(
                    CARD_PAD_X as f32,
                    (card_w - CARD_PAD_X) as f32,
                    Color::rgba(accent.r, accent.g, accent.b, 80),
                    Color::from_hex(0xE8EEF6),
                );
                card_canvas.fill_linear_gradient(
                    Rect::new(CARD_PAD_X as f32, ly, WIDTH as f32, 1.1),
                    Radius::ZERO,
                    &rule_grad,
                );
            }
            DrawOp::Icon {
                key,
                label,
                x,
                y,
                size,
            } => {
                let ix = (*x as i32 - ox) as f32;
                let iy = (*y as i32 - oy) as f32;
                draw_icon_pedestal(
                    &mut card_canvas,
                    fonts,
                    icons.get(key),
                    label.as_deref(),
                    accent,
                    Rect::new(ix, iy, *size as f32, *size as f32),
                    true,
                );
            }
            DrawOp::SonataChips { items, y } => {
                let mut cx = CARD_PAD_X as f32;
                let mut cy = (*y as i32 - oy) as f32;
                let chip_h = 34.0_f32;
                let gap = 10.0_f32;
                let max_x = CARD_PAD_X as f32 + WIDTH as f32;
                let style = TextStyle::new(15.0, HEADING_INK)
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::LeftCenter);
                for (name, key) in items {
                    let cw =
                        (fonts.measure_fast(name, &style).width.ceil() + 44.0).min(WIDTH as f32);
                    if cx > CARD_PAD_X as f32 && cx + cw > max_x {
                        cx = CARD_PAD_X as f32;
                        cy += chip_h + 8.0;
                    }
                    let cr = Rect::new(cx, cy, cw, chip_h);
                    card_canvas.fill_rounded_rect(
                        cr,
                        Radius::uniform(17.0),
                        Color::from_hex(0xF1F5FC),
                    );
                    card_canvas.stroke_rounded_rect(
                        cr,
                        Radius::uniform(17.0),
                        Stroke::new(0.9, Color::rgba(accent.r, accent.g, accent.b, 72)),
                    );
                    draw_icon_pedestal(
                        &mut card_canvas,
                        fonts,
                        icons.get(key),
                        None,
                        accent,
                        Rect::new(cx + 5.0, cy + 5.0, 24.0, 24.0),
                        true,
                    );
                    card_canvas.draw_text_fast(fonts, name, cx + 35.0, cy + chip_h * 0.5, &style);
                    cx += cw + gap;
                }
            }
            DrawOp::Text {
                text,
                x,
                y,
                size,
                heading,
            } => {
                let tx = (*x as i32 - ox) as f32;
                let ty = (*y as i32 - oy) as f32;
                if *heading {
                    // 无图标章节在左侧绘制精致色标竖条（若章节标题含元素词则自动匹配元素色）
                    if *x == MARGIN + 14 {
                        let bar_color = element_cell_color(text).unwrap_or(accent);
                        card_canvas.fill_rounded_rect(
                            Rect::new(CARD_PAD_X as f32, ty + 4.0, 4.5, 20.0),
                            Radius::uniform(2.25),
                            bar_color,
                        );
                    }
                    card_canvas.draw_text_fast(
                        fonts,
                        text,
                        tx,
                        ty + 1.0,
                        &TextStyle::new(*size, HEADING_INK)
                            .weight(FontWeight::Bold)
                            .anchor(TextAnchor::LeftTop),
                    );
                } else if !text.is_empty() {
                    draw_highlighted_line(&mut card_canvas, fonts, text, tx, ty, *size, accent);
                }
            }
            DrawOp::Table {
                cells,
                widths,
                y,
                height,
                header,
                stripe,
                icon,
            } => {
                let ty = (*y as i32 - oy) as f32;
                let th = *height as f32;
                let tx0 = CARD_PAD_X as f32;
                let row_rect = Rect::new(tx0, ty, WIDTH as f32, th);
                if *header {
                    card_canvas.fill_rounded_rect(
                        row_rect,
                        Radius::new(10.0, 10.0, 0.0, 0.0),
                        Color::from_hex(0xEDF2FA),
                    );
                    card_canvas.fill_rect(
                        Rect::new(tx0, ty + th - 1.2, WIDTH as f32, 1.2),
                        Color::rgba(accent.r, accent.g, accent.b, 85),
                    );
                } else {
                    let bg = if *stripe {
                        Color::from_hex(0xF8FAFD)
                    } else {
                        Color::WHITE
                    };
                    card_canvas.fill_rect(row_rect, bg);
                    card_canvas.fill_rect(
                        Rect::new(tx0, ty + th - 1.0, WIDTH as f32, 1.0),
                        Color::from_hex(0xE8EEF6),
                    );
                }

                let mut cx = tx0;
                for (column, (lines, width)) in cells.iter().zip(widths).enumerate() {
                    let cw = *width as f32;
                    if column > 0 {
                        card_canvas.fill_rect(
                            Rect::new(cx, ty + 6.0, 1.0, (th - 12.0).max(0.0)),
                            if *header {
                                Color::rgba(accent.r, accent.g, accent.b, 32)
                            } else {
                                Color::from_hex(0xEEF2F8)
                            },
                        );
                    }
                    let indent = if column == 0 && icon.is_some() {
                        ROW_ICON_INDENT as f32
                    } else {
                        0.0
                    };
                    if column == 0
                        && let Some(key) = icon
                    {
                        let iy = ty + (th - ROW_ICON_SIZE as f32) * 0.5;
                        let rarity_col = cells
                            .get(2)
                            .and_then(|c| c.first())
                            .and_then(|v| rarity_accent_color(v));
                        let row_fallback = cells
                            .get(2)
                            .and_then(|c| c.first())
                            .map(|v| row_fallback_label(v));
                        draw_icon_pedestal(
                            &mut card_canvas,
                            fonts,
                            icons.get(key),
                            row_fallback.as_deref(),
                            rarity_col.unwrap_or(accent),
                            Rect::new(
                                cx + CELL_PADDING as f32,
                                iy,
                                ROW_ICON_SIZE as f32,
                                ROW_ICON_SIZE as f32,
                            ),
                            rarity_col.is_some(),
                        );
                    }
                    let text_h = lines.len().max(1) as f32 * TABLE_LINE as f32;
                    let start_y = ty + (th - text_h) * 0.5 + 1.0;
                    for (line_idx, text) in lines.iter().enumerate() {
                        let lx = cx + CELL_PADDING as f32 + 2.0 + indent;
                        let ly = start_y + line_idx as f32 * TABLE_LINE as f32;
                        if *header {
                            card_canvas.draw_text_fast(
                                fonts,
                                text,
                                lx,
                                ly,
                                &TextStyle::new(TABLE_SIZE, Color::from_hex(0x1B2942))
                                    .weight(FontWeight::Bold)
                                    .anchor(TextAnchor::LeftTop),
                            );
                        } else if is_rarity_digit_cell(cells, column, text) {
                            let (star_txt, star_col) = match text.trim() {
                                "5" => ("5★", Color::from_hex(0xC2841C)),
                                "4" => ("4★", Color::from_hex(0x7B4BC2)),
                                "3" => ("3★", Color::from_hex(0x2D74B8)),
                                "2" => ("2★", Color::from_hex(0x2A8A5E)),
                                "1" => ("1★", Color::from_hex(0x6E7A92)),
                                _ => (text.as_str(), Color::from_hex(0x5B677E)),
                            };
                            card_canvas.draw_text_fast(
                                fonts,
                                star_txt,
                                lx,
                                ly,
                                &TextStyle::new(TABLE_SIZE, star_col)
                                    .family(NUM_FONT_FAMILY)
                                    .weight(FontWeight::Bold)
                                    .anchor(TextAnchor::LeftTop),
                            );
                        } else if is_numeric_cell(text) {
                            card_canvas.draw_text_fast(
                                fonts,
                                text,
                                lx,
                                ly,
                                &TextStyle::new(TABLE_SIZE, Color::from_hex(0x1F2D45))
                                    .family(NUM_FONT_FAMILY)
                                    .weight(FontWeight::Medium)
                                    .anchor(TextAnchor::LeftTop),
                            );
                        } else if let Some((def_color, def_weight)) = defense_tier_cell_style(text)
                        {
                            card_canvas.draw_text_fast(
                                fonts,
                                text,
                                lx,
                                ly,
                                &TextStyle::new(TABLE_SIZE, def_color)
                                    .weight(def_weight)
                                    .anchor(TextAnchor::LeftTop),
                            );
                        } else if let Some(elem_color) = element_cell_color(text) {
                            card_canvas.draw_text_fast(
                                fonts,
                                text,
                                lx,
                                ly,
                                &TextStyle::new(TABLE_SIZE, elem_color)
                                    .weight(FontWeight::Medium)
                                    .anchor(TextAnchor::LeftTop),
                            );
                        } else {
                            card_canvas.draw_text_fast(
                                fonts,
                                text,
                                lx,
                                ly,
                                &TextStyle::new(TABLE_SIZE, INK)
                                    .weight(FontWeight::Regular)
                                    .anchor(TextAnchor::LeftTop),
                            );
                        }
                    }
                    cx += cw;
                }
            }
        }
    }

    // 2. 合成到外层浅珠白底板：先落同心柔和投影，再贴四角圆角卡片与精致描边，底部绘制 nuono 品牌页脚
    let mut final_canvas = Canvas::new(PAGE_WIDTH, final_height, Color::from_hex(0xEFF2F8))
        .map_err(|e| anyhow::anyhow!("创建图鉴外层画布失败: {e}"))?;
    let bg_grad = LinearGradient::vertical(
        0.0,
        final_height as f32,
        Color::from_hex(0xF5F7FB),
        Color::from_hex(0xE9EEF7),
    );
    final_canvas.fill_linear_gradient(
        Rect::new(0.0, 0.0, PAGE_WIDTH as f32, final_height as f32),
        Radius::ZERO,
        &bg_grad,
    );

    let card_rect = Rect::new(
        OUTER_X as f32,
        CARD_TOP_Y as f32,
        card_w as f32,
        card_h as f32,
    );
    draw_soft_shadow(&mut final_canvas, card_rect, 20.0);
    card_canvas.round_corners(Radius::uniform(20.0));
    final_canvas.paste(&card_canvas.into_image(), OUTER_X as i32, CARD_TOP_Y as i32);
    final_canvas.stroke_rounded_rect(
        card_rect,
        Radius::uniform(20.0),
        Stroke::new(1.1, Color::from_hex(0xDCE2EE)),
    );

    let footer_y = card_rect.bottom() + 10.0;
    draw_nuono_footer(
        &mut final_canvas,
        &ElementPalette::for_attribute(0),
        OUTER_X as f32,
        footer_y,
        card_w as f32,
    );

    let page_badge = match report {
        Some((report_page, report_total)) => {
            format!("第 {page}/{total_pages} 页 · 总 {report_page}/{report_total}")
        }
        None => format!("第 {page} / {total_pages} 页"),
    };
    final_canvas.draw_text_fast(
        fonts,
        &page_badge,
        card_rect.right() - 6.0,
        footer_y + 28.0,
        &TextStyle::new(13.5, Color::from_hex(0x74809A))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::RightCenter),
    );

    let bytes = encode_canvas(final_canvas, output)?;
    ensure!(
        bytes.len() <= nuono_plugin::media::MAX_IMAGE_BYTES,
        "图鉴 PNG 超过平台图片大小限制"
    );
    let (page, total_pages) = report.unwrap_or((page, total_pages));
    Ok(RenderedPage {
        bytes,
        page,
        total_pages,
        source_notice: None,
    })
}

fn draw_hero_header(
    card_canvas: &mut Canvas,
    fonts: &FontBook,
    layout: &WikiLayout,
    page: usize,
    total_pages: usize,
    portrait: Option<&RgbaImage>,
    icons: &DocumentIcons,
) {
    let cw = card_canvas.width();
    let hh = layout.hero_height;
    let rect = Rect::new(0.0, 0.0, cw as f32, hh as f32);

    if let Some(bg) = wiki_hero_bg()
        && let Some(backdrop) = prepare_apple_hero_backdrop(bg, cw, hh, 3.5)
    {
        card_canvas.paste(&backdrop, 0, 0);
    } else {
        let fallback = LinearGradient::horizontal(
            0.0,
            cw as f32,
            Color::from_hex(0x1B2438),
            Color::from_hex(0x2B3954),
        );
        card_canvas.fill_linear_gradient(rect, Radius::ZERO, &fallback);
    }

    // 若携带角色立绘，将角色大立绘柔和融进顶栏右侧作为专属视觉背景
    if let Some(raw_portrait) = portrait {
        let blend_w = (cw / 2).max(240);
        let blended = build_hero_portrait_blend(raw_portrait, blend_w, hh);
        if let Ok(img) = Image::from_rgba8(blend_w, hh, blended.into_raw()) {
            card_canvas.paste(&img, (cw - blend_w) as i32, 0);
        }
    }
    draw_apple_glass_sheen(card_canvas, cw as f32);

    let scrim = LinearGradient::horizontal(
        0.0,
        cw as f32,
        Color::rgba(14, 20, 34, 215),
        Color::rgba(20, 28, 46, 132),
    );
    card_canvas.fill_linear_gradient(rect, Radius::ZERO, &scrim);

    // 底部 2px 主题色流光细线
    let accent = layout.theme.accent;
    let bottom_line =
        LinearGradient::horizontal(0.0, cw as f32, accent, Color::rgba(232, 192, 108, 190));
    card_canvas.fill_linear_gradient(
        Rect::new(0.0, hh as f32 - 2.2, cw as f32, 2.2),
        Radius::ZERO,
        &bottom_line,
    );

    // 顶栏左：官方鸣潮 Logo + 分类胶囊 + 多页角标
    let lx = CARD_PAD_X as f32;
    let meta_y = 30.0_f32;
    let mut cx = lx;
    if let Some(logo) = wuwa_official_logo()
        && let Ok(resized) = logo.resize_fit(78, 22, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        card_canvas.paste(
            &resized,
            cx.round() as i32,
            (meta_y - resized.height() as f32 * 0.5).round() as i32,
        );
        cx += resized.width() as f32 + 12.0;
    }
    card_canvas.fill_rounded_rect(
        Rect::new(cx, meta_y - 7.5, 1.3, 15.0),
        Radius::uniform(0.65),
        Color::rgba(255, 255, 255, 95),
    );
    cx += 12.0;

    let badge_style = TextStyle::new(12.5, Color::from_hex(0xFCE5A8))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let badge_w = fonts.measure_fast(layout.theme.badge, &badge_style).width + 18.0;
    let badge_rect = Rect::new(cx, meta_y - 11.5, badge_w, 23.0);
    card_canvas.fill_rounded_rect(
        badge_rect,
        Radius::uniform(11.5),
        Color::rgba(245, 206, 120, 38),
    );
    card_canvas.stroke_rounded_rect(
        badge_rect,
        Radius::uniform(11.5),
        Stroke::new(0.9, Color::rgba(245, 206, 120, 110)),
    );
    card_canvas.draw_text_fast(
        fonts,
        layout.theme.badge,
        badge_rect.x + badge_w * 0.5,
        meta_y,
        &badge_style,
    );
    cx = badge_rect.right() + 10.0;

    // 顶栏内嵌官方元素/武器类型徽章
    for badge_key in &layout.hero_badges {
        if let Some(raw) = icons.get(badge_key) {
            let bs = 24u32;
            let br = Rect::new(cx, meta_y - 12.0, bs as f32, bs as f32);
            card_canvas.fill_rounded_rect(
                br,
                Radius::uniform(12.0),
                Color::rgba(255, 255, 255, 26),
            );
            let fitted = fit_padded_rgba(raw.as_ref(), bs, bs, 2);
            if let Ok(img) = Image::from_rgba8(bs, bs, fitted.into_raw()) {
                card_canvas.paste(&img, cx.round() as i32, (meta_y - 12.0).round() as i32);
            }
            cx += bs as f32 + 8.0;
        }
    }

    if total_pages > 1 {
        let ptxt = format!("P{page}/{total_pages}");
        let ps = TextStyle::new(11.8, Color::rgba(225, 234, 248, 220))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::Center);
        let pw = fonts.measure_fast(&ptxt, &ps).width + 16.0;
        let pr = Rect::new(cx, meta_y - 10.5, pw, 21.0);
        card_canvas.fill_rounded_rect(pr, Radius::uniform(10.5), Color::rgba(255, 255, 255, 28));
        card_canvas.draw_text_fast(fonts, &ptxt, pr.x + pw * 0.5, meta_y, &ps);
    }

    // 标题与副标题
    let mut ty = 56.0_f32;
    for line in &layout.title_lines {
        card_canvas.draw_text_fast(
            fonts,
            line,
            lx,
            ty,
            &TextStyle::new(TITLE_SIZE, Color::WHITE)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftTop),
        );
        ty += TITLE_LINE as f32;
    }
    ty += 2.0;
    for line in &layout.subtitle_lines {
        card_canvas.draw_text_fast(
            fonts,
            line,
            lx,
            ty,
            &TextStyle::new(SUBTITLE_SIZE, Color::rgba(220, 229, 244, 218))
                .weight(FontWeight::Regular)
                .anchor(TextAnchor::LeftTop),
        );
        ty += SUBTITLE_LINE as f32;
    }

    // 右侧通透玻璃立绘/图标展台（仅在存在真实立绘或内置官方徽章时绘制，避免空白占位框）
    let artwork = portrait.or_else(|| {
        layout
            .header_icon
            .as_ref()
            .and_then(|key| icons.get(key).map(Arc::as_ref))
    });
    if let Some(raw) = artwork {
        let box_s = 122u32;
        let bx = (cw - CARD_PAD_X - box_s) as f32;
        let by = ((hh as f32 - box_s as f32) * 0.5).max(16.0);
        let br = Rect::new(bx, by, box_s as f32, box_s as f32);
        let r = Radius::uniform(16.0);
        card_canvas.fill_rounded_rect(br, r, Color::rgba(14, 20, 36, 155));

        let fitted = if layout.portrait_id.is_some() {
            // 角色立绘采用偏上方的居中裁切，突出脸部与上半身构图
            crop_upper_portrait(raw, box_s, box_s)
        } else {
            fit_padded_rgba(raw, box_s, box_s, 14)
        };
        if let Ok(img) = Image::from_rgba8(box_s, box_s, fitted.into_raw())
            && let Ok(mut ic) = Canvas::new(box_s, box_s, Color::TRANSPARENT)
        {
            ic.paste(&img, 0, 0);
            ic.round_corners(r);
            card_canvas.paste(&ic.into_image(), bx as i32, by as i32);
        }
        card_canvas.stroke_rounded_rect(br, r, Stroke::new(1.2, Color::rgba(242, 206, 128, 125)));
    }
}

fn crop_upper_portrait(src: &RgbaImage, target_w: u32, target_h: u32) -> RgbaImage {
    let (sw, sh) = src.dimensions();
    if sw == 0 || sh == 0 {
        return RgbaImage::new(target_w, target_h);
    }
    let (cw, ch) = if u64::from(sw) * u64::from(target_h) > u64::from(sh) * u64::from(target_w) {
        (
            (u64::from(sh) * u64::from(target_w) / u64::from(target_h)).clamp(1, u64::from(sw))
                as u32,
            sh,
        )
    } else {
        (
            sw,
            (u64::from(sw) * u64::from(target_h) / u64::from(target_w)).clamp(1, u64::from(sh))
                as u32,
        )
    };
    let cx = (sw - cw) / 2;
    let cy = ((sh - ch) as f32 * 0.16).round() as u32;
    let cropped = imageops::crop_imm(src, cx, cy.min(sh - ch), cw, ch).to_image();
    imageops::resize(&cropped, target_w, target_h, imageops::FilterType::Triangle)
}

fn fit_padded_rgba(src: &RgbaImage, target_w: u32, target_h: u32, pad: u32) -> RgbaImage {
    let inner_w = target_w.saturating_sub(pad * 2).max(1);
    let inner_h = target_h.saturating_sub(pad * 2).max(1);
    let thumb = imageops::thumbnail(src, inner_w, inner_h);
    let mut out = RgbaImage::new(target_w, target_h);
    let ox = (target_w.saturating_sub(thumb.width())) / 2;
    let oy = (target_h.saturating_sub(thumb.height())) / 2;
    imageops::overlay(&mut out, &thumb, i64::from(ox), i64::from(oy));
    out
}

fn build_hero_portrait_blend(src: &RgbaImage, target_w: u32, target_h: u32) -> RgbaImage {
    let mut base = crop_upper_portrait(src, target_w, target_h);
    let w_f = target_w.max(1) as f32;
    for y in 0..target_h {
        for x in 0..target_w {
            let t = (x as f32 / w_f).clamp(0.0, 1.0);
            let fade = t.powf(1.35) * 0.52;
            let px = base.get_pixel_mut(x, y);
            px[3] = ((px[3] as f32) * fade).round() as u8;
        }
    }
    base
}

pub(super) fn fallback_badge_label(heading: &str) -> Option<String> {
    if let Some(rest) = heading.strip_prefix('第')
        && let Some((num, _)) = rest.split_once('链')
    {
        return Some(
            match num.trim() {
                "1" => "I",
                "2" => "II",
                "3" => "III",
                "4" => "IV",
                "5" => "V",
                "6" => "VI",
                other => other,
            }
            .to_owned(),
        );
    }
    if heading.starts_with("常态攻击") {
        Some("普".into())
    } else if heading.starts_with("共鸣技能") {
        Some("技".into())
    } else if heading.starts_with("共鸣回路") {
        Some("路".into())
    } else if heading.starts_with("共鸣解放") {
        Some("解".into())
    } else if heading.starts_with("变奏技能") {
        Some("变".into())
    } else if heading.starts_with("延奏技能") {
        Some("延".into())
    } else if heading.starts_with("谐度破坏") {
        Some("谐".into())
    } else if heading.starts_with("属性加成") {
        Some("属".into())
    } else if heading.starts_with("固有技能") {
        Some("固".into())
    } else {
        None
    }
}

fn row_fallback_label(cell: &str) -> String {
    match cell.trim() {
        "5" => "5★".into(),
        "4" => "4★".into(),
        "3" => "3★".into(),
        "2" => "2★".into(),
        "1" => "1★".into(),
        "海啸级" | "怒涛级" => "C4".into(),
        "巨浪级" => "C3".into(),
        "轻波级" => "C1".into(),
        _ => "◆".into(),
    }
}

fn rarity_accent_color(cell: &str) -> Option<Color> {
    match cell.trim() {
        "5" => Some(Color::from_hex(0xE8B952)),
        "4" => Some(Color::from_hex(0xB486F2)),
        "3" => Some(Color::from_hex(0x5CA9E8)),
        "2" => Some(Color::from_hex(0x4FC48E)),
        "1" => Some(Color::from_hex(0x9BA7BC)),
        _ => None,
    }
}

fn is_rarity_digit_cell(cells: &[Vec<String>], column: usize, text: &str) -> bool {
    column == 2 && cells.len() == 4 && matches!(text.trim(), "1" | "2" | "3" | "4" | "5")
}

fn draw_icon_pedestal(
    canvas: &mut Canvas,
    fonts: &FontBook,
    image: Option<&Arc<RgbaImage>>,
    fallback_label: Option<&str>,
    accent: Color,
    rect: Rect,
    dark_pedestal: bool,
) {
    let size = rect.width.round().max(1.0) as u32;
    let r = Radius::uniform((rect.width * 0.26).clamp(8.0, 12.0));
    let (bg, border) = if dark_pedestal {
        (
            Color::from_hex(0x1E283D),
            Color::rgba(accent.r, accent.g, accent.b, 145),
        )
    } else {
        (Color::from_hex(0x232F46), Color::rgba(200, 212, 232, 95))
    };
    canvas.fill_rounded_rect(rect, r, bg);
    if let Some(raw) = image {
        let fitted = fit_padded_rgba(raw.as_ref(), size, size, 3);
        if let Ok(img) = Image::from_rgba8(size, size, fitted.into_raw())
            && let Ok(mut ic) = Canvas::new(size, size, Color::TRANSPARENT)
        {
            ic.paste(&img, 0, 0);
            ic.round_corners(r);
            canvas.paste(
                &ic.into_image(),
                rect.x.round() as i32,
                rect.y.round() as i32,
            );
        }
    } else if let Some(label) = fallback_label {
        // 未下载外部贴图时绘制高质感星环/罗马字/技能徽记，杜绝空黑块
        let cx = rect.x + rect.width * 0.5;
        let cy = rect.y + rect.height * 0.5;
        let is_ascii = label.is_ascii();
        let fg = if is_ascii {
            Color::from_hex(0xF6D98B)
        } else {
            Color::rgb(
                accent.r.saturating_add(75),
                accent.g.saturating_add(75),
                accent.b.saturating_add(75),
            )
        };
        let font_sz = if is_ascii {
            (size as f32 * 0.42).clamp(13.0, 18.0)
        } else {
            (size as f32 * 0.46).clamp(14.0, 19.0)
        };
        let style = if is_ascii {
            TextStyle::new(font_sz, fg)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center)
        } else {
            TextStyle::new(font_sz, fg)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center)
        };
        canvas.draw_text_fast(fonts, label, cx, cy, &style);
    }
    canvas.stroke_rounded_rect(rect, r, Stroke::new(0.95, border));
}

fn draw_highlighted_line(
    canvas: &mut Canvas,
    fonts: &FontBook,
    line: &str,
    x: f32,
    y: f32,
    size: f32,
    accent: Color,
) {
    let spans = highlight_buff_spans(line, accent);
    let mut cx = x;
    for span in &spans {
        let color = if span.bold { span.color } else { INK };
        let weight = if span.bold {
            FontWeight::Medium
        } else {
            FontWeight::Regular
        };
        let style = TextStyle::new(size, color)
            .weight(weight)
            .anchor(TextAnchor::LeftTop);
        canvas.draw_text_fast(fonts, &span.text, cx, y, &style);
        cx += fonts.measure_fast(&span.text, &style).width;
    }
}

fn is_numeric_cell(text: &str) -> bool {
    let trimmed = text.trim();
    !trimmed.is_empty()
        && trimmed.bytes().all(|b| {
            b.is_ascii_digit() || matches!(b, b'.' | b'%' | b'+' | b'-' | b'*' | b'/' | b' ')
        })
        && trimmed.bytes().any(|b| b.is_ascii_digit())
}

fn defense_tier_cell_style(text: &str) -> Option<(Color, FontWeight)> {
    match text.trim() {
        "3级高防" => Some((Color::from_hex(0xC23D2B), FontWeight::Bold)),
        "1级低防" => Some((Color::from_hex(0x14826B), FontWeight::Bold)),
        "2级常态" => Some((Color::from_hex(0x707C92), FontWeight::Regular)),
        _ => None,
    }
}

fn element_cell_color(text: &str) -> Option<Color> {
    if text.contains("冷凝") {
        Some(Color::from_hex(0x1B7FAA))
    } else if text.contains("热熔") {
        Some(Color::from_hex(0xD14924))
    } else if text.contains("导电") {
        Some(Color::from_hex(0x7344B8))
    } else if text.contains("气动") {
        Some(Color::from_hex(0x1B856A))
    } else if text.contains("衍射") {
        Some(Color::from_hex(0xA67920))
    } else if text.contains("湮灭") {
        Some(Color::from_hex(0x9A287A))
    } else {
        None
    }
}
