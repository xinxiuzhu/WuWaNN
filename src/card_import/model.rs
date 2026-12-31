//! Screenshot imports remain incomplete evidence, separate from authenticated API snapshots.
use crate::catalog::{Catalog, CatalogKind};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    #[default]
    Unknown,
    Observed,
    Derived,
    Confirmed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field<T> {
    pub value: Option<T>,
    pub evidence: Evidence,
    pub confidence: Option<f64>,
    pub raw: Option<String>,
}
impl<T> Default for Field<T> {
    fn default() -> Self {
        Self::unknown()
    }
}
impl<T> Field<T> {
    pub fn unknown() -> Self {
        Self {
            value: None,
            evidence: Evidence::Unknown,
            confidence: None,
            raw: None,
        }
    }
    pub fn confirmed(value: T) -> Self {
        Self {
            value: Some(value),
            evidence: Evidence::Confirmed,
            confidence: None,
            raw: None,
        }
    }
    pub fn observed(value: T, confidence: Option<f64>, raw: impl Into<String>) -> Self {
        Self {
            value: Some(value),
            evidence: Evidence::Observed,
            confidence,
            raw: Some(raw.into()),
        }
    }
    pub fn derived(value: T, confidence: f64, raw: impl Into<String>) -> Self {
        Self {
            value: Some(value),
            evidence: Evidence::Derived,
            confidence: Some(confidence),
            raw: Some(raw.into()),
        }
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.value.is_some() == (self.evidence != Evidence::Unknown),
            "字段值和证据状态不一致"
        );
        ensure!(
            self.confidence
                .is_none_or(|v| v.is_finite() && (0.0..=1.0).contains(&v)),
            "识别置信度无效"
        );
        ensure!(
            self.raw.as_ref().is_none_or(|v| v.len() <= 4096),
            "识别原文过长"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatUnit {
    Flat,
    Percent,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatId {
    Hp,
    Atk,
    Def,
    CritRate,
    CritDamage,
    EnergyRegen,
    BasicDamage,
    HeavyDamage,
    SkillDamage,
    LiberationDamage,
    Healing,
    GlacioDamage,
    FusionDamage,
    ElectroDamage,
    AeroDamage,
    SpectroDamage,
    HavocDamage,
    PhysicalDamage,
}
impl StatId {
    pub fn zh_name(self) -> &'static str {
        match self {
            Self::Hp => "生命",
            Self::Atk => "攻击",
            Self::Def => "防御",
            Self::CritRate => "暴击",
            Self::CritDamage => "暴击伤害",
            Self::EnergyRegen => "共鸣效率",
            Self::BasicDamage => "普攻伤害加成",
            Self::HeavyDamage => "重击伤害加成",
            Self::SkillDamage => "共鸣技能伤害加成",
            Self::LiberationDamage => "共鸣解放伤害加成",
            Self::Healing => "治疗效果加成",
            Self::GlacioDamage => "冷凝伤害加成",
            Self::FusionDamage => "热熔伤害加成",
            Self::ElectroDamage => "导电伤害加成",
            Self::AeroDamage => "气动伤害加成",
            Self::SpectroDamage => "衍射伤害加成",
            Self::HavocDamage => "湮灭伤害加成",
            Self::PhysicalDamage => "物理伤害加成",
        }
    }
    pub const ALL: [Self; 18] = [
        Self::Hp,
        Self::Atk,
        Self::Def,
        Self::CritRate,
        Self::CritDamage,
        Self::EnergyRegen,
        Self::BasicDamage,
        Self::HeavyDamage,
        Self::SkillDamage,
        Self::LiberationDamage,
        Self::Healing,
        Self::GlacioDamage,
        Self::FusionDamage,
        Self::ElectroDamage,
        Self::AeroDamage,
        Self::SpectroDamage,
        Self::HavocDamage,
        Self::PhysicalDamage,
    ];
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportStat {
    pub id: StatId,
    pub value: f64,
    pub unit: StatUnit,
}
impl ImportStat {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.value.is_finite() && self.value > 0.0 && self.value <= 100_000.0,
            "词条值超出范围"
        );
        ensure!(
            matches!(self.id, StatId::Hp | StatId::Atk | StatId::Def)
                || self.unit == StatUnit::Percent,
            "该属性必须使用百分比"
        );
        ensure!(
            self.unit != StatUnit::Percent || self.value <= 200.0,
            "词条百分比超出范围"
        );
        Ok(())
    }
    pub fn display_value(&self) -> String {
        format!(
            "{}{}",
            self.value,
            if self.unit == StatUnit::Percent {
                "%"
            } else {
                ""
            }
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillKind {
    Basic,
    Skill,
    Forte,
    Liberation,
    Intro,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftSkill {
    pub kind: SkillKind,
    pub level: Field<u32>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftWeapon {
    pub id: Field<u32>,
    pub level: Field<u32>,
    pub breach: Field<u32>,
    pub rank: Field<u32>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IconCandidate {
    pub kind: String,
    pub id: u32,
    pub similarity: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftEcho {
    pub slot: u8,
    pub id: Field<u32>,
    pub sonata_id: Field<u32>,
    pub cost: Field<u8>,
    pub level: Field<u32>,
    pub main_stats: Field<Vec<ImportStat>>,
    pub sub_stats: Field<Vec<ImportStat>>,
    pub candidates: Vec<IconCandidate>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardDraft {
    pub schema_version: u32,
    pub layout: String,
    pub uid: Field<String>,
    pub character_id: Field<u32>,
    pub character_level: Field<u32>,
    pub chain: Field<u32>,
    pub character_breach: Field<u32>,
    pub weapon: DraftWeapon,
    pub skills: Vec<DraftSkill>,
    pub echoes: Vec<DraftEcho>,
    pub warnings: Vec<String>,
}
impl Default for CardDraft {
    fn default() -> Self {
        Self {
            schema_version: 1,
            layout: "discord_landscape_v1".into(),
            uid: Field::unknown(),
            character_id: Field::unknown(),
            character_level: Field::unknown(),
            chain: Field::unknown(),
            character_breach: Field::unknown(),
            weapon: DraftWeapon::default(),
            skills: [
                SkillKind::Basic,
                SkillKind::Skill,
                SkillKind::Forte,
                SkillKind::Liberation,
                SkillKind::Intro,
            ]
            .into_iter()
            .map(|kind| DraftSkill {
                kind,
                level: Field::unknown(),
            })
            .collect(),
            echoes: (1..=5)
                .map(|slot| DraftEcho {
                    slot,
                    ..Default::default()
                })
                .collect(),
            warnings: vec![],
        }
    }
}
fn range(field: &Field<u32>, low: u32, high: u32) -> Result<()> {
    field.validate()?;
    ensure!(
        field.value.is_none_or(|v| (low..=high).contains(&v)),
        "字段数值超出范围"
    );
    Ok(())
}
fn identity(field: &Field<u32>, kind: CatalogKind, catalog: &Catalog) -> Result<()> {
    field.validate()?;
    ensure!(
        field
            .value
            .is_none_or(|id| catalog.entry_for(kind, id).is_some()),
        "游戏 ID 不在当前目录中"
    );
    Ok(())
}
impl CardDraft {
    pub fn validate(&self, catalog: &Catalog) -> Result<()> {
        ensure!(
            self.schema_version == 1 && self.layout.len() <= 64,
            "不支持的导入结构"
        );
        self.uid.validate()?;
        ensure!(
            self.uid.value.as_ref().is_none_or(
                |v| (6..=20).contains(&v.len()) && v.bytes().all(|c| c.is_ascii_digit())
            ),
            "UID 必须为 6–20 位数字"
        );
        identity(&self.character_id, CatalogKind::Character, catalog)?;
        range(&self.character_level, 1, 90)?;
        range(&self.chain, 0, 6)?;
        range(&self.character_breach, 0, 6)?;
        identity(&self.weapon.id, CatalogKind::Weapon, catalog)?;
        range(&self.weapon.level, 1, 90)?;
        range(&self.weapon.breach, 0, 6)?;
        range(&self.weapon.rank, 1, 5)?;
        ensure!(
            self.skills.len() == 5
                && self
                    .skills
                    .iter()
                    .enumerate()
                    .all(|(i, s)| self.skills[..i].iter().all(|x| x.kind != s.kind)),
            "技能槽重复或缺失"
        );
        for skill in &self.skills {
            range(&skill.level, 1, 15)?;
        }
        ensure!(self.echoes.len() == 5, "配装卡必须保留五个声骸槽位");
        for (index, echo) in self.echoes.iter().enumerate() {
            ensure!(usize::from(echo.slot) == index + 1, "声骸槽位顺序无效");
            identity(&echo.id, CatalogKind::Echo, catalog)?;
            identity(&echo.sonata_id, CatalogKind::Sonata, catalog)?;
            echo.cost.validate()?;
            ensure!(
                echo.cost.value.is_none_or(|v| matches!(v, 1 | 3 | 4)),
                "声骸 COST 无效"
            );
            range(&echo.level, 0, 25)?;
            for (field, max) in [(&echo.main_stats, 2), (&echo.sub_stats, 5)] {
                field.validate()?;
                if let Some(stats) = &field.value {
                    ensure!(stats.len() <= max, "词条数量过多");
                    for (i, stat) in stats.iter().enumerate() {
                        stat.validate()?;
                        ensure!(
                            stats[..i]
                                .iter()
                                .all(|s| s.id != stat.id || s.unit != stat.unit),
                            "同一词条重复"
                        );
                    }
                }
            }
            ensure!(
                echo.candidates.len() <= 6
                    && echo.candidates.iter().all(|c| c.similarity.is_finite()
                        && (0.0..=1.0).contains(&c.similarity)
                        && c.kind.len() <= 16),
                "图标候选无效"
            );
        }
        ensure!(
            self.warnings.len() <= 64 && self.warnings.iter().all(|s| s.len() <= 1024),
            "导入警告过长"
        );
        Ok(())
    }
}
