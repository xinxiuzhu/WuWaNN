//! 冥歌海墟与无尽湍渊卡片画布绘制模块。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use anyhow::{Result, ensure};
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, SvgIcon, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use super::super::SlashFilter;
use super::super::slash_assets::{
    art_hero_light, art_stage_header, icon_anchor_stamp, icon_endless_infinity, icon_slash_rank,
};
use super::{SlashCardData, SlashFloorView, SlashHalfView, SlashRoleSlot};
use crate::{
    graphics::encode_canvas,
    render::{
        card_primitives::format_thousands,
        theme::{
            ElementPalette, NUM_FONT_FAMILY, draw_diamond, draw_nuono_footer,
            draw_player_capsule_header, player_capsule_header_height, wuwann_font_book,
        },
    },
};

/// 全插件竖版统一 1200px 宽画幅，兼顾手机端直读与清晰度。
pub(super) const CANVAS_WIDTH: u32 = 1200;
const MARGIN_X: f32 = 24.0;
const TOP_Y: f32 = 22.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

/// 按官方 `1420×232` 原生宽高比换算为 `1152×192px`。
const HERO_H: f32 = 192.0;
const SECTION_HEADER_H: f32 = 40.0;
const FEATURED_FLOOR_H: f32 = 236.0;
const EMPTY_ENDLESS_RIBBON_H: f32 = 84.0;

const GRID_GAP: f32 = 16.0;
const GRID_CARD_W: f32 = (CONTENT_W - GRID_GAP) * 0.5;
const GRID_CARD_H: f32 = 368.0;

const ENDLESS_STAGE_H: f32 = 472.0;

const UNCLEARED_COLS: usize = 3;
const UNCLEARED_GAP: f32 = 14.0;
const UNCLEARED_TILE_H: f32 = 76.0;

/// 渲染「冥歌海墟 (`ww海墟`)」与「无尽湍渊 (`ww无尽`)」官方美术套件画册。
#[cfg(test)]
pub(crate) fn render_slash_card_rgba(data: &SlashCardData) -> Result<RgbaImage> {
    let canvas = render_slash_card_canvas(data)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("冥歌海墟画布转换失败"))
}

fn render_slash_card_canvas(data: &SlashCardData) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(1);

    let header_h = player_capsule_header_height(CONTENT_W);
    let has_any = data.total_selected_floors() > 0;
    let is_endless_only = data.is_endless_only();

    // 计算正文内容高度
    let (featured_floor, grid_floors): (Option<&SlashFloorView>, &[SlashFloorView]) =
        if data.cleared_floors.len() % 2 == 1 {
            (data.cleared_floors.first(), &data.cleared_floors[1..])
        } else {
            (None, &data.cleared_floors[..])
        };

    let body_content_h = if !has_any {
        196.0
    } else if is_endless_only {
        match &data.endless_floor {
            Some(f) if f.has_record() => ENDLESS_STAGE_H,
            Some(_) => EMPTY_ENDLESS_RIBBON_H,
            None => 196.0,
        }
    } else {
        let endless_block_h = match &data.endless_floor {
            Some(f) if f.has_record() => SECTION_HEADER_H + FEATURED_FLOOR_H,
            Some(_) => EMPTY_ENDLESS_RIBBON_H,
            None => 0.0,
        };
        let cleared_block_h = if !data.cleared_floors.is_empty() {
            let mut h = SECTION_HEADER_H;
            if featured_floor.is_some() {
                h += FEATURED_FLOOR_H;
                if !grid_floors.is_empty() {
                    h += GRID_GAP;
                }
            }
            if !grid_floors.is_empty() {
                let rows = grid_floors.len().div_ceil(2) as f32;
                h += rows * GRID_CARD_H + (rows - 1.0) * GRID_GAP;
            }
            h
        } else {
            0.0
        };
        let uncleared_block_h = if !data.uncleared_floors.is_empty() {
            let rows = data.uncleared_floors.len().div_ceil(UNCLEARED_COLS) as f32;
            SECTION_HEADER_H + rows * UNCLEARED_TILE_H + (rows - 1.0) * UNCLEARED_GAP
        } else {
            0.0
        };

        let mut h = 0.0;
        let mut prev = false;
        for bh in [endless_block_h, cleared_block_h, uncleared_block_h] {
            if bh > 0.0 {
                if prev {
                    h += 22.0;
                }
                h += bh;
                prev = true;
            }
        }
        h
    };

    let total_h = (TOP_Y + header_h + HERO_H + 22.0 + body_content_h + 18.0 + 62.0).ceil() as u32;
    ensure!(total_h <= 8_000, "冥歌海墟画布高度超过安全限制");

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, Color::from_hex(0xF1F3F6))?;
    draw_kuro_pearl_background(&mut canvas, is_endless_only);

    // 1. 全插件统一的圆形头像玩家胶囊顶栏
    let mut y = draw_player_capsule_header(
        &mut canvas,
        fonts,
        &palette,
        &data.player,
        MARGIN_X,
        TOP_Y,
        CONTENT_W,
    );

    // 2. 官方建筑级浅色船首舵轮主视觉横幅（`1272×208px`，海墟用蔚蓝船首、无尽用绯红残舰）
    draw_official_hero_banner(&mut canvas, fonts, data, y);
    y += HERO_H + 22.0;

    if !has_any {
        draw_empty_slash(&mut canvas, fonts, data, y, 196.0);
        y += 196.0 + 18.0;
    } else if is_endless_only {
        // ─── `ww无尽` 专属超大展柜模式 ───
        match &data.endless_floor {
            Some(endless) if endless.has_record() => {
                draw_endless_dedicated_stage(
                    &mut canvas,
                    fonts,
                    endless,
                    Rect::new(MARGIN_X, y, CONTENT_W, ENDLESS_STAGE_H),
                );
                y += ENDLESS_STAGE_H + 18.0;
            }
            Some(endless) => {
                draw_empty_endless_ribbon(
                    &mut canvas,
                    fonts,
                    endless,
                    data.endless_max_score.max(4500),
                    Rect::new(MARGIN_X, y, CONTENT_W, EMPTY_ENDLESS_RIBBON_H),
                );
                y += EMPTY_ENDLESS_RIBBON_H + 18.0;
            }
            None => {
                draw_empty_slash(&mut canvas, fonts, data, y, 196.0);
                y += 196.0 + 18.0;
            }
        }
    } else {
        // ─── `ww海墟` 再生海域全景画报模式 ───
        let mut drew_prev = false;

        if let Some(endless) = &data.endless_floor {
            if endless.has_record() {
                let sub = format!(
                    "{} / {} 分",
                    format_thousands(endless.score),
                    format_thousands(data.endless_max_score.max(4500))
                );
                draw_section_header(
                    &mut canvas,
                    fonts,
                    y,
                    "无尽湍渊 · 终极冲榜",
                    &sub,
                    Some("第 12 层 · 终极高分冲榜"),
                    Color::from_hex(0xB42946),
                );
                y += SECTION_HEADER_H;
                draw_featured_floor_spread(
                    &mut canvas,
                    fonts,
                    endless,
                    Rect::new(MARGIN_X, y, CONTENT_W, FEATURED_FLOOR_H),
                );
                y += FEATURED_FLOOR_H;
            } else {
                draw_empty_endless_ribbon(
                    &mut canvas,
                    fonts,
                    endless,
                    data.endless_max_score.max(4500),
                    Rect::new(MARGIN_X, y, CONTENT_W, EMPTY_ENDLESS_RIBBON_H),
                );
                y += EMPTY_ENDLESS_RIBBON_H;
            }
            drew_prev = true;
        }

        if !data.cleared_floors.is_empty() {
            if drew_prev {
                y += 22.0;
            }
            let title = match data.filter {
                SlashFilter::Regeneration => "再生海域 · 海隙战绩",
                SlashFilter::Floor(_) => "指定层数战绩",
            };
            let sub = format!("已通关 {} 层", data.cleared_floors.len());
            draw_section_header(
                &mut canvas,
                fonts,
                y,
                title,
                &sub,
                Some("上下半场双阵容 · 角色练度与信物搭配"),
                Color::from_hex(0x2B54A6),
            );
            y += SECTION_HEADER_H;

            if let Some(feat) = featured_floor {
                draw_featured_floor_spread(
                    &mut canvas,
                    fonts,
                    feat,
                    Rect::new(MARGIN_X, y, CONTENT_W, FEATURED_FLOOR_H),
                );
                y += FEATURED_FLOOR_H;
                if !grid_floors.is_empty() {
                    y += GRID_GAP;
                }
            }

            for (row_idx, chunk) in grid_floors.chunks(2).enumerate() {
                if row_idx > 0 {
                    y += GRID_GAP;
                }
                for (col_idx, floor) in chunk.iter().enumerate() {
                    let cx = MARGIN_X + col_idx as f32 * (GRID_CARD_W + GRID_GAP);
                    draw_magazine_floor_card(
                        &mut canvas,
                        fonts,
                        floor,
                        Rect::new(cx, y, GRID_CARD_W, GRID_CARD_H),
                    );
                }
                y += GRID_CARD_H;
            }
            drew_prev = true;
        }

        if !data.uncleared_floors.is_empty() {
            if drew_prev {
                y += 22.0;
            }
            let sub = format!("{} 层待探索", data.uncleared_floors.len());
            draw_section_header(
                &mut canvas,
                fonts,
                y,
                "待探索海域",
                &sub,
                None,
                Color::from_hex(0x667282),
            );
            y += SECTION_HEADER_H;

            let tile_w =
                (CONTENT_W - UNCLEARED_GAP * (UNCLEARED_COLS as f32 - 1.0)) / UNCLEARED_COLS as f32;
            for (idx, floor) in data.uncleared_floors.iter().enumerate() {
                let col = idx % UNCLEARED_COLS;
                let row = idx / UNCLEARED_COLS;
                let tx = MARGIN_X + col as f32 * (tile_w + UNCLEARED_GAP);
                let ty = y + row as f32 * (UNCLEARED_TILE_H + UNCLEARED_GAP);
                draw_uncleared_floor_tile(
                    &mut canvas,
                    fonts,
                    floor,
                    Rect::new(tx, ty, tile_w, UNCLEARED_TILE_H),
                );
            }
            let rows = data.uncleared_floors.len().div_ceil(UNCLEARED_COLS) as f32;
            y += rows * UNCLEARED_TILE_H + (rows - 1.0) * UNCLEARED_GAP;
        }
        y += 18.0;
    }

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, y + 2.0, CONTENT_W);

    Ok(canvas)
}

