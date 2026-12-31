//! 库街区官方公告列表（`ww公告`）与详情长卷（`ww公告#<ID>`）绘制器（纯 `nuono-canvas`）。
//!
//! 视觉与安全约束：
//! - 列表图（`920px` 窄竖长画幅）：顶栏红枫石碑清透微虚化 Hero + 按「官方公告 → 版本活动 → 社区资讯」
//!   纵向分区的 2 列高清封面新闻卡，手机端无需缩放即可清晰辨识编号与标题；
//! - 详情长卷（`1080px` 杂志报刊风）：首页深雾报头 + 纯白圆角正文卡片 + 亚像素清晰排版 +
//!   超长官方配图无损分页切割（严格保持像素行完整性与内存/页数上限）。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::{
    collections::{HashMap, HashSet},
    io::Cursor,
    sync::{Arc, OnceLock},
};

use anyhow::{Result, anyhow, ensure};
use chrono_tz::Asia::Shanghai;
use image::{DynamicImage, RgbaImage, imageops};
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Radius, Rect,
    ResizeFilter, Stroke, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::{ImageOutputSettings, PluginAssets, PluginTaskScope};
use sha2::{Digest, Sha256};

#[cfg(test)]
use crate::graphics::encode_png;
use crate::{
    graphics::encode_canvas,
    integrations::kuro::{
        AnnouncementBlock, AnnouncementDetail, AnnouncementSummary, normalize_announcement_id,
    },
    render::theme::{
        ElementPalette, NUM_FONT_FAMILY, draw_apple_glass_sheen, draw_nuono_footer,
        prepare_apple_hero_backdrop, tint_alpha_mask, wuwa_official_logo, wuwann_font_book,
    },
};

const LIST_WIDTH: u32 = 920;
const LIST_MARGIN_X: f32 = 22.0;
const LIST_TOP_Y: f32 = 22.0;
const LIST_CONTENT_W: f32 = LIST_WIDTH as f32 - LIST_MARGIN_X * 2.0;
const LIST_HERO_H: f32 = 142.0;
const LIST_MAX_HEIGHT: u32 = 8192;

const PAGE_WIDTH: u32 = 1080;
const PAGE_HEIGHT: u32 = 4096;
const MAX_PAGES: usize = 32;
const DETAIL_OUTER_X: u32 = 28;
const DETAIL_PAD_X: u32 = 34;
const DETAIL_MARGIN_X: u32 = DETAIL_OUTER_X + DETAIL_PAD_X;
const CONTENT_WIDTH: u32 = PAGE_WIDTH - DETAIL_MARGIN_X * 2;
const DETAIL_TOP_Y: u32 = 44;
const BOTTOM: u32 = PAGE_HEIGHT - 96;

const MAX_IMAGES: usize = 64;
const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;
const MAX_ASSET_BYTES: usize = 64 * 1024 * 1024;
const MAX_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_PNG_BYTES: usize = 32 * 1024 * 1024;
const MAX_TEXT_BYTES: usize = 128 * 1024;
const MAX_LINES: usize = 4096;

pub(crate) type PreparedImages = HashMap<String, Arc<[u8]>>;

fn ann_hero_bg() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| Image::decode(include_bytes!("../../assets/ann/bg_ann_hero.jpg")).ok())
        .as_ref()
}

/// 通过宿主资源池并发（每批 4 张）预下载公告封面或正文图片，带磁盘缓存与总预算控制。
pub(crate) async fn prepare_images(
    store: Option<&PluginAssets>,
    tasks: &PluginTaskScope,
    urls: Vec<String>,
    required: bool,
) -> Result<PreparedImages> {
    let mut unique = HashSet::new();
    let urls: Vec<_> = urls
        .into_iter()
        .filter(|url| unique.insert(url.clone()))
        .collect();
    ensure!(
        urls.len() <= MAX_IMAGES,
        "公告图片数量超过 {MAX_IMAGES} 张限制"
    );
    let Some(store) = store else {
        ensure!(
            !required || urls.is_empty(),
            "公告正文图片尚未准备好，当前绘图器没有素材下载服务"
        );
        return Ok(HashMap::new());
    };
    let mut result = HashMap::new();
    let mut total_bytes = 0usize;
    for chunk in urls.chunks(4) {
        let get = |index: usize| async move {
            let url = chunk.get(index)?;
            Some((url.clone(), fetch_image(store, tasks, url, required).await))
        };
        let (a, b, c, d) = tokio::join!(get(0), get(1), get(2), get(3));
        for entry in [a, b, c, d].into_iter().flatten() {
            match entry {
                (url, Ok(bytes)) => {
                    total_bytes = total_bytes
                        .checked_add(bytes.len())
                        .ok_or_else(|| anyhow!("公告素材大小溢出"))?;
                    ensure!(
                        total_bytes <= MAX_ASSET_BYTES,
                        "公告素材合计超过 64 MiB 限制"
                    );
                    result.insert(url, bytes);
                }
                (_, Err(error)) if required => return Err(error),
                // 列表缩略图缺失不影响展示文字标题。
                (_, Err(_)) => {}
            }
        }
    }
    Ok(result)
}

async fn fetch_image(
    store: &PluginAssets,
    tasks: &PluginTaskScope,
    url: &str,
    required: bool,
) -> Result<Arc<[u8]>> {
    let parsed = reqwest::Url::parse(url).map_err(|_| anyhow!("公告素材 URL 无效"))?;
    ensure!(
        url.len() <= 8192
            && matches!(parsed.scheme(), "http" | "https")
            && parsed.host_str().is_some(),
        "公告素材必须使用 HTTP(S) URL"
    );
    let name = format!("announcements/{}.bin", hex_digest(url.as_bytes()));
    store
        .fetch(&name, url)
        .await
        .map_err(|_| anyhow!("公告图片下载失败，请稍后重试"))?;
    let mut bytes = store
        .read(&name)
        .await
        .map_err(|_| anyhow!("公告图片读取失败，请稍后重试"))?;
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES,
        "公告图片为空或超过 32 MiB 限制"
    );
    if required {
        let inspect = bytes.clone();
        // 仅在解码失败时刷新该条缓存，任务取消等外部错误直接向外传播。
        let valid = tasks
            .render("announcement-image-check", move || {
                Ok(decode(&inspect).map(|_| ()))
            })
            .await?;
        if valid.is_err() {
            store
                .refresh(&name, url)
                .await
                .map_err(|_| anyhow!("公告图片刷新失败，请稍后重试"))?;
            bytes = store
                .read(&name)
                .await
                .map_err(|_| anyhow!("公告图片读取失败，请稍后重试"))?;
            let inspect = bytes.clone();
            tasks
                .render("announcement-image-check", move || {
                    decode(&inspect)
                        .map(|_| ())
                        .map_err(|_| anyhow!("公告正文图片解码失败或超过尺寸限制"))
                })
                .await?;
        }
    }
    Ok(bytes)
}

fn hex_digest(bytes: &[u8]) -> String {
    use std::fmt::Write;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut result, byte| {
            write!(&mut result, "{byte:02x}").expect("writing to String cannot fail");
            result
        })
}

fn dimensions(bytes: &[u8]) -> Result<(u32, u32)> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES,
        "公告图片为空或超过大小限制"
    );
    let reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let (width, height) = reader.into_dimensions()?;
    ensure!(
        width > 0
            && height > 0
            && width <= 8192
            && height <= 65536
            && u64::from(width) * u64::from(height) <= MAX_PIXELS,
        "公告图片像素数量超过限制"
    );
    Ok((width, height))
}

