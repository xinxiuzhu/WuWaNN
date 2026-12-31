//! 纯 Rust 鸣潮 PCAP 解析器：将 `pcap.wuthery.com/v1/parse` 返回的协议 JSON 转换为规范化 `CharacterDetail`。

use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use crate::catalog::{Catalog, CatalogKind};
use crate::charinfo::model::{
    CharacterDetail, CharacterSummary, Echo, EchoLoadout, EchoProperty, EquippedEcho, LeveledSkill,
    ResonanceChain, Skill, Sonata, Weapon, WeaponLoadout,
};
use crate::database::panels::CORE_SKILL_KINDS;

/// 抓包中提取到的账号基础摘要。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PcapAccountSummary {
    pub uid: String,
    pub name: String,
    pub level: u32,
    pub world_level: u32,
    pub achievement_count: u32,
    pub achievement_star: u32,
}

/// 一次 PCAP 响应的完整解析结果。
#[derive(Clone, Debug)]
pub struct ParsedPcapResult {
    pub account: PcapAccountSummary,
    pub details: Vec<CharacterDetail>,
    pub skipped_characters: Vec<u32>,
    pub weapon_count: usize,
    pub equipped_echo_roles: usize,
}

struct PropSpec {
    name: &'static str,
    is_percent: bool,
}

fn sub_prop_spec(id: u32) -> Option<PropSpec> {
    let (name, is_percent) = match id {
        1 => ("生命", false),
        2 => ("攻击", false),
        3 => ("防御", false),
        4 => ("生命", true),
        5 => ("攻击", true),
        6 => ("防御", true),
        7 => ("共鸣技能伤害加成", true),
        8 => ("普攻伤害加成", true),
        9 => ("重击伤害加成", true),
        10 => ("共鸣解放伤害加成", true),
        11 => ("暴击", true),
        12 => ("暴击伤害", true),
        13 => ("共鸣效率", true),
        _ => return None,
    };
    Some(PropSpec { name, is_percent })
}

fn main_first_prop_spec(choice_id: u32) -> Option<PropSpec> {
    let name = match choice_id {
        1 => "暴击",
        2 => "暴击伤害",
        3 | 13 | 17 => "攻击",
        4 | 14 | 18 => "生命",
        5 | 15 | 19 => "防御",
        6 => "治疗效果加成",
        7 => "冷凝伤害加成",
        8 => "热熔伤害加成",
        9 => "导电伤害加成",
        10 => "气动伤害加成",
        11 => "衍射伤害加成",
        12 => "湮灭伤害加成",
        16 => "共鸣效率",
        _ => return None,
    };
    Some(PropSpec {
        name,
        is_percent: true,
    })
}

fn main_second_prop_spec(choice_id: u32) -> Option<PropSpec> {
    let name = match choice_id {
        1 | 3 => "攻击",
        2 => "生命",
        _ => return None,
    };
    Some(PropSpec {
        name,
        is_percent: false,
    })
}

fn resolve_prop_spec(prop_id: u32) -> Option<PropSpec> {
    if prop_id < 99 {
        sub_prop_spec(prop_id)
    } else if (1001..9999).contains(&prop_id) {
        main_first_prop_spec(prop_id % 1000)
    } else if (10001..99999).contains(&prop_id) {
        main_second_prop_spec(prop_id % 10000)
    } else {
        None
    }
}

/// 早期声骸内部 ID（`phantom_id / 10`）与图鉴 `monsterId` 的历史映射表。
fn strange_monster_id(raw_id: u32) -> Option<u32> {
    Some(match raw_id {
        6000001 => 390070051,
        6000002 => 390070052,
        6000003 => 390070053,
        6000004 => 390070064,
        6000005 => 390070065,
        6000006 => 390070066,
        6000007 => 390070067,
        6000008 => 390070068,
        6000009 => 390070069,
        6000010 => 390070070,
        6000011 => 390070076,
        6000012 => 390077004,
        6000013 => 390077005,
        6000014 => 390077013,
        6000015 => 390077012,
        6000016 => 390077016,
        6000017 => 390077017,
        6000018 => 390077021,
        6000019 => 390077022,
        6000020 => 390077023,
        6000021 => 390077025,
        6000022 => 390080003,
        6000023 => 390070071,
        6000024 => 390077024,
        6000025 => 390070074,
        6000026 => 390070075,
        6000027 => 390070077,
        6000028 => 390070078,
        6000029 => 390077028,
        6000030 => 390070079,
        6000031 => 390077029,
        6000032 => 390080007,
        6000033 => 390077038,
        6000034 => 390070105,
        6000035 => 390077033,
        6000036 => 390070100,
        6000037 => 390080005,
        _ => return None,
    })
}