pub(crate) fn render_slash_card_with_output(
    data: &SlashCardData,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_slash_card_canvas(data)?;
    encode_canvas(canvas, output)
}

/// 建筑级银白丝绸底布（与官方 `hero_sea_light / hero_endless_light` 的银灰珠光表面零色差融合）。
fn draw_kuro_pearl_background(canvas: &mut Canvas, is_endless: bool) {
    let w = canvas.width();
    let h = canvas.height();
    let bg = LinearGradient::vertical(
        0.0,
        h as f32,
        Color::from_hex(0xF5F6F8),
        Color::from_hex(0xECEEF2),
    );
    canvas.fill_linear_gradient(Rect::new(0.0, 0.0, w as f32, h as f32), Radius::ZERO, &bg);

    let (g1, g2, line_hex) = if is_endless {
        ("#C93654", "#D8A650", "#B42A48")
    } else {
        ("#3562B8", "#D4AE62", "#2C55A8")
    };
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}">
  <defs>
    <clipPath id="kbg"><rect x="0" y="0" width="{w}" height="{h}"/></clipPath>
    <radialGradient id="kg1" cx="10%" cy="10%" r="42%">
      <stop offset="0%" stop-color="{g1}" stop-opacity="0.085"/>
      <stop offset="100%" stop-color="{g1}" stop-opacity="0"/>
    </radialGradient>
    <radialGradient id="kg2" cx="92%" cy="12%" r="36%">
      <stop offset="0%" stop-color="{g2}" stop-opacity="0.085"/>
      <stop offset="100%" stop-color="{g2}" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <g clip-path="url(#kbg)">
    <rect width="{w}" height="{h}" fill="url(#kg1)"/>
    <rect width="{w}" height="{h}" fill="url(#kg2)"/>
    <rect x="12" y="12" width="{iw}" height="{ih}" rx="26" fill="none" stroke="{line_hex}" stroke-opacity="0.11" stroke-width="1"/>
  </g>
</svg>"##,
        iw = w.saturating_sub(24),
        ih = h.saturating_sub(24),
    );
    if let Ok(icon) = SvgIcon::from_viewbox_padded(svg.as_bytes(), w, h, 0.0) {
        canvas.paste_svg(&icon, 0, 0);
    }
}

/// 官方浅调建筑级船首舵轮主视觉横幅（`1272×208px`，1:1 原生贴合 `1420×232` 官方素材）：
/// - 左侧 `0..242px` 完整留给官方蔚蓝/绯红船首舵轮徽章，零遮挡；
/// - 中段 `266..876px` 排布标题、倒计时/满奖胶囊、三栏核心指标与进度轨；
/// - 右段 `896..1248px` 嵌放超大官方双锚评级印章（`SSS/SS/S/A/B`）与 `54px` 巨幅总分。
fn draw_official_hero_banner(canvas: &mut Canvas, fonts: &FontBook, data: &SlashCardData, y: f32) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, HERO_H);
    let is_endless = data.is_endless_only();
    let (hero_score, hero_max, score_caption) = data.hero_scores();
    let ratio = if hero_max > 0 {
        (hero_score as f32 / hero_max as f32).clamp(0.0, 1.0)
    } else if hero_score > 0 {
        1.0
    } else {
        0.0
    };
    let full_reward = hero_max > 0 && hero_score >= hero_max;

    let (accent, accent_dark, border_col, shadow_col) = if is_endless {
        (
            Color::from_hex(0xB42946),
            Color::from_hex(0x881B33),
            Color::rgba(180, 41, 70, 92),
            Color::rgba(74, 16, 28, 28),
        )
    } else {
        (
            Color::from_hex(0x2B55A8),
            Color::from_hex(0x1C3B7E),
            Color::rgba(43, 85, 168, 86),
            Color::rgba(22, 38, 72, 26),
        )
    };

    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.5, rect.y + 6.0, rect.width, rect.height),
        Radius::uniform(20.0),
        shadow_col,
    );

    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    if let Ok(mut hero) = Canvas::new(cw, ch, Color::from_hex(0xECEEF2)) {
        if let Some(bg_art) = art_hero_light(is_endless)
            && let Ok(resized) = bg_art.resize_fit(cw, ch, FitMode::Cover, ResizeFilter::Lanczos3)
        {
            let ox = (cw as i32 - resized.width() as i32) / 2;
            let oy = (ch as i32 - resized.height() as i32) / 2;
            hero.paste(&resized, ox, oy);
        }

        // ─── 中段主文案区（x = 238..768，完全避开左侧船首舵轮与右侧银灰海浪区） ───
        let tx = 238.0;
        let title_y = 42.0;
        let title = format!("冥歌海墟 · {}", data.title_suffix());
        let tstyle = TextStyle::new(29.0, Color::from_hex(0x161D2A))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        hero.draw_text_fast(fonts, &title, tx, title_y, &tstyle);
        let tw = fonts.measure_fast(&title, &tstyle).width;

        // 标题右侧双态状态胶囊（满奖达标 / 剩余倒计时）
        let mut cursor_x = tx + tw + 12.0;
        if full_reward {
            let pstyle = TextStyle::new(13.0, Color::from_hex(0x231705))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center);
            let pw = fonts.measure_fast("满奖达标", &pstyle).width + 20.0;
            let prect = Rect::new(cursor_x, title_y - 13.5, pw, 27.0);
            let pgrad = LinearGradient::horizontal(
                prect.x,
                prect.right(),
                Color::from_hex(0xF8DF92),
                Color::from_hex(0xD49B2C),
            );
            hero.fill_linear_gradient(prect, Radius::uniform(13.5), &pgrad);
            hero.draw_text_fast(fonts, "满奖达标", prect.x + pw * 0.5, title_y, &pstyle);
            cursor_x += pw + 8.0;
        }
        if let Some(ms) = data.season_remaining_ms {
            let rem_txt = format!("剩余 {}", format_remaining_ms(ms));
            let pstyle = TextStyle::new(13.0, accent_dark)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::Center);
            let pw = fonts.measure_fast(&rem_txt, &pstyle).width + 20.0;
            let prect = Rect::new(cursor_x, title_y - 13.5, pw, 27.0);
            hero.fill_rounded_rect(prect, Radius::uniform(13.5), accent.with_opacity(0.11));
            hero.stroke_rounded_rect(
                prect,
                Radius::uniform(13.5),
                Stroke::new(0.95, accent.with_opacity(0.36)),
            );
            hero.draw_text_fast(fonts, &rem_txt, prect.x + pw * 0.5, title_y, &pstyle);
        } else if !full_reward {
            let tag = "周期海域";
            let pstyle = TextStyle::new(12.5, accent_dark)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::Center);
            let pw = fonts.measure_fast(tag, &pstyle).width + 18.0;
            let prect = Rect::new(cursor_x, title_y - 13.0, pw, 26.0);
            hero.fill_rounded_rect(prect, Radius::uniform(13.0), accent.with_opacity(0.11));
            hero.stroke_rounded_rect(
                prect,
                Radius::uniform(13.0),
                Stroke::new(0.9, accent.with_opacity(0.32)),
            );
            hero.draw_text_fast(fonts, tag, prect.x + pw * 0.5, title_y, &pstyle);
        }

        // 中段三栏核心指标（严格 Saira 数字 + MiSans 中文）
        let metrics = build_hero_metrics(data);
        let m_top = 78.0;
        let col_w = 176.0;
        for (idx, (label, num, unit, col_accent)) in metrics.iter().enumerate() {
            let mx = tx + idx as f32 * col_w;
            if idx > 0 {
                hero.stroke_line(
                    Point::new(mx - 14.0, m_top + 4.0),
                    Point::new(mx - 14.0, m_top + 50.0),
                    Stroke::new(1.0, Color::rgba(28, 36, 52, 28)),
                );
            }
            hero.fill_rounded_rect(
                Rect::new(mx, m_top + 4.0, 3.5, 12.0),
                Radius::uniform(1.75),
                *col_accent,
            );
            hero.draw_text_fast(
                fonts,
                label,
                mx + 9.0,
                m_top + 10.0,
                &TextStyle::new(12.5, Color::from_hex(0x5E697A))
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::LeftCenter),
            );
            draw_num_then_unit_left(
                &mut hero,
                fonts,
                num,
                unit,
                mx,
                m_top + 38.0,
                26.5,
                13.5,
                Color::from_hex(0x161D2A),
                Color::from_hex(0x6D7788),
            );
        }

        // 底部精致进度轨 + 达成百分比
        let bar_y = 152.0;
        let bar_w = 456.0;
        let track = Rect::new(tx, bar_y, bar_w, 7.5);
        hero.fill_rounded_rect(track, Radius::uniform(3.75), Color::rgba(26, 34, 52, 24));
        if hero_max > 0 && hero_score > 0 {
            let fw = (bar_w * ratio).max(10.0);
            let fgrad = LinearGradient::horizontal(
                track.x,
                track.x + fw,
                accent,
                if full_reward {
                    Color::from_hex(0xD89E2E)
                } else {
                    Color::from_hex(0x5894E8)
                },
            );
            hero.fill_linear_gradient(
                Rect::new(track.x, track.y, fw, track.height),
                Radius::uniform(3.75),
                &fgrad,
            );
        }
        let pct_str = if hero_max > 0 {
            format!(
                "{}%",
                ((hero_score as f64 / hero_max as f64) * 100.0).round() as u64
            )
        } else {
            format!("{}%", if hero_score > 0 { 100 } else { 0 })
        };
        hero.draw_text_fast(
            fonts,
            &pct_str,
            track.right() + 12.0,
            bar_y + 3.75,
            &TextStyle::new(15.0, accent_dark)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );

        // ─── 右段银灰海浪总分展区（留出右下角官方六点装饰安全区） ───
        let right_edge = cw as f32 - 36.0;
        hero.draw_text_fast(
            fonts,
            score_caption,
            right_edge,
            36.0,
            &TextStyle::new(14.0, Color::from_hex(0x4E5A6C))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::RightCenter),
        );

        let score_str = format_thousands(hero_score);
        let score_col = if is_endless {
            Color::from_hex(0x8D1B34)
        } else {
            Color::from_hex(0x162238)
        };
        let sstyle = TextStyle::new(50.0, score_col)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter);
        let sw = fonts.measure_fast(&score_str, &sstyle).width;
        hero.draw_text_fast(fonts, &score_str, right_edge, 98.0, &sstyle);

        // 紧贴巨幅总分左侧：超大官方海墟双锚评级印章（80×80px）
        if let Some(rank_str) = data.best_rank() {
            let seal_x = (right_edge - sw - 88.0).max(796.0);
            draw_official_slash_rank(&mut hero, fonts, rank_str, seal_x, 98.0, 80);
        }

        if hero_max > 0 {
            let target_num = format!("/ {}", format_thousands(hero_max));
            let ustyle = TextStyle::new(13.0, Color::from_hex(0x636F82))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::RightCenter);
            let uw = fonts.measure_fast("满奖目标", &ustyle).width;
            hero.draw_text_fast(fonts, "满奖目标", right_edge, 150.0, &ustyle);
            hero.draw_text_fast(
                fonts,
                &target_num,
                right_edge - uw - 7.0,
                149.0,
                &TextStyle::new(16.5, Color::from_hex(0x3B4659))
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::SemiBold)
                    .anchor(TextAnchor::RightCenter),
            );
        }

        hero.round_corners(Radius::uniform(20.0));
        canvas.paste(
            &hero.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    canvas.stroke_rounded_rect(rect, Radius::uniform(20.0), Stroke::new(1.25, border_col));
}

