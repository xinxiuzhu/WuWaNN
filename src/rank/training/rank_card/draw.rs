//! 练度排行榜卡片画布绘制模块。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::{collections::BTreeMap, sync::OnceLock};

use anyhow::{Result, ensure};
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, SvgIcon, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use super::{
    TrainingRankCardData, TrainingRankCardScope, TrainingRankRoleTile, TrainingRankRowView,
    visible_role_count,
};
use crate::{
    graphics::encode_canvas,
    rank::{
        SOURCE_RANK_VERSION,
        card_common::{
            RankSelfStripTelemetry, draw_bot_alias_pill, draw_rank_hero_self_strip,
            draw_region_pill, gold_crown_svg, monogram_palette,
        },
    },
    render::{
        card_primitives::format_thousands,
        theme::{
            ElementPalette, NUM_FONT_FAMILY, draw_apple_glass_sheen, draw_atmospheric_background,
            draw_glass_panel, draw_nuono_footer, prepare_apple_hero_backdrop, wuwann_font_book,
        },
    },
};

pub(super) const CANVAS_WIDTH: u32 = 1200;
const MARGIN_X: f32 = 24.0;
const TOP_Y: f32 = 24.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

const HERO_H: f32 = 244.0;
const SECTION_H: f32 = 44.0;
const TABLE_HEADER_H: f32 = 44.0;
const ROW_H_TOP1: f32 = 114.0;
const ROW_H_TOP23: f32 = 108.0;
const ROW_H: f32 = 104.0;
const ROW_GAP: f32 = 8.0;
const SELF_DIVIDER_H: f32 = 44.0;
const EMPTY_PANEL_H: f32 = 176.0;

fn training_group_hero_bg() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            Image::decode(include_bytes!(
                "../../../../assets/rank/bg_training_group_hero.jpg"
            ))
            .ok()
        })
        .as_ref()
}

fn training_global_hero_bg() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            Image::decode(include_bytes!(
                "../../../../assets/rank/bg_training_global_hero.jpg"
            ))
            .ok()
        })
        .as_ref()
}

fn resonance_trophy_svg() -> Option<&'static SvgIcon> {
    static CACHE: OnceLock<Option<SvgIcon>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            SvgIcon::from_bytes_padded(
                br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 44 44"><path d="M22 3.5 L27.6 16.4 L40.5 22 L27.6 27.6 L22 40.5 L16.4 27.6 L3.5 22 L16.4 16.4 Z" fill="#F8D26B" stroke="#A66A08" stroke-width="1.4" stroke-linejoin="round"/><circle cx="22" cy="22" r="5.2" fill="#FFF7DC"/></svg>"##,
                40,
                40,
                1.0,
            )
            .ok()
        })
        .as_ref()
}

/// 渲染「练度排行 (`ww练度排行` / `ww练度总排行`)」高定榜单长卡。
#[cfg(test)]
pub(crate) fn render_training_rank_card_rgba(
    data: &TrainingRankCardData,
    char_portraits: &BTreeMap<u32, Image>,
    player_avatars: &BTreeMap<String, Image>,
) -> Result<RgbaImage> {
    let canvas = render_training_rank_card_canvas(data, char_portraits, player_avatars)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("练度排行画布转换失败"))
}

fn render_training_rank_card_canvas(
    data: &TrainingRankCardData,
    char_portraits: &BTreeMap<u32, Image>,
    player_avatars: &BTreeMap<String, Image>,
) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(5);

    let body_h = if data.rows.is_empty() {
        EMPTY_PANEL_H
    } else {
        let mut h = SECTION_H + TABLE_HEADER_H + 10.0 + rows_block_height(&data.rows);
        if data.self_row.is_some() {
            h += 14.0 + SELF_DIVIDER_H + ROW_H;
        }
        if data.footer_note.is_some() {
            h += 32.0;
        }
        h
    };

    let total_h = (TOP_Y + HERO_H + 20.0 + body_h + 18.0 + 62.0).ceil() as u32;
    ensure!(total_h <= 10_000, "练度排行画布高度超过安全限制");

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_top)?;
    draw_atmospheric_background(&mut canvas, &palette);

    let mut y = TOP_Y;
    draw_training_rank_hero(&mut canvas, fonts, data, y);
    y += HERO_H + 20.0;

    if data.rows.is_empty() {
        let (title, desc) = match data.scope {
            TrainingRankCardScope::Group => (
                "本群暂无已提交的练度记录",
                "群成员先发送 ww刷新全部面板，再发送 ww练度 即可自动提交账号练度并进入本群榜单",
            ),
            TrainingRankCardScope::Bot => (
                "当前机器人暂无已提交的练度记录",
                "请先发送 ww刷新全部面板 与 ww练度 提交完整缓存练度后再查询榜单",
            ),
            TrainingRankCardScope::Global { .. } => (
                "该页暂未返回全服练度排行数据",
                "当前全服练度总榜此页为空，可尝试查询第 1 页或稍后重试",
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
        let (sec_title, right_note, accent) = match data.scope {
            TrainingRankCardScope::Group => {
                let note = match (data.positive_count, data.candidate_count) {
                    (Some(pos), Some(total)) => {
                        format!(
                            "展示前 {} 名 · 本群 {pos}/{total} 位成员已入榜",
                            data.rows.len()
                        )
                    }
                    _ => format!("展示前 {} 名 · 按达标角色声骸总分降序排列", data.rows.len()),
                };
                ("本群账号练度排行", note, Color::from_hex(0xD89618))
            }
            TrainingRankCardScope::Bot => {
                let note = match (data.positive_count, data.candidate_count) {
                    (Some(pos), Some(total)) => {
                        format!(
                            "展示前 {} 名 · 本机 {pos}/{total} 位成员已入榜",
                            data.rows.len()
                        )
                    }
                    _ => format!("展示前 {} 名 · 按达标角色声骸总分降序排列", data.rows.len()),
                };
                ("本机账号练度排行", note, Color::from_hex(0x2F74D0))
            }
            TrainingRankCardScope::Global { page } => {
                let start = page.saturating_sub(1).saturating_mul(20) + 1;
                let end = start + data.rows.len().saturating_sub(1) as u32;
                (
                    "全服账号练度总榜",
                    format!("第 {page} 页 · 第 {start}–{end} 名 · 按账号总练度分降序排列"),
                    Color::from_hex(0xC22D54),
                )
            }
        };
        draw_section_bar(&mut canvas, fonts, accent, sec_title, &right_note, y);
        y += SECTION_H;

        draw_table_header(&mut canvas, fonts, y);
        y += TABLE_HEADER_H + 10.0;

        let top_score = data.top_score();
        let avg_score = data.avg_total_score();
        let is_group = matches!(data.scope, TrainingRankCardScope::Group);

        for (idx, row) in data.rows.iter().enumerate() {
            let rh = row_height_for_rank(row.rank);
            let rect = Rect::new(MARGIN_X, y, CONTENT_W, rh);
            draw_training_rank_row(
                &mut canvas,
                fonts,
                rect,
                row,
                top_score,
                avg_score,
                is_group,
                player_avatars.get(&row.avatar_key),
                char_portraits,
                false,
            );
            y += rh;
            if idx + 1 < data.rows.len() {
                y += ROW_GAP;
            }
        }

        if let Some(self_row) = &data.self_row {
            y += 14.0;
            draw_self_divider(&mut canvas, fonts, y, self_row.rank, data.self_prev_gap);
            y += SELF_DIVIDER_H;
            let rect = Rect::new(MARGIN_X, y, CONTENT_W, ROW_H);
            draw_training_rank_row(
                &mut canvas,
                fonts,
                rect,
                self_row,
                top_score,
                avg_score,
                is_group,
                player_avatars.get(&self_row.avatar_key),
                char_portraits,
                true,
            );
            y += ROW_H;
        }

        if let Some(note) = &data.footer_note {
            y += 14.0;
            canvas.draw_text_fast(
                fonts,
                note,
                MARGIN_X + CONTENT_W * 0.5,
                y + 9.0,
                &TextStyle::new(13.5, Color::from_hex(0x68758A))
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::Center),
            );
            y += 18.0;
        }
    }

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, y + 18.0, CONTENT_W);

    Ok(canvas)
}

