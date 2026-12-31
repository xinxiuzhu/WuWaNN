//! 高定白瓷 × 曜石全息蓝「全息战略 (`ww全息`)」强敌讨伐典藏画册绘制器（纯 `nuono-canvas`）。
//!
//! 视觉与结构工艺（1200px 宽画幅 · 大尺寸高辨识度全息展陈）：
//! - 顶栏：全插件统一的圆形头像玩家胶囊（接入 `AvatarStore` 与并发拉取的 `role_base_info`）
//! - 曜石全息总览带：深曜石蓝底板 + 84px 矢量全息棱晶徽章 + 苍蓝流金进度条 + 已攻克/难度进度/最快速通三项指标 + 64px 超大鎏金满难计数
//! - 第一展区「已攻克首领」：双列 `628×210px` 大画幅典藏战绩铭牌，左侧 `196px` 曜石全息舱展示 168px 透明全息首领立绘与罗马难度章，右侧呈现大号首领名、38px 通关用时与三张 `118×118` 正方圆角角色肖像卡（满铺柔光立绘 + 底部深曜石铭牌 + 右上角 `{链}+{精}` 宝石角标）
//! - 第二展区「待挑战首领」：四列 `306×104px` 紧凑全息图鉴砖，完整呈现全部未挑战首领官方立绘且清晰易读

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

use anyhow::{Result, ensure};
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, SvgIcon, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::{ImageOutputSettings, PluginAssets};

use crate::{
    charinfo::CharacterSummary,
    graphics::encode_canvas,
    integrations::kuro::{KuroHologramChallenge, KuroHologramRecord},
    overview::{CachedRoleGear, OverviewPlayerProfile},
    render::theme::{
        ElementPalette, NUM_FONT_FAMILY, PlayerCapsuleInfo, draw_atmospheric_background,
        draw_diamond, draw_glass_panel, draw_nuono_footer, draw_player_capsule_header,
        player_capsule_header_height, wuwann_font_book,
    },
};

use super::tower_card::{decode_tower_images, prepare_tower_images};

/// 全插件竖版统一 1200px 宽画幅，收紧外边距让手机端直读更清晰大气。
const CANVAS_WIDTH: u32 = 1200;
const MARGIN_X: f32 = 24.0;
const TOP_Y: f32 = 22.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

const SUMMARY_H: f32 = 136.0;
const SECTION_HEADER_H: f32 = 44.0;
const CLEARED_COL_GAP: f32 = 16.0;
const CLEARED_ROW_GAP: f32 = 16.0;
const CLEARED_CARD_H: f32 = 198.0;

const UNCLEARED_COLS: usize = 4;
const UNCLEARED_COL_GAP: f32 = 14.0;
const UNCLEARED_ROW_GAP: f32 = 14.0;
const UNCLEARED_CARD_H: f32 = 100.0;

const MAX_HOLOGRAM_ASSET_URLS: usize = 128;

#[derive(Debug, Clone)]
pub(crate) struct HologramRoleSlot {
    pub name: String,
    pub level: Option<u32>,
    pub star_level: u32,
    pub chain: Option<u8>,
    pub weapon_resonance: Option<u8>,
    pub portrait: Option<Image>,
}

#[derive(Debug, Clone)]
pub(crate) struct HologramBossView {
    pub group_order: u64,
    pub boss_name: String,
    pub boss_level: Option<u32>,
    pub max_difficulty: u32,
    pub total_difficulties: u32,
    pub cleared_difficulty_count: u32,
    pub pass_time_secs: Option<u64>,
    pub boss_head: Option<Image>,
    pub roles: Vec<HologramRoleSlot>,
}

impl HologramBossView {
    fn is_cleared(&self) -> bool {
        self.max_difficulty > 0
    }

    fn is_max_difficulty(&self) -> bool {
        self.total_difficulties > 0 && self.max_difficulty >= self.total_difficulties
    }
}

#[derive(Debug, Clone)]
pub(crate) struct HologramCardData {
    pub player: PlayerCapsuleInfo,
    pub is_unlock: Option<bool>,
    pub open: Option<bool>,
    pub cleared_bosses: Vec<HologramBossView>,
    pub uncleared_bosses: Vec<HologramBossView>,
}

impl HologramCardData {
    fn total_bosses(&self) -> usize {
        self.cleared_bosses.len() + self.uncleared_bosses.len()
    }

    fn max_difficulty_bosses(&self) -> usize {
        self.cleared_bosses
            .iter()
            .filter(|b| b.is_max_difficulty())
            .count()
    }

    fn difficulty_progress(&self) -> (u32, u32) {
        let mut done = 0u32;
        let mut total = 0u32;
        for b in self
            .cleared_bosses
            .iter()
            .chain(self.uncleared_bosses.iter())
        {
            done += b.cleared_difficulty_count;
            total += b.total_difficulties;
        }
        (done, total)
    }

    /// 优先取难度 VI 满难中最快的一场；若尚未通关满难，则取已通关记录中最快的一场。
    fn fastest_highlight(&self) -> Option<(&str, u64, bool)> {
        let max_fastest = self
            .cleared_bosses
            .iter()
            .filter(|b| b.is_max_difficulty())
            .filter_map(|b| b.pass_time_secs.filter(|&t| t > 0).map(|t| (b, t)))
            .min_by_key(|(_, t)| *t);
        if let Some((b, t)) = max_fastest {
            return Some((b.boss_name.as_str(), t, true));
        }
        self.cleared_bosses
            .iter()
            .filter_map(|b| b.pass_time_secs.filter(|&t| t > 0).map(|t| (b, t)))
            .min_by_key(|(_, t)| *t)
            .map(|(b, t)| (b.boss_name.as_str(), t, false))
    }
}

fn is_challenge_cleared(c: &KuroHologramChallenge) -> bool {
    c.pass_time.unwrap_or(0) > 0 || !c.roles.as_deref().unwrap_or_default().is_empty()
}

/// 收集全息战略中全部首领头像与已通关队伍角色头像 URL。
pub(crate) fn collect_hologram_asset_urls(record: &KuroHologramRecord) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut urls = Vec::new();
    let Some(groups) = &record.challenge_info else {
        return urls;
    };
    let mut push_url = |raw: Option<&str>| {
        if urls.len() >= MAX_HOLOGRAM_ASSET_URLS {
            return;
        }
        if let Some(u) = raw
            .map(str::trim)
            .filter(|s| s.starts_with("https://") && !s.ends_with("/null"))
            && seen.insert(u.to_owned())
        {
            urls.push(u.to_owned());
        }
    };

    for challenges in groups.values() {
        let best = challenges
            .iter()
            .filter(|c| is_challenge_cleared(c))
            .max_by_key(|c| c.difficulty.unwrap_or(0))
            .or_else(|| challenges.last());
        let Some(entry) = best else {
            continue;
        };
        push_url(
            entry
                .boss_head_icon
                .as_deref()
                .or(entry.boss_icon_url.as_deref()),
        );
        if is_challenge_cleared(entry) {
            for role in entry.roles.as_deref().unwrap_or_default().iter().take(3) {
                push_url(role.role_head_icon.as_deref());
            }
        }
    }
    urls
}

/// 复用 `abyss/` 本地持久化缓存并发拉取全息首领与角色头像。
pub(crate) async fn prepare_hologram_images(
    store: Option<&PluginAssets>,
    urls: Vec<String>,
) -> BTreeMap<String, Arc<[u8]>> {
    prepare_tower_images(store, urls).await
}

