//! 角色持有率与群持有率（0～6 链热力矩阵）卡片绘制模块。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::collections::BTreeMap;

use anyhow::{Result, ensure};
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FontBook, FontWeight, Image, Point, Radius, Rect, Stroke, TextAnchor, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use super::{
    HoldRateCardData, HoldRateRow, HoldRateScope,
    components::{
        CANVAS_WIDTH, CONTENT_W, EMPTY_PANEL_H, MARGIN_X, MASTHEAD_H, MastheadEmblemKind, ROW_GAP,
        SECTION_H, TABLE_HEADER_H, TOP_Y, chain_accent_color, chain_text_color,
        draw_character_identity_cell, draw_empty_panel, draw_obsidian_header_bar,
        draw_obsidian_summary_wing, draw_official_masthead_emblem, draw_pill_tag, draw_rank_cell,
        draw_rate_bar_cell, draw_row_shell, draw_section_bar, filter_badge_colors,
        filter_badge_label, rate_tier_color, row_height_for_rank, total_rows_height,
    },
};
use crate::{
    graphics::encode_canvas,
    render::{
        card_primitives::format_thousands,
        theme::{
            ElementPalette, NUM_FONT_FAMILY, draw_atmospheric_background, draw_glass_panel,
            draw_nuono_footer, wuwann_font_book,
        },
    },
};

/// 渲染「角色持有率 (`ww持有率` / `ww群持有率`)」完整统计长卡。
#[cfg(test)]
pub(crate) fn render_hold_rate_card_rgba(
    data: &HoldRateCardData,
    portraits_by_id: &BTreeMap<u32, Image>,
) -> Result<RgbaImage> {
    let canvas = render_hold_rate_card_canvas(data, portraits_by_id)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("角色持有率画布转换失败"))
}

fn render_hold_rate_card_canvas(
    data: &HoldRateCardData,
    portraits_by_id: &BTreeMap<u32, Image>,
) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(5);

    let body_h = if data.rows.is_empty() {
        EMPTY_PANEL_H
    } else {
        let mut h = SECTION_H + TABLE_HEADER_H + 10.0 + total_rows_height(data.rows.len());
        if data.footer_note.is_some() {
            h += 34.0;
        }
        h
    };

    let total_h = (TOP_Y + MASTHEAD_H + 20.0 + body_h + 18.0 + 62.0).ceil() as u32;
    ensure!(total_h <= 14_000, "角色持有率画布高度超过安全限制");

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_top)?;
    draw_atmospheric_background(&mut canvas, &palette);

    let mut y = TOP_Y;
    draw_hold_masthead(&mut canvas, fonts, &palette, data, y);
    y += MASTHEAD_H + 20.0;

    if data.rows.is_empty() {
        let (title, desc) = match data.scope {
            HoldRateScope::PublicGlobal => (
                "暂无符合筛选条件的持有率数据",
                "公开样本中未返回当前星级范围的角色记录，请尝试切换筛选条件或稍后再查",
            ),
            HoldRateScope::GroupLocal => (
                "本群暂无可统计的角色面板样本",
                "群成员使用 ww刷新全部面板 保存角色数据后，将自动汇总展示本群持有率与共鸣链分布",
            ),
        };
        draw_empty_panel(
            &mut canvas,
            fonts,
            &palette,
            Rect::new(MARGIN_X, y, CONTENT_W, EMPTY_PANEL_H),
            title,
            desc,
        );
        y += EMPTY_PANEL_H;
    } else {
        draw_section_bar(
            &mut canvas,
            fonts,
            Color::from_hex(0xD89618),
            "全角色持有率与共鸣链分布",
            &format!("共 {} 位角色 · 按持有率从高到低排序", data.rows.len()),
            y,
        );
        y += SECTION_H;

        draw_hold_table_header(&mut canvas, fonts, y);
        y += TABLE_HEADER_H + 10.0;

        for (idx, row) in data.rows.iter().enumerate() {
            let rank = idx + 1;
            let rh = row_height_for_rank(rank);
            let rect = Rect::new(MARGIN_X, y, CONTENT_W, rh);
            draw_hold_rate_row(
                &mut canvas,
                fonts,
                rect,
                rank,
                row,
                portraits_by_id.get(&row.char_id),
            );
            y += rh;
            if idx + 1 < data.rows.len() {
                y += ROW_GAP;
            }
        }

        if let Some(note) = &data.footer_note {
            y += 14.0;
            canvas.draw_text_fast(
                fonts,
                note,
                MARGIN_X + CONTENT_W * 0.5,
                y + 10.0,
                &TextStyle::new(13.5, Color::from_hex(0x68758A))
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::Center),
            );
            y += 20.0;
        }
    }

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, y + 18.0, CONTENT_W);

    Ok(canvas)
}

