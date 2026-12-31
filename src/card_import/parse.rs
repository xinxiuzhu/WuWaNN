//! Geometry-aware extraction for the official 16:9 Discord build card.
use super::{
    model::*,
    names::{NameCatalog, stat_id},
    ocr::{OcrDocument, OcrLine},
};
use crate::catalog::CatalogKind;
use anyhow::{Result, ensure};

#[derive(Clone)]
struct Row {
    text: String,
    confidence: Option<f64>,
}
fn rows(doc: &OcrDocument, rect: [f64; 4]) -> Vec<Row> {
    let sx = 1920.0 / f64::from(doc.width);
    let sy = 1080.0 / f64::from(doc.height);
    let mut lines: Vec<_> = doc
        .lines
        .iter()
        .filter(|line| {
            let x = (line.bbox[0] + line.bbox[2]) * 0.5 * sx;
            let y = (line.bbox[1] + line.bbox[3]) * 0.5 * sy;
            x >= rect[0] && x < rect[2] && y >= rect[1] && y < rect[3]
        })
        .collect();
    lines.sort_by(|a, b| {
        ((a.bbox[1] + a.bbox[3]) * 0.5).total_cmp(&((b.bbox[1] + b.bbox[3]) * 0.5))
    });
    let mut grouped: Vec<Vec<&OcrLine>> = vec![];
    for line in lines {
        let y = (line.bbox[1] + line.bbox[3]) * 0.5 * sy;
        if let Some(group) = grouped.last_mut() {
            let center = (group[0].bbox[1] + group[0].bbox[3]) * 0.5 * sy;
            if (y - center).abs() < 12.0 {
                group.push(line);
                continue;
            }
        }
        grouped.push(vec![line]);
    }
    grouped
        .into_iter()
        .map(|mut group| {
            group.sort_by(|a, b| a.bbox[0].total_cmp(&b.bbox[0]));
            Row {
                text: group
                    .iter()
                    .map(|l| l.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
                confidence: group
                    .iter()
                    .filter_map(|l| l.confidence)
                    .min_by(f64::total_cmp),
            }
        })
        .collect()
}
fn combined(doc: &OcrDocument, rect: [f64; 4]) -> Row {
    let r = rows(doc, rect);
    Row {
        text: r
            .iter()
            .map(|r| r.text.as_str())
            .collect::<Vec<_>>()
            .join(" "),
        confidence: r.iter().filter_map(|r| r.confidence).min_by(f64::total_cmp),
    }
}
fn number_tokens(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_ascii_digit() && c != '.')
        .filter(|s| s.bytes().any(|c| c.is_ascii_digit()))
        .collect()
}
fn level(row: &Row) -> Field<u32> {
    let compact = row.text.to_lowercase().replace(' ', "");
    let candidate = compact
        .find("lv")
        .map(|i| &compact[i + 2..])
        .unwrap_or(&compact);
    if let Some(n) = number_tokens(candidate)
        .first()
        .and_then(|s| s.trim_matches('.').parse::<u32>().ok())
        .filter(|n| (1..=90).contains(n))
    {
        Field::observed(n, row.confidence, &row.text)
    } else {
        Field::unknown()
    }
}
fn known_name(names: &NameCatalog, kind: CatalogKind, row: &Row) -> Field<u32> {
    let text = row.text.trim();
    let low = text.to_lowercase();
    let text = low.find("lv").map(|i| text[..i].trim()).unwrap_or(text);
    let ids = names.resolve(kind, text);
    if let [id] = ids.as_slice() {
        Field::observed(*id, row.confidence, &row.text)
    } else {
        Field {
            raw: (!row.text.is_empty()).then(|| row.text.clone()),
            confidence: row.confidence,
            ..Field::unknown()
        }
    }
}

pub fn parse_stat(text: &str) -> Option<ImportStat> {
    let normalized = text.replace('％', "%");
    let start = normalized.find(|c: char| c.is_ascii_digit())?;
    if normalized[..start].trim_end().ends_with('-') {
        return None;
    }
    let name = normalized[..start]
        .trim()
        .trim_matches(|c: char| !c.is_alphanumeric());
    let id = stat_id(name)?;
    let remainder = &normalized[start..];
    let raw_number: String = remainder
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '.' | ','))
        .collect();
    if raw_number.contains(',')
        && (raw_number.contains('.') || raw_number.split(',').skip(1).any(|s| s.len() != 3))
    {
        return None;
    }
    let value = raw_number.replace(',', "").parse::<f64>().ok()?;
    let stat = ImportStat {
        id,
        value,
        unit: if remainder.contains('%') {
            StatUnit::Percent
        } else {
            StatUnit::Flat
        },
    };
    stat.validate().ok()?;
    Some(stat)
}

