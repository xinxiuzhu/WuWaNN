//! 声骸游戏截图多面板拆分、倾角补偿词条配对、官方知识库校准与 Cost 自动推断。
//!
//! 覆盖常见实战截图：
//! - 游戏内声骸详情页、调谐/升级结果页（同行双值优先取右侧最终值）；
//! - 手机斜拍显示器（基于强配对行估算微小水平倾角补偿）；
//! - 单图双声骸左右并排对比、纵向长图多声骸堆叠；
//! - OCR.space 逐字坐标碎片自动同行合并。

use std::collections::BTreeSet;

use crate::{
    card_import::ocr::{OcrDocument, OcrLine},
    catalog::{Catalog, CatalogKind},
    charinfo::model::EchoProperty,
};

/// 数值校准允许的最大相对偏差（12%），防止把无关 OCR 噪声硬凑成知识库极值。
const MAX_VALUE_CORRECTION_RATIO: f64 = 0.12;

/// 规范词条名称（与 `charinfo::scoring::score_key` 严格一致）。
pub const ALL_STAT_NAMES: &[&str] = &[
    "攻击",
    "生命",
    "防御",
    "暴击",
    "暴击伤害",
    "共鸣效率",
    "治疗效果加成",
    "普攻伤害加成",
    "重击伤害加成",
    "共鸣技能伤害加成",
    "共鸣解放伤害加成",
    "气动伤害加成",
    "冷凝伤害加成",
    "热熔伤害加成",
    "导电伤害加成",
    "衍射伤害加成",
    "湮灭伤害加成",
];

/// 单条副词条档位信息（`tier` 从 1 最低档到 `total_tiers` 满档）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SubstatRollInfo {
    pub tier: usize,
    pub total_tiers: usize,
    pub purity_ratio: f64,
}

impl SubstatRollInfo {
    pub fn is_max(self) -> bool {
        self.tier == self.total_tiers
    }
}

/// 从截图中解析出的单件声骸结构化数据。
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedEchoScreenshot {
    pub cost: u8,
    pub cost_from_ocr: Option<u8>,
    pub echo_id: Option<u32>,
    pub echo_name: Option<String>,
    pub sonata_name: Option<String>,
    pub main_props: Vec<EchoProperty>,
    pub sub_props: Vec<EchoProperty>,
}

/// 标准化后的 OCR 文本块（坐标统一为原图像素中心与宽高）。
#[derive(Clone, Debug)]
struct TextBlock {
    text: String,
    x: f64,
    y: f64,
    left: f64,
    right: f64,
    height: f64,
    confidence: f64,
    is_stat_name: bool,
}

#[derive(Clone, Debug)]
struct RawPropPair {
    name: String,
    value: String,
    y: f64,
}

// ──────────────────────────── 官方声骸词条知识库 ────────────────────────────

fn main_slot1_values(cost: u8, stat_name: &str) -> Option<&'static [&'static str]> {
    match cost {
        4 => match stat_name {
            "暴击" => Some(&["22%"]),
            "暴击伤害" => Some(&["44%"]),
            "攻击" => Some(&["33%"]),
            "生命" => Some(&["33%"]),
            "防御" => Some(&["41.8%"]),
            "治疗效果加成" => Some(&["26.4%"]),
            _ => None,
        },
        3 => match stat_name {
            "冷凝伤害加成" | "热熔伤害加成" | "导电伤害加成" | "衍射伤害加成" | "湮灭伤害加成"
            | "气动伤害加成" | "攻击" | "生命" => Some(&["30%"]),
            "共鸣效率" => Some(&["32%"]),
            "防御" => Some(&["38%"]),
            _ => None,
        },
        1 => match stat_name {
            "攻击" | "防御" => Some(&["18%"]),
            "生命" => Some(&["22.8%"]),
            _ => None,
        },
        _ => None,
    }
}

fn main_slot2_spec(cost: u8) -> Option<(&'static str, &'static [&'static str])> {
    match cost {
        4 => Some((
            "攻击",
            &[
                "150", "145", "140", "135", "130", "126", "121", "116", "111", "106", "102", "97",
                "92", "87", "82", "78", "73", "68", "63", "58", "54", "49", "44", "39", "34", "30",
            ],
        )),
        3 => Some((
            "攻击",
            &[
                "100", "96", "93", "90", "87", "84", "80", "77", "74", "71", "68", "64", "61",
                "58", "55", "52", "48", "45", "42", "39", "36", "32", "29", "26", "23", "20",
            ],
        )),
        1 => Some((
            "生命",
            &[
                "2280", "2207", "2134", "2061", "1988", "1915", "1842", "1769", "1696", "1623",
                "1550", "1477", "1404", "1331", "1258", "1185", "1112", "1039", "966", "893",
                "820", "747", "674", "601", "528", "456",
            ],
        )),
        _ => None,
    }
}

/// 副词条官方合法档位池（从高到低降序排列）。
pub fn substat_roll_pool(stat_name: &str, is_percent: bool) -> Option<&'static [&'static str]> {
    match (stat_name, is_percent) {
        ("攻击", true) | ("生命", true) => Some(&[
            "11.6%", "10.9%", "10.1%", "9.4%", "8.6%", "7.9%", "7.1%", "6.4%",
        ]),
        ("攻击", false) => Some(&["60", "50", "40", "30"]),
        ("生命", false) => Some(&["580", "540", "510", "470", "430", "390", "360", "320"]),
        ("防御", true) => Some(&[
            "14.7%", "13.8%", "12.8%", "11.8%", "10.9%", "10%", "9%", "8.1%",
        ]),
        ("防御", false) => Some(&["70", "60", "50", "40"]),
        ("暴击", true) => Some(&[
            "10.5%", "9.9%", "9.3%", "8.7%", "8.4%", "8.1%", "7.5%", "6.9%", "6.3%",
        ]),
        ("暴击伤害", true) => Some(&[
            "21%", "19.8%", "18.6%", "17.4%", "16.2%", "15%", "13.8%", "12.6%",
        ]),
        ("共鸣效率", true) => Some(&[
            "12.4%", "11.6%", "10.8%", "10%", "9.2%", "8.4%", "7.6%", "6.8%",
        ]),
        ("普攻伤害加成" | "重击伤害加成" | "共鸣技能伤害加成" | "共鸣解放伤害加成", true) => {
            Some(&[
                "11.6%", "10.9%", "10.1%", "9.4%", "8.6%", "7.9%", "7.1%", "6.4%",
            ])
        }
        _ => None,
    }
}

