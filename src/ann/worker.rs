use std::{sync::Arc, time::Duration};

use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use nuono_plugin::{Bot, config::PluginConfigHandle, domain::MessageSegment};
use tokio::sync::Mutex;

use super::{
    AnnouncementRenderer, AnnouncementSource,
    service::{ANNOUNCEMENT_POLL_MINUTES, page_messages, push_enabled, send_link},
};
use crate::database::{AnnouncementDelivery, AnnouncementItem, WwRepository};

struct PreparedPayload {
    messages: Vec<Vec<MessageSegment>>,
    hash: String,
}
type Prepared = Arc<PreparedPayload>;
type PreparedSlot = Arc<Mutex<Option<Prepared>>>;
type RenderCache = Arc<Mutex<Vec<(String, PreparedSlot)>>>;

#[derive(Clone)]
pub struct AnnouncementWorker {
    repository: WwRepository,
    source: Arc<dyn AnnouncementSource>,
    renderer: Arc<dyn AnnouncementRenderer>,
    bot: Arc<Bot>,
    config: Option<PluginConfigHandle>,
}

#[derive(Clone, Copy)]
enum Clock {
    Live,
    Fixed(DateTime<Utc>),
}
impl Clock {
    fn now(self) -> DateTime<Utc> {
        match self {
            Self::Live => Utc::now(),
            Self::Fixed(now) => now,
        }
    }
}

impl AnnouncementWorker {
    pub fn new(
        repository: WwRepository,
        source: Arc<dyn AnnouncementSource>,
        renderer: Arc<dyn AnnouncementRenderer>,
        bot: impl Into<Arc<Bot>>,
        config: Option<PluginConfigHandle>,
    ) -> Self {
        Self {
            repository,
            source,
            renderer,
            bot: bot.into(),
            config,
        }
    }
    pub async fn tick(&self) -> Result<()> {
        self.run(Clock::Live).await
    }
    pub async fn tick_at(&self, now: DateTime<Utc>) -> Result<()> {
        self.run(Clock::Fixed(now)).await
    }

    fn current(&self, key: &str) -> bool {
        push_enabled(self.config.as_ref())
            && self
                .source
                .current_key()
                .is_ok_and(|current| current == key)
    }

    async fn run(&self, clock: Clock) -> Result<()> {
        if !push_enabled(self.config.as_ref()) {
            return Ok(());
        }
        self.source.refresh_source().await;
        let key = self.source.current_key()?;
        self.repository
            .switch_announcement_source(&key, clock.now())
            .await?;
        self.repository
            .set_announcement_poll_interval(&key, ANNOUNCEMENT_POLL_MINUTES * 60, clock.now())
            .await?;
        if let Some(claim) = self
            .repository
            .claim_announcement_feed(&key, clock.now())
            .await?
        {
            let fetched =
                tokio::time::timeout(Duration::from_secs(90), self.source.list(&key, true)).await;
            if self.current(&key) {
                match fetched {
                    Ok(Ok(items)) => {
                        self.repository
                            .complete_announcement_snapshot(
                                &claim,
                                &items,
                                clock.now(),
                                clock.now() + chrono::Duration::minutes(ANNOUNCEMENT_POLL_MINUTES),
                            )
                            .await?;
                    }
                    _ => {
                        self.repository
                            .fail_announcement_feed(&claim, clock.now())
                            .await?;
                        tracing::warn!("公告列表获取失败或超时，保留发现游标并稍后重试");
                    }
                }
            }
        }
        let cutoff = clock.now();
        let mut after = None;
        for _ in 0..8 {
            if !self.current(&key) {
                return Ok(());
            }
            let items = self
                .repository
                .due_announcement_items(&key, cutoff, after.as_ref(), 32)
                .await?;
            if items.is_empty() {
                break;
            }
            after = items.last().cloned();
            let mut remaining = items.into_iter();
            let mut running = tokio::task::JoinSet::new();
            loop {
                while running.len() < 4 {
                    let Some(item) = remaining.next() else {
                        break;
                    };
                    let worker = self.clone();
                    running.spawn(async move {
                        match tokio::time::timeout(
                            Duration::from_secs(110),
                            worker.detail(item, clock),
                        )
                        .await
                        {
                            Ok(Ok(())) => {}
                            Ok(Err(err)) => {
                                tracing::warn!(error = %err, "公告详情准备失败，稍后重试");
                            }
                            Err(_) => {
                                tracing::warn!("公告详情准备超时，稍后重试");
                            }
                        }
                    });
                }
                let Some(result) = running.join_next().await else {
                    break;
                };
                if result.is_err() {
                    tracing::warn!("公告详情子任务退出");
                }
            }
        }
        // The cache lasts one callback only. Concurrent groups sharing an item render once.
        let cache: RenderCache = Arc::new(Mutex::new(Vec::new()));
        let mut after = None;
        for _ in 0..8 {
            if !self.current(&key) {
                return Ok(());
            }
            let deliveries = self
                .repository
                .due_announcement_deliveries(&key, cutoff, after.as_ref(), 32)
                .await?;
            if deliveries.is_empty() {
                break;
            }
            after = deliveries.last().cloned();
            let mut remaining = deliveries.into_iter();
            let mut running = tokio::task::JoinSet::new();
            loop {
                while running.len() < 4 {
                    let Some(delivery) = remaining.next() else {
                        break;
                    };
                    let worker = self.clone();
                    let cache = cache.clone();
                    running.spawn(async move {
                        match tokio::time::timeout(
                            Duration::from_secs(110),
                            worker.deliver(delivery, clock, cache),
                        )
                        .await
                        {
                            Ok(Ok(())) => {}
                            Ok(Err(err)) => {
                                tracing::warn!(error = %err, "公告发送失败，该群单独重试");
                            }
                            Err(_) => {
                                tracing::warn!("公告发送超时，该群单独重试");
                            }
                        }
                    });
                }
                let Some(result) = running.join_next().await else {
                    break;
                };
                if result.is_err() {
                    tracing::warn!("公告发送子任务退出");
                }
            }
        }
        Ok(())
    }

