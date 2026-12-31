//! 鸣潮活动日历画布排版与绘制模块。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use anyhow::{Result, ensure};
use chrono::{DateTime, Datelike, Duration, TimeZone, Utc, Weekday};
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, SvgIcon, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use super::{
    CalendarCardData, CycleChallengeView, EventView, GachaItemView, GachaPoolView, TimePhase,
};
use crate::{
    graphics::encode_canvas,
    render::theme::{
        ElementPalette, NUM_FONT_FAMILY, draw_atmospheric_background, draw_glass_panel,
        draw_nuono_footer, wuwa_official_logo, wuwann_font_book,
    },
};

/// 画布与版心尺寸（全插件竖版统一 1200px 宽画幅）。
pub(super) const CANVAS_WIDTH: u32 = 1200;
const MARGIN_X: f32 = 30.0;
const TOP_Y: f32 = 24.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

/// 顶栏报头高度。
const MASTHEAD_H: f32 = 90.0;
/// 双列主视觉区高度（左 `704×396` 精确 16:9 大主图，右 `420×396` 紧凑三段齐平）。
const HERO_DECK_H: f32 = 396.0;
const HERO_LEFT_W: f32 = 704.0;
const HERO_GAP_X: f32 = 16.0;
const HERO_RIGHT_W: f32 = CONTENT_W - HERO_LEFT_W - HERO_GAP_X;

/// 卡池区常量（左五星区 532px，中间细线，右四星陪跑区 526px）。
const CHAR_SECTION_HEADER_H: f32 = 62.0;
const CHAR_SHARED_BODY_H: f32 = 300.0;
const CHAR_PER_POOL_ROW_H: f32 = 148.0;
const WEAPON_SECTION_HEADER_H: f32 = 60.0;
const WEAPON_SHARED_BODY_H: f32 = 250.0;
const WEAPON_PER_POOL_ROW_H: f32 = 114.0;

/// 版本限时活动：一活动一行 · 甘特时间轴视图尺寸（大字号大图标，手机免放大一眼可读）。
const TIMELINE_HEADER_H: f32 = 60.0;
const TIMELINE_RULER_H: f32 = 60.0;
const TIMELINE_ROW_H: f32 = 88.0;
const TIMELINE_BOTTOM_PAD: f32 = 16.0;

/// 常驻活动紧凑徽章尺寸（按实际数量自适应 1~4 列满宽铺开）。
const PERM_GAP_X: f32 = 14.0;
const PERM_GAP_Y: f32 = 14.0;
const PERM_H: f32 = 88.0;

/// 判断同类别多个卡池是否共享相同的四星陪跑阵容（共享时合并展示，彻底告别重复堆砌）。
fn has_shared_four_stars(pools: &[GachaPoolView]) -> bool {
    if pools.len() <= 1 {
        return true;
    }
    let first: Vec<&str> = pools[0]
        .four_stars
        .iter()
        .map(|i| i.name.as_str())
        .collect();
    if first.is_empty() {
        return false;
    }
    pools[1..].iter().all(|p| {
        p.four_stars.len() == first.len()
            && p.four_stars
                .iter()
                .zip(first.iter())
                .all(|(a, b)| a.name == *b)
    })
}

fn char_section_height(pools: &[GachaPoolView]) -> f32 {
    if pools.is_empty() {
        return 0.0;
    }
    if has_shared_four_stars(pools) && pools.len() <= 4 {
        CHAR_SECTION_HEADER_H + CHAR_SHARED_BODY_H + 18.0
    } else {
        CHAR_SECTION_HEADER_H + pools.len() as f32 * CHAR_PER_POOL_ROW_H + 16.0
    }
}

fn weapon_section_height(pools: &[GachaPoolView]) -> f32 {
    if pools.is_empty() {
        return 0.0;
    }
    if has_shared_four_stars(pools) && pools.len() <= 4 {
        WEAPON_SECTION_HEADER_H + WEAPON_SHARED_BODY_H + 16.0
    } else {
        WEAPON_SECTION_HEADER_H + pools.len() as f32 * WEAPON_PER_POOL_ROW_H + 14.0
    }
}

fn timeline_section_height(event_count: usize) -> f32 {
    if event_count == 0 {
        return 0.0;
    }
    TIMELINE_HEADER_H + TIMELINE_RULER_H + event_count as f32 * TIMELINE_ROW_H + TIMELINE_BOTTOM_PAD
}

fn permanent_cols(count: usize) -> usize {
    count.clamp(1, 4)
}

fn weekday_cn(wd: Weekday) -> &'static str {
    match wd {
        Weekday::Mon => "周一",
        Weekday::Tue => "周二",
        Weekday::Wed => "周三",
        Weekday::Thu => "周四",
        Weekday::Fri => "周五",
        Weekday::Sat => "周六",
        Weekday::Sun => "周日",
    }
}

fn format_duration_compact(secs: i64) -> String {
    let s = secs.max(0);
    let days = s / 86_400;
    let hours = (s % 86_400) / 3_600;
    let mins = (s % 3_600) / 60;
    if days > 0 {
        format!("{days}天{hours}小时")
    } else if hours > 0 {
        format!("{hours}小时{mins}分")
    } else {
        format!("{mins}分钟")
    }
}

fn format_short_range(start: DateTime<Utc>, end: DateTime<Utc>) -> String {
    let s = start.with_timezone(&chrono_tz::Asia::Shanghai);
    let e = end.with_timezone(&chrono_tz::Asia::Shanghai);
    format!(
        "{}  →  {}",
        s.format("%m.%d %H:%M"),
        e.format("%m.%d %H:%M")
    )
}

fn range_progress(start: DateTime<Utc>, end: DateTime<Utc>, now: DateTime<Utc>) -> f32 {
    if now <= start {
        return 0.0;
    }
    if now >= end {
        return 1.0;
    }
    let total = end.signed_duration_since(start).num_seconds().max(1) as f64;
    let elapsed = now.signed_duration_since(start).num_seconds().max(0) as f64;
    (elapsed / total).clamp(0.0, 1.0) as f32
}

/// 渲染新版「鸣潮活动日历」画布并返回 `RgbaImage`。
#[cfg(test)]
pub(crate) fn render_calendar_card_rgba(data: &CalendarCardData) -> Result<RgbaImage> {
    let canvas = render_calendar_card_canvas(data)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("活动日历画布转换失败"))
}

fn render_calendar_card_canvas(data: &CalendarCardData) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(5);

    let mut body_h = MASTHEAD_H + 18.0 + HERO_DECK_H + 22.0;
    if !data.char_pools.is_empty() {
        body_h += char_section_height(&data.char_pools) + 18.0;
    }
    if !data.weapon_pools.is_empty() {
        body_h += weapon_section_height(&data.weapon_pools) + 22.0;
    }
    if !data.timed_events.is_empty() {
        body_h += timeline_section_height(data.timed_events.len()) + 22.0;
    }
    if !data.permanent_events.is_empty() {
        let cols = permanent_cols(data.permanent_events.len());
        let rows = data.permanent_events.len().div_ceil(cols);
        body_h += 44.0 + rows as f32 * PERM_H + (rows.saturating_sub(1)) as f32 * PERM_GAP_Y + 18.0;
    }
    let footer_h = 64.0;
    let total_h = (TOP_Y + body_h + footer_h).ceil() as u32;
    ensure!(total_h <= 16_000, "活动日历画布高度超过安全限制");

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_mid)?;
    draw_atmospheric_background(&mut canvas, &palette);

    let mut y = TOP_Y;
    draw_masthead(&mut canvas, fonts, &palette, data, y);
    y += MASTHEAD_H + 18.0;

    draw_hero_deck(&mut canvas, fonts, &palette, data, y);
    y += HERO_DECK_H + 22.0;

    if !data.char_pools.is_empty() {
        let h = char_section_height(&data.char_pools);
        draw_char_gacha_section(&mut canvas, fonts, &palette, data, y, h);
        y += h + 18.0;
    }
    if !data.weapon_pools.is_empty() {
        let h = weapon_section_height(&data.weapon_pools);
        draw_weapon_gacha_section(&mut canvas, fonts, &palette, data, y, h);
        y += h + 22.0;
    }
    if !data.timed_events.is_empty() {
        let h = timeline_section_height(data.timed_events.len());
        draw_version_timeline_section(&mut canvas, fonts, &palette, data, y, h);
        y += h + 22.0;
    }
    if !data.permanent_events.is_empty() {
        draw_section_heading(
            &mut canvas,
            fonts,
            y,
            "版本常驻内容",
            &format!("共 {} 项", data.permanent_events.len()),
            Color::from_hex(0x4A6E9E),
        );
        y += 44.0;
        let cols = permanent_cols(data.permanent_events.len());
        let tile_w = (CONTENT_W - PERM_GAP_X * (cols.saturating_sub(1)) as f32) / cols as f32;
        for (idx, ev) in data.permanent_events.iter().enumerate() {
            let col = idx % cols;
            let row = idx / cols;
            let x = MARGIN_X + col as f32 * (tile_w + PERM_GAP_X);
            let py = y + row as f32 * (PERM_H + PERM_GAP_Y);
            draw_permanent_event_tile(
                &mut canvas,
                fonts,
                &palette,
                ev,
                Rect::new(x, py, tile_w, PERM_H),
            );
        }
        let rows = data.permanent_events.len().div_ceil(cols);
        y += rows as f32 * PERM_H + (rows.saturating_sub(1)) as f32 * PERM_GAP_Y + 18.0;
    }

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, y + 4.0, CONTENT_W);

    Ok(canvas)
}

/// 渲染活动日历并按宿主配置编码输出字节。
pub(crate) fn render_calendar_card_with_output(
    data: &CalendarCardData,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_calendar_card_canvas(data)?;
    encode_canvas(canvas, output)
}

