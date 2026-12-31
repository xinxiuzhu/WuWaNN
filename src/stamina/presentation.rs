//! User-facing clocks never change the UTC scheduler or its leases.
use anyhow::{Result, anyhow, ensure};
use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;

pub const DEFAULT_TIMEZONE: &str = "Asia/Shanghai";

#[derive(Clone, Debug)]
pub struct DailyPresentation {
    pub game_uid: String,
    pub daily: crate::integrations::kuro::KuroDailyInfo,
    pub account: crate::integrations::kuro::KuroDailyAccountInfo,
    pub preferences: crate::database::UserPreferences,
    pub stamina_push_enabled: bool,
    pub checked_at: DateTime<Utc>,
    /// 本期逆境深塔记录；独立查询，失败或国际服时为 `None`（不阻断基础体力展示）。
    pub tower: Option<crate::integrations::kuro::KuroTowerRecord>,
    /// 本期冥歌海墟记录；独立查询，失败或国际服时为 `None`（不阻断基础体力展示）。
    pub slash: Option<crate::integrations::kuro::KuroSlashRecord>,
}

pub fn validate_timezone(value: &str) -> Result<String> {
    let value = value.trim();
    ensure!(
        !value.is_empty() && value.len() <= 128,
        "请输入 IANA 时区，如 Asia/Shanghai、Europe/London、America/New_York"
    );
    let zone: Tz = value.parse().map_err(|_| {
        anyhow!("IANA 时区无效，可使用 Asia/Shanghai、Europe/London、America/New_York")
    })?;
    Ok(zone.name().to_owned())
}

pub fn local_time(instant: DateTime<Utc>, timezone: &str) -> Result<String> {
    let zone: Tz = timezone
        .parse()
        .map_err(|_| anyhow!("已保存的 IANA 时区无效，请重新设置时区"))?;
    Ok(instant
        .with_timezone(&zone)
        .format("%Y-%m-%d %H:%M %Z (%:z)")
        .to_string())
}

pub fn recharge_text(full_at: Option<i64>, now: DateTime<Utc>, timezone: &str) -> Result<String> {
    let zone: Tz = timezone
        .parse()
        .map_err(|_| anyhow!("已保存的 IANA 时区无效，请重新设置时区"))?;
    let Some(full) = full_at.and_then(|n| DateTime::from_timestamp(n, 0)) else {
        return Ok("恢复时间未返回".into());
    };
    if full <= now {
        return Ok("体力已恢复或需刷新数据".into());
    }
    let local = full.with_timezone(&zone);
    let today = now.with_timezone(&zone).date_naive();
    let date = if local.date_naive() == today {
        "今天".to_owned()
    } else if today.checked_add_signed(Duration::days(1)) == Some(local.date_naive()) {
        "明天".to_owned()
    } else {
        local.format("%m-%d").to_string()
    };
    Ok(format!("{date} {}", local.format("%H:%M %Z (%:z)")))
}
