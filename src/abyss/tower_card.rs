//! 高定白瓷 × 曜石珐琅「逆境深塔 (`ww深塔` / `ww超载` / `ww稳定` / `ww实验`)」横版三塔全景圣殿绘制器（纯 `nuono-canvas`）。
//!
//! 高级工艺体系（1200px 宽画幅 · 三塔并立一屏尽览）：
//! - 顶栏：全插件统一的圆形头像玩家胶囊（接入 `AvatarStore` 与并发拉取的 `role_base_info`）
//! - 曜石金丝总览带：官方逆境深塔菱晶方章、流光端珠进度轨、三塔宝石色标微统计与超大鎏金星数
//! - 三塔并立典藏圣殿（无多层套盒堆砌）：
//!   - 每座高塔加冕「绯曜石（残响）/ 皇室鎏金（深境核心）/ 靛曜石（回音）」三色珐琅顶冠与 4 层达标刻度条
//!   - 内部 4 层以香槟金发丝分隔行呈献，终层（`IV`）以黑金罗马标、镂空金边「终层」微标与香槟丝缎底色克制压轴
//!   - 利用官方透明 PNG 头像打造「无框棚拍柔光半身立绘铭牌」，按单通 / 双通 / 三人满编自适应满格陈列，完整呈现 `{链}+{精}` 与等级

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::{
    collections::{BTreeMap, HashSet},
    sync::{Arc, OnceLock},
};

use anyhow::{Result, ensure};
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, SvgIcon, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::{ImageOutputSettings, PluginAssets};
#[cfg(test)]
use sha2::{Digest, Sha256};

use super::TowerRegion;
use crate::{
    catalog::{Catalog, CatalogKind},
    charinfo::CharacterSummary,
    graphics::encode_canvas,
    integrations::kuro::KuroTowerRecord,
    overview::{CachedRoleGear, OverviewPlayerProfile},
    render::theme::{
        ElementPalette, NUM_FONT_FAMILY, PlayerCapsuleInfo, draw_glass_panel,
        draw_nuono_footer_on_dark, draw_player_capsule_header_on_dark,
        player_capsule_header_height, wuwann_font_book,
    },
};

/// 全插件竖版统一 1200px 宽画幅，兼顾手机端直读与三塔并立全景层次。
const CANVAS_WIDTH: u32 = 1200;
const MARGIN_X: f32 = 30.0;
const TOP_Y: f32 = 24.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

const SUMMARY_H: f32 = 168.0;
const PILLAR_GAP: f32 = 14.0;
const TOWER_CAP_H: f32 = 82.0;
const FLOOR_ROW_H: f32 = 152.0;
const FLOOR_LIST_PAD_Y: f32 = 6.0;

const MAX_TOWER_ASSET_URLS: usize = 96;
const MAX_SINGLE_ASSET_BYTES: usize = 8 * 1024 * 1024;
const MAX_TOTAL_ASSET_BYTES: usize = 32 * 1024 * 1024;

fn tower_sanctuary_bg() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let dyn_img = image::load_from_memory(include_bytes!(
                "../../assets/abyss/bg_tower_sanctuary.jpg"
            ))
            .ok()?;
            let blurred = image::imageops::fast_blur(&dyn_img.to_rgba8(), 6.0);
            Image::from_rgba8(blurred.width(), blurred.height(), blurred.into_raw()).ok()
        })
        .as_ref()
}

pub(crate) fn tower_banner_crimson() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            Image::decode(include_bytes!(
                "../../assets/abyss/banner_tower_crimson.jpg"
            ))
            .ok()
        })
        .as_ref()
}

pub(crate) fn tower_banner_cobalt() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            Image::decode(include_bytes!("../../assets/abyss/banner_tower_cobalt.jpg")).ok()
        })
        .as_ref()
}

pub(crate) fn tower_crystal_shattered() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            Image::decode(include_bytes!("../../assets/abyss/crystal_shattered.png")).ok()
        })
        .as_ref()
}

pub(crate) fn tower_crystal_crimson() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            Image::decode(include_bytes!("../../assets/abyss/crystal_crimson.png")).ok()
        })
        .as_ref()
}

pub(crate) fn tower_crystal_white() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| Image::decode(include_bytes!("../../assets/abyss/crystal_white.png")).ok())
        .as_ref()
}

/// 逆境深塔紫电神殿全景背景：居中裁切双翼圣殿与紫电光柱，仅在顶/底缘加轻暗角衬托顶栏与页脚。
pub(crate) fn draw_tower_sanctuary_background(canvas: &mut Canvas) {
    let w = canvas.width();
    let h = canvas.height();
    let full = Rect::new(0.0, 0.0, w as f32, h as f32);

    let base = LinearGradient::vertical(
        0.0,
        h as f32,
        Color::from_hex(0x120B24),
        Color::from_hex(0x1E1238),
    );
    canvas.fill_linear_gradient(full, Radius::ZERO, &base);

    if let Some(bg) = tower_sanctuary_bg()
        && let Ok(resized) = bg.resize_fit(w, h, FitMode::Cover, ResizeFilter::Lanczos3)
    {
        canvas.paste(&resized, 0, 0);
    }

    // 整体极轻暗纱 + 顶底柔和暗角，让紫电双翼与白瓷三塔层次分明
    canvas.fill_rect(full, Color::rgba(14, 9, 28, 42));

    let top_vignette = LinearGradient::vertical(
        0.0,
        220.0,
        Color::rgba(10, 6, 22, 128),
        Color::rgba(10, 6, 22, 0),
    );
    canvas.fill_linear_gradient(
        Rect::new(0.0, 0.0, w as f32, 220.0),
        Radius::ZERO,
        &top_vignette,
    );

    let bot_h = 170.0f32.min(h as f32);
    let bot_vignette = LinearGradient::vertical(
        h as f32 - bot_h,
        h as f32,
        Color::rgba(12, 8, 26, 0),
        Color::rgba(12, 8, 26, 145),
    );
    canvas.fill_linear_gradient(
        Rect::new(0.0, h as f32 - bot_h, w as f32, bot_h),
        Radius::ZERO,
        &bot_vignette,
    );

    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}">
  <rect x="14" y="14" width="{iw}" height="{ih}" rx="28" fill="none" stroke="#E2D0FF" stroke-opacity="0.30" stroke-width="1.2"/>
</svg>"##,
        iw = w.saturating_sub(28),
        ih = h.saturating_sub(28),
    );
    if let Ok(icon) = SvgIcon::from_viewbox_padded(svg.as_bytes(), w, h, 0.0) {
        canvas.paste_svg(&icon, 0, 0);
    }
}

#[derive(Debug, Clone)]
pub(crate) struct TowerRoleSlot {
    pub name: String,
    pub level: Option<u32>,
    pub star_level: u32,
    pub chain: Option<u8>,
    pub weapon_resonance: Option<u8>,
    pub portrait: Option<Image>,
}

#[derive(Debug, Clone)]
pub(crate) struct TowerFloorView {
    pub floor_num: u32,
    pub star: u32,
    pub max_star: u32,
    pub roles: Vec<TowerRoleSlot>,
}

#[derive(Debug, Clone)]
pub(crate) struct TowerPillarView {
    pub name: String,
    pub star: u32,
    pub max_star: u32,
    pub floors: Vec<TowerFloorView>,
}

#[derive(Debug, Clone)]
pub(crate) struct TowerCardData {
    pub player: PlayerCapsuleInfo,
    pub region: TowerRegion,
    pub is_unlock: Option<bool>,
    pub season_remaining_ms: Option<i64>,
    pub pillars: Vec<TowerPillarView>,
}

impl TowerCardData {
    fn total_stars(&self) -> (u32, u32) {
        let mut earned = 0u32;
        let mut max_s = 0u32;
        for p in &self.pillars {
            earned += p.star;
            max_s += p.max_star;
        }
        (earned, max_s)
    }
}

