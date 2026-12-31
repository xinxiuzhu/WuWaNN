//! Separately versioned public monster metadata. It has no player or API state.
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::{Arc, OnceLock},
};

use anyhow::{Context, Result, ensure};
use nuono_plugin::PluginContext;
use serde::{
    Deserialize,
    de::{MapAccess, SeqAccess, Visitor},
};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{
    catalog::{Catalog, CatalogKind},
    charinfo::damage::EnemyDefenseLevel,
    render::{ReportBlock, ReportDocument},
};

const DATA: &[u8] = include_bytes!("../../assets/monsters/monster_dict.json");
const MANIFEST: &[u8] = include_bytes!("../../assets/monsters/manifest.json");
const SOURCE_PATH: &str = "utils/map/detail_json/monster_dict.json";
const MAX_DATA_BYTES: usize = 4 * 1024 * 1024;
const MAX_RECORDS: usize = 4096;

pub const RESISTANCE_ATTRIBUTES: [&str; 7] =
    ["物理", "冷凝", "热熔", "导电", "气动", "衍射", "湮灭"];

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MonsterRecord {
    pub rarity: u8,
    pub attribute_id: u8,
    pub element_resistance: Vec<u8>,
    pub echo: u32,
    pub name: String,
    /// 敌人防御档位：`1` 降低（0×）、`2` 常态（1×）、`3` 提高（2×）。
    pub defense_level: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MonsterManifest {
    pub format_version: u32,
    pub source_revision: String,
    pub source_relative_path: String,
    pub source_sha256: String,
    pub sha256: String,
    pub bytes: usize,
    pub count: usize,
    pub attribute_memberships: usize,
    pub echo_catalog_sha256: String,
    pub rarity_counts: BTreeMap<String, usize>,
    pub attribute_counts: BTreeMap<String, usize>,
    pub echo_counts: EchoCounts,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EchoCounts {
    pub mapped: usize,
    pub none: usize,
}

pub struct MonsterArchive {
    manifest: MonsterManifest,
    records: BTreeMap<u32, MonsterRecord>,
    echo_names: BTreeMap<u32, String>,
}

impl MonsterArchive {
    /// Install a companion pack without changing the main catalog or its
    /// character-alias import seals. Validation runs under the host render budget.
    pub async fn load(ctx: &PluginContext, catalog: Arc<Catalog>) -> Result<Arc<Self>> {
        let compiled: MonsterManifest = serde_json::from_slice(MANIFEST)?;
        let version_path = format!(
            "monsters/{}/{:x}",
            compiled.sha256,
            Sha256::digest(MANIFEST)
        );
        let data_path = format!("{version_path}/monster_dict.json");
        let manifest_path = format!("{version_path}/manifest.json");
        ctx.assets().install(&data_path, DATA).await?;
        ctx.assets().install(&manifest_path, MANIFEST).await?;
        let (data, manifest) = tokio::try_join!(
            ctx.assets().read(&data_path),
            ctx.assets().read(&manifest_path)
        )?;
        // Source provenance is part of the compiled immutable pack, including
        // its revision and relationship to the separately bundled echo catalog.
        ensure!(
            manifest.as_ref() == MANIFEST,
            "怪物档案清单与当前编译版本不符"
        );
        Ok(Arc::new(
            ctx.render("monster-catalog", move || {
                Self::decode(&data, &manifest, &catalog)
            })
            .await?,
        ))
    }

    pub fn bundled() -> Result<Arc<Self>> {
        static ARCHIVE: OnceLock<Arc<MonsterArchive>> = OnceLock::new();
        if let Some(archive) = ARCHIVE.get() {
            return Ok(archive.clone());
        }
        let catalog = Catalog::bundled()?;
        let archive = Arc::new(Self::decode(DATA, MANIFEST, &catalog)?);
        let _ = ARCHIVE.set(archive.clone());
        Ok(ARCHIVE.get().cloned().unwrap_or(archive))
    }

    /// Decode one candidate pack; duplicate JSON keys are rejected before typed
    /// decoding. No partially validated archive is ever published.
    pub fn decode(data: &[u8], manifest: &[u8], catalog: &Catalog) -> Result<Self> {
        ensure!(
            !data.is_empty() && data.len() <= MAX_DATA_BYTES,
            "怪物档案超过 4 MiB 限制"
        );
        ensure!(
            !manifest.is_empty() && manifest.len() <= 64 * 1024,
            "怪物档案清单大小无效"
        );
        let manifest: MonsterManifest =
            serde_json::from_value(strict_json(manifest)?).context("怪物档案清单无效")?;
        let compiled: MonsterManifest = serde_json::from_slice(MANIFEST)?;
        ensure!(manifest.format_version == 1, "不支持的怪物档案版本");
        ensure!(
            manifest.source_relative_path == SOURCE_PATH
                && valid_hex(&manifest.source_revision, 40)
                && manifest.source_revision != "0".repeat(40)
                && manifest.source_revision == compiled.source_revision,
            "怪物静态来源版本或相对路径不一致"
        );
        let digest = format!("{:x}", Sha256::digest(data));
        ensure!(
            valid_hex(&manifest.sha256, 64)
                && manifest.sha256 == digest
                && manifest.source_sha256 == digest
                && manifest.bytes == data.len(),
            "怪物静态文件与来源清单校验值不一致"
        );
        ensure!(
            manifest.echo_catalog_sha256 == catalog.version(),
            "怪物关联的声骸目录版本不一致"
        );
        let source: BTreeMap<String, MonsterRecord> =
            serde_json::from_value(strict_json(data)?).context("怪物静态记录字段无效")?;
        ensure!(
            !source.is_empty() && source.len() <= MAX_RECORDS && source.len() == manifest.count,
            "怪物静态记录数量与清单不一致"
        );
        let mut records = BTreeMap::new();
        let mut rarity_counts: BTreeMap<String, usize> =
            (1..=4).map(|rarity| (rarity.to_string(), 0)).collect();
        let mut attribute_counts: BTreeMap<String, usize> =
            (0..7).map(|attribute| (attribute.to_string(), 0)).collect();
        let mut echo_counts = EchoCounts { mapped: 0, none: 0 };
        let mut echo_names = BTreeMap::new();
        for (key, record) in source {
            let id: u32 = key.parse().context("怪物 ID 无效")?;
            ensure!(
                id > 0 && key == id.to_string(),
                "怪物 ID 必须是无前导零的正整数"
            );
            ensure!((1..=4).contains(&record.rarity), "怪物稀有度枚举无效");
            ensure!(record.attribute_id <= 6, "怪物属性枚举无效");
            ensure!(
                EnemyDefenseLevel::from_tier(record.defense_level).is_some(),
                "怪物防御档位无效"
            );
            ensure!(
                !record.name.trim().is_empty()
                    && record.name.len() <= 512
                    && record.name.chars().count() <= 128
                    && !record.name.chars().any(char::is_control),
                "怪物名称无效"
            );
            ensure!(
                !record.element_resistance.is_empty()
                    && record.element_resistance.len() <= 7
                    && record
                        .element_resistance
                        .iter()
                        .all(|attribute| *attribute <= 6)
                    && record
                        .element_resistance
                        .iter()
                        .copied()
                        .collect::<BTreeSet<_>>()
                        .len()
                        == record.element_resistance.len(),
                "怪物额外抗性属性列表无效或重复"
            );
            if record.echo == 0 {
                echo_counts.none += 1;
            } else {
                let echo = catalog
                    .entry_for(CatalogKind::Echo, record.echo)
                    .ok_or_else(|| anyhow::anyhow!("怪物引用未收录的声骸 ID"))?;
                echo_names.insert(record.echo, echo.name.clone());
                echo_counts.mapped += 1;
            }
            *rarity_counts
                .get_mut(&record.rarity.to_string())
                .context("怪物稀有度统计无效")? += 1;
            for attribute in &record.element_resistance {
                *attribute_counts
                    .get_mut(&attribute.to_string())
                    .context("抗性属性统计无效")? += 1;
            }
            ensure!(records.insert(id, record).is_none(), "怪物 ID 重复");
        }
        ensure!(
            manifest.rarity_counts == rarity_counts
                && manifest.attribute_counts == attribute_counts
                && manifest.attribute_memberships == attribute_counts.values().sum::<usize>()
                && manifest.echo_counts == echo_counts,
            "怪物档案分类统计与清单不一致"
        );
        Ok(Self {
            manifest,
            records,
            echo_names,
        })
    }

    pub fn manifest(&self) -> &MonsterManifest {
        &self.manifest
    }

    pub fn version(&self) -> &str {
        &self.manifest.sha256
    }

    pub fn records(&self) -> &BTreeMap<u32, MonsterRecord> {
        &self.records
    }

    /// 按怪物 ID 查询本地静态档案记录的敌人防御级别。
    #[must_use]
    pub fn defense_level(&self, monster_id: u32) -> Option<EnemyDefenseLevel> {
        self.records
            .get(&monster_id)
            .and_then(|record| EnemyDefenseLevel::from_tier(record.defense_level))
    }

    /// 按怪物名称查询敌人防御级别（供接口未携带怪物 ID 时的离线回退）。
    #[must_use]
    pub fn defense_level_by_name(&self, name: &str) -> Option<EnemyDefenseLevel> {
        let trimmed = name.trim();
        self.records
            .values()
            .find(|record| record.name == trimmed)
            .and_then(|record| EnemyDefenseLevel::from_tier(record.defense_level))
    }

    /// The enum marks which attributes receive extra resistance. It does not
    /// store percentages. Historic captions are retained with explicit provenance.
    pub fn document(&self, minimum_rarity: u8) -> Result<ReportDocument> {
        ensure!(minimum_rarity <= 3, "怪物抗性筛选最低稀有度必须在 0–3 之间");
        let mut selected = self
            .records
            .iter()
            .filter(|(_, record)| record.rarity >= minimum_rarity)
            .collect::<Vec<_>>();
        selected.sort_by_key(|(id, record)| (std::cmp::Reverse(record.rarity), **id));
        let mut blocks = vec![
            ReportBlock::Text("按静态记录的额外抗性属性分组；属性编码并非抗性百分比。双抗性怪物会出现在两个分组。本表按完整怪物名称与真实 ID 列出，并标注敌人防御档位。".into()),
            ReportBlock::Text("防御档位说明（4.0 起实装）：1级低防（0×）/ 2级常态（1×）/ 3级高防（2×）；面对 3级高防 敌人时常规伤害明显衰减，无视防御与恒谐机制收益显著提升。".into()),
            ReportBlock::Text("原插件历史说明（非当前服务器实测）：基础全属性抗性——大世界（含全息）10%；深塔、海墟、矩阵20%。".into()),
            ReportBlock::Text("原插件历史说明（非逐怪实测）：额外属性抗性——矩阵20%、大世界30%、海墟30%、深塔40%、全息70%。".into()),
        ];
        for (attribute, name) in RESISTANCE_ATTRIBUTES.iter().enumerate() {
            let rows = selected
                .iter()
                .filter(|(_, record)| {
                    record
                        .element_resistance
                        .iter()
                        .any(|code| usize::from(*code) == attribute)
                })
                .map(|(id, record)| {
                    let echo = if record.echo == 0 {
                        "无声骸".into()
                    } else {
                        format!("{} · {}", record.echo, self.echo_names[&record.echo])
                    };
                    let defense = match EnemyDefenseLevel::from_tier(record.defense_level) {
                        Some(EnemyDefenseLevel::Elevated) => "3级高防",
                        Some(EnemyDefenseLevel::Reduced) => "1级低防",
                        _ => "2级常态",
                    };
                    vec![
                        id.to_string(),
                        record.name.clone(),
                        record.rarity.to_string(),
                        RESISTANCE_ATTRIBUTES[usize::from(record.attribute_id)].to_owned(),
                        echo,
                        defense.to_owned(),
                    ]
                })
                .collect();
            blocks.push(ReportBlock::Heading(format!("{name}额外抗性")));
            blocks.push(ReportBlock::Table {
                headers: vec![
                    "怪物 ID".into(),
                    "名称".into(),
                    "稀有度".into(),
                    "源属性".into(),
                    "声骸".into(),
                    "防御".into(),
                ],
                rows,
            });
        }
        Ok(ReportDocument {
            key: format!(
                "{}:{}:resistance:{minimum_rarity}",
                self.version(),
                self.manifest.echo_catalog_sha256
            ),
            title: "怪物额外属性抗性表".into(),
            subtitle: format!(
                "共 {} 种怪物 · 最低稀有度 {minimum_rarity} · 静态版本 {}",
                selected.len(),
                &self.manifest.source_revision[..12]
            ),
            portrait_id: None,
            blocks,
        })
    }
}

fn valid_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn strict_json(bytes: &[u8]) -> Result<Value> {
    serde_json::from_slice::<UniqueJson>(bytes)
        .map(|value| value.0)
        .context("静态 JSON 无效或存在重复键")
}

struct UniqueJson(Value);

impl<'de> Deserialize<'de> for UniqueJson {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct UniqueVisitor;
        impl<'de> Visitor<'de> for UniqueVisitor {
            type Value = UniqueJson;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("JSON without duplicate object keys")
            }
            fn visit_bool<E>(self, value: bool) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(Value::Bool(value)))
            }
            fn visit_i64<E>(self, value: i64) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(value.into()))
            }
            fn visit_u64<E>(self, value: u64) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(value.into()))
            }
            fn visit_f64<E: serde::de::Error>(
                self,
                value: f64,
            ) -> std::result::Result<Self::Value, E> {
                serde_json::Number::from_f64(value)
                    .map(|number| UniqueJson(Value::Number(number)))
                    .ok_or_else(|| E::custom("非有限 JSON 数值"))
            }
            fn visit_str<E>(self, value: &str) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(Value::String(value.to_owned())))
            }
            fn visit_string<E>(self, value: String) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(Value::String(value)))
            }
            fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(Value::Null))
            }
            fn visit_none<E>(self) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut values = Vec::new();
                while let Some(value) = sequence.next_element::<UniqueJson>()? {
                    values.push(value.0);
                }
                Ok(UniqueJson(Value::Array(values)))
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut values = serde_json::Map::new();
                while let Some((key, value)) = map.next_entry::<String, UniqueJson>()? {
                    if values.insert(key, value.0).is_some() {
                        return Err(serde::de::Error::custom("重复 JSON 键"));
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

    #[test]
    fn bundled_monster_archive_exposes_three_defense_tiers_and_document_column() {
        let archive = MonsterArchive::bundled().unwrap();
        assert_eq!(
            archive.defense_level(340000350),
            Some(EnemyDefenseLevel::Elevated),
            "波莱莫斯应为 3 级高防"
        );
        assert_eq!(
            archive.defense_level(340000340),
            Some(EnemyDefenseLevel::Elevated),
            "刻托应为 3 级高防"
        );
        assert_eq!(
            archive.defense_level_by_name("沙星棘盘"),
            Some(EnemyDefenseLevel::Elevated)
        );
        assert_eq!(
            archive.defense_level(310001050),
            Some(EnemyDefenseLevel::Reduced),
            "无法者应为 1 级低防"
        );
        assert_eq!(
            archive.defense_level(340000010),
            Some(EnemyDefenseLevel::Normal),
            "无冠者应为 2 级常态"
        );

        let doc = archive.document(3).unwrap();
        let has_high_def_boss = doc.blocks.iter().any(|block| match block {
            ReportBlock::Table { headers, rows } => {
                headers.last().map(String::as_str) == Some("防御")
                    && rows.iter().any(|row| {
                        row.get(1).map(String::as_str) == Some("波莱莫斯")
                            && row.get(5).map(String::as_str) == Some("3级高防")
                    })
            }
            _ => false,
        });
        assert!(has_high_def_boss, "怪物抗性表应展示波莱莫斯的 3级高防 标注");
    }
}
