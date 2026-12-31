use crate::{
    database::{
        WwRepository,
        master_notifications::{MasterNotificationSubscription, validate_master_native},
    },
    identity::NativeOwner,
    integrations::kuro::observer::{KuroApiObservation, KuroResponseObserver},
    native_delivery::{NativeNotificationTarget, managed_delivery},
};
use anyhow::{Result, ensure};
use nuono_plugin::{Bot, PluginTaskScope};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{sync::Notify, time::Instant};

const DEDUP_WINDOW: Duration = Duration::from_secs(300);
type Counts = BTreeMap<KuroApiObservation, u64>;
#[derive(Clone, Copy, Default)]
struct CleanupCounts {
    groups: u64,
    associations: u64,
}
pub type MasterNotificationServiceHandle = Arc<Mutex<Option<Arc<MasterNotificationService>>>>;

pub struct MasterNotificationService {
    repository: WwRepository,
    bot: Option<Arc<Bot>>,
    tasks: Arc<PluginTaskScope>,
    // Thirty local endpoint variants × three local error variants: bounded without raw strings.
    pending: Mutex<Counts>,
    pending_cleanup: Mutex<CleanupCounts>,
    signal: Notify,
    started: AtomicBool,
}

impl MasterNotificationService {
    pub fn new(
        repository: WwRepository,
        bot: Option<Arc<Bot>>,
        tasks: Arc<PluginTaskScope>,
    ) -> Arc<Self> {
        Arc::new(Self {
            repository,
            bot,
            tasks,
            pending: Mutex::new(BTreeMap::new()),
            pending_cleanup: Mutex::new(CleanupCounts::default()),
            signal: Notify::new(),
            started: AtomicBool::new(false),
        })
    }
    /// 仅接收已确认的 SQL 清理计数，绝不记录账号身份或明文凭据。
    #[cfg(test)]
    pub fn observe_credential_cleanup(&self, groups: usize, associations: u64) {
        if groups == 0 || self.tasks.is_closed() || !self.started.load(Ordering::Acquire) {
            return;
        }
        let mut counts = self
            .pending_cleanup
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        counts.groups = counts.groups.saturating_add(groups as u64);
        counts.associations = counts.associations.saturating_add(associations);
        drop(counts);
        self.signal.notify_one();
    }

    /// One managed worker handles all observations. No request waits for delivery.
    pub fn start(self: &Arc<Self>) -> Result<()> {
        ensure!(!self.tasks.is_closed(), "主人异常通知服务已停用");
        if self.bot.is_none() {
            return Ok(());
        }
        if self.started.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let service = self.clone();
        if !self.tasks.try_spawn("master-api-observer", async move {
            service.run().await;
        }) {
            self.started.store(false, Ordering::Release);
            anyhow::bail!("主人异常通知任务未启动");
        }
        Ok(())
    }

    async fn run(self: Arc<Self>) {
        let mut next_allowed = Instant::now();
        loop {
            if self.tasks.is_closed() {
                return;
            }
            let empty = self
                .pending
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .is_empty()
                && self
                    .pending_cleanup
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .groups
                    == 0;
            if empty {
                self.signal.notified().await;
                continue;
            }
            if next_allowed > Instant::now() {
                tokio::time::sleep_until(next_allowed).await;
            }
            if self.tasks.is_closed() {
                return;
            }
            let counts =
                std::mem::take(&mut *self.pending.lock().unwrap_or_else(|p| p.into_inner()));
            let cleanup = std::mem::take(
                &mut *self
                    .pending_cleanup
                    .lock()
                    .unwrap_or_else(|p| p.into_inner()),
            );
            if counts.is_empty() && cleanup.groups == 0 {
                continue;
            }
            match tokio::time::timeout(
                Duration::from_secs(60),
                self.deliver_counts(counts, cleanup),
            )
            .await
            {
                Ok(Ok(false)) => {} // No subscription, hence no outgoing message.
                Ok(Ok(true)) => next_allowed = Instant::now() + DEDUP_WINDOW,
                _ => {
                    // An unknown receipt is not retried. Only newly observed errors enter
                    // the next batch, after the normal deduplication window.
                    tracing::warn!("主人异常通知未确认完成");
                    next_allowed = Instant::now() + DEDUP_WINDOW;
                }
            }
        }
    }

    async fn deliver_counts(&self, counts: Counts, cleanup: CleanupCounts) -> Result<bool> {
        let targets = self.repository.master_notification_targets().await?;
        if targets.is_empty() {
            return Ok(false);
        }
        let Some(bot) = self.bot.clone() else {
            return Ok(false);
        };
        ensure!(counts.len() <= 90, "异常计数类型超过预算");
        let total = counts
            .values()
            .fold(0u64, |total, count| total.saturating_add(*count));
        let mut text = "【联系主人】鸣潮维护通知\n同类通知按五分钟窗口合并。\n".to_owned();
        if total > 0 {
            text.push_str(&format!("库街区异常观察：{total} 次\n"));
        }
        if cleanup.groups > 0 {
            text.push_str(&format!(
                "SQL 清理已完成：{} 组已确认失效凭据、{} 条登录关联。绑定与面板保留。\n",
                cleanup.groups, cleanup.associations
            ));
        }
        for (event, count) in counts {
            text.push_str(&format!(
                "{} · {} ({})：{} 次\n",
                event.endpoint_key(),
                event.error_label(),
                event.error_key(),
                count
            ));
        }
        ensure!(text.len() <= 16 * 1024, "异常通知超过文本预算");
        let mut attempted = false;
        for target in targets {
            if self.tasks.is_closed() {
                break;
            }
            if !self
                .repository
                .master_notification_is_current(&target)
                .await?
            {
                continue;
            }
            attempted = true;
            if self
                .notify_target(bot.clone(), target, text.clone())
                .await
                .is_err()
            {
                // Never print a destination, raw response, or transport error here.
                tracing::warn!("主人异常通知到达状态不明，当前批次不重试");
            }
        }
        Ok(attempted)
    }