/// 收集所选深塔地区中全部出战角色的官方 CDN 头像 URL。
pub(crate) fn collect_tower_asset_urls(
    record: &KuroTowerRecord,
    region: TowerRegion,
) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut urls = Vec::new();
    let Some(diffs) = record.difficulty_list.as_deref() else {
        return urls;
    };
    for diff in diffs {
        if diff.difficulty_name.as_deref() != Some(region.name()) {
            continue;
        }
        for area in diff.tower_area_list.as_deref().unwrap_or_default() {
            for floor in area.floor_list.as_deref().unwrap_or_default() {
                for role in floor.role_list.as_deref().unwrap_or_default() {
                    if urls.len() >= MAX_TOWER_ASSET_URLS {
                        return urls;
                    }
                    if let Some(u) = role
                        .icon_url
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| {
                            (s.starts_with("https://") && !s.ends_with("/null"))
                                || crate::render::assets::is_local_resource_key(s)
                        })
                        && seen.insert(u.to_owned())
                    {
                        urls.push(u.to_owned());
                    }
                }
            }
        }
    }
    urls
}

/// 并发拉取并落盘缓存深塔角色头像至 `data/wuwann/assets/abyss/`。
pub(crate) async fn prepare_tower_images(
    store: Option<&PluginAssets>,
    urls: Vec<String>,
) -> BTreeMap<String, Arc<[u8]>> {
    crate::render::assets::fetch_cached_https_images(
        store,
        "abyss",
        "png",
        urls,
        MAX_SINGLE_ASSET_BYTES,
        MAX_TOTAL_ASSET_BYTES,
    )
    .await
}

pub(crate) fn decode_tower_images(raw: &BTreeMap<String, Arc<[u8]>>) -> BTreeMap<String, Image> {
    crate::render::assets::decode_image_map(raw)
}

/// 从 `KuroTowerRecord`、本人角色目录、本地缓存武器精炼与已解码头像组装深塔全景数据。
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_tower_card_data(
    uid: &str,
    region: TowerRegion,
    record: &KuroTowerRecord,
    roster: &[CharacterSummary],
    cached_gear: &BTreeMap<u32, CachedRoleGear>,
    catalog: &Catalog,
    profile: Option<&OverviewPlayerProfile>,
    is_visitor: bool,
    player_avatar: Option<Image>,
    images_by_url: &BTreeMap<String, Image>,
) -> TowerCardData {
    let mut roster_by_id: BTreeMap<u32, &CharacterSummary> = BTreeMap::new();
    for role in roster {
        if role.role_id > 0 {
            roster_by_id.insert(role.role_id, role);
        }
    }

    let mut pillars = Vec::new();
    if let Some(diffs) = record.difficulty_list.as_deref()
        && let Some(diff) = diffs
            .iter()
            .find(|d| d.difficulty_name.as_deref() == Some(region.name()))
    {
        let mut areas: Vec<_> = diff
            .tower_area_list
            .as_deref()
            .unwrap_or_default()
            .iter()
            .collect();
        areas.sort_by_key(|a| a.area_id.unwrap_or(u32::MAX));

        for area in areas {
            let area_id = area.area_id.unwrap_or(1);
            let area_name = area
                .area_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(match area_id {
                    1 => "残响之塔",
                    2 => "深境之塔",
                    3 => "回音之塔",
                    _ => "挑战之塔",
                })
                .to_owned();

            let mut raw_floors: Vec<_> = area
                .floor_list
                .as_deref()
                .unwrap_or_default()
                .iter()
                .collect();
            raw_floors.sort_by_key(|f| f.floor.unwrap_or(u32::MAX));

            let floors: Vec<TowerFloorView> = raw_floors
                .into_iter()
                .enumerate()
                .map(|(idx, f)| {
                    let floor_num = f.floor.unwrap_or((idx + 1) as u32);
                    let roles = f
                        .role_list
                        .as_deref()
                        .unwrap_or_default()
                        .iter()
                        .take(3)
                        .map(|r| {
                            let role_id = r.role_id.unwrap_or(0);
                            let roster_hit = roster_by_id.get(&role_id).copied();
                            let name = roster_hit
                                .map(|c| c.role_name.clone())
                                .or_else(|| {
                                    catalog
                                        .entry_for(CatalogKind::Character, role_id)
                                        .map(|e| e.name.clone())
                                })
                                .unwrap_or_else(|| format!("#{role_id}"));
                            let level = roster_hit.map(|c| c.level).filter(|&lv| lv > 0);
                            let star_level = roster_hit
                                .map(|c| c.star_level)
                                .filter(|&s| s == 4 || s == 5)
                                .unwrap_or(5);
                            let gear = cached_gear.get(&role_id).copied();
                            let chain = roster_hit
                                .and_then(|c| c.chain_unlock_num)
                                .and_then(|c| u8::try_from(c).ok())
                                .filter(|&c| c <= 6)
                                .or_else(|| gear.map(|g| g.chain));
                            let weapon_resonance = gear.and_then(|g| g.weapon_resonance);
                            let portrait = r
                                .icon_url
                                .as_deref()
                                .map(str::trim)
                                .and_then(|u| images_by_url.get(u).cloned());
                            TowerRoleSlot {
                                name,
                                level,
                                star_level,
                                chain,
                                weapon_resonance,
                                portrait,
                            }
                        })
                        .collect();
                    TowerFloorView {
                        floor_num,
                        star: f.star.unwrap_or(0).min(3),
                        max_star: 3,
                        roles,
                    }
                })
                .collect();

            let calc_star: u32 = floors.iter().map(|f| f.star).sum();
            let calc_max: u32 = floors.iter().map(|f| f.max_star).sum();
            pillars.push(TowerPillarView {
                name: area_name,
                star: area.star.unwrap_or(calc_star),
                max_star: area.max_star.unwrap_or(calc_max),
                floors,
            });
        }
    }

    let nickname = profile
        .and_then(|p| p.nickname.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("漂泊者")
        .to_owned();
    let season_remaining_ms = if region == TowerRegion::Deep {
        record
            .season_end_time
            .filter(|&ms| ms > 0 && ms < 365 * 86_400_000)
    } else {
        None
    };

    TowerCardData {
        player: PlayerCapsuleInfo {
            nickname,
            uid: uid.to_owned(),
            region_badge: is_visitor.then(|| "公开访客".to_owned()),
            union_level: profile.and_then(|p| p.union_level),
            world_level: profile.and_then(|p| p.world_level),
            avatar: player_avatar,
        },
        region,
        is_unlock: record.is_unlock,
        season_remaining_ms,
        pillars,
    }
}

/// 渲染「逆境深塔」高定横版三塔全景圣殿卡并返回 `RgbaImage`。
#[cfg(test)]
pub(crate) fn render_tower_card_rgba(data: &TowerCardData) -> Result<RgbaImage> {
    let canvas = render_tower_card_canvas(data)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("逆境深塔画布转换失败"))
}