/// 查询某副词条在官方档位池中的位置与满值纯度（`tier` 越高越接近满值）。
pub fn substat_roll_info(stat_name: &str, value_text: &str) -> Option<SubstatRollInfo> {
    let is_percent = value_text.contains('%');
    let pool = substat_roll_pool(stat_name, is_percent)?;
    let numeric: f64 = value_text.trim().trim_end_matches('%').parse().ok()?;
    let max_val: f64 = pool.first()?.trim_end_matches('%').parse().ok()?;
    if max_val <= 0.0 {
        return None;
    }
    let best_idx = pool
        .iter()
        .enumerate()
        .filter_map(|(idx, candidate)| {
            let v: f64 = candidate.trim_end_matches('%').parse().ok()?;
            Some((idx, (numeric - v).abs()))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(idx, _)| idx)?;
    let total_tiers = pool.len();
    let tier = total_tiers - best_idx;
    let purity_ratio = (numeric / max_val).clamp(0.0, 1.0);
    Some(SubstatRollInfo {
        tier,
        total_tiers,
        purity_ratio,
    })
}

fn is_percent_only_substat(stat_name: &str) -> bool {
    substat_roll_pool(stat_name, true).is_some() && substat_roll_pool(stat_name, false).is_none()
}

fn is_valid_substat_name(stat_name: &str) -> bool {
    substat_roll_pool(stat_name, true).is_some() || substat_roll_pool(stat_name, false).is_some()
}

// ──────────────────────────── 主解析入口 ────────────────────────────

/// 从 OCR 文档中解析所有声骸面板（支持单件、左右并排对比与纵向多声骸长图）。
pub fn parse_echo_document(
    doc: &OcrDocument,
    user_cost_hint: Option<u8>,
    catalog: Option<&Catalog>,
) -> Vec<ParsedEchoScreenshot> {
    let merged_lines = merge_adjacent_word_boxes(&doc.lines);
    let panels = cluster_echo_panels(&merged_lines, f64::from(doc.width));

    let mut results = Vec::new();
    for panel in panels {
        if let Some(parsed) = parse_single_panel(&panel, user_cost_hint, catalog) {
            results.push(parsed);
        }
    }
    results
}

/// 合并同一行中水平紧邻的碎片词框（如 OCR.space 把中文拆成单字时），保留左右栏与词条/数值间距。
fn merge_adjacent_word_boxes(lines: &[OcrLine]) -> Vec<OcrLine> {
    if lines.is_empty() {
        return Vec::new();
    }
    let mut items: Vec<&OcrLine> = lines
        .iter()
        .filter(|line| {
            !line.text.trim().is_empty()
                && line.bbox[2] > line.bbox[0]
                && line.bbox[3] > line.bbox[1]
        })
        .collect();
    if items.is_empty() {
        return Vec::new();
    }
    items.sort_by(|a, b| {
        let ay = (a.bbox[1] + a.bbox[3]) * 0.5;
        let by = (b.bbox[1] + b.bbox[3]) * 0.5;
        ay.total_cmp(&by)
            .then_with(|| a.bbox[0].total_cmp(&b.bbox[0]))
    });

    // 先按中心 Y 归并到视觉行
    let mut rows: Vec<Vec<&OcrLine>> = Vec::new();
    for line in items {
        let cy = (line.bbox[1] + line.bbox[3]) * 0.5;
        let h = (line.bbox[3] - line.bbox[1]).max(1.0);
        if let Some(last_row) = rows.last_mut() {
            let ref_line = last_row[0];
            let ref_y = (ref_line.bbox[1] + ref_line.bbox[3]) * 0.5;
            let ref_h = (ref_line.bbox[3] - ref_line.bbox[1]).max(1.0);
            if (cy - ref_y).abs() <= h.max(ref_h) * 0.55 {
                last_row.push(line);
                continue;
            }
        }
        rows.push(vec![line]);
    }

    let mut merged = Vec::with_capacity(lines.len());
    for mut row in rows {
        row.sort_by(|a, b| a.bbox[0].total_cmp(&b.bbox[0]));
        let mut groups: Vec<Vec<&OcrLine>> = Vec::new();
        for item in row {
            if let Some(prev_group) = groups.last_mut() {
                let prev = *prev_group.last().unwrap();
                let max_h = (item.bbox[3] - item.bbox[1]).max(prev.bbox[3] - prev.bbox[1]);
                let gap = item.bbox[0] - prev.bbox[2];
                // 仅当间隔足够近（<= 1.15 倍行高）且不是“中文词条 + 右侧数字值”时才合并，
                // 避免把紧邻的属性名与数值粘成一个框。
                let prev_is_cjk = prev.text.chars().any(is_cjk);
                let curr_is_num = is_numeric_token(item.text.trim());
                let threshold = if prev_is_cjk && curr_is_num {
                    max_h * 0.45
                } else {
                    max_h * 1.15
                };
                if gap <= threshold && gap >= -max_h * 0.5 {
                    prev_group.push(item);
                    continue;
                }
            }
            groups.push(vec![item]);
        }

        for group in groups {
            if group.len() == 1 {
                merged.push(group[0].clone());
                continue;
            }
            let mut text = String::new();
            let mut left = f64::INFINITY;
            let mut top = f64::INFINITY;
            let mut right = f64::NEG_INFINITY;
            let mut bottom = f64::NEG_INFINITY;
            let mut conf_sum = 0.0;
            let mut conf_count = 0usize;
            for (idx, part) in group.iter().enumerate() {
                if idx > 0 {
                    let prev_tail = text.chars().last();
                    let next_head = part.text.trim().chars().next();
                    if let (Some(a), Some(b)) = (prev_tail, next_head)
                        && a.is_ascii_alphanumeric()
                        && b.is_ascii_alphanumeric()
                    {
                        text.push(' ');
                    }
                }
                text.push_str(part.text.trim());
                left = left.min(part.bbox[0]);
                top = top.min(part.bbox[1]);
                right = right.max(part.bbox[2]);
                bottom = bottom.max(part.bbox[3]);
                if let Some(c) = part.confidence {
                    conf_sum += c;
                    conf_count += 1;
                }
            }
            merged.push(OcrLine {
                text,
                bbox: [left, top, right, bottom],
                confidence: (conf_count > 0).then(|| conf_sum / conf_count as f64),
            });
        }
    }
    merged
}

/// 将多声骸截图拆分为独立的面板块组（先纵向分段，再横向分列）。
fn cluster_echo_panels(lines: &[OcrLine], img_width: f64) -> Vec<Vec<OcrLine>> {
    let blocks = build_text_blocks(lines);
    let stat_name_count = blocks.iter().filter(|b| b.is_stat_name).count();
    if stat_name_count < 9 {
        return vec![lines.to_vec()];
    }

    // 1. 先按 Y 方向大间隔切分纵向区域
    let mut by_y = blocks.clone();
    by_y.sort_by(|a, b| a.y.total_cmp(&b.y));
    let median_h = median_height(&by_y).max(16.0);
    let y_gap_threshold = (median_h * 3.6).max(95.0);

    let mut regions: Vec<Vec<TextBlock>> = Vec::new();
    let mut start = 0usize;
    for i in 0..by_y.len().saturating_sub(1) {
        if by_y[i + 1].y - by_y[i].y > y_gap_threshold {
            regions.push(by_y[start..=i].to_vec());
            start = i + 1;
        }
    }
    if start < by_y.len() {
        regions.push(by_y[start..].to_vec());
    }

    // 2. 合并被误切开的“头部锚点区 + 属性区”
    let mut merged_regions: Vec<Vec<TextBlock>> = Vec::new();
    let mut i = 0;
    while i < regions.len() {
        let curr = &regions[i];
        if is_echo_overview_region(curr) {
            i += 1;
            continue;
        }
        let curr_names = curr.iter().filter(|b| b.is_stat_name).count();
        if i + 1 < regions.len() {
            let next = &regions[i + 1];
            let next_names = next.iter().filter(|b| b.is_stat_name).count();
            let curr_anchor = has_panel_anchor(curr);
            let next_anchor = has_panel_anchor(next);
            if curr_anchor && curr_names < 3 && next_names >= 3 {
                let mut combined = curr.clone();
                combined.extend(next.iter().cloned());
                merged_regions.push(combined);
                i += 2;
                continue;
            }
            if curr_names >= 3 && !is_echo_panel_region(curr) && next_anchor {
                let mut combined = curr.clone();
                combined.extend(next.iter().cloned());
                merged_regions.push(combined);
                i += 2;
                continue;
            }
        }
        merged_regions.push(curr.clone());
        i += 1;
    }

    let echo_regions: Vec<Vec<TextBlock>> = merged_regions
        .into_iter()
        .filter(|region| {
            let names = region.iter().filter(|b| b.is_stat_name).count();
            names >= 3 && is_echo_panel_region(region)
        })
        .collect();

    if echo_regions.is_empty() {
        return vec![lines.to_vec()];
    }

    // 3. 每个纵向区域内部，基于属性名 X 坐标间隙做左右并排列拆分
    let mut panels: Vec<Vec<OcrLine>> = Vec::new();
    let x_gap_threshold = (img_width * 0.08).max(110.0);

    for region in echo_regions {
        let mut name_blocks: Vec<&TextBlock> = region.iter().filter(|b| b.is_stat_name).collect();
        name_blocks.sort_by(|a, b| a.left.total_cmp(&b.left));

        let mut col_splits = vec![0usize];
        for j in 0..name_blocks.len().saturating_sub(1) {
            if name_blocks[j + 1].left - name_blocks[j].left > x_gap_threshold {
                col_splits.push(j + 1);
            }
        }
        col_splits.push(name_blocks.len());

        let valid_cols: Vec<Vec<&TextBlock>> = col_splits
            .windows(2)
            .filter_map(|w| {
                let slice = &name_blocks[w[0]..w[1]];
                (slice.len() >= 3).then(|| slice.to_vec())
            })
            .collect();

        if valid_cols.len() <= 1 {
            panels.push(region_to_ocr_lines(&region));
            continue;
        }

        // 计算每列的水平边界，将所有文本块（含声骸名、COST、数值、合鸣）分配至所属列
        let col_lefts: Vec<f64> = valid_cols
            .iter()
            .map(|col| col.iter().map(|b| b.left).fold(f64::INFINITY, f64::min))
            .collect();
        let mut col_buckets: Vec<Vec<OcrLine>> = vec![Vec::new(); valid_cols.len()];
        for block in &region {
            let assigned = assign_block_to_column(block, &col_lefts);
            col_buckets[assigned].push(OcrLine {
                text: block.text.clone(),
                bbox: [
                    block.left,
                    block.y - block.height * 0.5,
                    block.right,
                    block.y + block.height * 0.5,
                ],
                confidence: Some(block.confidence),
            });
        }
        for bucket in col_buckets {
            if bucket.len() >= 6 {
                panels.push(bucket);
            }
        }
    }

    if panels.is_empty() {
        vec![lines.to_vec()]
    } else {
        panels
    }
}

fn assign_block_to_column(block: &TextBlock, col_lefts: &[f64]) -> usize {
    // 每一列的管辖范围从略微偏左（容忍图标/装饰）延伸至下一列属性名左侧
    for idx in (0..col_lefts.len()).rev() {
        let boundary = if idx == 0 {
            f64::NEG_INFINITY
        } else {
            col_lefts[idx] - block.height.max(18.0) * 1.4
        };
        if block.left >= boundary {
            return idx;
        }
    }
    0
}

fn region_to_ocr_lines(region: &[TextBlock]) -> Vec<OcrLine> {
    region
        .iter()
        .map(|b| OcrLine {
            text: b.text.clone(),
            bbox: [b.left, b.y - b.height * 0.5, b.right, b.y + b.height * 0.5],
            confidence: Some(b.confidence),
        })
        .collect()
}

fn build_text_blocks(lines: &[OcrLine]) -> Vec<TextBlock> {
    lines
        .iter()
        .filter_map(|line| {
            let conf = line.confidence.unwrap_or(1.0);
            if conf <= 0.65 {
                return None;
            }
            let cleaned = strip_leading_decorations(line.text.trim());
            if cleaned.is_empty() || is_ignored_noise(cleaned) {
                return None;
            }
            if cleaned.chars().count() < 2 && !cleaned.chars().any(|c| c.is_ascii_digit()) {
                return None;
            }
            let normalized = normalize_stat_alias(cleaned);
            let is_stat_name = fuzzy_match_stat(&normalized, 0.72).is_some()
                || split_inline_prop(cleaned).is_some();
            Some(TextBlock {
                text: cleaned.to_owned(),
                x: (line.bbox[0] + line.bbox[2]) * 0.5,
                y: (line.bbox[1] + line.bbox[3]) * 0.5,
                left: line.bbox[0],
                right: line.bbox[2],
                height: (line.bbox[3] - line.bbox[1]).max(1.0),
                confidence: conf,
                is_stat_name,
            })
        })
        .collect()
}

fn median_height(blocks: &[TextBlock]) -> f64 {
    if blocks.is_empty() {
        return 24.0;
    }
    let mut hs: Vec<f64> = blocks.iter().map(|b| b.height).collect();
    hs.sort_by(f64::total_cmp);
    hs[hs.len() / 2]
}

fn has_panel_anchor(blocks: &[TextBlock]) -> bool {
    blocks.iter().any(|b| {
        b.text.contains("COST")
            || b.text.contains("cost")
            || b.text.contains("Lv.25")
            || b.text.contains("+25")
            || b.text.contains("声骸评级")
            || b.text.contains("声骸评分")
            || (b.text.contains('分') && b.text.chars().any(|c| c.is_ascii_digit()))
    })
}

fn is_echo_panel_region(blocks: &[TextBlock]) -> bool {
    let has_rating = blocks
        .iter()
        .any(|b| b.text.contains("声骸评级") || b.text.contains("声骸评分"));
    let has_lv = blocks
        .iter()
        .any(|b| b.text.contains("Lv.25") || b.text.contains("+25"));
    let has_score = blocks
        .iter()
        .any(|b| b.text.contains('分') && b.text.chars().any(|c| c.is_ascii_digit()));
    if has_rating || (has_lv && has_score) {
        return true;
    }
    let has_cost = blocks
        .iter()
        .any(|b| b.text.to_ascii_uppercase().contains("COST"));
    let stat_count = blocks.iter().filter(|b| b.is_stat_name).count();
    (has_cost && stat_count >= 2) || stat_count >= 5
}

fn is_echo_overview_region(blocks: &[TextBlock]) -> bool {
    let has_info = blocks.iter().any(|b| b.text.contains("声骸信息"));
    let has_rating = blocks
        .iter()
        .any(|b| b.text.contains("声骸评级") || b.text.contains("声骸评分"));
    let has_lv = blocks.iter().any(|b| b.text.contains("Lv.25"));
    has_info && !has_rating && !has_lv
}

// ──────────────────────────── 单面板解析与倾角补偿 ────────────────────────────

fn parse_single_panel(
    lines: &[OcrLine],
    user_cost_hint: Option<u8>,
    catalog: Option<&Catalog>,
) -> Option<ParsedEchoScreenshot> {
    let ocr_cost_hint = detect_ocr_cost(lines);
    let pairs = extract_panel_props(lines);
    if pairs.len() < 3 {
        return None;
    }

    let (cost, main_props, sub_props) =
        select_best_cost_match(&pairs, ocr_cost_hint, user_cost_hint)?;
    if main_props.is_empty() || sub_props.is_empty() {
        return None;
    }

    let (echo_id, echo_name, sonata_name) = catalog
        .map(|cat| detect_echo_and_sonata(lines, cat))
        .unwrap_or((None, None, None));

    Some(ParsedEchoScreenshot {
        cost,
        cost_from_ocr: ocr_cost_hint,
        echo_id,
        echo_name,
        sonata_name,
        main_props,
        sub_props,
    })
}

fn detect_ocr_cost(lines: &[OcrLine]) -> Option<u8> {
    for line in lines {
        if line.confidence.unwrap_or(1.0) <= 0.7 {
            continue;
        }
        let upper = line.text.to_ascii_uppercase();
        if let Some(pos) = upper.find("COST") {
            let rest = upper[pos + 4..].trim_start_matches([' ', ':', '：', '.']);
            if let Some(first) = rest.chars().next() {
                match first {
                    '1' => return Some(1),
                    '3' => return Some(3),
                    '4' => return Some(4),
                    _ => {}
                }
            }
        }
    }
    None
}

/// 在声骸详情文本中识别声骸本体与合鸣套装（用于渲染真实声骸图标与套装标）。
fn detect_echo_and_sonata(
    lines: &[OcrLine],
    catalog: &Catalog,
) -> (Option<u32>, Option<String>, Option<String>) {
    let mut skill_y = f64::INFINITY;
    let mut sonata_y = f64::NEG_INFINITY;
    for line in lines {
        let cy = (line.bbox[1] + line.bbox[3]) * 0.5;
        if line.text.contains("声骸技能") {
            skill_y = skill_y.min(cy);
        }
        if line.text.contains("合鸣效果") {
            sonata_y = sonata_y.max(cy);
        }
    }

    // 声骸名称通常出现在声骸技能上方（也可能是“幻形为XXX”里）
    let mut echo_match: Option<(u32, String)> = None;
    let mut sonata_match: Option<String> = None;

    for line in lines {
        let cy = (line.bbox[1] + line.bbox[3]) * 0.5;
        let trimmed = strip_leading_decorations(line.text.trim());
        if trimmed.is_empty() {
            continue;
        }
        if echo_match.is_none() && cy < skill_y {
            let without_phantom = strip_phantom_prefix(trimmed);
            let candidate = without_phantom
                .split(['+', ' ', '（', '('])
                .next()
                .unwrap_or(without_phantom)
                .trim();
            if candidate.chars().count() >= 2
                && let Ok(ids) = catalog.resolve_entry(CatalogKind::Echo, candidate)
                && let Some(&id) = ids.first()
            {
                let name = catalog
                    .entry_for(CatalogKind::Echo, id)
                    .map(|e| e.name.as_str())
                    .unwrap_or(candidate)
                    .to_owned();
                echo_match = Some((id, name));
            }
        }
        if echo_match.is_none()
            && let Some(pos) = trimmed.find("幻形为")
        {
            let tail = &trimmed[pos + "幻形为".len()..];
            let candidate = tail
                .split(['，', ',', '。', ' ', '（', '('])
                .next()
                .unwrap_or("")
                .trim();
            if candidate.chars().count() >= 2
                && let Ok(ids) = catalog.resolve_entry(CatalogKind::Echo, candidate)
                && let Some(&id) = ids.first()
            {
                let name = catalog
                    .entry_for(CatalogKind::Echo, id)
                    .map(|e| e.name.as_str())
                    .unwrap_or(candidate)
                    .to_owned();
                echo_match = Some((id, name));
            }
        }
        if sonata_match.is_none()
            && (sonata_y.is_finite() && cy > sonata_y
                || trimmed.contains("(2/2)")
                || trimmed.contains("（2/2）"))
        {
            let candidate = trimmed
                .split(['(', '（', ' ', '·'])
                .next()
                .unwrap_or(trimmed)
                .trim();
            if candidate.chars().count() >= 3
                && let Ok(ids) = catalog.resolve_entry(CatalogKind::Sonata, candidate)
                && let Some(&id) = ids.first()
            {
                let name = catalog
                    .entry_for(CatalogKind::Sonata, id)
                    .map(|e| e.name.as_str())
                    .unwrap_or(candidate)
                    .to_owned();
                sonata_match = Some(name);
            }
        }
    }

    (
        echo_match.as_ref().map(|(id, _)| *id),
        echo_match.map(|(_, name)| name),
        sonata_match,
    )
}

/// 去除“异相 · / 异相·”异相声骸前缀，避免拆词后把“异相”当成声骸本体名。
fn strip_phantom_prefix(text: &str) -> &str {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("异相") {
        let stripped = rest.trim_start_matches([' ', '·', '•', '・', '.', '-', '—', ':']);
        if !stripped.is_empty() {
            return stripped;
        }
    }
    trimmed
}

fn extract_panel_props(lines: &[OcrLine]) -> Vec<RawPropPair> {
    let mut blocks: Vec<TextBlock> = Vec::new();
    for line in lines {
        let conf = line.confidence.unwrap_or(1.0);
        if conf <= 0.65 {
            continue;
        }
        let cleaned = strip_leading_decorations(line.text.trim());
        if cleaned.is_empty() || is_ignored_noise(cleaned) {
            continue;
        }
        let y = (line.bbox[1] + line.bbox[3]) * 0.5;
        let h = (line.bbox[3] - line.bbox[1]).max(1.0);
        let x = (line.bbox[0] + line.bbox[2]) * 0.5;

        if let Some((name, value)) = split_inline_prop(cleaned) {
            blocks.push(TextBlock {
                text: name,
                x: line.bbox[0] + h * 1.5,
                y,
                left: line.bbox[0],
                right: x,
                height: h,
                confidence: conf,
                is_stat_name: true,
            });
            blocks.push(TextBlock {
                text: value,
                x: line.bbox[2] - h,
                y,
                left: x,
                right: line.bbox[2],
                height: h,
                confidence: conf,
                is_stat_name: false,
            });
            continue;
        }

        let normalized_val = normalize_ocr_value(cleaned);
        let normalized_text = normalize_stat_alias(&normalized_val);
        let is_stat_name = fuzzy_match_stat(&normalized_text, 0.70).is_some();
        blocks.push(TextBlock {
            text: normalized_text,
            x,
            y,
            left: line.bbox[0],
            right: line.bbox[2],
            height: h,
            confidence: conf,
            is_stat_name,
        });
    }

    blocks.sort_by(|a, b| a.y.total_cmp(&b.y));

    // 截断到“声骸技能 / 合鸣效果”之前，避免把技能描述中的百分比误当副词条
    let mut y_cutoff = f64::INFINITY;
    for b in &blocks {
        if b.text.contains("声骸技能")
            || b.text.contains("合鸣效果")
            || b.text.contains("使用声骸")
            || b.text.contains("技能冷却")
        {
            y_cutoff = b.y;
            break;
        }
    }

    // 检测调谐成功 / 升级完成界面（同一行左侧旧值、右侧新值，优先取右侧）
    let prefer_right_value = blocks.iter().any(|b| b.text.contains("调谐成功"))
        || (blocks
            .iter()
            .any(|b| b.text.to_ascii_uppercase().contains("MAX"))
            && blocks
                .iter()
                .any(|b| b.text.to_ascii_lowercase().contains("lv.")));

    let stat_blocks: Vec<TextBlock> = blocks.into_iter().filter(|b| b.y < y_cutoff).collect();

    let mut name_blocks = Vec::new();
    let mut value_blocks = Vec::new();
    for b in stat_blocks {
        if b.is_stat_name {
            name_blocks.push(b);
        } else if is_numeric_token(&b.text) {
            value_blocks.push(b);
        }
    }

    // 估算手机翻拍造成的微小水平倾角 slope = dy / dx（中位数稳健估计）
    let slope = estimate_horizontal_tilt(&name_blocks, &value_blocks);

    let mut pairs = Vec::new();
    let mut used = vec![false; value_blocks.len()];
    for nb in &name_blocks {
        let y_threshold = (nb.height * 1.65).max(20.0);
        let mut candidates: Vec<(f64, f64, usize)> = Vec::new();
        for (idx, vb) in value_blocks.iter().enumerate() {
            if used[idx] {
                continue;
            }
            let dx = vb.x - nb.x;
            if dx < -nb.height * 1.2 {
                continue;
            }
            let expected_y = nb.y + slope * dx;
            let dy = (vb.y - expected_y).abs();
            if dy <= y_threshold {
                candidates.push((dy, dx.abs(), idx));
            }
        }
        if !candidates.is_empty() {
            if prefer_right_value {
                candidates.sort_by(|a, b| value_blocks[b.2].x.total_cmp(&value_blocks[a.2].x));
            } else {
                candidates.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
            }
            let chosen = candidates[0].2;
            used[chosen] = true;
            pairs.push(RawPropPair {
                name: nb.text.clone(),
                value: value_blocks[chosen].text.clone(),
                y: nb.y,
            });
        }
    }

    pairs.sort_by(|a, b| a.y.total_cmp(&b.y));
    pairs
}

fn estimate_horizontal_tilt(name_blocks: &[TextBlock], value_blocks: &[TextBlock]) -> f64 {
    let mut slopes = Vec::new();
    for nb in name_blocks {
        let mut best: Option<(f64, f64)> = None;
        for vb in value_blocks {
            let dx = vb.x - nb.x;
            if dx <= nb.height * 2.0 {
                continue;
            }
            let dy = vb.y - nb.y;
            if dy.abs() <= nb.height * 2.0 {
                let abs_dy = dy.abs();
                if best.is_none_or(|(prev_dy, _)| abs_dy < prev_dy) {
                    best = Some((abs_dy, dy / dx));
                }
            }
        }
        if let Some((_, slope)) = best
            && slope.abs() <= 0.18
        {
            slopes.push(slope);
        }
    }
    if slopes.len() < 3 {
        return 0.0;
    }
    slopes.sort_by(f64::total_cmp);
    slopes[slopes.len() / 2]
}

// ──────────────────────────── Cost 推断与知识库校准 ────────────────────────────

fn select_best_cost_match(
    pairs: &[RawPropPair],
    ocr_cost_hint: Option<u8>,
    user_cost_hint: Option<u8>,
) -> Option<(u8, Vec<EchoProperty>, Vec<EchoProperty>)> {
    let mut order = Vec::with_capacity(3);
    if let Some(c) = user_cost_hint.filter(|c| matches!(c, 1 | 3 | 4)) {
        order.push(c);
    }
    if let Some(c) = ocr_cost_hint.filter(|c| matches!(c, 1 | 3 | 4) && !order.contains(c)) {
        order.push(c);
    }
    for c in [4u8, 3, 1] {
        if !order.contains(&c) {
            order.push(c);
        }
    }

    let mut best: Option<(i32, u8, Vec<EchoProperty>, Vec<EchoProperty>)> = None;
    for cost in order {
        let (main_props, sub_props, main_acc) = match_props_for_cost(pairs, cost);
        if main_props.is_empty() {
            continue;
        }
        let mut rank = (main_props.len() as i32) * 10
            + (sub_props.len() as i32) * 2
            + (main_acc * 6.0).round() as i32;
        if ocr_cost_hint == Some(cost) {
            rank += 6;
        }
        if user_cost_hint == Some(cost) {
            rank += 2;
        }
        if best.as_ref().is_none_or(|b| rank > b.0) {
            best = Some((rank, cost, main_props, sub_props));
        }
    }
    best.map(|(_, cost, main, sub)| (cost, main, sub))
}

fn match_props_for_cost(
    pairs: &[RawPropPair],
    cost: u8,
) -> (Vec<EchoProperty>, Vec<EchoProperty>, f64) {
    let mut main_props = Vec::new();
    let mut main_accuracy = 0.0;

    // 1. 识别主词条（slot1）
    let mut main_idx = None;
    for (idx, pair) in pairs.iter().enumerate() {
        if let Some(canonical) = fuzzy_match_stat(&pair.name, 0.72)
            && main_slot1_values(cost, canonical).is_some()
        {
            main_idx = Some((idx, canonical));
            break;
        }
    }

    if let Some((idx, canonical)) = main_idx
        && let Some(pool) = main_slot1_values(cost, canonical)
        && let Some((corrected, acc)) = snap_to_pool(&pairs[idx].value, pool)
    {
        main_props.push(EchoProperty {
            attribute_name: canonical.to_owned(),
            attribute_value: corrected,
            extra: Default::default(),
        });
        main_accuracy = acc;
    }

    // 2. 识别固定主词条（slot2：4C/3C 固定攻击，1C 固定生命）
    let mut fixed_idx = None;
    if let Some((slot2_name, slot2_pool)) = main_slot2_spec(cost) {
        let min_v: f64 = slot2_pool
            .last()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.0);
        let max_v: f64 = slot2_pool
            .first()
            .and_then(|s| s.parse().ok())
            .unwrap_or(f64::MAX);
        for (idx, pair) in pairs.iter().enumerate() {
            if Some(idx) == main_idx.map(|(i, _)| i) {
                continue;
            }
            if pair.value.contains('%') {
                continue;
            }
            if let Some(canonical) = fuzzy_match_stat(&pair.name, 0.72)
                && canonical == slot2_name
                && let Ok(val) = pair.value.trim().parse::<f64>()
                && val >= min_v * 0.5
                && val <= max_v * 1.5
                && let Some((corrected, _)) = snap_to_pool(&pair.value, slot2_pool)
            {
                fixed_idx = Some(idx);
                main_props.push(EchoProperty {
                    attribute_name: slot2_name.to_owned(),
                    attribute_value: corrected,
                    extra: Default::default(),
                });
                break;
            }
        }
    }

    // 3. 识别最多 5 条副词条（支持百分比互补推断与官方档位校准）
    let mut sub_props = Vec::new();
    let mut seen_sub_keys: BTreeSet<(String, bool)> = BTreeSet::new();
    for (idx, pair) in pairs.iter().enumerate() {
        if Some(idx) == main_idx.map(|(i, _)| i) || Some(idx) == fixed_idx {
            continue;
        }
        if sub_props.len() >= 5 {
            break;
        }
        let Some(canonical) = fuzzy_match_stat(&pair.name, 0.72) else {
            continue;
        };
        if !is_valid_substat_name(canonical) {
            continue;
        }

        let mut is_percent = pair.value.contains('%');
        let mut raw_val = pair.value.trim().to_owned();

        // 攻击 / 生命 / 防御同时有固定与百分比两种形态：互补推断防止 OCR 漏掉或误添 `%`
        if matches!(canonical, "攻击" | "生命" | "防御") {
            let has_pct = seen_sub_keys.contains(&(canonical.to_owned(), true));
            let has_flat = seen_sub_keys.contains(&(canonical.to_owned(), false));
            if !is_percent && has_flat && !has_pct {
                is_percent = true;
                raw_val.push('%');
            } else if is_percent && has_pct && !has_flat {
                is_percent = false;
                raw_val = raw_val.trim_end_matches('%').to_owned();
            } else if !is_percent {
                // 未带 `%` 但数值明显属于百分比区间（如 `9.4`、`10.1` 带小数点）时自动补 `%`
                if raw_val.contains('.') {
                    is_percent = true;
                    raw_val.push('%');
                }
            }
        } else if !is_percent && is_percent_only_substat(canonical) {
            is_percent = true;
            raw_val.push('%');
        }

        if seen_sub_keys.contains(&(canonical.to_owned(), is_percent)) {
            continue;
        }

        let Some(pool) = substat_roll_pool(canonical, is_percent) else {
            continue;
        };
        let Some((corrected, _)) = snap_to_pool(&raw_val, pool) else {
            continue;
        };
        seen_sub_keys.insert((canonical.to_owned(), is_percent));
        sub_props.push(EchoProperty {
            attribute_name: canonical.to_owned(),
            attribute_value: corrected,
            extra: Default::default(),
        });
    }

    (main_props, sub_props, main_accuracy)
}

