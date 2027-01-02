//! 挑战分享图通用图像匹配原语（海墟、深塔与后续矩阵共用）。
//!
//! 采用「亮度结构归一化互相关 (NCC) × 0.70 + 颜色相似度 × 0.30」混合打分，
//! 配合暗槽/灰槽空位检测，在纯 Rust 环境下毫秒级完成槽位角色与信物匹配。

use image::{DynamicImage, GenericImageView, Rgb, RgbImage, imageops::FilterType};

const STRUCT_WEIGHT: f64 = 0.70;
const COLOR_WEIGHT: f64 = 0.30;
const PIXEL_RGB_RATIO: f64 = 0.70;
const PIXEL_RGB_THRESHOLD: i32 = 30;
const PIXEL_RGB_BG_THRESHOLD: u8 = 60;

/// 预计算完成的单张图标模板（已缩放到目标尺寸并缓存亮度与均值色彩）。
#[derive(Clone, Debug)]
pub struct SlotTemplate {
    pub id: u32,
    pub name: String,
    pub icon_path: Option<String>,
    pub rgb: RgbImage,
    pub luma: Vec<u8>,
    pub mean_rgb: [f64; 3],
}

impl SlotTemplate {
    /// 从解码图像构建指定比对尺寸的模板。
    pub fn from_image(
        id: u32,
        name: impl Into<String>,
        icon_path: Option<String>,
        img: &DynamicImage,
        target_w: u32,
        target_h: u32,
        circular_mask: bool,
    ) -> Self {
        let mut rgb = to_rgb_on_black(img);
        if rgb.width() != target_w || rgb.height() != target_h {
            rgb = image::imageops::resize(&rgb, target_w, target_h, FilterType::Lanczos3);
        }
        if circular_mask {
            rgb = apply_circular_mask_on_black(&rgb);
        }
        let luma = rgb_to_luma(&rgb);
        let mean_rgb = mean_rgb_of(&rgb);
        Self {
            id,
            name: name.into(),
            icon_path,
            rgb,
            luma,
            mean_rgb,
        }
    }
}

/// 将任意图像按黑底预乘合成为 `RgbImage`，避免透明通道在暗色游戏背景上产生色偏。
pub fn to_rgb_on_black(img: &DynamicImage) -> RgbImage {
    match img {
        DynamicImage::ImageRgb8(rgb) => rgb.clone(),
        _ => {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            let mut out = RgbImage::new(w, h);
            for (x, y, px) in rgba.enumerate_pixels() {
                let a = u32::from(px[3]);
                let r = ((u32::from(px[0]) * a + 127) / 255) as u8;
                let g = ((u32::from(px[1]) * a + 127) / 255) as u8;
                let b = ((u32::from(px[2]) * a + 127) / 255) as u8;
                out.put_pixel(x, y, Rgb([r, g, b]));
            }
            out
        }
    }
}

/// 对正方形角色头像施加圆形黑底遮罩，用于在缺少专用圆头像资源时兜底参与深塔/矩阵匹配。
pub fn apply_circular_mask_on_black(src: &RgbImage) -> RgbImage {
    let (w, h) = src.dimensions();
    let mut out = src.clone();
    let cx = (w as f64 - 1.0) * 0.5;
    let cy = (h as f64 - 1.0) * 0.5;
    let radius = (w.min(h) as f64) * 0.48;
    let r2 = radius * radius;
    for y in 0..h {
        for x in 0..w {
            let dx = x as f64 - cx;
            let dy = y as f64 - cy;
            if dx * dx + dy * dy > r2 {
                out.put_pixel(x, y, Rgb([0, 0, 0]));
            }
        }
    }
    out
}

/// 安全裁剪图像区域；越界像素以纯黑补齐，保证返回尺寸恒为 `w × h`。
pub fn safe_crop_rgb(img: &RgbImage, x: i32, y: i32, w: u32, h: u32) -> RgbImage {
    let w = w.max(1);
    let h = h.max(1);
    let (iw, ih) = img.dimensions();
    let x0 = x.max(0).min(iw as i32) as u32;
    let y0 = y.max(0).min(ih as i32) as u32;
    let x1 = (x + w as i32).max(0).min(iw as i32) as u32;
    let y1 = (y + h as i32).max(0).min(ih as i32) as u32;
    if x1 <= x0 || y1 <= y0 {
        return RgbImage::from_pixel(w, h, Rgb([0, 0, 0]));
    }
    if x0 as i32 == x && y0 as i32 == y && x1 - x0 == w && y1 - y0 == h {
        return img.view(x0, y0, w, h).to_image();
    }
    let mut out = RgbImage::from_pixel(w, h, Rgb([0, 0, 0]));
    let pad_x = (x0 as i32 - x) as u32;
    let pad_y = (y0 as i32 - y) as u32;
    for dy in 0..(y1 - y0) {
        for dx in 0..(x1 - x0) {
            out.put_pixel(pad_x + dx, pad_y + dy, *img.get_pixel(x0 + dx, y0 + dy));
        }
    }
    out
}

