//! 冥歌海墟（无尽湍渊）16:9 游戏内分享图识别器与战绩记录组装。
//!
//! 几何布局以 1747×983 分享图为基准按比例缩放：
//! - 上下半各 3 个方形角色槽位（48×48 混合 NCC + RGB 匹配）与 1 个信物槽位；
//! - 右半区整体裁剪后提交云端 OCR，按归一化参考坐标精准定位总分、上下半积分、信物名兜底文本与 9 位特征码。

use std::io::Cursor;

use anyhow::Result;
use chrono::{DateTime, TimeZone, Utc};
use image::{RgbImage, imageops::FilterType};

use super::{
    matcher::{match_slot_best, safe_crop_rgb},
    templates::{AbyssTemplateSet, SLASH_AVATAR_SIZE, SLASH_TOKEN_SIZE},
};
use crate::{
    card_import::ocr::OcrDocument,
    charinfo::CharacterSummary,
    database::challenge_rank::{
        ChallengeRankBuff, ChallengeRankInput, ChallengeRankKind, ChallengeRankRole,
        ChallengeRankTeam,
    },
    integrations::kuro::{
        KuroSlashChallenge, KuroSlashDifficulty, KuroSlashHalf, KuroSlashRecord, KuroSlashRole,
    },
    utils::error_reply::user_ensure,
};

const REF_W: f64 = 1747.0;
const REF_H: f64 = 983.0;
const REF_SLOT_W: f64 = 91.0;
const REF_SLOT_H: f64 = 91.0;
const RESO_THRESHOLD: f64 = 0.10;
const TOKEN_THRESHOLD: f64 = 0.10;

const HALF_ROLE_SLOTS: [[(f64, f64); 3]; 2] = [
    [(1260.0, 416.0), (1369.0, 416.0), (1478.0, 416.0)],
    [(1260.0, 572.0), (1369.0, 572.0), (1478.0, 572.0)],
];
const HALF_TOKEN_SLOTS: [(f64, f64); 2] = [(1587.0, 416.0), (1587.0, 572.0)];

const OCR_CROP_REF_X: f64 = 800.0;
const OCR_CROP_REF_Y: f64 = 80.0;

/// 冥歌海墟 28 天周期锚点（2026-12-21 04:00 UTC+8 = 2026-12-20 20:00 UTC）。
const SLASH_EPOCH_SECS: i64 = 1_797_796_800;
const SLASH_CYCLE_SECS: i64 = 28 * 86_400;

/// 单个被命中的海墟角色槽位。
#[derive(Clone, Debug, PartialEq)]
pub struct MatchedSlashRole {
    pub role_id: u32,
    pub name: String,
    pub score: f64,
}

/// 单个被命中的海墟信物槽位。
#[derive(Clone, Debug, PartialEq)]
pub struct MatchedSlashToken {
    pub name: String,
    pub icon_path: Option<String>,
    pub score: f64,
}

/// 单半场图像匹配结果。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MatchedSlashHalf {
    pub roles: Vec<MatchedSlashRole>,
    pub token: Option<MatchedSlashToken>,
}

/// 整张海墟分享图的槽位匹配结果。
#[derive(Clone, Debug, PartialEq)]
pub struct SlashSlotMatch {
    pub halves: [MatchedSlashHalf; 2],
}

/// 裁剪并准备送交 OCR 的右半区图片与反算坐标所需的变换参数。
#[derive(Clone, Debug)]
pub struct SlashOcrCrop {
    pub png_bytes: Vec<u8>,
    pub orig_w: u32,
    pub orig_h: u32,
    pub crop_x: i32,
    pub crop_y: i32,
    pub scale: f64,
}

/// 从海墟右半区 OCR 结果中提取的数值与辅助文本。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlashOcrNumbers {
    pub uid: Option<String>,
    pub total_score: Option<u64>,
    pub half_scores: [Option<u64>; 2],
    pub token_labels: [Option<String>; 2],
}

