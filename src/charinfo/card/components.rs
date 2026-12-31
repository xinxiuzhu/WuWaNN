//! 角色权重卡与伤害卡共用的高定基础组件（Hero 顶栏、章节外壳、警告框、动作流胶囊与乘区参数行）。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Radius, Rect,
    ResizeFilter, Stroke, TextAnchor, TextOverflow, TextStyle,
};

use crate::{
    charinfo::model::CharacterSummary,
    render::theme::{ElementPalette, NUM_FONT_FAMILY, draw_grade_medallion, element_badge_image},
};

use super::battle::MetricRowLayout;

#[derive(Clone)]
pub(super) enum HeroRightBox {
    Score {
        score: f64,
        grade: String,
    },
    DamagePair {
        crit: String,
        expected: String,
    },
    SingleMetric {
        label: String,
        value: String,
        color: Color,
    },
    StatusPill {
        label: String,
        bg: Color,
        stroke: Color,
        text: Color,
    },
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_char_hero(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    role: &CharacterSummary,
    avatar: Option<&Image>,
    badge_label: &str,
    accent: Color,
    subtitle: &str,
    right: HeroRightBox,
) {
    let r = Radius::uniform(20.0);
    let bg = LinearGradient::horizontal(
        rect.x,
        rect.right(),
        Color::from_hex(0x181E2E),
        Color::from_hex(0x272D42),
    );
    canvas.fill_linear_gradient(rect, r, &bg);
    // 顶部与右侧属性柔光点缀
    let glow = LinearGradient::horizontal(
        rect.x,
        rect.x + 260.0,
        Color::rgba(accent.r, accent.g, accent.b, 56),
        Color::rgba(accent.r, accent.g, accent.b, 0),
    );
    canvas.fill_linear_gradient(rect, r, &glow);
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.2, Color::rgba(224, 186, 108, 125)));

    // 左侧 82×82 角色高清头像框
    let av_sz = 82.0;
    let ar = Rect::new(
        rect.x + 22.0,
        rect.y + (rect.height - av_sz) * 0.5,
        av_sz,
        av_sz,
    );
    let abg = LinearGradient::vertical(
        ar.y,
        ar.bottom(),
        Color::from_hex(0x2C344A),
        Color::from_hex(0x161A26),
    );
    canvas.fill_linear_gradient(ar, Radius::uniform(15.0), &abg);
    if let Some(img) = avatar
        && let Ok(resized) = img.resize_fit(82, 82, FitMode::Cover, ResizeFilter::Lanczos3)
        && let Ok(mut ac) = Canvas::new(82, 82, Color::TRANSPARENT)
    {
        ac.paste(&resized, 0, 0);
        ac.round_corners(Radius::uniform(15.0));
        canvas.paste(&ac.into_image(), ar.x as i32, ar.y as i32);
    } else {
        let initial: String = role.role_name.chars().take(1).collect();
        canvas.draw_text_fast(
            fonts,
            &initial,
            ar.x + av_sz * 0.5,
            ar.y + av_sz * 0.5,
            &TextStyle::new(30.0, Color::from_hex(0xF6D98B))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }
    canvas.stroke_rounded_rect(
        ar,
        Radius::uniform(15.0),
        Stroke::new(1.6, Color::rgba(232, 192, 112, 185)),
    );

    // 头像右下角属性小图标
    if let Some(eimg) = element_badge_image(role.attribute_id)
        && let Ok(resized) = eimg.resize_fit(18, 18, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let er = Rect::new(ar.right() - 22.0, ar.bottom() - 22.0, 22.0, 22.0);
        canvas.fill_rounded_rect(er, Radius::uniform(11.0), Color::rgba(16, 20, 32, 232));
        canvas.paste(&resized, (er.x + 2.0) as i32, (er.y + 2.0) as i32);
    }

    // 中间角色名 + 类型胶囊 + 副标题
    let tx = ar.right() + 18.0;
    let mid_y = rect.y + rect.height * 0.5;
    let name_style = TextStyle::new(30.0, Color::WHITE)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    let nw = fonts.measure_fast(&role.role_name, &name_style).width;
    canvas.draw_text_fast(fonts, &role.role_name, tx, mid_y - 16.0, &name_style);

    let bs = TextStyle::new(12.2, Color::from_hex(0xFFE3A0))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let bw = fonts.measure_fast(badge_label, &bs).width + 20.0;
    let br = Rect::new(tx + nw + 12.0, mid_y - 28.0, bw, 24.0);
    canvas.fill_rounded_rect(br, Radius::uniform(12.0), Color::rgba(232, 178, 62, 42));
    canvas.stroke_rounded_rect(
        br,
        Radius::uniform(12.0),
        Stroke::new(0.9, Color::rgba(242, 198, 98, 155)),
    );
    canvas.draw_text_fast(fonts, badge_label, br.x + bw * 0.5, br.y + 12.0, &bs);

    let lv_chain = match role.chain_unlock_num {
        Some(c) => format!("Lv.{}  ·  {}链  ·  {subtitle}", role.level, c),
        None => format!("Lv.{}  ·  {subtitle}", role.level),
    };
    canvas.draw_text_fast(
        fonts,
        &lv_chain,
        tx,
        mid_y + 22.0,
        &TextStyle::new(13.5, Color::rgba(218, 226, 244, 212))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Medium)
            .max_width(370.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 })
            .anchor(TextAnchor::LeftCenter),
    );

    // 右侧核心结果盒
    match right {
        HeroRightBox::Score { score, grade } => {
            let box_w = 212.0;
            let box_h = 84.0;
            let bx = rect.right() - 22.0 - box_w;
            let by = rect.y + (rect.height - box_h) * 0.5;
            let br = Rect::new(bx, by, box_w, box_h);
            canvas.fill_rounded_rect(br, Radius::uniform(14.0), Color::rgba(255, 255, 255, 18));
            canvas.stroke_rounded_rect(
                br,
                Radius::uniform(14.0),
                Stroke::new(1.0, Color::rgba(240, 200, 112, 120)),
            );
            draw_grade_medallion(
                canvas,
                fonts,
                &ElementPalette::for_attribute(role.attribute_id),
                br.x + 38.0,
                br.y + box_h * 0.5,
                24.0,
                &grade,
            );
            canvas.draw_text_fast(
                fonts,
                "声骸总评分",
                br.x + 74.0,
                br.y + 24.0,
                &TextStyle::new(11.8, Color::rgba(220, 226, 242, 195))
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::LeftCenter),
            );
            canvas.draw_text_fast(
                fonts,
                &format!("{score:.2}"),
                br.x + 74.0,
                br.y + 54.0,
                &TextStyle::new(28.0, Color::from_hex(0xFFE192))
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::LeftCenter),
            );
        }
        HeroRightBox::DamagePair { crit, expected } => {
            let crit_s = TextStyle::new(22.0, Color::from_hex(0xFFE192))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter);
            let exp_s = TextStyle::new(18.5, Color::from_hex(0xD8E8FF))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter);
            let max_vw = fonts
                .measure_fast(&crit, &crit_s)
                .width
                .max(fonts.measure_fast(&expected, &exp_s).width);
            let box_w = (max_vw + 104.0).clamp(210.0, 320.0);
            let box_h = 84.0;
            let br = Rect::new(
                rect.right() - 22.0 - box_w,
                rect.y + (rect.height - box_h) * 0.5,
                box_w,
                box_h,
            );
            canvas.fill_rounded_rect(br, Radius::uniform(14.0), Color::rgba(255, 255, 255, 18));
            canvas.stroke_rounded_rect(
                br,
                Radius::uniform(14.0),
                Stroke::new(1.0, Color::rgba(240, 200, 112, 125)),
            );
            canvas.draw_text_fast(
                fonts,
                "暴击伤害",
                br.x + 14.0,
                br.y + 26.0,
                &TextStyle::new(12.2, Color::rgba(248, 224, 166, 220))
                    .weight(FontWeight::SemiBold)
                    .anchor(TextAnchor::LeftCenter),
            );
            canvas.draw_text_fast(fonts, &crit, br.right() - 14.0, br.y + 26.0, &crit_s);
            canvas.fill_rect(
                Rect::new(br.x + 12.0, br.y + 44.0, br.width - 24.0, 1.0),
                Color::rgba(255, 255, 255, 34),
            );
            canvas.draw_text_fast(
                fonts,
                "期望伤害",
                br.x + 14.0,
                br.y + 62.0,
                &TextStyle::new(12.2, Color::rgba(210, 224, 248, 210))
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::LeftCenter),
            );
            canvas.draw_text_fast(fonts, &expected, br.right() - 14.0, br.y + 62.0, &exp_s);
        }
        HeroRightBox::SingleMetric {
            label,
            value,
            color,
        } => {
            let val_s = TextStyle::new(28.0, color)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter);
            let box_w = (fonts.measure_fast(&value, &val_s).width + 44.0).clamp(186.0, 290.0);
            let box_h = 84.0;
            let br = Rect::new(
                rect.right() - 22.0 - box_w,
                rect.y + (rect.height - box_h) * 0.5,
                box_w,
                box_h,
            );
            canvas.fill_rounded_rect(br, Radius::uniform(14.0), Color::rgba(255, 255, 255, 18));
            canvas.stroke_rounded_rect(
                br,
                Radius::uniform(14.0),
                Stroke::new(1.0, Color::rgba(color.r, color.g, color.b, 130)),
            );
            canvas.draw_text_fast(
                fonts,
                &label,
                br.right() - 16.0,
                br.y + 24.0,
                &TextStyle::new(12.5, Color::rgba(224, 232, 248, 210))
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::RightCenter),
            );
            canvas.draw_text_fast(fonts, &value, br.right() - 16.0, br.y + 56.0, &val_s);
        }
        HeroRightBox::StatusPill {
            label,
            bg,
            stroke,
            text,
        } => {
            let ps = TextStyle::new(14.0, text)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center);
            let pw = fonts.measure_fast(&label, &ps).width + 30.0;
            let pr = Rect::new(rect.right() - 22.0 - pw, mid_y - 17.0, pw, 34.0);
            canvas.fill_rounded_rect(pr, Radius::uniform(17.0), bg);
            canvas.stroke_rounded_rect(pr, Radius::uniform(17.0), Stroke::new(1.0, stroke));
            canvas.draw_text_fast(fonts, &label, pr.x + pw * 0.5, pr.y + 17.0, &ps);
        }
    }
}

