//! 各类排行榜高定卡片共用的 Hero 顶栏本人排名条、区服/来源机器人标签、榜首皇冠与默认头像配色组件。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use std::sync::OnceLock;

use nuono_canvas::{
    Canvas, Color, FontBook, FontWeight, Radius, Rect, Stroke, SvgIcon, TextAnchor, TextOverflow,
    TextStyle,
};

use crate::{rank::SOURCE_RANK_VERSION_END_AT, render::theme::NUM_FONT_FAMILY};

/// 榜首玩家头像上方叠挂的金色皇冠微标（进程内缓存一次）。
pub(crate) fn gold_crown_svg() -> Option<&'static SvgIcon> {
    static CACHE: OnceLock<Option<SvgIcon>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            SvgIcon::from_bytes_padded(
                br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 28 20"><path d="M3.5 15.2 L5.2 6.2 L10.6 10.6 L14 3.6 L17.4 10.6 L22.8 6.2 L24.5 15.2 Z" fill="#F8C846" stroke="#8C5304" stroke-width="1.35" stroke-linejoin="round"/><rect x="4.5" y="16.2" width="19" height="2.4" rx="1.2" fill="#D89618"/></svg>"##,
                24,
                18,
                1.0,
            )
            .ok()
        })
        .as_ref()
}

/// 玩家缺少头像时依据 UID / 昵称稳定派生的渐变首字徽底色对。
pub(crate) fn monogram_palette(seed: &str) -> (Color, Color) {
    const PALETTES: &[(u32, u32)] = &[
        (0x3B82F6, 0x1D4ED8),
        (0x8B5CF6, 0x6D28D9),
        (0x0D9488, 0x0F766E),
        (0xE11D48, 0xBE123C),
        (0xD97706, 0xB45309),
        (0x0284C7, 0x0369A1),
        (0x7C3AED, 0x4C1D95),
        (0x059669, 0x047857),
    ];
    let hash = seed.bytes().fold(0usize, |acc, b| {
        acc.wrapping_mul(31).wrapping_add(b as usize)
    });
    let (a, b) = PALETTES[hash % PALETTES.len()];
    (Color::from_hex(a), Color::from_hex(b))
}

/// 本人排名对比遥测条的渲染数据（已上榜时使用）。
pub(crate) struct RankSelfStripTelemetry<'a> {
    pub rank: u32,
    pub avg_label: &'a str,
    pub delta_vs_avg_pct: Option<f64>,
    pub gap_to_prev_text: Option<String>,
}

