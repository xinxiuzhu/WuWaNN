//! 新版白瓷轻奢「激斗！向着荣耀之丘 (`ww打牌`)」牌局档案绘制器（纯 `nuono-canvas`）。
//!
//! 取代旧版纯文本表格，自动抓取并落盘缓存库洛官方等级徽标与全部决斗勋章原图至 `data/wuwann/assets/poker/`：
//! - 顶栏：全插件统一圆形头像玩家胶囊
//! - 焦点卡：曜石黑金决斗家等级卡（等级徽标 + 称号 + 经验轨 + 卡牌与勋章收集度）
//! - 勋章柜：6 列白瓷勋章陈列（已解锁全彩鎏金，未解锁柔和灰阶）
//! - 扩展条：如接口返回新版「荣耀之丘：激斗重燃 (`phantomBattleRecord`)」，自动附带紧凑单行速览

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use anyhow::{Result, ensure};
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Radius, Rect,
    ResizeFilter, Stroke, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::{ImageOutputSettings, PluginAssets};
#[cfg(test)]
use sha2::{Digest, Sha256};

use crate::{
    graphics::encode_canvas,
    integrations::kuro::KuroMoreActivity,
    overview::OverviewPlayerProfile,
    render::theme::{
        ElementPalette, NUM_FONT_FAMILY, PlayerCapsuleInfo, draw_atmospheric_background,
        draw_nuono_footer, draw_player_capsule_header, player_capsule_header_height,
        wuwann_font_book,
    },
};

const CANVAS_WIDTH: u32 = 1080;
const MARGIN_X: f32 = 30.0;
const TOP_Y: f32 = 24.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

const HERO_H: f32 = 152.0;
const SECTION_H: f32 = 42.0;
const BADGE_COLS: usize = 6;
const BADGE_GAP: f32 = 14.0;
const BADGE_W: f32 = (CONTENT_W - BADGE_GAP * (BADGE_COLS as f32 - 1.0)) / BADGE_COLS as f32;
const BADGE_H: f32 = 142.0;
const REBORN_H: f32 = 74.0;

const MAX_POKER_ASSET_URLS: usize = 64;
const MAX_SINGLE_ASSET_BYTES: usize = 8 * 1024 * 1024;
const MAX_TOTAL_ASSET_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone)]
struct BadgeTile {
    name: String,
    unlocked: bool,
    icon: Option<Image>,
}

#[derive(Debug, Clone)]
struct RebornRecord {
    title: String,
    level: i64,
    level_name: String,
    card_num: i64,
    card_total: i64,
    exp: i64,
    next_exp: i64,
}

#[derive(Debug, Clone)]
pub(crate) struct PokerCardData {
    player: PlayerCapsuleInfo,
    has_battle: bool,
    title: String,
    level: Option<i64>,
    level_name: String,
    level_icon: Option<Image>,
    exp: i64,
    exp_limit: i64,
    card_num: Option<i64>,
    max_card_num: Option<i64>,
    badge_num: Option<i64>,
    max_badge_num: Option<i64>,
    badges: Vec<BadgeTile>,
    reborn: Option<RebornRecord>,
}

/// 收集 `moreActivity` 中需要下载缓存的等级徽标与勋章原图 URL。
pub(crate) fn collect_poker_asset_urls(info: &KuroMoreActivity) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut urls = Vec::new();
    let mut push = |url: Option<&str>| {
        if urls.len() >= MAX_POKER_ASSET_URLS {
            return;
        }
        let Some(u) = url.map(str::trim).filter(|s| !s.is_empty()) else {
            return;
        };
        if !u.ends_with("/null") && seen.insert(u.to_owned()) {
            urls.push(u.to_owned());
        }
    };
    if let Some(battle) = &info.phantom_battle {
        push(battle.level_icon.as_deref());
        for badge in battle.badge_list.as_deref().unwrap_or_default() {
            push(badge.icon_url.as_deref());
        }
    }
    urls
}