/// 校验海墟分享图比例，并执行上下半 6 个角色槽位与 2 个信物槽位的模板匹配。
pub fn match_slash_slots(
    rgb: &RgbImage,
    templates: &AbyssTemplateSet,
) -> Result<SlashSlotMatch> {
    let (iw, ih) = rgb.dimensions();
    user_ensure!(iw >= 320 && ih >= 180, "海墟分享图分辨率过低，请发送原图。");
    let aspect = iw as f64 / ih as f64;
    user_ensure!(
        (1.45..=2.15).contains(&aspect),
        "图片比例与海墟分享图不符，请发送游戏内完整的 16:9 海墟分享图。"
    );
    user_ensure!(
        !templates.square_avatars.is_empty(),
        "本地尚未缓存角色头像素材，请先由管理员执行一次 ww更新资源。"
    );

    let sx = iw as f64 / REF_W;
    let sy = ih as f64 / REF_H;
    let slot_w = (REF_SLOT_W * sx).round().max(1.0) as u32;
    let slot_h = (REF_SLOT_H * sy).round().max(1.0) as u32;

    let mut halves = [MatchedSlashHalf::default(), MatchedSlashHalf::default()];
    for half_idx in 0..2 {
        let mut seen_roles = Vec::new();
        for &(rx, ry) in &HALF_ROLE_SLOTS[half_idx] {
            let x = (rx * sx).round() as i32;
            let y = (ry * sy).round() as i32;
            let sub = safe_crop_rgb(rgb, x, y, slot_w, slot_h);
            if let Some((tpl, score)) = match_slot_best(
                &sub,
                &templates.square_avatars,
                SLASH_AVATAR_SIZE.0,
                SLASH_AVATAR_SIZE.1,
                RESO_THRESHOLD,
            ) && !seen_roles.contains(&tpl.id)
            {
                seen_roles.push(tpl.id);
                halves[half_idx].roles.push(MatchedSlashRole {
                    role_id: tpl.id,
                    name: tpl.name.clone(),
                    score,
                });
            }
        }

        if !templates.slash_tokens.is_empty() {
            let (tx, ty) = HALF_TOKEN_SLOTS[half_idx];
            let x = (tx * sx).round() as i32;
            let y = (ty * sy).round() as i32;
            let sub = safe_crop_rgb(rgb, x, y, slot_w, slot_h);
            if let Some((tpl, score)) = match_slot_best(
                &sub,
                &templates.slash_tokens,
                SLASH_TOKEN_SIZE.0,
                SLASH_TOKEN_SIZE.1,
                TOKEN_THRESHOLD,
            ) {
                halves[half_idx].token = Some(MatchedSlashToken {
                    name: tpl.name.clone(),
                    icon_path: tpl.icon_path.clone(),
                    score,
                });
            }
        }
    }

    let total_roles = halves[0].roles.len() + halves[1].roles.len();
    user_ensure!(
        total_roles > 0,
        "未在截图中识别到海墟出战角色，请确认发送的是完整的游戏内海墟分享图。"
    );

    Ok(SlashSlotMatch { halves })
}

/// 裁剪海墟分享图右半区（含总分、上下半积分、信物名与特征码），小图自动放大至清晰可读尺寸。
pub fn prepare_slash_ocr_crop(rgb: &RgbImage) -> Result<SlashOcrCrop> {
    let (iw, ih) = rgb.dimensions();
    let crop_x = (OCR_CROP_REF_X * iw as f64 / REF_W).floor().max(0.0) as i32;
    let crop_y = (OCR_CROP_REF_Y * ih as f64 / REF_H).floor().max(0.0) as i32;
    let crop_w = (iw as i32 - crop_x).max(1) as u32;
    let crop_h = (ih as i32 - crop_y).max(1) as u32;

    let mut cropped = safe_crop_rgb(rgb, crop_x, crop_y, crop_w, crop_h);
    let scale = if crop_w < 800 && crop_w * 2 <= 2400 && crop_h * 2 <= 2400 {
        cropped = image::imageops::resize(&cropped, crop_w * 2, crop_h * 2, FilterType::Lanczos3);
        2.0
    } else {
        1.0
    };

    let mut png_bytes = Vec::new();
    cropped.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)?;
    Ok(SlashOcrCrop {
        png_bytes,
        orig_w: iw,
        orig_h: ih,
        crop_x,
        crop_y,
        scale,
    })
}