fn render_tower_card_canvas(data: &TowerCardData) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(5);

    let header_h = player_capsule_header_height(CONTENT_W);
    let sanctuary_h = if data.pillars.is_empty() {
        196.0
    } else if data.pillars.len() == 1 {
        let rows = data.pillars[0].floors.len().max(1).div_ceil(2) as f32;
        TOWER_CAP_H + FLOOR_LIST_PAD_Y + rows * FLOOR_ROW_H
    } else {
        let max_floors = data
            .pillars
            .iter()
            .map(|p| p.floors.len())
            .max()
            .unwrap_or(1)
            .max(1) as f32;
        TOWER_CAP_H + FLOOR_LIST_PAD_Y + max_floors * FLOOR_ROW_H
    };

    let body_h = header_h + SUMMARY_H + 20.0 + sanctuary_h + 18.0;
    let total_h = (TOP_Y + body_h + 62.0).ceil() as u32;
    ensure!(total_h <= 8_000, "逆境深塔画布高度超过安全限制");

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, Color::from_hex(0x120B24))?;
    draw_tower_sanctuary_background(&mut canvas);

    // 1. 深塔紫电暗底上的圆形头像玩家胶囊顶栏（左白胶囊 + 右亮白鸣潮标志）
    let mut y = draw_player_capsule_header_on_dark(
        &mut canvas,
        fonts,
        &palette,
        &data.player,
        MARGIN_X,
        TOP_Y,
        CONTENT_W,
    );

    // 2. 曜石黑金星轨总览带
    draw_sanctuary_summary(&mut canvas, fonts, data, y);
    y += SUMMARY_H + 20.0;

    // 3. 三塔并立高定圣殿
    if data.pillars.is_empty() {
        draw_empty_sanctuary(&mut canvas, fonts, &palette, data, y, sanctuary_h);
    } else if data.pillars.len() == 1 {
        draw_single_pillar_wide(
            &mut canvas,
            fonts,
            &data.pillars[0],
            MARGIN_X,
            y,
            CONTENT_W,
            sanctuary_h,
        );
    } else {
        let cols = data.pillars.len().min(3);
        let pillar_w = (CONTENT_W - PILLAR_GAP * (cols as f32 - 1.0)) / cols as f32;
        for (idx, pillar) in data.pillars.iter().take(3).enumerate() {
            let px = MARGIN_X + idx as f32 * (pillar_w + PILLAR_GAP);
            let theme = pillar_theme(idx, data.pillars.len());
            draw_pillar_column(
                &mut canvas,
                fonts,
                pillar,
                theme,
                px,
                y,
                pillar_w,
                sanctuary_h,
            );
        }
    }
    y += sanctuary_h + 18.0;

    draw_nuono_footer_on_dark(&mut canvas, MARGIN_X, y + 2.0, CONTENT_W);

    Ok(canvas)
}

pub(crate) fn render_tower_card_with_output(
    data: &TowerCardData,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_tower_card_canvas(data)?;
    encode_canvas(canvas, output)
}

/// 三塔各自的珐琅冠顶配色主题（左右白晶曜石 / 中塔高难绯红晶曜石，还原游戏设定）。
#[derive(Clone, Copy)]
struct PillarTheme {
    cap_left: Color,
    cap_right: Color,
    accent: Color,
    border: Color,
    subtitle: &'static str,
    is_center_hazard: bool,
}

fn pillar_theme(idx: usize, total: usize) -> PillarTheme {
    if total == 3 && idx == 1 {
        PillarTheme {
            cap_left: Color::from_hex(0x3E162B),
            cap_right: Color::from_hex(0x160E1E),
            accent: Color::from_hex(0xFF759A),
            border: Color::rgba(232, 92, 132, 185),
            subtitle: "中塔 · 核心高难",
            is_center_hazard: true,
        }
    } else if idx == 0 {
        PillarTheme {
            cap_left: Color::from_hex(0x1E293E),
            cap_right: Color::from_hex(0x121826),
            accent: Color::from_hex(0xD4E6FF),
            border: Color::rgba(174, 202, 236, 155),
            subtitle: "左塔 · 残响共鸣",
            is_center_hazard: false,
        }
    } else {
        PillarTheme {
            cap_left: Color::from_hex(0x1E293E),
            cap_right: Color::from_hex(0x121826),
            accent: Color::from_hex(0xD4E6FF),
            border: Color::rgba(174, 202, 236, 155),
            subtitle: "右塔 · 回音共鸣",
            is_center_hazard: false,
        }
    }
}

