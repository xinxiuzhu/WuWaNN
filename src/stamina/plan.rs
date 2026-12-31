use anyhow::{Result, ensure};
use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

use crate::{
    database::{StaminaJob, StaminaTarget},
    integrations::kuro::KuroDailyInfo,
};

#[derive(Debug)]
pub struct StaminaPlan {
    pub energy: i64,
    pub total: i64,
    pub episode_key: Option<String>,
    pub next_check_at: DateTime<Utc>,
}

impl StaminaPlan {
    pub fn should_notify(
        &self,
        target: &StaminaTarget,
        repeat_minutes: i64,
        now: DateTime<Utc>,
    ) -> bool {
        let Some(key) = &self.episode_key else {
            return false;
        };
        target.last_episode_key.as_ref() != Some(key)
            || (repeat_minutes > 0
                && target
                    .notified_at
                    .is_none_or(|sent| now >= sent + Duration::minutes(repeat_minutes)))
    }
}

/// Forecasts choose the next read; only fresh energy at or above the threshold sends a notice.
pub fn plan_stamina(
    job: &StaminaJob,
    daily: &KuroDailyInfo,
    now: DateTime<Utc>,
) -> Result<StaminaPlan> {
    let (Some(energy), Some(total)) = (daily.energy_current, daily.energy_total) else {
        anyhow::bail!("每日数据未返回体力")
    };
    ensure!(
        (0..=10000).contains(&energy) && (1..=1000).contains(&total),
        "每日体力数据无效"
    );
    let threshold = job.preferences.stamina_threshold;
    ensure!(threshold <= total, "体力阈值超过当前角色的体力上限");
    let repeat = job.preferences.stamina_repeat_minutes;
    let refresh = Duration::minutes(10);
    if energy >= threshold {
        let episode = if job
            .last_energy
            .is_some_and(|previous| previous >= threshold)
        {
            job.episode_key
                .clone()
                .unwrap_or_else(|| Uuid::new_v4().to_string())
        } else {
            Uuid::new_v4().to_string()
        };
        return Ok(StaminaPlan {
            energy,
            total,
            episode_key: Some(episode),
            next_check_at: now
                + if repeat > 0 {
                    refresh.min(Duration::minutes(repeat))
                } else {
                    refresh
                },
        });
    }
    // The game restores one point every six minutes. Prefer its full-recharge
    // timestamp, including the partial current point, when that timestamp is plausible.
    let predicted = now + Duration::seconds((threshold - energy) * 360);
    let forecast = daily
        .energy_full_at
        .and_then(|stamp| DateTime::from_timestamp(stamp, 0))
        .filter(|full| {
            *full >= now && *full <= now + Duration::seconds((total - energy) * 360 + 360)
        })
        .map(|full| full - Duration::seconds((total - threshold) * 360))
        .unwrap_or(predicted);
    Ok(StaminaPlan {
        energy,
        total,
        episode_key: None,
        next_check_at: forecast.min(now + refresh).max(now + Duration::seconds(30)),
    })
}