/// 从右半区 OCR 文档按归一化参考坐标提取特征码、总分、上下半积分及信物名称兜底文本。
pub fn parse_slash_ocr(doc: &OcrDocument, crop: &SlashOcrCrop) -> SlashOcrNumbers {
    let mut best_total: Option<(f64, u64)> = None;
    let mut best_half1: Option<(f64, u64)> = None;
    let mut best_half2: Option<(f64, u64)> = None;
    let mut uid: Option<String> = None;
    let mut token_labels: [Option<String>; 2] = [None, None];

    for line in &doc.lines {
        let text = line.text.trim();
        if text.is_empty() {
            continue;
        }
        let cx = (line.bbox[0] + line.bbox[2]) * 0.5;
        let cy = (line.bbox[1] + line.bbox[3]) * 0.5;
        let img_x = f64::from(crop.crop_x) + cx / crop.scale;
        let img_y = f64::from(crop.crop_y) + cy / crop.scale;
        let ref_x = img_x * REF_W / f64::from(crop.orig_w.max(1));
        let ref_y = img_y * REF_H / f64::from(crop.orig_h.max(1));

        // 1. 底部特征码（9 位数字，排除 8 位达成日期）。
        if uid.is_none() && ref_y >= 780.0 {
            uid = extract_nine_digit_uid(text);
        }

        // 2. 顶部最高积分区域（位于最高轮次上方，约 ref_y 190..300）。
        if (920.0..=1450.0).contains(&ref_x)
            && (185.0..=300.0).contains(&ref_y)
            && let Some(val) = extract_score_number(text)
        {
            let dist = (ref_y - 255.0).abs() + (ref_x - 1250.0).abs() * 0.15;
            let prefer = best_total.is_none_or(|(prev_dist, prev_val)| {
                (val >= 100 && prev_val < 100) || (val >= 100) == (prev_val >= 100) && dist < prev_dist
            });
            if prefer {
                best_total = Some((dist, val));
            }
        }

        // 3. 队伍一积分（位于轮次上方、角色槽位左侧，参考框 1060..1205, 458..485）。
        if (900.0..=1258.0).contains(&ref_x)
            && (420.0..=502.0).contains(&ref_y)
            && let Some(val) = extract_score_number(text)
        {
            let dist = (ref_x - 1132.0).abs() * 0.4 + (ref_y - 471.0).abs();
            if best_half1.is_none_or(|(prev, _)| dist < prev) {
                best_half1 = Some((dist, val));
            }
        }

        // 4. 队伍二积分（参考框 1060..1205, 612..640）。
        if (900.0..=1258.0).contains(&ref_x)
            && (575.0..=658.0).contains(&ref_y)
            && let Some(val) = extract_score_number(text)
        {
            let dist = (ref_x - 1132.0).abs() * 0.4 + (ref_y - 626.0).abs();
            if best_half2.is_none_or(|(prev, _)| dist < prev) {
                best_half2 = Some((dist, val));
            }
        }

        // 5. 信物图标下方文字兜底（当本地尚未采集到对应信物图标模板时仍可展示名称）。
        if (1540.0..=1740.0).contains(&ref_x) {
            if token_labels[0].is_none() && (498.0..=555.0).contains(&ref_y) {
                token_labels[0] = clean_token_label(text);
            } else if token_labels[1].is_none() && (652.0..=710.0).contains(&ref_y) {
                token_labels[1] = clean_token_label(text);
            }
        }
    }

    let mut score1 = best_half1.map(|(_, v)| v);
    let mut score2 = best_half2.map(|(_, v)| v);
    let mut total_score = best_total.map(|(_, v)| v);

    // 交叉补全与校验：若总分与其中一半均被清晰识别，可反推漏识的另一半；若两半俱全则以两半之和为主。
    match (score1, score2, total_score) {
        (Some(s1), Some(s2), _) => {
            total_score = Some(s1.saturating_add(s2));
        }
        (Some(s1), None, Some(t)) if t >= s1 => {
            score2 = Some(t - s1);
        }
        (None, Some(s2), Some(t)) if t >= s2 => {
            score1 = Some(t - s2);
        }
        (Some(s1), None, None) => {
            total_score = Some(s1);
        }
        (None, Some(s2), None) => {
            total_score = Some(s2);
        }
        _ => {}
    }

    SlashOcrNumbers {
        uid,
        total_score,
        half_scores: [score1, score2],
        token_labels,
    }
}

