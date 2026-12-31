//! 新版白瓷轻奢 × 曜石鎏金「鸣潮未复刻角色 / 武器与卡池倒计时 (`ww未复刻角色` / `ww未复刻武器` / `ww卡池倒计时`)」绘制器。
//!
//! 亮点设计：
//! - 修正 `start_time = "版本更新时间"` 的当期卡池判定：凡未到结束时间且无未来开启时间的卡池自动归入「当期正在 UP」
//! - 顶栏：白瓷磨砂标题卡（黑金沙漏星芒方章 + 星级胶囊 + 统计基准时间 + 官方鸣潮标志）
//! - 当期焦聚：曜石黑金「当期正在 UP」聚光横幅，一眼看清正在 UP 的角色/武器与剩余倒计时
//! - 榜首前三：三列「最久未复刻 · TOP 3」领奖台高光卡（大头像 + 超大天数 + UP 次数与上次结束日期）
//! - 完整榜单：双列精算等待榜（紧缩 50% 纵向长度，按未复刻天数阶梯着色并附带等比等待进度条）

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use chrono_tz::Asia::Shanghai;
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Radius, Rect,
    ResizeFilter, Stroke, SvgIcon, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use super::{PoolKind, PoolQuery, PoolRecord};
use crate::{
    catalog::{Catalog, CatalogKind},
    graphics::encode_canvas,
    render::theme::{
        ElementPalette, NUM_FONT_FAMILY, draw_atmospheric_background, draw_glass_panel,
        draw_nuono_footer, wuwa_official_logo, wuwann_font_book,
    },
};

/// 与 `ww星声` / `ww皮肤` / `ww打牌` / `ww卡片` 统一的 1080px 紧凑画布。
const CANVAS_WIDTH: u32 = 1080;
const MARGIN_X: f32 = 30.0;
const TOP_Y: f32 = 24.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

const MASTHEAD_H: f32 = 94.0;
const SECTION_H: f32 = 44.0;
const SECTION_GAP: f32 = 20.0;

/// 当期 UP 聚光卡内部 5 列卡片尺寸。
const ACTIVE_COLS: usize = 5;
const ACTIVE_TILE_GAP: f32 = 10.0;
const ACTIVE_TILE_H: f32 = 102.0;

/// 最久未复刻前三领奖台（`1020 = 330 * 3 + 15 * 2`）。
const PODIUM_GAP: f32 = 15.0;
const PODIUM_W: f32 = (CONTENT_W - PODIUM_GAP * 2.0) / 3.0;
const PODIUM_H: f32 = 138.0;

/// 完整等待榜双列卡片（`1020 = 500 * 2 + 20`）。
const LEDGER_GAP_X: f32 = 20.0;
const LEDGER_GAP_Y: f32 = 10.0;
const LEDGER_W: f32 = (CONTENT_W - LEDGER_GAP_X) * 0.5;
const LEDGER_H: f32 = 84.0;

/// 聚合后的单个角色/武器复刻统计条目。
#[derive(Debug, Clone)]
pub(crate) struct PoolRerunEntry {
    pub id: Option<u32>,
    pub name: String,
    pub up_count: usize,
    pub active_end: Option<DateTime<Utc>>,
    pub next_start: Option<DateTime<Utc>>,
    pub last_end: Option<DateTime<Utc>>,
}

impl PoolRerunEntry {
    pub(crate) fn wait_seconds(&self, now: DateTime<Utc>) -> i64 {
        self.last_end
            .map(|end| (now - end).num_seconds().max(0))
            .unwrap_or(0)
    }

    pub(crate) fn wait_days(&self, now: DateTime<Utc>) -> i64 {
        self.wait_seconds(now) / 86_400
    }
}

/// 聚合后的完整复刻视图（供媒体预加载与最终渲染共用）。
#[derive(Debug, Clone)]
pub(crate) struct PoolCardSummary {
    pub query: PoolQuery,
    pub now: DateTime<Utc>,
    pub active: Vec<PoolRerunEntry>,
    pub upcoming: Vec<PoolRerunEntry>,
    pub waiting: Vec<PoolRerunEntry>,
}

impl PoolCardSummary {
    pub(crate) fn total_count(&self) -> usize {
        self.active.len() + self.upcoming.len() + self.waiting.len()
    }

    pub(crate) fn all_entries(&self) -> impl Iterator<Item = &PoolRerunEntry> {
        self.active
            .iter()
            .chain(&self.upcoming)
            .chain(&self.waiting)
    }
}

#[derive(Default)]
struct RawGroup {
    id: Option<u32>,
    names: Vec<String>,
    up_count: usize,
    active_end: Option<DateTime<Utc>>,
    next_start: Option<DateTime<Utc>>,
    last_end: Option<DateTime<Utc>>,
}

