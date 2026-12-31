//! Public calendar art is read locally during queries. Only explicit management
//! refreshes download approved public CDN URLs, without player credentials.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use anyhow::{Result, anyhow, ensure};
use chrono::{DateTime, Utc};
use nuono_plugin::{PluginAssets, PluginHttpClient, PluginTaskScope};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use super::service::ContentUserError;
use crate::{
    integrations::public_content::{
        calendar::{CalendarModuleContent, CalendarSnapshot},
        pools::PoolRecord,
    },
    up::{PoolKind, PoolQuery},
};

const MANIFEST_KEY: &str = "public_content/artwork/manifest-v1.json";
const MAX_MANIFEST: usize = 1024 * 1024;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_RECEIPTS: usize = 512;
const MAX_STORED_BYTES: usize = 128 * 1024 * 1024;
#[cfg(test)]
const MAX_GALLERY: usize = 512;
#[cfg(test)]
pub(crate) const PER_PAGE: usize = 4;

pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn error(message: &str) -> anyhow::Error {
    ContentUserError(message.into()).into()
}

/// The fixed source includes this exact CDN in up/model.py.
/// Unknown hosts, signed URLs and user-provided destinations are not accepted.
fn approved_url(raw: &str) -> Result<String> {
    ensure!(
        raw.len() <= 2048 && !raw.chars().any(char::is_control),
        "公开图片地址无效"
    );
    let url = reqwest::Url::parse(raw)?;
    ensure!(
        url.scheme() == "https"
            && url.host_str() == Some("prod-alicdn-community.kurobbs.com")
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none(),
        "公开图片来源不在允许范围"
    );
    let path = url.path().to_ascii_lowercase();
    ensure!(
        [".png", ".jpg", ".jpeg", ".webp"]
            .iter()
            .any(|suffix| path.ends_with(suffix))
            && !path.contains("%2f")
            && !path.contains("%5c"),
        "公开图片路径无效"
    );
    for (name, value) in url.query_pairs() {
        ensure!(
            name == "x-oss-process"
                && value.len() <= 256
                && value.starts_with("image/")
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/_,.-".contains(&b)),
            "公开图片参数不在允许范围"
        );
    }
    Ok(url.to_string())
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone)]
enum Source {
    Local(&'static str),
    Remote(String),
}
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone)]
struct Candidate {
    source: Source,
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct ArtworkPlan {
    candidates: Vec<Candidate>,
    pub refresh_command: &'static str,
}
impl ArtworkPlan {
    pub(crate) fn calendar(snapshot: &CalendarSnapshot) -> Self {
        let mut candidates = Vec::new();
        let mut banners: Vec<_> = snapshot.content.banner.iter().flatten().collect();
        banners.sort_by_key(|banner| {
            if banner
                .describe
                .as_deref()
                .is_some_and(|s| s.contains("版本PV"))
            {
                0
            } else if banner
                .describe
                .as_deref()
                .is_some_and(|s| s.contains("版本"))
            {
                1
            } else {
                2
            }
        });
        for banner in banners {
            if let Some(url) = &banner.url {
                candidates.push(Candidate {
                    source: Source::Remote(url.clone()),
                });
            }
        }
        for module in snapshot.content.side_modules.iter().flatten() {
            match &module.content {
                Some(CalendarModuleContent::Activities(items)) => {
                    for item in items {
                        if let Some(url) = &item.content_url {
                            candidates.push(Candidate {
                                source: Source::Remote(url.clone()),
                            });
                        }
                    }
                }
                Some(CalendarModuleContent::Tabs(tabs)) => {
                    for tab in tabs.tabs.iter().flatten() {
                        for item in tab.imgs.iter().flatten() {
                            if let Some(url) = &item.img {
                                candidates.push(Candidate {
                                    source: Source::Remote(url.clone()),
                                });
                            }
                        }
                    }
                }
                None => {}
            }
        }
        for name in ["tower.png", "shenhai.png", "matrix.png"] {
            candidates.push(Candidate {
                source: Source::Local(name),
            });
        }
        Self {
            candidates,
            refresh_command: "ww刷新日历图片",
        }
    }
    pub(crate) fn pools(records: &[PoolRecord], query: PoolQuery, now: DateTime<Utc>) -> Self {
        let mut candidates = Vec::new();
        for pool in records {
            let kind = pool.pool_type.as_deref().and_then(|s| {
                match (s.contains("角色"), s.contains("武器")) {
                    (true, false) => Some(PoolKind::Characters),
                    (false, true) => Some(PoolKind::Weapons),
                    _ => None,
                }
            });
            if kind != Some(query.kind) || pool.ends_at.is_some_and(|end| end <= now) {
                continue;
            }
            // 缺少起止时间不足以确定当前或下期卡池
            if pool.starts_at.is_none() && pool.ends_at.is_none() {
                continue;
            }
            let Some(url) = &pool.image_url else {
                continue;
            };
            candidates.push(Candidate {
                source: Source::Remote(url.clone()),
            });
        }
        Self {
            candidates,
            refresh_command: if query.kind == PoolKind::Characters {
                "ww刷新角色卡池图片"
            } else {
                "ww刷新武器卡池图片"
            },
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    sha256: String,
    bytes: usize,
    width: u32,
    height: u32,
    downloaded_at: String,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format_version: u32,
    files: BTreeMap<String, Receipt>,
}
fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn blob_key(sha: &str) -> String {
    format!("public_content/artwork/blobs/{sha}.img")
}
fn validate_manifest(manifest: &Manifest) -> Result<()> {
    ensure!(
        manifest.format_version == 1 && manifest.files.len() <= MAX_RECEIPTS,
        "公开图片清单版本或数量无效"
    );
    for (url, receipt) in &manifest.files {
        ensure!(
            approved_url(url)? == *url
                && valid_digest(&receipt.sha256)
                && (1..=MAX_BYTES).contains(&receipt.bytes)
                && (1..=4096).contains(&receipt.width)
                && (1..=4096).contains(&receipt.height)
                && receipt.width as u64 * receipt.height as u64 <= 16_777_216
                && DateTime::parse_from_rfc3339(&receipt.downloaded_at).is_ok(),
            "公开图片收据无效"
        );
    }
    ensure!(
        stored_bytes(manifest) <= MAX_STORED_BYTES,
        "公开图片存储预算超限"
    );
    Ok(())
}
fn stored_bytes(manifest: &Manifest) -> usize {
    let mut unique = BTreeMap::new();
    for receipt in manifest.files.values() {
        unique.insert(&receipt.sha256, receipt.bytes);
    }
    unique.values().sum()
}

#[derive(Clone)]
pub(crate) struct ArtworkProof {
    files: BTreeMap<String, Receipt>,
}
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct ArtworkImage {
    pub bytes: Option<Arc<[u8]>>,
    pub dimensions: Option<(u32, u32)>,
}
#[cfg(test)]
#[derive(Clone)]
struct Available {
    candidate: Candidate,
    receipt: Option<Receipt>,
}
#[cfg(test)]
pub(crate) struct PreparedArtwork {
    pub notice: String,
    images: Vec<Available>,
}
#[cfg(test)]
impl PreparedArtwork {
    pub(crate) fn page_count(&self) -> usize {
        self.images.len().div_ceil(PER_PAGE)
    }
}

pub(crate) struct PublicArtworkStore {
    assets: PluginAssets,
    tasks: Arc<PluginTaskScope>,
    http: PluginHttpClient,
    refresh: Semaphore,
}
impl PublicArtworkStore {
    pub(crate) fn new(
        assets: PluginAssets,
        tasks: Arc<PluginTaskScope>,
        http: PluginHttpClient,
    ) -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            assets,
            tasks,
            http: http.without_redirects_and_retries()?,
            refresh: Semaphore::new(1),
        }))
    }
    async fn manifest(&self) -> Result<Manifest> {
        let path = self.assets.path(MANIFEST_KEY)?;
        match tokio::fs::metadata(&path).await {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Manifest {
                    format_version: 1,
                    ..Default::default()
                });
            }
            Ok(metadata) => ensure!(
                metadata.len() <= MAX_MANIFEST as u64,
                "公开图片清单超过预算"
            ),
            Err(_) => return Err(anyhow!("公开图片清单读取失败")),
        }
        let raw = self.assets.read(MANIFEST_KEY).await?;
        ensure!(raw.len() <= MAX_MANIFEST, "公开图片清单超过预算");
        let manifest: Manifest = serde_json::from_slice(&raw)?;
        validate_manifest(&manifest)?;
        Ok(manifest)
    }
    #[cfg(test)]
    pub(crate) async fn prepare(&self, plan: ArtworkPlan) -> Result<PreparedArtwork> {
        let manifest = self.manifest().await?;
        let mut images = Vec::new();
        let mut seen = BTreeSet::new();
        let mut missing = 0usize;
        let mut unsupported = 0usize;
        let mut omitted = 0usize;
        for candidate in plan.candidates {
            let receipt = match &candidate.source {
                Source::Local(name) => {
                    if !seen.insert(format!("local:{name}")) {
                        continue;
                    }
                    None
                }
                Source::Remote(raw) => {
                    let Ok(url) = approved_url(raw) else {
                        unsupported += 1;
                        continue;
                    };
                    if !seen.insert(url.clone()) {
                        continue;
                    }
                    let Some(receipt) = manifest.files.get(&url).cloned() else {
                        missing += 1;
                        continue;
                    };
                    Some(receipt)
                }
            };
            if images.len() >= MAX_GALLERY {
                omitted += 1;
                continue;
            }
            images.push(Available { candidate, receipt });
        }
        let notice = format!(
            "图片页仅读取已安装公开资源，不在查询时下载。未安装{missing}张、来源不支持{unsupported}张、超出本次512张图页预算{omitted}张；完整原文与链接保留在后续文字页。管理员可执行 {}，每次最多8张。",
            plan.refresh_command
        );
        Ok(PreparedArtwork { notice, images })
    }
    #[cfg(test)]
    pub(crate) async fn page(
        &self,
        prepared: &PreparedArtwork,
        page: usize,
    ) -> Result<(Vec<ArtworkImage>, ArtworkProof)> {
        ensure!(
            page > 0 && page <= prepared.page_count(),
            "公开图片页码无效"
        );
        let start = (page - 1) * PER_PAGE;
        let mut images = Vec::new();
        let mut proof = ArtworkProof {
            files: BTreeMap::new(),
        };
        for item in prepared.images.iter().skip(start).take(PER_PAGE) {
            let (bytes, dimensions) = match &item.candidate.source {
                Source::Local(name) => {
                    let raw = super::artwork_card::local_bytes(name)?;
                    (Some(Arc::from(raw)), None)
                }
                Source::Remote(raw) => {
                    let url = approved_url(raw)?;
                    let receipt = item
                        .receipt
                        .as_ref()
                        .ok_or_else(|| anyhow!("公开图片证明缺失"))?;
                    let loaded = async {
                        let key = blob_key(&receipt.sha256);
                        let metadata = tokio::fs::metadata(self.assets.path(&key)?).await?;
                        ensure!(
                            metadata.len() == receipt.bytes as u64
                                && metadata.len() <= MAX_BYTES as u64,
                            "公开图片长度或预算不一致"
                        );
                        let bytes = self.assets.read(&key).await?;
                        ensure!(
                            bytes.len() == receipt.bytes && digest(&bytes) == receipt.sha256,
                            "公开图片字节与收据不一致"
                        );
                        Ok::<_, anyhow::Error>(bytes)
                    }
                    .await;
                    match loaded {
                        Ok(bytes) => {
                            proof.files.insert(url.clone(), receipt.clone());
                            (Some(bytes), Some((receipt.width, receipt.height)))
                        }
                        Err(_) => (None, None),
                    }
                }
            };
            images.push(ArtworkImage { bytes, dimensions });
        }
        self.ensure_current(&proof).await?;
        Ok((images, proof))
    }
    pub(crate) async fn ensure_current(&self, proof: &ArtworkProof) -> Result<()> {
        let manifest = self.manifest().await?;
        for (url, receipt) in &proof.files {
            ensure!(
                manifest.files.get(url) == Some(receipt),
                ContentUserError("公开图片来源收据已更新，请重新查询".into())
            );
            let key = blob_key(&receipt.sha256);
            let metadata = tokio::fs::metadata(self.assets.path(&key)?).await?;
            ensure!(
                metadata.len() == receipt.bytes as u64 && metadata.len() <= MAX_BYTES as u64,
                "公开图片读取预算或长度已变化"
            );
            let raw = self.assets.read(&key).await?;
            ensure!(
                raw.len() == receipt.bytes && digest(&raw) == receipt.sha256,
                ContentUserError("公开图片字节已更新，请重新查询".into())
            );
        }
        Ok(())
    }
    /// The caller must be an explicit management command. No ordinary query calls it.
    pub(crate) async fn refresh(&self, plan: ArtworkPlan) -> Result<String> {
        let _permit = self
            .refresh
            .try_acquire()
            .map_err(|_| error("公开图片刷新正在进行，请稍后重试"))?;
        let mut manifest = self.manifest().await?;
        self.prune_unreferenced(&manifest).await?;
        let mut urls = BTreeSet::new();
        let mut unsupported = 0usize;
        for candidate in plan.candidates {
            if let Source::Remote(raw) = candidate.source {
                match approved_url(&raw) {
                    Ok(url) => {
                        urls.insert(url);
                    }
                    Err(_) => unsupported += 1,
                }
            }
        }
        let mut urls: Vec<_> = urls.into_iter().collect();
        urls.sort_by(
            |a, b| match (manifest.files.get(a), manifest.files.get(b)) {
                (None, None) => a.cmp(b),
                (None, Some(_)) => std::cmp::Ordering::Less,
                (Some(_), None) => std::cmp::Ordering::Greater,
                (Some(a), Some(b)) => a.downloaded_at.cmp(&b.downloaded_at),
            },
        );
        let total = urls.len();
        let mut completed = 0usize;
        let mut failed = 0usize;
        let mut limited = false;
        for (index, url) in urls.into_iter().take(8).enumerate() {
            if index > 0 {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            if self.tasks.is_closed() {
                return Err(error("鸣潮插件已停用"));
            }
            let raw = match self.download(&url).await {
                Ok(Some(raw)) => raw,
                Ok(None) => {
                    limited = true;
                    break;
                }
                Err(_) => {
                    failed += 1;
                    continue;
                }
            };
            let dimensions = self
                .tasks
                .render("public-artwork-validate", {
                    let raw = raw.clone();
                    move || {
                        let image = crate::graphics::decode_image(&raw)?;
                        ensure!(
                            image.width() as u64 * image.height() as u64 <= 16_777_216,
                            "公开图片像素超过预算"
                        );
                        Ok((image.width(), image.height()))
                    }
                })
                .await;
            let (width, height) = match dimensions {
                Ok(value) => value,
                Err(_) => {
                    failed += 1;
                    continue;
                }
            };
            let sha = digest(&raw);
            let key = blob_key(&sha);
            let receipt = Receipt {
                sha256: sha,
                bytes: raw.len(),
                width,
                height,
                downloaded_at: Utc::now().to_rfc3339(),
            };
            manifest.files.insert(url.clone(), receipt);
            while manifest.files.len() > MAX_RECEIPTS || stored_bytes(&manifest) > MAX_STORED_BYTES
            {
                // Evict an old public receipt only; native delivery rechecks it.
                if let Some(old) = manifest
                    .files
                    .iter()
                    .filter(|(source, _)| *source != &url)
                    .min_by_key(|(_, r)| r.downloaded_at.clone())
                    .map(|(url, _)| url.clone())
                {
                    manifest.files.remove(&old);
                } else {
                    return Err(anyhow!("公开图片预算不足"));
                }
            }
            self.assets.replace(&key, &raw).await?;
            validate_manifest(&manifest)?;
            let bytes = serde_json::to_vec(&manifest)?;
            ensure!(bytes.len() <= MAX_MANIFEST, "公开图片清单超过预算");
            self.assets.replace(MANIFEST_KEY, &bytes).await?;
            self.prune_unreferenced(&manifest).await?;
            completed += 1;
        }
        Ok(format!(
            "公开图片刷新：成功{completed}张，失败{failed}张，不支持来源{unsupported}张；本次候选{total}张，每次最多8张。{} 未请求的图片可再次显式刷新，查询不自动下载。",
            if limited {
                "公开CDN返回限流，已立即停止本轮。"
            } else {
                ""
            }
        ))
    }
    /// Runs only while the explicit refresh permit is held. It never visits
    /// other asset directories, follows directories, or deletes current bytes.
    async fn prune_unreferenced(&self, manifest: &Manifest) -> Result<()> {
        for relative in [
            "public_content",
            "public_content/artwork",
            "public_content/artwork/blobs",
        ] {
            match tokio::fs::symlink_metadata(self.assets.path(relative)?).await {
                Ok(metadata) => ensure!(
                    metadata.is_dir() && !metadata.file_type().is_symlink(),
                    "公开图片缓存目录不得使用符号链接"
                ),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(_) => return Err(anyhow!("公开图片缓存目录检查失败")),
            }
        }
        let path = self.assets.path("public_content/artwork/blobs")?;
        let mut entries = match tokio::fs::read_dir(path).await {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(anyhow!("公开图片缓存读取失败")),
        };
        let live: BTreeSet<_> = manifest
            .files
            .values()
            .map(|receipt| receipt.sha256.as_str())
            .collect();
        let mut count = 0usize;
        while let Some(entry) = entries.next_entry().await? {
            count += 1;
            ensure!(count <= 1024, "公开图片缓存数量超过清理预算");
            let kind = entry.file_type().await?;
            if !kind.is_file() {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Some(sha) = name.strip_suffix(".img").filter(|sha| valid_digest(sha)) else {
                continue;
            };
            if !live.contains(sha) {
                tokio::fs::remove_file(self.assets.path(blob_key(sha))?).await?;
            }
        }
        Ok(())
    }
    async fn download(&self, url: &str) -> Result<Option<Vec<u8>>> {
        let url = approved_url(url)?;
        tokio::time::timeout(Duration::from_secs(20), async {
            let mut response = self
                .http
                .raw()
                .get(url)
                .timeout(Duration::from_secs(18))
                .send()
                .await
                .map_err(|_| anyhow!("公开图片请求未完成"))?;
            if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
                return Ok(None);
            }
            ensure!(
                response.status() == reqwest::StatusCode::OK,
                "公开图片来源未返回成功结果"
            );
            ensure!(
                response
                    .content_length()
                    .is_none_or(|n| n <= MAX_BYTES as u64),
                "公开图片超过字节预算"
            );
            let media = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .split(';')
                .next()
                .unwrap_or("");
            ensure!(
                matches!(
                    media,
                    "image/png" | "image/jpeg" | "image/webp" | "application/octet-stream"
                ),
                "公开图片响应类型无效"
            );
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| anyhow!("公开图片响应未完成"))?
            {
                ensure!(
                    chunk.len() <= MAX_BYTES.saturating_sub(bytes.len()),
                    "公开图片超过字节预算"
                );
                bytes.extend_from_slice(&chunk);
            }
            ensure!(!bytes.is_empty(), "公开图片为空");
            Ok(Some(bytes))
        })
        .await
        .map_err(|_| anyhow!("公开图片下载超时"))?
    }
}

#[cfg(test)]
#[path = "artwork_contract_tests.rs"]
mod artwork_contract_tests;
