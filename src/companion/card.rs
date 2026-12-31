//! `ww伴行` / `ww伴行积分` / `ww积分` 高定一图流画册绘制器（纯 `nuono-canvas`）。
//!
//! 视觉与排版规范（1200px 宽）：
//! - 顶栏 Hero（216px）：黎那汐塔狂欢城堡实景 + Apple 清透微虚化 + 玩家头像、基础概况与超大鎏金总积分；
//! - 五维积分拆解卡：活跃天数、成就数量、五星角色、共鸣链、武器谐振五列 KPI + 五色比例堆叠条；
//! - 4 列计分角色画廊（274×86px）：大号圆角角色头像 + 共鸣链徽章 + 五星武器图标/精炼 + 单角色总分与明细拆解；
//! - 缺面板/缺谐振时顶部仅以单行琥珀提示条引导 `ww刷新面板`，零长篇文字表格堆积。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::{
    collections::{BTreeMap, HashMap},
    sync::OnceLock,
};

use anyhow::Result;
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use super::model::{CompanionSnapshot, EXCLUDED_ROLE_IDS, EXCLUDED_WEAPON_ID};
use crate::{
    catalog::Catalog,
    graphics::encode_canvas,
    render::theme::{
        ElementPalette, NUM_FONT_FAMILY, draw_apple_glass_sheen, draw_atmospheric_background,
        draw_nuono_footer, draw_vertical_refinement_gauge, prepare_apple_hero_backdrop,
        wuwann_font_book,
    },
};

const CANVAS_WIDTH: u32 = 1200;
const MARGIN_X: f32 = 24.0;
const TOP_Y: f32 = 24.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;
const HERO_H: f32 = 216.0;
const PILLAR_CARD_H: f32 = 126.0;

const GRID_COLS: usize = 4;
const GRID_PAD_X: f32 = 16.0;
const GRID_PAD_TOP: f32 = 52.0;
const GRID_PAD_BOT: f32 = 16.0;
const GRID_GAP_X: f32 = 10.0;
const GRID_GAP_Y: f32 = 10.0;
const TILE_W: f32 =
    (CONTENT_W - GRID_PAD_X * 2.0 - GRID_GAP_X * (GRID_COLS as f32 - 1.0)) / GRID_COLS as f32;
const TILE_H: f32 = 96.0;

const C_ACTIVE: Color = Color::from_hex(0x2B6FE4);
const C_ACHIEVE: Color = Color::from_hex(0x1E9C7B);
const C_ROLE: Color = Color::from_hex(0xD48A18);
const C_CHAIN: Color = Color::from_hex(0xC83A56);
const C_WEAPON: Color = Color::from_hex(0x7E52CE);

/// 单个计分角色卡片的视图数据。
#[derive(Clone, Debug)]
pub(crate) struct CompanionRoleEntry {
    pub role_id: u32,
    pub role_name: String,
    pub star_level: u32,
    pub base_score: u64,
    pub chain_count: Option<u32>,
    pub chain_score: u64,
    pub weapon_id: Option<u32>,
    pub weapon_name: Option<String>,
    pub weapon_resonance: Option<u32>,
    pub weapon_score: u64,
    pub panel_cached: bool,
    pub missing_resonance: bool,
    pub total_score: u64,
}

/// 伴行积分整图视图数据。
#[derive(Clone, Debug)]
pub(crate) struct CompanionCardData {
    pub uid: String,
    pub player_name: String,
    pub active_days: Option<u32>,
    pub active_score: u64,
    pub achievement_count: Option<u32>,
    pub achievement_score: u64,
    pub five_star_role_count: usize,
    pub role_base_score: u64,
    pub total_chain_count: u32,
    pub chain_score: u64,
    pub five_star_weapon_count: usize,
    pub weapon_score: u64,
    pub total_score: u64,
    pub incomplete: bool,
    pub missing_panel_count: usize,
    pub missing_resonance_count: usize,
    pub notice: Option<String>,
    pub entries: Vec<CompanionRoleEntry>,
}

fn companion_hero_bg() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            Image::decode(include_bytes!(
                "../../assets/companion/bg_companion_hero.jpg"
            ))
            .ok()
        })
        .as_ref()
}

