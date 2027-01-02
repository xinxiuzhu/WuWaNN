//! 角色排行榜卡片画布绘制模块。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::{collections::BTreeMap, sync::OnceLock};

use anyhow::{Result, ensure};
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use super::super::model::{CharacterRankMetric, CharacterRankScope};
use super::{CharacterRankCardData, CharacterRankRowView};
use crate::{
    graphics::encode_canvas,
    rank::{
        SOURCE_RANK_VERSION,
        card_common::{
            RankSelfStripTelemetry, draw_bot_alias_pill, draw_rank_hero_self_strip,
            draw_region_pill, gold_crown_svg,
        },
    },
    render::{
        card_primitives::format_thousands,
        theme::{
            ElementPalette, NUM_FONT_FAMILY, draw_apple_glass_sheen, draw_atmospheric_background,
            draw_chain_arc_gauge, draw_glass_panel, draw_grade_medallion, draw_nuono_footer,
            draw_vertical_refinement_gauge, element_badge_image, grade_palette,
            prepare_apple_hero_backdrop, wuwann_font_book,
        },
    },
};
use chrono::{TimeZone, Utc};

/// 1200px 全站统一竖图画幅：完整呈现区服、武器等级、来源机器人、6 段共鸣链弧与每行期望招式。
pub(super) const CANVAS_WIDTH: u32 = 1200;
const MARGIN_X: f32 = 24.0;
const TOP_Y: f32 = 24.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

const HERO_H: f32 = 256.0;
const SECTION_H: f32 = 44.0;
const TABLE_HEADER_H: f32 = 46.0;
const ROW_H_TOP1: f32 = 112.0;
const ROW_H_TOP23: f32 = 106.0;
const ROW_H: f32 = 98.0;
const ROW_GAP: f32 = 8.0;
const SELF_DIVIDER_H: f32 = 44.0;
const EMPTY_PANEL_H: f32 = 176.0;

fn rank_hero_bg() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            Image::decode(include_bytes!("../../../../assets/rank/bg_rank_hero.jpg")).ok()
        })
        .as_ref()
}

/// 渲染「角色排行 (`ww<角色>排行` / `ww<角色>总排行`)」高定榜单长卡。
#[cfg(test)]
pub(crate) fn render_character_rank_card_rgba(
    data: &CharacterRankCardData,
    character_artwork: Option<&Image>,
    weapon_icons: &BTreeMap<u32, Image>,
    sonata_icons: &BTreeMap<String, Image>,
    player_avatars: &BTreeMap<String, Image>,
) -> Result<RgbaImage> {
    let canvas = render_character_rank_card_canvas(
        data,
        character_artwork,
        weapon_icons,
        sonata_icons,
        player_avatars,
    )?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("角色排行画布转换失败"))
}