pub(crate) fn breach_for_level(level: u32) -> u32 {
    match level {
        0..=20 => 0,
        21..=40 => 1,
        41..=50 => 2,
        51..=60 => 3,
        61..=70 => 4,
        71..=80 => 5,
        81..=90 => 6,
        _ => 6,
    }
}

pub(crate) fn attribute_name_zh(id: u32) -> Option<&'static str> {
    Some(match id {
        1 => "冷凝",
        2 => "热熔",
        3 => "导电",
        4 => "气动",
        5 => "衍射",
        6 => "湮灭",
        _ => return None,
    })
}

pub(crate) fn weapon_type_name_zh(id: u32) -> Option<&'static str> {
    Some(match id {
        1 => "长刃",
        2 => "迅刀",
        3 => "佩枪",
        4 => "臂铠",
        5 => "音感仪",
        _ => return None,
    })
}

pub(crate) fn default_starter_weapon_id(weapon_type: u32) -> u32 {
    match weapon_type {
        1 => 21010011, // 教学长刃
        2 => 21020011, // 教学迅刀
        3 => 21030011, // 教学佩枪
        4 => 21040011, // 教学臂铠
        5 => 21050011, // 教学音感仪
        _ => 21010011,
    }
}

fn echo_cost_from_catalog(data: &Value) -> u32 {
    match data.get("intensityCode").and_then(Value::as_u64) {
        Some(0) => 1,
        Some(1) => 3,
        Some(2) | Some(3) => 4,
        _ => 1,
    }
}

fn json_u32(val: Option<&Value>) -> Option<u32> {
    val.and_then(|v| {
        v.as_u64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
    })
    .and_then(|n| u32::try_from(n).ok())
}

fn json_i64(val: Option<&Value>) -> Option<i64> {
    val.and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
    })
}

