//! Validated source declarations and symbolic explanations, with no execution.
use crate::{
    catalog::{Catalog, CatalogKind},
    charinfo::damage::schema::DamageRulePack,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    sync::{Arc, OnceLock},
};

const DATA: &[u8] = include_bytes!("../../assets/teamconfig/source.json");

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceEffect {
    pub stage: String,
    pub operation: String,
    pub title: String,
    pub description: String,
    pub value: String,
    pub conditions: Vec<String>,
    pub source_path: String,
    pub source_line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceState {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub default: Value,
    pub desc: String,
    pub min: Option<i64>,
    pub max: Option<i64>,
    #[serde(default)]
    pub choices: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceWeapon {
    pub id: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceEquipment {
    pub sonata: Option<String>,
    pub echo: Option<String>,
    pub weapon: Option<SourceWeapon>,
    #[serde(default)]
    pub cases: Vec<SourceEquipmentCase>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceEquipmentCase {
    pub env: Option<String>,
    pub damage: Option<String>,
    pub template: Option<String>,
    pub chain: Option<u8>,
    pub sonata: Option<String>,
    pub echo: Option<String>,
    pub weapon: Option<SourceWeapon>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceCharacter {
    pub id: u32,
    pub name: String,
    pub star_level: Option<u8>,
    pub states: Vec<SourceState>,
    pub default_equipment: SourceEquipment,
    pub targets: Vec<u32>,
    pub has_character_buff: bool,
    pub has_outro: bool,
    pub has_weapon_buff: bool,
    pub source_supported: bool,
    pub effects: Vec<SourceEffect>,
    pub source_line: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EquipmentKind {
    Sonata,
    Echo,
    Weapon,
}

impl EquipmentKind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Sonata => "合鸣套装",
            Self::Echo => "队友声骸",
            Self::Weapon => "队友武器",
        }
    }
    pub fn catalog_kind(self) -> CatalogKind {
        match self {
            Self::Sonata => CatalogKind::Sonata,
            Self::Echo => CatalogKind::Echo,
            Self::Weapon => CatalogKind::Weapon,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceEquipmentEntry {
    pub kind: EquipmentKind,
    pub id: Option<u32>,
    pub name: String,
    pub effects: Vec<SourceEffect>,
    pub source_path: String,
    pub source_line: usize,
}

#[derive(Deserialize)]
struct Pack {
    #[serde(default)]
    source_revision: String,
    characters: Vec<SourceCharacter>,
    equipment: Vec<SourceEquipmentEntry>,
}

pub struct TeamConfigArchive {
    pub source_revision: String,
    pub characters: Vec<SourceCharacter>,
    pub equipment: Vec<SourceEquipmentEntry>,
}

fn bounded_text(value: &str) -> bool {
    value.len() <= 16 * 1024
        && !value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
}

impl TeamConfigArchive {
    pub fn bundled(catalog: &Catalog) -> Result<Arc<Self>> {
        static ARCHIVE: OnceLock<std::result::Result<Arc<TeamConfigArchive>, String>> =
            OnceLock::new();
        let archive = ARCHIVE
            .get_or_init(|| {
                Self::from_data(catalog, DATA)
                    .map(Arc::new)
                    .map_err(|err| format!("队友配置素材加载失败: {err}"))
            })
            .as_ref()
            .cloned()
            .map_err(|message| anyhow::Error::msg(message.clone()))?;
        Ok(archive)
    }

    /// 结合当前统一伤害规则包（含 `data/wuwann/damage/` 热更新队友）构建队友配置档案，
    /// 确保新增队友与装备立即可用于 `ww队友配置` 与 `换队友`。
    pub(crate) fn with_rule_pack(catalog: &Catalog, pack: &DamageRulePack) -> Result<Arc<Self>> {
        let mut archive = Self::from_data(catalog, DATA)?;
        let mut existing_ids: BTreeSet<u32> = archive.characters.iter().map(|c| c.id).collect();
        for tm in pack.teammates.values() {
            let states: Vec<SourceState> = tm
                .states
                .iter()
                .map(|(key, s)| SourceState {
                    key: key.clone(),
                    kind: s.kind.clone(),
                    default: s.default.clone(),
                    desc: s.desc.clone(),
                    min: s.min,
                    max: s.max,
                    choices: s.choices.clone(),
                })
                .collect();
            let cases = tm
                .equip
                .cases
                .iter()
                .map(|c| SourceEquipmentCase {
                    env: c.env.clone(),
                    damage: c.damage.clone(),
                    template: c.template.clone(),
                    chain: c.chain,
                    sonata: c.sonata.clone(),
                    echo: c.echo.clone(),
                    weapon: c.weapon.as_ref().map(|w| SourceWeapon { id: w.id }),
                })
                .collect();
            let default_equipment = SourceEquipment {
                sonata: tm.equip.sonata.clone(),
                echo: tm.equip.echo.clone(),
                weapon: tm.equip.weapon.as_ref().map(|w| SourceWeapon { id: w.id }),
                cases,
            };
            if let Some(existing) = archive.characters.iter_mut().find(|c| c.id == tm.id) {
                existing.name = tm.name.clone();
                if tm.star_level.is_some() {
                    existing.star_level = tm.star_level;
                }
                existing.states = states;
                existing.default_equipment = default_equipment;
                if !tm.targets.is_empty() {
                    existing.targets = tm.targets.clone();
                }
                existing.has_character_buff = tm.methods.contains_key("_do_buff");
                existing.has_outro = tm.methods.contains_key("_do_outro");
                existing.has_weapon_buff = tm.methods.contains_key("_do_weapon");
                existing.source_supported = true;
                continue;
            }
            existing_ids.insert(tm.id);
            archive.characters.push(SourceCharacter {
                id: tm.id,
                name: tm.name.clone(),
                star_level: tm.star_level,
                states,
                default_equipment,
                targets: tm.targets.clone(),
                has_character_buff: tm.methods.contains_key("_do_buff"),
                has_outro: tm.methods.contains_key("_do_outro"),
                has_weapon_buff: tm.methods.contains_key("_do_weapon"),
                source_supported: true,
                effects: Vec::new(),
                source_line: 1,
            });
        }

        // 同步热更新或新规则包中出现的新队友装备
        let mut equip_keys: BTreeSet<(u8, String)> = archive
            .equipment
            .iter()
            .map(|e| (kind_tag(e.kind), e.name.clone()))
            .collect();
        for s in pack.sonatas.values() {
            if s.methods.contains_key("do_teammate")
                && equip_keys.insert((kind_tag(EquipmentKind::Sonata), s.name.clone()))
            {
                archive.equipment.push(SourceEquipmentEntry {
                    kind: EquipmentKind::Sonata,
                    id: None,
                    name: s.name.clone(),
                    effects: Vec::new(),
                    source_path: "rules.json".into(),
                    source_line: 1,
                });
            }
        }
        for e in pack.echoes.values() {
            if e.methods.contains_key("do_teammate")
                && equip_keys.insert((kind_tag(EquipmentKind::Echo), e.name.clone()))
            {
                archive.equipment.push(SourceEquipmentEntry {
                    kind: EquipmentKind::Echo,
                    id: Some(e.id),
                    name: e.name.clone(),
                    effects: Vec::new(),
                    source_path: "rules.json".into(),
                    source_line: 1,
                });
            }
        }
        for w in pack.weapons.values() {
            if w.methods.contains_key("do_teammate")
                && equip_keys.insert((kind_tag(EquipmentKind::Weapon), w.name.clone()))
            {
                archive.equipment.push(SourceEquipmentEntry {
                    kind: EquipmentKind::Weapon,
                    id: Some(w.id),
                    name: w.name.clone(),
                    effects: Vec::new(),
                    source_path: "rules.json".into(),
                    source_line: 1,
                });
            }
        }
        Ok(Arc::new(archive))
    }

    fn from_data(_catalog: &Catalog, data: &[u8]) -> Result<Self> {
        ensure!(
            !data.is_empty() && data.len() <= 2 * 1024 * 1024,
            "队友配置素材大小无效"
        );
        let pack: Pack = serde_json::from_slice(data).context("队友配置素材格式无效")?;
        let mut ids = BTreeSet::new();
        for c in &pack.characters {
            ensure!(
                c.id > 0
                    && ids.insert(c.id)
                    && !c.name.is_empty()
                    && bounded_text(&c.name)
                    && c.star_level.is_none_or(|v| (1..=5).contains(&v))
                    && c.states.len() <= 32
                    && c.effects.len() <= 128
                    && c.targets.len() <= 16
                    && c.default_equipment.cases.len() <= 16,
                "队友配置角色声明无效"
            );
            let mut states = BTreeSet::new();
            for state in &c.states {
                ensure!(
                    states.insert(&state.key)
                        && !state.key.is_empty()
                        && bounded_text(&state.key)
                        && bounded_text(&state.desc),
                    "队友状态声明无效"
                );
                let valid =
                    match state.kind.as_str() {
                        "bool" => state.default.is_boolean(),
                        "int" => state
                            .min
                            .zip(state.max)
                            .zip(state.default.as_i64())
                            .is_some_and(|((low, high), value)| low <= value && value <= high),
                        "enum" => {
                            state.default.as_str().is_some_and(|value| {
                                state.choices.iter().any(|choice| choice == value)
                            }) && state.choices.len() <= 32
                                && state.choices.iter().all(|v| bounded_text(v))
                        }
                        _ => false,
                    };
                ensure!(valid, "队友状态范围或缺省值无效");
            }
            validate_effects(&c.effects)?;
        }
        let mut equipment = BTreeSet::new();
        for entry in &pack.equipment {
            ensure!(
                equipment.insert((entry.kind.title(), entry.name.as_str()))
                    && bounded_text(&entry.name)
                    && entry.id.is_none_or(|id| id > 0)
                    && entry.effects.len() <= 128,
                "队友装备声明无效"
            );
            validate_effects(&entry.effects)?;
        }
        Ok(Self {
            source_revision: if pack.source_revision.is_empty() {
                "rule-engine-v2".into()
            } else {
                pack.source_revision
            },
            characters: pack.characters,
            equipment: pack.equipment,
        })
    }
    pub fn character(&self, id: u32) -> Option<&SourceCharacter> {
        self.characters.iter().find(|entry| entry.id == id)
    }
}

fn kind_tag(kind: EquipmentKind) -> u8 {
    match kind {
        EquipmentKind::Sonata => 0,
        EquipmentKind::Echo => 1,
        EquipmentKind::Weapon => 2,
    }
}

fn validate_effects(effects: &[SourceEffect]) -> Result<()> {
    for effect in effects {
        ensure!(
            effect.conditions.len() <= 32
                && [
                    &effect.stage,
                    &effect.operation,
                    &effect.title,
                    &effect.description,
                    &effect.value
                ]
                .into_iter()
                .all(|s| bounded_text(s))
                && effect.conditions.iter().all(|s| bounded_text(s)),
            "队友增益资料无效"
        );
    }
    Ok(())
}
