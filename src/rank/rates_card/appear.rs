//! 深塔出场率与无尽出场率（单区双列与多区对照矩阵）卡片绘制模块。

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
    AppearColumn, AppearMode, AppearRateCardData, AppearRateRow,
    components::{
        CANVAS_WIDTH, CONTENT_W, DOUBLE_COL_GAP_X, EMPTY_PANEL_H, MARGIN_X, MASTHEAD_H,
        MastheadEmblemKind, ROW_GAP, ROW_H, SECTION_H, TABLE_HEADER_H, TOP_Y,
        draw_character_identity_cell, draw_empty_panel, draw_obsidian_header_bar,
        draw_obsidian_summary_wing, draw_official_masthead_emblem, draw_pill_tag, draw_rank_cell,
        draw_rate_bar_cell, draw_row_shell, draw_section_bar, rate_tier_color, row_height_for_rank,
        total_rows_height,
    },
};
use crate::{
    graphics::encode_canvas,
    render::theme::{
        ElementPalette, NUM_FONT_FAMILY, draw_atmospheric_background, draw_glass_panel,
        draw_nuono_footer, wuwann_font_book,
    },
};

/// 渲染「逆境深塔 / 无尽湍渊出场率 (`ww深塔出场率` / `ww无尽出场率`)」统计长卡。
#[cfg(test)]
pub(crate) fn render_appear_rate_card_rgba(
    data: &AppearRateCardData,
    portraits_by_id: &BTreeMap<u32, Image>,
) -> Result<RgbaImage> {
    let canvas = render_appear_rate_card_canvas(data, portraits_by_id)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("角色出场率画布转换失败"))
}

fn render_appear_rate_card_canvas(
    data: &AppearRateCardData,
    portraits_by_id: &BTreeMap<u32, Image>,
) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(match data.mode {
        AppearMode::Tower => 1,
        AppearMode::Slash => 6,
    });

    let multi_col = data.columns.len() > 1;
    let body_h = if data.rows.is_empty() {
        EMPTY_PANEL_H
    } else if multi_col {
        SECTION_H + TABLE_HEADER_H + 10.0 + total_rows_height(data.rows.len())
    } else {
        let grid_rows = data.rows.len().div_ceil(2);
        let grid_h = grid_rows as f32 * ROW_H + grid_rows.saturating_sub(1) as f32 * ROW_GAP;
        SECTION_H + grid_h
    };

    let total_h = (TOP_Y + MASTHEAD_H + 20.0 + body_h + 18.0 + 62.0).ceil() as u32;
    ensure!(total_h <= 14_000, "角色出场率画布高度超过安全限制");

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_top)?;
    draw_atmospheric_background(&mut canvas, &palette);

    let mut y = TOP_Y;
    draw_appear_masthead(&mut canvas, fonts, &palette, data, y);
    y += MASTHEAD_H + 20.0;

    if data.rows.is_empty() {
        draw_empty_panel(
            &mut canvas,
            fonts,
            &palette,
            Rect::new(MARGIN_X, y, CONTENT_W, EMPTY_PANEL_H),
            "暂无公开出场率数据",
            "所选统计分区当前没有返回角色出场率记录，请稍后重试或切换统计视角",
        );
        y += EMPTY_PANEL_H;
    } else if multi_col {
        // 计算每个分区的第一名，直接在对比表单元格内标出分区榜首
        let zone_leaders: Vec<Option<u32>> = (0..data.columns.len())
            .map(|col_idx| {
                data.rows
                    .iter()
                    .filter_map(|r| {
                        r.rates
                            .get(col_idx)
                            .copied()
                            .flatten()
                            .filter(|&v| v > 0.05)
                            .map(|v| (r.char_id, v))
                    })
                    .max_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(cid, _)| cid)
            })
            .collect();

        let sec_title = match data.mode {
            AppearMode::Tower => "全角色深塔三区出场率对比",
            AppearMode::Slash => "全角色无尽上下半出场率对比",
        };
        draw_section_bar(
            &mut canvas,
            fonts,
            data.mode.accent(),
            sec_title,
            &format!(
                "共 {} 位上榜角色 · 按综合出场率排序 · 标有 TOP 1 为该分区榜首",
                data.rows.len()
            ),
            y,
        );
        y += SECTION_H;

        draw_appear_table_header(&mut canvas, fonts, &data.columns, y);
        y += TABLE_HEADER_H + 10.0;

        for (idx, row) in data.rows.iter().enumerate() {
            let rank = idx + 1;
            let rh = row_height_for_rank(rank);
            draw_appear_multi_row(
                &mut canvas,
                fonts,
                Rect::new(MARGIN_X, y, CONTENT_W, rh),
                rank,
                row,
                &data.columns,
                &zone_leaders,
                portraits_by_id.get(&row.char_id),
            );
            y += rh;
            if idx + 1 < data.rows.len() {
                y += ROW_GAP;
            }
        }
    } else {
        let col_accent = data
            .columns
            .first()
            .map(|c| c.accent)
            .unwrap_or_else(|| data.mode.accent());

        draw_section_bar(
            &mut canvas,
            fonts,
            col_accent,
            &format!("{} · 全角色完整榜单", data.filter_badge),
            &format!("共 {} 位上榜角色 · 按出场率从高到低排序", data.rows.len()),
            y,
        );
        y += SECTION_H;

        let card_w = (CONTENT_W - DOUBLE_COL_GAP_X) * 0.5;
        let pair_count = data.rows.len().div_ceil(2);
        for r_idx in 0..pair_count {
            let row_y = y + r_idx as f32 * (ROW_H + ROW_GAP);
            for c_idx in 0..2 {
                let item_idx = r_idx * 2 + c_idx;
                let Some(row) = data.rows.get(item_idx) else {
                    continue;
                };
                let cx = MARGIN_X + c_idx as f32 * (card_w + DOUBLE_COL_GAP_X);
                draw_appear_compact_cell(
                    &mut canvas,
                    fonts,
                    Rect::new(cx, row_y, card_w, ROW_H),
                    item_idx + 1,
                    row,
                    col_accent,
                    portraits_by_id.get(&row.char_id),
                );
            }
        }
        y += pair_count as f32 * ROW_H + pair_count.saturating_sub(1) as f32 * ROW_GAP;
    }

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, y + 18.0, CONTENT_W);

    Ok(canvas)
}