fn json_string_or_int(val: Option<&Value>) -> Option<String> {
    match val? {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn attr_int32(attr: &Value) -> Option<i64> {
    for key in ["int32_value", "int32Value", "Int32Value", "int32"] {
        if let Some(v) = json_i64(attr.get(key)) {
            return Some(v);
        }
    }
    if let Some(nested) = attr.get("value") {
        if nested.is_object() {
            for key in ["int32_value", "int32Value", "Int32Value", "int32"] {
                if let Some(v) = json_i64(nested.get(key)) {
                    return Some(v);
                }
            }
        } else if let Some(v) = json_i64(Some(nested)) {
            return Some(v);
        }
    }
    None
}

fn attr_string(attr: &Value) -> Option<String> {
    for key in ["string_value", "stringValue", "StringValue", "string"] {
        if let Some(s) = attr.get(key).and_then(Value::as_str) {
            return Some(s.to_owned());
        }
    }
    if let Some(nested) = attr.get("value") {
        if nested.is_object() {
            for key in ["string_value", "stringValue", "StringValue", "string"] {
                if let Some(s) = nested.get(key).and_then(Value::as_str) {
                    return Some(s.to_owned());
                }
            }
        } else if let Some(s) = nested.as_str() {
            return Some(s.to_owned());
        }
    }
    None
}

fn parse_account_summary(data: &Value) -> Result<PcapAccountSummary> {
    let basic = data
        .get("BasicInfoNotify")
        .context("抓包数据缺少 BasicInfoNotify，请确认录入了完整登录过程")?;
    let uid = json_string_or_int(basic.get("id"))
        .filter(|s| (6..=20).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()))
        .context("抓包 BasicInfoNotify 中缺少有效 UID")?;

    let mut level = 0u32;
    let mut world_level = 0u32;
    let mut name = String::new();
    let attrs = basic
        .get("attributes")
        .or_else(|| basic.get("Attributes"))
        .and_then(Value::as_array);
    if let Some(attrs) = attrs {
        for attr in attrs {
            let Some(key) = json_i64(attr.get("key")) else {
                continue;
            };
            match key {
                0 => {
                    if let Some(v) = attr_int32(attr).and_then(|v| u32::try_from(v).ok()) {
                        level = v;
                    }
                }
                7 => {
                    if let Some(s) = attr_string(attr) {
                        name = s.trim().to_owned();
                    }
                }
                11 => {
                    if let Some(v) = attr_int32(attr).and_then(|v| u32::try_from(v).ok()) {
                        world_level = v;
                    }
                }
                _ => {}
            }
        }
    }
    if name.is_empty() {
        name = "漂泊者".into();
    }

    let ach = data.get("AchievementInfoResponse");
    let achievement_count = ach
        .and_then(|a| {
            json_u32(a.get("finish_count")).or_else(|| json_u32(a.get("finished_achievement_num")))
        })
        .unwrap_or_default();
    let achievement_star = ach
        .and_then(|a| {
            json_u32(a.get("star_count")).or_else(|| json_u32(a.get("achievement_finished_star")))
        })
        .unwrap_or_default();

    Ok(PcapAccountSummary {
        uid,
        name,
        level,
        world_level,
        achievement_count,
        achievement_star,
    })
}

#[derive(Clone, Debug)]
struct RawWeapon {
    weapon_id: u32,
    level: u32,
    breach: u32,
    reson_level: u32,
    role_id: u32,
}

fn extract_weapons(data: &Value) -> (usize, HashMap<u32, RawWeapon>) {
    let Some(list) = data
        .get("WeaponItemResponse")
        .and_then(|w| w.get("weapon_item_list"))
        .and_then(Value::as_array)
    else {
        return (0, HashMap::new());
    };
    let mut by_role = HashMap::new();
    let mut count = 0usize;
    for item in list {
        let Some(weapon_id) = json_u32(item.get("id")).filter(|id| *id > 0) else {
            continue;
        };
        count += 1;
        let role_id = json_u32(item.get("role_id")).unwrap_or_default();
        if role_id == 0 {
            continue;
        }
        let level = json_u32(item.get("weapon_level")).unwrap_or(1).max(1);
        let breach = json_u32(item.get("weapon_breach"))
            .filter(|b| *b > 0)
            .unwrap_or_else(|| breach_for_level(level));
        let reson_level = json_u32(item.get("weapon_reson_level"))
            .unwrap_or(1)
            .clamp(1, 5);
        by_role.insert(
            role_id,
            RawWeapon {
                weapon_id,
                level,
                breach,
                reson_level,
                role_id,
            },
        );
    }
    (count, by_role)
}

fn format_prop_value(spec: &PropSpec, raw_val: &Value) -> Option<String> {
    if let Some(s) = raw_val.as_str()
        && s.contains('%')
    {
        return Some(s.trim().to_owned());
    }
    let numeric = raw_val.as_f64().or_else(|| {
        raw_val
            .as_str()
            .and_then(|s| s.trim().trim_end_matches('%').parse::<f64>().ok())
    })?;
    if !numeric.is_finite() {
        return None;
    }
    if spec.is_percent {
        let pct = if numeric > 100.0 {
            numeric / 100.0
        } else {
            numeric
        };
        Some(format_clean_percent(pct))
    } else {
        Some(format!("{}", numeric.round() as i64))
    }
}

fn format_clean_percent(pct: f64) -> String {
    let rounded = (pct * 100.0).round() / 100.0;
    let formatted = format!("{rounded:.2}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    format!("{trimmed}%")
}

fn convert_props(raw_list: Option<&Value>) -> Option<Vec<EchoProperty>> {
    let arr = raw_list.and_then(Value::as_array)?;
    let mut props = Vec::new();
    for prop in arr {
        let Some(prop_id) = json_u32(prop.get("phantom_prop_id")) else {
            continue;
        };
        let Some(spec) = resolve_prop_spec(prop_id) else {
            continue;
        };
        let Some(val) = prop.get("value").and_then(|v| format_prop_value(&spec, v)) else {
            continue;
        };
        props.push(EchoProperty {
            attribute_name: spec.name.to_owned(),
            attribute_value: val,
            extra: BTreeMap::new(),
        });
    }
    (!props.is_empty()).then_some(props)
}

fn build_echo_loadout(
    role_id: u32,
    equip_by_role: &HashMap<u32, Vec<&Value>>,
    catalog: &Catalog,
) -> Option<EchoLoadout> {
    let items = equip_by_role.get(&role_id)?;
    if items.is_empty() {
        return Some(EchoLoadout {
            cost: 0,
            equip_phantom_list: Some(Vec::new()),
            extra: BTreeMap::new(),
        });
    }

    let mut equipped = Vec::with_capacity(items.len());
    let mut total_cost = 0u32;

    for item in items.iter().take(5) {
        let Some(phantom_prop_id) = json_u32(item.get("id")).filter(|id| *id > 0) else {
            continue;
        };
        let rarity = (phantom_prop_id % 10).clamp(1, 5);
        let raw_monster_id = phantom_prop_id / 10;
        let (monster_id, echo_entry) =
            if let Some(entry) = catalog.entry_for(CatalogKind::Echo, raw_monster_id) {
                (raw_monster_id, entry)
            } else if let Some(mapped) = strange_monster_id(raw_monster_id)
                && let Some(entry) = catalog.entry_for(CatalogKind::Echo, mapped)
            {
                (mapped, entry)
            } else {
                tracing::warn!(role_id, phantom_prop_id, "抓包声骸未命中本地图鉴，已跳过");
                continue;
            };

        let cost = echo_cost_from_catalog(&echo_entry.data);
        total_cost = total_cost.saturating_add(cost);
        let fetter_group_id = json_u32(item.get("fetter_group_id")).unwrap_or_default();
        let fetter_name = echo_entry
            .data
            .get("group")
            .and_then(|g| g.get(fetter_group_id.to_string()))
            .and_then(|entry| entry.get("name"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                catalog
                    .entry_for(CatalogKind::Sonata, fetter_group_id)
                    .map(|s| s.name.clone())
            })
            .unwrap_or_else(|| format!("未知套装({fetter_group_id})"));
        let level = json_u32(item.get("phantom_level")).unwrap_or_default();

        equipped.push(Some(EquippedEcho {
            phantom_prop: Echo {
                phantom_prop_id,
                phantom_id: monster_id,
                name: echo_entry.name.clone(),
                quality: rarity,
                cost,
                skill_description: None,
                extra: BTreeMap::new(),
            },
            cost,
            quality: rarity,
            level,
            fetter_detail: Sonata {
                group_id: fetter_group_id,
                name: fetter_name,
                num: items.len().min(5) as u32,
                first_description: None,
                second_description: None,
                extra: BTreeMap::new(),
            },
            main_props: convert_props(item.get("phantom_main_prop")),
            sub_props: convert_props(item.get("phantom_sub_prop")),
            extra: BTreeMap::new(),
        }));
    }

    Some(EchoLoadout {
        cost: total_cost,
        equip_phantom_list: Some(equipped),
        extra: BTreeMap::new(),
    })
}

fn build_skills(role_id: u32, raw_skills: Option<&Value>) -> Vec<LeveledSkill> {
    let mut skill_map = HashMap::<u64, u32>::new();
    let mut min_value_key: Option<(u32, u64)> = None;
    if let Some(arr) = raw_skills.and_then(Value::as_array) {
        for item in arr {
            let Some(key) = item
                .get("key")
                .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
            else {
                continue;
            };
            let val = json_u32(item.get("value")).unwrap_or(1).clamp(1, 20);
            skill_map.insert(key, val);
            match min_value_key {
                None => min_value_key = Some((val, key)),
                Some((cur_val, _)) if val < cur_val => min_value_key = Some((val, key)),
                _ => {}
            }
        }
    }

    let levels = if let Some((_, min_key)) = min_value_key {
        let base = min_key / 100;
        let offsets = [1u64, 2, 3, 6, 7];
        offsets.map(|offset| {
            skill_map
                .get(&(base * 100 + offset))
                .copied()
                .unwrap_or(1)
                .clamp(1, 20)
        })
    } else {
        [1, 1, 1, 1, 1]
    };

    CORE_SKILL_KINDS
        .iter()
        .zip(levels)
        .enumerate()
        .map(|(idx, (kind, level))| LeveledSkill {
            skill: Skill {
                id: role_id.saturating_mul(100).saturating_add(idx as u32 + 1),
                kind: (*kind).to_owned(),
                name: (*kind).to_owned(),
                description: String::new(),
                extra: BTreeMap::new(),
            },
            level,
            extra: BTreeMap::new(),
        })
        .collect()
}

fn build_weapon(
    role_id: u32,
    weapon_type_id: u32,
    weapons_by_role: &HashMap<u32, RawWeapon>,
    catalog: &Catalog,
) -> WeaponLoadout {
    if let Some(raw) = weapons_by_role.get(&role_id)
        && raw.role_id == role_id
    {
        let entry = catalog.entry_for(CatalogKind::Weapon, raw.weapon_id);
        let weapon_name = entry
            .map(|e| e.name.clone())
            .unwrap_or_else(|| format!("武器{}", raw.weapon_id));
        let weapon_star_level = entry
            .and_then(|e| json_u32(e.data.get("starLevel")))
            .unwrap_or(4);
        let weapon_type = entry
            .and_then(|e| json_u32(e.data.get("type")))
            .unwrap_or(weapon_type_id);
        return WeaponLoadout {
            weapon: Weapon {
                weapon_id: raw.weapon_id,
                weapon_name,
                weapon_type,
                weapon_star_level,
                weapon_effect_name: None,
                extra: BTreeMap::new(),
            },
            level: raw.level,
            breach: Some(raw.breach),
            reson_level: Some(raw.reson_level),
            extra: BTreeMap::new(),
        };
    }

    // 未找到装备武器时回退到对应武器类型的 1 星教学武器，确保主表 weapon_id > 0 约束成立。
    let fallback_id = default_starter_weapon_id(weapon_type_id);
    let entry = catalog.entry_for(CatalogKind::Weapon, fallback_id);
    WeaponLoadout {
        weapon: Weapon {
            weapon_id: fallback_id,
            weapon_name: entry
                .map(|e| e.name.clone())
                .unwrap_or_else(|| "教学武器".into()),
            weapon_type: weapon_type_id,
            weapon_star_level: entry
                .and_then(|e| json_u32(e.data.get("starLevel")))
                .unwrap_or(1),
            weapon_effect_name: None,
            extra: BTreeMap::new(),
        },
        level: 1,
        breach: Some(0),
        reson_level: Some(1),
        extra: BTreeMap::new(),
    }
}

/// 解析 Wuthery PCAP 解析服务返回的 JSON 载荷，产出规范化角色面板列表。
pub fn parse_pcap_response(payload: &Value, catalog: &Catalog) -> Result<ParsedPcapResult> {
    if let Some(err) = payload
        .get("error")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        anyhow::bail!("抓包解析服务返回错误：{err}");
    }

    let data = match payload.get("data") {
        Some(v) if v.is_object() => v,
        _ => payload,
    };
    ensure!(data.is_object(), "抓包解析结果格式无效");

    let account = parse_account_summary(data)?;
    let (weapon_count, weapons_by_role) = extract_weapons(data);

    let mut phantom_by_incr: HashMap<i64, &Value> = HashMap::new();
    let mut equip_by_role: HashMap<u32, Vec<&Value>> = HashMap::new();
    if let Some(phantom_resp) = data.get("PhantomItemResponse") {
        if let Some(items) = phantom_resp
            .get("phantom_item_list")
            .and_then(Value::as_array)
        {
            for item in items {
                if let Some(incr_id) = json_i64(item.get("incr_id")).filter(|id| *id > 0) {
                    phantom_by_incr.insert(incr_id, item);
                }
            }
        }
        if let Some(equips) = phantom_resp.get("equip_info").and_then(Value::as_array) {
            for equip in equips {
                let Some(role_id) = json_u32(equip.get("role_id")).filter(|id| *id > 0) else {
                    continue;
                };
                let Some(incr_ids) = equip
                    .get("phantom_item_incr_id")
                    .and_then(Value::as_array)
                    .filter(|arr| arr.len() <= 5)
                else {
                    continue;
                };
                let list: Vec<&Value> = incr_ids
                    .iter()
                    .filter_map(|v| json_i64(Some(v)).filter(|id| *id > 0))
                    .filter_map(|id| phantom_by_incr.get(&id).copied())
                    .collect();
                if !list.is_empty() {
                    equip_by_role.insert(role_id, list);
                }
            }
        }
    }

    let role_list = data
        .get("PbGetRoleListNotify")
        .and_then(|r| r.get("role_list"))
        .and_then(Value::as_array)
        .context("抓包数据缺少 PbGetRoleListNotify.role_list，请确认录入了完整登录过程")?;
    ensure!(!role_list.is_empty(), "抓包数据中未包含任何角色信息");

    let mut details = Vec::with_capacity(role_list.len());
    let mut skipped_characters = Vec::new();
    let mut seen_roles = std::collections::BTreeSet::new();

    for role in role_list {
        let Some(role_id) = json_u32(role.get("role_id")).filter(|id| *id > 0) else {
            continue;
        };
        if !seen_roles.insert(role_id) {
            continue;
        }
        let Some(char_entry) = catalog.entry_for(CatalogKind::Character, role_id) else {
            skipped_characters.push(role_id);
            continue;
        };
        let level = json_u32(role.get("level")).unwrap_or(1).clamp(1, 90);
        let breach = json_u32(role.get("breakthrough"))
            .filter(|b| *b > 0)
            .unwrap_or_else(|| breach_for_level(level));
        let chain_unlocked = json_u32(role.get("resonant_chain_group_index"))
            .unwrap_or_default()
            .min(6);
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
            chain_unlock_num: Some(chain_unlocked),
            attribute_name: attribute_name_zh(attribute_id).map(str::to_owned),
            weapon_type_name: weapon_type_name_zh(weapon_type_id).map(str::to_owned),
            extra: BTreeMap::new(),
        };
        let chain_list = (1..=6)
            .map(|order| ResonanceChain {
                order,
                unlocked: order <= chain_unlocked,
                name: None,
                description: None,
                extra: BTreeMap::new(),
            })
            .collect();
        let weapon_data = build_weapon(role_id, weapon_type_id, &weapons_by_role, catalog);
        let skill_list = build_skills(role_id, role.get("skills"));
        let phantom_data = build_echo_loadout(role_id, &equip_by_role, catalog);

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
        details.push(detail);
    }

    ensure!(
        !details.is_empty(),
        "抓包中的角色均未命中当前图鉴，请先更新插件资源后重试"
    );

    Ok(ParsedPcapResult {
        account,
        details,
        skipped_characters,
        weapon_count,
        equipped_echo_roles: equip_by_role.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_wuthery_pcap_payload_into_normalized_character_details() {
        let catalog = Catalog::bundled().unwrap();
        let payload = json!({
            "data": {
                "BasicInfoNotify": {
                    "id": 700123456,
                    "attributes": [
                        {"key": 0, "int32_value": 80},
                        {"key": 7, "string_value": "GlobalRover"},
                        {"key": 11, "int32_value": 8}
                    ]
                },
                "AchievementInfoResponse": {
                    "finish_count": 321,
                    "star_count": 654
                },
                "PbGetRoleListNotify": {
                    "role_list": [
                        {
                            "role_id": 1304,
                            "level": 90,
                            "breakthrough": 6,
                            "resonant_chain_group_index": 2,
                            "skills": [
                                {"key": 1001201, "value": 8},
                                {"key": 1001202, "value": 10},
                                {"key": 1001203, "value": 10},
                                {"key": 1001206, "value": 10},
                                {"key": 1001207, "value": 6}
                            ]
                        }
                    ]
                },
                "WeaponItemResponse": {
                    "weapon_item_list": [
                        {
                            "id": 21010026,
                            "incr_id": 101,
                            "weapon_level": 90,
                            "weapon_breach": 6,
                            "weapon_reson_level": 1,
                            "role_id": 1304
                        }
                    ]
                },
                "PhantomItemResponse": {
                    "equip_info": [
                        {
                            "role_id": 1304,
                            "phantom_item_incr_id": [5001, 0, 0, 0, 0]
                        }
                    ],
                    "phantom_item_list": [
                        {
                            "incr_id": 5001,
                            "id": 60000015,
                            "fetter_group_id": 3,
                            "phantom_level": 25,
                            "phantom_main_prop": [
                                {"phantom_prop_id": 5001, "value": 2200},
                                {"phantom_prop_id": 50001, "value": 150}
                            ],
                            "phantom_sub_prop": [
                                {"phantom_prop_id": 11, "value": 870},
                                {"phantom_prop_id": 12, "value": 1860},
                                {"phantom_prop_id": 2, "value": 40}
                            ]
                        }
                    ]
                }
            }
        });

        let parsed = parse_pcap_response(&payload, &catalog).unwrap();
        assert_eq!(parsed.account.uid, "700123456");
        assert_eq!(parsed.account.name, "GlobalRover");
        assert_eq!(parsed.account.level, 80);
        assert_eq!(parsed.account.world_level, 8);
        assert_eq!(parsed.account.achievement_count, 321);
        assert_eq!(parsed.account.achievement_star, 654);
        assert_eq!(parsed.details.len(), 1);

        let jinhsi = &parsed.details[0];
        assert_eq!(jinhsi.role.role_id, 1304);
        assert_eq!(jinhsi.role.role_name, "今汐");
        assert_eq!(jinhsi.level, 90);
        assert_eq!(jinhsi.role.chain_unlock_num, Some(2));
        assert_eq!(jinhsi.weapon_data.weapon.weapon_id, 21010026);
        assert_eq!(jinhsi.weapon_data.level, 90);

        let skill_levels: Vec<u32> = jinhsi.skill_list.iter().map(|s| s.level).collect();
        assert_eq!(skill_levels, vec![8, 10, 10, 10, 6]);

        let loadout = jinhsi.phantom_data.as_ref().unwrap();
        assert_eq!(loadout.cost, 1);
        let echo = loadout.equip_phantom_list.as_ref().unwrap()[0]
            .as_ref()
            .unwrap();
        assert_eq!(echo.phantom_prop.phantom_id, 390070051);
        assert_eq!(echo.fetter_detail.group_id, 3);
        assert_eq!(echo.fetter_detail.name, "彻空冥雷");
        assert_eq!(echo.main_props.as_ref().unwrap()[0].attribute_name, "暴击");
        assert_eq!(echo.main_props.as_ref().unwrap()[0].attribute_value, "22%");
        assert_eq!(echo.main_props.as_ref().unwrap()[1].attribute_name, "攻击");
        assert_eq!(echo.main_props.as_ref().unwrap()[1].attribute_value, "150");
        assert_eq!(echo.sub_props.as_ref().unwrap()[0].attribute_name, "暴击");
        assert_eq!(echo.sub_props.as_ref().unwrap()[0].attribute_value, "8.7%");
        assert_eq!(
            echo.sub_props.as_ref().unwrap()[1].attribute_name,
            "暴击伤害"
        );
        assert_eq!(echo.sub_props.as_ref().unwrap()[1].attribute_value, "18.6%");
    }
}