    async fn detail(&self, item: AnnouncementItem, clock: Clock) -> Result<()> {
        if !self.current(&item.source_key) {
            return Ok(());
        }
        let Some(item) = self
            .repository
            .claim_announcement_item(&item, clock.now())
            .await?
        else {
            return Ok(());
        };
        let result = tokio::time::timeout(Duration::from_secs(90), async {
            let summary = item
                .summary
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("公告摘要尚未返回"))?;
            let detail = self
                .source
                .detail(&item.source_key, &summary.post_id)
                .await?;
            if self.current(&item.source_key) {
                self.repository
                    .save_announcement_detail(&item, &detail, clock.now())
                    .await?;
            }
            Ok::<(), anyhow::Error>(())
        })
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("公告任务超时")));
        if result.is_err() {
            self.repository
                .fail_announcement_item(&item, clock.now())
                .await?;
        }
        result
    }

    async fn prepared(
        &self,
        delivery: &AnnouncementDelivery,
        cache: RenderCache,
    ) -> Result<Prepared> {
        use sha2::{Digest, Sha256};
        let link = send_link(self.config.as_ref());
        let digest = format!(
            "{}:{}:{:x}",
            delivery.source_key,
            link,
            Sha256::digest(serde_json::to_vec(&delivery.detail)?)
        );
        let slot = {
            let mut entries = cache.lock().await;
            if let Some((_, slot)) = entries.iter().find(|(key, _)| *key == digest) {
                slot.clone()
            } else {
                // Evict an idle entry only; the four active jobs retain their per-item locks.
                if entries.len() >= 2
                    && let Some(index) = entries
                        .iter()
                        .position(|(_, slot)| Arc::strong_count(slot) == 1)
                {
                    entries.remove(index);
                }
                let slot = Arc::new(Mutex::new(None));
                entries.push((digest, slot.clone()));
                slot
            }
        };
        let mut prepared = slot.lock().await;
        if let Some(messages) = &*prepared {
            return Ok(messages.clone());
        }
        let pages = self.renderer.detail(&delivery.detail).await?;
        let messages =
            page_messages(pages, link.then_some(delivery.detail.post_id.as_str())).await?;
        let mut hasher = Sha256::new();
        for message in &messages {
            hasher.update(serde_json::to_vec(message)?);
        }
        let messages = Arc::new(PreparedPayload {
            messages,
            hash: format!("{:x}", hasher.finalize()),
        });
        *prepared = Some(messages.clone());
        Ok(messages)
    }

    async fn deliver(
        &self,
        delivery: AnnouncementDelivery,
        clock: Clock,
        cache: RenderCache,
    ) -> Result<()> {
        if !self.current(&delivery.source_key) {
            return Ok(());
        }
        let Some(mut delivery) = self
            .repository
            .claim_announcement_delivery(&delivery, clock.now())
            .await?
        else {
            return Ok(());
        };
        let result = tokio::time::timeout(Duration::from_secs(90), async {
            let messages = self.prepared(&delivery, cache).await?;
            let Some(prepared_claim) = self
                .repository
                .prepare_announcement_delivery(
                    &delivery,
                    &messages.hash,
                    messages.messages.len(),
                    clock.now(),
                )
                .await?
            else {
                return Ok(());
            };
            delivery = prepared_claim;
            while delivery.next_page < messages.messages.len() {
                let message = &messages.messages[delivery.next_page];
                if !self.current(&delivery.source_key)
                    || !self
                        .repository
                        .announcement_delivery_is_current(&delivery, clock.now())
                        .await?
                {
                    return Ok(());
                }
                // 走宿主解析的在线 Bot 路由发送；路由离线或平台未确认回执时保持待投递。
                crate::native_delivery::send_subscription_native_notify(
                    &self.bot,
                    &delivery.subscription,
                    delivery.native_target.as_ref(),
                    message.clone(),
                )
                .await?;
                let Some(next) = self
                    .repository
                    .mark_announcement_page_delivered(&delivery, clock.now())
                    .await?
                else {
                    return Ok(());
                };
                delivery = next;
            }
            ensure!(
                self.current(&delivery.source_key),
                "公告来源或全局推送开关已改变"
            );
            self.repository
                .mark_announcement_delivered(&delivery, clock.now())
                .await?;
            Ok::<(), anyhow::Error>(())
        })
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("公告任务超时")));
        if let Err(err) = &result {
            self.repository
                .fail_announcement_delivery(&delivery, clock.now(), &err.to_string())
                .await?;
        }
        result
    }
}
