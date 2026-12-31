//! `ww更新记录` 杂志编辑风高定更新日志画册绘制器（纯 `nuono-canvas`）。
//!
//! 视觉与排版规范（900px 竖长窄画幅 · 浮瓷多卡片画廊 · 清透编辑排版）：
//! - 外层极淡云珠白渐变底板 + 独立浮层圆角卡片 + 同心多层柔和扩散投影 + 统一 `nuono` 矢量字标页脚；
//! - 顶栏 Hero（204px）：专属《鸣潮》星炬信号塔实景（`assets/update/bg_update_hero.jpg`）+ Apple 清透光学微虚化，
//!   仅左侧铺设轻柔暮蓝雾纱护字，右侧完整留白呈现发光信号环与云海，顶部无笨重暗黑统计盒；
//! - 焦点卡（Spotlight）：将最新一条更新提炼为独立置顶大标题卡片，一眼看清最近刚落地的内容；
//! - 按北京时间日期拆分的双栏编辑风日卡：左侧浅云灰日历主视觉（大号日期数字 + 年月 + 星期与条数），
//!   右侧纯白极简细线分隔列表，去嵌套框、去冗余左竖条、去重复色点，仅保留轻量无框语义微胶囊与静音等宽元信息。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    sync::OnceLock,
};

use anyhow::{Result, ensure};
use chrono::{Datelike, Weekday};
use chrono_tz::Asia::Shanghai;
use nuono_canvas::{
    Canvas, Color, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect, Stroke,
    TextAnchor, TextStyle,
};
use nuono_plugin::{ImageOutputFormat, ImageOutputSettings};

use super::model::{UpdateEntry, UpdateHistory};
use crate::render::{
    document::{PageRangeError, RenderedPage},
    theme::{
        ElementPalette, NUM_FONT_FAMILY, cached_wuwa_logo, draw_apple_glass_sheen,
        draw_nuono_footer, prepare_apple_hero_backdrop, wuwann_font_book,
    },
};

const CANVAS_W: u32 = 900;
const MARGIN_X: f32 = 22.0;
const TOP_Y: f32 = 22.0;
const CONTENT_W: f32 = CANVAS_W as f32 - MARGIN_X * 2.0;
const HERO_H: u32 = 204;
const SECTION_GAP: f32 = 16.0;
const DAY_CARD_GAP: f32 = 14.0;
const FOOTER_H: f32 = 62.0;

const DATE_COL_W: f32 = 136.0;
const LIST_PAD_X: f32 = 24.0;
const TAG_W: f32 = 52.0;
const TAG_GAP: f32 = 14.0;
const META_W: f32 = 114.0;
const META_GAP: f32 = 14.0;
const ROW_LINE_H: f32 = 23.5;
const ROW_PAD_Y: f32 = 14.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CommitKind {
    Feat,
    Fix,
    Refactor,
    Perf,
    Maintain,
}

impl CommitKind {
    fn label(self) -> &'static str {
        match self {
            Self::Feat => "新功能",
            Self::Fix => "修复",
            Self::Refactor => "重构",
            Self::Perf => "优化",
            Self::Maintain => "维护",
        }
    }

    /// 返回轻盈克制的编辑风双色：（文字主色，无框柔雾底色）。
    fn palette(self) -> (Color, Color) {
        match self {
            Self::Feat => (Color::from_hex(0x0E7657), Color::from_hex(0xE8F6F0)),
            Self::Fix => (Color::from_hex(0xC2384C), Color::from_hex(0xFCECEF)),
            Self::Refactor => (Color::from_hex(0x4354B8), Color::from_hex(0xEDF0FC)),
            Self::Perf => (Color::from_hex(0xB06B0E), Color::from_hex(0xFCF3E3)),
            Self::Maintain => (Color::from_hex(0x52617A), Color::from_hex(0xEFF2F7)),
        }
    }
}

struct ParsedCommit {
    kind: CommitKind,
    summary: String,
    date_full: String,
    year_month: String,
    day_num: String,
    weekday_cn: &'static str,
    time_hm: String,
    short_sha: String,
}

struct DateGroup {
    year_month: String,
    day_num: String,
    weekday_cn: &'static str,
    items: Vec<ParsedCommit>,
}

struct MeasuredRow {
    lines: Vec<String>,
    height: f32,
}