fn snap_to_pool(ocr_value: &str, pool: &[&str]) -> Option<(String, f64)> {
    let numeric: f64 = ocr_value.trim().trim_end_matches('%').parse().ok()?;
    if !numeric.is_finite() || numeric <= 0.0 {
        return None;
    }
    let mut best: Option<(&str, f64, f64)> = None;
    for &candidate in pool {
        let Ok(cv) = candidate.trim_end_matches('%').parse::<f64>() else {
            continue;
        };
        let diff = (numeric - cv).abs();
        if best.is_none_or(|(_, _, prev_diff)| diff < prev_diff) {
            best = Some((candidate, cv, diff));
        }
    }
    let (candidate, cv, diff) = best?;
    let rel_error = diff / cv.abs().max(1.0);
    if rel_error > MAX_VALUE_CORRECTION_RATIO {
        return None;
    }
    let accuracy = (1.0 - rel_error).clamp(0.0, 1.0);
    Some((candidate.to_owned(), accuracy))
}

// ──────────────────────────── 文本清洗与模糊匹配 ────────────────────────────

fn strip_leading_decorations(text: &str) -> &str {
    text.trim()
        .trim_start_matches([
            '·', '•', '*', '-', '+', '>', '»', ' ', '\t', '★', '☆', '◆', '◇',
        ])
        .trim()
}

