//! 终焉矩阵（奇点扩张）游戏内多张截图识别、增量合并与战绩记录组装。
//!
//! 识别流程：
//! 1. 按矩阵队伍卡片特有的深蓝灰底色（HSV 阈值）执行快速连通分量检测，定位图中全部队伍条；
//! 2. 在每条队伍块内定位竖直灰线分隔符，切出 3 个圆形角色槽与 1 个增益图标槽完成模板匹配；
//! 3. 每张截图仅裁剪右侧队伍区+右下角特征码提交一次云端 OCR，按坐标归属每条队伍的编号、轮次、首领进度与得分；
//! 4. 跨多图去重并按队号与本地已有当期记录增量合并，生成可供 `matrix_card` 与本地榜单直接复用的结构。

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Cursor,
};

use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use image::{Rgb, RgbImage, imageops::FilterType};
use serde_json::Value;

use super::{
    matcher::{is_gray_slot, match_slot_best, safe_crop_rgb},
    slash::extract_nine_digit_uid,
    templates::{AbyssTemplateSet, MATRIX_BUFF_SIZE, TOWER_AVATAR_SIZE},
};
use crate::{
    card_import::ocr::OcrDocument,
    charinfo::CharacterSummary,
    database::challenge_rank::{
        ChallengeRankBuff, ChallengeRankInput, ChallengeRankKind, ChallengeRankRole,
        ChallengeRankTeam,
    },
    integrations::kuro::{KuroMatrixBuff, KuroMatrixMode, KuroMatrixRecord, KuroMatrixRole, KuroMatrixTeam},
    utils::error_reply::user_ensure,
};

const EMPTY_LUMA_STD_THRESHOLD: f64 = 35.0;
const RESO_THRESHOLD: f64 = 0.10;
const BUFF_THRESHOLD: f64 = 0.15;
const SINGULARITY_MODE_ID: u32 = 1;

/// 图像检测出的单条矩阵队伍卡片原始几何与图标匹配结果。
#[derive(Clone, Debug)]
pub struct DetectedMatrixRow {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
    pub gray_bar_x: u32,
    pub role_ids: Vec<u32>,
    pub buff: Option<MatchedMatrixBuff>,
    pub is_empty: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchedMatrixBuff {
    pub id: Option<u32>,
    pub name: String,
    pub icon_path: Option<String>,
}

/// 单张矩阵截图提交给 OCR 的右半区裁剪与坐标反算参数。
#[derive(Clone, Debug)]
pub struct MatrixOcrCrop {
    pub png_bytes: Vec<u8>,
    pub orig_w: u32,
    pub orig_h: u32,
    pub crop_x: u32,
    pub crop_y: u32,
    pub scale: f64,
}

/// 单张矩阵截图的图像检测结果（包含全部队伍行与单次 OCR 裁剪包）。
#[derive(Clone, Debug)]
pub struct MatrixImageDetection {
    pub rows: Vec<DetectedMatrixRow>,
    pub ocr_crop: MatrixOcrCrop,
}

/// 结合 OCR 文本完成解析的单支矩阵队伍。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedMatrixTeam {
    pub team_num: u32,
    pub round: Option<u32>,
    pub pass_boss: Option<u32>,
    pub boss_count: Option<u32>,
    pub score: u64,
    pub role_ids: Vec<u32>,
    pub buff: Option<MatchedMatrixBuff>,
    pub is_empty: bool,
}

/// 从单张矩阵截图 OCR 得到的队伍列表与可选特征码。
#[derive(Clone, Debug, Default)]
pub struct ParsedMatrixImage {
    pub uid: Option<String>,
    pub teams: Vec<ParsedMatrixTeam>,
}

