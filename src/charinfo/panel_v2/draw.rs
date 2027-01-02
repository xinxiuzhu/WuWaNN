//! 角色面板画布布局与矢量绘制（Hero 立绘、属性与武器、1+4 声骸区、技能/共鸣链与伤害参考）。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

use anyhow::Result;
use nuono_canvas::{
    BlendMode, Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius,
    Rect, ResizeFilter, Stroke, SvgIcon, TextAlign, TextAnchor, TextOverflow, TextStyle,
};

use crate::render::{
    card_primitives::{
        SUBSTAT_MAX_ROLL_COLOR_ON_DARK, SubstatTier, format_thousands, substat_tier_accent_on_dark,
    },
    theme::{
        ElementPalette, NUM_FONT_FAMILY, ShadowSpec, cached_nine_slice_shadow, draw_diamond,
        draw_glass_panel, draw_grade_medallion, draw_nuono_footer_on_warm_backdrop,
        draw_player_capsule_header_on_warm_backdrop, draw_recessed_glass_well,
        draw_section_header_on_warm_backdrop, draw_star_row, draw_stat_glyph, echo_frame_palette,
        element_badge_image, glyph_for_stat_name, grade_palette, new_element_silk_canvas_dark,
        tint_alpha_mask, wuwann_font_book,
    },
};

use super::{
    CANVAS_WIDTH, CONTENT_W, CharacterPanelData, EchoCardData, EchoSetBadge, EchoStatItem,
    MARGIN_X, RankingStripData,
};

const MUTED_ICON_ON_DARK: Color = Color::rgba(176, 188, 206, 175);
const MUTED_TEXT_ON_DARK: Color = Color::rgba(176, 188, 206, 185);
const CARD_HAIRLINE_ON_DARK: Color = Color::rgba(255, 255, 255, 32);

/// 按传入面板数据使用默认字体库绘制完整的修长竖版角色面板画布（属性丝绸暗底 + 暗透液态玻璃卡，宽 `1200`）。
pub(crate) fn render_character_panel_v2(data: &CharacterPanelData) -> Result<Canvas> {
    render_character_panel_v2_with_fonts(data, wuwann_font_book())
}

/// 按传入面板数据与指定字体库绘制完整的修长竖版角色面板画布。
pub(crate) fn render_character_panel_v2_with_fonts(
    data: &CharacterPanelData,
    fonts: &FontBook,
) -> Result<Canvas> {
    let palette = ElementPalette::for_character_panel_liquid_glass(data.attribute_id);
    let section_header_h = 60.0;

    let header_top = 38.0;
    let hero_y = 208.0; // 与顶部玩家胶囊（底边 170）拉开 38px 呼吸间距，与顶边距对齐并避开胶囊下投影
    let hero_h = 880.0; // 标准 9:16 立绘（495 × 880）

    let echo_section_y = hero_y + hero_h + 36.0;
    let echo_summary_h = 206.0;
    let echo_grid_h = 708.0; // 首位大卡 348×708 + 右侧 2×2 各 378×345
    let echo_section_h = section_header_h + echo_summary_h + 22.0 + echo_grid_h;

    let skill_section_y = echo_section_y + echo_section_h + 34.0;
    let skill_stage_h = 592.0; // 标题内嵌拱弧左上/右上 + 浅拱六链 + 中心属性水印与纵向双固有技能 + 五核心技能星环
    let skill_section_h = skill_stage_h;

    let damage_section_y = skill_section_y + skill_section_h + 34.0;
    let damage_box_h = if data.damage_rows.is_empty() {
        0.0
    } else {
        66.0 + data.damage_rows.len() as f32 * 64.0 + 62.0
    };
    let after_damage_y = if data.damage_rows.is_empty() {
        damage_section_y
    } else {
        damage_section_y + section_header_h + damage_box_h + 26.0
    };

    let ranking_h = if data.ranking.is_some() {
        76.0 + 24.0
    } else {
        0.0
    };
    let footer_y = after_damage_y + ranking_h;
    let total_height = (footer_y + 88.0).ceil() as u32;

    let mut canvas = new_element_silk_canvas_dark(CANVAS_WIDTH, total_height, data.attribute_id)?;
    paint_portrait_ambient_bleed(&mut canvas, data.portrait.as_ref());

    // 1. 顶栏：液态玻璃玩家胶囊 + 实时刷新状态徽章 + 暖白鸣潮标志。
    let header = draw_player_capsule_header_on_warm_backdrop(
        &mut canvas,
        fonts,
        &palette,
        &data.player,
        MARGIN_X,
        header_top,
        CONTENT_W,
    );
    if let Some(badge) = &data.freshness_badge {
        if let Some(div_x) = header.levels_div_x {
            // 存在联觉/世界等级时，状态胶囊紧跟在实测 UID 右侧、等级分隔线左侧，绝不与 UID 重叠。
            let (ink, bg, border) = if badge.freshly_refreshed {
                (
                    Color::rgb(112, 240, 178),
                    Color::rgba(32, 168, 108, 44),
                    Color::rgba(112, 240, 178, 110),
                )
            } else {
                (
                    palette.text_muted,
                    palette.card_inset_bg,
                    Color::rgba(255, 255, 255, 48),
                )
            };
            let label_style = TextStyle::new(15.0, ink)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter);
            let pill_x = header.uid_right + 16.0;
            let max_w = div_x - 16.0 - pill_x;
            if let Some((fitted_label, pill_w)) = fit_freshness_badge_label(
                fonts,
                &badge.label,
                badge.freshly_refreshed,
                &label_style,
                max_w,
            ) {
                let pill_h = 28.0;
                let pill_cy = header.uid_center_y;
                let pill_rect = Rect::new(pill_x, pill_cy - pill_h / 2.0, pill_w, pill_h);
                canvas.fill_rounded_rect(pill_rect, Radius::uniform(14.0), bg);
                canvas.stroke_rounded_rect(
                    pill_rect,
                    Radius::uniform(14.0),
                    Stroke::new(1.0, border),
                );
                canvas.fill_circle(pill_rect.x + 12.0, pill_cy, 3.4, ink);
                canvas.draw_text_fast(
                    fonts,
                    &fitted_label,
                    pill_rect.x + 21.0,
                    pill_cy,
                    &label_style,
                );
            }
        } else {
            let (ink, bg, border) = if badge.freshly_refreshed {
                (
                    Color::rgb(112, 240, 178),
                    Color::rgba(14, 24, 22, 168),
                    Color::rgba(112, 240, 178, 128),
                )
            } else {
                (
                    palette.text_secondary,
                    Color::rgba(12, 18, 24, 156),
                    Color::rgba(255, 255, 255, 66),
                )
            };
            let label_style = TextStyle::new(18.5, ink)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter);
            let label_w = fonts.measure_fast(&badge.label, &label_style).width;
            let pill_w = (label_w + 46.0).clamp(148.0, 290.0);
            let pill_h = 38.0;
            let pill_right = MARGIN_X + CONTENT_W - 210.0;
            let pill_cy = header_top + 66.0;
            let pill_rect = Rect::new(pill_right - pill_w, pill_cy - pill_h / 2.0, pill_w, pill_h);
            canvas.fill_rounded_rect(pill_rect, Radius::uniform(19.0), bg);
            canvas.stroke_rounded_rect(pill_rect, Radius::uniform(19.0), Stroke::new(1.2, border));
            canvas.fill_circle(pill_rect.x + 18.0, pill_cy, 4.5, ink);
            canvas.draw_text_fast(
                fonts,
                &badge.label,
                pill_rect.x + 31.0,
                pill_cy,
                &label_style,
            );
        }
    }

    // 2. 首屏双栏：左 9:16 竖版立绘相框 + 右属性卡片与武器卡片。
    draw_hero_section(&mut canvas, fonts, &palette, data, hero_y, hero_h);

    // 3. 声骸配装：总评徽章条 + 1+4 修长声骸网格。
    draw_echo_section(
        &mut canvas,
        fonts,
        &palette,
        data,
        echo_section_y,
        echo_summary_h,
        echo_grid_h,
    );

    // 4. 共鸣异能：上方拱弧六链 + 中轴属性水印与纵向双固有技能 + 下方五核心技能星环。
    draw_skill_and_chain_section(
        &mut canvas,
        fonts,
        &palette,
        data,
        skill_section_y,
        skill_stage_h,
    );

    // 5. 伤害参考表。
    if !data.damage_rows.is_empty() {
        draw_damage_section(
            &mut canvas,
            fonts,
            &palette,
            data,
            damage_section_y,
            damage_box_h,
        );
    }

    // 6. 可选排名条。
    if let Some(ranking) = &data.ranking {
        draw_ranking_strip(&mut canvas, fonts, &palette, ranking, after_damage_y);
    }

    // 7. 极简统一 nuono 品牌文字 Logo 页脚。
    draw_nuono_footer_on_warm_backdrop(&mut canvas, MARGIN_X, footer_y, CONTENT_W);

    Ok(canvas)
}

/// 在可用宽度内为顶栏状态胶囊选择不溢出的展示文案，并按真实字宽返回胶囊总宽。
fn fit_freshness_badge_label(
    fonts: &FontBook,
    raw_label: &str,
    freshly_refreshed: bool,
    style: &TextStyle,
    max_w: f32,
) -> Option<(String, f32)> {
    const PILL_CHROME_W: f32 = 34.0;
    if max_w < 60.0 {
        return None;
    }

    let mut candidates = Vec::with_capacity(3);
    candidates.push(raw_label.to_owned());
    if let Some((prefix, rest)) = raw_label.split_once('·')
        && let Some((_, time_part)) = rest.trim().split_once(' ')
    {
        candidates.push(format!("{} · {}", prefix.trim(), time_part.trim()));
    }
    candidates.push(if freshly_refreshed {
        "已刷新".to_owned()
    } else {
        "已缓存".to_owned()
    });

    for text in candidates {
        let pill_w = fonts.measure_fast(&text, style).width + PILL_CHROME_W;
        if pill_w <= max_w {
            return Some((text, pill_w));
        }
    }
    None
}

/// 绘制首屏左 9:16 立绘 + 右属性/武器双栏。
fn draw_hero_section(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &CharacterPanelData,
    y: f32,
    height: f32,
) {
    let portrait_w = 495.0; // 标准 9:16（495 × 880）
    // 适当保留立绘与右侧属性/武器栏间距，让属性框右缘与下方声骸区严格对齐。
    let gap = 40.0;
    let right_x = MARGIN_X + portrait_w + gap;
    let right_w = CONTENT_W - portrait_w - gap; // 605px

    draw_portrait_card(
        canvas,
        fonts,
        palette,
        data,
        Rect::new(MARGIN_X, y, portrait_w, height),
    );
    draw_stats_and_weapon(
        canvas,
        fonts,
        palette,
        data,
        Rect::new(right_x, y, right_w, height),
    );
}

