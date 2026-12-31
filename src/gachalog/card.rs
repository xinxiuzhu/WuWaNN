//! 调谐抽卡记录（`ww抽卡记录`）高定收藏画册绘制器（纯 `nuono-canvas`）。
//!
//! 回归第一性原理的极简设计（1040px 画幅一图全览，超长账号自动按卡池切页防超限）：
//! - 去框化占星头图：官方占星鎏金底图 + Apple 级磨砂活力虚化 + 圆形玩家头像 + 欧非定级 + 三组悬浮大数字（总抽数 / UP 均抽 / 不歪率）
//! - 极简一体分池卡头：池名与核心均抽 + 已垫进度条 + 大/小保底单态提示，零堆叠工具栏
//! - 无套娃边框收藏卡墙：7 列 126×152 全出血顶部立绘/武器展台 + 无边框同色系水位抽数条 + 「歪」降饱和红标与「欧/双黄」鎏金印章
//! - 严格分字族排版：全部数字、UID、抽数与百分比用 `Saira`，全部中文标题与名称用 `MiSans`

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::OnceLock,
};

use anyhow::{Result, ensure};
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use crate::{
    graphics::encode_canvas,
    render::theme::{
        ElementPalette, NUM_FONT_FAMILY, draw_apple_glass_sheen, draw_atmospheric_background,
        draw_glass_panel, draw_nuono_footer, prepare_apple_hero_backdrop, wuwann_font_book,
    },
    user_avatar::AvatarFrame,
};

use super::{
    analysis::{FiveStarPull, GachaAnalysis, PoolAnalysis},
    model::{MAX_PULLS, pool_name, selector_uid, validate_selector},
};

const CANVAS_WIDTH: u32 = 1040;
const MARGIN_X: f32 = 24.0;
const TOP_Y: f32 = 24.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

const HERO_H: f32 = 196.0;
const POOL_GAP: f32 = 18.0;
const POOL_PAD_X: f32 = 18.0;
const POOL_HEADER_H: f32 = 86.0;
const GRID_COLS: usize = 7;
const TILE_W: f32 = 126.0;
const TILE_H: f32 = 152.0;
const TILE_GAP_X: f32 = 12.0;
const TILE_GAP_Y: f32 = 12.0;
const EMPTY_POOL_BODY_H: f32 = 58.0;
const MAX_SINGLE_PAGE_H: f32 = 8_400.0;
const MAX_PAGES: usize = 32;
const MAX_TOTAL_BYTES: usize = 64 * 1024 * 1024;
const MAX_PAGE_BYTES: usize = 8 * 1024 * 1024;

/// 抽卡记录画册所需的角色头像与武器图标集合。
#[derive(Default)]
pub(crate) struct GachaCardMedia {
    pub characters: BTreeMap<u32, Image>,
    pub weapons: BTreeMap<u32, Image>,
}

fn gacha_hero_bg() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| Image::decode(include_bytes!("../../assets/gacha/bg_gacha_hero.jpg")).ok())
        .as_ref()
}

/// 抽卡画册待预加载的角色头像与武器图标请求清单。
#[derive(Default)]
pub(crate) struct GachaMediaRequests {
    pub characters: Vec<(u32, String)>,
    pub weapons: Vec<(u32, String)>,
}

/// 收集抽卡统计中全部五星出货涉及的角色与武器 `(id, name)` 清单，供外层预加载头像/武器图。
pub(crate) fn collect_media_requests(analysis: &GachaAnalysis) -> GachaMediaRequests {
    let mut char_seen = BTreeSet::new();
    let mut weapon_seen = BTreeSet::new();
    let mut characters = Vec::new();
    let mut weapons = Vec::new();

    for pool in &analysis.pools {
        for star in &pool.five_stars {
            let Ok(id) = u32::try_from(star.pull.resource_id) else {
                continue;
            };
            if id == 0 {
                continue;
            }
            if star.pull.resource_type == "武器" {
                if weapon_seen.insert(id) {
                    weapons.push((id, star.pull.name.clone()));
                }
            } else if char_seen.insert(id) {
                characters.push((id, star.pull.name.clone()));
            }
        }
    }
    GachaMediaRequests {
        characters,
        weapons,
    }
}

/// 渲染「调谐抽卡记录 (`ww抽卡记录`)」高定画册（常规账号一图全览，超长记录按卡池自动分图不截断）。
pub(crate) fn render_gacha_cards_with_output(
    uid: &str,
    nickname: Option<&str>,
    analysis: &GachaAnalysis,
    media: &GachaCardMedia,
    avatar: Option<&AvatarFrame>,
    output: &ImageOutputSettings,
) -> Result<Vec<Vec<u8>>> {
    let pages = render_gacha_cards_canvas(uid, nickname, analysis, media, avatar)?;
    let mut encoded = Vec::with_capacity(pages.len());
    let mut total_bytes = 0usize;
    for canvas in pages {
        let bytes = encode_canvas(canvas, output)?;
        ensure!(
            bytes.len() <= MAX_PAGE_BYTES,
            "抽卡单页超过 8 MiB，请导出 JSON 明细查看"
        );
        total_bytes = total_bytes
            .checked_add(bytes.len())
            .ok_or_else(|| anyhow::anyhow!("抽卡图片大小溢出"))?;
        ensure!(
            total_bytes <= MAX_TOTAL_BYTES,
            "抽卡图片合计超过 64 MiB，请导出 JSON 明细查看"
        );
        encoded.push(bytes);
    }
    Ok(encoded)
}

#[cfg(test)]
pub(crate) fn render_gacha_cards_rgba(
    uid: &str,
    nickname: Option<&str>,
    analysis: &GachaAnalysis,
    media: &GachaCardMedia,
    avatar: Option<&AvatarFrame>,
) -> Result<Vec<RgbaImage>> {
    render_gacha_cards_canvas(uid, nickname, analysis, media, avatar)?
        .into_iter()
        .map(|canvas| {
            let (w, h, rgba) = canvas.into_rgba8();
            RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("抽卡记录画布转换失败"))
        })
        .collect()
}

fn render_gacha_cards_canvas(
    uid: &str,
    nickname: Option<&str>,
    analysis: &GachaAnalysis,
    media: &GachaCardMedia,
    avatar: Option<&AvatarFrame>,
) -> Result<Vec<Canvas>> {
    validate_selector(uid)?;
    let display_uid = selector_uid(uid);
    ensure!(
        analysis.pools.len() <= 13 && analysis.total_pulls <= MAX_PULLS as u64,
        "抽卡统计规模超出范围"
    );
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for pool in &analysis.pools {
        ensure!(
            pool_name(pool.pool_id).is_some() && seen.insert(pool.pool_id),
            "抽卡统计卡池无效或重复"
        );
        total = total
            .checked_add(pool.total_pulls)
            .ok_or_else(|| anyhow::anyhow!("抽卡统计计数溢出"))?;
        ensure!(
            pool.five_stars.len() as u64 == pool.five_star,
            "五星明细不完整，不能截断绘制"
        );
        for star in &pool.five_stars {
            star.pull.validate()?;
            ensure!(
                star.pull.pool_id == pool.pool_id && star.pull.quality == 5,
                "五星明细与卡池不一致"
            );
        }
    }
    ensure!(total == analysis.total_pulls, "抽卡统计总数不一致");

    let avatar_img = decode_avatar_frame(avatar);
    let summary = GlobalGachaSummary::from_analysis(analysis);

    if analysis.total_pulls == 0 {
        return Ok(vec![render_empty_gacha_card(
            display_uid,
            nickname,
            &summary,
            avatar_img.as_ref(),
        )?]);
    }

    let active_pools: Vec<&PoolAnalysis> = analysis
        .pools
        .iter()
        .filter(|p| p.total_pulls > 0)
        .collect();

    // 常规账号全部卡池一图全览；仅当极端重度账号高度逼近单图安全上限时，按卡池/行切分多张画册确保零截断。
    let chunks = plan_pool_chunks(&active_pools)?;
    let total_pages = chunks.len();
    let mut rendered = Vec::with_capacity(total_pages);

    for (page_idx, chunk) in chunks.into_iter().enumerate() {
        let img = render_gacha_page(
            display_uid,
            nickname,
            &summary,
            &chunk,
            media,
            avatar_img.as_ref(),
            page_idx + 1,
            total_pages,
        )?;
        rendered.push(img);
    }

    Ok(rendered)
}

// ──────────────────────────── 全局汇总与分页规划 ────────────────────────────

struct GlobalGachaSummary {
    total_pulls: u64,
    total_five_star: u64,
    avg_gold: Option<f64>,
    char_avg_up: Option<f64>,
    char_win_rate: Option<f64>,
    max_up_streak: u64,
    luck_level: u8,
    date_range: Option<String>,
    timezone_ambiguous: bool,
}