fn build_hero_metrics(data: &SlashCardData) -> [(&'static str, String, &'static str, Color); 3] {
    let blue = Color::from_hex(0x2B55A8);
    let crimson = Color::from_hex(0xB42946);
    let gold = Color::from_hex(0xC48A20);

    match data.filter {
        SlashFilter::Regeneration => [
            ("海隙得分", format_thousands(data.sea_all_score), "分", blue),
            (
                "无尽湍渊",
                format_thousands(data.endless_all_score),
                "分",
                crimson,
            ),
            (
                "通关层数",
                format!(
                    "{} / {}",
                    data.cleared_floor_count(),
                    data.total_selected_floors()
                ),
                "层",
                gold,
            ),
        ],
        SlashFilter::Floor(12) => {
            let h1 = data
                .endless_floor
                .as_ref()
                .and_then(|f| f.halves.first())
                .and_then(|h| h.score)
                .unwrap_or(0);
            let h2 = data
                .endless_floor
                .as_ref()
                .and_then(|f| f.halves.get(1))
                .and_then(|h| h.score)
                .unwrap_or(0);
            [
                ("上半场得分", format_thousands(h1), "分", crimson),
                ("下半场得分", format_thousands(h2), "分", blue),
                (
                    "满奖目标",
                    format_thousands(data.endless_max_score.max(4500)),
                    "分",
                    gold,
                ),
            ]
        }
        SlashFilter::Floor(_) => {
            let f = data.cleared_floors.first();
            let h1 = f
                .and_then(|x| x.halves.first())
                .and_then(|h| h.score)
                .unwrap_or(0);
            let h2 = f
                .and_then(|x| x.halves.get(1))
                .and_then(|h| h.score)
                .unwrap_or(0);
            [
                ("上半场得分", format_thousands(h1), "分", blue),
                ("下半场得分", format_thousands(h2), "分", crimson),
                (
                    "本层总分",
                    format_thousands(f.map(|x| x.score).unwrap_or(0)),
                    "分",
                    gold,
                ),
            ]
        }
    }
}