/// 聚合公开卡池历史记录，生成当前 UP / 即将开启 / 按未复刻时长降序排列的完整视图。
pub(crate) fn summarize_pools(
    pools: &[PoolRecord],
    query: PoolQuery,
    now: DateTime<Utc>,
    catalog: &Catalog,
) -> Result<PoolCardSummary> {
    ensure!(matches!(query.star, 4 | 5), "卡池统计仅支持 4 星或 5 星");
    ensure!(pools.len() <= 4096, "卡池资料条数超过限制");

    let mut groups: BTreeMap<String, RawGroup> = BTreeMap::new();
    let mut four_star_dedup: BTreeSet<(String, DateTime<Utc>, String)> = BTreeSet::new();

    for (row_idx, pool) in pools.iter().enumerate() {
        if classify_pool(pool.pool_type.as_deref()) != Some(query.kind) {
            continue;
        }
        let (ids, names) = if query.star == 4 {
            (
                pool.four_star_ids.as_deref().unwrap_or(&[]),
                pool.four_star_names.as_deref().unwrap_or(&[]),
            )
        } else {
            (
                pool.five_star_ids.as_deref().unwrap_or(&[]),
                pool.five_star_names.as_deref().unwrap_or(&[]),
            )
        };
        ensure!(ids.len() <= 64 && names.len() <= 64, "卡池资源列表超过限制");

        for pos in 0..ids.len().max(names.len()) {
            let raw_id = ids.get(pos).map(|s| s.trim()).filter(|s| !s.is_empty());
            let parsed_id = raw_id.and_then(|s| s.parse::<u32>().ok());
            let raw_name = names.get(pos).map(|s| s.trim()).filter(|s| !s.is_empty());
            let key = if let Some(id) = raw_id {
                format!("id:{id}")
            } else if let Some(name) = raw_name {
                format!("name:{name}")
            } else {
                format!("unknown:{row_idx}:{pos}")
            };

            let entry = groups.entry(key.clone()).or_default();
            if entry.id.is_none() {
                entry.id = parsed_id;
            }
            if let Some(name) = raw_name
                && !entry.names.iter().any(|n| n == name)
            {
                entry.names.push(name.to_owned());
            }

            // 4 星陪跑在同一结束时间的并行卡池中只计一次 UP
            let is_dup_four = query.star == 4
                && pool.ends_at.is_some_and(|end| {
                    !four_star_dedup.insert((key, end, pool.pool_type.clone().unwrap_or_default()))
                });
            if !is_dup_four {
                entry.up_count += 1;
            }

            update_pool_times(entry, pool, now);
        }
    }

    let mut active = Vec::new();
    let mut upcoming = Vec::new();
    let mut waiting = Vec::new();

    for group in groups.into_values() {
        let name = resolve_entry_name(&group, query.kind, catalog);
        let item = PoolRerunEntry {
            id: group.id,
            name,
            up_count: group.up_count,
            active_end: group.active_end,
            next_start: group.next_start,
            last_end: group.last_end,
        };
        if item.active_end.is_some() {
            active.push(item);
        } else if item.next_start.is_some() && item.last_end.is_none() {
            upcoming.push(item);
        } else {
            waiting.push(item);
        }
    }

    // 当期 UP：按距离结束时间由近及远排序
    active.sort_by(|a, b| {
        a.active_end
            .cmp(&b.active_end)
            .then_with(|| a.name.cmp(&b.name))
    });
    // 即将 UP：按开启时间升序
    upcoming.sort_by(|a, b| {
        a.next_start
            .cmp(&b.next_start)
            .then_with(|| a.name.cmp(&b.name))
    });
    // 等待复刻：按上次结束时间升序（未复刻天数最长的排最前）
    waiting.sort_by(|a, b| {
        match (a.last_end, b.last_end) {
            (Some(x), Some(y)) => x.cmp(&y),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
        .then_with(|| b.up_count.cmp(&a.up_count))
        .then_with(|| a.name.cmp(&b.name))
    });

    Ok(PoolCardSummary {
        query,
        now,
        active,
        upcoming,
        waiting,
    })
}

fn update_pool_times(entry: &mut RawGroup, pool: &PoolRecord, now: DateTime<Utc>) {
    if matches!((pool.starts_at, pool.ends_at), (Some(s), Some(e)) if s > e) {
        return;
    }
    match (pool.starts_at, pool.ends_at) {
        // 明确起止且当前在区间内 -> 当期正在 UP
        (Some(start), Some(end)) if start <= now && now < end => {
            entry.active_end = Some(entry.active_end.map_or(end, |prev| prev.max(end)));
        }
        // 明确未来开始时间 -> 尚未开启
        (Some(start), _) if start > now => {
            entry.next_start = Some(entry.next_start.map_or(start, |prev| prev.min(start)));
        }
        // `start_time` 为「版本更新时间」等非标准文本但 `end_time > now` -> 当期版本正在 UP
        (None, Some(end)) if now < end => {
            entry.active_end = Some(entry.active_end.map_or(end, |prev| prev.max(end)));
        }
        // 已经结束的历史卡池 -> 更新最近结束时间
        (_, Some(end)) if end <= now => {
            entry.last_end = Some(entry.last_end.map_or(end, |prev| prev.max(end)));
        }
        _ => {}
    }
}

fn classify_pool(text: Option<&str>) -> Option<PoolKind> {
    let text = text?;
    match (text.contains("角色"), text.contains("武器")) {
        (true, false) => Some(PoolKind::Characters),
        (false, true) => Some(PoolKind::Weapons),
        _ => None,
    }
}

fn resolve_entry_name(group: &RawGroup, kind: PoolKind, catalog: &Catalog) -> String {
    if let Some(first) = group.names.first() {
        return first.clone();
    }
    if let Some(id) = group.id
        && let Some(entry) = catalog.entry_for(
            match kind {
                PoolKind::Characters => CatalogKind::Character,
                PoolKind::Weapons => CatalogKind::Weapon,
            },
            id,
        )
    {
        return entry.name.clone();
    }
    match group.id {
        Some(id) => format!("#{id}"),
        None => "未知目标".to_owned(),
    }
}

/// 渲染「鸣潮未复刻角色 / 武器与卡池倒计时」高清画布并返回 `RgbaImage`。
#[cfg(test)]
pub(crate) fn render_pool_card_rgba(
    summary: &PoolCardSummary,
    icons_by_key: &BTreeMap<String, Image>,
) -> Result<RgbaImage> {
    let canvas = render_pool_card_canvas(summary, icons_by_key)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("未复刻统计画布转换失败"))
}