/// 在单张矩阵截图中检测队伍条、匹配 3 角色圆头像与增益图标，并准备单次 OCR 裁剪图。
pub fn detect_matrix_image(
    rgb: &RgbImage,
    templates: &AbyssTemplateSet,
) -> Result<MatrixImageDetection> {
    let (iw, ih) = rgb.dimensions();
    user_ensure!(iw >= 480 && ih >= 270, "矩阵截图分辨率过低，请发送原图。");
    user_ensure!(
        !templates.circle_avatars.is_empty(),
        "本地尚未缓存角色头像素材，请先由管理员执行一次 ww更新资源。"
    );

    let normalized = normalize_hover_gray(rgb);
    let blocks = find_matrix_team_blocks(&normalized);
    user_ensure!(
        !blocks.is_empty(),
        "未在截图中检测到终焉矩阵队伍列表，请发送完整的游戏内奇点扩张界面截图。"
    );

    let mut rows = Vec::with_capacity(blocks.len());
    let mut min_x = iw;
    let mut min_y = ih;
    for &(x0, y0, x1, y1) in &blocks {
        let bw = x1.saturating_sub(x0);
        let bh = y1.saturating_sub(y0);
        if bw < iw / 3 || bh < 24 {
            continue;
        }
        min_x = min_x.min(x0);
        min_y = min_y.min(y0);

        let block_rgb = safe_crop_rgb(&normalized, x0 as i32, y0 as i32, bw, bh);
        let start_x = ((159 * bh) / 122).min(bw.saturating_sub(1));
        let gray_bar_x = find_gray_divider(&block_rgb, start_x, bh, bw);

        // 切出 3 个等宽圆形角色槽位。
        let pad_right = ((bh as f64) * 0.10).round() as u32;
        let reso_end = gray_bar_x.saturating_sub(pad_right).max(start_x + 3);
        let reso_span = reso_end.saturating_sub(start_x);
        let slot_w = (reso_span / 3).max(1);

        let mut role_ids = Vec::with_capacity(3);
        let mut empty_slots = 0usize;
        for slot_idx in 0..3 {
            let sx = start_x + slot_w * slot_idx;
            let sub = safe_crop_rgb(&block_rgb, sx as i32, 0, slot_w, bh);
            if is_gray_slot(
                &sub,
                TOWER_AVATAR_SIZE.0,
                TOWER_AVATAR_SIZE.1,
                EMPTY_LUMA_STD_THRESHOLD,
            ) {
                empty_slots += 1;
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

        // 匹配分隔线右侧增益图标。
        let buff = if !templates.matrix_buffs.is_empty() {
            let buff_x0 = gray_bar_x.saturating_add((27 * bh) / 122);
            let buff_size = ((75 * bh) / 122).max(12);
            let buff_y0 = bh.saturating_sub(buff_size) / 2;
            let buff_sub = safe_crop_rgb(
                &block_rgb,
                buff_x0 as i32,
                buff_y0 as i32,
                buff_size,
                buff_size,
            );
            match_slot_best(
                &buff_sub,
                &templates.matrix_buffs,
                MATRIX_BUFF_SIZE.0,
                MATRIX_BUFF_SIZE.1,
                BUFF_THRESHOLD,
            )
            .map(|(tpl, _)| MatchedMatrixBuff {
                id: (tpl.id > 0).then_some(tpl.id),
                name: tpl.name.clone(),
                icon_path: tpl.icon_path.clone(),
            })
        } else {
            None
        };

        rows.push(DetectedMatrixRow {
            x0,
            y0,
            x1,
            y1,
            gray_bar_x,
            is_empty: role_ids.is_empty() || empty_slots == 3,
            role_ids,
            buff,
        });
    }

    user_ensure!(
        !rows.is_empty(),
        "未在截图中定位到有效的矩阵队伍行，请发送完整的游戏内奇点扩张界面截图。"
    );

    let crop_x = min_x.saturating_sub(12);
    let crop_y = min_y.saturating_sub(12);
    let crop_w = iw.saturating_sub(crop_x).max(1);
    let crop_h = ih.saturating_sub(crop_y).max(1);

    let mut cropped = safe_crop_rgb(rgb, crop_x as i32, crop_y as i32, crop_w, crop_h);
    let scale = if crop_w < 900 && crop_w * 2 <= 2600 && crop_h * 2 <= 2600 {
        cropped = image::imageops::resize(&cropped, crop_w * 2, crop_h * 2, FilterType::Lanczos3);
        2.0
    } else {
        1.0
    };
    let mut png_bytes = Vec::new();
    cropped.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)?;

    Ok(MatrixImageDetection {
        rows,
        ocr_crop: MatrixOcrCrop {
            png_bytes,
            orig_w: iw,
            orig_h: ih,
            crop_x,
            crop_y,
            scale,
        },
    })
}

/// 将单张截图的 OCR 文档映射回每条矩阵队伍行，提取队号、轮次、首领数、单队积分与右下角特征码。
pub fn parse_matrix_ocr(
    detection: &MatrixImageDetection,
    doc: &OcrDocument,
) -> ParsedMatrixImage {
    let crop = &detection.ocr_crop;
    let mut uid: Option<String> = None;

    // 预计算每条 OCR 文本在原图中的中心坐标。
    let lines: Vec<(f64, f64, &str)> = doc
        .lines
        .iter()
        .filter_map(|line| {
            let text = line.text.trim();
            if text.is_empty() {
                return None;
            }
            let cx = (line.bbox[0] + line.bbox[2]) * 0.5;
            let cy = (line.bbox[1] + line.bbox[3]) * 0.5;
            let img_x = f64::from(crop.crop_x) + cx / crop.scale;
            let img_y = f64::from(crop.crop_y) + cy / crop.scale;
            Some((img_x, img_y, text))
        })
        .collect();

    // 1. 提取右下角 9 位特征码。
    for &(ix, iy, text) in &lines {
        if ix >= f64::from(crop.orig_w) * 0.72 && iy >= f64::from(crop.orig_h) * 0.86
            && let Some(found) = extract_nine_digit_uid(text)
        {
            uid = Some(found);
            break;
        }
    }

    // 2. 逐行匹配每条队伍块的队号与右侧战报文本。
    let mut teams = Vec::new();
    let mut last_team_num = 0u32;

    for row in &detection.rows {
        let bh = f64::from(row.y1.saturating_sub(row.y0).max(1));
        let bw = f64::from(row.x1.saturating_sub(row.x0).max(1));
        let y_min = f64::from(row.y0) - bh * 0.12;
        let y_max = f64::from(row.y1) + bh * 0.12;
        let num_split_x = f64::from(row.x0) + (158.0 * bh / 122.0);
        let right_zone_x = f64::from(row.x0) + f64::from(row.gray_bar_x) + (90.0 * bh / 122.0);
        let score_zone_x = f64::from(row.x0) + bw * 0.72;

        let mut parsed_team_num: Option<u32> = None;
        let mut round: Option<u32> = None;
        let mut pass_boss: Option<u32> = None;
        let mut boss_count: Option<u32> = None;
        let mut score: Option<u64> = None;
        let mut fallback_right_score: Option<u64> = None;

        for &(ix, iy, text) in &lines {
            if iy < y_min || iy > y_max || ix < f64::from(row.x0) - 16.0 || ix > f64::from(row.x1) + 24.0
            {
                continue;
            }
            if ix <= num_split_x {
                if parsed_team_num.is_none() {
                    parsed_team_num = parse_team_number(text);
                }
                continue;
            }
            if ix >= right_zone_x {
                if round.is_none() {
                    round = parse_round_number(text);
                }
                if pass_boss.is_none()
                    && let Some((pass, total)) = parse_boss_fraction(text)
                {
                    pass_boss = Some(pass);
                    boss_count = Some(total);
                }
                if let Some(s) = parse_explicit_plus_score(text) {
                    score = Some(score.map_or(s, |prev| prev.max(s)));
                } else if ix >= score_zone_x
                    && let Some(s) = parse_plain_score(text)
                {
                    fallback_right_score = Some(fallback_right_score.map_or(s, |prev| prev.max(s)));
                }
            }
        }

        let final_score = score.or(fallback_right_score);
        let has_progress = round.is_some() || pass_boss.is_some() || final_score.is_some();

        let team_num = match parsed_team_num {
            Some(n) => n,
            None if last_team_num > 0 && has_progress => last_team_num + 1,
            None => continue,
        };
        last_team_num = team_num;

        // 空队伍（如列表底部的 `10·` 待出战栏）保留标记用于清理旧槽位。
        if row.is_empty || !has_progress {
            teams.push(ParsedMatrixTeam {
                team_num,
                round: None,
                pass_boss: None,
                boss_count: None,
                score: 0,
                role_ids: Vec::new(),
                buff: None,
                is_empty: true,
            });
            continue;
        }

        teams.push(ParsedMatrixTeam {
            team_num,
            round,
            pass_boss,
            boss_count,
            score: final_score.unwrap_or(0),
            role_ids: row.role_ids.clone(),
            buff: row.buff.clone(),
            is_empty: false,
        });
    }

    ParsedMatrixImage { uid, teams }
}

/// 将本次多图识别出的队伍按队号增量合并到本地已有当期矩阵记录，并重新汇总总分与进度。
pub fn merge_and_build_matrix_record(
    existing: Option<&KuroMatrixRecord>,
    incoming_teams: &[ParsedMatrixTeam],
) -> Result<KuroMatrixRecord> {
    let mut by_num: BTreeMap<u32, KuroMatrixTeam> = BTreeMap::new();

    if let Some(prev) = existing
        && let Some(mode) = prev
            .mode_details
            .as_deref()
            .and_then(|modes| modes.iter().find(|m| m.mode_id == Some(SINGULARITY_MODE_ID)))
    {
        for (idx, team) in mode.teams.as_deref().unwrap_or_default().iter().enumerate() {
            let num = team
                .additional_fields
                .get("teamNum")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .filter(|&v| v > 0)
                .unwrap_or((idx + 1) as u32);
            by_num.insert(num, team.clone());
        }
    }

    // 同一批多图里按出现顺序覆盖：后图遇到相同队号（例如翻页重叠的第 05 队）覆盖前者。
    let mut empty_nums = BTreeSet::new();
    let mut clean_incoming: BTreeMap<u32, &ParsedMatrixTeam> = BTreeMap::new();
    for team in incoming_teams {
        if team.team_num == 0 || team.team_num > 99 {
            continue;
        }
        if team.is_empty {
            empty_nums.insert(team.team_num);
            clean_incoming.remove(&team.team_num);
        } else {
            empty_nums.remove(&team.team_num);
            clean_incoming.insert(team.team_num, team);
        }
    }

    // 校验波次非递减，丢弃明显错乱的倒退轮次条目。
    let mut last_round = 0u32;
    for (&team_num, team) in &clean_incoming {
        let wave = team.round.unwrap_or(0);
        if wave > 0 && wave < last_round {
            tracing::warn!(team_num, wave, last_round, "矩阵队伍轮次倒退，已跳过该异常条目");
            continue;
        }
        if wave > 0 {
            last_round = wave;
        }
        let roles: Vec<KuroMatrixRole> = team
            .role_ids
            .iter()
            .map(|&id| KuroMatrixRole {
                role_id: Some(id),
                icon_url: Some(format!("resources/avatar/avatar_{id}.png")),
                additional_fields: Default::default(),
            })
            .collect();
        let buffs = team.buff.as_ref().map(|b| {
            vec![KuroMatrixBuff {
                buff_icon: b.icon_path.clone(),
                buff_id: b.id,
                buff_name: Some(b.name.clone()),
                desc: None,
                additional_fields: Default::default(),
            }]
        });
        let mut extra = BTreeMap::new();
        extra.insert("teamNum".to_owned(), Value::from(team_num));
        by_num.insert(
            team_num,
            KuroMatrixTeam {
                boss_count: team.boss_count,
                buffs,
                pass_boss: team.pass_boss,
                role_icons: None,
                role_list: Some(roles),
                round: team.round,
                score: Some(team.score),
                additional_fields: extra,
            },
        );
    }

    for num in empty_nums {
        by_num.remove(&num);
    }

    let merged_teams: Vec<KuroMatrixTeam> = by_num
        .into_values()
        .filter(|t| {
            t.role_list
                .as_deref()
                .is_some_and(|roles| !roles.is_empty())
        })
        .collect();

    user_ensure!(
        !merged_teams.is_empty(),
        "未能识别出有效的矩阵出战队伍，请确认发送的是清晰的奇点扩张战绩截图。"
    );

    let total_score: u64 = merged_teams.iter().filter_map(|t| t.score).sum();
    let max_round = merged_teams.iter().filter_map(|t| t.round).max();
    let last_team = merged_teams.last();
    let pass_boss = last_team.and_then(|t| t.pass_boss);
    let boss_count = last_team.and_then(|t| t.boss_count);

    Ok(KuroMatrixRecord {
        end_time: None,
        is_unlock: Some(true),
        mode_details: Some(vec![KuroMatrixMode {
            boss_count,
            has_record: Some(true),
            is_unlock: Some(true),
            mode_id: Some(SINGULARITY_MODE_ID),
            pass_boss,
            rank: None,
            round: max_round,
            score: Some(total_score),
            teams: Some(merged_teams),
            additional_fields: Default::default(),
        }]),
        additional_fields: Default::default(),
    })
}

/// 将矩阵本地记录投影为本地排行榜输入，满足 `validate_input` 全部完整性约束。
pub fn build_matrix_rank_input(
    record: &KuroMatrixRecord,
    period: String,
    observed_at: DateTime<Utc>,
    roster: &[CharacterSummary],
    player_name: Option<String>,
) -> Result<ChallengeRankInput> {
    let mode = record
        .mode_details
        .as_deref()
        .and_then(|modes| modes.iter().find(|m| m.mode_id == Some(SINGULARITY_MODE_ID)))
        .ok_or_else(|| anyhow::anyhow!("矩阵记录缺少奇点扩张模式数据"))?;
    let teams = mode
        .teams
        .as_deref()
        .filter(|list| !list.is_empty())
        .ok_or_else(|| anyhow::anyhow!("矩阵记录缺少有效队伍"))?;

    let mut highest = 0usize;
    for (idx, team) in teams.iter().enumerate().skip(1) {
        if team.score.unwrap_or(0) > teams[highest].score.unwrap_or(0) {
            highest = idx;
        }
    }

    let projected: Vec<Option<ChallengeRankTeam>> = teams
        .iter()
        .map(|t| {
            let roles = t.role_list.as_ref().map(|list| {
                list.iter()
                    .map(|r| {
                        let cached = r
                            .role_id
                            .and_then(|id| roster.iter().find(|c| c.role_id == id));
                        ChallengeRankRole {
                            role_id: r.role_id,
                            level: cached.map(|c| c.level),
                            chain: cached.and_then(|c| c.chain_unlock_num),
                            icon_url: r.icon_url.clone(),
                        }
                    })
                    .collect()
            });
            let buffs = t.buffs.as_ref().map(|list| {
                list.iter()
                    .map(|b| ChallengeRankBuff {
                        id: b.buff_id,
                        quality: None,
                        name: b.buff_name.clone(),
                        description: b.desc.clone(),
                        icon_url: b.buff_icon.clone(),
                    })
                    .collect()
            });
            Some(ChallengeRankTeam {
                score: Some(t.score.unwrap_or(0)),
                buffs,
                roles,
                role_icons: None,
                boss_count: t.boss_count,
                pass_boss: t.pass_boss,
                round: t.round,
            })
        })
        .collect();

    let has_role = projected[highest]
        .as_ref()
        .and_then(|t| t.roles.as_ref())
        .is_some_and(|roles| roles.iter().any(|r| r.role_id.is_some_and(|id| id > 0)));
    ensure!(has_role, "矩阵最高队伍缺少已识别角色");

    let highest_score = teams[highest].score.unwrap_or(0);
    let total_score = mode
        .score
        .unwrap_or_else(|| teams.iter().filter_map(|t| t.score).sum());

    Ok(ChallengeRankInput {
        kind: ChallengeRankKind::Matrix,
        period,
        region: 1,
        difficulty: None,
        name: player_name,
        score: total_score,
        rank_level: None,
        source_end_time: None,
        observed_at,
        team_count: Some(u32::try_from(projected.len())?),
        highest_team_index: Some(highest),
        highest_team_score: Some(highest_score),
        teams: projected,
        expected_revision: None,
    })
}

/// 推算当前矩阵排行版本标识（形如 `3.7`）。
pub fn default_matrix_period() -> String {
    crate::rank::SOURCE_RANK_VERSION
        .split('.')
        .take(2)
        .collect::<Vec<_>>()
        .join(".")
}

fn to_hsv(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let rf = f64::from(r) / 255.0;
    let gf = f64::from(g) / 255.0;
    let bf = f64::from(b) / 255.0;
    let max_val = rf.max(gf).max(bf);
    let min_val = rf.min(gf).min(bf);
    let diff = max_val - min_val;
    let h = if diff <= 1e-9 {
        0.0
    } else if (max_val - rf).abs() <= 1e-9 {
        (60.0 * ((gf - bf) / diff) + 360.0) % 360.0
    } else if (max_val - gf).abs() <= 1e-9 {
        (60.0 * ((bf - rf) / diff) + 120.0) % 360.0
    } else {
        (60.0 * ((rf - gf) / diff) + 240.0) % 360.0
    };
    let s = if max_val <= 1e-9 {
        0.0
    } else {
        (diff / max_val) * 100.0
    };
    let v = max_val * 100.0;
    (h, s, v)
}

fn is_team_bg_color(r: u8, g: u8, b: u8) -> bool {
    let (h, s, v) = to_hsv(r, g, b);
    (195.0..215.0).contains(&h) && (17.0..30.0).contains(&s) && (25.0..40.0).contains(&v)
}

fn normalize_hover_gray(src: &RgbImage) -> RgbImage {
    let mut out = src.clone();
    for px in out.pixels_mut() {
        let (h, s, v) = to_hsv(px[0], px[1], px[2]);
        if (203.0..=207.0).contains(&h) && (21.0..=25.0).contains(&s) && (48.0..=52.0).contains(&v)
        {
            *px = Rgb([61, 72, 80]);
        }
    }
    out
}

fn find_matrix_team_blocks(img: &RgbImage) -> Vec<(u32, u32, u32, u32)> {
    let (w, h) = img.dimensions();
    let total = (w as usize) * (h as usize);
    let min_pixels = ((total as f64 / (1920.0 * 1080.0)) * 5000.0)
        .round()
        .clamp(1200.0, 5000.0) as usize;

    let mut mask = vec![false; total];
    for (y, row) in img.enumerate_rows() {
        let base = (y as usize) * (w as usize);
        for (x, _, px) in row {
            if is_team_bg_color(px[0], px[1], px[2]) {
                mask[base + x as usize] = true;
            }
        }
    }

    let mut visited = vec![false; total];
    let mut raw_blocks: Vec<(u32, u32, u32, u32)> = Vec::new();
    let mut stack: Vec<(u32, u32)> = Vec::new();
    let dirs: [(i32, i32); 12] = [
        (0, 1),
        (0, -1),
        (1, 0),
        (-1, 0),
        (0, 2),
        (0, -2),
        (2, 0),
        (-2, 0),
        (0, 3),
        (0, -3),
        (3, 0),
        (-3, 0),
    ];

    for y in 0..h {
        for x in 0..w {
            let idx = (y as usize) * (w as usize) + x as usize;
            if !mask[idx] || visited[idx] {
                continue;
            }
            visited[idx] = true;
            stack.clear();
            stack.push((x, y));
            let (mut min_x, mut min_y, mut max_x, mut max_y) = (x, y, x, y);
            let mut count = 0usize;

            while let Some((cx, cy)) = stack.pop() {
                count += 1;
                min_x = min_x.min(cx);
                min_y = min_y.min(cy);
                max_x = max_x.max(cx);
                max_y = max_y.max(cy);
                for &(dx, dy) in &dirs {
                    let nx = cx as i32 + dx;
                    let ny = cy as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                        continue;
                    }
                    let nidx = (ny as usize) * (w as usize) + nx as usize;
                    if mask[nidx] && !visited[nidx] {
                        visited[nidx] = true;
                        stack.push((nx as u32, ny as u32));
                    }
                }
            }

            if count >= min_pixels {
                raw_blocks.push((min_x, min_y, max_x + 1, max_y + 1));
            }
        }
    }

    if raw_blocks.is_empty() {
        return Vec::new();
    }

    // 合并同一水平带内的左右碎片。
    let mut used = vec![false; raw_blocks.len()];
    let mut merged: Vec<(u32, u32, u32, u32)> = Vec::new();
    for i in 0..raw_blocks.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let (mut x0, y0, mut x1, y1) = raw_blocks[i];
        for j in (i + 1)..raw_blocks.len() {
            if used[j] {
                continue;
            }
            let (xx0, yy0, xx1, yy1) = raw_blocks[j];
            if y0.abs_diff(yy0) <= 4 && y1.abs_diff(yy1) <= 4 {
                x0 = x0.min(xx0);
                x1 = x1.max(xx1);
                used[j] = true;
            }
        }
        if x1.saturating_sub(x0) >= w / 3 {
            merged.push((x0, y0, x1, y1));
        }
    }

    if merged.is_empty() {
        return Vec::new();
    }

    // 以中位行高为基准修正顶部/底部略微裁切的队伍行，过滤截断超过 45% 的半截行。
    let mut heights: Vec<u32> = merged.iter().map(|b| b.3 - b.1).collect();
    heights.sort_unstable();
    let median_h = heights[heights.len() / 2];

    let mut final_blocks = Vec::with_capacity(merged.len());
    for (x0, y0, x1, y1) in merged {
        let bh = y1 - y0;
        if bh * 100 < median_h * 55 {
            continue;
        }
        let (ny0, ny1) = if bh + 2 < median_h {
            if y0 < h / 2 {
                (y1.saturating_sub(median_h), y1)
            } else {
                (y0, (y0 + median_h).min(h))
            }
        } else {
            (y0, y1)
        };
        final_blocks.push((x0, ny0, x1, ny1));
    }

    final_blocks.sort_by_key(|b| b.1);
    final_blocks
}