pub(crate) fn render_training_rank_card_with_output(
    data: &TrainingRankCardData,
    char_portraits: &BTreeMap<u32, Image>,
    player_avatars: &BTreeMap<String, Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_training_rank_card_canvas(data, char_portraits, player_avatars)?;
    encode_canvas(canvas, output)
}

// ──────────────────────────── 顶部 Hero 横幅 ────────────────────────────

fn draw_training_rank_hero(
    canvas: &mut Canvas,
    fonts: &FontBook,
    data: &TrainingRankCardData,
    y: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, HERO_H);
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 2.0, rect.y + 7.0, rect.width, rect.height),
        Radius::uniform(22.0),
        Color::rgba(16, 20, 34, 52),
    );

    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    if let Ok(mut hero) = Canvas::new(cw, ch, Color::from_hex(0x161924)) {
        // 1. 专属官方实景底图：群/本机榜用暮色樱花流瀑秘境，全服总榜用金秋红枫巨门圣域
        let (hero_bg, veil_left, veil_right, top_bar_col) = match data.scope {
            TrainingRankCardScope::Group | TrainingRankCardScope::Bot => (
                training_group_hero_bg(),
                Color::rgba(8, 15, 28, 96),
                Color::rgba(8, 13, 24, 128),
                Color::rgba(148, 224, 248, 195),
            ),
            TrainingRankCardScope::Global { .. } => (
                training_global_hero_bg(),
                Color::rgba(18, 12, 10, 102),
                Color::rgba(12, 10, 16, 136),
                Color::rgba(250, 206, 118, 195),
            ),
        };
        if let Some(bg) = hero_bg
            && let Some(frosted) = prepare_apple_hero_backdrop(bg, cw, ch, 4.4)
        {
            hero.paste(&frosted, 0, 0);
        } else {
            let fallback = LinearGradient::horizontal(
                0.0,
                cw as f32,
                Color::from_hex(0x232634),
                Color::from_hex(0x141724),
            );
            hero.fill_linear_gradient(
                Rect::new(0.0, 0.0, cw as f32, ch as f32),
                Radius::ZERO,
                &fallback,
            );
        }

        let dark_veil = LinearGradient::horizontal(0.0, cw as f32, veil_left, veil_right);
        hero.fill_linear_gradient(
            Rect::new(0.0, 0.0, cw as f32, ch as f32),
            Radius::ZERO,
            &dark_veil,
        );
        draw_apple_glass_sheen(&mut hero, cw as f32);
        let bottom_vignette = LinearGradient::vertical(
            ch as f32 * 0.48,
            ch as f32,
            Color::rgba(10, 12, 20, 0),
            Color::rgba(8, 10, 18, 132),
        );
        hero.fill_linear_gradient(
            Rect::new(0.0, ch as f32 * 0.48, cw as f32, ch as f32 * 0.52),
            Radius::ZERO,
            &bottom_vignette,
        );

        // 顶部细光辉线
        hero.fill_rect(Rect::new(0.0, 0.0, cw as f32, 2.5), top_bar_col);

        // 2. 左侧标题区：鎏金共鸣星芒徽 + 大标题 + 榜型胶囊 + 规则提示 + 本人遥测条
        let tx = 30.0;
        let title_y = 54.0;

        // 星芒徽标光环
        let emblem_cx = tx + 24.0;
        hero.fill_circle(emblem_cx, title_y, 26.0, Color::rgba(248, 208, 114, 34));
        hero.stroke_circle(
            emblem_cx,
            title_y,
            24.0,
            Stroke::new(1.2, Color::rgba(246, 212, 130, 155)),
        );
        if let Some(icon) = resonance_trophy_svg() {
            let img = icon.as_image();
            hero.paste(
                img,
                (emblem_cx - img.width() as f32 * 0.5).round() as i32,
                (title_y - img.height() as f32 * 0.5).round() as i32,
            );
        }

        let (title_text, scope_label, scope_fg, scope_bg, scope_bd) = match data.scope {
            TrainingRankCardScope::Group => (
                "练度排行",
                "群练度榜",
                Color::from_hex(0x281A04),
                Color::from_hex(0xF6D47A),
                Color::from_hex(0xFFE6A4),
            ),
            TrainingRankCardScope::Bot => (
                "练度排行",
                "本机榜单",
                Color::from_hex(0x16243B),
                Color::from_hex(0x9FD2FF),
                Color::from_hex(0xCBE7FF),
            ),
            TrainingRankCardScope::Global { .. } => (
                "练度总排行",
                "全服总榜",
                Color::WHITE,
                Color::from_hex(0xC93058),
                Color::from_hex(0xFF8AA8),
            ),
        };

        let name_x = tx + 62.0;
        let title_style = TextStyle::new(36.0, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        hero.draw_text_fast(fonts, title_text, name_x, title_y, &title_style);
        let title_w = fonts.measure_fast(title_text, &title_style).width;

        let badge_x = name_x + title_w + 12.0;
        let sw = draw_pill_tag(
            &mut hero,
            fonts,
            scope_label,
            badge_x,
            title_y - 14.5,
            29.0,
            13.5,
            scope_fg,
            scope_bg,
            scope_bd,
        );

        if let TrainingRankCardScope::Global { page } = data.scope {
            let pw = draw_pill_tag(
                &mut hero,
                fonts,
                &format!("第 {page} 页"),
                badge_x + sw + 8.0,
                title_y - 13.5,
                27.0,
                13.0,
                Color::from_hex(0xFFE5A4),
                Color::rgba(14, 18, 30, 152),
                Color::rgba(255, 225, 148, 140),
            );
            draw_pill_tag(
                &mut hero,
                fonts,
                &format!("v{SOURCE_RANK_VERSION}"),
                badge_x + sw + pw + 16.0,
                title_y - 13.5,
                27.0,
                12.5,
                Color::WHITE,
                Color::rgba(14, 92, 168, 220),
                Color::rgba(140, 206, 255, 170),
            );
        }

        // 计分规则说明（对齐原版两条排行说明）
        hero.draw_text_fast(
            fonts,
            "1. 综合所有声骸评分 ≥ 175 的角色（具备完整套装，全量刷新后生效）",
            tx,
            102.0,
            &TextStyle::new(14.8, Color::from_hex(0xFFE7A8))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );

        hero.stroke_line(
            Point::new(tx, 126.0),
            Point::new(676.0, 126.0),
            Stroke::new(1.0, Color::rgba(255, 240, 200, 44)),
        );

        let note_text = match data.scope {
            TrainingRankCardScope::Group => {
                "2. 展示前 10 名最强角色与单角色最高分 · 本群已提交缓存汇总"
            }
            TrainingRankCardScope::Bot => {
                "2. 展示前 10 名最强角色与单角色最高分 · 本机已提交缓存汇总"
            }
            TrainingRankCardScope::Global { .. } => {
                "2. 展示前 10 名最强角色与单角色最高分 · 数据源自第三方全服练度样本"
            }
        };
        hero.draw_text_fast(
            fonts,
            note_text,
            tx,
            149.0,
            &TextStyle::new(13.5, Color::rgba(226, 234, 248, 232))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );

        // 本人遥测条
        draw_hero_self_strip(&mut hero, fonts, data, tx, 180.0, 646.0, 42.0);

        // 3. 右侧悬浮磨砂黑曜石三指标遥测翼
        draw_hero_telemetry_wing(&mut hero, fonts, data, 698.0, cw as f32, ch as f32);

        hero.round_corners(Radius::uniform(22.0));
        canvas.paste(
            &hero.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(22.0),
        Stroke::new(1.35, Color::rgba(232, 192, 104, 155)),
    );
}

fn draw_hero_self_strip(
    hero: &mut Canvas,
    fonts: &FontBook,
    data: &TrainingRankCardData,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) {
    let avg_label = if matches!(data.scope, TrainingRankCardScope::Group) {
        "群均"
    } else {
        "均线"
    };
    let telemetry = data.self_insight().map(|insight| RankSelfStripTelemetry {
        rank: insight.rank,
        avg_label,
        delta_vs_avg_pct: insight.delta_vs_avg_pct,
        gap_to_prev_text: insight
            .gap_to_prev
            .map(|gap| format!("距前一名差 {:.1} 分", gap.max(0.0))),
    });
    let summary = match data.scope {
        TrainingRankCardScope::Group => format!(
            "本群候选共鸣者 {} 位 · 已入榜 {} 位 · 展示前 {} 名",
            data.candidate_count.unwrap_or(data.rows.len()),
            data.positive_count.unwrap_or(data.rows.len()),
            data.rows.len()
        ),
        TrainingRankCardScope::Bot => format!(
            "本机候选共鸣者 {} 位 · 已入榜 {} 位 · 展示前 {} 名",
            data.candidate_count.unwrap_or(data.rows.len()),
            data.positive_count.unwrap_or(data.rows.len()),
            data.rows.len()
        ),
        TrainingRankCardScope::Global { page } => {
            let start = page.saturating_sub(1).saturating_mul(20) + 1;
            let end = start + data.rows.len().saturating_sub(1) as u32;
            format!("全服练度总榜第 {page} 页（第 {start}–{end} 名）· 按练度总分降序排列")
        }
    };
    draw_rank_hero_self_strip(hero, fonts, Rect::new(x, y, w, h), telemetry, &summary);
}

fn draw_hero_telemetry_wing(
    hero: &mut Canvas,
    fonts: &FontBook,
    data: &TrainingRankCardData,
    wing_x: f32,
    cw: f32,
    ch: f32,
) {
    let panel_rect = Rect::new(wing_x, 16.0, cw - wing_x - 16.0, ch - 32.0);
    let wing_bg = LinearGradient::vertical(
        panel_rect.y,
        panel_rect.bottom(),
        Color::rgba(14, 18, 30, 170),
        Color::rgba(10, 13, 24, 200),
    );
    hero.fill_linear_gradient(panel_rect, Radius::uniform(16.0), &wing_bg);
    hero.stroke_rounded_rect(
        panel_rect,
        Radius::uniform(16.0),
        Stroke::new(1.1, Color::rgba(242, 204, 114, 128)),
    );

    let px = panel_rect.x + 18.0;
    let inner_w = panel_rect.width - 36.0;

    // 顶部主 KPI：榜首练度总分
    hero.draw_text_fast(
        fonts,
        "榜首练度总分",
        px,
        panel_rect.y + 24.0,
        &TextStyle::new(13.5, Color::rgba(214, 224, 242, 230))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );

    if let Some(first) = data.rows.first()
        && first.qualified_count > 0
    {
        let badge_text = format!("榜首 {} 名达标", first.qualified_count);
        let st = TextStyle::new(12.0, Color::from_hex(0xFFE49A))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let bw = fonts.measure_fast(&badge_text, &st).width + 18.0;
        let brect = Rect::new(px + inner_w - bw, panel_rect.y + 12.0, bw, 23.0);
        hero.fill_rounded_rect(brect, Radius::uniform(11.5), Color::rgba(246, 206, 108, 34));
        hero.stroke_rounded_rect(
            brect,
            Radius::uniform(11.5),
            Stroke::new(0.9, Color::rgba(246, 206, 108, 130)),
        );
        hero.draw_text_fast(fonts, &badge_text, brect.x + bw * 0.5, brect.y + 11.5, &st);
    }

    let top = data.top_score();
    let top_str = if top > 0.0 {
        format_score_thousands(top)
    } else {
        "--".to_owned()
    };
    draw_num_then_unit_left(
        hero,
        fonts,
        &top_str,
        if top_str == "--" { "" } else { "分" },
        px,
        panel_rect.y + 62.0,
        36.0,
        15.0,
        Color::from_hex(0xFFE394),
        Color::rgba(226, 232, 244, 215),
    );

    // 底部双指标卡片：平均练度总分 + 平均达标角色数
    let card_y = panel_rect.y + 98.0;
    let card_h = panel_rect.height - 114.0;
    let gap = 10.0;
    let card_w = (inner_w - gap) * 0.5;

    let avg_score_label = match data.scope {
        TrainingRankCardScope::Group => "群平均练度分",
        TrainingRankCardScope::Bot => "本机平均练度分",
        TrainingRankCardScope::Global { .. } => "本页平均练度分",
    };

    let left_card = Rect::new(px, card_y, card_w, card_h);
    hero.fill_rounded_rect(
        left_card,
        Radius::uniform(13.0),
        Color::rgba(255, 255, 255, 16),
    );
    hero.stroke_rounded_rect(
        left_card,
        Radius::uniform(13.0),
        Stroke::new(0.95, Color::rgba(154, 208, 255, 76)),
    );
    hero.draw_text_fast(
        fonts,
        avg_score_label,
        left_card.x + 12.0,
        left_card.y + 22.0,
        &TextStyle::new(12.5, Color::rgba(202, 218, 240, 225))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );
    let avg_sc_str = data
        .avg_total_score()
        .map(format_score_thousands)
        .unwrap_or_else(|| "--".to_owned());
    draw_num_then_unit_left(
        hero,
        fonts,
        &avg_sc_str,
        if avg_sc_str == "--" { "" } else { "分" },
        left_card.x + 12.0,
        left_card.y + 56.0,
        24.0,
        12.5,
        Color::from_hex(0x9ED8FF),
        Color::rgba(206, 222, 244, 210),
    );

    let right_card = Rect::new(px + card_w + gap, card_y, card_w, card_h);
    hero.fill_rounded_rect(
        right_card,
        Radius::uniform(13.0),
        Color::rgba(255, 255, 255, 16),
    );
    hero.stroke_rounded_rect(
        right_card,
        Radius::uniform(13.0),
        Stroke::new(0.95, Color::rgba(246, 206, 108, 78)),
    );
    hero.draw_text_fast(
        fonts,
        "平均达标角色",
        right_card.x + 12.0,
        right_card.y + 22.0,
        &TextStyle::new(12.5, Color::rgba(202, 218, 240, 225))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );
    let avg_roles_str = data
        .avg_qualified_roles()
        .map(|v| format!("{v:.1}"))
        .unwrap_or_else(|| "--".to_owned());
    draw_num_then_unit_left(
        hero,
        fonts,
        &avg_roles_str,
        if avg_roles_str == "--" { "" } else { "名" },
        right_card.x + 12.0,
        right_card.y + 56.0,
        24.0,
        12.5,
        Color::from_hex(0xFFF2CC),
        Color::rgba(226, 232, 244, 210),
    );
}

// ──────────────────────────── 表头与榜单行 ────────────────────────────

fn draw_table_header(canvas: &mut Canvas, fonts: &FontBook, y: f32) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, TABLE_HEADER_H);
    let bg = LinearGradient::horizontal(
        rect.x,
        rect.x + rect.width,
        Color::from_hex(0x1C2438),
        Color::from_hex(0x141B2B),
    );
    canvas.fill_linear_gradient(rect, Radius::uniform(13.0), &bg);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(13.0),
        Stroke::new(1.0, Color::rgba(232, 188, 92, 95)),
    );

    let cy = rect.y + rect.height * 0.5;
    let label_col = Color::rgba(226, 236, 250, 236);
    let gold_col = Color::from_hex(0xFFE18C);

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
        "漂泊者",
        rect.x + 144.0,
        cy,
        &TextStyle::new(15.0, label_col)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        "前 10 名主力角色（声骸评分）",
        rect.x + 340.0,
        cy,
        &TextStyle::new(15.0, label_col)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        "最高分",
        rect.right() - 196.0,
        cy,
        &TextStyle::new(15.0, label_col)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        "练度总分 ★",
        rect.x + rect.width - 18.0,
        cy,
        &TextStyle::new(15.5, gold_col)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_training_rank_row(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    row: &TrainingRankRowView,
    top_score: f64,
    avg_score: Option<f64>,
    is_group: bool,
    player_avatar: Option<&Image>,
    char_portraits: &BTreeMap<u32, Image>,
    is_self_dock: bool,
) {
    let radius = Radius::uniform(16.0);
    let cy = rect.y + rect.height * 0.5;

    // 卡片底色与外框（不绘制左侧多余竖条，避免与金属名次徽冲突）
    let (bg_left, bg_right, border_col, border_w) = if is_self_dock {
        (
            Color::from_hex(0xFFF8E6),
            Color::from_hex(0xFFFDF7),
            Color::from_hex(0xD89618),
            1.6,
        )
    } else if row.rank == 1 {
        (
            Color::from_hex(0xFFF6DE),
            Color::from_hex(0xFFFCF4),
            Color::from_hex(0xDEB042),
            1.5,
        )
    } else if row.rank == 2 {
        (
            Color::from_hex(0xEEF3FA),
            Color::from_hex(0xFAFBFD),
            Color::from_hex(0x9AAFC8),
            1.35,
        )
    } else if row.rank == 3 {
        (
            Color::from_hex(0xFBF0E6),
            Color::from_hex(0xFFFBF7),
            Color::from_hex(0xCC8A58),
            1.35,
        )
    } else if row.is_self {
        (
            Color::from_hex(0xEFF6FF),
            Color::from_hex(0xFBFDFF),
            Color::from_hex(0x528CE0),
            1.4,
        )
    } else if row.rank % 2 == 0 {
        (
            Color::from_hex(0xFFFFFF),
            Color::from_hex(0xFFFFFF),
            Color::rgba(24, 34, 52, 22),
            1.0,
        )
    } else {
        (
            Color::from_hex(0xF7F9FC),
            Color::from_hex(0xFBFCFE),
            Color::rgba(24, 34, 52, 22),
            1.0,
        )
    };

    // 柔和投影
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.0, rect.y + 3.0, rect.width, rect.height),
        radius,
        Color::rgba(16, 24, 42, if row.rank <= 3 { 24 } else { 12 }),
    );
    let row_grad = LinearGradient::horizontal(rect.x, rect.right(), bg_left, bg_right);
    canvas.fill_linear_gradient(rect, radius, &row_grad);
    canvas.stroke_rounded_rect(rect, radius, Stroke::new(border_w, border_col));

    // 1. 金属名次徽
    draw_rank_medal(canvas, fonts, rect.x + 36.0, cy, row.rank);

    // 2. 圆形玩家头像（#1 72px / #2-3 70px / #4+ 66px）
    let avatar_d = if row.rank == 1 {
        72.0
    } else if row.rank <= 3 {
        70.0
    } else {
        66.0
    };
    draw_player_avatar(
        canvas,
        fonts,
        rect.x + 98.0,
        cy,
        avatar_d,
        row.rank,
        row.display_name.as_deref(),
        &row.uid,
        player_avatar,
    );

    // 3. 玩家昵称 + 区服/UID + 达标角色数与来源机器人胶囊
    let id_x = rect.x + 144.0;
    let id_w = 188.0;
    let primary_name = row
        .display_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("漂泊者 {}", tail_uid(&row.uid, 4)));

    let name_size = if row.rank == 1 { 19.5 } else { 18.0 };
    let name_max_w = if row.is_self { id_w - 44.0 } else { id_w };
    let name_style = TextStyle::new(name_size, Color::from_hex(0x141C2B))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter)
        .max_width(name_max_w)
        .overflow(TextOverflow::Ellipsis { max_lines: 1 });
    canvas.draw_text_fast(fonts, &primary_name, id_x, cy - 26.0, &name_style);
    if row.is_self {
        let nw = fonts
            .measure_fast(&primary_name, &name_style)
            .width
            .min(name_max_w);
        draw_pill_tag(
            canvas,
            fonts,
            "本人",
            id_x + nw + 6.0,
            cy - 35.5,
            19.0,
            10.8,
            Color::WHITE,
            Color::from_hex(0x3B78D8),
            Color::from_hex(0x285FB8),
        );
    }

    // 第二行：区服胶囊 + UID
    let mut uid_x = id_x;
    let rw = draw_region_pill(canvas, fonts, &row.uid, uid_x, cy - 1.0);
    if rw > 0.0 {
        uid_x += rw + 6.0;
    }
    let uid_text = format!("UID {}", row.uid);
    let uid_col = if row.is_self {
        Color::from_hex(0xC62C52)
    } else {
        Color::from_hex(0x5E6C82)
    };
    let uid_style = TextStyle::new(13.0, uid_col)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::LeftCenter)
        .max_width((id_x + id_w - uid_x).max(60.0))
        .overflow(TextOverflow::Ellipsis { max_lines: 1 });
    canvas.draw_text_fast(fonts, &uid_text, uid_x, cy - 1.0, &uid_style);

    // 第三行：达标角色数胶囊 + 来源机器人（bot: xxx）胶囊
    let qual_label = if row.qualified_count > 0 {
        format!("{}名", row.qualified_count)
    } else {
        "0名".to_owned()
    };
    let (q_fg, q_bg, q_bd) = if row.rank == 1 {
        (
            Color::from_hex(0x7C4D04),
            Color::from_hex(0xFBE9BD),
            Color::from_hex(0xE2BA5C),
        )
    } else if row.qualified_count >= 12 {
        (
            Color::from_hex(0x6D36B8),
            Color::from_hex(0xF2EAFF),
            Color::from_hex(0xCDB4F2),
        )
    } else {
        (
            Color::from_hex(0x2E4B78),
            Color::from_hex(0xEAF1FC),
            Color::from_hex(0xC2D4EE),
        )
    };
    let qual_tag_text = if row.bot_alias.is_some() {
        format!("达标{qual_label}")
    } else if row.qualified_count > 0 {
        format!("达标 {} 名", row.qualified_count)
    } else {
        "暂无达标角色".to_owned()
    };
    let qw = draw_pill_tag(
        canvas,
        fonts,
        &qual_tag_text,
        id_x,
        cy + 15.0,
        20.0,
        11.2,
        q_fg,
        q_bg,
        q_bd,
    );
    if let Some(alias) = row.bot_alias.as_deref() {
        let bx = id_x + qw + 5.0;
        let max_bw = (id_x + id_w - bx).max(56.0);
        draw_bot_alias_pill(canvas, fonts, alias, bx, cy + 25.0, max_bw);
    }

    // 4. 前 10 名主力角色展示带（最多 10 枚 48×48 圆角头像 + 色阶评分胶囊）
    draw_top_roles_strip(
        canvas,
        fonts,
        rect.x + 340.0,
        cy,
        &row.top_roles,
        row.qualified_count,
        char_portraits,
    );

    // 5. 最强单角色「最高分」列（与原版对齐）
    let best_cx = rect.right() - 196.0;
    let best_str = row
        .best_role_score
        .map(|s| format!("{s:.1}"))
        .unwrap_or_else(|| "--".to_owned());
    let best_col = match row.best_role_score {
        Some(s) if s >= 230.0 => Color::from_hex(0xB82046),
        Some(s) if s >= 210.0 => Color::from_hex(0xA66206),
        Some(_) => Color::from_hex(0x137A58),
        None => Color::from_hex(0x9BA6B8),
    };
    canvas.draw_text_fast(
        fonts,
        &best_str,
        best_cx,
        cy - 10.0,
        &TextStyle::new(22.5, best_col)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        "最高分",
        best_cx,
        cy + 14.0,
        &TextStyle::new(11.8, Color::from_hex(0x6D7B92))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::Center),
    );

    // 6. 练度总分 + 相对榜首进度条 + 均线差值对比
    let right_x = rect.right() - 18.0;
    let score_size = if row.rank == 1 {
        28.5
    } else if row.rank <= 3 {
        26.5
    } else {
        24.5
    };
    let score_col = if row.rank == 1 {
        Color::from_hex(0x9E6004)
    } else if row.rank == 2 {
        Color::from_hex(0x2C4568)
    } else if row.rank == 3 {
        Color::from_hex(0x8D4A1F)
    } else {
        Color::from_hex(0x141D2E)
    };
    let score_str = format_score_thousands(row.total_score);
    canvas.draw_text_fast(
        fonts,
        &score_str,
        right_x,
        cy - 21.0,
        &TextStyle::new(score_size, score_col)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter),
    );

    // 相对榜首进度条
    let bar_w = 136.0;
    let bar_h = 6.5;
    let bar_x = right_x - bar_w;
    let bar_y = cy + 3.0;
    let ratio = if top_score > 0.0 {
        (row.total_score / top_score).clamp(0.06, 1.0) as f32
    } else {
        0.0
    };
    canvas.fill_rounded_rect(
        Rect::new(bar_x, bar_y, bar_w, bar_h),
        Radius::uniform(bar_h * 0.5),
        Color::rgba(20, 30, 48, 22),
    );
    if ratio > 0.0 {
        let (g_l, g_r) = match row.rank {
            1 => (Color::from_hex(0xF6C445), Color::from_hex(0xCC7E08)),
            2 => (Color::from_hex(0x8EA8CC), Color::from_hex(0x52729C)),
            3 => (Color::from_hex(0xDF9862), Color::from_hex(0xB3612A)),
            _ => (Color::from_hex(0x5B93E8), Color::from_hex(0x2D64BE)),
        };
        let fill_w = (bar_w * ratio).max(bar_h);
        let fill_rect = Rect::new(bar_x, bar_y, fill_w, bar_h);
        let grad = LinearGradient::horizontal(bar_x, bar_x + fill_w, g_l, g_r);
        canvas.fill_linear_gradient(fill_rect, Radius::uniform(bar_h * 0.5), &grad);
    }

    // 均线差值对比
    if let Some(avg) = avg_score.filter(|&a| a > 0.0) {
        let pct = ((row.total_score - avg) / avg) * 100.0;
        let avg_word = if is_group { "群均" } else { "均线" };
        let rounded_tenth = (pct * 10.0).round() as i64;
        let (delta_str, delta_col) = if rounded_tenth > 0 {
            (
                format!("高于{avg_word} +{:.1}%", rounded_tenth as f64 / 10.0),
                Color::from_hex(0x167E58),
            )
        } else if rounded_tenth < 0 {
            (
                format!("低于{avg_word} {:.1}%", rounded_tenth as f64 / 10.0),
                Color::from_hex(0xB85334),
            )
        } else {
            (format!("持平{avg_word}"), Color::from_hex(0x5B6A82))
        };
        canvas.draw_text_fast(
            fonts,
            &delta_str,
            right_x,
            cy + 25.0,
            &TextStyle::new(12.5, delta_col)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::RightCenter),
        );
    }
}

