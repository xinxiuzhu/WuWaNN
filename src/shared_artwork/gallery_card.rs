//! 共享图库缩略图画廊总览卡渲染器（1200px 宽，3 列自适应网格，纯 `nuono-canvas` 极速出图）。

use anyhow::Result;
use image::{DynamicImage, imageops::FilterType};
use nuono_canvas::{
    Color, FontWeight, Image, LinearGradient, Radius, Rect, Stroke, TextAnchor, TextStyle,
};
use nuono_plugin::image_output::ImageOutputSettings;

use crate::{
    database::ArtworkKind,
    render::theme::{
        ElementPalette, NUM_FONT_FAMILY, ShadowSpec, cached_nine_slice_shadow, draw_nuono_footer,
        draw_text_with, measure_text_with, new_atmospheric_canvas, wuwann_font_book,
    },
};

const CANVAS_WIDTH: u32 = 1200;
const MARGIN_X: f32 = 44.0;
const CONTENT_WIDTH: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;
const COLS: usize = 3;
const GRID_GAP_X: f32 = 24.0;
const GRID_GAP_Y: f32 = 24.0;
const CARD_WIDTH: f32 = (CONTENT_WIDTH - GRID_GAP_X * (COLS as f32 - 1.0)) / COLS as f32;
const CARD_RADIUS: f32 = 18.0;
const CARD_INFO_H: f32 = 58.0;
const HEADER_H: f32 = 96.0;
const FOOTER_GUIDE_GAP: f32 = 26.0;
const NUONO_FOOTER_H: f32 = 64.0;

/// 画廊单张缩略图卡片数据。
pub(crate) struct GalleryCardItem {
    /// 列表顺序编号（从 1 开始，对应删除命令里的短序号）。
    pub index: usize,
    /// 完整 64 位图片编号（渲染时展示前 8 位短编号）。
    pub id: String,
    pub width: i64,
    pub height: i64,
    pub bytes: i64,
    /// 原始图片字节（缺失或损坏时为 `None`，界面会显示占位提示并保留编号供删除）。
    pub raw_bytes: Option<Vec<u8>>,
}

/// 整页共享图库画廊卡片数据。
pub(crate) struct GalleryCardData {
    pub kind: ArtworkKind,
    pub character_name: String,
    pub attribute_id: u32,
    pub prefix: String,
    pub page: usize,
    pub total_pages: usize,
    pub total_count: u64,
    pub items: Vec<GalleryCardItem>,
}

