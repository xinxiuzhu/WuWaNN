//! `ww海墟信息` / `ww无尽信息` 高定公开关卡情报一图流绘制器（纯 `nuono-canvas`）。
//!
//! 视觉与排版规范（880px 竖长窄画幅 · 零冗余 · 与 `ww海墟` / `ww无尽` 一脉相承）：
//! - 极简顶栏 Hero（122px）：绯红双锚印章 + 期次标题 + 开放周期 + 状态胶囊；
//! - 板块一 · 本期金色信物（5★ 品质）：高清信物图标 + 名称 + 元素/数值彩色高亮效果说明（剔除每条重复的限用次数废话）；
//! - 板块二 · 再生海域（常规 5 关紧凑陈列）：顶部仅展示一次共用焚潮机制，每关头部只标注本关特殊抗性，上下半场以 6 列高清怪物头像与元素角标紧凑排开；
//! - 板块三 · 无尽湍渊（下方绯红巨舰压轴舞台）：展示无尽专属增益与上下半场大头像立式怪物阵容。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Radius, Rect,
    ResizeFilter, Stroke, SvgIcon, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;
use serde_json::Value;

use crate::{
    abyss::tower_schedule_card::{
        SeasonStatusBadge, compute_season_status, draw_defense_corner_badge, json_str, json_u32,
        strip_html_tags,
    },
    charinfo::damage::EnemyDefenseLevel,
    graphics::encode_canvas,
    integrations::public_content::schedules::{ScheduleSnapshot, field},
    render::rich_text::{StyledSpan, element_color, highlight_buff_spans, wrap_styled_spans},
    render::theme::{
        NUM_FONT_FAMILY, draw_nuono_footer_on_dark, element_badge_image, wuwann_font_book,
    },
    wiki::monster::MonsterArchive,
};

const CANVAS_WIDTH: u32 = 880;
const MARGIN_X: f32 = 22.0;
const TOP_Y: f32 = 22.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

const HERO_H: f32 = 122.0;
const SECTION_GAP: f32 = 16.0;
const CROWN_H: f32 = 56.0;
const ENDLESS_CROWN_H: f32 = 62.0;

const MAX_SLASH_ICON_URLS: usize = 96;
const REGULAR_MONSTER_COLS: usize = 6;

fn slash_schedule_bg() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let dyn_img = image::load_from_memory(include_bytes!(
                "../../assets/rank/bg_endless_rank_hero.jpg"
            ))
            .ok()?;
            let blurred = image::imageops::fast_blur(&dyn_img.to_rgba8(), 8.0);
            Image::from_rgba8(blurred.width(), blurred.height(), blurred.into_raw()).ok()
        })
        .as_ref()
}

use super::slash_assets::{art_stage_header, icon_anchor_stamp, icon_endless_infinity};

/// 金色信物条目（品质 ≥ 5）。
#[derive(Clone, Debug)]
pub(crate) struct SlashScheduleToken {
    pub name: String,
    pub icon_url: Option<String>,
    pub desc: String,
}

/// 海墟怪物条目。
#[derive(Clone, Debug)]
pub(crate) struct SlashScheduleMonster {
    pub name: String,
    pub icon_url: Option<String>,
    pub element_id: Option<u32>,
    pub element_name: Option<String>,
    pub defense_level: EnemyDefenseLevel,
}

/// 单个半场（上半 / 下半）。
#[derive(Clone, Debug)]
pub(crate) struct SlashScheduleHalf {
    pub label: String,
    pub energy_hint: Option<String>,
    pub monsters: Vec<SlashScheduleMonster>,
}

/// 海墟 / 无尽单关。
#[derive(Clone, Debug)]
pub(crate) struct SlashScheduleLevel {
    pub title: String,
    pub stage_buffs: Vec<String>,
    pub halves: Vec<SlashScheduleHalf>,
}

/// 整图海墟/无尽公开情报视图数据。
#[derive(Clone, Debug)]
pub(crate) struct SlashScheduleCardData {
    pub season_id: u32,
    pub period_text: String,
    pub status: SeasonStatusBadge,
    pub shared_mechanic: Option<String>,
    pub endless_mechanic: Option<String>,
    pub tokens: Vec<SlashScheduleToken>,
    pub regular_levels: Vec<SlashScheduleLevel>,
    pub endless_levels: Vec<SlashScheduleLevel>,
}

/// 收集本图所有不重复的信物与怪物图标 URL（上限 96 个）。
pub(crate) fn collect_slash_icon_urls(data: &SlashScheduleCardData) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut urls = Vec::new();
    for tok in &data.tokens {
        if let Some(url) = &tok.icon_url
            && !url.is_empty()
            && seen.insert(url.clone())
        {
            urls.push(url.clone());
        }
    }
    for lvl in data.endless_levels.iter().chain(data.regular_levels.iter()) {
        for half in &lvl.halves {
            for m in &half.monsters {
                if let Some(url) = &m.icon_url
                    && !url.is_empty()
                    && seen.insert(url.clone())
                {
                    urls.push(url.clone());
                    if urls.len() >= MAX_SLASH_ICON_URLS {
                        return urls;
                    }
                }
            }
        }
    }
    urls
}

