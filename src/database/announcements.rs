//! 群公告订阅（托管在宿主 `nuono_plugin_subscriptions`）与框架 KV 公告缓存/投递队列。

use std::collections::{HashMap, HashSet};

use anyhow::{Result, anyhow};
use chrono::{DateTime, Duration, Utc};
use nuono_plugin::{
    CursorMatch, DeliveryFailurePolicy, Subscription, SubscriptionQuery, SubscriptionRequest,
    db::Transaction,
};
use sha2::{Digest, Sha256};

use super::{
    WwRepository,
    aggregate_announcements::{self as kv, CachedAnnouncementItem, CachedDelivery, FeedState},
    subscriptions::{AnnouncementSubscriptionData, TOPIC_ANNOUNCEMENT},
};
use crate::{
    identity::ResolvedOwner,
    integrations::kuro::{AnnouncementDetail, AnnouncementSummary},
    native_delivery::NativeNotificationTarget,
    utils::error_reply::user_error,
};

const LEASE_SECONDS: i64 = 120;
const ANNOUNCEMENT_TOPIC_TITLE: &str = "鸣潮官方公告推送";

#[derive(Clone, Debug)]
pub struct AnnouncementTargetStatus {
    pub target_id: i64,
    pub source_key: String,
    pub enabled: bool,
    pub revision: i64,
    pub start_seq: i64,
}

#[derive(Clone, Debug)]
pub struct AnnouncementFeedClaim {
    pub generation: String,
    pub source_key: String,
    pub initialized: bool,
    pub catalog_seq: i64,
    pub revision: i64,
    pub attempts: i64,
    pub next_due_at: DateTime<Utc>,
}

impl TryFrom<FeedState> for AnnouncementFeedClaim {
    type Error = anyhow::Error;
    fn try_from(row: FeedState) -> Result<Self> {
        Ok(Self {
            generation: row
                .stamp
                .ok_or_else(|| anyhow!("公告来源缺少持久版本"))?
                .generation,
            source_key: row.source_key,
            initialized: row.initialized,
            catalog_seq: row.catalog_seq,
            revision: row.revision,
            attempts: row.attempts,
            next_due_at: DateTime::from_timestamp_millis(row.next_due_at)
                .ok_or_else(|| anyhow!("公告时间超出支持范围"))?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnouncementDetailState {
    Pending,
    Eligible,
    Skipped,
}

#[derive(Clone, Debug)]
pub struct AnnouncementItem {
    pub source_key: String,
    pub event_id: String,
    pub first_seen_seq: i64,
    pub first_seen_at: DateTime<Utc>,
    pub summary: Option<AnnouncementSummary>,
    pub detail: Option<AnnouncementDetail>,
    pub detail_state: AnnouncementDetailState,
    pub revision: i64,
    pub attempts: i64,
    pub next_due_at: DateTime<Utc>,
}

impl TryFrom<CachedAnnouncementItem> for AnnouncementItem {
    type Error = anyhow::Error;
    fn try_from(row: CachedAnnouncementItem) -> Result<Self> {
        Ok(Self {
            source_key: row.source_key,
            event_id: row.event_id,
            first_seen_seq: row.first_seen_seq,
            first_seen_at: DateTime::from_timestamp_millis(row.first_seen_at_ms)
                .ok_or_else(|| anyhow!("公告发现时间无效"))?,
            summary: row.summary,
            detail: row.detail,
            detail_state: match row.detail_state.as_str() {
                "pending" => AnnouncementDetailState::Pending,
                "eligible" => AnnouncementDetailState::Eligible,
                "skipped" => AnnouncementDetailState::Skipped,
                _ => return Err(anyhow!("公告详情状态无效")),
            },
            revision: row.revision,
            attempts: row.attempts,
            next_due_at: DateTime::from_timestamp_millis(row.next_due_at_ms)
                .ok_or_else(|| anyhow!("公告重试时间无效"))?,
        })
    }
}

#[derive(Clone, Debug)]
pub struct AnnouncementDelivery {
    pub id: i64,
    pub source_key: String,
    pub event_id: String,
    pub target_id: i64,
    pub target_revision: i64,
    pub subscription: Subscription,
    pub native_target: Option<NativeNotificationTarget>,
    pub revision: i64,
    pub attempts: i64,
    pub payload_hash: Option<String>,
    pub page_count: usize,
    pub next_page: usize,
    pub next_attempt_at: DateTime<Utc>,
    pub summary: AnnouncementSummary,
    pub detail: AnnouncementDetail,
}

fn retry_backoff(attempts: i64) -> Duration {
    let exponent = attempts.clamp(1, 5) as u32 - 1;
    let seconds = std::cmp::min(60_i64.saturating_mul(1_i64 << exponent), 1_800);
    Duration::seconds(seconds)
}

fn summary_hash(summary: &AnnouncementSummary) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(summary)?)
    ))
}