/// 渲染共享图库缩略图网格总览卡，按指定图片输出设置编码返回。
pub(crate) fn render_gallery_card(
    data: &GalleryCardData,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_character_panel(data.attribute_id);
    let noun = match data.kind {
        ArtworkKind::Panel => "面板图",
        ArtworkKind::Stamina => "体力图",
    };

    let thumb_w = CARD_WIDTH.round() as u32;
    let thumb_h: u32 = match data.kind {
        ArtworkKind::Panel => 420,
        ArtworkKind::Stamina => 216,
    };
    let card_h = thumb_h as f32 + CARD_INFO_H;
    let rows = data.items.len().div_ceil(COLS).max(1);
    let grid_h = rows as f32 * card_h + (rows.saturating_sub(1)) as f32 * GRID_GAP_Y;

    let has_next_page = data.total_pages > 1;
    let guide_h = if has_next_page { 86.0 } else { 58.0 };
    let total_h = (28.0 + HEADER_H + grid_h + FOOTER_GUIDE_GAP + guide_h + 18.0 + NUONO_FOOTER_H)
        .ceil() as u32;

    let mut canvas = new_atmospheric_canvas(CANVAS_WIDTH, total_h, &palette)?;

    // 1. 顶部标题区（轻透无重外框，突出角色名、图库类型与总张数）
    let header_y = 32.0;
    let title = format!("{} · 共享{noun}", data.character_name);
    draw_text_with(
        &mut canvas,
        fonts,
        &title,
        MARGIN_X,
        header_y + 4.0,
        &TextStyle::new(38.0, palette.text_primary).weight(FontWeight::Bold),
    );
    let subtitle = match data.kind {
        ArtworkKind::Panel => "推荐竖图构图 · 角色面板随机展示",
        ArtworkKind::Stamina => "推荐横图构图 · 每日体力卡展示",
    };
    draw_text_with(
        &mut canvas,
        fonts,
        subtitle,
        MARGIN_X + 2.0,
        header_y + 52.0,
        &TextStyle::new(17.0, palette.text_secondary).weight(FontWeight::Medium),
    );

    // 右上角统计胶囊
    let count_label = if data.total_pages > 1 {
        format!(
            "共 {} 张  ·  第 {} / {} 页",
            data.total_count, data.page, data.total_pages
        )
    } else {
        format!("共 {} 张", data.total_count)
    };
    let count_style = TextStyle::new(18.0, palette.accent)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold);
    let count_w = measure_text_with(fonts, &count_label, &count_style).width + 36.0;
    let count_rect = Rect::new(
        CANVAS_WIDTH as f32 - MARGIN_X - count_w,
        header_y + 18.0,
        count_w,
        40.0,
    );
    canvas.fill_rounded_rect(
        count_rect,
        Radius::uniform(20.0),
        palette.accent.with_alpha(26),
    );
    draw_text_with(
        &mut canvas,
        fonts,
        &count_label,
        count_rect.x + count_rect.width / 2.0,
        count_rect.y + count_rect.height / 2.0,
        &count_style.anchor(TextAnchor::Center),
    );

    // 2. 缩略图 3 列网格
    let card_shadow = cached_nine_slice_shadow(ShadowSpec {
        radius_px: CARD_RADIUS as u32,
        pad_px: 16,
        umbra_blur: 10,
        penumbra_blur: 4,
        color: (20, 26, 38),
        umbra_alpha: 28,
        penumbra_alpha: 14,
    });

    let grid_top = 28.0 + HEADER_H;
    for (i, item) in data.items.iter().enumerate() {
        let col = i % COLS;
        let row = i / COLS;
        let x = MARGIN_X + col as f32 * (CARD_WIDTH + GRID_GAP_X);
        let y = grid_top + row as f32 * (card_h + GRID_GAP_Y);
        let card_rect = Rect::new(x, y, CARD_WIDTH, card_h);

        if let Some(shadow) = card_shadow.as_ref() {
            shadow.draw(&mut canvas, card_rect, 0.0, 5.0);
        }

        // 卡片本体白底（无厚重外框，极淡描边分隔层次）
        canvas.fill_rounded_rect(
            card_rect,
            Radius::uniform(CARD_RADIUS),
            Color::rgba(255, 255, 255, 236),
        );

        // 缩略图区域（顶部圆角与卡片贴合，采用快速居中裁切缩放）
        let thumb_rect = Rect::new(x, y, CARD_WIDTH, thumb_h as f32);
        if let Some(thumb) = item
            .raw_bytes
            .as_deref()
            .and_then(|bytes| build_cover_thumbnail(bytes, thumb_w, thumb_h))
        {
            canvas.paste_rounded(
                &thumb,
                x.round() as i32,
                y.round() as i32,
                Radius::new(CARD_RADIUS, CARD_RADIUS, 0.0, 0.0),
            );
        } else {
            canvas.fill_rounded_rect(
                thumb_rect,
                Radius::new(CARD_RADIUS, CARD_RADIUS, 0.0, 0.0),
                Color::rgba(226, 231, 238, 255),
            );
            draw_text_with(
                &mut canvas,
                fonts,
                "图片无法读取，可按编号删除",
                x + CARD_WIDTH / 2.0,
                y + thumb_h as f32 / 2.0,
                &TextStyle::new(16.0, palette.text_secondary)
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::Center),
            );
        }

        // 缩略图顶部轻微渐变遮罩，确保编号与方向角标在亮色图上也清晰可见
        let top_scrim = LinearGradient::vertical(
            y,
            y + 64.0,
            Color::rgba(12, 16, 24, 96),
            Color::rgba(12, 16, 24, 0),
        );
        canvas.fill_linear_gradient(
            Rect::new(x, y, CARD_WIDTH, 64.0),
            Radius::new(CARD_RADIUS, CARD_RADIUS, 0.0, 0.0),
            &top_scrim,
        );

        // 左上角醒目顺序编号徽章（#1, #2, ...）
        let index_text = format!("#{}", item.index);
        let index_style = TextStyle::new(20.0, Color::rgba(255, 255, 255, 250))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold);
        let badge_w = (measure_text_with(fonts, &index_text, &index_style).width + 24.0).max(52.0);
        let badge_rect = Rect::new(x + 12.0, y + 12.0, badge_w, 34.0);
        canvas.fill_rounded_rect(
            badge_rect,
            Radius::uniform(11.0),
            Color::rgba(18, 23, 34, 198),
        );
        draw_text_with(
            &mut canvas,
            fonts,
            &index_text,
            badge_rect.x + badge_rect.width / 2.0,
            badge_rect.y + badge_rect.height / 2.0,
            &index_style.anchor(TextAnchor::Center),
        );

        // 右上角方向不匹配提醒（面板图传了横图 / 体力图传了竖图时高亮提示）
        let mismatch_tag = match data.kind {
            ArtworkKind::Panel if item.width > item.height => Some("横图"),
            ArtworkKind::Stamina if item.height > item.width => Some("竖图"),
            _ => None,
        };
        if let Some(tag) = mismatch_tag {
            let tag_style =
                TextStyle::new(15.0, Color::rgba(255, 255, 255, 250)).weight(FontWeight::Bold);
            let tag_w = measure_text_with(fonts, tag, &tag_style).width + 22.0;
            let tag_rect = Rect::new(x + CARD_WIDTH - tag_w - 12.0, y + 14.0, tag_w, 30.0);
            canvas.fill_rounded_rect(
                tag_rect,
                Radius::uniform(10.0),
                Color::rgba(224, 114, 42, 228),
            );
            draw_text_with(
                &mut canvas,
                fonts,
                tag,
                tag_rect.x + tag_rect.width / 2.0,
                tag_rect.y + tag_rect.height / 2.0,
                &tag_style.anchor(TextAnchor::Center),
            );
        }

        // 底部信息条：左侧 8 位短编号，右侧分辨率与文件大小
        let info_y = y + thumb_h as f32;
        let short_id = item.id.get(..8).unwrap_or(&item.id);
        draw_text_with(
            &mut canvas,
            fonts,
            short_id,
            x + 16.0,
            info_y + 18.0,
            &TextStyle::new(18.0, palette.text_primary)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold),
        );
        let meta = format!(
            "{}×{}  ·  {}",
            item.width,
            item.height,
            format_size(item.bytes)
        );
        draw_text_with(
            &mut canvas,
            fonts,
            &meta,
            x + CARD_WIDTH - 16.0,
            info_y + 20.0,
            &TextStyle::new(15.0, palette.text_secondary)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::RightTop),
        );

        // 极轻内描边收口
        canvas.stroke_rounded_rect(
            card_rect,
            Radius::uniform(CARD_RADIUS),
            Stroke::new(1.0, Color::rgba(255, 255, 255, 210)),
        );
    }

    // 3. 底部操作指引胶囊（直接给出可复制的删除和翻页指令）
    let guide_y = grid_top + grid_h + FOOTER_GUIDE_GAP;
    let guide_rect = Rect::new(MARGIN_X, guide_y, CONTENT_WIDTH, guide_h);
    canvas.fill_rounded_rect(
        guide_rect,
        Radius::uniform(16.0),
        Color::rgba(255, 255, 255, 198),
    );
    let sample_id = data
        .items
        .first()
        .map(|item| item.id.get(..8).unwrap_or(&item.id))
        .unwrap_or("短编号");
    let line1 = format!(
        "删单张：{}删除{}{noun} 1（或 {sample_id}）   ·   删全部：{}删除全部{}{noun}",
        data.prefix, data.character_name, data.prefix, data.character_name
    );
    draw_text_with(
        &mut canvas,
        fonts,
        &line1,
        MARGIN_X + 24.0,
        if has_next_page {
            guide_y + 18.0
        } else {
            guide_y + 19.0
        },
        &TextStyle::new(17.0, palette.text_primary).weight(FontWeight::Medium),
    );
    if has_next_page {
        let next_page = if data.page < data.total_pages {
            data.page + 1
        } else {
            1
        };
        let line2 = format!(
            "翻页查看：{}{} {noun}列表 {next_page}（共 {} 页，每页 12 张）",
            data.prefix, data.character_name, data.total_pages
        )
        .replace(" 面板图列表", "面板图列表")
        .replace(" 体力图列表", "体力图列表");
        draw_text_with(
            &mut canvas,
            fonts,
            &line2,
            MARGIN_X + 24.0,
            guide_y + 48.0,
            &TextStyle::new(16.0, palette.text_secondary).weight(FontWeight::Medium),
        );
    }

    // 4. 统一底部 nuono 字标
    draw_nuono_footer(
        &mut canvas,
        &palette,
        MARGIN_X,
        guide_y + guide_h + 14.0,
        CONTENT_WIDTH,
    );

    crate::graphics::encode_canvas(canvas, output)
}

