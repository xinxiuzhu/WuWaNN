//! Pure, versioned normal attributes. HTTP snapshots remain equipment inputs.
//! Conditional chains, teammates and active damage never enter this projection.
use super::model::{CharacterDetail, EchoProperty};
use crate::catalog::{Catalog, CatalogKind};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

pub const COMBAT_RULES_VERSION: &str = "normal-2-catalog-driven";
const MAX_NUMBER: f64 = 1_000_000_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Attribute {
    Physical,
    Glacio,
    Fusion,
    Electro,
    Aero,
    Spectro,
    Havoc,
}
impl Attribute {
    fn from_id(id: u32) -> Result<Self> {
        Ok(match id {
            0 => Self::Physical,
            1 => Self::Glacio,
            2 => Self::Fusion,
            3 => Self::Electro,
            4 => Self::Aero,
            5 => Self::Spectro,
            6 => Self::Havoc,
            _ => bail!("角色属性编码不受支持"),
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Physical => "物理",
            Self::Glacio => "冷凝",
            Self::Fusion => "热熔",
            Self::Electro => "导电",
            Self::Aero => "气动",
            Self::Spectro => "衍射",
            Self::Havoc => "湮灭",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CombatStat {
    Life,
    Attack,
    Defense,
    CritRate,
    CritDamage,
    EnergyRegen,
    OffTuneBuildupRate,
    Element(Attribute),
    AllElements,
    NormalAttack,
    HeavyAttack,
    Skill,
    Liberation,
    Echo,
    Healing,
}
impl CombatStat {
    fn from_name(name: &str) -> Result<Self> {
        Ok(match name {
            "生命" => Self::Life,
            "攻击" => Self::Attack,
            "防御" => Self::Defense,
            "暴击" => Self::CritRate,
            "暴击伤害" => Self::CritDamage,
            "共鸣效率" => Self::EnergyRegen,
            "偏谐值累积效率" => Self::OffTuneBuildupRate,
            "属性伤害加成" => Self::AllElements,
            "普攻伤害加成" => Self::NormalAttack,
            "重击伤害加成" => Self::HeavyAttack,
            "共鸣技能伤害加成" => Self::Skill,
            "共鸣解放伤害加成" => Self::Liberation,
            "声骸技能伤害加成" => Self::Echo,
            "治疗效果加成" => Self::Healing,
            "物理伤害加成" => Self::Element(Attribute::Physical),
            "冷凝伤害加成" => Self::Element(Attribute::Glacio),
            "热熔伤害加成" => Self::Element(Attribute::Fusion),
            "导电伤害加成" => Self::Element(Attribute::Electro),
            "气动伤害加成" => Self::Element(Attribute::Aero),
            "衍射伤害加成" => Self::Element(Attribute::Spectro),
            "湮灭伤害加成" => Self::Element(Attribute::Havoc),
            _ => bail!("属性字段不受支持"),
        })
    }
    pub fn name(self) -> String {
        match self {
            Self::Life => "生命",
            Self::Attack => "攻击",
            Self::Defense => "防御",
            Self::CritRate => "暴击",
            Self::CritDamage => "暴击伤害",
            Self::EnergyRegen => "共鸣效率",
            Self::OffTuneBuildupRate => "偏谐值累积效率",
            Self::AllElements => "属性伤害加成",
            Self::NormalAttack => "普攻伤害加成",
            Self::HeavyAttack => "重击伤害加成",
            Self::Skill => "共鸣技能伤害加成",
            Self::Liberation => "共鸣解放伤害加成",
            Self::Echo => "声骸技能伤害加成",
            Self::Healing => "治疗效果加成",
            Self::Element(a) => return format!("{}伤害加成", a.name()),
        }
        .into()
    }
    fn allows_flat(self) -> bool {
        matches!(self, Self::Life | Self::Attack | Self::Defense)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissingBreachPolicy {
    Reject,
    FromLevel,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissingRankPolicy {
    Reject,
    One,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeUnlockPolicy {
    LegacyAssumeBreach,
    ExplicitNodes(BTreeSet<u8>),
    RequireExplicit,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZeroEnergyPolicy {
    Unknown,
    KnownZero,
    KnownNonzero,
    LegacyRoleAssumption,
    RequireExplicit,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeaponPassivePolicy {
    Corrected,
    Legacy,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalculationPolicy {
    pub missing_breach: MissingBreachPolicy,
    pub missing_rank: MissingRankPolicy,
    pub node_unlock: NodeUnlockPolicy,
    pub zero_energy: ZeroEnergyPolicy,
    pub weapon_passives: WeaponPassivePolicy,
}
impl Default for CalculationPolicy {
    fn default() -> Self {
        Self {
            missing_breach: MissingBreachPolicy::FromLevel,
            missing_rank: MissingRankPolicy::One,
            node_unlock: NodeUnlockPolicy::LegacyAssumeBreach,
            zero_energy: ZeroEnergyPolicy::LegacyRoleAssumption,
            weapon_passives: WeaponPassivePolicy::Corrected,
        }
    }
}
impl CalculationPolicy {
    pub fn strict() -> Self {
        Self {
            missing_breach: MissingBreachPolicy::Reject,
            missing_rank: MissingRankPolicy::Reject,
            node_unlock: NodeUnlockPolicy::RequireExplicit,
            zero_energy: ZeroEnergyPolicy::RequireExplicit,
            weapon_passives: WeaponPassivePolicy::Corrected,
        }
    }
    pub fn legacy() -> Self {
        Self {
            weapon_passives: WeaponPassivePolicy::Legacy,
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContributionUnit {
    Flat,
    Ratio,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContributionSource {
    Character {
        id: u32,
        level: u32,
        breach: u32,
    },
    WeaponBase {
        id: u32,
        level: u32,
        breach: u32,
    },
    WeaponSecondary {
        id: u32,
    },
    WeaponPassive {
        id: u32,
        rank: u32,
        corrected: bool,
    },
    SkillNode {
        character_id: u32,
        node: u8,
    },
    EchoProperty {
        id: u32,
        slot: usize,
        main: bool,
        index: usize,
    },
    FirstEcho {
        id: u32,
        slot: usize,
    },
    Sonata {
        name: String,
        pieces: u8,
    },
    BaseDefault,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Contribution {
    pub source: ContributionSource,
    pub stat: CombatStat,
    pub unit: ContributionUnit,
    /// Raw contribution, ratios use 0.05 for 5%.
    pub value: f64,
    /// Change after the original stage's one-decimal percentage formatting.
    pub applied_value: f64,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BaseStats {
    pub character_life: f64,
    pub character_attack: f64,
    pub character_defense: f64,
    pub weapon_attack: f64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct CombatTotals {
    pub life: f64,
    pub attack: f64,
    pub defense: f64,
    pub crit_rate: f64,
    pub crit_damage: f64,
    pub energy_regen: f64,
    pub off_tune_buildup_rate: f64,
    /// Only the character's element is projected, matching the source normal panel.
    pub element_bonuses: BTreeMap<Attribute, f64>,
    pub normal_attack_bonus: f64,
    pub heavy_attack_bonus: f64,
    pub skill_bonus: f64,
    pub liberation_bonus: f64,
    pub echo_bonus: f64,
    pub healing_bonus: f64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct CombatProjection {
    pub rules_version: String,
    pub catalog_version: String,
    pub policy: CalculationPolicy,
    pub attribute: Attribute,
    pub base_stats: BaseStats,
    pub totals: CombatTotals,
    pub contributions: Vec<Contribution>,
    assumptions: Vec<String>,
}
impl CombatProjection {
    pub fn display_rows(&self) -> Vec<(String, String)> {
        let t = &self.totals;
        let mut rows = vec![
            ("生命".into(), format!("{:.0}", t.life)),
            ("攻击".into(), format!("{:.0}", t.attack)),
            ("防御".into(), format!("{:.0}", t.defense)),
        ];
        for (stat, value) in [
            (CombatStat::EnergyRegen, t.energy_regen),
            (CombatStat::OffTuneBuildupRate, t.off_tune_buildup_rate),
            (CombatStat::CritRate, t.crit_rate),
            (CombatStat::CritDamage, t.crit_damage),
            (
                CombatStat::Element(self.attribute),
                t.element_bonuses[&self.attribute],
            ),
            (CombatStat::Healing, t.healing_bonus),
            (CombatStat::NormalAttack, t.normal_attack_bonus),
            (CombatStat::HeavyAttack, t.heavy_attack_bonus),
            (CombatStat::Skill, t.skill_bonus),
            (CombatStat::Liberation, t.liberation_bonus),
            (CombatStat::Echo, t.echo_bonus),
        ] {
            rows.push((stat.name(), format!("{:.1}%", value * 100.0)));
        }
        rows
    }
    pub fn notes(&self) -> Vec<String> {
        self.assumptions.clone()
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
struct CharacterBase {
    life: f64,
    atk: f64,
    #[serde(rename = "def")]
    defense: f64,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WeaponStat {
    name: String,
    value: f64,
    is_percent: bool,
    is_ratio: bool,
}
#[derive(Clone, Debug)]
struct Effect {
    stat: CombatStat,
    points: f64,
}
#[derive(Clone, Debug)]
struct NodeEffect {
    node: u8,
    minimum_breach: u32,
    effect: Effect,
}
#[derive(Clone, Debug)]
struct CharacterRecord {
    attribute: Attribute,
    weapon_type: u32,
    bases: BTreeMap<(u32, u32), CharacterBase>,
    nodes: Vec<NodeEffect>,
}
#[derive(Clone, Debug)]
struct WeaponRecord {
    weapon_type: u32,
    bases: BTreeMap<(u32, u32), Vec<WeaponStat>>,
    passive: Vec<(CombatStat, [f64; 5])>,
    correction: Option<Vec<CombatStat>>,
    params: [f64; 5],
}
#[derive(Clone, Debug)]
struct EchoRecord {
    groups: BTreeMap<u32, String>,
}
#[derive(Clone, Debug)]
struct SonataRecord {
    two_piece: Option<Effect>,
    maximum_pieces: u8,
    panel_params: Vec<f64>,
}
pub struct CombatArchive {
    catalog_version: String,
    characters: BTreeMap<u32, CharacterRecord>,
    weapons: BTreeMap<u32, WeaponRecord>,
    echoes: BTreeMap<u32, EchoRecord>,
    sonatas: BTreeMap<String, SonataRecord>,
}

fn finite(value: f64) -> Result<f64> {
    ensure!(
        value.is_finite() && (0.0..=MAX_NUMBER).contains(&value),
        "属性数值超出支持范围"
    );
    Ok(value)
}
/// The source formats percentages in percentage points. Its subsequent
/// `percent_to_float` multiplies by 0.01 before multiplication by a base stat;
/// changing that operation order can move a truncation boundary by one point.
fn one_decimal(value: f64) -> Result<f64> {
    finite(value)?;
    format!("{value:.1}")
        .parse::<f64>()
        .context("属性精度转换失败")
}
fn percent(value: &str) -> Result<f64> {
    ensure!(
        value.len() <= 64 && value.ends_with('%'),
        "属性百分比单位无效"
    );
    let number = &value[..value.len() - 1];
    ensure!(
        !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            && number.bytes().filter(|b| *b == b'.').count() <= 1,
        "属性百分比格式无效"
    );
    finite(number.parse::<f64>().context("属性百分比格式无效")?)
}
fn flat(value: &str) -> Result<f64> {
    ensure!(
        !value.is_empty() && value.len() <= 16 && value.bytes().all(|b| b.is_ascii_digit()),
        "固定属性格式或单位无效"
    );
    finite(value.parse::<f64>().context("固定属性格式无效")?)
}
fn as_u32(value: &serde_json::Value) -> Result<u32> {
    value
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .context("静态属性整数无效")
}
fn key_u32(key: &str) -> Result<u32> {
    let value = key.parse::<u32>().context("静态属性索引无效")?;
    ensure!(value.to_string() == key, "静态属性索引不规范");
    Ok(value)
}
fn expected_pairs() -> BTreeSet<(u32, u32)> {
    [
        (0, 1, 20),
        (1, 20, 40),
        (2, 40, 50),
        (3, 50, 60),
        (4, 60, 70),
        (5, 70, 80),
        (6, 80, 90),
    ]
    .into_iter()
    .flat_map(|(breach, start, end)| (start..=end).map(move |level| (breach, level)))
    .collect()
}
fn read_bases<T: serde::de::DeserializeOwned>(
    value: &serde_json::Value,
) -> Result<BTreeMap<(u32, u32), T>> {
    let mut bases = BTreeMap::new();
    for (stage, levels) in value.as_object().context("静态属性表缺失")? {
        let stage = key_u32(stage)?;
        for (level, data) in levels.as_object().context("静态等级属性表无效")? {
            ensure!(
                bases
                    .insert(
                        (stage, key_u32(level)?),
                        serde_json::from_value(data.clone())?
                    )
                    .is_none(),
                "静态等级属性键重复"
            );
        }
    }
    ensure!(
        bases.keys().copied().collect::<BTreeSet<_>>() == expected_pairs(),
        "静态等级与突破组合不完整"
    );
    Ok(bases)
}

const FIXED_NAMES: &[&str] = &[
    "暴击提升",
    "暴击伤害提升",
    "生命提升",
    "防御提升",
    "攻击提升",
    "共鸣效率提升",
    "治疗效果加成提升",
    "冷凝伤害加成提升",
    "衍射伤害加成提升",
    "导电伤害加成提升",
    "热熔伤害加成提升",
    "气动伤害加成提升",
    "湮灭伤害加成提升",
    "全属性伤害加成提升",
    "普攻伤害加成提升",
    "重击伤害加成提升",
    "共鸣技能伤害加成提升共鸣解放伤害加成提升",
];
fn fixed_stat(name: &str) -> Result<CombatStat> {
    CombatStat::from_name(&name.replace("提升", "").replace('全', ""))
}
fn minimum_breach(node: u8) -> u32 {
    match node {
        4 | 10 | 11 => 2,
        9 | 12 => 3,
        5 | 14 | 15 => 4,
        13 | 16 => 5,
        _ => 0,
    }
}

impl CombatArchive {
    pub fn from_catalog(catalog: &Catalog) -> Result<Self> {
        let mut characters = BTreeMap::new();
        for (id, entry) in catalog.iter_entries(CatalogKind::Character) {
            let data = &entry.data;
            let bases = read_bases::<CharacterBase>(&data["stats"])?;
            for v in bases.values() {
                finite(v.life)?;
                finite(v.atk)?;
                finite(v.defense)?;
            }
            let tree = data["skillTree"]
                .as_object()
                .context("角色静态技能树缺失")?;
            ensure!(tree.len() == 17, "角色静态技能树不完整");
            let mut nodes = Vec::new();
            for (key, value) in tree {
                let node = u8::try_from(key_u32(key)?).context("技能节点不受支持")?;
                let skill = &value["skill"];
                let name = skill["name"].as_str().context("技能节点名称缺失")?;
                let desc = skill["desc"].as_str().context("技能节点描述缺失")?;
                let search = FIXED_NAMES
                    .iter()
                    .copied()
                    .find(|p| name == *p)
                    .or_else(|| {
                        (skill["type"].as_str() == Some("固有技能"))
                            .then(|| {
                                FIXED_NAMES.iter().copied().find(|p| {
                                    desc.starts_with(p)
                                        || desc.starts_with(&format!("{}的{p}", entry.name))
                                })
                            })
                            .flatten()
                    });
                if let Some(search) = search {
                    let start = desc.find(search).context("技能节点参数位置缺失")?;
                    if let Some(open) = desc[start..].find('{').map(|v| v + start) {
                        let close = desc[open..]
                            .find('}')
                            .map(|v| v + open)
                            .context("技能节点参数不完整")?;
                        let index = desc[open + 1..close]
                            .parse::<usize>()
                            .context("技能节点参数索引无效")?;
                        let param = skill["param"]
                            .as_array()
                            .and_then(|p| p.get(index))
                            .and_then(|p| p.as_str())
                            .context("技能节点参数缺失")?;
                        nodes.push(NodeEffect {
                            node,
                            minimum_breach: minimum_breach(node),
                            effect: Effect {
                                stat: fixed_stat(search)?,
                                points: percent(param)?,
                            },
                        });
                    }
                }
            }
            const SOURCE_NODE_ORDER: &[u8] =
                &[1, 2, 3, 6, 7, 8, 17, 4, 10, 11, 9, 12, 5, 14, 15, 13, 16];
            nodes.sort_by_key(|v| SOURCE_NODE_ORDER.iter().position(|id| *id == v.node));
            characters.insert(
                id,
                CharacterRecord {
                    attribute: Attribute::from_id(as_u32(&data["attributeId"])?)?,
                    weapon_type: as_u32(&data["weaponTypeId"])?,
                    bases,
                    nodes,
                },
            );
        }
        let mut weapons = BTreeMap::new();
        for (id, entry) in catalog.iter_entries(CatalogKind::Weapon) {
            let data = &entry.data;
            let bases = read_bases::<Vec<WeaponStat>>(&data["stats"])?;
            for stats in bases.values() {
                ensure!(
                    stats.len() == 2
                        && stats[0].name == "攻击"
                        && !stats[0].is_percent
                        && !stats[0].is_ratio,
                    "武器基础属性布局不受支持"
                );
                for stat in stats {
                    finite(stat.value)?;
                    ensure!(!(stat.is_percent && stat.is_ratio), "武器属性单位冲突");
                }
                ensure!(
                    stats[1].is_percent || stats[1].is_ratio,
                    "武器副属性单位不受支持"
                );
                CombatStat::from_name(&stats[1].name)?;
            }
            let effect = data["effect"].as_str().context("武器谐振描述缺失")?;
            let params = data["param"].as_array().context("武器谐振参数缺失")?;
            let correction = match id {
                21010053 | 21050053 => {
                    Some(vec![CombatStat::NormalAttack, CombatStat::HeavyAttack])
                }
                21020053 | 21030053 => Some(vec![CombatStat::Skill]),
                21040053 => Some(vec![CombatStat::Liberation]),
                _ => None,
            };
            let fixed = FIXED_NAMES
                .iter()
                .copied()
                .find(|name| effect.starts_with(name));
            let mut values = [0.0; 5];
            if fixed.is_some() || correction.is_some() {
                let source = params
                    .first()
                    .and_then(|v| v.as_array())
                    .context("武器无条件参数缺失")?;
                ensure!(source.len() == 5, "武器谐振档位不完整");
                for (i, v) in source.iter().enumerate() {
                    values[i] = percent(v.as_str().context("武器谐振参数类型无效")?)?;
                }
            }
            let passive = fixed
                .map(|name| -> Result<_> { Ok(vec![(fixed_stat(name)?, values)]) })
                .transpose()?
                .unwrap_or_default();
            weapons.insert(
                id,
                WeaponRecord {
                    weapon_type: as_u32(&data["type"])?,
                    bases,
                    passive,
                    correction,
                    params: values,
                },
            );
        }
        let mut sonatas = BTreeMap::new();
        for (_, entry) in catalog.iter_entries(CatalogKind::Sonata) {
            let sets = entry.data["set"].as_object().context("合鸣属性表缺失")?;
            let maximum_pieces = sets
                .keys()
                .map(|k| key_u32(k).and_then(|v| u8::try_from(v).context("合鸣件数无效")))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .max()
                .context("合鸣属性表为空")?;
            let two_piece = sets
                .get("2")
                .map(|v| -> Result<Effect> {
                    let stat = v["effect"]
                        .as_str()
                        .context("合鸣常态属性字段缺失")?
                        .trim_end_matches('%');
                    Ok(Effect {
                        stat: CombatStat::from_name(stat)?,
                        points: percent(v["param"][0].as_str().context("合鸣常态属性参数缺失")?)?,
                    })
                })
                .transpose()?;
            let panel_params = if entry.name == "无惧浪涛之勇" {
                (0..3)
                    .map(|i| {
                        percent(
                            entry.data["set"]["5"]["param"][i]
                                .as_str()
                                .context("合鸣门槛参数缺失")?,
                        )
                    })
                    .collect::<Result<Vec<_>>>()?
            } else if entry.name == "失序彼岸之梦" {
                (1..3)
                    .map(|i| {
                        percent(
                            entry.data["set"]["3"]["param"][i]
                                .as_str()
                                .context("合鸣能量参数缺失")?,
                        )
                    })
                    .collect::<Result<Vec<_>>>()?
            } else {
                Vec::new()
            };
            ensure!(
                sonatas
                    .insert(
                        entry.name.clone(),
                        SonataRecord {
                            two_piece,
                            maximum_pieces,
                            panel_params
                        }
                    )
                    .is_none(),
                "合鸣名称重复"
            );
        }
        let mut echoes = BTreeMap::new();
        for (id, entry) in catalog.iter_entries(CatalogKind::Echo) {
            let mut groups = BTreeMap::new();
            for (key, value) in entry.data["group"]
                .as_object()
                .context("声骸合鸣关系缺失")?
            {
                let name = value["name"].as_str().context("声骸合鸣名称缺失")?;
                ensure!(sonatas.contains_key(name), "声骸引用未知合鸣");
                groups.insert(key_u32(key)?, name.to_owned());
            }
            echoes.insert(id, EchoRecord { groups });
        }
        ensure!(
            characters.len() >= 67
                && weapons.len() >= 128
                && echoes.len() >= 209
                && sonatas.len() >= 39,
            "常态属性目录数量不完整"
        );
        Ok(Self {
            catalog_version: catalog.version().into(),
            characters,
            weapons,
            echoes,
            sonatas,
        })
    }

    pub fn calculate(
        &self,
        detail: &CharacterDetail,
        policy: &CalculationPolicy,
    ) -> Result<CombatProjection> {
        ensure!(
            detail.role.level == detail.level && (1..=90).contains(&detail.role.level),
            "角色详情等级不一致或超出支持范围"
        );
        let role_id = detail.role.role_id;
        let character = self
            .characters
            .get(&role_id)
            .context("角色没有已核对的常态属性档案")?;
        ensure!(
            detail.role.attribute_id == character.attribute as u32
                && detail.role.weapon_type_id == character.weapon_type,
            "角色静态属性类型不一致"
        );
        if let Some(name) = detail.role.attribute_name.as_deref() {
            ensure!(name == character.attribute.name(), "角色元素名称不一致");
        }
        let loadout = &detail.weapon_data;
        let weapon_id = loadout.weapon.weapon_id;
        let weapon = self
            .weapons
            .get(&weapon_id)
            .context("武器没有已核对的常态属性档案")?;
        ensure!(
            weapon.weapon_type == character.weapon_type
                && loadout.weapon.weapon_type == weapon.weapon_type,
            "武器类型与角色不一致"
        );
        ensure!((1..=90).contains(&loadout.level), "武器等级超出支持范围");
        let mut notes = Vec::new();
        let cb = resolve_breach(
            detail.role.breach,
            detail.role.level,
            policy.missing_breach,
            "角色",
            &mut notes,
        )?;
        let wb = resolve_breach(
            loadout.breach,
            loadout.level,
            policy.missing_breach,
            "武器",
            &mut notes,
        )?;
        let rank = match loadout.reson_level {
            Some(rank) => rank,
            None => {
                ensure!(
                    policy.missing_rank == MissingRankPolicy::One,
                    "武器谐振档位未返回"
                );
                notes.push("武器谐振档位未返回，按源兼容规则假设一阶".into());
                1
            }
        };
        ensure!((1..=5).contains(&rank), "武器谐振档位超出支持范围");
        let cbv = character
            .bases
            .get(&(cb, detail.role.level))
            .context("角色等级与突破组合不在静态表中")?;
        let wv = weapon
            .bases
            .get(&(wb, loadout.level))
            .context("武器等级与突破组合不在静态表中")?;
        let base = BaseStats {
            character_life: cbv.life.trunc(),
            character_attack: cbv.atk.trunc(),
            character_defense: cbv.defense.trunc(),
            weapon_attack: wv[0].value.trunc(),
        };
        let mut contributions = vec![
            Contribution {
                source: ContributionSource::Character {
                    id: role_id,
                    level: detail.role.level,
                    breach: cb,
                },
                stat: CombatStat::Life,
                unit: ContributionUnit::Flat,
                value: cbv.life,
                applied_value: base.character_life,
            },
            Contribution {
                source: ContributionSource::Character {
                    id: role_id,
                    level: detail.role.level,
                    breach: cb,
                },
                stat: CombatStat::Attack,
                unit: ContributionUnit::Flat,
                value: cbv.atk,
                applied_value: base.character_attack,
            },
            Contribution {
                source: ContributionSource::Character {
                    id: role_id,
                    level: detail.role.level,
                    breach: cb,
                },
                stat: CombatStat::Defense,
                unit: ContributionUnit::Flat,
                value: cbv.defense,
                applied_value: base.character_defense,
            },
            Contribution {
                source: ContributionSource::WeaponBase {
                    id: weapon_id,
                    level: loadout.level,
                    breach: wb,
                },
                stat: CombatStat::Attack,
                unit: ContributionUnit::Flat,
                value: wv[0].value,
                applied_value: base.weapon_attack,
            },
        ];
        let mut echo = Accumulator::default();
        let mut other = Accumulator::default();
        let mut sets = BTreeMap::<String, usize>::new();
        let mut set_order = Vec::<String>::new();
        let mut seen = BTreeSet::new();
        let mut first = 0;
        if let Some(data) = &detail.phantom_data {
            let slots = data.equip_phantom_list.as_deref().unwrap_or_default();
            ensure!(slots.len() <= 5, "声骸槽位超过支持范围");
            ensure!(
                data.cost > 0 || slots.iter().all(Option::is_none),
                "声骸总COST与装备列表不一致"
            );
            for (slot, value) in slots.iter().enumerate() {
                let Some(value) = value else { continue };
                let id = value.phantom_prop.phantom_id;
                let record = self
                    .echoes
                    .get(&id)
                    .with_context(|| format!("声骸 {id} 没有已核对的静态档案"))?;
                ensure!(
                    matches!(value.cost, 1 | 3 | 4) && value.cost == value.phantom_prop.cost,
                    "声骸 {id} 的COST无效或不一致"
                );
                ensure!(
                    (1..=5).contains(&value.quality)
                        && value.quality == value.phantom_prop.quality
                        && value.level <= 25,
                    "声骸 {id} 的品质或等级无效"
                );
                let sonata = &value.fetter_detail;
                // groupId belongs to this echo's actual group mapping; the sonata
                // directory's derived category ID is deliberately not compared.
                ensure!(
                    if sonata.group_id == 0 {
                        self.sonatas.contains_key(&sonata.name)
                    } else {
                        record.groups.get(&sonata.group_id) == Some(&sonata.name)
                    },
                    "声骸 {id} 的合鸣ID与名称关系不一致"
                );
                if !sets.contains_key(&sonata.name) {
                    set_order.push(sonata.name.clone());
                }
                *sets.entry(sonata.name.clone()).or_default() += 1;
                if !seen.insert(id)
                    && !notes
                        .iter()
                        .any(|n| n == "同类型声骸按实际装备槽数计入合鸣，沿用源计数策略")
                {
                    notes.push("同类型声骸按实际装备槽数计入合鸣，沿用源计数策略".into());
                }
                if slot == 0 {
                    first = id;
                }
                for (main, props) in [
                    (true, value.main_props.as_deref()),
                    (false, value.sub_props.as_deref()),
                ] {
                    let props = props.unwrap_or_default();
                    ensure!(props.len() <= 16, "声骸 {id} 的词条数量超出支持范围");
                    for (index, prop) in props.iter().enumerate() {
                        let (stat, unit, v) = read_echo_property(prop)
                            .with_context(|| format!("声骸 {id} 的词条字段无效"))?;
                        echo.add(
                            stat,
                            unit,
                            v,
                            false,
                            ContributionSource::EchoProperty {
                                id,
                                slot,
                                main,
                                index,
                            },
                            &mut contributions,
                        )?;
                    }
                }
            }
        }
        for name in &set_order {
            let count = &sets[name];
            let sonata = &self.sonatas[name];
            if *count >= 2
                && let Some(effect) = &sonata.two_piece
            {
                echo.add(
                    effect.stat,
                    ContributionUnit::Ratio,
                    effect.points,
                    false,
                    ContributionSource::Sonata {
                        name: name.clone(),
                        pieces: 2,
                    },
                    &mut contributions,
                )?;
            }
        }
        for (stat, points) in first_effects(first, role_id) {
            echo.add(
                stat,
                ContributionUnit::Ratio,
                points,
                false,
                ContributionSource::FirstEcho { id: first, slot: 0 },
                &mut contributions,
            )?;
        }
        let secondary = &wv[1];
        let secondary_raw = if secondary.is_percent {
            secondary.value / 100.0
        } else {
            secondary.value * 100.0
        };
        let secondary_points = one_decimal(secondary_raw)?;
        other.add(
            CombatStat::from_name(&secondary.name)?,
            ContributionUnit::Ratio,
            secondary_points,
            true,
            ContributionSource::WeaponSecondary { id: weapon_id },
            &mut contributions,
        )?;
        if let Some(entry) = contributions.last_mut() {
            entry.value = secondary_raw / 100.0;
        }
        for (stat, values) in &weapon.passive {
            other.add(
                *stat,
                ContributionUnit::Ratio,
                values[rank as usize - 1],
                true,
                ContributionSource::WeaponPassive {
                    id: weapon_id,
                    rank,
                    corrected: false,
                },
                &mut contributions,
            )?;
        }
        if policy.weapon_passives == WeaponPassivePolicy::Corrected
            && let Some(stats) = &weapon.correction
        {
            for stat in stats {
                other.add(
                    *stat,
                    ContributionUnit::Ratio,
                    weapon.params[rank as usize - 1],
                    true,
                    ContributionSource::WeaponPassive {
                        id: weapon_id,
                        rank,
                        corrected: true,
                    },
                    &mut contributions,
                )?;
            }
            notes.push("已按静态原文修正戍关武器的无条件谐振漏算".into());
        }
        let explicit = match &policy.node_unlock {
            NodeUnlockPolicy::RequireExplicit => bail!("没有支线技能节点的明确解锁信息"),
            NodeUnlockPolicy::LegacyAssumeBreach => {
                notes.push(
                    "属性小节点按角色突破阶段推定已点亮；技能0级或缺项不证明节点解锁状态".into(),
                );
                None
            }
            NodeUnlockPolicy::ExplicitNodes(nodes) => {
                ensure!(
                    nodes.iter().all(|n| matches!(n, 4 | 5 | 9..=16)),
                    "支线技能节点ID不受支持"
                );
                ensure!(
                    nodes.iter().all(|n| minimum_breach(*n) <= cb),
                    "支线技能节点超过角色突破阶段"
                );
                Some(nodes)
            }
        };
        let mut node_values = Accumulator::default();
        for node in &character.nodes {
            if node.minimum_breach <= cb && explicit.is_none_or(|ids| ids.contains(&node.node)) {
                node_values.add(
                    node.effect.stat,
                    ContributionUnit::Ratio,
                    node.effect.points,
                    true,
                    ContributionSource::SkillNode {
                        character_id: role_id,
                        node: node.node,
                    },
                    &mut contributions,
                )?;
            }
        }
        // The original rounds the character's node group independently, then
        // combines that formatted group once with the weapon stage.
        for (stat, points) in node_values.percentages {
            other
                .percentages
                .insert(stat, one_decimal(points + other.points(stat))?);
        }
        let energy_points = total_points(100.0, CombatStat::EnergyRegen, &echo, &other)?;
        let mut bravery_atk = 0.0;
        let mut all_elements = 0.0;
        for (name, count) in &sets {
            let sonata = &self.sonatas[name];
            if *count != usize::from(sonata.maximum_pieces) {
                continue;
            }
            if name == "无惧浪涛之勇" {
                bravery_atk =
                    (base.character_attack + base.weapon_attack) * (sonata.panel_params[0] / 100.0);
                contributions.push(Contribution {
                    source: ContributionSource::Sonata {
                        name: name.clone(),
                        pieces: 5,
                    },
                    stat: CombatStat::Attack,
                    unit: ContributionUnit::Ratio,
                    value: sonata.panel_params[0] / 100.0,
                    applied_value: sonata.panel_params[0] / 100.0,
                });
                if energy_points >= sonata.panel_params[1] {
                    all_elements += sonata.panel_params[2];
                    contributions.push(Contribution {
                        source: ContributionSource::Sonata {
                            name: name.clone(),
                            pieces: 5,
                        },
                        stat: CombatStat::AllElements,
                        unit: ContributionUnit::Ratio,
                        value: sonata.panel_params[2] / 100.0,
                        applied_value: sonata.panel_params[2] / 100.0,
                    });
                }
            } else if name == "失序彼岸之梦" {
                let zero = match policy.zero_energy {
                    ZeroEnergyPolicy::KnownZero => true,
                    ZeroEnergyPolicy::KnownNonzero => false,
                    ZeroEnergyPolicy::RequireExplicit => {
                        bail!("失序彼岸之梦的当前共鸣能量没有明确输入")
                    }
                    ZeroEnergyPolicy::Unknown => {
                        notes.push("当前共鸣能量未知，未计入失序彼岸之梦的零能量增益".into());
                        false
                    }
                    ZeroEnergyPolicy::LegacyRoleAssumption => {
                        if matches!(role_id, 1608 | 1109) {
                            notes.push(
                                "失序彼岸之梦沿用源角色零共鸣能量假设，非当前能量实测".into(),
                            );
                            true
                        } else {
                            notes.push("当前共鸣能量未知，未计入失序彼岸之梦的零能量增益".into());
                            false
                        }
                    }
                };
                if zero {
                    for (stat, points) in [
                        (CombatStat::CritRate, sonata.panel_params[0]),
                        (CombatStat::Echo, sonata.panel_params[1]),
                    ] {
                        other.add(
                            stat,
                            ContributionUnit::Ratio,
                            points,
                            true,
                            ContributionSource::Sonata {
                                name: name.clone(),
                                pieces: 3,
                            },
                            &mut contributions,
                        )?;
                    }
                }
            }
        }
        for (stat, points) in [
            (CombatStat::CritRate, 5.0),
            (CombatStat::CritDamage, 150.0),
            (CombatStat::EnergyRegen, 100.0),
            (CombatStat::OffTuneBuildupRate, 100.0),
        ] {
            contributions.push(Contribution {
                source: ContributionSource::BaseDefault,
                stat,
                unit: ContributionUnit::Ratio,
                value: points / 100.0,
                applied_value: points / 100.0,
            });
        }
        let attack = base.character_attack + base.weapon_attack;
        let body = |stat: CombatStat, b: f64, extra: f64| -> Result<f64> {
            let echo_amount = (b * (echo.points(stat) * 0.01)).trunc() + echo.flat(stat);
            finite((b + (echo_amount + extra) + (b * (other.points(stat) * 0.01)).trunc()).trunc())
        };
        let ratio = |stat, default| total_points(default, stat, &echo, &other).map(|v| v * 0.01);
        let element = one_decimal(
            echo.points(CombatStat::Element(character.attribute))
                + other.points(CombatStat::Element(character.attribute))
                + other.points(CombatStat::AllElements)
                + all_elements,
        )? * 0.01;
        let totals = CombatTotals {
            life: body(CombatStat::Life, base.character_life, 0.0)?,
            attack: body(CombatStat::Attack, attack, bravery_atk)?,
            defense: body(CombatStat::Defense, base.character_defense, 0.0)?,
            crit_rate: ratio(CombatStat::CritRate, 5.0)?,
            crit_damage: ratio(CombatStat::CritDamage, 150.0)?,
            energy_regen: energy_points * 0.01,
            off_tune_buildup_rate: ratio(CombatStat::OffTuneBuildupRate, 100.0)?,
            element_bonuses: BTreeMap::from([(character.attribute, element)]),
            normal_attack_bonus: ratio(CombatStat::NormalAttack, 0.0)?,
            heavy_attack_bonus: ratio(CombatStat::HeavyAttack, 0.0)?,
            skill_bonus: ratio(CombatStat::Skill, 0.0)?,
            liberation_bonus: ratio(CombatStat::Liberation, 0.0)?,
            echo_bonus: ratio(CombatStat::Echo, 0.0)?,
            healing_bonus: ratio(CombatStat::Healing, 0.0)?,
        };
        Ok(CombatProjection {
            rules_version: format!(
                "{COMBAT_RULES_VERSION}/weapon-{}",
                if policy.weapon_passives == WeaponPassivePolicy::Corrected {
                    "corrected-five"
                } else {
                    "legacy"
                }
            ),
            catalog_version: self.catalog_version.clone(),
            policy: policy.clone(),
            attribute: character.attribute,
            base_stats: base,
            totals,
            contributions,
            assumptions: notes,
        })
    }
}

fn resolve_breach(
    value: Option<u32>,
    level: u32,
    policy: MissingBreachPolicy,
    label: &str,
    notes: &mut Vec<String>,
) -> Result<u32> {
    if let Some(value) = value {
        ensure!(value <= 6, "突破阶段超出支持范围");
        return Ok(value);
    }
    ensure!(
        policy == MissingBreachPolicy::FromLevel,
        "{label}突破阶段未返回"
    );
    let stage = match level {
        1..=20 => 0,
        21..=40 => 1,
        41..=50 => 2,
        51..=60 => 3,
        61..=70 => 4,
        71..=80 => 5,
        81..=90 => 6,
        _ => bail!("等级超出支持范围"),
    };
    notes.push(format!(
        "{label}突破未返回，按等级推定阶段{stage}；边界等级可能已经突破"
    ));
    Ok(stage)
}
fn read_echo_property(prop: &EchoProperty) -> Result<(CombatStat, ContributionUnit, f64)> {
    ensure!(prop.attribute_name.len() <= 64, "词条字段过长");
    let stat = CombatStat::from_name(&prop.attribute_name)?;
    ensure!(
        stat != CombatStat::AllElements,
        "声骸全属性词条没有已核对的常态规则"
    );
    if prop.attribute_value.ends_with('%') {
        Ok((
            stat,
            ContributionUnit::Ratio,
            percent(&prop.attribute_value)?,
        ))
    } else {
        ensure!(stat.allows_flat(), "词条单位与属性不一致");
        Ok((stat, ContributionUnit::Flat, flat(&prop.attribute_value)?))
    }
}
#[derive(Default)]
struct Accumulator {
    percentages: BTreeMap<CombatStat, f64>,
    flats: BTreeMap<CombatStat, f64>,
}
impl Accumulator {
    fn points(&self, stat: CombatStat) -> f64 {
        self.percentages.get(&stat).copied().unwrap_or_default()
    }
    fn flat(&self, stat: CombatStat) -> f64 {
        self.flats.get(&stat).copied().unwrap_or_default()
    }
    fn add(
        &mut self,
        stat: CombatStat,
        unit: ContributionUnit,
        value: f64,
        always_round: bool,
        source: ContributionSource,
        ledger: &mut Vec<Contribution>,
    ) -> Result<()> {
        finite(value)?;
        let (raw, applied) = if unit == ContributionUnit::Ratio {
            let old = self.points(stat);
            let new = if always_round || self.percentages.contains_key(&stat) {
                one_decimal(old + value)?
            } else {
                finite(value)?
            };
            self.percentages.insert(stat, new);
            (value / 100.0, (new - old) / 100.0)
        } else {
            let old = self.flat(stat);
            self.flats.insert(stat, finite(old + value)?);
            (value, value)
        };
        ledger.push(Contribution {
            source,
            stat,
            unit,
            value: raw,
            applied_value: applied,
        });
        Ok(())
    }
}
fn total_points(
    default: f64,
    stat: CombatStat,
    echo: &Accumulator,
    other: &Accumulator,
) -> Result<f64> {
    one_decimal(default + echo.points(stat) + other.points(stat))
}

// Generated from the 37 explicitly registered original do_equipment_first
// methods, audited at source revision 617a28a. No active echo effects here.
pub(crate) fn first_effects(id: u32, role: u32) -> Vec<(CombatStat, f64)> {
    match id {
        6000076 => vec![(CombatStat::Element(Attribute::Glacio), 12.0)], // 毒冠贵族
        6000080 => vec![(CombatStat::Element(Attribute::Electro), 12.0)], // 琉璃刀伶
        6000082 => vec![
            (CombatStat::Element(Attribute::Havoc), 12.0),
            (CombatStat::NormalAttack, 12.0),
        ], // 罗蕾莱
        6000083 => vec![
            (CombatStat::Skill, 12.0),
            (CombatStat::Element(Attribute::Glacio), 12.0),
        ], // 异构武装
        6000084 => vec![
            (CombatStat::Element(Attribute::Fusion), 12.0),
            (CombatStat::NormalAttack, 12.0),
        ], // 叹息古龙
        6000086 => vec![
            (CombatStat::Element(Attribute::Aero), 12.0),
            (CombatStat::HeavyAttack, 12.0),
        ], // 梦魇·飞廉之猩
        6000087 => vec![
            (CombatStat::Element(Attribute::Havoc), 12.0),
            (CombatStat::HeavyAttack, 12.0),
        ], // 梦魇·无常凶鹭
        6000088 => vec![
            (CombatStat::Element(Attribute::Electro), 12.0),
            (CombatStat::Liberation, 12.0),
        ], // 梦魇·云闪之鳞
        6000089 => vec![
            (CombatStat::Element(Attribute::Electro), 12.0),
            (CombatStat::Skill, 12.0),
        ], // 梦魇·朔雷之鳞
        6000090 => vec![
            (CombatStat::Element(Attribute::Havoc), 12.0),
            (CombatStat::NormalAttack, 12.0),
        ], // 梦魇·无冠者
        6000091 => vec![
            (CombatStat::Element(Attribute::Fusion), 12.0),
            (CombatStat::Skill, 12.0),
        ], // 梦魇·燎照之骑
        6000092 => vec![(CombatStat::Element(Attribute::Spectro), 12.0)], // 梦魇·哀声鸷
        6000104 => vec![
            (CombatStat::Element(Attribute::Spectro), 12.0),
            (CombatStat::HeavyAttack, 12.0),
        ], // 荣光节使
        6000105 => vec![(CombatStat::Element(Attribute::Glacio), 12.0)], // 梦魇·辉萤军势
        6000106 => vec![(
            CombatStat::Element(Attribute::Aero),
            if matches!(role, 1406 | 1408 | 1409) {
                20.0
            } else {
                10.0
            },
        )], // 共鸣回响·芙露德莉斯
        6000112 => vec![
            (CombatStat::Element(Attribute::Aero), 12.0),
            (CombatStat::Liberation, 12.0),
        ], // 角鳄
        6000113 => vec![
            (CombatStat::Element(Attribute::Glacio), 12.0),
            (CombatStat::Element(Attribute::Aero), 12.0),
        ], // 梦魇·凯尔匹
        6000114 => vec![
            (CombatStat::Element(Attribute::Fusion), 12.0),
            (CombatStat::Liberation, 12.0),
        ], // 荣耀狮像
        6000115 => vec![
            (CombatStat::Element(Attribute::Havoc), 12.0),
            (CombatStat::Echo, 20.0),
        ], // 梦魇·赫卡忒
        6000116 => vec![
            (CombatStat::Element(Attribute::Aero), 12.0),
            (CombatStat::HeavyAttack, 12.0),
        ], // 共鸣回响·芬莱克
        6000120 => vec![
            (CombatStat::Element(Attribute::Fusion), 12.0),
            (CombatStat::Echo, 20.0),
        ], // 蚀脊龙
        6000121 => vec![
            (CombatStat::Element(Attribute::Electro), 12.0),
            (CombatStat::HeavyAttack, 12.0),
        ], // 伪作的神王
        6000160 => vec![
            (CombatStat::Element(Attribute::Aero), 12.0),
            (CombatStat::Liberation, 12.0),
        ], // 海之女
        6000167 => vec![
            (CombatStat::Element(Attribute::Havoc), 12.0),
            (CombatStat::Liberation, 12.0),
        ], // 共鸣回响·鸣式·利维亚坦
        6000179 => vec![
            (CombatStat::NormalAttack, 12.0),
            (CombatStat::Element(Attribute::Spectro), 12.0),
        ], // 双极·星升辉铳
        6000180 => vec![
            (CombatStat::NormalAttack, 12.0),
            (CombatStat::Element(Attribute::Electro), 12.0),
        ], // 双极·渊陨重锋
        6000190 => vec![(CombatStat::EnergyRegen, 10.0)],                // 炉芯机骸
        6000191 => {
            if role == 1210 {
                vec![(CombatStat::Liberation, 25.0)]
            } else {
                Vec::new()
            }
        } // 辛吉勒姆
        6000192 => vec![
            (CombatStat::Element(Attribute::Aero), 12.0),
            (CombatStat::Echo, 20.0),
        ], // 无铭探索者
        6000199 => vec![
            (CombatStat::Element(Attribute::Glacio), 12.0),
            (CombatStat::Liberation, 12.0),
        ], // 共鸣回响·鸣式·虚造神型
        6000201 => {
            if matches!(role, 1308 | 1511) {
                vec![(CombatStat::CritRate, 15.0)]
            } else {
                Vec::new()
            }
        } // 共鸣回响·梦魇亚当·重锤
        6000216 => vec![(CombatStat::Healing, 10.0)],                    // 封庭械囿
        6000217 => vec![
            (CombatStat::Element(Attribute::Fusion), 12.0),
            (CombatStat::HeavyAttack, 12.0),
        ], // 万囮牢·朽躯
        6000218 => vec![
            (CombatStat::Element(Attribute::Havoc), 12.0),
            (CombatStat::HeavyAttack, 12.0),
        ], // 千傀重楼
        6000221 => vec![(
            CombatStat::Element(Attribute::Aero),
            if matches!(role, 1413 | 1211 | 1510 | 1509) {
                20.0
            } else {
                10.0
            },
        )], // 天傀劫煞
        6000223 => vec![(CombatStat::EnergyRegen, 10.0)],                // 解形煞
        6000225 => vec![(CombatStat::Element(Attribute::Electro), 10.0)], // 共鸣回响·天演溯心
        6000234 | 6000235 => vec![
            (CombatStat::Element(Attribute::Aero), 12.0),
            (CombatStat::NormalAttack, 12.0),
        ], // 沉舰圣女 / 沉舰圣女·破损
        6000243 => vec![(CombatStat::Element(Attribute::Spectro), 12.0)], // 刻托
        6000245 => vec![(CombatStat::EnergyRegen, 10.0)],                // 共鸣回响·沙多里斯
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn synthetic_sanhua() -> CharacterDetail {
        serde_json::from_value(json!({
            "role": {"roleId":1102,"level":90,"roleName":"散华","starLevel":4,
                "attributeId":1,"weaponTypeId":2,"breach":6},
            "level":90,"chainList":[],"skillList":[],"phantomData":null,
            "weaponData":{"weapon":{"weaponId":21020015,"weaponName":"千古洑流",
                "weaponType":2,"weaponStarLevel":5},"level":90,"breach":6,"resonLevel":1}
        }))
        .unwrap()
    }

    #[test]
    fn contribution_ledger_preserves_static_fractions_before_source_truncation() {
        let archive = CombatArchive::from_catalog(&Catalog::bundled().unwrap()).unwrap();
        let result = archive
            .calculate(&synthetic_sanhua(), &CalculationPolicy::default())
            .unwrap();
        let life = result
            .contributions
            .iter()
            .find(|entry| {
                matches!(entry.source, ContributionSource::Character { id: 1102, .. })
                    && entry.stat == CombatStat::Life
            })
            .unwrap();
        // Public 1102 stats[6][90].life is 10062.5. The old panel uses int().
        assert_eq!(life.value, 10062.5);
        assert_eq!(life.applied_value, 10062.0);
        assert_eq!(
            (
                result.totals.life,
                result.totals.attack,
                result.totals.defense
            ),
            (10062.0, 965.0, 941.0)
        );
        assert!(
            result
                .contributions
                .iter()
                .all(|entry| entry.value.is_finite() && entry.applied_value.is_finite())
        );
    }

    #[test]
    fn untrusted_property_units_and_numbers_are_rejected_without_echoing_the_value() {
        for value in [
            "NaN%",
            "inf%",
            "-1%",
            "1e3%",
            "1%%",
            "1.2.3%",
            "１２%",
            "1000000001%",
            "1%secret",
        ] {
            let prop = EchoProperty {
                attribute_name: "攻击".into(),
                attribute_value: value.into(),
                extra: BTreeMap::new(),
            };
            let error = read_echo_property(&prop).unwrap_err().to_string();
            assert!(!error.contains(value), "untrusted value leaked");
        }
        for (name, value) in [
            ("暴击", "12"),
            ("攻击", "12.5"),
            ("攻击", "12攻击"),
            ("属性伤害加成", "12%"),
        ] {
            let prop = EchoProperty {
                attribute_name: name.into(),
                attribute_value: value.into(),
                extra: BTreeMap::new(),
            };
            assert!(read_echo_property(&prop).is_err());
        }
        assert_eq!(percent("11.6%").unwrap(), 11.6);
        assert_eq!(flat("12").unwrap(), 12.0);
        assert!(finite(f64::NAN).is_err());
        assert!(finite(f64::INFINITY).is_err());
    }

    #[test]
    fn first_echo_role_exceptions_match_the_audited_source_and_exclude_active_bonuses() {
        assert_eq!(
            first_effects(6000106, 1406),
            vec![(CombatStat::Element(Attribute::Aero), 20.0)]
        );
        assert_eq!(
            first_effects(6000106, 1407),
            vec![(CombatStat::Element(Attribute::Aero), 10.0)]
        );
        assert_eq!(
            first_effects(6000191, 1210),
            vec![(CombatStat::Liberation, 25.0)]
        );
        assert!(first_effects(6000191, 1209).is_empty());
        for role in [1308, 1511] {
            assert_eq!(
                first_effects(6000201, role),
                vec![(CombatStat::CritRate, 15.0)]
            );
        }
        assert!(first_effects(6000201, 1102).is_empty());
        for role in [1413, 1211, 1510, 1509] {
            assert_eq!(
                first_effects(6000221, role),
                vec![(CombatStat::Element(Attribute::Aero), 20.0)]
            );
        }
        assert_eq!(
            first_effects(6000221, 1406),
            vec![(CombatStat::Element(Attribute::Aero), 10.0)]
        );
        assert_eq!(
            first_effects(6000225, 1102),
            vec![(CombatStat::Element(Attribute::Electro), 10.0)]
        );
        for echo_id in [6000234, 6000235] {
            assert_eq!(
                first_effects(echo_id, 1102),
                vec![
                    (CombatStat::Element(Attribute::Aero), 12.0),
                    (CombatStat::NormalAttack, 12.0),
                ]
            );
        }
        assert_eq!(
            first_effects(6000243, 1512),
            vec![(CombatStat::Element(Attribute::Spectro), 12.0)]
        );
        assert_eq!(
            first_effects(6000245, 1513),
            vec![(CombatStat::EnergyRegen, 10.0)]
        );
        assert!(first_effects(0, 1102).is_empty());
    }

    #[test]
    fn strict_policy_requires_explicit_nodes_and_preserves_baseline_defaults() {
        let archive = CombatArchive::from_catalog(&Catalog::bundled().unwrap()).unwrap();
        let detail = synthetic_sanhua();
        assert!(
            archive
                .calculate(&detail, &CalculationPolicy::strict())
                .is_err()
        );
        let policy = CalculationPolicy {
            node_unlock: NodeUnlockPolicy::ExplicitNodes(BTreeSet::new()),
            ..CalculationPolicy::strict()
        };
        let result = archive.calculate(&detail, &policy).unwrap();
        assert_eq!(result.totals.attack, 862.0);
        assert_eq!(result.totals.element_bonuses[&Attribute::Glacio], 0.0);
        assert!(result.notes().is_empty());
        assert!(
            result
                .contributions
                .iter()
                .all(|entry| !matches!(entry.source, ContributionSource::SkillNode { .. }))
        );
    }

    #[test]
    fn missing_breakthrough_boundary_requires_an_explicit_choice_in_strict_mode() {
        let mut notes = Vec::new();
        assert_eq!(
            resolve_breach(None, 20, MissingBreachPolicy::FromLevel, "角色", &mut notes).unwrap(),
            0
        );
        assert!(notes[0].contains("边界"));
        assert_eq!(
            resolve_breach(Some(1), 20, MissingBreachPolicy::Reject, "角色", &mut notes).unwrap(),
            1
        );
        assert!(resolve_breach(None, 20, MissingBreachPolicy::Reject, "角色", &mut notes).is_err());
        assert!(expected_pairs().contains(&(0, 20)) && expected_pairs().contains(&(1, 20)));
        assert_eq!(expected_pairs().len(), 96);
    }
}