struct MeasuredDayCard {
    rows: Vec<MeasuredRow>,
    content_height: f32,
    card_height: f32,
}

fn update_hero_bg() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            Image::decode(include_bytes!("../../assets/update/bg_update_hero.jpg")).ok()
        })
        .as_ref()
}

fn weekday_label_cn(day: Weekday) -> &'static str {
    match day {
        Weekday::Mon => "周一",
        Weekday::Tue => "周二",
        Weekday::Wed => "周三",
        Weekday::Thu => "周四",
        Weekday::Fri => "周五",
        Weekday::Sat => "周六",
        Weekday::Sun => "周日",
    }
}

/// 拆分 Conventional Commits 英文前缀，返回分类与纯净中文摘要。
fn parse_commit_subject(subject: &str) -> (CommitKind, String) {
    let trimmed = subject.trim();
    if let Some((prefix, rest)) = trimmed.split_once(':') {
        let base = prefix
            .split('(')
            .next()
            .unwrap_or(prefix)
            .trim()
            .trim_end_matches('!')
            .to_ascii_lowercase();
        let kind = match base.as_str() {
            "feat" => Some(CommitKind::Feat),
            "fix" => Some(CommitKind::Fix),
            "refactor" => Some(CommitKind::Refactor),
            "perf" => Some(CommitKind::Perf),
            "docs" | "test" | "chore" | "style" | "ci" | "build" => Some(CommitKind::Maintain),
            _ => None,
        };
        if let Some(kind) = kind {
            let clean = rest.trim();
            if !clean.is_empty() {
                return (kind, clean.to_owned());
            }
        }
    }
    (CommitKind::Maintain, trimmed.to_owned())
}

fn parse_entry(entry: &UpdateEntry) -> ParsedCommit {
    let dt = entry.committed_at.with_timezone(&Shanghai);
    let (kind, summary) = parse_commit_subject(&entry.subject);
    ParsedCommit {
        kind,
        summary,
        date_full: dt.format("%Y-%m-%d").to_string(),
        year_month: format!("{} · {:02}月", dt.year(), dt.month()),
        day_num: format!("{:02}", dt.day()),
        weekday_cn: weekday_label_cn(dt.weekday()),
        time_hm: dt.format("%H:%M").to_string(),
        short_sha: entry.commit_sha[..entry.commit_sha.len().min(7)].to_owned(),
    }
}

fn group_entries_by_date(items: Vec<ParsedCommit>) -> Vec<DateGroup> {
    let mut groups: Vec<DateGroup> = Vec::new();
    for item in items {
        if let Some(last) = groups.last_mut()
            && last.year_month == item.year_month
            && last.day_num == item.day_num
        {
            last.items.push(item);
        } else {
            groups.push(DateGroup {
                year_month: item.year_month.clone(),
                day_num: item.day_num.clone(),
                weekday_cn: item.weekday_cn,
                items: vec![item],
            });
        }
    }
    groups
}

fn is_leading_forbidden_punct(ch: char) -> bool {
    matches!(
        ch,
        '、' | '，'
            | '。'
            | '：'
            | '；'
            | '！'
            | '？'
            | '）'
            | '》'
            | '」'
            | '】'
            | ','
            | '.'
            | ')'
    )
}

