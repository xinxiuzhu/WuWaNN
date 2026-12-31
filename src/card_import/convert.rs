//! 配装识图草稿（`CardDraft`）与统一主表模型（`CharacterDetail`）之间的双向转换。

use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use super::model::{
    CardDraft, DraftEcho, DraftSkill, DraftWeapon, Field, ImportStat, SkillKind, StatUnit,
};
use super::names::stat_id;
use crate::catalog::{Catalog, CatalogKind};
use crate::charinfo::model::{
    CharacterDetail, CharacterSummary, Echo, EchoLoadout, EchoProperty, EquippedEcho, LeveledSkill,
    ResonanceChain, Skill, Sonata, Weapon, WeaponLoadout,
};
use crate::database::panels::CORE_SKILL_KINDS;
use crate::pcap::parser::{
    attribute_name_zh, breach_for_level, default_starter_weapon_id, weapon_type_name_zh,
};

fn json_u32(val: Option<&Value>) -> Option<u32> {
    val.and_then(|v| {
        v.as_u64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
    })
    .and_then(|n| u32::try_from(n).ok())
}

fn echo_cost_from_catalog(data: &Value) -> u32 {
    match data.get("intensityCode").and_then(Value::as_u64) {
        Some(0) => 1,
        Some(1) => 3,
        Some(2) | Some(3) => 4,
        _ => 1,
    }
}

fn to_echo_props(stats: Option<&Vec<ImportStat>>) -> Option<Vec<EchoProperty>> {
    let list = stats?;
    let props: Vec<EchoProperty> = list
        .iter()
        .map(|s| EchoProperty {
            attribute_name: s.id.zh_name().to_owned(),
            attribute_value: s.display_value(),
            extra: BTreeMap::new(),
        })
        .collect();
    (!props.is_empty()).then_some(props)
}

fn from_echo_props(props: Option<&Vec<EchoProperty>>) -> Field<Vec<ImportStat>> {
    let Some(list) = props else {
        return Field::unknown();
    };
    let mut parsed = Vec::with_capacity(list.len());
    for prop in list {
        let Some(id) = stat_id(&prop.attribute_name) else {
            continue;
        };
        let raw = prop.attribute_value.trim();
        let (num_str, unit) = if let Some(v) = raw.strip_suffix(['%', '％']) {
            (v.trim(), StatUnit::Percent)
        } else {
            (raw, StatUnit::Flat)
        };
        if let Ok(value) = num_str.parse::<f64>()
            && value.is_finite()
            && value > 0.0
        {
            parsed.push(ImportStat { id, value, unit });
        }
    }
    Field::confirmed(parsed)
}

