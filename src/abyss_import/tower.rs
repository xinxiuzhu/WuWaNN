//! 逆境深塔（深境区）16:9 游戏内分享图识别器与战绩记录组装。
//!
//! 几何布局以 1747×983 分享图为基准按比例缩放：
//! - 6 行 × 3 列共 18 个圆形角色槽位（71×71 混合匹配 + 灰槽空位过滤）；
//! - 每行左侧 3 枚三角印记星标通过 RGB 均值亮度判定点亮数量（0–3 星）；
//! - 右下角特征码区域可选送交云端 OCR，OCR 不可用或未识别时静默回退到用户当前绑定 UID。

use std::io::Cursor;

use anyhow::Result;
use image::{RgbImage, imageops::FilterType};

use super::{
    matcher::{is_gray_slot, match_slot_best, safe_crop_rgb},
    slash::extract_nine_digit_uid,
    templates::{AbyssTemplateSet, TOWER_AVATAR_SIZE},
};
use crate::{
    card_import::ocr::OcrDocument,
    integrations::kuro::{
        KuroTowerArea, KuroTowerDifficulty, KuroTowerFloor, KuroTowerRecord, KuroTowerRole,
    },
    utils::error_reply::user_ensure,
};

const REF_W: f64 = 1747.0;
const REF_H: f64 = 983.0;
const REF_SLOT_W: f64 = 71.0;
const REF_SLOT_H: f64 = 71.0;
const RESO_THRESHOLD: f64 = 0.10;
const EMPTY_LUMA_STD_THRESHOLD: f64 = 35.0;

const STAR_OFFSET_X: f64 = -126.0;
const STAR_OFFSET_Y: f64 = 25.0;
const STAR_WIDTH: f64 = 24.0;
const STAR_HEIGHT: f64 = 22.0;
const STAR_GAP: f64 = 33.0;
const STAR_BRIGHTNESS_THRESHOLD: f64 = 200.0;

const UID_CROP_REF_X: f64 = 1380.0;
const UID_CROP_REF_Y: f64 = 840.0;

struct TowerRowSpec {
    area_id: u32,
    floor: u32,
    slots: [(f64, f64); 3],
}

const TOWER_ROWS: [TowerRowSpec; 6] = [
    // 左塔：残响之塔 第 4 层
    TowerRowSpec {
        area_id: 1,
        floor: 4,
        slots: [(937.0, 386.0), (1020.0, 386.0), (1103.0, 386.0)],
    },
    // 右塔：回音之塔 第 4 层
    TowerRowSpec {
        area_id: 3,
        floor: 4,
        slots: [(937.0, 526.0), (1020.0, 526.0), (1103.0, 526.0)],
    },
    // 中塔：深境之塔 第 1–4 层
    TowerRowSpec {
        area_id: 2,
        floor: 1,
        slots: [(1397.0, 386.0), (1480.0, 386.0), (1563.0, 386.0)],
    },
    TowerRowSpec {
        area_id: 2,
        floor: 2,
        slots: [(1397.0, 486.0), (1480.0, 486.0), (1563.0, 486.0)],
    },
    TowerRowSpec {
        area_id: 2,
        floor: 3,
        slots: [(1397.0, 586.0), (1480.0, 586.0), (1563.0, 586.0)],
    },
    TowerRowSpec {
        area_id: 2,
        floor: 4,
        slots: [(1397.0, 686.0), (1480.0, 686.0), (1563.0, 686.0)],
    },
];

/// 单行深塔关卡的星数与出战角色识别结果。
#[derive(Clone, Debug, PartialEq)]
pub struct MatchedTowerRow {
    pub area_id: u32,
    pub floor: u32,
    pub stars: u32,
    pub role_ids: Vec<u32>,
}

/// 整张深塔分享图的完整识别结果。
#[derive(Clone, Debug, PartialEq)]
pub struct TowerAnalysis {
    pub rows: Vec<MatchedTowerRow>,
}

impl TowerAnalysis {
    /// 计算深境区总印记星数（左右塔若第 4 层有星则按常规默认补齐前 3 层 9 星）。
    pub fn total_stars(&self) -> u32 {
        let mut left = 0u32;
        let mut mid = 0u32;
        let mut right = 0u32;
        for row in &self.rows {
            match row.area_id {
                1 => left = if row.stars > 0 { 9 + row.stars } else { 0 },
                2 => mid += row.stars,
                3 => right = if row.stars > 0 { 9 + row.stars } else { 0 },
                _ => {}
            }
        }
        left + mid + right
    }
}