/// 顶栏报头：标题 + 居中醒目「实时时钟/日期」精密表盘胶囊 + 右侧鸣潮官方标志。
fn draw_masthead(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &CalendarCardData,
    y: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, MASTHEAD_H);
    draw_glass_panel(canvas, rect, 20.0, palette, true);

    let cy = rect.y + rect.height * 0.5;
    let icon_rect = Rect::new(rect.x + 22.0, cy - 26.0, 52.0, 52.0);
    let badge_grad = LinearGradient::vertical(
        icon_rect.y,
        icon_rect.bottom(),
        Color::from_hex(0x272D3B),
        Color::from_hex(0x181D28),
    );
    canvas.fill_linear_gradient(icon_rect, Radius::uniform(15.0), &badge_grad);
    canvas.stroke_rounded_rect(
        icon_rect,
        Radius::uniform(15.0),
        Stroke::new(1.3, Color::from_hex(0xDEC078)),
    );
    draw_calendar_svg(
        canvas,
        icon_rect.x + 12.0,
        icon_rect.y + 12.0,
        28,
        Color::from_hex(0xF6D986),
    );

    let title = "鸣潮活动日历";
    let title_style = TextStyle::new(29.0, Color::from_hex(0x1A2130))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, title, rect.x + 86.0, cy, &title_style);
    let title_right = rect.x + 86.0 + fonts.measure_fast(title, &title_style).width;

    // 居中高显眼度「当前时间」精密双段表盘胶囊（黑金实时钟点 + 大号日期星期）
    let bj = data.now.with_timezone(&chrono_tz::Asia::Shanghai);
    let clock_text = bj.format("%H:%M").to_string();
    let date_text = bj.format("%Y.%m.%d").to_string();
    let week_text = weekday_cn(bj.weekday());
    let tz_text = "UTC+8";

    let clock_style = TextStyle::new(23.0, Color::from_hex(0xFCE29A))
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    let date_style = TextStyle::new(21.5, Color::from_hex(0x1A2130))
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    let week_style = TextStyle::new(19.0, Color::from_hex(0xA66E0E))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    let tz_style = TextStyle::new(12.5, Color::from_hex(0x887654))
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::LeftCenter);

    let clock_w = fonts.measure_fast(&clock_text, &clock_style).width;
    let date_w = fonts.measure_fast(&date_text, &date_style).width;
    let week_w = fonts.measure_fast(week_text, &week_style).width;
    let tz_w = fonts.measure_fast(tz_text, &tz_style).width;

    let clock_chip_w = 14.0 + 10.0 + 8.0 + clock_w + 16.0;
    let pill_w = 7.0 + clock_chip_w + 14.0 + date_w + 12.0 + week_w + 10.0 + tz_w + 18.0;
    let pill_h = 52.0;

    // 居中落在标题与右侧鸣潮 Logo 的黄金留白带中
    let logo_zone_left = rect.right() - 166.0;
    let ideal_x = rect.x + (rect.width - pill_w) * 0.5;
    let pill_x = ideal_x.clamp(
        title_right + 20.0,
        (logo_zone_left - pill_w - 16.0).max(title_right + 20.0),
    );
    let pill_rect = Rect::new(pill_x, cy - pill_h * 0.5, pill_w, pill_h);

    let pill_bg = LinearGradient::vertical(
        pill_rect.y,
        pill_rect.bottom(),
        Color::from_hex(0xFFFDF8),
        Color::from_hex(0xF8EED8),
    );
    canvas.fill_linear_gradient(pill_rect, Radius::uniform(26.0), &pill_bg);
    canvas.stroke_rounded_rect(
        pill_rect,
        Radius::uniform(26.0),
        Stroke::new(1.6, Color::rgba(206, 158, 56, 175)),
    );

    // 左侧黑金实时钟点槽（荧光绿在线呼吸点 + 23px 金色数字时钟）
    let chip_rect = Rect::new(pill_rect.x + 6.0, cy - 19.5, clock_chip_w, 39.0);
    let chip_grad = LinearGradient::vertical(
        chip_rect.y,
        chip_rect.bottom(),
        Color::from_hex(0x283042),
        Color::from_hex(0x161B26),
    );
    canvas.fill_linear_gradient(chip_rect, Radius::uniform(19.5), &chip_grad);
    canvas.stroke_rounded_rect(
        chip_rect,
        Radius::uniform(19.5),
        Stroke::new(1.0, Color::rgba(238, 198, 102, 130)),
    );
    let dot_x = chip_rect.x + 16.0;
    canvas.fill_circle(dot_x, cy, 5.8, Color::rgba(52, 211, 153, 72));
    canvas.fill_circle(dot_x, cy, 3.5, Color::from_hex(0x34D399));
    canvas.draw_text_fast(fonts, &clock_text, dot_x + 12.0, cy + 0.5, &clock_style);

    // 右侧大号日期 + 金色星期 + UTC+8 标识
    let mut tx = chip_rect.right() + 14.0;
    canvas.draw_text_fast(fonts, &date_text, tx, cy + 0.5, &date_style);
    tx += date_w + 12.0;
    canvas.draw_text_fast(fonts, week_text, tx, cy, &week_style);
    tx += week_w + 10.0;
    canvas.draw_text_fast(fonts, tz_text, tx, cy + 1.5, &tz_style);

    // 右侧鸣潮官方标志（深墨着染）
    if let Some(logo) = wuwa_official_logo()
        && let Ok(resized) = logo.resize_fit(136, 54, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let tinted = tint_opaque_alpha(&resized, Color::from_hex(0x1E2534));
        let lx = (rect.right() - 26.0 - tinted.width() as f32).round() as i32;
        let ly = (cy - tinted.height() as f32 * 0.5).round() as i32;
        canvas.paste(&tinted, lx, ly);
    }
}

/// 将纯白剪影标志按目标色着染，保留原抗锯齿透明通道。
fn tint_opaque_alpha(image: &Image, color: Color) -> Image {
    let (w, h) = (image.width(), image.height());
    let mut rgba = image.to_rgba8();
    for px in rgba.as_chunks_mut::<4>().0 {
        if px[3] > 0 {
            px[0] = color.r;
            px[1] = color.g;
            px[2] = color.b;
        }
    }
    Image::from_rgba8(w, h, rgba).unwrap_or_else(|_| image.clone())
}