pub(crate) fn render_appear_rate_card_with_output(
    data: &AppearRateCardData,
    portraits_by_id: &BTreeMap<u32, Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_appear_rate_card_canvas(data, portraits_by_id)?;
    encode_canvas(canvas, output)
}

// ──────────────────────────── 持有率组件绘制 ────────────────────────────

fn draw_appear_masthead(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &AppearRateCardData,
    y: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, MASTHEAD_H);
    draw_glass_panel(canvas, rect, 22.0, palette, true);

    let wing_w = 376.0;
    let wing_x = rect.x + rect.width - wing_w;
    let mode_accent = data.mode.accent();

    draw_official_masthead_emblem(
        canvas,
        Rect::new(rect.x + 20.0, rect.y + 18.0, 82.0, 82.0),
        match data.mode {
            AppearMode::Tower => MastheadEmblemKind::Tower,
            AppearMode::Slash => MastheadEmblemKind::Slash,
        },
    );

    let tx = rect.x + 116.0;
    let title = data.mode.title();
    let title_style = TextStyle::new(32.0, Color::from_hex(0x141C2B))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, title, tx, rect.y + 42.0, &title_style);
    let title_w = fonts.measure_fast(title, &title_style).width;

    let f_w = draw_pill_tag(
        canvas,
        fonts,
        &data.filter_badge,
        tx + title_w + 14.0,
        rect.y + 28.0,
        28.0,
        14.0,
        mode_accent,
        mode_accent.with_opacity(0.11),
        mode_accent.with_opacity(0.45),
    );
    draw_pill_tag(
        canvas,
        fonts,
        "全服公开样本",
        tx + title_w + 14.0 + f_w + 8.0,
        rect.y + 29.0,
        26.0,
        13.5,
        Color::from_hex(0x2B4878),
        Color::from_hex(0xEAF1FC),
        Color::rgba(74, 118, 192, 130),
    );

    canvas.draw_text_fast(
        fonts,
        data.mode.subtitle(),
        tx,
        rect.y + 80.0,
        &TextStyle::new(13.5, Color::from_hex(0x5B677C))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    // 底部统计分区图例条
    let legend_y = rect.y + 132.0;
    canvas.stroke_line(
        Point::new(rect.x + 24.0, rect.y + 111.0),
        Point::new(wing_x - 24.0, rect.y + 111.0),
        Stroke::new(1.0, Color::rgba(28, 42, 68, 18)),
    );
    let mut lx = rect.x + 24.0;
    canvas.draw_text_fast(
        fonts,
        "统计分区",
        lx,
        legend_y,
        &TextStyle::new(13.5, Color::from_hex(0x6D7A90))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );
    lx += 70.0;

    for col in &data.columns {
        canvas.fill_rounded_rect(
            Rect::new(lx, legend_y - 6.0, 12.0, 12.0),
            Radius::uniform(3.5),
            col.accent,
        );
        let lstyle = TextStyle::new(13.5, Color::from_hex(0x3B485E))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter);
        canvas.draw_text_fast(fonts, &col.label, lx + 17.0, legend_y, &lstyle);
        lx += 17.0 + fonts.measure_fast(&col.label, &lstyle).width + 20.0;
    }

    draw_obsidian_summary_wing(
        canvas,
        fonts,
        Rect::new(wing_x, rect.y, wing_w, rect.height),
        ("统计分区", &data.columns.len().to_string(), "区"),
        ("上榜角色", &data.rows.len().to_string(), "位"),
        Some(data.checked_at),
        mode_accent,
    );
}