/// 从 `CompanionSnapshot` 计算五维积分与全部计分角色明细（严格沿用原伴行计分规则）。
pub(crate) fn build_companion_card_data(
    uid: &str,
    snapshot: &CompanionSnapshot,
    catalog: Option<&Catalog>,
) -> CompanionCardData {
    let cached: BTreeMap<u32, _> = snapshot
        .cached_roles
        .iter()
        .map(|panel| (panel.role_id, panel))
        .collect();

    let active_score = snapshot
        .account
        .active_days
        .map_or(0, |d| u64::from(d) * 10);
    let achievement_score = snapshot
        .account
        .achievement_count
        .map_or(0, |c| u64::from(c) * 2);

    let mut five_star_role_count = 0usize;
    let mut role_base_score = 0u64;
    let mut total_chain_count = 0u32;
    let mut chain_score_total = 0u64;
    let mut five_star_weapon_count = 0usize;
    let mut weapon_score_total = 0u64;
    let mut missing_panel_count = 0usize;
    let mut missing_resonance_count = 0usize;
    let mut entries = Vec::new();

    for role in &snapshot.roles {
        if EXCLUDED_ROLE_IDS.contains(&role.role_id) {
            continue;
        }
        let is_five_role = role.star_level == 5;
        let base_score = if is_five_role {
            five_star_role_count += 1;
            role_base_score = role_base_score.saturating_add(100);
            100
        } else {
            0
        };

        let Some(panel) = cached.get(&role.role_id) else {
            if is_five_role {
                missing_panel_count += 1;
                entries.push(CompanionRoleEntry {
                    role_id: role.role_id,
                    role_name: role.role_name.clone(),
                    star_level: role.star_level,
                    base_score,
                    chain_count: None,
                    chain_score: 0,
                    weapon_id: None,
                    weapon_name: None,
                    weapon_resonance: None,
                    weapon_score: 0,
                    panel_cached: false,
                    missing_resonance: false,
                    total_score: base_score,
                });
            }
            continue;
        };

        let chains = panel.chain_count.min(6);
        let chain_score = if is_five_role {
            total_chain_count = total_chain_count.saturating_add(chains);
            let s = u64::from(chains) * 100;
            chain_score_total = chain_score_total.saturating_add(s);
            s
        } else {
            0
        };

        let (weapon_id, weapon_name, weapon_resonance, weapon_score, missing_res) =
            if panel.weapon_id != EXCLUDED_WEAPON_ID && panel.weapon_star_level == 5 {
                five_star_weapon_count += 1;
                let extra = panel
                    .weapon_resonance
                    .map(|rank| u64::from(rank.saturating_sub(1).min(5)) * 100);
                if extra.is_none() {
                    missing_resonance_count += 1;
                }
                let ws = 100 + extra.unwrap_or(0);
                weapon_score_total = weapon_score_total.saturating_add(ws);
                let w_name = catalog
                    .and_then(|cat| cat.entry("weapons", &panel.weapon_id.to_string()))
                    .map(|entry| entry.name.clone())
                    .unwrap_or_else(|| format!("武器 #{}", panel.weapon_id));
                (
                    Some(panel.weapon_id),
                    Some(w_name),
                    panel.weapon_resonance,
                    ws,
                    extra.is_none(),
                )
            } else {
                (None, None, None, 0, false)
            };

        let total = base_score + chain_score + weapon_score;
        // 展示所有计分角色（全部 5★ 角色，以及装备了计分 5★ 武器的 4★ 角色）。
        if is_five_role || total > 0 {
            entries.push(CompanionRoleEntry {
                role_id: role.role_id,
                role_name: role.role_name.clone(),
                star_level: role.star_level,
                base_score,
                chain_count: Some(chains),
                chain_score,
                weapon_id,
                weapon_name,
                weapon_resonance,
                weapon_score,
                panel_cached: true,
                missing_resonance: missing_res,
                total_score: total,
            });
        }
    }

    // 按贡献积分降序排列，让高练度 / 高链投入角色排在最前。
    entries.sort_by(|a, b| {
        b.total_score
            .cmp(&a.total_score)
            .then_with(|| b.star_level.cmp(&a.star_level))
            .then_with(|| b.chain_count.cmp(&a.chain_count))
            .then_with(|| a.role_id.cmp(&b.role_id))
    });

    let total_score = active_score
        .saturating_add(achievement_score)
        .saturating_add(role_base_score)
        .saturating_add(chain_score_total)
        .saturating_add(weapon_score_total);

    let missing_acct =
        snapshot.account.active_days.is_none() || snapshot.account.achievement_count.is_none();
    let incomplete = missing_acct || missing_panel_count > 0 || missing_resonance_count > 0;

    let mut notice_parts = Vec::new();
    if missing_panel_count > 0 {
        notice_parts.push(format!(
            "{missing_panel_count} 名五星角色尚未缓存面板（未计链分与武器分）"
        ));
    }
    if missing_resonance_count > 0 {
        notice_parts.push(format!("{missing_resonance_count} 把五星武器缺少谐振等级"));
    }
    if missing_acct {
        notice_parts.push("部分账号基础资料未返回".to_owned());
    }
    let notice = if notice_parts.is_empty() {
        None
    } else {
        Some(format!(
            "提示：{}；发送 ww刷新全部面板 后重新查询可补全完整伴行积分。",
            notice_parts.join("，")
        ))
    };

    let player_name = snapshot
        .account
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("漂泊者 {uid}"));

    CompanionCardData {
        uid: uid.to_owned(),
        player_name,
        active_days: snapshot.account.active_days,
        active_score,
        achievement_count: snapshot.account.achievement_count,
        achievement_score,
        five_star_role_count,
        role_base_score,
        total_chain_count,
        chain_score: chain_score_total,
        five_star_weapon_count,
        weapon_score: weapon_score_total,
        total_score,
        incomplete,
        missing_panel_count,
        missing_resonance_count,
        notice,
        entries,
    }
}

/// 渲染 `ww伴行积分` 并按配置编码。
pub(crate) fn render_companion_card_with_output(
    data: &CompanionCardData,
    portraits: &BTreeMap<u32, Image>,
    weapons: &BTreeMap<u32, Image>,
    avatar: Option<&Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_companion_card_canvas(data, portraits, weapons, avatar)?;
    encode_canvas(canvas, output)
}

