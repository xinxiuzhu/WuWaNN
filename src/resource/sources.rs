//! Explicit administrator downloads choose one public index generation. Image
//! fallback is allowed only after the mirror proves identical root/directory
//! index bytes; no player credentials or caller-supplied URLs are involved.
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use nuono_plugin::PluginHttpClient;
use tokio::{sync::Mutex, task::JoinSet};

use super::index::{FAMILIES, MAX_FILE_BYTES, TopIndex, safe_path};

const ROOT: &str = "data/resource.json";
const MAX_INDEX_BYTES: usize = 8 * 1024 * 1024;
/// 默认公开静态素材仓（`owner/repo`），支持在插件设置中一键切换为自建独立素材仓。
pub(crate) const DEFAULT_REPOSITORY: &str = "MoonShadow1976/WutheringWaves_OverSea_StaticAssets";
const PROBE_WINDOW: Duration = Duration::from_secs(10);

/// 校验并返回规范的 `owner/repo` 仓库标识，空字符串回落默认仓库。
pub(crate) fn validate_repository(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() {
        return Ok(DEFAULT_REPOSITORY.to_owned());
    }
    let Some((owner, repo)) = trimmed.split_once('/') else {
        anyhow::bail!("静态素材仓库格式无效，请填写 owner/repo");
    };
    let valid_seg = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    ensure!(
        !repo.contains('/') && valid_seg(owner) && valid_seg(repo),
        "静态素材仓库格式无效，请填写 owner/repo"
    );
    Ok(format!("{owner}/{repo}"))
}

#[derive(Clone, Copy)]
enum Style {
    Raw,
    Jsdelivr,
}

#[derive(Clone, Copy)]
pub(super) struct Source {
    label: &'static str,
    head: &'static str,
    style: Style,
}
impl Source {
    fn url(self, repository: &str, relative: &str) -> Result<reqwest::Url> {
        ensure!(safe_path(relative), "资源请求路径无效");
        let base = match self.style {
            Style::Raw => format!("{}/{repository}/main/", self.head),
            Style::Jsdelivr => format!("{}/{repository}@main/", self.head),
        };
        let mut url = reqwest::Url::parse(&base)?;
        url.path_segments_mut()
            .map_err(|_| anyhow!("资源来源配置无效"))?
            .pop_if_empty()
            .extend(relative.split('/'));
        Ok(url)
    }
}

const SOURCES: [Source; 6] = [
    Source {
        label: "GitHub Raw",
        head: "https://raw.githubusercontent.com",
        style: Style::Raw,
    },
    Source {
        label: "CN-hub",
        head: "https://hub.gitmirror.com/raw.githubusercontent.com",
        style: Style::Raw,
    },
    Source {
        label: "jsdelivr CDN",
        head: "https://cdn.jsdelivr.net/gh",
        style: Style::Jsdelivr,
    },
    Source {
        label: "jsdelivr fastly",
        head: "https://fastly.jsdelivr.net/gh",
        style: Style::Jsdelivr,
    },
    Source {
        label: "jsdelivr gcore",
        head: "https://gcore.jsdelivr.net/gh",
        style: Style::Jsdelivr,
    },
    Source {
        label: "ghproxy",
        head: "https://gh-proxy.org/https://raw.githubusercontent.com",
        style: Style::Raw,
    },
];

#[async_trait]
pub(super) trait SourceTransport: Send + Sync {
    async fn read(&self, source: Source, relative: &str, limit: usize) -> Result<Vec<u8>>;
}

pub(super) struct HttpTransport {
    http: Result<PluginHttpClient>,
    repository: String,
}
impl HttpTransport {
    pub(super) fn new(http: PluginHttpClient, repository: String) -> Self {
        Self {
            http: http.without_redirects_and_retries(),
            repository,
        }
    }
}
#[async_trait]
impl SourceTransport for HttpTransport {
    async fn read(&self, source: Source, relative: &str, limit: usize) -> Result<Vec<u8>> {
        ensure!(
            safe_path(relative) && (1..=MAX_FILE_BYTES).contains(&limit),
            "资源请求超出预算"
        );
        let http = self
            .http
            .as_ref()
            .map_err(|_| anyhow!("资源HTTP客户端配置无效"))?;
        let url = source.url(&self.repository, relative)?;
        // A slow root probe must not hold up the six-source selection window.
        let timeout = if relative == ROOT {
            PROBE_WINDOW
        } else {
            Duration::from_secs(30)
        };
        tokio::time::timeout(timeout + Duration::from_secs(5), async {
            let mut response = http
                .raw()
                .get(url)
                .timeout(timeout)
                .send()
                .await
                .map_err(|_| anyhow!("资源请求未完成"))?;
            ensure!(
                response.status() == reqwest::StatusCode::OK,
                "资源服务未返回成功结果"
            );
            ensure!(
                response.content_length().is_none_or(|n| n <= limit as u64),
                "资源响应超过预算"
            );
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| anyhow!("资源响应未完成"))?
            {
                ensure!(
                    chunk.len() <= limit.saturating_sub(bytes.len()),
                    "资源响应超过预算"
                );
                bytes.extend_from_slice(&chunk);
            }
            ensure!(!bytes.is_empty(), "资源响应为空");
            Ok(bytes)
        })
        .await
        .map_err(|_| anyhow!("资源下载超时"))?
    }
}