/// 根据无尽湍渊总分计算官方评级。
pub fn endless_rank_for_score(score: u64) -> Option<String> {
    if score == 0 {
        return None;
    }
    let rank = if score >= 5500 {
        "SSS"
    } else if score >= 5000 {
        "SS"
    } else if score >= 4500 {
        "S"
    } else if score >= 4000 {
        "A"
    } else if score >= 3500 {
        "B"
    } else {
        "C"
    };
    Some(rank.to_owned())
}

/// 当本地排行榜尚无同期记录时，按 28 天固定周期推算当前无尽湍渊的赛季结束小时编号。
pub fn estimate_endless_period_hour(now: DateTime<Utc>) -> i64 {
    let now_secs = now.timestamp();
    let cycles = if now_secs < SLASH_EPOCH_SECS {
        0
    } else {
        (now_secs - SLASH_EPOCH_SECS).div_euclid(SLASH_CYCLE_SECS) + 1
    };
    let next_reset_secs = SLASH_EPOCH_SECS + cycles * SLASH_CYCLE_SECS;
    let reset_dt = Utc
        .timestamp_opt(next_reset_secs, 0)
        .single()
        .unwrap_or(now);
    (reset_dt.timestamp_millis() + 1_800_000).div_euclid(3_600_000)
}

/// 组装可供现有 `slash_card` 直接渲染的 `KuroSlashRecord`。
pub fn build_slash_record(
    slots: &SlashSlotMatch,
    numbers: &SlashOcrNumbers,
    season_remaining_ms: Option<i64>,
) -> Result<KuroSlashRecord> {
    let total_score = numbers.total_score.filter(|&s| s > 0).ok_or_else(|| {
        crate::utils::error_reply::user_error(
            "未能从海墟分享图中识别到有效积分，请发送清晰的原始分享图后重试。",
        )
    })?;

    let mut half_list = Vec::with_capacity(2);
    for half_idx in 0..2 {
        let half_match = &slots.halves[half_idx];
        let roles: Vec<KuroSlashRole> = half_match
            .roles
            .iter()
            .map(|r| KuroSlashRole {
                role_id: Some(r.role_id),
                icon_url: Some(format!("resources/avatar/avatar_{}.png", r.role_id)),
                level: None,
                chain: None,
                additional_fields: Default::default(),
            })
            .collect();

        let (buff_name, buff_icon) = match &half_match.token {
            Some(tok) => (Some(tok.name.clone()), tok.icon_path.clone()),
            None => (numbers.token_labels[half_idx].clone(), None),
        };
        let buff_quality = buff_name.as_ref().map(|_| 4);

        half_list.push(Some(KuroSlashHalf {
            buff_description: None,
            buff_icon,
            buff_name,
            buff_quality,
            role_list: Some(roles),
            score: numbers.half_scores[half_idx],
            additional_fields: Default::default(),
        }));
    }

    let challenge = KuroSlashChallenge {
        challenge_id: Some(12),
        challenge_name: Some("无尽湍渊".to_owned()),
        half_list: Some(half_list),
        rank: endless_rank_for_score(total_score),
        score: Some(total_score),
        additional_fields: Default::default(),
    };

    let difficulty = KuroSlashDifficulty {
        all_score: Some(total_score),
        challenge_list: Some(vec![challenge]),
        difficulty: Some(2),
        difficulty_name: Some("再生海域-湍渊".to_owned()),
        home_page_bg: None,
        max_score: Some(4500),
        team_icon: None,
        additional_fields: Default::default(),
    };

    Ok(KuroSlashRecord {
        is_unlock: Some(true),
        season_end_time: season_remaining_ms,
        difficulty_list: Some(vec![difficulty]),
        additional_fields: Default::default(),
    })
}