/// `ww无尽`（第 12 层无尽湍渊）专属大展柜舞台（`1272×492px`）：
/// - 顶部 `92px` 官方绯红幽灵巨舰实景冠栏（`stage_endless_header.png` + 绯红无限徽标 + 76px 官方 `SSS` 双锚印章）
/// - 上下半场得分占比可视化进度带
/// - 左右并排两大展柜（各含 **3 张 `174×174` 超大正方圆角角色肖像卡** + 通栏官方信物展台与绯红双锚水印）
fn draw_endless_dedicated_stage(
    canvas: &mut Canvas,
    fonts: &FontBook,
    floor: &SlashFloorView,
    rect: Rect,
) {
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.5, rect.y + 6.0, rect.width, rect.height),
        Radius::uniform(22.0),
        Color::rgba(74, 16, 28, 32),
    );

    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    if let Ok(mut card) = Canvas::new(cw, ch, Color::WHITE) {
        let local = Rect::new(0.0, 0.0, cw as f32, ch as f32);
        let bg = LinearGradient::vertical(0.0, ch as f32, Color::WHITE, Color::from_hex(0xFAF8F9));
        card.fill_linear_gradient(local, Radius::ZERO, &bg);

        // 1. 顶部 92px 官方绯红巨舰实景冠栏
        let head_h = 92u32;
        if let Ok(mut head) = Canvas::new(cw, head_h, Color::from_hex(0x282A30)) {
            if let Some(art) = art_stage_header(true)
                && let Ok(resized) =
                    art.resize_fit(cw, head_h, FitMode::Cover, ResizeFilter::Lanczos3)
            {
                let ox = (cw as i32 - resized.width() as i32) / 2;
                let oy = (head_h as i32 - resized.height() as i32) / 2;
                head.paste(&resized, ox, oy);
            }
            let veil_svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {cw} {head_h}" width="{cw}" height="{head_h}">
  <defs>
    <linearGradient id="ehv" x1="0%" y1="0%" x2="100%" y2="0%">
      <stop offset="0%" stop-color="#14161D" stop-opacity="0.30"/>
      <stop offset="55%" stop-color="#14161D" stop-opacity="0.06"/>
      <stop offset="100%" stop-color="#140A0E" stop-opacity="0.48"/>
    </linearGradient>
  </defs>
  <rect width="{cw}" height="{head_h}" fill="url(#ehv)"/>
  <line x1="0" y1="{yb}" x2="{cw}" y2="{yb}" stroke="#E26478" stroke-opacity="0.65" stroke-width="1.6"/>
</svg>"##,
                yb = head_h as f32 - 0.8,
            );
            if let Ok(svg) = SvgIcon::from_viewbox_padded(veil_svg.as_bytes(), cw, head_h, 0.0) {
                head.paste_svg(&svg, 0, 0);
            }

            let cy = head_h as f32 * 0.5;
            let mut x: f32 = 28.0;
            if let Some(inf) = icon_endless_infinity()
                && let Ok(resized) =
                    inf.resize_fit(46, 46, FitMode::Contain, ResizeFilter::Lanczos3)
            {
                head.paste(
                    &resized,
                    x.round() as i32,
                    (cy - resized.height() as f32 * 0.5).round() as i32,
                );
                x += resized.width() as f32 + 14.0;
            }
            let pw = draw_floor_pill(
                &mut head,
                fonts,
                floor.challenge_id,
                x,
                cy,
                28.0,
                Color::rgba(182, 40, 68, 215),
                Color::rgba(255, 198, 208, 175),
                Color::WHITE,
            );
            x += pw + 14.0;
            head.draw_text_fast(
                fonts,
                &format!("{} · 双半场阵容实录", floor.challenge_name),
                x,
                cy - 0.5,
                &TextStyle::new(26.0, Color::WHITE)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::LeftCenter),
            );

            // 右侧：官方超大双锚 SSS 评级印章 + 38px 鎏金总分
            let right_x = cw as f32 - 26.0;
            let score_str = format_thousands(floor.score);
            let total_w = draw_num_then_unit_right(
                &mut head,
                fonts,
                &score_str,
                "分",
                right_x,
                cy,
                38.0,
                15.0,
                Color::from_hex(0xFFF1C6),
                Color::from_hex(0xE8D4D8),
            );
            if let Some(rank_str) = floor.rank.as_deref() {
                let seal_x = right_x - total_w - 82.0;
                draw_official_slash_rank(&mut head, fonts, rank_str, seal_x, cy, 74);
            }
            card.paste(&head.into_image(), 0, 0);
        }

        // 2. 上下半场得分贡献占比条（y = 104..136）
        let h1_score = floor.halves.first().and_then(|h| h.score).unwrap_or(0);
        let h2_score = floor.halves.get(1).and_then(|h| h.score).unwrap_or(0);
        let sum_h = (h1_score + h2_score).max(1);
        let r1 = h1_score as f32 / sum_h as f32;
        let r2 = 1.0 - r1;

        let strip_x = 20.0;
        let strip_w = cw as f32 - 40.0;
        let bar_y = 112.0;
        let p1_pct = format!("{:.1}%", r1 * 100.0);
        let p2_pct = format!("{:.1}%", r2 * 100.0);
        card.draw_text_fast(
            fonts,
            "上半场占比",
            strip_x,
            bar_y + 4.0,
            &TextStyle::new(13.0, Color::from_hex(0x9C243E))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );
        card.draw_text_fast(
            fonts,
            &p1_pct,
            strip_x + 74.0,
            bar_y + 3.5,
            &TextStyle::new(15.0, Color::from_hex(0x9C243E))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        card.draw_text_fast(
            fonts,
            "下半场占比",
            strip_x + strip_w,
            bar_y + 4.0,
            &TextStyle::new(13.0, Color::from_hex(0x2B55A8))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::RightCenter),
        );
        card.draw_text_fast(
            fonts,
            &p2_pct,
            strip_x + strip_w - 74.0,
            bar_y + 3.5,
            &TextStyle::new(15.0, Color::from_hex(0x2B55A8))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter),
        );

        let track_x = strip_x + 132.0;
        let track_w = strip_w - 264.0;
        let track = Rect::new(track_x, bar_y, track_w, 8.0);
        card.fill_rounded_rect(track, Radius::uniform(4.0), Color::from_hex(0xE6E9F0));
        let split_w = (track_w * r1).clamp(16.0, track_w - 16.0);
        let g_left = LinearGradient::horizontal(
            track.x,
            track.x + split_w,
            Color::from_hex(0xC43050),
            Color::from_hex(0xE26A7E),
        );
        card.fill_linear_gradient(
            Rect::new(track.x, track.y, split_w - 2.0, track.height),
            Radius::uniform(4.0),
            &g_left,
        );
        let g_right = LinearGradient::horizontal(
            track.x + split_w + 2.0,
            track.right(),
            Color::from_hex(0x5280D4),
            Color::from_hex(0x2B55A8),
        );
        card.fill_linear_gradient(
            Rect::new(
                track.x + split_w + 2.0,
                track.y,
                track_w - split_w - 2.0,
                track.height,
            ),
            Radius::uniform(4.0),
            &g_right,
        );

        // 3. 左右两大独立展柜（各 608×342px，内含 3 张 174×174 收藏级正方角色肖像 + 通栏官方信物展台）
        let pane_y = 136.0;
        let pane_h = ch as f32 - pane_y - 16.0;
        let pane_w = (cw as f32 - 40.0 - 16.0) * 0.5;
        draw_endless_large_half(
            &mut card,
            fonts,
            1,
            floor.halves.first(),
            Rect::new(20.0, pane_y, pane_w, pane_h),
        );
        draw_endless_large_half(
            &mut card,
            fonts,
            2,
            floor.halves.get(1),
            Rect::new(20.0 + pane_w + 16.0, pane_y, pane_w, pane_h),
        );

        card.round_corners(Radius::uniform(22.0));
        canvas.paste(
            &card.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(22.0),
        Stroke::new(1.3, Color::rgba(180, 41, 70, 108)),
    );
}

/// `ww无尽` 专属大半场展柜（`608×340px`）：3 张 `174×174` 正方圆角角色立绘 + 通栏 `572×94` 官方信物展台。
fn draw_endless_large_half(
    canvas: &mut Canvas,
    fonts: &FontBook,
    half_num: usize,
    half: Option<&SlashHalfView>,
    rect: Rect,
) {
    let is_first = half_num == 1;
    let accent = if is_first {
        Color::from_hex(0xB42946)
    } else {
        Color::from_hex(0x2B55A8)
    };
    canvas.fill_rounded_rect(rect, Radius::uniform(16.0), Color::from_hex(0xF6F7F9));
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(16.0),
        Stroke::new(1.0, Color::rgba(28, 36, 52, 26)),
    );

    let pad = 16.0;
    let top_cy = rect.y + 24.0;
    let label = if is_first {
        "上半场 · 第一阵容"
    } else {
        "下半场 · 第二阵容"
    };
    let lstyle = TextStyle::new(13.5, Color::WHITE)
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::Center);
    let lw = fonts.measure_fast(label, &lstyle).width + 22.0;
    let lrect = Rect::new(rect.x + pad, top_cy - 12.5, lw, 25.0);
    canvas.fill_rounded_rect(lrect, Radius::uniform(12.5), accent);
    canvas.draw_text_fast(fonts, label, lrect.x + lw * 0.5, top_cy, &lstyle);

    let Some(half) = half else {
        canvas.draw_text_fast(
            fonts,
            "本半场暂无出战记录",
            rect.x + rect.width * 0.5,
            rect.y + rect.height * 0.54,
            &TextStyle::new(15.0, Color::from_hex(0x8892A0))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
        return;
    };

    if let Some(hscore) = half.score {
        draw_num_then_unit_right(
            canvas,
            fonts,
            &format_thousands(hscore),
            "分",
            rect.right() - pad,
            top_cy,
            28.0,
            14.0,
            Color::from_hex(0x161D2A),
            Color::from_hex(0x6E7888),
        );
    }

    // 3 张 160×160 大尺寸 1:1 正方圆角角色卡（间距自适应，严丝合缝）
    let inner_w = rect.width - pad * 2.0;
    let tile_d = 160.0;
    let tile_gap = ((inner_w - tile_d * 3.0) * 0.5).max(10.0);
    let row_y = rect.y + 46.0;
    for idx in 0..3 {
        let tx = rect.x + pad + idx as f32 * (tile_d + tile_gap);
        let trect = Rect::new(tx, row_y, tile_d, tile_d);
        if let Some(role) = half.roles.get(idx) {
            draw_square_role_tile(canvas, fonts, role, trect, true);
        } else {
            canvas.fill_rounded_rect(trect, Radius::uniform(16.0), Color::WHITE);
            canvas.stroke_rounded_rect(
                trect,
                Radius::uniform(16.0),
                Stroke::new(1.0, Color::rgba(28, 36, 52, 24)),
            );
        }
    }

    // 底部通栏官方信物展台 + 淡雅双锚印章装饰
    let buff_rect = Rect::new(rect.x + pad, row_y + tile_d + 14.0, inner_w, 86.0);
    draw_buff_pedestal(canvas, fonts, half, buff_rect, true);
}

/// 分区章节眉。
fn draw_section_header(
    canvas: &mut Canvas,
    fonts: &FontBook,
    y: f32,
    title: &str,
    pill_text: &str,
    right_hint: Option<&str>,
    accent: Color,
) {
    let cy = y + 17.0;
    draw_diamond(canvas, MARGIN_X + 7.0, cy, 4.6, accent);
    let tstyle = TextStyle::new(22.0, Color::from_hex(0x161D2A))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, title, MARGIN_X + 20.0, cy, &tstyle);
    let tw = fonts.measure_fast(title, &tstyle).width;

    let pstyle = TextStyle::new(13.0, accent)
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::Center);
    let pw = fonts.measure_fast(pill_text, &pstyle).width + 20.0;
    let prect = Rect::new(MARGIN_X + 20.0 + tw + 12.0, cy - 12.0, pw, 24.0);
    canvas.fill_rounded_rect(prect, Radius::uniform(12.0), accent.with_opacity(0.10));
    canvas.stroke_rounded_rect(
        prect,
        Radius::uniform(12.0),
        Stroke::new(0.85, accent.with_opacity(0.30)),
    );
    canvas.draw_text_fast(fonts, pill_text, prect.x + pw * 0.5, cy, &pstyle);

    if let Some(hint) = right_hint {
        canvas.draw_text_fast(
            fonts,
            hint,
            MARGIN_X + CONTENT_W,
            cy + 0.5,
            &TextStyle::new(13.0, Color::from_hex(0x6D7787))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::RightCenter),
        );
    }
}