fn is_ignored_noise(text: &str) -> bool {
    matches!(
        text,
        "Z" | "C" | "+25" | "简述" | "替换" | "培养" | "卸下" | "声骸推荐"
    )
}

fn normalize_stat_alias(text: &str) -> String {
    let trimmed = text.trim();
    match trimmed {
        "暴击率" | "暴擊" | "暴擊率" => "暴击".into(),
        "暴擊傷害" | "爆伤" | "暴伤" => "暴击伤害".into(),
        "攻擊" | "攻击力" => "攻击".into(),
        "生命值" => "生命".into(),
        "防禦" | "防御力" => "防御".into(),
        "共鳴效率" => "共鸣效率".into(),
        "治疗加成" | "治療效果加成" => "治疗效果加成".into(),
        "普攻加成" | "普攻伤害" | "普攻傷害加成" => "普攻伤害加成".into(),
        "重击加成" | "重击伤害" | "重擊傷害加成" => "重击伤害加成".into(),
        "共鸣技能伤害" | "共鸣技能加成" | "共鳴技能傷害加成" => {
            "共鸣技能伤害加成".into()
        }
        "共鸣解放伤害" | "共鸣解放加成" | "共鳴解放傷害加成" => {
            "共鸣解放伤害加成".into()
        }
        "气动伤害" | "氣動傷害加成" => "气动伤害加成".into(),
        "冷凝伤害" | "冷凝傷害加成" => "冷凝伤害加成".into(),
        "热熔伤害" | "熱熔傷害加成" => "热熔伤害加成".into(),
        "导电伤害" | "導電傷害加成" => "导电伤害加成".into(),
        "衍射伤害" | "衍射傷害加成" => "衍射伤害加成".into(),
        "湮灭伤害" | "湮滅傷害加成" => "湮灭伤害加成".into(),
        other => other.to_owned(),
    }
}

