use anyhow::{Result, anyhow};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use nuono_plugin::{Bot, config::PluginConfigHandle, domain::MessageSegment};
use std::{sync::Arc, time::Duration};

use super::plan_stamina;
use crate::{
    bind::LoginService,
    database::{StaminaJob, WwRepository},
    identity::ResolvedOwner,
    integrations::kuro::KuroDailyInfo,
};

#[async_trait]
pub trait StaminaSource: Send + Sync {
    async fn daily(&self, owner: &ResolvedOwner, uid: &str) -> Result<KuroDailyInfo>;
}

#[async_trait]
impl StaminaSource for LoginService {
    async fn daily(&self, owner: &ResolvedOwner, uid: &str) -> Result<KuroDailyInfo> {
        self.daily_for_owner(owner, uid)
            .await?
            .ok_or_else(|| anyhow!("订阅的鸣潮角色已解绑"))
    }
}

#[derive(Clone)]
pub struct StaminaWorker {
    repository: WwRepository,
    source: Arc<dyn StaminaSource>,
    bot: Arc<Bot>,
    config: Option<PluginConfigHandle>,
    scan_cursor: Arc<tokio::sync::Mutex<Option<StaminaJob>>>,
}

#[derive(Clone, Copy)]
enum CheckClock {
    Live,
    Fixed(DateTime<Utc>),
}
impl CheckClock {
    fn now(self) -> DateTime<Utc> {
        match self {
            Self::Live => Utc::now(),
            Self::Fixed(now) => now,
        }
    }
}