#[cfg(test)]
pub(crate) fn render_companion_card_rgba(
    data: &CompanionCardData,
    portraits: &BTreeMap<u32, Image>,
    weapons: &BTreeMap<u32, Image>,
    avatar: Option<&Image>,
) -> Result<RgbaImage> {
    let canvas = render_companion_card_canvas(data, portraits, weapons, avatar)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("伴行积分画布转换失败"))
}

fn render_companion_card_canvas(
    data: &CompanionCardData,
    portraits: &BTreeMap<u32, Image>,
    weapons: &BTreeMap<u32, Image>,
    avatar: Option<&Image>,
) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(5);

    let notice_h = if data.notice.is_some() {
        44.0 + 14.0
    } else {
        0.0
    };
    let rows = data.entries.len().div_ceil(GRID_COLS).max(1);
    let gallery_h = if data.entries.is_empty() {
        150.0
    } else {
        GRID_PAD_TOP
            + rows as f32 * TILE_H
            + rows.saturating_sub(1) as f32 * GRID_GAP_Y
            + GRID_PAD_BOT
    };
    let rule_h = 26.0;
    let total_h = (TOP_Y
        + HERO_H
        + 16.0
        + PILLAR_CARD_H
        + 14.0
        + notice_h
        + gallery_h
        + 14.0
        + rule_h
        + 14.0
        + 62.0)
        .ceil() as u32;

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_top)?;
    draw_atmospheric_background(&mut canvas, &palette);

    let mut y = TOP_Y;
    draw_companion_hero(&mut canvas, fonts, data, avatar, y);
    y += HERO_H + 16.0;

    draw_pillar_summary(
        &mut canvas,
        fonts,
        data,
        Rect::new(MARGIN_X, y, CONTENT_W, PILLAR_CARD_H),
    );
    y += PILLAR_CARD_H + 14.0;

    if let Some(notice) = &data.notice {
        let nrect = Rect::new(MARGIN_X, y, CONTENT_W, 44.0);
        let nr = Radius::uniform(13.0);
        canvas.fill_rounded_rect(nrect, nr, Color::rgba(255, 249, 236, 244));
        canvas.stroke_rounded_rect(nrect, nr, Stroke::new(1.1, Color::rgba(208, 152, 52, 118)));
        canvas.fill_rounded_rect(
            Rect::new(nrect.x + 14.0, nrect.y + 11.0, 4.0, 22.0),
            Radius::uniform(2.0),
            C_ROLE,
        );
        canvas.draw_text_fast(
            fonts,
            notice,
            nrect.x + 28.0,
            nrect.y + 22.0,
            &TextStyle::new(13.2, Color::from_hex(0x6D4B12))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter)
                .max_width(CONTENT_W - 44.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
        y += 44.0 + 14.0;
    }

    draw_role_gallery(
        &mut canvas,
        fonts,
        data,
        portraits,
        weapons,
        Rect::new(MARGIN_X, y, CONTENT_W, gallery_h),
    );
    y += gallery_h + 14.0;

    canvas.draw_text_fast(
        fonts,
        "计分规则：活跃天数×10 · 成就×2 · 5★角色+100 · 共鸣链每链+100(满6) · 5★武器+100/每谐振+100(满5) · 排除漂泊者与特定武器",
        MARGIN_X + CONTENT_W * 0.5,
        y + 10.0,
        &TextStyle::new(12.2, Color::from_hex(0x6B7B92))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
    y += rule_h;

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, y + 14.0, CONTENT_W);

    Ok(canvas)
}

fn format_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

