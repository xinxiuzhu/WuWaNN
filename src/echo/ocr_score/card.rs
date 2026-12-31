//! 声骸截图 OCR 评分卡片绘制器（瘦长竖版暗黑菱纹经典样式 · 纯 `nuono-canvas`）。
//!
//! - 单件声骸（760px 瘦长竖版，比例约 1:1.6）：纯暗黑细菱格底纹 + 冷蓝鎏金顶栏与评分横幅 +
//!   角色破框立绘 + 纯白/鎏金极简四列表格（无杂色、无进度条冗余）+ 底部简洁声骸评估卡；
//! - 单图双声骸 / 多声骸（1200px 双列对比）：同源纯暗黑菱纹 + 破框立绘头图 + `★ 推荐留存` 鎏金高亮。

use std::{collections::BTreeMap, sync::OnceLock};

use anyhow::Result;
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use super::{
    parser::SubstatRollInfo,
    service::{EchoOcrCardData, PanelSwapPreview, ScoredEchoItem},
};
use crate::{
    charinfo::scoring::{PropertyGrade, PropertySource},
    render::{
        card_primitives::{
            SUBSTAT_MAX_ROLL_COLOR_ON_DARK, SubstatTier, substat_tier_accent_on_dark,
        },
        theme::{
            ElementPalette, FastCanvasText, FastFontMeasure, NUM_FONT_FAMILY, draw_grade_medallion,
            draw_nuono_footer_on_warm_backdrop, draw_stat_glyph, glyph_for_stat_name,
            prepare_apple_hero_backdrop, wuwann_font_book,
        },
    },
};

const SINGLE_W: u32 = 1200;
/// 相对 760px 基准瘦长比例的精确等比放大系数（1200 / 760），保持约 1:1.65 竖版比例与原版观感。
const SINGLE_SCALE: f32 = SINGLE_W as f32 / 760.0;
const SINGLE_MARGIN_X: f32 = 22.0 * SINGLE_SCALE;
const SINGLE_CONTENT_W: f32 = SINGLE_W as f32 - SINGLE_MARGIN_X * 2.0;

const MULTI_W: u32 = 1200;
const MULTI_MARGIN_X: f32 = 34.0;
const MULTI_CONTENT_W: f32 = MULTI_W as f32 - MULTI_MARGIN_X * 2.0;

const FOOTER_H: f32 = 64.0;

#[inline]
const fn s(v: f32) -> f32 {
    v * SINGLE_SCALE
}

const COL_WHITE: Color = Color::WHITE;
const COL_GOLD: Color = Color::rgb(255, 212, 82);
const COL_DIM: Color = Color::rgb(148, 148, 152);
const COL_GOLD_LINE: Color = Color::rgb(220, 186, 108);

fn substat_tier_from_grade(grade: Option<PropertyGrade>, score: f64) -> SubstatTier {
    if score <= 0.0 {
        return SubstatTier::Muted;
    }
    match grade {
        Some(PropertyGrade::S) => SubstatTier::GradeS,
        Some(PropertyGrade::A) => SubstatTier::GradeA,
        Some(PropertyGrade::B) => SubstatTier::GradeB,
        None => SubstatTier::Muted,
    }
}

/// 渲染声骸评分卡所需的预加载媒体素材。
#[derive(Default)]
pub struct EchoOcrCardMedia {
    /// 角色透明半身立绘（优先用于顶部破框展示）。
    pub character_artwork: Option<Image>,
    /// 角色头像（无立绘时兜底）。
    pub character_portrait: Option<Image>,
    pub echo_icons: BTreeMap<u32, Image>,
}

/// 顶栏与横幅实景底图（采用内置冷蓝断环圣域与曙光雪原，清爽不发棕）。
fn echo_banner_bg() -> Option<&'static Image> {
    static BG: OnceLock<Option<Image>> = OnceLock::new();
    BG.get_or_init(|| {
        Image::decode(include_bytes!(
            "../../../assets/develop/bg_develop_hero.jpg"
        ))
        .ok()
    })
    .as_ref()
}

pub fn render_echo_ocr_card_with_output(
    data: &EchoOcrCardData,
    media: &EchoOcrCardMedia,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_echo_ocr_card_canvas(data, media)?;
    crate::graphics::encode_canvas(canvas, output)
}

#[cfg(test)]
pub fn render_echo_ocr_card_rgba(
    data: &EchoOcrCardData,
    media: &EchoOcrCardMedia,
) -> Result<RgbaImage> {
    let canvas = render_echo_ocr_card_canvas(data, media)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("声骸评分画布转换失败"))
}

pub fn render_echo_ocr_card_canvas(
    data: &EchoOcrCardData,
    media: &EchoOcrCardMedia,
) -> Result<Canvas> {
    if data.items.len() <= 1 {
        render_single_echo_canvas(data, media)
    } else {
        render_multi_echo_canvas(data, media)
    }
}

// ──────────────────────────── 纯暗黑细菱格底纹（硬盘缓存） ────────────────────────────

fn new_dark_diamond_canvas(width: u32, height: u32, cell: i32) -> Result<Canvas> {
    if u64::from(width) * u64::from(height) <= 6_000_000 {
        let key = format!("v3:{width}x{height}:c{cell}");
        if let Some(baked) =
            crate::render::disk_cache::get_or_bake_template_image("echo_ocr_diamond", &key, || {
                bake_dark_diamond_background(width, height, cell).ok()
            })
        {
            return Ok(Canvas::from_image(baked));
        }
    }
    Ok(Canvas::from_image(bake_dark_diamond_background(
        width, height, cell,
    )?))
}

fn bake_dark_diamond_background(width: u32, height: u32, cell: i32) -> Result<Image> {
    // 大尺度柔和大菱格哑光暗底：大幅放宽格距并压低明暗反差，保留暗黑质感同时彻底消除细密压迫感。
    let mut buf = vec![0u8; (width as usize) * (height as usize) * 4];
    for y in 0..height as i32 {
        let row_off = (y as usize) * (width as usize) * 4;
        for x in 0..width as i32 {
            let u = (x + y).div_euclid(cell);
            let v = (x - y).div_euclid(cell);
            let checker = ((u + v) & 1) == 0;
            let shade = if checker { 23.0_f32 } else { 20.5_f32 };
            let r = (shade + 0.8).round() as u8;
            let g = (shade + 0.4).round() as u8;
            let b = shade.round() as u8;
            let idx = row_off + (x as usize) * 4;
            buf[idx] = r;
            buf[idx + 1] = g;
            buf[idx + 2] = b;
            buf[idx + 3] = 255;
        }
    }
    Image::from_premultiplied_rgba8(width, height, buf)
        .map_err(|e| anyhow::anyhow!("菱格暗底生成失败: {e}"))
}