pub(crate) fn decode_hologram_images(raw: &BTreeMap<String, Arc<[u8]>>) -> BTreeMap<String, Image> {
    decode_tower_images(raw)
}

/// 从 `KuroHologramRecord`、本人角色目录与本地缓存武器精炼组装全息战略数据。
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_hologram_card_data(
    uid: &str,
    record: &KuroHologramRecord,
    roster: &[CharacterSummary],
    cached_gear: &BTreeMap<u32, CachedRoleGear>,
    profile: Option<&OverviewPlayerProfile>,
    is_visitor: bool,
    player_avatar: Option<Image>,
    images_by_url: &BTreeMap<String, Image>,
) -> HologramCardData {
    // 仅在角色名唯一对应一个 `role_id` 时关联链数与精炼，避免多属性「漂泊者」错配
    let mut name_counts: HashMap<&str, usize> = HashMap::new();
    for c in roster {
        let trimmed = c.role_name.trim();
        if !trimmed.is_empty() {
            *name_counts.entry(trimmed).or_insert(0) += 1;
        }
    }
    let mut unique_roster: HashMap<&str, &CharacterSummary> = HashMap::new();
    for c in roster {
        let trimmed = c.role_name.trim();
        if name_counts.get(trimmed).copied() == Some(1) {
            unique_roster.insert(trimmed, c);
        }
    }

    let mut cleared_bosses = Vec::new();
    let mut uncleared_bosses = Vec::new();

    if let Some(groups) = &record.challenge_info {
        for (group_key, challenges) in groups {
            if challenges.is_empty() {
                continue;
            }
            let group_order = group_key.parse::<u64>().unwrap_or(0);
            let total_difficulties = challenges
                .iter()
                .filter_map(|c| c.difficulty)
                .max()
                .unwrap_or(challenges.len() as u32)
                .clamp(1, 6);

            let cleared_entries: Vec<&KuroHologramChallenge> = challenges
                .iter()
                .filter(|c| is_challenge_cleared(c))
                .collect();
            let cleared_difficulty_count =
                cleared_entries.len().min(total_difficulties as usize) as u32;

            let best = cleared_entries
                .iter()
                .copied()
                .max_by_key(|c| c.difficulty.unwrap_or(0))
                .or_else(|| challenges.last());
            let Some(entry) = best else {
                continue;
            };

            let max_difficulty = if cleared_entries.is_empty() {
                0
            } else {
                entry.difficulty.unwrap_or(cleared_difficulty_count).min(6)
            };
            let boss_name = entry
                .boss_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("未知首领")
                .to_owned();
            let boss_head = entry
                .boss_head_icon
                .as_deref()
                .or(entry.boss_icon_url.as_deref())
                .map(str::trim)
                .and_then(|u| images_by_url.get(u).cloned());

            let roles = if cleared_entries.is_empty() {
                Vec::new()
            } else {
                entry
                    .roles
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .take(3)
                    .map(|r| {
                        let name = r
                            .role_name
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("未知角色")
                            .to_owned();
                        let roster_hit = unique_roster.get(name.as_str()).copied();
                        let star_level = roster_hit
                            .map(|c| c.star_level)
                            .filter(|&s| s == 4 || s == 5)
                            .unwrap_or(5);
                        let gear = roster_hit.and_then(|c| cached_gear.get(&c.role_id).copied());
                        let chain = roster_hit
                            .and_then(|c| c.chain_unlock_num)
                            .and_then(|c| u8::try_from(c).ok())
                            .filter(|&c| c <= 6)
                            .or_else(|| gear.map(|g| g.chain));
                        let weapon_resonance = gear.and_then(|g| g.weapon_resonance);
                        let portrait = r
                            .role_head_icon
                            .as_deref()
                            .map(str::trim)
                            .and_then(|u| images_by_url.get(u).cloned());
                        HologramRoleSlot {
                            name,
                            level: r.role_level.filter(|&lv| lv > 0),
                            star_level,
                            chain,
                            weapon_resonance,
                            portrait,
                        }
                    })
                    .collect()
            };

            let view = HologramBossView {
                group_order,
                boss_name,
                boss_level: entry.boss_level.filter(|&lv| lv > 0),
                max_difficulty,
                total_difficulties,
                cleared_difficulty_count,
                pass_time_secs: entry.pass_time.filter(|&t| t > 0),
                boss_head,
                roles,
            };
            if view.is_cleared() {
                cleared_bosses.push(view);
            } else {
                uncleared_bosses.push(view);
            }
        }
    }

    // 已攻克首领按最高难度降序、同难度按最新首领（group_order 降序）排列
    cleared_bosses.sort_by(|a, b| {
        b.max_difficulty
            .cmp(&a.max_difficulty)
            .then_with(|| b.group_order.cmp(&a.group_order))
    });
    // 待挑战首领按最新首领（group_order 降序）排列，优先呈现版本新强敌
    uncleared_bosses.sort_by_key(|a| std::cmp::Reverse(a.group_order));

    let nickname = profile
        .and_then(|p| p.nickname.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("漂泊者")
        .to_owned();

    HologramCardData {
        player: PlayerCapsuleInfo {
            nickname,
            uid: uid.to_owned(),
            region_badge: is_visitor.then(|| "公开访客".to_owned()),
            union_level: profile.and_then(|p| p.union_level),
            world_level: profile.and_then(|p| p.world_level),
            avatar: player_avatar,
        },
        is_unlock: record.is_unlock,
        open: record.open,
        cleared_bosses,
        uncleared_bosses,
    }
}

/// 渲染「全息战略」高定典藏画册并返回 `RgbaImage`。
#[cfg(test)]
pub(crate) fn render_hologram_card_rgba(data: &HologramCardData) -> Result<RgbaImage> {
    let canvas = render_hologram_card_canvas(data)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("全息战略画布转换失败"))
}

