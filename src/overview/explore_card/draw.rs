//! 索拉里斯探索图鉴画布绘制模块。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use anyhow::{Result, ensure};
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, SvgIcon, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use super::{
    ExploreAreaView, ExploreCardData, ExploreRegionView, ExploreSubItemView,
    MAX_VISIBLE_ITEMS_GLOBAL, MAX_VISIBLE_ITEMS_SINGLE, RegionTheme,
    projection::{mix_rgb, scale_rgb},
};
use crate::{
    graphics::encode_canvas,
    render::theme::{
        ElementPalette, NUM_FONT_FAMILY, draw_atmospheric_background, draw_glass_panel,
        draw_nuono_footer, draw_player_capsule_header, player_capsule_header_height,
        wuwann_font_book,
    },
};

/// 画布与版心尺寸（全插件竖版统一 1200px 宽画幅）。
pub(super) const CANVAS_WIDTH: u32 = 1200;
const MARGIN_X: f32 = 30.0;
const TOP_Y: f32 = 24.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

/// 顶部「索拉里斯全境星盘」卡片高度。
const HERO_H: f32 = 194.0;
/// 大区实景章节横幅高度。
const REGION_BANNER_H: f32 = 100.0;

/// 5 列风景邮票尺寸（`1140 = 218.4 * 5 + 12 * 4`）。
const STAMP_COLS: usize = 5;
const STAMP_GAP_X: f32 = 12.0;
const STAMP_GAP_Y: f32 = 12.0;
const STAMP_W: f32 = (CONTENT_W - STAMP_GAP_X * (STAMP_COLS as f32 - 1.0)) / STAMP_COLS as f32;
const STAMP_H: f32 = 80.0;

/// 全境总览底部引导条高度。
const GLOBAL_TIP_H: f32 = 42.0;

/// 探索中 3 列实景明信片尺寸（`1140 = 370 * 3 + 15 * 2` 精确整像素）。
const POSTCARD_COLS: usize = 3;
const POSTCARD_GAP_X: f32 = 15.0;
const POSTCARD_GAP_Y: f32 = 16.0;
const POSTCARD_W: f32 =
    (CONTENT_W - POSTCARD_GAP_X * (POSTCARD_COLS as f32 - 1.0)) / POSTCARD_COLS as f32;
const POSTCARD_PHOTO_H: f32 = 124.0;

/// 探索中卡片内双列子项图标胶囊尺寸（`370 - 20 - 8 = 171 * 2` 精确整像素）。
const ITEM_COLS: usize = 2;
const ITEM_PAD_X: f32 = 10.0;
const ITEM_PAD_TOP: f32 = 10.0;
const ITEM_PAD_BOTTOM: f32 = 10.0;
const ITEM_GAP_X: f32 = 8.0;
const ITEM_GAP_Y: f32 = 8.0;
const ITEM_PILL_H: f32 = 34.0;
const ITEM_PILL_W: f32 =
    (POSTCARD_W - ITEM_PAD_X * 2.0 - ITEM_GAP_X * (ITEM_COLS as f32 - 1.0)) / ITEM_COLS as f32;

/// 把官方实景图处理为「迷雾未启」的低饱和冷灰雾化质感（保留山海轮廓，拉开与已探索区域层次）。
fn desaturate_misty(image: &Image) -> Image {
    let (w, h) = (image.width(), image.height());
    let mut rgba = image.to_rgba8();
    for px in rgba.as_chunks_mut::<4>().0 {
        let r = f32::from(px[0]);
        let g = f32::from(px[1]);
        let b = f32::from(px[2]);
        let lum = 0.299 * r + 0.587 * g + 0.114 * b;
        let desat_r = r * 0.18 + lum * 0.82;
        let desat_g = g * 0.18 + lum * 0.82;
        let desat_b = b * 0.18 + lum * 0.82;
        px[0] = (desat_r * 0.54 + 28.0).clamp(0.0, 255.0) as u8;
        px[1] = (desat_g * 0.56 + 34.0).clamp(0.0, 255.0) as u8;
        px[2] = (desat_b * 0.62 + 44.0).clamp(0.0, 255.0) as u8;
    }
    Image::from_rgba8(w, h, rgba).unwrap_or_else(|_| image.clone())
}

/// 按探索度划分视觉色彩等级（高完成度烫金/暖橙，中段琉璃蓝青，低段石板灰）。
fn progress_accent(progress: f64) -> Color {
    if progress >= 99.95 {
        Color::from_hex(0x179468)
    } else if progress >= 85.0 {
        Color::from_hex(0xD4921A)
    } else if progress >= 60.0 {
        Color::from_hex(0x9054C8)
    } else if progress >= 30.0 {
        Color::from_hex(0x2D88C4)
    } else if progress > 0.05 {
        Color::from_hex(0x4C6B8A)
    } else {
        Color::from_hex(0x94A0B2)
    }
}

/// 暗底实景图上使用的明亮发光色阶（用于明信片头图圆环与底边进度条）。
fn progress_glow_on_dark(progress: f64) -> Color {
    if progress >= 99.95 {
        Color::from_hex(0xF5D276)
    } else if progress >= 85.0 {
        Color::from_hex(0xF5B942)
    } else if progress >= 60.0 {
        Color::from_hex(0xC895FF)
    } else if progress >= 30.0 {
        Color::from_hex(0x5BC4FF)
    } else if progress > 0.05 {
        Color::from_hex(0x8BB6E6)
    } else {
        Color::from_hex(0x98A5B8)
    }
}

fn format_percent(value: f64) -> String {
    let clamped = value.clamp(0.0, 100.0);
    if (clamped - clamped.round()).abs() < 0.05 {
        format!("{:.0}%", clamped.round())
    } else {
        format!("{clamped:.1}%")
    }
}

fn format_region_percent(value: f64) -> String {
    let clamped = value.clamp(0.0, 100.0);
    if clamped >= 99.995 {
        "100%".to_owned()
    } else if clamped <= 0.005 {
        "0%".to_owned()
    } else if (clamped - clamped.round()).abs() < 0.005 {
        format!("{:.0}%", clamped.round())
    } else {
        format!("{clamped:.2}%")
    }
}

/// 计算单张实景明信片卡片高度。
fn postcard_height(area: &ExploreAreaView, single_region_mode: bool) -> f32 {
    let max_items = if single_region_mode {
        MAX_VISIBLE_ITEMS_SINGLE
    } else {
        MAX_VISIBLE_ITEMS_GLOBAL
    };
    let visible = area.items.len().min(max_items);
    let overflow = area.items.len() > max_items;
    if visible == 0 {
        return POSTCARD_PHOTO_H + 40.0;
    }
    let rows = visible.div_ceil(ITEM_COLS);
    let grid_h = rows as f32 * ITEM_PILL_H + (rows.saturating_sub(1)) as f32 * ITEM_GAP_Y;
    let extra_h = if overflow { 22.0 } else { 0.0 };
    POSTCARD_PHOTO_H + ITEM_PAD_TOP + grid_h + extra_h + ITEM_PAD_BOTTOM
}

/// 计算单个大区区块总高度。
fn region_block_height(region: &ExploreRegionView, single_region_mode: bool) -> f32 {
    if !single_region_mode {
        // 全境总览模式：大区实景横幅 + 统一 5 列高清风景邮票墙（探索中 → 满探 → 迷雾）
        let total = region.total_area_count();
        let grid_h = if total == 0 {
            72.0
        } else {
            let rows = total.div_ceil(STAMP_COLS);
            rows as f32 * STAMP_H + (rows.saturating_sub(1)) as f32 * STAMP_GAP_Y
        };
        return REGION_BANNER_H + 14.0 + grid_h + 14.0;
    }

    let mut h = 0.0;
    let group_count = usize::from(!region.full_areas.is_empty())
        + usize::from(!region.partial_areas.is_empty())
        + usize::from(!region.zero_areas.is_empty());
    let show_group_headers = group_count > 1 || single_region_mode;

    if !region.partial_areas.is_empty() {
        if show_group_headers {
            h += 28.0;
        }
        let chunks: Vec<&[ExploreAreaView]> = region.partial_areas.chunks(POSTCARD_COLS).collect();
        for (idx, row) in chunks.iter().enumerate() {
            let row_h = row
                .iter()
                .map(|a| postcard_height(a, single_region_mode))
                .fold(0.0_f32, f32::max);
            h += row_h;
            if idx + 1 < chunks.len() {
                h += POSTCARD_GAP_Y;
            }
        }
        h += 18.0;
    }

    if !region.full_areas.is_empty() {
        if show_group_headers {
            h += 28.0;
        }
        let rows = region.full_areas.len().div_ceil(STAMP_COLS);
        h += rows as f32 * STAMP_H + (rows.saturating_sub(1)) as f32 * STAMP_GAP_Y + 18.0;
    }

    if !region.zero_areas.is_empty() {
        if show_group_headers {
            h += 28.0;
        }
        let rows = region.zero_areas.len().div_ceil(STAMP_COLS);
        h += rows as f32 * STAMP_H + (rows.saturating_sub(1)) as f32 * STAMP_GAP_Y + 18.0;
    }

    if region.total_area_count() == 0 {
        h += 72.0;
    }

    h
}

