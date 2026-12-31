//! 声骸评分权重卡（`ww<角色>权重`）计算投影与去框化 1200px 画布绘制。
//!
//! 视觉层级规范（去套娃降噪 · 最多 2 层表面）：
//! - 全幅通透珍珠白氛围底图（无最外层装饰框线）；
//! - 顶部深曜石 Hero 锚点：角色头像 + 角色信息 + 总分或默认参考徽章；
//! - 板块一（副词条有效权重）：直接落在画布上，仅高亮展示非零有效词条与进度条，跳过空分级，
//!   无效 `×0` 词条收口为底部一行极简灰字，全 0 技能通道自动隐藏；
//! - 板块二（主词条与单件基准）：三列纯白悬浮卡（COST 4 / 3 / 1），内部以极细横线分隔单件评级，无嵌套小框；
//! - 板块三（声骸得分与评级门槛）：5 个轻盈纯白声骸槽位（默认模式隐藏）+ 无描边色标总评级门槛带。

use std::collections::BTreeMap;

use anyhow::{Result, anyhow, ensure};
use nuono_canvas::{
    Canvas, Color, FontBook, FontWeight, Image, LinearGradient, Radius, Rect, Stroke, TextAnchor,
    TextStyle,
};

use crate::{
    charinfo::model::CharacterSummary,
    render::{
        rich_text::element_color,
        theme::{
            ElementPalette, FastCanvasText, FastFontMeasure, NUM_FONT_FAMILY, draw_glass_panel,
            draw_nuono_footer, draw_stat_glyph, glyph_for_stat_name, grade_palette,
            new_atmospheric_canvas, wuwann_font_book,
        },
    },
};

use super::{
    MAX_CARD_HEIGHT, ScoreView,
    components::{HeroRightBox, draw_char_hero, draw_warning_panel, wrap_plain},
};

const W_CARD_W: u32 = 1200;
const W_MARGIN_X: f32 = 46.0;
const W_TOP_Y: f32 = 36.0;
const W_CONTENT_W: f32 = W_CARD_W as f32 - W_MARGIN_X * 2.0;
const W_SECTION_GAP: f32 = 34.0;
const W_FOOTER_H: f32 = 58.0;

pub(crate) fn effective_weight_rows(
    raw: &BTreeMap<String, f64>,
    skills: &[f64],
) -> Vec<(String, f64)> {
    let names = [
        "普攻伤害加成",
        "重击伤害加成",
        "共鸣技能伤害加成",
        "共鸣解放伤害加成",
    ];
    let mut rows = raw
        .iter()
        .filter(|(key, _)| key.as_str() != "技能伤害加成" && !names.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), *value))
        .collect::<BTreeMap<_, _>>();
    let base = raw.get("技能伤害加成").copied().unwrap_or_default();
    for (name, factor) in names.into_iter().zip(skills) {
        rows.insert(name.into(), base * factor);
    }
    rows.into_iter().collect()
}

fn grade_chip_colors(grade: &str, palette: &ElementPalette) -> (Color, Color, Color) {
    let (_, _, fg) = grade_palette(grade, palette);
    (
        fg,
        Color::rgba(fg.r, fg.g, fg.b, 24),
        Color::rgba(fg.r, fg.g, fg.b, 92),
    )
}