fn normalize_ocr_value(text: &str) -> String {
    let t = text.trim().replace('％', "%");
    if let Some((_, right)) = t.rsplit_once('=') {
        let r = right.trim();
        if is_numeric_token(r) {
            return r.to_owned();
        }
    }
    t
}

fn split_inline_prop(text: &str) -> Option<(String, String)> {
    let t = text.trim().replace('％', "%");
    let value_start = t.find(|c: char| c.is_ascii_digit())?;
    if value_start == 0 {
        return None;
    }
    let raw_name = t[..value_start]
        .trim()
        .trim_end_matches([':', '：', '+', ' ']);
    let raw_val = normalize_ocr_value(&t[value_start..]);
    if !is_numeric_token(&raw_val) {
        return None;
    }
    let normalized = normalize_stat_alias(raw_name);
    let canonical = fuzzy_match_stat(&normalized, 0.72)?;
    Some((canonical.to_owned(), raw_val))
}

fn is_numeric_token(text: &str) -> bool {
    let t = text.trim().trim_end_matches('%');
    !t.is_empty()
        && t.chars().all(|c| c.is_ascii_digit() || c == '.')
        && t.chars().filter(|&c| c == '.').count() <= 1
        && t.chars().any(|c| c.is_ascii_digit())
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF)
}

