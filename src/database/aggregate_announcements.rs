//! 公告轮询状态与公告缓存的框架 KV 存储（不再占用独立 SQL 业务表）。

use anyhow::{Result, anyhow, ensure};
use chrono::{DateTime, Utc};
use nuono_plugin::db::{
    Database, PluginStateCollection, PluginStateRecord, PluginStateScope, PluginStateStamp,
    Transaction,
};
use serde::{Deserialize, Serialize};

use crate::integrations::kuro::{AnnouncementDetail, AnnouncementSummary};

pub(crate) const DEFAULT_POLL_INTERVAL_SECONDS: i64 = 600;
/// 公告缓存共享同一个来源键，多群并发投递时通过乐观锁重试消化版本冲突。
pub(crate) const MAX_CACHE_CAS_RETRIES: usize = 32;
const MAX_CACHED_ITEMS: usize = 200;
const MAX_CACHED_DELIVERIES: usize = 500;

/// 缓存更新回调的返回值，用于区分是否需要写回存储，避免无变化时触发多余版本推进。
pub(crate) enum CacheUpdate<R> {
    Write(R),
    Unchanged(R),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FeedState {
    pub source_key: String,
    pub initialized: bool,
    pub catalog_seq: i64,
    pub revision: i64,
    pub attempts: i64,
    pub poll_interval_seconds: i64,
    pub last_polled_at: Option<i64>,
    pub lease_until: Option<i64>,
    pub next_due_at: i64,
    #[serde(skip)]
    pub stamp: Option<PluginStateStamp>,
}

/// 缓存在框架 KV 中的单条公告摘要与详情。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CachedAnnouncementItem {
    pub source_key: String,
    pub event_id: String,
    pub first_seen_seq: i64,
    pub first_seen_at_ms: i64,
    pub summary_hash: Option<String>,
    pub summary: Option<AnnouncementSummary>,
    pub detail: Option<AnnouncementDetail>,
    /// 状态：`pending` | `eligible` | `skipped`
    pub detail_state: String,
    pub revision: i64,
    pub attempts: i64,
    pub next_due_at_ms: i64,
}

/// 缓存在框架 KV 中的单目标公告投递进度。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CachedDelivery {
    pub id: i64,
    pub source_key: String,
    pub event_id: String,
    pub target_id: i64,
    pub target_revision: i64,
    pub revision: i64,
    pub status: String,
    pub attempts: i64,
    pub payload_hash: Option<String>,
    pub page_count: usize,
    pub next_page: usize,
    pub next_attempt_at_ms: i64,
    pub delivered_at_ms: Option<i64>,
}

/// 单个公告来源在框架 KV 中维护的公告内容缓存与投递队列。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AnnouncementCache {
    pub next_delivery_id: i64,
    pub items: Vec<CachedAnnouncementItem>,
    pub deliveries: Vec<CachedDelivery>,
}

impl AnnouncementCache {
    /// 限制缓存体积，优先保留未完成投递和最新发现的公告条目。
    pub(crate) fn prune(&mut self) {
        if self.items.len() > MAX_CACHED_ITEMS {
            self.items
                .sort_by_key(|a| std::cmp::Reverse(a.first_seen_seq));
            self.items.truncate(MAX_CACHED_ITEMS);
        }
        if self.deliveries.len() > MAX_CACHED_DELIVERIES {
            self.deliveries
                .sort_by_key(|a| (a.status != "pending", std::cmp::Reverse(a.id)));
            self.deliveries.truncate(MAX_CACHED_DELIVERIES);
        }
    }
}

fn feeds_collection() -> Result<PluginStateCollection> {
    Ok(PluginStateCollection::new(
        "wuwann",
        "announcement_feeds",
        PluginStateScope::global(),
    )?)
}

fn cache_collection() -> Result<PluginStateCollection> {
    Ok(PluginStateCollection::new(
        "wuwann",
        "announcement_cache",
        PluginStateScope::global(),
    )?)
}

fn parse_feed(record: PluginStateRecord, source: &str) -> Result<FeedState> {
    ensure!(record.value_version == 1, "公告来源状态版本不受支持");
    let stamp = record.stamp();
    let mut state: FeedState = serde_json::from_value(record.value)?;
    ensure!(
        state.source_key == source && state.catalog_seq >= 0 && state.revision >= 0,
        "公告来源状态无效"
    );
    state.stamp = Some(stamp);
    Ok(state)
}

pub(crate) async fn read_feed(db: &Database, source: &str) -> Result<Option<FeedState>> {
    db.state_record(&feeds_collection()?, source)
        .await?
        .map(|record| parse_feed(record, source))
        .transpose()
}

pub(crate) async fn read_feed_on(tx: &Transaction, source: &str) -> Result<FeedState> {
    let record = tx
        .state_record(&feeds_collection()?, source)
        .await?
        .ok_or_else(|| anyhow!("公告来源不存在"))?;
    parse_feed(record, source)
}

