//! 终焉矩阵（奇点扩张）深空奇点画布绘制、里程碑光轨、横条编队卡与内置美术素材。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::sync::OnceLock;

use anyhow::{Result, ensure};
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    BlendMode, Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius,
    Rect, ResizeFilter, Stroke, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use crate::{
    graphics::encode_canvas,
    render::{
        card_primitives::format_thousands,
        theme::{
            ElementPalette, NUM_FONT_FAMILY, draw_diamond, draw_nuono_footer_on_dark,
            draw_player_capsule_header_on_dark, player_capsule_header_height, wuwann_font_book,
        },
    },
};

use super::{
    CANVAS_WIDTH, CARD_GAP, CARD_H, CONTENT_W, EMPTY_PANEL_H, HERO_H, MARGIN_X, MatrixBuffView,
    MatrixCardData, MatrixRank, MatrixRoleSlot, MatrixSingularityView, MatrixTeamView,
    NOTICE_RIBBON_H, SECTION_HEADER_H, TOP_Y,
};

/// 渲染「终焉矩阵 · 奇点扩张 (`ww矩阵` / `ww奇点`)」单列横条战绩画册。
#[cfg(test)]
pub(crate) fn render_matrix_card_rgba(data: &MatrixCardData) -> Result<RgbaImage> {
    let canvas = render_matrix_card_canvas(data)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("终焉矩阵画布转换失败"))
}

fn render_matrix_card_canvas(data: &MatrixCardData) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(1);
    let mode = &data.singularity;

    let header_h = player_capsule_header_height(CONTENT_W);
    let locked = data.is_unlock == Some(false) || mode.is_unlock == Some(false);
    let body_h = if locked {
        HERO_H + 20.0 + EMPTY_PANEL_H
    } else if mode.teams.is_empty() {
        HERO_H
            + 20.0
            + if mode.has_record && data.is_visitor {
                NOTICE_RIBBON_H
            } else {
                EMPTY_PANEL_H
            }
    } else {
        let rows_h =
            mode.teams.len() as f32 * CARD_H + mode.teams.len().saturating_sub(1) as f32 * CARD_GAP;
        HERO_H + 20.0 + SECTION_HEADER_H + rows_h
    };

    let total_h = (TOP_Y + header_h + body_h + 20.0 + 62.0).ceil() as u32;
    ensure!(total_h <= 10_000, "终焉矩阵画布高度超过安全限制");

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, Color::from_hex(0x0D1020))?;
    draw_matrix_singularity_background(&mut canvas);

    // 1. 深空暗底上的玩家胶囊顶栏（左白胶囊 + 右亮白鸣潮标志）
    let mut y = draw_player_capsule_header_on_dark(
        &mut canvas,
        fonts,
        &palette,
        &data.player,
        MARGIN_X,
        TOP_Y,
        CONTENT_W,
    );

    // 2. 奇点扩张 Hero 横幅
    draw_matrix_hero_banner(&mut canvas, fonts, mode, locked, y);
    y += HERO_H + 20.0;

    // 3. 逐队挑战实录（一条挑战记录一行）
    if locked {
        draw_empty_state_panel(
            &mut canvas,
            fonts,
            Rect::new(MARGIN_X, y, CONTENT_W, EMPTY_PANEL_H),
            "终焉矩阵暂未开启或尚未解锁",
            "当前周期尚未开启奇点扩张挑战，或角色尚未满足终焉矩阵解锁条件",
        );
        y += EMPTY_PANEL_H;
    } else if mode.teams.is_empty() {
        if mode.has_record && data.is_visitor {
            draw_visitor_summary_ribbon(
                &mut canvas,
                fonts,
                Rect::new(MARGIN_X, y, CONTENT_W, NOTICE_RIBBON_H),
            );
            y += NOTICE_RIBBON_H;
        } else {
            draw_empty_state_panel(
                &mut canvas,
                fonts,
                Rect::new(MARGIN_X, y, CONTENT_W, EMPTY_PANEL_H),
                "奇点扩张暂无出战记录",
                "完成至少一轮终焉矩阵首领挑战后，将在此逐行展示每支编队阵容、角色金数与协议增益",
            );
            y += EMPTY_PANEL_H;
        }
    } else {
        draw_section_header(&mut canvas, fonts, mode, y);
        y += SECTION_HEADER_H;

        let mvp_idx = mode.mvp_team_index();
        let max_score = mode.max_team_score();
        let total_score = mode.total_team_score();
        let show_team_no = mode.has_duplicate_rounds();

        for (idx, team) in mode.teams.iter().enumerate() {
            let row_rect = Rect::new(MARGIN_X, y, CONTENT_W, CARD_H);
            draw_horizontal_record_row(
                &mut canvas,
                fonts,
                row_rect,
                team,
                mvp_idx == Some(idx),
                total_score,
                max_score,
                show_team_no,
            );
            y += CARD_H;
            if idx + 1 < mode.teams.len() {
                y += CARD_GAP;
            }
        }
    }

    draw_nuono_footer_on_dark(&mut canvas, MARGIN_X, y + 20.0, CONTENT_W);

    Ok(canvas)
}

pub(crate) fn render_matrix_card_with_output(
    data: &MatrixCardData,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_matrix_card_canvas(data)?;
    encode_canvas(canvas, output)
}

// ──────────────────────────── 奇点视界深空星环背景 ────────────────────────────

/// 奇点视界深空星环全幅背景：保留耀眼紫青吸积环与碎石地貌，仅对顶/底缘加轻暗角衬托顶栏与页脚。
fn draw_matrix_singularity_background(canvas: &mut Canvas) {
    let w = canvas.width();
    let h = canvas.height();
    let full = Rect::new(0.0, 0.0, w as f32, h as f32);

    let base = LinearGradient::vertical(
        0.0,
        h as f32,
        Color::from_hex(0x0B0D1C),
        Color::from_hex(0x1E2240),
    );
    canvas.fill_linear_gradient(full, Radius::ZERO, &base);

    if let Some(bg) = art_matrix_singularity_bg()
        && let Ok(resized) = bg.resize_fit(w, h, FitMode::Cover, ResizeFilter::Lanczos3)
    {
        canvas.paste(&resized, 0, 0);
    }

    // 顶部轻柔夜空渐暗，让亮白「鸣潮」标志与星环主光柱层次更利落
    let top_vignette = LinearGradient::vertical(
        0.0,
        240.0,
        Color::rgba(7, 9, 22, 110),
        Color::rgba(7, 9, 22, 0),
    );
    canvas.fill_linear_gradient(
        Rect::new(0.0, 0.0, w as f32, 240.0),
        Radius::ZERO,
        &top_vignette,
    );

    // 底部轻柔夜幕渐暗，衬托洁白 `nuono` 页脚
    let bot_h = 180.0f32.min(h as f32);
    let bot_vignette = LinearGradient::vertical(
        h as f32 - bot_h,
        h as f32,
        Color::rgba(10, 12, 28, 0),
        Color::rgba(10, 12, 28, 125),
    );
    canvas.fill_linear_gradient(
        Rect::new(0.0, h as f32 - bot_h, w as f32, bot_h),
        Radius::ZERO,
        &bot_vignette,
    );

    // 外围极细星辉紫银画框（直接走原生矢量描边，避免分配整图尺寸 SVG 光栅图层）
    canvas.stroke_rounded_rect(
        Rect::new(
            14.0,
            14.0,
            w.saturating_sub(28) as f32,
            h.saturating_sub(28) as f32,
        ),
        Radius::uniform(28.0),
        Stroke::new(1.2, Color::from_hex(0xDFD2FF).with_opacity(0.28)),
    );
}

// ──────────────────────────── Hero 主视觉横幅 ────────────────────────────