fn render_hologram_card_canvas(data: &HologramCardData) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(5);

    let header_h = player_capsule_header_height(CONTENT_W);
    let has_any = data.total_bosses() > 0;

    let cleared_block_h = if !data.cleared_bosses.is_empty() {
        let rows = data.cleared_bosses.len().div_ceil(2) as f32;
        SECTION_HEADER_H + rows * CLEARED_CARD_H + (rows - 1.0) * CLEARED_ROW_GAP
    } else {
        0.0
    };
    let uncleared_block_h = if !data.uncleared_bosses.is_empty() {
        let rows = data.uncleared_bosses.len().div_ceil(UNCLEARED_COLS) as f32;
        SECTION_HEADER_H + rows * UNCLEARED_CARD_H + (rows - 1.0) * UNCLEARED_ROW_GAP
    } else {
        0.0
    };

    let body_content_h = if !has_any {
        196.0
    } else {
        let gap_between = if cleared_block_h > 0.0 && uncleared_block_h > 0.0 {
            24.0
        } else {
            0.0
        };
        cleared_block_h + gap_between + uncleared_block_h
    };

    let total_h =
        (TOP_Y + header_h + SUMMARY_H + 22.0 + body_content_h + 18.0 + 62.0).ceil() as u32;
    ensure!(total_h <= 8_000, "全息战略画布高度超过安全限制");

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_mid)?;
    draw_atmospheric_background(&mut canvas, &palette);

    // 1. 全插件统一的圆形头像玩家胶囊顶栏
    let mut y = draw_player_capsule_header(
        &mut canvas,
        fonts,
        &palette,
        &data.player,
        MARGIN_X,
        TOP_Y,
        CONTENT_W,
    );

    // 2. 曜石全息总览横幅
    draw_hologram_summary(&mut canvas, fonts, data, y);
    y += SUMMARY_H + 22.0;

    // 3. 首领战绩双展区
    if !has_any {
        draw_empty_hologram(&mut canvas, fonts, &palette, data, y, body_content_h);
        y += body_content_h + 18.0;
    } else {
        if !data.cleared_bosses.is_empty() {
            let max_cnt = data.max_difficulty_bosses();
            let sub = format!(
                "{} / {} 首领 · 满难 {} 位",
                data.cleared_bosses.len(),
                data.total_bosses(),
                max_cnt
            );
            draw_section_header(
                &mut canvas,
                fonts,
                y,
                "已攻克首领",
                &sub,
                Some("难度 VI 鎏金 · 30秒内速通高亮"),
                Color::from_hex(0xC99022),
            );
            y += SECTION_HEADER_H;

            let card_w = (CONTENT_W - CLEARED_COL_GAP) * 0.5;
            for (idx, boss) in data.cleared_bosses.iter().enumerate() {
                let col = idx % 2;
                let row = idx / 2;
                let cx = MARGIN_X + col as f32 * (card_w + CLEARED_COL_GAP);
                let cy = y + row as f32 * (CLEARED_CARD_H + CLEARED_ROW_GAP);
                draw_cleared_boss_card(
                    &mut canvas,
                    fonts,
                    boss,
                    Rect::new(cx, cy, card_w, CLEARED_CARD_H),
                );
            }
            let rows = data.cleared_bosses.len().div_ceil(2) as f32;
            y += rows * CLEARED_CARD_H + (rows - 1.0) * CLEARED_ROW_GAP;
            if !data.uncleared_bosses.is_empty() {
                y += 24.0;
            }
        }

        if !data.uncleared_bosses.is_empty() {
            let sub = format!("{} 位 · 尚未通关难度 I", data.uncleared_bosses.len());
            draw_section_header(
                &mut canvas,
                fonts,
                y,
                "待挑战首领",
                &sub,
                None,
                Color::from_hex(0x5A96C8),
            );
            y += SECTION_HEADER_H;

            let tile_w = (CONTENT_W - UNCLEARED_COL_GAP * (UNCLEARED_COLS as f32 - 1.0))
                / UNCLEARED_COLS as f32;
            for (idx, boss) in data.uncleared_bosses.iter().enumerate() {
                let col = idx % UNCLEARED_COLS;
                let row = idx / UNCLEARED_COLS;
                let tx = MARGIN_X + col as f32 * (tile_w + UNCLEARED_COL_GAP);
                let ty = y + row as f32 * (UNCLEARED_CARD_H + UNCLEARED_ROW_GAP);
                draw_uncleared_boss_tile(
                    &mut canvas,
                    fonts,
                    boss,
                    Rect::new(tx, ty, tile_w, UNCLEARED_CARD_H),
                );
            }
            let rows = data.uncleared_bosses.len().div_ceil(UNCLEARED_COLS) as f32;
            y += rows * UNCLEARED_CARD_H + (rows - 1.0) * UNCLEARED_ROW_GAP;
        }
        y += 18.0;
    }

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, y + 2.0, CONTENT_W);

    Ok(canvas)
}

pub(crate) fn render_hologram_card_with_output(
    data: &HologramCardData,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_hologram_card_canvas(data)?;
    encode_canvas(canvas, output)
}

/// 顶部曜石全息总览横幅（1260×124px）。
fn draw_hologram_summary(canvas: &mut Canvas, fonts: &FontBook, data: &HologramCardData, y: f32) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, SUMMARY_H);
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.5, rect.y + 5.0, rect.width, rect.height),
        Radius::uniform(22.0),
        Color::rgba(14, 20, 34, 38),
    );

    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    if let Ok(mut banner) = Canvas::new(cw, ch, Color::from_hex(0x121826)) {
        let local = Rect::new(0.0, 0.0, cw as f32, ch as f32);
        let bg = LinearGradient::horizontal(
            0.0,
            cw as f32,
            Color::from_hex(0x1B2942),
            Color::from_hex(0x111520),
        );
        banner.fill_linear_gradient(local, Radius::ZERO, &bg);

        // 全息蓝 × 鎏金双光晕与星轨雷达纹样
        let filigree_svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {cw} {ch}" width="{cw}" height="{ch}">
  <defs>
    <radialGradient id="hg1" cx="92%" cy="50%" r="28%">
      <stop offset="0%" stop-color="#F5D57E" stop-opacity="0.22"/>
      <stop offset="60%" stop-color="#C98D1E" stop-opacity="0.06"/>
      <stop offset="100%" stop-color="#C98D1E" stop-opacity="0"/>
    </radialGradient>
    <radialGradient id="hg2" cx="6%" cy="50%" r="20%">
      <stop offset="0%" stop-color="#58B8FF" stop-opacity="0.28"/>
      <stop offset="100%" stop-color="#58B8FF" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect width="{cw}" height="{ch}" fill="url(#hg1)"/>
  <rect width="{cw}" height="{ch}" fill="url(#hg2)"/>
  <circle cx="{cx_r}" cy="{cy_m}" r="138" fill="none" stroke="#80CCFF" stroke-opacity="0.11" stroke-width="1"/>
  <circle cx="{cx_r}" cy="{cy_m}" r="176" fill="none" stroke="#F5D57E" stroke-opacity="0.08" stroke-width="1"/>
  <line x1="20" y1="1.5" x2="{x_end}" y2="1.5" stroke="#8BD2FF" stroke-opacity="0.30" stroke-width="1"/>
</svg>"##,
            cx_r = cw as i32 - 115,
            cy_m = ch as i32 / 2,
            x_end = cw as i32 - 20,
        );
        if let Ok(svg) = SvgIcon::from_viewbox_padded(filigree_svg.as_bytes(), cw, ch, 0.0) {
            banner.paste_svg(&svg, 0, 0);
        }

        let cy = ch as f32 * 0.5;

        // 左侧自绘矢量全息棱晶方章（82×82 大尺寸锐利全息蓝金棱钻）
        let badge = Rect::new(24.0, cy - 41.0, 82.0, 82.0);
        banner.fill_rounded_rect(badge, Radius::uniform(20.0), Color::rgba(92, 186, 255, 22));
        banner.stroke_rounded_rect(
            badge,
            Radius::uniform(20.0),
            Stroke::new(1.3, Color::rgba(130, 206, 255, 170)),
        );
        let emblem_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64">
  <defs>
    <linearGradient id="p1" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="#9BE3FF"/>
      <stop offset="55%" stop-color="#4AA4F8"/>
      <stop offset="100%" stop-color="#275BC4"/>
    </linearGradient>
    <linearGradient id="p2" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="#FCE29A"/>
      <stop offset="100%" stop-color="#C98D1E"/>
    </linearGradient>
  </defs>
  <polygon points="32,6 54,24 32,58 10,24" fill="url(#p1)" fill-opacity="0.28" stroke="#9BE3FF" stroke-width="1.6"/>
  <polygon points="32,12 46,24 32,48 18,24" fill="url(#p1)" fill-opacity="0.72" stroke="#D2F2FF" stroke-width="1.2"/>
  <polygon points="32,12 32,48 18,24" fill="#FFFFFF" fill-opacity="0.24"/>
  <polygon points="32,20 38,26 32,34 26,26" fill="url(#p2)"/>
  <circle cx="32" cy="26" r="24" fill="none" stroke="#9BE3FF" stroke-opacity="0.32" stroke-width="1" stroke-dasharray="3 4"/>