struct Probe {
    index: usize,
    updated: Option<DateTime<Utc>>,
    elapsed: Duration,
    root: Arc<[u8]>,
    root_hash: String,
}
fn sort_probes(probes: &mut [Probe]) {
    probes.sort_by(|left, right| {
        right
            .updated
            .cmp(&left.updated)
            .then_with(|| left.elapsed.cmp(&right.elapsed))
            .then_with(|| left.index.cmp(&right.index))
    });
}
fn root_info(bytes: &[u8]) -> Result<(Option<DateTime<Utc>>, String)> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_INDEX_BYTES,
        "资源根索引超过预算"
    );
    let top: TopIndex = serde_json::from_slice(bytes)?;
    top.validate()?;
    let updated = top
        .last_updated
        .as_deref()
        .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
        .map(|time| time.with_timezone(&Utc));
    Ok((updated, crate::utils::digest(bytes)))
}

async fn probe(transport: Arc<dyn SourceTransport>) -> Vec<Probe> {
    let mut tasks = JoinSet::new();
    let deadline = tokio::time::Instant::now() + PROBE_WINDOW;
    for (index, source) in SOURCES.into_iter().enumerate() {
        let transport = transport.clone();
        tasks.spawn(async move {
            let started = Instant::now();
            let bytes = transport.read(source, ROOT, MAX_INDEX_BYTES).await.ok()?;
            let (updated, root_hash) = root_info(&bytes).ok()?;
            Some(Probe {
                index,
                updated,
                elapsed: started.elapsed(),
                root: bytes.into(),
                root_hash,
            })
        });
    }
    let mut probes = Vec::with_capacity(SOURCES.len());
    loop {
        match tokio::time::timeout_at(deadline, tasks.join_next()).await {
            Ok(Some(Ok(Some(result)))) => probes.push(result),
            Ok(Some(_)) => continue,
            Ok(None) | Err(_) => break,
        }
    }
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    sort_probes(&mut probes);
    probes
}

struct Candidate {
    source: Source,
    root_hash: Option<String>,
}

/// Created once inside a managed explicit download task, never at plugin load.
pub(super) struct SourceSession {
    transport: Arc<dyn SourceTransport>,
    candidates: Vec<Candidate>,
    root: Arc<[u8]>,
    root_hash: String,
    directories: std::sync::Mutex<BTreeMap<String, String>>,
    // Serialize the first proof for a mirror/family. Concurrent image workers
    // share its success/failure rather than repeatedly probing a failed mirror.
    proofs: Mutex<BTreeMap<(usize, String), bool>>,
}
impl SourceSession {
    pub(super) async fn select(transport: Arc<dyn SourceTransport>) -> Result<Self> {
        let mut probes = probe(transport.clone()).await;
        if probes.is_empty() {
            // Probe failure alone does not prove root content is unavailable.
            // Each fixed source gets at most one bounded selection fallback.
            for (index, source) in SOURCES.into_iter().enumerate() {
                if let Ok(bytes) = transport.read(source, ROOT, MAX_INDEX_BYTES).await
                    && let Ok((updated, root_hash)) = root_info(&bytes)
                {
                    probes.push(Probe {
                        index,
                        updated,
                        elapsed: Duration::ZERO,
                        root: bytes.into(),
                        root_hash,
                    });
                    break;
                }
            }
        }
        let selected = probes
            .first()
            .ok_or_else(|| anyhow!("六个公开镜像均未提供可用索引"))?;
        let root = selected.root.clone();
        let root_hash = selected.root_hash.clone();
        let mut candidates = probes
            .iter()
            .map(|result| Candidate {
                source: SOURCES[result.index],
                root_hash: Some(result.root_hash.clone()),
            })
            .collect::<Vec<_>>();
        for (index, source) in SOURCES.into_iter().enumerate() {
            if !probes.iter().any(|result| result.index == index) {
                candidates.push(Candidate {
                    source,
                    root_hash: None,
                });
            }
        }
        tracing::info!(
            source = candidates[0].source.label,
            "本次公开资源下载已选源"
        );
        Ok(Self {
            transport,
            candidates,
            root,
            root_hash,
            directories: std::sync::Mutex::new(BTreeMap::new()),
            proofs: Mutex::new(BTreeMap::new()),
        })
    }