fn draw_companion_hero(
    canvas: &mut Canvas,
    fonts: &FontBook,
    data: &CompanionCardData,
    avatar: Option<&Image>,
    y: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, HERO_H);
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 2.0, rect.y + 7.0, rect.width, rect.height),
        Radius::uniform(22.0),
        Color::rgba(24, 18, 36, 56),
    );

    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    if let Ok(mut hero) = Canvas::new(cw, ch, Color::from_hex(0x221A2E)) {
        if let Some(bg) = companion_hero_bg()
            && let Some(frosted) = prepare_apple_hero_backdrop(bg, cw, ch, 3.6)
        {
            hero.paste(&frosted, 0, 0);
        }
        let veil = LinearGradient::horizontal(
            0.0,
            cw as f32,
            Color::rgba(22, 16, 36, 126),
            Color::rgba(16, 14, 28, 178),
        );
        hero.fill_linear_gradient(
            Rect::new(0.0, 0.0, cw as f32, ch as f32),
            Radius::ZERO,
            &veil,
        );
        draw_apple_glass_sheen(&mut hero, cw as f32);
        let top_line = LinearGradient::horizontal(
            0.0,
            cw as f32,
            Color::from_hex(0xFFE394),
            Color::rgba(255, 198, 150, 180),
        );
        hero.fill_linear_gradient(Rect::new(0.0, 0.0, cw as f32, 2.5), Radius::ZERO, &top_line);

        let lx = 34.0;
        if let Some(logo) = crate::render::theme::wuwa_official_logo()
            && let Ok(resized) = logo.resize_fit(84, 30, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            hero.paste(&resized, lx as i32, 22);
        }

        // 玩家圆形头像（74×74）+ 标题区
        let av_sz = 74.0;
        let av_x = lx;
        let av_y = 74.0;
        let av_cx = av_x + av_sz * 0.5;
        let av_cy = av_y + av_sz * 0.5;
        hero.fill_circle(
            av_cx,
            av_cy,
            av_sz * 0.5 + 3.0,
            Color::rgba(255, 227, 148, 220),
        );
        if let Some(av) = avatar
            && let Ok(resized) = av.resize_fit(74, 74, FitMode::Cover, ResizeFilter::Lanczos3)
            && let Ok(mut av_canvas) = Canvas::new(74, 74, Color::TRANSPARENT)
        {
            av_canvas.paste(&resized, 0, 0);
            av_canvas.round_corners(Radius::uniform(37.0));
            hero.paste(&av_canvas.into_image(), av_x as i32, av_y as i32);
        } else {
            hero.fill_circle(av_cx, av_cy, av_sz * 0.5, Color::from_hex(0x3B2E52));
            let initial: String = data.player_name.chars().take(1).collect();
            hero.draw_text_fast(
                fonts,
                &initial,
                av_cx,
                av_cy,
                &TextStyle::new(28.0, Color::from_hex(0xFFE394))
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }

        let tx = av_x + av_sz + 20.0;
        let title_y = 92.0;
        let title_text = "长迹伴行积分";
        let title_style = TextStyle::new(34.0, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        hero.draw_text_fast(fonts, title_text, tx, title_y, &title_style);
        let tw = fonts.measure_fast(title_text, &title_style).width;

        // 昵称与 UID 胶囊
        let uid_badge = format!("UID {}", data.uid);
        let ubs = TextStyle::new(12.8, Color::from_hex(0x1C1406))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let ubw = fonts.measure_fast(&uid_badge, &ubs).width + 18.0;
        let ubrect = Rect::new(tx + tw + 14.0, title_y - 13.0, ubw, 26.0);
        hero.fill_rounded_rect(ubrect, Radius::uniform(13.0), Color::from_hex(0xFFE394));
        hero.draw_text_fast(fonts, &uid_badge, ubrect.x + ubw * 0.5, title_y, &ubs);

        let sub = format!(
            "{}  ·  活跃 {} 天  ·  成就 {} 项  ·  5★角色 {} 名",
            data.player_name,
            data.active_days
                .map_or_else(|| "-".to_owned(), |d| d.to_string()),
            data.achievement_count
                .map_or_else(|| "-".to_owned(), |c| c.to_string()),
            data.five_star_role_count
        );
        hero.draw_text_fast(
            fonts,
            &sub,
            tx,
            134.0,
            &TextStyle::new(15.0, Color::rgba(238, 240, 250, 232))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter)
                .max_width(cw as f32 - tx - 350.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );

        let status_line = if data.incomplete {
            format!(
                "当前为已知积分下限 · 缺 {} 面板 / {} 谐振",
                data.missing_panel_count, data.missing_resonance_count
            )
        } else {
            format!(
                "已完整计入 {} 名 5★角色、{} 条共鸣链与 {} 把 5★武器",
                data.five_star_role_count, data.total_chain_count, data.five_star_weapon_count
            )
        };
        hero.draw_text_fast(
            fonts,
            &status_line,
            tx,
            168.0,
            &TextStyle::new(13.0, Color::rgba(218, 224, 240, 200))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );

        // 右侧超大鎏金总积分展示区
        let split_x = cw as f32 - 328.0;
        hero.stroke_line(
            Point::new(split_x, 42.0),
            Point::new(split_x, ch as f32 - 42.0),
            Stroke::new(1.0, Color::rgba(255, 238, 200, 66)),
        );
        let rx = split_x + 32.0;
        let score_label = if data.incomplete {
            "已知伴行积分下限"
        } else {
            "长迹伴行总积分"
        };
        hero.draw_text_fast(
            fonts,
            score_label,
            rx,
            66.0,
            &TextStyle::new(13.5, Color::rgba(232, 236, 248, 220))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );

        let total_str = if data.incomplete {
            format!("{}+", format_thousands(data.total_score))
        } else {
            format_thousands(data.total_score)
        };
        let num_style = TextStyle::new(50.0, Color::from_hex(0xFFE394))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        hero.draw_text_fast(fonts, &total_str, rx, 118.0, &num_style);
        let nw = fonts.measure_fast(&total_str, &num_style).width;
        hero.draw_text_fast(
            fonts,
            "分",
            rx + nw + 8.0,
            128.0,
            &TextStyle::new(18.0, Color::rgba(255, 234, 180, 226))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );

        let roster_pts = data
            .role_base_score
            .saturating_add(data.chain_score)
            .saturating_add(data.weapon_score);
        let roster_pct = if data.total_score > 0 {
            (roster_pts as f64 / data.total_score as f64 * 100.0).round() as u32
        } else {
            0
        };
        hero.draw_text_fast(
            fonts,
            &format!(
                "角色与武器贡献 {} 分（占 {roster_pct}%）",
                format_thousands(roster_pts)
            ),
            rx,
            166.0,
            &TextStyle::new(12.8, Color::rgba(218, 226, 244, 210))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );

        hero.round_corners(Radius::uniform(22.0));
        canvas.paste(&hero.into_image(), rect.x as i32, rect.y as i32);
    }

    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(22.0),
        Stroke::new(1.2, Color::rgba(255, 238, 196, 108)),
    );
}