/// 未挑战「无尽湍渊」官方绯红巨舰实景横幅（`1272×84px`，使用 `stage_endless_header.png` + `icon_endless_inf.png`）。
fn draw_empty_endless_ribbon(
    canvas: &mut Canvas,
    fonts: &FontBook,
    floor: &SlashFloorView,
    max_score: u64,
    rect: Rect,
) {
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.5, rect.y + 5.0, rect.width, rect.height),
        Radius::uniform(18.0),
        Color::rgba(74, 16, 28, 34),
    );

    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    if let Ok(mut bar) = Canvas::new(cw, ch, Color::from_hex(0x282A30)) {
        if let Some(art) = art_stage_header(true)
            && let Ok(resized) = art.resize_fit(cw, ch, FitMode::Cover, ResizeFilter::Lanczos3)
        {
            let ox = (cw as i32 - resized.width() as i32) / 2;
            let oy = (ch as i32 - resized.height() as i32) / 2;
            bar.paste(&resized, ox, oy);
        }

        let veil_svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {cw} {ch}" width="{cw}" height="{ch}">
  <defs>
    <linearGradient id="ev" x1="0%" y1="0%" x2="100%" y2="0%">
      <stop offset="0%" stop-color="#14161D" stop-opacity="0.28"/>
      <stop offset="56%" stop-color="#14161D" stop-opacity="0.10"/>
      <stop offset="100%" stop-color="#140A0E" stop-opacity="0.54"/>
    </linearGradient>
  </defs>
  <rect width="{cw}" height="{ch}" fill="url(#ev)"/>
</svg>"##
        );
        if let Ok(svg) = SvgIcon::from_viewbox_padded(veil_svg.as_bytes(), cw, ch, 0.0) {
            bar.paste_svg(&svg, 0, 0);
        }

        let cy = ch as f32 * 0.5;
        let mut x: f32 = 28.0;
        if let Some(inf) = icon_endless_infinity()
            && let Ok(resized) = inf.resize_fit(42, 42, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            bar.paste(
                &resized,
                x.round() as i32,
                (cy - resized.height() as f32 * 0.5).round() as i32,
            );
            x += resized.width() as f32 + 14.0;
        }
        let pw = draw_floor_pill(
            &mut bar,
            fonts,
            floor.challenge_id,
            x,
            cy,
            27.0,
            Color::rgba(182, 40, 68, 210),
            Color::rgba(255, 198, 208, 175),
            Color::WHITE,
        );
        x += pw + 14.0;

        let tstyle = TextStyle::new(23.5, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        bar.draw_text_fast(fonts, &floor.challenge_name, x, cy - 0.5, &tstyle);
        let tw = fonts.measure_fast(&floor.challenge_name, &tstyle).width;

        bar.draw_text_fast(
            fonts,
            "本期尚未开启冲榜 · 通关海隙前置层后解锁高分挑战",
            x + tw + 18.0,
            cy + 0.5,
            &TextStyle::new(14.0, Color::from_hex(0xE0D4D8))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );

        let tag_rect = Rect::new(cw as f32 - 96.0, cy - 13.5, 72.0, 27.0);
        bar.fill_rounded_rect(
            tag_rect,
            Radius::uniform(13.5),
            Color::rgba(255, 255, 255, 28),
        );
        bar.stroke_rounded_rect(
            tag_rect,
            Radius::uniform(13.5),
            Stroke::new(0.95, Color::rgba(255, 210, 216, 155)),
        );
        bar.draw_text_fast(
            fonts,
            "待挑战",
            tag_rect.x + 36.0,
            cy,
            &TextStyle::new(13.0, Color::from_hex(0xFFE6EA))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::Center),
        );

        let goal_num = format!("0 / {}", format_thousands(max_score));
        draw_num_then_unit_right(
            &mut bar,
            fonts,
            &goal_num,
            "分",
            tag_rect.x - 16.0,
            cy,
            21.0,
            13.5,
            Color::from_hex(0xFFF0C6),
            Color::from_hex(0xE0D2D6),
        );

        bar.round_corners(Radius::uniform(18.0));
        canvas.paste(
            &bar.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(18.0),
        Stroke::new(1.25, Color::rgba(182, 44, 72, 130)),
    );
}

/// 双栏杂志画报层卡（`626×376px`）：
/// 顶部 `78px` 嵌用官方 `stage_sea_header.png`（哑光深灰左段 → 幽蓝海浪与幽灵船首右段）+ 官方海墟双锚评级印章（`62px`）；
/// 卡身纯净白瓷 + 浅银灰微底上下叠排「上半场 / 下半场」。
fn draw_magazine_floor_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    floor: &SlashFloorView,
    rect: Rect,
) {
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.5, rect.y + 5.0, rect.width, rect.height),
        Radius::uniform(20.0),
        Color::rgba(20, 26, 40, 22),
    );

    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    if let Ok(mut card) = Canvas::new(cw, ch, Color::WHITE) {
        let local = Rect::new(0.0, 0.0, cw as f32, ch as f32);
        let body_bg =
            LinearGradient::vertical(0.0, ch as f32, Color::WHITE, Color::from_hex(0xFAFBFD));
        card.fill_linear_gradient(local, Radius::ZERO, &body_bg);

        // 1. 顶部 76px 官方关卡实景冠栏（`stage_sea_header.png` / `stage_endless_header.png`）
        let head_h = 76u32;
        if let Ok(mut head) = Canvas::new(cw, head_h, Color::from_hex(0x282B32)) {
            if let Some(art) = art_stage_header(floor.is_endless) {
                // 为 626px 宽度裁切保留左端哑光骨架 + 右端标志性幽蓝船首波浪，呈现绝佳构图
                if let Ok(resized) =
                    art.resize_fit(cw, head_h, FitMode::Cover, ResizeFilter::Lanczos3)
                {
                    let ox = (cw as i32 - resized.width() as i32).min(0);
                    let oy = (head_h as i32 - resized.height() as i32) / 2;
                    head.paste(&resized, ox, oy);
                }
            }

            let rim_hex = if floor.is_endless {
                "#DF5E74"
            } else {
                "#5D8BE2"
            };
            let veil_svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {cw} {head_h}" width="{cw}" height="{head_h}">
  <defs>
    <linearGradient id="fv" x1="0%" y1="0%" x2="100%" y2="0%">
      <stop offset="0%" stop-color="#141720" stop-opacity="0.34"/>
      <stop offset="56%" stop-color="#141720" stop-opacity="0.10"/>
      <stop offset="100%" stop-color="#0E1220" stop-opacity="0.52"/>
    </linearGradient>
  </defs>
  <rect width="{cw}" height="{head_h}" fill="url(#fv)"/>
  <line x1="0" y1="{yb}" x2="{cw}" y2="{yb}" stroke="{rim_hex}" stroke-opacity="0.55" stroke-width="1.4"/>
</svg>"##,
                yb = head_h as f32 - 0.7,
            );
            if let Ok(svg) = SvgIcon::from_viewbox_padded(veil_svg.as_bytes(), cw, head_h, 0.0) {
                head.paste_svg(&svg, 0, 0);
            }

            let cy = head_h as f32 * 0.5;
            let (pill_bg, pill_bd) = if floor.is_endless {
                (
                    Color::rgba(182, 40, 68, 210),
                    Color::rgba(255, 196, 206, 170),
                )
            } else {
                (
                    Color::rgba(43, 85, 168, 210),
                    Color::rgba(182, 208, 255, 175),
                )
            };
            let pw = draw_floor_pill(
                &mut head,
                fonts,
                floor.challenge_id,
                18.0,
                cy,
                27.0,
                pill_bg,
                pill_bd,
                Color::WHITE,
            );

            let name_x = 18.0 + pw + 14.0;
            head.draw_text_fast(
                fonts,
                &floor.challenge_name,
                name_x,
                cy - 0.5,
                &TextStyle::new(25.5, Color::WHITE)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::LeftCenter),
            );

            // 右侧：官方海墟双锚评级印章（64px）+ 鎏金大总分
            let right_x = cw as f32 - 18.0;
            let score_str = format_thousands(floor.score);
            let total_w = draw_num_then_unit_right(
                &mut head,
                fonts,
                &score_str,
                "分",
                right_x,
                cy,
                34.0,
                14.0,
                Color::from_hex(0xFFF0C6),
                Color::from_hex(0xD4DCE8),
            );
            if let Some(rank_str) = floor.rank.as_deref() {
                let seal_x = right_x - total_w - 68.0;
                draw_official_slash_rank(&mut head, fonts, rank_str, seal_x, cy, 62);
            }

            card.paste(&head.into_image(), 0, 0);
        }

        // 2. 上半场 & 下半场展区（纯净建筑银灰微底 `#F5F6F8`）
        let head_f = head_h as f32;
        draw_stacked_half_band(
            &mut card,
            fonts,
            1,
            floor.halves.first(),
            Rect::new(14.0, head_f + 10.0, cw as f32 - 28.0, 132.0),
        );
        draw_stacked_half_band(
            &mut card,
            fonts,
            2,
            floor.halves.get(1),
            Rect::new(14.0, head_f + 150.0, cw as f32 - 28.0, 132.0),
        );

        card.round_corners(Radius::uniform(20.0));
        canvas.paste(
            &card.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(20.0),
        Stroke::new(1.15, Color::rgba(40, 56, 86, 46)),
    );
}