/// 从 `ScheduleSnapshot` 构建海墟与无尽公开情报视图数据。
pub(crate) fn build_slash_schedule_data(
    snapshot: &ScheduleSnapshot,
    now: DateTime<Utc>,
) -> Result<SlashScheduleCardData> {
    let detail = &snapshot.detail;
    ensure!(detail.is_object(), "海墟公开关卡详情不是对象");

    // 1. 解析高品质金色信物（品质 ≥ 5）
    let mut tokens = Vec::new();
    if let Some(arr) = field(detail, "BuffItems").and_then(Value::as_array) {
        for bi in arr {
            let item = field(bi, "Item").filter(|v| !v.is_null());
            let quality = item
                .and_then(|i| json_u32(field(i, "QualityId")))
                .unwrap_or(0);
            if quality < 5 {
                continue;
            }
            let item_id = json_u32(field(bi, "ItemId"));
            let name = item
                .and_then(|i| json_str(field(i, "Name")))
                .unwrap_or_else(|| "金色信物".to_owned());
            let icon_url = item
                .and_then(|i| {
                    json_str(field(i, "Icon"))
                        .or_else(|| json_str(field(i, "IconMiddle")))
                        .or_else(|| json_str(field(i, "IconSmall")))
                })
                .filter(|s| !s.is_empty());

            let raw_desc = item_id
                .and_then(|id| snapshot.items.entries.get(&id))
                .and_then(|opt| opt.as_deref())
                .map(strip_html_tags)
                .map(|s| strip_token_usage_boilerplate(&s))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "信物效果暂缺".to_owned());

            tokens.push(SlashScheduleToken {
                name,
                icon_url,
                desc: raw_desc,
            });
        }
    }

    // 2. 解析关卡与上下半场（海墟接口不含 Def 字段，按怪物 ID 离线查本地怪物档案补齐防御档位）
    let monster_archive = MonsterArchive::bundled().ok();
    let mut regular_levels = Vec::new();
    let mut endless_levels = Vec::new();
    let mut shared_mechanic: Option<String> = None;
    let mut endless_mechanic: Option<String> = None;

    if let Some(levels) = field(detail, "Levels").and_then(Value::as_array) {
        for lvl in levels {
            let title = json_str(field(lvl, "Title")).unwrap_or_else(|| "未知海域".to_owned());
            let is_endless = field(lvl, "EndLess")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || title.contains("无尽");
            let desc_clean = json_str(field(lvl, "Desc"))
                .map(|s| strip_html_tags(&s))
                .filter(|s| !s.is_empty());

            if is_endless {
                if endless_mechanic.is_none()
                    && let Some(d) = desc_clean.as_deref()
                {
                    endless_mechanic = extract_endless_unique_line(d);
                }
            } else if shared_mechanic.is_none() {
                shared_mechanic = desc_clean;
            }

            let mut stage_buff_set = BTreeSet::new();
            let mut stage_buffs = Vec::new();
            let mut halves = Vec::new();

            if let Some(stages) = field(lvl, "Stages").and_then(Value::as_array) {
                for (si, st) in stages.iter().enumerate() {
                    if let Some(buffs) = field(st, "Buffs").and_then(Value::as_array) {
                        for b in buffs {
                            let bd = json_str(field(b, "Desc"))
                                .or_else(|| json_str(field(b, "Name")))
                                .map(|s| strip_html_tags(&s))
                                .unwrap_or_default();
                            if !bd.is_empty() && stage_buff_set.insert(bd.clone()) {
                                stage_buffs.push(bd);
                            }
                        }
                    }

                    let energy_hint = json_str(field(st, "DungeonDesc"))
                        .map(|s| strip_html_tags(&s))
                        .and_then(|s| compact_energy_hint(&s));

                    let mut monsters = Vec::new();
                    if let Some(m_arr) = field(st, "Monsters").and_then(Value::as_array) {
                        for m in m_arr {
                            let monster_id = json_u32(field(m, "Id"));
                            let name =
                                json_str(field(m, "Name")).unwrap_or_else(|| "未知敌方".to_owned());
                            let icon_url = json_str(field(m, "Icon")).filter(|s| !s.is_empty());
                            let first_e = field(m, "Elements")
                                .and_then(Value::as_array)
                                .and_then(|e| e.first());
                            let element_id = first_e.and_then(|e| json_u32(field(e, "Id")));
                            let element_name = first_e.and_then(|e| json_str(field(e, "Name")));
                            let defense_level = monster_archive
                                .as_ref()
                                .and_then(|arch| {
                                    monster_id
                                        .and_then(|id| arch.defense_level(id))
                                        .or_else(|| arch.defense_level_by_name(&name))
                                })
                                .unwrap_or(EnemyDefenseLevel::Normal);
                            monsters.push(SlashScheduleMonster {
                                name,
                                icon_url,
                                element_id,
                                element_name,
                                defense_level,
                            });
                        }
                    }

                    let label = match si {
                        0 => "上半".to_owned(),
                        1 => "下半".to_owned(),
                        n => format!("第{}场", n + 1),
                    };
                    halves.push(SlashScheduleHalf {
                        label,
                        energy_hint,
                        monsters,
                    });
                }
            }

            let level = SlashScheduleLevel {
                title,
                stage_buffs,
                halves,
            };
            if is_endless {
                endless_levels.push(level);
            } else {
                regular_levels.push(level);
            }
        }
    }

    ensure!(
        !tokens.is_empty() || !regular_levels.is_empty() || !endless_levels.is_empty(),
        "本期海墟公开关卡为空"
    );

    let start = snapshot.season.start.as_deref().unwrap_or("未知");
    let finish = snapshot.season.finish.as_deref().unwrap_or("未知");
    let period_text = format!("{start} — {finish}");
    let status = compute_season_status(
        snapshot.season.start.as_deref(),
        snapshot.season.finish.as_deref(),
        snapshot.season.declared_current,
        now,
    );

    Ok(SlashScheduleCardData {
        season_id: snapshot.season.id,
        period_text,
        status,
        shared_mechanic,
        endless_mechanic,
        tokens,
        regular_levels,
        endless_levels,
    })
}

/// 剥离每件金色信物末尾一模一样的「该信物在冥歌海墟中最多使用2次。」废话。
fn strip_token_usage_boilerplate(text: &str) -> String {
    if let Some(pos) = text.find("该信物在冥歌海墟中") {
        text[..pos].trim().to_owned()
    } else {
        text.trim().to_owned()
    }
}

/// 从无尽说明中提炼区别于常规关的独特增伤规则（剔除与信物栏重复的「无限次携带」废话）。
fn extract_endless_unique_line(desc: &str) -> Option<String> {
    let mut kept = Vec::new();
    for seg in desc.split('。') {
        let s = seg.trim();
        if s.is_empty() {
            continue;
        }
        if s.contains("焚烬")
            || s.contains("焚潮")
            || s.contains("失谐")
            || s.contains("无限次携带")
        {
            continue;
        }
        kept.push(format!("{s}。"));
    }
    if kept.is_empty() {
        None
    } else {
        Some(kept.join(" "))
    }
}