/// 双列主视觉区：左 `676×380` 精确 16:9 官方横幅 + 右 `626×380` 本期速览与常驻周期挑战。
fn draw_hero_deck(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &CalendarCardData,
    y: f32,
) {
    // === 左侧 16:9 官方横幅 ===
    let hero_rect = Rect::new(MARGIN_X, y, HERO_LEFT_W, HERO_DECK_H);
    draw_fast_porcelain_card(canvas, hero_rect, 20.0, palette);
    let hw = HERO_LEFT_W as u32;
    let hh = HERO_DECK_H as u32;
    if let Ok(mut cover) = Canvas::transparent(hw, hh) {
        if let Some(img) = &data.hero_image
            && let Ok(fitted) = img.resize_fit(hw, hh, FitMode::Cover, ResizeFilter::Lanczos3)
        {
            cover.paste(&fitted, 0, 0);
        } else {
            let bg = LinearGradient::horizontal(
                0.0,
                hw as f32,
                Color::from_hex(0x2A3244),
                Color::from_hex(0x524228),
            );
            cover.fill_linear_gradient(
                Rect::new(0.0, 0.0, hw as f32, hh as f32),
                Radius::ZERO,
                &bg,
            );
        }
        // 左下轻盈暗幕与版本封面标题胶囊
        let scrim = LinearGradient::vertical(
            hh as f32 - 96.0,
            hh as f32,
            Color::rgba(10, 14, 22, 0),
            Color::rgba(10, 14, 22, 204),
        );
        cover.fill_linear_gradient(
            Rect::new(0.0, hh as f32 - 96.0, hw as f32, 96.0),
            Radius::ZERO,
            &scrim,
        );
        let badge = Rect::new(22.0, hh as f32 - 48.0, 84.0, 28.0);
        let badge_grad = LinearGradient::horizontal(
            badge.x,
            badge.right(),
            Color::from_hex(0xF6D986),
            Color::from_hex(0xD49D30),
        );
        cover.fill_linear_gradient(badge, Radius::uniform(14.0), &badge_grad);
        cover.draw_text_fast(
            fonts,
            "本期聚焦",
            badge.x + badge.width * 0.5,
            badge.y + badge.height * 0.5,
            &TextStyle::new(13.0, Color::from_hex(0x2B1D06))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
        cover.draw_text_fast(
            fonts,
            &data.hero_caption,
            120.0,
            hh as f32 - 34.0,
            &TextStyle::new(20.0, Color::WHITE)
                .weight(FontWeight::Bold)
                .max_width(hw as f32 - 144.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                .anchor(TextAnchor::LeftCenter),
        );
        cover.round_corners(Radius::uniform(20.0));
        canvas.paste(
            &cover.into_image(),
            hero_rect.x.round() as i32,
            hero_rect.y.round() as i32,
        );
    }
    canvas.stroke_rounded_rect(
        hero_rect,
        Radius::uniform(20.0),
        Stroke::new(1.3, Color::rgba(214, 188, 134, 155)),
    );

    // === 右侧 3 段紧凑叠放：速览统计（92px）+ 逆境深塔（142px）+ 冥歌海墟（142px） ===
    let rx = MARGIN_X + HERO_LEFT_W + HERO_GAP_X;
    let stat_h = 92.0;
    let stat_rect = Rect::new(rx, y, HERO_RIGHT_W, stat_h);
    draw_fast_porcelain_card(canvas, stat_rect, 18.0, palette);
    canvas.stroke_rounded_rect(
        stat_rect,
        Radius::uniform(18.0),
        Stroke::new(1.1, Color::rgba(210, 194, 162, 135)),
    );

    let active_events = data
        .timed_events
        .iter()
        .filter(|e| e.phase == TimePhase::Active)
        .count();
    let upcoming_events = data
        .timed_events
        .iter()
        .filter(|e| e.phase == TimePhase::Upcoming)
        .count();
    let stats = [
        (
            data.char_pools.len().to_string(),
            "角色唤取",
            Color::from_hex(0xBA7E12),
        ),
        (
            data.weapon_pools.len().to_string(),
            "武器唤取",
            Color::from_hex(0xC96F1A),
        ),
        (
            active_events.to_string(),
            "进行中",
            Color::from_hex(0x14845B),
        ),
        (
            upcoming_events.to_string(),
            "即将开启",
            Color::from_hex(0x2477B6),
        ),
    ];
    let cell_w = HERO_RIGHT_W / stats.len() as f32;
    for (idx, (num, label, color)) in stats.iter().enumerate() {
        let cx = rx + (idx as f32 + 0.5) * cell_w;
        if idx > 0 {
            let lx = rx + idx as f32 * cell_w;
            canvas.stroke_line(
                Point::new(lx, stat_rect.y + 18.0),
                Point::new(lx, stat_rect.bottom() - 18.0),
                Stroke::new(1.0, Color::rgba(210, 198, 174, 115)),
            );
        }
        canvas.draw_text_fast(
            fonts,
            num,
            cx,
            stat_rect.y + 34.0,
            &TextStyle::new(30.0, *color)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
        canvas.draw_text_fast(
            fonts,
            label,
            cx,
            stat_rect.y + 68.0,
            &TextStyle::new(12.5, Color::from_hex(0x636D7E))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::Center),
        );
    }

    let cycle_h = 142.0;
    for (idx, cycle) in data.cycles.iter().take(2).enumerate() {
        let cy = y + stat_h + 10.0 + idx as f32 * (cycle_h + 10.0);
        draw_cycle_challenge_card(
            canvas,
            fonts,
            palette,
            cycle,
            data.now,
            Rect::new(rx, cy, HERO_RIGHT_W, cycle_h),
        );
    }
}

/// 右侧常驻 28 日周期挑战倒计时卡（逆境深塔 / 冥歌海墟）。
fn draw_cycle_challenge_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    cycle: &CycleChallengeView,
    now: DateTime<Utc>,
    rect: Rect,
) {
    draw_fast_porcelain_card(canvas, rect, 18.0, palette);
    // 左侧色条强调
    let accent_bar = Rect::new(rect.x + 1.0, rect.y + 20.0, 4.5, rect.height - 40.0);
    canvas.fill_rounded_rect(accent_bar, Radius::uniform(2.5), cycle.accent);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(18.0),
        Stroke::new(1.1, cycle.accent.with_opacity(0.32)),
    );

    // 左上官方游戏周期图标方章（逆境深塔蓝晶棱锥 / 冥歌海墟幽蓝海锚）
    let icon_rect = Rect::new(rect.x + 18.0, rect.y + 15.0, 62.0, 62.0);
    let badge_grad = if cycle.is_tower {
        LinearGradient::vertical(
            icon_rect.y,
            icon_rect.bottom(),
            Color::from_hex(0x222A3D),
            Color::from_hex(0x141926),
        )
    } else {
        LinearGradient::vertical(
            icon_rect.y,
            icon_rect.bottom(),
            Color::from_hex(0x1A3052),
            Color::from_hex(0x0E1B30),
        )
    };
    canvas.fill_linear_gradient(icon_rect, Radius::uniform(15.0), &badge_grad);
    canvas.stroke_rounded_rect(
        icon_rect,
        Radius::uniform(15.0),
        Stroke::new(1.2, cycle.accent_light.with_opacity(0.62)),
    );
    let official_icon = if cycle.is_tower {
        calendar_tower_icon()
    } else {
        calendar_shenhai_icon()
    };
    if let Some(icon) = official_icon
        && let Ok(resized) = icon.resize_fit(52, 52, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let ix = (icon_rect.x + (icon_rect.width - resized.width() as f32) * 0.5).round() as i32;
        let iy = (icon_rect.y + (icon_rect.height - resized.height() as f32) * 0.5).round() as i32;
        canvas.paste(&resized, ix, iy);
    }

    // 右上剩余时间读数（≤ 3 天自动警示红）
    let remaining_secs = cycle.end.signed_duration_since(now).num_seconds().max(0);
    let urgent = remaining_secs <= 3 * 86_400;
    let cd_color = if urgent {
        Color::from_hex(0xC93636)
    } else {
        cycle.accent
    };
    let cd_bg = if urgent {
        Color::rgba(235, 72, 72, 26)
    } else {
        cycle.accent.with_opacity(0.12)
    };
    let cd_text = format!("还剩 {}", format_duration_compact(remaining_secs));
    let cd_style = TextStyle::new(16.5, cd_color)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let pill_w = (fonts.measure_fast(&cd_text, &cd_style).width + 24.0).max(124.0);
    let pill = Rect::new(rect.right() - 16.0 - pill_w, rect.y + 15.0, pill_w, 34.0);
    canvas.fill_rounded_rect(pill, Radius::uniform(17.0), cd_bg);
    canvas.stroke_rounded_rect(
        pill,
        Radius::uniform(17.0),
        Stroke::new(1.25, cd_color.with_opacity(0.50)),
    );
    canvas.draw_text_fast(
        fonts,
        &cd_text,
        pill.x + pill.width * 0.5,
        pill.y + pill.height * 0.5,
        &cd_style,
    );

    let text_x = rect.x + 92.0;
    canvas.draw_text_fast(
        fonts,
        &cycle.title,
        text_x,
        rect.y + 33.0,
        &TextStyle::new(21.0, Color::from_hex(0x1B2230))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        &cycle.subtitle,
        text_x,
        rect.y + 61.0,
        &TextStyle::new(12.5, Color::from_hex(0x747E90))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    // 下半起止日期 + 周几重置提示（铺满左右，零空洞）
    canvas.draw_text_fast(
        fonts,
        &format_short_range(cycle.start, cycle.end),
        rect.x + 18.0,
        rect.y + 98.0,
        &TextStyle::new(13.5, Color::from_hex(0x4E5869))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );
    let end_bj = cycle.end.with_timezone(&chrono_tz::Asia::Shanghai);
    canvas.draw_text_fast(
        fonts,
        &format!(
            "{} {} 重置",
            weekday_cn(end_bj.weekday()),
            end_bj.format("%H:%M")
        ),
        rect.right() - 18.0,
        rect.y + 98.0,
        &TextStyle::new(12.5, Color::from_hex(0x7B8596))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::RightCenter),
    );

    // 底部 28 日周期进度轨
    let track = Rect::new(rect.x + 18.0, rect.bottom() - 22.0, rect.width - 36.0, 8.0);
    canvas.fill_rounded_rect(track, Radius::uniform(4.5), Color::rgba(202, 196, 184, 118));
    let progress = range_progress(cycle.start, cycle.end, now);
    if progress > 0.005 {
        let fill_w = (track.width * progress).max(10.0);
        let grad = LinearGradient::horizontal(
            track.x,
            track.x + fill_w,
            if urgent {
                Color::from_hex(0xD94848)
            } else {
                cycle.accent
            },
            if urgent {
                Color::from_hex(0xF69062)
            } else {
                cycle.accent_light
            },
        );
        canvas.fill_linear_gradient(
            Rect::new(track.x, track.y, fill_w, track.height),
            Radius::uniform(4.5),
            &grad,
        );
    }
}

/// 绘制卡池面板顶部通用标题栏（名称 + 起止时间 + 剩余时间胶囊 + 迷你进度条）。
fn draw_pool_panel_header(
    canvas: &mut Canvas,
    fonts: &FontBook,
    title: &str,
    first_pool: &GachaPoolView,
    now: DateTime<Utc>,
    card: Rect,
    header_h: f32,
) {
    let cy = card.y + header_h * 0.5;
    let cx = card.x + 24.0;
    let d = 5.5;
    canvas.fill_polygon(
        &[
            Point::new(cx, cy - d),
            Point::new(cx + d, cy),
            Point::new(cx, cy + d),
            Point::new(cx - d, cy),
        ],
        Color::from_hex(0xC99022),
    );
    let title_style = TextStyle::new(23.0, Color::from_hex(0x1B2230))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, title, card.x + 38.0, cy, &title_style);
    let title_w = fonts.measure_fast(title, &title_style).width;

    if let Some((start, end)) = first_pool.range {
        let range_str = format_short_range(start, end);
        canvas.draw_text_fast(
            fonts,
            &range_str,
            card.x + 56.0 + title_w,
            cy + 0.5,
            &TextStyle::new(15.5, Color::from_hex(0x646E80))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );

        let (label, color, bg) = status_badge_style(first_pool.phase, Some((start, end)), now);
        let badge_style = TextStyle::new(17.0, color)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let bw = (fonts.measure_fast(&label, &badge_style).width + 26.0).max(136.0);
        let brect = Rect::new(card.right() - 20.0 - bw, cy - 17.5, bw, 35.0);
        canvas.fill_rounded_rect(brect, Radius::uniform(17.5), bg);
        canvas.stroke_rounded_rect(
            brect,
            Radius::uniform(17.5),
            Stroke::new(1.3, color.with_opacity(0.50)),
        );
        canvas.draw_text_fast(fonts, &label, brect.x + brect.width * 0.5, cy, &badge_style);

        // 胶囊左侧配一条精巧进度条
        let bar_w = 110.0;
        let bar_x = brect.x - 16.0 - bar_w;
        if bar_x > card.x + 56.0 + title_w + 220.0 {
            let track = Rect::new(bar_x, cy - 3.5, bar_w, 7.0);
            canvas.fill_rounded_rect(track, Radius::uniform(3.5), Color::rgba(202, 196, 184, 120));
            let ratio = range_progress(start, end, now);
            if ratio > 0.005 {
                let fw = (bar_w * ratio).max(7.0);
                canvas.fill_rounded_rect(
                    Rect::new(track.x, track.y, fw, track.height),
                    Radius::uniform(3.5),
                    color,
                );
            }
        }
    }

    canvas.stroke_line(
        Point::new(card.x + 20.0, card.y + header_h),
        Point::new(card.right() - 20.0, card.y + header_h),
        Stroke::new(1.0, Color::rgba(216, 206, 184, 118)),
    );
}

