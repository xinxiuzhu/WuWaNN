//! Immutable public scoring templates and raw equipment scoring. Neither combat
//! totals nor weapon, breakthrough, skill or runtime damage inputs enter here.
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::Path,
    sync::{Arc, OnceLock},
};

use anyhow::{Context, Result, bail, ensure};
use nuono_plugin::PluginContext;
use serde::{
    Deserialize, Serialize,
    de::{MapAccess, SeqAccess, Visitor},
};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::model::{
    CharacterDetail, CharacterSummary, EchoProperty, EquippedEcho, Weapon, WeaponLoadout,
};
use crate::catalog::{Catalog, CatalogKind};

const DATA: &[u8] = include_bytes!("../../assets/scoring/scoring.json");
const MAX_NUMBER: f64 = 1_000_000_000.0;
const ATTRIBUTES: [&str; 7] = ["物理", "冷凝", "热熔", "导电", "气动", "衍射", "湮灭"];
pub const SCORING_RULES_VERSION: &str = "echo-score-2-hot-reload-unit-aware-grade";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ScoringPolicy {
    #[default]
    Character,
    /// Explicit use of the separately identified generic public template.
    Generic,
    /// An explicit immutable template ID, useful for source verification.
    Template(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScoreGrade {
    C,
    B,
    A,
    S,
    SS,
    SSS,
    ACE,
}
impl ScoreGrade {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::C => "c",
            Self::B => "b",
            Self::A => "a",
            Self::S => "s",
            Self::SS => "ss",
            Self::SSS => "sss",
            Self::ACE => "ace",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::C => "C",
            Self::B => "B",
            Self::A => "A",
            Self::S => "S",
            Self::SS => "SS",
            Self::SSS => "SSS",
            Self::ACE => "ACE",
        }
    }
}
impl fmt::Display for ScoreGrade {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropertySource {
    Main,
    Sub,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropertyUnit {
    Flat,
    PercentagePoints,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropertyGrade {
    S,
    A,
    B,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GradeHint {
    pub grade: Option<PropertyGrade>,
    pub maximum_roll: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct EntryScore {
    pub source: PropertySource,
    pub index: usize,
    pub combined_index: usize,
    pub attribute_name: String,
    pub original_value: String,
    pub unit: PropertyUnit,
    pub value: f64,
    pub score_key: String,
    pub weight: f64,
    pub skill_factor: f64,
    pub raw_score: f64,
    pub normalized_score: f64,
    pub grade_hint: GradeHint,
}
#[derive(Clone, Debug, PartialEq)]
pub struct EchoScore {
    pub slot: usize,
    pub echo_id: u32,
    pub cost: u8,
    pub raw_score: f64,
    pub normalized_score: f64,
    pub grade: ScoreGrade,
    pub entries: Vec<EntryScore>,
}

/// Minimal raw equipment inputs. Importers must not invent a complete
/// CharacterDetail merely to score an OCR snapshot with unknown combat fields.
#[derive(Clone, Debug)]
pub struct RawEchoScoreInput {
    /// Zero-based equipment slot, matching the existing score projection.
    pub slot: usize,
    pub echo_id: u32,
    pub cost: u8,
    pub sonata_id: u32,
    pub main_props: Vec<EchoProperty>,
    /// Explicitly known empty is valid; unknown must be rejected by the importer.
    pub sub_props: Vec<EchoProperty>,
}

#[derive(Clone, Debug)]
pub struct ImportedScoreProjection {
    pub template_id: String,
    pub template_name: String,
    pub pack_version: String,
    pub catalog_version: String,
    pub rules_version: String,
    pub chain: Option<u8>,
    pub selected_sonata: Option<String>,
    pub echoes: Vec<EchoScore>,
    pub total_score: f64,
    pub total_grade: ScoreGrade,
    pub notes: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WeightSource {
    Main { cost: u8 },
    Sub,
}
#[derive(Clone, Debug, PartialEq)]
pub struct WeightRow {
    pub source: WeightSource,
    pub key: String,
    pub weight: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GradeMetadata {
    pub valid_s: Vec<String>,
    pub valid_a: Vec<String>,
    pub valid_b: Vec<String>,
}
/// Original metadata is retained, including weight keys which are shadowed by
/// the source's four skill branches. skill_weight is never normalized.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoringTemplate {
    pub name: String,
    pub main_props: BTreeMap<String, BTreeMap<String, f64>>,
    pub sub_props: BTreeMap<String, f64>,
    pub max_main_props: BTreeMap<String, Vec<String>>,
    pub max_sub_props: Vec<String>,
    pub skill_weight: Vec<f64>,
    pub grade: GradeMetadata,
    pub total_grade: Vec<f64>,
    pub props_grade: Vec<Vec<f64>>,
    pub score_max: Vec<f64>,
}
impl ScoringTemplate {
    pub fn grade_total(&self, total_score: f64) -> Result<ScoreGrade> {
        checked(total_score)?;
        validate_thresholds(&self.total_grade)?;
        Ok(grade(total_score / 250.0, &self.total_grade))
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct ScoreProjection {
    pub template_id: String,
    pub template_name: String,
    pub pack_version: String,
    pub catalog_version: String,
    pub rules_version: String,
    pub chain: u8,
    pub selected_sonata: Option<String>,
    pub echoes: Vec<EchoScore>,
    pub total_score: f64,
    pub total_grade: ScoreGrade,
    pub template: ScoringTemplate,
    explanations: Vec<String>,
}
impl ScoreProjection {
    pub fn notes(&self) -> Vec<String> {
        self.explanations.clone()
    }
    pub fn weight_rows(&self) -> Vec<WeightRow> {
        let mut rows = Vec::new();
        for cost in [1u8, 3, 4] {
            for (key, weight) in &self.template.main_props[&cost.to_string()] {
                rows.push(WeightRow {
                    source: WeightSource::Main { cost },
                    key: key.clone(),
                    weight: *weight,
                });
            }
        }
        for (key, weight) in &self.template.sub_props {
            rows.push(WeightRow {
                source: WeightSource::Sub,
                key: key.clone(),
                weight: *weight,
            });
        }
        rows
    }
}

#[derive(Clone, Debug, Deserialize)]
struct Pack {
    #[serde(default)]
    characters: BTreeMap<String, CharacterRecord>,
    #[serde(default)]
    templates: BTreeMap<String, ScoringTemplate>,
}
/// 单角色热更新覆盖文件结构（`data/wuwann/scoring/roles/<role_id>.json`）。
#[derive(Clone, Debug, Deserialize)]
struct RoleOverrideFile {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    directory: Option<String>,
    #[serde(default)]
    base: Option<String>,
    #[serde(default)]
    conditions: Vec<ConditionRecord>,
    #[serde(default)]
    templates: BTreeMap<String, ScoringTemplate>,
    /// 简写形式：直接提供单个基础权重模板时自动挂到 `<角色名>/calc.json`。
    #[serde(default)]
    template: Option<ScoringTemplate>,
}
#[derive(Clone, Debug, Deserialize)]
struct CharacterRecord {
    base: String,
    #[serde(default)]
    conditions: Vec<ConditionRecord>,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "field", deny_unknown_fields)]
enum ConditionRecord {
    #[serde(rename = "chain")]
    Chain { equals: u8, template: String },
    #[serde(rename = "sonata")]
    Sonata { equals: String, template: String },
}
impl ConditionRecord {
    fn template(&self) -> &str {
        match self {
            Self::Chain { template, .. } | Self::Sonata { template, .. } => template,
        }
    }
    fn matches(&self, chain: u8, sonata: Option<&str>) -> bool {
        match self {
            Self::Chain { equals, .. } => *equals == chain,
            Self::Sonata { equals, .. } => sonata == Some(equals),
        }
    }
}
pub struct ScoringArchive {
    version: String,
    catalog_version: String,
    characters: BTreeMap<u32, CharacterRecord>,
    templates: BTreeMap<String, ScoringTemplate>,
    attributes: BTreeMap<u32, String>,
    echo_groups: BTreeMap<u32, BTreeMap<u32, String>>,
    known_sonatas: BTreeSet<String>,
    two_piece_sonatas: BTreeSet<String>,
    context_sonatas: BTreeMap<String, (crate::scoring_config::ConditionField, f64)>,
    context_characters: BTreeMap<u32, ContextCharacter>,
    context_weapons: BTreeMap<u32, ContextWeapon>,
}
struct ContextCharacter {
    weapon_type: u32,
    bases: BTreeMap<(u32, u32), [f64; 3]>,
}
struct ContextWeapon {
    weapon_type: u32,
    bases: BTreeMap<(u32, u32), f64>,
}
impl ScoringArchive {
    /// 运行时加载评分档案：以内嵌默认权重为底，优先叠加 `data/wuwann/scoring/` 下的热更新权重。
    pub async fn load(ctx: &PluginContext, catalog: &Arc<Catalog>) -> Result<Arc<Self>> {
        let catalog = catalog.clone();
        let data_dir = ctx.data_dir().to_path_buf();
        Ok(Arc::new(
            ctx.render("scoring-catalog", move || {
                Self::load_with_dir(&catalog, Some(&data_dir))
            })
            .await?,
        ))
    }

    /// 从内嵌默认评分包加载，并可选叠加 `data_dir/scoring/` 目录中的外部权重覆盖文件。
    pub fn load_with_dir(catalog: &Catalog, data_dir: Option<&Path>) -> Result<Self> {
        Self::load_with_dir_detailed(catalog, data_dir).map(|(archive, _)| archive)
    }

    /// 加载评分包并返回实际生效的外部权重覆盖文件相对路径列表。
    pub fn load_with_dir_detailed(
        catalog: &Catalog,
        data_dir: Option<&Path>,
    ) -> Result<(Self, Vec<String>)> {
        let mut pack: Pack =
            serde_json::from_value(strict_json(DATA)?).context("内置评分模板格式无效")?;
        let mut version_hasher = Sha256::new();
        version_hasher.update(DATA);
        let mut applied = Vec::new();

        if let Some(dir) = data_dir {
            let scoring_dir = dir.join("scoring");
            if scoring_dir.is_dir() {
                applied =
                    apply_scoring_overrides(&scoring_dir, catalog, &mut pack, &mut version_hasher)?;
            }
        }
        let version = format!("{:x}", version_hasher.finalize());
        Ok((Self::from_parsed_pack(catalog, pack, version)?, applied))
    }

    pub fn bundled(catalog: &Catalog) -> Result<Arc<Self>> {
        static ARCHIVE: OnceLock<Arc<ScoringArchive>> = OnceLock::new();
        if let Some(archive) = ARCHIVE.get()
            && archive.catalog_version == catalog.version()
        {
            return Ok(archive.clone());
        }
        let archive = Arc::new(Self::load_with_dir(catalog, None)?);
        let _ = ARCHIVE.set(archive.clone());
        Ok(archive)
    }
    pub fn version(&self) -> &str {
        &self.version
    }
    pub fn templates(&self) -> &BTreeMap<String, ScoringTemplate> {
        &self.templates
    }
    pub fn has_character(&self, id: u32) -> bool {
        self.characters.contains_key(&id) || self.attributes.contains_key(&id)
    }

    fn from_parsed_pack(catalog: &Catalog, pack: Pack, version: String) -> Result<Self> {
        ensure!(
            pack.templates.len() <= 512 && pack.characters.len() <= 512,
            "评分模板数量超出支持范围"
        );
        for (id, template) in &pack.templates {
            valid_template_path(id)?;
            validate_template(template).with_context(|| format!("评分模板 {id} 无效"))?;
        }
        ensure!(
            pack.templates.contains_key("default/calc.json"),
            "通用评分模板缺失"
        );
        let sonatas = catalog
            .iter_entries(CatalogKind::Sonata)
            .into_iter()
            .map(|(_, v)| v.name.clone())
            .collect::<BTreeSet<_>>();
        let mut characters = BTreeMap::new();
        for (id, record) in &pack.characters {
            let role_id = id.parse::<u32>().context("评分角色ID无效")?;
            ensure!(
                role_id > 0 && role_id.to_string() == *id,
                "评分角色ID不规范"
            );
            ensure!(
                pack.templates.contains_key(&record.base),
                "角色 {role_id} 基础评分模板 {} 缺失",
                record.base
            );
            ensure!(record.conditions.len() <= 16, "角色评分条件过多");
            let mut predicates = BTreeSet::new();
            for condition in &record.conditions {
                valid_template_path(condition.template())?;
                ensure!(
                    pack.templates.contains_key(condition.template()),
                    "角色评分条件模板 {} 缺失",
                    condition.template()
                );
                let key = match condition {
                    ConditionRecord::Chain { equals, .. } => {
                        ensure!(*equals <= 6, "评分链条件越界");
                        format!("chain:{equals}")
                    }
                    ConditionRecord::Sonata { equals, .. } => {
                        format!("sonata:{equals}")
                    }
                };
                ensure!(predicates.insert(key), "评分条件重复");
            }
            characters.insert(role_id, record.clone());
        }
        let mut attributes = BTreeMap::new();
        for (id, entry) in catalog.iter_entries(CatalogKind::Character) {
            let index = entry.data["attributeId"]
                .as_u64()
                .and_then(|v| usize::try_from(v).ok())
                .context("静态角色元素无效")?;
            attributes.insert(
                id,
                ATTRIBUTES
                    .get(index)
                    .context("静态角色元素越界")?
                    .to_string(),
            );
        }
        let mut echo_groups = BTreeMap::new();
        for (id, entry) in catalog.iter_entries(CatalogKind::Echo) {
            let mut groups = BTreeMap::new();
            for (key, value) in entry.data["group"]
                .as_object()
                .context("静态声骸合鸣关系缺失")?
            {
                let group = key.parse::<u32>().context("静态声骸合鸣ID无效")?;
                let name = value["name"].as_str().context("静态声骸合鸣名称缺失")?;
                ensure!(
                    key == &group.to_string() && sonatas.contains(name),
                    "静态声骸合鸣关系无效"
                );
                groups.insert(group, name.to_owned());
            }
            echo_groups.insert(id, groups);
        }
        let two_piece_sonatas = catalog
            .iter_entries(CatalogKind::Sonata)
            .into_iter()
            .filter(|(_, entry)| {
                entry.data["set"]["2"]["effect"]
                    .as_str()
                    .is_some_and(|v| !v.is_empty())
            })
            .map(|(_, entry)| entry.name.clone())
            .collect();
        let mut context_sonatas = BTreeMap::new();
        for (_, entry) in catalog.iter_entries(CatalogKind::Sonata) {
            let effect = &entry.data["set"]["2"];
            if let Some(name) = effect["effect"].as_str() {
                let field = crate::scoring_config::ConditionField::property(
                    name.trim_end_matches('%'),
                    true,
                )
                .context("全局评分合鸣条件属性未适配")?;
                let points = effect["param"][0]
                    .as_str()
                    .and_then(|value| value.strip_suffix('%'))
                    .context("全局评分合鸣条件单位无效")?
                    .parse::<f64>()?;
                context_sonatas.insert(entry.name.clone(), (field, checked(points)?));
            }
        }
        let mut context_characters = BTreeMap::new();
        for (id, entry) in catalog.iter_entries(CatalogKind::Character) {
            context_characters.insert(
                id,
                ContextCharacter {
                    weapon_type: json_u32(&entry.data["weaponTypeId"])?,
                    bases: context_bases(&entry.data["stats"], |value| {
                        Ok([
                            checked(value["life"].as_f64().context("角色生命基础缺失")?)?.trunc(),
                            checked(value["atk"].as_f64().context("角色攻击基础缺失")?)?.trunc(),
                            checked(value["def"].as_f64().context("角色防御基础缺失")?)?.trunc(),
                        ])
                    })?,
                },
            );
        }
        let mut context_weapons = BTreeMap::new();
        for (id, entry) in catalog.iter_entries(CatalogKind::Weapon) {
            context_weapons.insert(
                id,
                ContextWeapon {
                    weapon_type: json_u32(&entry.data["type"])?,
                    bases: context_bases(&entry.data["stats"], |value| {
                        let base = &value[0];
                        ensure!(
                            base["name"].as_str() == Some("攻击")
                                && base["isPercent"].as_bool() == Some(false)
                                && base["isRatio"].as_bool() == Some(false),
                            "武器基础攻击单位无效"
                        );
                        checked(base["value"].as_f64().context("武器基础攻击缺失")?)
                    })?,
                },
            );
        }
        Ok(Self {
            version,
            catalog_version: catalog.version().to_owned(),
            characters,
            templates: pack.templates,
            attributes,
            echo_groups,
            known_sonatas: sonatas,
            two_piece_sonatas,
            context_sonatas,
            context_characters,
            context_weapons,
        })
    }

    pub fn calculate(&self, detail: &CharacterDetail) -> Result<ScoreProjection> {
        self.calculate_with_policy(detail, &ScoringPolicy::Character)
    }

    pub fn imported_requires_chain(&self, character_id: u32) -> Result<bool> {
        let Some(character) = self.characters.get(&character_id) else {
            ensure!(
                self.attributes.contains_key(&character_id),
                "角色没有已核对的评分档案"
            );
            return Ok(false);
        };
        Ok(character
            .conditions
            .iter()
            .any(|c| matches!(c, ConditionRecord::Chain { .. })))
    }

    /// Score an explicitly reviewed screenshot using the immutable character
    /// templates. No weapon, level, rarity or combat default is synthesized.
    /// Global custom conditions are intentionally outside this reduced input.
    pub fn calculate_imported(
        &self,
        character_id: u32,
        chain: Option<u8>,
        inputs: &[RawEchoScoreInput],
    ) -> Result<ImportedScoreProjection> {
        let character = self
            .characters
            .get(&character_id)
            .context("角色没有已核对的评分档案")?;
        let attribute = &self.attributes[&character_id];
        ensure!(chain.is_none_or(|n| n <= 6), "评分共鸣链数量越界");
        let chain_sensitive = character
            .conditions
            .iter()
            .any(|c| matches!(c, ConditionRecord::Chain { .. }));
        ensure!(
            !chain_sensitive || chain.is_some(),
            "角色评分条件需要明确确认的共鸣链信息"
        );
        ensure!(
            !inputs.is_empty() && inputs.len() <= 5,
            "截图评分需要一至五个已确认声骸"
        );
        let mut slots = BTreeSet::new();
        let mut groups = BTreeMap::<String, usize>::new();
        let mut order = Vec::new();
        let mut inputs = inputs.iter().collect::<Vec<_>>();
        inputs.sort_by_key(|echo| echo.slot);
        for echo in &inputs {
            ensure!(
                echo.slot < 5 && slots.insert(echo.slot),
                "声骸槽位无效或重复"
            );
            cost_index(echo.cost)?;
            ensure!(
                echo.main_props.len() == 2,
                "声骸 {} 的评分需要明确的两项主词条",
                echo.slot + 1
            );
            ensure!(echo.sub_props.len() <= 5, "声骸副词条数量超出支持范围");
            let name = self
                .echo_groups
                .get(&echo.echo_id)
                .and_then(|groups| groups.get(&echo.sonata_id))
                .with_context(|| format!("声骸 {} 与合鸣 ID 不匹配", echo.echo_id))?;
            if !groups.contains_key(name) {
                order.push(name.clone());
            }
            *groups.entry(name.clone()).or_default() += 1;
        }
        let matching = order
            .iter()
            .filter(|name| groups[*name] >= 2 && self.two_piece_sonatas.contains(*name))
            .collect::<Vec<_>>();
        let selected_sonata = matching.last().map(|name| (*name).clone());
        let template_id = character
            .conditions
            .iter()
            // Unknown chain reaches only templates with no chain conditions.
            .find(|condition| condition.matches(chain.unwrap_or(0), selected_sonata.as_deref()))
            .map(|condition| condition.template())
            .unwrap_or(&character.base);
        let template = self.templates.get(template_id).context("评分模板缺失")?;
        let mut echoes = Vec::new();
        let mut total = 0.0;
        for echo in inputs {
            let score = score_echo_properties(
                echo.slot,
                echo.echo_id,
                echo.cost,
                &echo.main_props,
                &echo.sub_props,
                attribute,
                template,
            )?;
            total = checked(total + score.normalized_score)?;
            echoes.push(score);
        }
        let total_score = format!("{total:.2}")
            .parse::<f64>()
            .context("评分总分精度转换失败")?;
        let mut notes = vec![
            "截图快照评分；使用已核对的内置角色模板，未应用全局自定义评分配置".into(),
            "评分只使用声骸原始词条；每件按50分对齐，总评级固定以250分为基准，不按装备件数缩放、不封顶".into(),
        ];
        if chain.is_none() {
            notes.push("共鸣链未知；该角色内置评分模板没有共鸣链条件".into());
        }
        if matching.len() > 1 {
            notes.push(
                "存在多个二件合鸣组，按槽位首次出现顺序选择最后满足条件的组作为评分模板条件".into(),
            );
        }
        Ok(ImportedScoreProjection {
            template_id: template_id.to_owned(),
            template_name: template.name.clone(),
            pack_version: self.version().into(),
            catalog_version: self.catalog_version.clone(),
            rules_version: SCORING_RULES_VERSION.into(),
            chain,
            selected_sonata,
            echoes,
            total_score,
            total_grade: template.grade_total(total_score)?,
            notes,
        })
    }
    pub fn calculate_with_policy(
        &self,
        detail: &CharacterDetail,
        policy: &ScoringPolicy,
    ) -> Result<ScoreProjection> {
        self.calculate_internal(detail, policy, None)
    }
    pub fn calculate_with_configuration(
        &self,
        detail: &CharacterDetail,
        snapshot: &crate::scoring_config::ScoringConfigSnapshot,
    ) -> Result<ScoreProjection> {
        ensure!(snapshot.revision >= 0, "评分配置版本无效");
        self.calculate_internal(detail, &ScoringPolicy::Character, Some(snapshot))
    }

    /// 构造指定角色的 0 链默认参考评分投影（用于未缓存/未拥有角色时直接展示 `ww<角色>权重` 通用参考图）。
    pub fn default_projection_with_configuration(
        &self,
        role_id: u32,
        role_name: String,
        snapshot: &crate::scoring_config::ScoringConfigSnapshot,
    ) -> Result<(CharacterSummary, ScoreProjection)> {
        self.default_projection_with_chain(role_id, role_name, 0, snapshot)
    }

    /// 构造指定角色与共鸣链（0–6）的参考评分投影，供未缓存面板或显式指定链数时匹配分链权重模板。
    pub fn default_projection_with_chain(
        &self,
        role_id: u32,
        role_name: String,
        chain: u8,
        snapshot: &crate::scoring_config::ScoringConfigSnapshot,
    ) -> Result<(CharacterSummary, ScoreProjection)> {
        let chain = chain.min(6);
        let attribute = self.attributes.get(&role_id).ok_or_else(|| {
            crate::utils::error_reply::user_error(format!("角色“{role_name}”暂未收录评分权重档案"))
        })?;
        let attribute_id = ATTRIBUTES
            .iter()
            .position(|&name| name == attribute.as_str())
            .unwrap_or(0) as u32;
        let role = CharacterSummary {
            role_id,
            level: 90,
            role_name,
            star_level: 5,
            attribute_id,
            weapon_type_id: 0,
            breach: Some(6),
            chain_unlock_num: Some(u32::from(chain)),
            attribute_name: Some(attribute.clone()),
            weapon_type_name: None,
            extra: BTreeMap::new(),
        };
        let detail = CharacterDetail {
            role: role.clone(),
            level: 90,
            chain_list: Vec::new(),
            weapon_data: WeaponLoadout {
                weapon: Weapon {
                    weapon_id: 0,
                    weapon_name: String::new(),
                    weapon_type: 0,
                    weapon_star_level: 5,
                    weapon_effect_name: None,
                    extra: BTreeMap::new(),
                },
                level: 90,
                breach: Some(6),
                reson_level: Some(1),
                extra: BTreeMap::new(),
            },
            phantom_data: None,
            skill_list: Vec::new(),
            extra: BTreeMap::new(),
        };
        let projection = self.calculate_with_configuration(&detail, snapshot)?;
        Ok((role, projection))
    }

    /// 按角色评分模板为单件声骸计分（与 `ww<角色>面板` 完全共用底层计分公式）。
    pub fn score_single_echo(
        &self,
        role_id: u32,
        cost: u8,
        echo_id: u32,
        main_props: &[EchoProperty],
        sub_props: &[EchoProperty],
        template: &ScoringTemplate,
    ) -> Result<EchoScore> {
        let attribute = self
            .attributes
            .get(&role_id)
            .map(String::as_str)
            .unwrap_or("物理");
        score_echo_properties(0, echo_id, cost, main_props, sub_props, attribute, template)
    }
    fn calculate_internal(
        &self,
        detail: &CharacterDetail,
        policy: &ScoringPolicy,
        configuration: Option<&crate::scoring_config::ScoringConfigSnapshot>,
    ) -> Result<ScoreProjection> {
        let id = detail.role.role_id;
        let fallback_record = CharacterRecord {
            base: "default/calc.json".into(),
            conditions: Vec::new(),
        };
        let character = self.characters.get(&id).unwrap_or(&fallback_record);
        let attribute = self
            .attributes
            .get(&id)
            .context("角色没有已核对的属性档案")?;
        ensure!(
            ATTRIBUTES.get(detail.role.attribute_id as usize) == Some(&attribute.as_str()),
            "评分角色元素ID不一致"
        );
        if let Some(name) = &detail.role.attribute_name {
            ensure!(name == attribute, "评分角色元素名称不一致");
        }
        let mut notes = Vec::new();
        let active_configuration = configuration
            .and_then(|snapshot| snapshot.characters.get(&id))
            .filter(|config| config.enabled);
        let builtin_chain_sensitive = character
            .conditions
            .iter()
            .any(|c| matches!(c, ConditionRecord::Chain { .. }));
        let chain = validated_chain(
            detail,
            builtin_chain_sensitive && active_configuration.is_none(),
            &mut notes,
        )?;
        let mut equipped = Vec::new();
        let mut groups = BTreeMap::<String, usize>::new();
        let mut order = Vec::new();
        let mut echo_ids = BTreeSet::new();
        if let Some(data) = &detail.phantom_data {
            let slots = data.equip_phantom_list.as_deref().unwrap_or_default();
            ensure!(slots.len() <= 5, "评分声骸槽位超过五个");
            ensure!(
                data.cost > 0 || slots.iter().all(Option::is_none),
                "声骸总COST与装备列表不一致"
            );
            for (slot, echo) in slots.iter().enumerate() {
                let Some(echo) = echo else { continue };
                let eid = echo.phantom_prop.phantom_id;
                let static_groups = self
                    .echo_groups
                    .get(&eid)
                    .with_context(|| format!("声骸 {eid} 没有已核对的评分档案"))?;
                ensure!(
                    matches!(echo.cost, 1 | 3 | 4) && echo.cost == echo.phantom_prop.cost,
                    "声骸 {eid} 的评分COST无效或不一致"
                );
                ensure!(
                    (1..=5).contains(&echo.quality)
                        && echo.quality == echo.phantom_prop.quality
                        && echo.level <= 25,
                    "声骸 {eid} 的品质或等级无效"
                );
                ensure!(
                    if echo.fetter_detail.group_id == 0 {
                        self.known_sonatas.contains(&echo.fetter_detail.name)
                    } else {
                        static_groups.get(&echo.fetter_detail.group_id)
                            == Some(&echo.fetter_detail.name)
                    },
                    "声骸 {eid} 的合鸣ID与名称关系不一致"
                );
                ensure!(
                    echo.main_props
                        .as_deref()
                        .is_some_and(|props| props.len() == 2),
                    "声骸 {eid} 的评分需要明确的两项主词条"
                );
                ensure!(
                    echo.sub_props.as_deref().unwrap_or_default().len() <= 16,
                    "声骸 {eid} 的评分副词条数量超出支持范围"
                );
                let name = &echo.fetter_detail.name;
                if !groups.contains_key(name) {
                    order.push(name.clone());
                }
                *groups.entry(name.clone()).or_default() += 1;
                if !echo_ids.insert(eid)
                    && !notes
                        .iter()
                        .any(|s| s == "同类型声骸按实际装备槽数判断合鸣，沿用源计数规则")
                {
                    notes.push("同类型声骸按实际装备槽数判断合鸣，沿用源计数规则".into());
                }
                equipped.push((slot, echo));
            }
        }
        let matching = order
            .iter()
            .filter(|name| groups[*name] >= 2 && self.two_piece_sonatas.contains(*name))
            .collect::<Vec<_>>();
        let selected_sonata = matching.last().map(|name| (*name).clone());
        if matching.len() > 1 {
            notes.push(
                "存在多个二件合鸣组，按槽位首次出现顺序选择最后满足条件的组作为评分模板条件".into(),
            );
        }
        let template_id = match policy {
            ScoringPolicy::Character => character
                .conditions
                .iter()
                .find(|c| c.matches(chain, selected_sonata.as_deref()))
                .map(|c| c.template())
                .unwrap_or(&character.base),
            ScoringPolicy::Generic => {
                notes.push("已显式选择通用权重，非该角色专属适配".into());
                "default/calc.json"
            }
            ScoringPolicy::Template(template) => {
                ensure!(
                    self.templates.contains_key(template),
                    "指定评分模板不在已验证档案中"
                );
                notes.push("已显式指定公开评分模板，未按角色条件自动选择".into());
                template
            }
        };
        let mut template = self.templates.get(template_id).context("评分模板缺失")?;
        let mut selected_id = template_id.to_owned();
        let mut overridden = false;
        if let Some(snapshot) = configuration
            && let Some(config) = snapshot.characters.get(&id).filter(|c| c.enabled)
        {
            ensure!(config.character_id == id, "评分配置角色键不一致");
            for custom in config.profiles.values() {
                validate_template(custom)?;
            }
            let mut fields = BTreeSet::new();
            for rule in &config.conditions {
                rule.expression.validate()?;
                rule.expression.fields(&mut fields);
            }
            let context =
                self.configuration_context(detail, chain, selected_sonata.as_deref(), &fields)?;
            if let Some(choice) = config.select(&context)? {
                overridden = true;
                match choice {
                    crate::scoring_config::TemplateChoice::Builtin(key) => {
                        template = self
                            .templates
                            .get(key)
                            .context("全局评分选择的内置模板不存在")?;
                        selected_id = key.clone();
                    }
                    crate::scoring_config::TemplateChoice::Profile(key) => {
                        template = config
                            .profiles
                            .get(key)
                            .context("全局评分选择的模板不存在")?;
                        selected_id = format!("global/{id}/{key}");
                    }
                }
                notes.push(format!(
                    "全局评分覆盖 · 修订{} · 来源{} · 内容{}",
                    snapshot.revision, config.source.source_revision, config.source.source_sha256
                ));
                notes.push(format!(
                    "条件规则：{}；百分比按字段单位比较，缺字段不当作零，未命中才回退内置条件",
                    crate::scoring_config::SCORING_CONFIGURATION_VERSION
                ));
            }
        }
        if active_configuration.is_some() && !overridden && builtin_chain_sensitive {
            // Falling through to the builtin chain-sensitive selector still
            // requires its original complete proof. A standalone custom profile
            // never needs an unrelated builtin chain condition to be decided.
            validated_chain(detail, true, &mut Vec::new())?;
        }
        let mut echoes = Vec::new();
        let mut total = 0.0;
        for (slot, echo) in equipped {
            let score = score_echo(slot, echo, attribute, template)?;
            total = checked(total + score.normalized_score)?;
            echoes.push(score);
        }
        // Python's round(total, 2) is decimal formatting of the binary64 sum;
        // formatting preserves ties-to-even and avoids multiplying by 100 first.
        let total_score = format!("{total:.2}")
            .parse::<f64>()
            .context("评分总分精度转换失败")?;
        let total_grade = template.grade_total(total_score)?;
        notes.push("评分只使用声骸原始词条；每件按50分对齐，总评级固定以250分为基准，不按装备件数缩放、不封顶".into());
        Ok(ScoreProjection {
            template_id: selected_id,
            template_name: template.name.clone(),
            pack_version: self.version().into(),
            catalog_version: self.catalog_version.clone(),
            rules_version: SCORING_RULES_VERSION.into(),
            chain,
            selected_sonata,
            echoes,
            total_score,
            total_grade,
            template: template.clone(),
            explanations: notes,
        })
    }

    fn configuration_context(
        &self,
        detail: &CharacterDetail,
        chain: u8,
        sonata: Option<&str>,
        fields: &BTreeSet<crate::scoring_config::ConditionField>,
    ) -> Result<crate::scoring_config::ScoringConditionContext> {
        use crate::scoring_config::{ConditionField as F, ContextValue as V};
        let mut context = BTreeMap::new();
        if detail.role.chain_unlock_num.is_some() || detail.chain_list.len() == 6 {
            context.insert(F::Chain, V::Number(f64::from(chain)));
        }
        if let Some(sonata) = sonata {
            context.insert(F::Sonata, V::Text(sonata.into()));
        }
        let slots = detail
            .phantom_data
            .as_ref()
            .and_then(|data| data.equip_phantom_list.as_deref());
        let first = slots
            .and_then(|slots| slots.first())
            .and_then(Option::as_ref);
        if let Some(first) = first {
            context.insert(
                F::FirstEcho,
                V::Number(f64::from(first.phantom_prop.phantom_id)),
            );
        }
        if fields
            .iter()
            .all(|field| matches!(field, F::Chain | F::Sonata | F::FirstEcho))
        {
            return Ok(context);
        }
        let Some(slots) = slots else {
            return Ok(context);
        };
        // None is not an explicit empty property list. Never turn partial
        // equipment responses into a complete zero aggregate.
        if slots
            .iter()
            .flatten()
            .any(|echo| echo.main_props.is_none() || echo.sub_props.is_none())
        {
            return Ok(context);
        }
        let mut values = BTreeMap::<F, f64>::new();
        let mut groups = BTreeMap::<String, usize>::new();
        let mut order = Vec::new();
        for echo in slots.iter().flatten() {
            let name = &echo.fetter_detail.name;
            if !groups.contains_key(name) {
                order.push(name.clone());
            }
            *groups.entry(name.clone()).or_default() += 1;
            for prop in echo
                .main_props
                .iter()
                .flatten()
                .chain(echo.sub_props.iter().flatten())
            {
                let (unit, value) = property_value(prop)?;
                if let Some(field) =
                    F::property(&prop.attribute_name, unit == PropertyUnit::PercentagePoints)
                {
                    context_add(
                        &mut values,
                        field,
                        value,
                        unit == PropertyUnit::PercentagePoints,
                    )?;
                }
            }
        }
        // Source prepare_phantom applies every qualifying two-piece set in
        // first-slot occurrence order; ph names only the last qualifying set.
        for name in &order {
            if groups[name] >= 2
                && let Some((field, points)) = self.context_sonatas.get(name)
            {
                context_add(&mut values, field.clone(), *points, true)?;
            }
        }
        let character = self.context_characters.get(&detail.role.role_id);
        let base = if detail.role.level == detail.level
            && let Some(stage) = detail.role.breach
        {
            character.and_then(|record| record.bases.get(&(stage, detail.role.level)))
        } else {
            None
        };
        let weapon = &detail.weapon_data;
        let weapon_base = self
            .context_weapons
            .get(&weapon.weapon.weapon_id)
            .and_then(|record| {
                let role = character?;
                if record.weapon_type != role.weapon_type
                    || weapon.weapon.weapon_type != role.weapon_type
                    || detail.role.weapon_type_id != role.weapon_type
                {
                    return None;
                }
                record.bases.get(&(weapon.breach?, weapon.level)).copied()
            });
        for (points, ratio, flat, total, base) in [
            (
                F::LifePoints,
                F::LifeRatio,
                F::LifeFlat,
                F::Life,
                base.map(|value| value[0]),
            ),
            (
                F::AttackPoints,
                F::AttackRatio,
                F::AttackFlat,
                F::Attack,
                base.zip(weapon_base)
                    .map(|(value, weapon)| value[1] + weapon),
            ),
            (
                F::DefensePoints,
                F::DefenseRatio,
                F::DefenseFlat,
                F::Defense,
                base.map(|value| value[2]),
            ),
        ] {
            // Keep the original percent_to_float operation order: points*0.01.
            let factor = checked(values.get(&points).copied().unwrap_or(0.0) * 0.01)?;
            let fixed = values.get(&flat).copied().unwrap_or(0.0);
            context.insert(ratio, V::Number(factor));
            context.insert(flat, V::Number(fixed));
            if let Some(base) = base {
                context.insert(
                    total,
                    V::Number(checked((base * factor).trunc() + fixed.trunc())?),
                );
            }
        }
        // Source enhance_summation_phantom_value applies first-echo points
        // after its echo-only increments and ratios. Reuse the single public
        // source rule table; no weapon, skill unlock or final-total dependency.
        if let Some(first) = first {
            for (stat, points) in
                super::combat::first_effects(first.phantom_prop.phantom_id, detail.role.role_id)
            {
                if let Some(field) = F::property(&stat.name(), true) {
                    context_add(&mut values, field, points, true)?;
                }
            }
        }
        for (field, value) in values {
            if !matches!(field, F::LifeFlat | F::AttackFlat | F::DefenseFlat) {
                context.insert(field, V::Number(value));
            }
        }
        Ok(context)
    }
}

fn context_add(
    values: &mut BTreeMap<crate::scoring_config::ConditionField, f64>,
    field: crate::scoring_config::ConditionField,
    value: f64,
    percent: bool,
) -> Result<()> {
    let old = values.get(&field).copied();
    let sum = old.unwrap_or(0.0) + value;
    let sum = if old.is_some() && percent {
        format!("{sum:.1}").parse::<f64>()?
    } else {
        sum
    };
    values.insert(field, checked(sum)?);
    Ok(())
}

fn json_u32(value: &Value) -> Result<u32> {
    value
        .as_u64()
        .and_then(|number| u32::try_from(number).ok())
        .context("评分条件静态索引无效")
}
fn context_bases<T>(
    data: &Value,
    read: impl Fn(&Value) -> Result<T>,
) -> Result<BTreeMap<(u32, u32), T>> {
    let mut output = BTreeMap::new();
    for (stage, levels) in data.as_object().context("评分条件基础属性表缺失")? {
        let stage = stage.parse::<u32>()?;
        ensure!(stage <= 6, "评分条件突破索引越界");
        for (level, value) in levels.as_object().context("评分条件等级属性表缺失")? {
            let level = level.parse::<u32>()?;
            ensure!(
                (1..=90).contains(&level) && output.insert((stage, level), read(value)?).is_none(),
                "评分条件等级索引无效或重复"
            );
        }
    }
    Ok(output)
}
fn checked(value: f64) -> Result<f64> {
    ensure!(
        value.is_finite() && (0.0..=MAX_NUMBER).contains(&value),
        "评分数值非有限、为负或超出支持范围"
    );
    Ok(value)
}
fn bounded_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 512 && !name.chars().any(char::is_control)
}
fn valid_template_path(path: &str) -> Result<()> {
    let parts = path.split('/').collect::<Vec<_>>();
    ensure!(
        parts.len() == 2
            && parts
                .iter()
                .all(|p| bounded_name(p) && *p != "." && *p != ".." && !p.contains('\\'))
            && parts[1].starts_with("calc")
            && parts[1].ends_with(".json")
            && !parts[1].contains("user"),
        "评分模板相对路径无效"
    );
    Ok(())
}
fn known_key(key: &str) -> bool {
    matches!(
        key,
        "生命"
            | "生命%"
            | "攻击"
            | "攻击%"
            | "防御"
            | "防御%"
            | "暴击"
            | "暴击伤害"
            | "共鸣效率"
            | "偏谐值累积效率"
            | "治疗效果加成"
            | "属性伤害加成"
            | "技能伤害加成"
            | "普攻伤害加成"
            | "重击伤害加成"
            | "共鸣技能伤害加成"
            | "共鸣解放伤害加成"
            | "声骸技能伤害加成"
    ) || ATTRIBUTES.iter().any(|a| key == format!("{a}伤害加成"))
}
fn validate_keys(keys: &[String]) -> Result<()> {
    ensure!(
        keys.len() <= 32
            && keys.iter().all(|key| known_key(key))
            && keys.iter().collect::<BTreeSet<_>>().len() == keys.len(),
        "评分属性列表含未知或重复字段"
    );
    Ok(())
}
fn validate_weights(weights: &BTreeMap<String, f64>) -> Result<()> {
    ensure!(
        weights.len() <= 32 && weights.keys().all(|key| known_key(key)),
        "评分权重含未知字段"
    );
    for weight in weights.values() {
        checked(*weight)?;
    }
    Ok(())
}
fn validate_thresholds(thresholds: &[f64]) -> Result<()> {
    ensure!(
        thresholds.len() == 6
            && thresholds[0] == 0.0
            && thresholds.windows(2).all(|v| v[0] <= v[1]),
        "评分评级阈值结构无效"
    );
    for value in thresholds {
        checked(*value)?;
    }
    Ok(())
}
pub fn validate_template(template: &ScoringTemplate) -> Result<()> {
    ensure!(bounded_name(&template.name), "评分模板名称无效");
    ensure!(
        template
            .main_props
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>()
            == BTreeSet::from(["1", "3", "4"]),
        "评分主词条COST枚举不完整"
    );
    for weights in template.main_props.values() {
        validate_weights(weights)?;
    }
    validate_weights(&template.sub_props)?;
    ensure!(
        template.skill_weight.len() == 4
            && template.score_max.len() == 3
            && template.props_grade.len() == 3,
        "评分技能、成本上限或评级结构无效"
    );
    for value in &template.skill_weight {
        checked(*value)?;
    }
    for value in &template.score_max {
        ensure!(checked(*value)? > 0.0, "评分成本上限必须大于零");
    }
    for thresholds in &template.props_grade {
        validate_thresholds(thresholds)?;
    }
    validate_thresholds(&template.total_grade)?;
    ensure!(
        template
            .max_main_props
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>()
            == BTreeSet::from(["1.1", "3.1", "4.1"]),
        "评分最大主词条元数据不完整"
    );
    for keys in template.max_main_props.values() {
        ensure!(keys.len() == 2, "评分最大主词条元数据数量无效");
        validate_keys(keys)?;
    }
    for keys in [
        &template.max_sub_props,
        &template.grade.valid_s,
        &template.grade.valid_a,
        &template.grade.valid_b,
    ] {
        validate_keys(keys)?;
    }
    Ok(())
}
fn validated_chain(
    detail: &CharacterDetail,
    sensitive: bool,
    notes: &mut Vec<String>,
) -> Result<u8> {
    ensure!(detail.chain_list.len() <= 6, "评分共鸣链数量越界");
    let mut orders = BTreeSet::new();
    for chain in &detail.chain_list {
        ensure!(
            (1..=6).contains(&chain.order) && orders.insert(chain.order),
            "评分共鸣链顺序无效或重复"
        );
    }
    // normalize preserves a trusted roster count in role.chain_unlock_num. A
    // partial chain list cannot overrule that explicit count or prove it absent.
    let count = if let Some(declared) = detail.role.chain_unlock_num {
        ensure!(
            declared <= 6
                && detail
                    .chain_list
                    .iter()
                    .all(|chain| chain.unlocked == (chain.order <= declared)),
            "评分角色摘要与明细共鸣链状态不一致"
        );
        if detail.chain_list.len() != 6 {
            notes.push(
                "共鸣链按已确认角色摘要的数量选择权重；已返回节点逐项核对，缺项不按低链处理".into(),
            );
        }
        declared as u8
    } else {
        let count = detail
            .chain_list
            .iter()
            .filter(|chain| chain.unlocked)
            .count() as u8;
        ensure!(
            detail
                .chain_list
                .iter()
                .all(|chain| chain.unlocked == (chain.order <= u32::from(count))),
            "评分共鸣链解锁状态不连续"
        );
        count
    };
    if detail.role.chain_unlock_num.is_none() && detail.chain_list.len() != 6 {
        ensure!(!sensitive, "角色评分条件需要完整或明确确认的共鸣链信息");
        notes.push("共鸣链信息未完整返回；本角色评分模板没有链条件，未用缺项推定高链".into());
    }
    Ok(count)
}
fn property_value(prop: &EchoProperty) -> Result<(PropertyUnit, f64)> {
    ensure!(
        prop.attribute_name.len() <= 64
            && known_key(&prop.attribute_name)
            && !matches!(prop.attribute_name.as_str(), "生命%" | "攻击%" | "防御%"),
        "评分词条字段未知或不规范"
    );
    let text = &prop.attribute_value;
    ensure!(!text.is_empty() && text.len() <= 64, "评分词条数值长度无效");
    let percent = text.ends_with('%');
    let number = if percent {
        &text[..text.len() - 1]
    } else {
        text
    };
    ensure!(
        !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            && number.bytes().filter(|b| *b == b'.').count() <= 1,
        "评分词条数值格式无效"
    );
    let value = checked(number.parse::<f64>().context("评分词条数值格式无效")?)?;
    if percent {
        Ok((PropertyUnit::PercentagePoints, value))
    } else {
        ensure!(
            matches!(prop.attribute_name.as_str(), "生命" | "攻击" | "防御"),
            "评分词条单位与属性不一致"
        );
        Ok((PropertyUnit::Flat, value))
    }
}
fn cost_index(cost: u8) -> Result<usize> {
    Ok(match cost {
        1 => 0,
        3 => 1,
        4 => 2,
        _ => bail!("评分COST枚举无效"),
    })
}
/// 按两位小数向下截断，附带极小浮点误差容限避免满值求和顺序差异导致丢 1 ULP 掉成 49.99。
fn normalized(raw: f64, maximum: f64) -> Result<f64> {
    checked(((raw / maximum) * 50.0 * 100.0 + 1e-9).floor() / 100.0)
}
fn grade(ratio: f64, thresholds: &[f64]) -> ScoreGrade {
    // 严格按理论满分判定 ACE（总分 ≥ 250.0 或单件声骸达理论满分），附带极小浮点容限避免 1 ULP 误差掉级
    if ratio + 1e-11 >= 1.0 {
        return ScoreGrade::ACE;
    }
    let mut index = 0;
    for (i, threshold) in thresholds.iter().enumerate() {
        if ratio >= *threshold {
            index = i;
        }
    }
    [
        ScoreGrade::C,
        ScoreGrade::B,
        ScoreGrade::A,
        ScoreGrade::S,
        ScoreGrade::SS,
        ScoreGrade::SSS,
    ][index]
}
fn score_echo(
    slot: usize,
    echo: &EquippedEcho,
    attribute: &str,
    template: &ScoringTemplate,
) -> Result<EchoScore> {
    let cost = u8::try_from(echo.cost).context("评分COST枚举无效")?;
    score_echo_properties(
        slot,
        echo.phantom_prop.phantom_id,
        cost,
        echo.main_props.as_deref().unwrap_or_default(),
        echo.sub_props.as_deref().unwrap_or_default(),
        attribute,
        template,
    )
}

fn score_echo_properties(
    slot: usize,
    echo_id: u32,
    cost: u8,
    main_props: &[EchoProperty],
    sub_props: &[EchoProperty],
    attribute: &str,
    template: &ScoringTemplate,
) -> Result<EchoScore> {
    let ci = cost_index(cost)?;
    let maximum = template.score_max[ci];
    let mut entries = Vec::new();
    let mut raw_score = 0.0;
    for (source, props) in [
        (PropertySource::Main, main_props),
        (PropertySource::Sub, sub_props),
    ] {
        let weights = if source == PropertySource::Main {
            &template.main_props[&cost.to_string()]
        } else {
            &template.sub_props
        };
        for (index, prop) in props.iter().enumerate() {
            let (unit, value) =
                property_value(prop).with_context(|| format!("声骸 {echo_id} 的评分词条无效"))?;
            let (key, factor) = score_key(
                &prop.attribute_name,
                unit,
                attribute,
                &template.skill_weight,
            );
            let weight = weights.get(&key).copied().unwrap_or_default();
            // Preserve w * skill_weight * value; reassociation changes floor2.
            let raw = checked(weight * factor * value)?;
            raw_score = checked(raw_score + raw)?;
            entries.push(EntryScore {
                source,
                index,
                combined_index: if source == PropertySource::Main {
                    index
                } else {
                    index + 2
                },
                attribute_name: prop.attribute_name.clone(),
                original_value: prop.attribute_value.clone(),
                unit,
                value,
                score_key: key,
                weight,
                skill_factor: factor,
                raw_score: raw,
                normalized_score: normalized(raw, maximum)?,
                grade_hint: if source == PropertySource::Sub {
                    grade_hint(&prop.attribute_name, unit, value, weight, &template.grade)
                } else {
                    GradeHint::default()
                },
            });
        }
    }
    Ok(EchoScore {
        slot,
        echo_id,
        cost,
        raw_score,
        normalized_score: normalized(raw_score, maximum)?,
        grade: grade(raw_score / maximum, &template.props_grade[ci]),
        entries,
    })
}
fn score_key(name: &str, unit: PropertyUnit, attribute: &str, skills: &[f64]) -> (String, f64) {
    if matches!(name, "生命" | "攻击" | "防御") && unit == PropertyUnit::PercentagePoints {
        return (format!("{name}%"), 1.0);
    }
    if let Some(index) = [
        "普攻伤害加成",
        "重击伤害加成",
        "共鸣技能伤害加成",
        "共鸣解放伤害加成",
    ]
    .iter()
    .position(|key| *key == name)
    {
        return ("技能伤害加成".into(), skills[index]);
    }
    if name == format!("{attribute}伤害加成") {
        return ("属性伤害加成".into(), 1.0);
    }
    // An off-element property falls through to its complete key in the source.
    // The current 68 templates have no such key, but the semantics remain exact.
    (name.into(), 1.0)
}
fn grade_hint(
    name: &str,
    unit: PropertyUnit,
    value: f64,
    weight: f64,
    metadata: &GradeMetadata,
) -> GradeHint {
    // 权重为 0 的无效词条不标等级也不标满值高亮，避免误导。
    if weight <= 0.0 {
        return GradeHint::default();
    }
    let mut hint = GradeHint::default();
    let unit_key = if matches!(name, "生命" | "攻击" | "防御")
        && unit == PropertyUnit::PercentagePoints
    {
        format!("{name}%")
    } else {
        name.to_owned()
    };
    let explicit_percent_declared = metadata
        .valid_s
        .iter()
        .chain(&metadata.valid_a)
        .chain(&metadata.valid_b)
        .any(|k| k == &format!("{name}%"));

    // 按 S -> A -> B 顺序覆盖，保持与原有模板优先级一致。
    for (keys, grade) in [
        (&metadata.valid_s, PropertyGrade::S),
        (&metadata.valid_a, PropertyGrade::A),
        (&metadata.valid_b, PropertyGrade::B),
    ] {
        if keys.iter().any(|key| key == &unit_key || key == name) {
            hint.grade = Some(grade);
        }
    }
    // 修复旧版小生命/小攻击/小防御误判为 S 的问题：
    // 仅靠未区分单位的裸名命中 S 的小词条（固定值）降档为次级有效词条 B，百分比词条仍保留 S。
    if unit == PropertyUnit::Flat
        && matches!(name, "生命" | "攻击" | "防御")
        && !explicit_percent_declared
        && hint.grade == Some(PropertyGrade::S)
    {
        hint.grade = Some(PropertyGrade::B);
    }
    if hint.grade.is_some() {
        hint.maximum_roll = match unit {
            PropertyUnit::Flat => maximum_roll(name).is_some_and(|maximum| maximum == value),
            PropertyUnit::PercentagePoints => maximum_roll(&unit_key)
                .or_else(|| maximum_roll(name))
                .is_some_and(|maximum| maximum == value),
        };
    }
    hint
}
// Public calc_score_script.py phantom_sub_value maxima at the rules revision.
// These are color hints, not validation limits or fabricated server rolls.
fn maximum_roll(name: &str) -> Option<f64> {
    match name {
        "攻击" => Some(60.0),
        "生命" => Some(580.0),
        "防御" => Some(70.0),
        "攻击%"
        | "生命%"
        | "普攻伤害加成"
        | "重击伤害加成"
        | "共鸣技能伤害加成"
        | "共鸣解放伤害加成"
        | "技能伤害加成" => Some(11.6),
        "防御%" => Some(14.7),
        "暴击" => Some(10.5),
        "暴击伤害" => Some(21.0),
        "共鸣效率" => Some(12.4),
        _ => None,
    }
}

/// 从 `data/wuwann/scoring/` 加载外部权重覆盖文件（支持整体 `scoring.json`、
/// `<角色名>/calc*.json` 目录结构以及 `roles/<role_id>.json` 单角色覆盖），返回生效覆盖路径列表。
fn apply_scoring_overrides(
    scoring_dir: &Path,
    catalog: &Catalog,
    pack: &mut Pack,
    hasher: &mut Sha256,
) -> Result<Vec<String>> {
    let mut applied = Vec::new();
    let pack_file = scoring_dir.join("scoring.json");
    if pack_file.is_file() {
        let bytes = std::fs::read(&pack_file)
            .with_context(|| format!("读取外部评分包失败: {}", pack_file.display()))?;
        ensure!(bytes.len() <= 4 * 1024 * 1024, "外部评分包体积超限");
        let overlay: Pack = serde_json::from_value(strict_json(&bytes)?)
            .with_context(|| format!("解析外部评分包失败: {}", pack_file.display()))?;
        hasher.update(&bytes);
        pack.templates.extend(overlay.templates);
        pack.characters.extend(overlay.characters);
        applied.push("scoring/scoring.json".to_owned());
    }

    let roles_dir = scoring_dir.join("roles");
    if roles_dir.is_dir() {
        let mut entries: Vec<_> = std::fs::read_dir(&roles_dir)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
            .collect();
        entries.sort();
        for path in entries {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(role_id) = stem.parse::<u32>() else {
                continue;
            };
            let bytes = std::fs::read(&path)
                .with_context(|| format!("读取角色评分覆盖失败: {}", path.display()))?;
            let ov: RoleOverrideFile = serde_json::from_value(strict_json(&bytes)?)
                .with_context(|| format!("解析角色评分覆盖失败: {}", path.display()))?;
            hasher.update(&bytes);
            applied.push(format!("scoring/roles/{stem}.json"));

            let catalog_name = catalog
                .entry_for(CatalogKind::Character, role_id)
                .map(|e| e.name.clone());
            let role_name = ov
                .name
                .or(catalog_name)
                .unwrap_or_else(|| format!("role_{role_id}"));
            let directory = ov.directory.unwrap_or_else(|| role_name.clone());
            let base = ov.base.unwrap_or_else(|| format!("{directory}/calc.json"));

            if let Some(tpl) = ov.template {
                pack.templates.insert(base.clone(), tpl);
            }
            for (k, v) in ov.templates {
                pack.templates.insert(k, v);
            }
            pack.characters.insert(
                role_id.to_string(),
                CharacterRecord {
                    base,
                    conditions: ov.conditions,
                },
            );
        }
    }

    // 同时支持社区习惯的 `<角色名>/calc*.json` 目录直放方式
    let mut subdirs: Vec<_> = std::fs::read_dir(scoring_dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.file_name().is_some_and(|n| n != "roles"))
        .collect();
    subdirs.sort();
    for dir in subdirs {
        let Some(dir_name) = dir.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let mut files: Vec<_> = std::fs::read_dir(&dir)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
            .collect();
        files.sort();
        for file in files {
            let Some(fname) = file.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if !fname.starts_with("calc") {
                continue;
            }
            let bytes = std::fs::read(&file)?;
            let tpl: ScoringTemplate = serde_json::from_value(strict_json(&bytes)?)
                .with_context(|| format!("解析目录评分模板失败: {}", file.display()))?;
            hasher.update(&bytes);
            let key = format!("{dir_name}/{fname}");
            applied.push(format!("scoring/{key}"));
            pack.templates.insert(key.clone(), tpl);
            if fname == "calc.json" {
                for (cid, entry) in catalog.iter_entries(CatalogKind::Character) {
                    if entry.name == dir_name {
                        pack.characters
                            .entry(cid.to_string())
                            .or_insert_with(|| CharacterRecord {
                                base: key.clone(),
                                conditions: Vec::new(),
                            });
                    }
                }
            }
        }
    }
    Ok(applied)
}

fn strict_json(bytes: &[u8]) -> Result<Value> {
    serde_json::from_slice::<UniqueJson>(bytes)
        .map(|v| v.0)
        .context("评分JSON无效或存在重复键")
}
struct UniqueJson(Value);
impl<'de> Deserialize<'de> for UniqueJson {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        struct UniqueVisitor;
        impl<'de> Visitor<'de> for UniqueVisitor {
            type Value = UniqueJson;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON without duplicate object keys")
            }
            fn visit_bool<E>(self, v: bool) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(v.into()))
            }
            fn visit_i64<E>(self, v: i64) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(v.into()))
            }
            fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<Self::Value, E> {
                serde_json::Number::from_f64(v)
                    .map(|n| UniqueJson(n.into()))
                    .ok_or_else(|| E::custom("非有限JSON数值"))
            }
            fn visit_str<E>(self, v: &str) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(v.into()))
            }
            fn visit_string<E>(self, v: String) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(v.into()))
            }
            fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(Value::Null))
            }
            fn visit_none<E>(self) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut values = Vec::new();
                while let Some(v) = seq.next_element::<UniqueJson>()? {
                    values.push(v.0);
                }
                Ok(UniqueJson(values.into()))
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut values = serde_json::Map::new();
                while let Some((key, v)) = map.next_entry::<String, UniqueJson>()? {
                    if values.insert(key, v.0).is_some() {
                        return Err(serde::de::Error::custom("重复JSON键"));
                    }
                }
                Ok(UniqueJson(Value::Object(values)))
            }
        }
        deserializer.deserialize_any(UniqueVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn synthetic_detail(chain: Option<u32>) -> CharacterDetail {
        let mut role = json!({"roleId":1311,"level":90,"roleName":"心","starLevel":5,
            "attributeId":3,"weaponTypeId":5});
        role["chainUnlockNum"] = json!(chain);
        serde_json::from_value(json!({"role":role,"level":90,
            "chainList":[{"order":1,"unlocked":true}],"skillList":[],
            "weaponData":{"weapon":{"weaponId":1,"weaponName":"评分不使用武器",
                "weaponType":2,"weaponStarLevel":1},"level":0},"phantomData":null}))
        .unwrap()
    }

    #[test]
    fn original_raw_sum_floor_differs_from_sum_of_displayed_entries() {
        // calculate.py source counterexample, generic C4 score_max=75.509.
        let raw = [12.6, 12.6, 3.0];
        let entries = raw
            .into_iter()
            .map(|v| normalized(v, 75.509).unwrap())
            .sum::<f64>();
        assert_eq!(format!("{entries:.2}"), "18.66");
        assert_eq!(normalized(raw.into_iter().sum(), 75.509).unwrap(), 18.67);
    }

    #[test]
    fn colors_preserve_b_override_and_distinguish_flat_from_percent_rolls() {
        let metadata = GradeMetadata {
            valid_s: vec!["暴击".into()],
            valid_a: vec!["暴击".into()],
            valid_b: vec!["暴击".into()],
        };
        assert_eq!(
            grade_hint("暴击", PropertyUnit::PercentagePoints, 10.5, 2.0, &metadata),
            GradeHint {
                grade: Some(PropertyGrade::B),
                maximum_roll: true
            }
        );
        assert_eq!(
            grade_hint("暴击", PropertyUnit::PercentagePoints, 6.3, 2.0, &metadata),
            GradeHint {
                grade: Some(PropertyGrade::B),
                maximum_roll: false
            }
        );
        // 零权重或未命中有效列表均不高亮
        assert_eq!(
            grade_hint("攻击", PropertyUnit::Flat, 60.0, 0.0, &metadata),
            GradeHint::default()
        );
        // 生命百分比为 S，而小生命固定值降档为 B，且满值按各自单位独立判定
        let hp_meta = GradeMetadata {
            valid_s: vec!["生命".into()],
            valid_a: Vec::new(),
            valid_b: Vec::new(),
        };
        assert_eq!(
            grade_hint("生命", PropertyUnit::PercentagePoints, 9.4, 1.49, &hp_meta),
            GradeHint {
                grade: Some(PropertyGrade::S),
                maximum_roll: false
            }
        );
        assert_eq!(
            grade_hint("生命", PropertyUnit::PercentagePoints, 11.6, 1.49, &hp_meta),
            GradeHint {
                grade: Some(PropertyGrade::S),
                maximum_roll: true
            }
        );
        assert_eq!(
            grade_hint("生命", PropertyUnit::Flat, 430.0, 0.01, &hp_meta),
            GradeHint {
                grade: Some(PropertyGrade::B),
                maximum_roll: false
            }
        );
        assert_eq!(
            grade_hint("生命", PropertyUnit::Flat, 580.0, 0.01, &hp_meta),
            GradeHint {
                grade: Some(PropertyGrade::B),
                maximum_roll: true
            }
        );
    }

    #[test]
    fn hot_reload_scoring_override_applies_without_sha_lock() {
        let catalog = Catalog::bundled().unwrap();
        let base = ScoringArchive::bundled(&catalog).unwrap();
        let mut custom_tpl = base.templates()["default/calc.json"].clone();
        custom_tpl.name = "热更新测试权重".into();

        let tmp = std::env::temp_dir().join(format!("wuwann_scoring_hot_{}", std::process::id()));
        let role_dir = tmp.join("scoring").join("roles");
        std::fs::create_dir_all(&role_dir).unwrap();
        let payload = serde_json::json!({
            "name": "散华",
            "template": custom_tpl,
        });
        std::fs::write(
            role_dir.join("1102.json"),
            serde_json::to_vec_pretty(&payload).unwrap(),
        )
        .unwrap();

        let loaded = ScoringArchive::load_with_dir(&catalog, Some(&tmp)).unwrap();
        assert_eq!(loaded.templates()["散华/calc.json"].name, "热更新测试权重");
        assert_ne!(loaded.version(), base.version());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn source_skill_branches_shadow_specific_weights_and_off_element_falls_through() {
        assert_eq!(
            score_key(
                "普攻伤害加成",
                PropertyUnit::PercentagePoints,
                "冷凝",
                &[0.3, 0.2, 0.1, 0.4]
            ),
            ("技能伤害加成".into(), 0.3)
        );
        assert_eq!(
            score_key(
                "冷凝伤害加成",
                PropertyUnit::PercentagePoints,
                "冷凝",
                &[0.0; 4]
            ),
            ("属性伤害加成".into(), 1.0)
        );
        assert_eq!(
            score_key(
                "热熔伤害加成",
                PropertyUnit::PercentagePoints,
                "冷凝",
                &[0.0; 4]
            ),
            ("热熔伤害加成".into(), 1.0)
        );
        assert_eq!(
            score_key("攻击", PropertyUnit::PercentagePoints, "冷凝", &[0.0; 4]),
            ("攻击%".into(), 1.0)
        );
        assert_eq!(
            score_key("攻击", PropertyUnit::Flat, "冷凝", &[0.0; 4]),
            ("攻击".into(), 1.0)
        );
    }

    #[test]
    fn confirmed_high_chain_is_not_overruled_by_missing_nodes() {
        let archive = ScoringArchive::bundled(&Catalog::bundled().unwrap()).unwrap();
        let mut detail = synthetic_detail(Some(6));
        let result = archive.calculate(&detail).unwrap();
        assert_eq!(result.chain, 6);
        assert_eq!(result.template_id, "心/calc-6链.json");
        assert!(
            result
                .notes()
                .iter()
                .any(|note| note.contains("确认") && note.contains("缺项"))
        );
        // Missing scalar + one returned node cannot prove that only one unlocked.
        detail.role.chain_unlock_num = None;
        assert!(archive.calculate(&detail).is_err());
        detail.role.chain_unlock_num = Some(6);
        detail.chain_list[0].unlocked = false;
        assert!(archive.calculate(&detail).is_err());
    }

    #[test]
    fn malformed_static_and_input_numbers_reject_instead_of_becoming_zero() {
        assert!(strict_json(br#"{"grade":{"valid_s":[],"valid_s":[]}}"#).is_err());
        assert!(normalized(1.0, 0.0).is_err());
        for (name, value) in [
            ("暴击", "12"),
            ("攻击", "NaN%"),
            ("攻击", "-1%"),
            ("攻击", "1e3%"),
            ("攻击", "1%%"),
            ("未知词条", "0%"),
            ("攻击%", "11.6%"),
        ] {
            let prop = EchoProperty {
                attribute_name: name.into(),
                attribute_value: value.into(),
                extra: BTreeMap::new(),
            };
            let error = property_value(&prop).unwrap_err().to_string();
            assert!(!error.contains(value));
        }
        for value in ["30", "30.0", "12.5"] {
            let prop = EchoProperty {
                attribute_name: "攻击".into(),
                attribute_value: value.into(),
                extra: BTreeMap::new(),
            };
            assert_eq!(
                property_value(&prop).unwrap(),
                (PropertyUnit::Flat, value.parse::<f64>().unwrap())
            );
        }
        let mut template = ScoringArchive::bundled(&Catalog::bundled().unwrap())
            .unwrap()
            .templates()["default/calc.json"]
            .clone();
        template.score_max[0] = 0.0;
        assert!(validate_template(&template).is_err());
        template.score_max[0] = 50.0;
        template.skill_weight[0] = f64::NAN;
        assert!(validate_template(&template).is_err());
    }

    #[test]
    fn total_grade_uses_strict_theoretical_full_score_for_ace() {
        let archive = ScoringArchive::bundled(&Catalog::bundled().unwrap()).unwrap();
        let template = &archive.templates()["default/calc.json"];
        for (score, expected) in [
            (0.0, ScoreGrade::C),
            (119.99, ScoreGrade::C),
            (120.0, ScoreGrade::B),
            (149.99, ScoreGrade::B),
            (150.0, ScoreGrade::A),
            (174.99, ScoreGrade::A),
            (175.0, ScoreGrade::S),
            (194.99, ScoreGrade::S),
            (195.0, ScoreGrade::SS),
            (209.99, ScoreGrade::SS),
            (210.0, ScoreGrade::SSS),
            (249.99, ScoreGrade::SSS),
            (250.0, ScoreGrade::ACE),
            (255.0, ScoreGrade::ACE),
        ] {
            assert_eq!(
                template.grade_total(score).unwrap(),
                expected,
                "score={score}"
            );
        }
    }
}