</svg>"##;
        if let Ok(svg) = SvgIcon::from_viewbox_padded(emblem_svg.as_bytes(), 66, 66, 0.0) {
            banner.paste_svg(
                &svg,
                (badge.x + 8.0).round() as i32,
                (badge.y + 8.0).round() as i32,
            );
        }

        let total_bosses = data.total_bosses();
        let max_cleared = data.max_difficulty_bosses();
        let (done_diffs, total_diffs) = data.difficulty_progress();

        // 标题 + 满难状态胶囊 + 副标题 + 全息流金进度轨
        let tx = 120.0;
        let title = "全息战略 · 强敌讨伐";
        let tstyle = TextStyle::new(28.5, Color::from_hex(0xFCE29A))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        banner.draw_text_fast(fonts, title, tx, 38.0, &tstyle);
        let tw = fonts.measure_fast(title, &tstyle).width;

        if total_bosses > 0 {
            let all_max = max_cleared == total_bosses;
            let pill_txt = if all_max {
                "全满难制霸".to_owned()
            } else {
                format!("满难 {max_cleared} / {total_bosses}")
            };
            let pstyle = TextStyle::new(
                13.5,
                if all_max {
                    Color::from_hex(0x221706)
                } else {
                    Color::from_hex(0xBCE4FF)
                },
            )
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
            let pw = fonts.measure_fast(&pill_txt, &pstyle).width + 20.0;
            let prect = Rect::new(tx + tw + 12.0, 24.5, pw, 27.0);
            if all_max {
                let pgrad = LinearGradient::horizontal(
                    prect.x,
                    prect.right(),
                    Color::from_hex(0xF8DF90),
                    Color::from_hex(0xD49B2C),
                );
                banner.fill_linear_gradient(prect, Radius::uniform(13.5), &pgrad);
            } else {
                banner.fill_rounded_rect(
                    prect,
                    Radius::uniform(13.5),
                    Color::rgba(74, 164, 248, 38),
                );
                banner.stroke_rounded_rect(
                    prect,
                    Radius::uniform(13.5),
                    Stroke::new(1.0, Color::rgba(130, 206, 255, 138)),
                );
            }
            banner.draw_text_fast(fonts, &pill_txt, prect.x + pw * 0.5, 38.0, &pstyle);
        }

        let sub = format!(
            "已攻克 {} / {} 首领   ·   累计通关 {done_diffs} / {total_diffs} 难度",
            data.cleared_bosses.len(),
            total_bosses,
        );
        banner.draw_text_fast(
            fonts,
            &sub,
            tx,
            75.0,
            &TextStyle::new(15.0, Color::from_hex(0xB8C6DA))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );

        let bar_w = 340.0;
        let track = Rect::new(tx, 103.0, bar_w, 7.5);
        banner.fill_rounded_rect(track, Radius::uniform(3.75), Color::rgba(255, 255, 255, 24));
        if total_diffs > 0 && done_diffs > 0 {
            let ratio = (done_diffs as f32 / total_diffs as f32).clamp(0.0, 1.0);
            let fw = (bar_w * ratio).max(8.0);
            let bar_grad = LinearGradient::horizontal(
                track.x,
                track.x + fw,
                Color::from_hex(0x4AA4F8),
                Color::from_hex(0xFCE29A),
            );
            banner.fill_linear_gradient(
                Rect::new(track.x, track.y, fw, track.height),
                Radius::uniform(3.75),
                &bar_grad,
            );
            banner.fill_circle(
                track.x + fw - 3.5,
                track.y + 3.75,
                5.5,
                Color::rgba(255, 242, 198, 128),
            );
            banner.fill_circle(track.x + fw - 3.5, track.y + 3.75, 2.6, Color::WHITE);
        }

        // 中右：三项不重复核心战绩指标（已攻克首领 / 总通关难度 / 最快速通）
        let right_hero_zone = cw as f32 - 226.0;
        let kpi_w1 = 108.0;
        let kpi_w2 = 120.0;
        let kpi_w3 = 160.0;
        let kpi_total = kpi_w1 + kpi_w2 + kpi_w3;
        let kx0 = (right_hero_zone - kpi_total - 12.0).max(tx + 362.0);
        if kx0 + kpi_total <= right_hero_zone - 8.0 {
            let fastest = data.fastest_highlight();
            let (fast_val, fast_label) = match fastest {
                Some((boss, secs, is_max)) => (
                    format_pass_time(secs),
                    if is_max {
                        format!("最快满难 · {boss}")
                    } else {
                        format!("最快 · {boss}")
                    },
                ),
                None => ("--".to_owned(), "最快用时".to_owned()),
            };
            let kpis = [
                (
                    kx0,
                    kpi_w1,
                    format!("{} / {total_bosses}", data.cleared_bosses.len()),
                    "已攻克首领".to_owned(),
                    Color::from_hex(0xFCE29A),
                ),
                (
                    kx0 + kpi_w1,
                    kpi_w2,
                    format!("{done_diffs} / {total_diffs}"),
                    "总通关难度".to_owned(),
                    Color::from_hex(0x8BD2FF),
                ),
                (
                    kx0 + kpi_w1 + kpi_w2,
                    kpi_w3,
                    fast_val,
                    fast_label,
                    Color::from_hex(0xF0B298),
                ),
            ];
            for (idx, (sx, sw, val, lbl, dot_col)) in kpis.into_iter().enumerate() {
                if idx > 0 {
                    banner.stroke_line(
                        Point::new(sx, 28.0),
                        Point::new(sx, ch as f32 - 28.0),
                        Stroke::new(1.0, Color::rgba(194, 212, 236, 48)),
                    );
                }
                let scx = sx + sw * 0.5;
                banner.draw_text_fast(
                    fonts,
                    &val,
                    scx,
                    50.0,
                    &TextStyle::new(
                        24.5,
                        if idx == 0 {
                            Color::from_hex(0xFCE29A)
                        } else {
                            Color::WHITE
                        },
                    )
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
                );
                let lstyle = TextStyle::new(13.0, Color::from_hex(0xACBACF))
                    .weight(FontWeight::SemiBold)
                    .max_width(sw - 16.0)
                    .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                    .anchor(TextAnchor::LeftCenter);
                let lw = fonts.measure_fast(&lbl, &lstyle).width.min(sw - 16.0);
                let lx = scx - (lw + 11.0) * 0.5;
                banner.fill_circle(lx + 3.5, 88.0, 3.5, dot_col);
                banner.draw_text_fast(fonts, &lbl, lx + 11.0, 88.0, &lstyle);
            }
        }

        // 极右：超大鎏金满难首领读数
        banner.stroke_line(
            Point::new(right_hero_zone, 24.0),
            Point::new(right_hero_zone, ch as f32 - 24.0),
            Stroke::new(1.1, Color::rgba(222, 186, 102, 85)),
        );
        let rx = right_hero_zone + 22.0;
        let big_str = max_cleared.to_string();
        let bstyle = TextStyle::new(58.0, Color::from_hex(0xFCE29A))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        banner.draw_text_fast(fonts, &big_str, rx, cy - 10.0, &bstyle);
        let bw = fonts.measure_fast(&big_str, &bstyle).width;
        banner.draw_text_fast(
            fonts,
            &format!(" / {total_bosses}"),
            rx + bw + 5.0,
            cy + 2.0,
            &TextStyle::new(23.0, Color::from_hex(0xA4B4CA))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        banner.draw_text_fast(
            fonts,
            "难度 VI 满难首领",
            rx + 2.0,
            ch as f32 - 26.0,
            &TextStyle::new(14.0, Color::from_hex(0x9EC0E2))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );

        banner.round_corners(Radius::uniform(22.0));
        canvas.paste(
            &banner.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(22.0),
        Stroke::new(1.4, Color::rgba(148, 200, 244, 155)),
    );
}

