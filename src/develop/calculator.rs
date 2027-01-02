//! Pure cultivation costs. No inventory, account lookup, refresh, or network access.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

use anyhow::{Result, anyhow, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::model::*;
use crate::{
    catalog::{Catalog, CatalogKind},
    integrations::kuro::{
        KuroBatchRoleCost, KuroOnlineRole, KuroOnlineWeapon, KuroRoleCostRequest,
        KuroRoleCultivateStatus, KuroSkillLevelUp,
    },
};

const EXPERIENCE: &[u8] = include_bytes!("../../assets/develop/experience.json");
const MANIFEST: &[u8] = include_bytes!("../../assets/develop/manifest.json");
const SKILL_KINDS: [&str; 5] = ["常态攻击", "共鸣技能", "共鸣解放", "变奏技能", "共鸣回路"];
const ADVANCE_KEYS: [&str; 10] = [
    "2-1", "2-2", "2-3", "2-4", "2-5", "3-1", "3-2", "3-3", "3-4", "3-5",
];

fn user_error(message: &str) -> anyhow::Error {
    DevelopUserError(message.into()).into()
}

#[derive(Deserialize)]
struct ExperienceItem {
    experience: u64,
    id: u32,
    cost: u64,
}
#[derive(Deserialize)]
struct CharacterExperience {
    level_cost: BTreeMap<u32, u64>,
    items: Vec<ExperienceItem>,
}
#[derive(Deserialize)]
struct WeaponExperience {
    level_cost: BTreeMap<u32, BTreeMap<u32, u64>>,
    items: Vec<ExperienceItem>,
}
#[derive(Deserialize)]
struct ExperiencePack {
    format_version: u32,
    source_revision: String,
    catalog_sha256: String,
    character: CharacterExperience,
    weapon: WeaponExperience,
    skill_tree_breach_map: BTreeMap<u32, Vec<String>>,
    skill_tree_map: Vec<(String, String, Vec<String>)>,
    traveler_pairs: BTreeMap<u32, Vec<u32>>,
}
#[derive(Deserialize)]
struct ExperienceManifest {
    format_version: u32,
    source_revision: String,
    catalog_sha256: String,
    sha256: String,
    bytes: usize,
}

fn experience(catalog: &Catalog) -> Result<(&'static ExperiencePack, String)> {
    static PACK: OnceLock<ExperiencePack> = OnceLock::new();
    let manifest: ExperienceManifest = serde_json::from_slice(MANIFEST)?;
    ensure!(
        manifest.format_version == 1
            && manifest.bytes == EXPERIENCE.len()
            && format!("{:x}", Sha256::digest(EXPERIENCE)) == manifest.sha256
            && manifest.catalog_sha256 == catalog.version(),
        "培养经验包与素材版本不一致"
    );
    if PACK.get().is_none() {
        let pack: ExperiencePack = serde_json::from_slice(EXPERIENCE)?;
        ensure!(
            pack.format_version == 1
                && pack.source_revision == manifest.source_revision
                && pack.catalog_sha256 == manifest.catalog_sha256,
            "培养经验来源信息不一致"
        );
        for items in [&pack.character.items, &pack.weapon.items] {
            ensure!(
                items.len() == 4
                    && items.iter().all(|item| item.experience > 0)
                    && items
                        .windows(2)
                        .all(|pair| pair[0].experience > pair[1].experience),
                "培养经验材料配置无效"
            );
        }
        let _ = PACK.set(pack);
    }
    Ok((
        PACK.get().ok_or_else(|| anyhow!("培养经验包未初始化"))?,
        manifest.sha256,
    ))
}

#[derive(Deserialize)]
struct MaterialCount {
    key: u32,
    value: u64,
}
#[derive(Deserialize)]
struct SkillNode {
    skill: StaticSkill,
}
#[derive(Deserialize)]
struct StaticSkill {
    #[serde(default)]
    name: String,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    consume: BTreeMap<u32, Vec<MaterialCount>>,
}
#[derive(Deserialize)]
struct StaticCharacter {
    #[serde(rename = "weaponTypeId")]
    weapon_type: u32,
    ascensions: BTreeMap<u32, Vec<MaterialCount>>,
    #[serde(rename = "skillTree")]
    skill_tree: BTreeMap<u8, SkillNode>,
}
#[derive(Deserialize)]
struct StaticWeapon {
    #[serde(rename = "starLevel")]
    star_level: u32,
    #[serde(rename = "type")]
    weapon_type: u32,
    ascensions: BTreeMap<u32, Vec<MaterialCount>>,
}

type Bucket = BTreeMap<u32, u64>;

fn add(bucket: &mut Bucket, id: u32, amount: u64) -> Result<()> {
    ensure!(id > 0, "培养材料 ID 无效");
    if amount > 0 {
        let value = bucket
            .get(&id)
            .copied()
            .unwrap_or(0)
            .checked_add(amount)
            .ok_or_else(|| anyhow!("培养材料合计超出范围"))?;
        bucket.insert(id, value);
    }
    Ok(())
}
fn add_counts(bucket: &mut Bucket, counts: &[MaterialCount]) -> Result<()> {
    for material in counts {
        add(bucket, material.key, material.value)?;
    }
    Ok(())
}
fn merge(bucket: &mut Bucket, other: &Bucket) -> Result<()> {
    for (&id, &amount) in other {
        add(bucket, id, amount)?;
    }
    Ok(())
}

fn exp_cost(
    bucket: &mut Bucket,
    levels: &BTreeMap<u32, u64>,
    items: &[ExperienceItem],
    start: u32,
    target: u32,
) -> Result<()> {
    let mut remaining = 0_u64;
    for level in start..target {
        remaining = remaining
            .checked_add(
                *levels
                    .get(&level)
                    .ok_or_else(|| anyhow!("培养经验表缺少目标等级"))?,
            )
            .ok_or_else(|| anyhow!("培养经验合计超出范围"))?;
    }
    let mut money = 0_u64;
    for (index, item) in items.iter().enumerate() {
        let count = if index + 1 == items.len() {
            remaining.div_ceil(item.experience)
        } else {
            remaining / item.experience
        };
        remaining %= item.experience;
        add(bucket, item.id, count)?;
        money = money
            .checked_add(
                count
                    .checked_mul(item.cost)
                    .ok_or_else(|| anyhow!("经验材料费用超出范围"))?,
            )
            .ok_or_else(|| anyhow!("经验材料费用超出范围"))?;
    }
    add(bucket, 2, money)
}

fn breach_from_level(level: u32) -> u32 {
    match level {
        1..=20 => 0,
        21..=40 => 1,
        41..=50 => 2,
        51..=60 => 3,
        61..=70 => 4,
        71..=80 => 5,
        _ => 6,
    }
}
fn breach(level: u32, known: Option<u32>, label: &str, notes: &mut Vec<String>) -> Result<u32> {
    if let Some(phase) = known {
        let minimum = [1, 20, 40, 50, 60, 70, 80];
        let maximum = [20, 40, 50, 60, 70, 80, 90];
        ensure!(
            phase <= 6 && (minimum[phase as usize]..=maximum[phase as usize]).contains(&level),
            user_error("已存等级与突破阶段不一致，无法可靠规划，请刷新面板。")
        );
        Ok(phase)
    } else {
        notes.push(format!(
            "{label}未返回突破阶段，按原等级区间推定；处于等级上限时可能已提前突破，成本仅为估算。"
        ));
        Ok(breach_from_level(level))
    }
}

fn materials(catalog: &Catalog, bucket: &Bucket) -> Vec<DevelopMaterialCost> {
    bucket
        .iter()
        .map(|(&id, &quantity)| {
            let material = catalog.entry_for(CatalogKind::Material, id);
            DevelopMaterialCost {
                id,
                quantity,
                name: material.map_or_else(|| "未收录材料".into(), |entry| entry.name.clone()),
                quality: material
                    .and_then(|entry| entry.data.get("rarity")?.as_u64())
                    .and_then(|value| u32::try_from(value).ok()),
                material_type: material
                    .and_then(|entry| entry.data.get("type")?.as_u64())
                    .and_then(|value| u32::try_from(value).ok()),
            }
        })
        .collect()
}

fn validate_inputs(inputs: &[DevelopRoleInput]) -> Result<()> {
    ensure!(
        (1..=2).contains(&inputs.len()),
        user_error("培养规划一次支持 1–2 个角色。")
    );
    let mut seen = BTreeSet::new();
    for input in inputs {
        ensure!(
            input.role_id > 0 && seen.insert(input.role_id),
            user_error("培养角色 ID 无效或重复。")
        );
        if let Some(detail) = &input.detail {
            ensure!(
                detail.role.role_id == input.role_id
                    && detail.level == detail.role.level
                    && (1..=90).contains(&detail.role.level),
                user_error("已存角色面板与规划角色不一致或等级无效。")
            );
        }
    }
    Ok(())
}

pub fn calculate(catalog: &Catalog, inputs: &[DevelopRoleInput]) -> Result<DevelopReport> {
    validate_inputs(inputs)?;
    let (experience, experience_version) = experience(catalog)?;
    let mut result = DevelopReport { roles: Vec::new(), total: Vec::new(), notes: vec![
        "仅计算从指定起点达到目标的培养成本；未查询库存，不将成本称为仍缺材料。经验按原规则优先使用高品质材料，最低品质向上取整，含消耗贝币。".into(),
    ], catalog_version: catalog.version().into(), experience_version };
    let mut grand_total = Bucket::new();
    for input in inputs {
        let entry = catalog
            .entry_for(CatalogKind::Character, input.role_id)
            .ok_or_else(|| user_error("静态素材未收录该培养角色。"))?;
        let character: StaticCharacter = serde_json::from_value(entry.data.clone())
            .map_err(|_| anyhow!("角色培养素材结构无效"))?;
        let mut notes = Vec::new();
        let start_level = input.detail.as_ref().map_or(1, |detail| detail.role.level);
        let current_breach = if let Some(detail) = &input.detail {
            breach(start_level, detail.role.breach, "角色", &mut notes)?
        } else {
            0
        };
        if input.detail.is_none() {
            notes.push(
                "没有本角色的已存面板，按角色 1 级、五项技能 1 级估算；不表示实际拥有情况。".into(),
            );
        }
        let mut role_costs = Bucket::new();
        exp_cost(
            &mut role_costs,
            &experience.character.level_cost,
            &experience.character.items,
            start_level,
            90,
        )?;
        for (&phase, counts) in &character.ascensions {
            if phase > current_breach && phase <= 6 {
                add_counts(&mut role_costs, counts)?;
            }
        }

        let mut skills = Vec::new();
        let mut skill_costs = Bucket::new();
        let known_nodes: BTreeSet<u8> = experience
            .skill_tree_breach_map
            .values()
            .flatten()
            .map(|key| key.parse().map_err(|_| anyhow!("培养技能树来源编号无效")))
            .collect::<Result<_>>()?;
        if let Some(unlocked) = &input.unlocked_nodes {
            ensure!(
                unlocked.iter().all(|node| known_nodes.contains(node)),
                user_error("技能侧枝解锁证据包含未知节点。")
            );
        }
        for (&node, tree) in &character.skill_tree {
            let skill = &tree.skill;
            let base_kind = skill
                .kind
                .as_deref()
                .filter(|kind| SKILL_KINDS.contains(kind));
            if let Some(kind) = base_kind {
                let matches: Vec<_> = input
                    .detail
                    .as_ref()
                    .into_iter()
                    .flat_map(|detail| &detail.skill_list)
                    .filter(|skill| skill.skill.kind == kind)
                    .collect();
                ensure!(
                    matches.len() <= 1,
                    user_error("已存面板含重复培养技能类型，无法确认起点。")
                );
                let known_level = matches
                    .first()
                    .map(|skill| skill.level)
                    .filter(|level| *level > 0);
                ensure!(
                    known_level.is_none_or(|level| level <= 20),
                    user_error("已存技能等级超出可识别范围。")
                );
                let start = known_level.unwrap_or(1);
                if known_level.is_none() && input.detail.is_some() {
                    notes.push(format!("{kind}等级未返回或为 0，按 1 级估算。"));
                }
                for (&level, consume) in &skill.consume {
                    if level > start && level <= 10 {
                        add_counts(&mut skill_costs, consume)?;
                    }
                }
                skills.push(DevelopSkillPlan {
                    node,
                    name: skill.name.clone(),
                    kind: kind.into(),
                    start_level: start,
                    target_level: start.max(10),
                    estimated: known_level.is_none(),
                });
            } else if skill.consume.values().any(|counts| !counts.is_empty()) {
                let unlocked = input
                    .unlocked_nodes
                    .as_ref()
                    .is_some_and(|nodes| nodes.contains(&node));
                if !unlocked {
                    for consume in skill.consume.values() {
                        add_counts(&mut skill_costs, consume)?;
                    }
                }
                skills.push(DevelopSkillPlan {
                    node,
                    name: skill.name.clone(),
                    kind: skill.kind.clone().unwrap_or_else(|| "技能侧枝".into()),
                    start_level: u32::from(unlocked),
                    target_level: 1,
                    estimated: input.unlocked_nodes.is_none(),
                });
            }
        }
        if input.unlocked_nodes.is_none()
            && skills
                .iter()
                .any(|skill| !SKILL_KINDS.contains(&skill.kind.as_str()))
        {
            notes.push("技能侧枝与固有技能的真实解锁情况未返回，按全部待解锁估算；不因角色已满级或突破阶段较高而推定已解锁，实际成本可能更少。".into());
        }

        let selected_weapon = input
            .detail
            .as_ref()
            .map(|detail| detail.weapon_data.weapon.weapon_id)
            .or_else(|| catalog.signature_weapon(&[input.role_id]).ok());
        let mut weapon_costs = Bucket::new();
        let weapon = if let Some(id) = selected_weapon {
            let entry = catalog
                .entry_for(CatalogKind::Weapon, id)
                .ok_or_else(|| user_error("静态素材未收录已存武器，无法可靠规划。"))?;
            let weapon: StaticWeapon = serde_json::from_value(entry.data.clone())
                .map_err(|_| anyhow!("武器培养素材结构无效"))?;
            ensure!(
                weapon.weapon_type == character.weapon_type && (1..=5).contains(&weapon.star_level),
                user_error("已存武器类型或星级与角色不一致。")
            );
            let target = if weapon.star_level <= 2 { 70 } else { 90 };
            let start = input
                .detail
                .as_ref()
                .map_or(1, |detail| detail.weapon_data.level);
            ensure!(
                (1..=target).contains(&start),
                user_error("已存武器等级超出该星级培养上限。")
            );
            let phase = if let Some(detail) = &input.detail {
                breach(start, detail.weapon_data.breach, "武器", &mut notes)?
            } else {
                0
            };
            exp_cost(
                &mut weapon_costs,
                experience
                    .weapon
                    .level_cost
                    .get(&weapon.star_level)
                    .ok_or_else(|| anyhow!("武器经验表缺少实际星级"))?,
                &experience.weapon.items,
                start,
                target,
            )?;
            for (&key, counts) in &weapon.ascensions {
                let next_phase = key
                    .checked_add(1)
                    .ok_or_else(|| anyhow!("武器突破编号无效"))?;
                if next_phase > phase && next_phase <= breach_from_level(target) {
                    add_counts(&mut weapon_costs, counts)?;
                }
            }
            if input.detail.is_none() {
                notes.push("没有已存武器，使用该角色明确的静态专武映射，从 1 级估算；不表示实际拥有该武器。".into());
            }
            Some(DevelopWeaponPlan {
                id,
                name: entry.name.clone(),
                star_level: weapon.star_level,
                start_level: start,
                target_level: target,
                estimated: input.detail.is_none(),
            })
        } else {
            notes.push("没有已存武器，也未找到明确专武映射；本报告不包含武器培养成本。".into());
            None
        };
        let mut all_costs = role_costs.clone();
        merge(&mut all_costs, &skill_costs)?;
        merge(&mut all_costs, &weapon_costs)?;
        merge(&mut grand_total, &all_costs)?;
        result.roles.push(DevelopRolePlan {
            role_id: input.role_id,
            name: entry.name.clone(),
            start_level,
            target_level: 90,
            checked_at: input.checked_at,
            live_detail: input.live_detail,
            estimated: input.detail.is_none()
                || skills.iter().any(|skill| skill.estimated)
                || notes.iter().any(|note| note.contains("推定")),
            skills,
            weapon,
            role_costs: materials(catalog, &role_costs),
            skill_costs: materials(catalog, &skill_costs),
            weapon_costs: materials(catalog, &weapon_costs),
            all_costs: materials(catalog, &all_costs),
            notes,
        });
    }
    result.total = materials(catalog, &grand_total);
    Ok(result)
}

pub fn online_plan(
    catalog: &Catalog,
    inputs: &[DevelopRoleInput],
    owned: &[u32],
    statuses: &[KuroRoleCultivateStatus],
    online_roles: &[KuroOnlineRole],
    online_weapons: &[KuroOnlineWeapon],
) -> Result<DevelopOnlinePlan> {
    validate_inputs(inputs)?;
    let (experience, _) = experience(catalog)?;
    let mut plan = DevelopOnlinePlan {
        requests: Vec::new(),
        notes: Vec::new(),
    };
    let mut selected = BTreeSet::new();
    for input in inputs {
        let pair = experience.traveler_pairs.get(&input.role_id);
        let role_id = if owned.contains(&input.role_id) {
            input.role_id
        } else {
            pair.and_then(|ids| ids.iter().find(|id| owned.contains(id)))
                .copied()
                .unwrap_or(input.role_id)
        };
        ensure!(
            selected.insert(role_id),
            user_error("两项规划对应同一实际角色，请合并后查询。")
        );
        ensure!(
            online_roles
                .iter()
                .any(|role| role.role_id == Some(role_id)),
            user_error("在线培养目录未收录请求角色，无法提交在线计划。")
        );
        let role_name = catalog
            .entry_for(CatalogKind::Character, role_id)
            .map(|entry| entry.name.as_str())
            .unwrap_or("该角色");
        if role_id != input.role_id {
            plan.notes
                .push(format!("已按本人拥有的同形态角色（{role_name}）进行规划。"));
        }
        let is_owned = owned.contains(&role_id);
        if !is_owned {
            plan.notes.push(format!(
                "{role_name} 不在本人拥有列表中，按角色和五项技能 1 级规划；不表示已拥有该角色。"
            ));
        }
        let status = if is_owned {
            let matches: Vec<_> = statuses
                .iter()
                .filter(|status| status.role_id == Some(role_id))
                .collect();
            ensure!(
                matches.len() == 1,
                user_error("未能从库街区获取当前培养进度，请改用离线估算。")
            );
            Some(matches[0])
        } else {
            None
        };
        let start = status.and_then(|status| status.role_level).unwrap_or(1);
        ensure!(
            !is_owned || status.and_then(|status| status.role_level).is_some(),
            user_error("未能获取角色当前等级，请改用离线估算。")
        );
        ensure!(
            (1..=90).contains(&start),
            user_error("在线角色等级超出培养范围。")
        );
        let mut skill_level_up_list = Vec::new();
        for kind in SKILL_KINDS {
            let matches: Vec<_> = status
                .and_then(|status| status.skill_level_list.as_deref())
                .into_iter()
                .flatten()
                .filter(|skill| skill.skill_type.as_deref() == Some(kind))
                .collect();
            ensure!(
                matches.len() <= 1,
                user_error("在线技能类型重复，无法确认培养起点。")
            );
            let known = matches
                .first()
                .and_then(|skill| skill.level)
                .filter(|level| *level > 0);
            let level = known.unwrap_or(1);
            ensure!(
                (1..=20).contains(&level),
                user_error("在线技能等级超出培养接口范围。")
            );
            if is_owned && known.is_none() {
                plan.notes.push(format!(
                    "{role_name} 的{kind}等级未返回，在线请求按 1 级估算。"
                ));
            }
            skill_level_up_list.push(KuroSkillLevelUp {
                start_level: level,
                end_level: level.max(10),
            });
        }
        let breaks = status.and_then(|status| status.skill_break_list.as_deref());
        if is_owned && breaks.is_none() {
            plan.notes.push(format!(
                "{role_name} 未返回技能侧枝解锁列表，在线请求按全部待解锁估算。"
            ));
        }
        let advance_skill_list = ADVANCE_KEYS
            .into_iter()
            .filter(|key| !breaks.is_some_and(|keys| keys.iter().any(|unlocked| unlocked == key)))
            .map(str::to_owned)
            .collect();
        let detail = input
            .detail
            .as_ref()
            .filter(|detail| is_owned && detail.role.role_id == role_id);
        let weapon_id = detail
            .map(|detail| detail.weapon_data.weapon.weapon_id)
            .or_else(|| {
                (!is_owned)
                    .then(|| catalog.signature_weapon(&[role_id]).ok())
                    .flatten()
            });
        let mut weapon_start = 1;
        let mut weapon_end = 90;
        if let Some(id) = weapon_id {
            let character = catalog
                .entry_for(CatalogKind::Character, role_id)
                .ok_or_else(|| user_error("静态培养目录未收录在线角色。"))?;
            let character: StaticCharacter = serde_json::from_value(character.data.clone())
                .map_err(|_| anyhow!("角色培养素材结构无效"))?;
            let local_weapon = catalog
                .entry_for(CatalogKind::Weapon, id)
                .ok_or_else(|| user_error("静态培养目录未收录选定武器。"))?;
            let local_weapon: StaticWeapon = serde_json::from_value(local_weapon.data.clone())
                .map_err(|_| anyhow!("武器培养素材结构无效"))?;
            ensure!(
                local_weapon.weapon_type == character.weapon_type,
                user_error("选定武器类型与实际规划角色不一致。")
            );
            let weapon = online_weapons
                .iter()
                .find(|weapon| weapon.weapon_id == Some(id))
                .ok_or_else(|| user_error("在线培养武器目录未返回选定武器。"))?;
            let star = weapon
                .weapon_star_level
                .ok_or_else(|| user_error("选定武器星级未返回，无法确认培养上限。"))?;
            ensure!((1..=5).contains(&star), user_error("选定武器星级无效。"));
            weapon_end = if star <= 2 { 70 } else { 90 };
            weapon_start = detail.map_or(1, |detail| detail.weapon_data.level);
            ensure!(
                (1..=weapon_end).contains(&weapon_start),
                user_error("已存武器等级超出培养上限。")
            );
            if detail.is_none() {
                plan.notes.push(format!(
                    "{role_name} 没有可用已存装备，在线请求采用专武 1 级估算。"
                ));
            } else {
                let time = input.checked_at.map_or_else(
                    || "时间未记录".into(),
                    |time| {
                        time.with_timezone(
                            &chrono::FixedOffset::east_opt(8 * 3600).expect("valid UTC+8 offset"),
                        )
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string()
                    },
                );
                if input.live_detail {
                    plan.notes.push(format!("{role_name} 的装备及武器等级来自本次实时读取（{time}），未保存为缓存；角色与技能等级来自本次在线培养状态。"));
                } else {
                    plan.notes.push(format!("{role_name} 的角色与技能等级来自本次在线状态，装备及武器等级来自已存面板（{time}）；两者可能不在同一时刻。"));
                }
            }
        } else if is_owned {
            plan.notes.push(format!(
                "{role_name} 没有已存装备面板，本次不指定武器、不包含武器培养成本。"
            ));
        } else {
            plan.notes.push(format!(
                "{role_name} 没有明确武器信息或专武映射，在线请求不指定武器。"
            ));
        }
        plan.requests.push(KuroRoleCostRequest {
            role_id,
            role_start_level: start,
            role_end_level: 90,
            skill_level_up_list,
            advance_skill_list,
            weapon_id,
            weapon_start_level: weapon_start,
            weapon_end_level: weapon_end,
            category: None,
        });
    }
    // Keep the extracted skill-tree map available as provenance for the fixed
    // source side-branch ordering; online advance keys are API row coordinates.
    ensure!(
        !experience.skill_tree_map.is_empty(),
        "培养技能树来源映射为空"
    );
    Ok(plan)
}

pub fn validate_online_result(plan: &DevelopOnlinePlan, result: &KuroBatchRoleCost) -> Result<()> {
    let requested: BTreeSet<_> = plan
        .requests
        .iter()
        .map(|request| request.role_id)
        .collect();
    let mut seen = BTreeSet::new();
    let costs = result
        .cost_list
        .as_deref()
        .ok_or_else(|| user_error("未能获取在线培养材料清单，请改用离线估算。"))?;
    for cost in costs {
        let role_id = cost
            .role_id
            .ok_or_else(|| user_error("培养材料数据不完整，请稍后重试。"))?;
        ensure!(
            requested.contains(&role_id) && seen.insert(role_id),
            user_error("培养材料数据异常，请稍后重试。")
        );
        if let Some(weapon_id) = cost.weapon_id.filter(|id| *id != 0) {
            ensure!(
                plan.requests
                    .iter()
                    .any(|request| request.role_id == role_id
                        && request.weapon_id == Some(weapon_id)),
                user_error("培养材料中的武器信息不匹配，请稍后重试。")
            );
        }
    }
    ensure!(
        seen == requested,
        user_error("部分角色的在线培养材料未返回，请改用离线估算。")
    );
    Ok(())
}