/// 渲染探索图鉴画布并返回 `RgbaImage`。
#[cfg(test)]
pub(crate) fn render_explore_card_rgba(data: &ExploreCardData) -> Result<RgbaImage> {
    let canvas = render_explore_card_canvas(data)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("探索图鉴画布转换失败"))
}

fn render_explore_card_canvas(data: &ExploreCardData) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(5);

    let header_h = player_capsule_header_height(CONTENT_W);
    let mut body_h = HERO_H + 22.0;
    if data.regions.is_empty() {
        body_h += 150.0;
    } else {
        for (idx, region) in data.regions.iter().enumerate() {
            body_h += region_block_height(region, data.single_region_mode);
            if idx + 1 < data.regions.len() {
                body_h += 12.0;
            }
        }
        if !data.single_region_mode {
            body_h += GLOBAL_TIP_H + 10.0;
        }
    }
    let footer_h = 64.0;
    let total_h = (TOP_Y + header_h + body_h + footer_h).ceil() as u32;
    ensure!(total_h <= 24_000, "探索图鉴画布高度超过安全限制");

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

    draw_hero_atlas_dashboard(&mut canvas, fonts, &palette, data, y);
    y += HERO_H + 22.0;

    if data.regions.is_empty() {
        draw_empty_explore_notice(&mut canvas, fonts, &palette, y, data.open_flag);
        y += 150.0;
    } else {
        for (idx, region) in data.regions.iter().enumerate() {
            let block_h = region_block_height(region, data.single_region_mode);
            draw_region_block(
                &mut canvas,
                fonts,
                &palette,
                region,
                y,
                data.single_region_mode,
            );
            y += block_h;
            if idx + 1 < data.regions.len() {
                y += 12.0;
            }
        }
        if !data.single_region_mode {
            draw_global_deep_dive_tip(&mut canvas, fonts, data, y);
            y += GLOBAL_TIP_H + 10.0;
        }
    }

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, y + 4.0, CONTENT_W);

    Ok(canvas)
}

/// 渲染探索图鉴并按宿主配置编码输出字节。
pub(crate) fn render_explore_card_with_output(
    data: &ExploreCardData,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_explore_card_canvas(data)?;
    encode_canvas(canvas, output)
}