/// 并发拉取并落盘缓存牌局官图至 `data/wuwann/assets/poker/`。
pub(crate) async fn prepare_poker_images(
    store: Option<&PluginAssets>,
    urls: Vec<String>,
) -> BTreeMap<String, Arc<[u8]>> {
    crate::render::assets::fetch_cached_https_images(
        store,
        "poker",
        "png",
        urls,
        MAX_SINGLE_ASSET_BYTES,
        MAX_TOTAL_ASSET_BYTES,
    )
    .await
}

pub(crate) fn decode_poker_images(raw: &BTreeMap<String, Arc<[u8]>>) -> BTreeMap<String, Image> {
    crate::render::assets::decode_image_map(raw)
}

pub(crate) fn build_poker_card_data(
    uid: &str,
    info: &KuroMoreActivity,
    profile: Option<&OverviewPlayerProfile>,
    is_visitor: bool,
    player_avatar: Option<Image>,
    images: &BTreeMap<String, Image>,
) -> PokerCardData {
    let nickname = profile
        .and_then(|p| p.nickname.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("漂泊者")
        .to_owned();
    let player = PlayerCapsuleInfo {
        nickname,
        uid: uid.to_owned(),
        region_badge: is_visitor.then(|| "公开访客".to_owned()),
        union_level: profile.and_then(|p| p.union_level),
        world_level: profile.and_then(|p| p.world_level),
        avatar: player_avatar,
    };

    let reborn = info
        .additional_fields
        .get("phantomBattleRecord")
        .and_then(serde_json::Value::as_object)
        .map(|obj| RebornRecord {
            title: obj
                .get("title")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("荣耀之丘：激斗重燃")
                .to_owned(),
            level: obj
                .get("level")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0),
            level_name: obj
                .get("levelName")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("未定级")
                .to_owned(),
            card_num: obj
                .get("cardNum")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0),
            card_total: obj
                .get("cardTotalNum")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0),
            exp: obj
                .get("exp")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0),
            next_exp: obj
                .get("nextExp")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0),
        });

    let Some(battle) = &info.phantom_battle else {
        return PokerCardData {
            player,
            has_battle: false,
            title: "激斗！向着荣耀之丘".into(),
            level: None,
            level_name: "暂无牌局记录".into(),
            level_icon: None,
            exp: 0,
            exp_limit: 0,
            card_num: None,
            max_card_num: None,
            badge_num: None,
            max_badge_num: None,
            badges: Vec::new(),
            reborn,
        };
    };

    let mut raw_badges: Vec<_> = battle
        .badge_list
        .as_deref()
        .unwrap_or_default()
        .iter()
        .collect();
    raw_badges.sort_by_key(|b| (!b.unlock.unwrap_or(false), b.sort.unwrap_or(i64::MAX)));
    let badges = raw_badges
        .into_iter()
        .map(|b| BadgeTile {
            name: b
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("未命名勋章")
                .to_owned(),
            unlocked: b.unlock.unwrap_or(false),
            icon: b
                .icon_url
                .as_deref()
                .map(str::trim)
                .and_then(|u| images.get(u).cloned()),
        })
        .collect();

    PokerCardData {
        player,
        has_battle: true,
        title: battle
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("激斗！向着荣耀之丘")
            .to_owned(),
        level: battle.level,
        level_name: battle
            .level_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("决斗家")
            .to_owned(),
        level_icon: battle
            .level_icon
            .as_deref()
            .map(str::trim)
            .and_then(|u| images.get(u).cloned()),
        exp: battle.exp.unwrap_or(0),
        exp_limit: battle.exp_limit.unwrap_or(0),
        card_num: battle.card_num,
        max_card_num: battle.max_card_num,
        badge_num: battle.badge_num,
        max_badge_num: battle.max_badge_num,
        badges,
        reborn,
    }
}

#[cfg(test)]
pub(crate) fn render_poker_card_rgba(data: &PokerCardData) -> Result<RgbaImage> {
    let canvas = render_poker_card_canvas(data)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("牌局档案画布转换失败"))
}