pub(super) fn draw_section_shell(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    title: &str,
    right_hint: &str,
    accent: Color,
) {
    let r = Radius::uniform(18.0);
    canvas.fill_rounded_rect(rect, r, Color::WHITE);
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.1, Color::from_hex(0xDCE2EE)));

    let hr = Rect::new(rect.x, rect.y, rect.width, 46.0);
    canvas.fill_rounded_rect(
        hr,
        Radius::new(18.0, 18.0, 0.0, 0.0),
        Color::rgba(accent.r, accent.g, accent.b, 16),
    );
    canvas.fill_rect(
        Rect::new(rect.x + 12.0, hr.bottom() - 1.0, rect.width - 24.0, 1.0),
        Color::rgba(accent.r, accent.g, accent.b, 48),
    );
    canvas.fill_rounded_rect(
        Rect::new(hr.x + 14.0, hr.y + 13.0, 4.5, 20.0),
        Radius::uniform(2.25),
        accent,
    );
    canvas.draw_text_fast(
        fonts,
        title,
        hr.x + 26.0,
        hr.y + 23.0,
        &TextStyle::new(16.8, Color::from_hex(0x182235))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    if !right_hint.is_empty() {
        canvas.draw_text_fast(
            fonts,
            right_hint,
            hr.right() - 16.0,
            hr.y + 23.0,
            &TextStyle::new(12.2, Color::from_hex(0x6D7890))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::RightCenter),
        );
    }
}