fn draw_pillar_summary(
    canvas: &mut Canvas,
    fonts: &FontBook,
    data: &CompanionCardData,
    rect: Rect,
) {
    let r = Radius::uniform(18.0);
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.0, rect.y + 3.0, rect.width, rect.height),
        r,
        Color::rgba(18, 28, 48, 12),
    );
    canvas.fill_rounded_rect(rect, r, Color::rgba(255, 255, 255, 248));
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.0, Color::rgba(24, 38, 64, 22)));

    let pillars = [
        (
            "活跃天数",
            data.active_days
                .map_or_else(|| "未返回".to_owned(), |d| format!("{d} 天 ×10")),
            data.active_score,
            C_ACTIVE,
        ),
        (
            "达成成就",
            data.achievement_count
                .map_or_else(|| "未返回".to_owned(), |c| format!("{c} 项 ×2")),
            data.achievement_score,
            C_ACHIEVE,
        ),
        (
            "五星角色",
            format!("{} 名 ×100", data.five_star_role_count),
            data.role_base_score,
            C_ROLE,
        ),
        (
            "共鸣链分",
            format!("{} 链 ×100", data.total_chain_count),
            data.chain_score,
            C_CHAIN,
        ),
        (
            "武器谐振",
            format!("{} 把五星武器", data.five_star_weapon_count),
            data.weapon_score,
            C_WEAPON,
        ),
    ];

    let inner_x = rect.x + 18.0;
    let inner_w = rect.width - 36.0;
    let col_gap = 12.0;
    let col_w = (inner_w - col_gap * 4.0) / 5.0;

    for (idx, (label, detail, score, color)) in pillars.iter().enumerate() {
        let cx = inner_x + idx as f32 * (col_w + col_gap);
        let cy = rect.y + 14.0;
        let tile = Rect::new(cx, cy, col_w, 76.0);
        canvas.fill_rounded_rect(tile, Radius::uniform(12.0), Color::from_hex(0xF7F9FD));
        canvas.stroke_rounded_rect(
            tile,
            Radius::uniform(12.0),
            Stroke::new(1.0, color.with_opacity(0.22)),
        );
        // 顶部细色条
        canvas.fill_rounded_rect(
            Rect::new(tile.x + 12.0, tile.y + 12.0, 4.0, 16.0),
            Radius::uniform(2.0),
            *color,
        );
        canvas.draw_text_fast(
            fonts,
            label,
            tile.x + 22.0,
            tile.y + 20.0,
            &TextStyle::new(13.2, Color::from_hex(0x3B4D68))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        canvas.draw_text_fast(
            fonts,
            &format!("+{}", format_thousands(*score)),
            tile.x + 12.0,
            tile.y + 45.0,
            &TextStyle::new(22.0, *color)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        canvas.draw_text_fast(
            fonts,
            detail,
            tile.right() - 12.0,
            tile.y + 47.0,
            &TextStyle::new(11.5, Color::from_hex(0x6E7F98))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::RightCenter),
        );
    }

    // 底部五色比例堆叠条
    let bar_y = rect.y + 102.0;
    let bar_h = 10.0;
    let bar_rect = Rect::new(inner_x, bar_y, inner_w, bar_h);
    canvas.fill_rounded_rect(bar_rect, Radius::uniform(5.0), Color::from_hex(0xE8EEF6));
    let total = data.total_score.max(1) as f32;
    let mut cursor = inner_x;
    for (_, _, score, color) in &pillars {
        if *score == 0 {
            continue;
        }
        let seg_w = (*score as f32 / total * inner_w).max(6.0);
        let draw_w = seg_w.min((inner_x + inner_w) - cursor);
        if draw_w > 0.5 {
            canvas.fill_rounded_rect(
                Rect::new(cursor, bar_y, draw_w, bar_h),
                Radius::uniform(4.0),
                *color,
            );
            cursor += draw_w + 2.0;
        }
    }
}