fn render_poker_card_canvas(data: &PokerCardData) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(5);

    let header_h = player_capsule_header_height(CONTENT_W);
    let mut body_h = header_h + HERO_H + 20.0;
    if !data.badges.is_empty() {
        let rows = data.badges.len().div_ceil(BADGE_COLS) as f32;
        body_h += SECTION_H + rows * BADGE_H + (rows - 1.0) * BADGE_GAP + 20.0;
    }
    if data.reborn.is_some() {
        body_h += REBORN_H + 16.0;
    }
    let total_h = (TOP_Y + body_h + 60.0).ceil() as u32;
    ensure!(total_h <= 8_000, "牌局档案画布高度超过安全限制");

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_mid)?;
    draw_atmospheric_background(&mut canvas, &palette);

    let mut y = draw_player_capsule_header(
        &mut canvas,
        fonts,
        &palette,
        &data.player,
        MARGIN_X,
        TOP_Y,
        CONTENT_W,
    );

    draw_duelist_hero(&mut canvas, fonts, data, y);
    y += HERO_H + 20.0;

    if !data.badges.is_empty() {
        let unlocked = data.badges.iter().filter(|b| b.unlocked).count();
        draw_badge_section_header(&mut canvas, fonts, y, unlocked, data.badges.len());
        y += SECTION_H;
        y = draw_badges_grid(&mut canvas, fonts, &palette, &data.badges, y);
        y += 20.0;
    }

    if let Some(reborn) = &data.reborn {
        draw_reborn_strip(&mut canvas, fonts, &palette, reborn, y);
        y += REBORN_H + 16.0;
    }

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, y + 2.0, CONTENT_W);

    Ok(canvas)
}

pub(crate) fn render_poker_card_with_output(
    data: &PokerCardData,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_poker_card_canvas(data)?;
    encode_canvas(canvas, output)
}

