//! 轻量三人配队联合伤害与双队横评白瓷鎏金矢量卡片绘制器（纯 `nuono-canvas`）。
//!
//! 视觉规范：
//! - 880px 竖长窄画幅，严格延续 WuWaNN 白调轻奢三色（珍珠白卡片 + 曜石黑灰文字 + 鸣潮鎏金高亮）；
//! - 顶栏深曜石流光 Hero 聚焦联合期望/暴击总伤与入队总增幅；
//! - 单队模式展示伤害占比条 + 每位成员真实面板配装与单人→入队增伤明细；
//! - 双队横评模式展示胜负差值 Hero + 单人/增益叠加对比柱 + A/B 两队紧凑成员明细。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::collections::BTreeMap;

use anyhow::{Result, anyhow};
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Radius, Rect,
    ResizeFilter, Stroke, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use crate::{
    charinfo::damage::{EnemyDefenseLevel, EnemyScenario},
    render::{
        card_primitives::{encode_canvas_with_output, format_thousands},
        theme::{
            ElementPalette, NUM_FONT_FAMILY, draw_atmospheric_background, draw_glass_panel,
            draw_nuono_footer, element_badge_image, wuwann_font_book,
        },
    },
    teamconfig::team_damage::{
        ComparisonWinner, MemberDamageReport, MemberModeSelection, MemberOutputKind,
        TeamComparisonReport, TeamDamageReport,
    },
};

const CARD_W: u32 = 880;
const MARGIN_X: f32 = 24.0;
const TOP_Y: f32 = 24.0;
const CONTENT_W: f32 = CARD_W as f32 - MARGIN_X * 2.0;
const SECTION_GAP: f32 = 16.0;
const FOOTER_H: f32 = 64.0;

/// 队内各输出位伤害占比条的克制三色序列（鎏金 / 深石板蓝灰 / 暮紫灰）。
const SHARE_COLORS: [Color; 3] = [
    Color::from_hex(0xBA9147),
    Color::from_hex(0x3B4B66),
    Color::from_hex(0x7A6594),
];

const LIFT_GREEN_BG: Color = Color::rgba(20, 130, 107, 24);
const LIFT_GREEN_BORDER: Color = Color::rgba(20, 130, 107, 110);
const LIFT_GREEN_TEXT: Color = Color::from_hex(0x0E735E);

const GOLD_SOFT_BG: Color = Color::rgba(186, 145, 71, 26);
const GOLD_SOFT_BORDER: Color = Color::rgba(186, 145, 71, 125);
const GOLD_DARK_TEXT: Color = Color::from_hex(0x966818);

/// 渲染单支配队联合伤害卡片。
pub fn render_team_damage_card(
    uid: &str,
    report: &TeamDamageReport,
    avatars: &BTreeMap<u32, Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(
        report
            .members
            .first()
            .map_or(0, |member| member.attribute_id),
    );

    let hero_h = 164.0;
    let share_h = if report.dps_member_count > 0 {
        86.0
    } else {
        0.0
    };
    let member_h = 166.0;
    let member_gap = 12.0;
    let members_total_h = if report.members.is_empty() {
        0.0
    } else {
        report.members.len() as f32 * member_h
            + (report.members.len().saturating_sub(1)) as f32 * member_gap
    };
    let note_lines = wrap_simple(fonts, &report.methodology_note, 13.0, CONTENT_W - 36.0);
    let note_h = 24.0 + note_lines.len() as f32 * 20.0;

    let mut total_h = TOP_Y + hero_h + SECTION_GAP;
    if share_h > 0.0 {
        total_h += share_h + SECTION_GAP;
    }
    total_h += members_total_h + SECTION_GAP + note_h + 12.0 + FOOTER_H + 14.0;

    let mut canvas = Canvas::new(CARD_W, total_h.ceil() as u32, palette.bg_mid)
        .map_err(|err| anyhow!("创建配队伤害画布失败: {err}"))?;
    draw_atmospheric_background(&mut canvas, &palette);

    let mut y = TOP_Y;
    draw_single_hero(
        &mut canvas,
        fonts,
        Rect::new(MARGIN_X, y, CONTENT_W, hero_h),
        uid,
        report,
        avatars,
    );
    y += hero_h + SECTION_GAP;

    if share_h > 0.0 {
        draw_share_bar_card(
            &mut canvas,
            fonts,
            &palette,
            Rect::new(MARGIN_X, y, CONTENT_W, share_h),
            report,
        );
        y += share_h + SECTION_GAP;
    }

    let mut dps_color_idx = 0usize;
    for (idx, member) in report.members.iter().enumerate() {
        let share_color = if matches!(member.output, MemberOutputKind::Damage { .. }) {
            let c = SHARE_COLORS[dps_color_idx % SHARE_COLORS.len()];
            dps_color_idx += 1;
            Some(c)
        } else {
            None
        };
        draw_member_detail_card(
            &mut canvas,
            fonts,
            &palette,
            Rect::new(MARGIN_X, y, CONTENT_W, member_h),
            member,
            avatars.get(&member.role_id),
            share_color,
        );
        y += member_h;
        if idx + 1 < report.members.len() {
            y += member_gap;
        }
    }
    y += SECTION_GAP;

    draw_methodology_note(
        &mut canvas,
        fonts,
        &palette,
        Rect::new(MARGIN_X, y, CONTENT_W, note_h),
        &note_lines,
    );
    y += note_h + 10.0;

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, y, CONTENT_W);
    encode_canvas_with_output(canvas, output)
}

/// 渲染两支配队并排对比卡片。
pub fn render_team_comparison_card(
    uid: &str,
    comparison: &TeamComparisonReport,
    avatars: &BTreeMap<u32, Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(
        comparison
            .left
            .members
            .first()
            .map_or(0, |member| member.attribute_id),
    );

    let hero_h = 204.0;
    let bar_h = 128.0;
    let compact_row_h = 78.0;
    let block_header_h = 46.0;
    let block_pad = 14.0;
    let left_h = block_header_h
        + block_pad
        + comparison.left.members.len() as f32 * compact_row_h
        + comparison.left.members.len().saturating_sub(1) as f32 * 8.0
        + block_pad;
    let right_h = block_header_h
        + block_pad
        + comparison.right.members.len() as f32 * compact_row_h
        + comparison.right.members.len().saturating_sub(1) as f32 * 8.0
        + block_pad;

    let has_dual_mode = comparison
        .left
        .members
        .iter()
        .chain(comparison.right.members.iter())
        .any(|m| !matches!(m.mode_selection, MemberModeSelection::Default));
    let mode_clause = if has_dual_mode {
        "；双模态角色已按当前队友自动择优或按括号锁定"
    } else {
        ""
    };
    let enemy_badge = comparison.left.enemy.summary_badge();
    let note_text = if comparison.left.unowned_count > 0 || comparison.right.unowned_count > 0 {
        format!(
            "目标敌人：{enemy_badge} · 口径：按双方已缓存面板与实战配装互加增益，以排行基准招式单轮输出聚合估算{mode_clause}（含未缓存成员按0+1默认辅助计入增益，非全流程排轴 DPS）"
        )
    } else {
        format!(
            "目标敌人：{enemy_badge} · 口径：按双方全员当前缓存面板与实战配装（链数/武器/合鸣/首位声骸）互加增益，以排行基准招式单轮输出聚合估算{mode_clause}（非全流程排轴 DPS）"
        )
    };
    let note_lines = wrap_simple(fonts, &note_text, 13.0, CONTENT_W - 36.0);
    let note_h = 24.0 + note_lines.len() as f32 * 20.0;

    let total_h = TOP_Y
        + hero_h
        + SECTION_GAP
        + bar_h
        + SECTION_GAP
        + left_h
        + SECTION_GAP
        + right_h
        + SECTION_GAP
        + note_h
        + 10.0
        + FOOTER_H
        + 14.0;

    let mut canvas = Canvas::new(CARD_W, total_h.ceil() as u32, palette.bg_mid)
        .map_err(|err| anyhow!("创建配队对比画布失败: {err}"))?;
    draw_atmospheric_background(&mut canvas, &palette);

    let mut y = TOP_Y;
    draw_comparison_hero(
        &mut canvas,
        fonts,
        Rect::new(MARGIN_X, y, CONTENT_W, hero_h),
        uid,
        comparison,
    );
    y += hero_h + SECTION_GAP;

    draw_comparison_bars(
        &mut canvas,
        fonts,
        &palette,
        Rect::new(MARGIN_X, y, CONTENT_W, bar_h),
        comparison,
    );
    y += bar_h + SECTION_GAP;

    draw_compact_team_block(
        &mut canvas,
        fonts,
        &palette,
        Rect::new(MARGIN_X, y, CONTENT_W, left_h),
        "A 队",
        &comparison.left,
        comparison.winner == ComparisonWinner::Left,
        avatars,
    );
    y += left_h + SECTION_GAP;

    draw_compact_team_block(
        &mut canvas,
        fonts,
        &palette,
        Rect::new(MARGIN_X, y, CONTENT_W, right_h),
        "B 队",
        &comparison.right,
        comparison.winner == ComparisonWinner::Right,
        avatars,
    );
    y += right_h + SECTION_GAP;

    draw_methodology_note(
        &mut canvas,
        fonts,
        &palette,
        Rect::new(MARGIN_X, y, CONTENT_W, note_h),
        &note_lines,
    );
    y += note_h + 10.0;

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, y, CONTENT_W);
    encode_canvas_with_output(canvas, output)
}