fn draw_matrix_hero_banner(
    canvas: &mut Canvas,
    fonts: &FontBook,
    mode: &MatrixSingularityView,
    locked: bool,
    y: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, HERO_H);
    let accent = singularity_accent();
    let accent_dark = singularity_accent_dark();
    let rank = if locked {
        MatrixRank::Empty
    } else {
        mode.rank()
    };

    let emblem_w = 152.0;
    let vault_w = 344.0;
    let vault_x = rect.x + rect.width - vault_w;

    // 深空投影 + 亮珍珠白主面板
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 2.0, rect.y + 10.0, rect.width, rect.height),
        Radius::uniform(24.0),
        Color::rgba(4, 6, 18, 96),
    );
    canvas.fill_rounded_rect(rect, Radius::uniform(24.0), Color::rgba(250, 251, 255, 246));

    let light_span_w = rect.width - emblem_w - vault_w + 28.0;
    if let Some(scenic) = art_matrix_scenic() {
        paste_cover_rounded(
            canvas,
            scenic,
            Rect::new(rect.x + emblem_w - 16.0, rect.y, light_span_w, rect.height),
            Radius::ZERO,
        );
    }

    let veil_h = LinearGradient::horizontal(
        rect.x + emblem_w - 16.0,
        vault_x,
        Color::rgba(250, 251, 255, 232),
        Color::rgba(244, 246, 254, 178),
    );
    canvas.fill_linear_gradient(
        Rect::new(rect.x + emblem_w - 16.0, rect.y, light_span_w, rect.height),
        Radius::ZERO,
        &veil_h,
    );
    let veil_b = LinearGradient::vertical(
        rect.y + 144.0,
        rect.y + rect.height,
        Color::rgba(250, 251, 255, 0),
        Color::rgba(248, 249, 255, 232),
    );
    canvas.fill_linear_gradient(
        Rect::new(
            rect.x + emblem_w - 12.0,
            rect.y + 144.0,
            vault_x - (rect.x + emblem_w - 12.0),
            rect.height - 144.0,
        ),
        Radius::ZERO,
        &veil_b,
    );

    if let Some(emblem) = art_matrix_emblem() {
        paste_cover_rounded(
            canvas,
            emblem,
            Rect::new(rect.x, rect.y, emblem_w, rect.height),
            Radius::new(24.0, 0.0, 0.0, 24.0),
        );
    }

    let text_x = rect.x + emblem_w + 22.0;
    let title = "终焉矩阵 · 奇点扩张";
    let title_style = TextStyle::new(30.0, Color::from_hex(0x131C2E))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, title, text_x, rect.y + 38.0, &title_style);
    let title_w = fonts.measure_fast(title, &title_style).width;

    let (r_fg, r_bg, r_bd) = rank.pill_colors();
    let badge_text = if locked {
        "暂未解锁"
    } else {
        rank.badge_label()
    };
    let bstyle = TextStyle::new(14.0, r_fg)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let bw = (fonts.measure_fast(badge_text, &bstyle).width + 22.0).max(86.0);
    let badge_rect = Rect::new(text_x + title_w + 12.0, rect.y + 24.0, bw, 28.0);
    canvas.fill_rounded_rect(badge_rect, Radius::uniform(14.0), r_bg);
    canvas.stroke_rounded_rect(badge_rect, Radius::uniform(14.0), Stroke::new(1.05, r_bd));
    canvas.draw_text_fast(
        fonts,
        badge_text,
        badge_rect.x + badge_rect.width * 0.5,
        badge_rect.y + 14.0,
        &bstyle,
    );

    let tag_text = "多轮高难推演";
    let tstyle = TextStyle::new(13.0, accent_dark)
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::Center);
    let tw = fonts.measure_fast(tag_text, &tstyle).width + 20.0;
    let tag_rect = Rect::new(
        badge_rect.x + badge_rect.width + 8.0,
        rect.y + 25.0,
        tw,
        26.0,
    );
    canvas.fill_rounded_rect(tag_rect, Radius::uniform(13.0), accent.with_opacity(0.11));
    canvas.stroke_rounded_rect(
        tag_rect,
        Radius::uniform(13.0),
        Stroke::new(0.95, accent.with_opacity(0.32)),
    );
    canvas.draw_text_fast(
        fonts,
        tag_text,
        tag_rect.x + tag_rect.width * 0.5,
        tag_rect.y + 13.0,
        &tstyle,
    );

    // 四联大字核心指标（推进轮次 / 击败首领 / 出战编队 / 角色金数+五星人数）
    let metric_y = rect.y + 76.0;
    let round_val = mode
        .effective_round()
        .map(|r| r.to_string())
        .unwrap_or_else(|| "--".to_owned());
    let round_col = mode
        .effective_round()
        .map(round_tier_accent)
        .unwrap_or(accent);
    let boss_val = format_boss_progress(mode.pass_boss, mode.boss_count);
    let team_val = if mode.teams.is_empty() {
        "--".to_owned()
    } else {
        mode.teams.len().to_string()
    };
    let (total_gold, five_stars) = mode.total_gold_and_five_stars();
    let gold_val = if mode.teams.is_empty() {
        "--".to_owned()
    } else {
        total_gold.to_string()
    };

    let kpi_cols = [
        ("推进轮次", round_val, "轮", round_col, 0.0),
        ("击败首领", boss_val, "位", Color::from_hex(0x182336), 122.0),
        ("出战编队", team_val, "队", Color::from_hex(0x182336), 288.0),
        ("限定金数", gold_val, "金", Color::from_hex(0xC2780A), 414.0),
    ];
    for (idx, (label, val, unit, val_col, dx)) in kpi_cols.into_iter().enumerate() {
        let kx = text_x + dx;
        canvas.fill_rounded_rect(
            Rect::new(kx, metric_y + 2.0, 3.5, 16.0),
            Radius::uniform(1.75),
            val_col.with_opacity(0.85),
        );
        canvas.draw_text_fast(
            fonts,
            label,
            kx + 10.0,
            metric_y + 10.0,
            &TextStyle::new(14.5, Color::from_hex(0x5A687E))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );
        let used_w = draw_num_then_unit_left(
            canvas,
            fonts,
            &val,
            unit,
            kx,
            metric_y + 44.0,
            32.0,
            15.0,
            val_col,
            Color::from_hex(0x5E6C82),
        );
        if idx == 3 && !mode.teams.is_empty() {
            let fs_x = kx + used_w + 8.0;
            let fs_str = five_stars.to_string();
            let nstyle = TextStyle::new(14.0, Color::from_hex(0x8D5A08))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter);
            let zstyle = TextStyle::new(12.5, Color::from_hex(0x8D5A08))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter);
            let nw = fonts.measure_fast(&fs_str, &nstyle).width;
            let zw = fonts.measure_fast("位限定", &zstyle).width;
            let pw = nw + 3.0 + zw + 14.0;
            let prect = Rect::new(fs_x, metric_y + 32.0, pw, 25.0);
            canvas.fill_rounded_rect(prect, Radius::uniform(12.5), Color::rgba(246, 206, 110, 92));
            canvas.stroke_rounded_rect(
                prect,
                Radius::uniform(12.5),
                Stroke::new(0.95, Color::rgba(194, 128, 18, 138)),
            );
            canvas.draw_text_fast(fonts, &fs_str, fs_x + 7.0, prect.y + 12.2, &nstyle);
            canvas.draw_text_fast(
                fonts,
                "位限定",
                fs_x + 7.0 + nw + 3.0,
                prect.y + 12.8,
                &zstyle,
            );
        }
    }

    let rail_w = (vault_x - text_x - 22.0).max(520.0);
    draw_matrix_milestone_rail(canvas, fonts, mode.score, text_x, rect.y + 170.0, rail_w);

    // 右段深空王冠总分圣殿
    let vault_rect = Rect::new(vault_x, rect.y, vault_w, rect.height);
    if let Some(pano) = art_matrix_panorama() {
        paste_cover_rounded(canvas, pano, vault_rect, Radius::new(0.0, 24.0, 24.0, 0.0));
    } else {
        canvas.fill_rounded_rect(
            vault_rect,
            Radius::new(0.0, 24.0, 24.0, 0.0),
            Color::from_hex(0x131A2C),
        );
    }
    let vault_tint = LinearGradient::horizontal(
        vault_rect.x,
        vault_rect.x + vault_rect.width,
        Color::rgba(26, 15, 36, 198),
        Color::rgba(11, 15, 28, 224),
    );
    canvas.fill_linear_gradient(vault_rect, Radius::new(0.0, 24.0, 24.0, 0.0), &vault_tint);
    canvas.stroke_line(
        Point::new(vault_rect.x, vault_rect.y + 16.0),
        Point::new(vault_rect.x, vault_rect.y + vault_rect.height - 16.0),
        Stroke::new(1.8, accent.with_opacity(0.65)),
    );

    let seal_cx = vault_rect.x + 76.0;
    let seal_cy = vault_rect.y + vault_rect.height * 0.5;
    if let Some(halo) = art_matrix_rank_halo()
        && let Ok(resized) = halo.resize_fit(172, 124, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste_with(
            &resized,
            (seal_cx - resized.width() as f32 * 0.5).round() as i32,
            (seal_cy - resized.height() as f32 * 0.5).round() as i32,
            0.90,
            BlendMode::SourceOver,
        );
    }
    if let Some(seal) = art_matrix_rank_seal(rank)
        && let Ok(resized) = seal.resize_fit(132, 132, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(
            &resized,
            (seal_cx - resized.width() as f32 * 0.5).round() as i32,
            (seal_cy - resized.height() as f32 * 0.5).round() as i32,
        );
    }

    let score_cx = vault_rect.x + 238.0;
    canvas.draw_text_fast(
        fonts,
        "奇点扩张总分",
        score_cx,
        vault_rect.y + 44.0,
        &TextStyle::new(16.0, Color::rgba(220, 230, 246, 226))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::Center),
    );
    let score_str = if locked {
        "--".to_owned()
    } else {
        format_thousands(mode.score)
    };
    let score_size = if score_str.len() >= 7 { 40.0 } else { 46.0 };
    canvas.draw_text_fast(
        fonts,
        &score_str,
        score_cx,
        vault_rect.y + 112.0 + 3.0,
        &TextStyle::new(score_size, Color::rgba(6, 8, 18, 210))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        &score_str,
        score_cx,
        vault_rect.y + 112.0,
        &TextStyle::new(score_size, rank.score_color())
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );

    let sub_pill = Rect::new(score_cx - 94.0, vault_rect.y + 168.0, 188.0, 32.0);
    canvas.fill_rounded_rect(
        sub_pill,
        Radius::uniform(16.0),
        Color::rgba(255, 255, 255, 22),
    );
    canvas.stroke_rounded_rect(
        sub_pill,
        Radius::uniform(16.0),
        Stroke::new(0.95, rank.score_color().with_opacity(0.42)),
    );
    if let Some(emblem) = art_matrix_score_emblem()
        && let Ok(resized) = emblem.resize_fit(19, 19, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(
            &resized,
            (sub_pill.x + 10.0).round() as i32,
            (sub_pill.y + 6.5).round() as i32,
        );
    }
    let sub_cy = sub_pill.y + 16.0;
    if !locked && mode.score > 73_000 {
        let excess = format!("+{}", format_thousands(mode.score - 73_000));
        draw_zh_then_num_left(
            canvas,
            fonts,
            "超越彩冠",
            &excess,
            sub_pill.x + 34.0,
            sub_cy,
            12.5,
            14.5,
            Color::rgba(226, 234, 248, 225),
            rank.score_color(),
        );
    } else if !locked && !mode.teams.is_empty() {
        draw_zh_then_num_left(
            canvas,
            fonts,
            "限定金数",
            &format!("{total_gold}"),
            sub_pill.x + 34.0,
            sub_cy,
            12.5,
            14.5,
            Color::rgba(226, 234, 248, 225),
            Color::from_hex(0xFFE5A4),
        );
    } else {
        canvas.draw_text_fast(
            fonts,
            "待录入编队战绩",
            sub_pill.x + 34.0,
            sub_cy,
            &TextStyle::new(12.5, Color::rgba(202, 214, 232, 200))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );
    }

    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(24.0),
        Stroke::new(1.3, Color::rgba(224, 212, 255, 165)),
    );
}

