//! Localized labels map to the same immutable game IDs; they never become storage keys.
use super::model::StatId;
use crate::catalog::{Catalog, CatalogKind};
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
struct Pack {
    format_version: u32,
    entries: BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>>,
}
#[derive(Clone)]
pub struct NameCatalog {
    names: BTreeMap<(CatalogKind, u32), BTreeMap<String, String>>,
    index: BTreeMap<(CatalogKind, String), BTreeSet<u32>>,
}
pub fn name_key(input: &str) -> String {
    input
        .chars()
        .filter(|c| {
            !c.is_whitespace()
                && !matches!(
                    c,
                    '·' | '・' | '•' | '-' | '_' | '(' | ')' | '（' | '）' | '「' | '」'
                )
        })
        .flat_map(char::to_lowercase)
        .collect()
}
impl NameCatalog {
    pub fn bundled(catalog: &Catalog) -> Result<Self> {
        let pack: Pack =
            serde_json::from_slice(include_bytes!("../../assets/card_import/names.json"))?;
        ensure!(pack.format_version == 1, "不支持的名称包版本");
        let mut result = Self {
            names: BTreeMap::new(),
            index: BTreeMap::new(),
        };
        for kind in [
            CatalogKind::Character,
            CatalogKind::Weapon,
            CatalogKind::Echo,
            CatalogKind::Sonata,
        ] {
            for (id, entry) in catalog.iter_entries(kind) {
                let mut labels = pack
                    .entries
                    .get(kind.key())
                    .and_then(|x| x.get(&id.to_string()))
                    .cloned()
                    .unwrap_or_default();
                labels.insert("zh-CN".into(), entry.name.clone());
                for label in labels.values() {
                    result
                        .index
                        .entry((kind, name_key(label)))
                        .or_default()
                        .insert(id);
                }
                result.names.insert((kind, id), labels);
            }
        }
        Ok(result)
    }
    pub fn resolve(&self, kind: CatalogKind, input: &str) -> Vec<u32> {
        if let Ok(id) = input.trim().parse::<u32>() {
            return self
                .names
                .contains_key(&(kind, id))
                .then_some(vec![id])
                .unwrap_or_default();
        }
        self.index
            .get(&(kind, name_key(input)))
            .map(|ids| ids.iter().copied().collect())
            .unwrap_or_default()
    }
    pub fn display(&self, kind: CatalogKind, id: u32, locale: &str) -> String {
        let lang = match locale {
            "zh-TW" | "zh-HK" | "zh-Hant" => "zh-Hant",
            s if s.starts_with("en") => "en",
            s if s.starts_with("ja") => "ja",
            s if s.starts_with("ko") => "ko",
            _ => "zh-CN",
        };
        self.names
            .get(&(kind, id))
            .and_then(|labels| labels.get(lang).or_else(|| labels.get("zh-CN")))
            .cloned()
            .unwrap_or_else(|| id.to_string())
    }
    pub fn coverage(&self, kind: CatalogKind, locale: &str) -> (usize, usize) {
        let rows: Vec<_> = self.names.iter().filter(|((k, _), _)| *k == kind).collect();
        (
            rows.iter()
                .filter(|(_, labels)| labels.contains_key(locale))
                .count(),
            rows.len(),
        )
    }
    pub fn stat(&self, text: &str) -> Option<StatId> {
        stat_id(text)
    }
}