    async fn notify_target(
        &self,
        bot: Arc<Bot>,
        subscription: MasterNotificationSubscription,
        text: String,
    ) -> Result<()> {
        let repository = self.repository.clone();
        managed_delivery(
            &self.tasks,
            "master-api-notice",
            async move {
                if let Some(native) = subscription.native_target.as_ref() {
                    native.validate_for_owner(&subscription.owner)?;
                }
                if !repository
                    .master_notification_is_current(&subscription)
                    .await?
                {
                    return Ok(());
                }
                let result = tokio::time::timeout(
                    Duration::from_secs(8),
                    crate::native_delivery::send_subscription_native_notify(
                        &bot,
                        &subscription.subscription,
                        subscription.native_target.as_ref(),
                        text,
                    ),
                )
                .await
                .map_err(|_| anyhow::anyhow!("主人异常通知到达状态不明"))
                .and_then(|res| res);
                match result {
                    Ok(()) => {
                        let _ = repository
                            .mark_master_notification_delivered(&subscription)
                            .await;
                        Ok(())
                    }
                    Err(err) => {
                        let _ = repository
                            .mark_master_notification_failed(&subscription, &err.to_string())
                            .await;
                        Err(err)
                    }
                }
            },
            None,
        )
        .await
    }

    pub async fn subscribe(
        &self,
        native: &NativeOwner,
        target: &NativeNotificationTarget,
    ) -> Result<String> {
        validate_master_native(native)?;
        ensure!(
            !self.tasks.is_closed() && self.started.load(Ordering::Acquire),
            "主人异常通知任务尚未就绪"
        );
        let owner = self.repository.resolve_owner(native).await?;
        self.repository
            .set_master_notification_target(&owner, target, true, chrono::Utc::now())
            .await?;
        Ok("已订阅本人原生私聊的主人异常通知。库街区非预期异常将按五分钟窗口合并，通知只包含本地定义的类型、计数和接口标识。".into())
    }
    pub async fn unsubscribe(
        &self,
        native: &NativeOwner,
        target: &NativeNotificationTarget,
    ) -> Result<String> {
        validate_master_native(native)?;
        ensure!(!self.tasks.is_closed(), "主人异常通知服务已停用");
        let owner = self.repository.resolve_owner(native).await?;
        self.repository
            .set_master_notification_target(&owner, target, false, chrono::Utc::now())
            .await?;
        Ok("已取消本人的主人异常通知订阅。".into())
    }
    pub async fn status(
        &self,
        native: &NativeOwner,
        target: &NativeNotificationTarget,
    ) -> Result<String> {
        validate_master_native(native)?;
        ensure!(!self.tasks.is_closed(), "主人异常通知服务已停用");
        let owner = self.repository.resolve_owner(native).await?;
        let enabled = self
            .repository
            .master_notification_status(&owner, target)
            .await?;
        Ok(format!(
            "主人异常通知：{}\n观察任务：{}\n合并间隔：五分钟；仅发送规范化类型/计数/接口标识。",
            if enabled {
                "已订阅本人私聊"
            } else {
                "未订阅"
            },
            if self.started.load(Ordering::Acquire) {
                "已就绪"
            } else {
                "未启动"
            }
        ))
    }

    pub async fn reply(
        &self,
        bot: Bot,
        native: NativeOwner,
        target: NativeNotificationTarget,
        text: String,
    ) -> Result<()> {
        let repository = self.repository.clone();
        managed_delivery(
            &self.tasks,
            "master-subscription-result",
            async move {
                validate_master_native(&native)?;
                let owner = repository.resolve_owner(&native).await?;
                target.validate_for_owner(&owner)?;
                repository.ensure_owner_current(&owner).await?;
                bot.send_native_routed_notify(&target.route, &target.target, text)
                    .await?;
                Ok(())
            },
            None,
        )
        .await
    }
}

impl KuroResponseObserver for MasterNotificationService {
    fn observe(&self, event: KuroApiObservation) {
        if self.tasks.is_closed() || !self.started.load(Ordering::Acquire) {
            return;
        }
        let mut counts = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        let count = counts.entry(event).or_default();
        *count = count.saturating_add(1);
        drop(counts);
        self.signal.notify_one();
    }
}

#[cfg(test)]
#[path = "contract_tests.rs"]
mod contract_tests;