fn render_character_rank_card_canvas(
    data: &CharacterRankCardData,
    character_artwork: Option<&Image>,
    weapon_icons: &BTreeMap<u32, Image>,
    sonata_icons: &BTreeMap<String, Image>,
    player_avatars: &BTreeMap<String, Image>,
) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(if data.attribute_id > 0 {
        data.attribute_id
    } else {
        5
    });

    let body_h = if data.rows.is_empty() {
        EMPTY_PANEL_H
    } else {
        let mut h = SECTION_H + TABLE_HEADER_H + 10.0 + rows_block_height(&data.rows);
        if data.self_row.is_some() {
            h += 14.0 + SELF_DIVIDER_H + ROW_H;
        }
        if data.issue_summary.is_some() {
            h += 32.0;
        }
        h
    };

    let total_h = (TOP_Y + HERO_H + 20.0 + body_h + 18.0 + 62.0).ceil() as u32;
    ensure!(total_h <= 10_000, "角色排行画布高度超过安全限制");

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_top)?;
    draw_atmospheric_background(&mut canvas, &palette);

    let mut y = TOP_Y;
    draw_rank_hero(&mut canvas, fonts, &palette, data, character_artwork, y);
    y += HERO_H + 20.0;

    if data.rows.is_empty() {
        let (title, desc) = match data.scope {
            CharacterRankScope::Group => (
                "本群暂无可上榜的角色面板",
                "群成员使用 ww刷新全部面板 保存该角色完整面板后，即可参与本群伤害与评分排行",
            ),
            CharacterRankScope::Bot => (
                "本机暂无可上榜的角色面板",
                "在本机使用 ww刷新全部面板 或导入面板后，即可参与本机伤害与评分排行",
            ),
            CharacterRankScope::All => (
                "该页暂未返回公开排行数据",
                "当前角色总榜此页为空，可尝试查询第 1 页或稍后重试",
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
        let sec_title = match (data.scope, data.metric) {
            (CharacterRankScope::Group, CharacterRankMetric::Damage) => "本群角色期望伤害榜",
            (CharacterRankScope::Group, CharacterRankMetric::Score) => "本群角色声骸评分榜",
            (CharacterRankScope::Bot, CharacterRankMetric::Damage) => "本机角色期望伤害榜",
            (CharacterRankScope::Bot, CharacterRankMetric::Score) => "本机角色声骸评分榜",
            (CharacterRankScope::All, CharacterRankMetric::Damage) => "全服角色期望伤害总榜",
            (CharacterRankScope::All, CharacterRankMetric::Score) => "全服角色声骸评分总榜",
        };
        let right_note = match data.scope {
            CharacterRankScope::Group => {
                if let Some(total) = data.candidate_count {
                    format!(
                        "展示前 {} 名 · 本群共 {} 位候选共鸣者",
                        data.rows.len(),
                        total
                    )
                } else {
                    format!(
                        "展示前 {} 名 · 按{}降序排列",
                        data.rows.len(),
                        data.metric.label()
                    )
                }
            }
            CharacterRankScope::Bot => {
                if let Some(total) = data.candidate_count {
                    format!(
                        "展示前 {} 名 · 本机共 {} 位候选共鸣者",
                        data.rows.len(),
                        total
                    )
                } else {
                    format!(
                        "展示前 {} 名 · 按{}降序排列",
                        data.rows.len(),
                        data.metric.label()
                    )
                }
            }
            CharacterRankScope::All => {
                let start = u32::from(data.page.saturating_sub(1)) * 20 + 1;
                let end = start + data.rows.len().saturating_sub(1) as u32;
                format!(
                    "第 {} 页 · 第 {}–{} 名 · 按{}降序排列",
                    data.page,
                    start,
                    end,
                    data.metric.label()
                )
            }
        };
        let accent = match data.scope {
            CharacterRankScope::Group => Color::from_hex(0xD89618),
            CharacterRankScope::Bot => Color::from_hex(0x2E7FD8),
            CharacterRankScope::All => Color::from_hex(0xC22D54),
        };
        draw_section_bar(&mut canvas, fonts, accent, sec_title, &right_note, y);
        y += SECTION_H;

        draw_rank_table_header(&mut canvas, fonts, data.metric, y);
        y += TABLE_HEADER_H + 10.0;

        let top_expected = data.top_expected();
        let top_score = data.top_score();
        let avg_expected = data.effective_avg_expected();
        let avg_score = data.effective_avg_score();

        for (idx, row) in data.rows.iter().enumerate() {
            let rh = row_height_for_rank(row.rank);
            let rect = Rect::new(MARGIN_X, y, CONTENT_W, rh);
            draw_rank_row(
                &mut canvas,
                fonts,
                &palette,
                rect,
                row,
                data.metric,
                top_expected,
                top_score,
                avg_expected,
                avg_score,
                player_avatars.get(&row.avatar_key),
                row.weapon_id.and_then(|id| weapon_icons.get(&id)),
                row.sonata.as_deref().and_then(|s| sonata_icons.get(s)),
                false,
            );
            y += rh;
            if idx + 1 < data.rows.len() {
                y += ROW_GAP;
            }
        }

        if let Some(self_row) = &data.self_row {
            y += 14.0;
            draw_self_divider(
                &mut canvas,
                fonts,
                y,
                self_row.rank,
                data.self_prev_gap,
                data.metric,
            );
            y += SELF_DIVIDER_H;
            let rect = Rect::new(MARGIN_X, y, CONTENT_W, ROW_H);
            draw_rank_row(
                &mut canvas,
                fonts,
                &palette,
                rect,
                self_row,
                data.metric,
                top_expected,
                top_score,
                avg_expected,
                avg_score,
                player_avatars.get(&self_row.avatar_key),
                self_row.weapon_id.and_then(|id| weapon_icons.get(&id)),
                self_row.sonata.as_deref().and_then(|s| sonata_icons.get(s)),
                true,
            );
            y += ROW_H;
        }

        if let Some(note) = &data.issue_summary {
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

pub(crate) fn render_character_rank_card_with_output(
    data: &CharacterRankCardData,
    character_artwork: Option<&Image>,
    weapon_icons: &BTreeMap<u32, Image>,
    sonata_icons: &BTreeMap<String, Image>,
    player_avatars: &BTreeMap<String, Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_character_rank_card_canvas(
        data,
        character_artwork,
        weapon_icons,
        sonata_icons,
        player_avatars,
    )?;
    encode_canvas(canvas, output)
}

// ──────────────────────────── 顶部 Hero 横幅 ────────────────────────────

fn draw_rank_hero(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &CharacterRankCardData,
    character_artwork: Option<&Image>,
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
        // 1. 官方大殿实景暖金背景（T_MapMethod74）+ Apple 级磨砂活力虚化
        if let Some(bg) = rank_hero_bg()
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

        // 横向与底部轻透柔纱：让文字区高对比清晰，同时透出大厅金色光柱、吊灯与水面倒影
        let dark_veil = LinearGradient::horizontal(
            0.0,
            cw as f32,
            Color::rgba(10, 14, 24, 86),
            Color::rgba(10, 13, 22, 124),
        );
        hero.fill_linear_gradient(
            Rect::new(0.0, 0.0, cw as f32, ch as f32),
            Radius::ZERO,
            &dark_veil,
        );
        draw_apple_glass_sheen(&mut hero, cw as f32);
        let bottom_vignette = LinearGradient::vertical(
            ch as f32 * 0.45,
            ch as f32,
            Color::rgba(10, 12, 20, 0),
            Color::rgba(8, 10, 18, 125),
        );
        hero.fill_linear_gradient(
            Rect::new(0.0, ch as f32 * 0.45, cw as f32, ch as f32 * 0.55),
            Radius::ZERO,
            &bottom_vignette,
        );

        // 顶部细金光晕线
        hero.fill_rect(
            Rect::new(0.0, 0.0, cw as f32, 2.5),
            Color::rgba(246, 208, 118, 175),
        );

        // 2. 左侧角色高清立绘半身特写（底层加暖金棚拍轮廓光 + 右缘平滑羽化融入大殿实景）
        hero.fill_circle(114.0, ch as f32 * 0.5, 96.0, Color::rgba(248, 208, 114, 34));
        hero.fill_circle(
            114.0,
            ch as f32 * 0.5,
            58.0,
            palette.accent.with_opacity(0.14),
        );
        let art_box_w = 228u32;
        if let Some(art) = character_artwork
            && let Some(feathered) = prepare_hero_portrait(art, art_box_w, ch)
        {
            hero.paste(&feathered, 0, 0);
        } else {
            hero.fill_circle(
                104.0,
                ch as f32 * 0.5,
                56.0,
                palette.accent.with_opacity(0.20),
            );
            hero.stroke_circle(
                104.0,
                ch as f32 * 0.5,
                56.0,
                Stroke::new(1.5, Color::rgba(246, 212, 130, 150)),
            );
            if let Some(elem) = element_badge_image(data.attribute_id)
                && let Ok(resized) =
                    elem.resize_fit(62, 62, FitMode::Contain, ResizeFilter::Lanczos3)
            {
                hero.paste(
                    &resized,
                    (104.0 - resized.width() as f32 * 0.5).round() as i32,
                    (ch as f32 * 0.5 - resized.height() as f32 * 0.5).round() as i32,
                );
            }
        }

        // 3. 中部标题区：属性标 + 角色名 + 榜型胶囊 + 排行依据 + 本人遥测胶囊
        let tx: f32 = 216.0;
        let title_y: f32 = 58.0;
        let mut name_x: f32 = tx;
        if let Some(elem) = element_badge_image(data.attribute_id)
            && let Ok(resized) = elem.resize_fit(40, 40, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            hero.paste(
                &resized,
                name_x.round() as i32,
                (title_y - 20.0).round() as i32,
            );
            name_x += 46.0;
        }
        let name_style = TextStyle::new(36.0, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        hero.draw_text_fast(fonts, &data.character_name, name_x, title_y, &name_style);
        let name_w = fonts.measure_fast(&data.character_name, &name_style).width;

        let (scope_label, scope_fg, scope_bg, scope_bd) = match (data.scope, data.metric) {
            (CharacterRankScope::Group, CharacterRankMetric::Damage) => (
                "群伤害排行",
                Color::from_hex(0x281A04),
                Color::from_hex(0xF6D47A),
                Color::from_hex(0xFFE6A4),
            ),
            (CharacterRankScope::Group, CharacterRankMetric::Score) => (
                "群评分排行",
                Color::from_hex(0x16243B),
                Color::from_hex(0x9FD2FF),
                Color::from_hex(0xCBE7FF),
            ),
            (CharacterRankScope::Bot, CharacterRankMetric::Damage) => (
                "本机伤害榜",
                Color::WHITE,
                Color::from_hex(0x2268B8),
                Color::from_hex(0x7CC0FF),
            ),
            (CharacterRankScope::Bot, CharacterRankMetric::Score) => (
                "本机评分榜",
                Color::WHITE,
                Color::from_hex(0x4C56C8),
                Color::from_hex(0xA6B0FF),
            ),
            (CharacterRankScope::All, CharacterRankMetric::Damage) => (
                "全服伤害总榜",
                Color::WHITE,
                Color::from_hex(0xC93058),
                Color::from_hex(0xFF8AA8),
            ),
            (CharacterRankScope::All, CharacterRankMetric::Score) => (
                "全服评分总榜",
                Color::WHITE,
                Color::from_hex(0x7642CC),
                Color::from_hex(0xC4A0FF),
            ),
        };
        let badge_x = name_x + name_w + 10.0;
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

        if data.scope == CharacterRankScope::All {
            let pw = draw_pill_tag(
                &mut hero,
                fonts,
                &format!("第 {} 页", data.page),
                badge_x + sw + 7.0,
                title_y - 13.5,
                27.0,
                13.0,
                Color::from_hex(0xFFE5A4),
                Color::rgba(14, 18, 30, 150),
                Color::rgba(255, 225, 148, 140),
            );
            draw_pill_tag(
                &mut hero,
                fonts,
                &format!("v{SOURCE_RANK_VERSION}"),
                badge_x + sw + pw + 14.0,
                title_y - 13.5,
                27.0,
                12.5,
                Color::WHITE,
                Color::rgba(14, 92, 168, 220),
                Color::rgba(140, 206, 255, 170),
            );
        }

        // 排行依据 + 总榜生成时间戳（对齐原版）
        let basis_text = match data.metric {
            CharacterRankMetric::Damage => match &data.expected_label {
                Some(label) => format!("排行依据：{label}"),
                None => "排行依据：角色核心期望数值（同分按声骸评分排序）".to_owned(),
            },
            CharacterRankMetric::Score => "排行依据：声骸总评分（同分按期望数值排序）".to_owned(),
        };
        hero.draw_text_fast(
            fonts,
            &basis_text,
            tx,
            104.0,
            &TextStyle::new(15.2, Color::from_hex(0xFFE7A8))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter)
                .max_width(496.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );

        hero.stroke_line(
            Point::new(tx, 129.0),
            Point::new(712.0, 129.0),
            Stroke::new(1.0, Color::rgba(255, 240, 200, 44)),
        );
        let note_text = match data.scope {
            CharacterRankScope::Group => {
                "入榜条件：本群内使用 ww刷新全部面板 刷新过角色面板，离线计算仅供参考".to_owned()
            }
            CharacterRankScope::Bot => {
                "入榜条件：在本机刷新或导入过角色面板（含国际服），离线计算仅供参考".to_owned()
            }
            CharacterRankScope::All => {
                let now_bj = chrono_tz::Asia::Shanghai
                    .from_utc_datetime(&Utc::now().naive_utc())
                    .format("%Y-%m-%d %H:%M");
                format!("上榜条件：1. 声骸套装 5 件套  2. 登录并刷新面板  ·  {now_bj}")
            }
        };
        hero.draw_text_fast(
            fonts,
            &note_text,
            tx,
            154.0,
            &TextStyle::new(13.2, Color::rgba(226, 234, 248, 230))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );

        // 本人对比遥测条（排名 + 与均线百分比 + 距前一名差值）
        draw_hero_self_strip(&mut hero, fonts, data, tx, 188.0, 496.0, 42.0);

        // 4. 右侧悬浮黑曜石磨砂玻璃三指标遥测翼（透出大厅金光，不再死黑切块）
        draw_hero_telemetry_wing(&mut hero, fonts, data, 732.0, cw as f32, ch as f32);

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
    data: &CharacterRankCardData,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) {
    let avg_label = match data.scope {
        CharacterRankScope::Group => "群均",
        CharacterRankScope::Bot => "机均",
        CharacterRankScope::All => "均线",
    };
    let telemetry = data.self_insight().map(|insight| RankSelfStripTelemetry {
        rank: insight.rank,
        avg_label,
        delta_vs_avg_pct: insight.delta_vs_avg_pct,
        gap_to_prev_text: insight
            .gap_to_prev
            .map(|gap| format!("距前一名差 {}", format_metric_gap(gap, data.metric))),
    });
    let summary = match data.scope {
        CharacterRankScope::Group => format!(
            "本群候选共鸣者 {} 位 · 按{}降序展示前 {} 名",
            data.candidate_count.unwrap_or(data.rows.len()),
            data.metric.label(),
            data.rows.len()
        ),
        CharacterRankScope::Bot => format!(
            "本机候选共鸣者 {} 位 · 按{}降序展示前 {} 名",
            data.candidate_count.unwrap_or(data.rows.len()),
            data.metric.label(),
            data.rows.len()
        ),
        CharacterRankScope::All => {
            let start = u32::from(data.page.saturating_sub(1)) * 20 + 1;
            let end = start + data.rows.len().saturating_sub(1) as u32;
            format!(
                "公开总榜第 {} 页（第 {}–{} 名）· 按{}降序排列",
                data.page,
                start,
                end,
                data.metric.label()
            )
        }
    };
    draw_rank_hero_self_strip(hero, fonts, Rect::new(x, y, w, h), telemetry, &summary);
}

fn draw_hero_telemetry_wing(
    hero: &mut Canvas,
    fonts: &FontBook,
    data: &CharacterRankCardData,
    wing_x: f32,
    cw: f32,
    ch: f32,
) {
    let panel_rect = Rect::new(wing_x, 16.0, cw - wing_x - 16.0, ch - 32.0);
    let wing_bg = LinearGradient::vertical(
        panel_rect.y,
        panel_rect.bottom(),
        Color::rgba(14, 18, 30, 168),
        Color::rgba(10, 13, 24, 198),
    );
    hero.fill_linear_gradient(panel_rect, Radius::uniform(16.0), &wing_bg);
    hero.stroke_rounded_rect(
        panel_rect,
        Radius::uniform(16.0),
        Stroke::new(1.1, Color::rgba(242, 204, 114, 125)),
    );

    let px = panel_rect.x + 18.0;
    let inner_w = panel_rect.width - 36.0;

    // 顶部主 KPI：榜首期望 / 榜首评分 + 榜首配置小标签
    let (top_label, top_val, top_unit) = match data.metric {
        CharacterRankMetric::Damage => {
            let top = data.top_expected();
            let s = if top > 0.0 {
                format_thousands(top.round() as u64)
            } else {
                "--".to_owned()
            };
            ("榜首期望基准", s, "")
        }
        CharacterRankMetric::Score => {
            let top = data.top_score();
            let s = if top > 0.0 {
                format!("{top:.1}")
            } else {
                "--".to_owned()
            };
            ("榜首声骸评分", s, "分")
        }
    };

    hero.draw_text_fast(
        fonts,
        top_label,
        px,
        panel_rect.y + 26.0,
        &TextStyle::new(13.5, Color::rgba(214, 224, 242, 228))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );
    if let Some(first) = data.rows.first() {
        let cfg = match (first.chain, first.weapon_rank) {
            (Some(c), Some(r)) => Some(format!("榜首 {c}链 · 精{r}")),
            (Some(c), None) => Some(format!("榜首 {c}链")),
            _ => None,
        };
        if let Some(cfg_text) = cfg {
            let st = TextStyle::new(12.0, Color::from_hex(0xFFE49A))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center);
            let bw = fonts.measure_fast(&cfg_text, &st).width + 18.0;
            let brect = Rect::new(px + inner_w - bw, panel_rect.y + 14.0, bw, 23.0);
            hero.fill_rounded_rect(brect, Radius::uniform(11.5), Color::rgba(246, 206, 108, 34));
            hero.stroke_rounded_rect(
                brect,
                Radius::uniform(11.5),
                Stroke::new(0.9, Color::rgba(246, 206, 108, 130)),
            );
            hero.draw_text_fast(fonts, &cfg_text, brect.x + bw * 0.5, brect.y + 11.5, &st);
        }
    }

    draw_num_then_unit_left(
        hero,
        fonts,
        &top_val,
        top_unit,
        px,
        panel_rect.y + 68.0,
        37.0,
        15.5,
        Color::from_hex(0xFFE394),
        Color::rgba(226, 232, 244, 215),
    );

    // 底部双均线卡片：平均声骸分 + 平均期望伤害
    let card_y = panel_rect.y + 106.0;
    let card_h = panel_rect.height - 122.0;
    let gap = 10.0;
    let card_w = (inner_w - gap) * 0.5;

    let (avg_sc_title, avg_dm_title) = match data.scope {
        CharacterRankScope::Group => ("群平均声骸分", "群平均伤害"),
        CharacterRankScope::Bot => ("本机平均声骸分", "本机平均伤害"),
        CharacterRankScope::All => ("本页平均声骸分", "本页平均伤害"),
    };

    // 左卡：平均声骸分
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
        avg_sc_title,
        left_card.x + 12.0,
        left_card.y + 24.0,
        &TextStyle::new(12.5, Color::rgba(202, 218, 240, 225))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );
    let avg_sc_str = data
        .effective_avg_score()
        .map(|v| format!("{v:.1}"))
        .unwrap_or_else(|| "--".to_owned());
    draw_num_then_unit_left(
        hero,
        fonts,
        &avg_sc_str,
        if avg_sc_str == "--" { "" } else { "分" },
        left_card.x + 12.0,
        left_card.y + 59.0,
        25.0,
        13.0,
        Color::from_hex(0x9ED8FF),
        Color::rgba(206, 222, 244, 210),
    );

    // 右卡：平均期望伤害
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
        avg_dm_title,
        right_card.x + 12.0,
        right_card.y + 24.0,
        &TextStyle::new(12.5, Color::rgba(202, 218, 240, 225))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );
    let avg_dm_str = data
        .effective_avg_expected()
        .map(|v| format_thousands(v.round() as u64))
        .unwrap_or_else(|| "--".to_owned());
    hero.draw_text_fast(
        fonts,
        &avg_dm_str,
        right_card.x + 12.0,
        right_card.y + 59.0,
        &TextStyle::new(24.0, Color::from_hex(0xFFF2CC))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
}

/// 裁切角色原版立绘至半身特写并对其右缘施加平滑渐隐羽化，自然融入暗底。
fn prepare_hero_portrait(art: &Image, box_w: u32, box_h: u32) -> Option<Image> {
    let src_w = art.width();
    let src_h = art.height();
    if src_w < 32 || src_h < 32 {
        return None;
    }

    let (crop_x, crop_y, crop_w, crop_h) = if src_h as f32 > src_w as f32 * 1.15 {
        let target_h = ((src_w as f32) * (box_h as f32 / box_w as f32) * 1.18)
            .round()
            .min(src_h as f32) as u32;
        let top_offset = ((src_h as f32) * 0.04).round() as u32;
        let cy = top_offset.min(src_h.saturating_sub(target_h));
        (0, cy, src_w, target_h.max(32))
    } else {
        let target_ratio = box_w as f32 / box_h as f32;
        let src_ratio = src_w as f32 / src_h as f32;
        if src_ratio > target_ratio {
            let tw = ((src_h as f32) * target_ratio).round().min(src_w as f32) as u32;
            let cx = (src_w.saturating_sub(tw)) / 2;
            (cx, 0, tw.max(32), src_h)
        } else {
            let th = ((src_w as f32) / target_ratio).round().min(src_h as f32) as u32;
            let cy = ((src_h.saturating_sub(th)) as f32 * 0.2).round() as u32;
            (0, cy, src_w, th.max(32))
        }
    };

    let cropped = art.crop(crop_x, crop_y, crop_w, crop_h).ok()?;
    let resized = cropped
        .resize_fit(box_w, box_h, FitMode::Cover, ResizeFilter::Lanczos3)
        .ok()?;

    let w = resized.width();
    let h = resized.height();
    let mut rgba = resized.to_rgba8();
    let fade_start = (w as f32 * 0.62) as usize;
    let fade_span = (w as usize).saturating_sub(fade_start).max(1) as f32;
    for y in 0..h as usize {
        for x in fade_start..w as usize {
            let t = ((x - fade_start) as f32 / fade_span).clamp(0.0, 1.0);
            let keep = (1.0 - t * t * (3.0 - 2.0 * t)).clamp(0.0, 1.0);
            let idx = (y * w as usize + x) * 4 + 3;
            rgba[idx] = ((rgba[idx] as f32) * keep).round() as u8;
        }
    }
    Image::from_rgba8(w, h, rgba).ok()
}

// ──────────────────────────── 表头与榜单行 ────────────────────────────

fn draw_rank_table_header(
    canvas: &mut Canvas,
    fonts: &FontBook,
    metric: CharacterRankMetric,
    y: f32,
) {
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
        "漂泊者 · 共鸣链",
        rect.x + 164.0,
        cy,
        &TextStyle::new(15.0, label_col)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        "武器 · 等级 · 精炼",
        rect.x + 484.0,
        cy,
        &TextStyle::new(15.0, label_col)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        "合鸣套装",
        rect.x + 634.0,
        cy,
        &TextStyle::new(15.0, label_col)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        if metric == CharacterRankMetric::Score {
            "声骸评分 ★"
        } else {
            "声骸评分"
        },
        rect.x + 794.0,
        cy,
        &TextStyle::new(
            15.0,
            if metric == CharacterRankMetric::Score {
                gold_col
            } else {
                label_col
            },
        )
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        if metric == CharacterRankMetric::Damage {
            "期望伤害 ★"
        } else {
            "期望伤害"
        },
        rect.x + rect.width - 18.0,
        cy,
        &TextStyle::new(
            15.0,
            if metric == CharacterRankMetric::Damage {
                gold_col
            } else {
                label_col
            },
        )
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::RightCenter),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_rank_row(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    rect: Rect,
    row: &CharacterRankRowView,
    metric: CharacterRankMetric,
    top_expected: f64,
    top_score: f64,
    avg_expected: Option<f64>,
    avg_score: Option<f64>,
    player_avatar: Option<&Image>,
    weapon_icon: Option<&Image>,
    sonata_icon: Option<&Image>,
    is_self_dock: bool,
) {
    let is_top3 = !is_self_dock && row.rank <= 3;
    draw_row_shell(canvas, rect, row.rank, row.is_self, is_self_dock);

    let cy = rect.y + rect.height * 0.5;
    draw_rank_badge(canvas, fonts, rect.x + 36.0, cy, row.rank, is_self_dock);

    // 1. 圆形玩家头像 + 金/银/铜段位外环 + 右侧 6 段弧形共鸣链刻度（与 ww练度 同源）
    let avatar_cx = rect.x + 106.0;
    let avatar_d = if !is_self_dock && row.rank == 1 {
        76.0
    } else if is_top3 {
        74.0
    } else {
        70.0
    };
    draw_player_avatar(
        canvas,
        fonts,
        avatar_cx,
        cy,
        avatar_d,
        row,
        player_avatar,
        is_self_dock,
    );
    if let Some(chain) = row.chain {
        draw_chain_arc_gauge(canvas, avatar_cx, cy, avatar_d * 0.5 + 8.5, 4.4, chain);
    }

    // 2. 漂泊者身份块：昵称 + 区服胶囊/UID/角色等级 + 来源机器人（bot: xxx）
    let info_x = rect.x + 164.0;
    let info_right = rect.x + 386.0;
    let has_bot = row.bot_alias.is_some();
    let top_y = if has_bot {
        rect.y + rect.height * 0.25
    } else {
        rect.y + rect.height * 0.35
    };
    let sub_y = if has_bot {
        rect.y + rect.height * 0.52
    } else {
        rect.y + rect.height * 0.70
    };

    if let Some(name) = &row.display_name {
        let badge_reserve = if row.is_self { 48.0 } else { 0.0 };
        let name_max_w = (info_right - info_x - badge_reserve).max(96.0);
        let name_sz = if is_top3 { 19.5 } else { 18.0 };
        let name_style = TextStyle::new(name_sz, Color::from_hex(0x141C2B))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter)
            .max_width(name_max_w)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 });
        canvas.draw_text_fast(fonts, name, info_x, top_y, &name_style);

        if row.is_self {
            let nw = fonts.measure_fast(name, &name_style).width.min(name_max_w);
            draw_pill_tag(
                canvas,
                fonts,
                "本人",
                info_x + nw + 6.0,
                top_y - 10.5,
                21.0,
                11.2,
                Color::from_hex(0x7A4B04),
                Color::from_hex(0xFDF0CC),
                Color::from_hex(0xD89A28),
            );
        }

        let mut sx = info_x;
        let rw = draw_region_pill(canvas, fonts, &row.uid, sx, sub_y);
        if rw > 0.0 {
            sx += rw + 5.0;
        }
        let uid_col = if row.is_self {
            Color::from_hex(0xC62C52)
        } else {
            Color::from_hex(0x637188)
        };
        let uid_text = format!("UID {}", row.uid);
        let uid_style = TextStyle::new(12.8, uid_col)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter);
        canvas.draw_text_fast(fonts, &uid_text, sx, sub_y, &uid_style);
        if let Some(lv) = row.level {
            let uw = fonts.measure_fast(&uid_text, &uid_style).width;
            if sx + uw + 44.0 <= info_right {
                draw_level_chip(canvas, fonts, sx + uw + 5.0, sub_y, lv);
            }
        }
    } else {
        // 群排行无游戏昵称：直接放大加粗 UID 为主视觉，配区服、等级与「本人」微标。
        let uid_sz = if is_top3 { 19.5 } else { 18.0 };
        let uid_style = TextStyle::new(uid_sz, Color::from_hex(0x141C2B))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        canvas.draw_text_fast(fonts, &row.uid, info_x, top_y, &uid_style);
        let uw = fonts.measure_fast(&row.uid, &uid_style).width;
        if row.is_self && info_x + uw + 48.0 <= info_right {
            draw_pill_tag(
                canvas,
                fonts,
                "本人",
                info_x + uw + 6.0,
                top_y - 10.5,
                21.0,
                11.2,
                Color::from_hex(0x7A4B04),
                Color::from_hex(0xFDF0CC),
                Color::from_hex(0xD89A28),
            );
        }

        let mut sx = info_x;
        let rw = draw_region_pill(canvas, fonts, &row.uid, sx, sub_y);
        if rw > 0.0 {
            sx += rw + 6.0;
        }
        if let Some(lv) = row.level {
            draw_level_chip(canvas, fonts, sx, sub_y, lv);
        }
    }

    if let Some(alias) = row.bot_alias.as_deref() {
        let bot_y = rect.y + rect.height * 0.79;
        draw_bot_alias_pill(canvas, fonts, alias, info_x, bot_y, info_right - info_x);
    }

    // 3. 武器方形圆角大图 + 5 段竖向精炼刻度 + 武器名称/等级/精炼（补齐原版 weapon_level）
    let icon_sz = if !is_self_dock && row.rank == 1 {
        76.0
    } else if is_top3 {
        74.0
    } else {
        70.0
    };
    let gear_x = rect.x + 394.0;
    let icon_rect = Rect::new(
        gear_x,
        rect.y + (rect.height - icon_sz) * 0.5,
        icon_sz,
        icon_sz,
    );
    draw_weapon_square(
        canvas,
        fonts,
        icon_rect,
        &row.weapon_name,
        row.weapon_star,
        weapon_icon,
    );
    if let Some(wr) = row.weapon_rank {
        draw_vertical_refinement_gauge(
            canvas,
            icon_rect.right() + 5.0,
            icon_rect.y + 8.0,
            icon_rect.height - 16.0,
            wr,
        );
    }
    let wtext_x = icon_rect.right() + 18.0;
    let wtext_max_w = (rect.x + 586.0 - wtext_x).max(68.0);
    canvas.draw_text_fast(
        fonts,
        &row.weapon_name,
        wtext_x,
        cy - 18.0,
        &TextStyle::new(14.0, Color::from_hex(0x1C273B))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter)
            .max_width(wtext_max_w)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );
    let wlv_text = row
        .weapon_level
        .map(|lv| format!("Lv.{lv}/90"))
        .unwrap_or_else(|| "Lv.--".to_owned());
    canvas.draw_text_fast(
        fonts,
        &wlv_text,
        wtext_x,
        cy + 3.0,
        &TextStyle::new(12.2, Color::from_hex(0x5E6C82))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );
    if let Some(wr) = row.weapon_rank {
        let (r_bg, r_fg) = match wr {
            5 => (Color::from_hex(0xC67B0C), Color::WHITE),
            4 => (Color::from_hex(0x7642CC), Color::WHITE),
            3 => (Color::from_hex(0x286AD0), Color::WHITE),
            2 => (Color::from_hex(0x1B7D5A), Color::WHITE),
            _ => (Color::from_hex(0x475569), Color::WHITE),
        };
        let pill = Rect::new(wtext_x, cy + 14.0, 34.0, 17.5);
        canvas.fill_rounded_rect(pill, Radius::uniform(5.5), r_bg);
        canvas.draw_text_fast(
            fonts,
            &format!("精{wr}"),
            pill.x + 17.0,
            pill.y + 8.75,
            &TextStyle::new(10.8, r_fg)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }

    // 4. 官方高清合鸣套装真图标（无黑圈，直接大图贴片）+ 名称
    draw_sonata_cell(
        canvas,
        fonts,
        rect.x + 634.0,
        rect.y,
        rect.height,
        is_top3,
        row.sonata.as_deref(),
        sonata_icon,
    );

    // 5. 声骸评分 + 官方高精棱镜评级徽章
    let score_primary = metric == CharacterRankMetric::Score;
    let score_left = rect.x + 696.0;
    if let Some(grade) = &row.grade {
        draw_grade_medallion(
            canvas,
            fonts,
            palette,
            score_left + 30.0,
            cy,
            if is_top3 || score_primary { 30.0 } else { 28.0 },
            grade,
        );
    }
    let score_num_x = score_left + 68.0;
    if let Some(sc) = row.score {
        let sc_str = format!("{sc:.1}");
        let sc_col = row
            .grade
            .as_deref()
            .map(|g| grade_palette(g, palette).2)
            .unwrap_or_else(|| Color::from_hex(0x1C273B));
        let num_y = if score_primary {
            rect.y + rect.height * 0.34
        } else {
            cy
        };
        draw_num_then_unit_left(
            canvas,
            fonts,
            &sc_str,
            "分",
            score_num_x,
            num_y,
            if score_primary {
                if is_top3 { 27.5 } else { 25.0 }
            } else if is_top3 {
                23.5
            } else {
                21.5
            },
            13.0,
            sc_col,
            Color::from_hex(0x6E7B91),
        );
        if score_primary && top_score > 0.0 {
            let bw = 114.0;
            let by = rect.y + rect.height * 0.62;
            draw_metric_bar(
                canvas,
                Rect::new(score_num_x, by, bw, 6.5),
                sc / top_score,
                sc_col,
            );
            if let Some(avg) = avg_score.filter(|&a| a > 0.0) {
                let pct = ((sc - avg) / avg) * 100.0;
                let (label, col) = format_vs_avg_short(pct);
                canvas.draw_text_fast(
                    fonts,
                    &label,
                    score_num_x,
                    rect.y + rect.height * 0.82,
                    &TextStyle::new(11.5, col)
                        .weight(FontWeight::SemiBold)
                        .anchor(TextAnchor::LeftCenter),
                );
            }
        }
    } else {
        canvas.draw_text_fast(
            fonts,
            "--",
            score_num_x,
            cy,
            &TextStyle::new(20.0, Color::from_hex(0xB4BCCB))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
    }

    // 6. 期望伤害 / 核心数值 + 相对榜首进度条 + 每行独立期望招式名/均线差值
    let dmg_primary = metric == CharacterRankMetric::Damage;
    let dmg_right = rect.x + rect.width - 18.0;
    let dmg_bar_w = 192.0;
    let dmg_bar_x = dmg_right - dmg_bar_w;
    if let Some(exp) = row.expected {
        let exp_str = format_thousands(exp.round() as u64);
        let ratio = if top_expected > 0.0 {
            (exp / top_expected).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let exp_col = if dmg_primary {
            if is_top3 || ratio >= 0.90 {
                Color::from_hex(0xC62C52)
            } else if ratio >= 0.72 {
                Color::from_hex(0xC67B0C)
            } else {
                Color::from_hex(0x286AD0)
            }
        } else {
            Color::from_hex(0x2A364C)
        };
        let num_y = if dmg_primary {
            rect.y + rect.height * 0.32
        } else if row.expected_name.is_some() {
            rect.y + rect.height * 0.38
        } else {
            cy
        };
        canvas.draw_text_fast(
            fonts,
            &exp_str,
            dmg_right,
            num_y,
            &TextStyle::new(
                if dmg_primary {
                    if is_top3 { 29.5 } else { 26.5 }
                } else if is_top3 {
                    23.5
                } else {
                    21.5
                },
                exp_col,
            )
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter),
        );
        if dmg_primary && top_expected > 0.0 {
            let by = rect.y + rect.height * 0.58;
            draw_metric_bar(
                canvas,
                Rect::new(dmg_bar_x, by, dmg_bar_w, 7.0),
                ratio,
                exp_col,
            );
            let sub_info_y = rect.y + rect.height * 0.81;
            if let Some(exp_name) = row.expected_name.as_deref() {
                canvas.draw_text_fast(
                    fonts,
                    exp_name,
                    dmg_bar_x,
                    sub_info_y,
                    &TextStyle::new(11.4, Color::from_hex(0x617089))
                        .weight(FontWeight::SemiBold)
                        .anchor(TextAnchor::LeftCenter)
                        .max_width(114.0)
                        .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
                );
            } else {
                let pct_of_top = format!("{:.1}%", ratio * 100.0);
                canvas.draw_text_fast(
                    fonts,
                    &pct_of_top,
                    dmg_bar_x,
                    sub_info_y,
                    &TextStyle::new(12.0, Color::from_hex(0x6D7B92))
                        .family(NUM_FONT_FAMILY)
                        .weight(FontWeight::SemiBold)
                        .anchor(TextAnchor::LeftCenter),
                );
            }
            if !is_self_dock && row.rank == 1 {
                canvas.draw_text_fast(
                    fonts,
                    "榜首基准",
                    dmg_right,
                    sub_info_y,
                    &TextStyle::new(11.6, Color::from_hex(0xB4730A))
                        .weight(FontWeight::Bold)
                        .anchor(TextAnchor::RightCenter),
                );
            } else if let Some(avg) = avg_expected.filter(|&a| a > 0.0) {
                let pct = ((exp - avg) / avg) * 100.0;
                let (label, col) = format_vs_avg_short(pct);
                canvas.draw_text_fast(
                    fonts,
                    &label,
                    dmg_right,
                    sub_info_y,
                    &TextStyle::new(11.6, col)
                        .weight(FontWeight::SemiBold)
                        .anchor(TextAnchor::RightCenter),
                );
            }
        } else if let Some(exp_name) = row.expected_name.as_deref() {
            canvas.draw_text_fast(
                fonts,
                exp_name,
                dmg_right,
                rect.y + rect.height * 0.72,
                &TextStyle::new(11.6, Color::from_hex(0x617089))
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::RightCenter)
                    .max_width(dmg_bar_w)
                    .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
            );
        }
    } else {
        canvas.draw_text_fast(
            fonts,
            "--",
            dmg_right,
            cy,
            &TextStyle::new(22.0, Color::from_hex(0xB4BCCB))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter),
        );
    }
}