/// 绘制奇点扩张真实段位里程碑光轨。
fn draw_matrix_milestone_rail(
    canvas: &mut Canvas,
    fonts: &FontBook,
    score: u64,
    x: f32,
    y: f32,
    width: f32,
) {
    let milestones: &[(&str, u64, &str)] = &[
        ("B", 12_000, "12k"),
        ("A", 18_000, "18k"),
        ("S", 26_000, "26k"),
        ("SS", 36_000, "36k"),
        ("SSS", 46_000, "46k"),
        ("金冠", 56_000, "56k"),
        ("彩冠", 73_000, "73k"),
    ];

    let rail_h = 8.0;
    let rail_rect = Rect::new(x, y, width, rail_h);
    canvas.fill_rounded_rect(rail_rect, Radius::uniform(4.0), Color::rgba(28, 40, 64, 34));

    let max_threshold = 73_000.0f32;
    let progress = (score as f32 / max_threshold).clamp(0.0, 1.0);
    if progress > 0.005 {
        let fill_w = (width * progress).max(12.0);
        let grad = LinearGradient::horizontal(
            x,
            x + width,
            Color::from_hex(0xC62C52),
            Color::from_hex(0x9C4CE8),
        );
        canvas.fill_linear_gradient(Rect::new(x, y, fill_w, rail_h), Radius::uniform(4.0), &grad);
    }

    let accent = singularity_accent();
    for (idx, &(label, threshold, short_k)) in milestones.iter().enumerate() {
        let frac = (threshold as f32 / max_threshold).clamp(0.0, 1.0);
        let mx = x + width * frac;
        let reached = score >= threshold;
        let is_last = idx + 1 == milestones.len();
        let dot_col = if reached {
            if is_last {
                Color::from_hex(0xA33EE6)
            } else {
                accent
            }
        } else {
            Color::from_hex(0xB8C2D4)
        };
        canvas.fill_circle(
            mx,
            y + rail_h * 0.5,
            if is_last && reached { 6.2 } else { 5.0 },
            Color::WHITE,
        );
        canvas.fill_circle(
            mx,
            y + rail_h * 0.5,
            if is_last && reached { 4.2 } else { 3.4 },
            dot_col,
        );

        let anchor = if is_last {
            TextAnchor::RightTop
        } else {
            TextAnchor::CenterTop
        };
        let tx = if is_last { mx + 2.0 } else { mx };
        let is_ascii = label.is_ascii();
        let mut lstyle = TextStyle::new(
            13.0,
            if reached {
                Color::from_hex(0x1D283C)
            } else {
                Color::from_hex(0x6D7A8E)
            },
        )
        .weight(if reached {
            FontWeight::Bold
        } else {
            FontWeight::SemiBold
        })
        .anchor(anchor);
        if is_ascii {
            lstyle = lstyle.family(NUM_FONT_FAMILY);
        }
        canvas.draw_text_fast(fonts, label, tx, y + 14.0, &lstyle);

        canvas.draw_text_fast(
            fonts,
            short_k,
            tx,
            y + 31.0,
            &TextStyle::new(
                11.5,
                if reached {
                    Color::from_hex(0x414F66)
                } else {
                    Color::from_hex(0x7B879B)
                },
            )
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Medium)
            .anchor(anchor),
        );
    }
}

