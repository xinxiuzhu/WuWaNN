use std::{
    collections::BTreeMap,
    io::Cursor,
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use nuono_plugin::{Bot, PluginAssets, PluginHttpClient, PluginTaskScope};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{Semaphore, oneshot},
    task::JoinSet,
};

use super::index::{
    CORE_FAMILIES, FAMILIES, MAX_FILE_BYTES, MAX_FILES, MAX_TOTAL_BYTES, ResourceFile, TopIndex,
    parse_directory, safe_path, valid_digest,
};
use super::sources::{
    DEFAULT_REPOSITORY, HttpTransport, SourceSession, SourceTransport, validate_repository,
};
use crate::{
    catalog::Catalog,
    native_delivery::{NativeNotificationTarget, managed_delivery},
};

const MAX_INDEX_BYTES: usize = 8 * 1024 * 1024;
const MANIFEST_KEY: &str = "resources/manifest-v1.json";
/// 并行下载上限：核心 7 类约 23 MiB 在 12 路并发下通常十几秒即可补齐。
const DOWNLOAD_CONCURRENCY: usize = 12;
/// 启动自动检查间隔：若本地核心清单距上次检查不足 6 小时且无缺失，启动时直接跳过网络探测。
const STARTUP_CHECK_INTERVAL_HOURS: i64 = 6;

pub type ResourceServiceHandle = Arc<Mutex<Option<Arc<ResourceService>>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceMode {
    /// 增量补齐核心 7 类渲染素材（头像/立绘/武器/声骸/技能共鸣链/怪物/材料，约 23 MiB）。
    CoreSupplement,
    /// 强制刷新核心 7 类渲染素材。
    CoreRefresh,
    /// 增量补齐全部 11 类公开素材（含攻略大图、分享底图与皮肤）。
    FullSupplement,
    /// 强制刷新全部 11 类公开素材。
    FullRefresh,
}

impl ResourceMode {
    fn families(self) -> &'static [&'static str] {
        match self {
            Self::CoreSupplement | Self::CoreRefresh => &CORE_FAMILIES,
            Self::FullSupplement | Self::FullRefresh => &FAMILIES,
        }
    }

    fn is_supplement(self) -> bool {
        matches!(self, Self::CoreSupplement | Self::FullSupplement)
    }

    pub(crate) fn scope_label(self) -> &'static str {
        match self {
            Self::CoreSupplement | Self::CoreRefresh => "核心渲染素材（7类）",
            Self::FullSupplement | Self::FullRefresh => "全部公开素材（11类）",
        }
    }
}

pub(super) use crate::utils::error_reply::UserError as ResourceUserError;

/// Only public relative paths are accepted; no player token or account is used.
#[async_trait]
pub trait ResourceApi: Send + Sync {
    async fn read(&self, relative: &str, limit: usize) -> Result<Vec<u8>>;

    /// 本次同步对应的公开仓库标识（如 `owner/repo`）。
    fn source_repo(&self) -> String {
        DEFAULT_REPOSITORY.to_owned()
    }