    pub(super) fn attempts(&self) -> usize {
        self.candidates.len()
    }

    pub(super) async fn read_index(&self, relative: &str, limit: usize) -> Result<Vec<u8>> {
        ensure!(
            (1..=MAX_INDEX_BYTES).contains(&limit),
            "资源索引请求超过预算"
        );
        if relative == ROOT {
            ensure!(self.root.len() <= limit, "资源根索引超过预算");
            return Ok(self.root.to_vec());
        }
        let family = relative
            .strip_prefix("data/resource/")
            .and_then(|path| path.strip_suffix(".json"))
            .filter(|family| FAMILIES.contains(family))
            .ok_or_else(|| anyhow!("未知资源索引"))?;
        // Directory indices are anchored to the single selected source. They
        // are parsed by ResourceService before any image is replaced.
        let bytes = self
            .transport
            .read(self.candidates[0].source, relative, limit)
            .await?;
        ensure!(
            !bytes.is_empty() && bytes.len() <= limit,
            "资源目录索引超过预算"
        );
        self.directories
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(family.into(), crate::utils::digest(&bytes));
        Ok(bytes)
    }

    async fn compatible(&self, attempt: usize, family: &str) -> Result<bool> {
        let expected = self
            .directories
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(family)
            .cloned()
            .ok_or_else(|| anyhow!("资源目录尚未校验"))?;
        let mut proofs = self.proofs.lock().await;
        let key = (attempt, family.to_owned());
        if let Some(valid) = proofs.get(&key) {
            return Ok(*valid);
        }
        let candidate = &self.candidates[attempt];
        let root_key = (attempt, String::new());
        let root_matches = if let Some(valid) = proofs.get(&root_key) {
            *valid
        } else {
            let valid = match &candidate.root_hash {
                Some(hash) => hash == &self.root_hash,
                None => self
                    .transport
                    .read(candidate.source, ROOT, MAX_INDEX_BYTES)
                    .await
                    .ok()
                    .is_some_and(|bytes| {
                        !bytes.is_empty()
                            && bytes.len() <= MAX_INDEX_BYTES
                            && crate::utils::digest(&bytes) == self.root_hash
                    }),
            };
            proofs.insert(root_key, valid);
            valid
        };
        let valid = if root_matches {
            self.transport
                .read(
                    candidate.source,
                    &format!("data/resource/{family}.json"),
                    MAX_INDEX_BYTES,
                )
                .await
                .ok()
                .is_some_and(|bytes| {
                    !bytes.is_empty()
                        && bytes.len() <= MAX_INDEX_BYTES
                        && crate::utils::digest(&bytes) == expected
                })
        } else {
            false
        };
        proofs.insert(key, valid);
        Ok(valid)
    }

    pub(super) async fn read_content(
        &self,
        relative: &str,
        limit: usize,
        attempt: usize,
    ) -> Result<Vec<u8>> {
        ensure!(
            safe_path(relative)
                && (1..=MAX_FILE_BYTES).contains(&limit)
                && attempt < self.candidates.len(),
            "资源图片请求超过预算"
        );
        let family = relative
            .strip_prefix("data/resource/")
            .and_then(|path| path.split_once('/'))
            .map(|(family, _)| family)
            .filter(|family| FAMILIES.contains(family))
            .ok_or_else(|| anyhow!("未知资源图片目录"))?;
        if attempt > 0 {
            ensure!(
                self.compatible(attempt, family).await?,
                "镜像资源索引版本不同或无法证明一致"
            );
        }
        let bytes = self
            .transport
            .read(self.candidates[attempt].source, relative, limit)
            .await?;
        ensure!(
            !bytes.is_empty() && bytes.len() <= limit,
            "资源图片响应超过预算"
        );
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    type ResponseKey = (&'static str, String);
    #[derive(Default)]
    struct MockTransport {
        responses: BTreeMap<ResponseKey, Vec<u8>>,
        calls: StdMutex<Vec<ResponseKey>>,
    }
    #[async_trait]
    impl SourceTransport for MockTransport {
        async fn read(&self, source: Source, relative: &str, _: usize) -> Result<Vec<u8>> {
            let key = (source.label, relative.to_owned());
            self.calls.lock().unwrap().push(key.clone());
            self.responses
                .get(&key)
                .cloned()
                .ok_or_else(|| anyhow!("mock unavailable"))
        }
    }
    fn root(date: &str) -> Vec<u8> {
        format!("{{\"directories\":[\"guide\"],\"last_updated\":\"{date}\"}}").into_bytes()
    }
    fn put(mock: &mut MockTransport, source: usize, path: &str, bytes: &[u8]) {
        mock.responses
            .insert((SOURCES[source].label, path.into()), bytes.to_vec());
    }

    #[tokio::test]
    async fn newest_root_wins_and_is_not_downloaded_twice() {
        let mut mock = MockTransport::default();
        let older = root("2026-01-01T00:00:00Z");
        let newest = root("2026-01-02T00:00:00Z");
        put(&mut mock, 0, ROOT, &older);
        put(&mut mock, 2, ROOT, &newest);
        let mock = Arc::new(mock);
        let session = SourceSession::select(mock.clone()).await.unwrap();
        assert_eq!(session.candidates[0].source.label, SOURCES[2].label);
        assert_eq!(
            session.read_index(ROOT, MAX_INDEX_BYTES).await.unwrap(),
            newest
        );
        assert_eq!(
            mock.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, path)| path == ROOT)
                .count(),
            6
        );
    }

