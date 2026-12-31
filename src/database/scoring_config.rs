//! Global scoring metadata, with native operator proofs and one CAS version.
use super::{
    WwRepository,
    compact_catalog::{self, SCORING_CONFIG},
};
use crate::{
    catalog::Catalog,
    charinfo::scoring::ScoringArchive,
    identity::ResolvedOwner,
    scoring_config::{
        CharacterScoringConfig, MAX_CHARACTERS, MAX_CONFIGURATION_BYTES, ScoringConfigSnapshot,
        ScoringImportBundle, ScoringImportOutcome, ScoringImportReceipt, ScoringImportStamp,
        payload_digest,
    },
};
use anyhow::{Result, anyhow, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredRule {
    config: CharacterScoringConfig,
    revision: i64,
    operator_key: i64,
    updated_at_ms: i64,
}
type Rules = BTreeMap<u32, StoredRule>;
pub(crate) fn validate_resource(value: &serde_json::Value) -> Result<()> {
    ensure!(
        serde_json::to_vec(value)?.len() <= MAX_CONFIGURATION_BYTES,
        "全局评分配置过大"
    );
    let rules: Rules = serde_json::from_value(value.clone())?;
    ensure!(rules.len() <= MAX_CHARACTERS, "全局评分角色数量超出限制");
    let catalog = Catalog::bundled()?;
    let archive = ScoringArchive::bundled(&catalog)?;
    for (id, row) in rules {
        ensure!(
            id > 0 && row.config.character_id == id && row.revision > 0 && row.operator_key > 0,
            "全局评分角色版本无效"
        );
        row.config.validate(&catalog, &archive)?;
    }
    Ok(())
}
fn snapshot(revision: i64, rules: &Rules) -> Result<ScoringConfigSnapshot> {
    let result = ScoringConfigSnapshot {
        revision,
        characters: rules
            .iter()
            .map(|(id, r)| (*id, r.config.clone()))
            .collect(),
    };
    ensure!(
        serde_json::to_vec(&result)?.len() <= MAX_CONFIGURATION_BYTES,
        "全局评分快照过大"
    );
    Ok(result)
}
impl WwRepository {
    pub async fn scoring_config_revision(&self) -> Result<i64> {
        compact_catalog::resource_version(&self.db, SCORING_CONFIG).await
    }
    pub async fn ensure_scoring_config_current(&self, revision: i64) -> Result<()> {
        ensure!(
            revision >= 0 && self.scoring_config_revision().await? == revision,
            "评分配置已改变，请重新查询"
        );
        Ok(())
    }
    pub async fn scoring_config_snapshot(&self) -> Result<ScoringConfigSnapshot> {
        let resource = compact_catalog::read_resource::<Rules>(&self.db, SCORING_CONFIG).await?;
        snapshot(resource.revision, &resource.value)
    }
    pub async fn save_scoring_character_config(
        &self,
        owner: &ResolvedOwner,
        catalog: &Catalog,
        archive: &ScoringArchive,
        config: &CharacterScoringConfig,
        expected_revision: i64,
        now: DateTime<Utc>,
    ) -> Result<i64> {
        config.validate(catalog, archive)?;
        ensure!(expected_revision >= 0, "评分确认版本无效");
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        tx.require_administrator(&owner.access).await?;
        let mut resource = compact_catalog::read_resource::<Rules>(&tx, SCORING_CONFIG).await?;
        ensure!(
            resource.revision == expected_revision,
            "全局评分已改变，请重新读取"
        );
        if resource
            .value
            .get(&config.character_id)
            .is_some_and(|r| r.config == *config)
        {
            tx.commit().await?;
            return Ok(resource.revision);
        }
        let revision = resource
            .revision
            .checked_add(1)
            .ok_or_else(|| anyhow!("评分配置版本已耗尽"))?;
        resource.value.insert(
            config.character_id,
            StoredRule {
                config: config.clone(),
                revision,
                operator_key: owner.key()?,
                updated_at_ms: now.timestamp_millis(),
            },
        );
        let next =
            compact_catalog::save_resource(&tx, SCORING_CONFIG, resource.revision, &resource.value)
                .await?;
        tx.commit().await?;
        Ok(next)
    }
    pub async fn reset_scoring_character_config(
        &self,
        owner: &ResolvedOwner,
        id: u32,
        expected_revision: i64,
        _now: DateTime<Utc>,
    ) -> Result<i64> {
        ensure!(id > 0 && expected_revision >= 0, "评分重置参数无效");
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        tx.require_administrator(&owner.access).await?;
        let mut resource = compact_catalog::read_resource::<Rules>(&tx, SCORING_CONFIG).await?;
        ensure!(
            resource.revision == expected_revision,
            "全局评分已改变，请重新读取"
        );
        let next = if resource.value.remove(&id).is_some() {
            compact_catalog::save_resource(&tx, SCORING_CONFIG, resource.revision, &resource.value)
                .await?
        } else {
            resource.revision
        };
        tx.commit().await?;
        Ok(next)
    }
    pub async fn scoring_config_import_receipt(
        &self,
        reviewed_hash: &str,
    ) -> Result<Option<ScoringImportReceipt>> {
        ensure!(
            crate::scoring_config::valid_digest(reviewed_hash),
            "评分确认摘要无效"
        );
        Ok(None)
    }
    pub async fn apply_scoring_config_import(
        &self,
        owner: &ResolvedOwner,
        catalog: &Catalog,
        archive: &ScoringArchive,
        bundle: &ScoringImportBundle,
        stamp: &ScoringImportStamp,
        now: DateTime<Utc>,
    ) -> Result<ScoringImportOutcome> {
        bundle.validate(catalog, archive)?;
        stamp.validate()?;
        ensure!(
            stamp.operator_key == owner.key()?
                && stamp.catalog_sha256 == catalog.version()
                && stamp.scoring_sha256 == archive.version()
                && stamp.payload_sha256 == payload_digest(bundle)?
                && stamp.source_revision == bundle.source_revision
                && stamp.source_sha256 == bundle.source_sha256,
            "评分导入包与预检信息不一致"
        );
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        tx.require_administrator(&owner.access).await?;
        let mut resource = compact_catalog::read_resource::<Rules>(&tx, SCORING_CONFIG).await?;
        ensure!(
            resource.revision == stamp.expected_revision,
            "全局评分已变化，请重新预检"
        );
        let next = resource
            .revision
            .checked_add(1)
            .ok_or_else(|| anyhow!("评分配置版本已耗尽"))?;
        for config in &bundle.characters {
            resource.value.insert(
                config.character_id,
                StoredRule {
                    config: config.clone(),
                    revision: next,
                    operator_key: stamp.operator_key,
                    updated_at_ms: now.timestamp_millis(),
                },
            );
        }
        let next =
            compact_catalog::save_resource(&tx, SCORING_CONFIG, resource.revision, &resource.value)
                .await?;
        let saved = ScoringImportReceipt {
            stamp: stamp.clone(),
            applied_revision: next,
            affected_characters: bundle.characters.len(),
        };
        tx.commit().await?;
        Ok(ScoringImportOutcome::Imported(saved))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scoring_config::{ConditionField, ConditionValue, ScoringExpression};
    use crate::scoring_config::{ScoringConfigSource, ScoringRule, TemplateChoice};

    #[tokio::test]
    async fn scoring_rules_preserve_whole_config_and_reject_stale_replacement() {
        let (_host, repo, owner) = compact_catalog::test_fixture("scoring-rules").await;
        let catalog = Catalog::isolated_bundled_for_test().unwrap();
        let archive = ScoringArchive::bundled(&catalog).unwrap();
        let character_id = catalog
            .iter_entries(crate::catalog::CatalogKind::Character)
            .into_iter()
            .map(|(id, _)| id)
            .find(|id| archive.has_character(*id))
            .unwrap();
        let template = archive.templates().values().next().unwrap().clone();
        let config = CharacterScoringConfig {
            character_id,
            enabled: true,
            profiles: BTreeMap::from([("custom".into(), template)]),
            conditions: [1.0, 2.0]
                .into_iter()
                .map(|value| ScoringRule {
                    choose: TemplateChoice::Profile("custom".into()),
                    expression: ScoringExpression::Equal {
                        key: ConditionField::Chain,
                        value: ConditionValue::Number(value),
                    },
                })
                .collect(),
            fallback: Some(TemplateChoice::Profile("custom".into())),
            source: ScoringConfigSource {
                source_revision: "fixture".into(),
                source_sha256: "a".repeat(64),
            },
        };
        assert_eq!(
            repo.save_scoring_character_config(&owner, &catalog, &archive, &config, 0, Utc::now())
                .await
                .unwrap(),
            1
        );
        let reread = WwRepository::new(repo.db.clone())
            .scoring_config_snapshot()
            .await
            .unwrap();
        assert_eq!(reread.characters.get(&character_id), Some(&config));
        assert_eq!(
            repo.scoring_config_snapshot()
                .await
                .unwrap()
                .characters
                .len(),
            1
        );
        assert_eq!(repo.character_alias_snapshot().await.unwrap().revision, 0);
        let mut replacement = config.clone();
        replacement.enabled = false;
        replacement.conditions.reverse();
        assert!(
            repo.save_scoring_character_config(
                &owner,
                &catalog,
                &archive,
                &replacement,
                0,
                Utc::now()
            )
            .await
            .is_err()
        );
        assert_eq!(repo.scoring_config_snapshot().await.unwrap(), reread);
        assert_eq!(
            repo.save_scoring_character_config(
                &owner,
                &catalog,
                &archive,
                &replacement,
                1,
                Utc::now()
            )
            .await
            .unwrap(),
            2
        );
        assert_eq!(
            repo.scoring_config_snapshot()
                .await
                .unwrap()
                .characters
                .get(&character_id),
            Some(&replacement)
        );
        assert_eq!(
            repo.scoring_config_snapshot()
                .await
                .unwrap()
                .characters
                .len(),
            1
        );
    }
}