fn draw_single_hero(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    uid: &str,
    report: &TeamDamageReport,
    avatars: &BTreeMap<u32, Image>,
) {
    let r = Radius::uniform(20.0);
    let bg = LinearGradient::horizontal(
        rect.x,
        rect.right(),
        Color::from_hex(0x161C2B),
        Color::from_hex(0x272F45),
    );
    canvas.fill_linear_gradient(rect, r, &bg);
    let sheen = LinearGradient::horizontal(
        rect.x,
        rect.x + 320.0,
        Color::rgba(224, 186, 108, 48),
        Color::rgba(224, 186, 108, 0),
    );
    canvas.fill_linear_gradient(rect, r, &sheen);
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.3, Color::rgba(224, 186, 108, 135)));

    // 左侧标签行
    let lx = rect.x + 24.0;
    let tag_text = if report.members.len() == 2 {
        "双人配队联合估值"
    } else {
        "三人配队联合估值"
    };
    let tag_w = draw_dark_pill(
        canvas,
        fonts,
        lx,
        rect.y + 20.0,
        tag_text,
        Color::rgba(232, 178, 62, 42),
        Color::rgba(242, 198, 98, 165),
        Color::from_hex(0xFFE3A0),
    );
    let uid_w = draw_dark_pill(
        canvas,
        fonts,
        lx + tag_w + 10.0,
        rect.y + 20.0,
        &format!("UID {uid}"),
        Color::rgba(255, 255, 255, 18),
        Color::rgba(255, 255, 255, 48),
        Color::rgba(226, 232, 245, 220),
    );
    let _ = draw_enemy_pill(
        canvas,
        fonts,
        lx + tag_w + 10.0 + uid_w + 10.0,
        rect.y + 20.0,
        report.enemy,
    );

    // 队名标题
    canvas.draw_text_fast(
        fonts,
        &report.label,
        lx,
        rect.y + 72.0,
        &TextStyle::new(30.0, Color::WHITE)
            .weight(FontWeight::Bold)
            .max_width(470.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 })
            .anchor(TextAnchor::LeftCenter),
    );

    // 底部成员微缩头像与缓存状态说明
    let mut ax = lx;
    let ay = rect.y + 106.0;
    for member in &report.members {
        draw_mini_avatar(
            canvas,
            fonts,
            Rect::new(ax, ay, 36.0, 36.0),
            &member.role_name,
            avatars.get(&member.role_id),
            member.cached,
        );
        ax += 42.0;
    }
    let cached_cnt = report.members.iter().filter(|m| m.cached).count();
    let status = format!(
        "已加载 {}/{} 真实面板 · 输出位 {} 名",
        cached_cnt,
        report.members.len(),
        report.dps_member_count
    );
    canvas.draw_text_fast(
        fonts,
        &status,
        ax + 6.0,
        ay + 18.0,
        &TextStyle::new(13.5, Color::rgba(216, 224, 242, 212))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    // 右侧核心 KPI 玻璃盒
    let box_w = 278.0;
    let box_h = 122.0;
    let bx = rect.right() - box_w - 22.0;
    let by = rect.y + (rect.height - box_h) * 0.5;
    let br = Rect::new(bx, by, box_w, box_h);
    canvas.fill_rounded_rect(br, Radius::uniform(15.0), Color::rgba(14, 18, 28, 138));
    canvas.stroke_rounded_rect(
        br,
        Radius::uniform(15.0),
        Stroke::new(1.1, Color::rgba(232, 192, 112, 145)),
    );

    canvas.draw_text_fast(
        fonts,
        "联合期望总伤",
        br.x + 18.0,
        br.y + 22.0,
        &TextStyle::new(13.0, Color::rgba(220, 226, 240, 200))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );
    if report.total_lift_pct.abs() >= 0.05 {
        let lift = format_signed_pct(report.total_lift_pct);
        canvas.draw_text_fast(
            fonts,
            &format!("入队 {lift}"),
            br.right() - 16.0,
            br.y + 22.0,
            &TextStyle::new(13.0, Color::from_hex(0x6EE7B7))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter),
        );
    }

    let exp_str = format_thousands(report.total_team_expected.round().max(0.0) as u64);
    canvas.draw_text_fast(
        fonts,
        &exp_str,
        br.x + 18.0,
        br.y + 62.0,
        &TextStyle::new(36.0, Color::from_hex(0xFFE3A0))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );

    let crit_str = format_thousands(report.total_team_crit.round().max(0.0) as u64);
    let solo_str = format_thousands(report.total_solo_expected.round().max(0.0) as u64);
    canvas.draw_text_fast(
        fonts,
        &format!("暴击 {crit_str}  ·  单人 {solo_str}"),
        br.x + 18.0,
        br.y + 100.0,
        &TextStyle::new(12.6, Color::rgba(205, 214, 232, 205))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );
}