fn draw_appear_table_header(
    canvas: &mut Canvas,
    fonts: &FontBook,
    columns: &[AppearColumn],
    y: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, TABLE_HEADER_H);
    draw_obsidian_header_bar(canvas, rect, Color::rgba(218, 224, 242, 85));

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
        "综合均率",
        rect.x + 302.0,
        cy,
        &TextStyle::new(15.0, label_col)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );

    let (start_x, cell_w, cell_gap) = appear_grid_geometry(rect.x, columns.len());
    for (idx, col) in columns.iter().enumerate() {
        let cx = start_x + idx as f32 * (cell_w + cell_gap) + cell_w * 0.5;
        canvas.draw_text_fast(
            fonts,
            &col.short_label,
            cx,
            cy,
            &TextStyle::new(16.0, Color::WHITE)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }
}

fn appear_grid_geometry(row_x: f32, col_count: usize) -> (f32, f32, f32) {
    let start_x = row_x + 468.0;
    let total_w = 657.0;
    let gap = 9.0;
    let n = col_count.max(1);
    let cell_w = (total_w - (n.saturating_sub(1)) as f32 * gap) / n as f32;
    (start_x, cell_w, gap)
}

#[allow(clippy::too_many_arguments)]
fn draw_appear_multi_row(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    rank: usize,
    row: &AppearRateRow,
    columns: &[AppearColumn],
    zone_leaders: &[Option<u32>],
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

    draw_rate_bar_cell(
        canvas,
        fonts,
        rect.x + 302.0,
        rect.y,
        rect.height,
        154.0,
        &format!("{:.1}%", row.primary_rate),
        row.primary_rate,
        rate_tier_color(row.primary_rate),
        is_top3,
    );

    let (start_x, cell_w, cell_gap) = appear_grid_geometry(rect.x, columns.len());
    let peak_idx = row.peak_column();
    let cell_h = if is_top3 { 74.0 } else { 68.0 };
    let cell_y = rect.y + (rect.height - cell_h) * 0.5;

    for (idx, col) in columns.iter().enumerate() {
        let cx = start_x + idx as f32 * (cell_w + cell_gap);
        let cell_rect = Rect::new(cx, cell_y, cell_w, cell_h);
        let val = row.rates.get(idx).copied().flatten();
        let pct = val.unwrap_or(0.0).clamp(0.0, 100.0);
        let is_peak = peak_idx == Some(idx);
        let is_zone_leader = zone_leaders.get(idx).copied().flatten() == Some(row.char_id);
        let norm = (pct / 80.0).clamp(0.0, 1.0) as f32;

        let fill_col = if val.is_none() || pct < 0.05 {
            Color::from_hex(0xF4F6FA)
        } else {
            col.accent.with_opacity(if is_zone_leader || is_peak {
                (0.13 + norm * 0.14).min(0.28)
            } else {
                (0.05 + norm * 0.12).min(0.20)
            })
        };
        canvas.fill_rounded_rect(cell_rect, Radius::uniform(12.0), fill_col);
        canvas.stroke_rounded_rect(
            cell_rect,
            Radius::uniform(12.0),
            if is_zone_leader {
                Stroke::new(1.8, col.accent.with_opacity(0.90))
            } else if is_peak {
                Stroke::new(1.5, col.accent.with_opacity(0.72))
            } else {
                Stroke::new(0.85, Color::rgba(28, 42, 68, 18))
            },
        );

        let (text, tcol) = match val {
            Some(v) if v >= 0.05 => (
                format!("{v:.1}%"),
                if is_zone_leader || is_peak {
                    col.accent
                } else {
                    Color::from_hex(0x283449)
                },
            ),
            Some(_) => ("0.0%".to_owned(), Color::from_hex(0xA6B0C2)),
            None => ("--".to_owned(), Color::from_hex(0xB4BCCB)),
        };
        let font_sz = if is_zone_leader {
            25.0
        } else if is_peak || is_top3 {
            23.5
        } else {
            22.0
        };
        canvas.draw_text_fast(
            fonts,
            &text,
            cell_rect.x + cell_rect.width * 0.5,
            cell_rect.y + cell_rect.height * 0.44,
            &TextStyle::new(font_sz, tcol)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );

        if is_zone_leader {
            let tag_w = 50.0;
            let tag_h = 19.0;
            let tag_rect = Rect::new(
                cell_rect.x + cell_rect.width - tag_w - 8.0,
                cell_rect.y + 7.0,
                tag_w,
                tag_h,
            );
            canvas.fill_rounded_rect(tag_rect, Radius::uniform(9.5), col.accent);
            canvas.draw_text_fast(
                fonts,
                "TOP 1",
                tag_rect.x + tag_w * 0.5,
                tag_rect.y + tag_h * 0.5 - 0.3,
                &TextStyle::new(10.5, Color::WHITE)
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }

        let bar_pad = 16.0;
        let bar_w = cell_rect.width - bar_pad * 2.0;
        let bar_y = cell_rect.y + cell_rect.height - 12.0;
        canvas.fill_rounded_rect(
            Rect::new(cell_rect.x + bar_pad, bar_y, bar_w, 5.5),
            Radius::uniform(2.75),
            Color::rgba(28, 42, 68, 18),
        );
        if pct >= 0.2 {
            let fw = (bar_w * (pct as f32 / 100.0).clamp(0.04, 1.0)).max(6.0);
            canvas.fill_rounded_rect(
                Rect::new(cell_rect.x + bar_pad, bar_y, fw, 5.5),
                Radius::uniform(2.75),
                col.accent.with_opacity(if is_zone_leader || is_peak {
                    0.94
                } else {
                    0.65
                }),
            );
        }
    }
}

fn draw_appear_compact_cell(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    rank: usize,
    row: &AppearRateRow,
    accent: Color,
    portrait: Option<&Image>,
) {
    let is_top3 = rank <= 3;
    draw_row_shell(canvas, rect, rank);
    draw_rank_cell(
        canvas,
        fonts,
        rect.x + 34.0,
        rect.y + rect.height * 0.5,
        rank,
    );
    draw_character_identity_cell(
        canvas,
        fonts,
        rect.x + 64.0,
        rect.y,
        rect.height,
        230.0,
        &row.name,
        row.star_level,
        row.attribute_id,
        portrait,
        is_top3,
    );

    let bar_x = rect.x + 304.0;
    let bar_w = rect.x + rect.width - bar_x - 18.0;
    draw_rate_bar_cell(
        canvas,
        fonts,
        bar_x,
        rect.y,
        rect.height,
        bar_w,
        &format!("{:.1}%", row.primary_rate),
        row.primary_rate,
        if row.primary_rate >= 50.0 {
            rate_tier_color(row.primary_rate)
        } else {
            accent
        },
        is_top3,
    );
}

// ──────────────────────────── 共用视觉组件 ────────────────────────────