    #[tokio::test]
    async fn content_fallback_requires_both_index_proofs_and_reuses_them() {
        let mut mock = MockTransport::default();
        let same = root("2026-01-02T00:00:00Z");
        let directory = b"{\"files\":[]}";
        for source in 0..3 {
            put(&mut mock, source, ROOT, &same);
        }
        for source in 0..2 {
            put(&mut mock, source, "data/resource/guide.json", directory);
        }
        put(
            &mut mock,
            2,
            "data/resource/guide.json",
            b"{\"files\":[{}]}",
        );
        put(&mut mock, 1, "data/resource/guide/XMu/a.jpg", b"data");
        put(&mut mock, 2, "data/resource/guide/XMu/a.jpg", b"data");
        let mock = Arc::new(mock);
        // An explicit deterministic selection keeps this test about fallback,
        // independent of the actual scheduler's measured probe latency.
        let session = SourceSession {
            transport: mock.clone(),
            root: same.clone().into(),
            root_hash: crate::utils::digest(&same),
            candidates: (0..3)
                .map(|index| Candidate {
                    source: SOURCES[index],
                    root_hash: Some(crate::utils::digest(&same)),
                })
                .collect(),
            directories: StdMutex::new(BTreeMap::new()),
            proofs: Mutex::new(BTreeMap::new()),
        };
        session
            .read_index("data/resource/guide.json", MAX_INDEX_BYTES)
            .await
            .unwrap();
        assert!(
            session
                .read_content("data/resource/guide/XMu/a.jpg", 4, 0)
                .await
                .is_err()
        );
        assert_eq!(
            session
                .read_content("data/resource/guide/XMu/a.jpg", 4, 1)
                .await
                .unwrap(),
            b"data"
        );
        assert_eq!(
            session
                .read_content("data/resource/guide/XMu/a.jpg", 4, 1)
                .await
                .unwrap(),
            b"data"
        );
        assert!(
            session
                .read_content("data/resource/guide/XMu/a.jpg", 4, 2)
                .await
                .is_err()
        );
        let calls = mock.calls.lock().unwrap();
        assert_eq!(
            calls
                .iter()
                .filter(|(label, path)| *label == SOURCES[1].label
                    && path == "data/resource/guide.json")
                .count(),
            1
        );
        assert!(
            !calls
                .iter()
                .any(|(label, path)| *label == SOURCES[2].label && path.ends_with("a.jpg"))
        );
    }

    #[test]
    fn validate_repository_accepts_owner_repo_and_rejects_invalid_inputs() {
        assert_eq!(validate_repository("").unwrap(), DEFAULT_REPOSITORY);
        assert_eq!(validate_repository("   ").unwrap(), DEFAULT_REPOSITORY);
        assert_eq!(
            validate_repository("xinxiuzhu/wuwann-static-assets").unwrap(),
            "xinxiuzhu/wuwann-static-assets"
        );
        assert_eq!(
            validate_repository("/xinxiuzhu/wuwann_assets.v2/").unwrap(),
            "xinxiuzhu/wuwann_assets.v2"
        );
        for invalid in [
            "only-owner",
            "a/b/c",
            "../etc",
            "owner/..",
            "https://github.com/a/b",
            "owner/repo?x=1",
        ] {
            assert!(
                validate_repository(invalid).is_err(),
                "应当拒绝非法仓库格式: {invalid}"
            );
        }
    }
}