/// 顶部「索拉里斯全境星盘」总览面板（左侧全境仪表 + 右侧五大区官徽进度环矩阵）。
fn draw_hero_atlas_dashboard(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    data: &ExploreCardData,
    y: f32,
) {
    let card = Rect::new(MARGIN_X, y, CONTENT_W, HERO_H);
    draw_glass_panel(canvas, card, 22.0, palette, true);

    // 顶部细微流光金线
    let sheen = LinearGradient::horizontal(
        card.x + 28.0,
        card.right() - 28.0,
        Color::rgba(214, 174, 88, 0),
        Color::rgba(214, 174, 88, 0),
    )
    .stop(0.25, Color::rgba(214, 174, 88, 130))
    .stop(0.50, Color::rgba(232, 198, 118, 210))
    .stop(0.75, Color::rgba(214, 174, 88, 130));
    canvas.fill_linear_gradient(
        Rect::new(card.x + 28.0, card.y + 1.0, card.width - 56.0, 2.5),
        Radius::uniform(1.5),
        &sheen,
    );

    let total_areas: usize = data
        .regions
        .iter()
        .map(ExploreRegionView::total_area_count)
        .sum();
    let full_count: usize = data.regions.iter().map(|r| r.full_areas.len()).sum();
    let partial_count: usize = data.regions.iter().map(|r| r.partial_areas.len()).sum();
    let zero_count: usize = data.regions.iter().map(|r| r.zero_areas.len()).sum();
    let avg_progress = if data.regions.is_empty() {
        0.0
    } else {
        data.regions.iter().map(|r| r.progress).sum::<f64>() / data.regions.len() as f64
    };

    // === 左侧核心概览区 ===
    let left_x = card.x + 20.0;
    let title_cy = card.y + 36.0;
    let compass_opt = data.regions.iter().find_map(|r| r.compass.as_ref());
    if let Some(compass) = compass_opt
        && let Ok(resized) = compass.resize_fit(26, 26, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(&resized, left_x as i32, (title_cy - 13.0) as i32);
    } else {
        draw_fallback_compass(
            canvas,
            left_x + 13.0,
            title_cy,
            12.0,
            Color::from_hex(0xB98727),
        );
    }

    let heading = if data.single_region_mode {
        format!(
            "{}探索图鉴",
            data.regions
                .first()
                .map(|r| r.name.as_str())
                .unwrap_or("区域")
        )
    } else {
        "索拉里斯探索图鉴".to_owned()
    };
    let heading_style = TextStyle::new(21.5, Color::from_hex(0x1B2230))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, &heading, left_x + 33.0, title_cy, &heading_style);

    let mode_tag = if data.is_visitor {
        "公开视角".to_owned()
    } else if data.single_region_mode {
        format!("单区 · 共 {total_areas} 区")
    } else {
        format!("全境 {} 洲 · {} 区", data.regions.len(), total_areas)
    };
    let tag_style = TextStyle::new(11.0, Color::from_hex(0x8E6418))
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::Center);
    let tag_w = (fonts.measure_fast(&mode_tag, &tag_style).width + 16.0).max(68.0);
    let heading_w = fonts.measure_fast(&heading, &heading_style).width;
    let tag_x = (left_x + 33.0 + heading_w + 8.0).min(card.x + 346.0 - tag_w);
    if tag_x + tag_w <= card.x + 350.0 {
        let tag_rect = Rect::new(tag_x, title_cy - 11.0, tag_w, 22.0);
        canvas.fill_rounded_rect(
            tag_rect,
            Radius::uniform(11.0),
            Color::rgba(216, 174, 86, 36),
        );
        canvas.stroke_rounded_rect(
            tag_rect,
            Radius::uniform(11.0),
            Stroke::new(1.0, Color::rgba(202, 158, 68, 96)),
        );
        canvas.draw_text_fast(
            fonts,
            &mode_tag,
            tag_rect.x + tag_rect.width * 0.5,
            title_cy,
            &tag_style,
        );
    }

    // 左侧下半：综合进度圆环 + 3 枚精悍统计小卡
    let dial_cx = left_x + 48.0;
    let dial_cy = card.y + 122.0;
    let dial_r = 40.0;
    canvas.fill_circle(
        dial_cx,
        dial_cy,
        dial_r + 4.0,
        Color::rgba(248, 244, 234, 210),
    );
    canvas.stroke_circle(
        dial_cx,
        dial_cy,
        dial_r,
        Stroke::new(7.0, Color::rgba(218, 210, 194, 150)),
    );
    let dial_color = if avg_progress >= 99.95 {
        Color::from_hex(0x169065)
    } else {
        Color::from_hex(0xC99022)
    };
    canvas.stroke_ring(
        dial_cx,
        dial_cy,
        dial_r,
        7.0,
        avg_progress as f32,
        dial_color,
    );
    canvas.draw_text_fast(
        fonts,
        &format!("{avg_progress:.1}%"),
        dial_cx,
        dial_cy - 6.0,
        &TextStyle::new(20.0, Color::from_hex(0x1E2534))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        "综合进度",
        dial_cx,
        dial_cy + 15.0,
        &TextStyle::new(10.0, Color::from_hex(0x747E90))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );

    let stat_x0 = left_x + 104.0;
    let stat_w = 70.0;
    let stat_gap = 6.0;
    let stat_y = card.y + 80.0;
    let stat_h = 84.0;
    let stats = [
        (
            full_count.to_string(),
            "满探毕业",
            Color::from_hex(0x137A55),
            Color::rgba(232, 248, 240, 220),
            Color::rgba(114, 200, 162, 120),
        ),
        (
            partial_count.to_string(),
            "探索中",
            Color::from_hex(0xB87310),
            Color::rgba(255, 248, 232, 230),
            Color::rgba(226, 182, 92, 125),
        ),
        (
            zero_count.to_string(),
            "迷雾未启",
            Color::from_hex(0x647185),
            Color::rgba(241, 244, 248, 225),
            Color::rgba(182, 192, 208, 120),
        ),
    ];
    for (idx, (val, label, fg, bg, border)) in stats.iter().enumerate() {
        let sx = stat_x0 + idx as f32 * (stat_w + stat_gap);
        let rect = Rect::new(sx, stat_y, stat_w, stat_h);
        canvas.fill_rounded_rect(rect, Radius::uniform(12.0), *bg);
        canvas.stroke_rounded_rect(rect, Radius::uniform(12.0), Stroke::new(1.0, *border));
        canvas.draw_text_fast(
            fonts,
            val,
            rect.x + rect.width * 0.5,
            rect.y + 32.0,
            &TextStyle::new(27.0, *fg)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
        canvas.draw_text_fast(
            fonts,
            label,
            rect.x + rect.width * 0.5,
            rect.y + 63.0,
            &TextStyle::new(11.5, Color::from_hex(0x5B6474))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
    }

    // 中部垂直金丝分隔线
    let div_x = card.x + 356.0;
    canvas.stroke_line(
        Point::new(div_x, card.y + 22.0),
        Point::new(div_x, card.bottom() - 22.0),
        Stroke::new(1.0, Color::rgba(210, 196, 166, 125)),
    );

    // === 右侧大区官徽仪表带 ===
    let matrix_x = card.x + 370.0;
    let matrix_w = card.width - 388.0;
    let matrix_y = card.y + 18.0;
    let matrix_h = card.height - 36.0;

    if data.regions.is_empty() {
        canvas.draw_text_fast(
            fonts,
            "暂无大区探索数据",
            matrix_x + matrix_w * 0.5,
            matrix_y + matrix_h * 0.5,
            &TextStyle::new(16.0, Color::from_hex(0x8891A0)).anchor(TextAnchor::Center),
        );
        return;
    }

    if data.single_region_mode && data.regions.len() == 1 {
        draw_single_region_hero_spotlight(
            canvas,
            fonts,
            &data.regions[0],
            Rect::new(matrix_x, matrix_y, matrix_w, matrix_h),
        );
        return;
    }

    let count = data.regions.len();
    let gap = 8.0;
    let tile_w = (matrix_w - gap * (count.saturating_sub(1)) as f32) / count as f32;
    for (idx, region) in data.regions.iter().enumerate() {
        let tx = matrix_x + idx as f32 * (tile_w + gap);
        draw_country_dial_tile(
            canvas,
            fonts,
            region,
            Rect::new(tx, matrix_y, tile_w, matrix_h),
        );
    }
}

/// 顶部右侧单枚大区仪表小卡（官方菱形纹章 + 官方主色环形进度圈 + 百分比）。
fn draw_country_dial_tile(
    canvas: &mut Canvas,
    fonts: &FontBook,
    region: &ExploreRegionView,
    rect: Rect,
) {
    let tint_bg = mix_rgb(Color::from_hex(0xFFFFFF), region.theme.light, 0.22);
    let border = region.theme.bg.with_opacity(0.32);
    canvas.fill_rounded_rect(rect, Radius::uniform(15.0), tint_bg);
    canvas.stroke_rounded_rect(rect, Radius::uniform(15.0), Stroke::new(1.1, border));

    // 顶部大区主题色光带
    let top_bar = LinearGradient::horizontal(
        rect.x + 18.0,
        rect.right() - 18.0,
        region.theme.dark,
        region.theme.progress,
    );
    canvas.fill_linear_gradient(
        Rect::new(rect.x + 18.0, rect.y + 1.0, rect.width - 36.0, 3.5),
        Radius::uniform(2.0),
        &top_bar,
    );

    // 左上角轻盈主线编号标（如 #1、#2…，让用户一眼对应 `ww探索 1`）
    let idx_pill = Rect::new(rect.x + 8.0, rect.y + 10.0, 26.0, 18.0);
    canvas.fill_rounded_rect(
        idx_pill,
        Radius::uniform(9.0),
        region.theme.dark.with_opacity(0.14),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("#{}", region.index),
        idx_pill.x + idx_pill.width * 0.5,
        idx_pill.y + idx_pill.height * 0.5,
        &TextStyle::new(11.0, scale_rgb(region.theme.dark, 0.92))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );

    let cx = rect.x + rect.width * 0.5;
    let cy = rect.y + 52.0;
    let outer_r = 32.0;
    let inner_r = 25.0;

    canvas.stroke_circle(
        cx,
        cy,
        outer_r,
        Stroke::new(4.8, region.theme.bg.with_opacity(0.18)),
    );
    let ring_color = if region.progress >= 99.95 {
        Color::from_hex(0xD59B22)
    } else if region.progress <= 0.05 {
        Color::from_hex(0xA4AEBE)
    } else {
        region.theme.progress
    };
    canvas.stroke_ring(cx, cy, outer_r, 5.0, region.progress as f32, ring_color);

    let disc_color = if region.progress <= 0.05 {
        scale_rgb(region.theme.dark, 0.72)
    } else {
        scale_rgb(region.theme.dark, 0.88)
    };
    canvas.fill_circle(cx, cy, inner_r, disc_color);
    canvas.stroke_circle(
        cx,
        cy,
        inner_r,
        Stroke::new(1.0, Color::rgba(255, 255, 255, 85)),
    );

    if let Some(crest) = &region.crest
        && let Ok(resized) = crest.resize_fit(38, 38, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(
            &resized,
            (cx - resized.width() as f32 * 0.5).round() as i32,
            (cy - resized.height() as f32 * 0.5).round() as i32,
        );
    } else {
        draw_fallback_compass(canvas, cx, cy, 14.0, Color::WHITE);
    }

    if region.progress >= 99.95 {
        let bx = cx + 22.0;
        let by = cy - 22.0;
        canvas.fill_circle(bx, by, 9.5, Color::from_hex(0xE6B038));
        canvas.stroke_circle(bx, by, 9.5, Stroke::new(1.5, Color::WHITE));
        // 使用矢量折线绘制清晰白色对勾，不依赖字体字符集
        canvas.stroke_polyline(
            &[
                Point::new(bx - 4.0, by + 0.2),
                Point::new(bx - 1.2, by + 3.1),
                Point::new(bx + 4.4, by - 3.0),
            ],
            Stroke::new(2.0, Color::WHITE),
        );
    }

    canvas.draw_text_fast(
        fonts,
        &region.name,
        cx,
        rect.y + 101.0,
        &TextStyle::new(15.5, Color::from_hex(0x1D2432))
            .weight(FontWeight::Bold)
            .max_width(rect.width - 14.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 })
            .anchor(TextAnchor::Center),
    );

    let pct_color = if region.progress >= 99.95 {
        Color::from_hex(0xB97E12)
    } else if region.progress <= 0.05 {
        Color::from_hex(0x8B95A6)
    } else {
        scale_rgb(region.theme.dark, 0.92)
    };
    canvas.draw_text_fast(
        fonts,
        &format_region_percent(region.progress),
        cx,
        rect.y + 125.0,
        &TextStyle::new(19.0, pct_color)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );

    let ratio_text = if region.progress >= 99.95 {
        format!("{} 区全境踏破", region.total_area_count())
    } else if region.zero_areas.len() == region.total_area_count() {
        format!("0/{} 未开荒", region.total_area_count())
    } else {
        format!(
            "满 {}/{} 区",
            region.full_areas.len(),
            region.total_area_count()
        )
    };
    canvas.draw_text_fast(
        fonts,
        &ratio_text,
        cx,
        rect.y + 145.0,
        &TextStyle::new(11.0, Color::from_hex(0x747E90))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
}

/// 单区精查模式下，右侧大块展示该大区实景聚焦卡片（融合进度条与全境踏破印章，避免下方重复横幅）。
fn draw_single_region_hero_spotlight(
    canvas: &mut Canvas,
    fonts: &FontBook,
    region: &ExploreRegionView,
    rect: Rect,
) {
    let w = rect.width.round() as u32;
    let h = rect.height.round() as u32;
    let Ok(mut tile) = Canvas::transparent(w, h) else {
        return;
    };
    let dark_base = scale_rgb(region.theme.dark, 0.52);
    tile.fill_rect(Rect::new(0.0, 0.0, w as f32, h as f32), dark_base);
    if let Some(photo) = &region.banner_photo
        && let Ok(fitted) = photo.resize_fit(w, h, FitMode::Cover, ResizeFilter::Lanczos3)
    {
        tile.paste(&fitted, 0, 0);
        let mask = LinearGradient::horizontal(
            0.0,
            w as f32,
            dark_base.with_opacity(0.94),
            Color::rgba(12, 16, 26, 178),
        )
        .stop(0.32, dark_base.with_opacity(0.76))
        .stop(0.62, Color::rgba(12, 16, 26, 68));
        tile.fill_linear_gradient(Rect::new(0.0, 0.0, w as f32, h as f32), Radius::ZERO, &mask);
    }
    if let Some(crest) = &region.crest
        && let Ok(resized) = crest.resize_fit(90, 90, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        tile.paste(&resized, 24, (h as i32 - resized.height() as i32) / 2);
    }
    tile.draw_text_fast(
        fonts,
        &format!("{} · 单区深度图鉴", region.name),
        126.0,
        44.0,
        &TextStyle::new(24.0, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    tile.draw_text_fast(
        fonts,
        "已展开全部区域明细（含已满 100% 子项）",
        126.0,
        76.0,
        &TextStyle::new(13.0, Color::rgba(236, 242, 250, 226))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );
    let track = Rect::new(126.0, 112.0, w as f32 - 306.0, 8.0);
    tile.fill_rounded_rect(track, Radius::uniform(4.0), Color::rgba(255, 255, 255, 48));
    let ratio = (region.progress / 100.0).clamp(0.0, 1.0) as f32;
    if ratio > 0.001 {
        let fill_w = (track.width * ratio).max(8.0);
        let fill_grad = LinearGradient::horizontal(
            track.x,
            track.x + fill_w,
            region.theme.progress,
            region.theme.light,
        );
        tile.fill_linear_gradient(
            Rect::new(track.x, track.y, fill_w, track.height),
            Radius::uniform(4.0),
            &fill_grad,
        );
    }
    tile.draw_text_fast(
        fonts,
        &format_region_percent(region.progress),
        w as f32 - 28.0,
        h as f32 * 0.5 - 8.0,
        &TextStyle::new(38.0, Color::from_hex(0xF8DC8A))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter),
    );
    tile.draw_text_fast(
        fonts,
        "大区探索度",
        w as f32 - 28.0,
        h as f32 * 0.5 + 24.0,
        &TextStyle::new(12.5, Color::rgba(228, 234, 244, 215))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::RightCenter),
    );

    tile.round_corners(Radius::uniform(16.0));
    canvas.paste(
        &tile.into_image(),
        rect.x.round() as i32,
        rect.y.round() as i32,
    );
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(16.0),
        Stroke::new(1.2, region.theme.light.with_opacity(0.55)),
    );
}