// ──────────────────────────── 分节标题与逐队挑战实录 ────────────────────────────

/// 简洁分节标题栏（深空亮白主标题 + 右侧暗玻色阶图例，去掉与 Hero 重复的汇总胶囊）。
fn draw_section_header(
    canvas: &mut Canvas,
    fonts: &FontBook,
    mode: &MatrixSingularityView,
    y: f32,
) {
    let cy = y + 19.0;

    canvas.fill_rounded_rect(
        Rect::new(MARGIN_X, y + 5.0, 6.0, 28.0),
        Radius::uniform(3.0),
        Color::from_hex(0xE85A94),
    );
    let title = "奇点扩张 · 逐队挑战实录";
    canvas.draw_text_fast(
        fonts,
        title,
        MARGIN_X + 18.0,
        cy + 1.5,
        &TextStyle::new(24.0, Color::rgba(6, 8, 22, 175))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        title,
        MARGIN_X + 18.0,
        cy,
        &TextStyle::new(24.0, Color::from_hex(0xF6F8FF))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );

    // 出现 2 轮及以上时，右侧按本场实际轮次展示逐轮色标图例（最多列 5 个色阶 + MVP）
    let mut rounds: Vec<u32> = mode
        .teams
        .iter()
        .filter_map(|t| t.round.filter(|&r| r > 0))
        .collect();
    rounds.sort_unstable();
    rounds.dedup();
    if rounds.len() >= 2 {
        let mut legend_items: Vec<(String, Color)> = rounds
            .iter()
            .take(5)
            .map(|&r| (format!("R{r}"), round_tier_legend_color(r)))
            .collect();
        if rounds.len() > 5
            && let Some(last) = legend_items.last_mut()
        {
            last.0.push('+');
        }
        legend_items.push(("MVP".to_owned(), Color::from_hex(0xFFD966)));

        let mut rx = MARGIN_X + CONTENT_W;
        for (label, col) in legend_items.iter().rev() {
            let lstyle = TextStyle::new(13.0, Color::from_hex(0xF0F3FF))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter);
            let lw = fonts.measure_fast(label, &lstyle).width;
            let pill_w = lw + 26.0;
            let px = rx - pill_w;
            let prect = Rect::new(px, cy - 12.5, pill_w, 25.0);
            canvas.fill_rounded_rect(prect, Radius::uniform(12.5), Color::rgba(14, 18, 36, 178));
            canvas.stroke_rounded_rect(
                prect,
                Radius::uniform(12.5),
                Stroke::new(1.0, col.with_opacity(0.62)),
            );
            canvas.fill_circle(px + 10.5, cy, 4.2, *col);
            canvas.draw_text_fast(fonts, label, rx - 8.0, cy - 0.3, &lstyle);
            rx = px - 8.0;
        }
    }
}

