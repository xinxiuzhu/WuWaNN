use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::{
    graphics::{CardRendererHandle, DAILY_CARDS_PER_PAGE, current_renderer},
    identity::ResolvedOwner,
    stamina::presentation::DailyPresentation,
    utils::error_reply::{
        DEFAULT_PREFIX, ErrorCode, error_reply, reply_text_with_prefix, user_error,
    },
};
use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::{
    Bot, CommandHandler, Event, MatchData, PluginTaskScope, config::PluginConfigHandle,
};
use tokio::{sync::oneshot, task::JoinSet};

use super::LoginService;

pub type DailyServiceHandle = Arc<Mutex<Option<Arc<DailyQueryService>>>>;

#[derive(Debug)]
pub struct DailyFailure {
    pub game_uid: String,
    pub message: String,
}

#[derive(Debug, Default)]
pub struct DailyBatch {
    pub owner: Option<ResolvedOwner>,
    pub presentations: Vec<DailyPresentation>,
    pub failures: Vec<DailyFailure>,
}

#[derive(Clone)]
pub struct DailyQueryService {
    login: Arc<LoginService>,
    tasks: Arc<PluginTaskScope>,
    config: Option<PluginConfigHandle>,
}

impl DailyQueryService {
    pub async fn ensure_owner_current(&self, owner: &ResolvedOwner) -> Result<()> {
        self.login.ensure_owner_current(owner).await
    }

    pub fn new(login: Arc<LoginService>, tasks: Arc<PluginTaskScope>) -> Self {
        Self {
            login,
            tasks,
            config: None,
        }
    }

    pub fn with_config(mut self, config: PluginConfigHandle) -> Self {
        self.config = Some(config);
        self
    }

    /// Snapshot all binding IDs, then resolve every UID's own current credentials.
    /// There is no binding count limit; the task scope owns both the batch and its four workers.
    pub async fn query_for_event(
        &self,
        event: &Event<'_>,
        uid: Option<&str>,
    ) -> Result<DailyBatch> {
        let prefix = if event.command_prefix().trim().is_empty() {
            DEFAULT_PREFIX
        } else {
            event.command_prefix()
        };
        if let Some(uid) = uid {
            ensure!(
                valid_uid(uid),
                user_error(format!("用法：{prefix}体力 [已绑定的鸣潮 UID]"))
            );
        }
        let owner = self.login.owner_for_event(event).await?;
        let target = crate::native_delivery::NativeNotificationTarget::from_event(event)?;
        let uid = uid.map(str::to_owned);
        let login = self.login.clone();
        let config = self.config.clone();
        let prefix = prefix.to_owned();
        let (mut send, receive) = oneshot::channel();
        ensure!(
            self.tasks.try_spawn("daily-bound-uid-query", async move {
                let operation = async move {
                    let uids = if let Some(uid) = uid {
                        vec![uid]
                    } else {
                        let _ = login.sync_unlinked_accounts_for_owner(&owner).await;
                        let mut bindings = login.bindings_for_owner(&owner).await?;
                        bindings.sort_by(|a, b| {
                            b.is_default
                                .cmp(&a.is_default)
                                .then_with(|| a.game_uid.cmp(&b.game_uid))
                        });
                        bindings
                            .into_iter()
                            .map(|binding| binding.game_uid)
                            .collect()
                    };
                    let expected_owner = owner.clone();
                    let results = query_bounded(uids, move |uid| {
                        let login = login.clone();
                        let owner = owner.clone();
                        let target = target.clone();
                        async move {
                            tokio::time::timeout(
                                Duration::from_secs(60),
                                login.daily_presentation_for_owner(&owner, Some(&uid), &target),
                            )
                            .await
                            .map_err(|_| user_error("查询超时，请稍后重试"))??
                            .ok_or_else(|| {
                                user_error("该 UID 尚未绑定或已在查询期间解绑，请查看绑定后重试")
                            })
                        }
                    })
                    .await;
                    let mut batch = DailyBatch {
                        owner: Some(expected_owner),
                        ..Default::default()
                    };
                    for (uid, result) in results {
                        match result {
                            Ok(mut view) => {
                                view.stamina_push_enabled &= config.as_ref().is_none_or(|config| {
                                    config
                                        .snapshot()
                                        .get("stamina_push_enabled")
                                        .and_then(serde_json::Value::as_bool)
                                        != Some(false)
                                });
                                batch.presentations.push(view);
                            }
                            Err(error) => {
                                // API errors may contain private response data. Never expand them in logs.
                                tracing::warn!(game_uid = %uid, "鸣潮便笺单个 UID 查询失败");
                                batch.failures.push(DailyFailure {
                                    game_uid: uid,
                                    message: reply_text_with_prefix(
                                        &error,
                                        &prefix,
                                        "便笺查询未完成，请稍后重试。",
                                    ),
                                });
                            }
                        }
                    }
                    Ok(batch)
                };
                let result = tokio::select! {
                    _ = send.closed() => return,
                    result = operation => result,
                };
                let _ = send.send(result);
            }),
            user_error("鸣潮插件已停用，便笺查询未启动")
        );
        receive
            .await
            .map_err(|_| user_error("便笺查询已停止，请稍后重试"))?
    }
}