fn draw_self_divider(
    canvas: &mut Canvas,
    fonts: &FontBook,
    y: f32,
    rank: u32,
    prev_gap: Option<f64>,
    metric: CharacterRankMetric,
) {
    let cy = y + 19.0;
    let label = match prev_gap {
        Some(gap) if rank > 1 => format!(
            "我的当前排名 · 第 {rank} 名 · 距第 {} 名差 {}",
            rank - 1,
            format_metric_gap(gap, metric)
        ),
        _ => format!("我的当前排名 · 第 {rank} 名"),
    };
    let style = TextStyle::new(14.5, Color::from_hex(0x9E6006))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let lw = fonts.measure_fast(&label, &style).width;
    let cx = MARGIN_X + CONTENT_W * 0.5;
    let line_col = Color::rgba(214, 152, 28, 115);

    canvas.stroke_line(
        Point::new(MARGIN_X + 12.0, cy),
        Point::new(cx - lw * 0.5 - 24.0, cy),
        Stroke::new(1.2, line_col),
    );
    canvas.stroke_line(
        Point::new(cx + lw * 0.5 + 24.0, cy),
        Point::new(MARGIN_X + CONTENT_W - 12.0, cy),
        Stroke::new(1.2, line_col),
    );
    let pill = Rect::new(cx - lw * 0.5 - 18.0, cy - 13.5, lw + 36.0, 27.0);
    canvas.fill_rounded_rect(pill, Radius::uniform(13.5), Color::from_hex(0xFDF2D4));
    canvas.stroke_rounded_rect(pill, Radius::uniform(13.5), Stroke::new(1.0, line_col));
    canvas.draw_text_fast(fonts, &label, cx, cy, &style);
}