/// 绘制左侧标准 `9:16` 竖版角色立绘相框（兼容自定义全出血面板图与官方透明立绘；右上角不重复放属性圆章）。
fn draw_portrait_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &CharacterPanelData,
    rect: Rect,
) {
    let radius = 20.0;
    let w = rect.width.round() as u32;
    let h = rect.height.round() as u32;

    if let Ok(mut card) = Canvas::new(w, h, palette.card_inset_bg) {
        let bg = LinearGradient::vertical(
            0.0,
            rect.height,
            palette.slot_dark_top,
            palette.slot_dark_bottom,
        );
        card.fill_linear_gradient(
            Rect::new(0.0, 0.0, rect.width, rect.height),
            Radius::ZERO,
            &bg,
        );

        if !data.portrait_is_full_bleed
            && let Some(halo) = cached_portrait_halo(w, h, palette.glow_hex, palette.accent_hex)
        {
            card.paste_svg(&halo, 0, 0);
        }

        if let Some(portrait) = &data.portrait {
            if data.portrait_is_full_bleed {
                if let Ok(fitted) =
                    portrait.resize_fit(w, h, FitMode::Cover, ResizeFilter::Lanczos3)
                {
                    card.paste(&fitted, 0, 0);
                }
            } else {
                let target_w = (w as f32 * 1.46).round() as u32;
                let target_h = (h as f32 * 0.94).round() as u32;
                if let Ok(fitted) = portrait.resize_fit(
                    target_w,
                    target_h,
                    FitMode::Contain,
                    ResizeFilter::Lanczos3,
                ) {
                    let px = (w as i32 - fitted.width() as i32) / 2;
                    let py = ((h as i32 - fitted.height() as i32) / 2).max(24) - 18;
                    card.paste(&fitted, px, py);
                }
            }
        }

        // 底部多层中性曜石暗化遮罩，确保角色名、星级与共鸣等级在任意明暗立绘上都清晰锐利。
        let scrim = LinearGradient::vertical(
            rect.height * 0.64,
            rect.height,
            Color::rgba(10, 14, 18, 0),
            Color::rgba(10, 14, 18, 242),
        )
        .stop(0.0, Color::rgba(10, 14, 18, 0))
        .stop(0.42, Color::rgba(10, 14, 18, 126))
        .stop(0.76, Color::rgba(10, 14, 18, 218))
        .stop(1.0, Color::rgba(10, 14, 18, 246));
        card.fill_linear_gradient(
            Rect::new(0.0, rect.height * 0.64, rect.width, rect.height * 0.36),
            Radius::ZERO,
            &scrim,
        );

        // 底部细金装饰线与字符信息（立绘上半部分保持完全通透无遮挡）。
        let deco_y = rect.height - 154.0;
        let deco_grad = LinearGradient::horizontal(
            26.0,
            rect.width - 26.0,
            Color::rgba(244, 216, 158, 175),
            Color::rgba(244, 216, 158, 24),
        );
        card.fill_linear_gradient(
            Rect::new(26.0, deco_y, rect.width - 52.0, 1.3),
            Radius::ZERO,
            &deco_grad,
        );

        if !data.character_subtitle.is_empty() {
            card.draw_text_fast(
                fonts,
                &data.character_subtitle,
                28.0,
                rect.height - 140.0,
                &TextStyle::new(19.0, Color::from_hex(0xF0D79E))
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .max_width(rect.width - 140.0)
                    .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
            );
        }
        card.draw_text_fast(
            fonts,
            &data.character_name,
            26.0,
            rect.height - 114.0,
            &TextStyle::new(54.0, Color::WHITE)
                .weight(FontWeight::Bold)
                .max_width(342.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
        draw_star_row(
            &mut card,
            24.0,
            rect.height - 34.0,
            data.stars,
            24,
            2.0,
            Color::from_hex(0xF3DA9E),
        );

        // 首屏右下直接显示共鸣链胶囊（与等级并列），群内一眼看清几链几级，不必下拉到底部。
        let unlocked_chains = data.chains.iter().filter(|c| c.unlocked).count();
        let chain_label = format!("{unlocked_chains}链");
        let pill_w = 64.0;
        let pill_h = 28.0;
        let pill_rect = Rect::new(
            rect.width - 28.0 - pill_w,
            rect.height - 104.0,
            pill_w,
            pill_h,
        );
        let (pill_bg, pill_border, pill_ink) = if unlocked_chains > 0 {
            (
                Color::rgba(232, 184, 82, 54),
                Color::rgba(255, 226, 150, 185),
                Color::from_hex(0xFFE7A4),
            )
        } else {
            (
                Color::rgba(255, 255, 255, 26),
                Color::rgba(255, 255, 255, 86),
                Color::rgba(232, 238, 246, 220),
            )
        };
        card.fill_rounded_rect(pill_rect, Radius::uniform(14.0), pill_bg);
        card.stroke_rounded_rect(
            pill_rect,
            Radius::uniform(14.0),
            Stroke::new(1.1, pill_border),
        );
        card.draw_text_fast(
            fonts,
            &chain_label,
            pill_rect.x + pill_w / 2.0,
            pill_rect.y + pill_h / 2.0,
            &TextStyle::new(18.0, pill_ink)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
        card.draw_text_fast(
            fonts,
            &format!("Lv.{}", data.level),
            rect.width - 28.0,
            rect.height - 70.0,
            &TextStyle::new(40.0, Color::WHITE)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightTop),
        );

        card.round_corners(Radius::uniform(radius));
        let card_img = card.into_image();

        let shadow_spec = ShadowSpec {
            radius_px: radius.round() as u32,
            pad_px: 26,
            umbra_blur: 14,
            penumbra_blur: 30,
            color: (2, 5, 9),
            umbra_alpha: 112,
            penumbra_alpha: 48,
        };
        if let Some(shadow) = cached_nine_slice_shadow(shadow_spec) {
            shadow.draw_opaque_overlay(canvas, rect, 0.0, 8.0);
        }
        canvas.paste(&card_img, rect.x.round() as i32, rect.y.round() as i32);
    }

    // 无边框悬浮玻璃切角高光环（左上高光顺滑渐隐至右下）
    let rim_svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}">
  <defs>
    <linearGradient id="pr" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#FFF5DC" stop-opacity="0.88"/>
      <stop offset="35%" stop-color="#FFFFFF" stop-opacity="0.28"/>
      <stop offset="72%" stop-color="#FFFFFF" stop-opacity="0.14"/>
      <stop offset="100%" stop-color="#FFE6A8" stop-opacity="0.48"/>
    </linearGradient>
    <linearGradient id="pri" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.34"/>
      <stop offset="28%" stop-color="#FFFFFF" stop-opacity="0.04"/>
      <stop offset="100%" stop-color="#FFFFFF" stop-opacity="0.14"/>
    </linearGradient>
  </defs>
  <rect x="1.0" y="1.0" width="{ow:.1}" height="{oh:.1}" rx="{or:.1}" ry="{or:.1}" fill="none" stroke="url(#pr)" stroke-width="2.0"/>
  <rect x="3.5" y="3.5" width="{iw:.1}" height="{ih:.1}" rx="{ir:.1}" ry="{ir:.1}" fill="none" stroke="url(#pri)" stroke-width="1.0"/>
</svg>"##,
        ow = (rect.width - 2.0).max(1.0),
        oh = (rect.height - 2.0).max(1.0),
        or = (radius - 1.0).max(1.0),
        iw = (rect.width - 7.0).max(1.0),
        ih = (rect.height - 7.0).max(1.0),
        ir = (radius - 3.5).max(1.0),
    );
    if let Ok(rim) = SvgIcon::from_viewbox_padded(rim_svg.as_bytes(), w, h, 0.0) {
        canvas.paste_svg(&rim, rect.x.round() as i32, rect.y.round() as i32);
    }
}