fn draw_section_header(
    canvas: &mut Canvas,
    fonts: &FontBook,
    y: f32,
    title: &str,
    count_text: &str,
    right_hint: Option<&str>,
    accent: Color,
) {
    let cy = y + 19.0;
    draw_diamond(canvas, MARGIN_X + 8.0, cy, 5.5, accent);
    let tstyle = TextStyle::new(23.0, Color::from_hex(0x182030))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    let tx = MARGIN_X + 22.0;
    canvas.draw_text_fast(fonts, title, tx, cy, &tstyle);
    let tw = fonts.measure_fast(title, &tstyle).width;

    let cstyle = TextStyle::new(14.0, accent)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let cw = fonts.measure_fast(count_text, &cstyle).width + 22.0;
    let crect = Rect::new(tx + tw + 14.0, cy - 13.0, cw, 26.0);
    canvas.fill_rounded_rect(crect, Radius::uniform(13.0), accent.with_opacity(0.12));
    canvas.stroke_rounded_rect(
        crect,
        Radius::uniform(13.0),
        Stroke::new(0.9, accent.with_opacity(0.36)),
    );
    canvas.draw_text_fast(fonts, count_text, crect.x + cw * 0.5, cy, &cstyle);

    if let Some(hint) = right_hint {
        canvas.draw_text_fast(
            fonts,
            hint,
            MARGIN_X + CONTENT_W,
            cy,
            &TextStyle::new(14.0, Color::from_hex(0x78849A))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::RightCenter),
        );
    }
}

/// 单张「已攻克首领」大画幅典藏战绩铭牌（628×210px）：左侧 196px 曜石全息舱 + 右侧大号战绩与 3 张 118×118 正方圆角角色卡。
fn draw_cleared_boss_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    boss: &HologramBossView,
    rect: Rect,
) {
    let is_max = boss.is_max_difficulty();
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.5, rect.y + 5.0, rect.width, rect.height),
        Radius::uniform(20.0),
        Color::rgba(22, 28, 42, 22),
    );

    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    let chamber_w = 176.0f32;

    if let Ok(mut card) = Canvas::new(cw, ch, Color::WHITE) {
        // 右侧白瓷丝缎底板（满难暖香槟丝缎，未满难冷月白瓷）
        let right_bg = if is_max {
            LinearGradient::vertical(
                0.0,
                ch as f32,
                Color::from_hex(0xFFFFFF),
                Color::from_hex(0xFAF3E5),
            )
        } else {
            LinearGradient::vertical(
                0.0,
                ch as f32,
                Color::from_hex(0xFFFFFF),
                Color::from_hex(0xF2F6FC),
            )
        };
        card.fill_linear_gradient(
            Rect::new(chamber_w, 0.0, cw as f32 - chamber_w, ch as f32),
            Radius::ZERO,
            &right_bg,
        );

        // 左侧 196×210 曜石全息展示舱（深底让官方透明全息蓝首领立绘自然泛光）
        let chamber_grad = LinearGradient::vertical(
            0.0,
            ch as f32,
            if is_max {
                Color::from_hex(0x1D2940)
            } else {
                Color::from_hex(0x1A2538)
            },
            Color::from_hex(0x0E131E),
        );
        card.fill_linear_gradient(
            Rect::new(0.0, 0.0, chamber_w, ch as f32),
            Radius::ZERO,
            &chamber_grad,
        );

        let chamber_w_u32 = chamber_w.round() as u32;
        let chamber_svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {chamber_w_u32} {ch}" width="{chamber_w_u32}" height="{ch}">
  <defs>
    <radialGradient id="bhg" cx="52%" cy="48%" r="54%">
      <stop offset="0%" stop-color="#58C4FF" stop-opacity="0.34"/>
      <stop offset="65%" stop-color="#3578E5" stop-opacity="0.10"/>
      <stop offset="100%" stop-color="#0E131E" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect width="{chamber_w_u32}" height="{ch}" fill="url(#bhg)"/>
  <circle cx="{cx}" cy="{cy}" r="74" fill="none" stroke="#8AD6FF" stroke-opacity="0.16" stroke-width="1"/>
  <circle cx="{cx}" cy="{cy}" r="90" fill="none" stroke="{ring}" stroke-opacity="0.14" stroke-width="0.9"/>
</svg>"##,
            cx = chamber_w_u32 as i32 / 2,
            cy = ch as i32 / 2,
            ring = if is_max { "#F6D986" } else { "#7CC6FA" },
        );
        if let Ok(svg) =
            SvgIcon::from_viewbox_padded(chamber_svg.as_bytes(), chamber_w_u32, ch, 0.0)
        {
            card.paste_svg(&svg, 0, 0);
        }

        // 首领透明全息立绘（154×154 饱满陈列）
        if let Some(head) = &boss.boss_head
            && let Ok(resized) = head.resize_fit(154, 154, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            let px = ((chamber_w - resized.width() as f32) * 0.5).round() as i32;
            let py = ((ch as f32 - resized.height() as f32) * 0.5 + 4.0).round() as i32;
            card.paste(&resized, px, py);
        }

        // 舱底柔和暗影压脚，衬托大号 Lv.100 标识
        let foot_grad = LinearGradient::vertical(
            ch as f32 - 44.0,
            ch as f32,
            Color::rgba(12, 16, 26, 0),
            Color::rgba(10, 14, 22, 220),
        );
        card.fill_linear_gradient(
            Rect::new(0.0, ch as f32 - 44.0, chamber_w, 44.0),
            Radius::ZERO,
            &foot_grad,
        );

        // 左上角大号罗马难度章（42×28px，VI 皇室鎏金，I~V 全息苍蓝）
        let roman = difficulty_roman(boss.max_difficulty);
        let rrect = Rect::new(11.0, 11.0, 42.0, 28.0);
        if is_max {
            let rgrad = LinearGradient::horizontal(
                rrect.x,
                rrect.right(),
                Color::from_hex(0xF8DF90),
                Color::from_hex(0xCFA034),
            );
            card.fill_linear_gradient(rrect, Radius::uniform(8.0), &rgrad);
            card.draw_text_fast(
                fonts,
                roman,
                rrect.x + 21.0,
                rrect.y + 14.0,
                &TextStyle::new(16.0, Color::from_hex(0x221706))
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        } else {
            card.fill_rounded_rect(rrect, Radius::uniform(8.0), Color::rgba(46, 126, 206, 220));
            card.stroke_rounded_rect(
                rrect,
                Radius::uniform(8.0),
                Stroke::new(0.95, Color::rgba(164, 220, 255, 170)),
            );
            card.draw_text_fast(
                fonts,
                roman,
                rrect.x + 21.0,
                rrect.y + 14.0,
                &TextStyle::new(16.0, Color::WHITE)
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }

        // 左下角大号首领等级
        if let Some(lv) = boss.boss_level {
            card.draw_text_fast(
                fonts,
                &format!("Lv.{lv}"),
                13.0,
                ch as f32 - 16.0,
                &TextStyle::new(
                    16.0,
                    if is_max {
                        Color::from_hex(0xFCE29A)
                    } else {
                        Color::from_hex(0xA6D8FF)
                    },
                )
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
            );
        }

        // 舱体与白瓷区之间的金属接缝线
        let seam_col = if is_max {
            Color::from_hex(0xD2A03A)
        } else {
            Color::from_hex(0x5CA4DC)
        };
        card.fill_rect(
            Rect::new(chamber_w - 2.0, 0.0, 2.5, ch as f32),
            seam_col.with_opacity(0.9),
        );

        // 右侧上半：大号首领名 + 6 阶进度条 + 超大通关用时
        let rx = chamber_w + 16.0;
        let r_right = cw as f32 - 16.0;

        let name_style = TextStyle::new(24.0, Color::from_hex(0x161D2B))
            .weight(FontWeight::Bold)
            .max_width(222.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 })
            .anchor(TextAnchor::LeftCenter);
        card.draw_text_fast(fonts, &boss.boss_name, rx, 26.0, &name_style);

        // 6 阶难度刻度条（紧贴首领名下方）
        let pip_w = 16.5;
        let pip_gap = 4.5;
        let total_d = boss.total_difficulties.clamp(1, 6);
        for d in 1..=total_d {
            let px = rx + (d - 1) as f32 * (pip_w + pip_gap);
            let lit = d <= boss.max_difficulty;
            let col = if lit {
                if is_max {
                    Color::from_hex(0xCC921E)
                } else {
                    Color::from_hex(0x3B8AD6)
                }
            } else {
                Color::rgba(196, 204, 218, 125)
            };
            card.fill_rounded_rect(Rect::new(px, 50.0, pip_w, 6.0), Radius::uniform(3.0), col);
        }
        let prog_x = rx + total_d as f32 * (pip_w + pip_gap) + 6.0;
        let prog_txt = if is_max {
            format!("{}/{} · 满难", boss.max_difficulty, total_d)
        } else {
            format!("难度 {}/{}", boss.max_difficulty, total_d)
        };
        card.draw_text_fast(
            fonts,
            &prog_txt,
            prog_x,
            53.0,
            &TextStyle::new(
                13.5,
                if is_max {
                    Color::from_hex(0x9E6F14)
                } else {
                    Color::from_hex(0x3774B2)
                },
            )
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
        );

        // 右上角：34px 超大通关用时（满难且 <=30s 鎏金速通高亮）
        if let Some(secs) = boss.pass_time_secs {
            let is_speedrun = is_max && secs <= 30;
            let time_str = format_pass_time(secs);
            let tcol = if is_speedrun {
                Color::from_hex(0xBE7C10)
            } else {
                Color::from_hex(0x1B2434)
            };
            card.draw_text_fast(
                fonts,
                &time_str,
                r_right,
                29.0,
                &TextStyle::new(34.0, tcol)
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::RightCenter),
            );
            let cap = if is_speedrun {
                "满难速通"
            } else {
                "通关用时"
            };
            card.draw_text_fast(
                fonts,
                cap,
                r_right,
                55.0,
                &TextStyle::new(
                    13.0,
                    if is_speedrun {
                        Color::from_hex(0xB47C1A)
                    } else {
                        Color::from_hex(0x8490A4)
                    },
                )
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::RightCenter),
            );
        }

        // 发丝分隔线
        card.stroke_line(
            Point::new(rx, 71.0),
            Point::new(r_right, 71.0),
            Stroke::new(
                0.9,
                if is_max {
                    Color::rgba(212, 188, 138, 110)
                } else {
                    Color::rgba(182, 200, 224, 110)
                },
            ),
        );

        // 右侧下半：三张 108×108 正方圆角角色肖像卡（内宽 360px = 3×108 + 2×18，精确对齐！）
        let team_rect = Rect::new(rx, 79.0, r_right - rx, 108.0);
        draw_hologram_team_strip(&mut card, fonts, &boss.roles, team_rect);

        card.round_corners(Radius::uniform(20.0));
        canvas.paste(
            &card.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    let border = if is_max {
        Color::rgba(210, 166, 74, 160)
    } else {
        Color::rgba(136, 178, 220, 145)
    };
    canvas.stroke_rounded_rect(rect, Radius::uniform(20.0), Stroke::new(1.3, border));
}