fn decode(bytes: &[u8]) -> Result<DynamicImage> {
    dimensions(bytes)?;
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(65536);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    // 按字节头自动识别格式；动图静态渲染仅取首帧。
    Ok(reader.decode()?)
}

/// 先按目标纵横比裁切再缩放，避免极端宽高比产生巨型中间缓冲。
fn thumbnail_sized(source: DynamicImage, target_w: u32, target_h: u32) -> RgbaImage {
    let (width, height) = (source.width(), source.height());
    let (crop_width, crop_height) =
        if u64::from(width) * u64::from(target_h) > u64::from(height) * u64::from(target_w) {
            (
                (u64::from(height) * u64::from(target_w) / u64::from(target_h))
                    .clamp(1, u64::from(width)) as u32,
                height,
            )
        } else {
            (
                width,
                (u64::from(width) * u64::from(target_h) / u64::from(target_w))
                    .clamp(1, u64::from(height)) as u32,
            )
        };
    source
        .crop_imm(
            (width - crop_width) / 2,
            (height - crop_height) / 2,
            crop_width,
            crop_height,
        )
        .resize_exact(target_w, target_h, imageops::FilterType::Triangle)
        .to_rgba8()
}

#[cfg(test)]
fn thumbnail(source: DynamicImage) -> RgbaImage {
    thumbnail_sized(source, 96, 68)
}

// ---------------------------------------------------------------------------
// 公告列表图（`ww公告` · 920px 窄竖长报刊风）
// ---------------------------------------------------------------------------

struct CategoryMeta {
    event_type: u8,
    label: &'static str,
    accent: Color,
    badge_bg: Color,
}

const CATEGORIES: [CategoryMeta; 3] = [
    CategoryMeta {
        event_type: 3,
        label: "官方公告",
        accent: Color::from_hex(0x1E8762),
        badge_bg: Color::rgba(30, 135, 98, 22),
    },
    CategoryMeta {
        event_type: 1,
        label: "版本活动",
        accent: Color::from_hex(0xC63B54),
        badge_bg: Color::rgba(198, 59, 84, 20),
    },
    CategoryMeta {
        event_type: 2,
        label: "社区资讯",
        accent: Color::from_hex(0x2869A8),
        badge_bg: Color::rgba(40, 105, 168, 20),
    },
];

/// 绘制同心多层柔和扩散投影，让白底卡片四角顺滑浮起于浅灰底板之上（无顶角缺口）。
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

pub(crate) fn render_list_with_output(
    items: &[AnnouncementSummary],
    images: &PreparedImages,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    ensure!(items.len() <= 300, "公告列表条数超过限制");
    let mut by_type: [Vec<&AnnouncementSummary>; 3] = std::array::from_fn(|_| Vec::new());
    for item in items {
        ensure!((1..=3).contains(&item.event_type), "公告分类无效");
        normalize_announcement_id(&item.event_id)?;
        ensure!(item.title.len() <= 4096, "公告标题过长");
        by_type[usize::from(item.event_type - 1)].push(item);
    }
    for group in &mut by_type {
        group.sort_by_key(|item| std::cmp::Reverse(item.published_at));
    }

    let fonts = wuwann_font_book();

    // 布局参数（2 列图文卡片）
    const SECTION_HEAD_H: f32 = 46.0;
    const SECTION_PAD_X: f32 = 14.0;
    const SECTION_PAD_TOP: f32 = 12.0;
    const SECTION_PAD_BOT: f32 = 14.0;
    const SECTION_GAP: f32 = 14.0;
    const CARD_GAP_X: f32 = 10.0;
    const CARD_GAP_Y: f32 = 10.0;
    const CARD_H: f32 = 96.0;
    const EMPTY_H: f32 = 54.0;

    let card_w = (LIST_CONTENT_W - SECTION_PAD_X * 2.0 - CARD_GAP_X) * 0.5;

    let mut section_heights = Vec::with_capacity(CATEGORIES.len());
    let mut total_h = LIST_TOP_Y + LIST_HERO_H;
    for meta in &CATEGORIES {
        let count = by_type[usize::from(meta.event_type - 1)].len();
        let body_h = if count == 0 {
            EMPTY_H
        } else {
            let rows = count.div_ceil(2);
            rows as f32 * CARD_H + rows.saturating_sub(1) as f32 * CARD_GAP_Y
        };
        let sec_h = SECTION_HEAD_H + SECTION_PAD_TOP + body_h + SECTION_PAD_BOT;
        section_heights.push(sec_h);
        total_h += SECTION_GAP + sec_h;
    }
    let footer_y = total_h + 10.0;
    let canvas_h = (footer_y + 58.0).ceil() as u32;
    ensure!(canvas_h <= LIST_MAX_HEIGHT, "公告列表超出单张图片高度限制");

    let mut canvas = Canvas::new(LIST_WIDTH, canvas_h, Color::from_hex(0xEFF2F8))
        .map_err(|e| anyhow!("创建公告列表画布失败: {e}"))?;
    let bg_grad = LinearGradient::vertical(
        0.0,
        canvas_h as f32,
        Color::from_hex(0xF5F7FB),
        Color::from_hex(0xE8EDF6),
    );
    canvas.fill_linear_gradient(
        Rect::new(0.0, 0.0, LIST_WIDTH as f32, canvas_h as f32),
        Radius::ZERO,
        &bg_grad,
    );

    // 1. 顶部清透微虚化 Hero（附带柔和外投影）
    let hero_rect = Rect::new(LIST_MARGIN_X, LIST_TOP_Y, LIST_CONTENT_W, LIST_HERO_H);
    draw_soft_shadow(&mut canvas, hero_rect, 20.0);
    draw_list_hero(&mut canvas, fonts, hero_rect);

    // 2. 三大分区（官方公告 → 版本活动 → 社区资讯）
    let mut y = hero_rect.bottom() + SECTION_GAP;
    for (meta, sec_h) in CATEGORIES.iter().zip(section_heights.iter()) {
        let group = &by_type[usize::from(meta.event_type - 1)];
        let sr = Rect::new(LIST_MARGIN_X, y, LIST_CONTENT_W, *sec_h);
        let r = Radius::uniform(18.0);
        draw_soft_shadow(&mut canvas, sr, 18.0);
        canvas.fill_rounded_rect(sr, r, Color::WHITE);
        canvas.stroke_rounded_rect(sr, r, Stroke::new(1.1, Color::from_hex(0xDCE2EE)));

        // 分区标题栏（纯白贯通卡片底，仅保留左侧色标、标题胶囊与贯通全宽的淡色细分隔线）
        let hr = Rect::new(sr.x, sr.y, sr.width, SECTION_HEAD_H);
        let line_grad = LinearGradient::horizontal(
            sr.x,
            sr.right(),
            Color::rgba(meta.accent.r, meta.accent.g, meta.accent.b, 85),
            Color::from_hex(0xEAEEF6),
        );
        canvas.fill_linear_gradient(
            Rect::new(sr.x, hr.bottom() - 1.0, sr.width, 1.0),
            Radius::ZERO,
            &line_grad,
        );
        canvas.fill_rounded_rect(
            Rect::new(hr.x + 16.0, hr.y + 13.0, 4.5, 20.0),
            Radius::uniform(2.25),
            meta.accent,
        );
        let title_style = TextStyle::new(18.0, Color::from_hex(0x182235))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        let tw = fonts.measure_fast(meta.label, &title_style).width;
        canvas.draw_text_fast(fonts, meta.label, hr.x + 28.0, hr.y + 23.0, &title_style);

        let cnt_txt = format!("{} 条", group.len());
        let cnt_style = TextStyle::new(12.2, meta.accent)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::Center);
        let cw = fonts.measure_fast(&cnt_txt, &cnt_style).width + 16.0;
        let cr = Rect::new(hr.x + 38.0 + tw, hr.y + 12.0, cw, 22.0);
        canvas.fill_rounded_rect(cr, Radius::uniform(11.0), meta.badge_bg);
        canvas.draw_text_fast(fonts, &cnt_txt, cr.x + cw * 0.5, cr.y + 11.0, &cnt_style);

        let body_y = hr.bottom() + SECTION_PAD_TOP;
        if group.is_empty() {
            canvas.draw_text_fast(
                fonts,
                "当前暂无公告",
                sr.x + sr.width * 0.5,
                body_y + EMPTY_H * 0.5,
                &TextStyle::new(14.5, Color::from_hex(0x8893A8))
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::Center),
            );
        } else {
            for (idx, item) in group.iter().enumerate() {
                let row = idx / 2;
                let col = idx % 2;
                let cx = sr.x + SECTION_PAD_X + col as f32 * (card_w + CARD_GAP_X);
                let cy = body_y + row as f32 * (CARD_H + CARD_GAP_Y);
                draw_summary_card(
                    &mut canvas,
                    fonts,
                    item,
                    meta,
                    images,
                    Rect::new(cx, cy, card_w, CARD_H),
                );
            }
        }
        y = sr.bottom() + SECTION_GAP;
    }

    draw_nuono_footer(
        &mut canvas,
        &ElementPalette::for_attribute(0),
        LIST_MARGIN_X,
        footer_y,
        LIST_CONTENT_W,
    );

    encode_canvas(canvas, output)
}