/// 单条挑战记录横条（1144×150px）：
/// 1. 左侧战术栏（148px）：大号 `第 X 轮` + `首领 5/5` + `◆ X 金` 角色金数胶囊
/// 2. 角色三人阵列（398px）：3 × 126×126 方圆角角色头像（纯 `X链` 角标）
/// 3. 紧邻阵容的深空得分卡（204×126px）：`MVP` + 总分占比 + 32px `+得分` + 相对火力光轨
/// 4. 最右侧协议增益详情盒（348×126px）：58px 暗晶图标槽 + 19px 标题 + 14.5px 完整说明
#[allow(clippy::too_many_arguments)]
fn draw_horizontal_record_row(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    team: &MatrixTeamView,
    is_mvp: bool,
    total_score: u64,
    max_score: u64,
    show_team_no: bool,
) {
    let tier_col = team_highlight_color(team, is_mvp);
    draw_card_shell(canvas, rect, 20.0, tier_col, is_mvp);

    // 1. 左侧战术栏：第 X 轮 + 首领 5/5 + ◆ X 金（0..148）
    let left_w = 148.0;
    let left_rect = Rect::new(rect.x, rect.y, left_w, rect.height);
    canvas.fill_rounded_rect(
        left_rect,
        Radius::new(20.0, 0.0, 0.0, 20.0),
        tier_col.with_opacity(if is_mvp { 0.095 } else { 0.06 }),
    );
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 8.0, rect.y + 16.0, 5.5, rect.height - 32.0),
        Radius::uniform(2.75),
        tier_col,
    );
    canvas.stroke_line(
        Point::new(rect.x + left_w, rect.y + 14.0),
        Point::new(rect.x + left_w, rect.y + rect.height - 14.0),
        Stroke::new(1.0, Color::rgba(28, 42, 68, 22)),
    );

    let left_cx = rect.x + 14.0 + (left_w - 14.0) * 0.5;
    if let Some(round) = team.round {
        let r_str = round.to_string();
        let w1 = fonts
            .measure_fast(
                "第",
                &TextStyle::new(14.0, Color::WHITE).weight(FontWeight::SemiBold),
            )
            .width;
        let w2 = fonts
            .measure_fast(
                &r_str,
                &TextStyle::new(16.5, Color::WHITE)
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold),
            )
            .width;
        let w3 = fonts
            .measure_fast(
                "轮",
                &TextStyle::new(14.0, Color::WHITE).weight(FontWeight::SemiBold),
            )
            .width;
        let pw = (w1 + 2.5 + w2 + 2.5 + w3 + 22.0).max(78.0);
        let rx = if show_team_no {
            left_cx - (pw + 34.0) * 0.5
        } else {
            left_cx - pw * 0.5
        };
        let actual_w = draw_round_pill(canvas, fonts, round, rx, rect.y + 31.0, 29.0, 14.0, 16.5);
        if show_team_no {
            canvas.draw_text_fast(
                fonts,
                &format!("#{:02}", team.index),
                rx + actual_w + 6.0,
                rect.y + 30.6,
                &TextStyle::new(14.5, Color::from_hex(0x4E5C73))
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::LeftCenter),
            );
        }
    } else {
        draw_team_index_pill(
            canvas,
            fonts,
            team.index,
            left_cx - 34.0,
            rect.y + 31.0,
            29.0,
            singularity_accent(),
            Color::rgba(255, 255, 255, 110),
        );
    }

    // 中行：自然中文首领突破胶囊
    let boss_full =
        matches!((team.pass_boss, team.boss_count), (Some(p), Some(t)) if t > 0 && p >= t);
    let boss_progress = format_boss_progress(team.pass_boss, team.boss_count);
    let (bfg, bbg, bbd) = if boss_full {
        (
            Color::from_hex(0x0D6B46),
            Color::rgba(26, 164, 112, 30),
            Color::rgba(22, 148, 98, 128),
        )
    } else {
        (
            Color::from_hex(0x9A5B0A),
            Color::rgba(226, 152, 28, 30),
            Color::rgba(202, 132, 18, 128),
        )
    };
    let bzstyle = TextStyle::new(13.0, bfg)
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::LeftCenter);
    let bnstyle = TextStyle::new(15.0, bfg)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    let bzw = fonts.measure_fast("首领", &bzstyle).width;
    let bnw = fonts.measure_fast(&boss_progress, &bnstyle).width;
    let bcw = bzw + 4.5 + bnw;
    let bpw = (bcw + 20.0).max(94.0);
    let brect = Rect::new(left_cx - bpw * 0.5, rect.y + 61.0, bpw, 28.0);
    canvas.fill_rounded_rect(brect, Radius::uniform(14.0), bbg);
    canvas.stroke_rounded_rect(brect, Radius::uniform(14.0), Stroke::new(1.0, bbd));
    let bsx = brect.x + (bpw - bcw) * 0.5;
    canvas.draw_text_fast(fonts, "首领", bsx, brect.y + 14.3, &bzstyle);
    canvas.draw_text_fast(
        fonts,
        &boss_progress,
        bsx + bzw + 4.5,
        brect.y + 13.5,
        &bnstyle,
    );

    // 底行：角色金数胶囊（◆ X 金，0 金显示「零金阵容」）
    let gold = team.gold_cost();
    let gold_y = rect.y + 102.0;
    if gold > 0 {
        let g_str = gold.to_string();
        let gnstyle = TextStyle::new(16.0, Color::from_hex(0xA86404))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        let gzstyle = TextStyle::new(13.0, Color::from_hex(0x8D5A08))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter);
        let gnw = fonts.measure_fast(&g_str, &gnstyle).width;
        let gzw = fonts.measure_fast("金", &gzstyle).width;
        let gcw = 13.0 + gnw + 3.0 + gzw;
        let gpw = (gcw + 22.0).max(94.0);
        let grect = Rect::new(left_cx - gpw * 0.5, gold_y, gpw, 30.0);
        canvas.fill_rounded_rect(grect, Radius::uniform(15.0), Color::from_hex(0xFBF4E1));
        canvas.stroke_rounded_rect(
            grect,
            Radius::uniform(15.0),
            Stroke::new(1.05, Color::rgba(202, 146, 36, 145)),
        );
        let gsx = grect.x + (gpw - gcw) * 0.5;
        draw_diamond(
            canvas,
            gsx + 4.2,
            grect.y + 15.0,
            4.4,
            Color::from_hex(0xDE9618),
        );
        canvas.draw_text_fast(fonts, &g_str, gsx + 13.0, grect.y + 14.3, &gnstyle);
        canvas.draw_text_fast(
            fonts,
            "金",
            gsx + 13.0 + gnw + 3.0,
            grect.y + 15.2,
            &gzstyle,
        );
    } else {
        let gpw = 94.0;
        let grect = Rect::new(left_cx - gpw * 0.5, gold_y, gpw, 30.0);
        canvas.fill_rounded_rect(grect, Radius::uniform(15.0), Color::from_hex(0xECF8F2));
        canvas.stroke_rounded_rect(
            grect,
            Radius::uniform(15.0),
            Stroke::new(1.0, Color::rgba(32, 162, 114, 130)),
        );
        canvas.draw_text_fast(
            fonts,
            "零金阵容",
            left_cx,
            grect.y + 15.0,
            &TextStyle::new(13.0, Color::from_hex(0x117852))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }

    // 2. 角色三人阵列（3 × 126×126 方圆角大头像，纯 X链 角标）
    let tile_size = 126.0;
    let tile_gap = 10.0;
    let tile_y = rect.y + (rect.height - tile_size) * 0.5;
    let tiles_x = rect.x + left_w + 10.0;
    for slot_i in 0..3 {
        let tx = tiles_x + slot_i as f32 * (tile_size + tile_gap);
        draw_square_portrait_tile(
            canvas,
            fonts,
            Rect::new(tx, tile_y, tile_size, tile_size),
            team.roles.get(slot_i),
            14.0,
            16.5,
            14.5,
        );
    }

    // 3. 紧邻角色阵容的深空得分卡（204×126px，与头像/增益盒等高圆角内嵌，一眼对应队伍得分）
    let wing_x = tiles_x + tile_size * 3.0 + tile_gap * 2.0 + 12.0;
    let wing_w = SCORE_WING_W;
    let wing_rect = Rect::new(wing_x, tile_y, wing_w, tile_size);
    let wing_r = Radius::uniform(14.0);

    if let Some(pano) = art_matrix_panorama_wing() {
        canvas.paste_rounded(
            pano,
            wing_rect.x.round() as i32,
            wing_rect.y.round() as i32,
            wing_r,
        );
    } else {
        canvas.fill_rounded_rect(wing_rect, wing_r, Color::from_hex(0x161E32));
    }
    let (tl, tr) = if is_mvp {
        (Color::rgba(52, 30, 12, 212), Color::rgba(24, 15, 28, 228))
    } else {
        (Color::rgba(30, 17, 38, 208), Color::rgba(14, 18, 32, 228))
    };
    let wing_tint = LinearGradient::horizontal(wing_rect.x, wing_rect.x + wing_rect.width, tl, tr);
    canvas.fill_linear_gradient(wing_rect, wing_r, &wing_tint);
    canvas.stroke_rounded_rect(
        wing_rect,
        wing_r,
        Stroke::new(
            if is_mvp { 1.4 } else { 1.15 },
            tier_col.with_opacity(if is_mvp { 0.85 } else { 0.62 }),
        ),
    );

    let share = if total_score > 0 {
        (team.score as f32 / total_score as f32 * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let share_str = format!("{share:.1}%");
    if is_mvp {
        draw_mvp_badge(canvas, fonts, wing_rect.x + 12.0, wing_rect.y + 24.0, 23.0);
        draw_zh_then_num_left(
            canvas,
            fonts,
            "占比",
            &share_str,
            wing_rect.x + 74.0,
            wing_rect.y + 24.0,
            12.5,
            15.0,
            Color::rgba(226, 232, 246, 215),
            Color::from_hex(0xFFE494),
        );
    } else {
        draw_zh_then_num_left(
            canvas,
            fonts,
            "总分占比",
            &share_str,
            wing_rect.x + 14.0,
            wing_rect.y + 24.0,
            13.0,
            15.5,
            Color::rgba(216, 226, 244, 215),
            Color::rgba(244, 248, 255, 245),
        );
    }

    // 超大得分数字（32px）
    let score_str = format!("+{}", format_thousands(team.score));
    draw_num_then_unit_right(
        canvas,
        fonts,
        &score_str,
        "分",
        wing_rect.x + wing_rect.width - 14.0,
        wing_rect.y + 68.0,
        32.0,
        14.5,
        if is_mvp {
            Color::from_hex(0xFFE58F)
        } else {
            Color::WHITE
        },
        Color::rgba(218, 228, 244, 215),
    );

    // 底部相对火力光轨（6px）
    let rail_x = wing_rect.x + 14.0;
    let rail_w = wing_rect.width - 28.0;
    let rail_y = wing_rect.y + 104.0;
    canvas.fill_rounded_rect(
        Rect::new(rail_x, rail_y, rail_w, 6.0),
        Radius::uniform(3.0),
        Color::rgba(255, 255, 255, 36),
    );
    if max_score > 0 && team.score > 0 {
        let ratio = (team.score as f32 / max_score as f32).clamp(0.08, 1.0);
        let fill_w = (rail_w * ratio).max(12.0);
        let grad = LinearGradient::horizontal(
            rail_x,
            rail_x + fill_w,
            tier_col,
            if is_mvp {
                Color::from_hex(0xFFE89A)
            } else {
                tier_col.with_opacity(0.88)
            },
        );
        canvas.fill_linear_gradient(
            Rect::new(rail_x, rail_y, fill_w, 6.0),
            Radius::uniform(3.0),
            &grad,
        );
    }

    // 4. 最右侧协议增益完整详情盒（348×126px，与左右上下严格 12px 等距留白）
    let buff_x = wing_x + wing_w + 12.0;
    let buff_w = (rect.x + rect.width - buff_x - 12.0).max(280.0);
    draw_buff_detail_box(
        canvas,
        fonts,
        Rect::new(buff_x, tile_y, buff_w, tile_size),
        team.buffs.first(),
        tier_col,
    );
}

/// 协议增益详情卡（58px 暗晶图标 + 19px 标题 + 14.5px 完整说明）。
fn draw_buff_detail_box(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    buff: Option<&MatrixBuffView>,
    accent: Color,
) {
    canvas.fill_rounded_rect(rect, Radius::uniform(14.0), Color::from_hex(0xF5F7FC));
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(14.0),
        Stroke::new(1.0, accent.with_opacity(0.26)),
    );

    let Some(buff) = buff else {
        canvas.draw_text_fast(
            fonts,
            "未配置额外协议增益",
            rect.x + rect.width * 0.5,
            rect.y + rect.height * 0.5,
            &TextStyle::new(15.0, Color::from_hex(0x8895AA))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
        return;
    };

    let sock_size = 58.0;
    let sock_rect = Rect::new(
        rect.x + 14.0,
        rect.y + (rect.height - sock_size) * 0.5,
        sock_size,
        sock_size,
    );
    draw_buff_icon_socket(canvas, sock_rect, buff.icon.as_ref(), accent);

    let tx = sock_rect.x + sock_rect.width + 14.0;
    let max_w = (rect.x + rect.width - tx - 14.0).max(120.0);

    canvas.draw_text_fast(
        fonts,
        &buff.name,
        tx,
        rect.y + 32.0,
        &TextStyle::new(19.0, Color::from_hex(0x162033))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter)
            .max_width(max_w)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );
    if let Some(desc) = &buff.desc {
        canvas.draw_text_fast(
            fonts,
            desc,
            tx,
            rect.y + 55.0,
            &TextStyle::new(14.5, Color::from_hex(0x4E5B70))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftTop)
                .max_width(max_w)
                .overflow(TextOverflow::Ellipsis { max_lines: 3 }),
        );
    }
}