fn compact_energy_hint(desc: &str) -> Option<String> {
    if desc.contains("协奏能量") {
        Some("协奏满".to_owned())
    } else if desc.contains("共鸣能量") {
        Some("共鸣满".to_owned())
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// 布局测算
// ---------------------------------------------------------------------------

struct TokenCardLayout {
    height: f32,
    lines: Vec<Vec<StyledSpan>>,
}

struct SlashLayout {
    tokens_h: f32,
    token_cards: Vec<TokenCardLayout>,
    regular_h: f32,
    shared_mech_lines: Vec<Vec<StyledSpan>>,
    shared_mech_h: f32,
    regular_level_heights: Vec<f32>,
    endless_h: f32,
    endless_note_lines: Vec<Vec<StyledSpan>>,
    endless_note_h: f32,
    endless_half_heights: Vec<Vec<f32>>,
}

fn measure_slash_layout(fonts: &FontBook, data: &SlashScheduleCardData) -> SlashLayout {
    let inner_w = CONTENT_W - 28.0;

    // 1. 金色信物板块
    let mut token_cards = Vec::with_capacity(data.tokens.len());
    let mut tokens_body = 12.0;
    for tok in &data.tokens {
        let spans = highlight_buff_spans(&tok.desc, Color::from_hex(0xB87310));
        let lines = wrap_styled_spans(fonts, &spans, 13.5, inner_w - 94.0);
        let h = (32.0 + lines.len() as f32 * 20.5 + 10.0).max(74.0);
        tokens_body += h + 8.0;
        token_cards.push(TokenCardLayout { height: h, lines });
    }
    let tokens_h = if data.tokens.is_empty() {
        0.0
    } else {
        CROWN_H + tokens_body + 6.0
    };

    // 2. 再生海域板块
    let (shared_mech_lines, shared_mech_h) = if let Some(mech) = &data.shared_mechanic {
        let spans = highlight_buff_spans(mech, Color::from_hex(0x2352B8));
        let lines = wrap_styled_spans(fonts, &spans, 13.2, inner_w - 34.0);
        let h = 18.0 + lines.len() as f32 * 20.0;
        (lines, h)
    } else {
        (Vec::new(), 0.0)
    };

    let mut regular_level_heights = Vec::with_capacity(data.regular_levels.len());
    let mut regular_body = 12.0;
    if shared_mech_h > 0.0 {
        regular_body += shared_mech_h + 10.0;
    }
    for lvl in &data.regular_levels {
        let mut lh = 34.0 + 8.0; // 关卡标题条 + 底部留白
        for half in &lvl.halves {
            let rows = half.monsters.len().max(1).div_ceil(REGULAR_MONSTER_COLS);
            lh += rows as f32 * 76.0 + rows.saturating_sub(1) as f32 * 6.0 + 10.0;
        }
        regular_level_heights.push(lh);
        regular_body += lh + 9.0;
    }
    let regular_h = if data.regular_levels.is_empty() {
        0.0
    } else {
        CROWN_H + regular_body + 5.0
    };

    // 3. 无尽湍渊板块（压轴）
    let (endless_note_lines, endless_note_h) = if let Some(mech) = &data.endless_mechanic {
        let spans = highlight_buff_spans(mech, Color::from_hex(0xB82E4A));
        let lines = wrap_styled_spans(fonts, &spans, 13.8, inner_w - 34.0);
        let h = 18.0 + lines.len() as f32 * 21.0;
        (lines, h)
    } else {
        (Vec::new(), 0.0)
    };

    let mut endless_half_heights = Vec::with_capacity(data.endless_levels.len());
    let mut endless_body = 12.0;
    if endless_note_h > 0.0 {
        endless_body += endless_note_h + 10.0;
    }
    for lvl in &data.endless_levels {
        let mut hhs = Vec::with_capacity(lvl.halves.len());
        for half in &lvl.halves {
            let rows = half.monsters.len().max(1).div_ceil(4);
            let hh = rows as f32 * 120.0 + rows.saturating_sub(1) as f32 * 8.0 + 16.0;
            hhs.push(hh);
            endless_body += hh + 9.0;
        }
        endless_half_heights.push(hhs);
    }
    let endless_h = if data.endless_levels.is_empty() {
        0.0
    } else {
        ENDLESS_CROWN_H + endless_body + 5.0
    };

    SlashLayout {
        tokens_h,
        token_cards,
        regular_h,
        shared_mech_lines,
        shared_mech_h,
        regular_level_heights,
        endless_h,
        endless_note_lines,
        endless_note_h,
        endless_half_heights,
    }
}

// ---------------------------------------------------------------------------
// 主绘制入口
// ---------------------------------------------------------------------------

pub(crate) fn render_slash_schedule_card_with_output(
    data: &SlashScheduleCardData,
    icons: &BTreeMap<String, Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let fonts = wuwann_font_book();
    let layout = measure_slash_layout(fonts, data);

    let mut total_h = TOP_Y + HERO_H;
    if layout.tokens_h > 0.0 {
        total_h += SECTION_GAP + layout.tokens_h;
    }
    if layout.regular_h > 0.0 {
        total_h += SECTION_GAP + layout.regular_h;
    }
    if layout.endless_h > 0.0 {
        total_h += SECTION_GAP + layout.endless_h;
    }
    let footer_y = total_h + 22.0;
    let canvas_h = (footer_y + 50.0).ceil() as u32;

    let mut canvas = Canvas::new(CANVAS_WIDTH, canvas_h, Color::from_hex(0x101829))?;
    draw_slash_backdrop(&mut canvas);

    draw_slash_hero(&mut canvas, fonts, data, TOP_Y);
    let mut cur_y = TOP_Y + HERO_H;

    if layout.tokens_h > 0.0 {
        cur_y += SECTION_GAP;
        draw_tokens_panel(
            &mut canvas,
            fonts,
            &data.tokens,
            &layout.token_cards,
            icons,
            Rect::new(MARGIN_X, cur_y, CONTENT_W, layout.tokens_h),
        );
        cur_y += layout.tokens_h;
    }

    if layout.regular_h > 0.0 {
        cur_y += SECTION_GAP;
        draw_regular_levels_panel(
            &mut canvas,
            fonts,
            &data.regular_levels,
            &layout.shared_mech_lines,
            layout.shared_mech_h,
            &layout.regular_level_heights,
            icons,
            Rect::new(MARGIN_X, cur_y, CONTENT_W, layout.regular_h),
        );
        cur_y += layout.regular_h;
    }

    if layout.endless_h > 0.0 {
        cur_y += SECTION_GAP;
        draw_endless_panel(
            &mut canvas,
            fonts,
            &data.endless_levels,
            &layout.endless_note_lines,
            layout.endless_note_h,
            &layout.endless_half_heights,
            icons,
            Rect::new(MARGIN_X, cur_y, CONTENT_W, layout.endless_h),
        );
    }

    draw_nuono_footer_on_dark(&mut canvas, MARGIN_X, footer_y, CONTENT_W);

    encode_canvas(canvas, output)
}

fn draw_slash_backdrop(canvas: &mut Canvas) {
    let w = canvas.width();
    let h = canvas.height();
    let full = Rect::new(0.0, 0.0, w as f32, h as f32);
    let base = LinearGradient::vertical(
        0.0,
        h as f32,
        Color::from_hex(0x0D1628),
        Color::from_hex(0x1E1226),
    );
    canvas.fill_linear_gradient(full, Radius::ZERO, &base);
    if let Some(bg) = slash_schedule_bg()
        && let Ok(resized) = bg.resize_fit(w, h, FitMode::Cover, ResizeFilter::Lanczos3)
    {
        canvas.paste(&resized, 0, 0);
    }
    canvas.fill_rect(full, Color::rgba(14, 18, 34, 120));

    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}">
  <rect x="12" y="12" width="{iw}" height="{ih}" rx="24" fill="none" stroke="#C8DCFF" stroke-opacity="0.26" stroke-width="1.2"/>
</svg>"##,
        iw = w.saturating_sub(24),
        ih = h.saturating_sub(24),
    );
    if let Ok(icon) = SvgIcon::from_viewbox_padded(svg.as_bytes(), w, h, 0.0) {
        canvas.paste_svg(&icon, 0, 0);
    }
}