/// 绘制首屏右栏：共鸣属性卡 + 底部武器信息卡（与左立绘齐平）。
fn draw_stats_and_weapon(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &CharacterPanelData,
    rect: Rect,
) {
    let right_tag = format!("{} · {}", palette.name, data.weapon_type_name);
    // 同色系丝绸底图上给右侧属性图标垫深色珐琅圆章，避免图标与同色背景融在一起。
    let body_y = draw_section_header_on_warm_backdrop(
        canvas,
        fonts,
        palette,
        rect.x,
        rect.y,
        rect.width,
        "共鸣属性",
        Some(&right_tag),
        data.element_icon.as_ref(),
        true,
    );

    let weapon_h = 204.0;
    let weapon_y = rect.y + rect.height - weapon_h;
    let stats_avail_h = (weapon_y - body_y - 20.0).max(320.0);

    // 属性卡片底座，与武器卡构成清爽上下双卡结构。
    let stats_card = Rect::new(rect.x, body_y, rect.width, stats_avail_h);
    draw_glass_panel(canvas, stats_card, 15.0, palette, false);

    let inner_pad_y = 12.0;
    let row_count = data.stats.len().max(1) as f32;
    let row_h = ((stats_avail_h - inner_pad_y * 2.0) / row_count).clamp(48.0, 70.0);

    for (idx, stat) in data.stats.iter().enumerate() {
        let ry = body_y + inner_pad_y + idx as f32 * row_h;
        let center_y = ry + row_h / 2.0;

        let accent = substat_tier_accent_on_dark(stat.tier);
        if let Some(accent) = accent {
            let hl_rect = Rect::new(rect.x + 10.0, ry + 2.5, rect.width - 20.0, row_h - 5.0);
            let (wash_left, wash_right, bar_w) = match stat.tier {
                SubstatTier::GradeS => (42, 4, 4.0),
                SubstatTier::GradeA => (34, 3, 3.5),
                SubstatTier::GradeB => (30, 3, 3.5),
                SubstatTier::Muted => (0, 0, 0.0),
            };
            let hl_grad = LinearGradient::horizontal(
                hl_rect.x,
                hl_rect.x + hl_rect.width,
                accent.with_alpha(wash_left),
                accent.with_alpha(wash_right),
            );
            canvas.fill_linear_gradient(hl_rect, Radius::uniform(9.0), &hl_grad);
            canvas.fill_rounded_rect(
                Rect::new(hl_rect.x, ry + 9.0, bar_w, row_h - 18.0),
                Radius::uniform(2.0),
                accent,
            );
        } else if idx % 2 == 0 {
            canvas.fill_rounded_rect(
                Rect::new(rect.x + 10.0, ry + 2.5, rect.width - 20.0, row_h - 5.0),
                Radius::uniform(8.0),
                Color::rgba(4, 9, 14, 58),
            );
        }

        let glyph_color = accent.unwrap_or(MUTED_ICON_ON_DARK);
        draw_stat_glyph(
            canvas,
            stat.glyph,
            rect.x + 22.0,
            center_y - 14.0,
            28,
            glyph_color,
        );

        let label_color = accent.unwrap_or(MUTED_TEXT_ON_DARK);
        canvas.draw_text_fast(
            fonts,
            &stat.label,
            rect.x + 62.0,
            center_y,
            &TextStyle::new(30.0, label_color)
                .weight(if accent.is_some() {
                    FontWeight::Bold
                } else {
                    FontWeight::Medium
                })
                .anchor(TextAnchor::LeftCenter),
        );

        let val_size = if stat.tier == SubstatTier::GradeS {
            41.0
        } else if accent.is_some() {
            39.0
        } else {
            36.0
        };
        let val_color = accent.unwrap_or(MUTED_TEXT_ON_DARK);
        canvas.draw_text_fast(
            fonts,
            &stat.value,
            rect.x + rect.width - 22.0,
            center_y,
            &TextStyle::new(val_size + 2.0, val_color)
                .family(NUM_FONT_FAMILY)
                .weight(if accent.is_some() {
                    FontWeight::Bold
                } else {
                    FontWeight::Medium
                })
                .anchor(TextAnchor::RightCenter),
        );
    }

    // 武器卡片（去掉顶部多余标题装饰条，直入无框羽化武器、名称、精炼与底部内凹双属性槽）。
    let weapon_rect = Rect::new(rect.x, weapon_y, rect.width, weapon_h);
    draw_glass_panel(canvas, weapon_rect, 15.0, palette, true);

    let slot_rect = Rect::new(weapon_rect.x + 18.0, weapon_rect.y + 14.0, 118.0, 118.0);
    let wcx = slot_rect.x + slot_rect.width / 2.0;
    let wcy = slot_rect.y + slot_rect.height / 2.0;
    if let Some(aura) = cached_floating_aura(152, palette.glow_hex, 0.34) {
        canvas.paste_svg(
            &aura,
            (wcx - 76.0).round() as i32,
            (wcy - 76.0).round() as i32,
        );
    }
    if let Some(w_icon) = &data.weapon.icon
        && let Ok(resized) = w_icon.resize_fit(112, 112, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let feathered = feather_radial_sprite(&resized, 0.72);
        canvas.paste(
            &feathered,
            (wcx - feathered.width() as f32 / 2.0).round() as i32,
            (wcy - feathered.height() as f32 / 2.0).round() as i32,
        );
    }

    let info_x = slot_rect.x + slot_rect.width + 22.0;
    canvas.draw_text_fast(
        fonts,
        &data.weapon.name,
        info_x,
        slot_rect.y + 8.0,
        &TextStyle::new(34.0, palette.text_primary)
            .weight(FontWeight::Bold)
            .max_width(weapon_rect.width - 180.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("Lv.{}/{}", data.weapon.level, data.weapon.max_level),
        info_x,
        slot_rect.y + 56.0,
        &TextStyle::new(27.0, palette.text_secondary)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Medium),
    );
    draw_star_row(
        canvas,
        info_x - 3.0,
        slot_rect.y + 98.0,
        data.weapon.stars,
        21,
        1.5,
        palette.gold,
    );

    let ref_rect = Rect::new(
        weapon_rect.x + weapon_rect.width - 96.0,
        slot_rect.y + 54.0,
        74.0,
        38.0,
    );
    canvas.fill_rounded_rect(
        ref_rect,
        Radius::uniform(9.0),
        Color::rgba(184, 146, 82, 28),
    );
    canvas.stroke_rounded_rect(
        ref_rect,
        Radius::uniform(9.0),
        Stroke::new(1.2, palette.gold.with_alpha(150)),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("精 {}", data.weapon.refinement),
        ref_rect.x + ref_rect.width / 2.0,
        ref_rect.y + ref_rect.height / 2.0,
        &TextStyle::new(22.0, palette.gold_bright)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );

    let sep_y = weapon_rect.y + 138.0;
    // 底部双属性放入内凹蚀刻暗玻璃槽，与外层厚玻璃形成一凸一凹对比
    draw_recessed_glass_well(
        canvas,
        Rect::new(
            weapon_rect.x + 16.0,
            sep_y + 4.0,
            weapon_rect.width - 32.0,
            50.0,
        ),
        12.0,
    );

    let stat_cy = sep_y + 29.0;
    let col_mid = weapon_rect.x + weapon_rect.width / 2.0;

    draw_stat_glyph(
        canvas,
        glyph_for_stat_name(&data.weapon.main_stat_label),
        weapon_rect.x + 28.0,
        stat_cy - 11.5,
        23,
        palette.text_muted,
    );
    canvas.draw_text_fast(
        fonts,
        &data.weapon.main_stat_label,
        weapon_rect.x + 58.0,
        stat_cy,
        &TextStyle::new(24.0, palette.text_secondary)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        &data.weapon.main_stat_value,
        col_mid - 20.0,
        stat_cy,
        &TextStyle::new(34.0, palette.text_primary)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter),
    );

    canvas.stroke_line(
        Point::new(col_mid, sep_y + 15.0),
        Point::new(col_mid, weapon_rect.y + weapon_rect.height - 17.0),
        Stroke::new(1.1, CARD_HAIRLINE_ON_DARK),
    );

    draw_stat_glyph(
        canvas,
        glyph_for_stat_name(&data.weapon.sub_stat_label),
        col_mid + 20.0,
        stat_cy - 11.5,
        23,
        palette.gold_bright,
    );
    canvas.draw_text_fast(
        fonts,
        &data.weapon.sub_stat_label,
        col_mid + 50.0,
        stat_cy,
        &TextStyle::new(24.0, palette.text_secondary)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        &data.weapon.sub_stat_value,
        weapon_rect.x + weapon_rect.width - 28.0,
        stat_cy,
        &TextStyle::new(34.0, palette.gold_bright)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter),
    );
}

/// 绘制声骸配装分区：总评汇总条 + 1+4 修长不对称声骸网格。
#[allow(clippy::too_many_arguments)]
fn draw_echo_section(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &CharacterPanelData,
    section_y: f32,
    summary_h: f32,
    grid_h: f32,
) {
    let summary_y = draw_section_header_on_warm_backdrop(
        canvas,
        fonts,
        palette,
        MARGIN_X,
        section_y,
        CONTENT_W,
        "声骸配装",
        None,
        None,
        false,
    );
    draw_echo_set_badges_right(
        canvas,
        fonts,
        &data.echo_sets,
        MARGIN_X + CONTENT_W,
        section_y,
    );

    let summary_rect = Rect::new(MARGIN_X, summary_y, CONTENT_W, summary_h);
    draw_glass_panel(canvas, summary_rect, 15.0, palette, true);

    let (_, grade_glow_hex, score_color) = grade_palette(&data.echo_total_grade, palette);

    // 左侧总评区域叠加极轻柔评级辉光（按评级与高度全局预烘焙缓存，零重复 SVG 解析）
    let stage_w = 418u32;
    let stage_h = summary_h.round() as u32;
    if let Some(stage_icon) = cached_echo_summary_stage(stage_w, stage_h, grade_glow_hex) {
        canvas.paste_svg(
            &stage_icon,
            summary_rect.x.round() as i32,
            summary_rect.y.round() as i32,
        );
    }

    // 适当右移中线从右侧三列属性区的富余留白里腾出 46px，保持 58px 大字与 96 半径徽章不缩水，
    // 让宽字形的 SS / SSS / ACE 徽章与总分数字完全错开不重叠。
    let medal_cx = summary_rect.x + 84.0;
    let medal_cy = summary_rect.y + summary_h / 2.0;
    draw_grade_medallion(
        canvas,
        fonts,
        palette,
        medal_cx,
        medal_cy,
        96.0,
        &data.echo_total_grade,
    );

    let score_x = summary_rect.x + 196.0;
    canvas.draw_text_fast(
        fonts,
        "声骸总评",
        score_x,
        summary_rect.y + 38.0,
        &TextStyle::new(21.0, palette.text_muted).weight(FontWeight::SemiBold),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("{:.2}", data.echo_total_score),
        score_x,
        summary_rect.y + 68.0,
        &TextStyle::new(58.0, score_color)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold),
    );
    // 总分下方配一条极细渐隐评级色饰线 + 左端菱形点缀，稳住大字重心
    let rule_y = summary_rect.y + 146.0;
    draw_diamond(canvas, score_x + 4.0, rule_y + 1.0, 3.6, score_color);
    let rule_grad = LinearGradient::horizontal(
        score_x + 12.0,
        score_x + 152.0,
        score_color.with_alpha(150),
        score_color.with_alpha(12),
    );
    canvas.fill_linear_gradient(
        Rect::new(score_x + 12.0, rule_y, 140.0, 2.2),
        Radius::uniform(1.1),
        &rule_grad,
    );

    let div_x = summary_rect.x + 408.0;
    // 用微内陷蚀刻玻璃槽承托右侧 3×4 声骸属性汇总表，与外层厚玻璃形成一凸一凹对比
    draw_recessed_glass_well(
        canvas,
        Rect::new(
            div_x + 4.0,
            summary_rect.y + 12.0,
            summary_rect.x + summary_rect.width - (div_x + 4.0) - 12.0,
            summary_h - 24.0,
        ),
        12.0,
    );

    let stats_x = div_x + 20.0;
    let stats_w = summary_rect.x + summary_rect.width - stats_x - 24.0;
    canvas.draw_text_fast(
        fonts,
        "声骸属性加成",
        stats_x,
        summary_rect.y + 18.0,
        &TextStyle::new(22.0, palette.gold_bright).weight(FontWeight::Bold),
    );

    let cols = 3usize;
    let rows = 4usize;
    let col_gap = 16.0;
    let col_w = (stats_w - col_gap * (cols as f32 - 1.0)) / cols as f32;
    let row_top = summary_rect.y + 52.0;
    let row_step = 34.0;
    for (idx, item) in data.echo_summary_stats.iter().take(cols * rows).enumerate() {
        let col = idx / rows;
        let row = idx % rows;
        let cx = stats_x + col as f32 * (col_w + col_gap);
        let cy = row_top + row as f32 * row_step + 14.0;

        let (icon_color, label_color, val_color, label_weight, val_weight) =
            if let Some(accent) = substat_tier_accent_on_dark(item.tier) {
                (accent, accent, accent, FontWeight::Bold, FontWeight::Bold)
            } else {
                (
                    MUTED_ICON_ON_DARK,
                    MUTED_TEXT_ON_DARK,
                    MUTED_TEXT_ON_DARK,
                    FontWeight::Medium,
                    FontWeight::Medium,
                )
            };

        draw_stat_glyph(
            canvas,
            glyph_for_stat_name(&item.label),
            cx,
            cy - 9.5,
            19,
            icon_color,
        );
        canvas.draw_text_fast(
            fonts,
            &item.label,
            cx + 24.0,
            cy,
            &TextStyle::new(21.0, label_color)
                .weight(label_weight)
                .anchor(TextAnchor::LeftCenter),
        );
        canvas.draw_text_fast(
            fonts,
            &item.value,
            cx + col_w,
            cy,
            &TextStyle::new(25.0, val_color)
                .family(NUM_FONT_FAMILY)
                .weight(val_weight)
                .anchor(TextAnchor::RightCenter),
        );
    }

    let grid_y = summary_y + summary_h + 22.0;
    let col_gap = 18.0;
    let row_gap = 18.0;
    let left_w = 348.0;
    let right_x = MARGIN_X + left_w + col_gap;
    let right_card_w = (CONTENT_W - left_w - col_gap * 2.0) / 2.0; // 378px
    let right_card_h = (grid_h - row_gap) / 2.0; // 345px

    if let Some(first) = data.echoes.first() {
        draw_featured_echo_card(
            canvas,
            fonts,
            palette,
            first,
            Rect::new(MARGIN_X, grid_y, left_w, grid_h),
        );
    }

    for (idx, echo) in data.echoes.iter().skip(1).take(4).enumerate() {
        let col = idx % 2;
        let row = idx / 2;
        let ex = right_x + col as f32 * (right_card_w + col_gap);
        let ey = grid_y + row as f32 * (right_card_h + row_gap);
        draw_compact_echo_card(
            canvas,
            fonts,
            palette,
            echo,
            Rect::new(ex, ey, right_card_w, right_card_h),
        );
    }
}