fn draw_buff_icon_socket(canvas: &mut Canvas, rect: Rect, icon: Option<&Image>, accent: Color) {
    let bg = LinearGradient::vertical(
        rect.y,
        rect.y + rect.height,
        Color::from_hex(0x222D42),
        Color::from_hex(0x121826),
    );
    canvas.fill_linear_gradient(rect, Radius::uniform(12.0), &bg);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(12.0),
        Stroke::new(1.1, accent.with_opacity(0.60)),
    );
    if let Some(img) = icon {
        let pad = 6.0;
        let dim = (rect.width - pad * 2.0).max(16.0).round() as u32;
        if let Ok(resized) = img.resize_fit(dim, dim, FitMode::Contain, ResizeFilter::Lanczos3) {
            canvas.paste(
                &resized,
                (rect.x + (rect.width - resized.width() as f32) * 0.5).round() as i32,
                (rect.y + (rect.height - resized.height() as f32) * 0.5).round() as i32,
            );
        }
    } else {
        draw_diamond(
            canvas,
            rect.x + rect.width * 0.5,
            rect.y + rect.height * 0.5,
            8.0,
            accent,
        );
    }
}

fn draw_square_portrait_tile(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    role: Option<&MatrixRoleSlot>,
    radius: f32,
    name_size: f32,
    gear_size: f32,
) {
    let Some(role) = role else {
        canvas.fill_rounded_rect(rect, Radius::uniform(radius), Color::from_hex(0xF1F4F9));
        canvas.stroke_rounded_rect(
            rect,
            Radius::uniform(radius),
            Stroke::new(1.0, Color::rgba(32, 46, 72, 24)),
        );
        canvas.draw_text_fast(
            fonts,
            "空位",
            rect.x + rect.width * 0.5,
            rect.y + rect.height * 0.5,
            &TextStyle::new(15.0, Color::from_hex(0x9BA6BA))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
        return;
    };

    let is_five = role.star_level >= 5;
    let star_accent = if is_five {
        Color::from_hex(0xDF9E2A)
    } else {
        Color::from_hex(0x8C5BE0)
    };

    let tile_bg = LinearGradient::vertical(
        rect.y,
        rect.y + rect.height,
        if is_five {
            Color::from_hex(0xF7F0E2)
        } else {
            Color::from_hex(0xF0EBF9)
        },
        Color::from_hex(0xE8EDF6),
    );
    canvas.fill_linear_gradient(rect, Radius::uniform(radius), &tile_bg);

    if let Some(portrait) = &role.portrait {
        paste_cover_rounded(canvas, portrait, rect, Radius::uniform(radius));
    } else if let Some(initial) = role.name.as_deref().and_then(|s| s.chars().next()) {
        canvas.draw_text_fast(
            fonts,
            &initial.to_string(),
            rect.x + rect.width * 0.5,
            rect.y + rect.height * 0.44,
            &TextStyle::new(40.0, Color::from_hex(0x64728A))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }

    let scrim_h = (rect.height * 0.30).clamp(40.0, 56.0);
    let scrim = LinearGradient::vertical(
        rect.y + rect.height - scrim_h,
        rect.y + rect.height,
        Color::rgba(14, 19, 32, 0),
        Color::rgba(14, 19, 32, 222),
    );
    canvas.fill_linear_gradient(
        Rect::new(rect.x, rect.y + rect.height - scrim_h, rect.width, scrim_h),
        Radius::new(0.0, 0.0, radius, radius),
        &scrim,
    );

    canvas.fill_rounded_rect(
        Rect::new(rect.x + 18.0, rect.y, rect.width - 36.0, 3.0),
        Radius::uniform(1.5),
        star_accent,
    );

    if let Some(name) = role.name.as_deref() {
        canvas.draw_text_fast(
            fonts,
            name,
            rect.x + rect.width * 0.5,
            rect.y + rect.height - 17.0,
            &TextStyle::new(name_size, Color::WHITE)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center)
                .max_width(rect.width - 14.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
    }

    if let Some(chain) = role.chain {
        let ph = (gear_size * 1.65).clamp(24.0, 28.0);
        draw_chain_pill_right(
            canvas,
            fonts,
            chain,
            rect.x + rect.width - 7.0,
            rect.y + 7.0,
            ph,
            gear_size,
            (gear_size - 2.0).max(11.5),
        );
    }

    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(radius),
        Stroke::new(1.15, star_accent.with_opacity(0.48)),
    );
}

// ──────────────────────────── 公共卡片底壳与空态面板 ────────────────────────────

fn draw_card_shell(canvas: &mut Canvas, rect: Rect, radius: f32, border_col: Color, is_mvp: bool) {
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 2.0, rect.y + 8.0, rect.width, rect.height),
        Radius::uniform(radius),
        if is_mvp {
            Color::rgba(196, 134, 18, 62)
        } else {
            Color::rgba(4, 6, 20, 86)
        },
    );
    canvas.fill_rounded_rect(
        rect,
        Radius::uniform(radius),
        Color::rgba(252, 253, 255, 246),
    );
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(radius),
        Stroke::new(
            if is_mvp { 2.2 } else { 1.25 },
            if is_mvp {
                Color::from_hex(0xF2B938)
            } else {
                Color::rgba(220, 210, 255, 148).with_opacity(0.85)
            },
        ),
    );
    let _ = border_col;
}

fn paste_cover_rounded(canvas: &mut Canvas, image: &Image, rect: Rect, radius: Radius) {
    let w = rect.width.ceil().max(1.0) as u32;
    let h = rect.height.ceil().max(1.0) as u32;
    if let Ok(resized) = image.resize_fit(w, h, FitMode::Cover, ResizeFilter::Lanczos3) {
        canvas.paste_rounded(
            &resized,
            rect.x.round() as i32,
            rect.y.round() as i32,
            radius,
        );
    }
}

fn draw_visitor_summary_ribbon(canvas: &mut Canvas, fonts: &FontBook, rect: Rect) {
    let accent = singularity_accent();
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 2.0, rect.y + 6.0, rect.width, rect.height),
        Radius::uniform(18.0),
        Color::rgba(4, 6, 20, 78),
    );
    canvas.fill_rounded_rect(rect, Radius::uniform(18.0), Color::rgba(252, 253, 255, 246));
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(18.0),
        Stroke::new(1.15, Color::rgba(218, 206, 255, 140)),
    );
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 18.0, rect.y + 20.0, 5.0, rect.height - 40.0),
        Radius::uniform(2.5),
        accent,
    );

    canvas.draw_text_fast(
        fonts,
        "公开访客模式仅展示奇点扩张总分与评级摘要",
        rect.x + 38.0,
        rect.y + 34.0,
        &TextStyle::new(18.5, Color::from_hex(0x162033))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        "登录绑定库街区令牌后，将自动展开全部轮次编队阵容、角色共鸣链与角色金数",
        rect.x + 38.0,
        rect.y + 64.0,
        &TextStyle::new(14.5, Color::from_hex(0x5E6C82))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );
}