/// 顶部「逆境深塔」官方原画横幅总览带（深境/超载用绯红原画，稳定/实验用钴蓝原画，右侧配曜石碎晶星数翼）。
fn draw_sanctuary_summary(canvas: &mut Canvas, fonts: &FontBook, data: &TowerCardData, y: f32) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, SUMMARY_H);
    let is_crimson = matches!(data.region, TowerRegion::Deep | TowerRegion::Overload);
    let primary_accent = if is_crimson {
        Color::from_hex(0xB8244A)
    } else {
        Color::from_hex(0x2D5CC8)
    };

    // 定向柔和阴影
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.5, rect.y + 6.0, rect.width, rect.height),
        Radius::uniform(22.0),
        Color::rgba(8, 6, 20, 68),
    );

    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    if let Ok(mut banner) = Canvas::new(cw, ch, Color::from_hex(0xE8ECEF)) {
        // 1. 左侧与中部：按原始比例铺贴官方原版深塔横幅（零变形保留左端三角纹章与红/蓝细切线）
        let banner_art = if is_crimson {
            tower_banner_crimson()
        } else {
            tower_banner_cobalt()
        };
        if let Some(art) = banner_art {
            let scaled_w = ((art.width() as f32 * ch as f32) / art.height().max(1) as f32)
                .round()
                .max(1.0) as u32;
            if let Ok(resized) = art.resize_fit(scaled_w, ch, FitMode::Fill, ResizeFilter::Lanczos3)
            {
                banner.paste(&resized, 0, 0);
            }
        }

        // 右侧黑曜石星数总览翼（与终焉矩阵同源的双翼画册结构）
        let wing_x = 836.0;
        let wing_w = cw as f32 - wing_x;
        let wing_rect = Rect::new(wing_x, 0.0, wing_w, ch as f32);
        let wing_bg = LinearGradient::horizontal(
            wing_x,
            cw as f32,
            if is_crimson {
                Color::from_hex(0x1D162C)
            } else {
                Color::from_hex(0x141D34)
            },
            Color::from_hex(0x0E0F1D),
        );
        banner.fill_linear_gradient(wing_rect, Radius::ZERO, &wing_bg);

        // 右翼轻柔星轨同心弧（纯原生画布绘制，完全避免 SVG 越界缩放裁切）
        let ring_cx = wing_x + wing_w * 0.5;
        let ring_cy = ch as f32 * 0.5;
        let glow_col = if is_crimson {
            Color::from_hex(0xE24A7A)
        } else {
            Color::from_hex(0x4D88F0)
        };
        banner.fill_circle(ring_cx, ring_cy, 128.0, glow_col.with_opacity(0.08));
        banner.fill_circle(ring_cx, ring_cy, 86.0, glow_col.with_opacity(0.09));
        banner.fill_circle(
            ring_cx,
            ring_cy,
            52.0,
            Color::from_hex(0xFCE29A).with_opacity(0.06),
        );
        banner.stroke_circle(
            ring_cx,
            ring_cy,
            78.0,
            Stroke::new(1.0, Color::rgba(255, 255, 255, 22)),
        );
        banner.stroke_circle(
            ring_cx,
            ring_cy,
            116.0,
            Stroke::new(1.0, glow_col.with_opacity(0.22)),
        );

        // 左右翼分界亮线
        banner.stroke_line(
            Point::new(wing_x, 0.0),
            Point::new(wing_x, ch as f32),
            Stroke::new(2.0, primary_accent.with_opacity(0.85)),
        );

        // 2. 官方细切线上方：标题 + 满星通关胶囊
        let tx = 200.0;
        let title = format!("逆境深塔 · {}", data.region.name());
        let tstyle = TextStyle::new(27.0, Color::from_hex(0x161E2E))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        banner.draw_text_fast(fonts, &title, tx, 27.0, &tstyle);
        let tw = fonts.measure_fast(&title, &tstyle).width;

        let (earned, max_s) = data.total_stars();
        let is_full = max_s > 0 && earned == max_s;
        if is_full {
            let full_text = "满星通关";
            let fstyle = TextStyle::new(13.5, Color::WHITE)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center);
            let fw = fonts.measure_fast(full_text, &fstyle).width + 24.0;
            let frect = Rect::new(tx + tw + 14.0, 14.0, fw, 26.0);
            let fgrad = LinearGradient::horizontal(
                frect.x,
                frect.right(),
                primary_accent,
                if is_crimson {
                    Color::from_hex(0xD85068)
                } else {
                    Color::from_hex(0x4E86EA)
                },
            );
            banner.fill_linear_gradient(frect, Radius::uniform(13.0), &fgrad);
            banner.draw_text_fast(fonts, full_text, frect.x + fw * 0.5, 27.0, &fstyle);
        }

        // 3. 官方细切线下方：周期倒计时 + 进度条 + 三塔星数速览
        let time_part = match data.season_remaining_ms {
            Some(ms) => format!("本期剩余 {}", format_remaining_ms(ms)),
            None if data.region == TowerRegion::Deep => "深境周期挑战".to_owned(),
            None => "常驻挑战区域".to_owned(),
        };
        banner.draw_text_fast(
            fonts,
            &time_part,
            tx,
            75.0,
            &TextStyle::new(15.5, Color::from_hex(0x424E64))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );

        let bar_w = 396.0;
        let track = Rect::new(tx, 94.0, bar_w, 6.5);
        banner.fill_rounded_rect(track, Radius::uniform(3.25), Color::rgba(22, 32, 54, 24));
        if max_s > 0 && earned > 0 {
            let ratio = (earned as f32 / max_s as f32).clamp(0.0, 1.0);
            let fw = (bar_w * ratio).max(10.0);
            let bar_grad = LinearGradient::horizontal(
                track.x,
                track.x + fw,
                primary_accent,
                Color::from_hex(0xDF9C26),
            );
            banner.fill_linear_gradient(
                Rect::new(track.x, track.y, fw, track.height),
                Radius::uniform(3.25),
                &bar_grad,
            );
            banner.fill_circle(
                track.x + fw - 3.0,
                track.y + 3.25,
                4.8,
                Color::rgba(223, 156, 38, 120),
            );
            banner.fill_circle(track.x + fw - 3.0, track.y + 3.25, 2.2, Color::WHITE);
        }

        if !data.pillars.is_empty() {
            let total_p = data.pillars.len();
            // 严格收束在官方原画 `x≈720` 银波分界线左侧，避免文字压到右侧暗纹区域
            let safe_right = 712.0f32.min(wing_x - 22.0);
            let slot_w = ((safe_right - tx) / total_p.max(1) as f32).min(176.0);
            let row_y = 135.0;
            for (idx, p) in data.pillars.iter().enumerate() {
                let sx = tx + idx as f32 * slot_w;
                let ptheme = pillar_theme(idx, total_p);
                if idx > 0 {
                    banner.stroke_line(
                        Point::new(sx - 10.0, 120.0),
                        Point::new(sx - 10.0, 148.0),
                        Stroke::new(1.0, Color::rgba(26, 36, 58, 30)),
                    );
                }
                banner.fill_rounded_rect(
                    Rect::new(sx, row_y - 10.0, 4.0, 20.0),
                    Radius::uniform(2.0),
                    ptheme.accent,
                );
                let nstyle = TextStyle::new(15.0, Color::from_hex(0x3D4960))
                    .weight(FontWeight::SemiBold)
                    .anchor(TextAnchor::LeftCenter);
                banner.draw_text_fast(fonts, &p.name, sx + 11.0, row_y, &nstyle);
                let nw = fonts.measure_fast(&p.name, &nstyle).width;

                let full = p.max_star > 0 && p.star == p.max_star;
                banner.draw_text_fast(
                    fonts,
                    &format!("{}/{}", p.star, p.max_star),
                    sx + 11.0 + nw + 8.0,
                    row_y - 0.5,
                    &TextStyle::new(
                        20.5,
                        if full {
                            Color::from_hex(0xB87308)
                        } else {
                            Color::from_hex(0x1E293D)
                        },
                    )
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::LeftCenter),
                );
            }
        }

        // 4. 右侧曜石翼：克制利落居中呈现本区总星数
        let score_cx = wing_x + wing_w * 0.5;
        let region_score_label = match data.region {
            TowerRegion::Deep => "深境总星数",
            TowerRegion::Overload => "超载总星数",
            TowerRegion::Stable => "稳定总星数",
            TowerRegion::Experiment => "实验总星数",
        };
        banner.draw_text_fast(
            fonts,
            region_score_label,
            score_cx,
            46.0,
            &TextStyle::new(15.0, Color::rgba(216, 224, 242, 220))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );

        let earned_str = earned.to_string();
        let max_str = format!(" / {max_s}");
        let estyle = TextStyle::new(54.0, Color::from_hex(0xFFE394))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        let mstyle = TextStyle::new(22.0, Color::from_hex(0x9FAAC0))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        let ew = fonts.measure_fast(&earned_str, &estyle).width;
        let mw = fonts.measure_fast(&max_str, &mstyle).width;
        let star_w = 36.0;
        let total_score_w = star_w + 10.0 + ew + mw;
        let sx0 = score_cx - total_score_w * 0.5;
        let score_y = 104.0;

        if let Some(star_ic) = icon_tower_star()
            && let Ok(resized) =
                star_ic.resize_fit(36, 36, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            let gold_star = tint_opaque_alpha(&resized, Color::from_hex(0xFFE394));
            banner.paste(
                &gold_star,
                sx0.round() as i32,
                (score_y - gold_star.height() as f32 * 0.5).round() as i32,
            );
        }
        banner.draw_text_fast(fonts, &earned_str, sx0 + star_w + 10.0, score_y, &estyle);
        banner.draw_text_fast(
            fonts,
            &max_str,
            sx0 + star_w + 10.0 + ew,
            score_y + 10.0,
            &mstyle,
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
        Stroke::new(1.3, Color::rgba(255, 232, 188, 150)),
    );
}