pub(super) fn draw_warning_panel(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    reason_lines: &[String],
    hint: &str,
) {
    canvas.fill_rounded_rect(rect, Radius::uniform(16.0), Color::from_hex(0xFFF9EE));
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(16.0),
        Stroke::new(1.1, Color::rgba(224, 158, 48, 135)),
    );
    canvas.fill_rounded_rect(
        Rect::new(rect.x, rect.y + 12.0, 4.5, rect.height - 24.0),
        Radius::uniform(2.25),
        Color::from_hex(0xD48818),
    );
    let mut y = rect.y + 20.0;
    for line in reason_lines {
        canvas.draw_text_fast(
            fonts,
            line,
            rect.x + 20.0,
            y,
            &TextStyle::new(14.5, Color::from_hex(0x7D4A0A))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftTop),
        );
        y += 22.0;
    }
    if !hint.is_empty() {
        canvas.draw_text_fast(
            fonts,
            hint,
            rect.x + 20.0,
            y + 10.0,
            &TextStyle::new(13.0, Color::from_hex(0x5E687E))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftTop),
        );
    }
}

pub(super) fn layout_action_pills(
    fonts: &FontBook,
    actions: &[String],
    max_w: f32,
) -> Vec<Vec<(String, f32)>> {
    let st = TextStyle::new(12.2, Color::WHITE).weight(FontWeight::SemiBold);
    let mut rows: Vec<Vec<(String, f32)>> = Vec::new();
    let mut cur: Vec<(String, f32)> = Vec::new();
    let mut cur_w = 0.0_f32;
    for act in actions {
        let pw = fonts.measure_fast(act, &st).width + 18.0;
        let arrow = if cur.is_empty() { 0.0 } else { 18.0 };
        if !cur.is_empty() && cur_w + arrow + pw > max_w {
            rows.push(std::mem::take(&mut cur));
            cur_w = 0.0;
        }
        cur_w += if cur.is_empty() { 0.0 } else { 18.0 } + pw;
        cur.push((act.clone(), pw));
    }
    if !cur.is_empty() {
        rows.push(cur);
    }
    rows
}