/// 按像素宽度平滑折行，并防止常见中文标点孤立落到行首。
fn wrap_text_lines(fonts: &FontBook, text: &str, style: &TextStyle, max_w: f32) -> Vec<String> {
    if fonts.measure_fast(text, style).width <= max_w {
        return vec![text.to_owned()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        let mut candidate = current.clone();
        candidate.push(ch);
        if !current.is_empty() && fonts.measure_fast(&candidate, style).width > max_w {
            if is_leading_forbidden_punct(ch) {
                current.push(ch);
                lines.push(current);
                current = String::new();
            } else {
                lines.push(current);
                current = ch.to_string();
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// 同心多层柔和扩散投影，让纯白浮层卡片顺滑立于浅云底板之上。
fn draw_soft_shadow(canvas: &mut Canvas, rect: Rect, radius: f32) {
    for (spread, alpha) in [
        (12.0_f32, 3u8),
        (9.0, 4u8),
        (6.0, 6u8),
        (3.5, 8u8),
        (1.5, 10u8),
    ] {
        canvas.fill_rounded_rect(
            Rect::new(
                rect.x - spread * 0.5,
                rect.y - spread * 0.25,
                rect.width + spread,
                rect.height + spread * 0.85,
            ),
            Radius::uniform(radius + spread * 0.5),
            Color::rgba(18, 28, 48, alpha),
        );
    }
}

/// 计算更新记录内容与编码格式指纹（供 `CardRenderer` 硬盘成品缓存作键）。
pub(crate) fn update_history_fingerprint(
    history: &UpdateHistory,
    page: usize,
    generation: u64,
    output: &ImageOutputSettings,
) -> String {
    let mut hasher = DefaultHasher::new();
    page.hash(&mut hasher);
    generation.hash(&mut hasher);
    matches!(output.format, ImageOutputFormat::Jpeg).hash(&mut hasher);
    output.jpeg_quality.hash(&mut hasher);
    env!("CARGO_PKG_VERSION").hash(&mut hasher);
    history.entries.len().hash(&mut hasher);
    for entry in &history.entries {
        entry.commit_sha.hash(&mut hasher);
        entry.subject.hash(&mut hasher);
        entry.committed_at.timestamp().hash(&mut hasher);
    }
    crate::render::disk_cache::hash_cache_key("update", &format!("{:016x}", hasher.finish()))
}

/// 渲染 `ww更新记录` 单页杂志编辑风更新日志画布（供基准直测纯绘制耗时）。
pub(crate) fn render_update_history_canvas(history: &UpdateHistory, page: usize) -> Result<Canvas> {
    if page != 1 {
        return Err(PageRangeError {
            requested: page,
            available: 1,
        }
        .into());
    }

    let fonts = wuwann_font_book();
    let total_count = history.entries.len();
    let mut parsed: Vec<ParsedCommit> = history.entries.iter().map(parse_entry).collect();
    let spotlight = if parsed.is_empty() {
        None
    } else {
        Some(parsed.remove(0))
    };
    let groups = group_entries_by_date(parsed);

    // 测算焦点卡高度
    let spotlight_style = TextStyle::new(19.5, Color::from_hex(0x131E33)).weight(FontWeight::Bold);
    let spotlight_max_w = CONTENT_W - 56.0;
    let spotlight_layout = spotlight.as_ref().map(|item| {
        let lines = wrap_text_lines(fonts, &item.summary, &spotlight_style, spotlight_max_w);
        let h = (58.0 + lines.len() as f32 * 29.0 + 22.0).max(108.0);
        (lines, h)
    });

    // 测算各日期浮卡高度
    let row_style = TextStyle::new(15.2, Color::from_hex(0x1B2538)).weight(FontWeight::Regular);
    let list_col_w = CONTENT_W - DATE_COL_W;
    let text_max_w = list_col_w - LIST_PAD_X * 2.0 - TAG_W - TAG_GAP - META_W - META_GAP;
    let mut measured_days = Vec::with_capacity(groups.len());
    for group in &groups {
        let mut rows = Vec::with_capacity(group.items.len());
        let mut content_h = 16.0_f32;
        for item in &group.items {
            let lines = wrap_text_lines(fonts, &item.summary, &row_style, text_max_w);
            let rh = (lines.len() as f32 * ROW_LINE_H + ROW_PAD_Y * 2.0).max(52.0);
            content_h += rh;
            rows.push(MeasuredRow { lines, height: rh });
        }
        let card_h = content_h.max(124.0);
        measured_days.push(MeasuredDayCard {
            rows,
            content_height: content_h,
            card_height: card_h,
        });
    }

    // 汇总画布总高
    let mut y = TOP_Y + HERO_H as f32;
    if let Some((_, sh)) = &spotlight_layout {
        y += SECTION_GAP + sh;
    } else {
        y += SECTION_GAP + 116.0;
    }
    for (idx, md) in measured_days.iter().enumerate() {
        y += if idx == 0 { SECTION_GAP } else { DAY_CARD_GAP } + md.card_height;
    }
    let footer_y = y + 10.0;
    let final_h = (footer_y + FOOTER_H).ceil() as u32;
    ensure!(
        u64::from(CANVAS_W) * u64::from(final_h) <= 4 * 1024 * 1024,
        "更新记录画布超出像素限制"
    );

    // 1. 外层极淡云珠白底板 + 轻柔天际微光
    let mut canvas = Canvas::new(CANVAS_W, final_h, Color::from_hex(0xEFF3F9))
        .map_err(|e| anyhow::anyhow!("创建更新记录画布失败: {e}"))?;
    let bg_grad = LinearGradient::vertical(
        0.0,
        final_h as f32,
        Color::from_hex(0xF6F8FC),
        Color::from_hex(0xE9EEF6),
    );
    canvas.fill_linear_gradient(
        Rect::new(0.0, 0.0, CANVAS_W as f32, final_h as f32),
        Radius::ZERO,
        &bg_grad,
    );

    // 2. 顶部浮层实景 Hero 卡
    let hero_rect = Rect::new(MARGIN_X, TOP_Y, CONTENT_W, HERO_H as f32);
    draw_soft_shadow(&mut canvas, hero_rect, 22.0);
    draw_update_hero(&mut canvas, fonts, history, total_count, hero_rect)?;

    // 3. 焦点卡或空态提示卡
    let mut cursor_y = hero_rect.bottom() + SECTION_GAP;
    if let (Some(item), Some((lines, sh))) = (&spotlight, &spotlight_layout) {
        let srect = Rect::new(MARGIN_X, cursor_y, CONTENT_W, *sh);
        draw_soft_shadow(&mut canvas, srect, 20.0);
        draw_spotlight_card(&mut canvas, fonts, item, lines, srect);
        cursor_y = srect.bottom() + SECTION_GAP;
    } else {
        let erect = Rect::new(MARGIN_X, cursor_y, CONTENT_W, 116.0);
        draw_soft_shadow(&mut canvas, erect, 20.0);
        canvas.fill_rounded_rect(erect, Radius::uniform(20.0), Color::WHITE);
        canvas.stroke_rounded_rect(
            erect,
            Radius::uniform(20.0),
            Stroke::new(1.05, Color::from_hex(0xDCE3F0)),
        );
        canvas.draw_text_fast(
            fonts,
            "当前构建未包含提交历史，请前往仓库查看完整更新日志。",
            erect.x + erect.width * 0.5,
            erect.y + erect.height * 0.5,
            &TextStyle::new(15.2, Color::from_hex(0x64738C))
                .weight(FontWeight::Regular)
                .anchor(TextAnchor::Center),
        );
        cursor_y = erect.bottom() + SECTION_GAP;
    }

    // 4. 按日期拆分的双栏编辑风日卡
    for (idx, (group, md)) in groups.iter().zip(measured_days.iter()).enumerate() {
        if idx > 0 {
            cursor_y += DAY_CARD_GAP;
        }
        let drect = Rect::new(MARGIN_X, cursor_y, CONTENT_W, md.card_height);
        draw_soft_shadow(&mut canvas, drect, 18.0);
        draw_day_card(&mut canvas, fonts, group, md, drect);
        cursor_y = drect.bottom();
    }

    // 5. 统一 nuono 矢量字标页脚
    draw_nuono_footer(
        &mut canvas,
        &ElementPalette::for_attribute(0),
        MARGIN_X,
        footer_y,
        CONTENT_W,
    );

    Ok(canvas)
}

/// 渲染 `ww更新记录` 单页杂志编辑风更新日志画册（无进程内存缓存，成品由调用方统一落盘缓存）。
pub(crate) fn render_update_history_card_with_output(
    history: &UpdateHistory,
    page: usize,
    output: &ImageOutputSettings,
) -> Result<RenderedPage> {
    if page != 1 {
        return Err(PageRangeError {
            requested: page,
            available: 1,
        }
        .into());
    }
    let canvas = render_update_history_canvas(history, page)?;
    let bytes = crate::graphics::encode_canvas(canvas, output)?;
    ensure!(
        bytes.len() <= nuono_plugin::media::MAX_IMAGE_BYTES,
        "更新记录 PNG 超过平台图片大小限制"
    );

    Ok(RenderedPage {
        bytes,
        page: 1,
        total_pages: 1,
        source_notice: None,
    })
}

fn draw_update_hero(
    canvas: &mut Canvas,
    fonts: &FontBook,
    history: &UpdateHistory,
    total_count: usize,
    rect: Rect,
) -> Result<()> {
    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    let mut hero = Canvas::new(cw, ch, Color::from_hex(0x182B3E))
        .map_err(|e| anyhow::anyhow!("创建更新记录头图画布失败: {e}"))?;

    if let Some(bg) = update_hero_bg()
        && let Some(backdrop) = prepare_apple_hero_backdrop(bg, cw, ch, 2.8)
    {
        hero.paste(&backdrop, 0, 0);
    } else {
        let fallback = LinearGradient::horizontal(
            0.0,
            cw as f32,
            Color::from_hex(0x193147),
            Color::from_hex(0x2F526D),
        );
        hero.fill_linear_gradient(
            Rect::new(0.0, 0.0, cw as f32, ch as f32),
            Radius::ZERO,
            &fallback,
        );
    }

    // 不对称光学雾纱：左侧稳健护字，右侧大幅清透以完整呈现发光星炬信号环与云海
    let veil = LinearGradient::new(Point::new(0.0, 0.0), Point::new(cw as f32, 0.0))
        .stop(0.0, Color::rgba(14, 28, 44, 206))
        .stop(0.46, Color::rgba(16, 33, 50, 154))
        .stop(0.72, Color::rgba(18, 36, 54, 42))
        .stop(1.0, Color::rgba(16, 30, 46, 58));
    hero.fill_linear_gradient(
        Rect::new(0.0, 0.0, cw as f32, ch as f32),
        Radius::ZERO,
        &veil,
    );
    draw_apple_glass_sheen(&mut hero, cw as f32);

    // 顶部 2.5px 冰蓝—香槟金柔光细线，呼应信号塔光环色调
    let top_line = LinearGradient::new(Point::new(0.0, 0.0), Point::new(cw as f32, 0.0))
        .stop(0.0, Color::rgba(186, 224, 255, 220))
        .stop(0.55, Color::rgba(255, 232, 174, 230))
        .stop(1.0, Color::rgba(146, 204, 255, 190));
    hero.fill_linear_gradient(Rect::new(0.0, 0.0, cw as f32, 2.5), Radius::ZERO, &top_line);

    let lx = 34.0_f32;
    let eyebrow_y = 42.0_f32;
    let mut cx = lx;
    if let Some(resized) = cached_wuwa_logo(78, 22, Color::WHITE) {
        hero.paste(
            &resized,
            cx.round() as i32,
            (eyebrow_y - resized.height() as f32 * 0.5).round() as i32,
        );
        cx += resized.width() as f32 + 12.0;
    }
    hero.fill_rounded_rect(
        Rect::new(cx, eyebrow_y - 6.5, 1.2, 13.0),
        Radius::uniform(0.6),
        Color::rgba(255, 255, 255, 108),
    );
    cx += 12.0;
    hero.draw_text_fast(
        fonts,
        "WuWaNN · 版本动态",
        cx,
        eyebrow_y,
        &TextStyle::new(13.2, Color::from_hex(0xFCE7B2))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    // 主标题 + 紧贴其右的轻盈象牙白版本胶囊
    let title_y = 98.0_f32;
    let title_style = TextStyle::new(38.0, Color::WHITE)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    hero.draw_text_fast(fonts, "更新日志", lx, title_y, &title_style);
    let tw = fonts.measure_fast("更新日志", &title_style).width;

    let ver = format!("v{}", env!("CARGO_PKG_VERSION"));
    let vs = TextStyle::new(13.0, Color::from_hex(0x13263A))
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let vw = fonts.measure_fast(&ver, &vs).width + 20.0;
    let vrect = Rect::new(lx + tw + 14.0, title_y - 12.5, vw, 25.0);
    hero.fill_rounded_rect(
        vrect,
        Radius::uniform(12.5),
        Color::rgba(252, 246, 232, 238),
    );
    hero.draw_text_fast(fonts, &ver, vrect.x + vw * 0.5, title_y, &vs);

    // 简洁自然中文副标题（去除技术黑话）
    let latest_time = history
        .entries
        .first()
        .map(|e| {
            e.committed_at
                .with_timezone(&Shanghai)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "暂无记录".to_owned());
    let sub = format!("最近同步于 {latest_time} · 收录近期 {total_count} 项更新");
    hero.draw_text_fast(
        fonts,
        &sub,
        lx,
        148.0,
        &TextStyle::new(14.5, Color::rgba(232, 242, 252, 224))
            .weight(FontWeight::Regular)
            .anchor(TextAnchor::LeftCenter),
    );

    // 右下角轻量半透明构建胶囊（避开上方发光信号塔，留出开阔视觉呼吸）
    let rev_short = if history.revision.len() >= 7 {
        &history.revision[..7]
    } else if history.revision.is_empty() {
        "dev"
    } else {
        &history.revision
    };
    let build_txt = format!("当前构建  #{rev_short}");
    let bs = TextStyle::new(12.2, Color::rgba(242, 248, 255, 240))
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Medium)
        .anchor(TextAnchor::LeftCenter);
    let bw = fonts.measure_fast(&build_txt, &bs).width + 38.0;
    let brect = Rect::new(cw as f32 - 24.0 - bw, ch as f32 - 22.0 - 28.0, bw, 28.0);
    hero.fill_rounded_rect(brect, Radius::uniform(14.0), Color::rgba(12, 24, 38, 138));
    hero.stroke_rounded_rect(
        brect,
        Radius::uniform(14.0),
        Stroke::new(0.9, Color::rgba(220, 238, 255, 88)),
    );
    hero.fill_rounded_rect(
        Rect::new(brect.x + 12.0, brect.y + 11.0, 6.0, 6.0),
        Radius::uniform(3.0),
        Color::from_hex(0x6CE8BC),
    );
    hero.draw_text_fast(fonts, &build_txt, brect.x + 24.0, brect.y + 14.0, &bs);

    hero.round_corners(Radius::uniform(22.0));
    canvas.paste(&hero.into_image(), rect.x as i32, rect.y as i32);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(22.0),
        Stroke::new(1.1, Color::rgba(255, 255, 255, 84)),
    );
    Ok(())
}

fn draw_spotlight_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    item: &ParsedCommit,
    lines: &[String],
    rect: Rect,
) {
    let rad = Radius::uniform(20.0);
    let bg = LinearGradient::vertical(
        rect.y,
        rect.bottom(),
        Color::WHITE,
        Color::from_hex(0xFAFBFD),
    );
    canvas.fill_linear_gradient(rect, rad, &bg);

    // 顶部极细翠青—星蓝—鎏金渐隐光条，内收贴合顶缘圆角，免去离屏画布与逐像素圆角裁切
    let bar_rect = Rect::new(rect.x + 16.0, rect.y + 1.0, rect.width - 32.0, 3.0);
    let bar = LinearGradient::new(
        Point::new(bar_rect.x, bar_rect.y),
        Point::new(bar_rect.right(), bar_rect.y),
    )
    .stop(0.0, Color::from_hex(0x169C76))
    .stop(0.55, Color::from_hex(0x4E86DF))
    .stop(1.0, Color::from_hex(0xE2BA68));
    canvas.fill_linear_gradient(bar_rect, Radius::uniform(1.5), &bar);

    let pad_x = rect.x + 28.0;
    let top_row_y = rect.y + 30.0;

    // 发光实时脉冲点 + 「最新更新」+ 轻量分类胶囊
    canvas.fill_rounded_rect(
        Rect::new(pad_x - 2.0, top_row_y - 6.5, 13.0, 13.0),
        Radius::uniform(6.5),
        Color::rgba(18, 152, 114, 42),
    );
    canvas.fill_rounded_rect(
        Rect::new(pad_x + 1.5, top_row_y - 3.0, 6.0, 6.0),
        Radius::uniform(3.0),
        Color::from_hex(0x129872),
    );

    let lead_style = TextStyle::new(13.2, Color::from_hex(0x0E7657))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, "最新更新", pad_x + 17.0, top_row_y, &lead_style);
    let lead_w = fonts.measure_fast("最新更新", &lead_style).width;

    let (fg, pill_bg) = item.kind.palette();
    let tag_x = pad_x + 17.0 + lead_w + 12.0;
    let tag_r = Rect::new(tag_x, top_row_y - 11.0, TAG_W, 22.0);
    canvas.fill_rounded_rect(tag_r, Radius::uniform(6.0), pill_bg);
    canvas.draw_text_fast(
        fonts,
        item.kind.label(),
        tag_r.x + TAG_W * 0.5,
        top_row_y,
        &TextStyle::new(11.8, fg)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );

    // 右侧完整日期时间 + 轻雾短 SHA 徽标
    let sha_txt = format!("#{}", item.short_sha);
    let sha_style = TextStyle::new(11.8, Color::from_hex(0x52627C))
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Medium)
        .anchor(TextAnchor::Center);
    let sha_w = fonts.measure_fast(&sha_txt, &sha_style).width + 14.0;
    let sha_r = Rect::new(rect.right() - 28.0 - sha_w, top_row_y - 10.5, sha_w, 21.0);
    canvas.fill_rounded_rect(sha_r, Radius::uniform(6.0), Color::from_hex(0xEFF3FA));
    canvas.draw_text_fast(
        fonts,
        &sha_txt,
        sha_r.x + sha_w * 0.5,
        top_row_y,
        &sha_style,
    );

    let dt_txt = format!("{}  {}", item.date_full, item.time_hm);
    canvas.draw_text_fast(
        fonts,
        &dt_txt,
        sha_r.x - 12.0,
        top_row_y,
        &TextStyle::new(12.6, Color::from_hex(0x74829A))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Regular)
            .anchor(TextAnchor::RightCenter),
    );

    // 焦点大标题正文
    let title_style = TextStyle::new(19.5, Color::from_hex(0x131E33))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftTop);
    let mut ty = rect.y + 56.0;
    for line in lines {
        canvas.draw_text_fast(fonts, line, pad_x, ty, &title_style);
        ty += 29.0;
    }

    canvas.stroke_rounded_rect(rect, rad, Stroke::new(1.05, Color::from_hex(0xD8E1EF)));
}