fn decode_announcement_data(sub: &Subscription) -> AnnouncementSubscriptionData {
    sub.data_as::<AnnouncementSubscriptionData>()
        .unwrap_or_default()
}

impl WwRepository {
    async fn ensure_announcement_feed(
        tx: &Transaction,
        source: &str,
        now: DateTime<Utc>,
    ) -> Result<()> {
        kv::ensure_feed(tx, source, now).await
    }

    /// 校验本群公告订阅管理权限：允许本群群主/群管理员、框架管理员，或已获后台群配置授权的成员操作。
    async fn require_announcement_manager(
        &self,
        owner: &ResolvedOwner,
        target: &NativeNotificationTarget,
        is_group_admin: bool,
    ) -> Result<nuono_plugin::identity::CanonicalGroup> {
        super::groups::require_group_owner(owner, target)?;
        self.ensure_owner_current(owner).await?;
        let group = self.ensure_group(target).await?;
        let allowed = is_group_admin
            || self.ensure_administrator(owner).await.is_ok()
            || self
                .db
                .group_configuration(&owner.access, &group)
                .await
                .is_ok_and(|cfg| cfg.can_configure);
        if !allowed {
            return Err(user_error(
                "抱歉，仅群主、群管理员或机器人管理员可设置本群公告订阅。",
            ));
        }
        Ok(group)
    }

    pub async fn enable_announcement_target(
        &self,
        owner: &ResolvedOwner,
        source: &str,
        target: &NativeNotificationTarget,
        is_group_admin: bool,
        now: DateTime<Utc>,
    ) -> Result<AnnouncementTargetStatus> {
        let _group = self
            .require_announcement_manager(owner, target, is_group_admin)
            .await?;
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        Self::ensure_announcement_feed(&tx, source, now).await?;
        let feed = kv::lock_feed(&tx, source).await?;
        tx.commit().await?;

        let (sub_target, conversation) = target.to_subscription_target()?;
        let data = AnnouncementSubscriptionData {
            source_key: source.to_owned(),
            start_seq: feed.catalog_seq,
            native_target: Some(target.clone()),
        };
        let mut request = SubscriptionRequest::for_group(TOPIC_ANNOUNCEMENT, sub_target)?
            .subject("", ANNOUNCEMENT_TOPIC_TITLE)
            .data(data)?;
        if let Some(conv) = conversation {
            request = request.conversation(conv);
        }
        let saved = self.subscriptions.subscribe(request).await?;
        Ok(Self::announcement_status(&saved))
    }

    pub async fn disable_announcement_target(
        &self,
        owner: &ResolvedOwner,
        target: &NativeNotificationTarget,
        is_group_admin: bool,
        _now: DateTime<Utc>,
    ) -> Result<bool> {
        let group = self
            .require_announcement_manager(owner, target, is_group_admin)
            .await?;
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        tx.commit().await?;

        let existing = self
            .subscriptions
            .list_all(SubscriptionQuery::for_topic(TOPIC_ANNOUNCEMENT).group_id(group.id))
            .await?;
        let mut removed = false;
        for row in existing {
            if self.subscriptions.remove_by_id(row.id).await? {
                removed = true;
            }
        }
        Ok(removed)
    }

    fn announcement_status(row: &Subscription) -> AnnouncementTargetStatus {
        let data = decode_announcement_data(row);
        AnnouncementTargetStatus {
            target_id: row.id,
            source_key: data.source_key,
            enabled: row.enabled,
            revision: row.revision,
            start_seq: data.start_seq,
        }
    }

    pub async fn announcement_target_status(
        &self,
        target: &NativeNotificationTarget,
    ) -> Result<Option<AnnouncementTargetStatus>> {
        let Some(group) = self.find_native_group(target).await? else {
            return Ok(None);
        };
        let rows = self
            .subscriptions
            .list_all(SubscriptionQuery::for_topic(TOPIC_ANNOUNCEMENT).group_id(group.id))
            .await?;
        Ok(rows.first().map(Self::announcement_status))
    }