fn draw_list_hero(canvas: &mut Canvas, fonts: &FontBook, rect: Rect) {
    let r = Radius::uniform(20.0);
    if let Some(bg) = ann_hero_bg()
        && let Some(backdrop) = prepare_apple_hero_backdrop(
            bg,
            rect.width.round() as u32,
            rect.height.round() as u32,
            3.5,
        )
        && let Ok(mut hc) = Canvas::new(
            rect.width.round() as u32,
            rect.height.round() as u32,
            Color::TRANSPARENT,
        )
    {
        hc.paste(&backdrop, 0, 0);
        draw_apple_glass_sheen(&mut hc, rect.width);
        hc.round_corners(r);
        canvas.paste(&hc.into_image(), rect.x as i32, rect.y as i32);
    } else {
        let fallback = LinearGradient::horizontal(
            rect.x,
            rect.right(),
            Color::from_hex(0x1E2538),
            Color::from_hex(0x2F3B54),
        );
        canvas.fill_linear_gradient(rect, r, &fallback);
    }

    let scrim = LinearGradient::horizontal(
        rect.x,
        rect.right(),
        Color::rgba(16, 20, 32, 208),
        Color::rgba(22, 26, 40, 128),
    );
    canvas.fill_linear_gradient(rect, r, &scrim);
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.2, Color::rgba(255, 255, 255, 58)));

    let lx = rect.x + 26.0;
    if let Some(logo) = wuwa_official_logo()
        && let Ok(resized) = logo.resize_fit(92, 26, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(&resized, lx as i32, (rect.y + 20.0) as i32);
    }

    canvas.draw_text_fast(
        fonts,
        "库街区官方公告",
        lx,
        rect.y + 74.0,
        &TextStyle::new(34.0, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        "鸣潮版本维护、活动开启与官方资讯实时同步",
        lx,
        rect.y + 112.0,
        &TextStyle::new(14.0, Color::rgba(232, 238, 250, 215))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    // 右侧简洁指令胶囊
    let hint = "ww公告#ID  查看正文";
    let hs = TextStyle::new(13.5, Color::WHITE)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let hw = fonts.measure_fast(hint, &hs).width + 30.0;
    let hr = Rect::new(
        rect.right() - 24.0 - hw,
        rect.y + (rect.height - 36.0) * 0.5,
        hw,
        36.0,
    );
    canvas.fill_rounded_rect(hr, Radius::uniform(18.0), Color::rgba(18, 24, 38, 165));
    canvas.stroke_rounded_rect(
        hr,
        Radius::uniform(18.0),
        Stroke::new(1.0, Color::rgba(255, 255, 255, 95)),
    );
    canvas.draw_text_fast(fonts, hint, hr.x + hw * 0.5, hr.y + 18.0, &hs);
}

fn draw_summary_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    item: &AnnouncementSummary,
    meta: &CategoryMeta,
    images: &PreparedImages,
    rect: Rect,
) {
    let r = Radius::uniform(12.0);
    canvas.fill_rounded_rect(rect, r, Color::from_hex(0xF9FAFD));
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.0, Color::from_hex(0xE4E9F3)));

    let thumb_w = 136u32;
    let thumb_h = 76u32;
    let cover = item
        .cover_url
        .as_ref()
        .and_then(|url| images.get(url))
        .and_then(|bytes| decode(bytes).ok());

    let text_x = if let Some(cov) = cover {
        let thumb_rgba = thumbnail_sized(cov, thumb_w, thumb_h);
        if let Ok(img) = Image::from_rgba8(thumb_w, thumb_h, thumb_rgba.into_raw())
            && let Ok(mut tc) = Canvas::new(thumb_w, thumb_h, Color::TRANSPARENT)
        {
            let tr = Rect::new(
                rect.x + 10.0,
                rect.y + (rect.height - thumb_h as f32) * 0.5,
                thumb_w as f32,
                thumb_h as f32,
            );
            tc.paste(&img, 0, 0);
            tc.round_corners(Radius::uniform(8.0));
            canvas.paste(&tc.into_image(), tr.x as i32, tr.y as i32);
            canvas.stroke_rounded_rect(
                tr,
                Radius::uniform(8.0),
                Stroke::new(0.8, Color::rgba(20, 30, 50, 32)),
            );
        }
        rect.x + 10.0 + thumb_w as f32 + 11.0
    } else {
        rect.x + 14.0
    };

    let text_w = (rect.right() - 12.0 - text_x).max(80.0);

    // 顶行：左侧 #ID 胶囊 + 右侧发布日期
    let id_txt = format!("#{}", item.event_id);
    let id_style = TextStyle::new(11.8, meta.accent)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let id_w = fonts.measure_fast(&id_txt, &id_style).width + 14.0;
    let id_rect = Rect::new(text_x, rect.y + 10.0, id_w, 20.0);
    canvas.fill_rounded_rect(id_rect, Radius::uniform(6.0), meta.badge_bg);
    canvas.draw_text_fast(
        fonts,
        &id_txt,
        id_rect.x + id_w * 0.5,
        id_rect.y + 10.0,
        &id_style,
    );

    let date = item
        .published_at
        .map(|time| time.with_timezone(&Shanghai).format("%m-%d").to_string())
        .unwrap_or_else(|| "日期未知".into());
    canvas.draw_text_fast(
        fonts,
        &date,
        rect.right() - 12.0,
        rect.y + 20.0,
        &TextStyle::new(11.8, Color::from_hex(0x7B869C))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::RightCenter),
    );

    // 标题（使用轻量字重 MiSans-Demibold，最多 2 行，清爽不发粗发糊）
    let display_title = normalize_ann_display_text(&item.title);
    let title_style = TextStyle::new(15.2, Color::from_hex(0x1E283B))
        .weight(FontWeight::Regular)
        .line_height(21.5)
        .max_width(text_w)
        .overflow(TextOverflow::Ellipsis { max_lines: 2 })
        .anchor(TextAnchor::LeftTop);
    canvas.draw_text_fast(fonts, &display_title, text_x, rect.y + 37.0, &title_style);
}