fn draw_share_bar_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    rect: Rect,
    report: &TeamDamageReport,
) {
    draw_glass_panel(canvas, rect, 16.0, palette, false);
    let lx = rect.x + 18.0;
    let rw = rect.width - 36.0;

    canvas.draw_text_fast(
        fonts,
        "队内期望伤害占比",
        lx,
        rect.y + 21.0,
        &TextStyle::new(14.5, palette.text_primary)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        &format!(
            "单人之和 {}  →  入队总期望 {}",
            format_thousands(report.total_solo_expected.round().max(0.0) as u64),
            format_thousands(report.total_team_expected.round().max(0.0) as u64),
        ),
        rect.right() - 18.0,
        rect.y + 21.0,
        &TextStyle::new(12.8, palette.text_secondary)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::RightCenter),
    );

    // 堆叠占比条
    let bar_rect = Rect::new(lx, rect.y + 38.0, rw, 14.0);
    canvas.fill_rounded_rect(bar_rect, Radius::uniform(7.0), Color::from_hex(0xE9ECF2));
    let mut cur_x = lx;
    let mut color_idx = 0usize;
    let mut legend_items: Vec<(Color, String)> = Vec::new();
    for member in &report.members {
        match &member.output {
            MemberOutputKind::Damage { share_pct, .. } => {
                let color = SHARE_COLORS[color_idx % SHARE_COLORS.len()];
                color_idx += 1;
                let seg_w =
                    ((rw * (*share_pct as f32 / 100.0)).max(6.0)).min((lx + rw - cur_x).max(0.0));
                if seg_w > 1.0 {
                    canvas.fill_rounded_rect(
                        Rect::new(cur_x, bar_rect.y, seg_w, bar_rect.height),
                        Radius::uniform(6.0),
                        color,
                    );
                    cur_x += seg_w + 2.0;
                }
                legend_items.push((color, format!("{} {:.1}%", member.role_name, share_pct)));
            }
            MemberOutputKind::Healing { .. } => {
                legend_items.push((
                    Color::from_hex(0x14826B),
                    format!("{} 治疗/增益", member.role_name),
                ));
            }
            MemberOutputKind::Shield { .. } => {
                legend_items.push((
                    Color::from_hex(0x52647A),
                    format!("{} 护盾/增益", member.role_name),
                ));
            }
            MemberOutputKind::UnownedSupport => {
                legend_items.push((
                    Color::from_hex(0x9AA3AE),
                    format!("{} 0+1辅助", member.role_name),
                ));
            }
            MemberOutputKind::Unavailable(_) => {}
        }
    }

    // 底部图例
    let mut cx = lx;
    let ly = rect.y + 68.0;
    let style = TextStyle::new(12.6, palette.text_secondary)
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::LeftCenter);
    for (color, label) in legend_items {
        canvas.fill_circle(cx + 5.0, ly, 4.5, color);
        let tw = fonts.measure_fast(&label, &style).width;
        canvas.draw_text_fast(fonts, &label, cx + 14.0, ly, &style);
        cx += 14.0 + tw + 18.0;
    }
}