/// 绘制左侧首位声骸大卡（`348 × 708`，与右侧 4 张声骸卡共用统一排版语法）。
fn draw_featured_echo_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    echo: &EchoCardData,
    rect: Rect,
) {
    draw_glass_panel(canvas, rect, 16.0, palette, true);

    let (_, _, frame_border, frame_glow) = echo_frame_palette(&echo.grade);
    let (_, _, score_color) = grade_palette(&echo.grade, palette);

    // 顶栏极轻柔评级辉光，与右侧 4 张卡保持完全统一的排版语法（左上名称+套装标 / 右上大分数 / 中央纯无框悬浮立绘 / 下方 Lv+Cost+主词条槽）。
    let crown_grad = LinearGradient::vertical(
        rect.y + 2.0,
        rect.y + 68.0,
        frame_border.with_alpha(38),
        frame_border.with_alpha(0),
    );
    canvas.fill_linear_gradient(
        Rect::new(rect.x + 2.0, rect.y + 2.0, rect.width - 4.0, 66.0),
        Radius::new(20.0, 20.0, 0.0, 0.0),
        &crown_grad,
    );

    let pad = 18.0;
    let name_metrics = canvas.draw_text_fast(
        fonts,
        &echo.name,
        rect.x + pad,
        rect.y + 15.0,
        &TextStyle::new(27.0, palette.text_primary)
            .weight(FontWeight::Bold)
            .max_width(rect.width - 156.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );
    if let Some(sonata) = &echo.sonata_icon
        && let Ok(resized) = sonata.resize_fit(28, 28, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let scx = (rect.x + pad + name_metrics.width + 20.0).min(rect.x + rect.width - 120.0);
        let scy = rect.y + 31.0;
        canvas.paste(
            &resized,
            (scx - resized.width() as f32 / 2.0).round() as i32,
            (scy - resized.height() as f32 / 2.0).round() as i32,
        );
    }
    canvas.draw_text_fast(
        fonts,
        &format!("{:.2}", echo.score),
        rect.x + rect.width - pad,
        rect.y + 9.0,
        &TextStyle::new(36.0, score_color)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightTop),
    );

    // 纯无框大幅悬浮展示（声骸无星级，去掉星标后把立绘在顶栏与信息行之间居中放大，更舒展大气）
    let cx = rect.x + rect.width / 2.0;
    let icon_cy = rect.y + 198.0;
    if let Some(aura) = cached_floating_aura(280, frame_glow, 0.44) {
        canvas.paste_svg(
            &aura,
            (cx - 140.0).round() as i32,
            (icon_cy - 140.0).round() as i32,
        );
    }
    if let Some(icon) = &echo.icon
        && let Ok(resized) = icon.resize_fit(242, 242, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let feathered = feather_rect_sprite(&resized, 0.08, 0.14, 0.08);
        canvas.paste(
            &feathered,
            (cx - feathered.width() as f32 / 2.0).round() as i32,
            (icon_cy - feathered.height() as f32 / 2.0).round() as i32,
        );
    }

    let meta_y = rect.y + 344.0;
    let primary_pill = Rect::new(rect.x + pad, meta_y, 50.0, 24.0);
    canvas.fill_rounded_rect(
        primary_pill,
        Radius::uniform(6.0),
        Color::rgba(232, 184, 82, 42),
    );
    canvas.stroke_rounded_rect(
        primary_pill,
        Radius::uniform(6.0),
        Stroke::new(1.0, palette.gold.with_alpha(155)),
    );
    canvas.draw_text_fast(
        fonts,
        "首位",
        primary_pill.x + primary_pill.width / 2.0,
        primary_pill.y + primary_pill.height / 2.0,
        &TextStyle::new(15.5, palette.gold_bright)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("Lv.{}", echo.level),
        primary_pill.x + primary_pill.width + 10.0,
        meta_y + 12.0,
        &TextStyle::new(20.0, palette.text_muted)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );
    draw_cost_pill(
        canvas,
        fonts,
        palette,
        rect.x + rect.width - pad - 36.0,
        meta_y,
        echo.cost,
    );

    let well_y = rect.y + 378.0;
    draw_recessed_glass_well(
        canvas,
        Rect::new(rect.x + 14.0, well_y, rect.width - 28.0, 82.0),
        12.0,
    );
    let main_top = well_y + 22.0;
    for (idx, stat) in echo.main_stats.iter().take(2).enumerate() {
        let sy = main_top + idx as f32 * 38.0;
        draw_stat_glyph(
            canvas,
            glyph_for_stat_name(&stat.label),
            rect.x + 24.0,
            sy - 10.0,
            20,
            if idx == 0 {
                palette.gold_bright
            } else {
                palette.text_muted
            },
        );
        canvas.draw_text_fast(
            fonts,
            &stat.label,
            rect.x + 52.0,
            sy,
            &TextStyle::new(23.0, palette.text_primary)
                .weight(if idx == 0 {
                    FontWeight::Bold
                } else {
                    FontWeight::Medium
                })
                .anchor(TextAnchor::LeftCenter),
        );
        canvas.draw_text_fast(
            fonts,
            &stat.value,
            rect.x + rect.width - 24.0,
            sy,
            &TextStyle::new(
                28.0,
                if idx == 0 {
                    palette.text_primary
                } else {
                    palette.text_secondary
                },
            )
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter),
        );
    }

    let sub_start_y = well_y + 98.0;
    for (idx, sub) in echo.sub_stats.iter().take(5).enumerate() {
        let sy = sub_start_y + idx as f32 * 41.0 + 16.0;
        draw_echo_substat_row(
            canvas,
            fonts,
            sub,
            rect.x + 20.0,
            rect.x + rect.width - 20.0,
            sy,
            23.0,
            25.5,
            19,
        );
    }
}

/// 绘制右侧 `2×2` 声骸卡片（`378 × 345`，留足呼吸空间）。
fn draw_compact_echo_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    echo: &EchoCardData,
    rect: Rect,
) {
    let is_high_grade = matches!(echo.grade.as_str(), "SSS" | "SS" | "S" | "ACE");
    draw_glass_panel(canvas, rect, 14.0, palette, is_high_grade);

    let pad = 18.0;
    let name_metrics = canvas.draw_text_fast(
        fonts,
        &echo.name,
        rect.x + pad,
        rect.y + 14.0,
        &TextStyle::new(24.0, palette.text_primary)
            .weight(FontWeight::Bold)
            .max_width(rect.width - 150.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );
    if let Some(sonata) = &echo.sonata_icon
        && let Ok(resized) = sonata.resize_fit(26, 26, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let scx = (rect.x + pad + name_metrics.width + 20.0).min(rect.x + rect.width - 114.0);
        let scy = rect.y + 29.0;
        canvas.paste(
            &resized,
            (scx - resized.width() as f32 / 2.0).round() as i32,
            (scy - resized.height() as f32 / 2.0).round() as i32,
        );
    }
    // 右上角直接展示按评级着色的分数，去掉冗余评级胶囊，下方主属性区域更舒展。
    let (_, _, score_color) = grade_palette(&echo.grade, palette);
    canvas.draw_text_fast(
        fonts,
        &format!("{:.2}", echo.score),
        rect.x + rect.width - pad,
        rect.y + 8.0,
        &TextStyle::new(33.0, score_color)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightTop),
    );

    let (_, _, _, frame_glow) = echo_frame_palette(&echo.grade);
    let slot = Rect::new(rect.x + 12.0, rect.y + 48.0, 114.0, 114.0);
    // 柔和评级氛围光 + 底部/两侧边缘羽化直浮，贴近游戏原版通透感。
    let ecx = slot.x + slot.width / 2.0;
    let ecy = slot.y + slot.height / 2.0;
    if let Some(aura) = cached_floating_aura(148, frame_glow, 0.42) {
        canvas.paste_svg(
            &aura,
            (ecx - 74.0).round() as i32,
            (ecy - 74.0).round() as i32,
        );
    }
    if let Some(icon) = &echo.icon
        && let Ok(resized) = icon.resize_fit(112, 112, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let feathered = feather_rect_sprite(&resized, 0.04, 0.18, 0.10);
        canvas.paste(
            &feathered,
            (ecx - feathered.width() as f32 / 2.0).round() as i32,
            (ecy - feathered.height() as f32 / 2.0).round() as i32,
        );
    }

    let right_x = slot.x + slot.width + 8.0;
    let right_end = rect.x + rect.width - pad;
    draw_recessed_glass_well(
        canvas,
        Rect::new(
            right_x - 2.0,
            slot.y + 34.0,
            right_end - right_x + 6.0,
            76.0,
        ),
        10.0,
    );
    draw_cost_pill(
        canvas,
        fonts,
        palette,
        right_end - 34.0,
        slot.y + 5.0,
        echo.cost,
    );
    canvas.draw_text_fast(
        fonts,
        &format!("Lv.{}", echo.level),
        right_x + 4.0,
        slot.y + 7.0,
        &TextStyle::new(20.0, palette.text_muted)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Medium),
    );

    let main_inset_x = right_x + 8.0;
    let main_inset_end = right_end - 6.0;
    for (idx, stat) in echo.main_stats.iter().take(2).enumerate() {
        let my = slot.y + 54.0 + idx as f32 * 35.0;
        draw_stat_glyph(
            canvas,
            glyph_for_stat_name(&stat.label),
            main_inset_x,
            my - 9.0,
            18,
            if idx == 0 {
                palette.gold_bright
            } else {
                palette.text_muted
            },
        );
        canvas.draw_text_fast(
            fonts,
            &stat.label,
            main_inset_x + 23.0,
            my,
            &TextStyle::new(20.5, palette.text_secondary).anchor(TextAnchor::LeftCenter),
        );
        canvas.draw_text_fast(
            fonts,
            &stat.value,
            main_inset_end,
            my,
            &TextStyle::new(25.0, palette.text_primary)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter),
        );
    }

    let sub_top = rect.y + 180.0;
    for (idx, sub) in echo.sub_stats.iter().take(5).enumerate() {
        let sy = sub_top + idx as f32 * 31.0 + 13.0;
        draw_echo_substat_row(
            canvas,
            fonts,
            sub,
            rect.x + pad,
            rect.x + rect.width - pad,
            sy,
            21.0,
            23.5,
            17,
        );
    }
}