// ──────────────────────────── 单件声骸 1200px 瘦长经典竖版 ────────────────────────────

fn render_single_echo_canvas(data: &EchoOcrCardData, media: &EchoOcrCardMedia) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(data.attribute_id);
    let item = &data.items[0];

    let top_y = s(22.0);
    let top_h = s(108.0);
    let banner_y = top_y + top_h + s(32.0);
    let banner_h = s(226.0);

    let main_count = item
        .score
        .entries
        .iter()
        .filter(|e| e.source == PropertySource::Main)
        .count()
        .max(1);
    let sub_count = item
        .score
        .entries
        .iter()
        .filter(|e| e.source == PropertySource::Sub)
        .count()
        .max(1);

    let table_y = banner_y + banner_h + s(26.0);
    let header_h = s(56.0);
    let row_h = s(62.0);
    let divider_h = s(18.0);
    let table_h = header_h + (main_count + sub_count) as f32 * row_h + divider_h;

    let eval_h = if item.swap_preview.is_some() {
        s(196.0)
    } else {
        s(146.0)
    };
    let eval_y = table_y + table_h + s(46.0);
    let footer_y = eval_y + eval_h + 14.0;
    let total_h = (footer_y + FOOTER_H).ceil() as u32;

    let mut canvas = new_dark_diamond_canvas(SINGLE_W, total_h, 180)?;

    let top_rect = Rect::new(SINGLE_MARGIN_X, top_y, SINGLE_CONTENT_W, top_h);
    let banner_rect = Rect::new(SINGLE_MARGIN_X, banner_y, SINGLE_CONTENT_W, banner_h);

    // 1. 顶栏（玩家头像、昵称、角色与 Cost 标题）
    draw_single_top_bar(&mut canvas, fonts, data, item, top_rect);

    // 2. 分数实景横幅底板 + 烫金细边
    draw_single_score_banner_backdrop(&mut canvas, banner_rect);

    // 3. 右侧破框角色立绘（横跨顶栏与分数横幅，底边齐平横幅底边）
    draw_breakout_character_art(
        &mut canvas,
        media,
        banner_rect,
        s(2.0),
        s(348.0),
        SINGLE_W as f32 - SINGLE_MARGIN_X - s(6.0),
    );

    // 4. 评级徽章与居中大字总分（绘于立绘之后，确保数字永不被立绘衣摆遮挡）
    draw_single_score_foreground(&mut canvas, fonts, &palette, item, banner_rect);

    // 5. 极简四列词条表（纯白 + 有效鎏金 + 无效浅灰）
    draw_single_stat_table(
        &mut canvas,
        fonts,
        item,
        SINGLE_MARGIN_X,
        table_y,
        SINGLE_CONTENT_W,
        header_h,
        row_h,
        divider_h,
    );

    // 6. 底部简洁声骸评估卡
    draw_single_eval_panel(
        &mut canvas,
        fonts,
        data,
        item,
        Rect::new(SINGLE_MARGIN_X, eval_y, SINGLE_CONTENT_W, eval_h),
    );

    // 7. 极简品牌页脚
    draw_nuono_footer_on_warm_backdrop(&mut canvas, SINGLE_MARGIN_X, footer_y, SINGLE_CONTENT_W);

    Ok(canvas)
}