    /// 显式或启动自动同步拿到执行许可后建立选源会话。
    async fn begin_update(&self) -> Result<Option<Arc<dyn ResourceApi>>> {
        Ok(None)
    }
    fn image_attempts(&self) -> usize {
        1
    }
    /// Each candidate is validated by the caller before any asset is replaced.
    async fn read_image_candidate(
        &self,
        relative: &str,
        limit: usize,
        attempt: usize,
    ) -> Result<Vec<u8>> {
        ensure!(attempt == 0, "资源来源不存在");
        self.read(relative, limit).await
    }
}
struct HttpResourceApi {
    http: PluginHttpClient,
}
impl HttpResourceApi {
    fn new(http: PluginHttpClient) -> Self {
        Self { http }
    }
}
#[async_trait]
impl ResourceApi for HttpResourceApi {
    async fn read(&self, _: &str, _: usize) -> Result<Vec<u8>> {
        Err(anyhow!("资源请求必须先创建下载会话"))
    }
    fn source_repo(&self) -> String {
        DEFAULT_REPOSITORY.to_owned()
    }
    async fn begin_update(&self) -> Result<Option<Arc<dyn ResourceApi>>> {
        let repository = DEFAULT_REPOSITORY.to_owned();
        let transport: Arc<dyn SourceTransport> =
            Arc::new(HttpTransport::new(self.http.clone(), repository.clone()));
        Ok(Some(Arc::new(SelectedResourceApi {
            repository,
            session: SourceSession::select(transport).await?,
        })))
    }
}
struct SelectedResourceApi {
    repository: String,
    session: SourceSession,
}
#[async_trait]
impl ResourceApi for SelectedResourceApi {
    async fn read(&self, relative: &str, limit: usize) -> Result<Vec<u8>> {
        self.session.read_index(relative, limit).await
    }
    fn source_repo(&self) -> String {
        self.repository.clone()
    }
    fn image_attempts(&self) -> usize {
        self.session.attempts()
    }
    async fn read_image_candidate(
        &self,
        relative: &str,
        limit: usize,
        attempt: usize,
    ) -> Result<Vec<u8>> {
        self.session.read_content(relative, limit, attempt).await
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Receipt {
    keys: Vec<String>,
    bytes: usize,
    sha256: String,
    width: u32,
    height: u32,
}
#[derive(Serialize, Deserialize)]
struct Manifest {
    format_version: u32,
    source: String,
    catalog_version: String,
    checked_at: String,
    source_updated_at: Option<String>,
    /// Hashes describe the downloaded indices; they are not publisher signatures.
    index_sha256: BTreeMap<String, String>,
    files: BTreeMap<String, Receipt>,
}
impl Manifest {
    fn empty(catalog: &Catalog, source: impl Into<String>) -> Self {
        Self {
            format_version: 1,
            source: source.into(),
            catalog_version: catalog.version().into(),
            checked_at: Utc::now().to_rfc3339(),
            source_updated_at: None,
            index_sha256: BTreeMap::new(),
            files: BTreeMap::new(),
        }
    }
    fn validate(&self) -> Result<()> {
        validate_repository(&self.source)?;
        ensure!(
            self.format_version == 1
                && valid_digest(&self.catalog_version)
                && self.checked_at.len() <= 64
                && self
                    .source_updated_at
                    .as_ref()
                    .is_none_or(|v| v.len() <= 128)
                && self.index_sha256.len() <= FAMILIES.len() + 1
                && self.files.len() <= MAX_FILES,
            "本地资源清单无效"
        );
        for (key, value) in &self.index_sha256 {
            ensure!(
                (key == "root" || FAMILIES.contains(&key.as_str())) && valid_digest(value),
                "本地资源索引记录无效"
            );
        }
        for (path, receipt) in &self.files {
            ensure!(
                safe_path(path)
                    && !receipt.keys.is_empty()
                    && receipt.keys.len() <= 20
                    && receipt
                        .keys
                        .iter()
                        .all(|k| k.starts_with("resources/") && safe_path(k))
                    && (1..=MAX_FILE_BYTES).contains(&receipt.bytes)
                    && valid_digest(&receipt.sha256)
                    && receipt.width > 0
                    && receipt.height > 0,
                "本地资源文件记录无效"
            );
        }
        Ok(())
    }
}

/// A downloaded public image receipt. Consumers verify the bytes against this
/// receipt before rendering; reading the index never downloads an image.
#[derive(Clone, Debug)]
pub struct InstalledResourceImage {
    pub source_path: String,
    pub key: String,
    pub bytes: usize,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
}

async fn read_manifest(assets: &PluginAssets, tasks: &PluginTaskScope) -> Result<Option<Manifest>> {
    let path = assets.path(MANIFEST_KEY)?;
    let metadata = match tokio::fs::metadata(path).await {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(anyhow!("本地资源清单读取失败")),
        Ok(metadata) => metadata,
    };
    ensure!(
        metadata.len() <= MAX_INDEX_BYTES as u64,
        "本地资源清单超过预算"
    );
    let bytes = assets.read(MANIFEST_KEY).await?;
    ensure!(bytes.len() <= MAX_INDEX_BYTES, "本地资源清单超过预算");
    tasks
        .render("game-resource-manifest", move || {
            let manifest: Manifest = serde_json::from_slice(&bytes)?;
            manifest.validate()?;
            Ok(Some(manifest))
        })
        .await
}

/// Enumerate one installed source family from the shared resource manifest.
/// Missing resources return an empty list; malformed receipts are an error.
pub async fn installed_images(
    assets: &PluginAssets,
    tasks: &PluginTaskScope,
    family: &str,
) -> Result<Vec<InstalledResourceImage>> {
    ensure!(FAMILIES.contains(&family), "未知资源目录");
    let Some(manifest) = read_manifest(assets, tasks).await? else {
        return Ok(Vec::new());
    };
    let prefix = format!("{family}/");
    let mut images = Vec::new();
    for (source_path, receipt) in manifest.files {
        if !source_path.starts_with(&prefix) {
            continue;
        }
        for key in receipt.keys {
            images.push(InstalledResourceImage {
                source_path: source_path.clone(),
                key,
                bytes: receipt.bytes,
                sha256: receipt.sha256.clone(),
                width: receipt.width,
                height: receipt.height,
            });
        }
    }
    Ok(images)
}

#[derive(Default)]
pub struct ResourceReport {
    pub checked: usize,
    pub reused: usize,
    pub installed: usize,
    pub failed: usize,
    pub unsupported: usize,
    pub downloaded_bytes: u64,
    pub unavailable_families: Vec<&'static str>,
}
impl ResourceReport {
    pub fn message(&self) -> String {
        let mut text = format!(
            "资源处理完成：检查{}张，保留{}张，写入{}张，失败{}张；成功下载{:.1} MiB。",
            self.checked,
            self.reused,
            self.installed,
            self.failed,
            self.downloaded_bytes as f64 / 1048576.0
        );
        if self.unsupported > 0 {
            text.push_str(&format!(
                "\n另有{}个非支持图片格式文件未处理。",
                self.unsupported
            ));
        }
        if !self.unavailable_families.is_empty() {
            text.push_str(&format!(
                "\n未能读取目录：{}。",
                self.unavailable_families.join("、")
            ));
        }
        if self.failed > 0 || !self.unavailable_families.is_empty() {
            text.push_str(
                "\n已成功写入的资源保留，失败文件可用补充资源重试。更新失败时旧文件保留。",
            );
        }
        text
    }
}

pub struct ResourceService {
    assets: PluginAssets,
    catalog: crate::utils::hot_data::CatalogHandle,
    tasks: Arc<PluginTaskScope>,
    api: Arc<dyn ResourceApi>,
    admission: Arc<Semaphore>,
}
impl ResourceService {
    pub fn new(
        assets: PluginAssets,
        http: PluginHttpClient,
        catalog: impl Into<crate::utils::hot_data::CatalogHandle>,
        tasks: Arc<PluginTaskScope>,
    ) -> Arc<Self> {
        let api = Arc::new(HttpResourceApi::new(http));
        Arc::new(Self {
            assets,
            catalog: catalog.into(),
            tasks,
            api,
            admission: Arc::new(Semaphore::new(1)),
        })
    }
    #[cfg(test)]
    pub fn with_api(
        assets: PluginAssets,
        catalog: impl Into<crate::utils::hot_data::CatalogHandle>,
        tasks: Arc<PluginTaskScope>,
        api: Arc<dyn ResourceApi>,
    ) -> Arc<Self> {
        Arc::new(Self {
            assets,
            catalog: catalog.into(),
            tasks,
            api,
            admission: Arc::new(Semaphore::new(1)),
        })
    }

    /// 插件启用后与定时巡检时在后台非阻塞检查并自动补齐全部 11 类公开素材（含攻略大图与皮肤）；
    /// 若本地清单已在近 6 小时内同步且磁盘完整，则直接跳过。
    pub fn spawn_startup_sync(self: &Arc<Self>) {
        let service = self.clone();
        let _ = self.tasks.try_spawn("game-resource-startup-sync", async move {
            if !service.should_run_startup_sync().await {
                tracing::debug!("本地公开素材清单已在近期校验完整，跳过本次自动同步");
                return;
            }
            tracing::info!("开始在后台自动检查并补齐鸣潮全部公开素材（11类，增量下载）...");
            match service.update(ResourceMode::FullSupplement).await {
                Ok(report) => {
                    tracing::info!(
                        checked = report.checked,
                        reused = report.reused,
                        installed = report.installed,
                        failed = report.failed,
                        downloaded_mib = format!("{:.1}", report.downloaded_bytes as f64 / 1048576.0),
                        "鸣潮公开素材后台自动补齐完成"
                    );
                }
                Err(error) => {
                    tracing::warn!(error = %error, "鸣潮公开素材后台自动补齐未完成，稍后将自动重试");
                }
            }
        });
    }

    async fn should_run_startup_sync(&self) -> bool {
        let Ok(Some(manifest)) = read_manifest(&self.assets, &self.tasks).await else {
            return true;
        };
        let active_repo = self.api.source_repo();
        if manifest.source != active_repo
            || manifest.catalog_version != self.catalog.get().version()
        {
            return true;
        }
        if !FAMILIES
            .iter()
            .all(|fam| manifest.index_sha256.contains_key(*fam))
        {
            return true;
        }
        let checked_fresh = DateTime::parse_from_rfc3339(&manifest.checked_at)
            .ok()
            .is_some_and(|ts| {
                Utc::now().signed_duration_since(ts.with_timezone(&Utc))
                    < chrono::Duration::hours(STARTUP_CHECK_INTERVAL_HOURS)
            });
        if !checked_fresh {
            return true;
        }
        // 快速核查已记录的公开素材文件是否仍在磁盘上，避免用户清缓存后被跳过。
        for (source_path, receipt) in &manifest.files {
            let is_tracked = FAMILIES
                .iter()
                .any(|fam| source_path.starts_with(&format!("{fam}/")));
            if !is_tracked {
                continue;
            }
            for key in &receipt.keys {
                let Ok(path) = self.assets.path(key) else {
                    return true;
                };
                if !tokio::fs::metadata(&path)
                    .await
                    .is_ok_and(|meta| meta.is_file() && meta.len() == receipt.bytes as u64)
                {
                    return true;
                }
            }
        }
        false
    }

    pub async fn update(self: &Arc<Self>, mode: ResourceMode) -> Result<ResourceReport> {
        let permit = self
            .admission
            .clone()
            .try_acquire_owned()
            .map_err(|_| ResourceUserError("资源任务正在运行，请等待当前任务完成。".into()))?;
        let service = self.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("game-resource-update", async move {
            let _permit = permit;
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(1800), service.run(mode)) => {
                    result.unwrap_or_else(|_| Err(ResourceUserError("资源任务超时；已写入文件保留，可继续补充资源。".into()).into()))
                }
            };
            let _ = send.send(result);
        }), ResourceUserError("鸣潮插件已停用，资源任务未启动。".into()));
        receive
            .await
            .map_err(|_| ResourceUserError("资源任务已取消；已写入文件保留。".into()))?
    }
    async fn manifest(&self, active_repo: &str) -> Result<(Manifest, bool)> {
        let catalog = self.catalog.get();
        let loaded = match read_manifest(&self.assets, &self.tasks).await {
            Ok(Some(mut m)) if m.source == active_repo => {
                let same_catalog = m.catalog_version == catalog.version();
                m.catalog_version = catalog.version().into();
                (m, same_catalog)
            }
            Ok(Some(_)) => {
                // 切换静态资源仓库时重置索引摘要，但保留磁盘上内容相同的旧文件以便按需复用。
                (Manifest::empty(&catalog, active_repo), false)
            }
            Ok(None) | Err(_) => (Manifest::empty(&catalog, active_repo), false),
        };
        Ok(loaded)
    }
    async fn run(&self, mode: ResourceMode) -> Result<ResourceReport> {
        let api = self
            .api
            .begin_update()
            .await?
            .unwrap_or_else(|| self.api.clone());
        let active_repo = api.source_repo();
        let (mut manifest, same_catalog) = self.manifest(&active_repo).await?;
        let target_families = mode.families();
        let top_bytes = api.read("data/resource.json", MAX_INDEX_BYTES).await?;
        let root_hash = crate::utils::digest(&top_bytes);
        let top = self
            .tasks
            .render("game-resource-index", move || {
                let top: TopIndex = serde_json::from_slice(&top_bytes)?;
                top.validate()?;
                Ok(top)
            })
            .await?;

        // 快速短路：增量模式下若远端根索引与内置目录均未变化、目标目录均已完整记录且磁盘文件完好，直接更新检查时间返回。
        if mode.is_supplement()
            && same_catalog
            && manifest.index_sha256.get("root").map(String::as_str) == Some(root_hash.as_str())
            && target_families
                .iter()
                .all(|fam| manifest.index_sha256.contains_key(*fam))
        {
            let mut all_present = true;
            let mut reused = 0usize;
            for (source_path, receipt) in &manifest.files {
                let in_scope = target_families
                    .iter()
                    .any(|fam| source_path.starts_with(&format!("{fam}/")));
                if !in_scope {
                    continue;
                }
                for key in &receipt.keys {
                    let ok = match self.assets.path(key) {
                        Ok(path) => tokio::fs::metadata(&path)
                            .await
                            .is_ok_and(|meta| meta.is_file() && meta.len() == receipt.bytes as u64),
                        Err(_) => false,
                    };
                    if !ok {
                        all_present = false;
                        break;
                    }
                }
                if !all_present {
                    break;
                }
                reused += 1;
            }
            if all_present && reused > 0 {
                manifest.checked_at = Utc::now().to_rfc3339();
                manifest.validate()?;
                let bytes = serde_json::to_vec(&manifest)?;
                self.assets.replace(MANIFEST_KEY, &bytes).await?;
                return Ok(ResourceReport {
                    checked: reused,
                    reused,
                    ..ResourceReport::default()
                });
            }
        }

        let mut report = ResourceReport::default();
        let mut plans = Vec::new();
        let mut total_files = 0usize;
        let mut total_bytes = 0u64;
        let mut all_keys = std::collections::BTreeSet::new();
        // 先校验所有目标目录索引，确认合法后再开始下载与写入。
        for &family in target_families {
            if !top.directories.iter().any(|name| name == family) {
                report.unavailable_families.push(family);
                continue;
            }
            let bytes = match api
                .read(&format!("data/resource/{family}.json"), MAX_INDEX_BYTES)
                .await
            {
                Ok(bytes) => bytes,
                Err(_) => {
                    report.unavailable_families.push(family);
                    continue;
                }
            };
            let index_hash = crate::utils::digest(&bytes);
            let catalog = self.catalog.get();
            let (files, unsupported) = self
                .tasks
                .render("game-resource-directory", move || {
                    parse_directory(&bytes, family, &catalog)
                })
                .await?;
            total_files += files.len();
            for file in &files {
                total_bytes = total_bytes
                    .checked_add(file.size as u64)
                    .ok_or_else(|| anyhow!("资源总大小溢出"))?;
                ensure!(
                    file.keys.iter().all(|key| all_keys.insert(key.clone())),
                    "不同资源目录指向同一文件"
                );
            }
            ensure!(
                total_files <= MAX_FILES && total_bytes <= MAX_TOTAL_BYTES,
                "资源总量超过本次任务预算"
            );
            report.unsupported += unsupported;
            plans.push((family, index_hash, files));
        }
        ensure!(!plans.is_empty(), "没有可用的资源目录，本次未替换资源。");
        manifest.index_sha256.insert("root".into(), root_hash);
        for &missing_family in &report.unavailable_families {
            manifest.index_sha256.remove(missing_family);
        }
        manifest.source_updated_at = top.last_updated;
        manifest.catalog_version = self.catalog.get().version().into();

        // 仅清理本次同步范围内已下线的条目，保留未同步的扩展目录（如之前下载过的 guide）清单记录。
        let synced_prefixes: Vec<String> = plans.iter().map(|(f, _, _)| format!("{f}/")).collect();
        let planned = plans
            .iter()
            .flat_map(|(_, _, files)| files.iter().map(|file| file.source_path.as_str()))
            .collect::<std::collections::BTreeSet<_>>();
        manifest.files.retain(|path, _| {
            let in_synced_family = synced_prefixes.iter().any(|p| path.starts_with(p));
            !in_synced_family || planned.contains(path.as_str())
        });

        let permits = Arc::new(Semaphore::new(DOWNLOAD_CONCURRENCY));
        for (family, index_hash, files) in plans {
            let previous_failures = report.failed;
            let mut join_set = JoinSet::new();
            for file in files {
                let previous = manifest.files.get(&file.source_path).cloned();
                let api = api.clone();
                let assets = self.assets.clone();
                let tasks = self.tasks.clone();
                let permits = permits.clone();
                join_set.spawn(async move {
                    let Ok(_permit) = permits.acquire_owned().await else {
                        return (file.source_path, Err(anyhow!("下载并发通道已关闭")));
                    };
                    let source_path = file.source_path.clone();
                    let result =
                        process_one_file(&assets, &tasks, &api, &file, mode, previous.as_ref())
                            .await;
                    (source_path, result)
                });
            }
            while let Some(joined) = join_set.join_next().await {
                report.checked += 1;
                match joined {
                    Ok((source_path, Ok((receipt, downloaded)))) => {
                        if downloaded {
                            report.installed += 1;
                            report.downloaded_bytes += receipt.bytes as u64;
                        } else {
                            report.reused += 1;
                        }
                        manifest.files.insert(source_path, receipt);
                    }
                    Ok((_, Err(_))) | Err(_) => {
                        report.failed += 1;
                    }
                }
            }
            if report.failed > previous_failures {
                // 目录内有文件失败时不写入该目录的完成摘要，确保下次增量补齐会继续重试缺失文件。
                manifest.index_sha256.remove(family);
                tracing::warn!(
                    family,
                    failed = report.failed - previous_failures,
                    "部分公开资源处理失败，保留已有文件"
                );
            } else {
                manifest.index_sha256.insert(family.into(), index_hash);
            }
            manifest.checked_at = Utc::now().to_rfc3339();
            manifest.validate()?;
            let bytes = serde_json::to_vec(&manifest)?;
            ensure!(bytes.len() <= MAX_INDEX_BYTES, "本地资源清单超过预算");
            self.assets.replace(MANIFEST_KEY, &bytes).await?;
        }
        Ok(report)
    }
    pub async fn notify(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        message: String,
    ) -> Result<()> {
        managed_delivery(
            &self.tasks,
            "game-resource-result",
            async move {
                bot.send_native_routed_notify(&target.route, &target.target, message)
                    .await?;
                Ok(())
            },
            None,
        )
        .await
    }
}