fn render_pool_card_canvas(
    summary: &PoolCardSummary,
    icons_by_key: &BTreeMap<String, Image>,
) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(5);

    let has_podium = summary.waiting.len() >= 3;
    let ledger_items: &[PoolRerunEntry] = if has_podium {
        &summary.waiting[3..]
    } else {
        &summary.waiting
    };

    let active_box_h = if summary.active.is_empty() {
        0.0
    } else {
        let rows = summary.active.len().div_ceil(ACTIVE_COLS) as f32;
        54.0 + rows * ACTIVE_TILE_H + (rows - 1.0) * ACTIVE_TILE_GAP + 18.0
    };

    let mut body_h = MASTHEAD_H + 18.0;
    if active_box_h > 0.0 {
        body_h += active_box_h + SECTION_GAP;
    }
    if !summary.upcoming.is_empty() {
        body_h += 58.0 + SECTION_GAP;
    }
    if has_podium {
        body_h += SECTION_H + PODIUM_H + SECTION_GAP;
    }
    if !ledger_items.is_empty() {
        let rows = ledger_items.len().div_ceil(2) as f32;
        body_h += SECTION_H + rows * LEDGER_H + (rows - 1.0) * LEDGER_GAP_Y + SECTION_GAP;
    }
    if summary.total_count() == 0 {
        body_h += 160.0 + 18.0;
    }

    let total_h = (TOP_Y + body_h + 60.0).ceil() as u32;
    ensure!(total_h <= 14_000, "未复刻统计画布高度超过安全限制");

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_mid)?;
    draw_atmospheric_background(&mut canvas, &palette);

    let mut y = TOP_Y;
    draw_masthead(&mut canvas, fonts, &palette, summary, y);
    y += MASTHEAD_H + 18.0;

    if !summary.active.is_empty() {
        draw_active_spotlight(&mut canvas, fonts, summary, icons_by_key, y, active_box_h);
        y += active_box_h + SECTION_GAP;
    }

    if !summary.upcoming.is_empty() {
        draw_upcoming_strip(&mut canvas, fonts, &palette, summary, y);
        y += 58.0 + SECTION_GAP;
    }

    let max_wait_days = summary
        .waiting
        .first()
        .map(|e| e.wait_days(summary.now))
        .unwrap_or(1)
        .max(1);

    if has_podium {
        draw_podium_section(
            &mut canvas,
            fonts,
            &palette,
            summary,
            &summary.waiting[..3],
            icons_by_key,
            y,
        );
        y += SECTION_H + PODIUM_H + SECTION_GAP;
    }

    if !ledger_items.is_empty() {
        let start_rank = if has_podium { 4 } else { 1 };
        draw_ledger_section(
            &mut canvas,
            fonts,
            &palette,
            summary,
            ledger_items,
            start_rank,
            max_wait_days,
            icons_by_key,
            y,
        );
        let rows = ledger_items.len().div_ceil(2) as f32;
        y += SECTION_H + rows * LEDGER_H + (rows - 1.0) * LEDGER_GAP_Y + SECTION_GAP;
    }

    if summary.total_count() == 0 {
        draw_empty_card(&mut canvas, fonts, &palette, y);
        y += 160.0 + 18.0;
    }

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, y + 2.0, CONTENT_W);

    Ok(canvas)
}

pub(crate) fn render_pool_card_with_output(
    summary: &PoolCardSummary,
    icons_by_key: &BTreeMap<String, Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_pool_card_canvas(summary, icons_by_key)?;
    encode_canvas(canvas, output)
}

/// 生成图标查找键（按 ID 优先，其次按名称回退）。
pub(crate) fn icon_lookup_key(entry: &PoolRerunEntry) -> String {
    match entry.id {
        Some(id) => format!("id:{id}"),
        None => format!("name:{}", entry.name),
    }
}

/// 顶栏白瓷报头：沙漏星芒方章 + 标题 + 星级胶囊 + 统计基准时间 + 官方鸣潮标志。
fn draw_masthead(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    summary: &PoolCardSummary,
    y: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, MASTHEAD_H);
    draw_glass_panel(canvas, rect, 20.0, palette, true);
    let cy = rect.y + rect.height * 0.5;

    // 左侧黑金沙漏星芒方章
    let box_rect = Rect::new(rect.x + 20.0, cy - 29.0, 58.0, 58.0);
    let badge_grad = LinearGradient::vertical(
        box_rect.y,
        box_rect.bottom(),
        Color::from_hex(0x283042),
        Color::from_hex(0x161B26),
    );
    canvas.fill_linear_gradient(box_rect, Radius::uniform(16.0), &badge_grad);
    canvas.stroke_rounded_rect(
        box_rect,
        Radius::uniform(16.0),
        Stroke::new(1.3, Color::from_hex(0xDEC078)),
    );
    let hourglass_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 40" width="36" height="36">
  <path d="M11 8h18M11 32h18" stroke="#F6DA86" stroke-width="2.4" stroke-linecap="round"/>
  <path d="M13 8v4.5c0 3.2 2.4 5.5 7 7.5 4.6-2 7-4.3 7-7.5V8" fill="none" stroke="#F6DA86" stroke-width="2.1" stroke-linejoin="round"/>
  <path d="M13 32v-4.5c0-3.2 2.4-5.5 7-7.5 4.6 2 7 4.3 7 7.5V32" fill="none" stroke="#F6DA86" stroke-width="2.1" stroke-linejoin="round"/>
  <path d="M16.5 13h7L20 17.2z" fill="#FCE29A" opacity="0.88"/>
  <path d="M16 29h8l-4-4.5z" fill="#FCE29A" opacity="0.88"/>