// ---------------------------------------------------------------------------
// 公告详情长卷（`ww公告#<ID>` · 1080px 杂志报刊风 + 长图无损分页）
// ---------------------------------------------------------------------------

pub(crate) fn detail_urls(detail: &AnnouncementDetail) -> Result<Vec<String>> {
    validate_detail(detail)?;
    let mut urls = detail
        .blocks
        .iter()
        .filter_map(|block| match block {
            AnnouncementBlock::Image { url } => Some(url.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    if urls.is_empty()
        && let Some(cover) = detail.cover_urls.first()
    {
        urls.push(cover.clone());
    }
    Ok(urls)
}

fn validate_detail(detail: &AnnouncementDetail) -> Result<()> {
    ensure!(detail.title.len() <= 4096, "公告标题过长");
    ensure!(
        detail.blocks.len() <= 1024 && detail.cover_urls.len() <= 64,
        "公告正文或封面数量超过限制"
    );
    ensure!(
        !detail.blocks.is_empty() || !detail.cover_urls.is_empty(),
        "公告详情没有正文或封面"
    );
    let mut total = detail.title.len();
    for block in &detail.blocks {
        let (text, url) = match block {
            AnnouncementBlock::Text { text } => (text.as_str(), None),
            AnnouncementBlock::Image { url } => ("", Some(url.as_str())),
            AnnouncementBlock::Link { label, url } => (label.as_str(), Some(url.as_str())),
        };
        ensure!(text.len() <= MAX_TEXT_BYTES, "公告正文文本过长");
        if let Some(url) = url {
            let parsed = reqwest::Url::parse(url).map_err(|_| anyhow!("公告内容 URL 无效"))?;
            ensure!(
                url.len() <= 8192
                    && matches!(parsed.scheme(), "http" | "https")
                    && parsed.host_str().is_some(),
                "公告内容 URL 必须使用 HTTP(S)"
            );
        }
        total = total
            .checked_add(text.len() + url.map_or(0, str::len))
            .ok_or_else(|| anyhow!("公告正文长度溢出"))?;
    }
    ensure!(total <= 4 * 1024 * 1024, "公告正文合计超过 4 MiB 限制");
    Ok(())
}

#[cfg(test)]
pub(crate) fn render_detail(
    detail: &AnnouncementDetail,
    images: &PreparedImages,
) -> Result<Vec<Vec<u8>>> {
    render_detail_with_output(detail, images, &ImageOutputSettings::default())
}

pub(crate) fn render_detail_with_output(
    detail: &AnnouncementDetail,
    images: &PreparedImages,
    output: &ImageOutputSettings,
) -> Result<Vec<Vec<u8>>> {
    validate_detail(detail)?;
    let fonts = wuwann_font_book();
    // 首遍无画布测算总页数，超限时立刻拦截；第二遍带上准确总页数绘制并编码。
    let dry = layout_detail(detail, images, DetailPages::new(fonts, true, 0, *output))?;
    let total_pages = dry.len();
    layout_detail(
        detail,
        images,
        DetailPages::new(fonts, false, total_pages, *output),
    )
}

fn layout_detail(
    detail: &AnnouncementDetail,
    images: &PreparedImages,
    mut pages: DetailPages<'_>,
) -> Result<Vec<Vec<u8>>> {
    let date = detail
        .published_at
        .map(|time| {
            time.with_timezone(&Shanghai)
                .format("%Y-%m-%d %H:%M 北京时间")
                .to_string()
        })
        .unwrap_or_else(|| "发布时间未知".into());
    // 优先取已下载的公告正文首图或封面作为报头氛围采样源，使每篇公告拥有专属配色与柔光顶栏
    let lead_image = if !pages.dry_run {
        detail
            .blocks
            .iter()
            .filter_map(|block| match block {
                AnnouncementBlock::Image { url } => Some(url),
                _ => None,
            })
            .chain(detail.cover_urls.iter())
            .find_map(|url| images.get(url))
            .and_then(|bytes| decode(bytes).ok())
    } else {
        None
    };
    pages.header(&detail.title, &detail.post_id, &date, lead_image.as_ref())?;

    let has_image = detail
        .blocks
        .iter()
        .any(|block| matches!(block, AnnouncementBlock::Image { .. }));
    if !has_image && let Some(cover) = detail.cover_urls.first() {
        pages.image(cover, images)?;
        pages.gap(20)?;
    }

    for block in &detail.blocks {
        match block {
            AnnouncementBlock::Text { text } => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if is_section_heading_line(trimmed) {
                    pages.gap(6)?;
                    pages.heading_line(trimmed)?;
                    pages.gap(10)?;
                } else {
                    pages.paragraph(text)?;
                    pages.gap(16)?;
                }
            }
            AnnouncementBlock::Image { url } => {
                pages.image(url, images)?;
                pages.gap(18)?;
            }
            AnnouncementBlock::Link { label, url } => {
                pages.link_card(label, url)?;
                pages.gap(16)?;
            }
        }
    }
    pages.finish()
}

fn is_section_heading_line(text: &str) -> bool {
    if text.contains('\n') || text.chars().count() > 32 {
        return false;
    }
    (text.starts_with('【') && text.ends_with('】'))
        || (text.starts_with('✦') && text.ends_with('✦'))
        || (text.starts_with('◆') && text.ends_with('◆'))
        || ((text.starts_with('■') || text.starts_with('◆') || text.starts_with('✦'))
            && !text.contains('：')
            && !text.contains('。')
            && text.chars().count() <= 20)
}

/// 将库街区公告中常见但内置字体缺字的日文点/装饰星/方块符号规范为内置字库全覆盖符号，避免出现空白缺字。
fn normalize_ann_display_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '・' | '‧' => out.push('·'),
            '✦' | '✧' | '❖' => out.push('◆'),
            '█' | '▉' | '▊' | '▋' | '▌' | '▍' | '▎' | '▏' => out.push('■'),
            _ => out.push(ch),
        }
    }
    out
}