fn find_gray_divider(block: &RgbImage, start_x: u32, bh: u32, bw: u32) -> u32 {
    let search_end = (bh * 5).min(bw);
    for x in start_x..search_end {
        let mut count = 0u32;
        for y in 0..bh {
            let px = block.get_pixel(x, y);
            let (h, s, v) = to_hsv(px[0], px[1], px[2]);
            if (200.0..300.0).contains(&h) && (5.0..15.0).contains(&s) && (40.0..60.0).contains(&v)
            {
                count += 1;
            }
        }
        if count > bh / 4 {
            return x;
        }
    }
    // 压缩噪点导致未命中竖线时按标准几何比例兜底。
    ((537 * bh) / 122).min(bw.saturating_sub(1))
}

fn parse_team_number(text: &str) -> Option<u32> {
    let digits: String = text
        .trim()
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if digits.is_empty() || digits.len() > 2 {
        return None;
    }
    digits.parse::<u32>().ok().filter(|&n| (1..=99).contains(&n))
}

fn parse_round_number(text: &str) -> Option<u32> {
    let cleaned = text.replace(' ', "");
    // 支持简体「第2轮」、繁体「第2輪」、英文「Round 2」/「Wave 2」。
    if let Some(pos) = cleaned.find('第') {
        let tail = &cleaned[pos + '第'.len_utf8()..];
        let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
        let rest = &tail[digits.len()..];
        if !digits.is_empty() && (rest.starts_with('轮') || rest.starts_with('輪')) {
            return digits.parse::<u32>().ok().filter(|&n| n > 0 && n <= 99);
        }
    }
    let lower = cleaned.to_ascii_lowercase();
    for prefix in ["round", "wave"] {
        if let Some(pos) = lower.find(prefix) {
            let tail = &lower[pos + prefix.len()..];
            let digits: String = tail
                .chars()
                .skip_while(|c| !c.is_ascii_digit())
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if !digits.is_empty() {
                return digits.parse::<u32>().ok().filter(|&n| n > 0 && n <= 99);
            }
        }
    }
    None
}

