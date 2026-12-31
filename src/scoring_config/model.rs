use crate::{
    catalog::{Catalog, CatalogKind},
    charinfo::scoring::{ScoringArchive, ScoringTemplate, validate_template},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const SCORING_CONFIGURATION_VERSION: &str =
    "global-score-config-v1-typed-units-unknown-first-match";
pub const MAX_CONFIGURATION_BYTES: usize = 1024 * 1024;
pub const MAX_CHARACTERS: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum TemplateChoice {
    Builtin(String),
    Profile(String),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ConditionField {
    #[serde(rename = "chain")]
    Chain,
    #[serde(rename = "ph", alias = "sonata")]
    Sonata,
    #[serde(rename = "echo_id")]
    FirstEcho,
    #[serde(rename = "生命")]
    Life,
    #[serde(rename = "攻击")]
    Attack,
    #[serde(rename = "防御")]
    Defense,
    #[serde(rename = "生命%")]
    LifePoints,
    #[serde(rename = "攻击%")]
    AttackPoints,
    #[serde(rename = "防御%")]
    DefensePoints,
    #[serde(rename = "life_percent")]
    LifeRatio,
    #[serde(rename = "atk_percent")]
    AttackRatio,
    #[serde(rename = "def_percent")]
    DefenseRatio,
    #[serde(rename = "life_flat")]
    LifeFlat,
    #[serde(rename = "atk_flat")]
    AttackFlat,
    #[serde(rename = "def_flat")]
    DefenseFlat,
    #[serde(rename = "暴击")]
    CritRate,
    #[serde(rename = "暴击伤害")]
    CritDamage,
    #[serde(rename = "共鸣效率")]
    EnergyRegen,
    #[serde(rename = "偏谐值累积效率")]
    OffTuneBuildupRate,
    #[serde(rename = "治疗效果加成")]
    Healing,
    #[serde(rename = "普攻伤害加成")]
    Normal,
    #[serde(rename = "重击伤害加成")]
    Heavy,
    #[serde(rename = "共鸣技能伤害加成")]
    Skill,
    #[serde(rename = "共鸣解放伤害加成")]
    Liberation,
    #[serde(rename = "声骸技能伤害加成")]
    Echo,
    #[serde(rename = "物理伤害加成")]
    Physical,
    #[serde(rename = "冷凝伤害加成")]
    Glacio,
    #[serde(rename = "热熔伤害加成")]
    Fusion,
    #[serde(rename = "导电伤害加成")]
    Electro,
    #[serde(rename = "气动伤害加成")]
    Aero,
    #[serde(rename = "衍射伤害加成")]
    Spectro,
    #[serde(rename = "湮灭伤害加成")]
    Havoc,
}
impl ConditionField {
    pub fn is_ratio(&self) -> bool {
        matches!(
            self,
            Self::LifeRatio | Self::AttackRatio | Self::DefenseRatio
        )
    }
    pub fn is_flat(&self) -> bool {
        matches!(
            self,
            Self::Life
                | Self::Attack
                | Self::Defense
                | Self::LifeFlat
                | Self::AttackFlat
                | Self::DefenseFlat
                | Self::Chain
                | Self::FirstEcho
        )
    }
    pub fn property(name: &str, percent: bool) -> Option<Self> {
        Some(match name {
            "生命" => {
                if percent {
                    Self::LifePoints
                } else {
                    Self::LifeFlat
                }
            }
            "攻击" => {
                if percent {
                    Self::AttackPoints
                } else {
                    Self::AttackFlat
                }
            }
            "防御" => {
                if percent {
                    Self::DefensePoints
                } else {
                    Self::DefenseFlat
                }
            }
            "暴击" => Self::CritRate,
            "暴击伤害" => Self::CritDamage,
            "共鸣效率" => Self::EnergyRegen,
            "偏谐值累积效率" => Self::OffTuneBuildupRate,
            "治疗效果加成" => Self::Healing,
            "普攻伤害加成" => Self::Normal,
            "重击伤害加成" => Self::Heavy,
            "共鸣技能伤害加成" => Self::Skill,
            "共鸣解放伤害加成" => Self::Liberation,
            "声骸技能伤害加成" => Self::Echo,
            "物理伤害加成" => Self::Physical,
            "冷凝伤害加成" => Self::Glacio,
            "热熔伤害加成" => Self::Fusion,
            "导电伤害加成" => Self::Electro,
            "气动伤害加成" => Self::Aero,
            "衍射伤害加成" => Self::Spectro,
            "湮灭伤害加成" => Self::Havoc,
            _ => return None,
        })
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ConditionValue {
    Number(f64),
    Text(String),
    List(Vec<ConditionValue>),
}
impl ConditionValue {
    fn number(&self, field: &ConditionField) -> Result<f64> {
        let value = match self {
            Self::Number(v) => *v,
            Self::Text(text) => {
                ensure!(
                    !text.is_empty() && text.len() <= 64 && !text.chars().any(char::is_whitespace),
                    "评分条件数字格式无效"
                );
                if let Some(points) = text.strip_suffix('%') {
                    ensure!(!field.is_flat(), "固定值条件不能使用百分比单位");
                    let points = points.parse::<f64>()?;
                    if field.is_ratio() {
                        points * 0.01
                    } else {
                        points
                    }
                } else {
                    text.parse::<f64>()?
                }
            }
            _ => anyhow::bail!("评分条件需要数字"),
        };
        ensure!(
            value.is_finite() && (0.0..=1_000_000_000.0).contains(&value),
            "评分条件数字非有限、为负或越界"
        );
        if matches!(field, ConditionField::Chain) {
            ensure!(
                value.fract() == 0.0 && value <= 6.0,
                "评分链条件须为0–6整数"
            );
        }
        if matches!(field, ConditionField::FirstEcho) {
            ensure!(
                value.fract() == 0.0 && value > 0.0 && value <= u32::MAX as f64,
                "声骸ID条件无效"
            );
        }
        Ok(value)
    }
    fn validate(&self, field: &ConditionField, list: bool) -> Result<()> {
        if list {
            let Self::List(values) = self else {
                anyhow::bail!("包含条件须使用列表")
            };
            ensure!(
                !values.is_empty() && values.len() <= 32,
                "评分条件列表大小无效"
            );
            for v in values {
                v.validate(field, false)?;
            }
            return Ok(());
        }
        if matches!(field, ConditionField::Sonata) {
            ensure!(
                matches!(self,Self::Text(v) if !v.is_empty() && v.len()<=256 && !v.chars().any(char::is_control)),
                "合鸣条件须为名称"
            );
        } else {
            self.number(field)?;
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", deny_unknown_fields)]
pub enum ScoringExpression {
    #[serde(rename = "=")]
    Equal {
        key: ConditionField,
        value: ConditionValue,
    },
    #[serde(rename = "!=")]
    NotEqual {
        key: ConditionField,
        value: ConditionValue,
    },
    #[serde(rename = "<")]
    Less {
        key: ConditionField,
        value: ConditionValue,
    },
    #[serde(rename = "<=")]
    LessEqual {
        key: ConditionField,
        value: ConditionValue,
    },
    #[serde(rename = ">")]
    Greater {
        key: ConditionField,
        value: ConditionValue,
    },
    #[serde(rename = ">=")]
    GreaterEqual {
        key: ConditionField,
        value: ConditionValue,
    },
    #[serde(rename = "in")]
    In {
        key: ConditionField,
        value: ConditionValue,
    },
    #[serde(rename = "!in")]
    NotIn {
        key: ConditionField,
        value: ConditionValue,
    },
    #[serde(rename = "&&")]
    And { sub: Vec<Self> },
    #[serde(rename = "||")]
    Or { sub: Vec<Self> },
    #[serde(rename = "!")]
    Not { sub: Vec<Self> },
}
#[derive(Clone, Debug, PartialEq)]
pub enum ContextValue {
    Number(f64),
    Text(String),
}
pub type ScoringConditionContext = BTreeMap<ConditionField, ContextValue>;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConditionMatch {
    Match,
    NoMatch,
    Unknown,
}
impl ScoringExpression {
    pub fn fields(&self, output: &mut BTreeSet<ConditionField>) {
        match self {
            Self::And { sub } | Self::Or { sub } | Self::Not { sub } => {
                for s in sub {
                    s.fields(output);
                }
            }
            Self::Equal { key, .. }
            | Self::NotEqual { key, .. }
            | Self::Less { key, .. }
            | Self::LessEqual { key, .. }
            | Self::Greater { key, .. }
            | Self::GreaterEqual { key, .. }
            | Self::In { key, .. }
            | Self::NotIn { key, .. } => {
                output.insert(key.clone());
            }
        }
    }
    pub fn validate(&self) -> Result<()> {
        let mut nodes = 0;
        self.validate_at(0, &mut nodes)
    }
    fn validate_at(&self, depth: usize, nodes: &mut usize) -> Result<()> {
        *nodes += 1;
        ensure!(depth <= 12 && *nodes <= 128, "评分条件表达式过深或过大");
        match self {
            Self::And { sub } | Self::Or { sub } | Self::Not { sub } => {
                ensure!(
                    !sub.is_empty()
                        && sub.len() <= 16
                        && (!matches!(self, Self::Not { .. }) || sub.len() == 1),
                    "评分逻辑条件结构无效"
                );
                for s in sub {
                    s.validate_at(depth + 1, nodes)?;
                }
            }
            Self::In { key, value } | Self::NotIn { key, value } => value.validate(key, true)?,
            Self::Equal { key, value } | Self::NotEqual { key, value } => {
                value.validate(key, false)?
            }
            Self::Less { key, value }
            | Self::LessEqual { key, value }
            | Self::Greater { key, value }
            | Self::GreaterEqual { key, value } => {
                ensure!(
                    !matches!(key, ConditionField::Sonata),
                    "名称条件只能等于、不等于或包含"
                );
                value.validate(key, false)?;
            }
        }
        Ok(())
    }
    pub fn evaluate(&self, context: &ScoringConditionContext) -> Result<ConditionMatch> {
        self.validate()?;
        self.evaluate_validated(context)
    }
    fn evaluate_validated(&self, context: &ScoringConditionContext) -> Result<ConditionMatch> {
        use ConditionMatch::*;
        if let Self::And { sub } | Self::Or { sub } = self {
            let and = matches!(self, Self::And { .. });
            let mut unknown = false;
            for child in sub {
                match child.evaluate_validated(context)? {
                    Match if !and => return Ok(Match),
                    NoMatch if and => return Ok(NoMatch),
                    Unknown => unknown = true,
                    _ => {}
                }
            }
            return Ok(if unknown {
                Unknown
            } else if and {
                Match
            } else {
                NoMatch
            });
        }
        if let Self::Not { sub } = self {
            return Ok(match sub[0].evaluate_validated(context)? {
                Match => NoMatch,
                NoMatch => Match,
                Unknown => Unknown,
            });
        }
        let (field, value) = match self {
            Self::Equal { key, value }
            | Self::NotEqual { key, value }
            | Self::Less { key, value }
            | Self::LessEqual { key, value }
            | Self::Greater { key, value }
            | Self::GreaterEqual { key, value }
            | Self::In { key, value }
            | Self::NotIn { key, value } => (key, value),
            _ => unreachable!(),
        };
        let Some(actual) = context.get(field) else {
            return Ok(Unknown);
        };
        if matches!(actual, ContextValue::Number(value) if !value.is_finite()) {
            return Ok(Unknown);
        }
        if matches!(field, ConditionField::Sonata) != matches!(actual, ContextValue::Text(_)) {
            return Ok(Unknown);
        }
        let equal = |value: &ConditionValue| -> Result<bool> {
            Ok(match actual {
                ContextValue::Number(number) => *number == value.number(field)?,
                ContextValue::Text(text) => {
                    matches!(value,ConditionValue::Text(other) if other==text)
                }
            })
        };
        let yes = match self {
            Self::Equal { .. } => equal(value)?,
            Self::NotEqual { .. } => !equal(value)?,
            Self::In { .. } | Self::NotIn { .. } => {
                let ConditionValue::List(values) = value else {
                    anyhow::bail!("评分包含条件结构无效")
                };
                let mut found = false;
                for v in values {
                    found |= equal(v)?;
                }
                if matches!(self, Self::In { .. }) {
                    found
                } else {
                    !found
                }
            }
            _ => {
                let ContextValue::Number(actual) = actual else {
                    return Ok(Unknown);
                };
                let target = value.number(field)?;
                match self {
                    Self::Less { .. } => *actual < target,
                    Self::LessEqual { .. } => *actual <= target,
                    Self::Greater { .. } => *actual > target,
                    Self::GreaterEqual { .. } => *actual >= target,
                    _ => unreachable!(),
                }
            }
        };
        Ok(if yes { Match } else { NoMatch })
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoringRule {
    pub choose: TemplateChoice,
    pub expression: ScoringExpression,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoringConfigSource {
    pub source_revision: String,
    pub source_sha256: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterScoringConfig {
    pub character_id: u32,
    pub enabled: bool,
    pub profiles: BTreeMap<String, ScoringTemplate>,
    pub conditions: Vec<ScoringRule>,
    pub fallback: Option<TemplateChoice>,
    pub source: ScoringConfigSource,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoringConfigSnapshot {
    pub revision: i64,
    pub characters: BTreeMap<u32, CharacterScoringConfig>,
}
pub fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
}
pub fn profile_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || matches!(v, b'_' | b'-'))
}
impl CharacterScoringConfig {
    pub fn validate(&self, catalog: &Catalog, archive: &ScoringArchive) -> Result<()> {
        ensure!(
            catalog
                .entry_for(CatalogKind::Character, self.character_id)
                .is_some()
                && archive.has_character(self.character_id),
            "角色没有已核对的评分档案"
        );
        ensure!(
            (!self.profiles.is_empty() || !self.conditions.is_empty() || self.fallback.is_some())
                && self.profiles.len() <= 16
                && self.conditions.len() <= 32,
            "评分配置模板或条件数量无效"
        );
        ensure!(
            !self.source.source_revision.is_empty()
                && self.source.source_revision.len() <= 128
                && !self.source.source_revision.chars().any(char::is_control)
                && valid_digest(&self.source.source_sha256),
            "评分来源元数据无效"
        );
        for (key, template) in &self.profiles {
            ensure!(
                profile_key(key),
                "评分模板键仅支持64字节内字母数字下划线及短横线"
            );
            validate_template(template)?;
        }
        for rule in &self.conditions {
            rule.expression.validate()?;
            self.validate_choice(&rule.choose, archive)?;
        }
        if let Some(choice) = &self.fallback {
            self.validate_choice(choice, archive)?;
        }
        ensure!(
            serde_json::to_vec(self)?.len() <= 128 * 1024,
            "单角色评分配置过大"
        );
        Ok(())
    }
    fn validate_choice(&self, choice: &TemplateChoice, archive: &ScoringArchive) -> Result<()> {
        ensure!(
            match choice {
                TemplateChoice::Profile(key) => self.profiles.contains_key(key),
                TemplateChoice::Builtin(id) => archive.templates().contains_key(id),
            },
            "评分条件选择的模板不存在"
        );
        Ok(())
    }
    pub fn select(&self, context: &ScoringConditionContext) -> Result<Option<&TemplateChoice>> {
        for rule in &self.conditions {
            match rule.expression.evaluate(context)? {
                ConditionMatch::Match => return Ok(Some(&rule.choose)),
                ConditionMatch::NoMatch => {}
                ConditionMatch::Unknown => {
                    anyhow::bail!("全局评分条件所需字段未确认，不能推定命中或零值")
                }
            }
        }
        Ok(self.fallback.as_ref())
    }
}
impl ScoringConfigSnapshot {
    pub fn validate(&self, catalog: &Catalog, archive: &ScoringArchive) -> Result<()> {
        ensure!(
            self.revision >= 0 && self.characters.len() <= MAX_CHARACTERS,
            "评分快照版本或数量无效"
        );
        for (id, config) in &self.characters {
            ensure!(*id == config.character_id, "评分快照角色键不一致");
            config.validate(catalog, archive)?;
        }
        ensure!(
            serde_json::to_vec(self)?.len() <= MAX_CONFIGURATION_BYTES,
            "全局评分快照过大"
        );
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoringImportBundle {
    pub format_version: u8,
    pub source_revision: String,
    pub source_sha256: String,
    pub characters: Vec<CharacterScoringConfig>,
}
impl ScoringImportBundle {
    pub fn validate(&self, catalog: &Catalog, archive: &ScoringArchive) -> Result<()> {
        ensure!(
            self.format_version == 1
                && !self.characters.is_empty()
                && self.characters.len() <= MAX_CHARACTERS
                && !self.source_revision.is_empty()
                && self.source_revision.len() <= 128
                && !self.source_revision.chars().any(char::is_control)
                && valid_digest(&self.source_sha256),
            "评分导入包元数据无效"
        );
        let mut ids = BTreeSet::new();
        for config in &self.characters {
            ensure!(ids.insert(config.character_id), "评分导入角色重复");
            config.validate(catalog, archive)?;
        }
        ensure!(
            serde_json::to_vec(self)?.len() <= MAX_CONFIGURATION_BYTES,
            "评分导入包过大"
        );
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoringImportStamp {
    pub reviewed_hash: String,
    pub package_sha256: String,
    pub payload_sha256: String,
    pub source_revision: String,
    pub source_sha256: String,
    pub operator_key: i64,
    pub expected_revision: i64,
    pub catalog_sha256: String,
    pub scoring_sha256: String,
    pub configuration_version: String,
}
impl ScoringImportStamp {
    pub fn seal(&self) -> Result<String> {
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                "ww-global-scoring-import-v1",
                &self.package_sha256,
                &self.payload_sha256,
                &self.source_revision,
                &self.source_sha256,
                &self.operator_key,
                self.expected_revision,
                &self.catalog_sha256,
                &self.scoring_sha256,
                &self.configuration_version
            ))?)
        ))
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.expected_revision >= 0
                && self.operator_key > 0
                && !self.source_revision.is_empty()
                && self.source_revision.len() <= 128
                && !self.source_revision.chars().any(char::is_control)
                && [
                    &self.reviewed_hash,
                    &self.package_sha256,
                    &self.payload_sha256,
                    &self.source_sha256,
                    &self.catalog_sha256,
                    &self.scoring_sha256
                ]
                .into_iter()
                .all(|v| valid_digest(v))
                && self.configuration_version == SCORING_CONFIGURATION_VERSION
                && self.reviewed_hash == self.seal()?,
            "评分导入确认信息无效"
        );
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoringImportReceipt {
    pub stamp: ScoringImportStamp,
    pub applied_revision: i64,
    pub affected_characters: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScoringImportOutcome {
    Imported(ScoringImportReceipt),
    AlreadyImported(ScoringImportReceipt),
}
pub fn payload_digest(bundle: &ScoringImportBundle) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(bundle)?)))
}
