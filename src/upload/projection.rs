//! Typed projections of actual owner cache/records into the pinned wire fields.
use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use serde::Serialize;

use super::UploadUserError;
use crate::{
    catalog::{Catalog, CatalogKind},
    charinfo::{
        damage::{BattleOutcome, BattleScenario, DamageArchive},
        model::CharacterDetail,
        scoring::ScoringArchive,
    },
    gachalog::analysis::GachaAnalysis,
    integrations::public_content::private_upload::{CharacterUploadRow, GachaRegistrationRequest},
    scoring_config::ScoringConfigSnapshot,
};

pub(super) fn characters(
    details: Vec<CharacterDetail>,
    scoring: &ScoringArchive,
    damage: &DamageArchive,
    catalog: &Catalog,
    configuration: &ScoringConfigSnapshot,
) -> Result<Vec<CharacterUploadRow>> {
    details
        .into_iter()
        .map(|detail| {
            let id = detail.role.role_id;
            let name = if detail.role.role_name.trim().is_empty() {
                "该角色"
            } else {
                detail.role.role_name.as_str()
            };
            ensure!(
                detail
                    .phantom_data
                    .as_ref()
                    .and_then(|p| p.equip_phantom_list.as_ref())
                    .is_some(),
                UploadUserError(format!(
                    "{name}缺少明确声骸装备资料，本次未上传；可刷新后重试或只上传其他明确角色。"
                ))
            );
            let score = scoring
                .calculate_with_configuration(&detail, configuration)
                .map_err(|_| {
                    UploadUserError(format!(
                        "{name}的评分所需资料或配置条件不完整，本次未上传。"
                    ))
                })?;
            let entry = damage.source_ranking_entry(id).ok_or_else(|| {
                UploadUserError(format!("{name}暂无可用的排行计算，本次未上传。"))
            })?;
            let projection = damage
                .calculate_outcome(
                    &detail,
                    &BattleScenario {
                        entry_number: entry,
                        ..Default::default()
                    },
                )
                .map_err(|_| {
                    UploadUserError(format!(
                        "{name}的排行期望所需技能、装备或节点不完整，本次未上传。"
                    ))
                })?;
            let (expected, title) = match projection.outcome {
                BattleOutcome::Damage(p) => (p.expected_damage, p.title),
                BattleOutcome::CombinedDamage(p) => (p.expected_damage, p.title),
                BattleOutcome::Healing(p) => (p.healing_value, p.title),
                BattleOutcome::Shield(p) => (p.shield_value, p.title),
                BattleOutcome::Locked(_) | BattleOutcome::SplitDamage(_) => {
                    return Err(UploadUserError(format!(
                        "{name}的排行期望没有明确单一数值，本次未上传。"
                    ))
                    .into());
                }
            };
            ensure!(
                expected.is_finite() && (0.0..=9_000_000_000_000_000.0).contains(&expected),
                UploadUserError(format!(
                    "{name}的排行期望超出可靠数值范围，本次未上传。"
                ))
            );
            let expected = format!("{expected:.0}").parse::<f64>()?;
            // The producer rounds the sum of already floor-two-decimal echo scores.
            let phantom_score = format!("{:.2}", score.total_score).parse::<f64>()?;
            let rank = detail.weapon_data.reson_level.ok_or_else(|| {
                UploadUserError(format!("{name}没有明确武器谐振等级，本次未上传。"))
            })?;
            Ok(CharacterUploadRow {
                char_id: id,
                level: detail.level,
                chain: score.chain,
                weapon_id: detail.weapon_data.weapon.weapon_id,
                weapon_level: detail.weapon_data.level,
                weapon_reson_level: rank,
                sonata_name: full_sonata(&detail, catalog),
                phantom_score,
                phantom_score_bg: score.total_grade.as_str().into(),
                expected_damage: expected,
                expected_name: title,
            })
        })
        .collect()
}

fn full_sonata(detail: &CharacterDetail, catalog: &Catalog) -> String {
    let mut counts = BTreeMap::<String, usize>::new();
    let mut order = Vec::new();
    for echo in detail
        .phantom_data
        .as_ref()
        .and_then(|p| p.equip_phantom_list.as_ref())
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = &echo.fetter_detail.name;
        if !counts.contains_key(name) {
            order.push(name.clone());
        }
        *counts.entry(name.clone()).or_default() += 1;
    }
    for name in order {
        let count = counts[&name];
        let maximum = catalog
            .iter_entries(CatalogKind::Sonata)
            .into_iter()
            .find(|(_, e)| e.name == name)
            .and_then(|(_, e)| e.data["set"].as_object())
            .and_then(|sets| sets.keys().filter_map(|n| n.parse::<usize>().ok()).max());
        if count == 5 || maximum == Some(count) {
            return name;
        }
    }
    String::new()
}

#[derive(Serialize)]
struct CharacterGachaStats {
    total_pulls: u64,
    avg_gold: Option<f64>,
    avg_up: Option<f64>,
    max_consecutive_up: u64,
    max_consecutive_non_up: u64,
}
#[derive(Serialize)]
struct BasicGachaStats {
    total_pulls: u64,
    avg_gold: Option<f64>,
}
#[derive(Serialize)]
struct GachaStatistics {
    character_event: CharacterGachaStats,
    weapon_event: BasicGachaStats,
    character_standard: BasicGachaStats,
    weapon_standard: BasicGachaStats,
}
pub(super) fn gacha(analysis: &GachaAnalysis) -> Result<String> {
    let pool = |id| {
        analysis
            .pools
            .iter()
            .find(|p| p.pool_id == id)
            .context("抽卡统计缺少原协议卡池")
    };
    let character = pool(1)?;
    let basic = |id| -> Result<BasicGachaStats> {
        let pool = pool(id)?;
        Ok(BasicGachaStats {
            total_pulls: pool.total_pulls,
            avg_gold: pool.avg_gold,
        })
    };
    serde_json::to_string(&GachaStatistics {
        character_event: CharacterGachaStats {
            total_pulls: character.total_pulls,
            avg_gold: character.avg_gold,
            avg_up: character.avg_up,
            max_consecutive_up: character.max_consecutive_up,
            max_consecutive_non_up: character.max_consecutive_non_up,
        },
        weapon_event: basic(2)?,
        character_standard: basic(3)?,
        weapon_standard: basic(4)?,
    })
    .map_err(Into::into)
}

/// Source 617a's reserved gacha-user category is an identity registration
/// projection, independent of real character scoring and damage archives.
pub(super) fn gacha_registration(
    user_id: String,
    uid: String,
    nickname: String,
) -> GachaRegistrationRequest {
    GachaRegistrationRequest::new(user_id, uid, nickname)
}