fn draw_empty_state_panel(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    title: &str,
    desc: &str,
) {
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 2.0, rect.y + 6.0, rect.width, rect.height),
        Radius::uniform(20.0),
        Color::rgba(4, 6, 20, 78),
    );
    canvas.fill_rounded_rect(rect, Radius::uniform(20.0), Color::rgba(252, 253, 255, 246));
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(20.0),
        Stroke::new(1.15, Color::rgba(218, 206, 255, 140)),
    );

    let cx = rect.x + rect.width * 0.5;
    if let Some(empty_seal) = art_matrix_rank_seal(MatrixRank::Empty)
        && let Ok(resized) = empty_seal.resize_fit(70, 70, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste_with(
            &resized,
            (cx - resized.width() as f32 * 0.5).round() as i32,
            (rect.y + 18.0).round() as i32,
            0.58,
            BlendMode::SourceOver,
        );
    }

    canvas.draw_text_fast(
        fonts,
        title,
        cx,
        rect.y + 108.0,
        &TextStyle::new(20.5, Color::from_hex(0x182132))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        desc,
        cx,
        rect.y + 142.0,
        &TextStyle::new(14.5, Color::from_hex(0x687488))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
}

// ──────────────────────────── 轮次色阶、胶囊与排版工具 ────────────────────────────

fn singularity_accent() -> Color {
    Color::from_hex(0xB82848)
}

fn singularity_accent_dark() -> Color {
    Color::from_hex(0x881A34)
}

/// 逐轮区分色阶（5 色循环，相邻轮次永不撞色）：R1 翠绿 → R2 星蓝 → R3 靛紫 → R4 绯红 → R5 琥珀。
fn round_tier_accent(round: u32) -> Color {
    match round.saturating_sub(1) % 5 {
        0 => Color::from_hex(0x158A7E),
        1 => Color::from_hex(0x2E78D2),
        2 => Color::from_hex(0x7B4BE0),
        3 => Color::from_hex(0xD42E58),
        _ => Color::from_hex(0xD97714),
    }
}

/// 深空标题栏图例对应的高明度逐轮色点。
fn round_tier_legend_color(round: u32) -> Color {
    match round.saturating_sub(1) % 5 {
        0 => Color::from_hex(0x36D1B8),
        1 => Color::from_hex(0x5CA2FF),
        2 => Color::from_hex(0xA67CFF),
        3 => Color::from_hex(0xF2547D),
        _ => Color::from_hex(0xF6A832),
    }
}

fn team_highlight_color(team: &MatrixTeamView, is_mvp: bool) -> Color {
    if is_mvp {
        Color::from_hex(0xDDA022)
    } else {
        team.round
            .map(round_tier_accent)
            .unwrap_or_else(singularity_accent)
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_round_pill(
    canvas: &mut Canvas,
    fonts: &FontBook,
    round: u32,
    x: f32,
    cy: f32,
    height: f32,
    zh_size: f32,
    num_size: f32,
) -> f32 {
    let col = round_tier_accent(round);
    let r_str = round.to_string();
    let zstyle = TextStyle::new(zh_size, Color::WHITE)
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::LeftCenter);
    let nstyle = TextStyle::new(num_size, Color::WHITE)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    let w1 = fonts.measure_fast("第", &zstyle).width;
    let w2 = fonts.measure_fast(&r_str, &nstyle).width;
    let w3 = fonts.measure_fast("轮", &zstyle).width;
    let cw = w1 + 2.5 + w2 + 2.5 + w3;
    let pw = (cw + 22.0).max(78.0);
    let rect = Rect::new(x, cy - height * 0.5, pw, height);
    canvas.fill_rounded_rect(rect, Radius::uniform(height * 0.5), col);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(height * 0.5),
        Stroke::new(1.0, Color::rgba(255, 255, 255, 115)),
    );
    let sx = x + (pw - cw) * 0.5;
    canvas.draw_text_fast(fonts, "第", sx, cy + 0.3, &zstyle);
    canvas.draw_text_fast(fonts, &r_str, sx + w1 + 2.5, cy - 0.4, &nstyle);
    canvas.draw_text_fast(fonts, "轮", sx + w1 + 2.5 + w2 + 2.5, cy + 0.3, &zstyle);
    pw
}

fn draw_mvp_badge(canvas: &mut Canvas, fonts: &FontBook, x: f32, cy: f32, height: f32) -> f32 {
    let pw = 56.0;
    let rect = Rect::new(x, cy - height * 0.5, pw, height);
    let grad = LinearGradient::horizontal(
        x,
        x + pw,
        Color::from_hex(0xF8D46B),
        Color::from_hex(0xE89D24),
    );
    canvas.fill_linear_gradient(rect, Radius::uniform(height * 0.5), &grad);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(height * 0.5),
        Stroke::new(0.95, Color::rgba(255, 246, 208, 210)),
    );
    canvas.draw_text_fast(
        fonts,
        "MVP",
        x + pw * 0.5,
        cy - 0.3,
        &TextStyle::new(13.5, Color::from_hex(0x281702))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    pw
}