/// 绘制单条声骸副词条（沿用原版 S 鎏金 / A 紫罗兰 / B 青翠 / 无效浅灰四阶权重着色，满值数值单独标朱砂微胶囊）。
#[allow(clippy::too_many_arguments)]
fn draw_echo_substat_row(
    canvas: &mut Canvas,
    fonts: &FontBook,
    sub: &EchoStatItem,
    left_x: f32,
    right_x: f32,
    cy: f32,
    label_size: f32,
    val_size: f32,
    glyph_size: u32,
) {
    let (icon_color, label_color, base_val_color, weight) =
        if let Some(accent) = substat_tier_accent_on_dark(sub.tier) {
            (accent, accent, accent, FontWeight::Bold)
        } else {
            (
                MUTED_ICON_ON_DARK,
                MUTED_TEXT_ON_DARK,
                MUTED_TEXT_ON_DARK,
                FontWeight::Medium,
            )
        };
    let val_color = if sub.max_roll && sub.tier != SubstatTier::Muted {
        SUBSTAT_MAX_ROLL_COLOR_ON_DARK
    } else {
        base_val_color
    };

    draw_stat_glyph(
        canvas,
        glyph_for_stat_name(&sub.label),
        left_x,
        cy - glyph_size as f32 / 2.0,
        glyph_size,
        icon_color,
    );
    canvas.draw_text_fast(
        fonts,
        &sub.label,
        left_x + glyph_size as f32 + 8.0,
        cy,
        &TextStyle::new(label_size, label_color)
            .weight(weight)
            .anchor(TextAnchor::LeftCenter),
    );
    let val_style = TextStyle::new(val_size + 1.5, val_color)
        .family(NUM_FONT_FAMILY)
        .weight(weight)
        .anchor(TextAnchor::RightCenter);
    if sub.max_roll && sub.tier != SubstatTier::Muted {
        // 满值微胶囊右缘与上下副词条数字严格齐边，文字向左微让 6px 居中落于胶囊内
        let vw = fonts.measure_fast(&sub.value, &val_style).width;
        let pad_x = 6.0;
        let pill_w = vw + pad_x * 2.0;
        let pill_h = val_size + 2.0;
        let pill_rect = Rect::new(right_x - pill_w, cy - pill_h / 2.0, pill_w, pill_h);
        canvas.fill_rounded_rect(
            pill_rect,
            Radius::uniform(pill_h / 2.0),
            Color::rgba(255, 118, 108, 36),
        );
        canvas.stroke_rounded_rect(
            pill_rect,
            Radius::uniform(pill_h / 2.0),
            Stroke::new(1.0, Color::rgba(255, 148, 136, 108)),
        );
        canvas.draw_text_fast(fonts, &sub.value, right_x - pad_x, cy, &val_style);
    } else {
        canvas.draw_text_fast(fonts, &sub.value, right_x, cy, &val_style);
    }
}

/// 绘制小型 Cost 角标（如 `C4` / `C3` / `C1`）。
fn draw_cost_pill(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    x: f32,
    y: f32,
    cost: u32,
) {
    let rect = Rect::new(x, y, 36.0, 24.0);
    canvas.fill_rounded_rect(rect, Radius::uniform(6.0), palette.medallion_bg);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(6.0),
        Stroke::new(1.0, palette.gold.with_alpha(165)),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("C{cost}"),
        rect.x + rect.width / 2.0,
        rect.y + rect.height / 2.0,
        &TextStyle::new(16.0, Color::from_hex(0xF3DA9E))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
}

/// 在「声骸配装」标题栏右侧按右对齐绘制 1~2 个合鸣套装暗透毛玻璃微胶囊（兼容 5 件套与 2+2 / 3+2 散件）。
fn draw_echo_set_badges_right(
    canvas: &mut Canvas,
    fonts: &FontBook,
    sets: &[EchoSetBadge],
    right_x: f32,
    section_y: f32,
) {
    let label_style = TextStyle::new(22.0, Color::from_hex(0xF3E9D8))
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::RightCenter);
    let icon_cy = section_y + 23.0;

    if sets.is_empty() {
        canvas.draw_text_fast(fonts, "未装备声骸", right_x, icon_cy, &label_style);
        return;
    }

    let sep_style = TextStyle::new(22.0, Color::rgba(243, 222, 200, 180))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::RightCenter);
    let sep_w = fonts.measure_fast("·", &sep_style).width;

    // 先测量总宽度，包入与分区标题一致的暗透毛玻璃微胶囊
    let mut total_w = 0.0_f32;
    for (idx, badge) in sets.iter().enumerate() {
        if idx > 0 {
            total_w += sep_w + 20.0;
        }
        total_w += fonts.measure_fast(&badge.label, &label_style).width;
        if badge.icon.is_some() {
            total_w += 34.0;
        }
    }
    let pill_h = 40.0;
    let pill_w = total_w + 34.0;
    let pill_rect = Rect::new(right_x - pill_w, section_y + 3.0, pill_w, pill_h);
    let pill_fill = LinearGradient::vertical(
        pill_rect.y,
        pill_rect.y + pill_h,
        Color::rgba(14, 22, 28, 142),
        Color::rgba(8, 14, 19, 174),
    );
    canvas.fill_linear_gradient(pill_rect, Radius::uniform(pill_h / 2.0), &pill_fill);
    canvas.stroke_rounded_rect(
        pill_rect,
        Radius::uniform(pill_h / 2.0),
        Stroke::new(1.1, Color::rgba(255, 255, 255, 72)),
    );

    let mut cur_right = right_x - 17.0;
    for (rev_idx, badge) in sets.iter().rev().enumerate() {
        if rev_idx > 0 {
            cur_right -= 10.0;
            canvas.draw_text_fast(fonts, "·", cur_right, icon_cy, &sep_style);
            cur_right -= sep_w + 10.0;
        }
        let metrics = canvas.draw_text_fast(fonts, &badge.label, cur_right, icon_cy, &label_style);
        cur_right -= metrics.width;

        if let Some(icon) = &badge.icon
            && let Ok(resized) = icon.resize_fit(26, 26, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            let ix = cur_right - 8.0 - resized.width() as f32;
            let iy = icon_cy - resized.height() as f32 / 2.0;
            canvas.paste(&resized, ix.round() as i32, iy.round() as i32);
            cur_right = ix;
        }
    }
}

