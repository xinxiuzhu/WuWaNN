//! Explicit corrections replace one field; unknowns are never filled by defaults.
use super::{model::*, names::NameCatalog};
use crate::catalog::{Catalog, CatalogKind};
use anyhow::{Result, anyhow, ensure};

fn unknown(value: &str) -> bool {
    matches!(
        value.trim(),
        "?" | "unknown" | "未知" | "不明" | "알 수 없음"
    )
}
fn number<T: std::str::FromStr>(value: &str) -> Result<Field<T>> {
    if unknown(value) {
        Ok(Field::unknown())
    } else {
        Ok(Field::confirmed(
            value
                .trim()
                .parse()
                .map_err(|_| anyhow!("请填写数字 / Enter a number"))?,
        ))
    }
}
fn identity(value: &str, kind: CatalogKind, names: &NameCatalog) -> Result<Field<u32>> {
    if unknown(value) {
        return Ok(Field::unknown());
    }
    let ids = names.resolve(kind, value);
    ensure!(
        ids.len() == 1,
        "名称未匹配到唯一 ID，请使用游戏 ID / Ambiguous or unknown name; use a game ID"
    );
    Ok(Field::confirmed(ids[0]))
}
pub fn stats(value: &str) -> Result<Field<Vec<ImportStat>>> {
    if unknown(value) {
        return Ok(Field::unknown());
    }
    if matches!(value.trim(), "无" | "none" | "empty" | "なし" | "없음") {
        return Ok(Field::confirmed(vec![]));
    }
    let items = value
        .split([';', '；'])
        .map(|part| {
            let (name, value) = part
                .trim()
                .split_once('=')
                .or_else(|| part.trim().split_once('＝'))
                .ok_or_else(|| anyhow!("词条格式：攻击=150;暴击=8.7% / ATK=150;Crit. Rate=8.7%"))?;
            let id = super::names::stat_id(name.trim())
                .ok_or_else(|| anyhow!("未知属性 / Unknown stat: {}", name.trim()))?;
            let value = value.trim();
            let (numeric, unit) = if let Some(v) = value.strip_suffix(['%', '％']) {
                (v, StatUnit::Percent)
            } else {
                (value, StatUnit::Flat)
            };
            let stat = ImportStat {
                id,
                value: numeric
                    .trim()
                    .parse()
                    .map_err(|_| anyhow!("词条数值无效 / Invalid stat value"))?,
                unit,
            };
            stat.validate()?;
            Ok(stat)
        })
        .collect::<Result<Vec<_>>>()?;
    ensure!(items.len() <= 5, "最多五个词条 / At most five stats");
    Ok(Field::confirmed(items))
}

fn canonical_field(field: &str) -> String {
    let field = field.trim();
    if let Some(rest) = field.strip_prefix("echoes.") {
        return format!("echo{rest}");
    }
    match field {
        "角色" => "character".into(),
        "等级" | "角色等级" => "level".into(),
        "共鸣链" | "链" => "chain".into(),
        "角色突破" | "character_breach" => "breach".into(),
        "武器" => "weapon".into(),
        "武器等级" => "weapon.level".into(),
        "武器突破" => "weapon.breach".into(),
        "武器谐振" | "谐振" => "weapon.rank".into(),
        "普攻" => "skill.basic".into(),
        "共鸣技能" => "skill.skill".into(),
        "共鸣回路" => "skill.forte".into(),
        "共鸣解放" => "skill.liberation".into(),
        "变奏" => "skill.intro".into(),
        _ => {
            if let Some(rest) = field.strip_prefix("声骸") {
                let (slot, suffix) = rest.split_at(
                    rest.find(|c: char| !c.is_ascii_digit())
                        .unwrap_or(rest.len()),
                );
                let kind = match suffix {
                    "" | "名称" => "id",
                    "套装" => "sonata",
                    "等级" => "level",
                    "费用" | "cost" | "COST" => "cost",
                    "主词条" => "main",
                    "副词条" => "sub",
                    _ => suffix,
                };
                format!("echo{slot}.{kind}")
            } else {
                field.to_ascii_lowercase()
            }
        }
    }
}

pub fn apply_edit(
    card: &mut CardDraft,
    field: &str,
    value: &str,
    names: &NameCatalog,
    catalog: &Catalog,
) -> Result<()> {
    card.validate(catalog)?;
    let mut next = card.clone();
    let field = canonical_field(field);
    match field.as_str() {
        "uid" => {
            next.uid = if unknown(value) {
                Field::unknown()
            } else {
                Field::confirmed(value.trim().to_owned())
            }
        }
        "character" | "character_id" => {
            next.character_id = identity(value, CatalogKind::Character, names)?
        }
        "level" | "character_level" => next.character_level = number(value)?,
        "chain" => next.chain = number(value)?,
        "breach" => next.character_breach = number(value)?,
        "weapon" | "weapon.id" => next.weapon.id = identity(value, CatalogKind::Weapon, names)?,
        "weapon.level" => next.weapon.level = number(value)?,
        "weapon.breach" => next.weapon.breach = number(value)?,
        "weapon.rank" => next.weapon.rank = number(value)?,
        _ => {
            if let Some(kind) = field.strip_prefix("skill.") {
                let kind = match kind {
                    "basic" => SkillKind::Basic,
                    "skill" => SkillKind::Skill,
                    "forte" => SkillKind::Forte,
                    "liberation" => SkillKind::Liberation,
                    "intro" => SkillKind::Intro,
                    _ => anyhow::bail!("未知技能字段 / Unknown skill field"),
                };
                next.skills
                    .iter_mut()
                    .find(|s| s.kind == kind)
                    .ok_or_else(|| anyhow!("技能槽缺失"))?
                    .level = number(value)?;
            } else if let Some(echo) = field.strip_prefix("echo") {
                let (slot, kind) = echo
                    .split_once('.')
                    .ok_or_else(|| anyhow!("声骸字段示例：echo1.sub / 声骸1副词条"))?;
                let slot: usize = slot.parse().map_err(|_| anyhow!("声骸槽位须为 1–5"))?;
                ensure!((1..=5).contains(&slot), "声骸槽位须为 1–5");
                let echo = &mut next.echoes[slot - 1];
                match kind {
                    "id" => echo.id = identity(value, CatalogKind::Echo, names)?,
                    "sonata" | "sonata_id" => {
                        echo.sonata_id = identity(value, CatalogKind::Sonata, names)?
                    }
                    "level" => echo.level = number(value)?,
                    "cost" => echo.cost = number(value)?,
                    "main" | "main_stats" => echo.main_stats = stats(value)?,
                    "sub" | "sub_stats" => echo.sub_stats = stats(value)?,
                    _ => anyhow::bail!("未知声骸字段 / Unknown echo field"),
                }
            } else {
                anyhow::bail!("未知修正字段 / Unknown edit field");
            }
        }
    }
    next.validate(catalog)?;
    *card = next;
    Ok(())
}

#[cfg(test)]
#[path = "edit_tests.rs"]
mod tests;