/// 按 ITU-R BT.601 权重提取灰度数组。
pub fn rgb_to_luma(rgb: &RgbImage) -> Vec<u8> {
    let mut out = Vec::with_capacity((rgb.width() * rgb.height()) as usize);
    for px in rgb.pixels() {
        let v = f64::from(px[0]) * 0.2989 + f64::from(px[1]) * 0.5870 + f64::from(px[2]) * 0.1140;
        out.push(v.clamp(0.0, 255.0) as u8);
    }
    out
}

/// 计算图像整体平均 RGB。
pub fn mean_rgb_of(rgb: &RgbImage) -> [f64; 3] {
    let total = (rgb.width() as usize * rgb.height() as usize).max(1) as f64;
    let (mut sr, mut sg, mut sb) = (0.0, 0.0, 0.0);
    for px in rgb.pixels() {
        sr += f64::from(px[0]);
        sg += f64::from(px[1]);
        sb += f64::from(px[2]);
    }
    [sr / total, sg / total, sb / total]
}

/// 灰色空位检测：亮度标准差低于阈值时判定为空位（深塔与矩阵圆形空槽通用）。
pub fn is_gray_slot(sub: &RgbImage, target_w: u32, target_h: u32, std_thr: f64) -> bool {
    let resized = if sub.width() == target_w && sub.height() == target_h {
        sub.clone()
    } else {
        image::imageops::resize(sub, target_w, target_h, FilterType::Lanczos3)
    };
    let luma = rgb_to_luma(&resized);
    if luma.is_empty() {
        return true;
    }
    let n = luma.len() as f64;
    let mean = luma.iter().map(|&v| f64::from(v)).sum::<f64>() / n;
    let var = luma
        .iter()
        .map(|&v| {
            let d = f64::from(v) - mean;
            d * d
        })
        .sum::<f64>()
        / n;
    var.sqrt() < std_thr
}

/// 深黑空位检测：超过指定比例的像素三通道均低于暗度阈值时判定为空位（海墟方槽通用）。
pub fn is_black_slot(
    sub: &RgbImage,
    target_w: u32,
    target_h: u32,
    black_thr: u8,
    empty_pct_thr: f64,
) -> bool {
    let resized = if sub.width() == target_w && sub.height() == target_h {
        sub.clone()
    } else {
        image::imageops::resize(sub, target_w, target_h, FilterType::Lanczos3)
    };
    let total = (resized.width() as usize * resized.height() as usize).max(1);
    let dark = resized
        .pixels()
        .filter(|px| px[0] < black_thr && px[1] < black_thr && px[2] < black_thr)
        .count();
    (dark as f64 * 100.0 / total as f64) > empty_pct_thr
}

fn ncc_u8(a: &[u8], b: &[u8]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let n = a.len() as f64;
    let mean_a = a.iter().map(|&v| f64::from(v)).sum::<f64>() / n;
    let mean_b = b.iter().map(|&v| f64::from(v)).sum::<f64>() / n;
    let (mut num, mut da, mut db) = (0.0, 0.0, 0.0);
    for (&va, &vb) in a.iter().zip(b.iter()) {
        let xa = f64::from(va) - mean_a;
        let xb = f64::from(vb) - mean_b;
        num += xa * xb;
        da += xa * xa;
        db += xb * xb;
    }
    let denom = da.sqrt() * db.sqrt();
    if denom < 1e-9 {
        return 0.0;
    }
    (num / denom).clamp(-1.0, 1.0)
}

fn pixel_rgb_similarity(sub: &RgbImage, tpl: &RgbImage) -> f64 {
    let mut fg_total = 0usize;
    let mut matched = 0usize;
    for (p1, p2) in sub.pixels().zip(tpl.pixels()) {
        if p1[0] < PIXEL_RGB_BG_THRESHOLD
            && p1[1] < PIXEL_RGB_BG_THRESHOLD
            && p1[2] < PIXEL_RGB_BG_THRESHOLD
        {
            continue;
        }
        fg_total += 1;
        let dr = (i32::from(p1[0]) - i32::from(p2[0])).abs();
        let dg = (i32::from(p1[1]) - i32::from(p2[1])).abs();
        let db = (i32::from(p1[2]) - i32::from(p2[2])).abs();
        if dr < PIXEL_RGB_THRESHOLD && dg < PIXEL_RGB_THRESHOLD && db < PIXEL_RGB_THRESHOLD {
            matched += 1;
        }
    }
    if fg_total == 0 {
        0.0
    } else {
        matched as f64 / fg_total as f64
    }
}

fn avg_rgb_similarity(m1: [f64; 3], m2: [f64; 3]) -> f64 {
    let diff = ((m1[0] - m2[0]).abs() + (m1[1] - m2[1]).abs() + (m1[2] - m2[2]).abs()) / 3.0;
    (-(diff / 255.0) * 4.0).exp()
}