fn draw_member_detail_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    rect: Rect,
    member: &MemberDamageReport,
    avatar: Option<&Image>,
    share_color: Option<Color>,
) {
    let highlight_border = matches!(
        member.output,
        MemberOutputKind::Damage { share_pct, .. } if share_pct >= 45.0
    );
    draw_glass_panel(canvas, rect, 16.0, palette, highlight_border);

    // 左侧色标条
    if let Some(color) = share_color {
        canvas.fill_rounded_rect(
            Rect::new(rect.x + 6.0, rect.y + 18.0, 4.0, rect.height - 36.0),
            Radius::uniform(2.0),
            color,
        );
    }

    // 头像框（72×72）
    let av_rect = Rect::new(rect.x + 20.0, rect.y + 18.0, 72.0, 72.0);
    draw_member_avatar_box(
        canvas,
        fonts,
        av_rect,
        &member.role_name,
        member.attribute_id,
        avatar,
    );

    // 标题行：角色名 + 链数/等级 + 武器 + 来源标签
    let tx = av_rect.right() + 16.0;
    let top_y = rect.y + 30.0;
    let name_style = TextStyle::new(22.0, palette.text_primary)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    let nw = fonts.measure_fast(&member.role_name, &name_style).width;
    canvas.draw_text_fast(fonts, &member.role_name, tx, top_y, &name_style);

    let mut px = tx + nw + 10.0;
    let chain_text = match member.level {
        Some(lv) => format!("Lv.{lv} · {}链", member.chain),
        None => format!("{}链", member.chain),
    };
    px += draw_light_pill(
        canvas,
        fonts,
        px,
        top_y - 11.0,
        &chain_text,
        Color::from_hex(0x1E2430),
        Color::from_hex(0x1E2430),
        Color::WHITE,
    ) + 8.0;

    let weapon_text = format!("{} · 精{}", member.weapon_name, member.weapon_rank);
    px += draw_light_pill(
        canvas,
        fonts,
        px,
        top_y - 11.0,
        &weapon_text,
        Color::from_hex(0xF3F5F8),
        Color::from_hex(0xDCE1EA),
        palette.text_secondary,
    ) + 8.0;

    let (src_text, src_bg, src_border, src_fg) = if member.cached {
        ("实测面板", GOLD_SOFT_BG, GOLD_SOFT_BORDER, GOLD_DARK_TEXT)
    } else {
        (
            "0+1默认辅助",
            Color::from_hex(0xEEF0F4),
            Color::from_hex(0xD2D8E2),
            palette.text_muted,
        )
    };
    px += draw_light_pill(
        canvas,
        fonts,
        px,
        top_y - 11.0,
        src_text,
        src_bg,
        src_border,
        src_fg,
    ) + 8.0;

    // 双模态/多效应角色额外展示当前采用的模态胶囊，区分自动择优与手工锁定。
    match &member.mode_selection {
        MemberModeSelection::Default => {}
        MemberModeSelection::Auto(mode) => {
            let label = format!("自动·{mode}");
            let _ = draw_light_pill(
                canvas,
                fonts,
                px,
                top_y - 11.0,
                &label,
                Color::from_hex(0xEEF4FF),
                Color::from_hex(0xBFD3FA),
                Color::from_hex(0x2854A8),
            );
        }
        MemberModeSelection::Locked(mode) => {
            let label = format!("锁定·{mode}");
            let _ = draw_light_pill(
                canvas,
                fonts,
                px,
                top_y - 11.0,
                &label,
                Color::from_hex(0xF6EFFD),
                Color::from_hex(0xD4BDF5),
                Color::from_hex(0x6934B2),
            );
        }
    }

    // 装备与招式副行
    let mut gear_parts = Vec::new();
    if let Some(sonata) = &member.sonata_label {
        gear_parts.push(format!("合鸣：{sonata}"));
    }
    if let Some(echo) = &member.main_echo_name {
        gear_parts.push(format!("首位：{echo}"));
    }
    gear_parts.push(format!("基准：{}", member.entry_title));
    canvas.draw_text_fast(
        fonts,
        &gear_parts.join("  ·  "),
        tx,
        rect.y + 62.0,
        &TextStyle::new(13.2, palette.text_secondary)
            .weight(FontWeight::Medium)
            .max_width(rect.right() - tx - 20.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 })
            .anchor(TextAnchor::LeftCenter),
    );

    // 下方数据内嵌条
    let inset = Rect::new(rect.x + 20.0, rect.y + 100.0, rect.width - 40.0, 52.0);
    canvas.fill_rounded_rect(inset, Radius::uniform(11.0), Color::from_hex(0xF6F7FA));
    canvas.stroke_rounded_rect(
        inset,
        Radius::uniform(11.0),
        Stroke::new(0.9, Color::from_hex(0xE4E8F0)),
    );

    let mid_y = inset.y + inset.height * 0.5;
    match &member.output {
        MemberOutputKind::Damage {
            solo_expected,
            team_crit,
            team_expected,
            lift_pct,
            share_pct,
            ..
        } => {
            // 列1：单人期望
            draw_metric_pair(
                canvas,
                fonts,
                inset.x + 14.0,
                inset.y,
                "单人期望",
                &format_thousands(solo_expected.round().max(0.0) as u64),
                palette.text_muted,
                palette.text_secondary,
            );
            canvas.draw_text_fast(
                fonts,
                "→",
                inset.x + 152.0,
                mid_y,
                &TextStyle::new(18.0, palette.gold)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
            // 列2：入队期望
            draw_metric_pair(
                canvas,
                fonts,
                inset.x + 174.0,
                inset.y,
                "入队期望",
                &format_thousands(team_expected.round().max(0.0) as u64),
                palette.text_secondary,
                GOLD_DARK_TEXT,
            );
            // 增幅胶囊
            let lift_label = format_signed_pct(*lift_pct);
            let (lbg, lbd, lfg) = if *lift_pct >= 0.05 {
                (LIFT_GREEN_BG, LIFT_GREEN_BORDER, LIFT_GREEN_TEXT)
            } else {
                (
                    Color::from_hex(0xECEFF4),
                    Color::from_hex(0xD3D9E3),
                    palette.text_muted,
                )
            };
            draw_light_pill(
                canvas,
                fonts,
                inset.x + 318.0,
                mid_y - 11.0,
                &lift_label,
                lbg,
                lbd,
                lfg,
            );
            // 列3：入队暴击
            draw_metric_pair(
                canvas,
                fonts,
                inset.x + 414.0,
                inset.y,
                "入队暴击",
                &format_thousands(team_crit.round().max(0.0) as u64),
                palette.text_muted,
                palette.text_primary,
            );
            // 列4：占比 + 吃到增益来源
            let buff_note = if member.received_buff_from.is_empty() {
                format!("队内占比 {share_pct:.1}%")
            } else {
                format!(
                    "占比 {share_pct:.1}% · 增益：{}",
                    member.received_buff_from.join("/")
                )
            };
            canvas.draw_text_fast(
                fonts,
                &buff_note,
                inset.right() - 14.0,
                mid_y,
                &TextStyle::new(12.5, palette.text_secondary)
                    .weight(FontWeight::SemiBold)
                    .max_width(240.0)
                    .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                    .anchor(TextAnchor::RightCenter),
            );
        }
        MemberOutputKind::Healing {
            solo_value,
            team_value,
            lift_pct,
        } => {
            draw_support_metric_row(
                canvas,
                fonts,
                palette,
                inset,
                "单人治疗",
                "入队治疗",
                *solo_value,
                *team_value,
                *lift_pct,
                "治疗/辅助位（不计入总伤）",
            );
        }
        MemberOutputKind::Shield {
            solo_value,
            team_value,
            lift_pct,
        } => {
            draw_support_metric_row(
                canvas,
                fonts,
                palette,
                inset,
                "单人护盾",
                "入队护盾",
                *solo_value,
                *team_value,
                *lift_pct,
                "护盾/辅助位（不计入总伤）",
            );
        }
        MemberOutputKind::UnownedSupport => {
            canvas.draw_text_fast(
                fonts,
                "当前账号尚未缓存该角色面板，已按 0 链 1 阶默认配装向队友施加增益（不计入队伍总伤）",
                inset.x + 14.0,
                mid_y,
                &TextStyle::new(13.0, palette.text_muted)
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::LeftCenter),
            );
        }
        MemberOutputKind::Unavailable(reason) => {
            canvas.draw_text_fast(
                fonts,
                &format!("当前招式暂不可结算：{reason}"),
                inset.x + 14.0,
                mid_y,
                &TextStyle::new(13.0, Color::from_hex(0xB44034))
                    .weight(FontWeight::Medium)
                    .max_width(inset.width - 28.0)
                    .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                    .anchor(TextAnchor::LeftCenter),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_support_metric_row(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    inset: Rect,
    solo_label: &str,
    team_label: &str,
    solo_val: f64,
    team_val: f64,
    lift_pct: f64,
    role_badge: &str,
) {
    let mid_y = inset.y + inset.height * 0.5;
    draw_metric_pair(
        canvas,
        fonts,
        inset.x + 14.0,
        inset.y,
        solo_label,
        &format_thousands(solo_val.round().max(0.0) as u64),
        palette.text_muted,
        palette.text_secondary,
    );
    canvas.draw_text_fast(
        fonts,
        "→",
        inset.x + 152.0,
        mid_y,
        &TextStyle::new(18.0, palette.gold)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    draw_metric_pair(
        canvas,
        fonts,
        inset.x + 174.0,
        inset.y,
        team_label,
        &format_thousands(team_val.round().max(0.0) as u64),
        palette.text_secondary,
        LIFT_GREEN_TEXT,
    );
    if lift_pct.abs() >= 0.05 {
        draw_light_pill(
            canvas,
            fonts,
            inset.x + 318.0,
            mid_y - 11.0,
            &format_signed_pct(lift_pct),
            LIFT_GREEN_BG,
            LIFT_GREEN_BORDER,
            LIFT_GREEN_TEXT,
        );
    }
    canvas.draw_text_fast(
        fonts,
        role_badge,
        inset.right() - 14.0,
        mid_y,
        &TextStyle::new(12.6, palette.text_muted)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::RightCenter),
    );
}

fn draw_comparison_hero(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    uid: &str,
    cmp: &TeamComparisonReport,
) {
    let r = Radius::uniform(20.0);
    let bg = LinearGradient::horizontal(
        rect.x,
        rect.right(),
        Color::from_hex(0x161C2B),
        Color::from_hex(0x272F45),
    );
    canvas.fill_linear_gradient(rect, r, &bg);
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.3, Color::rgba(224, 186, 108, 135)));

    let lx = rect.x + 24.0;
    let tw = draw_dark_pill(
        canvas,
        fonts,
        lx,
        rect.y + 18.0,
        "配队伤害横向对比",
        Color::rgba(232, 178, 62, 42),
        Color::rgba(242, 198, 98, 165),
        Color::from_hex(0xFFE3A0),
    );
    let uid_w = draw_dark_pill(
        canvas,
        fonts,
        lx + tw + 10.0,
        rect.y + 18.0,
        &format!("UID {uid}"),
        Color::rgba(255, 255, 255, 18),
        Color::rgba(255, 255, 255, 48),
        Color::rgba(226, 232, 245, 220),
    );
    let enemy_x = lx + tw + 10.0 + uid_w + 10.0;
    let enemy_w = draw_enemy_pill(canvas, fonts, enemy_x, rect.y + 18.0, cmp.left.enemy);
    let verdict_max_w = (rect.right() - 24.0 - (enemy_x + enemy_w + 12.0)).max(120.0);

    let (full_verdict, compact_verdict) = match cmp.winner {
        ComparisonWinner::Left => {
            let delta = format_thousands(cmp.expected_delta.abs().round() as u64);
            let pct = format_signed_pct(cmp.expected_delta_pct.abs());
            (
                format!("A 队「{}」期望领先 {delta} ({pct})", cmp.left.label),
                format!("A 队期望领先 {delta} ({pct})"),
            )
        }
        ComparisonWinner::Right => {
            let delta = format_thousands(cmp.expected_delta.abs().round() as u64);
            let pct = format_signed_pct(
                (cmp.expected_delta.abs() / cmp.left.total_team_expected.max(1.0)) * 100.0,
            );
            (
                format!("B 队「{}」期望领先 {delta} ({pct})", cmp.right.label),
                format!("B 队期望领先 {delta} ({pct})"),
            )
        }
        ComparisonWinner::Tie => {
            let text = "两支配队联合期望总伤持平".to_owned();
            (text.clone(), text)
        }
    };
    let verdict_style = TextStyle::new(15.0, Color::from_hex(0x6EE7B7))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::RightCenter);
    // 完整队名版超出右侧可用宽度时自动切换为紧凑版，保证差值与百分比永不被省略号截断。
    let verdict = if fonts.measure_fast(&full_verdict, &verdict_style).width <= verdict_max_w {
        full_verdict
    } else {
        compact_verdict
    };
    canvas.draw_text_fast(
        fonts,
        &verdict,
        rect.right() - 24.0,
        rect.y + 30.0,
        &verdict_style
            .max_width(verdict_max_w)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    // 左右两张 KPI 对比卡
    let tile_w = (rect.width - 48.0 - 16.0) * 0.5;
    let tile_h = 122.0;
    let ty = rect.y + 62.0;
    draw_comparison_kpi_tile(
        canvas,
        fonts,
        Rect::new(lx, ty, tile_w, tile_h),
        "A 队",
        &cmp.left,
        cmp.winner == ComparisonWinner::Left,
    );
    draw_comparison_kpi_tile(
        canvas,
        fonts,
        Rect::new(lx + tile_w + 16.0, ty, tile_w, tile_h),
        "B 队",
        &cmp.right,
        cmp.winner == ComparisonWinner::Right,
    );
}

fn draw_comparison_kpi_tile(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    prefix: &str,
    team: &TeamDamageReport,
    is_winner: bool,
) {
    canvas.fill_rounded_rect(rect, Radius::uniform(14.0), Color::rgba(14, 18, 28, 138));
    let border = if is_winner {
        Color::rgba(242, 198, 98, 195)
    } else {
        Color::rgba(255, 255, 255, 42)
    };
    canvas.stroke_rounded_rect(rect, Radius::uniform(14.0), Stroke::new(1.2, border));

    canvas.draw_text_fast(
        fonts,
        &format!("{prefix} · {}", team.label),
        rect.x + 16.0,
        rect.y + 24.0,
        &TextStyle::new(15.0, Color::WHITE)
            .weight(FontWeight::Bold)
            .max_width(rect.width - 108.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 })
            .anchor(TextAnchor::LeftCenter),
    );
    if is_winner {
        canvas.draw_text_fast(
            fonts,
            "胜出",
            rect.right() - 16.0,
            rect.y + 24.0,
            &TextStyle::new(12.5, Color::from_hex(0xFFE3A0))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter),
        );
    }

    let val_color = if is_winner {
        Color::from_hex(0xFFE3A0)
    } else {
        Color::from_hex(0xE2E8F5)
    };
    canvas.draw_text_fast(
        fonts,
        &format_thousands(team.total_team_expected.round().max(0.0) as u64),
        rect.x + 16.0,
        rect.y + 64.0,
        &TextStyle::new(32.0, val_color)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );

    canvas.draw_text_fast(
        fonts,
        &format!(
            "暴击 {}  ·  入队增益 {}",
            format_thousands(team.total_team_crit.round().max(0.0) as u64),
            format_signed_pct(team.total_lift_pct)
        ),
        rect.x + 16.0,
        rect.y + 100.0,
        &TextStyle::new(12.6, Color::rgba(206, 215, 234, 210))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );
}