/// 按原子单元精确折行（保持连续数字/英文完整，且标点不孤立换行），并遵守总行数安全预算。
fn wrap_lines(
    fonts: &FontBook,
    text: &str,
    font_size: f32,
    weight: FontWeight,
    max_width: f32,
    limit: usize,
) -> Result<Vec<String>> {
    let style = TextStyle::new(font_size, Color::BLACK).weight(weight);
    let normalized = normalize_ann_display_text(text)
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ");
    let mut lines = Vec::new();
    for raw_para in normalized.split('\n') {
        if raw_para.is_empty() {
            lines.push(String::new());
            ensure!(lines.len() <= limit, "公告内容超出可排版行数限制");
            continue;
        }
        // 将段落切分为不可从中间拆断的原子词块（如 200、4.0、160、URL 等），并附带紧随避头标点。
        let mut atoms: Vec<String> = Vec::new();
        let mut chars = raw_para.chars().peekable();
        while let Some(ch) = chars.next() {
            let mut atom = String::new();
            atom.push(ch);
            if ch.is_ascii_alphanumeric() {
                while let Some(&next) = chars.peek() {
                    if next.is_ascii_alphanumeric() || matches!(next, '.' | '%' | '*' | '-' | '+') {
                        atom.push(next);
                        chars.next();
                    } else {
                        break;
                    }
                }
            }
            while let Some(&next) = chars.peek() {
                if matches!(
                    next,
                    '。' | '，' | '；' | '：' | '、' | '）' | '】' | '」' | '》' | '！' | '？'
                ) {
                    atom.push(next);
                    chars.next();
                } else {
                    break;
                }
            }
            atoms.push(atom);
        }

        let mut line = String::new();
        for atom in atoms {
            let mut candidate = line.clone();
            candidate.push_str(&atom);
            if !line.is_empty() && fonts.measure_fast(&candidate, &style).width > max_width {
                lines.push(std::mem::take(&mut line));
                ensure!(lines.len() < limit, "公告内容超出可排版行数限制");
            }
            // 超长单个词块（如长 URL）超过单行宽度时，再退回逐字符折行。
            if line.is_empty() && fonts.measure_fast(&atom, &style).width > max_width {
                for ch in atom.chars() {
                    let mut c = line.clone();
                    c.push(ch);
                    if !line.is_empty() && fonts.measure_fast(&c, &style).width > max_width {
                        lines.push(std::mem::take(&mut line));
                        ensure!(lines.len() < limit, "公告内容超出可排版行数限制");
                    }
                    line.push(ch);
                }
            } else {
                line.push_str(&atom);
            }
        }
        lines.push(line);
        ensure!(lines.len() <= limit, "公告内容超出可排版行数限制");
    }
    Ok(lines)
}

/// 从公告主图提取适合白底杂志排版的主题强调色（避免过暗或荧光刺眼，无主图时回落鸣潮鎏金）。
fn extract_cover_accent(source: &DynamicImage) -> Color {
    let small = source
        .resize_exact(24, 14, imageops::FilterType::Triangle)
        .to_rgba8();
    let mut sum_r = 0.0_f64;
    let mut sum_g = 0.0_f64;
    let mut sum_b = 0.0_f64;
    let mut weight_total = 0.0_f64;
    for px in small.pixels() {
        if px[3] < 200 {
            continue;
        }
        let (r, g, b) = (px[0] as f64, px[1] as f64, px[2] as f64);
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let sat = max_c - min_c;
        let luma = 0.299 * r + 0.587 * g + 0.114 * b;
        if sat < 42.0 || !(36.0..=232.0).contains(&luma) {
            continue;
        }
        let w = (sat / 255.0).powi(2) * (1.0 - ((luma / 255.0) - 0.52).abs());
        sum_r += r * w;
        sum_g += g * w;
        sum_b += b * w;
        weight_total += w;
    }
    if weight_total < 0.08 {
        return Color::from_hex(0xB5863C);
    }
    let mut r = sum_r / weight_total;
    let mut g = sum_g / weight_total;
    let mut b = sum_b / weight_total;
    // 将亮度压进白底高对比区间，确保标题点缀与胶囊文字清晰耐看
    let luma = 0.299 * r + 0.587 * g + 0.114 * b;
    if luma > 136.0 {
        let scale = 136.0 / luma;
        r *= scale;
        g *= scale;
        b *= scale;
    } else if luma < 68.0 && luma > 1.0 {
        let scale = 68.0 / luma;
        r = (r * scale).min(230.0);
        g = (g * scale).min(230.0);
        b = (b * scale).min(230.0);
    }
    Color::rgb(r.round() as u8, g.round() as u8, b.round() as u8)
}

/// 生成顶部封面柔光扩散背景：以主图色彩在顶边轻轻晕染，向下平滑融进纯白纸面，无生硬接缝。
fn build_editorial_bloom(source: &DynamicImage, target_w: u32, target_h: u32) -> Option<Image> {
    let small_w = (target_w / 4).max(16);
    let small_h = (target_h / 4).max(16);
    let thumb = thumbnail_sized(source.clone(), small_w, small_h);
    let blurred = imageops::blur(&thumb, 7.5);
    let mut expanded =
        imageops::resize(&blurred, target_w, target_h, imageops::FilterType::Triangle);
    let denom = target_h.saturating_sub(1).max(1) as f32;
    let w_f = target_w.max(1) as f32;
    for y in 0..target_h {
        let t = y as f32 / denom;
        let vertical_strength = (1.0 - t).powf(1.85) * 0.30;
        for x in 0..target_w {
            // 右侧氛围略浓、左侧主标题区略清透，兼顾色彩层次与文字超高对比度
            let hx = x as f32 / w_f;
            let strength = (vertical_strength * (0.82 + 0.32 * hx)).clamp(0.0, 0.34);
            let px = expanded.get_pixel_mut(x, y);
            px[0] = (255.0 * (1.0 - strength) + px[0] as f32 * strength).round() as u8;
            px[1] = (255.0 * (1.0 - strength) + px[1] as f32 * strength).round() as u8;
            px[2] = (255.0 * (1.0 - strength) + px[2] as f32 * strength).round() as u8;
            px[3] = 255;
        }
    }
    Image::from_rgba8(target_w, target_h, expanded.into_raw()).ok()
}

struct DetailPages<'a> {
    fonts: &'a FontBook,
    dry_run: bool,
    total_pages: usize,
    output: ImageOutputSettings,
    accent: Color,
    canvas: Option<Canvas>,
    y: u32,
    encoded: Vec<Vec<u8>>,
    total_bytes: usize,
    page_count: usize,
}

impl<'a> DetailPages<'a> {
    fn new(
        fonts: &'a FontBook,
        dry_run: bool,
        total_pages: usize,
        output: ImageOutputSettings,
    ) -> Self {
        let canvas = (!dry_run).then(Self::new_page_canvas);
        Self {
            fonts,
            dry_run,
            total_pages,
            output,
            accent: Color::from_hex(0xB5863C),
            canvas,
            y: DETAIL_TOP_Y,
            encoded: Vec::new(),
            total_bytes: 0,
            page_count: 0,
        }
    }

    fn new_page_canvas() -> Canvas {
        Canvas::new(PAGE_WIDTH, PAGE_HEIGHT, Color::WHITE).expect("page canvas")
    }