impl GlobalGachaSummary {
    fn from_analysis(analysis: &GachaAnalysis) -> Self {
        let mut total_five_star = 0u64;
        let mut completed_pulls_sum = 0u64;
        let mut earliest: Option<&str> = None;
        let mut latest: Option<&str> = None;
        let mut timezone_ambiguous = false;

        for pool in &analysis.pools {
            total_five_star += pool.five_star;
            completed_pulls_sum += pool.five_stars.iter().map(|s| s.pity).sum::<u64>();
            if pool.timezone_ambiguous {
                timezone_ambiguous = true;
            }
            if let Some(t) = pool.earliest_time.as_deref()
                && earliest.is_none_or(|cur| t < cur)
            {
                earliest = Some(t);
            }
            if let Some(t) = pool.latest_time.as_deref()
                && latest.is_none_or(|cur| t > cur)
            {
                latest = Some(t);
            }
        }

        let avg_gold =
            (total_five_star > 0).then_some(completed_pulls_sum as f64 / total_five_star as f64);

        let primary_char = analysis
            .pools
            .iter()
            .find(|p| p.pool_id == 1 && p.total_pulls > 0)
            .or_else(|| {
                analysis
                    .pools
                    .iter()
                    .find(|p| matches!(p.pool_id, 8 | 10 | 12) && p.total_pulls > 0)
            });

        let char_avg_up = primary_char.and_then(|p| p.avg_up);
        let char_win_rate = primary_char.and_then(|p| p.non_deviation_rate);
        let max_up_streak = analysis
            .pools
            .iter()
            .filter(|p| matches!(p.pool_id, 1 | 8 | 10 | 12))
            .map(|p| p.max_consecutive_up)
            .max()
            .unwrap_or(0);

        let luck_level = primary_char
            .map(|p| p.level)
            .or_else(|| {
                analysis
                    .pools
                    .iter()
                    .find(|p| p.five_star > 0)
                    .map(|p| p.level)
            })
            .unwrap_or(2);

        let date_range = match (earliest, latest) {
            (Some(a), Some(b)) => Some(format!("{} ～ {}", short_date(a), short_date(b))),
            _ => None,
        };

        Self {
            total_pulls: analysis.total_pulls,
            total_five_star,
            avg_gold,
            char_avg_up,
            char_win_rate,
            max_up_streak,
            luck_level,
            date_range,
            timezone_ambiguous,
        }
    }
}

struct PoolSlice<'a> {
    pool: &'a PoolAnalysis,
    stars: &'a [FiveStarPull],
    is_continuation: bool,
}

fn pool_slice_height(slice: &PoolSlice<'_>) -> f32 {
    let header_h = if slice.is_continuation {
        54.0
    } else {
        POOL_HEADER_H
    };
    let body_h = if slice.stars.is_empty() {
        EMPTY_POOL_BODY_H
    } else {
        let rows = slice.stars.len().div_ceil(GRID_COLS);
        14.0 + rows as f32 * TILE_H + rows.saturating_sub(1) as f32 * TILE_GAP_Y + 18.0
    };
    header_h + body_h
}

fn plan_pool_chunks<'a>(pools: &[&'a PoolAnalysis]) -> Result<Vec<Vec<PoolSlice<'a>>>> {
    let mut pages: Vec<Vec<PoolSlice<'a>>> = Vec::new();
    let mut current: Vec<PoolSlice<'a>> = Vec::new();
    let mut current_h = TOP_Y + HERO_H + 22.0 + 96.0;

    for &pool in pools {
        if pool.five_stars.is_empty() {
            let slice = PoolSlice {
                pool,
                stars: &[],
                is_continuation: false,
            };
            let h = pool_slice_height(&slice);
            if !current.is_empty() && current_h + POOL_GAP + h > MAX_SINGLE_PAGE_H {
                pages.push(std::mem::take(&mut current));
                ensure!(
                    pages.len() < MAX_PAGES,
                    "抽卡明细超过画册页数上限，请导出完整 JSON 查看"
                );
                current_h = TOP_Y + HERO_H + 22.0 + 96.0;
            }
            if !current.is_empty() {
                current_h += POOL_GAP;
            }
            current_h += h;
            current.push(slice);
            continue;
        }

        let mut offset = 0usize;
        while offset < pool.five_stars.len() {
            let is_cont = offset > 0;
            let header_h = if is_cont { 54.0 } else { POOL_HEADER_H };
            let gap_before = if current.is_empty() { 0.0 } else { POOL_GAP };
            let avail = MAX_SINGLE_PAGE_H - current_h - gap_before - header_h - 32.0;
            let max_rows = ((avail + TILE_GAP_Y) / (TILE_H + TILE_GAP_Y)).floor() as isize;

            if max_rows < 1 && !current.is_empty() {
                pages.push(std::mem::take(&mut current));
                ensure!(
                    pages.len() < MAX_PAGES,
                    "抽卡明细超过画册页数上限，请导出完整 JSON 查看"
                );
                current_h = TOP_Y + HERO_H + 22.0 + 96.0;
                continue;
            }
            let take_rows = max_rows.max(1) as usize;
            let take_items = (take_rows * GRID_COLS).min(pool.five_stars.len() - offset);
            let slice = PoolSlice {
                pool,
                stars: &pool.five_stars[offset..offset + take_items],
                is_continuation: is_cont,
            };
            let h = pool_slice_height(&slice);
            if !current.is_empty() {
                current_h += POOL_GAP;
            }
            current_h += h;
            current.push(slice);
            offset += take_items;
        }
    }

    if !current.is_empty() {
        pages.push(current);
    }
    ensure!(
        pages.len() <= MAX_PAGES,
        "抽卡明细超过画册页数上限，请导出完整 JSON 查看"
    );
    Ok(pages)
}

// ──────────────────────────── 单页画册主流程 ────────────────────────────

#[allow(clippy::too_many_arguments)]
fn render_gacha_page(
    uid: &str,
    nickname: Option<&str>,
    summary: &GlobalGachaSummary,
    slices: &[PoolSlice<'_>],
    media: &GachaCardMedia,
    avatar: Option<&Image>,
    page_no: usize,
    total_pages: usize,
) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(6);

    let mut body_h = 0.0;
    for (idx, slice) in slices.iter().enumerate() {
        body_h += pool_slice_height(slice);
        if idx + 1 < slices.len() {
            body_h += POOL_GAP;
        }
    }
    let note_h = if summary.timezone_ambiguous {
        30.0
    } else {
        0.0
    };
    let total_h = (TOP_Y + HERO_H + 22.0 + body_h + note_h + 20.0 + 62.0).ceil() as u32;
    ensure!(total_h <= 10_000, "抽卡记录画布高度超过安全限制");

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_top)?;
    draw_atmospheric_background(&mut canvas, &palette);

    let mut y = TOP_Y;
    draw_gacha_hero(
        &mut canvas,
        fonts,
        uid,
        nickname,
        summary,
        avatar,
        page_no,
        total_pages,
        y,
    );
    y += HERO_H + 22.0;

    for (idx, slice) in slices.iter().enumerate() {
        let h = pool_slice_height(slice);
        draw_pool_card(
            &mut canvas,
            fonts,
            Rect::new(MARGIN_X, y, CONTENT_W, h),
            slice,
            media,
        );
        y += h;
        if idx + 1 < slices.len() {
            y += POOL_GAP;
        }
    }

    if summary.timezone_ambiguous {
        y += 14.0;
        canvas.draw_text_fast(
            fonts,
            "提示：部分导入记录缺少统一时区标记，已按原始本地时间忠实排序；均抽仅计入已出五星区间。",
            MARGIN_X + CONTENT_W * 0.5,
            y + 8.0,
            &TextStyle::new(13.0, Color::from_hex(0x6E7B90))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
        y += 16.0;
    }

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, y + 20.0, CONTENT_W);

    Ok(canvas)
}

fn render_empty_gacha_card(
    uid: &str,
    nickname: Option<&str>,
    summary: &GlobalGachaSummary,
    avatar: Option<&Image>,
) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(6);
    let empty_h = 210.0;
    let total_h = (TOP_Y + HERO_H + 22.0 + empty_h + 20.0 + 62.0).ceil() as u32;

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_top)?;
    draw_atmospheric_background(&mut canvas, &palette);

    let mut y = TOP_Y;
    draw_gacha_hero(&mut canvas, fonts, uid, nickname, summary, avatar, 1, 1, y);
    y += HERO_H + 22.0;

    let rect = Rect::new(MARGIN_X, y, CONTENT_W, empty_h);
    draw_glass_panel(&mut canvas, rect, 18.0, &palette, false);
    let cx = rect.x + rect.width * 0.5;
    canvas.draw_text_fast(
        fonts,
        "当前 UID 尚未导入任何调谐记录",
        cx,
        rect.y + 66.0,
        &TextStyle::new(23.0, Color::from_hex(0x182336))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        "请发送 ww抽卡登录（一键同步云·鸣潮）或 ww导入工坊 导入历史记录。",
        cx,
        rect.y + 114.0,
        &TextStyle::new(15.5, Color::from_hex(0x5B6A82))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        "支持自动合并保存，也可私聊上传标准抽卡 JSON 文件。",
        cx,
        rect.y + 150.0,
        &TextStyle::new(14.5, Color::from_hex(0x5B6A82))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );

    draw_nuono_footer(
        &mut canvas,
        &palette,
        MARGIN_X,
        y + empty_h + 20.0,
        CONTENT_W,
    );
    Ok(canvas)
}