fn format_boss_progress(pass_boss: Option<u32>, boss_count: Option<u32>) -> String {
    match (pass_boss, boss_count) {
        (Some(p), Some(t)) if t > 0 => format!("{p}/{t}"),
        (Some(p), _) => p.to_string(),
        _ => "--".to_owned(),
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_chain_pill_right(
    canvas: &mut Canvas,
    fonts: &FontBook,
    chain: u8,
    right_x: f32,
    y: f32,
    height: f32,
    num_size: f32,
    zh_size: f32,
) -> f32 {
    let (fg, bg, bd) = chain_pill_colors(chain);
    let num_str = chain.to_string();
    let nstyle = TextStyle::new(num_size, fg)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    let zstyle = TextStyle::new(zh_size, fg)
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::LeftCenter);
    let nw = fonts.measure_fast(&num_str, &nstyle).width;
    let zw = fonts.measure_fast("链", &zstyle).width;
    let cw = nw + 2.0 + zw;
    let pw = (cw + 18.0).max(46.0);
    let x = right_x - pw;
    let prect = Rect::new(x, y, pw, height);
    canvas.fill_rounded_rect(prect, Radius::uniform(height * 0.5), bg);
    canvas.stroke_rounded_rect(prect, Radius::uniform(height * 0.5), Stroke::new(1.0, bd));
    let cy = y + height * 0.5;
    let sx = x + (pw - cw) * 0.5;
    canvas.draw_text_fast(fonts, &num_str, sx, cy - 0.5, &nstyle);
    canvas.draw_text_fast(fonts, "链", sx + nw + 2.0, cy + 0.4, &zstyle);
    pw
}

fn chain_pill_colors(chain_tier: u8) -> (Color, Color, Color) {
    if chain_tier >= 6 {
        (
            Color::from_hex(0x221706),
            Color::from_hex(0xF7D77C),
            Color::from_hex(0xC98D1E),
        )
    } else if chain_tier >= 1 {
        (
            Color::from_hex(0xFCE29A),
            Color::from_hex(0x1B2130),
            Color::rgba(232, 196, 110, 175),
        )
    } else {
        (
            Color::from_hex(0x3B4659),
            Color::rgba(244, 247, 252, 240),
            Color::rgba(164, 176, 196, 150),
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_num_then_unit_left(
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
fn draw_num_then_unit_right(
    canvas: &mut Canvas,
    fonts: &FontBook,
    num: &str,
    unit: &str,
    right_x: f32,
    cy: f32,
    num_size: f32,
    unit_size: f32,
    num_col: Color,
    unit_col: Color,
) -> f32 {
    let ustyle = TextStyle::new(unit_size, unit_col)
        .weight(FontWeight::Medium)
        .anchor(TextAnchor::RightCenter);
    let gap = if num_size >= 24.0 { 4.0 } else { 2.0 };
    let y_off = if num_size >= 24.0 { 3.5 } else { 0.8 };
    let uw = if unit.is_empty() {
        0.0
    } else {
        canvas.draw_text_fast(fonts, unit, right_x, cy + y_off, &ustyle);
        fonts.measure_fast(unit, &ustyle).width + gap
    };
    let nstyle = TextStyle::new(num_size, num_col)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::RightCenter);
    canvas.draw_text_fast(fonts, num, right_x - uw, cy - 0.5, &nstyle);
    uw + fonts.measure_fast(num, &nstyle).width
}

#[allow(clippy::too_many_arguments)]
fn draw_zh_then_num_left(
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

#[allow(clippy::too_many_arguments)]
fn draw_team_index_pill(
    canvas: &mut Canvas,
    fonts: &FontBook,
    index: usize,
    x: f32,
    cy: f32,
    height: f32,
    bg: Color,
    border: Color,
) -> f32 {
    let id_str = index.to_string();
    let zstyle = TextStyle::new(14.5, Color::WHITE)
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::LeftCenter);
    let nstyle = TextStyle::new(17.0, Color::WHITE)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    let w1 = fonts.measure_fast("第", &zstyle).width;
    let w2 = fonts.measure_fast(&id_str, &nstyle).width;
    let w3 = fonts.measure_fast("队", &zstyle).width;
    let cw = w1 + 2.5 + w2 + 2.5 + w3;
    let pw = (cw + 22.0).max(76.0);
    let rect = Rect::new(x, cy - height * 0.5, pw, height);
    canvas.fill_rounded_rect(rect, Radius::uniform(height * 0.5), bg);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(height * 0.5),
        Stroke::new(0.95, border),
    );
    let sx = x + (pw - cw) * 0.5;
    canvas.draw_text_fast(fonts, "第", sx, cy + 0.3, &zstyle);
    canvas.draw_text_fast(fonts, &id_str, sx + w1 + 2.5, cy - 0.3, &nstyle);
    canvas.draw_text_fast(fonts, "队", sx + w1 + 2.5 + w2 + 2.5, cy + 0.3, &zstyle);
    pw
}

// ──────────────────────────── 内置官方终焉矩阵美术素材 ────────────────────────────

fn art_matrix_singularity_bg() -> Option<&'static Image> {
    static BG: OnceLock<Option<Image>> = OnceLock::new();
    BG.get_or_init(|| {
        Image::decode(include_bytes!(
            "../../../assets/matrix/bg_singularity_horizon.jpg"
        ))
        .ok()
    })
    .as_ref()
}

fn art_matrix_emblem() -> Option<&'static Image> {
    static SINGULARITY: OnceLock<Option<Image>> = OnceLock::new();
    SINGULARITY
        .get_or_init(|| {
            let img = Image::decode(include_bytes!(
                "../../../assets/matrix/emblem_singularity.png"
            ))
            .ok()?;
            // 原图 216×240 右侧带大段斜切边，六边形主体位于 x=30..153（中心 91.5）；
            // 以中心 91.5 对称裁出 155×240（左右各留 16px）确保主体完整居中且不被裁角。
            img.crop(14, 0, 155, 240).ok().or(Some(img))
        })
        .as_ref()
}

fn art_matrix_scenic() -> Option<&'static Image> {
    static SINGULARITY: OnceLock<Option<Image>> = OnceLock::new();
    SINGULARITY
        .get_or_init(|| {
            Image::decode(include_bytes!(
                "../../../assets/matrix/scenic_singularity.png"
            ))
            .ok()
        })
        .as_ref()
}

const SCORE_WING_W: f32 = 204.0;
const SCORE_WING_H: f32 = 126.0;

fn art_matrix_panorama() -> Option<&'static Image> {
    static PANO: OnceLock<Option<Image>> = OnceLock::new();
    PANO.get_or_init(|| {
        Image::decode(include_bytes!("../../../assets/matrix/matrix_panorama.jpg")).ok()
    })
    .as_ref()
}

/// 预缩放单行得分卡背景图，避免每支队伍重复执行 `Lanczos3` 全图缩放。
fn art_matrix_panorama_wing() -> Option<&'static Image> {
    static PANO_WING: OnceLock<Option<Image>> = OnceLock::new();
    PANO_WING
        .get_or_init(|| {
            art_matrix_panorama().and_then(|img| {
                img.resize_fit(
                    SCORE_WING_W as u32,
                    SCORE_WING_H as u32,
                    FitMode::Cover,
                    ResizeFilter::Lanczos3,
                )
                .ok()
            })
        })
        .as_ref()
}

fn art_matrix_rank_halo() -> Option<&'static Image> {
    static HALO: OnceLock<Option<Image>> = OnceLock::new();
    HALO.get_or_init(|| Image::decode(include_bytes!("../../../assets/matrix/rank_halo.png")).ok())
        .as_ref()
}

fn art_matrix_score_emblem() -> Option<&'static Image> {
    static SCORE: OnceLock<Option<Image>> = OnceLock::new();
    SCORE
        .get_or_init(|| {
            Image::decode(include_bytes!("../../../assets/matrix/score_emblem.png")).ok()
        })
        .as_ref()
}

pub(crate) fn art_matrix_rank_seal(rank: MatrixRank) -> Option<&'static Image> {
    static KING_COLOR: OnceLock<Option<Image>> = OnceLock::new();
    static KING_GOLD: OnceLock<Option<Image>> = OnceLock::new();
    static SSS: OnceLock<Option<Image>> = OnceLock::new();
    static SS: OnceLock<Option<Image>> = OnceLock::new();
    static S: OnceLock<Option<Image>> = OnceLock::new();
    static A: OnceLock<Option<Image>> = OnceLock::new();
    static B: OnceLock<Option<Image>> = OnceLock::new();
    static EMPTY: OnceLock<Option<Image>> = OnceLock::new();

    match rank {
        MatrixRank::KingColor => KING_COLOR
            .get_or_init(|| {
                Image::decode(include_bytes!("../../../assets/matrix/rank_king_color.png")).ok()
            })
            .as_ref(),
        MatrixRank::KingGold => KING_GOLD
            .get_or_init(|| {
                Image::decode(include_bytes!("../../../assets/matrix/rank_king_gold.png")).ok()
            })
            .as_ref(),
        MatrixRank::Sss => SSS
            .get_or_init(|| {
                Image::decode(include_bytes!("../../../assets/matrix/rank_sss.png")).ok()
            })
            .as_ref(),
        MatrixRank::Ss => SS
            .get_or_init(|| {
                Image::decode(include_bytes!("../../../assets/matrix/rank_ss.png")).ok()
            })
            .as_ref(),
        MatrixRank::S => S
            .get_or_init(|| Image::decode(include_bytes!("../../../assets/matrix/rank_s.png")).ok())
            .as_ref(),
        MatrixRank::A => A
            .get_or_init(|| Image::decode(include_bytes!("../../../assets/matrix/rank_a.png")).ok())
            .as_ref(),
        MatrixRank::B => B
            .get_or_init(|| Image::decode(include_bytes!("../../../assets/matrix/rank_b.png")).ok())
            .as_ref(),
        MatrixRank::Empty => EMPTY
            .get_or_init(|| {
                Image::decode(include_bytes!("../../../assets/matrix/rank_empty.png")).ok()
            })
            .as_ref(),
    }
}