/// 空探索提示卡。
fn draw_empty_explore_notice(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    y: f32,
    open_flag: Option<bool>,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, 132.0);
    draw_glass_panel(canvas, rect, 20.0, palette, false);
    let msg = if open_flag == Some(false) {
        "该账号尚未在库街区开启探索度公开展示"
    } else {
        "当前接口未返回任何大区探索数据"
    };
    canvas.draw_text_fast(
        fonts,
        msg,
        rect.x + rect.width * 0.5,
        rect.y + 66.0,
        &TextStyle::new(18.0, Color::from_hex(0x6E7888))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
}

/// 绘制单个大区完整章节：
/// - 全境总览模式：大区实景横幅 + 全员 5 列高清风景邮票墙（探索中 → 满探 → 迷雾未启）
/// - 单区精查模式：3 列实景明信片进度卡（含官方子项发光图标）+ 5 列满探/迷雾风景邮票墙
fn draw_region_block(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    region: &ExploreRegionView,
    start_y: f32,
    single_region_mode: bool,
) {
    let mut y = start_y;
    if !single_region_mode {
        draw_region_banner(canvas, fonts, region, y);
        y += REGION_BANNER_H + 14.0;

        // 依次汇集：探索中（由高到低）→ 满探 100% → 迷雾未启 0%，一墙览尽该大区全貌
        let all_stamps = region
            .partial_areas
            .iter()
            .map(|a| (a, StampStyle::InProgress))
            .chain(region.full_areas.iter().map(|a| (a, StampStyle::Completed)))
            .chain(
                region
                    .zero_areas
                    .iter()
                    .map(|a| (a, StampStyle::Unexplored)),
            );
        for (idx, (area, style)) in all_stamps.enumerate() {
            let col = idx % STAMP_COLS;
            let row = idx / STAMP_COLS;
            let x = MARGIN_X + col as f32 * (STAMP_W + STAMP_GAP_X);
            let sy = y + row as f32 * (STAMP_H + STAMP_GAP_Y);
            draw_scenic_stamp(
                canvas,
                fonts,
                area,
                region.theme,
                Rect::new(x, sy, STAMP_W, STAMP_H),
                style,
            );
        }
        return;
    }

    let group_count = usize::from(!region.full_areas.is_empty())
        + usize::from(!region.partial_areas.is_empty())
        + usize::from(!region.zero_areas.is_empty());
    let show_group_headers = group_count > 1 || single_region_mode;

    if !region.partial_areas.is_empty() {
        if show_group_headers {
            draw_group_micro_header(
                canvas,
                fonts,
                y,
                &format!("探索中 · {} 区域", region.partial_areas.len()),
                "按完成度由高到低排列，优先收尾",
                Color::from_hex(0xC98816),
            );
            y += 28.0;
        }
        let chunks: Vec<&[ExploreAreaView]> = region.partial_areas.chunks(POSTCARD_COLS).collect();
        for (row_idx, row) in chunks.iter().enumerate() {
            let row_h = row
                .iter()
                .map(|a| postcard_height(a, single_region_mode))
                .fold(0.0_f32, f32::max);
            for (col, area) in row.iter().enumerate() {
                let x = MARGIN_X + col as f32 * (POSTCARD_W + POSTCARD_GAP_X);
                draw_scenic_postcard(
                    canvas,
                    fonts,
                    palette,
                    area,
                    region.theme,
                    Rect::new(x, y, POSTCARD_W, row_h),
                    single_region_mode,
                );
            }
            y += row_h;
            if row_idx + 1 < chunks.len() {
                y += POSTCARD_GAP_Y;
            }
        }
        y += 18.0;
    }

    if !region.full_areas.is_empty() {
        if show_group_headers {
            draw_group_micro_header(
                canvas,
                fonts,
                y,
                &format!("已满探索 · {} 区域", region.full_areas.len()),
                "100% 全收集达标",
                Color::from_hex(0x189265),
            );
            y += 28.0;
        }
        for (idx, area) in region.full_areas.iter().enumerate() {
            let col = idx % STAMP_COLS;
            let row = idx / STAMP_COLS;
            let x = MARGIN_X + col as f32 * (STAMP_W + STAMP_GAP_X);
            let sy = y + row as f32 * (STAMP_H + STAMP_GAP_Y);
            draw_scenic_stamp(
                canvas,
                fonts,
                area,
                region.theme,
                Rect::new(x, sy, STAMP_W, STAMP_H),
                StampStyle::Completed,
            );
        }
        let rows = region.full_areas.len().div_ceil(STAMP_COLS);
        y += rows as f32 * STAMP_H + (rows.saturating_sub(1)) as f32 * STAMP_GAP_Y + 18.0;
    }

    if !region.zero_areas.is_empty() {
        if show_group_headers {
            draw_group_micro_header(
                canvas,
                fonts,
                y,
                &format!("迷雾未启 · {} 区域", region.zero_areas.len()),
                "尚未踏足探索",
                Color::from_hex(0x7B879B),
            );
            y += 28.0;
        }
        for (idx, area) in region.zero_areas.iter().enumerate() {
            let col = idx % STAMP_COLS;
            let row = idx / STAMP_COLS;
            let x = MARGIN_X + col as f32 * (STAMP_W + STAMP_GAP_X);
            let sy = y + row as f32 * (STAMP_H + STAMP_GAP_Y);
            draw_scenic_stamp(
                canvas,
                fonts,
                area,
                region.theme,
                Rect::new(x, sy, STAMP_W, STAMP_H),
                StampStyle::Unexplored,
            );
        }
    }
}