// ──────────────────────────── 视觉微件辅助 ────────────────────────────

/// 绘制圆形玩家头像：真实头像抗锯齿圆形裁切，缺省时以精致渐变首字圆徽兜底；前三名加金属外环，榜首加迷你金冠。
#[allow(clippy::too_many_arguments)]
fn draw_player_avatar(
    canvas: &mut Canvas,
    fonts: &FontBook,
    cx: f32,
    cy: f32,
    diameter: f32,
    row: &CharacterRankRowView,
    avatar: Option<&Image>,
    is_self_dock: bool,
) {
    let radius = diameter * 0.5;
    let is_top1 = !is_self_dock && row.rank == 1;
    let is_top2 = !is_self_dock && row.rank == 2;
    let is_top3 = !is_self_dock && row.rank == 3;

    let (ring_col, ring_w, halo_col) = if is_top1 {
        (
            Color::from_hex(0xE2A120),
            2.8,
            Some(Color::rgba(232, 174, 46, 52)),
        )
    } else if is_top2 {
        (
            Color::from_hex(0x7B92B2),
            2.4,
            Some(Color::rgba(123, 146, 178, 42)),
        )
    } else if is_top3 {
        (
            Color::from_hex(0xC2743E),
            2.4,
            Some(Color::rgba(194, 116, 62, 42)),
        )
    } else if row.is_self || is_self_dock {
        (
            Color::from_hex(0xD89618),
            2.1,
            Some(Color::rgba(216, 150, 24, 34)),
        )
    } else {
        (Color::rgba(36, 52, 82, 58), 1.4, None)
    };

    if let Some(halo) = halo_col {
        canvas.fill_circle(cx, cy, radius + 4.0, halo);
    }

    let inner_d = (diameter - ring_w * 2.0).max(20.0).round() as u32;
    if let Some(img) = avatar
        && let Some(circ) = prepare_circular_avatar(img, inner_d)
    {
        canvas.fill_circle(cx, cy, radius - 0.5, Color::from_hex(0x182032));
        canvas.paste(
            &circ,
            (cx - circ.width() as f32 * 0.5).round() as i32,
            (cy - circ.height() as f32 * 0.5).round() as i32,
        );
    } else {
        // 无原生头像时，根据 UID 稳定挑选雅致暗色渐变底并绘制首字/尾号圆徽。
        let (bg_col, fg_col) = monogram_palette(&row.uid);
        canvas.fill_circle(cx, cy, radius - 0.5, bg_col);
        canvas.stroke_circle(
            cx,
            cy,
            radius - 4.0,
            Stroke::new(0.8, Color::rgba(255, 255, 255, 38)),
        );
        if let Some(ch) = row.display_name.as_deref().and_then(|s| s.chars().next()) {
            canvas.draw_text_fast(
                fonts,
                &ch.to_string(),
                cx,
                cy,
                &TextStyle::new(diameter * 0.40, fg_col)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        } else {
            let tail = suffix_uid_n(&row.uid, 2);
            canvas.draw_text_fast(
                fonts,
                &tail,
                cx,
                cy - 0.5,
                &TextStyle::new(diameter * 0.34, fg_col)
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }
    }

    canvas.stroke_circle(cx, cy, radius, Stroke::new(ring_w, ring_col));

    // 榜首头像顶部嵌一枚精致小金冠（紧扣头像上沿，保证不越出卡片上边界）
    if is_top1 && let Some(crown) = gold_crown_svg() {
        let px = (cx - crown.width() as f32 * 0.5).round() as i32;
        let py = (cy - radius - crown.height() as f32 * 0.55).round() as i32;
        canvas.paste(crown.as_image(), px, py);
    }
}

/// 将任意比例头像裁切为正方形并施加抗锯齿圆形透明遮罩。
fn prepare_circular_avatar(img: &Image, diameter: u32) -> Option<Image> {
    let resized = img
        .resize_fit(diameter, diameter, FitMode::Cover, ResizeFilter::Lanczos3)
        .ok()?;
    let w = resized.width();
    let h = resized.height();
    let mut rgba = resized.to_rgba8();
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let r = (w.min(h) as f32) * 0.5;
    let edge = 1.25f32;
    for y in 0..h as usize {
        for x in 0..w as usize {
            let dx = (x as f32 + 0.5) - cx;
            let dy = (y as f32 + 0.5) - cy;
            let d = (dx * dx + dy * dy).sqrt();
            let idx = (y * w as usize + x) * 4 + 3;
            if d >= r {
                rgba[idx] = 0;
            } else if d > r - edge {
                let t = ((r - d) / edge).clamp(0.0, 1.0);
                let smooth = t * t * (3.0 - 2.0 * t);
                rgba[idx] = ((rgba[idx] as f32) * smooth).round() as u8;
            }
        }
    }
    Image::from_rgba8(w, h, rgba).ok()
}

#[allow(clippy::too_many_arguments)]
fn draw_sonata_cell(
    canvas: &mut Canvas,
    fonts: &FontBook,
    cx: f32,
    row_y: f32,
    row_h: f32,
    is_top3: bool,
    sonata: Option<&str>,
    icon: Option<&Image>,
) {
    let Some(name) = sonata else {
        canvas.draw_text_fast(
            fonts,
            "--",
            cx,
            row_y + row_h * 0.5,
            &TextStyle::new(16.0, Color::from_hex(0xB4BCCB))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::Center),
        );
        return;
    };

    if let Some(img) = icon {
        let icon_px = if is_top3 { 60u32 } else { 56u32 };
        let icon_r = icon_px as f32 * 0.5;
        let icon_cy = row_y + icon_r + 8.0;
        // 合鸣素材本身已是完整彩色圆形纹章，直接大图贴片并配极轻柔投影，不再外加黑圈。
        canvas.fill_circle(cx, icon_cy + 2.0, icon_r - 1.0, Color::rgba(18, 28, 48, 26));
        if let Ok(resized) =
            img.resize_fit(icon_px, icon_px, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            canvas.paste(
                &resized,
                (cx - resized.width() as f32 * 0.5).round() as i32,
                (icon_cy - resized.height() as f32 * 0.5).round() as i32,
            );
        }
        canvas.draw_text_fast(
            fonts,
            name,
            cx,
            row_y + row_h - 14.0,
            &TextStyle::new(13.5, Color::from_hex(0x2D3B54))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center)
                .max_width(134.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
    } else {
        let pw = 112.0;
        let ph = 32.0;
        let prect = Rect::new(cx - pw * 0.5, row_y + (row_h - ph) * 0.5, pw, ph);
        canvas.fill_rounded_rect(prect, Radius::uniform(9.0), Color::from_hex(0xF2F5FA));
        canvas.stroke_rounded_rect(
            prect,
            Radius::uniform(9.0),
            Stroke::new(0.9, Color::rgba(32, 48, 78, 28)),
        );
        canvas.draw_text_fast(
            fonts,
            name,
            cx,
            row_y + row_h * 0.5,
            &TextStyle::new(13.5, Color::from_hex(0x3A4862))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::Center)
                .max_width(pw - 12.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
    }
}

fn draw_level_chip(canvas: &mut Canvas, fonts: &FontBook, x: f32, cy: f32, level: u32) {
    let lv_text = format!("Lv.{level}");
    let lv_style = TextStyle::new(12.5, Color::from_hex(0x3B4A62))
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let lv_w = fonts.measure_fast(&lv_text, &lv_style).width + 14.0;
    let lv_rect = Rect::new(x, cy - 10.0, lv_w, 20.0);
    canvas.fill_rounded_rect(lv_rect, Radius::uniform(6.0), Color::from_hex(0xEEF2F8));
    canvas.draw_text_fast(fonts, &lv_text, x + lv_w * 0.5, cy - 0.3, &lv_style);
}

fn draw_row_shell(canvas: &mut Canvas, rect: Rect, rank: u32, is_self: bool, is_self_dock: bool) {
    let is_top3 = !is_self_dock && rank <= 3;
    let accent = if is_self_dock {
        Color::from_hex(0xD89618)
    } else {
        match rank {
            1 => Color::from_hex(0xD89618),
            2 => Color::from_hex(0x6D82A0),
            3 => Color::from_hex(0xB86D3A),
            _ => Color::rgba(28, 42, 68, 26),
        }
    };
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.5, rect.y + 4.0, rect.width, rect.height),
        Radius::uniform(16.0),
        if is_self_dock || rank == 1 {
            Color::rgba(196, 134, 18, 30)
        } else if is_top3 {
            Color::rgba(24, 34, 56, 22)
        } else {
            Color::rgba(18, 26, 44, 14)
        },
    );

    if is_top3 {
        let (left_col, right_col) = match rank {
            1 => (Color::from_hex(0xFFF9E8), Color::from_hex(0xFFFDF8)),
            2 => (Color::from_hex(0xF3F7FE), Color::from_hex(0xFCFDFE)),
            _ => (Color::from_hex(0xFDF5EE), Color::from_hex(0xFFFDFB)),
        };
        let grad = LinearGradient::horizontal(rect.x, rect.x + rect.width, left_col, right_col);
        canvas.fill_linear_gradient(rect, Radius::uniform(16.0), &grad);
    } else {
        let bg = if is_self_dock || is_self {
            Color::from_hex(0xFFF9EB)
        } else if rank.is_multiple_of(2) {
            Color::from_hex(0xFBFBFD)
        } else {
            Color::WHITE
        };
        canvas.fill_rounded_rect(rect, Radius::uniform(16.0), bg);
    }

    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(16.0),
        Stroke::new(
            if is_self_dock || rank == 1 {
                1.75
            } else if is_top3 || is_self {
                1.4
            } else {
                0.95
            },
            if is_self_dock || is_self {
                Color::from_hex(0xD89618).with_opacity(0.76)
            } else if is_top3 {
                accent.with_opacity(if rank == 1 { 0.76 } else { 0.56 })
            } else {
                Color::rgba(28, 42, 68, 24)
            },
        ),
    );
}