    fn header(
        &mut self,
        title: &str,
        post_id: &str,
        date: &str,
        lead_image: Option<&DynamicImage>,
    ) -> Result<()> {
        let inner_w = (PAGE_WIDTH - DETAIL_OUTER_X * 2) as f32;
        let title_lines = wrap_lines(
            self.fonts,
            title,
            34.0,
            FontWeight::Bold,
            CONTENT_WIDTH as f32,
            64,
        )?;
        let title_h = title_lines.len().max(1) as u32 * 46;
        let top_y = 20u32;
        let meta_row_y = top_y as f32 + 38.0;
        let title_start_y = top_y as f32 + 74.0;
        let rule_y = title_start_y + title_h as f32 + 16.0;
        let hero_h = (rule_y - top_y as f32).ceil() as u32 + 8;

        if let Some(src) = lead_image {
            self.accent = extract_cover_accent(src);
        }
        let accent = self.accent;

        if let Some(canvas) = &mut self.canvas {
            let bloom_h = hero_h + 26;
            let fallback_hero;
            let bloom_src = match lead_image {
                Some(img) => Some(img),
                None => {
                    fallback_hero = ann_hero_bg().and_then(|img| {
                        RgbaImage::from_raw(img.width(), img.height(), img.to_rgba8())
                            .map(DynamicImage::ImageRgba8)
                    });
                    fallback_hero.as_ref()
                }
            };
            if let Some(src) = bloom_src
                && let Some(bloom) = build_editorial_bloom(src, inner_w.round() as u32, bloom_h)
            {
                canvas.paste(&bloom, DETAIL_OUTER_X as i32, top_y as i32);
            }

            // 报头眉栏：左侧墨色官方 Logo + 主题色竖线 + 官方公告胶囊
            let lx = DETAIL_MARGIN_X as f32;
            let mut cursor_x = lx;
            if let Some(logo) = wuwa_official_logo()
                && let Ok(resized) =
                    logo.resize_fit(84, 24, FitMode::Contain, ResizeFilter::Lanczos3)
                && let Some(dark_logo) = tint_alpha_mask(&resized, Color::from_hex(0x182235))
            {
                canvas.paste(
                    &dark_logo,
                    cursor_x.round() as i32,
                    (meta_row_y - dark_logo.height() as f32 * 0.5).round() as i32,
                );
                cursor_x += dark_logo.width() as f32 + 14.0;
            }
            canvas.fill_rounded_rect(
                Rect::new(cursor_x, meta_row_y - 8.5, 1.5, 17.0),
                Radius::uniform(0.75),
                Color::rgba(accent.r, accent.g, accent.b, 120),
            );
            cursor_x += 14.0;

            let tag = "库街区官方公告";
            let tag_style = TextStyle::new(13.0, accent)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center);
            let tag_w = self.fonts.measure_fast(tag, &tag_style).width + 20.0;
            let tag_rect = Rect::new(cursor_x, meta_row_y - 13.0, tag_w, 26.0);
            canvas.fill_rounded_rect(
                tag_rect,
                Radius::uniform(13.0),
                Color::rgba(accent.r, accent.g, accent.b, 22),
            );
            canvas.stroke_rounded_rect(
                tag_rect,
                Radius::uniform(13.0),
                Stroke::new(0.9, Color::rgba(accent.r, accent.g, accent.b, 62)),
            );
            canvas.draw_text_fast(
                self.fonts,
                tag,
                tag_rect.x + tag_w * 0.5,
                meta_row_y,
                &tag_style,
            );

            // 右侧清透白磨砂发布时间胶囊
            let right_meta = if post_id.len() <= 8 && post_id != "0" {
                format!("{date}  ·  #{post_id}")
            } else {
                date.to_owned()
            };
            let date_style = TextStyle::new(13.2, Color::from_hex(0x414E66))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter);
            let date_tw = self.fonts.measure_fast(&right_meta, &date_style).width;
            let pill_w = date_tw + 32.0;
            let pill_rect = Rect::new(
                (DETAIL_MARGIN_X + CONTENT_WIDTH) as f32 - pill_w,
                meta_row_y - 14.0,
                pill_w,
                28.0,
            );
            canvas.fill_rounded_rect(
                pill_rect,
                Radius::uniform(14.0),
                Color::rgba(255, 255, 255, 210),
            );
            canvas.stroke_rounded_rect(
                pill_rect,
                Radius::uniform(14.0),
                Stroke::new(0.9, Color::rgba(24, 36, 58, 32)),
            );
            canvas.fill_circle(pill_rect.x + 13.0, meta_row_y, 3.3, accent);
            canvas.draw_text_fast(
                self.fonts,
                &right_meta,
                pill_rect.x + 22.0,
                meta_row_y,
                &date_style,
            );

            // 杂志级大字主标题（深墨高对比，呼吸感留白）
            let mut ty = title_start_y;
            for line in &title_lines {
                canvas.draw_text_fast(
                    self.fonts,
                    line,
                    lx,
                    ty,
                    &TextStyle::new(34.0, Color::from_hex(0x121A2B))
                        .weight(FontWeight::Bold)
                        .anchor(TextAnchor::LeftTop),
                );
                ty += 46.0;
            }