/// 大区章节内的分组微标题行（菱形色标 + 分组名 + 说明 + 右侧细横线）。
fn draw_group_micro_header(
    canvas: &mut Canvas,
    fonts: &FontBook,
    y: f32,
    title: &str,
    hint: &str,
    dot_color: Color,
) {
    let cy = y + 10.0;
    let d = 4.5;
    let cx = MARGIN_X + 7.0;
    canvas.fill_polygon(
        &[
            Point::new(cx, cy - d),
            Point::new(cx + d, cy),
            Point::new(cx, cy + d),
            Point::new(cx - d, cy),
        ],
        dot_color,
    );
    let title_style = TextStyle::new(14.0, Color::from_hex(0x2A3242))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, title, MARGIN_X + 18.0, cy, &title_style);
    let title_w = fonts.measure_fast(title, &title_style).width;

    let hint_style = TextStyle::new(12.0, Color::from_hex(0x848E9F))
        .weight(FontWeight::Regular)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, hint, MARGIN_X + 28.0 + title_w, cy, &hint_style);
    let hint_w = fonts.measure_fast(hint, &hint_style).width;
    let line_x0 = MARGIN_X + 40.0 + title_w + hint_w;
    let line_x1 = MARGIN_X + CONTENT_W;
    if line_x0 + 24.0 < line_x1 {
        canvas.stroke_line(
            Point::new(line_x0, cy),
            Point::new(line_x1, cy),
            Stroke::new(1.0, Color::rgba(204, 194, 174, 105)),
        );
    }
}

/// 大区实景章节横幅（官方深色调 + 右侧代表风景图羽化融合 + 菱形官徽 + 悬浮读数舱）。
fn draw_region_banner(canvas: &mut Canvas, fonts: &FontBook, region: &ExploreRegionView, y: f32) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, REGION_BANNER_H);
    let w = CONTENT_W as u32;
    let h = REGION_BANNER_H as u32;

    canvas.fill_rounded_rect(
        Rect::new(rect.x, rect.y + 4.0, rect.width, rect.height),
        Radius::uniform(19.0),
        Color::rgba(32, 26, 18, 22),
    );

    let Ok(mut banner) = Canvas::transparent(w, h) else {
        return;
    };

    let dark_base = scale_rgb(region.theme.dark, 0.54);
    let warm_mid = scale_rgb(region.theme.dark, 0.66);
    let base_grad =
        LinearGradient::horizontal(0.0, w as f32, dark_base, scale_rgb(region.theme.dark, 0.44))
            .stop(0.36, warm_mid);
    banner.fill_linear_gradient(
        Rect::new(0.0, 0.0, w as f32, h as f32),
        Radius::ZERO,
        &base_grad,
    );

    // 右侧铺入该大区代表性官方实景风景图，并用与左侧完全一致的 `warm_mid` 平滑羽化消除接缝
    if let Some(photo) = &region.banner_photo {
        let vista_w = 740u32;
        if let Ok(fitted) = photo.resize_fit(vista_w, h, FitMode::Cover, ResizeFilter::Lanczos3) {
            let vx = (w - vista_w) as i32;
            banner.paste(&fitted, vx, 0);

            let feather = LinearGradient::horizontal(
                vx as f32,
                w as f32,
                warm_mid,
                Color::rgba(10, 14, 22, 186),
            )
            .stop(0.06, warm_mid.with_opacity(0.98))
            .stop(0.24, warm_mid.with_opacity(0.42))
            .stop(0.46, Color::rgba(12, 16, 24, 24))
            .stop(0.72, Color::rgba(12, 16, 24, 128));
            banner.fill_linear_gradient(
                Rect::new(vx as f32, 0.0, vista_w as f32, h as f32),
                Radius::ZERO,
                &feather,
            );
        }
    }

    for i in 0..4 {
        let ox = 280.0 + i as f32 * 54.0;
        banner.stroke_line(
            Point::new(ox, 0.0),
            Point::new(ox - 48.0, h as f32),
            Stroke::new(1.0, Color::rgba(255, 255, 255, 22)),
        );
    }

    if let Some(crest) = &region.crest
        && let Ok(resized) = crest.resize_fit(80, 80, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let cx = 22 + (80 - resized.width() as i32) / 2;
        let cy = (h as i32 - resized.height() as i32) / 2;
        banner.paste(&resized, cx, cy);
    } else {
        draw_fallback_compass(&mut banner, 62.0, h as f32 * 0.5, 28.0, Color::WHITE);
    }

    // 左侧大区名 + 快捷编号徽章（如 `#1`）
    let badge_text = format!("#{}", region.index);
    let badge_rect = Rect::new(116.0, 24.0, 38.0, 28.0);
    banner.fill_rounded_rect(
        badge_rect,
        Radius::uniform(8.0),
        Color::rgba(255, 255, 255, 36),
    );
    banner.stroke_rounded_rect(
        badge_rect,
        Radius::uniform(8.0),
        Stroke::new(1.0, Color::rgba(255, 255, 255, 92)),
    );
    banner.draw_text_fast(
        fonts,
        &badge_text,
        badge_rect.x + badge_rect.width * 0.5,
        badge_rect.y + badge_rect.height * 0.5,
        &TextStyle::new(16.0, Color::from_hex(0xFCE59C))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );

    let name_style = TextStyle::new(31.0, Color::WHITE)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    banner.draw_text_fast(fonts, &region.name, 164.0, 38.0, &name_style);

    let mut parts = vec![format!("共 {} 区域", region.total_area_count())];
    if !region.full_areas.is_empty() {
        parts.push(format!("满探 {}", region.full_areas.len()));
    }
    if !region.partial_areas.is_empty() {
        parts.push(format!("探索中 {}", region.partial_areas.len()));
    }
    if !region.zero_areas.is_empty() {
        parts.push(format!("未启 {}", region.zero_areas.len()));
    }
    let meta = parts.join(" · ");
    let meta_style = TextStyle::new(13.0, Color::rgba(244, 247, 252, 238))
        .weight(FontWeight::Medium)
        .anchor(TextAnchor::LeftCenter);
    let meta_w = fonts.measure_fast(&meta, &meta_style).width + 24.0;
    let meta_rect = Rect::new(116.0, 64.0, meta_w, 26.0);
    banner.fill_rounded_rect(
        meta_rect,
        Radius::uniform(13.0),
        Color::rgba(14, 18, 28, 108),
    );
    banner.stroke_rounded_rect(
        meta_rect,
        Radius::uniform(13.0),
        Stroke::new(1.0, Color::rgba(255, 255, 255, 58)),
    );
    banner.draw_text_fast(fonts, &meta, 128.0, 77.0, &meta_style);

    // 右侧悬浮暗玻璃读数舱
    let pod_w = 286.0;
    let pod_h = 74.0;
    let pod = Rect::new(
        w as f32 - pod_w - 18.0,
        (h as f32 - pod_h) * 0.5,
        pod_w,
        pod_h,
    );
    banner.fill_rounded_rect(pod, Radius::uniform(14.0), Color::rgba(11, 15, 24, 178));
    banner.stroke_rounded_rect(
        pod,
        Radius::uniform(14.0),
        Stroke::new(
            1.1,
            if region.progress >= 99.95 {
                Color::rgba(244, 208, 118, 180)
            } else {
                Color::rgba(255, 255, 255, 62)
            },
        ),
    );

    if region.progress >= 99.95 {
        let seal = Rect::new(pod.x + 14.0, pod.y + 15.0, 92.0, 24.0);
        let seal_grad = LinearGradient::horizontal(
            seal.x,
            seal.right(),
            Color::from_hex(0xF6D986),
            Color::from_hex(0xD49D30),
        );
        banner.fill_linear_gradient(seal, Radius::uniform(12.0), &seal_grad);
        banner.draw_text_fast(
            fonts,
            "★ 全境踏破",
            seal.x + seal.width * 0.5,
            seal.y + seal.height * 0.5,
            &TextStyle::new(12.0, Color::from_hex(0x2B1D06))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    } else if region.progress <= 0.05 {
        banner.draw_text_fast(
            fonts,
            "尚未开荒",
            pod.x + 16.0,
            pod.y + 27.0,
            &TextStyle::new(13.0, Color::rgba(205, 214, 228, 215))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );
    } else {
        banner.draw_text_fast(
            fonts,
            "大区探索度",
            pod.x + 16.0,
            pod.y + 27.0,
            &TextStyle::new(13.0, Color::rgba(222, 230, 242, 220))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );
    }

    let pct_color = if region.progress >= 99.95 {
        Color::from_hex(0xF8DA88)
    } else {
        Color::WHITE
    };
    banner.draw_text_fast(
        fonts,
        &format_region_percent(region.progress),
        pod.right() - 16.0,
        pod.y + 27.0,
        &TextStyle::new(31.0, pct_color)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter),
    );

    let track = Rect::new(pod.x + 14.0, pod.bottom() - 19.0, pod.width - 28.0, 7.0);
    banner.fill_rounded_rect(track, Radius::uniform(3.5), Color::rgba(255, 255, 255, 42));
    let ratio = (region.progress / 100.0).clamp(0.0, 1.0) as f32;
    if ratio > 0.001 {
        let fill_w = (track.width * ratio).max(8.0);
        let fill_start = if region.progress >= 99.95 {
            Color::from_hex(0xD59D2C)
        } else {
            region.theme.progress
        };
        let fill_end = if region.progress >= 99.95 {
            Color::from_hex(0xFCE59C)
        } else {
            region.theme.light
        };
        let fill_grad = LinearGradient::horizontal(track.x, track.x + fill_w, fill_start, fill_end);
        banner.fill_linear_gradient(
            Rect::new(track.x, track.y, fill_w, track.height),
            Radius::uniform(3.5),
            &fill_grad,
        );
    }

    banner.round_corners(Radius::uniform(18.0));
    canvas.paste(
        &banner.into_image(),
        rect.x.round() as i32,
        rect.y.round() as i32,
    );
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(18.0),
        Stroke::new(1.2, region.theme.light.with_opacity(0.45)),
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StampStyle {
    InProgress,
    Completed,
    Unexplored,
}