fn draw_rank_badge(
    canvas: &mut Canvas,
    fonts: &FontBook,
    cx: f32,
    cy: f32,
    rank: u32,
    is_self_dock: bool,
) {
    if !is_self_dock && rank <= 3 {
        let (accent, top_col, bot_col, fg) = match rank {
            1 => (
                Color::from_hex(0xD28D12),
                Color::from_hex(0xFDE28A),
                Color::from_hex(0xEEB93A),
                Color::from_hex(0x2A1A02),
            ),
            2 => (
                Color::from_hex(0x6D82A0),
                Color::from_hex(0xEAEFF7),
                Color::from_hex(0xC9D5E7),
                Color::from_hex(0x1E2A3D),
            ),
            _ => (
                Color::from_hex(0xB86D3A),
                Color::from_hex(0xF7D9BF),
                Color::from_hex(0xDFAA7E),
                Color::from_hex(0x2E1606),
            ),
        };
        let sz = 44.0;
        let mrect = Rect::new(cx - sz * 0.5, cy - sz * 0.5, sz, sz);
        let grad = LinearGradient::vertical(mrect.y, mrect.y + sz, top_col, bot_col);
        canvas.fill_linear_gradient(mrect, Radius::uniform(12.5), &grad);
        canvas.stroke_rounded_rect(
            mrect,
            Radius::uniform(12.5),
            Stroke::new(1.3, accent.with_opacity(0.88)),
        );
        canvas.draw_text_fast(
            fonts,
            &rank.to_string(),
            cx,
            cy - 0.5,
            &TextStyle::new(23.0, fg)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    } else {
        let label = if rank < 100 {
            format!("{rank:02}")
        } else {
            rank.to_string()
        };
        canvas.draw_text_fast(
            fonts,
            &label,
            cx,
            cy - 0.5,
            &TextStyle::new(
                if rank >= 100 { 18.0 } else { 21.5 },
                if is_self_dock {
                    Color::from_hex(0xB26E06)
                } else {
                    Color::from_hex(0x55627A)
                },
            )
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
        );
    }
}

fn draw_weapon_square(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    weapon_name: &str,
    star_level: u32,
    icon: Option<&Image>,
) {
    let is_five = star_level >= 5;
    let accent = if is_five {
        Color::from_hex(0xDF9E2A)
    } else {
        Color::from_hex(0x8C5BE0)
    };
    let bg = LinearGradient::vertical(
        rect.y,
        rect.y + rect.height,
        if is_five {
            Color::from_hex(0x2A2318)
        } else {
            Color::from_hex(0x231C33)
        },
        Color::from_hex(0x171C2B),
    );
    canvas.fill_linear_gradient(rect, Radius::uniform(12.0), &bg);

    if let Some(img) = icon {
        let pad = 1u32;
        let max_s = (rect.width.round() as u32).saturating_sub(pad * 2).max(16);
        if let Ok(resized) = img.resize_fit(max_s, max_s, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            let px = (rect.x + (rect.width - resized.width() as f32) * 0.5).round() as i32;
            let py = (rect.y + (rect.height - resized.height() as f32) * 0.5).round() as i32;
            canvas.paste(&resized, px, py);
        }
    } else if let Some(ch) = weapon_name.chars().next() {
        canvas.draw_text_fast(
            fonts,
            &ch.to_string(),
            rect.x + rect.width * 0.5,
            rect.y + rect.height * 0.5,
            &TextStyle::new(22.0, Color::rgba(232, 236, 246, 200))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }

    canvas.fill_rounded_rect(
        Rect::new(rect.x + 10.0, rect.y, rect.width - 20.0, 2.8),
        Radius::uniform(1.4),
        accent,
    );
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(12.0),
        Stroke::new(1.1, accent.with_opacity(0.62)),
    );
}

fn draw_metric_bar(canvas: &mut Canvas, rect: Rect, ratio: f64, color: Color) {
    let r = rect.height * 0.5;
    canvas.fill_rounded_rect(rect, Radius::uniform(r), Color::rgba(28, 42, 68, 22));
    let clamped = ratio.clamp(0.0, 1.0) as f32;
    if clamped > 0.01 {
        let fw = (rect.width * clamped).max(rect.height + 2.0);
        let grad = LinearGradient::horizontal(rect.x, rect.x + fw, color.with_opacity(0.75), color);
        canvas.fill_linear_gradient(
            Rect::new(rect.x, rect.y, fw, rect.height),
            Radius::uniform(r),
            &grad,
        );
    }
}

fn draw_section_bar(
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

#[allow(clippy::too_many_arguments)]
fn draw_pill_tag(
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
    let w = fonts.measure_fast(text, &style).width + 20.0;
    let rect = Rect::new(x, y, w, height);
    canvas.fill_rounded_rect(rect, Radius::uniform(height * 0.5), bg);
    canvas.stroke_rounded_rect(rect, Radius::uniform(height * 0.5), Stroke::new(1.0, bd));
    canvas.draw_text_fast(fonts, text, rect.x + w * 0.5, rect.y + height * 0.5, &style);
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
    let nstyle = TextStyle::new(num_size, num_col)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, num, x, cy - 0.5, &nstyle);
    if unit.is_empty() {
        return;
    }
    let nw = fonts.measure_fast(num, &nstyle).width;
    let ustyle = TextStyle::new(unit_size, unit_col)
        .weight(FontWeight::Medium)
        .anchor(TextAnchor::LeftCenter);
    let gap = if num_size >= 26.0 { 4.5 } else { 2.5 };
    let y_off = if num_size >= 26.0 { 4.5 } else { 1.5 };
    canvas.draw_text_fast(fonts, unit, x + nw + gap, cy + y_off, &ustyle);
}

fn draw_empty_panel(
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
        rect.y + 110.0,
        &TextStyle::new(15.0, Color::from_hex(0x687488))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
}

// ──────────────────────────── 元数据与格式辅助 ────────────────────────────

fn row_height_for_rank(rank: u32) -> f32 {
    match rank {
        1 => ROW_H_TOP1,
        2 | 3 => ROW_H_TOP23,
        _ => ROW_H,
    }
}

fn rows_block_height(rows: &[CharacterRankRowView]) -> f32 {
    if rows.is_empty() {
        return 0.0;
    }
    let sum: f32 = rows.iter().map(|r| row_height_for_rank(r.rank)).sum();
    sum + rows.len().saturating_sub(1) as f32 * ROW_GAP
}

fn monogram_palette(seed: &str) -> (Color, Color) {
    const PALETTES: &[(u32, u32)] = &[
        (0x283652, 0xDCE8FF),
        (0x2D3E48, 0xD2F4EE),
        (0x3D314C, 0xEFE0FF),
        (0x463628, 0xFCE8C5),
        (0x263E56, 0xD4ECFF),
        (0x3D2E3A, 0xFCDCE8),
    ];
    let hash = seed.bytes().fold(0usize, |acc, b| {
        acc.wrapping_mul(31).wrapping_add(b as usize)
    });
    let (bg, fg) = PALETTES[hash % PALETTES.len()];
    (Color::from_hex(bg), Color::from_hex(fg))
}

fn format_vs_avg_short(pct: f64) -> (String, Color) {
    let rounded = pct.round() as i64;
    if rounded > 0 {
        (format!("均线 +{rounded}%"), Color::from_hex(0x0F8A64))
    } else if rounded < 0 {
        (format!("均线 {rounded}%"), Color::from_hex(0x8A96AA))
    } else {
        ("持平均线".to_owned(), Color::from_hex(0x6C7A92))
    }
}

fn format_metric_gap(gap: f64, metric: CharacterRankMetric) -> String {
    match metric {
        CharacterRankMetric::Damage => format_thousands(gap.round() as u64),
        CharacterRankMetric::Score => format!("{gap:.1} 分"),
    }
}

fn suffix_uid_n(uid: &str, count: usize) -> String {
    let chars: Vec<char> = uid.chars().collect();
    if chars.len() <= count {
        uid.to_owned()
    } else {
        chars[chars.len() - count..].iter().collect()
    }
}