// ──────────────────────────── 顶部占星 Hero 横幅 ────────────────────────────

#[allow(clippy::too_many_arguments)]
fn draw_gacha_hero(
    canvas: &mut Canvas,
    fonts: &FontBook,
    uid: &str,
    nickname: Option<&str>,
    summary: &GlobalGachaSummary,
    avatar: Option<&Image>,
    page_no: usize,
    total_pages: usize,
    y: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, HERO_H);
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 2.0, rect.y + 7.0, rect.width, rect.height),
        Radius::uniform(22.0),
        Color::rgba(16, 18, 36, 56),
    );

    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    if let Ok(mut hero) = Canvas::new(cw, ch, Color::from_hex(0x161428)) {
        // 1. 官方占星鎏金玫瑰窗与星芒底图 + Apple 级磨砂活力虚化
        if let Some(bg) = gacha_hero_bg()
            && let Some(frosted) = prepare_apple_hero_backdrop(bg, cw, ch, 4.4)
        {
            hero.paste(&frosted, 0, 0);
        }
        let dark_veil = LinearGradient::horizontal(
            0.0,
            cw as f32,
            Color::rgba(14, 12, 28, 104),
            Color::rgba(10, 12, 24, 168),
        );
        hero.fill_linear_gradient(
            Rect::new(0.0, 0.0, cw as f32, ch as f32),
            Radius::ZERO,
            &dark_veil,
        );
        draw_apple_glass_sheen(&mut hero, cw as f32);
        let bottom_vignette = LinearGradient::vertical(
            ch as f32 * 0.45,
            ch as f32,
            Color::rgba(10, 10, 22, 0),
            Color::rgba(8, 10, 20, 128),
        );
        hero.fill_linear_gradient(
            Rect::new(0.0, ch as f32 * 0.45, cw as f32, ch as f32 * 0.55),
            Radius::ZERO,
            &bottom_vignette,
        );
        // 顶部星芒鎏金细光条
        let top_line = LinearGradient::horizontal(
            0.0,
            cw as f32,
            Color::rgba(196, 152, 255, 190),
            Color::rgba(248, 212, 122, 205),
        );
        hero.fill_linear_gradient(Rect::new(0.0, 0.0, cw as f32, 2.5), Radius::ZERO, &top_line);

        // 2. 左侧玩家圆形头像（84px，垂直居中）与简洁身份排版
        let av_cx = 72.0;
        let av_cy = ch as f32 * 0.5;
        let av_d = 84.0;
        draw_hero_avatar(&mut hero, fonts, av_cx, av_cy, av_d, nickname, uid, avatar);

        let tx = 132.0;
        let title_y = 70.0;
        let title_text = "调谐抽卡记录";
        let title_style = TextStyle::new(32.0, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        hero.draw_text_fast(fonts, title_text, tx, title_y, &title_style);
        let tw = fonts.measure_fast(title_text, &title_style).width;

        if summary.total_pulls > 0 {
            let (luck_text, l_fg, l_bg, l_bd) = luck_badge_hero_style(summary.luck_level);
            let lw = draw_pill_tag(
                &mut hero,
                fonts,
                luck_text,
                tx + tw + 12.0,
                title_y - 13.5,
                27.0,
                13.0,
                l_fg,
                l_bg,
                l_bd,
            );
            if total_pages > 1 {
                draw_pill_tag(
                    &mut hero,
                    fonts,
                    &format!("{page_no} / {total_pages}"),
                    tx + tw + 12.0 + lw + 8.0,
                    title_y - 12.5,
                    25.0,
                    12.0,
                    Color::from_hex(0xFFE6A8),
                    Color::rgba(14, 18, 32, 160),
                    Color::rgba(246, 210, 120, 130),
                );
            }
        }

        let identity_line = match nickname.map(str::trim).filter(|s| !s.is_empty()) {
            Some(name) => format!("{name}  ·  UID {uid}"),
            None => format!("漂泊者  ·  UID {uid}"),
        };
        hero.draw_text_fast(
            fonts,
            &identity_line,
            tx,
            106.0,
            &TextStyle::new(15.5, Color::from_hex(0xFFE9AE))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter)
                .max_width(366.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );

        let sub_line = match &summary.date_range {
            Some(r) => format!("{r}  ·  共出 {} 金", summary.total_five_star),
            None => "暂未导入抽卡记录".to_owned(),
        };
        hero.draw_text_fast(
            fonts,
            &sub_line,
            tx,
            134.0,
            &TextStyle::new(13.0, Color::rgba(220, 228, 246, 214))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );

        // 中部极细竖向分隔线（无任何多余黑盒）
        hero.stroke_line(
            Point::new(516.0, 40.0),
            Point::new(516.0, ch as f32 - 40.0),
            Stroke::new(1.0, Color::rgba(255, 244, 216, 48)),
        );

        // 3. 右侧去框化三组悬浮大数字（总抽数 / UP 均抽 / 不歪率）
        draw_hero_floating_kpis(&mut hero, fonts, summary, 542.0);

        hero.round_corners(Radius::uniform(22.0));
        canvas.paste(
            &hero.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(22.0),
        Stroke::new(1.3, Color::rgba(226, 186, 114, 150)),
    );
}

fn draw_hero_floating_kpis(
    hero: &mut Canvas,
    fonts: &FontBook,
    summary: &GlobalGachaSummary,
    start_x: f32,
) {
    let label_y = 58.0;
    let value_y = 100.0;
    let foot_y = 138.0;
    let label_style = TextStyle::new(12.5, Color::rgba(206, 218, 238, 214))
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::LeftCenter);
    let foot_style = TextStyle::new(12.0, Color::rgba(216, 224, 242, 188))
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Medium)
        .anchor(TextAnchor::LeftCenter);

    // 指标 1：累计抽数 + 折合星声
    let c1 = start_x;
    hero.draw_text_fast(fonts, "累计调谐", c1, label_y, &label_style);
    let total_str = format_thousands(summary.total_pulls);
    draw_num_then_unit_left(
        hero,
        fonts,
        &total_str,
        "抽",
        c1,
        value_y,
        36.0,
        14.5,
        Color::from_hex(0xFFE394),
        Color::rgba(226, 232, 244, 216),
    );
    let astrite = summary.total_pulls.saturating_mul(160);
    let ast_foot = if astrite > 0 {
        format!("≈ {} 星声", format_thousands(astrite))
    } else {
        "导入后自动统计".to_owned()
    };
    hero.draw_text_fast(
        fonts,
        &ast_foot,
        c1,
        foot_y,
        &TextStyle::new(12.0, Color::rgba(244, 224, 174, 200))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    // 指标 2：角色 UP 均抽（若无角色限定池则退回综合均金）
    let c2 = start_x + 178.0;
    let (mid_label, mid_val, mid_foot) = if let Some(up) = summary.char_avg_up {
        (
            "角色 UP 均抽",
            format!("{up:.1}"),
            summary
                .avg_gold
                .map(|v| format!("综合均金 {v:.1}"))
                .unwrap_or_default(),
        )
    } else {
        (
            "平均出金",
            summary
                .avg_gold
                .map(|v| format!("{v:.1}"))
                .unwrap_or_else(|| "--".to_owned()),
            String::new(),
        )
    };
    hero.draw_text_fast(fonts, mid_label, c2, label_y, &label_style);
    draw_num_then_unit_left(
        hero,
        fonts,
        &mid_val,
        if mid_val == "--" { "" } else { "抽" },
        c2,
        value_y,
        33.0,
        14.0,
        Color::from_hex(0xF6F9FF),
        Color::rgba(218, 226, 242, 210),
    );
    if !mid_foot.is_empty() {
        hero.draw_text_fast(fonts, &mid_foot, c2, foot_y, &foot_style);
    }

    // 指标 3：角色不歪率（配最长连 UP 脚注）
    let c3 = start_x + 314.0;
    hero.draw_text_fast(fonts, "角色不歪率", c3, label_y, &label_style);
    let win_str = summary
        .char_win_rate
        .map(|v| format!("{v:.1}"))
        .unwrap_or_else(|| "--".to_owned());
    let win_col = match summary.char_win_rate {
        Some(v) if v >= 50.0 => Color::from_hex(0x88E8C4),
        Some(_) => Color::from_hex(0xFFA2B6),
        None => Color::rgba(210, 220, 238, 200),
    };
    draw_num_then_unit_left(
        hero,
        fonts,
        &win_str,
        if win_str == "--" { "" } else { "%" },
        c3,
        value_y,
        33.0,
        14.0,
        win_col,
        Color::rgba(218, 226, 242, 210),
    );
    if summary.max_up_streak > 0 {
        hero.draw_text_fast(
            fonts,
            &format!("最长连UP {}", summary.max_up_streak),
            c3,
            foot_y,
            &foot_style,
        );
    }
}