/// 绘制全境总览底部的单区精查引导条（按当前动态顺位编号生成）。
fn draw_global_deep_dive_tip(
    canvas: &mut Canvas,
    fonts: &FontBook,
    data: &ExploreCardData,
    y: f32,
) {
    let examples: Vec<String> = data
        .regions
        .iter()
        .take(6)
        .map(|r| format!("#{} {}", r.index, r.name))
        .collect();
    let max_idx = data.regions.len().max(1);
    let text = if examples.is_empty() {
        "提示：发送  ww探索 <编号或大区名>  可展开对应大区逐项收集明细".to_owned()
    } else {
        format!(
            "提示：发送  ww探索 1~{max_idx} 或大区名（{}）可展开对应大区逐项收集明细",
            examples.join(" · ")
        )
    };
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, GLOBAL_TIP_H);
    canvas.fill_rounded_rect(rect, Radius::uniform(13.0), Color::rgba(255, 255, 255, 220));
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(13.0),
        Stroke::new(1.0, Color::rgba(212, 194, 154, 128)),
    );
    canvas.draw_text_fast(
        fonts,
        &text,
        rect.x + rect.width * 0.5,
        rect.y + rect.height * 0.5,
        &TextStyle::new(13.5, Color::from_hex(0x6D5A36))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
}