/// 全宽焦点主展台（`1272×244px`）：用于 `ww海墟` 顶部已通关「无尽湍渊」或奇数层首层置顶。
fn draw_featured_floor_spread(
    canvas: &mut Canvas,
    fonts: &FontBook,
    floor: &SlashFloorView,
    rect: Rect,
) {
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.5, rect.y + 6.0, rect.width, rect.height),
        Radius::uniform(20.0),
        if floor.is_endless {
            Color::rgba(74, 16, 28, 30)
        } else {
            Color::rgba(20, 32, 58, 26)
        },
    );

    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    if let Ok(mut card) = Canvas::new(cw, ch, Color::WHITE) {
        let local = Rect::new(0.0, 0.0, cw as f32, ch as f32);
        let body_bg =
            LinearGradient::vertical(0.0, ch as f32, Color::WHITE, Color::from_hex(0xFAFBFD));
        card.fill_linear_gradient(local, Radius::ZERO, &body_bg);

        let head_h = 84u32;
        if let Ok(mut head) = Canvas::new(cw, head_h, Color::from_hex(0x282B32)) {
            if let Some(art) = art_stage_header(floor.is_endless)
                && let Ok(resized) =
                    art.resize_fit(cw, head_h, FitMode::Cover, ResizeFilter::Lanczos3)
            {
                let ox = (cw as i32 - resized.width() as i32) / 2;
                let oy = (head_h as i32 - resized.height() as i32) / 2;
                head.paste(&resized, ox, oy);
            }

            let rim_hex = if floor.is_endless {
                "#DF5E74"
            } else {
                "#5D8BE2"
            };
            let veil_svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {cw} {head_h}" width="{cw}" height="{head_h}">
  <defs>
    <linearGradient id="spv" x1="0%" y1="0%" x2="100%" y2="0%">
      <stop offset="0%" stop-color="#141720" stop-opacity="0.30"/>
      <stop offset="55%" stop-color="#141720" stop-opacity="0.06"/>
      <stop offset="100%" stop-color="#0E1220" stop-opacity="0.48"/>
    </linearGradient>
  </defs>
  <rect width="{cw}" height="{head_h}" fill="url(#spv)"/>
  <line x1="0" y1="{yb}" x2="{cw}" y2="{yb}" stroke="{rim_hex}" stroke-opacity="0.62" stroke-width="1.5"/>
</svg>"##,
                yb = head_h as f32 - 0.75,
            );
            if let Ok(svg) = SvgIcon::from_viewbox_padded(veil_svg.as_bytes(), cw, head_h, 0.0) {
                head.paste_svg(&svg, 0, 0);
            }

            let cy = head_h as f32 * 0.5;
            let mut x: f32 = 26.0;
            if floor.is_endless
                && let Some(inf) = icon_endless_infinity()
                && let Ok(resized) =
                    inf.resize_fit(42, 42, FitMode::Contain, ResizeFilter::Lanczos3)
            {
                head.paste(
                    &resized,
                    x.round() as i32,
                    (cy - resized.height() as f32 * 0.5).round() as i32,
                );
                x += resized.width() as f32 + 12.0;
            }
            let (pill_bg, pill_bd) = if floor.is_endless {
                (
                    Color::rgba(182, 40, 68, 215),
                    Color::rgba(255, 198, 208, 175),
                )
            } else {
                (
                    Color::rgba(43, 85, 168, 215),
                    Color::rgba(182, 208, 255, 175),
                )
            };
            let pw = draw_floor_pill(
                &mut head,
                fonts,
                floor.challenge_id,
                x,
                cy,
                28.0,
                pill_bg,
                pill_bd,
                Color::WHITE,
            );
            x += pw + 14.0;
            head.draw_text_fast(
                fonts,
                &floor.challenge_name,
                x,
                cy - 0.5,
                &TextStyle::new(26.5, Color::WHITE)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::LeftCenter),
            );

            let right_x = cw as f32 - 24.0;
            let score_str = format_thousands(floor.score);
            let total_w = draw_num_then_unit_right(
                &mut head,
                fonts,
                &score_str,
                "分",
                right_x,
                cy,
                36.0,
                14.5,
                Color::from_hex(0xFFF0C6),
                Color::from_hex(0xDCE2EE),
            );
            if let Some(rank_str) = floor.rank.as_deref() {
                let seal_x = right_x - total_w - 76.0;
                draw_official_slash_rank(&mut head, fonts, rank_str, seal_x, cy, 68);
            }
            card.paste(&head.into_image(), 0, 0);
        }

        let head_f = head_h as f32;
        let half_w = (cw as f32 - 42.0) * 0.5;
        let half_y = head_f + 12.0;
        let half_h = ch as f32 - head_f - 24.0;
        draw_stacked_half_band(
            &mut card,
            fonts,
            1,
            floor.halves.first(),
            Rect::new(14.0, half_y, half_w, half_h),
        );
        draw_stacked_half_band(
            &mut card,
            fonts,
            2,
            floor.halves.get(1),
            Rect::new(14.0 + half_w + 14.0, half_y, half_w, half_h),
        );

        card.round_corners(Radius::uniform(20.0));
        canvas.paste(
            &card.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(20.0),
        Stroke::new(
            1.25,
            if floor.is_endless {
                Color::rgba(182, 44, 72, 118)
            } else {
                Color::rgba(43, 85, 168, 72)
            },
        ),
    );
}

/// 单个半场微底展区（纯净建筑银白 `#F5F6F8` + 炭黑/素白双态半场徽章 + 3 张正方圆角立绘 + 聚光信物展台）。
fn draw_stacked_half_band(
    canvas: &mut Canvas,
    fonts: &FontBook,
    half_num: usize,
    half: Option<&SlashHalfView>,
    rect: Rect,
) {
    let is_first = half_num == 1;

    canvas.fill_rounded_rect(rect, Radius::uniform(15.0), Color::from_hex(0xF5F6F8));
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(15.0),
        Stroke::new(0.95, Color::rgba(28, 38, 56, 26)),
    );

    let pad_x = 12.0;
    let top_cy = rect.y + 18.0;

    let (h_label, h_fg, h_pill_bg, h_pill_bd) = if is_first {
        (
            "上半场",
            Color::WHITE,
            Color::from_hex(0x232C3D),
            Color::rgba(43, 85, 168, 95),
        )
    } else {
        (
            "下半场",
            Color::from_hex(0x2C3A52),
            Color::WHITE,
            Color::rgba(43, 85, 168, 95),
        )
    };
    let lstyle = TextStyle::new(12.0, h_fg)
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::Center);
    let lw = fonts.measure_fast(h_label, &lstyle).width + 18.0;
    let lrect = Rect::new(rect.x + pad_x, top_cy - 10.0, lw, 20.0);
    canvas.fill_rounded_rect(lrect, Radius::uniform(10.0), h_pill_bg);
    canvas.stroke_rounded_rect(lrect, Radius::uniform(10.0), Stroke::new(0.9, h_pill_bd));
    canvas.draw_text_fast(fonts, h_label, lrect.x + lw * 0.5, top_cy, &lstyle);

    let Some(half) = half else {
        canvas.draw_text_fast(
            fonts,
            "本半场暂无出战记录",
            rect.x + rect.width * 0.5,
            rect.y + rect.height * 0.58,
            &TextStyle::new(13.5, Color::from_hex(0x8892A0))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
        return;
    };

    if let Some(hscore) = half.score {
        let sx = rect.right() - pad_x;
        draw_num_then_unit_right(
            canvas,
            fonts,
            &format_thousands(hscore),
            "分",
            sx,
            top_cy,
            21.5,
            12.5,
            Color::from_hex(0x161D2A),
            Color::from_hex(0x768090),
        );
    }

    let inner_w = rect.width - pad_x * 2.0;
    let tile_d = 90.0;
    let tile_gap = 8.0;
    let row_y = rect.bottom() - tile_d - 8.0;
    let row_x = rect.x + pad_x;

    for idx in 0..3 {
        let tx = row_x + idx as f32 * (tile_d + tile_gap);
        let trect = Rect::new(tx, row_y, tile_d, tile_d);
        if let Some(role) = half.roles.get(idx) {
            draw_square_role_tile(canvas, fonts, role, trect, false);
        } else {
            canvas.fill_rounded_rect(
                trect,
                Radius::uniform(15.0),
                Color::rgba(255, 255, 255, 190),
            );
            canvas.stroke_rounded_rect(
                trect,
                Radius::uniform(15.0),
                Stroke::new(1.0, Color::rgba(28, 38, 56, 26)),
            );
            canvas.draw_text_fast(
                fonts,
                "—",
                trect.x + tile_d * 0.5,
                trect.y + tile_d * 0.5,
                &TextStyle::new(16.0, Color::from_hex(0xAEB6C4))
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::Center),
            );
        }
    }

    let roles_total_w = 3.0 * tile_d + 2.0 * tile_gap;
    let buff_x = row_x + roles_total_w + 10.0;
    let buff_w = (inner_w - roles_total_w - 10.0).max(180.0);
    draw_buff_pedestal(
        canvas,
        fonts,
        half,
        Rect::new(buff_x, row_y, buff_w, tile_d),
        false,
    );
}

