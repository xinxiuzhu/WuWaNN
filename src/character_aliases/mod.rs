//! Global character names use immutable game metadata plus indexed database aliases.
pub mod command;
pub mod names;

pub use names::{AliasTarget, normalize_alias};

use crate::{
    card_import::names::NameCatalog,
    catalog::{Catalog, CatalogKind},
    database::WwRepository,
    utils::hot_data::CatalogHandle,
};
use anyhow::{Result, anyhow, ensure};
use nuono_plugin::PluginTaskScope;
use std::{sync::Arc, time::Duration};
use tokio::sync::oneshot;

#[derive(Clone)]
pub struct CharacterNameResolver {
    repository: WwRepository,
    catalog: CatalogHandle,
    tasks: Option<Arc<PluginTaskScope>>,
}

impl CharacterNameResolver {
    pub fn new(repository: WwRepository, catalog: impl Into<CatalogHandle>) -> Self {
        Self {
            repository,
            catalog: catalog.into(),
            tasks: None,
        }
    }

    pub fn with_task_scope(mut self, tasks: Arc<PluginTaskScope>) -> Self {
        self.tasks = Some(tasks);
        self
    }

    pub fn catalog(&self) -> Arc<Catalog> {
        self.catalog.get()
    }

    pub async fn target(&self, query: &str) -> Result<AliasTarget> {
        let catalog = self.catalog.get();
        if let Ok(target) = catalog.alias_target(query) {
            return Ok(target);
        }
        if let Some(target) = localized_target(&catalog, query)? {
            return Ok(target);
        }
        let key = normalize_alias(query);
        let row = self
            .lookup(key)
            .await?
            .ok_or_else(|| crate::utils::error_reply::user_error("未找到该角色，请检查角色名称"))?;
        catalog.resolve_alias_target(&row.target)?;
        Ok(row.target)
    }

    async fn lookup(&self, key: String) -> Result<Option<crate::database::CharacterAlias>> {
        let Some(tasks) = &self.tasks else {
            return self.repository.character_alias(&key).await;
        };
        let repository = self.repository.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(tasks.try_spawn("character-alias-lookup", async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(30), repository.character_alias(&key)) => {
                    result.unwrap_or_else(|_| Err(anyhow!("角色别名查询超时")))
                }
            };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("角色别名查询已取消"))?
    }

    pub async fn resolve(&self, query: &str) -> Result<Vec<u32>> {
        let catalog = self.catalog.get();
        // Future API IDs remain usable for panel refresh; creating aliases still requires
        // a known catalog entry through target(). Builtin names never consult the DB.
        if let Ok(ids) = catalog.resolve_character(query) {
            return Ok(ids);
        }
        let localized = NameCatalog::bundled(&catalog)?.resolve(CatalogKind::Character, query);
        if !localized.is_empty() {
            // Keep all variants, exactly as canonical Chinese character names do.
            return Ok(localized);
        }
        catalog.resolve_alias_target(&self.target(query).await?)
    }
}

fn localized_target(catalog: &Catalog, query: &str) -> Result<Option<AliasTarget>> {
    let ids = NameCatalog::bundled(catalog)?.resolve(CatalogKind::Character, query);
    if ids.is_empty() {
        return Ok(None);
    }
    let first = catalog
        .entry_for(CatalogKind::Character, ids[0])
        .ok_or_else(|| anyhow!("角色名称映射失效"))?;
    let target = catalog.canonical_alias_target(&first.name)?;
    ensure!(
        catalog.resolve_alias_target(&target)? == ids,
        "该多语言名称对应多个角色，请使用更明确的角色名"
    );
    // Retain the canonical multi-variant target instead of arbitrarily narrowing to one ID.
    Ok(Some(target))
}

#[cfg(test)]
mod localized_tests {
    use super::*;

    #[test]
    fn fixed_multilingual_labels_keep_canonical_targets_and_existing_alias_keys() {
        let catalog = Catalog::bundled().unwrap();
        for query in ["Changli", "長離", "장리"] {
            let target = localized_target(&catalog, query).unwrap().unwrap();
            assert_eq!(catalog.resolve_alias_target(&target).unwrap(), vec![1205]);
        }
        // Spaced English names are kept as a whole query.
        let target = localized_target(&catalog, "Xiangli Yao").unwrap().unwrap();
        assert_eq!(catalog.resolve_alias_target(&target).unwrap(), vec![1305]);
        let traveler = localized_target(&catalog, "Rover: Spectro")
            .unwrap()
            .unwrap();
        assert_eq!(
            catalog.resolve_alias_target(&traveler).unwrap(),
            vec![1501, 1502]
        );
        assert_eq!(catalog.resolve_character("光主").unwrap(), vec![1501, 1502]);
        assert_eq!(catalog.resolve_character("999999").unwrap(), vec![999999]);
        assert_eq!(normalize_alias("Straße · 测试"), "strasse测试");
        assert!(
            localized_target(&catalog, "not-a-game-character")
                .unwrap()
                .is_none()
        );
    }
}