/// 绘制 5 列「风景邮票卡」（探索中为全彩实景 + 底部进度轨与百分比徽章；满探为烫金勋章；未启为冷灰迷雾）。
fn draw_scenic_stamp(
    canvas: &mut Canvas,
    fonts: &FontBook,
    area: &ExploreAreaView,
    theme: RegionTheme,
    rect: Rect,
    style: StampStyle,
) {
    let w = rect.width.round() as u32;
    let h = rect.height.round() as u32;

    canvas.fill_rounded_rect(
        Rect::new(rect.x, rect.y + 2.5, rect.width, rect.height),
        Radius::uniform(14.0),
        Color::rgba(28, 24, 18, 22),
    );

    let Ok(mut stamp) = Canvas::transparent(w, h) else {
        return;
    };

    if let Some(photo) = &area.photo
        && let Ok(fitted) = photo.resize_fit(w, h, FitMode::Cover, ResizeFilter::Lanczos3)
    {
        let final_img = match style {
            StampStyle::InProgress | StampStyle::Completed => fitted,
            StampStyle::Unexplored => desaturate_misty(&fitted),
        };
        stamp.paste(&final_img, 0, 0);
    } else {
        let bg = match style {
            StampStyle::InProgress | StampStyle::Completed => scale_rgb(theme.dark, 0.72),
            StampStyle::Unexplored => Color::from_hex(0x475162),
        };
        stamp.fill_rect(Rect::new(0.0, 0.0, w as f32, h as f32), bg);
    }

    match style {
        StampStyle::InProgress | StampStyle::Completed => {
            let scrim = LinearGradient::vertical(
                0.0,
                h as f32,
                Color::rgba(10, 14, 22, 16),
                Color::rgba(10, 14, 22, 220),
            )
            .stop(0.42, Color::rgba(10, 14, 22, 78));
            stamp.fill_linear_gradient(
                Rect::new(0.0, 0.0, w as f32, h as f32),
                Radius::ZERO,
                &scrim,
            );
        }
        StampStyle::Unexplored => {
            let scrim = LinearGradient::vertical(
                0.0,
                h as f32,
                Color::rgba(18, 24, 36, 72),
                Color::rgba(16, 22, 34, 218),
            )
            .stop(0.45, Color::rgba(18, 24, 36, 128));
            stamp.fill_linear_gradient(
                Rect::new(0.0, 0.0, w as f32, h as f32),
                Radius::ZERO,
                &scrim,
            );
        }
    }

    let glow = progress_glow_on_dark(area.progress);
    match style {
        StampStyle::InProgress => {
            let badge = Rect::new(w as f32 - 60.0, 8.0, 52.0, 22.0);
            stamp.fill_rounded_rect(badge, Radius::uniform(11.0), Color::rgba(10, 15, 24, 192));
            stamp.stroke_rounded_rect(
                badge,
                Radius::uniform(11.0),
                Stroke::new(1.0, glow.with_opacity(0.75)),
            );
            stamp.draw_text_fast(
                fonts,
                &format_percent(area.progress),
                badge.x + badge.width * 0.5,
                badge.y + badge.height * 0.5,
                &TextStyle::new(12.5, glow)
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }
        StampStyle::Completed => {
            let badge = Rect::new(w as f32 - 64.0, 8.0, 56.0, 21.0);
            let grad = LinearGradient::horizontal(
                badge.x,
                badge.right(),
                Color::from_hex(0xF6D986),
                Color::from_hex(0xD69F30),
            );
            stamp.fill_linear_gradient(badge, Radius::uniform(10.5), &grad);
            stamp.draw_text_fast(
                fonts,
                "100%",
                badge.x + badge.width * 0.5,
                badge.y + badge.height * 0.5,
                &TextStyle::new(12.0, Color::from_hex(0x2B1D06))
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }
        StampStyle::Unexplored => {
            let badge = Rect::new(w as f32 - 64.0, 8.0, 56.0, 21.0);
            stamp.fill_rounded_rect(badge, Radius::uniform(10.5), Color::rgba(16, 22, 34, 152));
            stamp.stroke_rounded_rect(
                badge,
                Radius::uniform(10.5),
                Stroke::new(0.9, Color::rgba(205, 216, 232, 95)),
            );
            stamp.draw_text_fast(
                fonts,
                "未启 0%",
                badge.x + badge.width * 0.5,
                badge.y + badge.height * 0.5,
                &TextStyle::new(10.5, Color::rgba(222, 230, 242, 225))
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::Center),
            );
        }
    }

    let name_color = match style {
        StampStyle::InProgress | StampStyle::Completed => Color::WHITE,
        StampStyle::Unexplored => Color::rgba(232, 238, 246, 238),
    };
    let name_y = match style {
        StampStyle::InProgress => h as f32 - 22.0,
        StampStyle::Completed | StampStyle::Unexplored => h as f32 - 19.0,
    };
    stamp.draw_text_fast(
        fonts,
        &area.name,
        10.0,
        name_y,
        &TextStyle::new(15.5, name_color)
            .weight(FontWeight::Bold)
            .max_width(w as f32 - 58.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 })
            .anchor(TextAnchor::LeftCenter),
    );

    match style {
        StampStyle::InProgress => {
            if area.total_uncompleted > 0 {
                stamp.draw_text_fast(
                    fonts,
                    &format!("缺 {} 项", area.total_uncompleted),
                    w as f32 - 12.0,
                    name_y + 1.0,
                    &TextStyle::new(10.5, Color::rgba(218, 228, 242, 215))
                        .weight(FontWeight::Medium)
                        .anchor(TextAnchor::RightCenter),
                );
            }
            // 底部 3.5px 发光进度条，直观对比各区完成度
            let bar_y = h as f32 - 3.5;
            stamp.fill_rect(
                Rect::new(0.0, bar_y, w as f32, 3.5),
                Color::rgba(255, 255, 255, 36),
            );
            let fill_w = (w as f32 * (area.progress / 100.0).clamp(0.0, 1.0) as f32).max(6.0);
            let bar_grad =
                LinearGradient::horizontal(0.0, fill_w, progress_accent(area.progress), glow);
            stamp.fill_linear_gradient(Rect::new(0.0, bar_y, fill_w, 3.5), Radius::ZERO, &bar_grad);
        }
        StampStyle::Completed => {
            stamp.draw_text_fast(
                fonts,
                "已满",
                w as f32 - 12.0,
                h as f32 - 18.0,
                &TextStyle::new(11.0, Color::from_hex(0xF3D686))
                    .weight(FontWeight::SemiBold)
                    .anchor(TextAnchor::RightCenter),
            );
            let gold_bar = LinearGradient::horizontal(
                0.0,
                w as f32,
                Color::from_hex(0xD59D2C),
                Color::from_hex(0xF8DF8E),
            );
            stamp.fill_linear_gradient(
                Rect::new(0.0, h as f32 - 2.5, w as f32, 2.5),
                Radius::ZERO,
                &gold_bar,
            );
        }
        StampStyle::Unexplored => {}
    }

    stamp.round_corners(Radius::uniform(14.0));
    canvas.paste(
        &stamp.into_image(),
        rect.x.round() as i32,
        rect.y.round() as i32,
    );

    let border_color = match style {
        StampStyle::Completed => Color::rgba(224, 184, 92, 195),
        StampStyle::InProgress => Color::rgba(208, 216, 230, 138),
        StampStyle::Unexplored => Color::rgba(182, 194, 212, 118),
    };
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(14.0),
        Stroke::new(
            if style == StampStyle::Completed {
                1.4
            } else {
                1.0
            },
            border_color,
        ),
    );
}