// ──────────────────────────── 分池收藏战报卡 ────────────────────────────

fn draw_pool_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    slice: &PoolSlice<'_>,
    media: &GachaCardMedia,
) {
    let pool = slice.pool;
    let accent = pool_accent_color(pool.pool_id);
    let radius = Radius::uniform(18.0);

    // 卡片柔和投影与白瓷底
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.5, rect.y + 5.0, rect.width, rect.height),
        radius,
        Color::rgba(16, 24, 42, 18),
    );
    let card_bg = LinearGradient::vertical(
        rect.y,
        rect.bottom(),
        Color::from_hex(0xFFFFFF),
        Color::from_hex(0xF9FBFE),
    );
    canvas.fill_linear_gradient(rect, radius, &card_bg);
    canvas.stroke_rounded_rect(rect, radius, Stroke::new(1.1, Color::rgba(24, 34, 54, 24)));

    let inner_x = rect.x + POOL_PAD_X;
    let inner_w = rect.width - POOL_PAD_X * 2.0;

    let grid_y = if slice.is_continuation {
        let cy = rect.y + 27.0;
        canvas.fill_rounded_rect(
            Rect::new(inner_x, cy - 10.0, 5.0, 20.0),
            Radius::uniform(2.5),
            accent,
        );
        canvas.draw_text_fast(
            fonts,
            &format!("{}（续页）", pool.pool_name),
            inner_x + 14.0,
            cy,
            &TextStyle::new(19.0, Color::from_hex(0x182336))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        canvas.stroke_line(
            Point::new(inner_x, rect.y + 52.0),
            Point::new(inner_x + inner_w, rect.y + 52.0),
            Stroke::new(1.0, Color::rgba(24, 36, 58, 16)),
        );
        rect.y + 54.0
    } else {
        // 极简一体卡头（86px：第一行池名与内联均抽，第二行已垫进度条与大/小保底）
        let top_y = rect.y;
        let row1_y = top_y + 28.0;
        canvas.fill_rounded_rect(
            Rect::new(inner_x, row1_y - 11.0, 5.0, 22.0),
            Radius::uniform(2.5),
            accent,
        );
        let name_style = TextStyle::new(22.0, Color::from_hex(0x141D2E))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        canvas.draw_text_fast(fonts, &pool.pool_name, inner_x + 14.0, row1_y, &name_style);
        let nw = fonts.measure_fast(&pool.pool_name, &name_style).width;

        // 轻盈无框摘要标签（仅展示本池抽数与出金数）
        let count_tag = format!(
            "{} 金 · {} 抽",
            pool.five_star,
            format_thousands(pool.total_pulls)
        );
        let tag_style = TextStyle::new(12.2, Color::from_hex(0x52647E))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::Center);
        let tag_w = fonts.measure_fast(&count_tag, &tag_style).width + 18.0;
        let tag_rect = Rect::new(inner_x + 14.0 + nw + 12.0, row1_y - 11.5, tag_w, 23.0);
        canvas.fill_rounded_rect(tag_rect, Radius::uniform(11.5), Color::from_hex(0xF1F5FA));
        canvas.draw_text_fast(
            fonts,
            &count_tag,
            tag_rect.x + tag_w * 0.5,
            row1_y,
            &tag_style,
        );

        // 右侧无盒内联核心统计
        draw_pool_inline_stats(canvas, fonts, pool, inner_x + inner_w, row1_y);

        // 第二行：极简保底水位行（已垫 X / 80 + 干净进度条 + 大/小保底单态）
        draw_pity_line(canvas, fonts, pool, inner_x, top_y + 62.0, inner_w);

        canvas.stroke_line(
            Point::new(inner_x, top_y + POOL_HEADER_H - 2.0),
            Point::new(inner_x + inner_w, top_y + POOL_HEADER_H - 2.0),
            Stroke::new(1.0, Color::rgba(24, 36, 58, 14)),
        );
        top_y + POOL_HEADER_H
    };

    // 五星收藏卡墙（7 列 × 126×152 全出血顶部立绘/武器）
    if slice.stars.is_empty() {
        canvas.draw_text_fast(
            fonts,
            &format!(
                "本池暂未出金 · 当前已垫 {} 抽，静待下一次金光降临",
                pool.current_pity
            ),
            rect.x + rect.width * 0.5,
            grid_y + EMPTY_POOL_BODY_H * 0.5 - 2.0,
            &TextStyle::new(15.0, Color::from_hex(0x687890))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
    } else {
        let is_char_limited = matches!(pool.pool_id, 1 | 8 | 10 | 12);
        let start_y = grid_y + 14.0;
        for (idx, star) in slice.stars.iter().enumerate() {
            let col = idx % GRID_COLS;
            let row = idx / GRID_COLS;
            let tx = inner_x + col as f32 * (TILE_W + TILE_GAP_X);
            let ty = start_y + row as f32 * (TILE_H + TILE_GAP_Y);
            let is_double_gold = (idx > 0 && slice.stars[idx - 1].pull.time == star.pull.time)
                || (idx + 1 < slice.stars.len()
                    && slice.stars[idx + 1].pull.time == star.pull.time);
            draw_five_star_tile(
                canvas,
                fonts,
                Rect::new(tx, ty, TILE_W, TILE_H),
                star,
                is_char_limited,
                is_double_gold,
                media,
            );
        }
    }
}

/// 分池头栏右侧无盒内联统计（只给本池最核心的 2~3 个数字，无多余灰框）。
fn draw_pool_inline_stats(
    canvas: &mut Canvas,
    fonts: &FontBook,
    pool: &PoolAnalysis,
    right_x: f32,
    cy: f32,
) {
    let is_char_limited = matches!(pool.pool_id, 1 | 8 | 10 | 12);
    let ink = Color::from_hex(0x182438);
    let mut items: Vec<(&str, String, Color)> = vec![(
        "均金",
        pool.avg_gold
            .map(|v| format!("{v:.1}"))
            .unwrap_or_else(|| "--".to_owned()),
        ink,
    )];
    if is_char_limited {
        items.push((
            "UP 均抽",
            pool.avg_up
                .map(|v| format!("{v:.1}"))
                .unwrap_or_else(|| "--".to_owned()),
            ink,
        ));
        items.push((
            "不歪率",
            pool.non_deviation_rate
                .map(|v| format!("{v:.1}%"))
                .unwrap_or_else(|| "--".to_owned()),
            match pool.non_deviation_rate {
                Some(v) if v >= 50.0 => Color::from_hex(0x116A4C),
                Some(_) => Color::from_hex(0xC2284C),
                None => Color::from_hex(0x64748B),
            },
        ));
    }

    let lbl_style = TextStyle::new(12.5, Color::from_hex(0x687890))
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::RightCenter);

    let mut rx = right_x;
    for (idx, (label, value, col)) in items.iter().enumerate().rev() {
        let val_style = TextStyle::new(17.5, *col)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter);
        canvas.draw_text_fast(fonts, value, rx, cy, &val_style);
        let vw = fonts.measure_fast(value, &val_style).width;
        rx -= vw + 6.0;

        canvas.draw_text_fast(fonts, label, rx, cy + 0.5, &lbl_style);
        let lw = fonts.measure_fast(label, &lbl_style).width;
        rx -= lw;

        if idx > 0 {
            rx -= 14.0;
            canvas.stroke_line(
                Point::new(rx, cy - 8.0),
                Point::new(rx, cy + 8.0),
                Stroke::new(1.0, Color::rgba(28, 44, 72, 24)),
            );
            rx -= 14.0;
        }
    }
}