/// 1:1 正方圆角角色立绘卡（常规 `96×96` / 无尽专属 `176×176`）。
fn draw_square_role_tile(
    canvas: &mut Canvas,
    fonts: &FontBook,
    role: &SlashRoleSlot,
    rect: Rect,
    large: bool,
) {
    let tw = rect.width.round() as u32;
    let th = rect.height.round() as u32;
    let radius = if large { 18.0 } else { 15.0 };
    let (bg_top, bg_bot, border, glow_hex) = if role.star_level >= 5 {
        (
            Color::from_hex(0xFFFDF8),
            Color::from_hex(0xF0E6D0),
            Color::rgba(202, 170, 102, 185),
            "#F5D178",
        )
    } else {
        (
            Color::from_hex(0xFAF8FF),
            Color::from_hex(0xE6DDF4),
            Color::rgba(160, 136, 206, 175),
            "#BCA0F0",
        )
    };

    if let Ok(mut tile) = Canvas::new(tw, th, bg_top) {
        let local = Rect::new(0.0, 0.0, tw as f32, th as f32);
        let grad = LinearGradient::vertical(0.0, th as f32, bg_top, bg_bot);
        tile.fill_linear_gradient(local, Radius::ZERO, &grad);

        let halo_svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {tw} {th}" width="{tw}" height="{th}">
  <defs>
    <radialGradient id="rg" cx="50%" cy="38%" r="54%">
      <stop offset="0%" stop-color="{glow_hex}" stop-opacity="0.32"/>
      <stop offset="100%" stop-color="{glow_hex}" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect width="{tw}" height="{th}" fill="url(#rg)"/>
</svg>"##
        );
        if let Ok(svg) = SvgIcon::from_viewbox_padded(halo_svg.as_bytes(), tw, th, 0.0) {
            tile.paste_svg(&svg, 0, 0);
        }

        let plate_h = if large { 32.0 } else { 22.0 };
        let art_h = (th as f32 - plate_h + 8.0).round() as u32;
        if let Some(portrait) = &role.portrait {
            if let Ok(resized) = portrait.resize_fit(
                tw.saturating_sub(2),
                art_h,
                FitMode::Cover,
                ResizeFilter::Lanczos3,
            ) {
                tile.paste(&resized, (tw as i32 - resized.width() as i32) / 2, 0);
            }
        } else {
            let initial: String = role.name.chars().take(1).collect();
            tile.draw_text_fast(
                fonts,
                &initial,
                tw as f32 * 0.5,
                (th as f32 - plate_h) * 0.5,
                &TextStyle::new(if large { 44.0 } else { 28.0 }, Color::from_hex(0x6D788E))
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }

        let plate_y = th as f32 - plate_h;
        let pgrad = LinearGradient::vertical(
            plate_y,
            th as f32,
            Color::rgba(18, 22, 32, 232),
            Color::rgba(12, 16, 24, 248),
        );
        tile.fill_linear_gradient(
            Rect::new(0.0, plate_y, tw as f32, plate_h),
            Radius::ZERO,
            &pgrad,
        );
        tile.stroke_line(
            Point::new(0.0, plate_y),
            Point::new(tw as f32, plate_y),
            Stroke::new(0.8, border.with_opacity(0.62)),
        );
        tile.draw_text_fast(
            fonts,
            &role.name,
            tw as f32 * 0.5,
            plate_y + plate_h * 0.5,
            &TextStyle::new(if large { 16.5 } else { 13.0 }, Color::from_hex(0xF6F7FA))
                .weight(FontWeight::SemiBold)
                .max_width(tw as f32 - 10.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                .anchor(TextAnchor::Center),
        );

        if let Some((badge, chain_tier, is_ascii)) = format_gear_badge(role) {
            let (fg, bg_c, bd_c) = gear_pill_colors(chain_tier);
            let fsize = if large {
                if is_ascii { 14.5 } else { 13.0 }
            } else if is_ascii {
                12.0
            } else {
                11.0
            };
            let bstyle = if is_ascii {
                TextStyle::new(fsize, fg)
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center)
            } else {
                TextStyle::new(fsize, fg)
                    .weight(FontWeight::SemiBold)
                    .anchor(TextAnchor::Center)
            };
            let bw = (fonts.measure_fast(&badge, &bstyle).width + if large { 14.0 } else { 11.0 })
                .max(if large { 38.0 } else { 30.0 });
            let bh = if large { 23.0 } else { 18.5 };
            let margin = if large { 6.0 } else { 4.0 };
            let brect = Rect::new(tw as f32 - bw - margin, margin, bw, bh);
            tile.fill_rounded_rect(brect, Radius::uniform(bh * 0.5), bg_c);
            tile.stroke_rounded_rect(brect, Radius::uniform(bh * 0.5), Stroke::new(0.85, bd_c));
            tile.draw_text_fast(
                fonts,
                &badge,
                brect.x + bw * 0.5,
                brect.y + bh * 0.5,
                &bstyle,
            );
        } else if let Some(lv) = role.level {
            let lv_str = format!("{lv}");
            let bstyle = TextStyle::new(if large { 13.0 } else { 11.0 }, Color::from_hex(0xE8EEF6))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center);
            let bw = (fonts.measure_fast(&lv_str, &bstyle).width + 10.0).max(26.0);
            let bh = if large { 21.0 } else { 17.0 };
            let brect = Rect::new(tw as f32 - bw - 5.0, 5.0, bw, bh);
            tile.fill_rounded_rect(
                brect,
                Radius::uniform(bh * 0.5),
                Color::rgba(16, 22, 32, 200),
            );
            tile.draw_text_fast(
                fonts,
                &lv_str,
                brect.x + bw * 0.5,
                brect.y + bh * 0.5,
                &bstyle,
            );
        }

        tile.round_corners(Radius::uniform(radius));
        canvas.paste(
            &tile.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    canvas.stroke_rounded_rect(rect, Radius::uniform(radius), Stroke::new(1.15, border));
}

/// 官方信物专属展台（常规 `~258×96px` / 无尽通栏 `572×94px`）。
fn draw_buff_pedestal(
    canvas: &mut Canvas,
    fonts: &FontBook,
    half: &SlashHalfView,
    rect: Rect,
    wide: bool,
) {
    let (accent, q_label, glow_hex) = match half.buff_quality.unwrap_or(2) {
        3 => (Color::from_hex(0x6D48AA), "紫色信物", "#C49AFF"),
        4.. => (Color::from_hex(0xB47C18), "金色信物", "#F6D072"),
        _ => (Color::from_hex(0x2B6F9C), "蓝色信物", "#6CD4F0"),
    };

    canvas.fill_rounded_rect(rect, Radius::uniform(14.0), Color::WHITE);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(14.0),
        Stroke::new(1.0, Color::rgba(28, 38, 56, 30)),
    );

    // 宽版无尽展台右侧叠加一枚精致官方绯红双锚印章（低透明度水印点缀）
    if wide
        && let Some(stamp) = icon_anchor_stamp(true)
        && let Ok(resized) = stamp.resize_fit(72, 72, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste_with(
            &resized,
            (rect.right() - resized.width() as f32 - 14.0).round() as i32,
            (rect.y + (rect.height - resized.height() as f32) * 0.5).round() as i32,
            0.22,
            nuono_canvas::BlendMode::SourceOver,
        );
    }

    let box_d = if wide { 70.0 } else { 66.0 };
    let bx = rect.x + 10.0;
    let by = rect.y + (rect.height - box_d) * 0.5;
    let brect = Rect::new(bx, by, box_d, box_d);
    let bgrad = LinearGradient::vertical(
        brect.y,
        brect.bottom(),
        Color::from_hex(0x262E40),
        Color::from_hex(0x141A26),
    );
    canvas.fill_linear_gradient(brect, Radius::uniform(12.0), &bgrad);

    let box_u = box_d.round() as u32;
    let glow_svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {box_u} {box_u}" width="{box_u}" height="{box_u}">
  <defs>
    <radialGradient id="bglow" cx="50%" cy="48%" r="48%">
      <stop offset="0%" stop-color="{glow_hex}" stop-opacity="0.40"/>
      <stop offset="58%" stop-color="{glow_hex}" stop-opacity="0.14"/>
      <stop offset="100%" stop-color="{glow_hex}" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect x="1" y="1" width="{iw}" height="{iw}" rx="11" fill="url(#bglow)"/>
</svg>"##,
        iw = box_u.saturating_sub(2),
    );
    if let Ok(svg) = SvgIcon::from_viewbox_padded(glow_svg.as_bytes(), box_u, box_u, 0.0) {
        canvas.paste_svg(&svg, brect.x.round() as i32, brect.y.round() as i32);
    }
    canvas.stroke_rounded_rect(
        brect,
        Radius::uniform(12.0),
        Stroke::new(1.05, accent.with_opacity(0.72)),
    );

    let icon_dim = if wide { 60 } else { 56 };
    if let Some(icon) = &half.buff_icon
        && let Ok(resized) =
            icon.resize_fit(icon_dim, icon_dim, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(
            &resized,
            (brect.x + (box_d - resized.width() as f32) * 0.5).round() as i32,
            (brect.y + (box_d - resized.height() as f32) * 0.5).round() as i32,
        );
    } else {
        canvas.draw_text_fast(
            fonts,
            "信物",
            brect.x + box_d * 0.5,
            brect.y + box_d * 0.5,
            &TextStyle::new(14.5, accent)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::Center),
        );
    }

    let tx = brect.right() + if wide { 15.0 } else { 11.0 };
    let right_reserve = if wide { 92.0 } else { 10.0 };
    let max_w = (rect.right() - right_reserve - tx).max(106.0);
    let name = half.buff_name.as_deref().unwrap_or("未装备信物");
    let name_size = if wide { 19.5 } else { 16.0 };
    let name_style = TextStyle::new(name_size, Color::from_hex(0x161D2A))
        .weight(FontWeight::Bold)
        .max_width(max_w)
        .overflow(TextOverflow::Ellipsis { max_lines: 2 })
        .anchor(TextAnchor::LeftTop);
    let is_multiline = fonts
        .measure_fast(
            name,
            &TextStyle::new(name_size, Color::from_hex(0x161D2A)).weight(FontWeight::Bold),
        )
        .width
        > max_w;
    let q_y = if is_multiline {
        rect.y + 13.0
    } else {
        rect.y + 21.0
    };
    let name_y = if is_multiline {
        rect.y + 40.0
    } else {
        rect.y + 48.0
    };

    canvas.fill_circle(tx + 4.0, q_y + 9.0, 3.5, accent);
    canvas.draw_text_fast(
        fonts,
        q_label,
        tx + 12.0,
        q_y + 9.0,
        &TextStyle::new(if wide { 13.5 } else { 12.5 }, accent)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(fonts, name, tx, name_y, &name_style);
}