/// 高速居中裁切并缩放为目标缩略图尺寸（先等比裁切目标宽高比，再使用 Triangle 滤波快速缩放）。
fn build_cover_thumbnail(bytes: &[u8], target_w: u32, target_h: u32) -> Option<Image> {
    let decoded = crate::graphics::decode_image(bytes).ok()?;
    let (src_w, src_h) = (decoded.width(), decoded.height());
    if src_w == 0 || src_h == 0 || target_w == 0 || target_h == 0 {
        return None;
    }

    let target_ratio = target_w as f64 / target_h as f64;
    let src_ratio = src_w as f64 / src_h as f64;
    let (crop_x, crop_y, crop_w, crop_h) = if src_ratio > target_ratio {
        let cw = ((src_h as f64 * target_ratio).round() as u32).clamp(1, src_w);
        ((src_w - cw) / 2, 0, cw, src_h)
    } else {
        let ch = ((src_w as f64 / target_ratio).round() as u32).clamp(1, src_h);
        // 竖图优先偏上取景（保留角色头部与上半身），避免居中把头切掉
        let cy = ((src_h - ch) as f64 * 0.22).round() as u32;
        (0, cy.min(src_h - ch), src_w, ch)
    };

    let cropped: DynamicImage = decoded.crop_imm(crop_x, crop_y, crop_w, crop_h);
    let resized = cropped.resize_exact(target_w, target_h, FilterType::Triangle);
    let rgba = resized.to_rgba8();
    Image::from_rgba8(target_w, target_h, rgba.into_raw()).ok()
}

fn format_size(bytes: i64) -> String {
    let bytes = bytes.max(0) as f64;
    if bytes >= 1024.0 * 1024.0 {
        format!("{:.1} MB", bytes / (1024.0 * 1024.0))
    } else if bytes >= 1024.0 {
        format!("{} KB", (bytes / 1024.0).round() as u64)
    } else {
        format!("{} B", bytes as u64)
    }
}