            // 精致装帧双段分隔线：左侧主题色精钢短条 + 渐变贯通细线
            let bar_w = 54.0_f32;
            canvas.fill_rounded_rect(
                Rect::new(lx, rule_y - 1.5, bar_w, 3.2),
                Radius::uniform(1.6),
                accent,
            );
            canvas.fill_circle(
                lx + bar_w + 9.0,
                rule_y + 0.1,
                2.2,
                Color::rgba(accent.r, accent.g, accent.b, 175),
            );
            let line_start = lx + bar_w + 19.0;
            let line_end = (DETAIL_MARGIN_X + CONTENT_WIDTH) as f32;
            let rule_grad = LinearGradient::horizontal(
                line_start,
                line_end,
                Color::rgba(accent.r, accent.g, accent.b, 105),
                Color::from_hex(0xE6ECF5),
            );
            canvas.fill_linear_gradient(
                Rect::new(
                    line_start,
                    rule_y - 0.5,
                    (line_end - line_start).max(10.0),
                    1.2,
                ),
                Radius::ZERO,
                &rule_grad,
            );
        }
        self.y = top_y + hero_h + 22;
        Ok(())
    }

    fn heading_line(&mut self, text: &str) -> Result<()> {
        let lines = wrap_lines(
            self.fonts,
            text,
            24.0,
            FontWeight::Bold,
            (CONTENT_WIDTH - 16) as f32,
            64,
        )?;
        let block_h = lines.len().max(1) as u32 * 36 + 10;
        if self.y + block_h > BOTTOM {
            self.next()?;
        }
        let accent = self.accent;
        if let Some(canvas) = &mut self.canvas {
            canvas.fill_rounded_rect(
                Rect::new(
                    DETAIL_MARGIN_X as f32,
                    self.y as f32 + 5.0,
                    5.0,
                    (block_h - 14) as f32,
                ),
                Radius::uniform(2.5),
                accent,
            );
            let mut ly = self.y as f32 + 2.0;
            for line in &lines {
                canvas.draw_text_fast(
                    self.fonts,
                    line,
                    (DETAIL_MARGIN_X + 16) as f32,
                    ly,
                    &TextStyle::new(24.0, Color::from_hex(0x162238))
                        .weight(FontWeight::Bold)
                        .anchor(TextAnchor::LeftTop),
                );
                ly += 36.0;
            }
        }
        self.y += block_h;
        Ok(())
    }

    fn paragraph(&mut self, text: &str) -> Result<()> {
        let font_size = 23.0;
        let line_height = 36u32;
        for line in wrap_lines(
            self.fonts,
            text,
            font_size,
            FontWeight::Regular,
            CONTENT_WIDTH as f32,
            MAX_LINES,
        )? {
            if self.y + line_height > BOTTOM {
                self.next()?;
            }
            if let Some(canvas) = &mut self.canvas
                && !line.is_empty()
            {
                canvas.draw_text_fast(
                    self.fonts,
                    &line,
                    DETAIL_MARGIN_X as f32,
                    self.y as f32,
                    &TextStyle::new(font_size, Color::from_hex(0x283244))
                        .weight(FontWeight::Regular)
                        .anchor(TextAnchor::LeftTop),
                );
            }
            self.y += line_height;
        }
        Ok(())
    }

    fn link_card(&mut self, label: &str, url: &str) -> Result<()> {
        let inner_w = (CONTENT_WIDTH - 32) as f32;
        let label_lines = wrap_lines(self.fonts, label, 22.0, FontWeight::SemiBold, inner_w, 64)?;
        let url_lines = wrap_lines(self.fonts, url, 19.0, FontWeight::Medium, inner_w, 64)?;
        let box_h = 22 + label_lines.len() as u32 * 32 + url_lines.len() as u32 * 28 + 10;
        if self.y + box_h > BOTTOM && box_h <= BOTTOM - DETAIL_TOP_Y {
            self.next()?;
        }
        if let Some(canvas) = &mut self.canvas {
            let br = Rect::new(
                DETAIL_MARGIN_X as f32,
                self.y as f32,
                CONTENT_WIDTH as f32,
                box_h as f32,
            );
            canvas.fill_rounded_rect(br, Radius::uniform(12.0), Color::from_hex(0xF1F6FC));
            canvas.stroke_rounded_rect(
                br,
                Radius::uniform(12.0),
                Stroke::new(1.0, Color::rgba(46, 114, 196, 85)),
            );
            canvas.fill_rounded_rect(
                Rect::new(br.x, br.y + 8.0, 4.5, br.height - 16.0),
                Radius::uniform(2.25),
                Color::from_hex(0x2574C8),
            );
            let mut ly = br.y + 12.0;
            for line in &label_lines {
                canvas.draw_text_fast(
                    self.fonts,
                    line,
                    br.x + 18.0,
                    ly,
                    &TextStyle::new(22.0, Color::from_hex(0x18253B))
                        .weight(FontWeight::SemiBold)
                        .anchor(TextAnchor::LeftTop),
                );
                ly += 32.0;
            }
            for line in &url_lines {
                canvas.draw_text_fast(
                    self.fonts,
                    line,
                    br.x + 18.0,
                    ly,
                    &TextStyle::new(19.0, Color::from_hex(0x1B6CA8))
                        .family(NUM_FONT_FAMILY)
                        .weight(FontWeight::Medium)
                        .anchor(TextAnchor::LeftTop),
                );
                ly += 28.0;
            }
        }
        self.y = (self.y + box_h).min(BOTTOM);
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        ensure!(
            self.page_count < MAX_PAGES,
            "公告详情超过 {MAX_PAGES} 页限制"
        );
        self.page_count += 1;
        if self.dry_run {
            self.encoded.push(Vec::new());
            return Ok(());
        }
        let Some(canvas) = self.canvas.take() else {
            return Ok(());
        };
        let height = (self.y + 84).clamp(260, PAGE_HEIGHT);
        let card_w = PAGE_WIDTH - DETAIL_OUTER_X * 2;
        let card_h = height - 94;
        let (w, h, rgba) = canvas.into_rgba8();
        let full = RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow!("公告画布像素异常"))?;
        let card_crop = imageops::crop_imm(&full, DETAIL_OUTER_X, 20, card_w, card_h).to_image();

        // 在最终裁切高度上先落柔和投影，再叠放四角统一圆角裁切的纯白正文卡片
        let mut final_canvas =
            Canvas::new(PAGE_WIDTH, height, Color::from_hex(0xF2F4F9)).expect("final page canvas");
        let card_rect = Rect::new(DETAIL_OUTER_X as f32, 20.0, card_w as f32, card_h as f32);
        draw_soft_shadow(&mut final_canvas, card_rect, 20.0);
        if let Ok(card_img) = Image::from_rgba8(card_w, card_h, card_crop.into_raw())
            && let Ok(mut card_canvas) = Canvas::new(card_w, card_h, Color::TRANSPARENT)
        {
            card_canvas.paste(&card_img, 0, 0);
            card_canvas.round_corners(Radius::uniform(20.0));
            final_canvas.paste(&card_canvas.into_image(), DETAIL_OUTER_X as i32, 20);
        }
        final_canvas.stroke_rounded_rect(
            card_rect,
            Radius::uniform(20.0),
            Stroke::new(1.1, Color::from_hex(0xDCE2EE)),
        );

        let footer_y = card_rect.bottom() + 10.0;
        draw_nuono_footer(
            &mut final_canvas,
            &ElementPalette::for_attribute(0),
            DETAIL_OUTER_X as f32,
            footer_y,
            card_w as f32,
        );
        if self.total_pages > 1 {
            let page_txt = format!("第 {} / {} 页", self.page_count, self.total_pages);
            final_canvas.draw_text_fast(
                self.fonts,
                &page_txt,
                card_rect.right() - 8.0,
                footer_y + 28.0,
                &TextStyle::new(13.5, Color::from_hex(0x78849C))
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::RightCenter),
            );
        }

        let bytes = encode_canvas(final_canvas, &self.output)?;
        self.total_bytes = self
            .total_bytes
            .checked_add(bytes.len())
            .ok_or_else(|| anyhow!("公告图片大小溢出"))?;
        ensure!(
            self.total_bytes <= MAX_PNG_BYTES,
            "公告图片合计超过 32 MiB 限制"
        );
        self.encoded.push(bytes);
        Ok(())
    }

    fn next(&mut self) -> Result<()> {
        self.flush()?;
        ensure!(
            self.page_count < MAX_PAGES,
            "公告详情超过 {MAX_PAGES} 页限制"
        );
        if !self.dry_run {
            self.canvas = Some(Self::new_page_canvas());
        }
        self.y = DETAIL_TOP_Y;
        Ok(())
    }

    fn gap(&mut self, amount: u32) -> Result<()> {
        self.y = self.y.saturating_add(amount).min(BOTTOM);
        Ok(())
    }

    fn image(&mut self, url: &str, images: &PreparedImages) -> Result<()> {
        let bytes = images
            .get(url)
            .ok_or_else(|| anyhow!("公告正文图片缺失，请稍后重试"))?;
        let (source_width, source_height) =
            dimensions(bytes).map_err(|_| anyhow!("公告正文图片解码失败或超过尺寸限制"))?;
        let width = source_width.min(CONTENT_WIDTH);
        let height =
            (u64::from(source_height) * u64::from(width)).div_ceil(u64::from(source_width)) as u32;
        let image = if self.canvas.is_some() {
            let source =
                decode(bytes).map_err(|_| anyhow!("公告正文图片解码失败或超过尺寸限制"))?;
            Some(if width == source_width {
                source.to_rgba8()
            } else {
                source
                    .resize_exact(width, height, imageops::FilterType::Triangle)
                    .to_rgba8()
            })
        } else {
            None
        };
        if height <= BOTTOM - DETAIL_TOP_Y && height > BOTTOM - self.y {
            self.next()?;
        }
        // 公告正文原图不做圆角/边框等视觉干预，是什么就按原样贴入正文
        let mut offset = 0;
        while offset < height {
            if self.y == BOTTOM {
                self.next()?;
            }
            let chunk = (height - offset).min(BOTTOM - self.y);
            if let (Some(image), Some(canvas)) = (&image, &mut self.canvas) {
                let strip = imageops::crop_imm(image, 0, offset, width, chunk).to_image();
                if let Ok(strip_img) = Image::from_rgba8(width, chunk, strip.into_raw()) {
                    canvas.paste(&strip_img, ((PAGE_WIDTH - width) / 2) as i32, self.y as i32);
                }
            }
            self.y += chunk;
            offset += chunk;
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Vec<Vec<u8>>> {
        self.flush()?;
        Ok(self.encoded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn detail(blocks: Vec<AnnouncementBlock>) -> AnnouncementDetail {
        AnnouncementDetail {
            post_id: "42".into(),
            title: "鸣潮更新公告".into(),
            published_at: None,
            blocks,
            cover_urls: Vec::new(),
        }
    }

    #[test]
    fn long_body_image_is_split_without_losing_or_reordering_pixel_rows() {
        let first = Rgba([13, 151, 73, 255]);
        let second = Rgba([197, 31, 47, 255]);
        let mut source = RgbaImage::from_pixel(16, 5000, first);
        for y in 2500..5000 {
            for x in 0..16 {
                source.put_pixel(x, y, second);
            }
        }
        let url = "https://example.test/image-without-extension";
        let images = HashMap::from([(url.to_owned(), Arc::from(encode_png(source).unwrap()))]);
        let output = render_detail(
            &detail(vec![AnnouncementBlock::Image { url: url.into() }]),
            &images,
        )
        .unwrap();
        assert_eq!(output.len(), 2);
        let mut colors = Vec::new();
        for page in output {
            let page = image::load_from_memory(&page).unwrap().to_rgba8();
            assert!(page.height() <= PAGE_HEIGHT);
            colors.extend((0..page.height()).filter_map(|y| {
                let pixel = *page.get_pixel(PAGE_WIDTH / 2, y);
                (pixel == first || pixel == second).then_some(pixel)
            }));
        }
        assert_eq!(colors.len(), 5000, "every source row remains visible");
        assert!(colors[..2500].iter().all(|pixel| *pixel == first));
        assert!(colors[2500..].iter().all(|pixel| *pixel == second));
    }

    #[test]
    fn gif_uses_first_frame_and_corrupt_or_overdimension_images_fail() {
        let first = RgbaImage::from_pixel(2, 2, Rgba([255, 0, 0, 255]));
        let second = RgbaImage::from_pixel(2, 2, Rgba([0, 0, 255, 255]));
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            encoder
                .encode_frame(image::Frame::new(first.clone()))
                .unwrap();
            encoder.encode_frame(image::Frame::new(second)).unwrap();
        }
        assert_eq!(decode(&bytes).unwrap().to_rgba8(), first);
        assert!(decode(b"not an image").is_err());
        for (width, height) in [(8193, 1), (1, 65537)] {
            let bytes =
                encode_png(RgbaImage::from_pixel(width, height, Rgba([0, 0, 0, 255]))).unwrap();
            assert!(decode(&bytes).is_err());
        }
    }

    #[test]
    fn extreme_thumbnail_ratios_do_not_expand_intermediate_dimensions() {
        for (width, height) in [(1, 65536), (8192, 1)] {
            let color = Rgba([37, 79, 121, 255]);
            let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(width, height, color));
            let thumbnail = thumbnail(image);
            assert_eq!(thumbnail.dimensions(), (96, 68));
            assert_eq!(*thumbnail.get_pixel(48, 34), color);
        }
    }

    #[tokio::test]
    async fn a_corrupt_cached_body_image_refreshes_only_its_own_url_once() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            time::{Duration, Instant},
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/body", listener.local_addr().unwrap());
        let good = encode_png(RgbaImage::from_pixel(4, 4, Rgba([1, 2, 3, 255]))).unwrap();
        let response = good.clone();
        let server = std::thread::spawn(move || {
            let start = Instant::now();
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(
                            start.elapsed() < Duration::from_secs(5),
                            "cached image was not refreshed"
                        );
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(error) => panic!("fixture accept failed: {error}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = Vec::new();
            while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                let mut buffer = [0; 1024];
                let count = socket.read(&mut buffer).unwrap();
                assert!(count > 0 && request.len() < 16384);
                request.extend_from_slice(&buffer[..count]);
            }
            assert!(request.starts_with(b"GET /body "));
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                response.len()
            )
            .unwrap();
            socket.write_all(&response).unwrap();
        });
        let root = std::env::temp_dir().join(format!("ww-ann-assets-{}", uuid::Uuid::new_v4()));
        let store = PluginAssets::new(&root, nuono_plugin::PluginHttpClient::new());
        let name = format!("announcements/{}.bin", hex_digest(url.as_bytes()));
        store
            .install(&name, b"cached non-image response")
            .await
            .unwrap();
        let pool = nuono_plugin::RenderPool::new(nuono_plugin::RenderLimits::default()).unwrap();
        let tasks = PluginTaskScope::with_render_pool("ann-refresh-test", Arc::new(pool));
        let result =
            prepare_images(Some(&store), &tasks, vec![url.clone(), url.clone()], true).await;
        server.join().unwrap();
        let images = result.unwrap();
        assert_eq!(&*images[&url], good.as_slice());
        assert!(
            prepare_images(Some(&store), &tasks, vec![url], true)
                .await
                .is_ok()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "手工预览：直连库街区公告接口渲染指定公告预览图（可通过 WW_PREVIEW_POST_ID 指定）"]
    fn render_announcement_previews_to_artifacts() {
        use crate::integrations::kuro::{KuroClient, PublicKuroTransport};
        let post_id =
            std::env::var("WW_PREVIEW_POST_ID").unwrap_or_else(|_| "1583555769122000896".into());
        let out_prefix = std::env::var("WW_PREVIEW_PREFIX").unwrap_or_else(|_| "6440".into());
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (detail, img_map) = rt.block_on(async {
            let http = nuono_plugin::PluginHttpClient::new();
            let kuro = KuroClient::new(
                PublicKuroTransport::from_host(&http, "https://api.kurobbs.com").unwrap(),
            );
            let detail = kuro.announcement_detail(&post_id).await.unwrap();
            let urls = detail_urls(&detail).unwrap();

            let client = reqwest::Client::builder()
                .user_agent("Mozilla/5.0")
                .timeout(std::time::Duration::from_secs(20))
                .build()
                .unwrap();
            let mut map: PreparedImages = HashMap::new();
            let unique: HashSet<String> = urls.into_iter().collect();
            for url in unique {
                if let Ok(resp) = client.get(&url).send().await
                    && resp.status().is_success()
                    && let Ok(bytes) = resp.bytes().await
                {
                    map.insert(url, Arc::from(bytes.as_ref()));
                }
            }
            (detail, map)
        });

        let pages =
            render_detail_with_output(&detail, &img_map, &ImageOutputSettings::default()).unwrap();
        for (idx, page) in pages.iter().enumerate() {
            let path = if pages.len() == 1 {
                format!(
                    "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f/wuwann_ann_{out_prefix}.png"
                )
            } else {
                format!(
                    "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f/wuwann_ann_{out_prefix}_p{}.png",
                    idx + 1
                )
            };
            std::fs::write(path, page).unwrap();
        }
    }
}