fn draw_single_top_bar(
    canvas: &mut Canvas,
    fonts: &FontBook,
    data: &EchoOcrCardData,
    item: &ScoredEchoItem,
    rect: Rect,
) {
    let r = Radius::uniform(s(22.0));
    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    if let Ok(mut bar) = Canvas::new(cw, ch, Color::from_hex(0x162235)) {
        if let Some(bg) = echo_banner_bg()
            && let Some(frosted) = prepare_apple_hero_backdrop(bg, cw, ch, 3.0)
        {
            bar.paste(&frosted, 0, 0);
        }
        // 深蓝夜空压暗层 + 柔和月晕光点，还原经典冷夜金月氛围
        let veil = LinearGradient::horizontal(
            0.0,
            cw as f32,
            Color::rgba(14, 24, 42, 172),
            Color::rgba(18, 30, 50, 146),
        );
        bar.fill_linear_gradient(
            Rect::new(0.0, 0.0, cw as f32, ch as f32),
            Radius::ZERO,
            &veil,
        );
        bar.fill_circle(s(246.0), s(42.0), s(46.0), Color::rgba(255, 224, 146, 56));
        bar.stroke_circle(
            s(246.0),
            s(42.0),
            s(66.0),
            Stroke::new(s(1.0), Color::rgba(244, 212, 142, 54)),
        );
        bar.stroke_circle(
            s(246.0),
            s(42.0),
            s(78.0),
            Stroke::new(s(0.9), Color::rgba(244, 212, 142, 36)),
        );
        bar.round_corners(r);
        canvas.paste(
            &bar.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    // 左侧圆形玩家头像 + 三层细金圈
    let av_d = s(84.0);
    let av_cx = rect.x + s(18.0) + av_d * 0.5;
    let av_cy = rect.y + rect.height * 0.5;
    draw_triple_gold_avatar(canvas, fonts, data, av_cx, av_cy, av_d);

    // 昵称（顶部偏左）与角色标题（中下偏中，绝不撞右侧立绘）
    canvas.draw_text_fast(
        fonts,
        &data.player_nickname,
        rect.x + s(124.0),
        rect.y + s(34.0),
        &TextStyle::new(s(28.0), COL_WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter)
            .max_width(s(300.0))
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    let char_title = format!(
        "{} {} · {}C 声骸评分",
        data.role_name, data.chain_label, item.parsed.cost
    );
    canvas.draw_text_fast(
        fonts,
        &char_title,
        rect.x + s(124.0) + s(1.5),
        rect.y + s(79.5),
        &TextStyle::new(s(24.0), Color::rgba(6, 10, 18, 175))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter)
            .max_width(s(350.0))
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );
    canvas.draw_text_fast(
        fonts,
        &char_title,
        rect.x + s(124.0),
        rect.y + s(78.0),
        &TextStyle::new(s(24.0), COL_WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter)
            .max_width(s(350.0))
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );
}

fn draw_single_score_banner_backdrop(canvas: &mut Canvas, rect: Rect) {
    let r = Radius::uniform(s(22.0));
    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    if let Ok(mut banner) = Canvas::new(cw, ch, Color::from_hex(0x16283E)) {
        if let Some(bg) = echo_banner_bg()
            && let Some(frosted) = prepare_apple_hero_backdrop(bg, cw, ch, 1.8)
        {
            banner.paste(&frosted, 0, 0);
        }
        // 上深靛蓝、中暖金光、下清透暗青的山水光影层次
        let sky = LinearGradient::vertical(
            0.0,
            ch as f32,
            Color::rgba(14, 28, 52, 140),
            Color::rgba(18, 44, 58, 108),
        );
        banner.fill_linear_gradient(
            Rect::new(0.0, 0.0, cw as f32, ch as f32),
            Radius::ZERO,
            &sky,
        );
        // 中部地平线暖金辉光（两端平滑衰减至 0，避免出现水平硬边）
        let horizon = LinearGradient::new(
            Point::new(0.0, ch as f32 * 0.22),
            Point::new(0.0, ch as f32 * 0.86),
        )
        .stop(0.0, Color::rgba(244, 198, 96, 0))
        .stop(0.5, Color::rgba(244, 198, 96, 56))
        .stop(1.0, Color::rgba(244, 198, 96, 0));
        banner.fill_linear_gradient(
            Rect::new(0.0, ch as f32 * 0.22, cw as f32, ch as f32 * 0.64),
            Radius::ZERO,
            &horizon,
        );
        // 底部轻暗渐变托住白色巨型分数字
        let bottom_shadow = LinearGradient::vertical(
            ch as f32 * 0.56,
            ch as f32,
            Color::rgba(8, 14, 24, 0),
            Color::rgba(8, 14, 24, 118),
        );
        banner.fill_linear_gradient(
            Rect::new(0.0, ch as f32 * 0.56, cw as f32, ch as f32 * 0.44),
            Radius::ZERO,
            &bottom_shadow,
        );
        banner.round_corners(r);
        canvas.paste(
            &banner.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    // 清晰单层暖金描边，复刻原图利落精致感
    canvas.stroke_rounded_rect(rect, r, Stroke::new(s(1.6), COL_GOLD_LINE));
}

fn draw_single_score_foreground(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    item: &ScoredEchoItem,
    rect: Rect,
) {
    // 左上角直接放大绘制官方棱镜评级徽章，去除多余暗底方块
    draw_grade_medallion(
        canvas,
        fonts,
        palette,
        rect.x + s(90.0),
        rect.y + s(94.0),
        s(66.0),
        item.score.grade.label(),
    );

    // 居中偏下巨型纯白总分（极强视觉焦点，零多余副标题干扰）
    let score_txt = format!("{:.2}", item.score.normalized_score);
    let score_cx = rect.x + rect.width * 0.465;
    let score_cy = rect.bottom() - s(52.0);
    canvas.draw_text_fast(
        fonts,
        &score_txt,
        score_cx + s(2.5),
        score_cy + s(3.0),
        &TextStyle::new(s(92.0), Color::rgba(6, 10, 18, 175))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        &score_txt,
        score_cx,
        score_cy,
        &TextStyle::new(s(92.0), COL_WHITE)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
}

/// 破框透明半身立绘：自动检测头顶不透明像素并对齐横幅底边柔和收口。
fn draw_breakout_character_art(
    canvas: &mut Canvas,
    media: &EchoOcrCardMedia,
    banner_rect: Rect,
    top_y: f32,
    max_width: f32,
    right_anchor: f32,
) {
    let target_h = (banner_rect.bottom() - top_y - 1.0).round().max(120.0) as u32;
    if let Some(art) = &media.character_artwork
        && let Some(prepared) =
            prepare_breakout_standing_art(art, max_width.round() as u32, target_h)
    {
        let px = (right_anchor - prepared.width() as f32).round() as i32;
        let py = (banner_rect.bottom() - 1.0 - prepared.height() as f32).round() as i32;
        canvas.paste(&prepared, px, py);
        return;
    }

    if let Some(portrait) = &media.character_portrait {
        let sz = 156.0;
        let cx = banner_rect.right() - 102.0;
        let cy = banner_rect.y + banner_rect.height * 0.5;
        if let Ok(resized) =
            portrait.resize_fit(sz as u32, sz as u32, FitMode::Cover, ResizeFilter::Lanczos3)
            && let Ok(mut av) = Canvas::transparent(sz as u32, sz as u32)
        {
            av.paste(&resized, 0, 0);
            av.round_corners(Radius::uniform(sz * 0.5));
            canvas.paste(
                &av.into_image(),
                (cx - sz * 0.5).round() as i32,
                (cy - sz * 0.5).round() as i32,
            );
            canvas.stroke_circle(cx, cy, sz * 0.5 + 1.0, Stroke::new(2.0, COL_GOLD_LINE));
        }
    }
}

fn prepare_breakout_standing_art(art: &Image, max_w: u32, target_h: u32) -> Option<Image> {
    let w = art.width();
    let h = art.height();
    if w < 32 || h < 32 {
        return None;
    }

    let bytes = art.as_premultiplied_rgba8();
    let mut min_x = w;
    let mut max_x = 0u32;
    let mut min_y = h;
    let mut max_y = 0u32;
    for y in 0..h {
        let row_off = (y as usize) * (w as usize) * 4;
        for x in 0..w {
            if bytes[row_off + (x as usize) * 4 + 3] > 18 {
                if x < min_x {
                    min_x = x;
                }
                if x > max_x {
                    max_x = x;
                }
                if y < min_y {
                    min_y = y;
                }
                if y > max_y {
                    max_y = y;
                }
            }
        }
    }
    if min_x >= max_x || min_y >= max_y {
        return None;
    }

    let pad_x = 8u32;
    let crop_x = min_x.saturating_sub(pad_x);
    let crop_right = (max_x + 1 + pad_x).min(w);
    let crop_w = crop_right.saturating_sub(crop_x).max(32);

    let visible_h = max_y.saturating_sub(min_y) + 1;
    let crop_y = min_y.saturating_sub(2);
    let desired_h = ((visible_h as f32) * 0.78).round() as u32;
    let crop_h = desired_h.clamp(32, h.saturating_sub(crop_y));

    let cropped = art.crop(crop_x, crop_y, crop_w, crop_h).ok()?;

    let scale_h = target_h as f32 / cropped.height() as f32;
    let mut out_w = (cropped.width() as f32 * scale_h).round().max(32.0) as u32;
    let mut out_h = target_h;
    if out_w > max_w {
        let scale_w = max_w as f32 / cropped.width() as f32;
        out_w = max_w;
        out_h = (cropped.height() as f32 * scale_w).round().max(32.0) as u32;
    }

    let resized = cropped
        .resize_exact(out_w, out_h, ResizeFilter::Lanczos3)
        .ok()?;
    let rw = resized.width();
    let rh = resized.height();
    let mut rgba = resized.to_rgba8();

    let fade_h = 28usize.min(rh as usize / 4);
    if fade_h > 1 {
        let start_y = (rh as usize).saturating_sub(fade_h);
        for y in start_y..rh as usize {
            let t = ((y - start_y) as f32 / (fade_h - 1) as f32).clamp(0.0, 1.0);
            let keep = (1.0 - t * t * (3.0 - 2.0 * t)).clamp(0.0, 1.0);
            let row_off = y * rw as usize * 4;
            for x in 0..rw as usize {
                let idx = row_off + x * 4 + 3;
                rgba[idx] = ((rgba[idx] as f32) * keep).round() as u8;
            }
        }
    }

    Image::from_rgba8(rw, rh, rgba).ok()
}

#[allow(clippy::too_many_arguments)]
fn draw_single_stat_table(
    canvas: &mut Canvas,
    fonts: &FontBook,
    item: &ScoredEchoItem,
    x: f32,
    y: f32,
    w: f32,
    header_h: f32,
    row_h: f32,
    divider_h: f32,
) {
    let icon_x = x + s(6.0);
    let col_name = x + s(48.0);
    let col_val = x + s(368.0);
    let col_dist = x + s(514.0);
    let col_score = x + w - s(42.0);
    let glyph_sz = s(30.0).round() as u32;

    // 清晰纯白大字列头
    let hcy = y + header_h * 0.48;
    let hstyle = TextStyle::new(s(26.0), COL_WHITE).weight(FontWeight::Bold);
    canvas.draw_text_fast(
        fonts,
        "词条",
        col_name + s(28.0),
        hcy,
        &hstyle.clone().anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        "数值",
        col_val,
        hcy,
        &hstyle.clone().anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        "距离满值",
        col_dist,
        hcy,
        &hstyle.clone().anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        "得分",
        col_score,
        hcy,
        &hstyle.anchor(TextAnchor::Center),
    );

    let mut cur_y = y + header_h;

    // 主词条（全部干净纯白，不加花哨胶囊标签）
    let mains: Vec<_> = item
        .score
        .entries
        .iter()
        .filter(|e| e.source == PropertySource::Main)
        .collect();
    for entry in &mains {
        let cy = cur_y + row_h * 0.5;
        let glyph = glyph_for_stat_name(&entry.attribute_name);
        draw_stat_glyph(
            canvas,
            glyph,
            icon_x,
            cy - glyph_sz as f32 * 0.5,
            glyph_sz,
            COL_WHITE,
        );

        canvas.draw_text_fast(
            fonts,
            &entry.attribute_name,
            col_name,
            cy,
            &TextStyle::new(s(28.0), COL_WHITE)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter)
                .max_width(s(250.0))
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
        canvas.draw_text_fast(
            fonts,
            &entry.original_value,
            col_val,
            cy,
            &TextStyle::new(s(28.0), COL_WHITE)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
        canvas.draw_text_fast(
            fonts,
            &format!("{:.2}", entry.normalized_score),
            col_score,
            cy,
            &TextStyle::new(s(28.0), COL_WHITE)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
        cur_y += row_h;
    }

    // 单条纤细暖金分界线（主副词条分隔）
    let div_y = cur_y + divider_h * 0.5;
    let gold_line = LinearGradient::new(Point::new(x, div_y), Point::new(x + w, div_y))
        .stop(0.0, Color::rgba(220, 186, 108, 45))
        .stop(0.15, Color::rgba(220, 186, 108, 210))
        .stop(0.85, Color::rgba(220, 186, 108, 210))
        .stop(1.0, Color::rgba(220, 186, 108, 45));
    canvas.fill_linear_gradient(
        Rect::new(x, div_y - s(0.7), w, s(1.4)),
        Radius::ZERO,
        &gold_line,
    );
    cur_y += divider_h;

    // 副词条：与 ww角色面板 严格共用四阶权重色（S 鎏金 / A 紫罗兰 / B 青翠 / 无效浅灰，满值数值标朱砂红）
    let subs: Vec<_> = item
        .score
        .entries
        .iter()
        .filter(|e| e.source == PropertySource::Sub)
        .collect();
    for (idx, entry) in subs.iter().enumerate() {
        let cy = cur_y + row_h * 0.5;
        let roll = item.roll_infos.get(idx).copied().flatten();
        let tier = substat_tier_from_grade(entry.grade_hint.grade, entry.normalized_score);
        let accent = substat_tier_accent_on_dark(tier);
        let is_muted = accent.is_none();

        let icon_col = accent.unwrap_or(COL_DIM);
        let name_col = accent.unwrap_or(COL_DIM);
        let val_col = if !is_muted && entry.grade_hint.maximum_roll {
            SUBSTAT_MAX_ROLL_COLOR_ON_DARK
        } else if is_muted {
            COL_DIM
        } else {
            COL_WHITE
        };
        let score_col = if is_muted { COL_DIM } else { COL_WHITE };

        let glyph = glyph_for_stat_name(&entry.attribute_name);
        draw_stat_glyph(
            canvas,
            glyph,
            icon_x,
            cy - glyph_sz as f32 * 0.5,
            glyph_sz,
            icon_col,
        );

        canvas.draw_text_fast(
            fonts,
            &entry.attribute_name,
            col_name,
            cy,
            &TextStyle::new(s(28.0), name_col)
                .weight(if is_muted {
                    FontWeight::Medium
                } else {
                    FontWeight::Bold
                })
                .anchor(TextAnchor::LeftCenter)
                .max_width(s(256.0))
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
        canvas.draw_text_fast(
            fonts,
            &entry.original_value,
            col_val,
            cy,
            &TextStyle::new(s(28.0), val_col)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );

        let (dist_txt, dist_col) = format_compact_roll(roll, tier);
        canvas.draw_text_fast(
            fonts,
            &dist_txt,
            col_dist,
            cy,
            &TextStyle::new(s(26.0), dist_col)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );

        canvas.draw_text_fast(
            fonts,
            &format!("{:.2}", entry.normalized_score),
            col_score,
            cy,
            &TextStyle::new(s(28.0), score_col)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
        cur_y += row_h;
    }
}

fn draw_single_eval_panel(
    canvas: &mut Canvas,
    fonts: &FontBook,
    data: &EchoOcrCardData,
    item: &ScoredEchoItem,
    rect: Rect,
) {
    let r = Radius::uniform(s(26.0));
    canvas.fill_rounded_rect(rect, r, Color::rgba(255, 255, 255, 36));
    canvas.stroke_rounded_rect(rect, r, Stroke::new(s(1.0), Color::rgba(255, 255, 255, 24)));

    // 左上角标题 + 右上角共鸣链/权重模板标示
    canvas.draw_text_fast(
        fonts,
        "声骸评估",
        rect.x + s(22.0),
        rect.y + s(34.0),
        &TextStyle::new(s(28.0), COL_WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    let weight_badge = format!("{} · 模板 {}", data.chain_label, data.template_name);
    canvas.draw_text_fast(
        fonts,
        &weight_badge,
        rect.right() - s(22.0),
        rect.y + s(34.0),
        &TextStyle::new(s(18.0), COL_GOLD)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::RightCenter)
            .max_width(rect.width - s(200.0))
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    // 居中双项指标 + 细白竖线（复刻经典视觉重心）
    let mid_x = rect.x + rect.width * 0.52;
    let label_y = rect.y + s(72.0);
    let val_y = rect.y + s(114.0);

    canvas.stroke_line(
        Point::new(mid_x, rect.y + s(62.0)),
        Point::new(mid_x, rect.y + s(126.0)),
        Stroke::new(s(1.6), Color::rgba(255, 255, 255, 195)),
    );

    let left_x = mid_x - s(168.0);
    canvas.draw_text_fast(
        fonts,
        "有效词条",
        left_x,
        label_y,
        &TextStyle::new(s(24.0), Color::rgba(242, 242, 246, 235))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("{}条", item.effective_count),
        left_x,
        val_y,
        &TextStyle::new(s(28.0), COL_WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );

    let right_x = mid_x + s(48.0);
    canvas.draw_text_fast(
        fonts,
        "词条满值程度",
        right_x,
        label_y,
        &TextStyle::new(s(24.0), Color::rgba(242, 242, 246, 235))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("{:.2}%", item.avg_purity_pct),
        right_x,
        val_y,
        &TextStyle::new(s(28.0), COL_WHITE)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );

    // 若用户有缓存面板，在底部留一条极简替换增减提示
    if let Some(swap) = &item.swap_preview {
        let sep_y = rect.y + s(144.0);
        canvas.stroke_line(
            Point::new(rect.x + s(22.0), sep_y),
            Point::new(rect.right() - s(22.0), sep_y),
            Stroke::new(s(1.0), Color::rgba(255, 255, 255, 28)),
        );
        draw_inline_swap_row(
            canvas,
            fonts,
            swap,
            rect.x + s(22.0),
            sep_y + s(26.0),
            rect.width - s(44.0),
        );
    }
}

fn draw_inline_swap_row(
    canvas: &mut Canvas,
    fonts: &FontBook,
    swap: &PanelSwapPreview,
    x: f32,
    cy: f32,
    w: f32,
) {
    let improved = swap.delta > 0.005;
    let delta_col = if improved { COL_GOLD } else { COL_DIM };
    let slot_desc = match swap.replaced_slot {
        Some(slot) => format!("替 {slot} 号位（原 {:.2}）", swap.replaced_score),
        None => "补入空槽位".to_owned(),
    };
    let grade_desc = if swap.old_grade != swap.new_grade {
        format!(" · {} → {}", swap.old_grade, swap.new_grade)
    } else {
        String::new()
    };
    let text = format!(
        "代入面板 {slot_desc}：{:.2} → {:.2}{grade_desc}",
        swap.old_total, swap.new_total
    );

    canvas.draw_text_fast(
        fonts,
        &text,
        x,
        cy,
        &TextStyle::new(s(19.0), Color::rgba(236, 238, 244, 228))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter)
            .max_width(w - s(110.0))
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    let sign = if swap.delta >= 0.0 { "+" } else { "" };
    canvas.draw_text_fast(
        fonts,
        &format!("{sign}{:.2}", swap.delta),
        x + w,
        cy,
        &TextStyle::new(s(24.0), delta_col)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter),
    );
}

// ──────────────────────────── 多声骸 1200px 暗黑双列对比卡 ────────────────────────────

fn render_multi_echo_canvas(data: &EchoOcrCardData, media: &EchoOcrCardMedia) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(data.attribute_id);

    let hero_y = 26.0;
    let hero_h = 186.0;
    let cols = 2usize;
    let gap = 24.0;
    let col_w = (MULTI_CONTENT_W - gap) / 2.0;
    let rows = data.items.len().div_ceil(cols);

    let max_sub_rows = data
        .items
        .iter()
        .map(|it| {
            it.score
                .entries
                .iter()
                .filter(|e| e.source == PropertySource::Sub)
                .count()
        })
        .max()
        .unwrap_or(5)
        .max(1);
    let has_any_swap = data.items.iter().any(|it| it.swap_preview.is_some());
    let card_h =
        132.0 + 68.0 + max_sub_rows as f32 * 52.0 + 60.0 + if has_any_swap { 44.0 } else { 0.0 };

    let body_y = hero_y + hero_h + 24.0;
    let body_h = rows as f32 * card_h + rows.saturating_sub(1) as f32 * gap;
    let footer_y = body_y + body_h + 14.0;
    let total_h = (footer_y + FOOTER_H).ceil() as u32;

    let mut canvas = new_dark_diamond_canvas(MULTI_W, total_h, 150)?;

    let best_idx = data
        .items
        .iter()
        .enumerate()
        .max_by(|a, b| {
            a.1.score
                .normalized_score
                .total_cmp(&b.1.score.normalized_score)
        })
        .map(|(idx, _)| idx)
        .unwrap_or(0);
    let second_score = data
        .items
        .iter()
        .enumerate()
        .filter(|(idx, _)| *idx != best_idx)
        .map(|(_, it)| it.score.normalized_score)
        .fold(0.0f64, f64::max);
    let best_score = data.items[best_idx].score.normalized_score;
    let lead_delta = ((best_score - second_score) * 100.0).round() / 100.0;

    let hero_rect = Rect::new(MULTI_MARGIN_X, hero_y, MULTI_CONTENT_W, hero_h);
    draw_multi_hero(&mut canvas, fonts, data, best_score, lead_delta, hero_rect);
    draw_breakout_character_art(
        &mut canvas,
        media,
        hero_rect,
        2.0,
        276.0,
        MULTI_W as f32 - MULTI_MARGIN_X - 8.0,
    );

    for (idx, item) in data.items.iter().enumerate() {
        let col = idx % cols;
        let row = idx / cols;
        let cx = MULTI_MARGIN_X + col as f32 * (col_w + gap);
        let cy = body_y + row as f32 * (card_h + gap);
        let is_winner = idx == best_idx && lead_delta > 0.05;
        draw_compact_dark_echo_card(
            &mut canvas,
            fonts,
            &palette,
            item,
            media,
            idx + 1,
            is_winner,
            lead_delta,
            Rect::new(cx, cy, col_w, card_h),
        );
    }

    draw_nuono_footer_on_warm_backdrop(&mut canvas, MULTI_MARGIN_X, footer_y, MULTI_CONTENT_W);
    Ok(canvas)
}

fn draw_multi_hero(
    canvas: &mut Canvas,
    fonts: &FontBook,
    data: &EchoOcrCardData,
    best_score: f64,
    lead_delta: f64,
    rect: Rect,
) {
    let r = Radius::uniform(22.0);
    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    if let Ok(mut hero) = Canvas::new(cw, ch, Color::from_hex(0x162438)) {
        if let Some(bg) = echo_banner_bg()
            && let Some(frosted) = prepare_apple_hero_backdrop(bg, cw, ch, 2.2)
        {
            hero.paste(&frosted, 0, 0);
        }
        let veil = LinearGradient::horizontal(
            0.0,
            cw as f32,
            Color::rgba(12, 22, 40, 172),
            Color::rgba(16, 30, 50, 108),
        );
        hero.fill_linear_gradient(
            Rect::new(0.0, 0.0, cw as f32, ch as f32),
            Radius::ZERO,
            &veil,
        );
        hero.round_corners(r);
        canvas.paste(
            &hero.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.5, COL_GOLD_LINE));

    draw_triple_gold_avatar(canvas, fonts, data, rect.x + 64.0, rect.y + 62.0, 74.0);

    let tx = rect.x + 118.0;
    canvas.draw_text_fast(
        fonts,
        &data.player_nickname,
        tx,
        rect.y + 44.0,
        &TextStyle::new(22.0, Color::rgba(235, 240, 248, 232))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("{} {} · 声骸评分对比", data.role_name, data.chain_label),
        tx,
        rect.y + 84.0,
        &TextStyle::new(32.0, COL_WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    canvas.draw_text_fast(
        fonts,
        &format!(
            "共识别 {} 件声骸  ·  权重模板：{}",
            data.items.len(),
            data.template_name
        ),
        tx,
        rect.y + 128.0,
        &TextStyle::new(17.0, Color::rgba(218, 226, 240, 220))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    let score_box = Rect::new(rect.x + 634.0, rect.y + 38.0, 212.0, 110.0);
    canvas.fill_rounded_rect(
        score_box,
        Radius::uniform(18.0),
        Color::rgba(10, 14, 22, 148),
    );
    canvas.stroke_rounded_rect(
        score_box,
        Radius::uniform(18.0),
        Stroke::new(1.0, Color::rgba(220, 186, 108, 110)),
    );
    canvas.draw_text_fast(
        fonts,
        "当前最高",
        score_box.x + score_box.width * 0.5,
        score_box.y + 24.0,
        &TextStyle::new(15.0, COL_GOLD)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("{best_score:.2}"),
        score_box.x + score_box.width * 0.5,
        score_box.y + 62.0,
        &TextStyle::new(40.0, COL_WHITE)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    if lead_delta > 0.05 {
        canvas.draw_text_fast(
            fonts,
            &format!("领先 +{lead_delta:.2}"),
            score_box.x + score_box.width * 0.5,
            score_box.y + 92.0,
            &TextStyle::new(14.5, Color::rgba(232, 236, 244, 225))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::Center),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_compact_dark_echo_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    item: &ScoredEchoItem,
    media: &EchoOcrCardMedia,
    seq: usize,
    is_winner: bool,
    lead_delta: f64,
    rect: Rect,
) {
    let r = Radius::uniform(22.0);
    canvas.fill_rounded_rect(rect, r, Color::rgba(255, 255, 255, 22));
    if is_winner {
        canvas.stroke_rounded_rect(rect, r, Stroke::new(1.8, COL_GOLD_LINE));
    } else {
        canvas.stroke_rounded_rect(rect, r, Stroke::new(1.0, Color::rgba(255, 255, 255, 28)));
    }

    let icon_sz = 62.0;
    let ir = Rect::new(rect.x + 22.0, rect.y + 22.0, icon_sz, icon_sz);
    canvas.fill_rounded_rect(ir, Radius::uniform(14.0), Color::rgba(10, 12, 16, 175));
    if let Some(eid) = item.parsed.echo_id
        && let Some(img) = media.echo_icons.get(&eid)
        && let Ok(resized) = img.resize_fit(52, 52, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let ox = ir.x + (icon_sz - resized.width() as f32) * 0.5;
        let oy = ir.y + (icon_sz - resized.height() as f32) * 0.5;
        canvas.paste(&resized, ox.round() as i32, oy.round() as i32);
    } else {
        canvas.draw_text_fast(
            fonts,
            &format!("{}C", item.parsed.cost),
            ir.x + icon_sz * 0.5,
            ir.y + icon_sz * 0.5,
            &TextStyle::new(22.0, COL_GOLD)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }
    canvas.stroke_rounded_rect(
        ir,
        Radius::uniform(14.0),
        Stroke::new(1.0, Color::rgba(220, 186, 108, 95)),
    );

    let title_x = ir.right() + 14.0;
    let echo_title = item
        .parsed
        .echo_name
        .clone()
        .unwrap_or_else(|| format!("声骸 #{seq}"));
    canvas.draw_text_fast(
        fonts,
        &echo_title,
        title_x,
        rect.y + 40.0,
        &TextStyle::new(22.0, COL_WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter)
            .max_width(220.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    let mut sub_line = format!("COST {}", item.parsed.cost);
    if let Some(sonata) = &item.parsed.sonata_name {
        sub_line.push_str("  ·  ");
        sub_line.push_str(sonata);
    }
    canvas.draw_text_fast(
        fonts,
        &sub_line,
        title_x,
        rect.y + 68.0,
        &TextStyle::new(15.0, Color::rgba(205, 208, 216, 215))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter)
            .max_width(220.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    if is_winner {
        let badge = format!("★ 推荐留存 +{lead_delta:.2}");
        let bs = TextStyle::new(13.0, Color::from_hex(0x1A1404))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let bw = fonts.measure_fast(&badge, &bs).width + 20.0;
        let br = Rect::new(title_x, rect.y + 88.0, bw, 25.0);
        canvas.fill_rounded_rect(br, Radius::uniform(12.5), COL_GOLD);
        canvas.draw_text_fast(fonts, &badge, br.x + bw * 0.5, br.y + 12.5, &bs);
    }

    draw_grade_medallion(
        canvas,
        fonts,
        palette,
        rect.right() - 154.0,
        rect.y + 58.0,
        28.0,
        item.score.grade.label(),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("{:.2}", item.score.normalized_score),
        rect.right() - 22.0,
        rect.y + 58.0,
        &TextStyle::new(36.0, COL_WHITE)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter),
    );

    // 主词条行
    let mut y = rect.y + 128.0;
    let main_rect = Rect::new(rect.x + 20.0, y, rect.width - 40.0, 50.0);
    canvas.fill_rounded_rect(
        main_rect,
        Radius::uniform(12.0),
        Color::rgba(10, 12, 16, 130),
    );
    let main_entries: Vec<_> = item
        .score
        .entries
        .iter()
        .filter(|e| e.source == PropertySource::Main)
        .collect();
    if let Some(m1) = main_entries.first() {
        let g = glyph_for_stat_name(&m1.attribute_name);
        draw_stat_glyph(
            canvas,
            g,
            main_rect.x + 12.0,
            main_rect.y + 15.0,
            20,
            COL_WHITE,
        );
        canvas.draw_text_fast(
            fonts,
            &format!("{} {}", m1.attribute_name, m1.original_value),
            main_rect.x + 38.0,
            main_rect.y + 25.0,
            &TextStyle::new(18.0, COL_WHITE)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
    }
    if let Some(m2) = main_entries.get(1) {
        canvas.draw_text_fast(
            fonts,
            &format!("{} {}", m2.attribute_name, m2.original_value),
            main_rect.right() - 16.0,
            main_rect.y + 25.0,
            &TextStyle::new(16.5, Color::rgba(216, 218, 224, 215))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::RightCenter),
        );
    }
    y += 64.0;

    // 副词条：与 ww角色面板 严格共用四阶权重色（S 鎏金 / A 紫罗兰 / B 青翠 / 无效浅灰，满值数值标朱砂红）
    let subs: Vec<_> = item
        .score
        .entries
        .iter()
        .filter(|e| e.source == PropertySource::Sub)
        .collect();
    for (idx, entry) in subs.iter().enumerate() {
        let cy = y + 26.0;
        let roll = item.roll_infos.get(idx).copied().flatten();
        let tier = substat_tier_from_grade(entry.grade_hint.grade, entry.normalized_score);
        let accent = substat_tier_accent_on_dark(tier);
        let is_muted = accent.is_none();
        let icon_col = accent.unwrap_or(COL_DIM);
        let name_col = accent.unwrap_or(COL_DIM);
        let val_col = if !is_muted && entry.grade_hint.maximum_roll {
            SUBSTAT_MAX_ROLL_COLOR_ON_DARK
        } else if is_muted {
            COL_DIM
        } else {
            COL_WHITE
        };
        let score_col = if is_muted { COL_DIM } else { COL_WHITE };

        let glyph = glyph_for_stat_name(&entry.attribute_name);
        draw_stat_glyph(canvas, glyph, rect.x + 22.0, cy - 10.0, 20, icon_col);
        canvas.draw_text_fast(
            fonts,
            &entry.attribute_name,
            rect.x + 50.0,
            cy,
            &TextStyle::new(19.0, name_col)
                .weight(if is_muted {
                    FontWeight::Medium
                } else {
                    FontWeight::Bold
                })
                .anchor(TextAnchor::LeftCenter)
                .max_width(195.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
        canvas.draw_text_fast(
            fonts,
            &entry.original_value,
            rect.x + 336.0,
            cy,
            &TextStyle::new(20.0, val_col)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter),
        );
        let (dist_txt, dist_col) = format_compact_roll(roll, tier);
        canvas.draw_text_fast(
            fonts,
            &dist_txt,
            rect.x + 356.0,
            cy,
            &TextStyle::new(16.0, dist_col)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        canvas.draw_text_fast(
            fonts,
            &format!("{:.2}", entry.normalized_score),
            rect.right() - 22.0,
            cy,
            &TextStyle::new(20.0, score_col)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter),
        );
        y += 52.0;
    }

    let footer_y = rect.bottom()
        - if item.swap_preview.is_some() {
            66.0
        } else {
            28.0
        };
    canvas.stroke_line(
        Point::new(rect.x + 22.0, footer_y - 18.0),
        Point::new(rect.right() - 22.0, footer_y - 18.0),
        Stroke::new(1.0, Color::rgba(255, 255, 255, 26)),
    );
    canvas.draw_text_fast(
        fonts,
        &format!(
            "有效词条 {}条  ·  满值程度 {:.2}%",
            item.effective_count, item.avg_purity_pct
        ),
        rect.x + 22.0,
        footer_y + 2.0,
        &TextStyle::new(16.0, Color::rgba(235, 236, 240, 225))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );

    if let Some(swap) = &item.swap_preview {
        let sign = if swap.delta >= 0.0 { "+" } else { "" };
        let col = if swap.delta > 0.005 {
            COL_GOLD
        } else {
            COL_DIM
        };
        let slot = swap
            .replaced_slot
            .map(|s| format!("替{s}号位"))
            .unwrap_or_else(|| "补空位".to_owned());
        canvas.draw_text_fast(
            fonts,
            &format!(
                "代入面板（{slot}）：{:.2} → {:.2} ({sign}{:.2})",
                swap.old_total, swap.new_total, swap.delta
            ),
            rect.x + 22.0,
            footer_y + 34.0,
            &TextStyle::new(15.5, col)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
    }
}

fn format_compact_roll(roll: Option<SubstatRollInfo>, tier: SubstatTier) -> (String, Color) {
    match roll {
        Some(info) if tier != SubstatTier::Muted => {
            if info.is_max() {
                ("满值".to_owned(), SUBSTAT_MAX_ROLL_COLOR_ON_DARK)
            } else {
                (
                    format!("差{}档", info.total_tiers - info.tier),
                    if matches!(tier, SubstatTier::GradeS | SubstatTier::GradeA) {
                        COL_WHITE
                    } else {
                        Color::rgba(210, 214, 220, 215)
                    },
                )
            }
        }
        _ => ("-".to_owned(), COL_DIM),
    }
}

// ──────────────────────────── 三层细金环玩家头像 ────────────────────────────

fn draw_triple_gold_avatar(
    canvas: &mut Canvas,
    fonts: &FontBook,
    data: &EchoOcrCardData,
    cx: f32,
    cy: f32,
    diameter: f32,
) {
    let r = diameter * 0.5;
    canvas.fill_circle(cx, cy, r, Color::from_hex(0x222836));
    if let Some(frame) = &data.player_avatar
        && let Some(rgba) = &frame.image
        && let Ok(img) = Image::from_rgba8(rgba.width(), rgba.height(), rgba.as_raw().to_vec())
        && let Ok(resized) = img.resize_fit(
            diameter as u32,
            diameter as u32,
            FitMode::Cover,
            ResizeFilter::Lanczos3,
        )
        && let Ok(mut av) = Canvas::transparent(diameter as u32, diameter as u32)
    {
        av.paste(&resized, 0, 0);
        av.round_corners(Radius::uniform(r));
        canvas.paste(
            &av.into_image(),
            (cx - r).round() as i32,
            (cy - r).round() as i32,
        );
    } else if let Some(ch) = data.player_nickname.chars().next() {
        canvas.draw_text_fast(
            fonts,
            &ch.to_string(),
            cx,
            cy,
            &TextStyle::new(diameter * 0.42, COL_GOLD_LINE)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }
    let ring_scale = (diameter / 84.0).clamp(0.8, 1.8);
    canvas.stroke_circle(
        cx,
        cy,
        r + 0.5 * ring_scale,
        Stroke::new(1.8 * ring_scale, COL_GOLD_LINE),
    );
    canvas.stroke_circle(
        cx,
        cy,
        r + 3.8 * ring_scale,
        Stroke::new(1.1 * ring_scale, Color::rgba(235, 206, 134, 175)),
    );
    canvas.stroke_circle(
        cx,
        cy,
        r + 6.5 * ring_scale,
        Stroke::new(0.8 * ring_scale, Color::rgba(235, 206, 134, 105)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        charinfo::{
            model::EchoProperty,
            scoring::{ScoreGrade, ScoringArchive},
        },
        echo::ocr_score::{parser::ParsedEchoScreenshot, service::build_scored_item},
        scoring_config::ScoringConfigSnapshot,
    };

    fn prop(name: &str, value: &str) -> EchoProperty {
        EchoProperty {
            attribute_name: name.into(),
            attribute_value: value.into(),
            extra: Default::default(),
        }
    }

    fn load_local_img(path: &str) -> Option<Image> {
        let bytes = std::fs::read(path).ok()?;
        Image::decode(&bytes).ok()
    }

    #[test]
    #[ignore]
    fn render_echo_ocr_score_previews() {
        let out_dir = std::path::Path::new(
            "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f",
        );
        let res_root = "/Users/nuono/nuonobot/nuono/data/plugins/wuwann/assets/resources";
        let catalog = crate::catalog::Catalog::bundled().unwrap();
        let scoring = ScoringArchive::bundled(&catalog).unwrap();
        let snap = ScoringConfigSnapshot::default();

        // 1. 单声骸示例：长离 3C 异相·格洛犸图（与用户实拍图一致的词条）
        let role_id = 1205;
        let (role, proj) = scoring
            .default_projection_with_configuration(role_id, "长离".into(), &snap)
            .unwrap();
        let parsed_single = ParsedEchoScreenshot {
            cost: 3,
            cost_from_ocr: Some(3),
            echo_id: Some(6000083),
            echo_name: Some("异相 · 格洛犸图".into()),
            sonata_name: Some("熔山裂谷".into()),
            main_props: vec![prop("攻击", "30%"), prop("攻击", "100")],
            sub_props: vec![
                prop("暴击伤害", "15%"),
                prop("攻击", "50"),
                prop("暴击", "8.7%"),
                prop("共鸣解放伤害加成", "7.1%"),
                prop("攻击", "8.6%"),
            ],
        };
        let single_score = scoring
            .score_single_echo(
                role_id,
                parsed_single.cost,
                parsed_single.echo_id.unwrap_or(0),
                &parsed_single.main_props,
                &parsed_single.sub_props,
                &proj.template,
            )
            .unwrap();
        let mut scored_single =
            build_scored_item(parsed_single, single_score, &proj.template, None);
        scored_single.swap_preview = Some(PanelSwapPreview {
            replaced_slot: Some(3),
            replaced_score: 34.12,
            old_total: 192.40,
            new_total: (192.40 - 34.12 + scored_single.score.normalized_score),
            delta: scored_single.score.normalized_score - 34.12,
            old_grade: ScoreGrade::S,
            new_grade: ScoreGrade::SS,
        });

        let single_media = EchoOcrCardMedia {
            character_artwork: load_local_img(&format!("{res_root}/role_pile/role_pile_1205.png")),
            character_portrait: load_local_img(&format!("{res_root}/avatar/avatar_1205.png")),
            ..Default::default()
        };
        let single_data = EchoOcrCardData {
            role_id,
            role_name: role.role_name.clone(),
            attribute_id: role.attribute_id,
            chain_label: format!("{}链", proj.chain),
            template_name: proj.template.name.clone(),
            player_nickname: "缘此".into(),
            player_avatar: None,
            items: vec![scored_single],
        };
        let img1 = render_echo_ocr_card_rgba(&single_data, &single_media).unwrap();
        img1.save(out_dir.join("wuwann_echo_ocr_single_v7_official_icons.png"))
            .unwrap();

        // 2. 双声骸并排对比示例：卡卡罗 1C 左右并排实拍对比
        let dual_role_id = 1301;
        let (dual_role, dual_proj) = scoring
            .default_projection_with_configuration(dual_role_id, "卡卡罗".into(), &snap)
            .unwrap();
        let parsed_left = ParsedEchoScreenshot {
            cost: 1,
            cost_from_ocr: Some(1),
            echo_id: None,
            echo_name: Some("冰盈舞者".into()),
            sonata_name: Some("彻空冥雷".into()),
            main_props: vec![prop("攻击", "18%"), prop("生命", "2280")],
            sub_props: vec![
                prop("暴击", "7.5%"),
                prop("普攻伤害加成", "8.6%"),
                prop("暴击伤害", "16.2%"),
                prop("攻击", "9.4%"),
                prop("防御", "50"),
            ],
        };
        let parsed_right = ParsedEchoScreenshot {
            cost: 1,
            cost_from_ocr: Some(1),
            echo_id: None,
            echo_name: Some("颤栗战士".into()),
            sonata_name: Some("彻空冥雷".into()),
            main_props: vec![prop("攻击", "18%"), prop("生命", "2280")],
            sub_props: vec![
                prop("生命", "360"),
                prop("暴击伤害", "15%"),
                prop("暴击", "6.9%"),
                prop("攻击", "10.9%"),
                prop("防御", "60"),
            ],
        };
        let left_score = scoring
            .score_single_echo(
                dual_role_id,
                parsed_left.cost,
                0,
                &parsed_left.main_props,
                &parsed_left.sub_props,
                &dual_proj.template,
            )
            .unwrap();
        let right_score = scoring
            .score_single_echo(
                dual_role_id,
                parsed_right.cost,
                0,
                &parsed_right.main_props,
                &parsed_right.sub_props,
                &dual_proj.template,
            )
            .unwrap();
        let left_item = build_scored_item(parsed_left, left_score, &dual_proj.template, None);
        let right_item = build_scored_item(parsed_right, right_score, &dual_proj.template, None);
        let dual_media = EchoOcrCardMedia {
            character_artwork: load_local_img(&format!("{res_root}/role_pile/role_pile_1301.png")),
            character_portrait: load_local_img(&format!("{res_root}/avatar/avatar_1301.png")),
            ..Default::default()
        };
        let dual_data = EchoOcrCardData {
            role_id: dual_role_id,
            role_name: dual_role.role_name.clone(),
            attribute_id: dual_role.attribute_id,
            chain_label: format!("{}链", dual_proj.chain),
            template_name: dual_proj.template.name.clone(),
            player_nickname: "缘此".into(),
            player_avatar: None,
            items: vec![left_item, right_item],
        };
        let img2 = render_echo_ocr_card_rgba(&dual_data, &dual_media).unwrap();
        img2.save(out_dir.join("wuwann_echo_ocr_dual_v7_official_icons.png"))
            .unwrap();
    }
}