async fn process_one_file(
    assets: &PluginAssets,
    tasks: &Arc<PluginTaskScope>,
    api: &Arc<dyn ResourceApi>,
    file: &ResourceFile,
    mode: ResourceMode,
    previous: Option<&Receipt>,
) -> Result<(Receipt, bool)> {
    if mode.is_supplement() {
        if let Some(receipt) = previous
            && receipt.keys == file.keys
            && receipt.bytes == file.size
            && file
                .publisher_sha256
                .as_ref()
                .is_none_or(|sha| sha == &receipt.sha256)
        {
            let mut valid = true;
            for key in &file.keys {
                match assets.read(key).await {
                    Ok(bytes) if bytes.len() == receipt.bytes => {
                        let sha = tasks
                            .render("game-resource-cache-hash", move || {
                                Ok(crate::utils::digest(&bytes))
                            })
                            .await?;
                        if sha != receipt.sha256 {
                            valid = false;
                            break;
                        }
                    }
                    _ => {
                        valid = false;
                        break;
                    }
                }
            }
            if valid {
                return Ok((receipt.clone(), false));
            }
        }
        // 已落盘文件若大小与校验一致，直接复用并补齐清单记录。
        if previous.is_none()
            && let Ok(bytes) = assets.read(&file.keys[0]).await
            && bytes.len() == file.size
        {
            let owned = bytes.to_vec();
            let expected = file.publisher_sha256.clone();
            if let Ok(receipt) = tasks
                .render("game-resource-existing-image", move || {
                    validate_image(&owned, expected.as_deref())
                })
                .await
            {
                for key in file.keys.iter().skip(1) {
                    assets.replace(key, &bytes).await?;
                }
                return Ok((
                    Receipt {
                        keys: file.keys.clone(),
                        ..receipt
                    },
                    false,
                ));
            }
        }
    }
    let mut accepted = None;
    for attempt in 0..api.image_attempts().clamp(1, 6) {
        let Ok(bytes) = api
            .read_image_candidate(
                &format!("data/resource/{}", file.source_path),
                file.size,
                attempt,
            )
            .await
        else {
            continue;
        };
        if bytes.len() != file.size {
            continue;
        }
        let bytes: Arc<[u8]> = bytes.into();
        let expected = file.publisher_sha256.clone();
        let owned = bytes.clone();
        let checked = tasks
            .render("game-resource-image-check", move || {
                validate_image(&owned, expected.as_deref())
            })
            .await;
        if let Ok(receipt) = checked {
            accepted = Some((bytes, receipt));
            break;
        }
    }
    let (bytes, receipt) = accepted.ok_or_else(|| anyhow!("同版公开资源来源均未返回有效图片"))?;
    for key in &file.keys {
        assets.replace(key, &bytes).await?;
    }
    Ok((
        Receipt {
            keys: file.keys.clone(),
            ..receipt
        },
        true,
    ))
}