fn fuzzy_match_stat(text: &str, cutoff: f64) -> Option<&'static str> {
    let cleaned = normalize_stat_alias(text);
    for &candidate in ALL_STAT_NAMES {
        if cleaned == candidate {
            return Some(candidate);
        }
    }
    let mut best: Option<(&'static str, f64)> = None;
    for &candidate in ALL_STAT_NAMES {
        let sim = normalized_similarity(&cleaned, candidate);
        if sim >= cutoff && best.is_none_or(|(_, prev)| sim > prev) {
            best = Some((candidate, sim));
        }
    }
    best.map(|(name, _)| name)
}

fn normalized_similarity(a: &str, b: &str) -> f64 {
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    let max_len = ac.len().max(bc.len());
    if max_len == 0 {
        return 1.0;
    }
    let mut dp = (0..=bc.len()).collect::<Vec<_>>();
    for (i, &ca) in ac.iter().enumerate() {
        let mut prev_diag = dp[0];
        dp[0] = i + 1;
        for (j, &cb) in bc.iter().enumerate() {
            let saved = dp[j + 1];
            let cost = usize::from(ca != cb);
            dp[j + 1] = (dp[j + 1] + 1).min(dp[j] + 1).min(prev_diag + cost);
            prev_diag = saved;
        }
    }
    1.0 - (dp[bc.len()] as f64 / max_len as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, x: f64, y: f64, w: f64, h: f64) -> OcrLine {
        OcrLine {
            text: text.to_owned(),
            bbox: [x, y, x + w, y + h],
            confidence: Some(0.98),
        }
    }

    #[test]
    fn parses_tilted_handheld_calcharo_3c_screenshot() {
        // 模拟 `卡卡罗声骸面板图难题1.jpg`：手机微斜拍 + 3C 导电伤害加成 + 5 副词条
        let tilt = -0.04; // 右侧比左侧略高
        let row = |name: &str, val: &str, y: f64| {
            vec![
                line(name, 310.0, y, 160.0, 28.0),
                line(val, 640.0, y + tilt * 330.0, 90.0, 28.0),
            ]
        };
        let mut lines = vec![
            line("游鳞机枢", 310.0, 120.0, 140.0, 32.0),
            line("COST 3", 310.0, 162.0, 100.0, 24.0),
        ];
        lines.extend(row("导电伤害加成", "30.0%", 210.0));
        lines.extend(row("攻击", "100", 252.0));
        lines.extend(row("+ 暴击", "9.3%", 294.0));
        lines.extend(row("+ 生命", "10.1%", 336.0));
        lines.extend(row("+ 攻击", "8.6%", 378.0));
        lines.extend(row("+ 暴击伤害", "15.0%", 420.0));
        lines.extend(row("+ 共鸣解放伤害加成", "9.4%", 462.0));
        lines.push(line("声骸技能 对策技", 310.0, 520.0, 180.0, 26.0));
        lines.push(line(
            "使用声骸技能，幻形为游鳞机枢",
            310.0,
            560.0,
            320.0,
            24.0,
        ));
        lines.push(line("合鸣效果", 310.0, 700.0, 110.0, 26.0));
        lines.push(line("彻空冥雷 (2/2)", 310.0, 740.0, 170.0, 24.0));

        let doc = OcrDocument {
            width: 1080,
            height: 1440,
            lines,
        };
        let parsed = parse_echo_document(&doc, None, None);
        assert_eq!(parsed.len(), 1);
        let echo = &parsed[0];
        assert_eq!(echo.cost, 3);
        assert_eq!(echo.main_props.len(), 2);
        assert_eq!(echo.main_props[0].attribute_name, "导电伤害加成");
        assert_eq!(echo.main_props[0].attribute_value, "30%");
        assert_eq!(echo.main_props[1].attribute_name, "攻击");
        assert_eq!(echo.main_props[1].attribute_value, "100");
        assert_eq!(echo.sub_props.len(), 5);
        assert_eq!(echo.sub_props[0].attribute_name, "暴击");
        assert_eq!(echo.sub_props[0].attribute_value, "9.3%");
        assert_eq!(echo.sub_props[4].attribute_name, "共鸣解放伤害加成");
        assert_eq!(echo.sub_props[4].attribute_value, "9.4%");
    }

    #[test]
    fn splits_and_parses_side_by_side_dual_1c_echoes() {
        // 模拟 `绯雪双声骸手持拍摄难题.jpeg`：左右并排两件 1C 声骸
        let mut lines = vec![
            // 左列：冰盈舞者
            line("冰盈舞者", 1050.0, 350.0, 140.0, 30.0),
            line("COST 1", 1050.0, 395.0, 90.0, 24.0),
            line("攻击", 1080.0, 445.0, 80.0, 26.0),
            line("18.0%", 1420.0, 445.0, 80.0, 26.0),
            line("生命", 1080.0, 488.0, 80.0, 26.0),
            line("2280", 1420.0, 488.0, 80.0, 26.0),
            line("+ 暴击", 1080.0, 530.0, 90.0, 26.0),
            line("7.5%", 1420.0, 530.0, 75.0, 26.0),
            line("+ 普攻伤害加成", 1080.0, 572.0, 160.0, 26.0),
            line("8.6%", 1420.0, 572.0, 75.0, 26.0),
            line("+ 暴击伤害", 1080.0, 614.0, 120.0, 26.0),
            line("16.2%", 1420.0, 614.0, 80.0, 26.0),
            line("+ 攻击", 1080.0, 656.0, 90.0, 26.0),
            line("9.4%", 1420.0, 656.0, 75.0, 26.0),
            line("+ 防御", 1080.0, 698.0, 90.0, 26.0),
            line("50", 1420.0, 698.0, 55.0, 26.0),
            line("声骸技能", 1050.0, 750.0, 110.0, 24.0),
            // 右列：颤栗战士
            line("颤栗战士", 1560.0, 350.0, 140.0, 30.0),
            line("COST 1", 1560.0, 395.0, 90.0, 24.0),
            line("攻击", 1590.0, 445.0, 80.0, 26.0),
            line("18.0%", 1930.0, 445.0, 80.0, 26.0),
            line("生命", 1590.0, 488.0, 80.0, 26.0),
            line("2280", 1930.0, 488.0, 80.0, 26.0),
            line("+ 生命", 1590.0, 530.0, 90.0, 26.0),
            line("360", 1930.0, 530.0, 65.0, 26.0),
            line("+ 暴击伤害", 1590.0, 572.0, 120.0, 26.0),
            line("15.0%", 1930.0, 572.0, 80.0, 26.0),
            line("+ 暴击", 1590.0, 614.0, 90.0, 26.0),
            line("6.9%", 1930.0, 614.0, 75.0, 26.0),
            line("+ 攻击", 1590.0, 656.0, 90.0, 26.0),
            line("10.9%", 1930.0, 656.0, 80.0, 26.0),
            line("+ 防御", 1590.0, 698.0, 90.0, 26.0),
            line("60", 1930.0, 698.0, 55.0, 26.0),
            line("声骸技能", 1560.0, 750.0, 110.0, 24.0),
        ];
        // 打乱顺序，验证聚类与排序稳定性
        lines.reverse();
        let doc = OcrDocument {
            width: 2048,
            height: 1536,
            lines,
        };
        let parsed = parse_echo_document(&doc, None, None);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].cost, 1);
        assert_eq!(parsed[1].cost, 1);
        assert_eq!(parsed[0].sub_props.len(), 5);
        assert_eq!(parsed[1].sub_props.len(), 5);
    }

    #[test]
    fn merges_ocr_space_character_fragments_and_prefers_right_tuning_value() {
        let lines = vec![
            line("调谐成功", 300.0, 80.0, 140.0, 30.0),
            line("暴", 100.0, 160.0, 24.0, 26.0),
            line("击", 126.0, 160.0, 24.0, 26.0),
            line("18.2%", 340.0, 160.0, 75.0, 26.0),
            line("22.0%", 490.0, 160.0, 75.0, 26.0),
            line("攻击", 100.0, 210.0, 50.0, 26.0),
            line("120", 340.0, 210.0, 55.0, 26.0),
            line("150", 490.0, 210.0, 55.0, 26.0),
            line("暴击", 100.0, 260.0, 50.0, 26.0),
            line("9.9%", 490.0, 260.0, 70.0, 26.0),
            line("暴击伤害", 100.0, 310.0, 100.0, 26.0),
            line("19.8%", 490.0, 310.0, 75.0, 26.0),
            line("攻击", 100.0, 360.0, 50.0, 26.0),
            line("10.1%", 490.0, 360.0, 75.0, 26.0),
        ];
        let doc = OcrDocument {
            width: 800,
            height: 600,
            lines,
        };
        let parsed = parse_echo_document(&doc, None, None);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].cost, 4);
        assert_eq!(parsed[0].main_props[0].attribute_value, "22%");
        assert_eq!(parsed[0].main_props[1].attribute_value, "150");
    }

    #[test]
    fn parses_phantom_3c_with_four_atk_lines() {
        let catalog = Catalog::bundled().unwrap();
        let lines = vec![
            line("异相 · 格洛犸图", 20.0, 18.0, 260.0, 34.0),
            line("+25", 370.0, 18.0, 65.0, 32.0),
            line("COST 3", 28.0, 68.0, 110.0, 26.0),
            line("攻击", 60.0, 132.0, 65.0, 28.0),
            line("30.0%", 360.0, 132.0, 95.0, 28.0),
            line("攻击", 60.0, 184.0, 65.0, 28.0),
            line("100", 390.0, 184.0, 65.0, 28.0),
            line("+ 暴击伤害", 45.0, 236.0, 135.0, 28.0),
            line("15.0%", 360.0, 236.0, 95.0, 28.0),
            line("+ 攻击", 45.0, 288.0, 85.0, 28.0),
            line("50", 410.0, 288.0, 48.0, 28.0),
            line("+ 暴击", 45.0, 340.0, 85.0, 28.0),
            line("8.7%", 375.0, 340.0, 80.0, 28.0),
            line("+ 共鸣解放伤害加成", 45.0, 392.0, 220.0, 28.0),
            line("7.1%", 375.0, 392.0, 80.0, 28.0),
            line("+ 攻击", 45.0, 444.0, 85.0, 28.0),
            line("8.6%", 375.0, 444.0, 80.0, 28.0),
        ];
        let doc = OcrDocument {
            width: 480,
            height: 490,
            lines,
        };
        let parsed = parse_echo_document(&doc, None, Some(&catalog));
        assert_eq!(parsed.len(), 1);
        let echo = &parsed[0];
        assert_eq!(echo.cost, 3);
        assert_eq!(echo.main_props.len(), 2);
        assert_eq!(echo.main_props[0].attribute_name, "攻击");
        assert_eq!(echo.main_props[0].attribute_value, "30%");
        assert_eq!(echo.main_props[1].attribute_name, "攻击");
        assert_eq!(echo.main_props[1].attribute_value, "100");
        assert_eq!(echo.sub_props.len(), 5);
        assert_eq!(echo.sub_props[0].attribute_value, "15%");
        assert_eq!(echo.sub_props[1].attribute_value, "50");
        assert_eq!(echo.sub_props[2].attribute_value, "8.7%");
        assert_eq!(echo.sub_props[3].attribute_value, "7.1%");
        assert_eq!(echo.sub_props[4].attribute_value, "8.6%");
    }
}