/// 将已核对的 `CardDraft` 转换为规范化 `CharacterDetail`，供统一写入 `wuwa_characters` 主表。
pub fn draft_to_detail(card: &CardDraft, catalog: &Catalog) -> Result<CharacterDetail> {
    card.validate(catalog)?;
    let role_id = card
        .character_id
        .value
        .context("草稿缺少角色 ID，无法写入主表")?;
    let char_entry = catalog
        .entry_for(CatalogKind::Character, role_id)
        .context("角色 ID 不在当前图鉴目录中")?;

    let level = card.character_level.value.unwrap_or(90).clamp(1, 90);
    let breach = card
        .character_breach
        .value
        .unwrap_or_else(|| breach_for_level(level))
        .min(6);
    let chain_unlocked = card.chain.value.map(|c| c.min(6));
    let star_level = json_u32(char_entry.data.get("starLevel")).unwrap_or(5);
    let attribute_id = json_u32(char_entry.data.get("attributeId")).unwrap_or(1);
    let weapon_type_id = json_u32(char_entry.data.get("weaponTypeId")).unwrap_or(1);

    let summary = CharacterSummary {
        role_id,
        level,
        role_name: char_entry.name.clone(),
        star_level,
        attribute_id,
        weapon_type_id,
        breach: Some(breach),
        chain_unlock_num: chain_unlocked,
        attribute_name: attribute_name_zh(attribute_id).map(str::to_owned),
        weapon_type_name: weapon_type_name_zh(weapon_type_id).map(str::to_owned),
        extra: BTreeMap::new(),
    };

    let chain_list = match chain_unlocked {
        Some(count) => (1..=6)
            .map(|order| ResonanceChain {
                order,
                unlocked: order <= count,
                name: None,
                description: None,
                extra: BTreeMap::new(),
            })
            .collect(),
        None => Vec::new(),
    };

    // 武器字段若在草稿中未识别，则回退为对应武器类型的 1 星教学武器以满足主表非空约束。
    let (weapon_id, weapon_level, weapon_breach, weapon_rank) = match card.weapon.id.value {
        Some(id) => {
            let lv = card.weapon.level.value.unwrap_or(90).clamp(1, 90);
            let br = card
                .weapon
                .breach
                .value
                .unwrap_or_else(|| breach_for_level(lv))
                .min(6);
            let rk = card.weapon.rank.value.unwrap_or(1).clamp(1, 5);
            (id, lv, br, rk)
        }
        None => (default_starter_weapon_id(weapon_type_id), 1, 0, 1),
    };
    let weapon_entry = catalog.entry_for(CatalogKind::Weapon, weapon_id);
    let weapon_data = WeaponLoadout {
        weapon: Weapon {
            weapon_id,
            weapon_name: weapon_entry
                .map(|e| e.name.clone())
                .unwrap_or_else(|| format!("武器{weapon_id}")),
            weapon_type: weapon_entry
                .and_then(|e| json_u32(e.data.get("type")))
                .unwrap_or(weapon_type_id),
            weapon_star_level: weapon_entry
                .and_then(|e| json_u32(e.data.get("starLevel")))
                .unwrap_or(1),
            weapon_effect_name: None,
            extra: BTreeMap::new(),
        },
        level: weapon_level,
        breach: Some(weapon_breach),
        reson_level: Some(weapon_rank),
        extra: BTreeMap::new(),
    };

    let skill_order = [
        SkillKind::Basic,
        SkillKind::Skill,
        SkillKind::Forte,
        SkillKind::Liberation,
        SkillKind::Intro,
    ];
    let skill_list = CORE_SKILL_KINDS
        .iter()
        .zip(skill_order)
        .enumerate()
        .map(|(idx, (kind_name, kind_enum))| {
            let level = card
                .skills
                .iter()
                .find(|s| s.kind == kind_enum)
                .and_then(|s| s.level.value)
                .unwrap_or(1)
                .clamp(1, 20);
            LeveledSkill {
                skill: Skill {
                    id: role_id.saturating_mul(100).saturating_add(idx as u32 + 1),
                    kind: (*kind_name).to_owned(),
                    name: (*kind_name).to_owned(),
                    description: String::new(),
                    extra: BTreeMap::new(),
                },
                level,
                extra: BTreeMap::new(),
            }
        })
        .collect();

    let mut equipped: Vec<Option<EquippedEcho>> = Vec::new();
    let mut total_cost = 0u32;
    let present_echoes: Vec<&DraftEcho> = card
        .echoes
        .iter()
        .filter(|e| e.id.value.is_some())
        .collect();
    let echo_count = present_echoes.len().min(5) as u32;

    for draft_echo in card.echoes.iter().take(5) {
        let Some(echo_id) = draft_echo.id.value else {
            continue;
        };
        let echo_entry = catalog
            .entry_for(CatalogKind::Echo, echo_id)
            .context("声骸 ID 不在当前图鉴目录中")?;
        let cost = draft_echo
            .cost
            .value
            .map(u32::from)
            .unwrap_or_else(|| echo_cost_from_catalog(&echo_entry.data));
        total_cost = total_cost.saturating_add(cost);
        let level = draft_echo.level.value.unwrap_or(25).min(25);
        let (fetter_group_id, fetter_name) = match draft_echo.sonata_id.value {
            Some(gid) => {
                let name = catalog
                    .entry_for(CatalogKind::Sonata, gid)
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|| format!("未知套装({gid})"));
                (gid, name)
            }
            None => echo_entry
                .data
                .get("group")
                .and_then(Value::as_object)
                .and_then(|map| {
                    map.iter().next().and_then(|(k, v)| {
                        Some((k.parse::<u32>().ok()?, v.get("name")?.as_str()?.to_owned()))
                    })
                })
                .unwrap_or_else(|| (0, "未知套装".into())),
        };
        equipped.push(Some(EquippedEcho {
            phantom_prop: Echo {
                phantom_prop_id: echo_id,
                phantom_id: echo_id,
                name: echo_entry.name.clone(),
                quality: 5,
                cost,
                skill_description: None,
                extra: BTreeMap::new(),
            },
            cost,
            quality: 5,
            level,
            fetter_detail: Sonata {
                group_id: fetter_group_id,
                name: fetter_name,
                num: echo_count,
                first_description: None,
                second_description: None,
                extra: BTreeMap::new(),
            },
            main_props: to_echo_props(draft_echo.main_stats.value.as_ref()),
            sub_props: to_echo_props(draft_echo.sub_stats.value.as_ref()),
            extra: BTreeMap::new(),
        }));
    }

    let phantom_data = if equipped.is_empty() {
        Some(EchoLoadout {
            cost: 0,
            equip_phantom_list: Some(Vec::new()),
            extra: BTreeMap::new(),
        })
    } else {
        Some(EchoLoadout {
            cost: total_cost,
            equip_phantom_list: Some(equipped),
            extra: BTreeMap::new(),
        })
    };

    let mut detail = CharacterDetail {
        role: summary.clone(),
        level,
        chain_list,
        weapon_data,
        phantom_data,
        skill_list,
        extra: BTreeMap::new(),
    };
    detail.normalize(&summary)?;
    ensure!(detail.role.role_id == role_id, "转换后角色 ID 不一致");
    Ok(detail)
}