</svg>"##;
    if let Ok(icon) = SvgIcon::from_viewbox_padded(hourglass_svg.as_bytes(), 36, 36, 0.0) {
        canvas.paste_svg(
            &icon,
            (box_rect.x + 11.0).round() as i32,
            (box_rect.y + 11.0).round() as i32,
        );
    }

    // 标题 + 星级胶囊
    let tx = rect.x + 94.0;
    let title = format!("鸣潮未复刻{}统计", summary.query.kind.label());
    let tstyle = TextStyle::new(28.0, Color::from_hex(0x1A2130))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, &title, tx, rect.y + 34.0, &tstyle);
    let tw = fonts.measure_fast(&title, &tstyle).width;

    let (star_text, star_fg, star_bg, star_bd) = if summary.query.star == 5 {
        (
            format!("5★ 限定{}", summary.query.kind.label()),
            Color::from_hex(0x9A660E),
            Color::rgba(222, 178, 72, 34),
            Color::rgba(204, 158, 56, 120),
        )
    } else {
        (
            format!("4★ 陪跑{}", summary.query.kind.label()),
            Color::from_hex(0x743EB5),
            Color::rgba(136, 86, 196, 26),
            Color::rgba(136, 86, 196, 105),
        )
    };
    let sstyle = TextStyle::new(14.0, star_fg)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let sw = fonts.measure_fast(&star_text, &sstyle).width + 22.0;
    let srect = Rect::new(tx + tw + 14.0, rect.y + 20.0, sw, 28.0);
    canvas.fill_rounded_rect(srect, Radius::uniform(14.0), star_bg);
    canvas.stroke_rounded_rect(srect, Radius::uniform(14.0), Stroke::new(0.9, star_bd));
    canvas.draw_text_fast(
        fonts,
        &star_text,
        srect.x + sw * 0.5,
        rect.y + 34.0,
        &sstyle,
    );

    // 副标题：基准时间 + 总计 + 当期 UP 数
    let bj = summary.now.with_timezone(&Shanghai);
    let unit = if summary.query.kind == PoolKind::Characters {
        "位"
    } else {
        "把"
    };
    let meta = format!(
        "统计基准：{} UTC+8   ·   共收录 {} {unit}   ·   当期 UP {} {unit}",
        bj.format("%Y.%m.%d %H:%M"),
        summary.total_count(),
        summary.active.len()
    );
    canvas.draw_text_fast(
        fonts,
        &meta,
        tx,
        rect.y + 68.0,
        &TextStyle::new(14.0, Color::from_hex(0x697385))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );

    // 右侧官方鸣潮标志
    if let Some(logo) = wuwa_official_logo()
        && let Ok(resized) = logo.resize_fit(124, 48, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let tinted = tint_opaque_alpha(&resized, Color::from_hex(0x1E2534));
        let lx = (rect.right() - 24.0 - tinted.width() as f32).round() as i32;
        let ly = (cy - tinted.height() as f32 * 0.5).round() as i32;
        canvas.paste(&tinted, lx, ly);
    }
}

/// 当期正在 UP 曜石黑金聚光横幅。
fn draw_active_spotlight(
    canvas: &mut Canvas,
    fonts: &FontBook,
    summary: &PoolCardSummary,
    icons: &BTreeMap<String, Image>,
    y: f32,
    height: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, height);
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.5, rect.y + 4.5, rect.width, rect.height),
        Radius::uniform(22.0),
        Color::rgba(16, 20, 30, 30),
    );
    let bg = LinearGradient::horizontal(
        rect.x,
        rect.right(),
        Color::from_hex(0x252C3D),
        Color::from_hex(0x141822),
    );
    canvas.fill_linear_gradient(rect, Radius::uniform(22.0), &bg);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(22.0),
        Stroke::new(1.3, Color::rgba(222, 186, 102, 165)),
    );

    // 顶栏状态标题
    let hcy = rect.y + 28.0;
    canvas.fill_circle(rect.x + 26.0, hcy, 5.5, Color::from_hex(0x34D399));
    canvas.stroke_circle(
        rect.x + 26.0,
        hcy,
        9.0,
        Stroke::new(1.2, Color::rgba(52, 211, 153, 90)),
    );
    let label = "当期正在 UP";
    let lstyle = TextStyle::new(19.0, Color::from_hex(0xFCE29A))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, label, rect.x + 42.0, hcy, &lstyle);
    let lw = fonts.measure_fast(label, &lstyle).width;

    let unit = if summary.query.kind == PoolKind::Characters {
        "位"
    } else {
        "把"
    };
    let ctext = format!("{} {unit}", summary.active.len());
    let cstyle = TextStyle::new(13.0, Color::from_hex(0x221706))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let cw = fonts.measure_fast(&ctext, &cstyle).width + 18.0;
    let crect = Rect::new(rect.x + 54.0 + lw, hcy - 12.0, cw, 24.0);
    canvas.fill_rounded_rect(crect, Radius::uniform(12.0), Color::from_hex(0xF5D680));
    canvas.draw_text_fast(fonts, &ctext, crect.x + cw * 0.5, hcy, &cstyle);

    canvas.draw_text_fast(
        fonts,
        "按剩余时间由近及远排列",
        rect.right() - 22.0,
        hcy,
        &TextStyle::new(13.0, Color::from_hex(0x98A2B4))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::RightCenter),
    );

    // 内部卡片网格（每行最多 5 张，不足 5 张时自适应居中拉伸至最多 240px，视觉匀称）
    let pad_x = 18.0;
    let inner_w = rect.width - pad_x * 2.0;
    let cols = summary.active.len().clamp(1, ACTIVE_COLS);
    let tile_w = ((inner_w - ACTIVE_TILE_GAP * (cols as f32 - 1.0)) / cols as f32).min(248.0);
    let row_total_w = tile_w * cols as f32 + ACTIVE_TILE_GAP * (cols as f32 - 1.0);
    let start_x = rect.x + (rect.width - row_total_w) * 0.5;
    let is_weapon = summary.query.kind == PoolKind::Weapons;

    for (idx, entry) in summary.active.iter().enumerate() {
        let col = idx % ACTIVE_COLS;
        let row = idx / ACTIVE_COLS;
        let tx = start_x + col as f32 * (tile_w + ACTIVE_TILE_GAP);
        let ty = rect.y + 52.0 + row as f32 * (ACTIVE_TILE_H + ACTIVE_TILE_GAP);
        let trect = Rect::new(tx, ty, tile_w, ACTIVE_TILE_H);

        canvas.fill_rounded_rect(trect, Radius::uniform(16.0), Color::rgba(255, 255, 255, 16));
        canvas.stroke_rounded_rect(
            trect,
            Radius::uniform(16.0),
            Stroke::new(1.0, Color::rgba(232, 198, 114, 72)),
        );

        // 头像或武器图标
        let icon = icons.get(&icon_lookup_key(entry));
        let av_d = 62u32;
        let av_x = trect.x + 12.0;
        let av_y = trect.y + (trect.height - av_d as f32) * 0.5;
        draw_portrait_badge(
            canvas,
            fonts,
            icon,
            &entry.name,
            av_x,
            av_y,
            av_d,
            is_weapon,
            Color::from_hex(0xE8C268),
            true,
        );

        let info_x = av_x + av_d as f32 + 10.0;
        let max_w = (trect.right() - 10.0 - info_x).max(60.0);
        canvas.draw_text_fast(
            fonts,
            &entry.name,
            info_x,
            trect.y + 28.0,
            &TextStyle::new(17.0, Color::WHITE)
                .weight(FontWeight::Bold)
                .max_width(max_w)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                .anchor(TextAnchor::LeftCenter),
        );

        let remain_secs = entry
            .active_end
            .map(|e| (e - summary.now).num_seconds().max(0))
            .unwrap_or(0);
        let remain_text = format!("剩 {}", format_compact_duration(remain_secs));
        let remain_color = if remain_secs <= 3 * 86_400 {
            Color::from_hex(0xFCA5A5)
        } else {
            Color::from_hex(0x6EE7B7)
        };
        canvas.draw_text_fast(
            fonts,
            &remain_text,
            info_x,
            trect.y + 55.0,
            &TextStyle::new(14.5, remain_color)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );

        canvas.draw_text_fast(
            fonts,
            &format!("第 {} 次 UP", entry.up_count),
            info_x,
            trect.y + 79.0,
            &TextStyle::new(12.0, Color::from_hex(0x9BA5B8))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );
    }
}