/// A missing OCR region is unknown, including a potentially empty substat region.
/// Review can explicitly confirm an empty vector without fabricating five rolls.
pub fn parse_card(doc: &OcrDocument, names: &NameCatalog) -> Result<CardDraft> {
    ensure!(doc.width > 0 && doc.height > 0, "OCR 图像尺寸无效");
    let ratio = f64::from(doc.width) / f64::from(doc.height);
    ensure!(
        (1.70..=1.85).contains(&ratio),
        "目前支持完整的横版 Discord 配装卡，请勿裁掉边缘"
    );
    ensure!(doc.lines.len() <= 4096, "OCR 文本框过多");
    let mut card = CardDraft::default();
    let header = combined(doc, [15.0, 0.0, 720.0, 85.0]);
    card.character_id = known_name(names, CatalogKind::Character, &header);
    // Provider word boxes may separate the character and level onto one row.
    let character_rows = rows(doc, [15.0, 0.0, 720.0, 85.0]);
    for row in &character_rows {
        if card.character_id.value.is_none() {
            card.character_id = known_name(names, CatalogKind::Character, row);
        }
    }
    if header.text.to_lowercase().contains("lv") {
        card.character_level = level(&header);
    }
    let uid = combined(doc, [0.0, 106.0, 710.0, 150.0]);
    let ids: Vec<_> = number_tokens(&uid.text)
        .into_iter()
        .filter(|s| (6..=20).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_digit()))
        .collect();
    if let [id] = ids.as_slice() {
        card.uid = Field::observed((*id).to_owned(), uid.confidence, uid.text);
    }
    let weapon_name = combined(doc, [1580.0, 425.0, 1890.0, 496.0]);
    card.weapon.id = known_name(names, CatalogKind::Weapon, &weapon_name);
    card.weapon.level = level(&combined(doc, [1590.0, 498.0, 1860.0, 551.0]));
    for (kind, rect) in [
        (SkillKind::Basic, [1035.0, 175.0, 1185.0, 234.0]),
        (SkillKind::Skill, [810.0, 325.0, 966.0, 388.0]),
        (SkillKind::Liberation, [1240.0, 325.0, 1390.0, 388.0]),
        (SkillKind::Intro, [890.0, 570.0, 1040.0, 635.0]),
        (SkillKind::Forte, [1160.0, 570.0, 1310.0, 635.0]),
    ] {
        if let Some(skill) = card.skills.iter_mut().find(|s| s.kind == kind) {
            let observed = level(&combined(doc, rect));
            if observed.value.is_some_and(|n| n <= 15) {
                skill.level = observed;
            }
        }
    }
    for echo in &mut card.echoes {
        let x = 20.0 + f64::from(echo.slot - 1) * 375.0;
        let cost = combined(doc, [x + 299.0, 651.0, x + 363.0, 714.0]);
        if let Some(n) = number_tokens(&cost.text)
            .first()
            .and_then(|s| s.parse::<u8>().ok())
            .filter(|n| matches!(n, 1 | 3 | 4))
        {
            echo.cost = Field::observed(n, cost.confidence, cost.text);
        }
        let main = combined(doc, [x + 228.0, 714.0, x + 367.0, 807.0]);
        let bottom = rows(doc, [x, 832.0, x + 369.0, 1060.0]);
        if let Some(primary) = parse_stat(&main.text)
            && let Some(secondary) = bottom.first().and_then(|r| parse_stat(&r.text))
        {
            echo.main_stats = Field::observed(
                vec![primary, secondary],
                main.confidence
                    .into_iter()
                    .chain(bottom[0].confidence)
                    .min_by(f64::total_cmp),
                format!("{}; {}", main.text, bottom[0].text),
            );
        }
        let subs: Vec<_> = bottom
            .iter()
            .skip(1)
            .filter_map(|r| parse_stat(&r.text))
            .collect();
        if !subs.is_empty() && subs.len() == bottom.len().saturating_sub(1) && subs.len() <= 5 {
            echo.sub_stats = Field::observed(
                subs,
                bottom
                    .iter()
                    .skip(1)
                    .filter_map(|r| r.confidence)
                    .min_by(f64::total_cmp),
                bottom
                    .iter()
                    .skip(1)
                    .map(|r| r.text.as_str())
                    .collect::<Vec<_>>()
                    .join("; "),
            );
        }
        if echo.main_stats.value.is_none() {
            echo.main_stats.raw = Some(format!(
                "{}; {}",
                main.text,
                bottom.first().map(|row| row.text.as_str()).unwrap_or("")
            ));
            card.warnings.push(format!(
                "echo.{}.main: 主词条识别不完整，需要核对",
                echo.slot
            ));
        }
        if echo.sub_stats.value.is_none() {
            let raw = bottom
                .iter()
                .skip(1)
                .map(|row| row.text.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            echo.sub_stats.raw = (!raw.is_empty()).then_some(raw);
            card.warnings.push(format!(
                "echo.{}.sub: 未确认副词条；确实为空时请明确设为空",
                echo.slot
            ));
        }
    }
    card.warnings
        .push("截图导入不验证账号归属；未显示的共鸣链、突破、谐振和声骸等级保持未知".into());
    Ok(card)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numeric_units_and_four_language_labels() {
        for text in ["攻擊 40", "ATK 40", "攻撃力 40", "攻擊力 40", "공격력 40"] {
            assert_eq!(
                parse_stat(text).unwrap(),
                ImportStat {
                    id: StatId::Atk,
                    value: 40.0,
                    unit: StatUnit::Flat
                }
            );
        }
        assert_eq!(parse_stat("攻擊 3.6％").unwrap().unit, StatUnit::Percent);
        assert_eq!(
            parse_stat("Crit. DMG 16.2%").unwrap().id,
            StatId::CritDamage
        );
        assert!(parse_stat("暴擊傷害 44").is_none());
        assert!(parse_stat("生命 -20").is_none());
        assert_eq!(parse_stat("HP 2,280").unwrap().value, 2280.0);
        assert!(parse_stat("HP 2,28").is_none());
    }
}