fn draw_duelist_hero(canvas: &mut Canvas, fonts: &FontBook, data: &PokerCardData, y: f32) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, HERO_H);
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.5, rect.y + 4.5, rect.width, rect.height),
        Radius::uniform(22.0),
        Color::rgba(16, 20, 30, 28),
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

    // 左侧决斗家等级徽标圆章
    let cx = rect.x + 74.0;
    let cy = rect.y + rect.height * 0.5;
    canvas.fill_circle(cx, cy, 48.0, Color::rgba(255, 255, 255, 16));
    canvas.stroke_circle(
        cx,
        cy,
        48.0,
        Stroke::new(1.3, Color::rgba(222, 186, 102, 130)),
    );
    if let Some(ic) = &data.level_icon
        && let Ok(r) = ic.resize_fit(84, 84, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(
            &r,
            (cx - r.width() as f32 * 0.5).round() as i32,
            (cy - r.height() as f32 * 0.5).round() as i32,
        );
    }

    // 中左：活动名 + 决斗家称号 + 等级胶囊 + 经验进度条
    let tx = rect.x + 144.0;
    canvas.draw_text_fast(
        fonts,
        &data.title,
        tx,
        rect.y + 34.0,
        &TextStyle::new(15.0, Color::from_hex(0xE8C46E))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    let name_style = TextStyle::new(30.0, Color::WHITE)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, &data.level_name, tx, rect.y + 72.0, &name_style);
    if let Some(lv) = data.level {
        let nw = fonts.measure_fast(&data.level_name, &name_style).width;
        let lv_str = format!("Lv.{lv}");
        let lstyle = TextStyle::new(15.0, Color::from_hex(0x221706))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let lw = fonts.measure_fast(&lv_str, &lstyle).width + 22.0;
        let lrect = Rect::new(tx + nw + 14.0, rect.y + 58.0, lw, 28.0);
        let lgrad = LinearGradient::horizontal(
            lrect.x,
            lrect.right(),
            Color::from_hex(0xF6DA86),
            Color::from_hex(0xD49D30),
        );
        canvas.fill_linear_gradient(lrect, Radius::uniform(14.0), &lgrad);
        canvas.draw_text_fast(fonts, &lv_str, lrect.x + lw * 0.5, rect.y + 72.0, &lstyle);
    }

    if data.has_battle && data.exp_limit > 0 {
        let bar_w = 340.0;
        let track = Rect::new(tx, rect.y + 108.0, bar_w, 8.0);
        canvas.fill_rounded_rect(track, Radius::uniform(4.0), Color::rgba(255, 255, 255, 28));
        let ratio = (data.exp.max(0) as f32 / data.exp_limit.max(1) as f32).clamp(0.0, 1.0);
        if ratio > 0.01 {
            let fw = (bar_w * ratio).max(8.0);
            let grad = LinearGradient::horizontal(
                track.x,
                track.x + fw,
                Color::from_hex(0xD49D30),
                Color::from_hex(0xFCE29A),
            );
            canvas.fill_linear_gradient(
                Rect::new(track.x, track.y, fw, track.height),
                Radius::uniform(4.0),
                &grad,
            );
        }
        canvas.draw_text_fast(
            fonts,
            &format!("EXP {} / {}", data.exp, data.exp_limit),
            tx,
            rect.y + 130.0,
            &TextStyle::new(13.0, Color::from_hex(0x9EA8BA))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );
    }

    // 右侧两张深色玻璃统计卡（卡牌收集 / 决斗勋章）
    let cards = [
        (
            "声骸卡牌",
            data.card_num,
            data.max_card_num,
            Color::from_hex(0x6ED4C6),
        ),
        (
            "荣耀勋章",
            data.badge_num,
            data.max_badge_num,
            Color::from_hex(0xFCE29A),
        ),
    ];
    let box_w = 188.0;
    let box_h = 104.0;
    let gap = 14.0;
    let rx0 = rect.right() - 24.0 - box_w * 2.0 - gap;
    let ry = rect.y + (rect.height - box_h) * 0.5;

    for (idx, (label, cur, max, color)) in cards.into_iter().enumerate() {
        let bx = rx0 + idx as f32 * (box_w + gap);
        let brect = Rect::new(bx, ry, box_w, box_h);
        canvas.fill_rounded_rect(brect, Radius::uniform(16.0), Color::rgba(255, 255, 255, 16));
        canvas.stroke_rounded_rect(
            brect,
            Radius::uniform(16.0),
            Stroke::new(1.0, Color::rgba(222, 194, 128, 62)),
        );
        let bcx = brect.x + brect.width * 0.5;
        canvas.draw_text_fast(
            fonts,
            label,
            bcx,
            brect.y + 26.0,
            &TextStyle::new(14.0, Color::from_hex(0xB4BECE))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::Center),
        );
        let val = match (cur, max) {
            (Some(c), Some(m)) => format!("{c} / {m}"),
            (Some(c), None) => c.to_string(),
            _ => "—".to_owned(),
        };
        canvas.draw_text_fast(
            fonts,
            &val,
            bcx,
            brect.y + 68.0,
            &TextStyle::new(30.0, color)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }
}

fn draw_badge_section_header(
    canvas: &mut Canvas,
    fonts: &FontBook,
    y: f32,
    unlocked: usize,
    total: usize,
) {
    let cy = y + 16.0;
    canvas.fill_rounded_rect(
        Rect::new(MARGIN_X, cy - 11.0, 4.5, 22.0),
        Radius::uniform(2.2),
        Color::from_hex(0xC98D1E),
    );
    let title = "荣耀勋章陈列";
    let tstyle = TextStyle::new(22.0, Color::from_hex(0x1A2130))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, title, MARGIN_X + 15.0, cy, &tstyle);
    let tw = fonts.measure_fast(title, &tstyle).width;

    let badge_str = format!("已解锁 {unlocked} / {total}");
    let bstyle = TextStyle::new(13.5, Color::from_hex(0x9A6B12))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let bw = fonts.measure_fast(&badge_str, &bstyle).width + 22.0;
    let brect = Rect::new(MARGIN_X + 28.0 + tw, cy - 13.0, bw, 26.0);
    canvas.fill_rounded_rect(brect, Radius::uniform(13.0), Color::rgba(218, 174, 72, 30));
    canvas.draw_text_fast(fonts, &badge_str, brect.x + bw * 0.5, cy, &bstyle);
}