/// 「角色活动唤取」区：左侧完整 `416×568` 官方五星立绘卡 + 右侧去重四星陪跑共鸣者。
fn draw_char_gacha_section(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &CalendarCardData,
    y: f32,
    height: f32,
) {
    let card = Rect::new(MARGIN_X, y, CONTENT_W, height);
    draw_glass_panel(canvas, card, 20.0, palette, true);
    draw_pool_panel_header(
        canvas,
        fonts,
        "角色活动唤取",
        &data.char_pools[0],
        data.now,
        card,
        CHAR_SECTION_HEADER_H,
    );

    let body_y = card.y + CHAR_SECTION_HEADER_H + 14.0;
    if has_shared_four_stars(&data.char_pools) && data.char_pools.len() <= 4 {
        // === 左侧五星共鸣者完整收藏立绘卡（总宽 532px，与下方武器区精确对齐） ===
        let left_x = card.x + 20.0;
        let left_area_w = 532.0;
        let n = data.char_pools.len();
        let gap = 12.0;
        let col_w = ((left_area_w - gap * (n.saturating_sub(1)) as f32) / n as f32).min(176.0);
        let art_h = (col_w * (568.0 / 416.0)).round().min(238.0);
        let art_w = (art_h * (416.0 / 568.0)).round();
        let start_x =
            left_x + (left_area_w - (col_w * n as f32 + gap * (n.saturating_sub(1)) as f32)) * 0.5;

        for (idx, pool) in data.char_pools.iter().enumerate() {
            let x = start_x + idx as f32 * (col_w + gap);
            let card_rect = Rect::new(x, body_y, col_w, art_h + 50.0);
            canvas.fill_rounded_rect(card_rect, Radius::uniform(16.0), Color::from_hex(0xFBF8F1));
            canvas.stroke_rounded_rect(
                card_rect,
                Radius::uniform(16.0),
                Stroke::new(1.5, Color::rgba(214, 174, 86, 185)),
            );

            // 完整展示官方 `416×568` 立绘卡（底部元素图标与五星完全无遮挡！）
            let art_x = x + (col_w - art_w) * 0.5;
            let aw = art_w.round() as u32;
            let ah = art_h.round() as u32;
            if let Ok(mut art_canvas) = Canvas::transparent(aw, ah) {
                if let Some(img) = pool.five_star.as_ref().and_then(|i| i.image.as_ref())
                    && let Ok(fitted) =
                        img.resize_fit(aw, ah, FitMode::Cover, ResizeFilter::Lanczos3)
                {
                    art_canvas.paste(&fitted, 0, 0);
                } else {
                    art_canvas.fill_rect(
                        Rect::new(0.0, 0.0, aw as f32, ah as f32),
                        Color::from_hex(0x3B3324),
                    );
                }
                art_canvas.round_corners(Radius::new(15.0, 15.0, 0.0, 0.0));
                canvas.paste(
                    &art_canvas.into_image(),
                    art_x.round() as i32,
                    body_y.round() as i32,
                );
            }

            // 下方铭牌区：角色名 + 卡池名
            let char_name = pool
                .five_star
                .as_ref()
                .map(|i| i.name.as_str())
                .unwrap_or(&pool.pool_name);
            canvas.draw_text_fast(
                fonts,
                char_name,
                x + col_w * 0.5,
                body_y + art_h + 18.0,
                &TextStyle::new(18.0, Color::from_hex(0x1B2230))
                    .weight(FontWeight::Bold)
                    .max_width(col_w - 16.0)
                    .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                    .anchor(TextAnchor::Center),
            );
            canvas.draw_text_fast(
                fonts,
                &pool.pool_name,
                x + col_w * 0.5,
                body_y + art_h + 38.0,
                &TextStyle::new(11.5, Color::from_hex(0x9A7222))
                    .weight(FontWeight::Medium)
                    .max_width(col_w - 16.0)
                    .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                    .anchor(TextAnchor::Center),
            );
        }

        // 中部垂直金丝分隔线
        let div_x = card.x + 572.0;
        canvas.stroke_line(
            Point::new(div_x, body_y + 6.0),
            Point::new(div_x, card.bottom() - 20.0),
            Stroke::new(1.0, Color::rgba(212, 198, 168, 128)),
        );

        // === 右侧共用四星陪跑共鸣者（总宽 528px） ===
        let right_x = card.x + 592.0;
        let right_w = card.right() - 20.0 - right_x;
        let header_cy = body_y + 14.0;
        canvas.draw_text_fast(
            fonts,
            "本期陪跑四星共鸣者",
            right_x,
            header_cy,
            &TextStyle::new(15.5, Color::from_hex(0x2B3344))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        let tag = Rect::new(right_x + 150.0, header_cy - 11.0, 86.0, 22.0);
        canvas.fill_rounded_rect(tag, Radius::uniform(11.0), Color::rgba(146, 92, 206, 26));
        canvas.stroke_rounded_rect(
            tag,
            Radius::uniform(11.0),
            Stroke::new(1.0, Color::rgba(146, 92, 206, 96)),
        );
        canvas.draw_text_fast(
            fonts,
            "4★ 概率提升",
            tag.x + tag.width * 0.5,
            header_cy,
            &TextStyle::new(11.0, Color::from_hex(0x7B42BA))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );

        let four_stars = &data.char_pools[0].four_stars;
        let f_count = four_stars.len().max(1);
        let f_gap = 12.0;
        let f_w = (right_w - f_gap * (f_count.saturating_sub(1)) as f32) / f_count as f32;
        let f_y = body_y + 36.0;
        let f_h = 216.0;
        for (idx, item) in four_stars.iter().enumerate() {
            let fx = right_x + idx as f32 * (f_w + f_gap);
            let frect = Rect::new(fx, f_y, f_w, f_h);
            canvas.fill_rounded_rect(frect, Radius::uniform(15.0), Color::from_hex(0xFAF7FD));
            canvas.stroke_rounded_rect(
                frect,
                Radius::uniform(15.0),
                Stroke::new(1.2, Color::rgba(154, 108, 206, 95)),
            );

            let pic_s = (f_w - 20.0).min(140.0).round() as u32;
            let px = fx + (f_w - pic_s as f32) * 0.5;
            let py = f_y + 12.0;
            if let Ok(mut pc) = Canvas::transparent(pic_s, pic_s) {
                if let Some(img) = &item.image
                    && let Ok(fitted) =
                        img.resize_fit(pic_s, pic_s, FitMode::Cover, ResizeFilter::Lanczos3)
                {
                    pc.paste(&fitted, 0, 0);
                } else {
                    pc.fill_rect(
                        Rect::new(0.0, 0.0, pic_s as f32, pic_s as f32),
                        Color::from_hex(0x3D324D),
                    );
                }
                pc.round_corners(Radius::uniform(13.0));
                canvas.paste(&pc.into_image(), px.round() as i32, py.round() as i32);
            }
            canvas.stroke_rounded_rect(
                Rect::new(px, py, pic_s as f32, pic_s as f32),
                Radius::uniform(13.0),
                Stroke::new(1.0, Color::rgba(146, 96, 204, 110)),
            );

            canvas.draw_text_fast(
                fonts,
                &item.name,
                fx + f_w * 0.5,
                f_y + 174.0,
                &TextStyle::new(16.5, Color::from_hex(0x1E2534))
                    .weight(FontWeight::Bold)
                    .max_width(f_w - 14.0)
                    .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                    .anchor(TextAnchor::Center),
            );
            canvas.draw_text_fast(
                fonts,
                "四星共鸣者",
                fx + f_w * 0.5,
                f_y + 195.0,
                &TextStyle::new(11.0, Color::from_hex(0x8255B8))
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::Center),
            );
        }

        // 底部共用说明条
        let note_rect = Rect::new(right_x, f_y + f_h + 10.0, right_w, 26.0);
        canvas.fill_rounded_rect(
            note_rect,
            Radius::uniform(8.0),
            Color::rgba(146, 92, 206, 16),
        );
        canvas.draw_text_fast(
            fonts,
            &format!(
                "以上 {} 位四星角色由本期全部 {} 个角色活动唤取池共享概率提升",
                four_stars.len(),
                data.char_pools.len()
            ),
            note_rect.x + note_rect.width * 0.5,
            note_rect.y + note_rect.height * 0.5,
            &TextStyle::new(11.5, Color::from_hex(0x6E5394))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
    } else {
        // 兜底：各卡池四星阵容不同时逐行展示
        for (idx, pool) in data.char_pools.iter().enumerate() {
            let ry = body_y + idx as f32 * CHAR_PER_POOL_ROW_H;
            draw_fallback_pool_row(
                canvas,
                fonts,
                pool,
                Rect::new(
                    card.x + 22.0,
                    ry,
                    card.width - 44.0,
                    CHAR_PER_POOL_ROW_H - 12.0,
                ),
            );
        }
    }
}

/// 「武器活动唤取」区：左侧五星专武大特写陈列卡（与上方五星角色精确同宽对齐）+ 右侧共用四星武器。
fn draw_weapon_gacha_section(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &CalendarCardData,
    y: f32,
    height: f32,
) {
    let card = Rect::new(MARGIN_X, y, CONTENT_W, height);
    draw_glass_panel(canvas, card, 20.0, palette, false);
    draw_pool_panel_header(
        canvas,
        fonts,
        "武器活动唤取",
        &data.weapon_pools[0],
        data.now,
        card,
        WEAPON_SECTION_HEADER_H,
    );

    let body_y = card.y + WEAPON_SECTION_HEADER_H + 14.0;
    if has_shared_four_stars(&data.weapon_pools) && data.weapon_pools.len() <= 4 {
        let left_x = card.x + 20.0;
        let left_area_w = 532.0;
        let n = data.weapon_pools.len();
        let gap = 12.0;
        let col_w = ((left_area_w - gap * (n.saturating_sub(1)) as f32) / n as f32).min(176.0);
        let stage_h = 176.0;
        let name_h = 58.0;
        let card_h = stage_h + name_h;
        let start_x =
            left_x + (left_area_w - (col_w * n as f32 + gap * (n.saturating_sub(1)) as f32)) * 0.5;

        for (idx, pool) in data.weapon_pools.iter().enumerate() {
            let x = start_x + idx as f32 * (col_w + gap);
            let rect = Rect::new(x, body_y, col_w, card_h);
            canvas.fill_rounded_rect(rect, Radius::uniform(16.0), Color::from_hex(0xFBF8F1));
            canvas.stroke_rounded_rect(
                rect,
                Radius::uniform(16.0),
                Stroke::new(1.5, Color::rgba(214, 174, 86, 185)),
            );

            draw_weapon_showcase_stage(
                canvas,
                fonts,
                pool.five_star.as_ref(),
                Rect::new(x, body_y, col_w, stage_h),
                true,
            );

            let wname = pool
                .five_star
                .as_ref()
                .map(|i| i.name.as_str())
                .unwrap_or(&pool.pool_name);
            let subtitle = match pool
                .five_star
                .as_ref()
                .and_then(|i| i.weapon_type.as_deref())
            {
                Some(kind) => format!("限定五星 · {kind}"),
                None => "限定五星专武".to_owned(),
            };
            canvas.draw_text_fast(
                fonts,
                wname,
                x + col_w * 0.5,
                body_y + stage_h + 22.0,
                &TextStyle::new(18.0, Color::from_hex(0x1B2230))
                    .weight(FontWeight::Bold)
                    .max_width(col_w - 16.0)
                    .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                    .anchor(TextAnchor::Center),
            );
            canvas.draw_text_fast(
                fonts,
                &subtitle,
                x + col_w * 0.5,
                body_y + stage_h + 44.0,
                &TextStyle::new(11.5, Color::from_hex(0x9A7222))
                    .weight(FontWeight::Medium)
                    .max_width(col_w - 16.0)
                    .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                    .anchor(TextAnchor::Center),
            );
        }

        // 与上方角色区严格对齐的垂直分隔线
        let div_x = card.x + 572.0;
        canvas.stroke_line(
            Point::new(div_x, body_y + 6.0),
            Point::new(div_x, card.bottom() - 20.0),
            Stroke::new(1.0, Color::rgba(212, 198, 168, 128)),
        );

        // === 右侧共用四星陪跑武器（与左侧 234px 底部严格齐平） ===
        let right_x = card.x + 592.0;
        let right_w = card.right() - 20.0 - right_x;
        let header_cy = body_y + 13.0;
        canvas.draw_text_fast(
            fonts,
            "本期陪跑四星武器",
            right_x,
            header_cy,
            &TextStyle::new(15.5, Color::from_hex(0x2B3344))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        let tag = Rect::new(right_x + 136.0, header_cy - 11.0, 86.0, 22.0);
        canvas.fill_rounded_rect(tag, Radius::uniform(11.0), Color::rgba(146, 92, 206, 26));
        canvas.stroke_rounded_rect(
            tag,
            Radius::uniform(11.0),
            Stroke::new(1.0, Color::rgba(146, 92, 206, 96)),
        );
        canvas.draw_text_fast(
            fonts,
            "4★ 概率提升",
            tag.x + tag.width * 0.5,
            header_cy,
            &TextStyle::new(11.0, Color::from_hex(0x7B42BA))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );

        let four_stars = &data.weapon_pools[0].four_stars;
        let f_count = four_stars.len().max(1);
        let f_gap = 12.0;
        let f_w = (right_w - f_gap * (f_count.saturating_sub(1)) as f32) / f_count as f32;
        let f_y = body_y + 32.0;
        let f_stage_h = 122.0;
        let f_h = 168.0;
        for (idx, item) in four_stars.iter().enumerate() {
            let fx = right_x + idx as f32 * (f_w + f_gap);
            let frect = Rect::new(fx, f_y, f_w, f_h);
            canvas.fill_rounded_rect(frect, Radius::uniform(16.0), Color::from_hex(0xFAF7FD));
            canvas.stroke_rounded_rect(
                frect,
                Radius::uniform(16.0),
                Stroke::new(1.2, Color::rgba(154, 108, 206, 95)),
            );

            draw_weapon_showcase_stage(
                canvas,
                fonts,
                Some(item),
                Rect::new(fx, f_y, f_w, f_stage_h),
                false,
            );

            let sub = match item.weapon_type.as_deref() {
                Some(kind) => format!("四星 · {kind}"),
                None => "四星武器".to_owned(),
            };
            canvas.draw_text_fast(
                fonts,
                &item.name,
                fx + f_w * 0.5,
                f_y + f_stage_h + 19.0,
                &TextStyle::new(16.5, Color::from_hex(0x1E2534))
                    .weight(FontWeight::Bold)
                    .max_width(f_w - 16.0)
                    .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                    .anchor(TextAnchor::Center),
            );
            canvas.draw_text_fast(
                fonts,
                &sub,
                fx + f_w * 0.5,
                f_y + f_stage_h + 39.0,
                &TextStyle::new(11.5, Color::from_hex(0x8255B8))
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::Center),
            );
        }

        let note_rect = Rect::new(right_x, f_y + f_h + 10.0, right_w, 26.0);
        canvas.fill_rounded_rect(
            note_rect,
            Radius::uniform(8.0),
            Color::rgba(146, 92, 206, 16),
        );
        canvas.draw_text_fast(
            fonts,
            &format!(
                "以上 {} 把四星武器由本期全部 {} 个武器活动唤取池共享概率提升",
                four_stars.len(),
                data.weapon_pools.len()
            ),
            note_rect.x + note_rect.width * 0.5,
            note_rect.y + note_rect.height * 0.5,
            &TextStyle::new(11.5, Color::from_hex(0x6E5394))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
    } else {
        for (idx, pool) in data.weapon_pools.iter().enumerate() {
            let ry = body_y + idx as f32 * WEAPON_PER_POOL_ROW_H;
            draw_fallback_pool_row(
                canvas,
                fonts,
                pool,
                Rect::new(
                    card.x + 22.0,
                    ry,
                    card.width - 44.0,
                    WEAPON_PER_POOL_ROW_H - 12.0,
                ),
            );
        }
    }
}

/// 绘制武器大特写陈列舞台（黑金/暗紫柔光展台 + 256×256 高清透明武器原图 + 顶部徽章 + 底部星辉）。
fn draw_weapon_showcase_stage(
    canvas: &mut Canvas,
    fonts: &FontBook,
    item: Option<&GachaItemView>,
    rect: Rect,
    is_five_star: bool,
) {
    let w = rect.width.round() as u32;
    let h = rect.height.round() as u32;
    let Ok(mut stage) = Canvas::transparent(w, h) else {
        return;
    };

    let (bg_top, bg_bot, glow, bar_l, bar_r, star_color) = if is_five_star {
        (
            Color::from_hex(0x181512),
            Color::from_hex(0x4A3718),
            Color::rgba(244, 204, 114, 48),
            Color::from_hex(0xD8A236),
            Color::from_hex(0xFBE49C),
            Color::from_hex(0xFAE29A),
        )
    } else {
        (
            Color::from_hex(0x1A1726),
            Color::from_hex(0x3D2D59),
            Color::rgba(196, 154, 246, 44),
            Color::from_hex(0x9660D6),
            Color::from_hex(0xD5B2FF),
            Color::from_hex(0xDEC2FF),
        )
    };

    let full = Rect::new(0.0, 0.0, w as f32, h as f32);
    let bg = LinearGradient::vertical(0.0, h as f32, bg_top, bg_bot);
    stage.fill_linear_gradient(full, Radius::ZERO, &bg);

    // 展台中央柔光聚光晕与细环，烘托武器立体层次
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.52;
    let base_r = (w.min(h) as f32) * 0.44;
    for (scale, opacity) in [(1.0_f32, 0.28_f32), (0.72, 0.45), (0.44, 0.65)] {
        stage.fill_circle(cx, cy, base_r * scale, glow.with_opacity(opacity));
    }
    stage.stroke_circle(
        cx,
        cy,
        base_r * 0.86,
        Stroke::new(1.0, star_color.with_opacity(0.18)),
    );

    if let Some(view) = item
        && let Some(img) = &view.image
    {
        if view.is_transparent_cutout {
            // 高清透明底武器特写：留极小呼吸边距以最大化武器主体张力
            let pad = if is_five_star { 10u32 } else { 8u32 };
            let max_w = w.saturating_sub(pad * 2).max(32);
            let max_h = h.saturating_sub(pad * 2).max(32);
            if let Ok(fitted) =
                img.resize_fit(max_w, max_h, FitMode::Contain, ResizeFilter::Lanczos3)
            {
                let px = ((w as f32 - fitted.width() as f32) * 0.5).round() as i32;
                let py = ((h as f32 - fitted.height() as f32) * 0.5).round() as i32;
                stage.paste(&fitted, px, py);
            }
        } else if let Ok(fitted) = img.resize_fit(w, h, FitMode::Cover, ResizeFilter::Lanczos3) {
            stage.paste(&fitted, 0, 0);
        }
    }

    // 底部轻暗幕，保证星辉点缀清晰可读
    let scrim_h = if is_five_star { 38.0 } else { 28.0 };
    let scrim = LinearGradient::vertical(
        h as f32 - scrim_h,
        h as f32,
        Color::rgba(14, 12, 10, 0),
        Color::rgba(14, 12, 10, 145),
    );
    stage.fill_linear_gradient(
        Rect::new(0.0, h as f32 - scrim_h, w as f32, scrim_h),
        Radius::ZERO,
        &scrim,
    );

    // 五星卡片左上浮标「5★ 专武」
    if is_five_star {
        let badge = Rect::new(10.0, 10.0, 58.0, 21.0);
        stage.fill_rounded_rect(badge, Radius::uniform(10.5), Color::rgba(18, 14, 10, 178));
        stage.stroke_rounded_rect(
            badge,
            Radius::uniform(10.5),
            Stroke::new(0.9, Color::rgba(244, 210, 122, 165)),
        );
        stage.draw_text_fast(
            fonts,
            "5★ 专武",
            badge.x + badge.width * 0.5,
            badge.y + badge.height * 0.5,
            &TextStyle::new(10.5, Color::from_hex(0xFCE49C))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }

    // 底部星辉菱钻（五星 5 颗 / 四星 4 颗，呼应上方角色卡底部星级视觉）
    let star_count = if is_five_star { 5 } else { 4 };
    let star_step = if is_five_star { 14.0 } else { 12.0 };
    let star_r = if is_five_star { 4.8 } else { 4.0 };
    let stars_w = (star_count as f32 - 1.0) * star_step;
    let sx0 = (w as f32 - stars_w) * 0.5;
    let sy = h as f32 - 13.0;
    for i in 0..star_count {
        draw_four_point_star(
            &mut stage,
            sx0 + i as f32 * star_step,
            sy,
            star_r,
            star_color,
        );
    }

    // 底边 3px 金属流光压条
    let bar_h = if is_five_star { 3.2 } else { 2.6 };
    let bar_grad = LinearGradient::horizontal(0.0, w as f32, bar_l, bar_r);
    stage.fill_linear_gradient(
        Rect::new(0.0, h as f32 - bar_h, w as f32, bar_h),
        Radius::ZERO,
        &bar_grad,
    );

    stage.round_corners(Radius::new(15.0, 15.0, 0.0, 0.0));
    canvas.paste(
        &stage.into_image(),
        rect.x.round() as i32,
        rect.y.round() as i32,
    );
}

/// 绘制精巧四角星芒（用于武器展台底部星级装饰）。
fn draw_four_point_star(canvas: &mut Canvas, cx: f32, cy: f32, r: f32, color: Color) {
    let ir = r * 0.34;
    canvas.fill_polygon(
        &[
            Point::new(cx, cy - r),
            Point::new(cx + ir, cy - ir),
            Point::new(cx + r, cy),
            Point::new(cx + ir, cy + ir),
            Point::new(cx, cy + r),
            Point::new(cx - ir, cy + ir),
            Point::new(cx - r, cy),
            Point::new(cx - ir, cy - ir),
        ],
        color,
    );
}

/// 兜底：各卡池四星陪跑不同时的单行展示。
fn draw_fallback_pool_row(canvas: &mut Canvas, fonts: &FontBook, pool: &GachaPoolView, rect: Rect) {
    canvas.fill_rounded_rect(rect, Radius::uniform(14.0), Color::from_hex(0xFAF8F3));
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(14.0),
        Stroke::new(1.0, Color::rgba(212, 198, 170, 128)),
    );
    let mut x = rect.x + 14.0;
    let img_s = (rect.height - 20.0).min(86.0);
    let iy = rect.y + (rect.height - img_s) * 0.5;
    if let Some(five) = &pool.five_star {
        draw_rounded_square_art(
            canvas,
            five.image.as_ref(),
            Rect::new(x, iy, img_s, img_s),
            12.0,
            Color::from_hex(0x3B3222),
            Color::from_hex(0xD5A235),
        );
        canvas.draw_text_fast(
            fonts,
            &five.name,
            x + img_s + 12.0,
            rect.y + rect.height * 0.40,
            &TextStyle::new(18.0, Color::from_hex(0x1B2230))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        canvas.draw_text_fast(
            fonts,
            &pool.pool_name,
            x + img_s + 12.0,
            rect.y + rect.height * 0.68,
            &TextStyle::new(12.5, Color::from_hex(0x9A7222))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );
        x += img_s + 220.0;
    }
    for four in &pool.four_stars {
        if x + 170.0 > rect.right() {
            break;
        }
        let fs = (img_s * 0.78).round();
        let fy = rect.y + (rect.height - fs) * 0.5;
        draw_rounded_square_art(
            canvas,
            four.image.as_ref(),
            Rect::new(x, fy, fs, fs),
            10.0,
            Color::from_hex(0x3D324D),
            Color::rgba(154, 108, 206, 130),
        );
        canvas.draw_text_fast(
            fonts,
            &four.name,
            x + fs + 10.0,
            rect.y + rect.height * 0.5,
            &TextStyle::new(14.5, Color::from_hex(0x2A3242))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );
        x += fs + 108.0;
    }
}

/// 分节标题行（菱形色标 + 中文主标题 + 统计胶囊 + 渐隐香槟金分割线）。
fn draw_section_heading(
    canvas: &mut Canvas,
    fonts: &FontBook,
    y: f32,
    title: &str,
    meta: &str,
    accent: Color,
) {
    let cy = y + 17.0;
    let cx = MARGIN_X + 8.0;
    let d = 6.0;
    canvas.fill_polygon(
        &[
            Point::new(cx, cy - d),
            Point::new(cx + d, cy),
            Point::new(cx, cy + d),
            Point::new(cx - d, cy),
        ],
        accent,
    );
    let title_style = TextStyle::new(23.0, Color::from_hex(0x1B2230))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, title, MARGIN_X + 24.0, cy, &title_style);
    let title_w = fonts.measure_fast(title, &title_style).width;

    let meta_style = TextStyle::new(14.0, accent)
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::Center);
    let mw = fonts.measure_fast(meta, &meta_style).width + 24.0;
    let mrect = Rect::new(MARGIN_X + 38.0 + title_w, cy - 13.5, mw, 27.0);
    canvas.fill_rounded_rect(mrect, Radius::uniform(13.5), accent.with_opacity(0.12));
    canvas.draw_text_fast(fonts, meta, mrect.x + mrect.width * 0.5, cy, &meta_style);

    let line_x0 = mrect.right() + 14.0;
    let line_x1 = MARGIN_X + CONTENT_W;
    if line_x0 + 24.0 < line_x1 {
        let grad = LinearGradient::horizontal(
            line_x0,
            line_x1,
            Color::rgba(206, 186, 146, 130),
            Color::rgba(206, 186, 146, 18),
        );
        canvas.fill_linear_gradient(
            Rect::new(line_x0, cy - 0.6, line_x1 - line_x0, 1.2),
            Radius::ZERO,
            &grad,
        );
    }
}

/// 将任意 UTC 时间按北京时间向下取整到当日 00:00（供甘特时间轴对齐日界线）。
fn floor_beijing_day(dt: DateTime<Utc>) -> DateTime<Utc> {
    let bj = dt.with_timezone(&chrono_tz::Asia::Shanghai);
    chrono_tz::Asia::Shanghai
        .with_ymd_and_hms(bj.year(), bj.month(), bj.day(), 0, 0, 0)
        .single()
        .map(|v| v.with_timezone(&Utc))
        .unwrap_or(dt)
}

/// 将任意 UTC 时间按北京时间向上取整到次日 00:00（若恰为 00:00 则保持不变）。
fn ceil_beijing_day(dt: DateTime<Utc>) -> DateTime<Utc> {
    let floored = floor_beijing_day(dt);
    if floored < dt {
        floored + Duration::days(1)
    } else {
        floored
    }
}

/// 「版本限时活动 · 甘特时间轴」（一活动一行：左官图+名称时间，中共享真实比例日历轴+今日金线，右倒计时+周几提示）。
fn draw_version_timeline_section(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &CalendarCardData,
    y: f32,
    height: f32,
) {
    let card = Rect::new(MARGIN_X, y, CONTENT_W, height);
    draw_glass_panel(canvas, card, 20.0, palette, true);

    // === 1. 顶部面板标题栏（大字号标题 + 统计胶囊 + 右侧图例） ===
    let header_cy = card.y + TIMELINE_HEADER_H * 0.5;
    let cx = card.x + 24.0;
    let d = 6.2;
    canvas.fill_polygon(
        &[
            Point::new(cx, header_cy - d),
            Point::new(cx + d, header_cy),
            Point::new(cx, header_cy + d),
            Point::new(cx - d, header_cy),
        ],
        Color::from_hex(0xC99022),
    );
    let title = "版本活动日程时间轴";
    let title_style = TextStyle::new(24.0, Color::from_hex(0x1B2230))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, title, card.x + 40.0, header_cy, &title_style);
    let title_w = fonts.measure_fast(title, &title_style).width;

    let active_cnt = data
        .timed_events
        .iter()
        .filter(|e| e.phase == TimePhase::Active)
        .count();
    let upcoming_cnt = data
        .timed_events
        .iter()
        .filter(|e| e.phase == TimePhase::Upcoming)
        .count();
    let meta = format!("进行中 {active_cnt} · 即将开启 {upcoming_cnt}");
    let meta_style = TextStyle::new(14.5, Color::from_hex(0x9A6B12))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let meta_w = fonts.measure_fast(&meta, &meta_style).width + 26.0;
    let meta_rect = Rect::new(card.x + 56.0 + title_w, header_cy - 14.0, meta_w, 28.0);
    canvas.fill_rounded_rect(
        meta_rect,
        Radius::uniform(14.0),
        Color::rgba(214, 168, 66, 30),
    );
    canvas.draw_text_fast(
        fonts,
        &meta,
        meta_rect.x + meta_rect.width * 0.5,
        header_cy,
        &meta_style,
    );

    // 右侧状态图例（进行中 / 即将开启 / 临期警示 / 今日线）
    let legends = [
        ("今日", Color::from_hex(0xD4941A)),
        ("临期(≤3天)", Color::from_hex(0xD63F3F)),
        ("即将开启", Color::from_hex(0x2D7EC4)),
        ("进行中", Color::from_hex(0x168F62)),
    ];
    let mut lx = card.right() - 22.0;
    let legend_style = TextStyle::new(14.0, Color::from_hex(0x525C6E))
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::RightCenter);
    for (label, color) in legends {
        let lw = fonts.measure_fast(label, &legend_style).width;
        canvas.draw_text_fast(fonts, label, lx, header_cy, &legend_style);
        let dot_x = lx - lw - 11.0;
        canvas.fill_circle(dot_x, header_cy, 5.2, color);
        lx = dot_x - 20.0;
    }

    let ruler_y = card.y + TIMELINE_HEADER_H;
    canvas.stroke_line(
        Point::new(card.x + 20.0, ruler_y),
        Point::new(card.right() - 20.0, ruler_y),
        Stroke::new(1.0, Color::rgba(216, 206, 184, 128)),
    );

    // === 2. 计算共享版本时间轴范围（对齐北京时间日界线） ===
    let min_start = data
        .timed_events
        .iter()
        .filter_map(|e| e.range.map(|(s, _)| s))
        .min()
        .unwrap_or(data.now);
    let max_end = data
        .timed_events
        .iter()
        .filter_map(|e| e.range.map(|(_, e)| e))
        .max()
        .unwrap_or_else(|| data.now + Duration::days(14));
    let axis_start = floor_beijing_day(min_start.min(data.now - Duration::days(1)));
    let axis_end = ceil_beijing_day(max_end.max(data.now + Duration::days(3)));
    let total_secs = axis_end
        .signed_duration_since(axis_start)
        .num_seconds()
        .max(86_400) as f64;
    let total_days = (total_secs / 86_400.0).round().max(1.0) as i64;

    // 三列精确坐标（1140 版心：左 338 + 中时间轴 540 + 右状态栏 226，倒计时清晰醒目）
    let info_x = card.x + 18.0;
    let tl_x = card.x + 356.0;
    let tl_w = 540.0;
    let tl_right = tl_x + tl_w;
    let status_right = card.right() - 18.0;

    let map_x = |dt: DateTime<Utc>| -> f32 {
        let secs = dt.signed_duration_since(axis_start).num_seconds() as f64;
        let ratio = (secs / total_secs).clamp(0.0, 1.0) as f32;
        tl_x + tl_w * ratio
    };
    let now_x = map_x(data.now);

    let rows_top = ruler_y + TIMELINE_RULER_H;
    let rows_bot = rows_top + data.timed_events.len() as f32 * TIMELINE_ROW_H;

    // 预先测算「今日」胶囊占位，供日期刻度做精确避让，绝不重叠
    let now_bj = data.now.with_timezone(&chrono_tz::Asia::Shanghai);
    let now_label = format!("今日 {}", now_bj.format("%m.%d"));
    let now_style = TextStyle::new(16.5, Color::WHITE)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let now_pill_w = fonts.measure_fast(&now_label, &now_style).width + 24.0;
    let now_pill_x = (now_x - now_pill_w * 0.5).clamp(tl_x, tl_right - now_pill_w);
    let now_pill = Rect::new(now_pill_x, ruler_y + 10.0, now_pill_w, 34.0);

    // 标尺区轻象牙底带
    canvas.fill_rect(
        Rect::new(
            card.x + 1.0,
            ruler_y + 1.0,
            card.width - 2.0,
            TIMELINE_RULER_H - 1.0,
        ),
        Color::rgba(242, 237, 226, 125),
    );
    canvas.draw_text_fast(
        fonts,
        "活动名称与起止时间",
        info_x,
        ruler_y + TIMELINE_RULER_H * 0.5,
        &TextStyle::new(16.5, Color::from_hex(0x5B6578))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        "状态与倒计时",
        status_right,
        ruler_y + TIMELINE_RULER_H * 0.5,
        &TextStyle::new(16.5, Color::from_hex(0x5B6578))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter),
    );

    // 交替斑马行底色，让眼睛横向扫读 1320px 毫不串行
    for idx in 0..data.timed_events.len() {
        let ry = rows_top + idx as f32 * TIMELINE_ROW_H;
        if idx % 2 == 1 {
            canvas.fill_rect(
                Rect::new(card.x + 1.0, ry, card.width - 2.0, TIMELINE_ROW_H),
                Color::rgba(244, 240, 232, 95),
            );
        }
        if idx > 0 {
            canvas.stroke_line(
                Point::new(card.x + 20.0, ry),
                Point::new(card.right() - 20.0, ry),
                Stroke::new(0.85, Color::rgba(218, 210, 194, 110)),
            );
        }
    }

    // 标尺底线
    canvas.stroke_line(
        Point::new(card.x + 20.0, rows_top),
        Point::new(card.right() - 20.0, rows_top),
        Stroke::new(1.0, Color::rgba(210, 198, 174, 150)),
    );

    // 「已过去」区域（今日线左侧）轻暖灰遮罩，突出今日及未来
    if now_x > tl_x + 2.0 {
        canvas.fill_rect(
            Rect::new(tl_x, rows_top, now_x - tl_x, rows_bot - rows_top),
            Color::rgba(176, 168, 152, 22),
        );
    }

    // 垂直日期刻度网格线（每 7 天或自适应步长，始终包含首尾日界）
    let step_days = if total_days <= 14 {
        2
    } else if total_days <= 28 {
        4
    } else if total_days <= 56 {
        7
    } else {
        14
    };
    let mut tick_days = Vec::new();
    let mut d_off = 0i64;
    while d_off < total_days {
        tick_days.push(d_off);
        d_off += step_days;
    }
    if tick_days
        .last()
        .is_some_and(|&last| total_days - last < step_days / 2)
    {
        tick_days.pop();
    }
    tick_days.push(total_days);

    let mut last_label_right = f32::NEG_INFINITY;
    for off in tick_days {
        let tick_dt = axis_start + Duration::days(off);
        let tx = map_x(tick_dt);
        canvas.stroke_line(
            Point::new(tx, rows_top),
            Point::new(tx, rows_bot),
            Stroke::new(0.9, Color::rgba(196, 186, 166, 82)),
        );
        let bj = tick_dt.with_timezone(&chrono_tz::Asia::Shanghai);
        let tick_text = bj.format("%m.%d").to_string();
        let anchor = if off == 0 {
            TextAnchor::LeftCenter
        } else if off == total_days {
            TextAnchor::RightCenter
        } else {
            TextAnchor::Center
        };
        let tick_style = TextStyle::new(18.5, Color::from_hex(0x555F73))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(anchor);
        let tw = fonts.measure_fast(&tick_text, &tick_style).width;
        let (t_left, t_right) = match anchor {
            TextAnchor::LeftCenter => (tx, tx + tw),
            TextAnchor::RightCenter => (tx - tw, tx),
            _ => (tx - tw * 0.5, tx + tw * 0.5),
        };
        let overlaps_now = t_right + 12.0 > now_pill.x && t_left - 12.0 < now_pill.right();
        let overlaps_prev = t_left < last_label_right + 14.0;
        if !overlaps_now && !overlaps_prev {
            canvas.stroke_line(
                Point::new(tx, rows_top - 7.0),
                Point::new(tx, rows_top),
                Stroke::new(1.3, Color::rgba(176, 164, 142, 185)),
            );
            canvas.draw_text_fast(
                fonts,
                &tick_text,
                tx,
                ruler_y + TIMELINE_RULER_H * 0.48,
                &tick_style,
            );
            last_label_right = t_right;
        }
    }

    // === 3. 逐行绘制单行活动日程与甘特条 ===
    for (idx, ev) in data.timed_events.iter().enumerate() {
        let ry = rows_top + idx as f32 * TIMELINE_ROW_H;
        let row_cy = ry + TIMELINE_ROW_H * 0.5;

        // 3.1 左侧大号官图 + 粗体标题 + 清晰起止时间
        let icon_rect = Rect::new(info_x, row_cy - 31.0, 62.0, 62.0);
        draw_rounded_square_art(
            canvas,
            ev.image.as_ref(),
            icon_rect,
            14.0,
            Color::from_hex(0x2B3344),
            Color::rgba(206, 192, 162, 150),
        );

        let text_x = info_x + 74.0;
        let text_max_w = (tl_x - 14.0 - text_x).max(160.0);
        canvas.draw_text_fast(
            fonts,
            &ev.title,
            text_x,
            ry + 30.0,
            &TextStyle::new(19.5, Color::from_hex(0x1B2230))
                .weight(FontWeight::Bold)
                .max_width(text_max_w)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                .anchor(TextAnchor::LeftCenter),
        );
        if let Some((start, end)) = ev.range {
            canvas.draw_text_fast(
                fonts,
                &format_short_range(start, end),
                text_x,
                ry + 59.0,
                &TextStyle::new(14.0, Color::from_hex(0x616B7D))
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::SemiBold)
                    .anchor(TextAnchor::LeftCenter),
            );
        }

        // 3.2 中间共享时间轴：加粗底轨 + 真实比例大甘特条 + 清晰短日期
        let bar_h = 34.0;
        let bar_y = row_cy - bar_h * 0.5;
        let bar_r = bar_h * 0.5;
        canvas.fill_rounded_rect(
            Rect::new(tl_x, bar_y, tl_w, bar_h),
            Radius::uniform(bar_r),
            Color::rgba(208, 202, 188, 60),
        );

        if let Some((start, end)) = ev.range {
            let x0 = map_x(start);
            let x1 = map_x(end).max(x0 + 22.0).min(tl_right);
            let bw = (x1 - x0).max(22.0);
            let is_urgent = ev.phase == TimePhase::Active
                && end.signed_duration_since(data.now).num_seconds() <= 3 * 86_400;
            let is_matrix = ev.title.contains("矩阵");

            let (c_left, c_right, text_accent) = match ev.phase {
                TimePhase::Active if is_urgent => (
                    Color::from_hex(0xD63F3F),
                    Color::from_hex(0xF47858),
                    Color::from_hex(0xC23232),
                ),
                TimePhase::Active => (
                    Color::from_hex(0x148B5F),
                    Color::from_hex(0x36B986),
                    Color::from_hex(0x127B54),
                ),
                TimePhase::Upcoming if is_matrix => (
                    Color::from_hex(0x664DC2),
                    Color::from_hex(0x957CEB),
                    Color::from_hex(0x5E45B8),
                ),
                _ => (
                    Color::from_hex(0x287AC2),
                    Color::from_hex(0x5AA5E6),
                    Color::from_hex(0x2270B2),
                ),
            };

            if ev.phase == TimePhase::Active && now_x > x0 + 2.0 && now_x < x1 - 2.0 {
                // 进行中活动：今日线以左半透柔化（已流逝），以右高饱和发光（剩余可打时段）
                let full_rect = Rect::new(x0, bar_y, bw, bar_h);
                canvas.fill_rounded_rect(
                    full_rect,
                    Radius::uniform(bar_r),
                    c_left.with_opacity(0.30),
                );
                let rem_w = (x1 - now_x).max(bar_r);
                let rem_rect = Rect::new(now_x, bar_y, rem_w, bar_h);
                let grad = LinearGradient::horizontal(now_x, x1, c_left, c_right);
                canvas.fill_linear_gradient(rem_rect, Radius::new(4.0, bar_r, bar_r, 4.0), &grad);
                canvas.stroke_rounded_rect(
                    full_rect,
                    Radius::uniform(bar_r),
                    Stroke::new(1.1, c_left.with_opacity(0.45)),
                );
            } else {
                let rect = Rect::new(x0, bar_y, bw, bar_h);
                let grad = LinearGradient::horizontal(x0, x1, c_left, c_right);
                canvas.fill_linear_gradient(rect, Radius::uniform(bar_r), &grad);
            }

            // 甘特条内/侧大字号短日期标签（优先置于高亮可打段中央，过窄则智能外置左右空隙）
            let s_bj = start.with_timezone(&chrono_tz::Asia::Shanghai);
            let e_bj = end.with_timezone(&chrono_tz::Asia::Shanghai);
            let span_label = format!("{} ~ {}", s_bj.format("%m.%d"), e_bj.format("%m.%d"));
            let inner_style = TextStyle::new(14.5, Color::WHITE)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center);
            let label_w = fonts.measure_fast(&span_label, &inner_style).width;

            let (focus_x0, focus_x1) = if ev.phase == TimePhase::Active && now_x > x0 && now_x < x1
            {
                (now_x, x1)
            } else {
                (x0, x1)
            };
            if focus_x1 - focus_x0 >= label_w + 16.0 {
                canvas.draw_text_fast(
                    fonts,
                    &span_label,
                    (focus_x0 + focus_x1) * 0.5,
                    row_cy + 0.5,
                    &inner_style,
                );
            } else if tl_right - x1 >= label_w + 14.0 {
                canvas.draw_text_fast(
                    fonts,
                    &span_label,
                    x1 + 10.0,
                    row_cy + 0.5,
                    &TextStyle::new(14.5, text_accent)
                        .family(NUM_FONT_FAMILY)
                        .weight(FontWeight::Bold)
                        .anchor(TextAnchor::LeftCenter),
                );
            } else if x0 - tl_x >= label_w + 14.0 {
                canvas.draw_text_fast(
                    fonts,
                    &span_label,
                    x0 - 10.0,
                    row_cy + 0.5,
                    &TextStyle::new(14.5, text_accent)
                        .family(NUM_FONT_FAMILY)
                        .weight(FontWeight::Bold)
                        .anchor(TextAnchor::RightCenter),
                );
            }
        }

        // 3.3 右侧大号倒计时胶囊 + 周几开启/截止人性化提示
        let (badge_text, color, badge_bg) = status_badge_style(ev.phase, ev.range, data.now);
        let badge_style = TextStyle::new(17.5, color)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let pill_w =
            (fonts.measure_fast(&badge_text, &badge_style).width + 26.0).clamp(140.0, 212.0);
        let pill = Rect::new(status_right - pill_w, ry + 12.0, pill_w, 38.0);
        canvas.fill_rounded_rect(pill, Radius::uniform(19.0), badge_bg);
        canvas.stroke_rounded_rect(
            pill,
            Radius::uniform(19.0),
            Stroke::new(1.3, color.with_opacity(0.50)),
        );
        canvas.draw_text_fast(
            fonts,
            &badge_text,
            pill.x + pill.width * 0.5,
            pill.y + pill.height * 0.5,
            &badge_style,
        );

        if let Some((start, end)) = ev.range {
            let sub_hint = match ev.phase {
                TimePhase::Active => {
                    let e_bj = end.with_timezone(&chrono_tz::Asia::Shanghai);
                    format!(
                        "{} {} 截止",
                        weekday_cn(e_bj.weekday()),
                        e_bj.format("%H:%M")
                    )
                }
                TimePhase::Upcoming => {
                    let s_bj = start.with_timezone(&chrono_tz::Asia::Shanghai);
                    format!(
                        "{} {} 开启",
                        weekday_cn(s_bj.weekday()),
                        s_bj.format("%H:%M")
                    )
                }
                _ => "版本活动".to_owned(),
            };
            canvas.draw_text_fast(
                fonts,
                &sub_hint,
                status_right - 4.0,
                ry + 68.0,
                &TextStyle::new(13.5, Color::from_hex(0x6D7788))
                    .weight(FontWeight::SemiBold)
                    .anchor(TextAnchor::RightCenter),
            );
        }
    }

    // === 4. 顶层贯穿全表的香槟金「今日」时间线与游标胶囊 ===
    canvas.fill_rect(
        Rect::new(now_x - 4.0, rows_top, 8.0, rows_bot - rows_top),
        Color::rgba(218, 158, 36, 36),
    );
    canvas.stroke_line(
        Point::new(now_x, rows_top),
        Point::new(now_x, rows_bot),
        Stroke::new(2.5, Color::from_hex(0xD4921A)),
    );

    // 在每条「进行中」的甘特条与今日线交点压一颗精巧白芯金边定位点
    for (idx, ev) in data.timed_events.iter().enumerate() {
        if ev.phase == TimePhase::Active
            && let Some((start, end)) = ev.range
            && data.now >= start
            && data.now <= end
        {
            let row_cy = rows_top + idx as f32 * TIMELINE_ROW_H + TIMELINE_ROW_H * 0.5;
            canvas.fill_circle(now_x, row_cy, 6.5, Color::WHITE);
            canvas.stroke_circle(
                now_x,
                row_cy,
                6.5,
                Stroke::new(2.2, Color::from_hex(0xD4921A)),
            );
        }
    }

    // 标尺顶部「今日 MM.DD」金标与下指小三角
    let now_grad = LinearGradient::horizontal(
        now_pill.x,
        now_pill.right(),
        Color::from_hex(0xC98816),
        Color::from_hex(0xE2AA38),
    );
    canvas.fill_linear_gradient(now_pill, Radius::uniform(18.0), &now_grad);
    canvas.draw_text_fast(
        fonts,
        &now_label,
        now_pill.x + now_pill.width * 0.5,
        now_pill.y + now_pill.height * 0.5,
        &now_style,
    );
    canvas.fill_polygon(
        &[
            Point::new(now_x - 7.0, now_pill.bottom() - 0.5),
            Point::new(now_x + 7.0, now_pill.bottom() - 0.5),
            Point::new(now_x, rows_top + 1.0),
        ],
        Color::from_hex(0xD4921A),
    );
}