fn validate_image(bytes: &[u8], expected: Option<&str>) -> Result<Receipt> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_FILE_BYTES,
        "资源图片大小无效"
    );
    let sha256 = crate::utils::digest(bytes);
    ensure!(
        expected.is_none_or(|value| value == sha256),
        "资源图片摘要与发布索引不一致"
    );
    let format = image::guess_format(bytes)?;
    ensure!(
        matches!(
            format,
            image::ImageFormat::Png
                | image::ImageFormat::Jpeg
                | image::ImageFormat::WebP
                | image::ImageFormat::Gif
        ),
        "资源实际内容不是支持的图片"
    );
    let (width, height) =
        image::ImageReader::with_format(Cursor::new(bytes), format).into_dimensions()?;
    ensure!(
        width > 0
            && width <= 8192
            && height > 0
            && height <= 65535
            && u64::from(width) * u64::from(height) <= 32_000_000,
        "资源图片像素超过预算"
    );
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(65535);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    reader.decode()?;
    Ok(Receipt {
        keys: Vec::new(),
        bytes: bytes.len(),
        sha256,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn tiny_png(rgb: [u8; 3]) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
        let mut buf = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut buf, image::ImageFormat::Png)
            .expect("编码测试 PNG 失败");
        buf.into_inner()
    }

    struct MockResourceApi {
        repo: String,
        blobs: Mutex<BTreeMap<String, Vec<u8>>>,
        image_reads: AtomicUsize,
    }

    impl MockResourceApi {
        fn new(repo: &str) -> Self {
            Self {
                repo: repo.to_owned(),
                blobs: Mutex::new(BTreeMap::new()),
                image_reads: AtomicUsize::new(0),
            }
        }

        fn insert(&self, path: impl Into<String>, bytes: Vec<u8>) {
            self.blobs
                .lock()
                .expect("测试锁异常")
                .insert(path.into(), bytes);
        }

        fn remove(&self, path: &str) {
            self.blobs.lock().expect("测试锁异常").remove(path);
        }

        fn reads(&self) -> usize {
            self.image_reads.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl ResourceApi for MockResourceApi {
        fn source_repo(&self) -> String {
            self.repo.clone()
        }

        async fn read(&self, relative: &str, _limit: usize) -> Result<Vec<u8>> {
            if !relative.ends_with(".json") {
                self.image_reads.fetch_add(1, Ordering::SeqCst);
            }
            self.blobs
                .lock()
                .expect("测试锁异常")
                .get(relative)
                .cloned()
                .ok_or_else(|| anyhow!("模拟资源不存在: {relative}"))
        }
    }

    fn dir_json(entries: &[(&str, &str, &[u8])]) -> Vec<u8> {
        let items: Vec<serde_json::Value> = entries
            .iter()
            .map(|(name, path, bytes)| {
                serde_json::json!({
                    "name": name,
                    "path": path,
                    "size": bytes.len(),
                    "sha256": crate::utils::digest(bytes),
                })
            })
            .collect();
        serde_json::to_vec(&serde_json::json!({ "files": items })).expect("构造目录索引失败")
    }

    fn setup_full_mock_api(repo: &str) -> Arc<MockResourceApi> {
        let api = Arc::new(MockResourceApi::new(repo));
        let root = serde_json::to_vec(&serde_json::json!({
            "directories": FAMILIES,
            "last_updated": "2026-12-22T00:00:00Z"
        }))
        .expect("构造根索引失败");
        api.insert("data/resource.json", root);

        let avatar = tiny_png([240, 80, 80]);
        let weapon = tiny_png([80, 240, 80]);
        let pile = tiny_png([80, 80, 240]);
        let chain = tiny_png([240, 240, 80]);
        let echo = tiny_png([80, 240, 240]);
        let monster = tiny_png([240, 80, 240]);
        let material = tiny_png([160, 160, 160]);
        let guide = tiny_png([200, 120, 40]);

        api.insert(
            "data/resource/waves_avatar.json",
            dir_json(&[(
                "role_head_1311.png",
                "waves_avatar/role_head_1311.png",
                &avatar,
            )]),
        );
        api.insert("data/resource/waves_avatar/role_head_1311.png", avatar);

        api.insert(
            "data/resource/waves_weapon.json",
            dir_json(&[(
                "weapon_21020015.png",
                "waves_weapon/weapon_21020015.png",
                &weapon,
            )]),
        );
        api.insert("data/resource/waves_weapon/weapon_21020015.png", weapon);

        api.insert(
            "data/resource/role_pile.json",
            dir_json(&[("role_pile_1311.png", "role_pile/role_pile_1311.png", &pile)]),
        );
        api.insert("data/resource/role_pile/role_pile_1311.png", pile);

        api.insert(
            "data/resource/role_detail.json",
            dir_json(&[("chain_1.png", "role_detail/chains/1304/chain_1.png", &chain)]),
        );
        api.insert("data/resource/role_detail/chains/1304/chain_1.png", chain);

        api.insert(
            "data/resource/phantom.json",
            dir_json(&[("phantom_6000048.png", "phantom/phantom_6000048.png", &echo)]),
        );
        api.insert("data/resource/phantom/phantom_6000048.png", echo);

        api.insert(
            "data/resource/monster.json",
            dir_json(&[("monster_1001.png", "monster/monster_1001.png", &monster)]),
        );
        api.insert("data/resource/monster/monster_1001.png", monster);

        api.insert(
            "data/resource/material.json",
            dir_json(&[(
                "material_41100021.png",
                "material/material_41100021.png",
                &material,
            )]),
        );
        api.insert("data/resource/material/material_41100021.png", material);

        api.insert(
            "data/resource/guide.json",
            dir_json(&[("1304.png", "guide/XMu/1304.png", &guide)]),
        );
        api.insert("data/resource/guide/XMu/1304.png", guide);

        for empty_fam in ["waves_circle_avatar", "share", "skin"] {
            api.insert(format!("data/resource/{empty_fam}.json"), dir_json(&[]));
        }
        api
    }

    #[tokio::test]
    async fn core_sync_downloads_seven_families_short_circuits_and_preserves_guide() {
        let root =
            std::env::temp_dir().join(format!("ww-resource-core-sync-{}", uuid::Uuid::new_v4()));
        let assets = PluginAssets::new(&root, PluginHttpClient::new());
        let catalog = Catalog::bundled().expect("加载目录失败");
        let tasks = Arc::new(PluginTaskScope::new("test-resource"));
        let api = setup_full_mock_api(DEFAULT_REPOSITORY);
        let service =
            ResourceService::with_api(assets.clone(), catalog.clone(), tasks.clone(), api.clone());

        // 1. 先跑全量同步安装 guide 与全部核心素材
        let full = service
            .update(ResourceMode::FullSupplement)
            .await
            .expect("全量同步失败");
        assert_eq!(full.installed, 8);
        assert_eq!(full.failed, 0);
        assert_eq!(
            installed_images(&assets, &tasks, "guide")
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(
            assets
                .path("resources/avatar/avatar_1311.png")
                .unwrap()
                .exists()
        );
        assert!(
            assets
                .path("resources/material/material_41100021.png")
                .unwrap()
                .exists()
        );
        assert!(
            assets
                .path("resources/monster/monster_1001.png")
                .unwrap()
                .exists()
        );

        // 2. 再跑核心增量同步：应命中根索引短路（0 次图片下载），且保留 guide 清单记录
        let reads_before = api.reads();
        let core = service
            .update(ResourceMode::CoreSupplement)
            .await
            .expect("核心同步失败");
        assert_eq!(core.installed, 0);
        assert_eq!(core.reused, 7);
        assert_eq!(api.reads(), reads_before);
        assert_eq!(
            installed_images(&assets, &tasks, "guide")
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(!service.should_run_startup_sync().await);

        // 3. 切换为自建静态资源仓库后：触发重新校验，并直接复用磁盘上摘要一致的旧文件（0 次重新下载）
        let custom_api = setup_full_mock_api("xinxiuzhu/wuwann-static-assets");
        let custom_service =
            ResourceService::with_api(assets.clone(), catalog, tasks.clone(), custom_api.clone());
        assert!(custom_service.should_run_startup_sync().await);
        let switched = custom_service
            .update(ResourceMode::CoreSupplement)
            .await
            .expect("切仓增量同步失败");
        assert_eq!(switched.installed, 0);
        assert_eq!(switched.reused, 7);
        assert_eq!(custom_api.reads(), 0);
        assert!(!custom_service.should_run_startup_sync().await);

        tasks.shutdown().await;
        let _ = tokio::fs::remove_dir_all(root).await;
    }

    #[tokio::test]
    async fn partial_failure_is_not_masked_by_short_circuit_and_retries_cleanly() {
        let root =
            std::env::temp_dir().join(format!("ww-resource-retry-sync-{}", uuid::Uuid::new_v4()));
        let assets = PluginAssets::new(&root, PluginHttpClient::new());
        let catalog = Catalog::bundled().expect("加载目录失败");
        let tasks = Arc::new(PluginTaskScope::new("test-resource-retry"));
        let api = setup_full_mock_api(DEFAULT_REPOSITORY);

        // 先人为移除一张图片，制造单文件下载失败
        let saved = api
            .blobs
            .lock()
            .expect("测试锁异常")
            .get("data/resource/monster/monster_1001.png")
            .cloned()
            .unwrap();
        api.remove("data/resource/monster/monster_1001.png");

        let service =
            ResourceService::with_api(assets.clone(), catalog, tasks.clone(), api.clone());
        let first = service
            .update(ResourceMode::CoreSupplement)
            .await
            .expect("首次同步失败");
        assert_eq!(first.installed, 6);
        assert_eq!(first.failed, 1);
        // 有失败目录时，启动自动补齐判定必须仍为 true
        assert!(service.should_run_startup_sync().await);

        // 恢复缺失文件后再次核心增量同步：必须补齐缺失的 1 张，其余 6 张全部复用
        api.insert("data/resource/monster/monster_1001.png", saved);
        let second = service
            .update(ResourceMode::CoreSupplement)
            .await
            .expect("重试同步失败");
        assert_eq!(second.installed, 1);
        assert_eq!(second.reused, 6);
        assert_eq!(second.failed, 0);
        assert!(!service.should_run_startup_sync().await);

        tasks.shutdown().await;
        let _ = tokio::fs::remove_dir_all(root).await;
    }
}