fn draw_slash_hero(canvas: &mut Canvas, fonts: &FontBook, data: &SlashScheduleCardData, y: f32) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, HERO_H);
    let r = Radius::uniform(20.0);

    let bg = LinearGradient::horizontal(
        rect.x,
        rect.right(),
        Color::rgba(16, 28, 52, 232),
        Color::rgba(48, 18, 34, 224),
    );
    canvas.fill_linear_gradient(rect, r, &bg);
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.2, Color::rgba(182, 214, 255, 86)));

    let emb_sz = 82.0;
    let emb_rect = Rect::new(
        rect.x + 20.0,
        rect.y + (HERO_H - emb_sz) * 0.5,
        emb_sz,
        emb_sz,
    );
    canvas.fill_rounded_rect(
        emb_rect,
        Radius::uniform(18.0),
        Color::rgba(255, 255, 255, 16),
    );
    canvas.stroke_rounded_rect(
        emb_rect,
        Radius::uniform(18.0),
        Stroke::new(1.1, Color::rgba(232, 188, 132, 110)),
    );
    if let Some(anchor) = icon_anchor_stamp(true).or_else(|| icon_anchor_stamp(false))
        && let Ok(resized) = anchor.resize_fit(68, 68, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let ox = emb_rect.x + (emb_sz - resized.width() as f32) * 0.5;
        let oy = emb_rect.y + (emb_sz - resized.height() as f32) * 0.5;
        canvas.paste(&resized, ox.round() as i32, oy.round() as i32);
    }

    let tx = emb_rect.right() + 20.0;
    let mid_y = rect.y + HERO_H * 0.5;
    canvas.draw_text_fast(
        fonts,
        &format!("第 {} 期 · 冥歌海墟", data.season_id),
        tx,
        mid_y - 16.0,
        &TextStyle::new(34.0, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("开放周期  {}", data.period_text),
        tx,
        mid_y + 22.0,
        &TextStyle::new(14.5, Color::rgba(222, 232, 250, 218))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    let st_style = TextStyle::new(13.8, data.status.text)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let st_w = fonts.measure_fast(&data.status.label, &st_style).width + 28.0;
    let st_rect = Rect::new(rect.right() - 22.0 - st_w, mid_y - 16.0, st_w, 32.0);
    canvas.fill_rounded_rect(st_rect, Radius::uniform(16.0), data.status.fill);
    canvas.stroke_rounded_rect(
        st_rect,
        Radius::uniform(16.0),
        Stroke::new(1.0, data.status.stroke),
    );
    canvas.draw_text_fast(
        fonts,
        &data.status.label,
        st_rect.x + st_w * 0.5,
        st_rect.y + 16.0,
        &st_style,
    );
}

fn draw_section_crown(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    title: &str,
    right_note: &str,
    is_endless: bool,
) {
    let top_r = Radius::new(20.0, 20.0, 0.0, 0.0);
    let bg_img = art_stage_header(is_endless);
    if let Some(img) = bg_img
        && let Ok(resized) = img.resize_fit(
            rect.width.round() as u32,
            rect.height.round() as u32,
            FitMode::Cover,
            ResizeFilter::Lanczos3,
        )
        && let Ok(mut cc) = Canvas::new(
            rect.width.round() as u32,
            rect.height.round() as u32,
            Color::TRANSPARENT,
        )
    {
        cc.paste(&resized, 0, 0);
        cc.round_corners(top_r);
        canvas.paste(&cc.into_image(), rect.x as i32, rect.y as i32);
    }

    let veil = if is_endless {
        LinearGradient::horizontal(
            rect.x,
            rect.right(),
            Color::rgba(62, 16, 28, 214),
            Color::rgba(36, 14, 34, 178),
        )
    } else {
        LinearGradient::horizontal(
            rect.x,
            rect.right(),
            Color::rgba(16, 36, 68, 218),
            Color::rgba(20, 28, 56, 182),
        )
    };
    canvas.fill_linear_gradient(rect, top_r, &veil);
    canvas.fill_rect(
        Rect::new(rect.x, rect.bottom() - 2.0, rect.width, 2.0),
        if is_endless {
            Color::from_hex(0xD89B38)
        } else {
            Color::from_hex(0x4E8CD8)
        },
    );

    let emblem = if is_endless {
        icon_endless_infinity()
    } else {
        icon_anchor_stamp(false)
    };
    let e_sz = if is_endless { 36u32 } else { 32u32 };
    let ex = rect.x + 16.0;
    let mid_y = rect.y + rect.height * 0.5;
    if let Some(img) = emblem
        && let Ok(resized) = img.resize_fit(e_sz, e_sz, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(
            &resized,
            ex as i32,
            (mid_y - resized.height() as f32 * 0.5).round() as i32,
        );
    }

    canvas.draw_text_fast(
        fonts,
        title,
        ex + e_sz as f32 + 10.0,
        mid_y,
        &TextStyle::new(if is_endless { 22.0 } else { 19.5 }, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    if !right_note.is_empty() {
        canvas.draw_text_fast(
            fonts,
            right_note,
            rect.right() - 16.0,
            mid_y,
            &TextStyle::new(12.8, Color::rgba(236, 240, 255, 220))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::RightCenter),
        );
    }
}

fn draw_tokens_panel(
    canvas: &mut Canvas,
    fonts: &FontBook,
    tokens: &[SlashScheduleToken],
    layouts: &[TokenCardLayout],
    icons: &BTreeMap<String, Image>,
    rect: Rect,
) {
    let r = Radius::uniform(20.0);
    canvas.fill_rounded_rect(rect, r, Color::from_hex(0xF8F9FC));
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.3, Color::rgba(194, 212, 242, 180)));

    draw_section_crown(
        canvas,
        fonts,
        Rect::new(rect.x, rect.y, rect.width, CROWN_H),
        "本期金色信物",
        "常规关限用 2 次 · 无尽无限携带",
        false,
    );

    let ix = rect.x + 14.0;
    let iw = rect.width - 28.0;
    let mut y = rect.y + CROWN_H + 12.0;

    for (tok, tl) in tokens.iter().zip(layouts.iter()) {
        let cr = Rect::new(ix, y, iw, tl.height);
        canvas.fill_rounded_rect(cr, Radius::uniform(13.0), Color::from_hex(0xFFFDF7));
        canvas.stroke_rounded_rect(
            cr,
            Radius::uniform(13.0),
            Stroke::new(1.1, Color::rgba(222, 174, 72, 145)),
        );

        let icon_sz = 56.0;
        let ir = Rect::new(
            cr.x + 10.0,
            cr.y + (cr.height - icon_sz) * 0.5,
            icon_sz,
            icon_sz,
        );
        let ibg = LinearGradient::vertical(
            ir.y,
            ir.bottom(),
            Color::from_hex(0x3E301B),
            Color::from_hex(0x1D1812),
        );
        canvas.fill_linear_gradient(ir, Radius::uniform(11.0), &ibg);
        if let Some(url) = &tok.icon_url
            && let Some(img) = icons.get(url)
            && let Ok(resized) = img.resize_fit(50, 50, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            let ox = ir.x + (icon_sz - resized.width() as f32) * 0.5;
            let oy = ir.y + (icon_sz - resized.height() as f32) * 0.5;
            canvas.paste(&resized, ox.round() as i32, oy.round() as i32);
        }
        canvas.stroke_rounded_rect(
            ir,
            Radius::uniform(11.0),
            Stroke::new(1.2, Color::rgba(232, 182, 72, 185)),
        );

        let tx = ir.right() + 14.0;
        canvas.draw_text_fast(
            fonts,
            &tok.name,
            tx,
            cr.y + 20.0,
            &TextStyle::new(16.0, Color::from_hex(0x1B253A))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );

        let mut ly = cr.y + 34.0;
        for line in &tl.lines {
            let mut x = tx;
            for span in line {
                let st = TextStyle::new(13.5, span.color)
                    .weight(if span.bold {
                        FontWeight::Bold
                    } else {
                        FontWeight::Medium
                    })
                    .anchor(TextAnchor::LeftTop);
                canvas.draw_text_fast(fonts, &span.text, x, ly, &st);
                x += fonts.measure_fast(&span.text, &st).width;
            }
            ly += 20.5;
        }
        y += tl.height + 8.0;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_regular_levels_panel(
    canvas: &mut Canvas,
    fonts: &FontBook,
    levels: &[SlashScheduleLevel],
    shared_mech_lines: &[Vec<StyledSpan>],
    shared_mech_h: f32,
    level_heights: &[f32],
    icons: &BTreeMap<String, Image>,
    rect: Rect,
) {
    let r = Radius::uniform(20.0);
    canvas.fill_rounded_rect(rect, r, Color::from_hex(0xF7F9FC));
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.3, Color::rgba(186, 206, 238, 180)));

    draw_section_crown(
        canvas,
        fonts,
        Rect::new(rect.x, rect.y, rect.width, CROWN_H),
        "再生海域",
        "上半协奏满 · 下半共鸣满",
        false,
    );

    let ix = rect.x + 14.0;
    let iw = rect.width - 28.0;
    let mut cur_y = rect.y + CROWN_H + 12.0;

    if shared_mech_h > 0.0 {
        let mr = Rect::new(ix, cur_y, iw, shared_mech_h);
        canvas.fill_rounded_rect(mr, Radius::uniform(11.0), Color::from_hex(0xEEF4FC));
        canvas.stroke_rounded_rect(
            mr,
            Radius::uniform(11.0),
            Stroke::new(1.0, Color::rgba(128, 168, 228, 120)),
        );
        canvas.fill_rounded_rect(
            Rect::new(mr.x, mr.y + 7.0, 4.0, mr.height - 14.0),
            Radius::uniform(2.0),
            Color::from_hex(0x3B72C8),
        );
        let mut ly = mr.y + 9.0;
        for line in shared_mech_lines {
            let mut x = mr.x + 16.0;
            for span in line {
                let st = TextStyle::new(13.2, span.color)
                    .weight(if span.bold {
                        FontWeight::Bold
                    } else {
                        FontWeight::Medium
                    })
                    .anchor(TextAnchor::LeftTop);
                canvas.draw_text_fast(fonts, &span.text, x, ly, &st);
                x += fonts.measure_fast(&span.text, &st).width;
            }
            ly += 20.0;
        }
        cur_y += shared_mech_h + 10.0;
    }

    for (lvl, &lh) in levels.iter().zip(level_heights.iter()) {
        let lr = Rect::new(ix, cur_y, iw, lh);
        canvas.fill_rounded_rect(lr, Radius::uniform(13.0), Color::WHITE);
        canvas.stroke_rounded_rect(
            lr,
            Radius::uniform(13.0),
            Stroke::new(1.0, Color::from_hex(0xDFE6F2)),
        );

        // 关卡顶栏
        let head_h = 34.0;
        canvas.fill_rounded_rect(
            Rect::new(lr.x, lr.y, lr.width, head_h),
            Radius::new(13.0, 13.0, 0.0, 0.0),
            Color::rgba(56, 108, 196, 14),
        );
        canvas.fill_rect(
            Rect::new(lr.x + 10.0, lr.y + head_h, lr.width - 20.0, 1.0),
            Color::rgba(176, 190, 214, 80),
        );

        canvas.draw_text_fast(
            fonts,
            &lvl.title,
            lr.x + 14.0,
            lr.y + 17.0,
            &TextStyle::new(15.5, Color::from_hex(0x1A2842))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );

        // 本关抗性胶囊（有才显示，只显示一次）
        if let Some(buff_txt) = lvl.stage_buffs.first() {
            let col = infer_element_color_from_text(buff_txt);
            let bs = TextStyle::new(11.8, col)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center);
            let bw = fonts.measure_fast(buff_txt, &bs).width + 18.0;
            let br = Rect::new(lr.right() - 12.0 - bw, lr.y + 7.0, bw, 20.0);
            canvas.fill_rounded_rect(
                br,
                Radius::uniform(6.0),
                Color::rgba(col.r, col.g, col.b, 26),
            );
            canvas.stroke_rounded_rect(
                br,
                Radius::uniform(6.0),
                Stroke::new(0.8, Color::rgba(col.r, col.g, col.b, 95)),
            );
            canvas.draw_text_fast(fonts, buff_txt, br.x + bw * 0.5, br.y + 10.0, &bs);
        }

        // 上半 / 下半紧凑怪物格
        let mut hy = lr.y + head_h + 6.0;
        for (hi, half) in lvl.halves.iter().enumerate() {
            if hi > 0 {
                canvas.fill_rect(
                    Rect::new(lr.x + 12.0, hy - 3.0, lr.width - 24.0, 1.0),
                    Color::rgba(200, 210, 228, 85),
                );
            }
            let rows = half.monsters.len().max(1).div_ceil(REGULAR_MONSTER_COLS);
            let hh = rows as f32 * 76.0 + rows.saturating_sub(1) as f32 * 6.0;

            // 左侧半场小徽章
            let tag_bg = if hi == 0 {
                Color::from_hex(0x3669C2)
            } else {
                Color::from_hex(0x6C4EB8)
            };
            let tr = Rect::new(lr.x + 12.0, hy + (hh - 24.0) * 0.5, 42.0, 24.0);
            canvas.fill_rounded_rect(tr, Radius::uniform(6.5), tag_bg);
            canvas.draw_text_fast(
                fonts,
                &half.label,
                tr.x + 21.0,
                tr.y + 12.0,
                &TextStyle::new(11.5, Color::WHITE)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );

            let gx = tr.right() + 10.0;
            let gw = lr.right() - 12.0 - gx;
            let gap_x = 6.0;
            let cell_w =
                (gw - gap_x * (REGULAR_MONSTER_COLS - 1) as f32) / REGULAR_MONSTER_COLS as f32;

            for (mi, m) in half.monsters.iter().enumerate() {
                let r_idx = mi / REGULAR_MONSTER_COLS;
                let c_idx = mi % REGULAR_MONSTER_COLS;
                let cx = gx + c_idx as f32 * (cell_w + gap_x);
                let cy = hy + r_idx as f32 * (76.0 + 6.0);
                draw_compact_monster_cell(canvas, fonts, m, icons, Rect::new(cx, cy, cell_w, 74.0));
            }
            hy += hh + 10.0;
        }
        cur_y += lh + 9.0;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_endless_panel(
    canvas: &mut Canvas,
    fonts: &FontBook,
    levels: &[SlashScheduleLevel],
    note_lines: &[Vec<StyledSpan>],
    note_h: f32,
    half_heights: &[Vec<f32>],
    icons: &BTreeMap<String, Image>,
    rect: Rect,
) {
    let r = Radius::uniform(20.0);
    canvas.fill_rounded_rect(rect, r, Color::from_hex(0xFAF7FA));
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.4, Color::rgba(232, 174, 188, 190)));

    draw_section_crown(
        canvas,
        fonts,
        Rect::new(rect.x, rect.y, rect.width, ENDLESS_CROWN_H),
        "无尽湍渊",
        "无限波次 · 双半场",
        true,
    );

    let ix = rect.x + 14.0;
    let iw = rect.width - 28.0;
    let mut cur_y = rect.y + ENDLESS_CROWN_H + 12.0;

    if note_h > 0.0 {
        let nr = Rect::new(ix, cur_y, iw, note_h);
        canvas.fill_rounded_rect(nr, Radius::uniform(11.0), Color::from_hex(0xFAF0F3));
        canvas.stroke_rounded_rect(
            nr,
            Radius::uniform(11.0),
            Stroke::new(1.0, Color::rgba(218, 136, 156, 125)),
        );
        canvas.fill_rounded_rect(
            Rect::new(nr.x, nr.y + 7.0, 4.0, nr.height - 14.0),
            Radius::uniform(2.0),
            Color::from_hex(0xC43652),
        );
        let mut ly = nr.y + 9.0;
        for line in note_lines {
            let mut x = nr.x + 16.0;
            for span in line {
                let st = TextStyle::new(13.8, span.color)
                    .weight(if span.bold {
                        FontWeight::Bold
                    } else {
                        FontWeight::Medium
                    })
                    .anchor(TextAnchor::LeftTop);
                canvas.draw_text_fast(fonts, &span.text, x, ly, &st);
                x += fonts.measure_fast(&span.text, &st).width;
            }
            ly += 21.0;
        }
        cur_y += note_h + 10.0;
    }

    for (lvl, hhs) in levels.iter().zip(half_heights.iter()) {
        for (hi, (half, &hh)) in lvl.halves.iter().zip(hhs.iter()).enumerate() {
            let hr = Rect::new(ix, cur_y, iw, hh);
            canvas.fill_rounded_rect(hr, Radius::uniform(13.0), Color::WHITE);
            canvas.stroke_rounded_rect(
                hr,
                Radius::uniform(13.0),
                Stroke::new(1.1, Color::rgba(222, 186, 198, 155)),
            );

            // 左侧半场标识柱（82px）
            let left_w = 82.0;
            canvas.fill_rounded_rect(
                Rect::new(hr.x, hr.y, left_w, hr.height),
                Radius::new(13.0, 0.0, 0.0, 13.0),
                Color::rgba(196, 54, 82, 16),
            );
            canvas.fill_rect(
                Rect::new(hr.x + left_w, hr.y + 8.0, 1.0, hr.height - 16.0),
                Color::rgba(216, 178, 190, 100),
            );
            let lcx = hr.x + left_w * 0.5;
            let lmy = hr.y + hr.height * 0.5;
            let pill = Rect::new(lcx - 24.0, lmy - 22.0, 48.0, 24.0);
            canvas.fill_rounded_rect(
                pill,
                Radius::uniform(7.0),
                if hi == 0 {
                    Color::from_hex(0xB8324E)
                } else {
                    Color::from_hex(0x883882)
                },
            );
            canvas.draw_text_fast(
                fonts,
                &half.label,
                lcx,
                pill.y + 12.0,
                &TextStyle::new(12.5, Color::WHITE)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
            if let Some(hint) = &half.energy_hint {
                canvas.draw_text_fast(
                    fonts,
                    hint,
                    lcx,
                    lmy + 16.0,
                    &TextStyle::new(11.5, Color::from_hex(0x6D5262))
                        .weight(FontWeight::SemiBold)
                        .anchor(TextAnchor::Center),
                );
            }

            // 右侧大头像立式怪物卡（每行 4 只）
            let gx = hr.x + left_w + 10.0;
            let gw = hr.width - left_w - 20.0;
            let gap = 8.0;
            let cols = 4usize;
            let cw = (gw - gap * (cols - 1) as f32) / cols as f32;
            for (mi, m) in half.monsters.iter().enumerate() {
                let r_idx = mi / cols;
                let c_idx = mi % cols;
                let cx = gx + c_idx as f32 * (cw + gap);
                let cy = hr.y + 8.0 + r_idx as f32 * (120.0 + 8.0);
                draw_endless_monster_card(canvas, fonts, m, icons, Rect::new(cx, cy, cw, 120.0));
            }

            cur_y += hh + 9.0;
        }
    }
}