fn draw_badges_grid(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    badges: &[BadgeTile],
    y: f32,
) -> f32 {
    for (idx, badge) in badges.iter().enumerate() {
        let col = idx % BADGE_COLS;
        let row = idx / BADGE_COLS;
        let x = MARGIN_X + col as f32 * (BADGE_W + BADGE_GAP);
        let cy = y + row as f32 * (BADGE_H + BADGE_GAP);
        let rect = Rect::new(x, cy, BADGE_W, BADGE_H);

        canvas.fill_rounded_rect(
            Rect::new(rect.x, rect.y + 3.0, rect.width, rect.height),
            Radius::uniform(16.0),
            Color::rgba(20, 24, 34, if badge.unlocked { 12 } else { 6 }),
        );
        let (bg_t, bg_b, border) = if badge.unlocked {
            (
                Color::WHITE,
                Color::from_hex(0xFAF5E8),
                Color::rgba(204, 162, 72, 128),
            )
        } else {
            (
                Color::from_hex(0xF6F7F9),
                Color::from_hex(0xEEF0F4),
                Color::rgba(174, 182, 194, 90),
            )
        };
        let fill = LinearGradient::vertical(rect.y, rect.bottom(), bg_t, bg_b);
        canvas.fill_linear_gradient(rect, Radius::uniform(16.0), &fill);
        canvas.stroke_rounded_rect(rect, Radius::uniform(16.0), Stroke::new(1.1, border));

        let icx = rect.x + rect.width * 0.5;
        let icy = rect.y + 56.0;
        if let Some(ic) = &badge.icon
            && let Ok(resized) = ic.resize_fit(80, 80, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            let drawn = if badge.unlocked {
                resized
            } else {
                to_muted_grayscale(&resized, 0.52)
            };
            canvas.paste(
                &drawn,
                (icx - drawn.width() as f32 * 0.5).round() as i32,
                (icy - drawn.height() as f32 * 0.5).round() as i32,
            );
        } else {
            canvas.fill_circle(icx, icy, 30.0, palette.card_inset_bg);
        }

        let name_color = if badge.unlocked {
            Color::from_hex(0x1D2432)
        } else {
            Color::from_hex(0x98A2B2)
        };
        canvas.draw_text_fast(
            fonts,
            &badge.name,
            icx,
            rect.bottom() - 25.0,
            &TextStyle::new(14.5, name_color)
                .weight(if badge.unlocked {
                    FontWeight::Bold
                } else {
                    FontWeight::Medium
                })
                .max_width(rect.width - 16.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                .anchor(TextAnchor::Center),
        );
    }
    let rows = badges.len().div_ceil(BADGE_COLS) as f32;
    y + rows * BADGE_H + (rows - 1.0) * BADGE_GAP
}

fn draw_reborn_strip(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    reborn: &RebornRecord,
    y: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, REBORN_H);
    canvas.fill_rounded_rect(
        Rect::new(rect.x, rect.y + 3.0, rect.width, rect.height),
        Radius::uniform(16.0),
        Color::rgba(20, 24, 34, 10),
    );
    let fill = LinearGradient::vertical(rect.y, rect.bottom(), Color::WHITE, palette.card_bg);
    canvas.fill_linear_gradient(rect, Radius::uniform(16.0), &fill);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(16.0),
        Stroke::new(1.1, palette.border_gold),
    );

    let cy = rect.y + rect.height * 0.5;
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 18.0, cy - 12.0, 4.0, 24.0),
        Radius::uniform(2.0),
        Color::from_hex(0xC98D1E),
    );
    canvas.draw_text_fast(
        fonts,
        &reborn.title,
        rect.x + 34.0,
        cy,
        &TextStyle::new(18.5, Color::from_hex(0x1B2230))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );

    let summary = format!(
        "Lv.{} {}   ·   卡牌 {} / {}   ·   EXP {} / {}",
        reborn.level,
        reborn.level_name,
        reborn.card_num,
        reborn.card_total,
        reborn.exp,
        reborn.next_exp
    );
    canvas.draw_text_fast(
        fonts,
        &summary,
        rect.right() - 24.0,
        cy,
        &TextStyle::new(15.5, Color::from_hex(0x525C6E))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::RightCenter),
    );
}