/// 全息出战队伍展区：采用 1:1 正方圆角角色肖像卡（118×118px），单通/双通辅以同高曜石纪念印牌。
fn draw_hologram_team_strip(
    canvas: &mut Canvas,
    fonts: &FontBook,
    roles: &[HologramRoleSlot],
    stage: Rect,
) {
    if roles.is_empty() {
        canvas.draw_text_fast(
            fonts,
            "暂无通关队伍记录",
            stage.x + stage.width * 0.5,
            stage.y + stage.height * 0.5,
            &TextStyle::new(15.0, Color::from_hex(0x949EAE))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
        return;
    }

    let tile_size = stage.height; // 118×118 严格 1:1 正方圆角
    let gap = ((stage.width - tile_size * 3.0) * 0.5).max(10.0);

    match roles.len() {
        1 => {
            draw_square_role_tile(
                canvas,
                fonts,
                &roles[0],
                Rect::new(stage.x, stage.y, tile_size, tile_size),
            );
            let seal_x = stage.x + tile_size + gap;
            draw_team_mode_seal(
                canvas,
                fonts,
                Rect::new(seal_x, stage.y, stage.right() - seal_x, tile_size),
                "单人通关",
                "单骑破阵 · 独立讨伐",
            );
        }
        2 => {
            for (idx, role) in roles.iter().take(2).enumerate() {
                let rx = stage.x + idx as f32 * (tile_size + gap);
                draw_square_role_tile(
                    canvas,
                    fonts,
                    role,
                    Rect::new(rx, stage.y, tile_size, tile_size),
                );
            }
            let seal_x = stage.x + (tile_size + gap) * 2.0;
            draw_team_mode_seal(
                canvas,
                fonts,
                Rect::new(seal_x, stage.y, stage.right() - seal_x, tile_size),
                "双人通关",
                "双人协战",
            );
        }
        _ => {
            for (idx, role) in roles.iter().take(3).enumerate() {
                let rx = stage.x + idx as f32 * (tile_size + gap);
                draw_square_role_tile(
                    canvas,
                    fonts,
                    role,
                    Rect::new(rx, stage.y, tile_size, tile_size),
                );
            }
        }
    }
}

/// 1:1 正方圆角角色收藏肖像卡（118×118px）：棚拍柔光满铺半身立绘 + 融入式深曜石名牌 + 右上角 `{链}+{精}` 宝石角标。
fn draw_square_role_tile(
    canvas: &mut Canvas,
    fonts: &FontBook,
    role: &HologramRoleSlot,
    rect: Rect,
) {
    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    let name_bar_h = 28.0;
    let is_four_star = role.star_level == 4;
    let (accent, glow_hex) = if is_four_star {
        (Color::from_hex(0x8856C4), "#A77BE0")
    } else {
        (Color::from_hex(0xCFA034), "#E8BE5E")
    };

    if let Ok(mut plate) = Canvas::new(cw, ch, Color::from_hex(0xF6F2E8)) {
        let bg = LinearGradient::vertical(
            0.0,
            ch as f32,
            Color::from_hex(0xFFFFFF),
            Color::from_hex(0xEFE6D4),
        );
        plate.fill_linear_gradient(Rect::new(0.0, 0.0, cw as f32, ch as f32), Radius::ZERO, &bg);

        let glow_svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {cw} {ch}" width="{cw}" height="{ch}">
  <defs>
    <radialGradient id="sqg" cx="50%" cy="42%" r="54%">
      <stop offset="0%" stop-color="{glow_hex}" stop-opacity="0.34"/>
      <stop offset="100%" stop-color="{glow_hex}" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect width="{cw}" height="{ch}" fill="url(#sqg)"/>
</svg>"##,
        );
        if let Ok(svg) = SvgIcon::from_viewbox_padded(glow_svg.as_bytes(), cw, ch, 0.0) {
            plate.paste_svg(&svg, 0, 0);
        }

        let art_h = (ch as f32 - name_bar_h + 6.0).round() as u32;
        if let Some(p) = &role.portrait
            && let Ok(resized) = p.resize_fit(cw, art_h, FitMode::Cover, ResizeFilter::Lanczos3)
        {
            let px = (cw as i32 - resized.width() as i32) / 2;
            let py = ((art_h as i32 - resized.height() as i32) / 5).min(0);
            plate.paste(&resized, px, py);
        } else {
            let initial = role
                .name
                .chars()
                .next()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "鸣".to_owned());
            plate.draw_text_fast(
                fonts,
                &initial,
                cw as f32 * 0.5,
                (ch as f32 - name_bar_h) * 0.5,
                &TextStyle::new(32.0, accent)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }

        // 底部融入式深曜石铭牌条 + 1.5px 金属品质线
        let bar_y = ch as f32 - name_bar_h;
        let bar_grad = LinearGradient::vertical(
            bar_y,
            ch as f32,
            Color::rgba(22, 27, 38, 236),
            Color::rgba(14, 18, 27, 248),
        );
        plate.fill_linear_gradient(
            Rect::new(0.0, bar_y, cw as f32, name_bar_h),
            Radius::ZERO,
            &bar_grad,
        );
        plate.fill_rect(
            Rect::new(0.0, bar_y, cw as f32, 1.5),
            accent.with_opacity(0.9),
        );
        plate.draw_text_fast(
            fonts,
            &role.name,
            cw as f32 * 0.5,
            bar_y + name_bar_h * 0.5 + 0.5,
            &TextStyle::new(15.5, Color::WHITE)
                .weight(FontWeight::Bold)
                .max_width(cw as f32 - 10.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                .anchor(TextAnchor::Center),
        );

        // 右上角大号 `{链}+{精}` 宝石角标（无缓存或漂泊者时平滑回退 `Lv.XX`）
        let badge =
            format_gear_badge(role).or_else(|| role.level.map(|lv| (format!("Lv.{lv}"), 0)));
        if let Some((ctext, tier)) = badge {
            let (cfg, cbg, cbd) = gear_pill_colors(tier);
            let cstyle = TextStyle::new(12.5, cfg)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center);
            let bw = fonts.measure_fast(&ctext, &cstyle).width + 13.0;
            let bh = 21.0;
            let brect = Rect::new(cw as f32 - bw - 5.0, 5.0, bw, bh);
            plate.fill_rounded_rect(brect, Radius::uniform(bh * 0.5), cbg);
            plate.stroke_rounded_rect(brect, Radius::uniform(bh * 0.5), Stroke::new(0.9, cbd));
            plate.draw_text_fast(
                fonts,
                &ctext,
                brect.x + bw * 0.5,
                brect.y + bh * 0.5,
                &cstyle,
            );
        }

        plate.round_corners(Radius::uniform(16.0));
        canvas.paste(
            &plate.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(16.0),
        Stroke::new(1.3, accent.with_opacity(0.62)),
    );
}

fn draw_team_mode_seal(canvas: &mut Canvas, fonts: &FontBook, rect: Rect, label: &str, sub: &str) {
    let bg = LinearGradient::vertical(
        rect.y,
        rect.bottom(),
        Color::from_hex(0xFCF9F2),
        Color::from_hex(0xF3EBD8),
    );
    canvas.fill_linear_gradient(rect, Radius::uniform(16.0), &bg);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(16.0),
        Stroke::new(1.0, Color::rgba(204, 166, 94, 128)),
    );

    let cx = rect.x + rect.width * 0.5;
    let cy = rect.y + rect.height * 0.5;
    let pw = (rect.width - 20.0).min(116.0);
    let ph = 32.0;
    let prect = Rect::new(cx - pw * 0.5, cy - 26.0, pw, ph);
    let pgrad = LinearGradient::horizontal(
        prect.x,
        prect.right(),
        Color::from_hex(0x282E40),
        Color::from_hex(0x161B26),
    );
    canvas.fill_linear_gradient(prect, Radius::uniform(16.0), &pgrad);
    canvas.stroke_rounded_rect(
        prect,
        Radius::uniform(16.0),
        Stroke::new(1.0, Color::rgba(232, 196, 110, 175)),
    );
    canvas.draw_text_fast(
        fonts,
        label,
        cx,
        prect.y + ph * 0.5,
        &TextStyle::new(14.0, Color::from_hex(0xFCE29A))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        sub,
        cx,
        cy + 24.0,
        &TextStyle::new(12.5, Color::from_hex(0x8D713B))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::Center),
    );
}