/// 版本常驻活动卡（大号官方图标 + 粗体标题 + 版本常驻徽章）。
fn draw_permanent_event_tile(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    ev: &EventView,
    rect: Rect,
) {
    draw_fast_porcelain_card(canvas, rect, 16.0, palette);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(16.0),
        Stroke::new(1.1, Color::rgba(208, 196, 172, 138)),
    );
    let icon_rect = Rect::new(rect.x + 12.0, rect.y + 13.0, 62.0, 62.0);
    draw_rounded_square_art(
        canvas,
        ev.image.as_ref(),
        icon_rect,
        13.0,
        Color::from_hex(0x2B3344),
        Color::rgba(206, 192, 162, 145),
    );
    let tx = rect.x + 86.0;
    let tw = (rect.right() - 12.0 - tx).max(60.0);
    canvas.draw_text_fast(
        fonts,
        &ev.title,
        tx,
        rect.y + 31.0,
        &TextStyle::new(18.5, Color::from_hex(0x1B2230))
            .weight(FontWeight::Bold)
            .max_width(tw)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 })
            .anchor(TextAnchor::LeftCenter),
    );
    let tag = if ev.title.contains("矩阵") {
        "高难玩法"
    } else {
        "版本常驻"
    };
    let pill = Rect::new(tx, rect.y + 50.0, 72.0, 23.0);
    canvas.fill_rounded_rect(pill, Radius::uniform(12.0), Color::rgba(74, 110, 158, 26));
    canvas.draw_text_fast(
        fonts,
        tag,
        pill.x + pill.width * 0.5,
        pill.y + pill.height * 0.5,
        &TextStyle::new(13.0, Color::from_hex(0x416494))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::Center),
    );
}