/// 分池第二行极简保底水位（去掉冗余术语与外框，一眼看清已垫进度 + 大/小保底）。
fn draw_pity_line(
    canvas: &mut Canvas,
    fonts: &FontBook,
    pool: &PoolAnalysis,
    x: f32,
    cy: f32,
    w: f32,
) {
    let pity_cap: u64 = if pool.pool_id == 5 { 50 } else { 80 };
    let is_char_limited = matches!(pool.pool_id, 1 | 8 | 10 | 12);

    // 左侧：已垫 X / 80
    let mut cx = x;
    let lbl = TextStyle::new(13.0, Color::from_hex(0x5B6C84))
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, "已垫", cx, cy, &lbl);
    cx += fonts.measure_fast("已垫", &lbl).width + 7.0;

    let pity_text = format!("{} / {}", pool.current_pity, pity_cap);
    let pity_col = if pool.current_pity >= 65 {
        Color::from_hex(0x9A5408)
    } else {
        Color::from_hex(0x22324A)
    };
    let ps = TextStyle::new(15.5, pity_col)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, &pity_text, cx, cy, &ps);
    cx += fonts.measure_fast(&pity_text, &ps).width + 14.0;

    // 右侧：限定角色池仅保留一枚清晰大/小保底胶囊；其余池提示保底余量
    let right_edge = x + w;
    let right_end = if is_char_limited {
        let guaranteed = pool.five_stars.first().is_some_and(|s| !s.is_up);
        let (badge_txt, b_fg, b_bg, b_bd) = if guaranteed {
            (
                "大保底稳了",
                Color::from_hex(0x7C4A04),
                Color::from_hex(0xFEF1C7),
                Color::from_hex(0xE6BF62),
            )
        } else {
            (
                "下金小保底",
                Color::from_hex(0x3B4D68),
                Color::from_hex(0xEEF2F8),
                Color::from_hex(0xCFD9E6),
            )
        };
        let bs = TextStyle::new(12.0, b_fg)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let bw = fonts.measure_fast(badge_txt, &bs).width + 20.0;
        let bx = right_edge - bw;
        let brect = Rect::new(bx, cy - 11.5, bw, 23.0);
        canvas.fill_rounded_rect(brect, Radius::uniform(11.5), b_bg);
        canvas.stroke_rounded_rect(brect, Radius::uniform(11.5), Stroke::new(0.95, b_bd));
        canvas.draw_text_fast(fonts, badge_txt, bx + bw * 0.5, cy, &bs);
        bx - 16.0
    } else {
        let remain = pity_cap.saturating_sub(pool.current_pity);
        let txt = format!("距保底至多 {remain} 抽");
        let ss = TextStyle::new(12.6, Color::from_hex(0x64748B))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::RightCenter);
        let sw = fonts.measure_fast(&txt, &ss).width;
        canvas.draw_text_fast(fonts, &txt, right_edge, cy, &ss);
        right_edge - sw - 16.0
    };

    // 中部干净进度条
    let bar_w = (right_end - cx).max(120.0);
    let bar_h = 7.0;
    let bar_y = cy - bar_h * 0.5;
    let ratio = (pool.current_pity as f32 / pity_cap as f32).clamp(0.0, 1.0);
    canvas.fill_rounded_rect(
        Rect::new(cx, bar_y, bar_w, bar_h),
        Radius::uniform(3.5),
        Color::rgba(22, 34, 56, 20),
    );
    if ratio > 0.0 {
        let fill_w = (bar_w * ratio).max(bar_h);
        let (gl, gr) = if pool.current_pity >= 65 {
            (Color::from_hex(0xE8A842), Color::from_hex(0xC87414))
        } else {
            (Color::from_hex(0x889EBC), Color::from_hex(0x4C6588))
        };
        let fill_rect = Rect::new(cx, bar_y, fill_w, bar_h);
        let grad = LinearGradient::horizontal(cx, cx + fill_w, gl, gr);
        canvas.fill_linear_gradient(fill_rect, Radius::uniform(3.5), &grad);
    }
}