    /// 切换公告源或接入由控制台一键开启的新群订阅时，将其对齐到当前来源目录序号，避免补发历史公告。
    pub async fn switch_announcement_source(
        &self,
        source: &str,
        now: DateTime<Utc>,
    ) -> Result<u64> {
        let active = self.subscriptions.deliverable(TOPIC_ANNOUNCEMENT).await?;
        let stale: Vec<Subscription> = active
            .into_iter()
            .filter(|row| decode_announcement_data(row).source_key != source)
            .collect();
        if stale.is_empty() {
            return Ok(0);
        }
        let tx = self.db.begin().await?;
        Self::ensure_announcement_feed(&tx, source, now).await?;
        let feed = kv::lock_feed(&tx, source).await?;
        tx.commit().await?;

        let mut changed = 0u64;
        for row in stale {
            let mut data = decode_announcement_data(&row);
            data.source_key = source.to_owned();
            data.start_seq = feed.catalog_seq;
            let request = SubscriptionRequest::for_group(TOPIC_ANNOUNCEMENT, row.target)?
                .subject("", ANNOUNCEMENT_TOPIC_TITLE)
                .data(data)?;
            self.subscriptions.subscribe(request).await?;
            changed += 1;
        }
        Ok(changed)
    }

    pub async fn claim_announcement_feed(
        &self,
        source: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<AnnouncementFeedClaim>> {
        let has_target = self
            .subscriptions
            .deliverable(TOPIC_ANNOUNCEMENT)
            .await?
            .into_iter()
            .any(|row| decode_announcement_data(&row).source_key == source);
        if !has_target {
            return Ok(None);
        }
        let now_ms = now.timestamp_millis();
        if let Some(existing) = kv::read_feed(&self.db, source).await? {
            let leased = existing.lease_until.is_some_and(|until| until > now_ms);
            if leased || existing.next_due_at > now_ms {
                return Ok(None);
            }
        }
        let tx = self.db.begin().await?;
        Self::ensure_announcement_feed(&tx, source, now).await?;
        let mut feed = kv::read_feed_on(&tx, source).await?;
        let leased = feed.lease_until.is_some_and(|until| until > now_ms);
        if leased || feed.next_due_at > now_ms {
            tx.commit().await?;
            return Ok(None);
        }
        feed.revision += 1;
        feed.lease_until = Some((now + Duration::seconds(LEASE_SECONDS)).timestamp_millis());
        kv::save_feed(&tx, &mut feed).await?;
        tx.commit().await?;
        Ok(Some(AnnouncementFeedClaim::try_from(feed)?))
    }

    pub async fn set_announcement_poll_interval(
        &self,
        source: &str,
        interval_seconds: i64,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let interval = interval_seconds.clamp(60, 3600);
        let Some(existing) = kv::read_feed(&self.db, source).await? else {
            return Ok(());
        };
        if existing.poll_interval_seconds == interval {
            return Ok(());
        }
        let tx = self.db.begin().await?;
        let mut feed = kv::read_feed_on(&tx, source).await?;
        if feed.poll_interval_seconds == interval {
            tx.commit().await?;
            return Ok(());
        }
        feed.poll_interval_seconds = interval;
        if let Some(last_ms) = feed.last_polled_at {
            let due = last_ms + interval * 1000;
            if due < feed.next_due_at {
                feed.next_due_at = std::cmp::max(due, now.timestamp_millis());
            }
        }
        kv::save_feed(&tx, &mut feed).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn complete_announcement_snapshot(
        &self,
        claim: &AnnouncementFeedClaim,
        summaries: &[AnnouncementSummary],
        now: DateTime<Utc>,
        next_due_at: DateTime<Utc>,
    ) -> Result<usize> {
        let now_ms = now.timestamp_millis();
        let mut initial_baseline = false;
        let mut new_count = 0usize;
        let mut new_seq = 0i64;
        for attempt in 0..kv::MAX_CACHE_CAS_RETRIES {
            let tx = self.db.begin().await?;
            let mut feed = kv::read_feed_on(&tx, &claim.source_key).await?;
            if feed.revision != claim.revision
                || feed
                    .stamp
                    .as_ref()
                    .is_none_or(|s| s.generation != claim.generation)
            {
                tx.commit().await?;
                return Ok(0);
            }
            initial_baseline = !feed.initialized;
            new_count = 0;
            new_seq = feed.catalog_seq;
            let committed = kv::try_mutate_cache_on(&tx, &claim.source_key, |cache| {
                let mut seen_ids: HashSet<String> =
                    cache.items.iter().map(|i| i.event_id.clone()).collect();
                for summary in summaries {
                    let event_id = summary.post_id.clone();
                    let hash = summary_hash(summary)?;
                    if let Some(existing) = cache.items.iter_mut().find(|i| i.event_id == event_id)
                    {
                        if existing.summary_hash.as_deref() != Some(hash.as_str()) {
                            existing.summary_hash = Some(hash);
                            existing.summary = Some(summary.clone());
                        }
                        continue;
                    }
                    if !seen_ids.insert(event_id.clone()) {
                        continue;
                    }
                    new_seq += 1;
                    // 首次建立基线时直接跳过存量公告，避免把历史公告刷屏推送给订阅群。
                    let detail_state = if initial_baseline {
                        "skipped"
                    } else {
                        new_count += 1;
                        "pending"
                    };
                    cache.items.push(CachedAnnouncementItem {
                        source_key: claim.source_key.clone(),
                        event_id,
                        first_seen_seq: new_seq,
                        first_seen_at_ms: now_ms,
                        summary_hash: Some(hash),
                        summary: Some(summary.clone()),
                        detail: None,
                        detail_state: detail_state.into(),
                        revision: 0,
                        attempts: 0,
                        next_due_at_ms: now_ms,
                    });
                }
                Ok(kv::CacheUpdate::Write(()))
            })
            .await?;
            if committed.is_none() {
                tx.rollback().await?;
                if attempt + 1 < kv::MAX_CACHE_CAS_RETRIES {
                    tokio::task::yield_now().await;
                    continue;
                }
                return Err(anyhow!("公告缓存并发冲突次数过多，请稍后重试"));
            }

            feed.initialized = true;
            feed.catalog_seq = new_seq;
            feed.attempts = 0;
            feed.last_polled_at = Some(now_ms);
            feed.lease_until = None;
            feed.next_due_at = next_due_at.timestamp_millis();
            kv::save_feed(&tx, &mut feed).await?;
            tx.commit().await?;
            break;
        }

        if initial_baseline && new_seq > 0 {
            let active = self.subscriptions.deliverable(TOPIC_ANNOUNCEMENT).await?;
            for row in active {
                let mut data = decode_announcement_data(&row);
                if data.source_key == claim.source_key && data.start_seq == 0 {
                    data.start_seq = new_seq;
                    let request = SubscriptionRequest::for_group(TOPIC_ANNOUNCEMENT, row.target)?
                        .subject("", ANNOUNCEMENT_TOPIC_TITLE)
                        .data(data)?;
                    self.subscriptions.subscribe(request).await?;
                }
            }
        }
        Ok(new_count)
    }

    pub async fn fail_announcement_feed(
        &self,
        claim: &AnnouncementFeedClaim,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let tx = self.db.begin().await?;
        let mut feed = kv::read_feed_on(&tx, &claim.source_key).await?;
        if feed.revision != claim.revision {
            tx.commit().await?;
            return Ok(());
        }
        feed.attempts += 1;
        feed.lease_until = None;
        feed.next_due_at = (now + retry_backoff(feed.attempts)).timestamp_millis();
        kv::save_feed(&tx, &mut feed).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn announcement_item(
        &self,
        source: &str,
        event_id: &str,
    ) -> Result<Option<AnnouncementItem>> {
        let cache = kv::read_cache(&self.db, source).await?;
        cache
            .items
            .into_iter()
            .find(|i| i.event_id == event_id)
            .map(AnnouncementItem::try_from)
            .transpose()
    }

    pub async fn due_announcement_items(
        &self,
        source: &str,
        now: DateTime<Utc>,
        after: Option<&AnnouncementItem>,
        limit: u64,
    ) -> Result<Vec<AnnouncementItem>> {
        let now_ms = now.timestamp_millis();
        let cache = kv::read_cache(&self.db, source).await?;
        let mut due: Vec<CachedAnnouncementItem> = cache
            .items
            .into_iter()
            .filter(|i| i.detail_state == "pending" && i.next_due_at_ms <= now_ms)
            .collect();
        due.sort_by(|a, b| {
            a.next_due_at_ms
                .cmp(&b.next_due_at_ms)
                .then(a.event_id.cmp(&b.event_id))
        });
        let filtered = due.into_iter().filter(|item| match after {
            Some(prev) => {
                (item.next_due_at_ms, item.event_id.as_str())
                    > (prev.next_due_at.timestamp_millis(), prev.event_id.as_str())
            }
            None => true,
        });
        filtered
            .take(limit.clamp(1, 64) as usize)
            .map(AnnouncementItem::try_from)
            .collect()
    }

    pub async fn claim_announcement_item(
        &self,
        item: &AnnouncementItem,
        now: DateTime<Utc>,
    ) -> Result<Option<AnnouncementItem>> {
        let now_ms = now.timestamp_millis();
        let lease_ms = (now + Duration::seconds(LEASE_SECONDS)).timestamp_millis();
        kv::mutate_cache(&self.db, &item.source_key, |cache| {
            let Some(row) = cache.items.iter_mut().find(|i| i.event_id == item.event_id) else {
                return Ok(kv::CacheUpdate::Unchanged(None));
            };
            if row.detail_state != "pending"
                || row.revision != item.revision
                || row.next_due_at_ms > now_ms
            {
                return Ok(kv::CacheUpdate::Unchanged(None));
            }
            row.revision += 1;
            row.next_due_at_ms = lease_ms;
            Ok(kv::CacheUpdate::Write(Some(AnnouncementItem::try_from(
                row.clone(),
            )?)))
        })
        .await
    }

    pub async fn save_announcement_detail(
        &self,
        claim: &AnnouncementItem,
        detail: &AnnouncementDetail,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let active_targets: Vec<(Subscription, AnnouncementSubscriptionData)> = self
            .subscriptions
            .deliverable(TOPIC_ANNOUNCEMENT)
            .await?
            .into_iter()
            .filter_map(|row| {
                let data = decode_announcement_data(&row);
                (data.source_key == claim.source_key).then_some((row, data))
            })
            .collect();
        let now_ms = now.timestamp_millis();
        kv::mutate_cache(&self.db, &claim.source_key, |cache| {
            let Some(row) = cache
                .items
                .iter_mut()
                .find(|i| i.event_id == claim.event_id)
            else {
                return Ok(kv::CacheUpdate::Unchanged(()));
            };
            if row.revision != claim.revision {
                return Ok(kv::CacheUpdate::Unchanged(()));
            }
            let seq = row.first_seen_seq;
            row.detail = Some(detail.clone());
            row.detail_state = "eligible".into();
            row.revision += 1;
            row.attempts = 0;
            row.next_due_at_ms = now_ms;

            for (target, data) in &active_targets {
                if seq <= data.start_seq {
                    continue;
                }
                let exists = cache.deliveries.iter().any(|d| {
                    d.event_id == claim.event_id
                        && d.target_id == target.id
                        && d.target_revision == target.revision
                });
                if exists {
                    continue;
                }
                cache.next_delivery_id += 1;
                cache.deliveries.push(CachedDelivery {
                    id: cache.next_delivery_id,
                    source_key: claim.source_key.clone(),
                    event_id: claim.event_id.clone(),
                    target_id: target.id,
                    target_revision: target.revision,
                    revision: 0,
                    status: "pending".into(),
                    attempts: 0,
                    payload_hash: None,
                    page_count: 0,
                    next_page: 0,
                    next_attempt_at_ms: now_ms,
                    delivered_at_ms: None,
                });
            }
            Ok(kv::CacheUpdate::Write(()))
        })
        .await
    }

    pub async fn fail_announcement_item(
        &self,
        claim: &AnnouncementItem,
        now: DateTime<Utc>,
    ) -> Result<()> {
        kv::mutate_cache(&self.db, &claim.source_key, |cache| {
            if let Some(row) = cache
                .items
                .iter_mut()
                .find(|i| i.event_id == claim.event_id)
                && row.revision == claim.revision
                && row.detail_state == "pending"
            {
                row.attempts += 1;
                row.next_due_at_ms = (now + retry_backoff(row.attempts)).timestamp_millis();
                return Ok(kv::CacheUpdate::Write(()));
            }
            Ok(kv::CacheUpdate::Unchanged(()))
        })
        .await
    }

    pub async fn due_announcement_deliveries(
        &self,
        source: &str,
        now: DateTime<Utc>,
        after: Option<&AnnouncementDelivery>,
        limit: u64,
    ) -> Result<Vec<AnnouncementDelivery>> {
        let now_ms = now.timestamp_millis();
        let cache = kv::read_cache(&self.db, source).await?;
        let active_targets: HashMap<(i64, i64), (Subscription, Option<NativeNotificationTarget>)> =
            self.subscriptions
                .deliverable(TOPIC_ANNOUNCEMENT)
                .await?
                .into_iter()
                .filter_map(|row| {
                    let data = decode_announcement_data(&row);
                    (data.source_key == source)
                        .then_some(((row.id, row.revision), (row, data.native_target)))
                })
                .collect();
        let items_by_id: HashMap<&str, &CachedAnnouncementItem> = cache
            .items
            .iter()
            .map(|i| (i.event_id.as_str(), i))
            .collect();
        let mut due: Vec<AnnouncementDelivery> = Vec::new();
        for delivery in &cache.deliveries {
            if delivery.status != "pending" || delivery.next_attempt_at_ms > now_ms {
                continue;
            }
            let Some((subscription, native_target)) =
                active_targets.get(&(delivery.target_id, delivery.target_revision))
            else {
                continue;
            };
            let Some(item) = items_by_id.get(delivery.event_id.as_str()) else {
                continue;
            };
            let (Some(summary), Some(detail)) = (&item.summary, &item.detail) else {
                continue;
            };
            let next_attempt_at = DateTime::from_timestamp_millis(delivery.next_attempt_at_ms)
                .ok_or_else(|| anyhow!("公告投递时间无效"))?;
            due.push(AnnouncementDelivery {
                id: delivery.id,
                source_key: delivery.source_key.clone(),
                event_id: delivery.event_id.clone(),
                target_id: delivery.target_id,
                target_revision: delivery.target_revision,
                subscription: subscription.clone(),
                native_target: native_target.clone(),
                revision: delivery.revision,
                attempts: delivery.attempts,
                payload_hash: delivery.payload_hash.clone(),
                page_count: delivery.page_count,
                next_page: delivery.next_page,
                next_attempt_at,
                summary: summary.clone(),
                detail: detail.clone(),
            });
        }
        due.sort_by(|a, b| {
            a.next_attempt_at
                .cmp(&b.next_attempt_at)
                .then(a.id.cmp(&b.id))
        });
        Ok(due
            .into_iter()
            .filter(|d| match after {
                Some(prev) => (d.next_attempt_at, d.id) > (prev.next_attempt_at, prev.id),
                None => true,
            })
            .take(limit.clamp(1, 64) as usize)
            .collect())
    }

    pub async fn claim_announcement_delivery(
        &self,
        delivery: &AnnouncementDelivery,
        now: DateTime<Utc>,
    ) -> Result<Option<AnnouncementDelivery>> {
        if !self.announcement_delivery_is_current(delivery, now).await? {
            return Ok(None);
        }
        let now_ms = now.timestamp_millis();
        let lease_ms = (now + Duration::seconds(LEASE_SECONDS)).timestamp_millis();
        kv::mutate_cache(&self.db, &delivery.source_key, |cache| {
            let Some(row) = cache.deliveries.iter_mut().find(|d| d.id == delivery.id) else {
                return Ok(kv::CacheUpdate::Unchanged(None));
            };
            if row.status != "pending"
                || row.revision != delivery.revision
                || row.next_attempt_at_ms > now_ms
            {
                return Ok(kv::CacheUpdate::Unchanged(None));
            }
            row.revision += 1;
            row.next_attempt_at_ms = lease_ms;
            let mut updated = delivery.clone();
            updated.revision = row.revision;
            updated.next_attempt_at = DateTime::from_timestamp_millis(lease_ms)
                .ok_or_else(|| anyhow!("公告租约时间无效"))?;
            Ok(kv::CacheUpdate::Write(Some(updated)))
        })
        .await
    }

    pub async fn announcement_delivery_is_current(
        &self,
        delivery: &AnnouncementDelivery,
        _now: DateTime<Utc>,
    ) -> Result<bool> {
        let rows = self.subscriptions.deliverable(TOPIC_ANNOUNCEMENT).await?;
        Ok(rows.into_iter().any(|row| {
            row.id == delivery.target_id
                && row.revision == delivery.target_revision
                && decode_announcement_data(&row).source_key == delivery.source_key
        }))
    }

    pub async fn prepare_announcement_delivery(
        &self,
        delivery: &AnnouncementDelivery,
        payload_hash: &str,
        page_count: usize,
        now: DateTime<Utc>,
    ) -> Result<Option<AnnouncementDelivery>> {
        let lease_ms = (now + Duration::seconds(LEASE_SECONDS)).timestamp_millis();
        kv::mutate_cache(&self.db, &delivery.source_key, |cache| {
            let Some(row) = cache.deliveries.iter_mut().find(|d| d.id == delivery.id) else {
                return Ok(kv::CacheUpdate::Unchanged(None));
            };
            if row.status != "pending" || row.revision != delivery.revision {
                return Ok(kv::CacheUpdate::Unchanged(None));
            }
            if row.payload_hash.as_deref() != Some(payload_hash) || row.page_count != page_count {
                row.payload_hash = Some(payload_hash.into());
                row.page_count = page_count;
                row.next_page = 0;
            }
            row.revision += 1;
            row.next_attempt_at_ms = lease_ms;
            let mut updated = delivery.clone();
            updated.revision = row.revision;
            updated.payload_hash = row.payload_hash.clone();
            updated.page_count = row.page_count;
            updated.next_page = row.next_page;
            Ok(kv::CacheUpdate::Write(Some(updated)))
        })
        .await
    }

    pub async fn mark_announcement_page_delivered(
        &self,
        delivery: &AnnouncementDelivery,
        now: DateTime<Utc>,
    ) -> Result<Option<AnnouncementDelivery>> {
        let lease_ms = (now + Duration::seconds(LEASE_SECONDS)).timestamp_millis();
        kv::mutate_cache(&self.db, &delivery.source_key, |cache| {
            let Some(row) = cache.deliveries.iter_mut().find(|d| d.id == delivery.id) else {
                return Ok(kv::CacheUpdate::Unchanged(None));
            };
            if row.status != "pending" || row.revision != delivery.revision {
                return Ok(kv::CacheUpdate::Unchanged(None));
            }
            row.next_page = (row.next_page + 1).min(row.page_count);
            row.revision += 1;
            row.next_attempt_at_ms = lease_ms;
            let mut updated = delivery.clone();
            updated.revision = row.revision;
            updated.next_page = row.next_page;
            Ok(kv::CacheUpdate::Write(Some(updated)))
        })
        .await
    }

    pub async fn mark_announcement_delivered(
        &self,
        delivery: &AnnouncementDelivery,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let now_ms = now.timestamp_millis();
        kv::mutate_cache(&self.db, &delivery.source_key, |cache| {
            if let Some(row) = cache.deliveries.iter_mut().find(|d| d.id == delivery.id)
                && row.revision == delivery.revision
            {
                row.status = "delivered".into();
                row.revision += 1;
                row.delivered_at_ms = Some(now_ms);
                return Ok(kv::CacheUpdate::Write(()));
            }
            Ok(kv::CacheUpdate::Unchanged(()))
        })
        .await?;
        let _ = self
            .subscriptions
            .mark_delivered(
                delivery.target_id,
                delivery.target_revision,
                CursorMatch::Any,
                Some(&delivery.event_id),
            )
            .await;
        Ok(())
    }

    pub async fn fail_announcement_delivery(
        &self,
        delivery: &AnnouncementDelivery,
        now: DateTime<Utc>,
        error_message: &str,
    ) -> Result<()> {
        kv::mutate_cache(&self.db, &delivery.source_key, |cache| {
            if let Some(row) = cache.deliveries.iter_mut().find(|d| d.id == delivery.id)
                && row.status == "pending"
                && row.revision == delivery.revision
            {
                row.attempts += 1;
                row.next_attempt_at_ms = (now + retry_backoff(row.attempts)).timestamp_millis();
                return Ok(kv::CacheUpdate::Write(()));
            }
            Ok(kv::CacheUpdate::Unchanged(()))
        })
        .await?;
        let _ = self
            .subscriptions
            .mark_failed(
                delivery.target_id,
                delivery.target_revision,
                error_message,
                DeliveryFailurePolicy::default_circuit_breaker(),
            )
            .await;
        Ok(())
    }
}