/// 校验深塔分享图比例，并执行 6 行印记星数检测与 18 个圆形角色槽位匹配。
pub fn analyze_tower_image(rgb: &RgbImage, templates: &AbyssTemplateSet) -> Result<TowerAnalysis> {
    let (iw, ih) = rgb.dimensions();
    user_ensure!(iw >= 320 && ih >= 180, "深塔分享图分辨率过低，请发送原图。");
    let aspect = iw as f64 / ih as f64;
    user_ensure!(
        (1.45..=2.15).contains(&aspect),
        "图片比例与深塔分享图不符，请发送游戏内完整的 16:9 逆境深塔分享图。"
    );
    user_ensure!(
        !templates.circle_avatars.is_empty(),
        "本地尚未缓存角色头像素材，请先由管理员执行一次 ww更新资源。"
    );

    let sx = iw as f64 / REF_W;
    let sy = ih as f64 / REF_H;
    let slot_w = (REF_SLOT_W * sx).round().max(1.0) as u32;
    let slot_h = (REF_SLOT_H * sy).round().max(1.0) as u32;

    let mut rows = Vec::with_capacity(TOWER_ROWS.len());
    let mut total_roles = 0usize;
    let mut total_stars = 0u32;

    for spec in &TOWER_ROWS {
        let stars = detect_row_stars(rgb, spec.slots[0].0, spec.slots[0].1, sx, sy);
        let mut role_ids = Vec::with_capacity(3);
        for &(rx, ry) in &spec.slots {
            let x = (rx * sx).round() as i32;
            let y = (ry * sy).round() as i32;
            let sub = safe_crop_rgb(rgb, x, y, slot_w, slot_h);
            if is_gray_slot(
                &sub,
                TOWER_AVATAR_SIZE.0,
                TOWER_AVATAR_SIZE.1,
                EMPTY_LUMA_STD_THRESHOLD,
            ) {
                continue;
            }
            if let Some((tpl, _score)) = match_slot_best(
                &sub,
                &templates.circle_avatars,
                TOWER_AVATAR_SIZE.0,
                TOWER_AVATAR_SIZE.1,
                RESO_THRESHOLD,
            ) && !role_ids.contains(&tpl.id)
            {
                role_ids.push(tpl.id);
            }
        }
        total_roles += role_ids.len();
        total_stars += stars;
        rows.push(MatchedTowerRow {
            area_id: spec.area_id,
            floor: spec.floor,
            stars,
            role_ids,
        });
    }

    user_ensure!(
        total_roles > 0 || total_stars > 0,
        "未在截图中识别到深塔出战阵容或星级，请确认发送的是完整的游戏内逆境深塔分享图。"
    );

    Ok(TowerAnalysis { rows })
}

/// 裁剪深塔分享图右下角特征码区域供可选 OCR 校验。
pub fn prepare_tower_uid_crop(rgb: &RgbImage) -> Result<Vec<u8>> {
    let (iw, ih) = rgb.dimensions();
    let crop_x = (UID_CROP_REF_X * iw as f64 / REF_W).floor().max(0.0) as i32;
    let crop_y = (UID_CROP_REF_Y * ih as f64 / REF_H).floor().max(0.0) as i32;
    let crop_w = (iw as i32 - crop_x).max(1) as u32;
    let crop_h = (ih as i32 - crop_y).max(1) as u32;

    let mut cropped = safe_crop_rgb(rgb, crop_x, crop_y, crop_w, crop_h);
    if crop_w < 600 && crop_w * 2 <= 2000 && crop_h * 2 <= 2000 {
        cropped = image::imageops::resize(&cropped, crop_w * 2, crop_h * 2, FilterType::Lanczos3);
    }
    let mut png_bytes = Vec::new();
    cropped.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)?;
    Ok(png_bytes)
}

/// 从深塔右下角 OCR 文档中提取 9 位特征码。
pub fn parse_tower_uid_ocr(doc: &OcrDocument) -> Option<String> {
    for line in &doc.lines {
        if let Some(uid) = extract_nine_digit_uid(&line.text) {
            return Some(uid);
        }
    }
    None
}