pub(crate) fn render_hold_rate_card_with_output(
    data: &HoldRateCardData,
    portraits_by_id: &BTreeMap<u32, Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_hold_rate_card_canvas(data, portraits_by_id)?;
    encode_canvas(canvas, output)
}

// ════════════════════════════ 渲染入口 2：深塔/无尽出场率长卡 ════════════════════════════

fn draw_hold_masthead(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &HoldRateCardData,
    y: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, MASTHEAD_H);
    draw_glass_panel(canvas, rect, 22.0, palette, true);

    let wing_w = 376.0;
    let wing_x = rect.x + rect.width - wing_w;

    draw_official_masthead_emblem(
        canvas,
        Rect::new(rect.x + 20.0, rect.y + 18.0, 82.0, 82.0),
        MastheadEmblemKind::Hold,
    );

    let tx = rect.x + 116.0;
    let title = data.scope.title_prefix();
    let title_style = TextStyle::new(32.0, Color::from_hex(0x141C2B))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, title, tx, rect.y + 42.0, &title_style);
    let title_w = fonts.measure_fast(title, &title_style).width;

    let (f_fg, f_bg, f_bd) = filter_badge_colors(data.filter);
    let f_w = draw_pill_tag(
        canvas,
        fonts,
        filter_badge_label(data.filter),
        tx + title_w + 14.0,
        rect.y + 28.0,
        28.0,
        14.0,
        f_fg,
        f_bg,
        f_bd,
    );

    let (s_fg, s_bg, s_bd) = match data.scope {
        HoldRateScope::PublicGlobal => (
            Color::from_hex(0x2B4878),
            Color::from_hex(0xEAF1FC),
            Color::rgba(74, 118, 192, 130),
        ),
        HoldRateScope::GroupLocal => (
            Color::from_hex(0x0E6B47),
            Color::from_hex(0xE6F7F0),
            Color::rgba(30, 158, 108, 130),
        ),
    };
    draw_pill_tag(
        canvas,
        fonts,
        data.scope.badge_label(),
        tx + title_w + 14.0 + f_w + 8.0,
        rect.y + 29.0,
        26.0,
        13.5,
        s_fg,
        s_bg,
        s_bd,
    );

    canvas.draw_text_fast(
        fonts,
        data.scope.subtitle_note(),
        tx,
        rect.y + 80.0,
        &TextStyle::new(13.5, Color::from_hex(0x5B677C))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    // 底部 0～6 链热力色阶图例条
    let legend_y = rect.y + 132.0;
    canvas.stroke_line(
        Point::new(rect.x + 22.0, rect.y + 111.0),
        Point::new(wing_x - 20.0, rect.y + 111.0),
        Stroke::new(1.0, Color::rgba(28, 42, 68, 18)),
    );
    let mut lx = rect.x + 22.0;
    canvas.draw_text_fast(
        fonts,
        "共鸣链色阶",
        lx,
        legend_y,
        &TextStyle::new(13.0, Color::from_hex(0x6D7A90))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );
    lx += 74.0;

    for &(label, col) in &[
        ("0链", Color::from_hex(0x3B74D4)),
        ("1-2链", Color::from_hex(0x168DC4)),
        ("3-5链", Color::from_hex(0x824CE0)),
        ("6链满链", Color::from_hex(0xD89214)),
    ] {
        canvas.fill_rounded_rect(
            Rect::new(lx, legend_y - 5.5, 11.0, 11.0),
            Radius::uniform(3.0),
            col,
        );
        let lstyle = TextStyle::new(13.0, Color::from_hex(0x414E64))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter);
        canvas.draw_text_fast(fonts, label, lx + 15.0, legend_y, &lstyle);
        lx += 15.0 + fonts.measure_fast(label, &lstyle).width + 13.0;
    }

    let tip_rect = Rect::new(lx + 2.0, legend_y - 8.5, 13.0, 17.0);
    canvas.fill_rounded_rect(
        tip_rect,
        Radius::uniform(3.5),
        Color::rgba(216, 146, 20, 42),
    );
    canvas.stroke_rounded_rect(
        tip_rect,
        Radius::uniform(3.5),
        Stroke::new(1.5, Color::from_hex(0xD89214)),
    );
    canvas.draw_text_fast(
        fonts,
        "描边 = 最高占比链段",
        lx + 20.0,
        legend_y,
        &TextStyle::new(12.5, Color::from_hex(0x68758A))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    // 右侧曜石黑金样本总览翼（干净无暗水印遮挡）
    let sample_str = data
        .total_players
        .map(format_thousands)
        .unwrap_or_else(|| "--".to_owned());
    draw_obsidian_summary_wing(
        canvas,
        fonts,
        Rect::new(wing_x, rect.y, wing_w, rect.height),
        (data.scope.sample_label(), &sample_str, ""),
        ("统计角色", &data.rows.len().to_string(), "位"),
        data.checked_at,
        Color::from_hex(0xE8B856),
    );
}