pub(crate) async fn ensure_feed(tx: &Transaction, source: &str, now: DateTime<Utc>) -> Result<()> {
    let state = FeedState {
        source_key: source.into(),
        initialized: false,
        catalog_seq: 0,
        revision: 0,
        attempts: 0,
        poll_interval_seconds: DEFAULT_POLL_INTERVAL_SECONDS,
        last_polled_at: None,
        lease_until: None,
        next_due_at: now.timestamp_millis(),
        stamp: None,
    };
    tx.state_create(
        &feeds_collection()?,
        source,
        1,
        serde_json::to_value(state)?,
        None,
    )
    .await?;
    Ok(())
}

/// 在写事务中通过比较更新串行化目录序号。
pub(crate) async fn lock_feed(tx: &Transaction, source: &str) -> Result<FeedState> {
    let record = tx
        .state_record(&feeds_collection()?, source)
        .await?
        .ok_or_else(|| anyhow!("公告来源不存在"))?;
    let raw_value = record.value.clone();
    let stamp = record.stamp();
    let mut state = parse_feed(record, source)?;
    let locked = tx
        .state_compare_exchange(&feeds_collection()?, source, &stamp, 1, raw_value, None)
        .await?
        .ok_or_else(|| anyhow!("公告来源状态已变化，请重试"))?;
    state.stamp = Some(locked.stamp());
    Ok(state)
}

pub(crate) async fn save_feed(tx: &Transaction, state: &mut FeedState) -> Result<()> {
    let stamp = state
        .stamp
        .as_ref()
        .ok_or_else(|| anyhow!("公告来源尚未取得写入版本"))?;
    let saved = tx
        .state_compare_exchange(
            &feeds_collection()?,
            &state.source_key,
            stamp,
            1,
            serde_json::to_value(&*state)?,
            None,
        )
        .await?
        .ok_or_else(|| anyhow!("公告来源状态已变化，请重试"))?;
    state.stamp = Some(saved.stamp());
    Ok(())
}

pub(crate) async fn read_cache(db: &Database, source: &str) -> Result<AnnouncementCache> {
    let Some(record) = db.state_record(&cache_collection()?, source).await? else {
        return Ok(AnnouncementCache::default());
    };
    Ok(serde_json::from_value(record.value)?)
}

/// 在已有事务内执行一次缓存条件写入；若与并发写者发生版本冲突则返回 `Ok(None)` 供外层回滚重试。
pub(crate) async fn try_mutate_cache_on<R>(
    tx: &Transaction,
    source: &str,
    f: impl FnOnce(&mut AnnouncementCache) -> Result<CacheUpdate<R>>,
) -> Result<Option<R>> {
    let col = cache_collection()?;
    let existing = tx.state_record(&col, source).await?;
    let mut cache: AnnouncementCache = match &existing {
        Some(record) => serde_json::from_value(record.value.clone())?,
        None => AnnouncementCache::default(),
    };
    let result = match f(&mut cache)? {
        CacheUpdate::Unchanged(result) => return Ok(Some(result)),
        CacheUpdate::Write(result) => result,
    };
    cache.prune();
    let value = serde_json::to_value(&cache)?;
    let committed = match existing {
        Some(record) => tx
            .state_compare_exchange(&col, source, &record.stamp(), 1, value, None)
            .await?
            .is_some(),
        None => tx
            .state_create(&col, source, 1, value, None)
            .await?
            .is_some(),
    };
    Ok(committed.then_some(result))
}

/// 通过乐观锁条件更新修改公告缓存，遇到并发写冲突时自动重读最新快照重试。
pub(crate) async fn mutate_cache<R>(
    db: &Database,
    source: &str,
    mut f: impl FnMut(&mut AnnouncementCache) -> Result<CacheUpdate<R>>,
) -> Result<R> {
    let col = cache_collection()?;
    for attempt in 0..MAX_CACHE_CAS_RETRIES {
        let existing = db.state_record(&col, source).await?;
        let mut cache: AnnouncementCache = match &existing {
            Some(record) => serde_json::from_value(record.value.clone())?,
            None => AnnouncementCache::default(),
        };
        let result = match f(&mut cache)? {
            CacheUpdate::Unchanged(result) => return Ok(result),
            CacheUpdate::Write(result) => result,
        };
        cache.prune();
        let value = serde_json::to_value(&cache)?;
        let committed = match existing {
            Some(record) => db
                .state_compare_exchange(&col, source, &record.stamp(), 1, value, None)
                .await?
                .is_some(),
            None => db
                .state_create(&col, source, 1, value, None)
                .await?
                .is_some(),
        };
        if committed {
            return Ok(result);
        }
        if attempt + 1 < MAX_CACHE_CAS_RETRIES {
            tokio::task::yield_now().await;
        }
    }
    Err(anyhow!("公告缓存并发冲突次数过多，请稍后重试"))
}