fn draw_role_gallery(
    canvas: &mut Canvas,
    fonts: &FontBook,
    data: &CompanionCardData,
    portraits: &BTreeMap<u32, Image>,
    weapons: &BTreeMap<u32, Image>,
    rect: Rect,
) {
    let r = Radius::uniform(18.0);
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.0, rect.y + 3.0, rect.width, rect.height),
        r,
        Color::rgba(18, 28, 48, 12),
    );
    canvas.fill_rounded_rect(rect, r, Color::rgba(255, 255, 255, 248));
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.0, Color::rgba(24, 38, 64, 22)));

    let hy = rect.y + 27.0;
    canvas.fill_rounded_rect(
        Rect::new(rect.x + GRID_PAD_X, hy - 10.0, 5.0, 20.0),
        Radius::uniform(2.5),
        C_ROLE,
    );
    let title = "计分共鸣者与装备明细";
    let ts = TextStyle::new(18.0, Color::from_hex(0x162238))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, title, rect.x + GRID_PAD_X + 13.0, hy, &ts);
    let tw = fonts.measure_fast(title, &ts).width;
    canvas.draw_text_fast(
        fonts,
        "按单角色贡献总分从高到低排列（仅展示有计分贡献的角色与五星武器）",
        rect.x + GRID_PAD_X + 13.0 + tw + 14.0,
        hy + 0.5,
        &TextStyle::new(12.5, Color::from_hex(0x6E7F98))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    let pill_txt = format!("{} 名计分角色", data.entries.len());
    let ps = TextStyle::new(12.0, C_ROLE)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let pw = fonts.measure_fast(&pill_txt, &ps).width + 18.0;
    let pill = Rect::new(rect.right() - GRID_PAD_X - pw, hy - 11.0, pw, 22.0);
    canvas.fill_rounded_rect(pill, Radius::uniform(11.0), C_ROLE.with_opacity(0.12));
    canvas.draw_text_fast(fonts, &pill_txt, pill.x + pw * 0.5, hy, &ps);

    if data.entries.is_empty() {
        canvas.draw_text_fast(
            fonts,
            "暂无可计分的五星角色或五星武器记录",
            rect.x + rect.width * 0.5,
            rect.y + rect.height * 0.58,
            &TextStyle::new(15.0, Color::from_hex(0x64748B))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
        return;
    }

    let base_y = rect.y + GRID_PAD_TOP;
    for (idx, entry) in data.entries.iter().enumerate() {
        let col = idx % GRID_COLS;
        let row = idx / GRID_COLS;
        let tx = rect.x + GRID_PAD_X + col as f32 * (TILE_W + GRID_GAP_X);
        let ty = base_y + row as f32 * (TILE_H + GRID_GAP_Y);
        draw_role_tile(
            canvas,
            fonts,
            Rect::new(tx, ty, TILE_W, TILE_H),
            entry,
            portraits.get(&entry.role_id),
            entry.weapon_id.and_then(|wid| weapons.get(&wid)),
        );
    }
}

fn draw_role_tile(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    entry: &CompanionRoleEntry,
    portrait: Option<&Image>,
    weapon_img: Option<&Image>,
) {
    let r = Radius::uniform(14.0);
    let is_high = entry.total_score >= 600;
    let bg = if !entry.panel_cached {
        Color::from_hex(0xFFFBF2)
    } else if is_high {
        Color::from_hex(0xFFFDF8)
    } else {
        Color::from_hex(0xF7F9FD)
    };
    let border = if !entry.panel_cached {
        Color::rgba(212, 138, 24, 96)
    } else if is_high {
        Color::rgba(212, 138, 24, 72)
    } else {
        Color::rgba(28, 44, 72, 24)
    };
    canvas.fill_rounded_rect(rect, r, bg);
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.0, border));

    // 左侧大号 72×72 圆角角色头像
    let av_sz = 72.0;
    let ar = Rect::new(
        rect.x + 10.0,
        rect.y + (rect.height - av_sz) * 0.5,
        av_sz,
        av_sz,
    );
    let av_bg = LinearGradient::vertical(
        ar.y,
        ar.bottom(),
        if entry.star_level == 5 {
            Color::from_hex(0x3A2E1A)
        } else {
            Color::from_hex(0x28233A)
        },
        Color::from_hex(0x161D2E),
    );
    canvas.fill_linear_gradient(ar, Radius::uniform(13.0), &av_bg);
    if let Some(img) = portrait
        && let Ok(resized) = img.resize_fit(72, 72, FitMode::Cover, ResizeFilter::Lanczos3)
        && let Ok(mut pc) = Canvas::new(72, 72, Color::TRANSPARENT)
    {
        pc.paste(&resized, 0, 0);
        pc.round_corners(Radius::uniform(13.0));
        canvas.paste(&pc.into_image(), ar.x as i32, ar.y as i32);
    } else {
        let initial: String = entry.role_name.chars().take(1).collect();
        canvas.draw_text_fast(
            fonts,
            &initial,
            ar.x + av_sz * 0.5,
            ar.y + av_sz * 0.5,
            &TextStyle::new(26.0, Color::from_hex(0xFFE394))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }
    canvas.stroke_rounded_rect(
        ar,
        Radius::uniform(13.0),
        Stroke::new(
            1.2,
            if entry.star_level == 5 {
                Color::rgba(218, 162, 54, 150)
            } else {
                Color::rgba(146, 114, 214, 140)
            },
        ),
    );

    // 头像右下角共鸣链 / 未刷新角标
    let (badge_txt, badge_bg) = if !entry.panel_cached {
        ("未刷新".to_owned(), Color::from_hex(0xB46512))
    } else if entry.star_level == 5 {
        let c = entry.chain_count.unwrap_or(0);
        let bg = match c {
            6 => Color::from_hex(0xC83A56),
            3..=5 => Color::from_hex(0xC67B12),
            1..=2 => Color::from_hex(0x2B6FE4),
            _ => Color::rgba(22, 32, 52, 220),
        };
        (format!("{c}链"), bg)
    } else {
        ("4★".to_owned(), Color::from_hex(0x6D4BB8))
    };
    let bs = TextStyle::new(10.5, Color::WHITE)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let bw = fonts.measure_fast(&badge_txt, &bs).width + 10.0;
    let brect = Rect::new(ar.right() - bw - 2.0, ar.bottom() - 18.0, bw, 16.0);
    canvas.fill_rounded_rect(brect, Radius::uniform(5.0), badge_bg);
    canvas.draw_text_fast(fonts, &badge_txt, brect.x + bw * 0.5, brect.y + 8.0, &bs);

    // 顶行：角色名 + 总分
    let tx = ar.right() + 10.0;
    let right_edge = rect.right() - 9.0;

    let score_txt = if !entry.panel_cached || entry.missing_resonance {
        format!("+{}+", entry.total_score)
    } else {
        format!("+{}", entry.total_score)
    };
    let sc_style = TextStyle::new(18.0, if is_high { C_CHAIN } else { C_ROLE })
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::RightCenter);
    canvas.draw_text_fast(fonts, &score_txt, right_edge, rect.y + 21.0, &sc_style);
    let sc_w = fonts.measure_fast(&score_txt, &sc_style).width;

    canvas.draw_text_fast(
        fonts,
        &entry.role_name,
        tx,
        rect.y + 21.0,
        &TextStyle::new(15.5, Color::from_hex(0x162238))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter)
            .max_width((right_edge - tx - sc_w - 6.0).max(60.0))
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    // 透明分项小字（角·链·武）
    let mut parts = Vec::new();
    if entry.base_score > 0 {
        parts.push(format!("角{}", entry.base_score));
    }
    if entry.chain_score > 0 {
        parts.push(format!("链{}", entry.chain_score));
    }
    if entry.weapon_score > 0 {
        parts.push(format!("武{}", entry.weapon_score));
    }
    let breakdown = if parts.is_empty() {
        "基础分 0".to_owned()
    } else {
        parts.join("·")
    };

    // 下半区：大号 44×44 五星武器图标 + 右侧 5 段竖向谐振点标 + 武器名与分项双行
    let mid_y = rect.y + 62.0;
    if let Some(w_name) = &entry.weapon_name {
        let icon_sz = 44.0;
        let wr = Rect::new(tx, mid_y - icon_sz * 0.5, icon_sz, icon_sz);
        let w_bg = LinearGradient::vertical(
            wr.y,
            wr.bottom(),
            Color::from_hex(0x2C354C),
            Color::from_hex(0x192033),
        );
        canvas.fill_linear_gradient(wr, Radius::uniform(9.0), &w_bg);
        if let Some(wimg) = weapon_img
            && let Ok(resized) = wimg.resize_fit(40, 40, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            let ox = wr.x + (icon_sz - resized.width() as f32) * 0.5;
            let oy = wr.y + (icon_sz - resized.height() as f32) * 0.5;
            canvas.paste(&resized, ox.round() as i32, oy.round() as i32);
        }
        canvas.stroke_rounded_rect(
            wr,
            Radius::uniform(9.0),
            Stroke::new(1.0, Color::rgba(218, 162, 54, 130)),
        );

        // 武器右侧 5 段竖向精炼/谐振光点刻度（复用角色排行同款设计）
        let gauge_x = wr.right() + 4.5;
        draw_vertical_refinement_gauge(
            canvas,
            gauge_x,
            wr.y + 3.0,
            icon_sz - 6.0,
            entry.weapon_resonance.unwrap_or(0),
        );

        let info_x = gauge_x + 9.5;
        canvas.draw_text_fast(
            fonts,
            w_name,
            info_x,
            mid_y - 9.0,
            &TextStyle::new(13.0, Color::from_hex(0x283852))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter)
                .max_width((right_edge - info_x).max(52.0))
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
        canvas.draw_text_fast(
            fonts,
            &breakdown,
            info_x,
            mid_y + 10.5,
            &TextStyle::new(11.0, Color::from_hex(0x6D7E98))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter)
                .max_width((right_edge - info_x).max(52.0))
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
    } else {
        let placeholder = if !entry.panel_cached {
            "尚未缓存面板（未计链与武）"
        } else {
            "未装备计分五星武器"
        };
        canvas.draw_text_fast(
            fonts,
            placeholder,
            tx,
            mid_y - 8.5,
            &TextStyle::new(12.0, Color::from_hex(0x8392A8))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter)
                .max_width(right_edge - tx)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
        canvas.draw_text_fast(
            fonts,
            &breakdown,
            tx,
            mid_y + 10.5,
            &TextStyle::new(11.2, Color::from_hex(0x6D7E98))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );
    }
}