/// 将已构建的截图海墟记录投影为本地排行榜输入，保证与 `validate_input` 的期次校验严格一致。
pub fn build_endless_rank_input(
    record: &KuroSlashRecord,
    period_hour: i64,
    observed_at: DateTime<Utc>,
    roster: &[CharacterSummary],
    player_name: Option<String>,
) -> Result<ChallengeRankInput> {
    let challenge = record
        .difficulty_list
        .as_deref()
        .and_then(|diffs| diffs.first())
        .and_then(|d| d.challenge_list.as_deref())
        .and_then(|chs| chs.first())
        .ok_or_else(|| anyhow::anyhow!("海墟记录缺少无尽湍渊挑战数据"))?;
    let score = challenge.score.unwrap_or(0);
    let end_millis = period_hour
        .checked_mul(3_600_000)
        .ok_or_else(|| anyhow::anyhow!("海墟期次小时编号溢出"))?;
    let remaining_ms = end_millis - observed_at.timestamp_millis();

    let teams: Vec<Option<ChallengeRankTeam>> = challenge
        .half_list
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|opt_half| {
            opt_half.as_ref().map(|h| {
                let buffs = if h.buff_name.is_some() || h.buff_icon.is_some() {
                    Some(vec![ChallengeRankBuff {
                        id: None,
                        quality: h.buff_quality,
                        name: h.buff_name.clone(),
                        description: h.buff_description.clone(),
                        icon_url: h.buff_icon.clone(),
                    }])
                } else {
                    None
                };
                let roles = h.role_list.as_ref().map(|list| {
                    list.iter()
                        .map(|r| {
                            let cached = r
                                .role_id
                                .and_then(|id| roster.iter().find(|c| c.role_id == id));
                            ChallengeRankRole {
                                role_id: r.role_id,
                                level: r.level.or_else(|| cached.map(|c| c.level)),
                                chain: r
                                    .chain
                                    .or_else(|| cached.and_then(|c| c.chain_unlock_num)),
                                icon_url: r.icon_url.clone(),
                            }
                        })
                        .collect()
                });
                ChallengeRankTeam {
                    score: h.score,
                    buffs,
                    roles,
                    role_icons: None,
                    boss_count: None,
                    pass_boss: None,
                    round: None,
                }
            })
        })
        .collect();

    Ok(ChallengeRankInput {
        kind: ChallengeRankKind::Endless,
        period: period_hour.to_string(),
        region: 12,
        difficulty: Some(2),
        name: player_name,
        score,
        rank_level: challenge.rank.clone(),
        source_end_time: Some(remaining_ms),
        observed_at,
        team_count: u32::try_from(teams.len()).ok(),
        highest_team_index: None,
        highest_team_score: None,
        teams,
        expected_revision: None,
    })
}

fn extract_score_number(text: &str) -> Option<u64> {
    let cleaned = text.replace([',', '，', ' '], "");
    // 排除日期、等级等非分数行。
    if cleaned.contains('/') || cleaned.contains(':') || cleaned.contains("Lv") || cleaned.contains("LV") {
        return None;
    }
    let mut best: Option<u64> = None;
    let mut cur = String::new();
    for ch in cleaned.chars().chain(std::iter::once(' ')) {
        if ch.is_ascii_digit() {
            cur.push(ch);
        } else if !cur.is_empty() {
            if cur.len() <= 5
                && let Ok(v) = cur.parse::<u64>()
                && v <= 99_999
                && best.is_none_or(|prev| v > prev)
            {
                best = Some(v);
            }
            cur.clear();
        }
    }
    best
}

pub(crate) fn extract_nine_digit_uid(text: &str) -> Option<String> {
    let mut cur = String::new();
    for ch in text.chars().chain(std::iter::once(' ')) {
        if ch.is_ascii_digit() {
            cur.push(ch);
        } else {
            if cur.len() == 9 {
                return Some(cur);
            }
            cur.clear();
        }
    }
    None
}