/// 渲染官方冥歌海墟专属双锚评级印章（`rank_sss / ss / s / a / b.png`，绝不与角色面板共用晶钻 S）。
fn draw_official_slash_rank(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rank_str: &str,
    emblem_x: f32,
    cy: f32,
    size: u32,
) {
    if let Some(rank_img) = icon_slash_rank(rank_str)
        && let Ok(resized) =
            rank_img.resize_fit(size, size, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(
            &resized,
            emblem_x.round() as i32,
            (cy - resized.height() as f32 * 0.5).round() as i32,
        );
    } else {
        let rrect = Rect::new(emblem_x, cy - 15.0, 48.0, 30.0);
        canvas.fill_rounded_rect(rrect, Radius::uniform(8.0), Color::from_hex(0xD69D2C));
        canvas.draw_text_fast(
            fonts,
            rank_str,
            rrect.x + 24.0,
            cy,
            &TextStyle::new(16.0, Color::from_hex(0x221706))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }
}

/// 未挑战海域紧凑三列海图砖（`414×76px`）。
fn draw_uncleared_floor_tile(
    canvas: &mut Canvas,
    fonts: &FontBook,
    floor: &SlashFloorView,
    rect: Rect,
) {
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.0, rect.y + 3.0, rect.width, rect.height),
        Radius::uniform(16.0),
        Color::rgba(20, 26, 40, 14),
    );
    canvas.fill_rounded_rect(rect, Radius::uniform(16.0), Color::WHITE);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(16.0),
        Stroke::new(1.05, Color::rgba(43, 85, 168, 56)),
    );

    canvas.fill_rounded_rect(
        Rect::new(rect.x + 10.0, rect.y + 17.0, 4.0, rect.height - 34.0),
        Radius::uniform(2.0),
        Color::from_hex(0x2B55A8),
    );

    let cy = rect.y + rect.height * 0.5;
    let pw = draw_floor_pill(
        canvas,
        fonts,
        floor.challenge_id,
        rect.x + 24.0,
        cy,
        27.0,
        Color::from_hex(0x232C3D),
        Color::rgba(43, 85, 168, 120),
        Color::WHITE,
    );

    let tx = rect.x + 24.0 + pw + 12.0;
    canvas.draw_text_fast(
        fonts,
        &floor.challenge_name,
        tx,
        cy - 9.0,
        &TextStyle::new(18.0, Color::from_hex(0x161D2A))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        &floor.difficulty_name,
        tx,
        cy + 12.0,
        &TextStyle::new(12.5, Color::from_hex(0x7B8494))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    canvas.draw_text_fast(
        fonts,
        "待挑战",
        rect.right() - 16.0,
        cy,
        &TextStyle::new(13.0, Color::from_hex(0x8892A0))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::RightCenter),
    );
}

fn draw_empty_slash(
    canvas: &mut Canvas,
    fonts: &FontBook,
    data: &SlashCardData,
    y: f32,
    height: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, height);
    canvas.fill_rounded_rect(rect, Radius::uniform(22.0), Color::WHITE);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(22.0),
        Stroke::new(1.15, Color::rgba(40, 56, 86, 48)),
    );
    let msg = if data.is_unlock == Some(false) {
        "冥歌海墟暂未解锁"
    } else {
        "当前所选海域暂无冥歌海墟记录"
    };
    canvas.draw_text_fast(
        fonts,
        msg,
        rect.x + rect.width * 0.5,
        rect.y + rect.height * 0.5,
        &TextStyle::new(22.0, Color::from_hex(0x546070))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::Center),
    );
}

/// 严格分字族排版辅助：左对齐绘制「Saira 数值 + MiSans 中文单位」。
#[allow(clippy::too_many_arguments)]
fn draw_num_then_unit_left(
    canvas: &mut Canvas,
    fonts: &FontBook,
    num_text: &str,
    unit_text: &str,
    x: f32,
    cy: f32,
    num_size: f32,
    unit_size: f32,
    num_color: Color,
    unit_color: Color,
) {
    let nstyle = TextStyle::new(num_size, num_color)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, num_text, x, cy, &nstyle);
    if !unit_text.is_empty() {
        let nw = fonts.measure_fast(num_text, &nstyle).width;
        let baseline_nudge = (num_size - unit_size) * 0.16;
        canvas.draw_text_fast(
            fonts,
            unit_text,
            x + nw + 5.0,
            cy + baseline_nudge,
            &TextStyle::new(unit_size, unit_color)
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );
    }
}

/// 严格分字族排版辅助：右对齐绘制「Saira 数值 + MiSans 中文单位」。
#[allow(clippy::too_many_arguments)]
fn draw_num_then_unit_right(
    canvas: &mut Canvas,
    fonts: &FontBook,
    num_text: &str,
    unit_text: &str,
    right_x: f32,
    cy: f32,
    num_size: f32,
    unit_size: f32,
    num_color: Color,
    unit_color: Color,
) -> f32 {
    let ustyle = TextStyle::new(unit_size, unit_color)
        .weight(FontWeight::Medium)
        .anchor(TextAnchor::RightCenter);
    let uw = if unit_text.is_empty() {
        0.0
    } else {
        let baseline_nudge = (num_size - unit_size) * 0.17;
        canvas.draw_text_fast(fonts, unit_text, right_x, cy + baseline_nudge, &ustyle);
        fonts.measure_fast(unit_text, &ustyle).width + 5.0
    };
    let nstyle = TextStyle::new(num_size, num_color)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::RightCenter);
    canvas.draw_text_fast(fonts, num_text, right_x - uw, cy, &nstyle);
    uw + fonts.measure_fast(num_text, &nstyle).width
}

/// 严格分字族排版辅助：绘制居中「第 N 层」胶囊（中文用 MiSans，数字用 Saira）。
#[allow(clippy::too_many_arguments)]
fn draw_floor_pill(
    canvas: &mut Canvas,
    fonts: &FontBook,
    floor_id: u32,
    x: f32,
    cy: f32,
    height: f32,
    bg: Color,
    border: Color,
    text_color: Color,
) -> f32 {
    let id_str = floor_id.to_string();
    let zh_style = TextStyle::new(13.0, text_color)
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::LeftCenter);
    let num_style = TextStyle::new(14.5, text_color)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    let w1 = fonts.measure_fast("第", &zh_style).width;
    let w2 = fonts.measure_fast(&id_str, &num_style).width;
    let w3 = fonts.measure_fast("层", &zh_style).width;
    let content_w = w1 + 2.5 + w2 + 2.5 + w3;
    let pw = (content_w + 20.0).max(62.0);
    let rect = Rect::new(x, cy - height * 0.5, pw, height);
    canvas.fill_rounded_rect(rect, Radius::uniform(height * 0.5), bg);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(height * 0.5),
        Stroke::new(0.95, border),
    );

    let sx = x + (pw - content_w) * 0.5;
    canvas.draw_text_fast(fonts, "第", sx, cy + 0.4, &zh_style);
    canvas.draw_text_fast(fonts, &id_str, sx + w1 + 2.5, cy - 0.3, &num_style);
    canvas.draw_text_fast(fonts, "层", sx + w1 + 2.5 + w2 + 2.5, cy + 0.4, &zh_style);
    pw
}

fn format_remaining_ms(ms: i64) -> String {
    let secs = (ms / 1000).max(0);
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    if days > 0 {
        format!("{days}天{hours}小时")
    } else if hours > 0 {
        format!("{hours}小时{mins}分")
    } else {
        format!("{mins}分钟")
    }
}

fn format_gear_badge(role: &SlashRoleSlot) -> Option<(String, u8, bool)> {
    match (role.chain, role.weapon_resonance) {
        (Some(c), Some(r)) => Some((format!("{c}+{r}"), c, true)),
        (Some(c), None) => Some((format!("{c}链"), c, false)),
        (None, Some(r)) => Some((format!("精{r}"), 0, false)),
        (None, None) => None,
    }
}

fn gear_pill_colors(chain_tier: u8) -> (Color, Color, Color) {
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
            Color::rgba(232, 196, 110, 165),
        )
    } else {
        (
            Color::from_hex(0x3B4659),
            Color::rgba(244, 247, 252, 238),
            Color::rgba(164, 176, 196, 140),
        )
    }
}