/// 大号四列「待挑战首领」全息图鉴砖（306×104px，清晰易读不拥挤）。
fn draw_uncleared_boss_tile(
    canvas: &mut Canvas,
    fonts: &FontBook,
    boss: &HologramBossView,
    rect: Rect,
) {
    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    let box_w = 88.0f32;

    if let Ok(mut tile) = Canvas::new(cw, ch, Color::from_hex(0xFAFBFD)) {
        let bg = LinearGradient::vertical(
            0.0,
            ch as f32,
            Color::from_hex(0xFFFFFF),
            Color::from_hex(0xF3F6FA),
        );
        tile.fill_linear_gradient(
            Rect::new(box_w, 0.0, cw as f32 - box_w, ch as f32),
            Radius::ZERO,
            &bg,
        );

        let dark_bg = LinearGradient::vertical(
            0.0,
            ch as f32,
            Color::from_hex(0x1D283B),
            Color::from_hex(0x111724),
        );
        tile.fill_linear_gradient(
            Rect::new(0.0, 0.0, box_w, ch as f32),
            Radius::ZERO,
            &dark_bg,
        );

        if let Some(head) = &boss.boss_head
            && let Ok(resized) = head.resize_fit(80, 80, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            let softened = scale_alpha(&resized, 0.86);
            let px = ((box_w - softened.width() as f32) * 0.5).round() as i32;
            let py = ((ch as f32 - softened.height() as f32) * 0.5).round() as i32;
            tile.paste(&softened, px, py);
        }

        tile.fill_rect(
            Rect::new(box_w - 1.5, 0.0, 2.0, ch as f32),
            Color::rgba(112, 168, 224, 118),
        );

        let tx = box_w + 12.0;
        let max_w = (cw as f32 - tx - 10.0).max(110.0);
        tile.draw_text_fast(
            fonts,
            &boss.boss_name,
            tx,
            29.0,
            &TextStyle::new(18.5, Color::from_hex(0x263144))
                .weight(FontWeight::Bold)
                .max_width(max_w)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                .anchor(TextAnchor::LeftCenter),
        );

        // 6 枚未点亮微刻度
        let total_d = boss.total_difficulties.clamp(1, 6);
        let pip_w = 15.5;
        let pip_gap = 4.0;
        for d in 0..total_d {
            let px = tx + d as f32 * (pip_w + pip_gap);
            tile.fill_rounded_rect(
                Rect::new(px, 52.0, pip_w, 5.5),
                Radius::uniform(2.75),
                Color::rgba(186, 196, 212, 132),
            );
        }

        tile.draw_text_fast(
            fonts,
            &format!("0 / {total_d}  ·  待挑战"),
            tx,
            74.0,
            &TextStyle::new(13.5, Color::from_hex(0x828FA4))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );

        tile.round_corners(Radius::uniform(16.0));
        canvas.paste(
            &tile.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(16.0),
        Stroke::new(1.05, Color::rgba(180, 194, 214, 135)),
    );
}

fn draw_empty_hologram(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &HologramCardData,
    y: f32,
    height: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, height);
    draw_glass_panel(canvas, rect, 22.0, palette, true);
    let msg = if data.is_unlock == Some(false) {
        "全息战略暂未解锁"
    } else if data.open == Some(false) {
        "未开启全息战略数据展示"
    } else {
        "当前暂无全息战略挑战记录"
    };
    canvas.draw_text_fast(
        fonts,
        msg,
        rect.x + rect.width * 0.5,
        rect.y + rect.height * 0.5,
        &TextStyle::new(22.0, Color::from_hex(0x525C6E))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
}

fn difficulty_roman(diff: u32) -> &'static str {
    match diff {
        1 => "I",
        2 => "II",
        3 => "III",
        4 => "IV",
        5 => "V",
        _ => "VI",
    }
}