/// 单个五星收藏卡格（126×152px：顶部全出血 126×104 角色立绘/武器展台 + 无边框水位抽数条，单轮廓去套娃）。
fn draw_five_star_tile(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    star: &FiveStarPull,
    is_char_limited: bool,
    is_double_gold: bool,
    media: &GachaCardMedia,
) {
    let pity_cap: f32 = if star.pull.pool_id == 5 { 50.0 } else { 80.0 };
    let is_off_banner = is_char_limited && !star.is_up;
    let is_lucky_gold = !is_off_banner && (star.pity <= 10 || is_double_gold);
    let tier = pity_tier_style(star.pity);

    let radius = Radius::uniform(13.0);

    // 柔和环境投影（≤10 抽 / 双黄叠加一层暖金微光晕）
    if is_lucky_gold {
        canvas.fill_rounded_rect(
            Rect::new(
                rect.x - 1.5,
                rect.y - 1.0,
                rect.width + 3.0,
                rect.height + 3.5,
            ),
            Radius::uniform(14.5),
            Color::rgba(240, 186, 56, 68),
        );
    } else {
        canvas.fill_rounded_rect(
            Rect::new(rect.x + 0.5, rect.y + 2.5, rect.width, rect.height),
            radius,
            Color::rgba(16, 24, 42, 16),
        );
    }

    // 卡片底板（歪金柔粉 / 十连香槟 / 常规纯白）
    let card_bg = if is_off_banner {
        Color::from_hex(0xFFF2F5)
    } else if is_lucky_gold {
        Color::from_hex(0xFFF9E4)
    } else {
        Color::from_hex(0xFFFFFF)
    };
    canvas.fill_rounded_rect(rect, radius, card_bg);

    // 顶部 126×104 全出血无缝画面区（直接贴合卡片上圆角，彻底消除内外套框）
    let art_w = rect.width;
    let art_h: f32 = 104.0;
    let art_radius = Radius::new(13.0, 13.0, 0.0, 0.0);

    let res_id = u32::try_from(star.pull.resource_id).ok().filter(|&v| v > 0);
    let icon = res_id.and_then(|id| {
        if star.pull.resource_type == "武器" {
            media.weapons.get(&id).or_else(|| media.characters.get(&id))
        } else {
            media.characters.get(&id).or_else(|| media.weapons.get(&id))
        }
    });

    if let Ok(mut art_cv) = Canvas::new(
        art_w.round() as u32,
        art_h.round() as u32,
        Color::from_hex(0x1B2234),
    ) {
        if let Some(img) = icon {
            let is_weapon = star.pull.resource_type == "武器";
            if is_weapon {
                let bg = LinearGradient::vertical(
                    0.0,
                    art_h,
                    Color::from_hex(0x2D354B),
                    Color::from_hex(0x161B2A),
                );
                art_cv.fill_linear_gradient(Rect::new(0.0, 0.0, art_w, art_h), Radius::ZERO, &bg);
                art_cv.fill_circle(
                    art_w * 0.5,
                    art_h * 0.52,
                    art_h * 0.44,
                    Color::rgba(232, 198, 128, 26),
                );
            }
            let (tw, th, fit) = if is_weapon {
                (
                    (art_w - 14.0).round() as u32,
                    (art_h - 10.0).round() as u32,
                    FitMode::Contain,
                )
            } else {
                (art_w.round() as u32, art_h.round() as u32, FitMode::Cover)
            };
            if let Ok(resized) = img.resize_fit(tw, th, fit, ResizeFilter::Lanczos3) {
                let ox = ((art_w - resized.width() as f32) * 0.5).round() as i32;
                let oy = if is_weapon {
                    ((art_h - resized.height() as f32) * 0.5).round() as i32
                } else {
                    // 角色偏上构图，完整留出头顶与眉眼
                    ((art_h - resized.height() as f32) * 0.22).round() as i32
                };
                if is_off_banner && let Some(muted) = desaturate_off_banner(&resized) {
                    art_cv.paste(&muted, ox, oy);
                } else {
                    art_cv.paste(&resized, ox, oy);
                }
            }
        } else {
            let (c1, c2) = if is_off_banner {
                (Color::from_hex(0x7A6670), Color::from_hex(0x42353D))
            } else if star.pull.resource_type == "武器" {
                (Color::from_hex(0x3B4A68), Color::from_hex(0x1C2538))
            } else {
                (Color::from_hex(0xB88228), Color::from_hex(0x5C3C0E))
            };
            let bg = LinearGradient::vertical(0.0, art_h, c1, c2);
            art_cv.fill_linear_gradient(Rect::new(0.0, 0.0, art_w, art_h), Radius::ZERO, &bg);
            let short: String = star.pull.name.chars().take(2).collect();
            art_cv.draw_text_fast(
                fonts,
                &short,
                art_w * 0.5,
                art_h * 0.5,
                &TextStyle::new(22.0, Color::WHITE)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }
        art_cv.round_corners(art_radius);
        canvas.paste(
            &art_cv.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    // 右上角高对比印章（内嵌于画面右上角 6px，利落干净）
    if is_off_banner {
        let bw = 28.0;
        let bh = 22.0;
        let bx = rect.right() - bw - 6.0;
        let by = rect.y + 6.0;
        let seal = Rect::new(bx, by, bw, bh);
        canvas.fill_rounded_rect(seal, Radius::uniform(6.5), Color::from_hex(0xCF1E44));
        canvas.stroke_rounded_rect(seal, Radius::uniform(6.5), Stroke::new(1.2, Color::WHITE));
        canvas.draw_text_fast(
            fonts,
            "歪",
            bx + bw * 0.5,
            by + bh * 0.5,
            &TextStyle::new(12.5, Color::WHITE)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    } else if is_lucky_gold {
        let label = if is_double_gold { "双黄" } else { "欧" };
        let bw = if is_double_gold { 38.0 } else { 28.0 };
        let bh = 22.0;
        let bx = rect.right() - bw - 6.0;
        let by = rect.y + 6.0;
        let seal = Rect::new(bx, by, bw, bh);
        let seal_bg = LinearGradient::vertical(
            seal.y,
            seal.bottom(),
            Color::from_hex(0xFCE078),
            Color::from_hex(0xD68A0E),
        );
        canvas.fill_linear_gradient(seal, Radius::uniform(6.5), &seal_bg);
        canvas.stroke_rounded_rect(seal, Radius::uniform(6.5), Stroke::new(1.2, Color::WHITE));
        canvas.draw_text_fast(
            fonts,
            label,
            bx + bw * 0.5,
            by + bh * 0.5,
            &TextStyle::new(12.0, Color::from_hex(0x2D1902))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }

    // 紧贴画面底沿的通栏水位抽数条（104..125px，与立绘无缝衔接）
    let (track_bg, fill_col, pill_fg) = if is_lucky_gold {
        (
            Color::from_hex(0xFBF0CE),
            Color::from_hex(0xF3D478),
            Color::from_hex(0x7A4A04),
        )
    } else {
        (tier.pill_track, tier.pill_fill, tier.pill_fg)
    };
    let bar_h = 21.0;
    let bar_rect = Rect::new(rect.x, rect.y + art_h, rect.width, bar_h);
    canvas.fill_rect(bar_rect, track_bg);
    let fill_ratio = (star.pity as f32 / pity_cap).clamp(0.0, 1.0);
    let fill_w = (rect.width * fill_ratio).clamp(8.0, rect.width);
    if fill_w >= rect.width - 0.5 {
        canvas.fill_rect(bar_rect, fill_col);
    } else {
        canvas.fill_rounded_rect(
            Rect::new(bar_rect.x, bar_rect.y, fill_w, bar_h),
            Radius::new(0.0, 4.0, 4.0, 0.0),
            fill_col,
        );
    }
    canvas.draw_text_fast(
        fonts,
        &format!("{} 抽", star.pity),
        bar_rect.x + bar_rect.width * 0.5,
        bar_rect.y + bar_h * 0.5,
        &TextStyle::new(13.2, pill_fg)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    // 抽数条上下极淡丝线分隔，层次利落
    canvas.stroke_line(
        Point::new(rect.x + 1.0, rect.y + art_h),
        Point::new(rect.right() - 1.0, rect.y + art_h),
        Stroke::new(0.8, Color::rgba(24, 36, 58, 16)),
    );
    canvas.stroke_line(
        Point::new(rect.x + 1.0, bar_rect.bottom()),
        Point::new(rect.right() - 1.0, bar_rect.bottom()),
        Stroke::new(0.8, Color::rgba(24, 36, 58, 12)),
    );

    // 底部铭牌区：角色/武器名称居中收尾（125..152px）
    let name_col = if is_off_banner {
        Color::from_hex(0x8C243E)
    } else if is_lucky_gold {
        Color::from_hex(0x844E04)
    } else {
        Color::from_hex(0x182336)
    };
    canvas.draw_text_fast(
        fonts,
        &star.pull.name,
        rect.x + rect.width * 0.5,
        bar_rect.bottom() + (rect.bottom() - bar_rect.bottom()) * 0.5,
        &TextStyle::new(13.8, name_col)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center)
            .max_width(rect.width - 12.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    // 全卡唯一外轮廓描边（贴合顶图与底板，彻底告别套娃边框）
    let (outer_col, outer_w) = if is_off_banner {
        (Color::from_hex(0xDF486B), 1.55)
    } else if is_lucky_gold {
        (Color::from_hex(0xE0A01C), 1.65)
    } else {
        (Color::rgba(24, 36, 58, 24), 1.0)
    };
    canvas.stroke_rounded_rect(rect, radius, Stroke::new(outer_w, outer_col));
}

/// 为常驻歪金头像施加柔和去色与微冷压暗，使 UP 角色鲜活跳脱、歪金一眼可辨。
fn desaturate_off_banner(img: &Image) -> Option<Image> {
    let w = img.width();
    let h = img.height();
    let mut rgba = img.to_rgba8();
    for chunk in rgba.as_chunks_mut::<4>().0 {
        if chunk[3] == 0 {
            continue;
        }
        let r = f32::from(chunk[0]);
        let g = f32::from(chunk[1]);
        let b = f32::from(chunk[2]);
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        // 保留约 44% 原色，其余混入微冷淡灰并轻微压暗 6%
        let keep = 0.44_f32;
        chunk[0] = ((luma * (1.0 - keep) + r * keep) * 0.94).clamp(0.0, 255.0) as u8;
        chunk[1] = ((luma * (1.0 - keep) + g * keep) * 0.93).clamp(0.0, 255.0) as u8;
        chunk[2] = ((luma * (1.0 - keep) + b * keep) * 0.96).clamp(0.0, 255.0) as u8;
    }
    Image::from_rgba8(w, h, rgba).ok()
}

// ──────────────────────────── 视觉色阶与通用小组件 ────────────────────────────

fn pool_accent_color(pool_id: u8) -> Color {
    match pool_id {
        1 | 8 | 10 | 12 => Color::from_hex(0xC88A1E),
        2 | 9 | 11 | 13 => Color::from_hex(0x4A6FA5),
        3 | 4 => Color::from_hex(0x4A8678),
        _ => Color::from_hex(0x6E5A9E),
    }
}

/// 顶栏暗底磨砂横幅专用的欧非徽章配色（兼顾高对比与克制色调）。
fn luck_badge_hero_style(level: u8) -> (&'static str, Color, Color, Color) {
    match level {
        4 => (
            "天选欧皇",
            Color::from_hex(0x2C1A02),
            Color::from_hex(0xF6D47A),
            Color::from_hex(0xFFE9AD),
        ),
        3 => (
            "欧气满满",
            Color::from_hex(0x0B3828),
            Color::from_hex(0x94E8C6),
            Color::from_hex(0xC2F5DF),
        ),
        2 => (
            "平稳发挥",
            Color::from_hex(0x1E2D42),
            Color::from_hex(0xDCE6F2),
            Color::from_hex(0xEEF4FA),
        ),
        1 => (
            "微微偏非",
            Color::from_hex(0x4C2A04),
            Color::from_hex(0xF6CF96),
            Color::from_hex(0xFCE4BF),
        ),
        _ => (
            "非酋保底",
            Color::WHITE,
            Color::from_hex(0xC8284C),
            Color::from_hex(0xF290A8),
        ),
    }
}

/// 轻盈三色语义抽数色阶：
/// - `≤ 30 抽`：清透浅薄荷绿（提前出金）
/// - `31 ～ 64 抽`：克制冷灰（常规区间，让出视觉焦点给角色/武器立绘）
/// - `65+ 抽`：柔和暖琥珀（保底区间，与正红「歪」清晰区分）
struct PityTierStyle {
    pill_track: Color,
    pill_fill: Color,
    pill_fg: Color,
}

fn pity_tier_style(pity: u64) -> PityTierStyle {
    if pity <= 30 {
        PityTierStyle {
            pill_track: Color::from_hex(0xEAF9F1),
            pill_fill: Color::from_hex(0xBBE8D1),
            pill_fg: Color::from_hex(0x0E5E43),
        }
    } else if pity <= 64 {
        PityTierStyle {
            pill_track: Color::from_hex(0xF0F3F8),
            pill_fill: Color::from_hex(0xD8E1EE),
            pill_fg: Color::from_hex(0x26354B),
        }
    } else {
        PityTierStyle {
            pill_track: Color::from_hex(0xFDF4E7),
            pill_fill: Color::from_hex(0xF4D3A2),
            pill_fg: Color::from_hex(0x8C4B06),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_hero_avatar(
    hero: &mut Canvas,
    fonts: &FontBook,
    cx: f32,
    cy: f32,
    diameter: f32,
    nickname: Option<&str>,
    uid: &str,
    avatar: Option<&Image>,
) {
    let r = diameter * 0.5;
    let d_u32 = diameter.round() as u32;

    hero.fill_circle(cx, cy, r + 6.0, Color::rgba(246, 208, 120, 42));
    if let Some(img) = avatar
        && let Ok(mut av_cv) = Canvas::new(d_u32, d_u32, Color::from_hex(0x1E2638))
        && let Ok(resized) = img.resize_fit(d_u32, d_u32, FitMode::Cover, ResizeFilter::Lanczos3)
    {
        av_cv.paste(&resized, 0, 0);
        av_cv.round_corners(Radius::uniform(r));
        hero.paste(
            &av_cv.into_image(),
            (cx - r).round() as i32,
            (cy - r).round() as i32,
        );
    } else {
        let c1 = Color::from_hex(0x6D48B8);
        let c2 = Color::from_hex(0x2A1E56);
        if let Ok(mut av_cv) = Canvas::new(d_u32, d_u32, c1) {
            let grad = LinearGradient::vertical(0.0, diameter, c1, c2);
            av_cv.fill_linear_gradient(
                Rect::new(0.0, 0.0, diameter, diameter),
                Radius::ZERO,
                &grad,
            );
            let ch = nickname
                .and_then(|s| s.trim().chars().next())
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_else(|| {
                    let chars: Vec<char> = uid.chars().collect();
                    chars
                        .get(chars.len().saturating_sub(2)..)
                        .map(|slice| slice.iter().collect())
                        .unwrap_or_else(|| "潮".to_owned())
                });
            av_cv.draw_text_fast(
                fonts,
                &ch,
                r,
                r,
                &TextStyle::new(if ch.len() > 1 { 24.0 } else { 32.0 }, Color::WHITE)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
            av_cv.round_corners(Radius::uniform(r));
            hero.paste(
                &av_cv.into_image(),
                (cx - r).round() as i32,
                (cy - r).round() as i32,
            );
        }
    }
    hero.stroke_circle(cx, cy, r + 1.5, Stroke::new(2.6, Color::from_hex(0xF6D078)));
    hero.stroke_circle(
        cx,
        cy,
        r - 1.2,
        Stroke::new(1.0, Color::rgba(255, 255, 255, 185)),
    );
}

fn decode_avatar_frame(avatar: Option<&AvatarFrame>) -> Option<Image> {
    let img = avatar?.real_image()?;
    Image::from_rgba8(img.width(), img.height(), img.as_raw().to_vec()).ok()
}

#[allow(clippy::too_many_arguments)]
fn draw_pill_tag(
    canvas: &mut Canvas,
    fonts: &FontBook,
    text: &str,
    x: f32,
    y: f32,
    h: f32,
    font_size: f32,
    fg: Color,
    bg: Color,
    border: Color,
) -> f32 {
    let style = TextStyle::new(font_size, fg)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let w = (fonts.measure_fast(text, &style).width + 18.0).max(40.0);
    let rect = Rect::new(x, y, w, h);
    canvas.fill_rounded_rect(rect, Radius::uniform(h * 0.5), bg);
    canvas.stroke_rounded_rect(rect, Radius::uniform(h * 0.5), Stroke::new(1.0, border));
    canvas.draw_text_fast(fonts, text, x + w * 0.5, y + h * 0.5, &style);
    w
}

#[allow(clippy::too_many_arguments)]
fn draw_num_then_unit_left(
    canvas: &mut Canvas,
    fonts: &FontBook,
    num: &str,
    unit: &str,
    x: f32,
    cy: f32,
    num_size: f32,
    unit_size: f32,
    num_col: Color,
    unit_col: Color,
) {
    let num_style = TextStyle::new(num_size, num_col)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, num, x, cy, &num_style);
    if !unit.is_empty() {
        let nw = fonts.measure_fast(num, &num_style).width;
        canvas.draw_text_fast(
            fonts,
            unit,
            x + nw + 5.0,
            cy + (num_size - unit_size) * 0.16,
            &TextStyle::new(unit_size, unit_col)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );
    }
}

fn short_date(raw: &str) -> &str {
    raw.split_whitespace().next().unwrap_or(raw)
}

fn format_thousands(n: u64) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, &b) in bytes.iter().enumerate() {
        if idx > 0 && (bytes.len() - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gachalog::{analysis::analyze_with_standard_ids, model::NormalizedPull};

    fn make_pull(
        pool_id: u8,
        resource_id: i64,
        quality: u8,
        resource_type: &str,
        name: &str,
        time: &str,
        order: u64,
    ) -> NormalizedPull {
        NormalizedPull {
            pool_id,
            resource_id,
            quality,
            resource_type: resource_type.to_owned(),
            name: name.to_owned(),
            count: 1,
            time: time.to_owned(),
            timezone_offset_minutes: Some(480),
            external_id: None,
            id_namespace: None,
            gacha_id: None,
            source: "test".to_owned(),
            source_order: order,
            extra: serde_json::json!({}),
            local_record_ref: None,
        }
    }

    fn build_pool_pulls(
        pool_id: u8,
        res_type: &str,
        stars: &[(i64, &str, u64, &str)],
        tail_pity: u64,
    ) -> Vec<NormalizedPull> {
        let mut out = Vec::new();
        let mut order = 0u64;
        for &(id, name, pity, time) in stars {
            for i in 1..pity {
                order += 1;
                let q = if i % 10 == 0 { 4 } else { 3 };
                out.push(make_pull(pool_id, 999, q, "武器", "三星武器", time, order));
            }
            order += 1;
            out.push(make_pull(pool_id, id, 5, res_type, name, time, order));
        }
        for i in 0..tail_pity {
            order += 1;
            let q = if i % 10 == 9 { 4 } else { 3 };
            out.push(make_pull(
                pool_id,
                999,
                q,
                "武器",
                "三星武器",
                "2026-12-27 20:00:00",
                order,
            ));
        }
        // 与库洛官方返回顺序一致：新抽在前、旧抽在后。
        out.reverse();
        out
    }

    #[test]
    fn renders_gacha_analysis_in_memory() {
        let mut pulls = build_pool_pulls(
            1,
            "角色",
            &[
                (1305, "今汐", 24, "2026-01-12 10:00:00"),
                (1503, "维里奈", 71, "2026-03-18 14:20:00"),
                (1409, "卡提希娅", 52, "2026-06-15 18:30:00"),
            ],
            38,
        );
        pulls.extend(build_pool_pulls(
            2,
            "武器",
            &[(21010015, "时和岁稔", 46, "2026-06-15 18:35:00")],
            12,
        ));
        let analysis = analyze_with_standard_ids(&pulls, &[1503]).unwrap();
        let pages = render_gacha_cards_rgba(
            "104352819",
            Some("星海漂泊者"),
            &analysis,
            &GachaCardMedia::default(),
            None,
        )
        .unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].width(), CANVAS_WIDTH);
    }

    #[test]
    #[ignore]
    fn render_gacha_previews_to_artifacts() {
        let out_dir = std::path::Path::new(
            "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f",
        );

        let mut pulls = Vec::new();
        // 活动角色池（11 金 + 当前已垫 67 抽 + 刚歪大保底稳了）
        pulls.extend(build_pool_pulls(
            1,
            "角色",
            &[
                (1304, "今汐", 28, "2025-07-04 11:00:00"),
                (1205, "长离", 68, "2025-07-26 19:00:00"),
                (1505, "守岸人", 19, "2025-09-29 12:15:00"),
                (1603, "椿", 72, "2025-11-14 20:00:00"),
                (1107, "珂莱塔", 41, "2026-01-03 10:30:00"),
                (1503, "维里奈", 66, "2026-02-14 15:00:00"),
                (1506, "菲比", 14, "2026-02-14 15:05:00"),
                (1507, "赞妮", 54, "2026-04-29 11:45:00"),
                (1409, "卡提希娅", 33, "2026-06-12 18:10:00"),
                (1207, "露帕", 74, "2026-08-05 21:00:00"),
                (1203, "安可", 63, "2026-11-18 16:40:00"),
            ],
            67,
        ));
        // 活动武器池（5 金 + 已垫 24 抽）
        pulls.extend(build_pool_pulls(
            2,
            "武器",
            &[
                (21010026, "时和岁稔", 49, "2025-07-04 11:12:00"),
                (21020016, "赫奕流明", 71, "2025-07-26 19:15:00"),
                (21050026, "星序协响", 22, "2025-09-29 12:30:00"),
                (21030016, "死与舞", 58, "2026-01-03 10:45:00"),
                (21020046, "不屈命定之冠", 36, "2026-06-12 18:22:00"),
            ],
            24,
        ));
        // 常驻角色池（3 金 + 已垫 41 抽）
        pulls.extend(build_pool_pulls(
            3,
            "角色",
            &[
                (1503, "维里奈", 69, "2025-06-02 09:00:00"),
                (1203, "安可", 48, "2025-10-11 13:00:00"),
                (1405, "鉴心", 73, "2026-05-20 17:00:00"),
            ],
            41,
        ));
        // 常驻武器池（2 金 + 已垫 15 抽）
        pulls.extend(build_pool_pulls(
            4,
            "武器",
            &[
                (21020015, "千古洑流", 64, "2025-08-18 14:00:00"),
                (21030015, "停驻之烟", 27, "2026-03-09 22:00:00"),
            ],
            15,
        ));

        let analysis = analyze_with_standard_ids(&pulls, &[1503, 1203, 1405]).unwrap();

        let mut media = GachaCardMedia::default();
        let avatar_root = std::path::Path::new(
            "/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource/waves_avatar",
        );
        let weapon_root = std::path::Path::new(
            "/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource/waves_weapon",
        );
        let reqs = collect_media_requests(&analysis);
        for (id, _) in reqs.characters {
            let p = avatar_root.join(format!("role_head_{id}.png"));
            if let Ok(bytes) = std::fs::read(&p)
                && let Ok(img) = Image::decode(&bytes)
            {
                media.characters.insert(id, img);
            }
        }
        for (id, _) in reqs.weapons {
            let p = weapon_root.join(format!("weapon_{id}.png"));
            if let Ok(bytes) = std::fs::read(&p)
                && let Ok(img) = Image::decode(&bytes)
            {
                media.weapons.insert(id, img);
            }
        }

        // 用真实角色头像模拟玩家头像，核验顶栏圆形双金环效果
        let player_avatar_frame = std::fs::read(avatar_root.join("role_head_1409.png"))
            .ok()
            .and_then(|b| image::load_from_memory(&b).ok())
            .map(|img| AvatarFrame {
                image: Some(std::sync::Arc::new(img.to_rgba8())),
                state: crate::user_avatar::AvatarState::Available,
            });

        let pages = render_gacha_cards_rgba(
            "104352819",
            Some("诺诺漂泊者"),
            &analysis,
            &media,
            player_avatar_frame.as_ref(),
        )
        .unwrap();
        pages[0]
            .save(out_dir.join("wuwann_gacha_log_preview.png"))
            .unwrap();
    }

    #[test]
    #[ignore]
    fn render_gacha_40_up_preview_to_artifacts() {
        let out_dir = std::path::Path::new(
            "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f",
        );
        let avatar_root = std::path::Path::new(
            "/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource/waves_avatar",
        );
        let weapon_root = std::path::Path::new(
            "/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource/waves_weapon",
        );
        let catalog = crate::catalog::Catalog::bundled().unwrap();

        let standard_names = ["凌阳", "安可", "卡卡罗", "鉴心", "维里奈"];
        let mut limited_chars: Vec<(i64, String)> = Vec::new();
        let mut standard_chars: Vec<(i64, String)> = Vec::new();
        for (id, entry) in catalog.iter_entries(crate::catalog::CatalogKind::Character) {
            let star = entry
                .data
                .get("starLevel")
                .or_else(|| entry.data.get("qualityId"))
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            if star != 5 || entry.name.starts_with("漂泊者") {
                continue;
            }
            if !avatar_root.join(format!("role_head_{id}.png")).exists() {
                continue;
            }
            if standard_names.contains(&entry.name.as_str()) {
                standard_chars.push((i64::from(id), entry.name.clone()));
            } else {
                limited_chars.push((i64::from(id), entry.name.clone()));
            }
        }

        let mut limited_weapons: Vec<(i64, String)> = Vec::new();
        for (id, entry) in catalog.iter_entries(crate::catalog::CatalogKind::Weapon) {
            let star = entry
                .data
                .get("starLevel")
                .or_else(|| entry.data.get("qualityId"))
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            if star != 5 {
                continue;
            }
            if !weapon_root.join(format!("weapon_{id}.png")).exists() {
                continue;
            }
            limited_weapons.push((i64::from(id), entry.name.clone()));
        }

        assert!(!limited_chars.is_empty(), "缺少本地五星角色素材");
        assert!(!limited_weapons.is_empty(), "缺少本地五星武器素材");

        // 构造 40 金活动角色 UP 池（含合理比例歪金）+ 40 金活动武器 UP 池
        let char_pities: [u64; 40] = [
            28, 68, 19, 72, 41, 66, 14, 54, 33, 74, 63, 21, 58, 70, 12, 49, 65, 36, 71, 25, 44, 69,
            17, 52, 76, 31, 61, 9, 55, 73, 38, 64, 22, 47, 70, 15, 59, 67, 29, 51,
        ];
        let mut char_stars: Vec<(i64, String, u64, String)> = Vec::with_capacity(40);
        let mut std_idx = 0usize;
        let mut lim_idx = 0usize;
        for (i, &pity) in char_pities.iter().enumerate() {
            // 约 25% 概率小保底歪常驻（不会连续两歪）
            let is_loss = !standard_chars.is_empty()
                && i > 0
                && matches!(i, 5 | 10 | 14 | 19 | 24 | 29 | 34 | 38);
            let (id, name) = if is_loss {
                let item = &standard_chars[std_idx % standard_chars.len()];
                std_idx += 1;
                item.clone()
            } else {
                let item = &limited_chars[lim_idx % limited_chars.len()];
                lim_idx += 1;
                item.clone()
            };
            let total_months = i * 3 / 5;
            let year = 2024 + total_months / 12;
            let month = (total_months % 12) + 1;
            let day = (i % 5) * 5 + 3;
            char_stars.push((
                id,
                name,
                pity,
                format!("{year:04}-{month:02}-{day:02} 12:00:00"),
            ));
        }

        let weapon_pities: [u64; 40] = [
            49, 71, 22, 58, 36, 65, 13, 44, 73, 27, 52, 68, 18, 61, 39, 74, 24, 56, 42, 69, 11, 53,
            66, 31, 70, 19, 48, 63, 26, 75, 34, 59, 16, 45, 67, 29, 54, 72, 21, 46,
        ];
        let mut weapon_stars: Vec<(i64, String, u64, String)> = Vec::with_capacity(40);
        for (i, &pity) in weapon_pities.iter().enumerate() {
            let (id, name) = limited_weapons[i % limited_weapons.len()].clone();
            let total_months = i * 3 / 5;
            let year = 2024 + total_months / 12;
            let month = (total_months % 12) + 1;
            let day = (i % 5) * 5 + 4;
            weapon_stars.push((
                id,
                name,
                pity,
                format!("{year:04}-{month:02}-{day:02} 12:30:00"),
            ));
        }

        let char_refs: Vec<(i64, &str, u64, &str)> = char_stars
            .iter()
            .map(|(id, n, p, t)| (*id, n.as_str(), *p, t.as_str()))
            .collect();
        let weapon_refs: Vec<(i64, &str, u64, &str)> = weapon_stars
            .iter()
            .map(|(id, n, p, t)| (*id, n.as_str(), *p, t.as_str()))
            .collect();

        let mut pulls = build_pool_pulls(1, "角色", &char_refs, 58);
        pulls.extend(build_pool_pulls(2, "武器", &weapon_refs, 34));

        let std_ids: Vec<i64> = standard_chars.iter().map(|(id, _)| *id).collect();
        let analysis = analyze_with_standard_ids(&pulls, &std_ids).unwrap();

        let mut media = GachaCardMedia::default();
        let reqs = collect_media_requests(&analysis);
        for (id, _) in reqs.characters {
            let p = avatar_root.join(format!("role_head_{id}.png"));
            if let Ok(bytes) = std::fs::read(&p)
                && let Ok(img) = Image::decode(&bytes)
            {
                media.characters.insert(id, img);
            }
        }
        for (id, _) in reqs.weapons {
            let p = weapon_root.join(format!("weapon_{id}.png"));
            if let Ok(bytes) = std::fs::read(&p)
                && let Ok(img) = Image::decode(&bytes)
            {
                media.weapons.insert(id, img);
            }
        }

        let player_avatar_frame = std::fs::read(avatar_root.join("role_head_1409.png"))
            .ok()
            .and_then(|b| image::load_from_memory(&b).ok())
            .map(|img| AvatarFrame {
                image: Some(std::sync::Arc::new(img.to_rgba8())),
                state: crate::user_avatar::AvatarState::Available,
            });

        let pages = render_gacha_cards_rgba(
            "104352819",
            Some("漂泊者阿鸣"),
            &analysis,
            &media,
            player_avatar_frame.as_ref(),
        )
        .unwrap();
        assert_eq!(pages.len(), 1);
        let out_path = out_dir.join("wuwann_gacha_40_up_preview.png");
        pages[0].save(&out_path).unwrap();
        eprintln!(
            "40+40 UP 池预览尺寸: {}x{}",
            pages[0].width(),
            pages[0].height()
        );
    }
}
