//! Adapt only observed/reviewed echo fields to the common raw scoring kernel.
use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::model::{CardDraft, ImportStat};
use crate::{
    catalog::Catalog,
    charinfo::{
        model::EchoProperty,
        scoring::{RawEchoScoreInput, ScoringArchive},
    },
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportedEchoScore {
    pub slot: u8,
    pub echo_id: u32,
    pub cost: u8,
    pub score: f64,
    pub grade: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportedScoreSummary {
    pub template_id: String,
    pub template_name: String,
    pub pack_version: String,
    pub rules_version: String,
    pub chain: Option<u8>,
    pub total_score: f64,
    pub grade: String,
    pub echoes: Vec<ImportedEchoScore>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportScoreReport {
    /// Stable field paths for the correction UI/commands. No absent stat becomes zero.
    pub missing: Vec<String>,
    pub score: Option<ImportedScoreSummary>,
}

pub fn score_card(
    card: &CardDraft,
    catalog: &Catalog,
    archive: &ScoringArchive,
) -> Result<ImportScoreReport> {
    card.validate(catalog)?;
    let mut missing = Vec::new();
    if card.character_id.value.is_none() {
        missing.push("character_id".into());
    }
    if let Some(id) = card.character_id.value
        && archive.imported_requires_chain(id)?
        && card.chain.value.is_none()
    {
        missing.push("chain".into());
    }
    for echo in &card.echoes {
        for (field, absent) in [
            ("id", echo.id.value.is_none()),
            ("sonata_id", echo.sonata_id.value.is_none()),
            ("cost", echo.cost.value.is_none()),
            (
                "main_stats",
                !echo
                    .main_stats
                    .value
                    .as_ref()
                    .is_some_and(|props| props.len() == 2),
            ),
            ("sub_stats", echo.sub_stats.value.is_none()),
        ] {
            if absent {
                missing.push(format!("echoes.{}.{}", echo.slot, field));
            }
        }
    }
    if !missing.is_empty() {
        return Ok(ImportScoreReport {
            missing,
            score: None,
        });
    }
    // All options below were validated above; non-scoring level/rank/skill fields stay unknown.
    let inputs = card
        .echoes
        .iter()
        .map(|echo| RawEchoScoreInput {
            slot: usize::from(echo.slot - 1),
            echo_id: echo.id.value.unwrap(),
            cost: echo.cost.value.unwrap(),
            sonata_id: echo.sonata_id.value.unwrap(),
            main_props: echo
                .main_stats
                .value
                .as_ref()
                .unwrap()
                .iter()
                .map(property)
                .collect(),
            sub_props: echo
                .sub_stats
                .value
                .as_ref()
                .unwrap()
                .iter()
                .map(property)
                .collect(),
        })
        .collect::<Vec<_>>();
    let projection = archive.calculate_imported(
        card.character_id.value.unwrap(),
        card.chain.value.map(|v| v as u8),
        &inputs,
    )?;
    Ok(ImportScoreReport {
        missing: vec![],
        score: Some(ImportedScoreSummary {
            template_id: projection.template_id,
            template_name: projection.template_name,
            pack_version: projection.pack_version,
            rules_version: projection.rules_version,
            chain: projection.chain,
            total_score: projection.total_score,
            grade: projection.total_grade.label().into(),
            echoes: projection
                .echoes
                .into_iter()
                .map(|echo| ImportedEchoScore {
                    slot: (echo.slot + 1) as u8,
                    echo_id: echo.echo_id,
                    cost: echo.cost,
                    score: echo.normalized_score,
                    grade: echo.grade.label().into(),
                })
                .collect(),
            notes: projection.notes,
        }),
    })
}

fn property(stat: &ImportStat) -> EchoProperty {
    EchoProperty {
        attribute_name: stat.id.zh_name().into(),
        attribute_value: stat.display_value(),
        extra: Default::default(),
    }
}