/// 在模板集中检索最佳匹配；命中暗位空槽或最高分低于阈值时返回 `None`。
pub fn match_slot_best<'a>(
    sub: &RgbImage,
    templates: &'a [SlotTemplate],
    target_w: u32,
    target_h: u32,
    empty_threshold: f64,
) -> Option<(&'a SlotTemplate, f64)> {
    if templates.is_empty() || is_black_slot(sub, target_w, target_h, 50, 80.0) {
        return None;
    }
    let resized = if sub.width() == target_w && sub.height() == target_h {
        sub.clone()
    } else {
        image::imageops::resize(sub, target_w, target_h, FilterType::Lanczos3)
    };
    let sub_luma = rgb_to_luma(&resized);
    let sub_mean = mean_rgb_of(&resized);

    let mut best: Option<(&'a SlotTemplate, f64)> = None;
    for tpl in templates {
        let ncc_01 = 0.5 * (ncc_u8(&sub_luma, &tpl.luma) + 1.0);
        let color_pixel = pixel_rgb_similarity(&resized, &tpl.rgb);
        let color_avg = avg_rgb_similarity(sub_mean, tpl.mean_rgb);
        let color_score = PIXEL_RGB_RATIO * color_pixel + (1.0 - PIXEL_RGB_RATIO) * color_avg;
        let score = STRUCT_WEIGHT * ncc_01 + COLOR_WEIGHT * color_score;
        if best.is_none_or(|(_, prev)| score > prev) {
            best = Some((tpl, score));
        }
    }
    best.filter(|(_, score)| *score >= empty_threshold)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_pattern(seed: u32, w: u32, h: u32) -> DynamicImage {
        let mut img = RgbImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let u = x as f64 / w as f64;
                let v = y as f64 / h as f64;
                let px = match seed {
                    1 => {
                        if (u - 0.35).hypot(v - 0.4) < 0.28 {
                            Rgb([220, 120, 80])
                        } else {
                            Rgb([45, 70, 130])
                        }
                    }
                    2 => {
                        if u > 0.25 && u < 0.75 && v > 0.15 && v < 0.85 {
                            Rgb([235, 225, 160])
                        } else {
                            Rgb([90, 50, 120])
                        }
                    }
                    _ => {
                        if u + v > 1.0 {
                            Rgb([210, 75, 95])
                        } else {
                            Rgb([70, 180, 150])
                        }
                    }
                };
                img.put_pixel(x, y, px);
            }
        }
        DynamicImage::ImageRgb8(img)
    }

    #[test]
    fn hybrid_matcher_identifies_best_template_and_rejects_empty_slots() {
        let t1 = SlotTemplate::from_image(
            1409,
            "卡提希娅",
            None,
            &synthetic_pattern(1, 64, 64),
            48,
            48,
            false,
        );
        let t2 = SlotTemplate::from_image(
            1304,
            "今汐",
            None,
            &synthetic_pattern(2, 64, 64),
            48,
            48,
            false,
        );
        let t3 = SlotTemplate::from_image(
            1205,
            "长离",
            None,
            &synthetic_pattern(3, 64, 64),
            48,
            48,
            false,
        );
        let templates = [t1, t2, t3];

        // 模拟略带压缩噪点的输入槽位，应准确命中 1304
        let mut query = synthetic_pattern(2, 91, 91).to_rgb8();
        for px in query.pixels_mut() {
            px[0] = px[0].saturating_add(4);
            px[1] = px[1].saturating_sub(3);
        }
        let (matched, score) = match_slot_best(&query, &templates, 48, 48, 0.10).unwrap();
        assert_eq!(matched.id, 1304);
        assert!(score > 0.90, "expected high similarity, got {score}");

        // 纯黑与平灰空位均应被正确识别为空
        let black = RgbImage::from_pixel(48, 48, Rgb([10, 12, 14]));
        assert!(match_slot_best(&black, &templates, 48, 48, 0.10).is_none());

        let gray = RgbImage::from_pixel(71, 71, Rgb([92, 95, 98]));
        assert!(is_gray_slot(&gray, 71, 71, 35.0));
    }

    #[test]
    fn safe_crop_pads_out_of_bounds_edges_cleanly() {
        let src = RgbImage::from_pixel(20, 20, Rgb([200, 150, 100]));
        let crop = safe_crop_rgb(&src, -5, 10, 16, 16);
        assert_eq!(crop.dimensions(), (16, 16));
        assert_eq!(*crop.get_pixel(0, 0), Rgb([0, 0, 0]));
        assert_eq!(*crop.get_pixel(5, 0), Rgb([200, 150, 100]));
        assert_eq!(*crop.get_pixel(5, 15), Rgb([0, 0, 0]));
    }
}
