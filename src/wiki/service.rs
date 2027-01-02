use super::{model::WikiArchiveHandle, monster::MonsterArchive};
use crate::{
    catalog::{Catalog, CatalogKind},
    character_aliases::{CharacterNameResolver, normalize_alias},
    graphics::CardRenderer,
    render::{PageRangeError, RenderedPage, ReportDocument},
    utils::hot_data::CatalogHandle,
};
use anyhow::{Result, anyhow, ensure};
use nuono_plugin::{PluginAssets, PluginTaskScope};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::oneshot;

pub type WikiServiceHandle = Arc<Mutex<Option<Arc<WikiService>>>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WikiQuery {
    Skills(String),
    Chains(String),
    Entry(String),
    Guide(String),
    Weapons(Option<String>),
    Sonatas,
    Sonata(String),
    Echoes(Option<String>),
    /// Minimum source monster rarity (0..=3), not a page number.
    Resistances(u8),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WikiRequest {
    pub query: WikiQuery,
    pub page: usize,
}

pub use crate::utils::error_reply::UserError as WikiUserError;

fn user_error(message: impl Into<String>) -> anyhow::Error {
    WikiUserError(message.into()).into()
}

pub struct WikiService {
    catalog: CatalogHandle,
    names: Arc<CharacterNameResolver>,
    archive: Arc<WikiArchiveHandle>,
    monsters: Arc<MonsterArchive>,
    renderer: Arc<CardRenderer>,
    tasks: Arc<PluginTaskScope>,
    assets: Mutex<Option<PluginAssets>>,
}

impl WikiService {
    pub async fn new(
        catalog: impl Into<CatalogHandle>,
        names: Arc<CharacterNameResolver>,
        renderer: Arc<CardRenderer>,
        tasks: Arc<PluginTaskScope>,
    ) -> Result<Arc<Self>> {
        let monsters = tasks
            .render("wiki-monster-projection", MonsterArchive::bundled)
            .await?;
        Self::with_monsters(catalog, names, renderer, tasks, monsters).await
    }

    pub async fn with_monsters(
        catalog: impl Into<CatalogHandle>,
        names: Arc<CharacterNameResolver>,
        renderer: Arc<CardRenderer>,
        tasks: Arc<PluginTaskScope>,
        monsters: Arc<MonsterArchive>,
    ) -> Result<Arc<Self>> {
        let catalog = catalog.into();
        let archive = WikiArchiveHandle::new(catalog.clone(), tasks.clone());
        Ok(Arc::new(Self {
            catalog,
            names,
            archive,
            monsters,
            renderer,
            tasks,
            assets: Mutex::new(None),
        }))
    }

    fn current_catalog(&self) -> Arc<Catalog> {
        self.catalog.get()
    }

    /// Attach only the host-managed disposable public image store.
    pub fn with_assets(self: Arc<Self>, assets: PluginAssets) -> Arc<Self> {
        *self.assets.lock().unwrap_or_else(|p| p.into_inner()) = Some(assets);
        self
    }

    pub async fn query(self: &Arc<Self>, request: WikiRequest) -> Result<RenderedPage> {
        if !(1..=128).contains(&request.page) {
            return Err(user_error("图鉴页码必须在 1–128 之间"));
        }
        let service = self.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("public-wiki-query", async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(60), service.run(request)) => {
                    result.unwrap_or_else(|_| Err(user_error("图鉴处理超时，请选择单页重试")))
                }
            };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("图鉴操作已取消"))?
    }

    pub async fn query_all_guides(self: &Arc<Self>, name: String) -> Result<Vec<RenderedPage>> {
        let service = self.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("public-wiki-guide-all", async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(90), service.run_all_guides(&name)) => {
                    result.unwrap_or_else(|_| Err(user_error("攻略图片读取超时，请稍后重试")))
                }
            };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("攻略查询已取消"))?
    }

    /// Delivery shares the plugin lifetime with lookup and rendering, including
    /// replies to invalid names or pages. Dropping the caller cancels the send.
    pub async fn send<F>(&self, delivery: F) -> Result<()>
    where
        F: std::future::Future<Output = Result<()>> + Send + 'static,
    {
        let (mut send, receive) = oneshot::channel();
        ensure!(
            self.tasks.try_spawn("public-wiki-delivery", async move {
                let result = tokio::select! {
                    biased;
                    _ = send.closed() => return,
                    result = tokio::time::timeout(Duration::from_secs(120), delivery) => {
                        result.unwrap_or_else(|_| Err(anyhow!("图鉴发送未能确认完成")))
                    }
                };
                let _ = send.send(result);
            }),
            "鸣潮插件已停用"
        );
        receive.await.map_err(|_| anyhow!("图鉴发送已取消"))?
    }

    async fn resolve_guide_target(&self, name: &str) -> Result<(PluginAssets, String)> {
        Self::validate_query(name)?;
        if normalize_alias(name) == normalize_alias("漂泊者") {
            return Err(user_error("请明确漂泊者元素，例如光主、暗主、风主或雷主"));
        }
        let ids = self
            .names
            .resolve(name)
            .await
            .map_err(|_| user_error("未找到攻略对应角色，请检查角色名称"))?;
        let catalog = self.current_catalog();
        let names: std::collections::BTreeSet<_> = ids
            .iter()
            .filter_map(|id| {
                catalog
                    .entry("characters", &id.to_string())
                    .map(|entry| entry.name.clone())
            })
            .collect();
        if names.len() != 1 || ids.is_empty() {
            return Err(user_error("角色别名对应多种角色，请使用更明确的角色名称"));
        }
        let character = names.into_iter().next().expect("one canonical character");
        let assets = self
            .assets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| user_error("公共攻略资源尚未初始化"))?;
        Ok((assets, character))
    }

    async fn run_all_guides(&self, name: &str) -> Result<Vec<RenderedPage>> {
        let (assets, character) = self.resolve_guide_target(name).await?;
        super::guide::all_pages(&assets, &self.tasks, &character).await
    }

    async fn run(&self, request: WikiRequest) -> Result<RenderedPage> {
        if let WikiQuery::Guide(name) = &request.query {
            let (assets, character) = self.resolve_guide_target(name).await?;
            return super::guide::page(&assets, &self.tasks, &character, request.page).await;
        }
        let document = self.document(&request.query).await?;
        self.renderer
            .wiki_page(document, request.page)
            .await
            .map_err(|error| {
                if let Some(page) = error.downcast_ref::<PageRangeError>() {
                    user_error(page.to_string())
                } else {
                    error
                }
            })
    }

    fn validate_query(query: &str) -> Result<()> {
        if query.len() > 256 || query.chars().count() > 64 || normalize_alias(query).is_empty() {
            return Err(user_error("图鉴名称不能为空，且最多 64 个字符、256 字节"));
        }
        Ok(())
    }

    fn validate_entry_query(query: &str) -> Result<()> {
        use crate::character_aliases::names::{MAX_ALIAS_BYTES, MAX_ALIAS_CHARACTERS};
        const SUFFIX: &str = "专武";
        if query.len() > MAX_ALIAS_BYTES + SUFFIX.len()
            || query.chars().count() > MAX_ALIAS_CHARACTERS + SUFFIX.chars().count()
        {
            return Err(user_error(
                "图鉴名称过长；角色别名最多 64 个字符、256 字节，专武后缀另计",
            ));
        }
        let key = normalize_alias(query);
        if let Some(character) = key.strip_suffix(SUFFIX) {
            Self::validate_query(character)
        } else {
            Self::validate_query(query)
        }
    }

    async fn character_document(&self, query: &str, chains: bool) -> Result<ReportDocument> {
        Self::validate_query(query)?;
        if normalize_alias(query) == normalize_alias("漂泊者") {
            return Err(user_error("请明确漂泊者元素，例如光主、暗主、风主或雷主"));
        }
        let ids = self.names.resolve(query).await.map_err(|error| {
            tracing::debug!(%error, "公共图鉴角色名称未能解析");
            user_error("未找到已收录的角色，请检查角色名称")
        })?;
        let Some(&first) = ids.first() else {
            return Err(user_error("未找到已收录的角色"));
        };
        let catalog = self.current_catalog();
        let reference = catalog
            .entry("characters", &first.to_string())
            .ok_or_else(|| user_error("当前静态目录尚未收录该角色"))?;
        if ids.iter().any(|id| {
            catalog
                .entry("characters", &id.to_string())
                .is_none_or(|entry| entry.data != reference.data)
        }) {
            let candidates = ids
                .iter()
                .filter_map(|id| {
                    catalog
                        .entry_for(CatalogKind::Character, *id)
                        .map(|entry| entry.name.as_str())
                })
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>();
            return Err(user_error(if candidates.is_empty() {
                "这些角色形态资料不同，请指定更明确的角色名".into()
            } else {
                format!(
                    "这些角色形态资料不同，请指定具体角色名：{}",
                    candidates.join("、")
                )
            }));
        }
        let archive = self.archive.get().await?;
        let document = if chains {
            archive.chains(first)?
        } else {
            archive.skills(first)?
        };
        Ok(document)
    }

    fn one_entry(&self, kind: CatalogKind, query: &str) -> Result<u32> {
        Self::validate_query(query)?;
        let catalog = self.current_catalog();
        let ids = catalog
            .resolve_entry(kind, query)
            .map_err(|_| user_error("未找到已收录的图鉴名称"))?;
        match ids.as_slice() {
            [id] => Ok(*id),
            _ => {
                let candidates = ids
                    .iter()
                    .filter_map(|id| {
                        catalog
                            .entry_for(kind, *id)
                            .map(|entry| entry.name.as_str())
                    })
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect::<Vec<_>>();
                Err(user_error(if candidates.is_empty() {
                    "图鉴名称有多个候选，请输入更完整的名称".into()
                } else {
                    format!("图鉴名称有多个候选，请明确输入：{}", candidates.join("、"))
                }))
            }
        }
    }

    fn sonata_id(&self, query: &str) -> Result<u32> {
        Self::validate_query(query)?;
        if let Ok(id) = self.one_entry(CatalogKind::Sonata, query) {
            return Ok(id);
        }
        let key = normalize_alias(query);
        // Only set filters accept an unambiguous name keyword. Weapons and
        // characters never guess from substrings (e.g. 卡专武 / 贝专武).
        let catalog = self.current_catalog();
        let candidates: Vec<_> = catalog
            .iter_entries(CatalogKind::Sonata)
            .into_iter()
            .filter(|(_, entry)| normalize_alias(&entry.name).contains(&key))
            .collect();
        match candidates.as_slice() {
            [(id, _)] => Ok(*id),
            [] => Err(user_error("未找到套装，请使用标准名称、别名或真实套装 ID")),
            _ => Err(user_error(format!(
                "套装关键词有多个候选：{}；请使用完整名称",
                candidates
                    .iter()
                    .map(|(_, entry)| entry.name.as_str())
                    .collect::<Vec<_>>()
                    .join("、")
            ))),
        }
    }

    async fn document(&self, query: &WikiQuery) -> Result<ReportDocument> {
        match query {
            WikiQuery::Guide(_) => Err(user_error("攻略图片需通过公共资源入口查询")),
            WikiQuery::Skills(name) => self.character_document(name, false).await,
            WikiQuery::Chains(name) => self.character_document(name, true).await,
            WikiQuery::Entry(name) => {
                Self::validate_entry_query(name)?;
                if let Ok(id) = self.one_entry(CatalogKind::Weapon, name) {
                    return self.archive.get().await?.weapon(id);
                }
                let key = normalize_alias(name);
                if let Some(character) = key.strip_suffix("专武") {
                    let ids = self.names.resolve(character).await.map_err(|_| {
                        user_error("未找到角色专武，请使用明确角色名称或完整武器名称")
                    })?;
                    let id = self.current_catalog().signature_weapon(&ids).map_err(|_| {
                        user_error("这些角色形态尚无共同且明确的专武，请使用完整武器名称")
                    })?;
                    return self.archive.get().await?.weapon(id);
                }
                if let Ok(id) = self.one_entry(CatalogKind::Echo, name) {
                    return self.archive.get().await?.echo(id);
                }
                Err(user_error(
                    "未找到武器或声骸图鉴，请检查名称、别名或使用已收录 ID",
                ))
            }
            WikiQuery::Weapons(name) => {
                if let Some(name) = name {
                    Self::validate_query(name)?;
                }
                let kind = name
                    .as_ref()
                    .map(|name| match normalize_alias(name).as_str() {
                        "长刃" => Ok(1),
                        "迅刀" => Ok(2),
                        "佩枪" => Ok(3),
                        "臂铠" => Ok(4),
                        "音感仪" => Ok(5),
                        _ => Err(user_error("武器类型可选：长刃、迅刀、佩枪、臂铠、音感仪")),
                    })
                    .transpose()?;
                self.archive.get().await?.weapons_list(kind)
            }
            WikiQuery::Sonatas => self.archive.get().await?.sonatas_list(),
            WikiQuery::Sonata(name) => {
                let id = self.sonata_id(name)?;
                self.archive.get().await?.sonata(id)
            }
            WikiQuery::Echoes(name) => {
                let sonata = name.as_ref().map(|name| self.sonata_id(name)).transpose()?;
                self.archive.get().await?.echoes_list(sonata)
            }
            WikiQuery::Resistances(minimum_rarity) => {
                if *minimum_rarity > 3 {
                    return Err(user_error("抗性表最低稀有度必须在 0–3 之间"));
                }
                self.monsters.document(*minimum_rarity)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signature_suffix_does_not_consume_the_valid_alias_character_or_utf8_budget() {
        for prefix in ["甲".repeat(64), "🚀".repeat(64)] {
            assert!(WikiService::validate_entry_query(&format!("{prefix}专武")).is_ok());
        }
        for query in [
            format!("{}专武", "甲".repeat(65)),
            format!("{}专武", "🚀".repeat(65)),
            "甲".repeat(65),
            "专武".into(),
        ] {
            assert!(WikiService::validate_entry_query(&query).is_err());
        }
    }
}