fn draw_compact_monster_cell(
    canvas: &mut Canvas,
    fonts: &FontBook,
    m: &SlashScheduleMonster,
    icons: &BTreeMap<String, Image>,
    rect: Rect,
) {
    canvas.fill_rounded_rect(rect, Radius::uniform(9.0), Color::from_hex(0xF6F8FC));
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(9.0),
        Stroke::new(0.8, Color::from_hex(0xE4E9F4)),
    );

    let cx = rect.x + rect.width * 0.5;
    let icon_sz = 46.0;
    let ir = Rect::new(cx - icon_sz * 0.5, rect.y + 5.0, icon_sz, icon_sz);
    draw_monster_thumb(canvas, fonts, &m.name, m.icon_url.as_deref(), icons, ir);
    draw_defense_corner_badge(canvas, fonts, ir, m.defense_level);

    // 头像右下角小元素图标
    if let Some(eid) = m.element_id
        && let Some(eimg) = element_badge_image(eid)
        && let Ok(resized) = eimg.resize_fit(16, 16, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let bg_r = Rect::new(ir.right() - 17.0, ir.bottom() - 17.0, 18.0, 18.0);
        canvas.fill_rounded_rect(bg_r, Radius::uniform(9.0), Color::rgba(20, 26, 42, 218));
        canvas.paste(&resized, (bg_r.x + 1.0) as i32, (bg_r.y + 1.0) as i32);
    }

    canvas.draw_text_fast(
        fonts,
        &m.name,
        cx,
        ir.bottom() + 12.0,
        &TextStyle::new(11.0, Color::from_hex(0x243048))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::Center)
            .max_width((rect.width - 6.0).max(40.0))
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );
}