/// 绘制主力角色高分展示带（64×64 圆角大头像 + 色阶评分胶囊，超出 6 名时末格呈现 `+N 其余达标`）。
fn draw_top_roles_strip(
    canvas: &mut Canvas,
    fonts: &FontBook,
    start_x: f32,
    cy: f32,
    roles: &[TrainingRankRoleTile],
    qualified_count: usize,
    char_portraits: &BTreeMap<u32, Image>,
) {
    if roles.is_empty() {
        canvas.draw_text_fast(
            fonts,
            "暂无角色评分明细",
            start_x + 4.0,
            cy,
            &TextStyle::new(14.0, Color::from_hex(0x8896AC))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );
        return;
    }

    let tile_w: f32 = 50.0;
    let gap: f32 = 5.0;
    let img_sz: f32 = 48.0;
    let pill_h: f32 = 19.0;
    let total_h: f32 = img_sz + 3.0 + pill_h; // 70px
    let top_y = cy - total_h * 0.5;

    let visible_n = visible_role_count(roles.len(), qualified_count);
    let overflow = qualified_count.max(roles.len()).saturating_sub(visible_n);

    for (idx, role) in roles.iter().take(visible_n).enumerate() {
        let tx = start_x + idx as f32 * (tile_w + gap);
        let img_x = tx + (tile_w - img_sz) * 0.5;
        let img_rect = Rect::new(img_x, top_y, img_sz, img_sz);
        let (pill_bg, pill_fg, rim_col) = score_tier_colors(role.score);

        // 头像底衬 + 角色真实头像（或属性渐变首字回退）
        let img_radius = Radius::uniform(10.0);
        if let Some(portrait) = char_portraits.get(&role.role_id)
            && let Ok(mut tile_cv) = Canvas::new(
                img_sz.round() as u32,
                img_sz.round() as u32,
                Color::from_hex(0x1D2536),
            )
        {
            if let Ok(resized) = portrait.resize_fit(
                img_sz.round() as u32,
                img_sz.round() as u32,
                FitMode::Cover,
                ResizeFilter::Lanczos3,
            ) {
                tile_cv.paste(&resized, 0, 0);
            }
            tile_cv.round_corners(img_radius);
            canvas.paste(
                &tile_cv.into_image(),
                img_x.round() as i32,
                top_y.round() as i32,
            );
        } else {
            let elem = ElementPalette::for_attribute(if role.attribute_id > 0 {
                role.attribute_id
            } else {
                5
            });
            let bg = LinearGradient::vertical(
                top_y,
                top_y + img_sz,
                elem.accent.with_opacity(0.85),
                Color::from_hex(0x1E283C),
            );
            canvas.fill_linear_gradient(img_rect, img_radius, &bg);
            let short_name: String = role.name.chars().take(2).collect();
            canvas.draw_text_fast(
                fonts,
                &short_name,
                img_x + img_sz * 0.5,
                top_y + img_sz * 0.5,
                &TextStyle::new(17.0, Color::WHITE)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }

        // 角色头像色阶细描边
        canvas.stroke_rounded_rect(img_rect, img_radius, Stroke::new(1.4, rim_col));

        // 群榜共鸣链微标（仅 1~6 链显示于右上角，极简不遮脸）
        if let Some(chain) = role.chain.filter(|&c| c > 0) {
            let badge_w = 20.0;
            let badge_h = 14.0;
            let bx = img_rect.right() - badge_w - 1.5;
            let by = img_rect.y + 1.5;
            let (c_bg, c_fg) = if chain == 6 {
                (Color::rgba(196, 128, 12, 232), Color::from_hex(0xFFF6D6))
            } else {
                (Color::rgba(18, 24, 38, 206), Color::from_hex(0xE8F0FC))
            };
            canvas.fill_rounded_rect(
                Rect::new(bx, by, badge_w, badge_h),
                Radius::uniform(4.5),
                c_bg,
            );
            canvas.draw_text_fast(
                fonts,
                &format!("{chain}链"),
                bx + badge_w * 0.5,
                by + badge_h * 0.5,
                &TextStyle::new(9.2, c_fg)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }

        // 下方色阶声骸评分胶囊
        let pill_rect = Rect::new(tx + 1.0, top_y + img_sz + 3.0, tile_w - 2.0, pill_h);
        canvas.fill_rounded_rect(pill_rect, Radius::uniform(6.5), pill_bg);
        canvas.draw_text_fast(
            fonts,
            &format!("{:.0}", role.score.floor()),
            pill_rect.x + pill_rect.width * 0.5,
            pill_rect.y + pill_rect.height * 0.5,
            &TextStyle::new(12.2, pill_fg)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }

    // 超出 10 名的剩余达标汇总格
    if overflow > 0 {
        let tx = start_x + visible_n as f32 * (tile_w + gap);
        let ov_rect = Rect::new(tx + 1.0, top_y, tile_w - 2.0, total_h);
        let ov_grad = LinearGradient::vertical(
            ov_rect.y,
            ov_rect.bottom(),
            Color::from_hex(0xF5F7FC),
            Color::from_hex(0xEAEFF8),
        );
        canvas.fill_linear_gradient(ov_rect, Radius::uniform(10.0), &ov_grad);
        canvas.stroke_rounded_rect(
            ov_rect,
            Radius::uniform(10.0),
            Stroke::new(1.2, Color::from_hex(0xC6D3E6)),
        );
        canvas.draw_text_fast(
            fonts,
            &format!("+{overflow}"),
            ov_rect.x + ov_rect.width * 0.5,
            ov_rect.y + 26.0,
            &TextStyle::new(17.5, Color::from_hex(0x2B446E))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
        canvas.draw_text_fast(
            fonts,
            "其余",
            ov_rect.x + ov_rect.width * 0.5,
            ov_rect.y + 50.0,
            &TextStyle::new(10.8, Color::from_hex(0x667894))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::Center),
        );
    }
}

/// 按单角色声骸评分返回 `(胶囊背景, 胶囊文字, 头像描边)` 视觉色阶。
fn score_tier_colors(score: f64) -> (Color, Color, Color) {
    if score >= 230.0 {
        (
            Color::from_hex(0x8E1D3F),
            Color::from_hex(0xFFE7B8),
            Color::from_hex(0xD83A66),
        )
    } else if score >= 210.0 {
        (
            Color::from_hex(0x9E6006),
            Color::from_hex(0xFFF6D6),
            Color::from_hex(0xDCA228),
        )
    } else if score >= 195.0 {
        (
            Color::from_hex(0x5E34A8),
            Color::from_hex(0xF5EEFF),
            Color::from_hex(0x9B72E0),
        )
    } else {
        (
            Color::from_hex(0x234A7C),
            Color::from_hex(0xEAF4FF),
            Color::from_hex(0x5F92CE),
        )
    }
}

// ──────────────────────────── 名次徽 / 玩家头像 / 通用组件 ────────────────────────────

fn draw_rank_medal(canvas: &mut Canvas, fonts: &FontBook, cx: f32, cy: f32, rank: u32) {
    if rank <= 3 {
        let size = 46.0;
        let rect = Rect::new(cx - size * 0.5, cy - size * 0.5, size, size);
        let (top_c, bot_c, stroke_c, fg_c) = match rank {
            1 => (
                Color::from_hex(0xFCE07E),
                Color::from_hex(0xD89116),
                Color::from_hex(0xA86904),
                Color::from_hex(0x2B1902),
            ),
            2 => (
                Color::from_hex(0xE8EFF8),
                Color::from_hex(0xA4B7D0),
                Color::from_hex(0x6D83A0),
                Color::from_hex(0x162234),
            ),
            _ => (
                Color::from_hex(0xF4C49B),
                Color::from_hex(0xBF7440),
                Color::from_hex(0x8D4D20),
                Color::from_hex(0x2C1506),
            ),
        };
        let grad = LinearGradient::vertical(rect.y, rect.bottom(), top_c, bot_c);
        canvas.fill_linear_gradient(rect, Radius::uniform(13.0), &grad);
        canvas.stroke_rounded_rect(rect, Radius::uniform(13.0), Stroke::new(1.2, stroke_c));
        canvas.draw_text_fast(
            fonts,
            &rank.to_string(),
            cx,
            cy,
            &TextStyle::new(23.0, fg_c)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    } else {
        let size = 40.0;
        let rect = Rect::new(cx - size * 0.5, cy - size * 0.5, size, size);
        canvas.fill_rounded_rect(rect, Radius::uniform(11.0), Color::from_hex(0xEDF1F7));
        canvas.stroke_rounded_rect(
            rect,
            Radius::uniform(11.0),
            Stroke::new(1.0, Color::rgba(28, 42, 68, 28)),
        );
        canvas.draw_text_fast(
            fonts,
            &rank.to_string(),
            cx,
            cy,
            &TextStyle::new(
                if rank >= 100 { 16.5 } else { 19.5 },
                Color::from_hex(0x3B4B64),
            )
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_player_avatar(
    canvas: &mut Canvas,
    fonts: &FontBook,
    cx: f32,
    cy: f32,
    diameter: f32,
    rank: u32,
    display_name: Option<&str>,
    uid: &str,
    avatar: Option<&Image>,
) {
    let r = diameter * 0.5;
    let d_u32 = diameter.round() as u32;

    // 圆形真实头像（缺失时绘制渐变首字徽章）
    if let Some(img) = avatar
        && let Ok(mut av_cv) = Canvas::new(d_u32, d_u32, Color::from_hex(0x202A3C))
        && let Ok(resized) = img.resize_fit(d_u32, d_u32, FitMode::Cover, ResizeFilter::Lanczos3)
    {
        av_cv.paste(&resized, 0, 0);
        av_cv.round_corners(Radius::uniform(r));
        canvas.paste(
            &av_cv.into_image(),
            (cx - r).round() as i32,
            (cy - r).round() as i32,
        );
    } else {
        let (c1, c2) = monogram_palette(uid);
        if let Ok(mut av_cv) = Canvas::new(d_u32, d_u32, c1) {
            let grad = LinearGradient::vertical(0.0, diameter, c1, c2);
            av_cv.fill_linear_gradient(
                Rect::new(0.0, 0.0, diameter, diameter),
                Radius::ZERO,
                &grad,
            );
            let ch = display_name
                .and_then(|s| s.trim().chars().next())
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_else(|| tail_uid(uid, 2));
            av_cv.draw_text_fast(
                fonts,
                &ch,
                r,
                r,
                &TextStyle::new(if ch.len() > 1 { 20.0 } else { 26.0 }, Color::WHITE)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
            av_cv.round_corners(Radius::uniform(r));
            canvas.paste(
                &av_cv.into_image(),
                (cx - r).round() as i32,
                (cy - r).round() as i32,
            );
        }
    }

    // 外环装饰（前三名金/银/铜双环，常规行细白瓷框）
    let (ring_col, ring_w) = match rank {
        1 => (Color::from_hex(0xE2A524), 2.8),
        2 => (Color::from_hex(0x8EA3BE), 2.4),
        3 => (Color::from_hex(0xC97D48), 2.4),
        _ => (Color::rgba(32, 48, 76, 42), 1.4),
    };
    canvas.stroke_circle(cx, cy, r + 1.0, Stroke::new(ring_w, ring_col));
    if rank <= 3 {
        canvas.stroke_circle(
            cx,
            cy,
            r - 1.2,
            Stroke::new(1.0, Color::rgba(255, 255, 255, 190)),
        );
    }

    // 榜首小金冠
    if rank == 1
        && let Some(crown) = gold_crown_svg()
    {
        let img = crown.as_image();
        canvas.paste(
            img,
            (cx - img.width() as f32 * 0.5).round() as i32,
            (cy - r - img.height() as f32 + 5.0).round() as i32,
        );
    }
}

fn draw_self_divider(
    canvas: &mut Canvas,
    fonts: &FontBook,
    y: f32,
    rank: u32,
    prev_gap: Option<f64>,
) {
    let cy = y + SELF_DIVIDER_H * 0.5;
    let label = match prev_gap {
        Some(gap) => format!("我的当前排名 #{rank} · 距前一名差 {:.1} 分", gap.max(0.0)),
        None => format!("我的当前排名 #{rank}"),
    };
    let st = TextStyle::new(14.5, Color::from_hex(0x9C6208))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let tw = fonts.measure_fast(&label, &st).width + 32.0;
    let cx = MARGIN_X + CONTENT_W * 0.5;
    let pill = Rect::new(cx - tw * 0.5, cy - 14.0, tw, 28.0);

    canvas.stroke_line(
        Point::new(MARGIN_X + 6.0, cy),
        Point::new(pill.x - 14.0, cy),
        Stroke::new(1.1, Color::rgba(216, 150, 24, 105)),
    );
    canvas.stroke_line(
        Point::new(pill.right() + 14.0, cy),
        Point::new(MARGIN_X + CONTENT_W - 6.0, cy),
        Stroke::new(1.1, Color::rgba(216, 150, 24, 105)),
    );
    canvas.fill_rounded_rect(pill, Radius::uniform(14.0), Color::from_hex(0xFFF6DE));
    canvas.stroke_rounded_rect(
        pill,
        Radius::uniform(14.0),
        Stroke::new(1.1, Color::from_hex(0xDEB042)),
    );
    canvas.draw_text_fast(fonts, &label, cx, cy, &st);
}

fn draw_section_bar(
    canvas: &mut Canvas,
    fonts: &FontBook,
    accent: Color,
    title: &str,
    right_note: &str,
    y: f32,
) {
    let cy = y + SECTION_H * 0.5;
    canvas.fill_rounded_rect(
        Rect::new(MARGIN_X + 2.0, cy - 11.0, 5.0, 22.0),
        Radius::uniform(2.5),
        accent,
    );
    canvas.draw_text_fast(
        fonts,
        title,
        MARGIN_X + 16.0,
        cy,
        &TextStyle::new(20.0, Color::from_hex(0x182234))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        right_note,
        MARGIN_X + CONTENT_W - 4.0,
        cy + 1.0,
        &TextStyle::new(13.5, Color::from_hex(0x63728A))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::RightCenter),
    );
}

fn draw_empty_panel(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    rect: Rect,
    title: &str,
    desc: &str,
) {
    draw_glass_panel(canvas, rect, 18.0, palette, false);
    let cx = rect.x + rect.width * 0.5;
    canvas.draw_text_fast(
        fonts,
        title,
        cx,
        rect.y + 68.0,
        &TextStyle::new(22.0, Color::from_hex(0x1C273A))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        desc,
        cx,
        rect.y + 112.0,
        &TextStyle::new(15.0, Color::from_hex(0x5E6E86))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_pill_tag(
    canvas: &mut Canvas,
    fonts: &FontBook,
    text: &str,
    x: f32,
    y: f32,
    h: f32,
    font_size: f32,
    fg: Color,
    bg: Color,
    border: Color,
) -> f32 {
    let style = TextStyle::new(font_size, fg)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let w = (fonts.measure_fast(text, &style).width + 18.0).max(38.0);
    let rect = Rect::new(x, y, w, h);
    canvas.fill_rounded_rect(rect, Radius::uniform(h * 0.5), bg);
    canvas.stroke_rounded_rect(rect, Radius::uniform(h * 0.5), Stroke::new(1.0, border));
    canvas.draw_text_fast(fonts, text, x + w * 0.5, y + h * 0.5, &style);
    w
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
) {
    let num_style = TextStyle::new(num_size, num_col)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(canvas_fonts(fonts), num, x, cy, &num_style);
    if !unit.is_empty() {
        let nw = fonts.measure_fast(num, &num_style).width;
        canvas.draw_text_fast(
            fonts,
            unit,
            x + nw + 4.0,
            cy + (num_size - unit_size) * 0.16,
            &TextStyle::new(unit_size, unit_col)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );
    }
}

#[inline]
fn canvas_fonts(fonts: &FontBook) -> &FontBook {
    fonts
}

// ──────────────────────────── 辅助格式化与查找 ────────────────────────────

fn row_height_for_rank(rank: u32) -> f32 {
    match rank {
        1 => ROW_H_TOP1,
        2 | 3 => ROW_H_TOP23,
        _ => ROW_H,
    }
}

fn rows_block_height(rows: &[TrainingRankRowView]) -> f32 {
    if rows.is_empty() {
        return 0.0;
    }
    let sum: f32 = rows.iter().map(|r| row_height_for_rank(r.rank)).sum();
    sum + ROW_GAP * rows.len().saturating_sub(1) as f32
}

fn format_score_thousands(score: f64) -> String {
    let rounded = (score.max(0.0) * 10.0).round() as u64;
    let int_part = rounded / 10;
    let frac_part = rounded % 10;
    format!("{}.{frac_part}", format_thousands(int_part))
}

fn tail_uid(uid: &str, len: usize) -> String {
    let chars: Vec<char> = uid.chars().collect();
    if chars.len() <= len {
        uid.to_owned()
    } else {
        chars[chars.len() - len..].iter().collect()
    }
}