fn valid_uid(value: &str) -> bool {
    value.len() == 9 && value.bytes().all(|byte| byte.is_ascii_digit())
}

/// JoinSet aborts all in-flight requests when the owning managed operation is cancelled.
async fn query_bounded<T, F, Fut>(uids: Vec<String>, query: F) -> Vec<(String, Result<T>)>
where
    T: Send + 'static,
    F: Fn(String) -> Fut + Send + 'static,
    Fut: Future<Output = Result<T>> + Send + 'static,
{
    let mut results: Vec<_> = (0..uids.len()).map(|_| None).collect();
    let mut waiting = uids.into_iter().enumerate();
    let mut active = JoinSet::new();
    let mut identities = HashMap::new();
    loop {
        while active.len() < 4 {
            let Some((index, uid)) = waiting.next() else {
                break;
            };
            let future = query(uid.clone());
            let handle = active.spawn(future);
            identities.insert(handle.id(), (index, uid));
        }
        let Some(completed) = active.join_next_with_id().await else {
            break;
        };
        let (id, result) = match completed {
            Ok((id, result)) => (id, result),
            Err(error) => (error.id(), Err(user_error("查询任务中断，请稍后重试"))),
        };
        let (index, uid) = identities
            .remove(&id)
            .expect("every daily worker has an identity");
        results[index] = Some((uid, result));
    }
    results
        .into_iter()
        .map(|result| result.expect("every selected UID is completed"))
        .collect()
}

pub struct DailyCommandHandler {
    service: DailyServiceHandle,
    renderer: CardRendererHandle,
    avatars: Option<crate::user_avatar::AvatarStoreHandle>,
}

impl DailyCommandHandler {
    pub fn new(service: DailyServiceHandle, renderer: CardRendererHandle) -> Self {
        Self {
            service,
            renderer,
            avatars: None,
        }
    }
    pub fn with_avatars(mut self, avatars: crate::user_avatar::AvatarStoreHandle) -> Self {
        self.avatars = Some(avatars);
        self
    }
}