/// 在深色 Hero 顶栏中绘制本人排名条（已上榜显示名次/均值差/距前一名差值，未上榜显示榜单摘要）。
pub(crate) fn draw_rank_hero_self_strip(
    hero: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    telemetry: Option<RankSelfStripTelemetry<'_>>,
    fallback_summary: &str,
) {
    let cy = rect.y + rect.height * 0.5;
    if let Some(info) = telemetry {
        hero.fill_rounded_rect(rect, Radius::uniform(12.0), Color::rgba(14, 18, 30, 170));
        hero.stroke_rounded_rect(
            rect,
            Radius::uniform(12.0),
            Stroke::new(1.1, Color::rgba(246, 206, 108, 150)),
        );

        let mut cx = rect.x + 14.0;
        let lbl_style = TextStyle::new(13.0, Color::rgba(232, 238, 248, 235))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter);
        hero.draw_text_fast(fonts, "我的排名", cx, cy, &lbl_style);
        cx += fonts.measure_fast("我的排名", &lbl_style).width + 6.0;

        let rank_str = format!("#{}", info.rank);
        let rank_style = TextStyle::new(17.8, Color::from_hex(0xFFE394))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        hero.draw_text_fast(fonts, &rank_str, cx, cy - 0.5, &rank_style);
        cx += fonts.measure_fast(&rank_str, &rank_style).width + 9.0;

        if let Some(pct) = info.delta_vs_avg_pct {
            hero.fill_circle(cx, cy, 2.0, Color::rgba(255, 255, 255, 110));
            cx += 8.5;
            let rounded_tenth = (pct * 10.0).round() as i64;
            let (tag, col) = if rounded_tenth > 0 {
                (
                    format!(
                        "高于{} +{:.1}%",
                        info.avg_label,
                        rounded_tenth as f64 / 10.0
                    ),
                    Color::from_hex(0x78F2C0),
                )
            } else if rounded_tenth < 0 {
                (
                    format!("低于{} {:.1}%", info.avg_label, rounded_tenth as f64 / 10.0),
                    Color::from_hex(0xFFB396),
                )
            } else {
                (format!("持平{}", info.avg_label), Color::from_hex(0xD8E4F8))
            };
            let st = TextStyle::new(13.0, col)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter);
            hero.draw_text_fast(fonts, &tag, cx, cy, &st);
            cx += fonts.measure_fast(&tag, &st).width + 9.5;
        }

        if info.rank == 1 {
            hero.fill_circle(cx, cy, 2.0, Color::rgba(255, 255, 255, 110));
            cx += 8.5;
            hero.draw_text_fast(
                fonts,
                "当前榜首",
                cx,
                cy,
                &TextStyle::new(13.0, Color::from_hex(0xFFE394))
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::LeftCenter),
            );
        } else if let Some(gap_text) = info.gap_to_prev_text {
            hero.fill_circle(cx, cy, 2.0, Color::rgba(255, 255, 255, 110));
            cx += 8.5;
            hero.draw_text_fast(
                fonts,
                &gap_text,
                cx,
                cy,
                &TextStyle::new(12.9, Color::rgba(226, 234, 248, 232))
                    .weight(FontWeight::SemiBold)
                    .anchor(TextAnchor::LeftCenter)
                    .max_width((rect.right() - cx - 10.0).max(70.0))
                    .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
            );
        }
    } else {
        hero.fill_rounded_rect(rect, Radius::uniform(12.0), Color::rgba(255, 255, 255, 15));
        hero.stroke_rounded_rect(
            rect,
            Radius::uniform(12.0),
            Stroke::new(0.95, Color::rgba(255, 255, 255, 38)),
        );
        hero.draw_text_fast(
            fonts,
            fallback_summary,
            rect.x + 16.0,
            cy,
            &TextStyle::new(13.8, Color::rgba(224, 232, 246, 230))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );
    }
}

/// 按鸣潮 UID 首数字解析区服名称与对应主题色（与原版 WWUID 保持一致）。
pub(crate) fn uid_region_badge(uid: &str) -> Option<(&'static str, Color)> {
    match uid.trim().as_bytes().first().copied()? {
        b'1' => Some(("国服", Color::rgb(220, 53, 69))),
        b'5' => Some(("美服", Color::rgb(95, 120, 203))),
        b'6' => Some(("欧服", Color::rgb(114, 180, 114))),
        b'7' => Some(("亚服", Color::rgb(203, 157, 114))),
        b'8' => Some(("港澳台", Color::rgb(167, 95, 203))),
        b'9' => Some(("SEA", Color::rgb(114, 180, 203))),
        _ => None,
    }
}

/// 在指定基线位置绘制紧凑区服胶囊（如「国服」「亚服」），返回占用宽度（未知 UID 时不绘制并返回 0）。
pub(crate) fn draw_region_pill(
    canvas: &mut Canvas,
    fonts: &FontBook,
    uid: &str,
    x: f32,
    cy: f32,
) -> f32 {
    let Some((label, color)) = uid_region_badge(uid) else {
        return 0.0;
    };
    let style = TextStyle::new(10.8, Color::WHITE)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let w = (fonts.measure_fast(label, &style).width + 10.0).max(34.0);
    let h = 18.0;
    let rect = Rect::new(x, cy - h * 0.5, w, h);
    canvas.fill_rounded_rect(rect, Radius::uniform(5.0), color.with_opacity(0.92));
    canvas.draw_text_fast(fonts, label, rect.x + w * 0.5, cy, &style);
    w
}

/// 清洗第三方接口返回的来源机器人别名（忽略空值与本地占位 `LOCAL`）。
pub(crate) fn clean_bot_alias(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("local"))
        .map(ToOwned::to_owned)
}