/// 绘制「共鸣异能」分区：上方拱弧六链 + 中轴大号属性水印与纵向双固有技能 + 下方五核心技能星环。
fn draw_skill_and_chain_section(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &CharacterPanelData,
    section_y: f32,
    stage_h: f32,
) {
    let unlocked_chains = data.chains.iter().filter(|c| c.unlocked).count();
    let chain_summary = format!("共鸣链  {unlocked_chains} / 6");

    let stage = Rect::new(MARGIN_X, section_y, CONTENT_W, stage_h);
    draw_glass_panel(canvas, stage, 16.0, palette, false);

    // 标题与共鸣链进度内嵌于拱弧左上 / 右上空白处。
    canvas.fill_rounded_rect(
        Rect::new(stage.x + 28.0, stage.y + 25.0, 5.0, 29.0),
        Radius::uniform(2.5),
        palette.gold_bright,
    );
    canvas.draw_text_fast(
        fonts,
        "共鸣异能",
        stage.x + 44.0,
        stage.y + 20.0,
        &TextStyle::new(34.0, palette.text_primary).weight(FontWeight::Bold),
    );
    let pill_w = 152.0;
    let pill_h = 34.0;
    let pill_rect = Rect::new(
        stage.x + stage.width - 24.0 - pill_w,
        stage.y + 21.0,
        pill_w,
        pill_h,
    );
    draw_recessed_glass_well(canvas, pill_rect, 17.0);
    canvas.draw_text_fast(
        fonts,
        &chain_summary,
        pill_rect.x + pill_w / 2.0,
        pill_rect.y + pill_h / 2.0,
        &TextStyle::new(20.5, palette.gold_bright)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );

    let scale_x = stage.width / 1248.0;
    let sx = |lx: f32| lx * scale_x;
    let map_x = |lx: f32| stage.x + sx(lx);
    let map_y = |ly: f32| stage.y + ly;
    let center_x = map_x(624.0);

    // 正中央底层叠放柔和透明属性大水印（居中置于纵向固有技能与共鸣回路之间，自然彰显角色属性）。
    let fallback_elem;
    let elem_icon = match data.element_icon.as_ref() {
        Some(icon) => Some(icon),
        None => {
            fallback_elem = element_badge_image(data.attribute_id);
            fallback_elem.as_ref()
        }
    };
    if let Some(icon) = elem_icon
        && let Ok(resized) = icon.resize_fit(246, 246, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let wx = (center_x - resized.width() as f32 / 2.0).round() as i32;
        let wy = (map_y(312.0) - resized.height() as f32 / 2.0).round() as i32;
        canvas.paste_with(&resized, wx, wy, 0.22, BlendMode::SourceOver);
    }

    // 上方拱弧六链（中段抬高为中央纵向固有技能留足空间，支持长链名自然双行折排）。
    let chain_local: [(f32, f32); 6] = [
        (118.0, 194.0),
        (306.0, 130.0),
        (510.0, 94.0),
        (738.0, 94.0),
        (942.0, 130.0),
        (1130.0, 194.0),
    ];
    let chain_positions: [(f32, f32); 6] = chain_local.map(|(x, y)| (map_x(x), map_y(y)));

    // 下方五项核心技能星环（左常态 / 左上技能 / 底中回路 / 右上解放 / 右变奏）。
    let skill_local: [(f32, f32); 5] = [
        (204.0, 424.0),
        (378.0, 296.0),
        (624.0, 476.0),
        (870.0, 296.0),
        (1044.0, 424.0),
    ];
    let skill_positions: [(f32, f32); 5] = skill_local.map(|(x, y)| (map_x(x), map_y(y)));

    let sw = stage.width.round() as u32;
    let sh = stage.height.round() as u32;

    if let Some(bg_svg) =
        cached_constellation_stage(sw, sh, scale_x, unlocked_chains, palette.glow_hex)
    {
        canvas.paste_svg(&bg_svg, stage.x.round() as i32, stage.y.round() as i32);
    }

    draw_diamond(canvas, center_x, map_y(90.0), 4.0, palette.gold_bright);

    // 6 个共鸣链圆章（已解锁为深色珐琅鎏金圆章；未解锁为暗透磨砂银环）。
    for (idx, &(cx, cy)) in chain_positions.iter().enumerate() {
        let node = data.chains.get(idx);
        let unlocked = node.is_some_and(|n| n.unlocked);
        let order = node.map_or((idx + 1) as u32, |n| n.order);
        let r = 39.0;

        if unlocked {
            canvas.fill_circle(cx, cy, r + 7.0, palette.gold.with_alpha(26));
            canvas.fill_circle(cx, cy, r, palette.medallion_bg);
            canvas.stroke_circle(cx, cy, r, Stroke::new(2.0, palette.gold));
            canvas.stroke_arc(
                cx,
                cy,
                r + 5.0,
                218.0,
                104.0,
                Stroke::new(1.5, palette.gold_bright.with_alpha(195)),
            );
        } else {
            canvas.fill_circle(cx, cy, r, Color::rgba(255, 255, 255, 18));
            canvas.stroke_circle(cx, cy, r, Stroke::new(1.4, Color::rgba(255, 255, 255, 58)));
            canvas.stroke_arc(
                cx,
                cy,
                r + 5.0,
                218.0,
                104.0,
                Stroke::new(1.0, Color::rgba(255, 255, 255, 42)),
            );
        }

        if let Some(icon) = node.and_then(|n| n.icon.as_ref())
            && let Ok(resized) = icon.resize_fit(56, 56, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            if unlocked {
                canvas.paste(
                    &resized,
                    (cx - resized.width() as f32 / 2.0).round() as i32,
                    (cy - resized.height() as f32 / 2.0).round() as i32,
                );
            } else if let Some(tinted) = tint_alpha_mask(&resized, Color::rgba(196, 206, 222, 190))
            {
                canvas.paste_with(
                    &tinted,
                    (cx - tinted.width() as f32 / 2.0).round() as i32,
                    (cy - tinted.height() as f32 / 2.0).round() as i32,
                    0.55,
                    BlendMode::SourceOver,
                );
            }
        }

        let badge_y = cy - r - 9.0;
        let badge_r = 12.5;
        if unlocked {
            canvas.fill_circle(cx, badge_y, badge_r, palette.gold_bright);
        } else {
            canvas.fill_circle(cx, badge_y, badge_r, Color::rgba(22, 28, 36, 232));
            canvas.stroke_circle(
                cx,
                badge_y,
                badge_r,
                Stroke::new(1.3, Color::rgba(255, 255, 255, 72)),
            );
        }
        canvas.draw_text_fast(
            fonts,
            &order.to_string(),
            cx,
            badge_y + 0.5,
            &TextStyle::new(
                18.0,
                if unlocked {
                    Color::from_hex(0x181B22)
                } else {
                    palette.text_muted
                },
            )
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
        );

        if unlocked {
            let raw_name = node.map_or("", |n| n.name.as_str()).trim();
            let display_name = if raw_name.contains('\n') {
                raw_name.to_owned()
            } else {
                let chars: Vec<char> = raw_name.chars().collect();
                if chars.len() >= 6 {
                    let mid = chars.len() / 2;
                    let first: String = chars[..mid].iter().collect();
                    let second: String = chars[mid..].iter().collect();
                    format!("{first}\n{second}")
                } else {
                    raw_name.to_owned()
                }
            };
            canvas.draw_text_fast(
                fonts,
                &display_name,
                cx,
                cy + r + 8.0,
                &TextStyle::new(18.5, palette.text_primary)
                    .weight(FontWeight::Bold)
                    .max_width(142.0)
                    .line_height(23.5)
                    .align(TextAlign::Center)
                    .anchor(TextAnchor::CenterTop)
                    .overflow(TextOverflow::Ellipsis { max_lines: 2 }),
            );
        } else {
            canvas.draw_text_fast(
                fonts,
                "未解锁",
                cx,
                cy + r + 9.0,
                &TextStyle::new(18.5, palette.text_muted)
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::CenterTop),
            );
            let tick_y = cy + r + 35.0;
            canvas.stroke_line(
                Point::new(cx - 17.0, tick_y),
                Point::new(cx + 17.0, tick_y),
                Stroke::new(1.1, Color::rgba(164, 152, 138, 125)),
            );
        }
    }

    // 中央纵轴双固有技能（居中竖向排布，自然串联上方拱弧与下方共鸣回路，贴合星轨构图）。
    canvas.draw_text_fast(
        fonts,
        "固有技能",
        center_x,
        map_y(174.0),
        &TextStyle::new(18.5, palette.text_muted)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::CenterTop),
    );
    let passive_ys = [map_y(232.0), map_y(340.0)];
    for (idx, inherent) in data.inherent_skills.iter().take(2).enumerate() {
        let pcy = passive_ys[idx];
        let pr = 25.0;
        canvas.fill_circle(center_x, pcy, pr + 6.0, palette.gold.with_alpha(22));
        canvas.fill_circle(center_x, pcy, pr, palette.medallion_bg);
        canvas.stroke_circle(
            center_x,
            pcy,
            pr,
            Stroke::new(1.7, palette.gold.with_alpha(215)),
        );
        canvas.stroke_circle(
            center_x,
            pcy,
            pr + 5.0,
            Stroke::new(0.9, palette.gold.with_alpha(95)),
        );
        // 左右细小星点缀饰，与五核心技能外环菱点形成呼应。
        canvas.fill_circle(
            center_x - pr - 12.0,
            pcy,
            2.2,
            palette.gold_bright.with_alpha(180),
        );
        canvas.fill_circle(
            center_x + pr + 12.0,
            pcy,
            2.2,
            palette.gold_bright.with_alpha(180),
        );

        if let Some(icon) = &inherent.icon
            && let Ok(resized) = icon.resize_fit(36, 36, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            canvas.paste_with(
                &resized,
                (center_x - resized.width() as f32 / 2.0).round() as i32,
                (pcy - resized.height() as f32 / 2.0).round() as i32,
                if inherent.unlocked { 1.0 } else { 0.38 },
                BlendMode::SourceOver,
            );
        }

        canvas.draw_text_fast(
            fonts,
            &inherent.category,
            center_x,
            pcy + pr + 8.0,
            &TextStyle::new(19.0, palette.text_primary)
                .weight(FontWeight::Bold)
                .max_width(220.0)
                .align(TextAlign::Center)
                .anchor(TextAnchor::CenterTop)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
    }

    // 下方星环 5 项核心技能大圆章。
    for (idx, &(cx, cy)) in skill_positions.iter().enumerate() {
        let Some(skill) = data.core_skills.get(idx) else {
            continue;
        };
        let is_circuit = idx == 2;
        let r = if is_circuit { 56.0 } else { 47.0 };

        canvas.fill_circle(
            cx,
            cy,
            r + 9.0,
            palette.gold.with_alpha(if is_circuit { 30 } else { 20 }),
        );
        canvas.fill_circle(cx, cy, r, palette.medallion_bg);
        canvas.stroke_circle(cx, cy, r, Stroke::new(2.2, palette.gold));
        canvas.stroke_circle(
            cx,
            cy,
            r - 5.5,
            Stroke::new(1.0, Color::rgba(255, 255, 255, 72)),
        );
        canvas.stroke_arc(
            cx,
            cy,
            r + 5.5,
            208.0,
            124.0,
            Stroke::new(1.5, palette.gold_bright.with_alpha(185)),
        );
        draw_diamond(canvas, cx - r - 5.0, cy, 3.0, palette.gold_bright);
        draw_diamond(canvas, cx + r + 5.0, cy, 3.0, palette.gold_bright);

        let icon_dim = if is_circuit { 74 } else { 64 };
        if let Some(icon) = &skill.icon
            && let Ok(resized) =
                icon.resize_fit(icon_dim, icon_dim, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            canvas.paste(
                &resized,
                (cx - resized.width() as f32 / 2.0).round() as i32,
                (cy - resized.height() as f32 / 2.0).round() as i32,
            );
        }

        if let Some(lv) = skill.level {
            let lv_w = 74.0;
            let lv_h = 25.0;
            let lv_rect = Rect::new(cx - lv_w / 2.0, cy + r - 13.0, lv_w, lv_h);
            canvas.fill_rounded_rect(lv_rect, Radius::uniform(6.0), Color::rgba(16, 22, 28, 232));
            canvas.stroke_rounded_rect(
                lv_rect,
                Radius::uniform(6.0),
                Stroke::new(1.3, palette.gold),
            );
            canvas.draw_text_fast(
                fonts,
                &format!("Lv.{lv}"),
                cx,
                lv_rect.y + lv_h / 2.0,
                &TextStyle::new(20.0, palette.gold_bright)
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }

        canvas.draw_text_fast(
            fonts,
            &skill.category,
            cx,
            cy + r + 16.0,
            &TextStyle::new(23.5, palette.text_primary)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::CenterTop),
        );
    }
}

/// 绘制「伤害参考」分区表（双列暴击/期望 + 相对比例条）。
fn draw_damage_section(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &CharacterPanelData,
    section_y: f32,
    box_h: f32,
) {
    let box_y = draw_section_header_on_warm_backdrop(
        canvas,
        fonts,
        palette,
        MARGIN_X,
        section_y,
        CONTENT_W,
        "伤害参考",
        Some("同一动作，暴击值与期望值并列"),
        None,
        false,
    );

    let box_rect = Rect::new(MARGIN_X, box_y, CONTENT_W, box_h);
    draw_glass_panel(canvas, box_rect, 16.0, palette, false);

    let left_col = box_rect.x + 28.0;
    let crit_col = box_rect.x + box_rect.width - 296.0;
    let exp_col = box_rect.x + box_rect.width - 28.0;
    let bar_max_w = 490.0;

    let header_cy = box_rect.y + 32.0;
    canvas.draw_text_fast(
        fonts,
        "动作 / 条件",
        left_col,
        header_cy,
        &TextStyle::new(23.0, palette.text_muted).anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        "暴击伤害",
        crit_col,
        header_cy,
        &TextStyle::new(23.0, palette.text_muted).anchor(TextAnchor::RightCenter),
    );
    canvas.draw_text_fast(
        fonts,
        "期望伤害",
        exp_col,
        header_cy,
        &TextStyle::new(23.0, palette.gold_bright)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter),
    );
    canvas.stroke_line(
        Point::new(box_rect.x + 24.0, box_rect.y + 60.0),
        Point::new(box_rect.x + box_rect.width - 24.0, box_rect.y + 60.0),
        Stroke::new(1.1, CARD_HAIRLINE_ON_DARK),
    );

    let max_expected = data
        .damage_rows
        .iter()
        .map(|row| row.expected_value)
        .max()
        .unwrap_or(1)
        .max(1) as f32;

    for (idx, row) in data.damage_rows.iter().enumerate() {
        let ry = box_rect.y + 64.0 + idx as f32 * 64.0;
        let row_cy = ry + 28.0;

        if row.highlight {
            let hl = Rect::new(box_rect.x + 14.0, ry + 4.0, box_rect.width - 28.0, 56.0);
            let grad = LinearGradient::horizontal(
                hl.x,
                hl.x + hl.width,
                Color::rgba(232, 186, 88, 52),
                Color::rgba(232, 186, 88, 14),
            );
            canvas.fill_linear_gradient(hl, Radius::uniform(11.0), &grad);
            canvas.stroke_rounded_rect(
                hl,
                Radius::uniform(11.0),
                Stroke::new(1.0, Color::rgba(255, 226, 150, 74)),
            );
            canvas.fill_rounded_rect(
                Rect::new(hl.x, hl.y + 8.0, 4.5, hl.height - 16.0),
                Radius::uniform(2.0),
                palette.gold_bright,
            );
        } else if idx > 0 {
            canvas.stroke_line(
                Point::new(left_col, ry),
                Point::new(exp_col, ry),
                Stroke::new(0.9, CARD_HAIRLINE_ON_DARK),
            );
        }

        draw_diamond(
            canvas,
            left_col + 7.0,
            row_cy,
            4.5,
            if row.highlight {
                palette.gold_bright
            } else {
                palette.accent
            },
        );
        canvas.draw_text_fast(
            fonts,
            &row.label,
            left_col + 26.0,
            row_cy,
            &TextStyle::new(28.0, palette.text_primary)
                .weight(if row.highlight {
                    FontWeight::Bold
                } else {
                    FontWeight::Medium
                })
                .max_width(bar_max_w)
                .anchor(TextAnchor::LeftCenter)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );

        let bar_y = ry + 50.0;
        let ratio = (row.expected_value as f32 / max_expected).clamp(0.04, 1.0);
        let fill_w = (bar_max_w * ratio).max(10.0);
        canvas.fill_rounded_rect(
            Rect::new(left_col + 26.0, bar_y, bar_max_w, 5.0),
            Radius::uniform(2.5),
            Color::rgba(4, 8, 14, 108),
        );
        let (bar_start, bar_end) = if row.highlight {
            (Color::rgba(226, 166, 56, 170), Color::from_hex(0xFFF2BE))
        } else {
            (
                Color::rgba(130, 174, 198, 105),
                Color::rgba(214, 240, 255, 220),
            )
        };
        let bar_grad = LinearGradient::horizontal(
            left_col + 26.0,
            left_col + 26.0 + fill_w,
            bar_start,
            bar_end,
        );
        canvas.fill_linear_gradient(
            Rect::new(left_col + 26.0, bar_y, fill_w, 5.0),
            Radius::uniform(2.5),
            &bar_grad,
        );

        canvas.draw_text_fast(
            fonts,
            &format_thousands(row.crit_value),
            crit_col,
            row_cy,
            &TextStyle::new(34.0, palette.text_secondary)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::RightCenter),
        );
        canvas.draw_text_fast(
            fonts,
            &format_thousands(row.expected_value),
            exp_col,
            row_cy,
            &TextStyle::new(
                41.0,
                if row.highlight {
                    palette.gold_bright
                } else {
                    palette.text_primary
                },
            )
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter),
        );
    }

    if !data.damage_note.is_empty() {
        canvas.draw_text_fast(
            fonts,
            &data.damage_note,
            left_col,
            box_rect.y + box_rect.height - 28.0,
            &TextStyle::new(20.0, palette.text_muted).anchor(TextAnchor::LeftCenter),
        );
    }
}