/// 即将开启卡池的单行提示条（仅在存在已排期未来卡池时出现）。
fn draw_upcoming_strip(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    summary: &PoolCardSummary,
    y: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, 58.0);
    draw_fast_porcelain_card(canvas, rect, 16.0, palette);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(16.0),
        Stroke::new(1.1, Color::rgba(59, 130, 206, 110)),
    );
    let cy = rect.y + rect.height * 0.5;
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 14.0, cy - 11.0, 4.0, 22.0),
        Radius::uniform(2.0),
        Color::from_hex(0x2E7FD1),
    );
    let list = summary
        .upcoming
        .iter()
        .map(|e| {
            let secs = e
                .next_start
                .map(|s| (s - summary.now).num_seconds().max(0))
                .unwrap_or(0);
            format!("{}（{}后开启）", e.name, format_compact_duration(secs))
        })
        .collect::<Vec<_>>()
        .join("  ·  ");
    canvas.draw_text_fast(
        fonts,
        &format!("即将开启：{list}"),
        rect.x + 30.0,
        cy,
        &TextStyle::new(16.0, Color::from_hex(0x1E3A5F))
            .weight(FontWeight::Bold)
            .max_width(rect.width - 52.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 })
            .anchor(TextAnchor::LeftCenter),
    );
}

/// 最久未复刻 TOP 3 三列领奖台区。
fn draw_podium_section(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    summary: &PoolCardSummary,
    top3: &[PoolRerunEntry],
    icons: &BTreeMap<String, Image>,
    y: f32,
) {
    let max_days = top3.first().map(|e| e.wait_days(summary.now)).unwrap_or(0);
    draw_section_header(
        canvas,
        fonts,
        y,
        "最久未复刻 · 榜首前三",
        &format!("最久 {max_days} 天"),
        Color::from_hex(0xC83E2B),
        None,
    );

    let card_y = y + SECTION_H;
    let is_weapon = summary.query.kind == PoolKind::Weapons;
    let rank_styles = [
        ("NO.1", Color::from_hex(0xC83E2B), Color::from_hex(0xFFF6F3)),
        ("NO.2", Color::from_hex(0xC97A12), Color::from_hex(0xFFF9EE)),
        ("NO.3", Color::from_hex(0xB47824), Color::from_hex(0xFCF8EF)),
    ];

    for (idx, entry) in top3.iter().enumerate() {
        let (medal, accent, tint) = rank_styles[idx];
        let x = MARGIN_X + idx as f32 * (PODIUM_W + PODIUM_GAP);
        let rect = Rect::new(x, card_y, PODIUM_W, PODIUM_H);

        draw_fast_porcelain_card(canvas, rect, 20.0, palette);
        let fill = LinearGradient::vertical(rect.y, rect.bottom(), Color::WHITE, tint);
        canvas.fill_linear_gradient(rect, Radius::uniform(20.0), &fill);
        canvas.stroke_rounded_rect(
            rect,
            Radius::uniform(20.0),
            Stroke::new(1.4, accent.with_opacity(0.48)),
        );

        // 顶部排名金章胶囊
        let mrect = Rect::new(rect.x + 14.0, rect.y + 12.0, 56.0, 22.0);
        canvas.fill_rounded_rect(mrect, Radius::uniform(11.0), accent);
        canvas.draw_text_fast(
            fonts,
            medal,
            mrect.x + mrect.width * 0.5,
            mrect.y + mrect.height * 0.5,
            &TextStyle::new(12.5, Color::WHITE)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );

        // 左侧大头像 / 武器展框
        let av_d = 80u32;
        let av_x = rect.x + 18.0;
        let av_y = rect.y + 44.0;
        draw_portrait_badge(
            canvas,
            fonts,
            icons.get(&icon_lookup_key(entry)),
            &entry.name,
            av_x,
            av_y,
            av_d,
            is_weapon,
            accent,
            false,
        );

        // 右侧信息与超大未复刻天数
        let ix = av_x + av_d as f32 + 16.0;
        let max_w = rect.right() - 14.0 - ix;
        canvas.draw_text_fast(
            fonts,
            &entry.name,
            ix,
            rect.y + 34.0,
            &TextStyle::new(22.0, Color::from_hex(0x1A2130))
                .weight(FontWeight::Bold)
                .max_width(max_w)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                .anchor(TextAnchor::LeftCenter),
        );

        let days = entry.wait_days(summary.now);
        let dstr = days.to_string();
        let dstyle = TextStyle::new(38.0, accent)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        canvas.draw_text_fast(fonts, &dstr, ix, rect.y + 78.0, &dstyle);
        let dw = fonts.measure_fast(&dstr, &dstyle).width;
        canvas.draw_text_fast(
            fonts,
            "天未复刻",
            ix + dw + 5.0,
            rect.y + 85.0,
            &TextStyle::new(13.5, accent)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );

        let date_str = entry
            .last_end
            .map(|e| e.with_timezone(&Shanghai).format("%Y.%m.%d").to_string())
            .unwrap_or_else(|| "时间未知".to_owned());
        canvas.draw_text_fast(
            fonts,
            &format!("UP {}次  ·  {date_str}", entry.up_count),
            ix,
            rect.y + 114.0,
            &TextStyle::new(12.5, Color::from_hex(0x747E90))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );
    }
}

