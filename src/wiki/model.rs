//! Immutable, validated projections of the versioned public game catalog.
//! These models contain no account, player roster, credential, or HTTP state.
use std::{
    collections::BTreeMap,
    sync::{Arc, RwLock},
};

use anyhow::{Context, Result, ensure};
use nuono_plugin::PluginTaskScope;
use serde::Deserialize;

use crate::{
    catalog::{Catalog, CatalogKind},
    render::{ReportBlock, ReportDocument},
    utils::hot_data::CatalogHandle,
};

const MAIN_SKILLS: [(&str, u8, &[u8]); 7] = [
    ("常态攻击", 1, &[12, 13]),
    ("共鸣技能", 2, &[10, 14]),
    ("共鸣回路", 7, &[4, 5]),
    ("共鸣解放", 3, &[11, 15]),
    ("变奏技能", 6, &[9, 16]),
    ("谐度破坏", 17, &[]),
    ("延奏技能", 8, &[]),
];

#[derive(Clone)]
pub struct WikiArchive {
    version: String,
    skills: BTreeMap<u32, Arc<ReportDocument>>,
    chains: BTreeMap<u32, Arc<ReportDocument>>,
    weapons: BTreeMap<u32, Arc<ReportDocument>>,
    echoes: BTreeMap<u32, Arc<ReportDocument>>,
    sonatas: BTreeMap<u32, Arc<ReportDocument>>,
    weapon_rows: BTreeMap<u32, WeaponRow>,
    echo_rows: BTreeMap<u32, EchoRow>,
}

/// 图鉴投影缓存句柄：当静态目录版本经热重载变化时自动重建，未变化时零开销复用。
pub struct WikiArchiveHandle {
    catalog: CatalogHandle,
    tasks: Arc<PluginTaskScope>,
    archive: Arc<RwLock<Option<Arc<WikiArchive>>>>,
    initialization: Arc<tokio::sync::Mutex<()>>,
}

impl WikiArchiveHandle {
    pub fn new(catalog: impl Into<CatalogHandle>, tasks: Arc<PluginTaskScope>) -> Arc<Self> {
        Arc::new(Self {
            catalog: catalog.into(),
            tasks,
            archive: Arc::new(RwLock::new(None)),
            initialization: Arc::new(tokio::sync::Mutex::new(())),
        })
    }

    pub async fn get(&self) -> Result<Arc<WikiArchive>> {
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        let catalog = self.catalog.get();
        if let Some(archive) = self
            .archive
            .read()
            .expect("图鉴缓存读写锁中毒")
            .as_ref()
            .filter(|a| a.version == catalog.version())
            .cloned()
        {
            return Ok(archive);
        }
        let guard = self.initialization.clone().lock_owned().await;
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        let catalog = self.catalog.get();
        if let Some(archive) = self
            .archive
            .read()
            .expect("图鉴缓存读写锁中毒")
            .as_ref()
            .filter(|a| a.version == catalog.version())
            .cloned()
        {
            return Ok(archive);
        }
        let cache = self.archive.clone();
        self.tasks
            .render("wiki-catalog-projection", move || {
                // 在初始化互斥锁下发布新版本投影，避免并发重复构建。
                let _guard = guard;
                let archive = Arc::new(WikiArchive::from_catalog(&catalog)?);
                *cache.write().expect("图鉴缓存读写锁中毒") = Some(archive.clone());
                Ok(archive)
            })
            .await
    }
}

#[derive(Clone)]
struct WeaponRow {
    name: String,
    kind: u8,
    rarity: u8,
    effect_name: String,
}