fn draw_comparison_bars(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    rect: Rect,
    cmp: &TeamComparisonReport,
) {
    draw_glass_panel(canvas, rect, 16.0, palette, false);
    let lx = rect.x + 18.0;
    let rw = rect.width - 36.0;

    canvas.draw_text_fast(
        fonts,
        "单人基底 + 队友增益叠加对比",
        lx,
        rect.y + 22.0,
        &TextStyle::new(14.5, palette.text_primary)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    // 图例
    canvas.fill_circle(
        rect.right() - 184.0,
        rect.y + 22.0,
        4.5,
        Color::from_hex(0x64748B),
    );
    canvas.draw_text_fast(
        fonts,
        "单人基底",
        rect.right() - 174.0,
        rect.y + 22.0,
        &TextStyle::new(12.2, palette.text_muted)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.fill_circle(rect.right() - 96.0, rect.y + 22.0, 4.5, palette.gold);
    canvas.draw_text_fast(
        fonts,
        "入队增益",
        rect.right() - 86.0,
        rect.y + 22.0,
        &TextStyle::new(12.2, GOLD_DARK_TEXT)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );

    let max_val = cmp
        .left
        .total_team_expected
        .max(cmp.right.total_team_expected)
        .max(1.0);
    for (idx, (tag, team)) in [("A 队", &cmp.left), ("B 队", &cmp.right)]
        .into_iter()
        .enumerate()
    {
        let row_y = rect.y + 48.0 + idx as f32 * 38.0;
        canvas.draw_text_fast(
            fonts,
            &format!("{tag} {}", team.label),
            lx,
            row_y + 11.0,
            &TextStyle::new(13.5, palette.text_primary)
                .weight(FontWeight::Bold)
                .max_width(142.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                .anchor(TextAnchor::LeftCenter),
        );
        let bar_x = lx + 150.0;
        let bar_max_w = rw - 270.0;
        let track = Rect::new(bar_x, row_y + 3.0, bar_max_w, 16.0);
        canvas.fill_rounded_rect(track, Radius::uniform(8.0), Color::from_hex(0xECEFF4));

        let total_w = ((team.total_team_expected / max_val) as f32 * bar_max_w).max(6.0);
        let solo_w = ((team.total_solo_expected / max_val) as f32 * bar_max_w)
            .min(total_w)
            .max(4.0);
        // 总长鎏金条（底层）+ 单人基底石板灰条（左段覆盖）
        canvas.fill_rounded_rect(
            Rect::new(bar_x, track.y, total_w, track.height),
            Radius::uniform(8.0),
            palette.gold,
        );
        canvas.fill_rounded_rect(
            Rect::new(bar_x, track.y, solo_w, track.height),
            Radius::uniform(8.0),
            Color::from_hex(0x64748B),
        );
        canvas.draw_text_fast(
            fonts,
            &format_thousands(team.total_team_expected.round().max(0.0) as u64),
            rect.right() - 18.0,
            row_y + 11.0,
            &TextStyle::new(14.5, palette.text_primary)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_compact_team_block(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    rect: Rect,
    prefix: &str,
    team: &TeamDamageReport,
    is_winner: bool,
    avatars: &BTreeMap<u32, Image>,
) {
    draw_glass_panel(canvas, rect, 16.0, palette, is_winner);

    let lx = rect.x + 18.0;
    canvas.fill_rounded_rect(
        Rect::new(lx, rect.y + 15.0, 4.0, 20.0),
        Radius::uniform(2.0),
        if is_winner {
            palette.gold_bright
        } else {
            palette.accent
        },
    );
    canvas.draw_text_fast(
        fonts,
        &format!("{prefix} · {}", team.label),
        lx + 12.0,
        rect.y + 25.0,
        &TextStyle::new(16.5, palette.text_primary)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        &format!(
            "期望 {}  ·  暴击 {}  ·  {}",
            format_thousands(team.total_team_expected.round().max(0.0) as u64),
            format_thousands(team.total_team_crit.round().max(0.0) as u64),
            format_signed_pct(team.total_lift_pct)
        ),
        rect.right() - 18.0,
        rect.y + 25.0,
        &TextStyle::new(
            13.2,
            if is_winner {
                GOLD_DARK_TEXT
            } else {
                palette.text_secondary
            },
        )
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::RightCenter),
    );

    let mut ry = rect.y + 46.0 + 14.0;
    let row_w = rect.width - 36.0;
    for member in &team.members {
        let row_rect = Rect::new(lx, ry, row_w, 78.0);
        canvas.fill_rounded_rect(row_rect, Radius::uniform(12.0), Color::from_hex(0xF6F7FA));
        canvas.stroke_rounded_rect(
            row_rect,
            Radius::uniform(12.0),
            Stroke::new(0.9, Color::from_hex(0xE5E9F1)),
        );

        let av = Rect::new(row_rect.x + 12.0, row_rect.y + 12.0, 54.0, 54.0);
        draw_member_avatar_box(
            canvas,
            fonts,
            av,
            &member.role_name,
            member.attribute_id,
            avatars.get(&member.role_id),
        );

        let tx = av.right() + 14.0;
        let role_title = match &member.mode_selection {
            MemberModeSelection::Default => member.role_name.clone(),
            MemberModeSelection::Auto(mode) => format!("{}({mode})", member.role_name),
            MemberModeSelection::Locked(mode) => format!("{}(锁:{mode})", member.role_name),
        };
        let header_line = format!(
            "{}  ·  {}链  ·  {}精{}",
            role_title, member.chain, member.weapon_name, member.weapon_rank
        );
        canvas.draw_text_fast(
            fonts,
            &header_line,
            tx,
            row_rect.y + 26.0,
            &TextStyle::new(15.0, palette.text_primary)
                .weight(FontWeight::Bold)
                .max_width(400.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                .anchor(TextAnchor::LeftCenter),
        );
        let sub_line = if let Some(sonata) = &member.sonata_label {
            format!("{sonata}  ·  {}", member.entry_title)
        } else {
            member.entry_title.clone()
        };
        canvas.draw_text_fast(
            fonts,
            &sub_line,
            tx,
            row_rect.y + 52.0,
            &TextStyle::new(12.4, palette.text_muted)
                .weight(FontWeight::Medium)
                .max_width(400.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                .anchor(TextAnchor::LeftCenter),
        );

        match &member.output {
            MemberOutputKind::Damage {
                solo_expected,
                team_expected,
                lift_pct,
                share_pct,
                ..
            } => {
                canvas.draw_text_fast(
                    fonts,
                    &format!(
                        "{}  →  {}",
                        format_thousands(solo_expected.round().max(0.0) as u64),
                        format_thousands(team_expected.round().max(0.0) as u64),
                    ),
                    row_rect.right() - 14.0,
                    row_rect.y + 26.0,
                    &TextStyle::new(15.5, GOLD_DARK_TEXT)
                        .family(NUM_FONT_FAMILY)
                        .weight(FontWeight::Bold)
                        .anchor(TextAnchor::RightCenter),
                );
                canvas.draw_text_fast(
                    fonts,
                    &format!(
                        "增益 {}  ·  占比 {:.1}%",
                        format_signed_pct(*lift_pct),
                        share_pct
                    ),
                    row_rect.right() - 14.0,
                    row_rect.y + 52.0,
                    &TextStyle::new(12.4, LIFT_GREEN_TEXT)
                        .family(NUM_FONT_FAMILY)
                        .weight(FontWeight::SemiBold)
                        .anchor(TextAnchor::RightCenter),
                );
            }
            MemberOutputKind::Healing { team_value, .. } => {
                canvas.draw_text_fast(
                    fonts,
                    &format!(
                        "治疗 {}",
                        format_thousands(team_value.round().max(0.0) as u64)
                    ),
                    row_rect.right() - 14.0,
                    row_rect.y + 39.0,
                    &TextStyle::new(14.0, LIFT_GREEN_TEXT)
                        .family(NUM_FONT_FAMILY)
                        .weight(FontWeight::Bold)
                        .anchor(TextAnchor::RightCenter),
                );
            }
            MemberOutputKind::Shield { team_value, .. } => {
                canvas.draw_text_fast(
                    fonts,
                    &format!(
                        "护盾 {}",
                        format_thousands(team_value.round().max(0.0) as u64)
                    ),
                    row_rect.right() - 14.0,
                    row_rect.y + 39.0,
                    &TextStyle::new(14.0, palette.accent)
                        .family(NUM_FONT_FAMILY)
                        .weight(FontWeight::Bold)
                        .anchor(TextAnchor::RightCenter),
                );
            }
            MemberOutputKind::UnownedSupport => {
                canvas.draw_text_fast(
                    fonts,
                    "0+1默认辅助位",
                    row_rect.right() - 14.0,
                    row_rect.y + 39.0,
                    &TextStyle::new(13.0, palette.text_muted)
                        .weight(FontWeight::SemiBold)
                        .anchor(TextAnchor::RightCenter),
                );
            }
            MemberOutputKind::Unavailable(_) => {
                canvas.draw_text_fast(
                    fonts,
                    "暂不可结算",
                    row_rect.right() - 14.0,
                    row_rect.y + 39.0,
                    &TextStyle::new(13.0, Color::from_hex(0xB44034))
                        .weight(FontWeight::SemiBold)
                        .anchor(TextAnchor::RightCenter),
                );
            }
        }
        ry += 86.0;
    }
}

fn draw_methodology_note(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    rect: Rect,
    lines: &[String],
) {
    canvas.fill_rounded_rect(rect, Radius::uniform(12.0), Color::rgba(255, 255, 255, 200));
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(12.0),
        Stroke::new(0.9, palette.border_subtle),
    );
    let mut y = rect.y + 12.0;
    for line in lines {
        canvas.draw_text_fast(
            fonts,
            line,
            rect.x + 18.0,
            y,
            &TextStyle::new(12.6, palette.text_muted).weight(FontWeight::Medium),
        );
        y += 20.0;
    }
}

fn draw_member_avatar_box(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    role_name: &str,
    attribute_id: u32,
    avatar: Option<&Image>,
) {
    let radius = Radius::uniform(13.0);
    let bg = LinearGradient::vertical(
        rect.y,
        rect.bottom(),
        Color::from_hex(0x2B3348),
        Color::from_hex(0x161A26),
    );
    canvas.fill_linear_gradient(rect, radius, &bg);
    let w = rect.width.round() as u32;
    let h = rect.height.round() as u32;
    if let Some(img) = avatar
        && let Ok(resized) = img.resize_fit(w, h, FitMode::Cover, ResizeFilter::Lanczos3)
        && let Ok(mut ac) = Canvas::new(w, h, Color::TRANSPARENT)
    {
        ac.paste(&resized, 0, 0);
        ac.round_corners(radius);
        canvas.paste(
            &ac.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    } else {
        let initial: String = role_name.chars().take(1).collect();
        canvas.draw_text_fast(
            fonts,
            &initial,
            rect.x + rect.width * 0.5,
            rect.y + rect.height * 0.5,
            &TextStyle::new(rect.width * 0.38, Color::from_hex(0xF6D98B))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }
    canvas.stroke_rounded_rect(
        rect,
        radius,
        Stroke::new(1.3, Color::rgba(196, 158, 86, 175)),
    );
    if let Some(eimg) = element_badge_image(attribute_id)
        && let Ok(resized) = eimg.resize_fit(16, 16, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let er = Rect::new(rect.right() - 19.0, rect.bottom() - 19.0, 20.0, 20.0);
        canvas.fill_rounded_rect(er, Radius::uniform(10.0), Color::rgba(16, 20, 32, 232));
        canvas.paste(&resized, (er.x + 2.0) as i32, (er.y + 2.0) as i32);
    }
}

fn draw_mini_avatar(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    role_name: &str,
    avatar: Option<&Image>,
    cached: bool,
) {
    let radius = Radius::uniform(10.0);
    canvas.fill_rounded_rect(rect, radius, Color::from_hex(0x232A3C));
    let w = rect.width.round() as u32;
    let h = rect.height.round() as u32;
    if let Some(img) = avatar
        && let Ok(resized) = img.resize_fit(w, h, FitMode::Cover, ResizeFilter::Lanczos3)
        && let Ok(mut ac) = Canvas::new(w, h, Color::TRANSPARENT)
    {
        ac.paste(&resized, 0, 0);
        ac.round_corners(radius);
        canvas.paste(
            &ac.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    } else {
        let initial: String = role_name.chars().take(1).collect();
        canvas.draw_text_fast(
            fonts,
            &initial,
            rect.x + rect.width * 0.5,
            rect.y + rect.height * 0.5,
            &TextStyle::new(15.0, Color::from_hex(0xF6D98B))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }
    let border = if cached {
        Color::rgba(232, 192, 112, 190)
    } else {
        Color::rgba(160, 172, 192, 110)
    };
    canvas.stroke_rounded_rect(rect, radius, Stroke::new(1.2, border));
}

#[allow(clippy::too_many_arguments)]
fn draw_metric_pair(
    canvas: &mut Canvas,
    fonts: &FontBook,
    x: f32,
    inset_y: f32,
    label: &str,
    value: &str,
    label_color: Color,
    value_color: Color,
) {
    canvas.draw_text_fast(
        fonts,
        label,
        x,
        inset_y + 15.0,
        &TextStyle::new(11.6, label_color)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        value,
        x,
        inset_y + 36.0,
        &TextStyle::new(18.0, value_color)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
}

/// 绘制深底顶栏的敌人环境胶囊（3 级高防自动使用琥珀赤警示配色高亮）。
fn draw_enemy_pill(
    canvas: &mut Canvas,
    fonts: &FontBook,
    x: f32,
    y: f32,
    enemy: EnemyScenario,
) -> f32 {
    let (bg, border, fg) = match enemy.defense_level {
        EnemyDefenseLevel::Elevated => (
            Color::rgba(232, 92, 68, 56),
            Color::rgba(255, 140, 110, 195),
            Color::from_hex(0xFFD4C8),
        ),
        EnemyDefenseLevel::Reduced => (
            Color::rgba(34, 185, 138, 42),
            Color::rgba(80, 220, 172, 165),
            Color::from_hex(0xB8F8E2),
        ),
        EnemyDefenseLevel::Normal => (
            Color::rgba(255, 255, 255, 18),
            Color::rgba(255, 255, 255, 48),
            Color::rgba(226, 232, 245, 220),
        ),
    };
    draw_dark_pill(canvas, fonts, x, y, &enemy.summary_badge(), bg, border, fg)
}

#[allow(clippy::too_many_arguments)]
fn draw_dark_pill(
    canvas: &mut Canvas,
    fonts: &FontBook,
    x: f32,
    y: f32,
    text: &str,
    bg: Color,
    border: Color,
    fg: Color,
) -> f32 {
    let style = TextStyle::new(12.0, fg)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let w = fonts.measure_fast(text, &style).width + 20.0;
    let rect = Rect::new(x, y, w, 24.0);
    canvas.fill_rounded_rect(rect, Radius::uniform(12.0), bg);
    canvas.stroke_rounded_rect(rect, Radius::uniform(12.0), Stroke::new(0.9, border));
    canvas.draw_text_fast(fonts, text, rect.x + w * 0.5, rect.y + 12.0, &style);
    w
}

#[allow(clippy::too_many_arguments)]
fn draw_light_pill(
    canvas: &mut Canvas,
    fonts: &FontBook,
    x: f32,
    y: f32,
    text: &str,
    bg: Color,
    border: Color,
    fg: Color,
) -> f32 {
    let style = TextStyle::new(11.8, fg)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let w = fonts.measure_fast(text, &style).width + 16.0;
    let rect = Rect::new(x, y, w, 22.0);
    canvas.fill_rounded_rect(rect, Radius::uniform(11.0), bg);
    canvas.stroke_rounded_rect(rect, Radius::uniform(11.0), Stroke::new(0.85, border));
    canvas.draw_text_fast(fonts, text, rect.x + w * 0.5, rect.y + 11.0, &style);
    w
}

fn format_signed_pct(value: f64) -> String {
    if value >= 0.0 {
        format!("+{value:.1}%")
    } else {
        format!("{value:.1}%")
    }
}

fn wrap_simple(fonts: &FontBook, text: &str, size: f32, max_w: f32) -> Vec<String> {
    let style = TextStyle::new(size, Color::BLACK).weight(FontWeight::Medium);
    let mut atoms = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        let mut atom = ch.to_string();
        if ch.is_ascii_alphanumeric() {
            while chars.peek().is_some_and(|n| {
                n.is_ascii_alphanumeric() || matches!(n, '+' | '-' | '.' | '/' | '%')
            }) {
                atom.push(chars.next().unwrap());
            }
        }
        while chars
            .peek()
            .is_some_and(|n| matches!(n, '。' | '，' | '；' | '：' | '、' | '）' | '】'))
        {
            atom.push(chars.next().unwrap());
        }
        atoms.push(atom);
    }
    let mut lines = Vec::new();
    let mut cur = String::new();
    for atom in atoms {
        let mut cand = cur.clone();
        cand.push_str(&atom);
        if !cur.is_empty() && fonts.measure_fast(&cand, &style).width > max_w {
            lines.push(std::mem::take(&mut cur));
        }
        cur.push_str(&atom);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::Catalog,
        charinfo::{damage::DamageArchive, theory},
        teamconfig::{
            TeamConfigArchive,
            team_damage::{TeamMemberInput, calculate_team_damage, compare_teams},
        },
    };

    fn load_preview_avatar(role_id: u32) -> Option<Image> {
        let gsuid = std::path::Path::new(
            "/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource",
        );
        if let Ok(bytes) =
            std::fs::read(gsuid.join(format!("waves_avatar/role_head_{role_id}.png")))
            && let Ok(img) = Image::decode(&bytes)
        {
            return Some(img);
        }
        let bytes = std::fs::read(gsuid.join(format!("role_pile/role_pile_{role_id}.png"))).ok()?;
        let rgba = image::load_from_memory(&bytes).ok()?.to_rgba8();
        let side = rgba.width().min(rgba.height());
        let x0 = (rgba.width() - side) / 2;
        let cropped = image::imageops::crop_imm(&rgba, x0, 0, side, side).to_image();
        Image::from_rgba8(cropped.width(), cropped.height(), cropped.into_raw()).ok()
    }

    #[test]
    fn renders_single_and_comparison_team_cards_cleanly() {
        let catalog = Catalog::bundled().unwrap();
        let damage = DamageArchive::from_catalog(&catalog).unwrap();
        let archive = TeamConfigArchive::with_rule_pack(&catalog, damage.rule_pack()).unwrap();

        let with_c_r = |id: u32, chain: u32, rank: u32| {
            let mut d = theory::character(&catalog, &[id]).unwrap();
            d.role.chain_unlock_num = Some(chain);
            for node in &mut d.chain_list {
                node.unlocked = node.order <= chain;
            }
            d.weapon_data.reson_level = Some(rank);
            d
        };

        let jinhsi = with_c_r(1304, 0, 1);
        let zhezhi = with_c_r(1105, 0, 1);
        let shorekeeper = with_c_r(1505, 0, 1);
        let sanhua = with_c_r(1102, 6, 1);
        let verina = with_c_r(1503, 0, 1);

        let high_def = EnemyScenario {
            level: 100,
            resistance: 0.1,
            defense_level: EnemyDefenseLevel::Elevated,
        };
        let team_a = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "今折守",
            &[
                TeamMemberInput::cached(jinhsi.clone()),
                TeamMemberInput::cached(zhezhi),
                TeamMemberInput::cached(shorekeeper),
            ],
            high_def,
        )
        .unwrap();
        let team_b = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "今散维",
            &[
                TeamMemberInput::cached(jinhsi),
                TeamMemberInput::cached(sanhua),
                TeamMemberInput::cached(verina),
            ],
            high_def,
        )
        .unwrap();

        let empty_avatars = BTreeMap::new();
        let single_bytes = render_team_damage_card(
            "102308639",
            &team_a,
            &empty_avatars,
            &ImageOutputSettings::default(),
        )
        .unwrap();
        assert!(!single_bytes.is_empty());

        let cmp = compare_teams(team_a, team_b);
        let cmp_bytes = render_team_comparison_card(
            "102308639",
            &cmp,
            &empty_avatars,
            &ImageOutputSettings::default(),
        )
        .unwrap();
        assert!(!cmp_bytes.is_empty());
    }

    #[test]
    #[ignore = "手工预览：渲染 ww队伤 单队与双队对比验收图到产物目录"]
    fn render_team_damage_previews_to_artifacts() {
        let catalog = Catalog::bundled().unwrap();
        let damage = DamageArchive::from_catalog(&catalog).unwrap();
        let archive = TeamConfigArchive::with_rule_pack(&catalog, damage.rule_pack()).unwrap();

        let with_c_r = |id: u32, chain: u32, rank: u32| {
            let mut d = theory::character(&catalog, &[id]).unwrap();
            d.role.chain_unlock_num = Some(chain);
            for node in &mut d.chain_list {
                node.unlocked = node.order <= chain;
            }
            d.weapon_data.reson_level = Some(rank);
            d
        };

        let jinhsi = with_c_r(1304, 0, 1);
        let zhezhi = with_c_r(1105, 0, 1);
        let shorekeeper = with_c_r(1505, 0, 1);
        let sanhua = with_c_r(1102, 6, 1);
        let verina = with_c_r(1503, 0, 1);

        let mut avatars = BTreeMap::new();
        for id in [1304, 1105, 1505, 1102, 1503] {
            if let Some(img) = load_preview_avatar(id) {
                avatars.insert(id, img);
            }
        }

        let high_def = EnemyScenario {
            level: 100,
            resistance: 0.1,
            defense_level: EnemyDefenseLevel::Elevated,
        };
        let team_a = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "今折守",
            &[
                TeamMemberInput::cached(jinhsi.clone()),
                TeamMemberInput::cached(zhezhi),
                TeamMemberInput::cached(shorekeeper),
            ],
            high_def,
        )
        .unwrap();
        let team_b = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "今散维",
            &[
                TeamMemberInput::cached(jinhsi),
                TeamMemberInput::cached(sanhua),
                TeamMemberInput::cached(verina),
            ],
            high_def,
        )
        .unwrap();

        let out_dir = "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f";
        let single_png = render_team_damage_card(
            "102308639",
            &team_a,
            &avatars,
            &ImageOutputSettings::default(),
        )
        .unwrap();
        std::fs::write(
            format!("{out_dir}/wuwann_team_damage_single.png"),
            single_png,
        )
        .unwrap();

        let cmp = compare_teams(team_a, team_b);
        let cmp_png = render_team_comparison_card(
            "102308639",
            &cmp,
            &avatars,
            &ImageOutputSettings::default(),
        )
        .unwrap();
        std::fs::write(format!("{out_dir}/wuwann_team_damage_compare.png"), cmp_png).unwrap();
    }

    #[test]
    #[ignore = "手工预览：渲染双模态心（同奏队 vs 电磁队）及手工锁模态对比验收图"]
    fn render_dual_mode_xin_comparison_previews() {
        let catalog = Catalog::bundled().unwrap();
        let damage = DamageArchive::from_catalog(&catalog).unwrap();
        let archive = TeamConfigArchive::with_rule_pack(&catalog, damage.rule_pack()).unwrap();

        let with_c_r = |id: u32, chain: u32, rank: u32| {
            let mut d = theory::character(&catalog, &[id]).unwrap();
            d.role.chain_unlock_num = Some(chain);
            for node in &mut d.chain_list {
                node.unlocked = node.order <= chain;
            }
            d.weapon_data.reson_level = Some(rank);
            d
        };

        let xin = with_c_r(1311, 0, 1);
        let suoming = with_c_r(1312, 0, 1);
        let shorekeeper = with_c_r(1505, 0, 1);
        let electro_rover = with_c_r(1310, 6, 1);
        let suisui = with_c_r(1110, 0, 1);

        let mut avatars = BTreeMap::new();
        for id in [1311, 1312, 1505, 1310, 1110] {
            if let Some(img) = load_preview_avatar(id) {
                avatars.insert(id, img);
            }
        }

        let enemy = EnemyScenario::default();
        // 1. 同奏队（自动切同奏）vs 电磁队（自动切电磁）
        let unison_team = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "心 · 锁暝 · 守岸人",
            &[
                TeamMemberInput::cached(xin.clone()),
                TeamMemberInput::cached(suoming.clone()),
                TeamMemberInput::cached(shorekeeper.clone()),
            ],
            enemy,
        )
        .unwrap();
        let electro_team = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "心 · 漂泊者·导电 · 穗穗",
            &[
                TeamMemberInput::cached(xin.clone()),
                TeamMemberInput::cached(electro_rover),
                TeamMemberInput::cached(suisui),
            ],
            enemy,
        )
        .unwrap();

        // 2. 同阵容手工锁定模态对比：心(同奏) 锁暝 守岸人 vs 心(电磁) 锁暝 守岸人
        let locked_unison = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "心(同奏) · 锁暝 · 守岸人",
            &[
                TeamMemberInput::cached(xin.clone()).with_mode("同奏"),
                TeamMemberInput::cached(suoming.clone()),
                TeamMemberInput::cached(shorekeeper.clone()),
            ],
            enemy,
        )
        .unwrap();
        let locked_electro = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "心(电磁) · 锁暝 · 守岸人",
            &[
                TeamMemberInput::cached(xin).with_mode("电磁"),
                TeamMemberInput::cached(suoming),
                TeamMemberInput::cached(shorekeeper),
            ],
            enemy,
        )
        .unwrap();

        eprintln!(
            "=== 自动择优：同奏队总期望 {:.0} ({:?}, {}) vs 电磁队总期望 {:.0} ({:?}, {}) ===",
            unison_team.total_team_expected,
            unison_team.members[0].mode_selection,
            unison_team.members[0].entry_title,
            electro_team.total_team_expected,
            electro_team.members[0].mode_selection,
            electro_team.members[0].entry_title,
        );
        for (name, rep) in [
            ("同奏队(自动)", &unison_team),
            ("电磁队(自动)", &electro_team),
            ("同阵容锁同奏", &locked_unison),
            ("同阵容锁电磁", &locked_electro),
        ] {
            eprintln!(
                "--- {name}: total_solo={:.0}, total_team={:.0}, lift=+{:.1}% ---",
                rep.total_solo_expected, rep.total_team_expected, rep.total_lift_pct
            );
            for m in &rep.members {
                eprintln!(
                    "  {} | mode={:?} | entry={} | buffs={:?} | out={:?}",
                    m.role_name, m.mode_selection, m.entry_title, m.received_buff_from, m.output
                );
            }
        }

        let out_dir = "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f";
        let single_png = render_team_damage_card(
            "102308639",
            &unison_team,
            &avatars,
            &ImageOutputSettings::default(),
        )
        .unwrap();
        std::fs::write(
            format!("{out_dir}/wuwann_dual_mode_xin_single.png"),
            single_png,
        )
        .unwrap();

        let cmp_teams = compare_teams(unison_team, electro_team);
        let cmp_teams_png = render_team_comparison_card(
            "102308639",
            &cmp_teams,
            &avatars,
            &ImageOutputSettings::default(),
        )
        .unwrap();
        std::fs::write(
            format!("{out_dir}/wuwann_dual_mode_xin_teams_compare.png"),
            cmp_teams_png,
        )
        .unwrap();

        let cmp_locked = compare_teams(locked_unison, locked_electro);
        let cmp_locked_png = render_team_comparison_card(
            "102308639",
            &cmp_locked,
            &avatars,
            &ImageOutputSettings::default(),
        )
        .unwrap();
        std::fs::write(
            format!("{out_dir}/wuwann_dual_mode_xin_locked_compare.png"),
            cmp_locked_png,
        )
        .unwrap();
    }
}