/// 伴行卡片批量加载所需的角色头像与武器图标请求清单。
pub(crate) struct CompanionMediaRequests {
    pub roles: Vec<(u32, String)>,
    pub weapons: Vec<(u32, String)>,
}

/// 提取卡片所需的全部角色与武器图标请求清单（供 `CardRenderer` 批量加载）。
pub(crate) fn media_requests(data: &CompanionCardData) -> CompanionMediaRequests {
    let mut role_map: HashMap<u32, String> = HashMap::new();
    let mut weapon_map: HashMap<u32, String> = HashMap::new();
    for entry in &data.entries {
        role_map
            .entry(entry.role_id)
            .or_insert_with(|| entry.role_name.clone());
        if let (Some(wid), Some(wname)) = (entry.weapon_id, &entry.weapon_name) {
            weapon_map.entry(wid).or_insert_with(|| wname.clone());
        }
    }
    CompanionMediaRequests {
        roles: role_map.into_iter().collect(),
        weapons: weapon_map.into_iter().collect(),
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::*;
    use crate::{
        charinfo::model::CharacterSummary, companion::model::CompanionRoleCache,
        integrations::kuro::KuroCompanionAccountInfo,
    };

    fn sample_snapshot() -> CompanionSnapshot {
        let now = Utc::now();
        let roles = vec![
            (1304, "今汐", 5, Some((6, 21010016, 5, Some(5)))),
            (1205, "长离", 5, Some((6, 21020016, 5, Some(1)))),
            (1409, "卡提希娅", 5, Some((3, 21020036, 5, Some(2)))),
            (1505, "守岸人", 5, Some((2, 21050026, 5, Some(1)))),
            (1603, "椿", 5, Some((2, 21020026, 5, Some(1)))),
            (1107, "珂莱塔", 5, Some((1, 21030016, 5, Some(1)))),
            (1506, "菲比", 5, Some((0, 21050036, 5, Some(1)))),
            (1404, "忌炎", 5, Some((1, 21010015, 5, Some(1)))),
            (1305, "相里要", 5, Some((0, 21040016, 5, Some(1)))),
            (1105, "折枝", 5, Some((0, 21050016, 5, Some(1)))),
            (1503, "维里奈", 5, Some((3, 21050014, 4, None))),
            (1203, "安可", 5, None),
            (1501, "漂泊者·衍射", 5, Some((6, 21020015, 5, Some(5)))),
        ];

        let mut summaries = Vec::new();
        let mut cached = Vec::new();
        for (id, name, star, cache) in roles {
            summaries.push(CharacterSummary {
                role_id: id,
                role_name: name.to_owned(),
                star_level: star,
                level: 90,
                attribute_id: 5,
                attribute_name: Some("衍射".to_owned()),
                weapon_type_id: 1,
                weapon_type_name: Some("长刃".to_owned()),
                breach: Some(6),
                chain_unlock_num: Some(cache.map_or(0, |(c, _, _, _)| c)),
                extra: BTreeMap::new(),
            });
            if let Some((chains, wid, wstar, wres)) = cache {
                cached.push(CompanionRoleCache {
                    role_id: id,
                    chain_count: chains,
                    weapon_id: wid,
                    weapon_star_level: wstar,
                    weapon_resonance: wres,
                    checked_at: now,
                });
            }
        }

        let account: KuroCompanionAccountInfo = serde_json::from_value(serde_json::json!({
            "name": "索拉里斯漂泊者",
            "id": 100123456,
            "activeDays": 580,
            "achievementCount": 640
        }))
        .unwrap();
        CompanionSnapshot {
            account,
            roles: summaries,
            cached_roles: cached,
        }
    }

    #[test]
    fn scores_companion_accurately_and_excludes_rover() {
        let snap = sample_snapshot();
        let data = build_companion_card_data("100123456", &snap, None);
        assert_eq!(data.active_score, 5800);
        assert_eq!(data.achievement_score, 1280);
        // 13 名角色排除漂泊者(1501) -> 12 名五星角色
        assert_eq!(data.five_star_role_count, 12);
        assert_eq!(data.role_base_score, 1200);
        assert_eq!(data.missing_panel_count, 1);
        assert!(data.incomplete);
        assert_eq!(data.entries[0].role_name, "今汐");
        assert_eq!(data.entries[0].total_score, 1200);
    }

    #[test]
    #[ignore]
    fn render_companion_preview_to_artifacts() {
        let out_dir = std::path::Path::new(
            "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f",
        );
        let catalog = Catalog::bundled().ok();
        let snap = sample_snapshot();
        let data = build_companion_card_data("100123456", &snap, catalog.as_deref());

        // 从本地 gsuid_core 素材库加载真实头像与武器图标以还原实机视觉效果
        let res_root = std::path::Path::new(
            "/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource",
        );
        let mut portraits = BTreeMap::new();
        let mut weapons = BTreeMap::new();
        for entry in &data.entries {
            let p = res_root
                .join("waves_avatar")
                .join(format!("role_head_{}.png", entry.role_id));
            if let Ok(bytes) = std::fs::read(&p)
                && let Ok(img) = Image::decode(&bytes)
            {
                portraits.insert(entry.role_id, img);
            }
            if let Some(wid) = entry.weapon_id {
                let wp = res_root
                    .join("waves_weapon")
                    .join(format!("weapon_{wid}.png"));
                if let Ok(bytes) = std::fs::read(&wp)
                    && let Ok(img) = Image::decode(&bytes)
                {
                    weapons.insert(wid, img);
                }
            }
        }
        let avatar = portraits.get(&1304);
        render_companion_card_rgba(&data, &portraits, &weapons, avatar)
            .unwrap()
            .save(out_dir.join("wuwann_companion_preview.png"))
            .unwrap();
    }
}
