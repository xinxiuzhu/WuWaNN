//! 全局角色自定义别名存储，通过原生管理员校验与版本乐观锁保护写入一致性。
use std::collections::BTreeSet;

use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};

use serde::{Deserialize, Serialize};

use super::{
    WwRepository,
    compact_catalog::{self, CHARACTER_ALIASES},
};
use crate::{
    catalog::Catalog,
    character_aliases::names::{AliasTarget, normalize_alias, validate_alias},
    identity::ResolvedOwner,
};

const MAX_ALIASES: usize = 10_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterAlias {
    pub key: String,
    pub display_alias: String,
    pub target: AliasTarget,
    pub revision: i64,
    pub operator_key: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AliasSnapshot {
    pub revision: i64,
    pub aliases: Vec<CharacterAlias>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AliasDeleteOutcome {
    Deleted(CharacterAlias),
    NotFound,
}

fn mutable_key(catalog: &Catalog, alias: &str) -> Result<String> {
    let key = validate_alias(alias)?;
    let numeric = key.strip_prefix('+').unwrap_or(&key);
    ensure!(
        numeric.is_empty() || !numeric.bytes().all(|byte| byte.is_ascii_digit()),
        "数字角色 ID 不能作为自定义别名"
    );
    ensure!(key != normalize_alias("漂泊者"), "泛漂泊者名称不能修改");
    ensure!(
        catalog.builtin_alias_owner(&key).is_none(),
        "内置角色名称和别名不能修改"
    );
    Ok(key)
}

pub(crate) fn validate_resource(value: &serde_json::Value) -> Result<()> {
    ensure!(
        serde_json::to_vec(value)?.len() <= 8 * 1024 * 1024,
        "角色别名配置过大"
    );
    let rows: Vec<CharacterAlias> = serde_json::from_value(value.clone())?;
    ensure!(rows.len() <= MAX_ALIASES, "角色别名数量超出限制");
    let catalog = Catalog::bundled()?;
    let mut keys = BTreeSet::new();
    for row in rows {
        ensure!(
            mutable_key(&catalog, &row.display_alias)? == row.key
                && row.revision > 0
                && row.operator_key > 0
                && keys.insert(row.key),
            "角色别名记录无效或重复"
        );
        catalog.resolve_alias_target(&row.target)?;
    }
    Ok(())
}
async fn read(db: &impl compact_catalog::CatalogConnection) -> Result<AliasSnapshot> {
    let resource =
        compact_catalog::read_resource::<Vec<CharacterAlias>>(db, CHARACTER_ALIASES).await?;
    Ok(AliasSnapshot {
        revision: resource.revision,
        aliases: resource.value,
    })
}

impl WwRepository {
    pub async fn character_alias(&self, key: &str) -> Result<Option<CharacterAlias>> {
        let key = normalize_alias(key);
        ensure!(
            key.chars().count() <= 64 && key.len() <= 256,
            "角色别名超出限制"
        );
        Ok(read(&self.db)
            .await?
            .aliases
            .into_iter()
            .find(|a| a.key == key))
    }
    pub async fn character_alias_snapshot(&self) -> Result<AliasSnapshot> {
        read(&self.db).await
    }
    pub async fn add_character_alias(
        &self,
        owner: &ResolvedOwner,
        catalog: &Catalog,
        target: AliasTarget,
        display_alias: &str,
        _now: DateTime<Utc>,
    ) -> Result<CharacterAlias> {
        let key = mutable_key(catalog, display_alias)?;
        catalog.resolve_alias_target(&target)?;
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        tx.require_administrator(&owner.access).await?;
        let mut snapshot = read(&tx).await?;
        ensure!(
            !snapshot.aliases.iter().any(|a| a.key == key),
            "角色别名已存在"
        );
        ensure!(snapshot.aliases.len() < MAX_ALIASES, "角色别名数量超出限制");
        let alias = CharacterAlias {
            key,
            display_alias: display_alias.into(),
            target,
            revision: snapshot
                .revision
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("别名版本溢出"))?,
            operator_key: owner.key()?,
        };
        snapshot.aliases.push(alias.clone());
        snapshot.aliases.sort_by(|a, b| a.key.cmp(&b.key));
        compact_catalog::save_resource(
            &tx,
            CHARACTER_ALIASES,
            snapshot.revision,
            &snapshot.aliases,
        )
        .await?;
        tx.commit().await?;
        Ok(alias)
    }
    pub async fn delete_character_alias(
        &self,
        owner: &ResolvedOwner,
        catalog: &Catalog,
        target: AliasTarget,
        alias: &str,
        expected_row_revision: Option<i64>,
        _now: DateTime<Utc>,
    ) -> Result<AliasDeleteOutcome> {
        let key = mutable_key(catalog, alias)?;
        let target_ids = catalog.resolve_alias_target(&target)?;
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        tx.require_administrator(&owner.access).await?;
        let mut snapshot = read(&tx).await?;
        let Some(index) = snapshot.aliases.iter().position(|a| a.key == key) else {
            tx.commit().await?;
            return Ok(AliasDeleteOutcome::NotFound);
        };
        let row = &snapshot.aliases[index];
        ensure!(
            catalog.resolve_alias_target(&row.target)? == target_ids,
            "角色别名属于其他角色"
        );
        ensure!(
            expected_row_revision == Some(row.revision),
            "角色别名已变化，请重新查询"
        );
        let row = snapshot.aliases.remove(index);
        compact_catalog::save_resource(
            &tx,
            CHARACTER_ALIASES,
            snapshot.revision,
            &snapshot.aliases,
        )
        .await?;
        tx.commit().await?;
        Ok(AliasDeleteOutcome::Deleted(row))
    }
}