/// 依据机器人别名稳定映射 7 色系柔和胶囊底色（与原版 WWUID `BOT_COLOR` 一致）。
pub(crate) fn bot_alias_color(alias: &str) -> Color {
    const COLORS: &[Color] = &[
        Color::rgb(196, 68, 60),
        Color::rgb(196, 134, 34),
        Color::rgb(138, 86, 196),
        Color::rgb(46, 152, 114),
        Color::rgb(64, 134, 196),
        Color::rgb(52, 148, 172),
        Color::rgb(96, 108, 178),
    ];
    let hash = alias.bytes().fold(0usize, |acc, b| {
        acc.wrapping_mul(31).wrapping_add(b as usize)
    });
    COLORS[hash % COLORS.len()]
}

/// 在指定位置绘制来源机器人胶囊（`bot: xxx`），返回实际宽度。
pub(crate) fn draw_bot_alias_pill(
    canvas: &mut Canvas,
    fonts: &FontBook,
    alias: &str,
    x: f32,
    cy: f32,
    max_w: f32,
) -> f32 {
    let text = format!("bot: {alias}");
    let style = TextStyle::new(11.0, Color::WHITE)
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::LeftCenter)
        .max_width((max_w - 14.0).max(40.0))
        .overflow(TextOverflow::Ellipsis { max_lines: 1 });
    let tw = fonts
        .measure_fast(&text, &style)
        .width
        .min((max_w - 14.0).max(40.0));
    let w = (tw + 14.0).min(max_w);
    let h = 19.0;
    let rect = Rect::new(x, cy - h * 0.5, w, h);
    let color = bot_alias_color(alias);
    canvas.fill_rounded_rect(rect, Radius::uniform(5.5), color.with_opacity(0.84));
    canvas.draw_text_fast(fonts, &text, rect.x + 7.0, cy, &style);
    w
}

/// 校验第三方总榜返回的 `user_id` 是否为可公开读取头像的纯数字 QQ 号（5～12 位）。
pub(crate) fn valid_remote_qq_id(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if (5..=12).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()) {
        Some(s.to_owned())
    } else {
        None
    }
}

/// 计算奇点矩阵距离本期刷新的剩余时间文本（正确换算库洛返回的剩余毫秒数，异常时回退当前协议版本截止时间）。
pub(crate) fn format_matrix_countdown(
    source_end_time: Option<(i64, DateTime<Utc>)>,
) -> Option<String> {
    let now_ts = Utc::now().timestamp();
    let max_valid_end = now_ts + 180 * 86_400;
    let min_valid_end = now_ts - 365 * 86_400;

    let resolved_from_source = source_end_time.and_then(|(raw, observed_at)| {
        if raw <= 0 {
            return None;
        }
        let candidate = if raw >= 1_000_000_000_000 {
            // 毫秒级 Unix 绝对时间戳
            raw / 1000
        } else if (min_valid_end..=max_valid_end).contains(&raw) {
            // 秒级 Unix 绝对时间戳
            raw
        } else {
            // 库洛 akiBox 接口惯例：相对 observed_at 的剩余毫秒数
            observed_at.timestamp().saturating_add(raw / 1000)
        };
        (candidate <= max_valid_end).then_some(candidate)
    });

    let end_ts = resolved_from_source.or_else(|| {
        let naive =
            NaiveDateTime::parse_from_str(SOURCE_RANK_VERSION_END_AT, "%Y-%m-%d %H:%M:%S").ok()?;
        let dt = chrono_tz::Asia::Shanghai
            .from_local_datetime(&naive)
            .single()?;
        Some(dt.timestamp())
    })?;
    let remaining = (end_ts - now_ts).max(0);
    if remaining == 0 {
        return Some("本期已结束，等待刷新".to_owned());
    }
    let days = remaining / 86_400;
    let hours = (remaining % 86_400) / 3_600;
    let mins = (remaining % 3_600) / 60;
    Some(format!("距离刷新还剩 {days}天{hours}小时{mins}分钟"))
}