pub(super) fn draw_action_pills(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rows: &[Vec<(String, f32)>],
    start_x: f32,
    mut y: f32,
    accent: Color,
) {
    let st = TextStyle::new(12.2, accent)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let arr_st = TextStyle::new(12.0, Color::from_hex(0x9BA6BC))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    for row in rows {
        let mut x = start_x;
        for (idx, (label, pw)) in row.iter().enumerate() {
            if idx > 0 {
                canvas.draw_text_fast(fonts, "→", x + 9.0, y + 12.0, &arr_st);
                x += 18.0;
            }
            let pr = Rect::new(x, y, *pw, 24.0);
            canvas.fill_rounded_rect(
                pr,
                Radius::uniform(7.0),
                Color::rgba(accent.r, accent.g, accent.b, 24),
            );
            canvas.stroke_rounded_rect(
                pr,
                Radius::uniform(7.0),
                Stroke::new(0.85, Color::rgba(accent.r, accent.g, accent.b, 92)),
            );
            canvas.draw_text_fast(fonts, label, pr.x + pw * 0.5, pr.y + 12.0, &st);
            x += pw;
        }
        y += 30.0;
    }
}

pub(super) fn draw_metric_rows(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rows: &[MetricRowLayout],
    x: f32,
    mut y: f32,
    inner_w: f32,
) {
    let half_w = (inner_w - 10.0) * 0.5;
    let mut i = 0usize;
    while i < rows.len() {
        if rows[i].full_width {
            draw_one_metric_cell(
                canvas,
                fonts,
                &rows[i],
                Rect::new(x, y, inner_w, rows[i].height),
            );
            y += rows[i].height + 7.0;
            i += 1;
        } else if i + 1 < rows.len() && !rows[i + 1].full_width {
            let h = rows[i].height.max(rows[i + 1].height);
            draw_one_metric_cell(canvas, fonts, &rows[i], Rect::new(x, y, half_w, h));
            draw_one_metric_cell(
                canvas,
                fonts,
                &rows[i + 1],
                Rect::new(x + half_w + 10.0, y, half_w, h),
            );
            y += h + 7.0;
            i += 2;
        } else {
            draw_one_metric_cell(
                canvas,
                fonts,
                &rows[i],
                Rect::new(x, y, half_w, rows[i].height),
            );
            y += rows[i].height + 7.0;
            i += 1;
        }
    }
}

fn draw_one_metric_cell(canvas: &mut Canvas, fonts: &FontBook, row: &MetricRowLayout, rect: Rect) {
    canvas.fill_rounded_rect(rect, Radius::uniform(8.5), Color::from_hex(0xF8F9FC));
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(8.5),
        Stroke::new(0.85, Color::from_hex(0xE6EBF3)),
    );
    if row.value_lines.len() == 1 {
        canvas.draw_text_fast(
            fonts,
            &row.label,
            rect.x + 12.0,
            rect.y + rect.height * 0.5,
            &TextStyle::new(13.2, Color::from_hex(0x526078))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );
        canvas.draw_text_fast(
            fonts,
            &row.value_lines[0],
            rect.right() - 12.0,
            rect.y + rect.height * 0.5,
            &TextStyle::new(13.6, Color::from_hex(0x182338))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter),
        );
    } else {
        canvas.draw_text_fast(
            fonts,
            &row.label,
            rect.x + 12.0,
            rect.y + 8.0,
            &TextStyle::new(12.5, Color::from_hex(0x526078))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftTop),
        );
        let mut vy = rect.y + 27.0;
        for line in &row.value_lines {
            canvas.draw_text_fast(
                fonts,
                line,
                rect.x + 12.0,
                vy,
                &TextStyle::new(13.4, Color::from_hex(0x182338))
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::LeftTop),
            );
            vy += 20.0;
        }
    }
}

/// 保持连续数字/公式原子完整的简洁折行工具。
pub(super) fn wrap_plain(fonts: &FontBook, text: &str, font_size: f32, max_w: f32) -> Vec<String> {
    let style = TextStyle::new(font_size, Color::BLACK).weight(FontWeight::Medium);
    let mut lines = Vec::new();
    for raw_line in text.split('\n') {
        let mut atoms = Vec::new();
        let mut chars = raw_line.chars().peekable();
        while let Some(ch) = chars.next() {
            let mut atom = ch.to_string();
            if ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-') {
                while chars.peek().is_some_and(|n| {
                    n.is_ascii_alphanumeric()
                        || matches!(n, '.' | ',' | '%' | '*' | '/' | '+' | '-')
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
        let mut cur = String::new();
        for atom in atoms {
            let mut cand = cur.clone();
            cand.push_str(&atom);
            if !cur.is_empty() && fonts.measure_fast(&cand, &style).width > max_w {
                lines.push(std::mem::take(&mut cur));
            }
            cur.push_str(&atom);
        }
        if !cur.is_empty() || raw_line.is_empty() {
            lines.push(cur);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}