/// 完整复刻等待榜双列精算卡区。
#[allow(clippy::too_many_arguments)]
fn draw_ledger_section(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    summary: &PoolCardSummary,
    items: &[PoolRerunEntry],
    start_rank: usize,
    max_wait_days: i64,
    icons: &BTreeMap<String, Image>,
    y: f32,
) {
    let unit = if summary.query.kind == PoolKind::Characters {
        "位"
    } else {
        "把"
    };
    draw_section_header(
        canvas,
        fonts,
        y,
        "完整复刻等待榜",
        &format!("共 {} {unit}", summary.waiting.len()),
        Color::from_hex(0xC98D1E),
        Some("红 ≥300天  ·  金 ≥180天  ·  蓝 ≥90天  ·  青 <90天"),
    );

    let grid_y = y + SECTION_H;
    let is_weapon = summary.query.kind == PoolKind::Weapons;

    for (idx, entry) in items.iter().enumerate() {
        let col = idx % 2;
        let row = idx / 2;
        let x = MARGIN_X + col as f32 * (LEDGER_W + LEDGER_GAP_X);
        let cy = grid_y + row as f32 * (LEDGER_H + LEDGER_GAP_Y);
        let rect = Rect::new(x, cy, LEDGER_W, LEDGER_H);

        let days = entry.wait_days(summary.now);
        let urgency = urgency_color(days);

        draw_fast_porcelain_card(canvas, rect, 16.0, palette);
        canvas.stroke_rounded_rect(
            rect,
            Radius::uniform(16.0),
            Stroke::new(1.0, urgency.with_opacity(0.28)),
        );
        // 左侧 3.5px 复刻紧迫度细色条
        canvas.fill_rounded_rect(
            Rect::new(rect.x + 1.0, rect.y + 16.0, 3.5, rect.height - 32.0),
            Radius::uniform(2.0),
            urgency,
        );

        // 排名序号
        let rank = start_rank + idx;
        canvas.draw_text_fast(
            fonts,
            &format!("#{rank:02}"),
            rect.x + 28.0,
            rect.y + rect.height * 0.5,
            &TextStyle::new(14.5, Color::from_hex(0x8A94A6))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );

        // 角色头像或武器展框
        let av_d = 58u32;
        let av_x = rect.x + 50.0;
        let av_y = rect.y + (rect.height - av_d as f32) * 0.5;
        draw_portrait_badge(
            canvas,
            fonts,
            icons.get(&icon_lookup_key(entry)),
            &entry.name,
            av_x,
            av_y,
            av_d,
            is_weapon,
            urgency.with_opacity(0.55),
            false,
        );

        // 中部：名称 + UP次数胶囊 + 等比等待进度轨 + 上次结束日期
        let mx = av_x + av_d as f32 + 14.0;
        let name_style = TextStyle::new(18.5, Color::from_hex(0x1A2130))
            .weight(FontWeight::Bold)
            .max_width(180.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 })
            .anchor(TextAnchor::LeftCenter);
        canvas.draw_text_fast(fonts, &entry.name, mx, rect.y + 24.0, &name_style);
        let nw = fonts
            .measure_fast(&entry.name, &name_style)
            .width
            .min(180.0);

        let up_text = format!("UP {}次", entry.up_count);
        let ustyle = TextStyle::new(11.5, Color::from_hex(0x636E80))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let uw = fonts.measure_fast(&up_text, &ustyle).width + 14.0;
        let urect = Rect::new(mx + nw + 10.0, rect.y + 14.0, uw, 20.0);
        if urect.right() < rect.right() - 102.0 {
            canvas.fill_rounded_rect(urect, Radius::uniform(10.0), Color::rgba(140, 150, 168, 28));
            canvas.draw_text_fast(fonts, &up_text, urect.x + uw * 0.5, rect.y + 24.0, &ustyle);
        }

        // 等比等待进度条
        let bar_w = 246.0;
        let track = Rect::new(mx, rect.y + 44.0, bar_w, 6.0);
        canvas.fill_rounded_rect(track, Radius::uniform(3.0), Color::rgba(208, 204, 194, 96));
        let ratio = (days as f32 / max_wait_days as f32).clamp(0.0, 1.0);
        if ratio > 0.005 {
            let fw = (bar_w * ratio).max(8.0);
            let grad = LinearGradient::horizontal(
                track.x,
                track.x + fw,
                urgency,
                urgency.with_opacity(0.68),
            );
            canvas.fill_linear_gradient(
                Rect::new(track.x, track.y, fw, track.height),
                Radius::uniform(3.0),
                &grad,
            );
        }

        let date_str = entry
            .last_end
            .map(|e| format!("上次结束 {}", e.with_timezone(&Shanghai).format("%Y-%m-%d")))
            .unwrap_or_else(|| "上次结束时间未确认".to_owned());
        canvas.draw_text_fast(
            fonts,
            &date_str,
            mx,
            rect.y + 65.0,
            &TextStyle::new(12.5, Color::from_hex(0x848E9F))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );

        // 右侧醒目天数
        let right_x = rect.right() - 18.0;
        canvas.draw_text_fast(
            fonts,
            "天",
            right_x,
            rect.y + rect.height * 0.5 + 4.0,
            &TextStyle::new(13.5, Color::from_hex(0x747E90))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter),
        );
        canvas.draw_text_fast(
            fonts,
            &days.to_string(),
            right_x - 18.0,
            rect.y + rect.height * 0.5,
            &TextStyle::new(30.0, urgency)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter),
        );
    }
}