fn draw_endless_monster_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    m: &SlashScheduleMonster,
    icons: &BTreeMap<String, Image>,
    rect: Rect,
) {
    canvas.fill_rounded_rect(rect, Radius::uniform(11.0), Color::from_hex(0xFAF7FB));
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(11.0),
        Stroke::new(1.0, Color::from_hex(0xE8DCE8)),
    );

    let cx = rect.x + rect.width * 0.5;
    let icon_sz = 68.0;
    let ir = Rect::new(cx - icon_sz * 0.5, rect.y + 7.0, icon_sz, icon_sz);
    draw_monster_thumb(canvas, fonts, &m.name, m.icon_url.as_deref(), icons, ir);
    draw_defense_corner_badge(canvas, fonts, ir, m.defense_level);

    canvas.draw_text_fast(
        fonts,
        &m.name,
        cx,
        ir.bottom() + 14.0,
        &TextStyle::new(13.5, Color::from_hex(0x1B2438))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center)
            .max_width((rect.width - 10.0).max(56.0))
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    let elem_col = element_color(m.element_id, m.element_name.as_deref());
    let label = m.element_name.as_deref().unwrap_or("");
    let es = TextStyle::new(11.5, elem_col)
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::LeftCenter);
    let has_icon = m.element_id.and_then(element_badge_image).is_some();
    let total_w = fonts.measure_fast(label, &es).width + if has_icon { 17.0 } else { 0.0 };
    let mut sx = cx - total_w * 0.5;
    let sy = ir.bottom() + 33.0;
    if let Some(eid) = m.element_id
        && let Some(eimg) = element_badge_image(eid)
        && let Ok(resized) = eimg.resize_fit(14, 14, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(&resized, sx as i32, (sy - 7.0) as i32);
        sx += 17.0;
    }
    if !label.is_empty() {
        canvas.draw_text_fast(fonts, label, sx, sy, &es);
    }
}