/// 高性能中心光源投影白瓷卡片底板（避免 30+ 卡片逐张做 SVG 高斯模糊导致渲染耗时）。
fn draw_fast_porcelain_card(
    canvas: &mut Canvas,
    rect: Rect,
    radius: f32,
    palette: &ElementPalette,
) {
    let light_x = canvas.width() as f32 * 0.5;
    let ocx = rect.x + rect.width * 0.5;
    let dx = ((ocx - light_x) / light_x.max(1.0)).clamp(-1.0, 1.0);
    let sx = dx * 4.5;
    for (spread, dy, alpha) in [(6.0_f32, 6.0_f32, 9u8), (3.0, 3.5, 13u8), (1.0, 1.8, 16u8)] {
        canvas.fill_rounded_rect(
            Rect::new(
                rect.x + sx * (spread / 6.0) - spread * 0.35,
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

/// 绘制 3 列「实景明信片进度卡」（高清官图头图 + 悬浮环形表盘 + 双列官方发光图标进度胶囊）。
fn draw_scenic_postcard(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    area: &ExploreAreaView,
    theme: RegionTheme,
    rect: Rect,
    single_region_mode: bool,
) {
    draw_fast_porcelain_card(canvas, rect, 18.0, palette);

    // === 1. 顶部官方实景风景头图（仅顶部双角圆角 18px） ===
    let photo_w = rect.width.round() as u32;
    let photo_h = POSTCARD_PHOTO_H.round() as u32;
    if let Ok(mut header) = Canvas::transparent(photo_w, photo_h) {
        if let Some(photo) = &area.photo
            && let Ok(fitted) =
                photo.resize_fit(photo_w, photo_h, FitMode::Cover, ResizeFilter::Lanczos3)
        {
            header.paste(&fitted, 0, 0);
        } else {
            let fb_grad = LinearGradient::horizontal(
                0.0,
                photo_w as f32,
                scale_rgb(theme.dark, 0.65),
                scale_rgb(theme.bg, 0.72),
            );
            header.fill_linear_gradient(
                Rect::new(0.0, 0.0, photo_w as f32, photo_h as f32),
                Radius::ZERO,
                &fb_grad,
            );
        }

        let scrim = LinearGradient::vertical(
            0.0,
            photo_h as f32,
            Color::rgba(10, 14, 22, 10),
            Color::rgba(10, 14, 22, 226),
        )
        .stop(0.38, Color::rgba(10, 14, 22, 36))
        .stop(0.68, Color::rgba(10, 14, 22, 148));
        header.fill_linear_gradient(
            Rect::new(0.0, 0.0, photo_w as f32, photo_h as f32),
            Radius::ZERO,
            &scrim,
        );

        header.draw_text_fast(
            fonts,
            &area.name,
            16.0,
            photo_h as f32 - 38.0,
            &TextStyle::new(22.0, Color::WHITE)
                .weight(FontWeight::Bold)
                .max_width(photo_w as f32 - 104.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                .anchor(TextAnchor::LeftCenter),
        );
        let sub_status = if area.total_uncompleted == 0 {
            "全项已达成".to_owned()
        } else {
            format!("待补全 {} 项", area.total_uncompleted)
        };
        header.draw_text_fast(
            fonts,
            &sub_status,
            16.0,
            photo_h as f32 - 16.0,
            &TextStyle::new(12.0, Color::rgba(222, 230, 242, 220))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );

        // 右下悬浮暗玻璃环形进度表盘
        let ring_cx = photo_w as f32 - 44.0;
        let ring_cy = photo_h as f32 - 42.0;
        let ring_r = 25.0;
        header.fill_circle(ring_cx, ring_cy, 30.0, Color::rgba(10, 15, 24, 186));
        header.stroke_circle(
            ring_cx,
            ring_cy,
            ring_r,
            Stroke::new(4.2, Color::rgba(255, 255, 255, 52)),
        );
        let glow = progress_glow_on_dark(area.progress);
        header.stroke_ring(ring_cx, ring_cy, ring_r, 4.4, area.progress as f32, glow);
        header.draw_text_fast(
            fonts,
            &format_percent(area.progress),
            ring_cx,
            ring_cy + 0.5,
            &TextStyle::new(15.5, Color::WHITE)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );

        // 头图最底边 3.5px 发光进度条
        let bar_y = photo_h as f32 - 3.5;
        header.fill_rect(
            Rect::new(0.0, bar_y, photo_w as f32, 3.5),
            Color::rgba(255, 255, 255, 38),
        );
        let fill_w = (photo_w as f32 * (area.progress / 100.0).clamp(0.0, 1.0) as f32).max(6.0);
        let bar_grad =
            LinearGradient::horizontal(0.0, fill_w, progress_accent(area.progress), glow);
        header.fill_linear_gradient(Rect::new(0.0, bar_y, fill_w, 3.5), Radius::ZERO, &bar_grad);

        header.round_corners(Radius::new(18.0, 18.0, 0.0, 0.0));
        canvas.paste(
            &header.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    // === 2. 底部白瓷区：双列官方发光图标进度胶囊 ===
    let max_items = if single_region_mode {
        MAX_VISIBLE_ITEMS_SINGLE
    } else {
        MAX_VISIBLE_ITEMS_GLOBAL
    };
    let body_y = rect.y + POSTCARD_PHOTO_H + ITEM_PAD_TOP;
    let visible = area.items.len().min(max_items);

    if visible == 0 {
        canvas.draw_text_fast(
            fonts,
            "暂无未满子项明细",
            rect.x + rect.width * 0.5,
            rect.y + POSTCARD_PHOTO_H + 20.0,
            &TextStyle::new(12.5, Color::from_hex(0x8A93A2)).anchor(TextAnchor::Center),
        );
    } else {
        for (idx, item) in area.items.iter().take(visible).enumerate() {
            let col = idx % ITEM_COLS;
            let row = idx / ITEM_COLS;
            let px = rect.x + ITEM_PAD_X + col as f32 * (ITEM_PILL_W + ITEM_GAP_X);
            let py = body_y + row as f32 * (ITEM_PILL_H + ITEM_GAP_Y);
            draw_sub_item_pill(
                canvas,
                fonts,
                item,
                Rect::new(px, py, ITEM_PILL_W, ITEM_PILL_H),
            );
        }

        if area.items.len() > max_items {
            let rows = visible.div_ceil(ITEM_COLS);
            let more_y = body_y
                + rows as f32 * ITEM_PILL_H
                + (rows.saturating_sub(1)) as f32 * ITEM_GAP_Y
                + 13.0;
            canvas.draw_text_fast(
                fonts,
                &format!("另有 {} 项待收集", area.items.len() - max_items),
                rect.x + rect.width * 0.5,
                more_y,
                &TextStyle::new(11.5, Color::from_hex(0x8A93A3))
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::Center),
            );
        }
    }

    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(18.0),
        Stroke::new(1.1, Color::rgba(208, 194, 166, 140)),
    );
}

/// 单个探索子项紧凑图标胶囊（左侧暗玉方框承托官方发光图标 + 名称 + 百分比 + 底部微进度条）。
fn draw_sub_item_pill(
    canvas: &mut Canvas,
    fonts: &FontBook,
    item: &ExploreSubItemView,
    rect: Rect,
) {
    let accent = progress_accent(item.progress);
    let is_zero = item.progress <= 0.05;
    let is_done = item.progress >= 99.95;

    let bg = if is_done {
        Color::rgba(232, 247, 239, 230)
    } else if is_zero {
        Color::from_hex(0xF6F4EE)
    } else {
        Color::from_hex(0xFBF9F4)
    };
    let border = if is_done {
        Color::rgba(116, 196, 158, 128)
    } else if is_zero {
        Color::rgba(222, 216, 202, 130)
    } else {
        accent.with_opacity(0.28)
    };

    canvas.fill_rounded_rect(rect, Radius::uniform(9.0), bg);

    let ratio = (item.progress / 100.0).clamp(0.0, 1.0) as f32;
    if ratio > 0.005 {
        let wash_w = (rect.width * ratio).max(10.0);
        canvas.fill_rounded_rect(
            Rect::new(rect.x, rect.y, wash_w, rect.height),
            Radius::uniform(9.0),
            accent.with_opacity(if is_done { 0.08 } else { 0.09 }),
        );
        let track_x = rect.x + 34.0;
        let track_max_w = (rect.width - 42.0).max(12.0);
        let track_y = rect.bottom() - 4.0;
        canvas.fill_rounded_rect(
            Rect::new(track_x, track_y, track_max_w, 2.5),
            Radius::uniform(1.25),
            Color::rgba(196, 190, 178, 95),
        );
        let fill_w = (track_max_w * ratio).max(4.0);
        canvas.fill_rounded_rect(
            Rect::new(track_x, track_y, fill_w, 2.5),
            Radius::uniform(1.25),
            accent,
        );
    }

    canvas.stroke_rounded_rect(rect, Radius::uniform(9.0), Stroke::new(1.0, border));

    // 左侧 24×24 暗玉托底，完美衬托库洛官方浅色发光图标
    let icon_box = Rect::new(rect.x + 5.0, rect.y + 5.0, 24.0, 24.0);
    let icon_bg = if is_done {
        Color::from_hex(0x185B43)
    } else if is_zero {
        Color::from_hex(0x3B4454)
    } else {
        Color::from_hex(0x212938)
    };
    canvas.fill_rounded_rect(icon_box, Radius::uniform(6.5), icon_bg);
    canvas.stroke_rounded_rect(
        icon_box,
        Radius::uniform(6.5),
        Stroke::new(0.8, Color::rgba(255, 255, 255, 42)),
    );

    if let Some(icon) = &item.icon
        && let Ok(resized) = icon.resize_fit(20, 20, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let ix = icon_box.x + (icon_box.width - resized.width() as f32) * 0.5;
        let iy = icon_box.y + (icon_box.height - resized.height() as f32) * 0.5;
        canvas.paste(&resized, ix.round() as i32, iy.round() as i32);
    } else {
        let cx = icon_box.x + icon_box.width * 0.5;
        let cy = icon_box.y + icon_box.height * 0.5;
        let d = 4.5;
        canvas.fill_polygon(
            &[
                Point::new(cx, cy - d),
                Point::new(cx + d, cy),
                Point::new(cx, cy + d),
                Point::new(cx - d, cy),
            ],
            if is_zero {
                Color::rgba(210, 218, 232, 180)
            } else {
                progress_glow_on_dark(item.progress)
            },
        );
    }

    let text_cy = if ratio > 0.005 {
        rect.y + rect.height * 0.46
    } else {
        rect.y + rect.height * 0.5
    };
    let name_color = if is_zero {
        Color::from_hex(0x6C7586)
    } else {
        Color::from_hex(0x1E2534)
    };
    canvas.draw_text_fast(
        fonts,
        &item.name,
        rect.x + 34.0,
        text_cy,
        &TextStyle::new(12.0, name_color)
            .weight(if is_zero {
                FontWeight::Regular
            } else {
                FontWeight::Medium
            })
            .max_width(rect.width - 74.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 })
            .anchor(TextAnchor::LeftCenter),
    );

    let pct_color = if is_zero {
        Color::from_hex(0x9BA4B4)
    } else {
        accent
    };
    canvas.draw_text_fast(
        fonts,
        &format_percent(item.progress),
        rect.right() - 7.0,
        text_cy,
        &TextStyle::new(13.0, pct_color)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter),
    );
}

/// 无网矢量兜底罗盘图标（1:1 正方形 viewBox，避免拉伸畸变）。
fn draw_fallback_compass(canvas: &mut Canvas, cx: f32, cy: f32, radius: f32, color: Color) {
    let size = (radius * 2.0).round() as u32;
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9.5"/><polygon points="16.2 7.8 14.1 14.1 7.8 16.2 9.9 9.9 16.2 7.8" fill="currentColor" stroke="none"/></svg>"##;
    if let Ok(icon) = SvgIcon::from_bytes(svg.as_bytes(), size.max(12), size.max(12)) {
        canvas.paste_svg_tinted(
            &icon,
            (cx - radius).round() as i32,
            (cy - radius).round() as i32,
            color,
        );
    }
}