fn status_badge_style(
    phase: TimePhase,
    range: Option<(DateTime<Utc>, DateTime<Utc>)>,
    now: DateTime<Utc>,
) -> (String, Color, Color) {
    match (phase, range) {
        (TimePhase::Active, Some((_, end))) => {
            let secs = end.signed_duration_since(now).num_seconds().max(0);
            let urgent = secs <= 3 * 86_400;
            let text = format!("还剩 {}", format_duration_compact(secs));
            if urgent {
                (
                    text,
                    Color::from_hex(0xC93636),
                    Color::rgba(235, 72, 72, 26),
                )
            } else {
                (
                    text,
                    Color::from_hex(0x148258),
                    Color::rgba(28, 156, 108, 24),
                )
            }
        }
        (TimePhase::Upcoming, Some((start, _))) => {
            let secs = start.signed_duration_since(now).num_seconds().max(0);
            (
                format!("{}后开启", format_duration_compact(secs)),
                Color::from_hex(0x2274B4),
                Color::rgba(46, 134, 198, 24),
            )
        }
        (TimePhase::Ended, _) => (
            "已结束".to_owned(),
            Color::from_hex(0x8892A2),
            Color::rgba(148, 158, 174, 24),
        ),
        _ => (
            "版本常驻".to_owned(),
            Color::from_hex(0x8A631A),
            Color::rgba(210, 168, 72, 26),
        ),
    }
}