fn draw_monster_thumb(
    canvas: &mut Canvas,
    fonts: &FontBook,
    name: &str,
    icon_url: Option<&str>,
    icons: &BTreeMap<String, Image>,
    ir: Rect,
) {
    let bg = LinearGradient::vertical(
        ir.y,
        ir.bottom(),
        Color::from_hex(0x283044),
        Color::from_hex(0x141826),
    );
    canvas.fill_linear_gradient(ir, Radius::uniform(9.0), &bg);
    if let Some(url) = icon_url
        && let Some(img) = icons.get(url)
        && let Ok(resized) = img.resize_fit(
            ir.width.round() as u32,
            ir.height.round() as u32,
            FitMode::Cover,
            ResizeFilter::Lanczos3,
        )
        && let Ok(mut ic) = Canvas::new(
            ir.width.round() as u32,
            ir.height.round() as u32,
            Color::TRANSPARENT,
        )
    {
        ic.paste(&resized, 0, 0);
        ic.round_corners(Radius::uniform(9.0));
        canvas.paste(&ic.into_image(), ir.x as i32, ir.y as i32);
    } else {
        let initial: String = name.chars().take(1).collect();
        canvas.draw_text_fast(
            fonts,
            &initial,
            ir.x + ir.width * 0.5,
            ir.y + ir.height * 0.5,
            &TextStyle::new(18.0, Color::from_hex(0xF6D98B))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }
    canvas.stroke_rounded_rect(
        ir,
        Radius::uniform(9.0),
        Stroke::new(1.0, Color::rgba(156, 174, 206, 125)),
    );
}

fn infer_element_color_from_text(text: &str) -> Color {
    if text.contains("冷凝") {
        element_color(Some(1), None)
    } else if text.contains("热熔") {
        element_color(Some(2), None)
    } else if text.contains("导电") {
        element_color(Some(3), None)
    } else if text.contains("气动") {
        element_color(Some(4), None)
    } else if text.contains("衍射") {
        element_color(Some(5), None)
    } else if text.contains("湮灭") {
        element_color(Some(6), None)
    } else {
        Color::from_hex(0x3D5EA8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        abyss::tower_schedule_card::decode_schedule_images,
        integrations::public_content::schedules::{PublicSeason, ScheduleItems, ScheduleKind},
    };
    use std::sync::Arc;

    #[test]
    fn strips_token_boilerplate_and_extracts_endless_bonus() {
        let cleaned = strip_token_usage_boilerplate(
            "角色造成的声骸伤害最终提升50%。该信物在冥歌海墟中最多使用2次。",
        );
        assert_eq!(cleaned, "角色造成的声骸伤害最终提升50%。");
        let bonus = extract_endless_unique_line(
            "敌人受到伤害最终提升30%。造成伤害或击杀目标后回复焚烬值。无尽湍渊中，所有信物均可无限次携带。",
        );
        assert_eq!(bonus.as_deref(), Some("敌人受到伤害最终提升30%。"));
    }

    #[test]
    fn resolves_slash_monster_defense_levels_offline_from_monster_archive() {
        let detail = serde_json::json!({
            "season": 27,
            "buffItems": [],
            "levels": [{
                "title": "无尽湍渊",
                "endLess": true,
                "desc": "敌人受到伤害最终提升30%。",
                "stages": [{
                    "dungeonDesc": "进入挑战时，协奏能量回复至100%",
                    "monsters": [
                        {
                            "id": 320000810,
                            "name": "沙星棘盘",
                            "elements": [{ "id": 5, "name": "衍射" }]
                        },
                        {
                            "id": 310001050,
                            "name": "无法者",
                            "elements": [{ "id": 0, "name": "物理" }]
                        },
                        {
                            "id": 310000010,
                            "name": "先锋幼岩",
                            "elements": [{ "id": 0, "name": "物理" }]
                        }
                    ]
                }]
            }]
        });
        let snapshot = ScheduleSnapshot {
            kind: ScheduleKind::Slash,
            season: PublicSeason {
                id: 27,
                name: None,
                start: None,
                finish: None,
                declared_current: Some(true),
            },
            selection_note: "当前期次".into(),
            detail,
            items: ScheduleItems::default(),
        };
        let data = build_slash_schedule_data(&snapshot, Utc::now()).unwrap();
        let monsters = &data.endless_levels[0].halves[0].monsters;
        assert_eq!(monsters[0].defense_level, EnemyDefenseLevel::Elevated);
        assert_eq!(monsters[1].defense_level, EnemyDefenseLevel::Reduced);
        assert_eq!(monsters[2].defense_level, EnemyDefenseLevel::Normal);

        let png = render_slash_schedule_card_with_output(
            &data,
            &BTreeMap::new(),
            &ImageOutputSettings::default(),
        )
        .unwrap();
        assert!(!png.is_empty());
    }

    #[test]
    #[ignore = "手工预览：读取实网抓取的海墟第25期样例并下载信物与怪物头像渲染至制品目录"]
    fn render_slash_schedule_preview_to_artifacts() {
        let sample_path = "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f/scratch/whiwa_sample.json";
        let raw = std::fs::read_to_string(sample_path).expect("read whiwa_sample.json");
        let parsed: Value = serde_json::from_str(&raw).expect("parse json");
        let s = &parsed["season"];
        let mut entries = BTreeMap::new();
        if let Some(map) = parsed.get("item_descs").and_then(Value::as_object) {
            for (k, v) in map {
                if let Ok(id) = k.parse::<u32>() {
                    entries.insert(id, v.as_str().map(ToOwned::to_owned));
                }
            }
        }
        let snapshot = ScheduleSnapshot {
            kind: ScheduleKind::Slash,
            season: PublicSeason {
                id: s["Season"].as_u64().unwrap() as u32,
                name: s["Name"].as_str().map(ToOwned::to_owned),
                start: s["start"].as_str().map(ToOwned::to_owned),
                finish: s["finish"].as_str().map(ToOwned::to_owned),
                declared_current: s["current"].as_bool(),
            },
            selection_note: "当前期次".to_owned(),
            detail: parsed["detail"].clone(),
            items: ScheduleItems {
                entries,
                failed_ids: Vec::new(),
            },
        };

        let data = build_slash_schedule_data(&snapshot, Utc::now()).expect("build data");
        let urls = collect_slash_icon_urls(&data);

        let rt = tokio::runtime::Runtime::new().unwrap();
        let raw_map: BTreeMap<String, Arc<[u8]>> = rt.block_on(async {
            let client = reqwest::Client::builder()
                .user_agent("Mozilla/5.0")
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .unwrap();
            let mut map = BTreeMap::new();
            for url in &urls {
                if let Ok(resp) = client.get(url).send().await
                    && resp.status().is_success()
                    && let Ok(bytes) = resp.bytes().await
                {
                    map.insert(url.clone(), Arc::from(bytes.as_ref()));
                }
            }
            map
        });
        let icons = decode_schedule_images(&raw_map);
        assert!(!icons.is_empty(), "应成功解码海墟信物与怪物头像");

        let png =
            render_slash_schedule_card_with_output(&data, &icons, &ImageOutputSettings::default())
                .expect("render slash schedule card");
        let out_path = "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f/wuwann_slash_schedule_preview.png";
        std::fs::write(out_path, png).expect("write preview");
    }
}