fn draw_hold_table_header(canvas: &mut Canvas, fonts: &FontBook, y: f32) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, TABLE_HEADER_H);
    draw_obsidian_header_bar(canvas, rect, Color::rgba(232, 188, 92, 92));

    let cy = rect.y + rect.height * 0.5;
    let label_col = Color::rgba(226, 236, 250, 238);
    canvas.draw_text_fast(
        fonts,
        "排名",
        rect.x + 36.0,
        cy,
        &TextStyle::new(15.0, label_col)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        "共鸣者",
        rect.x + 72.0,
        cy,
        &TextStyle::new(15.0, label_col)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        "持有率",
        rect.x + 302.0,
        cy,
        &TextStyle::new(15.0, label_col)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );

    let (chain_start_x, cell_w, cell_gap) = chain_grid_geometry(rect.x);
    for c in 0..7 {
        let cx = chain_start_x + c as f32 * (cell_w + cell_gap) + cell_w * 0.5;
        let col = if c == 6 {
            Color::from_hex(0xFFE18C)
        } else {
            label_col
        };
        let nstyle = TextStyle::new(16.5, col)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        let zstyle = TextStyle::new(14.5, col)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter);
        let num_str = c.to_string();
        let nw = fonts.measure_fast(&num_str, &nstyle).width;
        let zw = fonts.measure_fast("链", &zstyle).width;
        let sx = cx - (nw + 2.0 + zw) * 0.5;
        canvas.draw_text_fast(fonts, &num_str, sx, cy - 0.5, &nstyle);
        canvas.draw_text_fast(fonts, "链", sx + nw + 2.0, cy + 0.5, &zstyle);
    }
}

fn chain_grid_geometry(row_x: f32) -> (f32, f32, f32) {
    (row_x + 468.0, 90.0, 4.5)
}

fn draw_hold_rate_row(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    rank: usize,
    row: &HoldRateRow,
    portrait: Option<&Image>,
) {
    let is_top3 = rank <= 3;
    draw_row_shell(canvas, rect, rank);
    draw_rank_cell(
        canvas,
        fonts,
        rect.x + 36.0,
        rect.y + rect.height * 0.5,
        rank,
    );
    draw_character_identity_cell(
        canvas,
        fonts,
        rect.x + 68.0,
        rect.y,
        rect.height,
        224.0,
        &row.name,
        row.star_level,
        row.attribute_id,
        portrait,
        is_top3,
    );

    let rate_val = row.hold_rate.unwrap_or(0.0);
    let rate_str = row
        .hold_rate
        .map(|r| format!("{r:.1}%"))
        .unwrap_or_else(|| "--".to_owned());
    draw_rate_bar_cell(
        canvas,
        fonts,
        rect.x + 302.0,
        rect.y,
        rect.height,
        154.0,
        &rate_str,
        rate_val,
        rate_tier_color(rate_val),
        is_top3,
    );

    let (chain_start_x, cell_w, cell_gap) = chain_grid_geometry(rect.x);
    let peak_idx = row.peak_chain().map(|(i, _)| i);
    let cell_h = if is_top3 { 74.0 } else { 68.0 };
    let cell_y = rect.y + (rect.height - cell_h) * 0.5;

    for (c_idx, val_opt) in row.chains.iter().enumerate() {
        let cx = chain_start_x + c_idx as f32 * (cell_w + cell_gap);
        draw_chain_heatmap_cell(
            canvas,
            fonts,
            Rect::new(cx, cell_y, cell_w, cell_h),
            c_idx,
            *val_opt,
            peak_idx == Some(c_idx),
            is_top3,
        );
    }
}

