//! The six public mirrors in the original resource downloader. Probes belong
//! to this call: dropping its JoinSet aborts every unfinished child request.
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use tokio::task::JoinSet;

use super::PublicContentTransport;

pub(super) const POOL_PATH: &str = "pool_list/data/compressed_pool.json";
const INDEX_PATH: &str = "data/resource.json";
const REPOSITORY: &str = "MoonShadow1976/WutheringWaves_OverSea_StaticAssets";
const BRANCH: &str = "main";
const PROBE_WINDOW: Duration = Duration::from_secs(10);

#[derive(Clone, Copy)]
enum UrlStyle {
    Raw,
    Jsdelivr,
}

#[derive(Clone, Copy)]
pub(super) struct PoolSource {
    pub(super) label: &'static str,
    head: &'static str,
    style: UrlStyle,
}

impl PoolSource {
    pub(super) fn url(self, path: &str) -> String {
        match self.style {
            UrlStyle::Raw => format!("{}/{REPOSITORY}/{BRANCH}/{path}", self.head),
            UrlStyle::Jsdelivr => format!("{}/{REPOSITORY}@{BRANCH}/{path}", self.head),
        }
    }
}

const SOURCES: [PoolSource; 6] = [
    PoolSource {
        label: "GitHub Raw",
        head: "https://raw.githubusercontent.com",
        style: UrlStyle::Raw,
    },
    PoolSource {
        label: "CN-hub",
        head: "https://hub.gitmirror.com/raw.githubusercontent.com",
        style: UrlStyle::Raw,
    },
    PoolSource {
        label: "jsdelivr CDN",
        head: "https://cdn.jsdelivr.net/gh",
        style: UrlStyle::Jsdelivr,
    },
    PoolSource {
        label: "jsdelivr fastly",
        head: "https://fastly.jsdelivr.net/gh",
        style: UrlStyle::Jsdelivr,
    },
    PoolSource {
        label: "jsdelivr gcore",
        head: "https://gcore.jsdelivr.net/gh",
        style: UrlStyle::Jsdelivr,
    },
    PoolSource {
        label: "ghproxy",
        head: "https://gh-proxy.org/https://raw.githubusercontent.com",
        style: UrlStyle::Raw,
    },
];

struct Probe {
    index: usize,
    updated: Option<DateTime<Utc>>,
    elapsed: Duration,
}

/// Known update instants rank before missing or malformed timestamps. Failure
/// to fetch an index does not prove the pool file is unavailable: those sources
/// are retained at the end in original order for the bounded fallback stage.
pub(super) async fn ranked_sources(transport: Arc<dyn PublicContentTransport>) -> Vec<PoolSource> {
    let mut tasks = JoinSet::new();
    let deadline = tokio::time::Instant::now() + PROBE_WINDOW;
    for (index, source) in SOURCES.into_iter().enumerate() {
        let transport = transport.clone();
        tasks.spawn(async move {
            let started = Instant::now();
            let response = transport.get_json(&source.url(INDEX_PATH)).await.ok()?;
            if !response.is_object() {
                return None;
            }
            let updated = response
                .get("last_updated")
                .and_then(serde_json::Value::as_str)
                .filter(|text| text.len() <= 128)
                .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
                .map(|time| time.with_timezone(&Utc));
            Some(Probe {
                index,
                updated,
                elapsed: started.elapsed(),
            })
        });
    }
    let mut completed = Vec::with_capacity(SOURCES.len());
    loop {
        match tokio::time::timeout_at(deadline, tasks.join_next()).await {
            Ok(Some(Ok(Some(probe)))) => completed.push(probe),
            Ok(Some(_)) => continue,
            Ok(None) | Err(_) => break,
        }
    }
    tasks.abort_all();
    // Drain cancellations before selecting a source. An outer cancellation
    // still drops JoinSet, whose own drop aborts all remaining tasks.
    while tasks.join_next().await.is_some() {}
    completed.sort_by(|left, right| {
        right
            .updated
            .cmp(&left.updated)
            .then_with(|| left.elapsed.cmp(&right.elapsed))
            .then_with(|| left.index.cmp(&right.index))
    });
    let mut result = completed
        .iter()
        .map(|probe| SOURCES[probe.index])
        .collect::<Vec<_>>();
    for (index, source) in SOURCES.into_iter().enumerate() {
        if !completed.iter().any(|probe| probe.index == index) {
            result.push(source);
        }
    }
    result
}