/// 绘制底部可选排行榜摘要条。
fn draw_ranking_strip(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    ranking: &RankingStripData,
    y: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, 76.0);
    draw_glass_panel(canvas, rect, 14.0, palette, false);
    let cy = rect.y + rect.height / 2.0;

    canvas.draw_text_fast(
        fonts,
        "已上传记录排名",
        rect.x + 28.0,
        cy,
        &TextStyle::new(23.0, palette.text_secondary).anchor(TextAnchor::LeftCenter),
    );

    let mid_x = rect.x + rect.width * 0.50;
    canvas.draw_text_fast(
        fonts,
        "评分",
        mid_x - 28.0,
        cy,
        &TextStyle::new(23.0, palette.text_muted).anchor(TextAnchor::RightCenter),
    );
    canvas.draw_text_fast(
        fonts,
        &ranking.score_rank,
        mid_x - 10.0,
        cy,
        &TextStyle::new(38.0, palette.gold_bright)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );

    canvas.draw_text_fast(
        fonts,
        "伤害",
        rect.x + rect.width - 180.0,
        cy,
        &TextStyle::new(23.0, palette.text_muted).anchor(TextAnchor::RightCenter),
    );
    canvas.draw_text_fast(
        fonts,
        &ranking.damage_rank,
        rect.x + rect.width - 28.0,
        cy,
        &TextStyle::new(38.0, palette.text_primary)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter),
    );
}

// ── 角色面板静态装饰 SVG 预烘焙缓存（消除每次请求重复 XML 解析与光栅化） ──────────

#[derive(Clone, PartialEq, Eq, Hash)]
struct PortraitHaloKey {
    w: u32,
    h: u32,
    glow: String,
    accent: String,
}

fn cached_portrait_halo(w: u32, h: u32, glow: &str, accent: &str) -> Option<SvgIcon> {
    static CACHE: LazyLock<Mutex<HashMap<PortraitHaloKey, SvgIcon>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let key = PortraitHaloKey {
        w,
        h,
        glow: glow.to_owned(),
        accent: accent.to_owned(),
    };
    if let Some(hit) = CACHE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&key)
        .cloned()
    {
        return Some(hit);
    }
    let halo_svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}">
  <defs>
    <radialGradient id="pg" cx="50%" cy="38%" r="58%">
      <stop offset="0%" stop-color="{glow}" stop-opacity="0.34"/>
      <stop offset="58%" stop-color="{glow}" stop-opacity="0.10"/>
      <stop offset="100%" stop-color="{glow}" stop-opacity="0"/>
    </radialGradient>
    <radialGradient id="pg2" cx="50%" cy="22%" r="36%">
      <stop offset="0%" stop-color="#D9B77A" stop-opacity="0.24"/>
      <stop offset="100%" stop-color="#D9B77A" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect width="{w}" height="{h}" fill="url(#pg)"/>
  <rect width="{w}" height="{h}" fill="url(#pg2)"/>
  <circle cx="270" cy="370" r="215" fill="none" stroke="#B89252" stroke-opacity="0.28" stroke-width="1.4"/>
  <circle cx="270" cy="370" r="248" fill="none" stroke="{accent}" stroke-opacity="0.22" stroke-width="1.2" stroke-dasharray="5 7"/>
  <line x1="270" y1="36" x2="270" y2="924" stroke="#B89252" stroke-opacity="0.14" stroke-width="1.2"/>
</svg>"##
    );
    let icon = SvgIcon::from_viewbox_padded(halo_svg.as_bytes(), w, h, 0.0).ok()?;
    let mut guard = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if guard.len() < 16 {
        guard.insert(key, icon.clone());
    }
    Some(icon)
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct EchoStageKey {
    stage_w: u32,
    stage_h: u32,
    grade_glow_hex: String,
}

fn cached_echo_summary_stage(stage_w: u32, stage_h: u32, grade_glow_hex: &str) -> Option<SvgIcon> {
    static CACHE: LazyLock<Mutex<HashMap<EchoStageKey, SvgIcon>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let key = EchoStageKey {
        stage_w,
        stage_h,
        grade_glow_hex: grade_glow_hex.to_owned(),
    };
    if let Some(hit) = CACHE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&key)
        .cloned()
    {
        return Some(hit);
    }
    let stage_svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {stage_w} {stage_h}" width="{stage_w}" height="{stage_h}">
  <defs>
    <clipPath id="sc">
      <rect x="0" y="0" width="{stage_w}" height="{stage_h}" rx="15" ry="15"/>
    </clipPath>
    <radialGradient id="sg" cx="23%" cy="50%" r="64%">
      <stop offset="0%" stop-color="{grade_glow_hex}" stop-opacity="0.30"/>
      <stop offset="48%" stop-color="{grade_glow_hex}" stop-opacity="0.10"/>
      <stop offset="100%" stop-color="{grade_glow_hex}" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <g clip-path="url(#sc)">
    <rect x="0" y="0" width="{stage_w}" height="{stage_h}" fill="url(#sg)"/>
  </g>
</svg>"##
    );
    let icon = SvgIcon::from_viewbox_padded(stage_svg.as_bytes(), stage_w, stage_h, 0.0).ok()?;
    let mut guard = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if guard.len() < 32 {
        guard.insert(key, icon.clone());
    }
    Some(icon)
}

fn cached_constellation_stage(
    sw: u32,
    sh: u32,
    scale_x: f32,
    unlocked_chains: usize,
    glow: &str,
) -> Option<SvgIcon> {
    type StageKey = (u32, u32, usize, String);
    static CACHE: LazyLock<Mutex<HashMap<StageKey, SvgIcon>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let key = (sw, sh, unlocked_chains, glow.to_owned());
    if let Some(hit) = CACHE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&key)
        .cloned()
    {
        return Some(hit);
    }
    let sx = |x: f32| x * scale_x;
    let arch_beziers: [[(f32, f32); 4]; 6] = [
        [
            (118.0, 194.0),
            (172.0, 160.0),
            (242.0, 141.0),
            (306.0, 130.0),
        ],
        [
            (306.0, 130.0),
            (372.0, 113.0),
            (442.0, 100.0),
            (510.0, 94.0),
        ],
        [(510.0, 94.0), (548.0, 91.5), (586.0, 90.0), (624.0, 90.0)],
        [(624.0, 90.0), (662.0, 90.0), (700.0, 91.5), (738.0, 94.0)],
        [
            (738.0, 94.0),
            (806.0, 100.0),
            (876.0, 113.0),
            (942.0, 130.0),
        ],
        [
            (942.0, 130.0),
            (1006.0, 141.0),
            (1076.0, 160.0),
            (1130.0, 194.0),
        ],
    ];
    let mut arch_paths = String::new();
    for (idx, &[p0, p1, p2, p3]) in arch_beziers.iter().enumerate() {
        let active = idx < unlocked_chains;
        let stroke_col = if active { "#FFE49E" } else { "#D6E4F6" };
        let op = if active { "0.94" } else { "0.24" };
        if active {
            // 暗透玻璃上为已解锁共鸣链星轨叠加一层柔和金辉光晕
            arch_paths.push_str(&format!(
                r##"<path d="M {:.1} {:.1} C {:.1} {:.1}, {:.1} {:.1}, {:.1} {:.1}" fill="none" stroke="#FFE08C" stroke-opacity="0.28" stroke-width="6.0" stroke-linecap="round"/>"##,
                sx(p0.0),
                p0.1,
                sx(p1.0),
                p1.1,
                sx(p2.0),
                p2.1,
                sx(p3.0),
                p3.1,
            ));
        }
        arch_paths.push_str(&format!(
            r##"<path d="M {:.1} {:.1} C {:.1} {:.1}, {:.1} {:.1}, {:.1} {:.1}" fill="none" stroke="{stroke_col}" stroke-opacity="{op}" stroke-width="2.2"/>
<path d="M {:.1} {:.1} C {:.1} {:.1}, {:.1} {:.1}, {:.1} {:.1}" fill="none" stroke="{stroke_col}" stroke-opacity="0.20" stroke-width="1.0"/>"##,
            sx(p0.0),
            p0.1,
            sx(p1.0),
            p1.1,
            sx(p2.0),
            p2.1,
            sx(p3.0),
            p3.1,
            sx(p0.0),
            p0.1 - 8.0,
            sx(p1.0),
            p1.1 - 8.0,
            sx(p2.0),
            p2.1 - 8.0,
            sx(p3.0),
            p3.1 - 8.0,
        ));
    }

    let orbit_gold = "#F7D98A";
    let orbit_silver = "#CEE2FA";
    let cx = sx(624.0);
    let constellation_svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {sw} {sh}" width="{sw}" height="{sh}">
  <defs>
    <radialGradient id="sg" cx="50%" cy="54%" r="48%">
      <stop offset="0%" stop-color="{glow}" stop-opacity="0.24"/>
      <stop offset="65%" stop-color="{glow}" stop-opacity="0.06"/>
      <stop offset="100%" stop-color="{glow}" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect width="{sw}" height="{sh}" fill="url(#sg)"/>
  {arch_paths}
  <path d="M {ulx1:.1} 284.0 Q {ulcx:.1} 266.0, {ulx2:.1} 262.0" fill="none" stroke="{orbit_gold}" stroke-opacity="0.54" stroke-width="1.4"/>
  <path d="M {urx1:.1} 262.0 Q {urcx:.1} 266.0, {urx2:.1} 284.0" fill="none" stroke="{orbit_gold}" stroke-opacity="0.54" stroke-width="1.4"/>
  <path d="M {olx1:.1} 376.0 C {olc1x:.1} 330.0, {olc2x:.1} 302.0, {olx2:.1} 298.0" fill="none" stroke="{orbit_gold}" stroke-opacity="0.62" stroke-width="1.6"/>
  <path d="M {olx1o:.1} 380.0 C {olc1xo:.1} 324.0, {olc2xo:.1} 292.0, {olx2o:.1} 288.0" fill="none" stroke="{orbit_silver}" stroke-opacity="0.30" stroke-width="1.0"/>
  <path d="M {orx1:.1} 298.0 C {orc1x:.1} 302.0, {orc2x:.1} 330.0, {orx2:.1} 376.0" fill="none" stroke="{orbit_gold}" stroke-opacity="0.62" stroke-width="1.6"/>
  <path d="M {orx1o:.1} 288.0 C {orc1xo:.1} 292.0, {orc2xo:.1} 324.0, {orx2o:.1} 380.0" fill="none" stroke="{orbit_silver}" stroke-opacity="0.30" stroke-width="1.0"/>
  <path d="M {blx:.1} 436.0 Q {bcx1:.1} 474.0, {bmx1:.1} 478.0" fill="none" stroke="{orbit_gold}" stroke-opacity="0.62" stroke-width="1.6"/>
  <path d="M {bmx2:.1} 478.0 Q {bcx2:.1} 474.0, {brx:.1} 436.0" fill="none" stroke="{orbit_gold}" stroke-opacity="0.62" stroke-width="1.6"/>
  <path d="M {blx:.1} 445.0 Q {bcx1:.1} 484.0, {bmx1:.1} 488.0" fill="none" stroke="{orbit_silver}" stroke-opacity="0.28" stroke-width="1.0"/>
  <path d="M {bmx2:.1} 488.0 Q {bcx2:.1} 484.0, {brx:.1} 445.0" fill="none" stroke="{orbit_silver}" stroke-opacity="0.28" stroke-width="1.0"/>
  <line x1="{lx1:.1}" y1="330.0" x2="{lx2:.1}" y2="442.0" stroke="{orbit_gold}" stroke-opacity="0.40" stroke-width="1.2"/>
  <line x1="{rx1:.1}" y1="330.0" x2="{rx2:.1}" y2="442.0" stroke="{orbit_gold}" stroke-opacity="0.40" stroke-width="1.2"/>
  <line x1="{cx:.1}" y1="292.0" x2="{cx:.1}" y2="310.0" stroke="{orbit_gold}" stroke-opacity="0.54" stroke-width="1.3"/>
  <line x1="{cx:.1}" y1="400.0" x2="{cx:.1}" y2="416.0" stroke="{orbit_gold}" stroke-opacity="0.54" stroke-width="1.3"/>