/// 裁切绘制圆角方形官图槽位。
fn draw_rounded_square_art(
    canvas: &mut Canvas,
    image: Option<&Image>,
    rect: Rect,
    radius: f32,
    fallback_bg: Color,
    border: Color,
) {
    let w = rect.width.round() as u32;
    let h = rect.height.round() as u32;
    if let Ok(mut tile) = Canvas::transparent(w, h) {
        if let Some(img) = image
            && let Ok(fitted) = img.resize_fit(w, h, FitMode::Cover, ResizeFilter::Lanczos3)
        {
            tile.paste(&fitted, 0, 0);
        } else {
            tile.fill_rect(Rect::new(0.0, 0.0, w as f32, h as f32), fallback_bg);
        }
        tile.round_corners(Radius::uniform(radius));
        canvas.paste(
            &tile.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }
    canvas.stroke_rounded_rect(rect, Radius::uniform(radius), Stroke::new(1.0, border));
}

/// 高性能中心光源投影白瓷卡片底板。
fn draw_fast_porcelain_card(
    canvas: &mut Canvas,
    rect: Rect,
    radius: f32,
    palette: &ElementPalette,
) {
    let light_x = canvas.width() as f32 * 0.5;
    let ocx = rect.x + rect.width * 0.5;
    let dx = ((ocx - light_x) / light_x.max(1.0)).clamp(-1.0, 1.0);
    let sx = dx * 4.0;
    for (spread, dy, alpha) in [(5.5_f32, 5.5_f32, 8u8), (2.8, 3.0, 12u8), (1.0, 1.6, 15u8)] {
        canvas.fill_rounded_rect(
            Rect::new(
                rect.x + sx * (spread / 5.5) - spread * 0.35,
                rect.y + dy,
                rect.width + spread * 0.7,
                rect.height,
            ),
            Radius::uniform(radius + spread * 0.4),
            Color::rgba(20, 24, 34, alpha),
        );
    }
    let fill =
        LinearGradient::vertical(rect.y, rect.y + rect.height, Color::WHITE, palette.card_bg);
    canvas.fill_linear_gradient(rect, Radius::uniform(radius), &fill);
}

/// 加载内置官方游戏图标：逆境深塔与冥歌海墟。
fn calendar_tower_icon() -> Option<&'static Image> {
    crate::render::theme::tower_emblem_icon()
}

fn calendar_shenhai_icon() -> Option<&'static Image> {
    crate::render::theme::shenhai_emblem_icon()
}

/// 1:1 正方形矢量图标（顶栏日历徽章）。
fn draw_calendar_svg(canvas: &mut Canvas, x: f32, y: f32, size: u32, color: Color) {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4.5" width="18" height="16.5" rx="2.5"/><line x1="16" y1="2.5" x2="16" y2="6.5"/><line x1="8" y1="2.5" x2="8" y2="6.5"/><line x1="3" y1="10" x2="21" y2="10"/><circle cx="8.5" cy="14.5" r="1.2" fill="currentColor" stroke="none"/><circle cx="12" cy="14.5" r="1.2" fill="currentColor" stroke="none"/><circle cx="15.5" cy="14.5" r="1.2" fill="currentColor" stroke="none"/></svg>"##;
    if let Ok(icon) = SvgIcon::from_bytes(svg.as_bytes(), size, size) {
        canvas.paste_svg_tinted(&icon, x.round() as i32, y.round() as i32, color);
    }
}