fn draw_chain_heatmap_cell(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    chain: usize,
    value: Option<f64>,
    is_peak: bool,
    is_top3: bool,
) {
    let base_col = chain_accent_color(chain);
    let pct = value.unwrap_or(0.0).clamp(0.0, 100.0);
    let norm = if chain == 6 {
        (pct / 32.0).clamp(0.0, 1.0) as f32
    } else if chain >= 3 {
        (pct / 40.0).clamp(0.0, 1.0) as f32
    } else {
        (pct / 65.0).clamp(0.0, 1.0) as f32
    };

    let bg_alpha = if value.is_none() || pct < 0.05 {
        0.03
    } else if is_peak {
        (0.14 + norm * 0.16).min(0.32)
    } else {
        (0.05 + norm * 0.15).min(0.24)
    };
    let fill_col = if value.is_none() || pct < 0.05 {
        Color::from_hex(0xF4F6FA)
    } else {
        base_col.with_opacity(bg_alpha)
    };
    canvas.fill_rounded_rect(rect, Radius::uniform(11.0), fill_col);

    let border_stroke = if is_peak {
        Stroke::new(1.6, base_col.with_opacity(0.84))
    } else if chain == 6 && pct >= 8.0 {
        Stroke::new(1.15, base_col.with_opacity(0.58))
    } else {
        Stroke::new(0.85, Color::rgba(28, 42, 68, 18))
    };
    canvas.stroke_rounded_rect(rect, Radius::uniform(11.0), border_stroke);

    let (text, text_col) = match value {
        Some(v) if v >= 0.05 => {
            let col = if is_peak {
                chain_text_color(chain)
            } else if chain == 6 && v >= 8.0 {
                Color::from_hex(0x9E5E04)
            } else if v >= 15.0 {
                Color::from_hex(0x1C273B)
            } else {
                Color::from_hex(0x4A576D)
            };
            (format!("{v:.1}%"), col)
        }
        Some(_) => ("0.0%".to_owned(), Color::from_hex(0xA6B0C2)),
        None => ("--".to_owned(), Color::from_hex(0xB4BCCB)),
    };

    let font_sz = match (is_top3, is_peak) {
        (true, true) => 19.5,
        (true, false) => 18.0,
        (false, true) => 18.5,
        (false, false) => 17.0,
    };
    canvas.draw_text_fast(
        fonts,
        &text,
        rect.x + rect.width * 0.5,
        rect.y + rect.height * 0.5 - 3.5,
        &TextStyle::new(font_sz, text_col)
            .family(NUM_FONT_FAMILY)
            .weight(if is_peak || (chain == 6 && pct >= 8.0) {
                FontWeight::Bold
            } else {
                FontWeight::SemiBold
            })
            .anchor(TextAnchor::Center),
    );

    let bar_pad = 8.0;
    let bar_w = rect.width - bar_pad * 2.0;
    let bar_y = rect.y + rect.height - 10.0;
    canvas.fill_rounded_rect(
        Rect::new(rect.x + bar_pad, bar_y, bar_w, 4.5),
        Radius::uniform(2.25),
        Color::rgba(28, 42, 68, 16),
    );
    if pct >= 0.2 {
        let fill_w = (bar_w * (pct as f32 / 100.0).clamp(0.05, 1.0)).max(5.0);
        canvas.fill_rounded_rect(
            Rect::new(rect.x + bar_pad, bar_y, fill_w, 4.5),
            Radius::uniform(2.25),
            base_col.with_opacity(if is_peak { 0.92 } else { 0.65 }),
        );
    }
}

// ──────────────────────────── 出场率组件绘制（深塔 / 冥海无尽） ────────────────────────────