pub fn stat_id(text: &str) -> Option<StatId> {
    let query =
        name_key(text.trim_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '傷' | '攻')));
    STAT_NAMES.iter().find_map(|(id, labels)| {
        labels
            .iter()
            .any(|label| name_key(label) == query)
            .then_some(*id)
    })
}
pub fn stat_name(id: StatId, locale: &str) -> &'static str {
    let i = match locale {
        "en" => 1,
        "ja" => 2,
        "ko" => 3,
        _ => 0,
    };
    STAT_NAMES
        .iter()
        .find(|(key, _)| *key == id)
        .map(|(_, labels)| labels[i])
        .unwrap_or(id.zh_name())
}
const STAT_NAMES: &[(StatId, &[&str])] = &[
    (
        StatId::Hp,
        &["生命", "HP", "HP", "HP", "生命", "生命值", "체력"],
    ),
    (
        StatId::Atk,
        &[
            "攻击",
            "ATK",
            "攻撃力",
            "공격력",
            "攻擊",
            "Attack",
            "攻击力",
            "攻擊力",
        ],
    ),
    (
        StatId::Def,
        &["防御", "DEF", "防御力", "방어력", "防禦", "Defense"],
    ),
    (
        StatId::CritRate,
        &[
            "暴击",
            "Crit. Rate",
            "クリティカル",
            "크리티컬",
            "暴擊",
            "暴擊率",
            "暴击率",
            "Crit Rate",
            "Critical Rate",
            "크리티컬 확률",
            "クリティカル率",
        ],
    ),
    (
        StatId::CritDamage,
        &[
            "暴击伤害",
            "Crit. DMG",
            "クリティカルダメージ",
            "크리티컬 피해",
            "暴擊傷害",
            "Crit DMG",
            "Critical Damage",
        ],
    ),
    (
        StatId::EnergyRegen,
        &[
            "共鸣效率",
            "Energy Regen",
            "共鳴効率",
            "공명 효율",
            "共鳴效率",
            "Energy Regen.",
        ],
    ),
    (
        StatId::BasicDamage,
        &[
            "普攻伤害加成",
            "Basic Attack DMG Bonus",
            "通常攻撃ダメージアップ",
            "일반 공격 피해 보너스",
            "普攻傷害加成",
            "通常攻撃ダメージアップ",
            "Basic Attack DMG",
            "通常攻撃ダメージ",
        ],
    ),
    (
        StatId::HeavyDamage,
        &[
            "重击伤害加成",
            "Heavy Attack DMG Bonus",
            "重撃ダメージアップ",
            "강공격 피해 보너스",
            "重擊傷害加成",
            "重撃ダメージアップ",
            "Heavy Attack DMG",
            "重撃ダメージ",
        ],
    ),
    (
        StatId::SkillDamage,
        &[
            "共鸣技能伤害加成",
            "Resonance Skill DMG Bonus",
            "共鳴スキルダメージアップ",
            "공명 스킬 피해 보너스",
            "共鳴技能傷害加成",
            "共鳴スキルダメージアップ",
            "Resonance Skill DMG",
            "共鳴スキルダメージ",
        ],
    ),
    (
        StatId::LiberationDamage,
        &[
            "共鸣解放伤害加成",
            "Resonance Liberation DMG Bonus",
            "共鳴解放ダメージアップ",
            "공명 해방 피해 보너스",
            "共鳴解放傷害加成",
            "共鳴解放ダメージアップ",
            "Resonance Liberation DMG",
            "共鳴解放ダメージ",
        ],
    ),
    (
        StatId::Healing,
        &[
            "治疗效果加成",
            "Healing Bonus",
            "HP回復効果アップ",
            "치료 효과 보너스",
            "治療效果加成",
            "Healing Effect Bonus",
            "回復効果アップ",
        ],
    ),
    (
        StatId::GlacioDamage,
        &[
            "冷凝伤害加成",
            "Glacio DMG Bonus",
            "凝縮ダメージアップ",
            "응결 피해 보너스",
            "冷凝傷害加成",
            "凝縮ダメージアップ",
            "Glacio DMG",
            "凝縮ダメージ",
        ],
    ),
    (
        StatId::FusionDamage,
        &[
            "热熔伤害加成",
            "Fusion DMG Bonus",
            "焦熱ダメージアップ",
            "용융 피해 보너스",
            "熱熔傷害加成",
            "焦熱ダメージアップ",
            "Fusion DMG",
            "焦熱ダメージ",
        ],
    ),
    (
        StatId::ElectroDamage,
        &[
            "导电伤害加成",
            "Electro DMG Bonus",
            "電導ダメージアップ",
            "전도 피해 보너스",
            "導電傷害加成",
            "電導ダメージアップ",
            "Electro DMG",
            "電導ダメージ",
        ],
    ),
    (
        StatId::AeroDamage,
        &[
            "气动伤害加成",
            "Aero DMG Bonus",
            "気動ダメージアップ",
            "기류 피해 보너스",
            "氣動傷害加成",
            "気動ダメージアップ",
            "Aero DMG",
            "気動ダメージ",
        ],
    ),
    (
        StatId::SpectroDamage,
        &[
            "衍射伤害加成",
            "Spectro DMG Bonus",
            "回折ダメージアップ",
            "회절 피해 보너스",
            "衍射傷害加成",
            "回折ダメージアップ",
            "Spectro DMG",
            "回折ダメージ",
        ],
    ),
    (
        StatId::HavocDamage,
        &[
            "湮灭伤害加成",
            "Havoc DMG Bonus",
            "消滅ダメージアップ",
            "인멸 피해 보너스",
            "湮滅傷害加成",
            "消滅ダメージアップ",
            "Havoc DMG",
            "消滅ダメージ",
        ],
    ),
    (
        StatId::PhysicalDamage,
        &[
            "物理伤害加成",
            "Physical DMG Bonus",
            "物理ダメージアップ",
            "물리 피해 보너스",
            "物理傷害加成",
            "物理ダメージアップ",
            "Physical DMG",
            "物理ダメージ",
        ],
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bundled_names_cover_every_character_and_weapon_in_all_four_languages() {
        let catalog = Catalog::bundled().unwrap();
        let names = NameCatalog::bundled(&catalog).unwrap();
        for kind in [
            CatalogKind::Character,
            CatalogKind::Weapon,
            CatalogKind::Sonata,
        ] {
            for locale in ["zh-CN", "en", "ja", "ko", "zh-Hant"] {
                let (known, total) = names.coverage(kind, locale);
                assert!(total > 0);
                assert_eq!(known, total, "{kind:?} {locale}");
            }
        }
        for name in ["长离", "長離", "Changli", "장리"] {
            assert_eq!(names.resolve(CatalogKind::Character, name), vec![1205]);
        }
        for name in ["布兰特", "布蘭特", "Brant", "ブラント", "브렌트"] {
            assert_eq!(names.resolve(CatalogKind::Character, name), vec![1206]);
        }
        assert_eq!(
            names.resolve(CatalogKind::Character, "  XIangli   Yao "),
            vec![1305]
        );
        assert_eq!(
            names.resolve(CatalogKind::Weapon, "Unflickering Valor"),
            vec![21020036]
        );
        for name in ["清宵", "Qingxiao", "청초"] {
            assert_eq!(names.resolve(CatalogKind::Character, name), vec![1413]);
        }
        for name in ["雲琅", "Glint of Clouds", "옥빛 구름"] {
            assert_eq!(names.resolve(CatalogKind::Weapon, name), vec![21020106]);
        }
        assert!(names.resolve(CatalogKind::Weapon, "Wolkenglanz").is_empty());
        assert!(names.resolve(CatalogKind::Character, "brnat").is_empty());
        assert_eq!(
            names.resolve(CatalogKind::Character, "Rover: Spectro"),
            vec![1501, 1502]
        );
        assert_eq!(
            names.display(CatalogKind::Character, 1206, "ja"),
            "ブラント"
        );
    }
    #[test]
    fn every_stat_has_names_in_all_four_languages() {
        for id in StatId::ALL {
            for language in ["zh-CN", "en", "ja", "ko"] {
                assert_eq!(
                    stat_id(stat_name(id, language)),
                    Some(id),
                    "{id:?} {language}"
                );
            }
        }
    }
}
