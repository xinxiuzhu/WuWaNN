//! 有界、短暂的面板刷新并发与冷却控制状态；实际面板数据存于数据库。
use crate::identity::ResolvedOwner;
use crate::utils::error_reply::{user_ensure, user_error};
use anyhow::Result;
use nuono_plugin::config::PluginConfigHandle;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const MAX_ENTRIES: usize = 10_000;
const MAX_INTERVAL: u64 = 86_400;

#[derive(Clone)]
pub(super) struct RefreshPolicy {
    single_seconds: u64,
    all_seconds: u64,
}

impl RefreshPolicy {
    pub(super) fn from_config(config: &PluginConfigHandle) -> Self {
        let snapshot = config.snapshot();
        Self::from_snapshot(&snapshot)
    }

    pub(super) fn from_snapshot(snapshot: &serde_json::Value) -> Self {
        let seconds = |key: &str, default| {
            snapshot
                .get(key)
                .and_then(|value| {
                    value.as_u64().or_else(|| {
                        value
                            .as_f64()
                            .filter(|v| v.is_finite() && v.fract() == 0.0 && *v >= 0.0)
                            .filter(|v| *v <= MAX_INTERVAL as f64)
                            .map(|v| v as u64)
                    })
                })
                .filter(|v| *v <= MAX_INTERVAL)
                .unwrap_or(default)
        };
        Self {
            single_seconds: seconds("panel_refresh_single_seconds", 0),
            all_seconds: seconds("panel_refresh_all_seconds", 300),
        }
    }

    pub(super) fn single_seconds(&self) -> u64 {
        self.single_seconds
    }

    fn remaining_notice(seconds: u64) -> String {
        format!("请等待{seconds}s后尝试刷新面板！")
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct AccountKey {
    native_owner: String,
    revision: i64,
    uid: String,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Selection {
    All,
    Character(u32),
}

#[derive(Default)]
struct State {
    active: BTreeSet<AccountKey>,
    successful: BTreeMap<(AccountKey, Selection), Instant>,
    last_cleanup: Option<Instant>,
}

#[derive(Clone, Default)]
pub(super) struct RefreshGate(Arc<Mutex<State>>);

pub(super) struct RefreshPermit {
    gate: RefreshGate,
    account: AccountKey,
    selection: Vec<Selection>,
    retain_success: bool,
}

impl RefreshGate {
    pub(super) fn acquire(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        ids: Option<&[u32]>,
        policy: &RefreshPolicy,
    ) -> Result<RefreshPermit> {
        let account = AccountKey {
            native_owner: owner.key()?.to_string(),
            revision: owner.revision(),
            uid: uid.into(),
        };
        let selection = match ids {
            None => vec![Selection::All],
            Some(ids) => {
                let mut ids = ids.to_vec();
                ids.sort_unstable();
                ids.dedup();
                user_ensure!(!ids.is_empty() && ids.len() <= 16, "刷新角色范围无效");
                ids.into_iter()
                    .map(Selection::Character)
                    .collect::<Vec<_>>()
            }
        };
        let interval = match ids {
            None => policy.all_seconds,
            Some(_) => policy.single_seconds,
        };
        let now = Instant::now();
        let mut state = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if state
            .last_cleanup
            .is_none_or(|at| now.saturating_duration_since(at) >= Duration::from_secs(60))
        {
            state.successful.retain(|_, at| {
                now.saturating_duration_since(*at) < Duration::from_secs(MAX_INTERVAL)
            });
            state.last_cleanup = Some(now);
        }
        if interval > 0 {
            let wait = selection
                .iter()
                .filter_map(|key| {
                    state
                        .successful
                        .get(&(account.clone(), key.clone()))
                        .map(|at| {
                            Duration::from_secs(interval)
                                .saturating_sub(now.saturating_duration_since(*at))
                        })
                })
                .max()
                .unwrap_or_default();
            if !wait.is_zero() {
                let remaining = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
                return Err(user_error(RefreshPolicy::remaining_notice(remaining)));
            }
        }
        user_ensure!(
            !state.active.contains(&account),
            "该 UID 的面板正在刷新，请等待本次刷新完成"
        );
        user_ensure!(state.active.len() < MAX_ENTRIES, "刷新任务繁忙，请稍后重试");
        state.active.insert(account.clone());
        Ok(RefreshPermit {
            gate: self.clone(),
            account,
            selection,
            retain_success: interval > 0,
        })
    }
}

impl RefreshPermit {
    pub(super) fn completed(&self, successful_ids: impl IntoIterator<Item = u32>) {
        if !self.retain_success {
            return;
        }
        let mut state = self.gate.0.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        let successful_ids: BTreeSet<_> = successful_ids.into_iter().collect();
        for selection in &self.selection {
            if matches!(selection, Selection::Character(id) if !successful_ids.contains(id)) {
                continue;
            }
            let key = (self.account.clone(), selection.clone());
            if state.successful.len() >= MAX_ENTRIES
                && !state.successful.contains_key(&key)
                && let Some(oldest) = state
                    .successful
                    .iter()
                    .min_by_key(|(_, at)| **at)
                    .map(|(key, _)| key.clone())
            {
                state.successful.remove(&oldest);
            }
            state.successful.insert(key, now);
        }
    }
}

impl Drop for RefreshPermit {
    fn drop(&mut self) {
        self.gate
            .0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .active
            .remove(&self.account);
    }
}