/// 分区标题行（左侧色条 + 标题 + 计数胶囊 + 可选右侧图例说明）。
fn draw_section_header(
    canvas: &mut Canvas,
    fonts: &FontBook,
    y: f32,
    title: &str,
    badge: &str,
    accent: Color,
    right_legend: Option<&str>,
) {
    let cy = y + 18.0;
    canvas.fill_rounded_rect(
        Rect::new(MARGIN_X, cy - 11.0, 4.5, 22.0),
        Radius::uniform(2.2),
        accent,
    );
    let tstyle = TextStyle::new(22.0, Color::from_hex(0x1A2130))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, title, MARGIN_X + 15.0, cy, &tstyle);
    let tw = fonts.measure_fast(title, &tstyle).width;

    let bstyle = TextStyle::new(13.5, accent)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let bw = fonts.measure_fast(badge, &bstyle).width + 20.0;
    let brect = Rect::new(MARGIN_X + 28.0 + tw, cy - 13.0, bw, 26.0);
    canvas.fill_rounded_rect(brect, Radius::uniform(13.0), accent.with_opacity(0.12));
    canvas.draw_text_fast(fonts, badge, brect.x + bw * 0.5, cy, &bstyle);

    if let Some(legend) = right_legend {
        canvas.draw_text_fast(
            fonts,
            legend,
            MARGIN_X + CONTENT_W,
            cy,
            &TextStyle::new(12.5, Color::from_hex(0x848E9F))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::RightCenter),
        );
    }
}

/// 绘制角色头像或武器方框图标（武器使用深炭底托增强浅色兵刃轮廓）。
#[allow(clippy::too_many_arguments)]
fn draw_portrait_badge(
    canvas: &mut Canvas,
    fonts: &FontBook,
    icon: Option<&Image>,
    name: &str,
    x: f32,
    y: f32,
    size: u32,
    is_weapon: bool,
    border: Color,
    circular: bool,
) {
    let fsize = size as f32;
    let radius = if circular { fsize * 0.5 } else { 13.0 };
    if let Ok(mut box_canvas) = Canvas::new(size, size, Color::from_hex(0xF3F4F6)) {
        let bg = if is_weapon {
            LinearGradient::vertical(
                0.0,
                fsize,
                Color::from_hex(0x2B313D),
                Color::from_hex(0x181C24),
            )
        } else {
            LinearGradient::vertical(
                0.0,
                fsize,
                Color::from_hex(0xFAF7F0),
                Color::from_hex(0xEDE6D6),
            )
        };
        box_canvas.fill_linear_gradient(Rect::new(0.0, 0.0, fsize, fsize), Radius::ZERO, &bg);
        if let Some(img) = icon {
            let fit = if is_weapon {
                FitMode::Contain
            } else {
                FitMode::Cover
            };
            let pad = if is_weapon { 4u32 } else { 0u32 };
            let target = size.saturating_sub(pad * 2).max(16);
            if let Ok(resized) = img.resize_fit(target, target, fit, ResizeFilter::Lanczos3) {
                let px = ((size as i32 - resized.width() as i32) / 2).max(0);
                let py = ((size as i32 - resized.height() as i32) / 2).max(0);
                box_canvas.paste(&resized, px, py);
            }
        } else {
            let initial = name
                .chars()
                .next()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "鸣".to_owned());
            box_canvas.draw_text_fast(
                fonts,
                &initial,
                fsize * 0.5,
                fsize * 0.5,
                &TextStyle::new(
                    fsize * 0.42,
                    if is_weapon {
                        Color::from_hex(0xFCE29A)
                    } else {
                        Color::from_hex(0x9A6B12)
                    },
                )
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
            );
        }
        box_canvas.round_corners(Radius::uniform(radius));
        let rendered = box_canvas.into_image();
        canvas.paste(&rendered, x.round() as i32, y.round() as i32);
    }
    canvas.stroke_rounded_rect(
        Rect::new(x, y, fsize, fsize),
        Radius::uniform(radius),
        Stroke::new(1.4, border),
    );
}

fn draw_empty_card(canvas: &mut Canvas, fonts: &FontBook, palette: &ElementPalette, y: f32) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, 160.0);
    draw_fast_porcelain_card(canvas, rect, 20.0, palette);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(20.0),
        Stroke::new(1.2, palette.border_gold),
    );
    canvas.draw_text_fast(
        fonts,
        "当前所选类别与星级暂无卡池复刻记录",
        rect.x + rect.width * 0.5,
        rect.y + rect.height * 0.5,
        &TextStyle::new(20.0, Color::from_hex(0x525C6E))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
}

/// 按未复刻天数返回阶梯视觉强调色。
fn urgency_color(days: i64) -> Color {
    if days >= 300 {
        Color::from_hex(0xC83E2B)
    } else if days >= 180 {
        Color::from_hex(0xC98212)
    } else if days >= 90 {
        Color::from_hex(0x336EA8)
    } else {
        Color::from_hex(0x248A78)
    }
}