/// 绘制单座高定横版三塔并立石柱（离屏整体裁切 22px 圆角，曜石珐琅冠顶 + 香槟金发丝分层带，无套盒堆砌）。
#[allow(clippy::too_many_arguments)]
fn draw_pillar_column(
    canvas: &mut Canvas,
    fonts: &FontBook,
    pillar: &TowerPillarView,
    theme: PillarTheme,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) {
    let rect = Rect::new(x, y, w, h);

    // 柔和定向投影
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.5, rect.y + 5.0, rect.width, rect.height),
        Radius::uniform(22.0),
        Color::rgba(28, 34, 48, 22),
    );

    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    let cap_h = TOWER_CAP_H;

    if let Ok(mut sec) = Canvas::new(cw, ch, Color::WHITE) {
        let body_grad = LinearGradient::vertical(
            cap_h,
            ch as f32,
            Color::from_hex(0xFFFFFF),
            Color::from_hex(0xFAF7F0),
        );
        sec.fill_linear_gradient(
            Rect::new(0.0, cap_h, cw as f32, ch as f32 - cap_h),
            Radius::ZERO,
            &body_grad,
        );

        // 1. 曜石珐琅冠顶
        draw_pillar_crown(&mut sec, fonts, pillar, theme, cw, cap_h);

        // 2. 内部四层香槟金发丝分隔行（告别多层套盒，四层跨三塔严格横向对齐）
        let total_floors = pillar.floors.len();
        for (f_idx, floor) in pillar.floors.iter().enumerate() {
            let row_y = cap_h + FLOOR_LIST_PAD_Y + f_idx as f32 * FLOOR_ROW_H;
            let is_boss_floor = total_floors >= 2 && f_idx + 1 == total_floors;
            let row_h = if f_idx + 1 == total_floors {
                ch as f32 - row_y
            } else {
                FLOOR_ROW_H
            };
            draw_floor_band(
                &mut sec,
                fonts,
                floor,
                Rect::new(0.0, row_y, cw as f32, row_h),
                f_idx,
                is_boss_floor,
            );
        }

        sec.round_corners(Radius::uniform(22.0));
        canvas.paste(
            &sec.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    canvas.stroke_rounded_rect(rect, Radius::uniform(22.0), Stroke::new(1.4, theme.border));
}

/// 稳定区（单塔 4 层）使用 2×2 宽幅展厅呈献。
#[allow(clippy::too_many_arguments)]
fn draw_single_pillar_wide(
    canvas: &mut Canvas,
    fonts: &FontBook,
    pillar: &TowerPillarView,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) {
    let rect = Rect::new(x, y, w, h);
    let theme = pillar_theme(1, 3);
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.5, rect.y + 5.0, rect.width, rect.height),
        Radius::uniform(22.0),
        Color::rgba(28, 34, 48, 22),
    );

    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    let cap_h = TOWER_CAP_H;

    if let Ok(mut sec) = Canvas::new(cw, ch, Color::WHITE) {
        let body_grad = LinearGradient::vertical(
            cap_h,
            ch as f32,
            Color::from_hex(0xFFFFFF),
            Color::from_hex(0xFAF7F0),
        );
        sec.fill_linear_gradient(
            Rect::new(0.0, cap_h, cw as f32, ch as f32 - cap_h),
            Radius::ZERO,
            &body_grad,
        );
        draw_pillar_crown(&mut sec, fonts, pillar, theme, cw, cap_h);

        let half_w = cw as f32 * 0.5;
        sec.stroke_line(
            Point::new(half_w, cap_h + 16.0),
            Point::new(half_w, ch as f32 - 16.0),
            Stroke::new(0.9, Color::rgba(206, 194, 168, 95)),
        );

        let total_floors = pillar.floors.len();
        for (f_idx, floor) in pillar.floors.iter().enumerate() {
            let col = f_idx % 2;
            let row = f_idx / 2;
            let fx = col as f32 * half_w;
            let fy = cap_h + FLOOR_LIST_PAD_Y + row as f32 * FLOOR_ROW_H;
            let fh = if row + 1 == total_floors.div_ceil(2) {
                ch as f32 - fy
            } else {
                FLOOR_ROW_H
            };
            let is_boss = total_floors >= 2 && f_idx + 1 == total_floors;
            draw_floor_band(
                &mut sec,
                fonts,
                floor,
                Rect::new(fx, fy, half_w, fh),
                row,
                is_boss,
            );
        }

        sec.round_corners(Radius::uniform(22.0));
        canvas.paste(
            &sec.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    canvas.stroke_rounded_rect(rect, Radius::uniform(22.0), Stroke::new(1.4, theme.border));
}

/// 塔顶曜石珐琅冠帽（清透右侧星轨微光 + 4 层达标刻度点 + 宝石金星计数）。
fn draw_pillar_crown(
    sec: &mut Canvas,
    fonts: &FontBook,
    pillar: &TowerPillarView,
    theme: PillarTheme,
    cw: u32,
    cap_h: f32,
) {
    let cap_grad = LinearGradient::horizontal(0.0, cw as f32, theme.cap_left, theme.cap_right);
    sec.fill_linear_gradient(
        Rect::new(0.0, 0.0, cw as f32, cap_h),
        Radius::ZERO,
        &cap_grad,
    );

    // 右侧柔和星轨同心弧（纯原生画布绘制，彻底杜绝 SVG 裁切硬边）
    let orb_cx = cw as f32 - 58.0;
    let orb_cy = cap_h * 0.5;
    sec.fill_circle(orb_cx, orb_cy, 96.0, theme.accent.with_opacity(0.06));
    sec.fill_circle(orb_cx, orb_cy, 58.0, theme.accent.with_opacity(0.08));
    sec.stroke_circle(
        orb_cx,
        orb_cy,
        74.0,
        Stroke::new(1.0, theme.accent.with_opacity(0.16)),
    );
    sec.stroke_circle(
        orb_cx,
        orb_cy,
        104.0,
        Stroke::new(0.9, theme.accent.with_opacity(0.09)),
    );

    // 顶部细色带（中塔核心加厚 3.5px 绯红冠线）
    let crown_h = if theme.is_center_hazard { 3.5 } else { 2.5 };
    sec.fill_rect(
        Rect::new(0.0, 0.0, cw as f32, crown_h),
        theme.accent.with_opacity(0.95),
    );

    // 左侧官方水晶徽记：中塔高难用绯红水晶（满星呈碎晶光爆，未满呈完整红晶），左右塔用圣白棱晶
    let is_pillar_full = pillar.max_star > 0 && pillar.star == pillar.max_star;
    let crystal_img = if theme.is_center_hazard {
        if is_pillar_full {
            tower_crystal_shattered().or_else(tower_crystal_crimson)
        } else {
            tower_crystal_crimson()
        }
    } else {
        tower_crystal_white()
    };
    let text_x = if let Some(crystal) = crystal_img {
        let (max_w, max_h) = if theme.is_center_hazard && is_pillar_full {
            (52u32, 70u32)
        } else {
            (32u32, 68u32)
        };
        if let Ok(resized) =
            crystal.resize_fit(max_w, max_h, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            let cx_pad: f32 = if theme.is_center_hazard && is_pillar_full {
                10.0
            } else {
                16.0
            };
            let cy_pad = (cap_h - resized.height() as f32) * 0.5 + 1.0;
            sec.paste(&resized, cx_pad.round() as i32, cy_pad.round() as i32);
            cx_pad + resized.width() as f32 + 10.0
        } else {
            24.0
        }
    } else {
        24.0
    };

    sec.draw_text_fast(
        fonts,
        &pillar.name,
        text_x,
        31.0,
        &TextStyle::new(22.5, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    sec.draw_text_fast(
        fonts,
        theme.subtitle,
        text_x,
        58.0,
        &TextStyle::new(12.5, theme.accent.with_opacity(0.92))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );

    // 右上：本塔金星计数；右下：4 层精致达标流光刻度条
    let star_col = if is_pillar_full {
        Color::from_hex(0xFFE394)
    } else {
        theme.accent
    };
    let score_str = format!("{} / {}", pillar.star, pillar.max_star);
    let sstyle = TextStyle::new(25.5, star_col)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::RightCenter);
    let sw = fonts.measure_fast(&score_str, &sstyle).width;
    let score_right = cw as f32 - 18.0;
    sec.draw_text_fast(fonts, &score_str, score_right, 31.5, &sstyle);

    if let Some(star_ic) = icon_tower_star()
        && let Ok(resized) = star_ic.resize_fit(24, 24, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let tinted = tint_opaque_alpha(&resized, star_col);
        sec.paste(&tinted, (score_right - sw - 29.0).round() as i32, 19);
    }

    if !pillar.floors.is_empty() {
        let seg_w = 18.0;
        let seg_gap = 5.0;
        let total_seg_w = pillar.floors.len() as f32 * seg_w
            + (pillar.floors.len().saturating_sub(1) as f32) * seg_gap;
        let seg_x0 = score_right - total_seg_w;
        for (idx, fl) in pillar.floors.iter().enumerate() {
            let sx = seg_x0 + idx as f32 * (seg_w + seg_gap);
            let color = if fl.star >= fl.max_star && fl.max_star > 0 {
                theme.accent.with_opacity(0.92)
            } else if fl.star > 0 {
                Color::rgba(255, 255, 255, 130)
            } else {
                Color::rgba(255, 255, 255, 28)
            };
            sec.fill_rounded_rect(Rect::new(sx, 56.0, seg_w, 5.0), Radius::uniform(2.5), color);
        }
    }

    // 冠底金丝细线
    sec.stroke_line(
        Point::new(0.0, cap_h),
        Point::new(cw as f32, cap_h),
        Stroke::new(1.2, theme.accent.with_opacity(0.68)),
    );
}

/// 单座石柱内的一层典藏展带（香槟金发丝分隔，无嵌套卡片盒 + 无框棚拍柔光半身立绘）。
fn draw_floor_band(
    canvas: &mut Canvas,
    fonts: &FontBook,
    floor: &TowerFloorView,
    row: Rect,
    row_idx: usize,
    is_boss_floor: bool,
) {
    if is_boss_floor {
        let boss_grad = LinearGradient::vertical(
            row.y,
            row.bottom(),
            Color::from_hex(0xFFFDF7),
            Color::from_hex(0xF6EBD4),
        );
        canvas.fill_linear_gradient(row, Radius::ZERO, &boss_grad);
        canvas.fill_rect(
            Rect::new(row.x, row.y + 12.0, 3.5, row.height - 24.0),
            Color::from_hex(0xC98D1E),
        );
    } else if row_idx % 2 == 1 {
        canvas.fill_rect(row, Color::rgba(244, 240, 230, 88));
    }

    if row_idx > 0 {
        canvas.stroke_line(
            Point::new(row.x + 16.0, row.y),
            Point::new(row.right() - 16.0, row.y),
            Stroke::new(
                0.85,
                if is_boss_floor {
                    Color::rgba(206, 162, 74, 130)
                } else {
                    Color::rgba(206, 194, 168, 95)
                },
            ),
        );
    }

    // 顶行：罗马序号 + 第 N 层 + 终层镂空金标 + 右侧 3 枚鎏金深塔三角星
    let top_cy = row.y + 23.0;
    let roman = match floor.floor_num {
        1 => "I",
        2 => "II",
        3 => "III",
        4 => "IV",
        _ => "V",
    };
    let rbox = Rect::new(row.x + 16.0, top_cy - 10.5, 25.0, 21.0);
    if is_boss_floor {
        let rgrad = LinearGradient::horizontal(
            rbox.x,
            rbox.right(),
            Color::from_hex(0x282E40),
            Color::from_hex(0x161B26),
        );
        canvas.fill_linear_gradient(rbox, Radius::uniform(6.5), &rgrad);
        canvas.stroke_rounded_rect(
            rbox,
            Radius::uniform(6.5),
            Stroke::new(0.85, Color::rgba(232, 196, 110, 170)),
        );
        canvas.draw_text_fast(
            fonts,
            roman,
            rbox.x + 12.5,
            top_cy,
            &TextStyle::new(12.0, Color::from_hex(0xFCE29A))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    } else {
        canvas.fill_rounded_rect(rbox, Radius::uniform(6.5), Color::rgba(218, 174, 72, 28));
        canvas.stroke_rounded_rect(
            rbox,
            Radius::uniform(6.5),
            Stroke::new(0.8, Color::rgba(196, 152, 60, 75)),
        );
        canvas.draw_text_fast(
            fonts,
            roman,
            rbox.x + 12.5,
            top_cy,
            &TextStyle::new(12.0, Color::from_hex(0x9A6B12))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }

    let floor_label = format!("第 {} 层", floor.floor_num);
    let fl_style = TextStyle::new(16.0, Color::from_hex(0x171E2C))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    let lx = rbox.right() + 8.0;
    canvas.draw_text_fast(fonts, &floor_label, lx, top_cy, &fl_style);

    if is_boss_floor {
        let tag_x = lx + fonts.measure_fast(&floor_label, &fl_style).width + 9.0;
        let tstyle = TextStyle::new(11.0, Color::from_hex(0x9B6710))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let tw = fonts.measure_fast("终层", &tstyle).width + 13.0;
        let trect = Rect::new(tag_x, top_cy - 9.5, tw, 19.0);
        canvas.fill_rounded_rect(trect, Radius::uniform(9.5), Color::rgba(216, 170, 68, 36));
        canvas.stroke_rounded_rect(
            trect,
            Radius::uniform(9.5),
            Stroke::new(0.85, Color::rgba(196, 146, 42, 130)),
        );
        canvas.draw_text_fast(fonts, "终层", trect.x + tw * 0.5, top_cy, &tstyle);
    }

    // 右侧 3 枚官方鎏金深塔三角星（带柔和金晕）
    let star_size = 24u32;
    let star_gap = 6.0;
    let total_stars_w = 3.0 * star_size as f32 + 2.0 * star_gap;
    let sx0 = row.right() - 16.0 - total_stars_w;
    for s_idx in 0..3u32 {
        let sx = sx0 + s_idx as f32 * (star_size as f32 + star_gap);
        let earned = s_idx < floor.star;
        if earned {
            canvas.fill_circle(
                sx + star_size as f32 * 0.5,
                top_cy,
                13.5,
                Color::rgba(222, 174, 62, 26),
            );
        }
        if let Some(ic) = icon_tower_star()
            && let Ok(r) = ic.resize_fit(
                star_size,
                star_size,
                FitMode::Contain,
                ResizeFilter::Lanczos3,
            )
        {
            let drawn = if earned {
                tint_opaque_alpha(&r, Color::from_hex(0xCC8A14))
            } else {
                tint_opaque_alpha(&r, Color::rgba(196, 202, 214, 140))
            };
            canvas.paste(
                &drawn,
                sx.round() as i32,
                (top_cy - star_size as f32 * 0.5).round() as i32,
            );
        }
    }

    // 阵容展区（376×94px 满宽陈列）
    let stage = Rect::new(row.x + 16.0, row.y + 44.0, row.width - 32.0, 94.0);
    if floor.roles.is_empty() {
        canvas.fill_rounded_rect(stage, Radius::uniform(14.0), Color::rgba(232, 226, 212, 65));
        canvas.stroke_rounded_rect(
            stage,
            Radius::uniform(14.0),
            Stroke::new(0.85, Color::rgba(204, 192, 166, 85)),
        );
        canvas.draw_text_fast(
            fonts,
            "暂无通关阵容记录",
            stage.x + stage.width * 0.5,
            stage.y + stage.height * 0.5,
            &TextStyle::new(14.0, Color::from_hex(0x949EAE))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
        return;
    }

    let full_star = floor.star >= floor.max_star && floor.max_star > 0;
    match floor.roles.len() {
        1 => draw_solo_studio_plaque(canvas, fonts, &floor.roles[0], stage, full_star),
        _ => draw_team_studio_plates(canvas, fonts, &floor.roles, stage),
    }
}

/// 将单通角色立绘按满高裁切并对其右缘做平滑渐隐羽化，自然融入黑曜石荣耀铭牌。
fn prepare_solo_portrait(art: &Image, box_w: u32, box_h: u32) -> Option<Image> {
    let resized = art
        .resize_fit(box_w, box_h, FitMode::Cover, ResizeFilter::Lanczos3)
        .ok()?;
    let w = resized.width();
    let h = resized.height();
    let mut rgba = resized.to_rgba8();
    let fade_start = (w as f32 * 0.68) as usize;
    let fade_span = (w as usize).saturating_sub(fade_start).max(1) as f32;
    for y in 0..h as usize {
        for x in fade_start..w as usize {
            let t = ((x - fade_start) as f32 / fade_span).clamp(0.0, 1.0);
            let keep = (1.0 - t * t * (3.0 - 2.0 * t)).clamp(0.0, 1.0);
            let idx = (y * w as usize + x) * 4 + 3;
            rgba[idx] = ((rgba[idx] as f32) * keep).round() as u8;
        }
    }
    Image::from_rgba8(w, h, rgba).ok()
}

/// 单通炫技黑金荣耀铭牌（376×94px）：与三人卡曜石底条同源，深炭黑金底 + 右缘羽化满高立绘 + 鎏金「单人满星」荣誉徽章。
fn draw_solo_studio_plaque(
    canvas: &mut Canvas,
    fonts: &FontBook,
    role: &TowerRoleSlot,
    rect: Rect,
    full_star: bool,
) {
    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    let is_four_star = role.star_level == 4;
    let (accent, bg_l, bg_r, border) = if is_four_star {
        (
            Color::from_hex(0xB88CF2),
            Color::from_hex(0x28213D),
            Color::from_hex(0x141322),
            Color::rgba(176, 134, 238, 175),
        )
    } else {
        (
            Color::from_hex(0xF0BA46),
            Color::from_hex(0x2A241A),
            Color::from_hex(0x151824),
            Color::rgba(232, 184, 78, 195),
        )
    };

    if let Ok(mut card) = Canvas::new(cw, ch, bg_r) {
        let grad = LinearGradient::horizontal(0.0, cw as f32, bg_l, bg_r);
        card.fill_linear_gradient(
            Rect::new(0.0, 0.0, cw as f32, ch as f32),
            Radius::ZERO,
            &grad,
        );

        // 棚拍柔光星轨晕影（纯原生画布绘制，避免 SVG 裁切伪影）
        card.fill_circle(54.0, ch as f32 * 0.5, 62.0, accent.with_opacity(0.16));
        card.fill_circle(54.0, ch as f32 * 0.5, 38.0, accent.with_opacity(0.14));
        card.stroke_circle(
            cw as f32 - 36.0,
            ch as f32 * 0.5,
            66.0,
            Stroke::new(0.95, accent.with_opacity(0.16)),
        );
        card.stroke_circle(
            cw as f32 - 36.0,
            ch as f32 * 0.5,
            42.0,
            Stroke::new(0.85, Color::rgba(255, 255, 255, 20)),
        );

        // 96×94 满高羽化立绘，右缘自然融入曜石底，无硬切割线
        let art_w = 96u32;
        if let Some(p) = &role.portrait
            && let Some(feathered) = prepare_solo_portrait(p, art_w, ch)
        {
            card.paste(&feathered, 3, 0);
        } else {
            let initial = role
                .name
                .chars()
                .next()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "鸣".to_owned());
            card.draw_text_fast(
                fonts,
                &initial,
                48.0,
                ch as f32 * 0.5,
                &TextStyle::new(30.0, accent)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }

        // 左侧 3.5px 金属脊线
        card.fill_rect(
            Rect::new(0.0, 0.0, 3.5, ch as f32),
            accent.with_opacity(0.95),
        );

        // 中部：亮白大字角色名 + `{链}+{精}` 宝石胶囊 + 等级
        let tx = 100.0;
        let cy = ch as f32 * 0.5;
        card.draw_text_fast(
            fonts,
            &role.name,
            tx,
            cy - 15.0,
            &TextStyle::new(20.5, Color::WHITE)
                .weight(FontWeight::Bold)
                .max_width(132.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                .anchor(TextAnchor::LeftCenter),
        );

        let mut gx = tx;
        if let Some((text, tier)) = format_gear_badge(role) {
            let bw = draw_gear_pill(&mut card, fonts, gx, cy + 16.0, &text, tier, 12.0);
            gx += bw + 7.0;
        }
        if let Some(lv) = role.level {
            card.draw_text_fast(
                fonts,
                &format!("Lv.{lv}"),
                gx,
                cy + 16.0,
                &TextStyle::new(13.0, Color::rgba(218, 224, 238, 215))
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::SemiBold)
                    .anchor(TextAnchor::LeftCenter),
            );
        }

        // 右侧鎏金「单人满星」炫技印章（未满星则显示克制暗金「单人通关」）
        let seal_w = 86.0;
        let seal_h = 30.0;
        let srect = Rect::new(cw as f32 - seal_w - 11.0, cy - seal_h * 0.5, seal_w, seal_h);
        if full_star {
            card.fill_rounded_rect(
                Rect::new(srect.x - 2.0, srect.y - 2.0, seal_w + 4.0, seal_h + 4.0),
                Radius::uniform(18.0),
                Color::rgba(246, 202, 86, 42),
            );
            let sgrad = LinearGradient::horizontal(
                srect.x,
                srect.right(),
                Color::from_hex(0xFCE28C),
                Color::from_hex(0xE2A528),
            );
            card.fill_linear_gradient(srect, Radius::uniform(16.0), &sgrad);
            card.stroke_rounded_rect(
                srect,
                Radius::uniform(16.0),
                Stroke::new(1.0, Color::rgba(255, 244, 206, 215)),
            );
            card.draw_text_fast(
                fonts,
                "单人满星",
                srect.x + seal_w * 0.5,
                cy,
                &TextStyle::new(13.5, Color::from_hex(0x281802))
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        } else {
            card.fill_rounded_rect(srect, Radius::uniform(16.0), Color::rgba(255, 255, 255, 18));
            card.stroke_rounded_rect(
                srect,
                Radius::uniform(16.0),
                Stroke::new(0.95, accent.with_opacity(0.65)),
            );
            card.draw_text_fast(
                fonts,
                "单人通关",
                srect.x + seal_w * 0.5,
                cy,
                &TextStyle::new(13.0, Color::from_hex(0xF6DFA4))
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }

        card.round_corners(Radius::uniform(14.0));
        canvas.paste(
            &card.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    canvas.stroke_rounded_rect(rect, Radius::uniform(14.0), Stroke::new(1.25, border));
}

/// 双人/三人统一收藏级棚拍肖像卡（每张 119×94px）：满铺半身像 + 融入式深曜石铭牌 + 右上角宝石级 `{链}+{精}` 角标。
/// 双人阵容直接复用与三人完全一致的槽位宽度与视觉语言，第 3 槽保留极淡空位框以维持三塔严格横排对齐。
fn draw_team_studio_plates(
    canvas: &mut Canvas,
    fonts: &FontBook,
    roles: &[TowerRoleSlot],
    stage: Rect,
) {
    let gap = 8.0;
    let card_w = (stage.width - gap * 2.0) / 3.0;
    let cw = card_w.round() as u32;
    let ch = stage.height.round() as u32;
    let name_bar_h = 25.0;

    for idx in 0..3usize {
        let cx = stage.x + idx as f32 * (card_w + gap);
        let rect = Rect::new(cx, stage.y, cw as f32, ch as f32);
        let Some(role) = roles.get(idx) else {
            // 双人队的第 3 空槽：极淡暖灰磨砂占位，保持三塔间 3 格网格严格对齐而不喧宾夺主。
            canvas.fill_rounded_rect(rect, Radius::uniform(13.0), Color::rgba(228, 222, 208, 46));
            canvas.stroke_rounded_rect(
                rect,
                Radius::uniform(13.0),
                Stroke::new(0.9, Color::rgba(196, 184, 158, 72)),
            );
            canvas.fill_rounded_rect(
                Rect::new(
                    rect.x + rect.width * 0.5 - 10.0,
                    rect.y + rect.height * 0.5 - 1.2,
                    20.0,
                    2.4,
                ),
                Radius::uniform(1.2),
                Color::rgba(176, 166, 146, 95),
            );
            continue;
        };

        let is_four_star = role.star_level == 4;
        let accent = if is_four_star {
            Color::from_hex(0x8856C4)
        } else {
            Color::from_hex(0xCFA034)
        };

        if let Ok(mut plate) = Canvas::new(cw, ch, Color::from_hex(0xF6F2E8)) {
            let bg = LinearGradient::vertical(
                0.0,
                ch as f32,
                Color::from_hex(0xFFFFFF),
                Color::from_hex(0xEFE6D4),
            );
            plate.fill_linear_gradient(
                Rect::new(0.0, 0.0, cw as f32, ch as f32),
                Radius::ZERO,
                &bg,
            );

            // 棚拍柔光底晕（纯原生画布绘制，立体通透）
            plate.fill_circle(
                cw as f32 * 0.5,
                ch as f32 * 0.42,
                48.0,
                accent.with_opacity(0.14),
            );
            plate.fill_circle(
                cw as f32 * 0.5,
                ch as f32 * 0.42,
                28.0,
                accent.with_opacity(0.12),
            );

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
                    &TextStyle::new(28.0, accent)
                        .weight(FontWeight::Bold)
                        .anchor(TextAnchor::Center),
                );
            }

            // 底部融入式深曜石铭牌条 + 1.5px 金属金线
            let bar_y = ch as f32 - name_bar_h;
            let bar_grad = LinearGradient::vertical(
                bar_y,
                ch as f32,
                Color::rgba(22, 27, 38, 234),
                Color::rgba(15, 19, 28, 248),
            );
            plate.fill_linear_gradient(
                Rect::new(0.0, bar_y, cw as f32, name_bar_h),
                Radius::ZERO,
                &bar_grad,
            );
            plate.fill_rect(
                Rect::new(0.0, bar_y, cw as f32, 1.5),
                accent.with_opacity(0.88),
            );
            plate.draw_text_fast(
                fonts,
                &role.name,
                cw as f32 * 0.5,
                bar_y + name_bar_h * 0.5 + 0.5,
                &TextStyle::new(14.0, Color::WHITE)
                    .weight(FontWeight::Bold)
                    .max_width(cw as f32 - 10.0)
                    .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                    .anchor(TextAnchor::Center),
            );

            // 右上角宝石级 `{链}+{精}` 角标
            if let Some((ctext, tier)) = format_gear_badge(role) {
                let (cfg, cbg, cbd) = gear_pill_colors(tier);
                let cstyle = TextStyle::new(11.0, cfg)
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center);
                let bw = fonts.measure_fast(&ctext, &cstyle).width + 11.0;
                let brect = Rect::new(cw as f32 - bw - 4.0, 4.0, bw, 17.5);
                plate.fill_rounded_rect(brect, Radius::uniform(8.75), cbg);
                plate.stroke_rounded_rect(brect, Radius::uniform(8.75), Stroke::new(0.85, cbd));
                plate.draw_text_fast(fonts, &ctext, brect.x + bw * 0.5, brect.y + 8.75, &cstyle);
            }

            plate.round_corners(Radius::uniform(13.0));
            canvas.paste(
                &plate.into_image(),
                rect.x.round() as i32,
                rect.y.round() as i32,
            );
        }

        canvas.stroke_rounded_rect(
            rect,
            Radius::uniform(13.0),
            Stroke::new(1.15, accent.with_opacity(0.58)),
        );
    }
}

fn format_gear_badge(role: &TowerRoleSlot) -> Option<(String, u8)> {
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

fn draw_gear_pill(
    canvas: &mut Canvas,
    fonts: &FontBook,
    x: f32,
    cy: f32,
    text: &str,
    chain_tier: u8,
    font_size: f32,
) -> f32 {
    let (fg, bg, bd) = gear_pill_colors(chain_tier);
    let style = TextStyle::new(font_size, fg)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let h = font_size + 8.0;
    let w = fonts.measure_fast(text, &style).width + 14.0;
    let rect = Rect::new(x, cy - h * 0.5, w, h);
    canvas.fill_rounded_rect(rect, Radius::uniform(h * 0.5), bg);
    canvas.stroke_rounded_rect(rect, Radius::uniform(h * 0.5), Stroke::new(0.9, bd));
    canvas.draw_text_fast(fonts, text, x + w * 0.5, cy, &style);
    w
}

fn draw_empty_sanctuary(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &TowerCardData,
    y: f32,
    height: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, height);
    draw_glass_panel(canvas, rect, 22.0, palette, true);
    let msg = if data.is_unlock == Some(false) {
        "逆境深塔暂未解锁"
    } else {
        "当前所选区域暂无逆境深塔通关记录"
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

fn format_remaining_ms(ms: i64) -> String {
    let secs = (ms / 1000).max(0);
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    if days > 0 {
        format!("{days}天{hours}小时")
    } else if hours > 0 {
        format!("{hours}小时{mins}分")
    } else {
        format!("{mins}分钟")
    }
}

fn tint_opaque_alpha(image: &Image, color: Color) -> Image {
    let (w, h) = (image.width(), image.height());
    let mut rgba = image.to_rgba8();
    let alpha_scale = color.a as f32 / 255.0;
    for px in rgba.as_chunks_mut::<4>().0 {
        if px[3] > 0 {
            px[0] = color.r;
            px[1] = color.g;
            px[2] = color.b;
            px[3] = ((px[3] as f32) * alpha_scale).round().clamp(0.0, 255.0) as u8;
        }
    }
    Image::from_rgba8(w, h, rgba).unwrap_or_else(|_| image.clone())
}

fn icon_tower_star() -> Option<&'static Image> {
    crate::render::theme::tower_star_icon()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn renders_empty_tower_card_without_panic() {
        let catalog = Catalog::bundled().expect("加载目录失败");
        let data = build_tower_card_data(
            "102308639",
            TowerRegion::Deep,
            &KuroTowerRecord::default(),
            &[],
            &BTreeMap::new(),
            &catalog,
            None,
            false,
            None,
            &BTreeMap::new(),
        );
        let rgba = render_tower_card_rgba(&data).expect("渲染空深塔卡失败");
        assert_eq!(rgba.width(), CANVAS_WIDTH);
    }

    #[tokio::test]
    #[ignore = "手工预览：拉取真实深境区头像并渲染高定三塔全景圣殿卡至制品目录"]
    async fn preview_live_tower_card() {
        let artifact_dir = Path::new(
            "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f",
        );
        let raw_json = std::fs::read_to_string(artifact_dir.join("scratch/tower_live_sample.json"))
            .expect("读取 tower_live_sample.json 失败");
        let record: KuroTowerRecord =
            serde_json::from_str(&raw_json).expect("解析 KuroTowerRecord 失败");

        let cache_dir = artifact_dir.join("scratch/tower_cache");
        let _ = std::fs::create_dir_all(&cache_dir);
        let urls = collect_tower_asset_urls(&record, TowerRegion::Deep);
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
            (1301u32, "卡卡罗", 5u32, Some(3u32)),
            (1206, "布兰特", 5, Some(0)),
            (1410, "尤诺", 5, Some(0)),
            (1503, "维里奈", 5, Some(6)),
            (1311, "心", 5, Some(0)),
            (1312, "锁暝", 5, Some(0)),
            (1512, "莉莉", 5, Some(0)),
            (1409, "卡提希娅", 5, Some(3)),
            (1407, "夏空", 5, Some(0)),
            (1508, "千咲", 5, Some(0)),
            (1108, "绯雪", 5, Some(0)),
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
            (1301u32, 3u8, Some(1u8)),
            (1206, 0, Some(1)),
            (1410, 0, Some(1)),
            (1503, 6, Some(5)),
            (1311, 0, Some(1)),
            (1312, 0, Some(1)),
            (1512, 0, Some(1)),
            (1409, 3, Some(1)),
            (1407, 0, Some(1)),
            (1508, 0, Some(1)),
            (1108, 0, Some(1)),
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

        let catalog = Catalog::bundled().expect("加载目录失败");
        let profile = OverviewPlayerProfile {
            nickname: Some("千秋".into()),
            union_level: Some(80),
            world_level: Some(8),
        };
        let data = build_tower_card_data(
            "102308639",
            TowerRegion::Deep,
            &record,
            &roster,
            &cached_gear,
            &catalog,
            Some(&profile),
            false,
            avatar,
            &images,
        );
        let rgba = render_tower_card_rgba(&data).expect("渲染深塔卡失败");
        eprintln!("高定逆境深塔尺寸: {}x{}", rgba.width(), rgba.height());
        rgba.save(artifact_dir.join("wuwann_tower_preview.png"))
            .expect("保存深塔预览失败");
    }
}
