use anyhow::{Result, ensure};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub const SNAPSHOT_SCHEMA_VERSION: i64 = 1;
pub const NORMALIZATION_RULE_VERSION: i64 = 2;

fn number<'de, D: Deserializer<'de>>(de: D) -> std::result::Result<u32, D::Error> {
    let value = Value::deserialize(de)?;
    let number = value.as_u64().or_else(|| value.as_str()?.parse().ok());
    number
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| serde::de::Error::custom("expected a non-negative 32-bit integer"))
}
fn optional_number<'de, D: Deserializer<'de>>(de: D) -> std::result::Result<Option<u32>, D::Error> {
    let value = Option::<Value>::deserialize(de)?;
    value
        .map(|value| number(value).map_err(serde::de::Error::custom))
        .transpose()
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CharacterSummary {
    #[serde(deserialize_with = "number")]
    pub role_id: u32,
    #[serde(deserialize_with = "number")]
    pub level: u32,
    pub role_name: String,
    #[serde(deserialize_with = "number")]
    pub star_level: u32,
    #[serde(deserialize_with = "number")]
    pub attribute_id: u32,
    #[serde(deserialize_with = "number")]
    pub weapon_type_id: u32,
    #[serde(default, deserialize_with = "optional_number")]
    pub breach: Option<u32>,
    #[serde(default, deserialize_with = "optional_number")]
    pub chain_unlock_num: Option<u32>,
    #[serde(default)]
    pub attribute_name: Option<String>,
    #[serde(default)]
    pub weapon_type_name: Option<String>,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterRoster {
    pub role_list: Vec<CharacterSummary>,
    #[serde(default)]
    pub show_role_id_list: Option<Vec<u32>>,
    #[serde(default)]
    pub show_to_guest: bool,
}
impl CharacterRoster {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.role_list.len() <= 1000, "角色列表过大");
        let mut ids = BTreeSet::new();
        for role in &self.role_list {
            ensure!(
                role.role_id > 0 && ids.insert(role.role_id),
                "角色列表包含无效或重复 ID"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ResonanceChain {
    #[serde(deserialize_with = "number")]
    pub order: u32,
    pub unlocked: bool,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Weapon {
    #[serde(deserialize_with = "number")]
    pub weapon_id: u32,
    pub weapon_name: String,
    #[serde(deserialize_with = "number")]
    pub weapon_type: u32,
    #[serde(deserialize_with = "number")]
    pub weapon_star_level: u32,
    #[serde(default)]
    pub weapon_effect_name: Option<String>,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WeaponLoadout {
    pub weapon: Weapon,
    #[serde(deserialize_with = "number")]
    pub level: u32,
    #[serde(default, deserialize_with = "optional_number")]
    pub breach: Option<u32>,
    #[serde(default, deserialize_with = "optional_number")]
    pub reson_level: Option<u32>,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Echo {
    #[serde(deserialize_with = "number")]
    pub phantom_prop_id: u32,
    #[serde(deserialize_with = "number")]
    pub phantom_id: u32,
    pub name: String,
    #[serde(deserialize_with = "number")]
    pub quality: u32,
    #[serde(deserialize_with = "number")]
    pub cost: u32,
    #[serde(default)]
    pub skill_description: Option<String>,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Sonata {
    #[serde(deserialize_with = "number")]
    pub group_id: u32,
    pub name: String,
    #[serde(deserialize_with = "number")]
    pub num: u32,
    #[serde(default)]
    pub first_description: Option<String>,
    #[serde(default)]
    pub second_description: Option<String>,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EchoProperty {
    pub attribute_name: String,
    pub attribute_value: String,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EquippedEcho {
    pub phantom_prop: Echo,
    #[serde(deserialize_with = "number")]
    pub cost: u32,
    #[serde(deserialize_with = "number")]
    pub quality: u32,
    #[serde(deserialize_with = "number")]
    pub level: u32,
    pub fetter_detail: Sonata,
    #[serde(default)]
    pub main_props: Option<Vec<EchoProperty>>,
    #[serde(default)]
    pub sub_props: Option<Vec<EchoProperty>>,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EchoLoadout {
    #[serde(deserialize_with = "number")]
    pub cost: u32,
    #[serde(default)]
    pub equip_phantom_list: Option<Vec<Option<EquippedEcho>>>,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Skill {
    #[serde(deserialize_with = "number")]
    pub id: u32,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct LeveledSkill {
    pub skill: Skill,
    #[serde(deserialize_with = "number")]
    pub level: u32,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CharacterDetail {
    pub role: CharacterSummary,
    #[serde(deserialize_with = "number")]
    pub level: u32,
    pub chain_list: Vec<ResonanceChain>,
    pub weapon_data: WeaponLoadout,
    #[serde(default)]
    pub phantom_data: Option<EchoLoadout>,
    pub skill_list: Vec<LeveledSkill>,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}
impl CharacterDetail {
    pub fn normalize(&mut self, summary: &CharacterSummary) -> Result<()> {
        ensure!(
            self.role.role_id == summary.role_id && self.level > 0,
            "角色详情 ID 或等级无效"
        );
        ensure!(self.weapon_data.weapon.weapon_id > 0, "角色武器 ID 无效");
        ensure!(
            self.chain_list.len() <= 6 && self.skill_list.len() <= 64,
            "角色技能或共鸣链数据过大"
        );
        if let Some(count) = summary.chain_unlock_num {
            ensure!(count <= 6, "共鸣链解锁数量无效");
            // The roster may provide a complete count while the detail only
            // contains some nodes. Preserve that evidence without inventing nodes.
            self.role.chain_unlock_num = Some(count);
        }
        ensure!(
            self.role.chain_unlock_num.is_none_or(|count| count <= 6),
            "共鸣链解锁数量无效"
        );
        let mut orders = BTreeSet::new();
        for chain in &mut self.chain_list {
            ensure!(
                (1..=6).contains(&chain.order) && orders.insert(chain.order),
                "角色共鸣链顺序无效"
            );
            if let Some(count) = summary.chain_unlock_num {
                chain.unlocked = chain.order <= count;
            }
        }
        self.chain_list.sort_by_key(|chain| chain.order);
        if let Some(echoes) = &mut self.phantom_data {
            if echoes.cost == 0 {
                echoes.equip_phantom_list = Some(Vec::new());
            }
            if let Some(slots) = &mut echoes.equip_phantom_list {
                ensure!(slots.len() <= 5, "装备声骸数量超过五个");
                for echo in slots.iter_mut().flatten() {
                    if echo.fetter_detail.name == "雷曜日冕之冠" {
                        echo.fetter_detail.name = "荣斗铸锋之冠".into();
                    }
                }
            }
        }
        Ok(())
    }
    pub fn chain_count(&self) -> usize {
        self.role
            .chain_unlock_num
            .filter(|count| *count <= 6)
            .map_or_else(
                || self.chain_list.iter().filter(|c| c.unlocked).count(),
                |count| count as usize,
            )
    }
}