fn format_weight_value(v: f64) -> String {
    if v.abs() < 1e-9 {
        return "0".to_owned();
    }
    let s = format!("{v:.5}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// 在画布上直接绘制去框化分区标题（无外层大盒，靠留白与字号建立层级）。
fn draw_open_section_title(
    canvas: &mut Canvas,
    fonts: &FontBook,
    y: f32,
    title: &str,
    right_hint: &str,
) -> f32 {
    canvas.draw_text_fast(
        fonts,
        title,
        W_MARGIN_X,
        y + 16.0,
        &TextStyle::new(26.0, Color::from_hex(0x161F30))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    if !right_hint.is_empty() {
        canvas.draw_text_fast(
            fonts,
            right_hint,
            W_MARGIN_X + W_CONTENT_W,
            y + 17.0,
            &TextStyle::new(16.0, Color::from_hex(0x7B8598))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::RightCenter),
        );
    }
    y + 44.0
}

pub(super) fn draw_weights_canvas(
    uid: Option<&str>,
    role: &CharacterSummary,
    view: &ScoreView,
    avatar: Option<&Image>,
) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(role.attribute_id);
    let elem_col = element_color(Some(role.attribute_id), role.attribute_name.as_deref());
    let has_personal_panel = uid.is_some();

    let hero_h = 148.0;

    let ScoreView::Available(score) = view else {
        let reason = match view {
            ScoreView::Unavailable(msg) => msg.as_str(),
            ScoreView::Available(_) => unreachable!(),
        };
        let reason_lines = wrap_plain(
            fonts,
            &format!("评分暂不可用：{reason}"),
            17.0,
            W_CONTENT_W - 44.0,
        );
        let warn_h = 68.0 + reason_lines.len() as f32 * 26.0 + 40.0;
        let footer_y = W_TOP_Y + hero_h + 26.0 + warn_h + 24.0;
        let canvas_h = (footer_y + W_FOOTER_H + 18.0).ceil() as u32;
        let mut canvas = new_atmospheric_canvas(W_CARD_W, canvas_h, &palette)
            .map_err(|e| anyhow!("创建权重画布失败: {e}"))?;
        let hero_subtitle = uid
            .map(|id| format!("UID {id}"))
            .unwrap_or_else(|| "默认参考模板".to_owned());
        draw_char_hero(
            &mut canvas,
            fonts,
            Rect::new(W_MARGIN_X, W_TOP_Y, W_CONTENT_W, hero_h),
            role,
            avatar,
            "声骸评分权重",
            elem_col,
            &hero_subtitle,
            HeroRightBox::StatusPill {
                label: "评分暂不可用".to_owned(),
                bg: Color::rgba(220, 140, 40, 42),
                stroke: Color::rgba(235, 165, 65, 165),
                text: Color::from_hex(0xFFD58A),
            },
        );
        let wr = Rect::new(W_MARGIN_X, W_TOP_Y + hero_h + 26.0, W_CONTENT_W, warn_h);
        draw_warning_panel(
            &mut canvas,
            fonts,
            wr,
            &reason_lines,
            "权重选择需要可信的角色、链数及装备词条，请先使用 ww刷新全部面板 同步最新数据。",
        );
        draw_nuono_footer(&mut canvas, &palette, W_MARGIN_X, footer_y, W_CONTENT_W);
        return Ok(canvas);
    };

    // 整理副词条：将非零有效词条与零权重词条分离，避免整屏堆满带框的 ×0 噪声。
    let mut sub_rows =
        effective_weight_rows(&score.template.sub_props, &score.template.skill_weight);
    sub_rows.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    let active_subs: Vec<(String, f64)> = sub_rows
        .iter()
        .filter(|(_, w)| w.abs() > 1e-9)
        .cloned()
        .collect();
    let zero_sub_names: Vec<&str> = sub_rows
        .iter()
        .filter(|(_, w)| w.abs() <= 1e-9)
        .map(|(name, _)| name.as_str())
        .collect();
    let max_sub_weight = active_subs
        .iter()
        .map(|(_, w)| *w)
        .fold(0.0_f64, f64::max)
        .max(0.001);

    // 仅保留非空 S / A / B 分级条目，省去空行占位。
    let tier_entries: Vec<(&str, &[String], Color, Color)> = [
        (
            "S 级",
            score.template.grade.valid_s.as_slice(),
            Color::from_hex(0xB47712),
            Color::rgba(222, 166, 48, 32),
        ),
        (
            "A 级",
            score.template.grade.valid_a.as_slice(),
            Color::from_hex(0x7B3FA8),
            Color::rgba(138, 66, 178, 24),
        ),
        (
            "B 级",
            score.template.grade.valid_b.as_slice(),
            Color::from_hex(0x167D67),
            Color::rgba(20, 130, 107, 24),
        ),
    ]
    .into_iter()
    .filter(|(_, list, _, _)| !list.is_empty())
    .collect();

    // 技能伤害通道系数：仅当存在非零系数时展示。
    let active_channels: Vec<(&str, f64)> = ["普攻", "重击", "共鸣技能", "共鸣解放"]
        .into_iter()
        .zip(&score.template.skill_weight)
        .filter(|(_, v)| v.abs() > 1e-9)
        .map(|(name, v)| (name, *v))
        .collect();

    let zero_summary_lines: Vec<String> = if zero_sub_names.is_empty() {
        Vec::new()
    } else {
        wrap_plain(
            fonts,
            &format!("不计分副词条：{}", zero_sub_names.join("、")),
            15.5,
            W_CONTENT_W,
        )
    };

    // 整理 COST 4 / 3 / 1 主词条（仅非零生效项，按权重降序）。
    struct CostWeightGroup {
        cost: u8,
        score_idx: usize,
        rows: Vec<(String, f64)>,
        max_w: f64,
    }
    let cost_order: [(u8, usize); 3] = [(4, 2), (3, 1), (1, 0)];
    let mut cost_lists: Vec<CostWeightGroup> = Vec::with_capacity(3);
    let mut max_cost_rows = 1usize;
    for &(cost, score_idx) in &cost_order {
        let mut rows = effective_weight_rows(
            &score.template.main_props[&cost.to_string()],
            &score.template.skill_weight,
        );
        rows.retain(|(_, w)| w.abs() > 1e-9);
        rows.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        let max_w = rows
            .iter()
            .map(|(_, w)| *w)
            .fold(0.0_f64, f64::max)
            .max(0.001);
        max_cost_rows = max_cost_rows.max(rows.len().max(1));
        cost_lists.push(CostWeightGroup {
            cost,
            score_idx,
            rows,
            max_w,
        });
    }

    // 说明提示（直接以左侧轻金条落在画布上，不再包一层黄色方框）。
    let mut notes = score.notes();
    if !has_personal_panel {
        notes.insert(
            0,
            format!(
                "当前未缓存该角色面板，以下为 0 链默认参考权重；发送 ww{}面板 同步后再查可查看个人声骸得分与高链适配。",
                role.role_name
            ),
        );
    }
    let note_wrapped: Vec<Vec<String>> = notes
        .iter()
        .map(|n| wrap_plain(fonts, n, 15.5, W_CONTENT_W - 22.0))
        .collect();
    let notes_h = if note_wrapped.is_empty() {
        0.0
    } else {
        let lines: usize = note_wrapped.iter().map(Vec::len).sum();
        lines as f32 * 23.0 + (note_wrapped.len().saturating_sub(1)) as f32 * 4.0 + 4.0
    };

    // 精确测算各区高度（零嵌套大壳）。
    let tier_h = if tier_entries.is_empty() {
        0.0
    } else {
        tier_entries.len() as f32 * 36.0 + 12.0
    };
    let sub_row_h = 56.0;
    let sub_grid_rows = active_subs.len().div_ceil(2);
    let sub_grid_h = if sub_grid_rows == 0 {
        0.0
    } else {
        sub_grid_rows as f32 * sub_row_h
    };
    let channel_h = if active_channels.is_empty() {
        0.0
    } else {
        42.0 + 8.0
    };
    let zero_h = if zero_summary_lines.is_empty() {
        0.0
    } else {
        10.0 + zero_summary_lines.len() as f32 * 22.0
    };
    let sec1_h = 44.0 + tier_h + sub_grid_h + channel_h + zero_h;

    let cost_row_h = 38.0;
    let cost_card_h = 62.0 + max_cost_rows as f32 * cost_row_h + 18.0 + 84.0;
    let sec2_h = 44.0 + 6.0 + cost_card_h;

    let slots_block_h = if has_personal_panel {
        106.0 + 18.0
    } else {
        0.0
    };
    let grade_bar_h = 64.0;
    let footnote_h = 34.0;
    let sec3_h = 44.0 + 6.0 + slots_block_h + grade_bar_h + 16.0 + footnote_h;

    let mut total_h = W_TOP_Y + hero_h;
    if notes_h > 0.0 {
        total_h += 22.0 + notes_h;
    }
    total_h += W_SECTION_GAP + sec1_h + W_SECTION_GAP + sec2_h + W_SECTION_GAP + sec3_h;
    let footer_y = total_h + 16.0;
    let canvas_h = (footer_y + W_FOOTER_H + 18.0).ceil() as u32;
    ensure!(canvas_h <= MAX_CARD_HEIGHT, "角色权重图超出高度上限");

    let mut canvas = new_atmospheric_canvas(W_CARD_W, canvas_h, &palette)
        .map_err(|e| anyhow!("创建权重画布失败: {e}"))?;

    // 顶栏深曜石 Hero
    let hero_rect = Rect::new(W_MARGIN_X, W_TOP_Y, W_CONTENT_W, hero_h);
    let (hero_subtitle, hero_right) = match uid {
        Some(uid) => (
            format!("UID {uid}  ·  模板：{}", score.template_name),
            HeroRightBox::Score {
                score: score.total_score,
                grade: score.total_grade.to_string(),
            },
        ),
        None => (
            format!("默认通用参考  ·  模板：{}", score.template_name),
            HeroRightBox::StatusPill {
                label: "默认参考权重".to_owned(),
                bg: Color::rgba(218, 178, 96, 36),
                stroke: Color::rgba(232, 192, 112, 172),
                text: Color::from_hex(0xFFE5A4),
            },
        ),
    };
    draw_char_hero(
        &mut canvas,
        fonts,
        hero_rect,
        role,
        avatar,
        "声骸评分权重",
        elem_col,
        &hero_subtitle,
        hero_right,
    );

    let mut y = hero_rect.bottom();

    // 轻量化模板提示（无背景框，仅左侧 3.5px 鎏金竖线引导）
    if notes_h > 0.0 {
        y += 22.0;
        canvas.fill_rounded_rect(
            Rect::new(W_MARGIN_X + 2.0, y + 2.0, 3.5, notes_h - 4.0),
            Radius::uniform(1.75),
            Color::from_hex(0xC98B24),
        );
        let mut ny = y + 1.0;
        for lines in &note_wrapped {
            for line in lines {
                canvas.draw_text_fast(
                    fonts,
                    line,
                    W_MARGIN_X + 18.0,
                    ny,
                    &TextStyle::new(15.5, Color::from_hex(0x7A561A))
                        .weight(FontWeight::Medium)
                        .anchor(TextAnchor::LeftTop),
                );
                ny += 23.0;
            }
            ny += 4.0;
        }
        y += notes_h;
    }

    // ── 板块一：副词条有效权重（直接落在画布，去外壳去小框） ──
    y += W_SECTION_GAP;
    let mut sy = draw_open_section_title(
        &mut canvas,
        fonts,
        y,
        "副词条有效权重",
        "已折算技能通道系数",
    );

    // S / A / B 非空分级行（无灰底长条，仅紧凑色标胶囊 + 清晰正文字）
    if !tier_entries.is_empty() {
        for (label, list, col, bg) in &tier_entries {
            let badge = Rect::new(W_MARGIN_X, sy + 2.0, 62.0, 26.0);
            canvas.fill_rounded_rect(badge, Radius::uniform(13.0), *bg);
            canvas.draw_text_fast(
                fonts,
                label,
                badge.x + badge.width * 0.5,
                badge.y + badge.height * 0.5,
                &TextStyle::new(14.0, *col)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
            let joined = list.join("  ·  ");
            canvas.draw_text_fast(
                fonts,
                &joined,
                badge.right() + 14.0,
                sy + 15.0,
                &TextStyle::new(18.0, Color::from_hex(0x232C3E))
                    .weight(FontWeight::SemiBold)
                    .anchor(TextAnchor::LeftCenter),
            );
            sy += 36.0;
        }
        sy += 12.0;
    }

    // 2 列有效副词条权重进度条（无外框，直接以进度条与数值形成视觉焦点）
    let col_gap = 44.0;
    let col_w = (W_CONTENT_W - col_gap) * 0.5;
    for (idx, (name, weight)) in active_subs.iter().enumerate() {
        let r_idx = idx / 2;
        let c_idx = idx % 2;
        let rx = W_MARGIN_X + c_idx as f32 * (col_w + col_gap);
        let ry = sy + r_idx as f32 * sub_row_h;

        draw_stat_glyph(
            &mut canvas,
            glyph_for_stat_name(name),
            rx,
            ry + 8.0,
            18,
            Color::from_hex(0xA6741E),
        );
        canvas.draw_text_fast(
            fonts,
            name,
            rx + 28.0,
            ry + 17.0,
            &TextStyle::new(19.5, Color::from_hex(0x182234))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );
        let val_txt = format!("×{}", format_weight_value(*weight));
        canvas.draw_text_fast(
            fonts,
            &val_txt,
            rx + col_w,
            ry + 17.0,
            &TextStyle::new(22.0, Color::from_hex(0xA46E14))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter),
        );

        // 纤细现代进度条
        let track = Rect::new(rx, ry + 36.0, col_w, 7.0);
        canvas.fill_rounded_rect(track, Radius::uniform(3.5), Color::rgba(28, 38, 56, 16));
        let ratio = (*weight / max_sub_weight).clamp(0.05, 1.0) as f32;
        let fill_rect = Rect::new(track.x, track.y, (track.width * ratio).max(10.0), 7.0);
        let bar_grad = LinearGradient::horizontal(
            fill_rect.x,
            fill_rect.right(),
            Color::from_hex(0xD4A246),
            Color::from_hex(0xB37D1E),
        );
        canvas.fill_linear_gradient(fill_rect, Radius::uniform(3.5), &bar_grad);
    }
    sy += sub_grid_h;

    // 技能伤害通道系数（存在非零通道时单行清爽展示）
    if !active_channels.is_empty() {
        sy += 8.0;
        let ch_y = sy + 16.0;
        let lbl_style = TextStyle::new(16.0, Color::from_hex(0x6D778B))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter);
        canvas.draw_text_fast(fonts, "技能通道", W_MARGIN_X, ch_y, &lbl_style);
        let mut px = W_MARGIN_X + fonts.measure_fast("技能通道", &lbl_style).width + 16.0;
        for (cname, cval) in &active_channels {
            let label = format!("{cname} ×{}", format_weight_value(*cval));
            let ps = TextStyle::new(15.5, Color::from_hex(0x2B4D96))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::Center);
            let pw = fonts.measure_fast(&label, &ps).width + 26.0;
            let pr = Rect::new(px, sy + 1.0, pw, 30.0);
            canvas.fill_rounded_rect(pr, Radius::uniform(15.0), Color::rgba(46, 94, 186, 20));
            canvas.draw_text_fast(fonts, &label, pr.x + pw * 0.5, ch_y, &ps);
            px += pw + 10.0;
        }
        sy += 42.0;
    }

    // 零权重副词条收口为一行克制灰字
    if !zero_summary_lines.is_empty() {
        sy += 10.0;
        for line in &zero_summary_lines {
            canvas.draw_text_fast(
                fonts,
                line,
                W_MARGIN_X,
                sy,
                &TextStyle::new(15.5, Color::from_hex(0x8D95A5))
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::LeftTop),
            );
            sy += 22.0;
        }
    }

    y += sec1_h;

    // ── 板块二：COST 4 / 3 / 1 主词条权重（全图核心纯白悬浮卡组，仅 1 层表面） ──
    y += W_SECTION_GAP;
    let cy = draw_open_section_title(
        &mut canvas,
        fonts,
        y,
        "主词条权重与单件基准",
        "仅展示非零生效词条",
    ) + 6.0;
    let card_gap = 18.0;
    let cw3 = (W_CONTENT_W - card_gap * 2.0) / 3.0;
    for (
        ci,
        CostWeightGroup {
            cost,
            score_idx,
            rows,
            max_w,
        },
    ) in cost_lists.iter().enumerate()
    {
        let cr = Rect::new(
            W_MARGIN_X + ci as f32 * (cw3 + card_gap),
            cy,
            cw3,
            cost_card_h,
        );
        draw_glass_panel(&mut canvas, cr, 18.0, &palette, false);

        // 顶部留白式表头（无重底色条，仅下方一条极细分割线）
        let pad_x = 22.0;
        canvas.draw_text_fast(
            fonts,
            &format!("COST {cost}"),
            cr.x + pad_x,
            cr.y + 30.0,
            &TextStyle::new(22.0, Color::from_hex(0x162033))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        let base_max = score
            .template
            .score_max
            .get(*score_idx)
            .copied()
            .unwrap_or(0.0);
        canvas.draw_text_fast(
            fonts,
            &format!("基准 {base_max:.2}"),
            cr.right() - pad_x,
            cr.y + 31.0,
            &TextStyle::new(15.5, Color::from_hex(0x6D7890))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::RightCenter),
        );
        canvas.fill_rect(
            Rect::new(cr.x + pad_x, cr.y + 52.0, cr.width - pad_x * 2.0, 1.0),
            Color::rgba(24, 34, 54, 16),
        );

        let mut ry = cr.y + 66.0;
        if rows.is_empty() {
            canvas.draw_text_fast(
                fonts,
                "无有效主词条权重",
                cr.x + cr.width * 0.5,
                ry + 16.0,
                &TextStyle::new(16.0, Color::from_hex(0x909AB0))
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::Center),
            );
        } else {
            for (mname, mw) in rows {
                canvas.draw_text_fast(
                    fonts,
                    mname,
                    cr.x + pad_x,
                    ry + 12.0,
                    &TextStyle::new(17.5, Color::from_hex(0x232D40))
                        .weight(FontWeight::SemiBold)
                        .anchor(TextAnchor::LeftCenter),
                );
                canvas.draw_text_fast(
                    fonts,
                    &format!("×{}", format_weight_value(*mw)),
                    cr.right() - pad_x,
                    ry + 12.0,
                    &TextStyle::new(18.5, Color::from_hex(0xA46E14))
                        .family(NUM_FONT_FAMILY)
                        .weight(FontWeight::Bold)
                        .anchor(TextAnchor::RightCenter),
                );
                // 极细轻柔占比条，快速对比同一 COST 下的首选主词条
                let ratio = (*mw / *max_w).clamp(0.08, 1.0) as f32;
                let bar_full = cr.width - pad_x * 2.0;
                canvas.fill_rounded_rect(
                    Rect::new(cr.x + pad_x, ry + 27.0, bar_full, 3.0),
                    Radius::uniform(1.5),
                    Color::rgba(24, 34, 54, 10),
                );
                canvas.fill_rounded_rect(
                    Rect::new(cr.x + pad_x, ry + 27.0, (bar_full * ratio).max(8.0), 3.0),
                    Radius::uniform(1.5),
                    Color::rgba(196, 144, 48, 150),
                );
                ry += cost_row_h;
            }
        }

        // 底部以一条细线分隔单件评级比例（去掉嵌套小盒）
        let div_y = cr.bottom() - 82.0;
        canvas.fill_rect(
            Rect::new(cr.x + pad_x, div_y, cr.width - pad_x * 2.0, 1.0),
            Color::rgba(24, 34, 54, 14),
        );
        canvas.draw_text_fast(
            fonts,
            "单件评级比例",
            cr.x + pad_x,
            div_y + 18.0,
            &TextStyle::new(13.5, Color::from_hex(0x848EA3))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );
        let grades = ["C", "B", "A", "S", "SS", "SSS"];
        let cell_w = (cr.width - pad_x * 2.0) / 3.0;
        for (gi, ratio) in score.template.props_grade[*score_idx]
            .iter()
            .enumerate()
            .take(6)
        {
            let gr = gi / 3;
            let gc = gi % 3;
            let gx = cr.x + pad_x + gc as f32 * cell_w;
            let gy = div_y + 39.0 + gr as f32 * 22.0;
            let (_, _, gcol) = grade_palette(grades[gi], &palette);
            canvas.draw_text_fast(
                fonts,
                &format!("{} {:.0}%", grades[gi], ratio * 100.0),
                gx + cell_w * 0.5,
                gy,
                &TextStyle::new(14.5, gcol)
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }
    }

    y += sec2_h;

    // ── 板块三：当前装备声骸得分与总评级门槛（去大外壳） ──
    y += W_SECTION_GAP;
    let sr3_title = if has_personal_panel {
        "当前装备声骸得分与总评级门槛"
    } else {
        "声骸总评级门槛"
    };
    let mut ey =
        draw_open_section_title(&mut canvas, fonts, y, sr3_title, "总分按 250 分制评定") + 6.0;

    if has_personal_panel {
        let slot_gap = 14.0;
        let slot_w = (W_CONTENT_W - slot_gap * 4.0) / 5.0;
        for slot_idx in 0..5usize {
            let xr = Rect::new(
                W_MARGIN_X + slot_idx as f32 * (slot_w + slot_gap),
                ey,
                slot_w,
                106.0,
            );
            if let Some(echo) = score.echoes.iter().find(|e| e.slot == slot_idx) {
                let grade_str = echo.grade.to_string();
                let (fg_g, bg_g, _) = grade_chip_colors(&grade_str, &palette);
                draw_glass_panel(&mut canvas, xr, 16.0, &palette, false);
                canvas.draw_text_fast(
                    fonts,
                    &format!("{} 号位 · C{}", slot_idx + 1, echo.cost),
                    xr.x + slot_w * 0.5,
                    xr.y + 22.0,
                    &TextStyle::new(14.5, Color::from_hex(0x758098))
                        .family(NUM_FONT_FAMILY)
                        .weight(FontWeight::SemiBold)
                        .anchor(TextAnchor::Center),
                );
                canvas.draw_text_fast(
                    fonts,
                    &format!("{:.2}", echo.normalized_score),
                    xr.x + slot_w * 0.5,
                    xr.y + 54.0,
                    &TextStyle::new(29.0, Color::from_hex(0x162033))
                        .family(NUM_FONT_FAMILY)
                        .weight(FontWeight::Bold)
                        .anchor(TextAnchor::Center),
                );
                let pill = Rect::new(xr.x + (slot_w - 58.0) * 0.5, xr.bottom() - 28.0, 58.0, 21.0);
                canvas.fill_rounded_rect(pill, Radius::uniform(10.5), bg_g);
                canvas.draw_text_fast(
                    fonts,
                    &grade_str,
                    pill.x + pill.width * 0.5,
                    pill.y + pill.height * 0.5,
                    &TextStyle::new(13.5, fg_g)
                        .family(NUM_FONT_FAMILY)
                        .weight(FontWeight::Bold)
                        .anchor(TextAnchor::Center),
                );
            } else {
                canvas.fill_rounded_rect(
                    xr,
                    Radius::uniform(16.0),
                    Color::rgba(255, 255, 255, 132),
                );
                canvas.stroke_rounded_rect(
                    xr,
                    Radius::uniform(16.0),
                    Stroke::new(1.0, Color::rgba(28, 38, 56, 20)),
                );
                canvas.draw_text_fast(
                    fonts,
                    &format!("{} 号位", slot_idx + 1),
                    xr.x + slot_w * 0.5,
                    xr.y + 36.0,
                    &TextStyle::new(14.5, Color::from_hex(0x98A2B6))
                        .weight(FontWeight::Medium)
                        .anchor(TextAnchor::Center),
                );
                canvas.draw_text_fast(
                    fonts,
                    "未装备",
                    xr.x + slot_w * 0.5,
                    xr.y + 66.0,
                    &TextStyle::new(16.5, Color::from_hex(0xA4AEBF))
                        .weight(FontWeight::Medium)
                        .anchor(TextAnchor::Center),
                );
            }
        }
        ey += 106.0 + 18.0;
    }

    // 6 格总评级门槛（柔和色标胶囊，无硬描边）
    let grades = ["C", "B", "A", "S", "SS", "SSS"];
    let g_gap = 12.0;
    let gw = (W_CONTENT_W - g_gap * 5.0) / 6.0;
    for (gi, threshold) in score.template.total_grade.iter().enumerate().take(6) {
        let gr = Rect::new(W_MARGIN_X + gi as f32 * (gw + g_gap), ey, gw, grade_bar_h);
        let (fg_g, bg_g, _) = grade_chip_colors(grades[gi], &palette);
        canvas.fill_rounded_rect(gr, Radius::uniform(14.0), bg_g);
        canvas.draw_text_fast(
            fonts,
            grades[gi],
            gr.x + gw * 0.5,
            gr.y + 21.0,
            &TextStyle::new(17.5, fg_g)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
        canvas.draw_text_fast(
            fonts,
            &format!("≥ {:.1}", threshold * 250.0),
            gr.x + gw * 0.5,
            gr.y + 45.0,
            &TextStyle::new(16.0, Color::from_hex(0x283246))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::Center),
        );
    }
    ey += grade_bar_h + 16.0;

    canvas.draw_text_fast(
        fonts,
        "算法：百分比词条按百分点计分，单件原始分 ÷ 基准 × 50 向下取两位小数；评分仅衡量词条质量，不随当前武器变化。",
        W_MARGIN_X,
        ey + 4.0,
        &TextStyle::new(14.5, Color::from_hex(0x838D9F))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftTop),
    );

    draw_nuono_footer(&mut canvas, &palette, W_MARGIN_X, footer_y, W_CONTENT_W);
    Ok(canvas)
}