#[async_trait]
impl CommandHandler for DailyCommandHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let prefix = if event.command_prefix().trim().is_empty() {
            DEFAULT_PREFIX
        } else {
            event.command_prefix()
        };
        let args: Vec<_> = data.args.split_whitespace().collect();
        if args.len() > 1 || args.first().is_some_and(|uid| !valid_uid(uid)) {
            bot.send(format!(
                "用法：{prefix}体力 [已绑定的鸣潮 UID]；省略 UID 查询全部绑定"
            ))
            .await?;
            return Ok(());
        }
        let Some(service) = self
            .service
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
        else {
            bot.send("鸣潮便笺服务尚未初始化").await?;
            return Ok(());
        };
        let avatar_store = self
            .avatars
            .as_ref()
            .and_then(|handle| handle.lock().unwrap_or_else(|p| p.into_inner()).clone());
        // 并发拉取库街区便笺数据与用户头像，消除首次查询时的串行等待。
        let (batch_res, avatar) = tokio::join!(
            service.query_for_event(event, args.first().copied()),
            async {
                match avatar_store {
                    Some(store) => match store.for_event(bot, event, false).await {
                        Ok(frame) => Some(frame),
                        Err(_) => Some(store.fallback(crate::user_avatar::AvatarState::Failed)),
                    },
                    None => None,
                }
            }
        );
        let mut batch = match batch_res {
            Ok(batch) => batch,
            Err(error) => {
                bot.send(reply_text_with_prefix(
                    &error,
                    prefix,
                    "鸣潮便笺查询未完成，请稍后重试。",
                ))
                .await?;
                return Ok(());
            }
        };
        if batch.presentations.is_empty() && batch.failures.is_empty() {
            bot.send(error_reply(ErrorCode::BindingRequired, prefix))
                .await?;
            return Ok(());
        }
        let owner = batch
            .owner
            .as_ref()
            .ok_or_else(|| anyhow!("便笺查询缺少原生所有者证明"))?;
        service.ensure_owner_current(owner).await?;
        let avatar = if batch.presentations.is_empty() {
            None
        } else {
            avatar
        };
        // Keep only three rendered cards in memory. A failed page is retried per UID so that
        // a malformed presentation cannot hide the other successful query results.
        for chunk in batch.presentations.chunks(DAILY_CARDS_PER_PAGE) {
            let renderer = match current_renderer(&self.renderer) {
                Ok(renderer) => renderer,
                Err(_) => {
                    batch.failures.extend(chunk.iter().map(|view| DailyFailure {
                        game_uid: view.game_uid.clone(),
                        message: "绘图服务尚未初始化，请稍后重试".into(),
                    }));
                    continue;
                }
            };
            match renderer
                .daily_presentations_with_avatar(chunk.to_vec(), avatar.clone())
                .await
            {
                Ok(pages) => {
                    for png in pages {
                        service.ensure_owner_current(owner).await?;
                        bot.send_image(png).await?;
                    }
                }
                Err(_) => {
                    for view in chunk {
                        match renderer
                            .daily_presentations_with_avatar(vec![view.clone()], avatar.clone())
                            .await
                        {
                            Ok(pages) => {
                                for png in pages {
                                    service.ensure_owner_current(owner).await?;
                                    bot.send_image(png).await?;
                                }
                            }
                            Err(_) => batch.failures.push(DailyFailure {
                                game_uid: view.game_uid.clone(),
                                message: "数据已取得，但便笺绘图失败，请稍后重试".into(),
                            }),
                        }
                    }
                }
            }
        }
        // Send bounded text batches too; there is no silent truncation of failed bindings.
        for failures in batch.failures.chunks(10) {
            service.ensure_owner_current(owner).await?;
            bot.send(
                failures
                    .iter()
                    .map(|failure| format!("UID {}：{}", failure.game_uid, failure.message))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
            .await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::{Semaphore, mpsc};

    struct InFlight(Arc<AtomicUsize>);
    impl Drop for InFlight {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn more_than_four_uids_keep_stable_order_and_independent_failures() {
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let release = Arc::new(Semaphore::new(0));
        let (started, mut observed) = mpsc::unbounded_channel();
        let selected: Vec<_> = (0..11).map(|index| format!("{index:09}")).collect();
        let expected = selected.clone();
        let query_release = release.clone();
        let query_peak = peak.clone();
        let query_active = active.clone();
        let task = tokio::spawn(query_bounded(selected, move |uid| {
            let active = query_active.clone();
            let peak = query_peak.clone();
            let release = query_release.clone();
            let started = started.clone();
            async move {
                let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                let _active = InFlight(active);
                peak.fetch_max(current, Ordering::SeqCst);
                started.send(uid.clone()).unwrap();
                release.acquire().await.unwrap().forget();
                if uid == "000000007" {
                    Err(anyhow!("fixture failure"))
                } else {
                    Ok(uid)
                }
            }
        }));
        for _ in 0..4 {
            observed.recv().await.unwrap();
        }
        assert!(observed.try_recv().is_err());
        assert_eq!(active.load(Ordering::SeqCst), 4);
        release.add_permits(11);
        let results = task.await.unwrap();
        assert_eq!(results.len(), 11);
        assert_eq!(
            results
                .iter()
                .map(|(uid, _)| uid.clone())
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            results.iter().filter(|(_, result)| result.is_err()).count(),
            1
        );
        assert!(results[7].1.is_err());
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(peak.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn dropping_batch_aborts_all_four_requests_and_never_starts_the_remainder() {
        struct OnDrop(mpsc::UnboundedSender<()>);
        impl Drop for OnDrop {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }
        let (started, mut observed) = mpsc::unbounded_channel();
        let (dropped, mut drops) = mpsc::unbounded_channel();
        let task = tokio::spawn(query_bounded(
            (0..9).map(|i| format!("{i:09}")).collect(),
            move |_| {
                let started = started.clone();
                let dropped = dropped.clone();
                async move {
                    let _guard = OnDrop(dropped);
                    started.send(()).unwrap();
                    std::future::pending::<Result<()>>().await
                }
            },
        ));
        for _ in 0..4 {
            observed.recv().await.unwrap();
        }
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        for _ in 0..4 {
            tokio::time::timeout(Duration::from_secs(5), drops.recv())
                .await
                .unwrap()
                .unwrap();
        }
        assert!(observed.recv().await.is_none());
    }
}