</svg>"##,
        ulx1 = sx(430.0),
        ulcx = sx(494.0),
        ulx2 = sx(554.0),
        urx1 = sx(694.0),
        urcx = sx(754.0),
        urx2 = sx(818.0),
        olx1 = sx(184.0),
        olc1x = sx(204.0),
        olc2x = sx(264.0),
        olx2 = sx(326.0),
        olx1o = sx(172.0),
        olc1xo = sx(194.0),
        olc2xo = sx(256.0),
        olx2o = sx(322.0),
        orx1 = sx(922.0),
        orc1x = sx(984.0),
        orc2x = sx(1044.0),
        orx2 = sx(1064.0),
        orx1o = sx(926.0),
        orc1xo = sx(992.0),
        orc2xo = sx(1054.0),
        orx2o = sx(1076.0),
        blx = sx(254.0),
        bcx1 = sx(404.0),
        bmx1 = sx(564.0),
        bmx2 = sx(684.0),
        bcx2 = sx(844.0),
        brx = sx(994.0),
        lx1 = sx(418.0),
        lx2 = sx(576.0),
        rx1 = sx(830.0),
        rx2 = sx(672.0),
    );
    let icon = SvgIcon::from_viewbox_padded(constellation_svg.as_bytes(), sw, sh, 0.0).ok()?;
    let mut guard = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if guard.len() < 32 {
        guard.insert(key, icon.clone());
    }
    Some(icon)
}

/// 将角色立绘大幅柔化后作为柔和环境漫反射铺在画布上半区域，
/// 让玩家上传的每一张面板图色彩都能自然映进液态玻璃的折射倒角边，同时不破坏丝绸暗纹连贯性。
fn paint_portrait_ambient_bleed(canvas: &mut Canvas, portrait: Option<&Image>) {
    let Some(img) = portrait else {
        return;
    };
    let (bw, bh) = (96_u32, 112_u32);
    let Ok(small) = img.resize_fit(bw, bh, FitMode::Cover, ResizeFilter::Bilinear) else {
        return;
    };
    let Ok(mut blur_canvas) = Canvas::transparent(bw, bh) else {
        return;
    };
    blur_canvas.paste(&small, 0, 0);
    let _ = blur_canvas.blur(18);
    let blurred = blur_canvas.into_image();

    let target_w = canvas.width();
    let target_h = 1320_u32.min(canvas.height());
    let Ok(scaled) = blurred.resize_exact(target_w, target_h, ResizeFilter::Bilinear) else {
        return;
    };

    // 按椭圆衰减遮罩软化边缘：首屏左侧立绘与右侧属性区自然吃光，向下与向外缘完全融回丝绸暗底
    let src = scaled.as_premultiplied_rgba8();
    let mut masked = vec![0u8; src.len()];
    let wf = target_w as f32;
    let hf = target_h as f32;
    for y in 0..target_h {
        let ny = (y as f32 / hf - 0.36) / 0.64;
        let row_off = (y as usize) * (target_w as usize) * 4;
        for x in 0..target_w {
            let nx = (x as f32 / wf - 0.38) / 0.68;
            let dist2 = nx * nx + ny * ny;
            let falloff = (1.0 - dist2).clamp(0.0, 1.0);
            let w_alpha = falloff * falloff * 0.28;
            if w_alpha <= 0.002 {
                continue;
            }
            let i = row_off + (x as usize) * 4;
            masked[i] = (f32::from(src[i]) * w_alpha).round() as u8;
            masked[i + 1] = (f32::from(src[i + 1]) * w_alpha).round() as u8;
            masked[i + 2] = (f32::from(src[i + 2]) * w_alpha).round() as u8;
            masked[i + 3] = (255.0 * w_alpha).round() as u8;
        }
    }
    if let Ok(glow_img) = Image::from_premultiplied_rgba8(target_w, target_h, masked) {
        canvas.paste(&glow_img, 0, 0);
    }
}

/// 缓存无框悬浮声骸/武器背后使用的柔和径向光晕（无实体圆盘边缘，自然融入液态玻璃）。
fn cached_floating_aura(size: u32, glow_hex: &str, peak_opacity: f32) -> Option<SvgIcon> {
    type AuraKey = (u32, String, u16);
    static CACHE: LazyLock<Mutex<HashMap<AuraKey, SvgIcon>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let op_key = (peak_opacity * 1000.0).round() as u16;
    let key = (size, glow_hex.to_owned(), op_key);
    if let Some(hit) = CACHE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&key)
        .cloned()
    {
        return Some(hit);
    }
    let mid_op = peak_opacity * 0.34;
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}" width="{size}" height="{size}">
  <defs>
    <radialGradient id="fa" cx="50%" cy="50%" r="50%">
      <stop offset="0%" stop-color="{glow_hex}" stop-opacity="{peak_opacity:.2}"/>
      <stop offset="52%" stop-color="{glow_hex}" stop-opacity="{mid_op:.2}"/>
      <stop offset="100%" stop-color="{glow_hex}" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect width="{size}" height="{size}" fill="url(#fa)"/>
</svg>"##
    );
    let icon = SvgIcon::from_viewbox_padded(svg.as_bytes(), size, size, 0.0).ok()?;
    let mut guard = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if guard.len() < 48 {
        guard.insert(key, icon.clone());
    }
    Some(icon)
}

#[inline]
fn smoothstep01(t: f32) -> f32 {
    let c = t.clamp(0.0, 1.0);
    c * c * (3.0 - 2.0 * c)
}

/// 对半身裁切的声骸立绘做四边柔和羽化，让直切底边与侧肩自然溶入液态玻璃，无硬方切痕。
fn feather_rect_sprite(img: &Image, top_frac: f32, bot_frac: f32, side_frac: f32) -> Image {
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        return img.clone();
    }
    let src = img.as_premultiplied_rgba8();
    let mut dst = src.to_vec();
    let wf = w as f32;
    let hf = h as f32;
    let top_px = (hf * top_frac).max(0.0);
    let bot_px = (hf * bot_frac).max(0.0);
    let side_px = (wf * side_frac).max(0.0);

    for y in 0..h {
        let yf = y as f32 + 0.5;
        let fy_top = if top_px > 0.5 {
            smoothstep01(yf / top_px)
        } else {
            1.0
        };
        let fy_bot = if bot_px > 0.5 {
            smoothstep01((hf - yf) / bot_px)
        } else {
            1.0
        };
        let fy = fy_top * fy_bot;
        let row_off = (y as usize) * (w as usize) * 4;
        for x in 0..w {
            let xf = x as f32 + 0.5;
            let fx = if side_px > 0.5 {
                smoothstep01(xf / side_px) * smoothstep01((wf - xf) / side_px)
            } else {
                1.0
            };
            let f = fx * fy;
            if f >= 0.999 {
                continue;
            }
            let i = row_off + (x as usize) * 4;
            dst[i] = (f32::from(dst[i]) * f).round() as u8;
            dst[i + 1] = (f32::from(dst[i + 1]) * f).round() as u8;
            dst[i + 2] = (f32::from(dst[i + 2]) * f).round() as u8;
            dst[i + 3] = (f32::from(dst[i + 3]) * f).round() as u8;
        }
    }
    Image::from_premultiplied_rgba8(w, h, dst).unwrap_or_else(|_| img.clone())
}

/// 对对角延伸至贴边裁切的武器立绘做径向柔化羽化，让延伸剑锋在液态玻璃内自然淡出。
fn feather_radial_sprite(img: &Image, inner_ratio: f32) -> Image {
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        return img.clone();
    }
    let src = img.as_premultiplied_rgba8();
    let mut dst = src.to_vec();
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let max_r = cx.min(cy).max(1.0);
    let inner = inner_ratio.clamp(0.1, 0.95);
    let span = (1.0 - inner).max(0.05);

    for y in 0..h {
        let dy = (y as f32 + 0.5 - cy) / max_r;
        let row_off = (y as usize) * (w as usize) * 4;
        for x in 0..w {
            let dx = (x as f32 + 0.5 - cx) / max_r;
            let r = dx.hypot(dy);
            if r <= inner {
                continue;
            }
            let f = smoothstep01((1.0 - r) / span);
            let i = row_off + (x as usize) * 4;
            dst[i] = (f32::from(dst[i]) * f).round() as u8;
            dst[i + 1] = (f32::from(dst[i + 1]) * f).round() as u8;
            dst[i + 2] = (f32::from(dst[i + 2]) * f).round() as u8;
            dst[i + 3] = (f32::from(dst[i + 3]) * f).round() as u8;
        }
    }
    Image::from_premultiplied_rgba8(w, h, dst).unwrap_or_else(|_| img.clone())
}