fn draw_day_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    group: &DateGroup,
    md: &MeasuredDayCard,
    rect: Rect,
) {
    let rad = Radius::uniform(18.0);
    canvas.fill_rounded_rect(rect, rad, Color::WHITE);

    // 左侧浅云灰杂志日期栏（仅左侧双角圆角）+ 1px 柔和竖向分隔线，直接在主画布落笔免离屏拷贝
    canvas.fill_rounded_rect(
        Rect::new(rect.x, rect.y, DATE_COL_W, rect.height),
        Radius::new(18.0, 0.0, 0.0, 18.0),
        Color::from_hex(0xF8FAFD),
    );
    canvas.fill_rect(
        Rect::new(rect.x + DATE_COL_W - 1.0, rect.y, 1.0, rect.height),
        Color::from_hex(0xE9EEF6),
    );

    // 左侧日历视觉锚点（大号日期数字 + 年月 + 星期与条数）
    let mid_x = rect.x + DATE_COL_W * 0.5;
    let cal_top = rect.y
        + if group.items.len() <= 1 {
            ((rect.height - 90.0) * 0.5).max(18.0)
        } else {
            24.0
        };
    canvas.draw_text_fast(
        fonts,
        &group.year_month,
        mid_x,
        cal_top + 7.0,
        &TextStyle::new(11.8, Color::from_hex(0x7B89A2))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        &group.day_num,
        mid_x,
        cal_top + 43.0,
        &TextStyle::new(42.0, Color::from_hex(0x18253C))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    canvas.fill_rounded_rect(
        Rect::new(mid_x - 11.0, cal_top + 71.0, 22.0, 2.2),
        Radius::uniform(1.1),
        Color::from_hex(0xD3DCEE),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("{} · {} 项", group.weekday_cn, group.items.len()),
        mid_x,
        cal_top + 88.0,
        &TextStyle::new(12.0, Color::from_hex(0x6D7C96))
            .weight(FontWeight::Regular)
            .anchor(TextAnchor::Center),
    );

    // 右侧纯白编辑列表（仅极细水平分隔线，无嵌套盒与冗余色条）
    let list_left = rect.x + DATE_COL_W + LIST_PAD_X;
    let list_right = rect.right() - LIST_PAD_X;
    let mut y = rect.y + ((rect.height - md.content_height) * 0.5).max(8.0);
    let body_style = TextStyle::new(15.2, Color::from_hex(0x1B2538))
        .weight(FontWeight::Regular)
        .anchor(TextAnchor::LeftCenter);
    let sha_style = TextStyle::new(11.5, Color::from_hex(0x9BA7BC))
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Regular)
        .anchor(TextAnchor::RightCenter);
    let time_style = TextStyle::new(12.0, Color::from_hex(0x78869E))
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Regular)
        .anchor(TextAnchor::RightCenter);
    // 统一锁定时间列右边界，避免各行十六进制字母宽度微差引起时间列抖动
    let fixed_sha_col_w = group
        .items
        .iter()
        .map(|item| fonts.measure_fast(&item.short_sha, &sha_style).width)
        .fold(54.0_f32, f32::max);
    let time_x = list_right - fixed_sha_col_w - 12.0;

    for (idx, (item, mr)) in group.items.iter().zip(md.rows.iter()).enumerate() {
        if idx > 0 {
            canvas.fill_rect(
                Rect::new(list_left, y, list_right - list_left, 1.0),
                Color::from_hex(0xEEF2F8),
            );
        }

        let first_line_cy = y + ROW_PAD_Y + ROW_LINE_H * 0.5;

        // 轻量无框语义微胶囊
        let (fg, pill_bg) = item.kind.palette();
        let tag_r = Rect::new(list_left, first_line_cy - 11.0, TAG_W, 22.0);
        canvas.fill_rounded_rect(tag_r, Radius::uniform(6.0), pill_bg);
        canvas.draw_text_fast(
            fonts,
            item.kind.label(),
            tag_r.x + TAG_W * 0.5,
            first_line_cy,
            &TextStyle::new(11.6, fg)
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );

        // 摘要正文（与左侧胶囊、右侧时间严格同轴居中对齐）
        let text_x = tag_r.right() + TAG_GAP;
        for (line_idx, line) in mr.lines.iter().enumerate() {
            canvas.draw_text_fast(
                fonts,
                line,
                text_x,
                first_line_cy + line_idx as f32 * ROW_LINE_H,
                &body_style,
            );
        }

        // 右侧静音无框等宽时间与短提交号（垂直网格严格对齐）
        canvas.draw_text_fast(
            fonts,
            &item.short_sha,
            list_right,
            first_line_cy,
            &sha_style,
        );
        canvas.draw_text_fast(fonts, &item.time_hm, time_x, first_line_cy, &time_style);

        y += mr.height;
    }

    canvas.stroke_rounded_rect(rect, rad, Stroke::new(1.05, Color::from_hex(0xDCE3F0)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::bundled;

    #[test]
    fn parses_conventional_commit_prefixes_into_chinese_categories() {
        assert_eq!(
            parse_commit_subject("feat: 新增插件商店自动同步"),
            (CommitKind::Feat, "新增插件商店自动同步".into())
        );
        assert_eq!(
            parse_commit_subject("fix(matrix): 补齐助力角色与 S3 首领头像"),
            (CommitKind::Fix, "补齐助力角色与 S3 首领头像".into())
        );
        assert_eq!(
            parse_commit_subject("refactor!: 移除旧画图死代码"),
            (CommitKind::Refactor, "移除旧画图死代码".into())
        );
        assert_eq!(
            parse_commit_subject("普通提交说明"),
            (CommitKind::Maintain, "普通提交说明".into())
        );
    }

    #[test]
    fn bundled_update_history_renders_clean_png_and_rejects_out_of_range_page() {
        let history = bundled().unwrap();
        let page =
            render_update_history_card_with_output(&history, 1, &ImageOutputSettings::default())
                .unwrap();
        assert_eq!(page.page, 1);
        assert_eq!(page.total_pages, 1);
        assert!(!page.bytes.is_empty());
        let decoded = image::load_from_memory(&page.bytes).unwrap();
        assert_eq!(decoded.width(), CANVAS_W);
        assert!(
            render_update_history_card_with_output(&history, 2, &ImageOutputSettings::default(),)
                .is_err()
        );
    }

    #[test]
    #[ignore = "手工预览：渲染真实仓库编译期内置更新记录画册至制品目录"]
    fn render_update_history_preview_to_artifacts() {
        let history = bundled().unwrap();
        let page =
            render_update_history_card_with_output(&history, 1, &ImageOutputSettings::default())
                .unwrap();
        let out_path = "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f/wuwann_update_history_v4.png";
        std::fs::write(out_path, page.bytes).unwrap();
    }
}