fn to_muted_grayscale(image: &Image, alpha_scale: f32) -> Image {
    let (w, h) = (image.width(), image.height());
    let mut rgba = image.to_rgba8();
    for px in rgba.as_chunks_mut::<4>().0 {
        let luma = (0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32)
            .round()
            .clamp(0.0, 255.0) as u8;
        px[0] = luma;
        px[1] = luma;
        px[2] = luma;
        px[3] = (px[3] as f32 * alpha_scale).round().clamp(0.0, 255.0) as u8;
    }
    Image::from_rgba8(w, h, rgba).unwrap_or_else(|_| image.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn renders_empty_poker_card_without_panic() {
        let data = build_poker_card_data(
            "102308639",
            &KuroMoreActivity::default(),
            None,
            false,
            None,
            &BTreeMap::new(),
        );
        let rgba = render_poker_card_rgba(&data).expect("渲染空牌局卡失败");
        assert_eq!(rgba.width(), CANVAS_WIDTH);
    }

    #[tokio::test]
    #[ignore = "手工预览：拉取荣耀之丘官图并渲染新版牌局卡至制品目录"]
    async fn preview_live_poker_card() {
        let artifact_dir = Path::new(
            "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f",
        );
        let raw_json = std::fs::read_to_string(artifact_dir.join("scratch/more_live_sample.json"))
            .expect("读取 more_live_sample.json 失败");
        let info: KuroMoreActivity =
            serde_json::from_str(&raw_json).expect("解析 KuroMoreActivity 失败");

        let cache_dir = artifact_dir.join("scratch/poker_cache");
        let _ = std::fs::create_dir_all(&cache_dir);
        let urls = collect_poker_asset_urls(&info);
        let client = reqwest::Client::builder()
            .user_agent("Mozilla/5.0")
            .build()
            .expect("构造 HTTP 客户端失败");

        let mut images = BTreeMap::new();
        for url in &urls {
            let digest = Sha256::digest(url.as_bytes());
            let mut hex = String::with_capacity(32);
            for b in &digest[..16] {
                use std::fmt::Write;
                let _ = write!(&mut hex, "{b:02x}");
            }
            let path = cache_dir.join(format!("{hex}.png"));
            let bytes = if path.exists() {
                std::fs::read(&path).ok()
            } else {
                match client.get(url).send().await {
                    Ok(resp) => resp.bytes().await.ok().map(|b| {
                        let _ = std::fs::write(&path, &b);
                        b.to_vec()
                    }),
                    Err(_) => None,
                }
            };
            if let Some(bytes) = bytes
                && let Ok(img) = Image::decode(&bytes)
            {
                images.insert(url.clone(), img);
            }
        }

        let avatar =
            std::fs::read(artifact_dir.join(".user_uploaded/media_1798306993572_f6524114.jpg"))
                .ok()
                .and_then(|bytes| Image::decode(&bytes).ok());

        let profile = OverviewPlayerProfile {
            nickname: Some("千秋".into()),
            union_level: Some(80),
            world_level: Some(8),
        };
        let data =
            build_poker_card_data("102308639", &info, Some(&profile), false, avatar, &images);
        let rgba = render_poker_card_rgba(&data).expect("渲染牌局卡失败");
        eprintln!("牌局卡尺寸: {}x{}", rgba.width(), rgba.height());
        rgba.save(artifact_dir.join("wuwann_poker_preview.png"))
            .expect("保存牌局预览失败");
    }
}