#[derive(Clone)]
struct EchoRow {
    name: String,
    intensity: u8,
    sonatas: BTreeMap<u32, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CharacterModel {
    name: String,
    star_level: u8,
    attribute_id: u8,
    weapon_type_id: u8,
    stats: BTreeMap<u8, BTreeMap<u16, CharacterStats>>,
    skill_tree: BTreeMap<u8, SkillNode>,
    chains: BTreeMap<u8, ChainModel>,
}

#[derive(Deserialize)]
struct CharacterStats {
    life: f64,
    atk: f64,
    #[serde(rename = "def")]
    defense: f64,
}

#[derive(Deserialize)]
struct SkillNode {
    skill: SkillModel,
}

#[derive(Deserialize)]
struct SkillModel {
    name: String,
    desc: String,
    param: Vec<Scalar>,
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    level: BTreeMap<String, SkillLevel>,
}

#[derive(Deserialize)]
struct SkillLevel {
    name: String,
    param: Vec<Vec<String>>,
}

#[derive(Deserialize)]
struct ChainModel {
    name: String,
    desc: String,
    param: Vec<Scalar>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WeaponModel {
    name: String,
    #[serde(rename = "type")]
    kind: u8,
    star_level: u8,
    desc: String,
    effect_name: String,
    effect: String,
    param: Vec<Vec<String>>,
    stats: BTreeMap<u8, BTreeMap<u16, Vec<WeaponStat>>>,
    ascensions: BTreeMap<u8, Vec<MaterialCount>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WeaponStat {
    name: String,
    value: Scalar,
    is_ratio: bool,
    is_percent: bool,
}

#[derive(Deserialize)]
struct MaterialCount {
    key: u32,
    value: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EchoModel {
    id: u32,
    name: String,
    intensity_code: u8,
    group: BTreeMap<u32, EchoGroup>,
    skill: EchoSkill,
}

#[derive(Deserialize)]
struct EchoGroup {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EchoSkill {
    desc: String,
    params: Vec<Vec<String>>,
    simple_desc: String,
}

#[derive(Deserialize)]
struct SonataModel {
    name: String,
    set: BTreeMap<u8, SonataEffect>,
}

#[derive(Deserialize)]
struct SonataEffect {
    desc: String,
    param: Vec<String>,
    #[serde(default)]
    effect: String,
}

#[derive(Deserialize)]
struct MaterialModel {
    id: u32,
    name: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Scalar {
    Text(String),
    Number(f64),
}

impl Scalar {
    fn text(&self) -> Result<String> {
        match self {
            Self::Text(text) => Ok(text.clone()),
            Self::Number(number) => {
                ensure!(number.is_finite(), "目录参数包含非有限数值");
                Ok(number.to_string())
            }
        }
    }

    fn number(&self) -> Result<f64> {
        let number = match self {
            Self::Text(text) => text.parse().context("目录属性数值无效")?,
            Self::Number(number) => *number,
        };
        ensure!(number.is_finite() && number >= 0.0, "目录属性数值无效");
        Ok(number)
    }
}

impl WikiArchive {
    pub fn from_catalog(catalog: &Catalog) -> Result<Self> {
        let mut archive = Self {
            version: catalog.version().to_owned(),
            skills: BTreeMap::new(),
            chains: BTreeMap::new(),
            weapons: BTreeMap::new(),
            echoes: BTreeMap::new(),
            sonatas: BTreeMap::new(),
            weapon_rows: BTreeMap::new(),
            echo_rows: BTreeMap::new(),
        };
        let mut materials = BTreeMap::new();
        for (id, entry) in catalog.iter_entries(CatalogKind::Material) {
            let model: MaterialModel = serde_json::from_value(entry.data.clone())
                .with_context(|| format!("材料 {id} 模型无效"))?;
            ensure!(
                model.id == id && model.name == entry.name,
                "材料目录身份不一致"
            );
            materials.insert(id, model.name);
        }
        for (id, entry) in catalog.iter_entries(CatalogKind::Sonata) {
            let model: SonataModel = serde_json::from_value(entry.data.clone())
                .with_context(|| format!("合鸣套装 {id} 模型无效"))?;
            ensure!(model.name == entry.name, "套装目录身份不一致");
            let blocks = project_sonata(&model)?;
            let document = archive.document(
                "sonata",
                id,
                &model.name,
                format!("合鸣组 ID {id}"),
                None,
                blocks,
            );
            archive.sonatas.insert(id, Arc::new(document));
        }
        for (id, entry) in catalog.iter_entries(CatalogKind::Character) {
            let model: CharacterModel = serde_json::from_value(entry.data.clone())
                .with_context(|| format!("角色 {id} 模型无效"))?;
            ensure!(model.name == entry.name, "角色目录身份不一致");
            validate_rarity(model.star_level)?;
            let attribute = attribute_name(model.attribute_id)?;
            let weapon_type = weapon_type_name(model.weapon_type_id)?;
            ensure!(
                model.skill_tree.keys().copied().collect::<Vec<_>>()
                    == (1..=17).collect::<Vec<_>>(),
                "角色技能树必须包含全部 17 个节点"
            );
            ensure!(
                model.chains.keys().copied().collect::<Vec<_>>() == (1..=6).collect::<Vec<_>>(),
                "角色共鸣链必须包含全部六链"
            );
            let stats = model
                .stats
                .get(&6)
                .and_then(|levels| levels.get(&90))
                .ok_or_else(|| anyhow::anyhow!("角色缺少满突破 Lv90 属性"))?;
            let stat_blocks = character_stats(stats)?;
            let subtitle = format!(
                "{}星 · {attribute} · {weapon_type} · 角色 ID {id} · Lv90",
                model.star_level
            );
            let mut skill_blocks = stat_blocks.clone();
            for (label, skill_id, related) in MAIN_SKILLS {
                let skill = &model.skill_tree[&skill_id].skill;
                skill_blocks.push(ReportBlock::Heading(format!("{label} · {}", skill.name)));
                project_skill(skill, &mut skill_blocks)?;
                for related_id in related {
                    let skill = &model.skill_tree[related_id].skill;
                    skill_blocks.push(ReportBlock::Heading(format!(
                        "{} · {}",
                        skill.kind.as_deref().unwrap_or("属性加成"),
                        skill.name
                    )));
                    project_skill(skill, &mut skill_blocks)?;
                }
            }
            let mut chain_blocks = stat_blocks;
            for (number, chain) in &model.chains {
                chain_blocks.push(ReportBlock::Heading(format!(
                    "第{number}链 · {}",
                    chain.name
                )));
                chain_blocks.push(ReportBlock::Text(format_template(
                    &chain.desc,
                    &scalar_params(&chain.param)?,
                )?));
            }
            let skills = archive.document(
                "skills",
                id,
                &format!("{} · 技能", model.name),
                subtitle.clone(),
                Some(id),
                skill_blocks,
            );
            let chains = archive.document(
                "chains",
                id,
                &format!("{} · 共鸣链", model.name),
                subtitle,
                Some(id),
                chain_blocks,
            );
            archive.skills.insert(id, Arc::new(skills));
            archive.chains.insert(id, Arc::new(chains));
        }
        for (id, entry) in catalog.iter_entries(CatalogKind::Weapon) {
            let model: WeaponModel = serde_json::from_value(entry.data.clone())
                .with_context(|| format!("武器 {id} 模型无效"))?;
            ensure!(model.name == entry.name, "武器目录身份不一致");
            validate_rarity(model.star_level)?;
            let kind_name = weapon_type_name(model.kind)?;
            let blocks = project_weapon(&model, &materials)?;
            let document = archive.document(
                "weapon",
                id,
                &model.name,
                format!("{}星 · {kind_name} · 武器 ID {id} · Lv90", model.star_level),
                None,
                blocks,
            );
            archive.weapon_rows.insert(
                id,
                WeaponRow {
                    name: model.name,
                    kind: model.kind,
                    rarity: model.star_level,
                    effect_name: model.effect_name,
                },
            );
            archive.weapons.insert(id, Arc::new(document));
        }
        for (id, entry) in catalog.iter_entries(CatalogKind::Echo) {
            let model: EchoModel = serde_json::from_value(entry.data.clone())
                .with_context(|| format!("声骸 {id} 模型无效"))?;
            ensure!(
                model.id == id && model.name == entry.name,
                "声骸目录身份不一致"
            );
            let (cost, intensity) = echo_intensity(model.intensity_code)?;
            let mut sonatas = BTreeMap::new();
            for (group_id, group) in &model.group {
                ensure!(
                    archive
                        .sonatas
                        .get(group_id)
                        .is_some_and(|document| document.title == group.name),
                    "声骸合鸣组身份不一致"
                );
                sonatas.insert(*group_id, group.name.clone());
            }
            ensure!(!sonatas.is_empty(), "声骸没有合鸣归属");
            let mut blocks = vec![
                ReportBlock::Heading("合鸣归属".into()),
                ReportBlock::Text(sonatas.values().cloned().collect::<Vec<_>>().join("、")),
                ReportBlock::Heading("技能概要".into()),
                ReportBlock::Text(model.skill.simple_desc.clone()),
            ];
            ensure!(
                model.skill.params.len() == 5,
                "声骸技能必须包含全部五种品质"
            );
            let columns = model.skill.params[0].len();
            ensure!(
                model.skill.params.iter().all(|row| row.len() == columns),
                "声骸不同品质的参数数量不一致"
            );
            for (rank, params) in model.skill.params.iter().enumerate() {
                blocks.push(ReportBlock::Heading(format!("{}星声骸技能", rank + 1)));
                blocks.push(ReportBlock::Text(format_template(
                    &model.skill.desc,
                    params,
                )?));
            }
            if columns > 0 {
                let rows = (0..columns)
                    .map(|column| {
                        std::iter::once(format!("参数{}", column + 1))
                            .chain(
                                model
                                    .skill
                                    .params
                                    .iter()
                                    .map(|params| params[column].clone()),
                            )
                            .collect()
                    })
                    .collect();
                blocks.push(ReportBlock::Table {
                    headers: rank_headers("参数", "星"),
                    rows,
                });
            }
            let document = archive.document(
                "echo",
                id,
                &model.name,
                format!("{intensity} · COST {cost} · 声骸 ID {id}"),
                None,
                blocks,
            );
            archive.echo_rows.insert(
                id,
                EchoRow {
                    name: model.name,
                    intensity: model.intensity_code,
                    sonatas,
                },
            );
            archive.echoes.insert(id, Arc::new(document));
        }
        Ok(archive)
    }

    fn document(
        &self,
        view: &str,
        id: u32,
        title: &str,
        subtitle: String,
        portrait_id: Option<u32>,
        blocks: Vec<ReportBlock>,
    ) -> ReportDocument {
        ReportDocument {
            key: format!("{}:{view}:{id}", self.version),
            title: title.into(),
            subtitle,
            portrait_id,
            blocks,
        }
    }

    pub fn skills(&self, id: u32) -> Result<ReportDocument> {
        get_document(&self.skills, id)
    }

    pub fn chains(&self, id: u32) -> Result<ReportDocument> {
        get_document(&self.chains, id)
    }

    pub fn weapon(&self, id: u32) -> Result<ReportDocument> {
        get_document(&self.weapons, id)
    }

    pub fn echo(&self, id: u32) -> Result<ReportDocument> {
        get_document(&self.echoes, id)
    }

    pub fn sonata(&self, id: u32) -> Result<ReportDocument> {
        get_document(&self.sonatas, id)
    }

    pub fn weapons_list(&self, weapon_type: Option<u8>) -> Result<ReportDocument> {
        if let Some(kind) = weapon_type {
            weapon_type_name(kind)?;
        }
        let mut blocks = Vec::new();
        let mut count = 0;
        for kind in 1..=5 {
            if weapon_type.is_some_and(|requested| requested != kind) {
                continue;
            }
            let mut weapons: Vec<_> = self
                .weapon_rows
                .iter()
                .filter(|(_, row)| row.kind == kind)
                .collect();
            weapons.sort_by_key(|(id, row)| (std::cmp::Reverse(row.rarity), &row.name, **id));
            count += weapons.len();
            blocks.push(ReportBlock::Heading(weapon_type_name(kind)?.into()));
            blocks.push(ReportBlock::Table {
                headers: vec!["ID".into(), "武器".into(), "星级".into(), "谐振效果".into()],
                rows: weapons
                    .into_iter()
                    .map(|(id, row)| {
                        vec![
                            id.to_string(),
                            row.name.clone(),
                            row.rarity.to_string(),
                            row.effect_name.clone(),
                        ]
                    })
                    .collect(),
            });
        }
        Ok(self.document(
            "weapon-list",
            weapon_type.map(u32::from).unwrap_or(0),
            "武器列表",
            format!("共 {count} 把武器 · 按类型和星级排列"),
            None,
            blocks,
        ))
    }

    pub fn sonatas_list(&self) -> Result<ReportDocument> {
        let mut blocks = Vec::new();
        for (id, document) in &self.sonatas {
            blocks.push(ReportBlock::Heading(format!(
                "{} · 组 ID {id}",
                document.title
            )));
            blocks.extend(document.blocks.clone());
        }
        Ok(self.document(
            "sonata-list",
            0,
            "声骸套装列表",
            format!("共 {} 套 · 按合鸣组 ID 排列", self.sonatas.len()),
            None,
            blocks,
        ))
    }

    pub fn echoes_list(&self, sonata: Option<u32>) -> Result<ReportDocument> {
        let title = if let Some(id) = sonata {
            format!("{} · 声骸列表", self.sonata(id)?.title)
        } else {
            "声骸列表".into()
        };
        let mut blocks = Vec::new();
        let mut count = 0;
        for cost in [1, 3, 4] {
            let echoes: Vec<_> = self
                .echo_rows
                .iter()
                .filter(|(_, row)| {
                    echo_intensity(row.intensity).is_ok_and(|(actual, _)| actual == cost)
                        && sonata.is_none_or(|id| row.sonatas.contains_key(&id))
                })
                .collect();
            if echoes.is_empty() {
                continue;
            }
            count += echoes.len();
            blocks.push(ReportBlock::Heading(format!("COST {cost}")));
            let rows = echoes
                .into_iter()
                .map(|(id, row)| {
                    Ok(vec![
                        id.to_string(),
                        row.name.clone(),
                        echo_intensity(row.intensity)?.1.into(),
                        row.sonatas.values().cloned().collect::<Vec<_>>().join("、"),
                    ])
                })
                .collect::<Result<_>>()?;
            blocks.push(ReportBlock::Table {
                headers: vec!["ID".into(), "声骸".into(), "等级".into(), "合鸣归属".into()],
                rows,
            });
        }
        Ok(self.document(
            "echo-list",
            sonata.unwrap_or(0),
            &title,
            format!("共 {count} 个声骸 · 按 COST 和 ID 排列"),
            None,
            blocks,
        ))
    }
}

fn get_document(documents: &BTreeMap<u32, Arc<ReportDocument>>, id: u32) -> Result<ReportDocument> {
    Ok((*shared_document(documents, id)?).clone())
}

fn shared_document(
    documents: &BTreeMap<u32, Arc<ReportDocument>>,
    id: u32,
) -> Result<Arc<ReportDocument>> {
    documents
        .get(&id)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("静态图鉴尚未包含该 ID"))
}

fn validate_rarity(rarity: u8) -> Result<()> {
    ensure!((1..=5).contains(&rarity), "目录星级无效");
    Ok(())
}

pub fn weapon_type_name(kind: u8) -> Result<&'static str> {
    match kind {
        1 => Ok("长刃"),
        2 => Ok("迅刀"),
        3 => Ok("佩枪"),
        4 => Ok("臂铠"),
        5 => Ok("音感仪"),
        _ => anyhow::bail!("武器类型必须是长刃、迅刀、佩枪、臂铠或音感仪"),
    }
}

fn attribute_name(attribute: u8) -> Result<&'static str> {
    match attribute {
        0 => Ok("物理"),
        1 => Ok("冷凝"),
        2 => Ok("热熔"),
        3 => Ok("导电"),
        4 => Ok("气动"),
        5 => Ok("衍射"),
        6 => Ok("湮灭"),
        _ => anyhow::bail!("角色属性类型无效"),
    }
}

fn echo_intensity(intensity: u8) -> Result<(u8, &'static str)> {
    match intensity {
        0 => Ok((1, "轻波级")),
        1 => Ok((3, "巨浪级")),
        2 => Ok((4, "怒涛级")),
        3 => Ok((4, "海啸级")),
        _ => anyhow::bail!("声骸强度类型无效"),
    }
}

fn character_stats(stats: &CharacterStats) -> Result<Vec<ReportBlock>> {
    let rows = [
        ("基础生命", stats.life),
        ("基础攻击", stats.atk),
        ("基础防御", stats.defense),
    ]
    .into_iter()
    .map(|(name, value)| {
        ensure!(value.is_finite() && value >= 0.0, "角色满级属性无效");
        Ok(vec![name.into(), format!("{value:.0}")])
    })
    .collect::<Result<_>>()?;
    Ok(vec![
        ReportBlock::Heading("满突破 Lv90 属性".into()),
        ReportBlock::Table {
            headers: vec!["属性".into(), "数值".into()],
            rows,
        },
    ])
}

fn scalar_params(params: &[Scalar]) -> Result<Vec<String>> {
    params.iter().map(Scalar::text).collect()
}

fn project_skill(skill: &SkillModel, blocks: &mut Vec<ReportBlock>) -> Result<()> {
    ensure!(!skill.name.trim().is_empty(), "技能名为空");
    blocks.push(ReportBlock::Text(format_template(
        &skill.desc,
        &scalar_params(&skill.param)?,
    )?));
    if !skill.level.is_empty() {
        let mut levels = BTreeMap::new();
        for (key, row) in &skill.level {
            ensure!(
                levels.insert(skill_row_order(key)?, row).is_none(),
                "技能倍率行编号规范化后重复"
            );
        }
        let rows = levels
            .values()
            .map(|row| {
                ensure!(
                    !row.name.trim().is_empty() && !row.param.is_empty(),
                    "技能倍率项目无效"
                );
                ensure!(
                    row.param.iter().all(|values| values.len() >= 10),
                    "技能倍率没有完整 Lv6–10 数据"
                );
                let mut cells = vec![row.name.clone()];
                for level in 6..=10 {
                    cells.push(
                        row.param
                            .iter()
                            .map(|values| values[level - 1].as_str())
                            .collect::<Vec<_>>()
                            .join(" / "),
                    );
                }
                Ok(cells)
            })
            .collect::<Result<_>>()?;
        blocks.push(ReportBlock::Table {
            headers: std::iter::once("项目".into())
                .chain((6..=10).map(|level| format!("Lv{level}")))
                .collect(),
            rows,
        });
    }
    Ok(())
}

/// Source multiplier rows use both ordinary integers and subordinate row
/// numbers such as 26-2. The complete numeric sequence, rather than lexical
/// JSON order or just its first number, determines the display order.
fn skill_row_order(key: &str) -> Result<Vec<u32>> {
    ensure!(key.len() <= 87, "技能倍率行编号过长");
    let parts = key.split('-').collect::<Vec<_>>();
    ensure!(
        !parts.is_empty() && parts.len() <= 8,
        "技能倍率行编号分量无效"
    );
    parts
        .into_iter()
        .map(|part| {
            ensure!(
                !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()),
                "技能倍率行编号必须包含正整数分量"
            );
            let value: u32 = part.parse().context("技能倍率行编号分量溢出")?;
            ensure!(value > 0, "技能倍率行编号分量必须大于 0");
            Ok(value)
        })
        .collect()
}

fn project_weapon(
    model: &WeaponModel,
    materials: &BTreeMap<u32, String>,
) -> Result<Vec<ReportBlock>> {
    let stats = model
        .stats
        .get(&6)
        .and_then(|levels| levels.get(&90))
        .ok_or_else(|| anyhow::anyhow!("武器缺少满突破 Lv90 属性"))?;
    ensure!(!stats.is_empty(), "武器满级属性为空");
    let stat_rows = stats
        .iter()
        .map(|stat| {
            ensure!(
                !(stat.is_ratio && stat.is_percent),
                "武器属性百分比标记冲突"
            );
            let value = stat.value.number()?;
            let text = if stat.is_percent {
                format!("{:.1}%", value / 100.0)
            } else if stat.is_ratio {
                format!("{:.1}%", value * 100.0)
            } else {
                format!("{}", value.trunc())
            };
            Ok(vec![stat.name.clone(), text])
        })
        .collect::<Result<_>>()?;
    let mut blocks = vec![
        ReportBlock::Heading("武器介绍".into()),
        ReportBlock::Text(model.desc.clone()),
        ReportBlock::Heading("满突破 Lv90 属性".into()),
        ReportBlock::Table {
            headers: vec!["属性".into(), "数值".into()],
            rows: stat_rows,
        },
        ReportBlock::Heading(format!("谐振效果 · {}", model.effect_name)),
    ];
    ensure!(
        model.param.iter().all(|params| params.len() == 5),
        "武器谐振参数必须包含完整五阶"
    );
    for rank in 0..5 {
        let params: Vec<_> = model
            .param
            .iter()
            .map(|values| values[rank].clone())
            .collect();
        blocks.push(ReportBlock::Heading(format!("谐振{}阶", rank + 1)));
        blocks.push(ReportBlock::Text(format_template(&model.effect, &params)?));
    }
    if !model.param.is_empty() {
        blocks.push(ReportBlock::Table {
            headers: rank_headers("参数", "阶"),
            rows: model
                .param
                .iter()
                .enumerate()
                .map(|(index, values)| {
                    std::iter::once(format!("参数{}", index + 1))
                        .chain(values.iter().cloned())
                        .collect()
                })
                .collect(),
        });
    }
    for (phase, counts) in &model.ascensions {
        let rows = counts
            .iter()
            .map(|count| {
                let name = materials
                    .get(&count.key)
                    .ok_or_else(|| anyhow::anyhow!("武器突破引用未知材料"))?;
                Ok(vec![
                    count.key.to_string(),
                    name.clone(),
                    count.value.to_string(),
                ])
            })
            .collect::<Result<_>>()?;
        blocks.push(ReportBlock::Heading(format!("突破阶段 {phase} 材料")));
        blocks.push(ReportBlock::Table {
            headers: vec!["材料 ID".into(), "材料".into(), "数量".into()],
            rows,
        });
    }
    Ok(blocks)
}

fn rank_headers(first: &str, suffix: &str) -> Vec<String> {
    std::iter::once(first.to_owned())
        .chain((1..=5).map(|rank| format!("{rank}{suffix}")))
        .collect()
}

fn project_sonata(model: &SonataModel) -> Result<Vec<ReportBlock>> {
    ensure!(!model.set.is_empty(), "合鸣套装效果为空");
    let mut blocks = Vec::new();
    for (pieces, effect) in &model.set {
        ensure!([1, 2, 3, 5].contains(pieces), "合鸣套装件数无效");
        let desc = format_template(&effect.desc, &effect.param)?;
        ensure!(!desc.trim().is_empty(), "合鸣套装描述为空");
        blocks.push(ReportBlock::Heading(format!("{pieces}件效果")));
        blocks.push(ReportBlock::Text(desc));
        if !effect.effect.is_empty() {
            blocks.push(ReportBlock::Text(format!("属性标签：{}", effect.effect)));
        }
    }
    Ok(blocks)
}

/// A non-evaluating subset of Python's source templates. Only indexed `{n}`
/// placeholders and escaped braces are supported. Inserted parameters remain
/// literal, including percent signs, markup, braces, and Unicode.
pub fn format_template(template: &str, params: &[String]) -> Result<String> {
    ensure!(
        template.len() <= 256 * 1024 && params.len() <= 1024,
        "目录模板超过处理上限"
    );
    let mut output = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                output.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                output.push('}');
            }
            '{' => {
                let mut index = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some(digit) if digit.is_ascii_digit() && index.len() < 10 => {
                            index.push(digit)
                        }
                        _ => anyhow::bail!("目录模板只支持完整数字参数占位符"),
                    }
                }
                ensure!(!index.is_empty(), "目录模板参数索引为空");
                let index: usize = index.parse().context("目录模板参数索引无效")?;
                let value = params
                    .get(index)
                    .ok_or_else(|| anyhow::anyhow!("目录模板参数缺失"))?;
                output.push_str(value);
            }
            '}' => anyhow::bail!("目录模板存在孤立右花括号"),
            literal => output.push(literal),
        }
        ensure!(output.len() <= 1024 * 1024, "格式化目录文本超过处理上限");
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_numeric_rows_and_stat_flags_are_rejected() {
        let skill: SkillModel = serde_json::from_value(serde_json::json!({"name":"test","desc":"{0}","param":["ok"],"level":{"1":{"name":"短行","param":[["1","2"]]}}})).unwrap();
        assert!(project_skill(&skill, &mut Vec::new()).is_err());
        let model: WeaponModel = serde_json::from_value(serde_json::json!({"name":"test","type":1,"starLevel":5,"desc":"","effectName":"","effect":"{0}","param":[["1","2","3","4","5"]],"stats":{"6":{"90":[{"name":"攻击","value":123.0,"isRatio":true,"isPercent":true}]}},"ascensions":{}})).unwrap();
        assert!(project_weapon(&model, &BTreeMap::new()).is_err());
        assert!(Scalar::Text("NaN".into()).number().is_err());
    }

    #[test]
    fn multiple_multiplier_sequences_preserve_each_value_in_numeric_order() {
        let values = (1..=10).map(|level| level.to_string()).collect::<Vec<_>>();
        let skill = SkillModel {
            name: "test".into(),
            desc: "literal".into(),
            param: vec![],
            kind: None,
            level: BTreeMap::from([
                (
                    "10".into(),
                    SkillLevel {
                        name: "ten".into(),
                        param: vec![values.clone()],
                    },
                ),
                (
                    "2".into(),
                    SkillLevel {
                        name: "two".into(),
                        param: vec![values.clone(), values],
                    },
                ),
            ]),
        };
        let mut blocks = Vec::new();
        project_skill(&skill, &mut blocks).unwrap();
        let ReportBlock::Table { rows, .. } = &blocks[1] else {
            panic!("missing multiplier table")
        };
        assert_eq!(
            rows[0],
            ["two", "6 / 6", "7 / 7", "8 / 8", "9 / 9", "10 / 10"]
        );
        assert_eq!(rows[1][0], "ten");
    }

    #[test]
    fn compound_multiplier_row_numbers_sort_by_every_numeric_component() {
        let keys = ["27", "26-10", "26-2", "26", "2-10", "2-2", "2", "10"];
        let mut sorted = keys
            .into_iter()
            .map(|key| (skill_row_order(key).unwrap(), key))
            .collect::<Vec<_>>();
        sorted.sort();
        assert_eq!(
            sorted.into_iter().map(|(_, key)| key).collect::<Vec<_>>(),
            ["2", "2-2", "2-10", "10", "26", "26-2", "26-10", "27"]
        );
        for key in [
            "",
            "0",
            "-1",
            "1-",
            "1--2",
            "1-a",
            "1-0",
            "4294967296",
            "1-4294967296",
            "1.2",
            "+1",
        ] {
            assert!(skill_row_order(key).is_err(), "{key}");
        }
        let skill: SkillModel = serde_json::from_value(serde_json::json!({"name":"test","desc":"literal","param":[],"level":{"1":{"name":"first","param":[["1","2","3","4","5","6","7","8","9","10"]]},"01":{"name":"duplicate","param":[["1","2","3","4","5","6","7","8","9","10"]]}}})).unwrap();
        assert!(project_skill(&skill, &mut Vec::new()).is_err());
    }

    #[test]
    fn source_weapon_percent_units_are_not_interchanged() {
        let model: WeaponModel = serde_json::from_value(serde_json::json!({"name":"test","type":1,"starLevel":5,"desc":"","effectName":"","effect":"literal","param":[],"stats":{"6":{"90":[{"name":"基础","value":587.8,"isRatio":false,"isPercent":false},{"name":"比例","value":0.243,"isRatio":true,"isPercent":false},{"name":"百分数","value":2430,"isRatio":false,"isPercent":true}]}},"ascensions":{}})).unwrap();
        let blocks = project_weapon(&model, &BTreeMap::new()).unwrap();
        let ReportBlock::Table { rows, .. } = &blocks[3] else {
            panic!("missing stat table")
        };
        assert_eq!(
            rows,
            &[
                vec!["基础".to_owned(), "587".to_owned()],
                vec!["比例".to_owned(), "24.3%".to_owned()],
                vec!["百分数".to_owned(), "24.3%".to_owned()]
            ]
        );
    }
}