impl StaminaWorker {
    pub fn new(
        repository: WwRepository,
        source: Arc<dyn StaminaSource>,
        bot: impl Into<Arc<Bot>>,
        config: Option<PluginConfigHandle>,
    ) -> Self {
        Self {
            repository,
            source,
            bot: bot.into(),
            config,
            scan_cursor: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }

    pub async fn tick(&self) -> Result<()> {
        self.run_tick(CheckClock::Live).await
    }

    fn enabled(&self) -> bool {
        !self.config.as_ref().is_some_and(|config| {
            config
                .snapshot()
                .get("stamina_push_enabled")
                .and_then(serde_json::Value::as_bool)
                == Some(false)
        })
    }

    pub async fn tick_at(&self, now: DateTime<Utc>) -> Result<()> {
        self.run_tick(CheckClock::Fixed(now)).await
    }

    async fn run_tick(&self, clock: CheckClock) -> Result<()> {
        if !self.enabled() {
            return Ok(());
        }
        // Clones share progress and admit one callback at a time. Pending legacy
        // rows keep their due time, so restarting every scan would starve later jobs.
        let Ok(mut cursor) = self.scan_cursor.try_lock() else {
            return Ok(());
        };
        let cutoff = clock.now();
        // Bound each callback, so errors and large backlogs yield to the next scheduled run.
        for _ in 0..8 {
            let jobs = self
                .repository
                .due_stamina_jobs(cutoff, cursor.as_ref(), 32)
                .await?;
            if jobs.is_empty() {
                *cursor = None;
                break;
            }
            let short_page = jobs.len() < 32;
            let mut completed = vec![false; jobs.len()];
            let mut next_completed = 0;
            let mut remaining = jobs.iter().cloned().enumerate();
            let mut running = tokio::task::JoinSet::new();
            loop {
                while running.len() < 4 {
                    let Some((index, job)) = remaining.next() else {
                        break;
                    };
                    let worker = self.clone();
                    // JoinSet is owned by the managed callback; cancellation drops it
                    // and aborts every child, including blocked HTTP and message sends.
                    running.spawn(async move {
                        let owner = job.preferences.owner_user_id;
                        let uid = job.preferences.game_uid.clone();
                        let result = tokio::time::timeout(
                            Duration::from_secs(90),
                            worker.process(job, clock),
                        )
                        .await;
                        match result {
                            Ok(Ok(())) => {}
                            Ok(Err(error)) => {
                                tracing::warn!(%owner,%uid,%error,"鸣潮体力提醒失败，稍后重试")
                            }
                            Err(_) => tracing::warn!(%owner,%uid,"鸣潮体力提醒超时，稍后重试"),
                        }
                        index
                    });
                }
                let Some(result) = running.join_next().await else {
                    break;
                };
                match result {
                    Ok(index) => {
                        completed[index] = true;
                        // Only advance past a completed contiguous prefix. Cancellation
                        // preserves it without skipping any still-running earlier job.
                        while next_completed < completed.len() && completed[next_completed] {
                            *cursor = Some(jobs[next_completed].clone());
                            next_completed += 1;
                        }
                    }
                    Err(error) => tracing::warn!(%error,"鸣潮体力提醒子任务退出"),
                }
            }
            if next_completed < jobs.len() {
                break;
            }
            if short_page {
                *cursor = None;
                break;
            }
        }
        Ok(())
    }

    async fn process(&self, job: StaminaJob, clock: CheckClock) -> Result<()> {
        let Some(owner) = self
            .repository
            .resolve_stored_owner(job.preferences.owner_user_id)
            .await?
        else {
            // Retain enabled targets and historical rows until an operator resolves ownership.
            return Ok(());
        };
        self.repository.ensure_owner_current(&owner).await?;
        let selector = format!("{}@{}", job.preferences.game_uid, job.preferences.server_id);
        // A resolved credential owner does not prove where an old opaque target points.
        // Pause the job until at least one enabled destination has a full native scope.
        if self
            .repository
            .stamina_targets(&owner, &selector, 0, 1)
            .await?
            .is_empty()
        {
            return Ok(());
        }
        let Some(job) = self
            .repository
            .claim_stamina_job(&owner, &job, clock.now())
            .await?
        else {
            return Ok(());
        };
        let uid = &selector;
        let daily = match self.source.daily(&owner, uid).await {
            Ok(daily) => daily,
            Err(error) => {
                if crate::integrations::kuro::is_kuro_unauthorized(&error) {
                    tracing::warn!(
                        owner = job.preferences.owner_user_id,
                        %uid,
                        "库街区账号已退登或 220 确认失效，自动暂停该鸣潮角色的体力巡检调度"
                    );
                    let _ = self
                        .repository
                        .pause_stamina_for_binding(job.preferences.binding_id, clock.now())
                        .await;
                    return Ok(());
                }
                if crate::integrations::kuro::is_kuro_service_unavailable(&error) {
                    tracing::info!(
                        owner = job.preferences.owner_user_id,
                        %uid,
                        "kurohead 服务未启用，跳过本轮鸣潮体力巡检"
                    );
                    return Ok(());
                }
                return Err(error);
            }
        };
        self.repository.ensure_owner_current(&owner).await?;
        if !self.enabled() {
            return Ok(());
        }
        let plan = plan_stamina(&job, &daily, clock.now())?;
        // Persist the episode before sending; a restarted worker uses the same key.
        if !self
            .repository
            .save_stamina_observation(
                &owner,
                &job,
                plan.energy,
                plan.episode_key.as_deref(),
                if plan.episode_key.is_some() {
                    job.next_check_at
                } else {
                    plan.next_check_at
                },
            )
            .await?
        {
            return Ok(());
        }
        let Some(episode) = &plan.episode_key else {
            return Ok(());
        };
        let mut after = 0;
        let mut failed = false;
        loop {
            let targets = self
                .repository
                .stamina_targets(&owner, uid, after, 64)
                .await?;
            if targets.is_empty() {
                break;
            }
            after = targets.last().unwrap().id;
            for target in targets {
                if !self.enabled() {
                    return Ok(());
                }
                if !plan.should_notify(&target, job.preferences.stamina_repeat_minutes, clock.now())
                    || !self
                        .repository
                        .stamina_target_is_current(&owner, &job, &target)
                        .await?
                {
                    continue;
                }
                let mut message = Vec::new();
                if let Some(native) = target.native_target.as_ref() {
                    native.validate_for_owner(&owner)?;
                }
                if !target.is_private() {
                    message.push(MessageSegment::At {
                        user_id: owner.native().identity().value().as_str().to_owned(),
                    });
                    message.push(MessageSegment::text("\n"));
                }
                message.push(MessageSegment::text(format!(
                    "鸣潮体力提醒 · {}\n体力 {}/{}，已达到阈值 {}。\n消耗体力后会自动重新检查。",
                    daily.role_name, plan.energy, plan.total, job.preferences.stamina_threshold
                )));
                message.push(MessageSegment::text(format!(
                    "\n当地时间：{}\n时区：{}",
                    super::presentation::local_time(clock.now(), &job.preferences.timezone)?,
                    job.preferences.timezone
                )));
                self.repository.ensure_owner_current(&owner).await?;
                match tokio::time::timeout(
                    Duration::from_secs(10),
                    crate::native_delivery::send_subscription_native_notify(
                        &self.bot,
                        &target.subscription,
                        target.native_target.as_ref(),
                        message,
                    ),
                )
                .await
                {
                    Ok(Ok(())) => {
                        if !self
                            .repository
                            .mark_stamina_sent(&owner, &job, &target, episode, clock.now())
                            .await?
                        {
                            return Ok(());
                        }
                    }
                    Ok(Err(error)) => {
                        failed = true;
                        let _ = self
                            .repository
                            .mark_stamina_failed(&target, &error.to_string())
                            .await;
                        tracing::warn!(target_id=target.id,%uid,%error,"鸣潮体力消息未确认发送成功");
                    }
                    Err(_) => {
                        failed = true;
                        let _ = self
                            .repository
                            .mark_stamina_failed(&target, "体力提醒发送超时")
                            .await;
                        tracing::warn!(target_id=target.id,%uid,"鸣潮体力消息发送超时");
                    }
                }
            }
        }
        // Keep the lease until all destinations have finished, then publish the
        // next due time. A one-minute repeating notice must not reopen a running job.
        self.repository
            .save_stamina_observation(
                &owner,
                &job,
                plan.energy,
                Some(episode),
                if failed {
                    plan.next_check_at
                        .min(clock.now() + chrono::Duration::minutes(1))
                } else {
                    plan.next_check_at
                },
            )
            .await?;
        Ok(())
    }
}