fn parse_boss_fraction(text: &str) -> Option<(u32, u32)> {
    let cleaned = text.replace(' ', "");
    let (left, right) = cleaned.split_once('/')?;
    let a: String = left
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    let b: String = right.chars().take_while(|c| c.is_ascii_digit()).collect();
    let pass = a.parse::<u32>().ok()?;
    let total = b.parse::<u32>().ok()?;
    (total > 0 && total <= 20 && pass <= total).then_some((pass, total))
}

fn parse_explicit_plus_score(text: &str) -> Option<u64> {
    let cleaned = text.replace([',', '，', ' '], "");
    let markers = ['+', '＋', '△', '▲', '▽', '◈', '◆', '▼', '⬡', '⬢'];
    let pos = cleaned.find(|c| markers.contains(&c))?;
    let tail = &cleaned[pos..];
    let digits: String = tail
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if digits.is_empty() || digits.len() > 6 {
        return None;
    }
    digits.parse::<u64>().ok()
}

fn parse_plain_score(text: &str) -> Option<u64> {
    let cleaned = text.replace([',', '，', ' '], "");
    if cleaned.contains('/') || cleaned.contains('第') || cleaned.contains('轮') || cleaned.contains('輪') {
        return None;
    }
    if cleaned.len() < 3 || cleaned.len() > 6 || !cleaned.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    cleaned.parse::<u64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card_import::ocr::OcrLine;

    #[test]
    fn detects_matrix_team_blocks_and_parses_positioned_ocr() {
        // 构造 1280×720 模拟矩阵截图，包含两条标准深蓝灰队伍条（01、02）与右下角特征码。
        let mut img = RgbImage::from_pixel(1280, 720, Rgb([18, 20, 26]));
        let row_bg = Rgb([61, 72, 80]); // HSV ≈ (205, 23.75, 31.37)，精确落在检测色域内
        let bar_color = Rgb([124, 122, 134]); // 灰线分隔符
        for &(y0, y1) in &[(160u32, 240u32), (255u32, 335u32)] {
            for y in y0..y1 {
                for x in 560..1210 {
                    img.put_pixel(x, y, row_bg);
                }
                for x in 910..914 {
                    img.put_pixel(x, y, bar_color);
                }
            }
        }
        let blocks = find_matrix_team_blocks(&img);
        assert_eq!(blocks.len(), 2, "应检测到 2 条矩阵队伍块");
        assert_eq!(blocks[0].0, 560);
        assert_eq!(blocks[0].1, 160);

        let detection = MatrixImageDetection {
            rows: vec![
                DetectedMatrixRow {
                    x0: 560,
                    y0: 160,
                    x1: 1210,
                    y1: 240,
                    gray_bar_x: 350,
                    role_ids: vec![1409, 1304, 1205],
                    buff: Some(MatchedMatrixBuff {
                        id: Some(101),
                        name: "终焉协奏".into(),
                        icon_path: Some("resources/matrix_buffs/101__终焉协奏.png".into()),
                    }),
                    is_empty: false,
                },
                DetectedMatrixRow {
                    x0: 560,
                    y0: 255,
                    x1: 1210,
                    y1: 335,
                    gray_bar_x: 350,
                    role_ids: vec![1506, 1603],
                    buff: None,
                    is_empty: false,
                },
            ],
            ocr_crop: MatrixOcrCrop {
                png_bytes: Vec::new(),
                orig_w: 1280,
                orig_h: 720,
                crop_x: 548,
                crop_y: 148,
                scale: 1.0,
            },
        };

        let doc = OcrDocument {
            width: 732,
            height: 572,
            lines: vec![
                OcrLine {
                    text: "01·".into(),
                    bbox: [24.0, 40.0, 62.0, 68.0],
                    confidence: Some(0.99),
                },
                OcrLine {
                    text: "第1轮".into(),
                    bbox: [480.0, 26.0, 530.0, 48.0],
                    confidence: Some(0.99),
                },
                OcrLine {
                    text: "2/5".into(),
                    bbox: [485.0, 56.0, 525.0, 78.0],
                    confidence: Some(0.99),
                },
                OcrLine {
                    text: "+10492".into(),
                    bbox: [560.0, 42.0, 645.0, 66.0],
                    confidence: Some(0.99),
                },
                OcrLine {
                    text: "02·".into(),
                    bbox: [24.0, 135.0, 62.0, 163.0],
                    confidence: Some(0.99),
                },
                OcrLine {
                    text: "第2轮".into(),
                    bbox: [480.0, 120.0, 530.0, 142.0],
                    confidence: Some(0.99),
                },
                OcrLine {
                    text: "3/5".into(),
                    bbox: [485.0, 152.0, 525.0, 174.0],
                    confidence: Some(0.99),
                },
                OcrLine {
                    text: "+16366".into(),
                    bbox: [560.0, 138.0, 645.0, 162.0],
                    confidence: Some(0.99),
                },
                OcrLine {
                    text: "特征码: 801795693".into(),
                    bbox: [520.0, 530.0, 700.0, 558.0],
                    confidence: Some(0.98),
                },
            ],
        };

        let parsed = parse_matrix_ocr(&detection, &doc);
        assert_eq!(parsed.uid.as_deref(), Some("801795693"));
        assert_eq!(parsed.teams.len(), 2);
        assert_eq!(parsed.teams[0].team_num, 1);
        assert_eq!(parsed.teams[0].round, Some(1));
        assert_eq!(parsed.teams[0].pass_boss, Some(2));
        assert_eq!(parsed.teams[0].boss_count, Some(5));
        assert_eq!(parsed.teams[0].score, 10492);
        assert_eq!(parsed.teams[1].team_num, 2);
        assert_eq!(parsed.teams[1].score, 16366);
    }

    #[test]
    fn incrementally_merges_matrix_teams_and_builds_valid_rank_input() {
        let first_batch = vec![
            ParsedMatrixTeam {
                team_num: 1,
                round: Some(1),
                pass_boss: Some(2),
                boss_count: Some(5),
                score: 10492,
                role_ids: vec![1409, 1304],
                buff: None,
                is_empty: false,
            },
            ParsedMatrixTeam {
                team_num: 2,
                round: Some(1),
                pass_boss: Some(3),
                boss_count: Some(5),
                score: 7257,
                role_ids: vec![1205],
                buff: None,
                is_empty: false,
            },
        ];
        let rec1 = merge_and_build_matrix_record(None, &first_batch).unwrap();

        // 第二批补传第 3 队并刷新第 2 队分数，同时声明第 4 队为空。
        let second_batch = vec![
            ParsedMatrixTeam {
                team_num: 2,
                round: Some(1),
                pass_boss: Some(4),
                boss_count: Some(5),
                score: 9800,
                role_ids: vec![1205, 1506],
                buff: None,
                is_empty: false,
            },
            ParsedMatrixTeam {
                team_num: 3,
                round: Some(2),
                pass_boss: Some(5),
                boss_count: Some(5),
                score: 38448,
                role_ids: vec![1603, 1409, 1304],
                buff: None,
                is_empty: false,
            },
            ParsedMatrixTeam {
                team_num: 4,
                round: None,
                pass_boss: None,
                boss_count: None,
                score: 0,
                role_ids: Vec::new(),
                buff: None,
                is_empty: true,
            },
        ];
        let rec2 = merge_and_build_matrix_record(Some(&rec1), &second_batch).unwrap();
        let mode = &rec2.mode_details.as_ref().unwrap()[0];
        assert_eq!(mode.score, Some(10492 + 9800 + 38448));
        assert_eq!(mode.teams.as_ref().unwrap().len(), 3);

        let rank_input = build_matrix_rank_input(
            &rec2,
            "3.7".into(),
            Utc::now(),
            &[],
            Some("磨莫宁腿".into()),
        )
        .unwrap();
        assert_eq!(rank_input.highest_team_index, Some(2));
        assert_eq!(rank_input.highest_team_score, Some(38448));
        assert_eq!(rank_input.team_count, Some(3));
    }
}