fn format_pass_time(secs: u64) -> String {
    let mins = secs / 60;
    let rem = secs % 60;
    format!("{mins:02}:{rem:02}")
}

fn format_gear_badge(role: &HologramRoleSlot) -> Option<(String, u8)> {
    match (role.chain, role.weapon_resonance) {
        (Some(c), Some(r)) => Some((format!("{c}+{r}"), c)),
        (Some(c), None) => Some((format!("{c}链"), c)),
        (None, Some(r)) => Some((format!("精{r}"), 0)),
        (None, None) => None,
    }
}

fn gear_pill_colors(chain_tier: u8) -> (Color, Color, Color) {
    if chain_tier >= 6 {
        (
            Color::from_hex(0x221706),
            Color::from_hex(0xF7D77C),
            Color::from_hex(0xC98D1E),
        )
    } else if chain_tier >= 1 {
        (
            Color::from_hex(0xFCE29A),
            Color::from_hex(0x1B2130),
            Color::rgba(232, 196, 110, 165),
        )
    } else {
        (
            Color::from_hex(0x3B4659),
            Color::rgba(244, 247, 252, 238),
            Color::rgba(164, 176, 196, 140),
        )
    }
}

fn scale_alpha(image: &Image, factor: f32) -> Image {
    let (w, h) = (image.width(), image.height());
    let mut rgba = image.to_rgba8();
    for px in rgba.as_chunks_mut::<4>().0 {
        px[3] = ((px[3] as f32) * factor).round().clamp(0.0, 255.0) as u8;
    }
    Image::from_rgba8(w, h, rgba).unwrap_or_else(|_| image.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::path::Path;

    #[test]
    fn renders_empty_hologram_card_without_panic() {
        let data = build_hologram_card_data(
            "102308639",
            &KuroHologramRecord::default(),
            &[],
            &BTreeMap::new(),
            None,
            false,
            None,
            &BTreeMap::new(),
        );
        let rgba = render_hologram_card_rgba(&data).expect("渲染空全息卡失败");
        assert_eq!(rgba.width(), CANVAS_WIDTH);
    }

    #[tokio::test]
    #[ignore = "手工预览：拉取真实全息首领与角色头像并渲染高定全息战略卡至制品目录"]
    async fn preview_live_hologram_card() {
        let artifact_dir = Path::new(
            "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f",
        );
        let raw_json =
            std::fs::read_to_string(artifact_dir.join("scratch/hologram_live_sample.json"))
                .expect("读取 hologram_live_sample.json 失败");
        let record: KuroHologramRecord =
            serde_json::from_str(&raw_json).expect("解析 KuroHologramRecord 失败");

        let cache_dir = artifact_dir.join("scratch/hologram_cache");
        let _ = std::fs::create_dir_all(&cache_dir);
        let urls = collect_hologram_asset_urls(&record);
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

        let roster: Vec<CharacterSummary> = [
            (1409u32, "卡提希娅", 5u32, Some(3u32)),
            (1407, "夏空", 5, Some(0)),
            (1505, "守岸人", 5, Some(0)),
            (1304, "今汐", 5, Some(0)),
            (1302, "吟霖", 5, Some(0)),
            (1205, "长离", 5, Some(0)),
            (1503, "维里奈", 5, Some(6)),
            (1108, "绯雪", 5, Some(0)),
            (1609, "秧秧·玄翎", 5, Some(0)),
        ]
        .into_iter()
        .map(
            |(role_id, role_name, star_level, chain_unlock_num)| CharacterSummary {
                role_id,
                level: 90,
                breach: Some(6),
                role_name: role_name.into(),
                star_level,
                attribute_id: 5,
                attribute_name: None,
                weapon_type_id: 2,
                weapon_type_name: None,
                chain_unlock_num,
                extra: BTreeMap::new(),
            },
        )
        .collect();

        let cached_gear: BTreeMap<u32, CachedRoleGear> = [
            (1409u32, 3u8, Some(1u8)),
            (1407, 0, Some(1)),
            (1505, 0, Some(1)),
            (1304, 0, Some(1)),
            (1302, 0, Some(1)),
            (1205, 0, Some(1)),
            (1503, 6, Some(5)),
            (1108, 0, Some(1)),
            (1609, 0, Some(1)),
        ]
        .into_iter()
        .map(|(id, chain, weapon_resonance)| {
            (
                id,
                CachedRoleGear {
                    chain,
                    weapon_resonance,
                },
            )
        })
        .collect();

        let avatar =
            std::fs::read(artifact_dir.join(".user_uploaded/media_1798306993572_f6524114.jpg"))
                .ok()
                .and_then(|bytes| Image::decode(&bytes).ok());

        let profile = OverviewPlayerProfile {
            nickname: Some("千秋".into()),
            union_level: Some(80),
            world_level: Some(8),
        };
        let data = build_hologram_card_data(
            "102308639",
            &record,
            &roster,
            &cached_gear,
            Some(&profile),
            false,
            avatar,
            &images,
        );
        let rgba = render_hologram_card_rgba(&data).expect("渲染全息战略卡失败");
        eprintln!("高定全息战略尺寸: {}x{}", rgba.width(), rgba.height());
        rgba.save(artifact_dir.join("wuwann_hologram_preview.png"))
            .expect("保存全息战略预览失败");
    }
}