fn format_compact_duration(seconds: i64) -> String {
    let secs = seconds.max(0);
    if secs >= 86_400 {
        format!("{}天", secs / 86_400)
    } else if secs >= 3_600 {
        format!("{}小时", secs / 3_600)
    } else if secs >= 60 {
        format!("{}分钟", secs / 60)
    } else {
        format!("{secs}秒")
    }
}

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
    for (spread, dy, alpha) in [(4.5_f32, 4.5_f32, 7u8), (2.2, 2.5, 11u8), (0.9, 1.4, 14u8)] {
        canvas.fill_rounded_rect(
            Rect::new(
                rect.x + sx * (spread / 4.5) - spread * 0.35,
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

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{NaiveDateTime, TimeZone};
    use std::path::Path;

    #[test]
    fn renders_empty_pool_card_without_panic() {
        let catalog = Catalog::bundled().expect("加载目录失败");
        let summary = summarize_pools(
            &[],
            PoolQuery {
                kind: PoolKind::Characters,
                star: 5,
            },
            Utc::now(),
            &catalog,
        )
        .expect("汇总空卡池失败");
        let rgba = render_pool_card_rgba(&summary, &BTreeMap::new()).expect("渲染空未复刻卡失败");
        assert_eq!(rgba.width(), CANVAS_WIDTH);
    }

    #[tokio::test]
    #[ignore = "手工预览：拉取真实卡池历史与 Wiki 补全头像并渲染 ww未复刻角色 / 武器预览图"]
    async fn preview_live_pool_cards() {
        let artifact_dir = Path::new(
            "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f",
        );
        let raw_text = std::fs::read_to_string(artifact_dir.join("scratch/pools_live_sample.json"))
            .expect("读取 pools_live_sample.json 失败");
        let rows: Vec<serde_json::Value> = serde_json::from_str(&raw_text).expect("解析 JSON 失败");
        let parse_dt = |s: &str| {
            NaiveDateTime::parse_from_str(s.trim(), "%Y-%m-%d %H:%M:%S")
                .ok()
                .and_then(|n| Shanghai.from_local_datetime(&n).single())
                .map(|t| t.with_timezone(&Utc))
        };
        let pools: Vec<PoolRecord> = rows
            .into_iter()
            .map(|r| {
                let start_s = r
                    .get("start_time")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
                let end_s = r
                    .get("end_time")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
                let str_arr = |k: &str| {
                    r.get(k).and_then(|v| v.as_array()).map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(str::to_owned))
                            .collect::<Vec<_>>()
                    })
                };
                PoolRecord {
                    name: r.get("name").and_then(|v| v.as_str()).map(str::to_owned),
                    title: r.get("title").and_then(|v| v.as_str()).map(str::to_owned),
                    pool_type: r
                        .get("pool_type")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned),
                    bbs_url: None,
                    image_url: None,
                    five_star_ids: str_arr("five_star_ids"),
                    five_star_names: str_arr("five_star_names"),
                    four_star_ids: str_arr("four_star_ids"),
                    four_star_names: str_arr("four_star_names"),
                    starts_at: start_s.as_deref().and_then(parse_dt),
                    ends_at: end_s.as_deref().and_then(parse_dt),
                    start_time_text: start_s,
                    end_time_text: end_s,
                }
            })
            .collect();

        let catalog = Catalog::bundled().expect("加载目录失败");
        let now = Utc::now();
        let summary = summarize_pools(
            &pools,
            PoolQuery {
                kind: PoolKind::Characters,
                star: 5,
            },
            now,
            &catalog,
        )
        .expect("汇总角色未复刻失败");

        // 本地先读 WWUID 头像，缺失的（如 4.0 新角色安娜、莉莉）从库洛 Wiki 1105 自动补全
        let gsuid_av = Path::new(
            "/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource/waves_avatar",
        );
        let mut icons = BTreeMap::new();
        let mut missing_names = Vec::new();
        for entry in summary.all_entries() {
            let key = icon_lookup_key(entry);
            if let Some(id) = entry.id {
                let p = gsuid_av.join(format!("role_head_{id}.png"));
                if let Ok(bytes) = std::fs::read(&p)
                    && let Ok(img) = Image::decode(&bytes)
                {
                    icons.insert(key, img);
                    continue;
                }
            }
            missing_names.push((key, entry.name.clone()));
        }

        if !missing_names.is_empty() {
            let client = reqwest::Client::builder()
                .user_agent("Mozilla/5.0")
                .build()
                .expect("HTTP 客户端失败");
            if let Ok(resp) = client
                .post("https://api.kurobbs.com/wiki/core/catalogue/item/getPage")
                .header("wiki_type", "9")
                .header("source", "h5")
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body("catalogueId=1105&limit=500")
                .send()
                .await
                && let Ok(raw_body) = resp.bytes().await
                && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&raw_body)
                && let Some(recs) = val["data"]["results"]["records"].as_array()
            {
                let mut url_by_name = BTreeMap::new();
                for r in recs {
                    if let (Some(n), Some(u)) = (
                        r.get("name").and_then(|v| v.as_str()),
                        r.pointer("/content/contentUrl").and_then(|v| v.as_str()),
                    ) {
                        url_by_name.insert(n.trim().to_owned(), u.trim().to_owned());
                    }
                }
                for (key, name) in missing_names {
                    if let Some(url) = url_by_name.get(&name)
                        && let Ok(r) = client.get(url).send().await
                        && let Ok(bytes) = r.bytes().await
                        && let Ok(img) = Image::decode(&bytes)
                    {
                        icons.insert(key, img);
                    }
                }
            }
        }

        let rgba = render_pool_card_rgba(&summary, &icons).expect("渲染未复刻角色卡失败");
        eprintln!("未复刻角色卡尺寸: {}x{}", rgba.width(), rgba.height());
        rgba.save(artifact_dir.join("wuwann_unrerun_char_preview.png"))
            .expect("保存未复刻角色预览失败");
    }
}