fn clean_token_label(text: &str) -> Option<String> {
    let trimmed = text
        .trim()
        .trim_end_matches(['.', '…', '·'])
        .trim();
    if trimmed.chars().count() < 2
        || trimmed.chars().all(|c| c.is_ascii_digit() || c == '.')
        || trimmed.starts_with("Lv")
        || trimmed.starts_with("LV")
    {
        return None;
    }
    Some(trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card_import::ocr::OcrLine;

    #[test]
    fn parses_positioned_slash_ocr_and_reconciles_scores() {
        let crop = SlashOcrCrop {
            png_bytes: Vec::new(),
            orig_w: 1747,
            orig_h: 983,
            crop_x: 800,
            crop_y: 80,
            scale: 1.0,
        };
        let doc = OcrDocument {
            width: 947,
            height: 903,
            lines: vec![
                OcrLine {
                    text: "9780".into(),
                    bbox: [420.0, 160.0, 500.0, 195.0],
                    confidence: Some(0.99),
                },
                OcrLine {
                    text: "25".into(),
                    bbox: [440.0, 225.0, 480.0, 255.0],
                    confidence: Some(0.99),
                },
                OcrLine {
                    text: "6500".into(),
                    bbox: [300.0, 380.0, 380.0, 405.0],
                    confidence: Some(0.99),
                },
                OcrLine {
                    text: "16".into(),
                    bbox: [320.0, 435.0, 360.0, 460.0],
                    confidence: Some(0.99),
                },
                OcrLine {
                    text: "3280".into(),
                    bbox: [300.0, 535.0, 380.0, 560.0],
                    confidence: Some(0.99),
                },
                OcrLine {
                    text: "那迭浪浮...".into(),
                    bbox: [780.0, 435.0, 890.0, 460.0],
                    confidence: Some(0.95),
                },
                OcrLine {
                    text: "特征码: 801795693".into(),
                    bbox: [700.0, 845.0, 890.0, 875.0],
                    confidence: Some(0.98),
                },
            ],
        };
        let parsed = parse_slash_ocr(&doc, &crop);
        assert_eq!(parsed.uid.as_deref(), Some("801795693"));
        assert_eq!(parsed.total_score, Some(9780));
        assert_eq!(parsed.half_scores, [Some(6500), Some(3280)]);
        assert_eq!(parsed.token_labels[0].as_deref(), Some("那迭浪浮"));
    }

    #[test]
    fn builds_consistent_slash_record_and_rank_input() {
        let slots = SlashSlotMatch {
            halves: [
                MatchedSlashHalf {
                    roles: vec![MatchedSlashRole {
                        role_id: 1409,
                        name: "卡提希娅".into(),
                        score: 0.92,
                    }],
                    token: Some(MatchedSlashToken {
                        name: "那迭浪浮".into(),
                        icon_path: Some("resources/slash_tokens/那迭浪浮.png".into()),
                        score: 0.88,
                    }),
                },
                MatchedSlashHalf {
                    roles: vec![MatchedSlashRole {
                        role_id: 1304,
                        name: "今汐".into(),
                        score: 0.91,
                    }],
                    token: None,
                },
            ],
        };
        let numbers = SlashOcrNumbers {
            uid: Some("801795693".into()),
            total_score: Some(6120),
            half_scores: [Some(3400), Some(2720)],
            token_labels: [None, Some("狂攻者一".into())],
        };
        let now = Utc.with_ymd_and_hms(2027, 1, 2, 12, 0, 0).unwrap();
        let period_hour = estimate_endless_period_hour(now);
        let remaining_ms = period_hour * 3_600_000 - now.timestamp_millis();
        let record = build_slash_record(&slots, &numbers, Some(remaining_ms)).unwrap();
        assert_eq!(record.is_unlock, Some(true));
        let rank_input =
            build_endless_rank_input(&record, period_hour, now, &[], Some("测试漂泊者".into()))
                .unwrap();
        assert_eq!(rank_input.score, 6120);
        assert_eq!(rank_input.rank_level.as_deref(), Some("SSS"));
        let end = rank_input.observed_at.timestamp_millis() + rank_input.source_end_time.unwrap();
        assert_eq!(end.div_euclid(3_600_000).to_string(), rank_input.period);
    }
}