/// 组装可供现有 `tower_card` 直接渲染的 `KuroTowerRecord`（深境区三塔）。
pub fn build_tower_record(analysis: &TowerAnalysis) -> KuroTowerRecord {
    let mut left_floors = Vec::new();
    let mut mid_floors = Vec::new();
    let mut right_floors = Vec::new();

    let mut left_star = 0u32;
    let mut mid_star = 0u32;
    let mut right_star = 0u32;

    for row in &analysis.rows {
        if row.stars == 0 && row.role_ids.is_empty() {
            continue;
        }
        let roles: Vec<KuroTowerRole> = row
            .role_ids
            .iter()
            .map(|&id| KuroTowerRole {
                role_id: Some(id),
                icon_url: Some(format!("resources/avatar/avatar_{id}.png")),
                additional_fields: Default::default(),
            })
            .collect();
        let floor = KuroTowerFloor {
            floor: Some(row.floor),
            pic_url: None,
            star: Some(row.stars),
            role_list: Some(roles),
            additional_fields: Default::default(),
        };
        match row.area_id {
            1 => {
                left_star = if row.stars > 0 { 9 + row.stars } else { 0 };
                left_floors.push(floor);
            }
            2 => {
                mid_star += row.stars;
                mid_floors.push(floor);
            }
            3 => {
                right_star = if row.stars > 0 { 9 + row.stars } else { 0 };
                right_floors.push(floor);
            }
            _ => {}
        }
    }

    let areas = vec![
        KuroTowerArea {
            area_id: Some(1),
            area_name: Some("残响之塔".to_owned()),
            star: Some(left_star),
            max_star: Some(12),
            floor_list: Some(left_floors),
            additional_fields: Default::default(),
        },
        KuroTowerArea {
            area_id: Some(2),
            area_name: Some("深境之塔".to_owned()),
            star: Some(mid_star),
            max_star: Some(12),
            floor_list: Some(mid_floors),
            additional_fields: Default::default(),
        },
        KuroTowerArea {
            area_id: Some(3),
            area_name: Some("回音之塔".to_owned()),
            star: Some(right_star),
            max_star: Some(12),
            floor_list: Some(right_floors),
            additional_fields: Default::default(),
        },
    ];

    KuroTowerRecord {
        is_unlock: Some(true),
        season_end_time: None,
        difficulty_list: Some(vec![KuroTowerDifficulty {
            difficulty: Some(3),
            difficulty_name: Some("深境区".to_owned()),
            tower_area_list: Some(areas),
            additional_fields: Default::default(),
        }]),
        additional_fields: Default::default(),
    }
}

fn detect_row_stars(rgb: &RgbImage, first_role_rx: f64, first_role_ry: f64, sx: f64, sy: f64) -> u32 {
    let mut stars = 0u32;
    let sw = (STAR_WIDTH * sx).round().max(1.0) as u32;
    let sh = (STAR_HEIGHT * sy).round().max(1.0) as u32;
    for i in 0..3 {
        let rx = first_role_rx + STAR_OFFSET_X + STAR_GAP * f64::from(i);
        let ry = first_role_ry + STAR_OFFSET_Y;
        let x = (rx * sx).round() as i32;
        let y = (ry * sy).round() as i32;
        let sub = safe_crop_rgb(rgb, x, y, sw, sh);
        let total = (sub.width() as usize * sub.height() as usize).max(1) as f64;
        let sum: f64 = sub
            .pixels()
            .map(|px| f64::from(px[0]) + f64::from(px[1]) + f64::from(px[2]))
            .sum();
        if sum / total > STAR_BRIGHTNESS_THRESHOLD {
            stars += 1;
        }
    }
    stars
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    #[test]
    fn detects_lit_stars_accurately_for_each_count() {
        let mut img = RgbImage::from_pixel(1747, 983, Rgb([20, 20, 24]));
        // 在第 0 行（残响之塔 4 层，first_role = 937, 386）点亮前 2 枚星标
        for i in 0..2 {
            let x0 = (937.0 + STAR_OFFSET_X + STAR_GAP * f64::from(i)).round() as u32;
            let y0 = (386.0 + STAR_OFFSET_Y).round() as u32;
            for dy in 0..22 {
                for dx in 0..24 {
                    img.put_pixel(x0 + dx, y0 + dy, Rgb([235, 205, 115]));
                }
            }
        }
        assert_eq!(detect_row_stars(&img, 937.0, 386.0, 1.0, 1.0), 2);
        // 第 1 行未点亮应返回 0 星
        assert_eq!(detect_row_stars(&img, 937.0, 526.0, 1.0, 1.0), 0);
    }

    #[test]
    fn builds_full_deep_tower_record_from_rows() {
        let analysis = TowerAnalysis {
            rows: vec![
                MatchedTowerRow {
                    area_id: 1,
                    floor: 4,
                    stars: 3,
                    role_ids: vec![1409, 1304],
                },
                MatchedTowerRow {
                    area_id: 3,
                    floor: 4,
                    stars: 3,
                    role_ids: vec![1205],
                },
                MatchedTowerRow {
                    area_id: 2,
                    floor: 1,
                    stars: 3,
                    role_ids: vec![1409],
                },
                MatchedTowerRow {
                    area_id: 2,
                    floor: 2,
                    stars: 3,
                    role_ids: vec![1304],
                },
                MatchedTowerRow {
                    area_id: 2,
                    floor: 3,
                    stars: 3,
                    role_ids: vec![1205],
                },
                MatchedTowerRow {
                    area_id: 2,
                    floor: 4,
                    stars: 3,
                    role_ids: vec![1205, 1304, 1409],
                },
            ],
        };
        assert_eq!(analysis.total_stars(), 36);
        let record = build_tower_record(&analysis);
        let diff = &record.difficulty_list.as_ref().unwrap()[0];
        assert_eq!(diff.difficulty_name.as_deref(), Some("深境区"));
        let areas = diff.tower_area_list.as_ref().unwrap();
        assert_eq!(areas.len(), 3);
        assert_eq!(areas[0].star, Some(12));
        assert_eq!(areas[1].star, Some(12));
        assert_eq!(areas[2].star, Some(12));
    }
}