/// 将主表中的国际服 `CharacterDetail` 还原为可编辑的 `CardDraft`，支持直接通过 `ww配装修正` 调整声骸与套装。
pub fn draft_from_detail(uid: &str, detail: &CharacterDetail) -> CardDraft {
    let mut skills = Vec::with_capacity(5);
    let mapping = [
        ("常态攻击", SkillKind::Basic),
        ("共鸣技能", SkillKind::Skill),
        ("共鸣回路", SkillKind::Forte),
        ("共鸣解放", SkillKind::Liberation),
        ("变奏技能", SkillKind::Intro),
    ];
    for (zh_kind, kind) in mapping {
        let level = detail
            .skill_list
            .iter()
            .find(|s| s.skill.kind == zh_kind)
            .map(|s| Field::confirmed(s.level))
            .unwrap_or_else(Field::unknown);
        skills.push(DraftSkill { kind, level });
    }

    let mut echoes: Vec<DraftEcho> = (1..=5)
        .map(|slot| DraftEcho {
            slot,
            ..Default::default()
        })
        .collect();
    if let Some(loadout) = &detail.phantom_data
        && let Some(slots) = &loadout.equip_phantom_list
    {
        for (idx, maybe_echo) in slots.iter().take(5).enumerate() {
            let Some(echo) = maybe_echo else {
                continue;
            };
            let target = &mut echoes[idx];
            if echo.phantom_prop.phantom_id > 0 {
                target.id = Field::confirmed(echo.phantom_prop.phantom_id);
            }
            if echo.fetter_detail.group_id > 0 {
                target.sonata_id = Field::confirmed(echo.fetter_detail.group_id);
            }
            if let Ok(cost) = u8::try_from(echo.cost) {
                target.cost = Field::confirmed(cost);
            }
            target.level = Field::confirmed(echo.level);
            target.main_stats = from_echo_props(echo.main_props.as_ref());
            target.sub_stats = from_echo_props(echo.sub_props.as_ref());
        }
    }

    CardDraft {
        schema_version: 1,
        layout: "stored_panel_v1".into(),
        uid: Field::confirmed(uid.to_owned()),
        character_id: Field::confirmed(detail.role.role_id),
        character_level: Field::confirmed(detail.level),
        chain: detail
            .role
            .chain_unlock_num
            .map(Field::confirmed)
            .unwrap_or_else(Field::unknown),
        character_breach: detail
            .role
            .breach
            .map(Field::confirmed)
            .unwrap_or_else(Field::unknown),
        weapon: DraftWeapon {
            id: Field::confirmed(detail.weapon_data.weapon.weapon_id),
            level: Field::confirmed(detail.weapon_data.level),
            breach: detail
                .weapon_data
                .breach
                .map(Field::confirmed)
                .unwrap_or_else(Field::unknown),
            rank: detail
                .weapon_data
                .reson_level
                .map(Field::confirmed)
                .unwrap_or_else(Field::unknown),
        },
        skills,
        echoes,
        warnings: vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card_import::model::StatId;

    #[test]
    fn card_draft_round_trips_through_character_detail_cleanly() {
        let catalog = Catalog::bundled().unwrap();
        let mut draft = CardDraft {
            uid: Field::confirmed("700123456".into()),
            character_id: Field::confirmed(1304),
            character_level: Field::confirmed(90),
            chain: Field::confirmed(2),
            character_breach: Field::confirmed(6),
            weapon: DraftWeapon {
                id: Field::confirmed(21010026),
                level: Field::confirmed(90),
                breach: Field::confirmed(6),
                rank: Field::confirmed(1),
            },
            ..CardDraft::default()
        };
        draft.skills[0].level = Field::confirmed(8);
        draft.skills[1].level = Field::confirmed(10);
        draft.echoes[0].id = Field::confirmed(390070051);
        draft.echoes[0].sonata_id = Field::confirmed(3);
        draft.echoes[0].cost = Field::confirmed(1);
        draft.echoes[0].level = Field::confirmed(25);
        draft.echoes[0].main_stats = Field::confirmed(vec![
            ImportStat {
                id: StatId::Atk,
                value: 18.0,
                unit: StatUnit::Percent,
            },
            ImportStat {
                id: StatId::Hp,
                value: 2280.0,
                unit: StatUnit::Flat,
            },
        ]);
        draft.echoes[0].sub_stats = Field::confirmed(vec![ImportStat {
            id: StatId::CritRate,
            value: 8.7,
            unit: StatUnit::Percent,
        }]);

        let detail = draft_to_detail(&draft, &catalog).unwrap();
        assert_eq!(detail.role.role_id, 1304);
        assert_eq!(detail.role.role_name, "今汐");
        assert_eq!(detail.weapon_data.weapon.weapon_id, 21010026);
        let loadout = detail.phantom_data.as_ref().unwrap();
        assert_eq!(loadout.cost, 1);

        let restored = draft_from_detail("700123456", &detail);
        assert_eq!(restored.character_id.value, Some(1304));
        assert_eq!(restored.echoes[0].id.value, Some(390070051));
        assert_eq!(restored.echoes[0].sonata_id.value, Some(3));
        assert_eq!(
            restored.echoes[0].sub_stats.value.as_ref().unwrap()[0].value,
            8.7
        );
    }
}
