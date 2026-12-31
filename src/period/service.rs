use super::{PeriodRequest, PeriodSelector, PeriodSnapshot, PeriodUserError};
use crate::{
    bind::LoginService,
    graphics::CardRenderer,
    identity::{NativeOwner, ResolvedOwner},
    native_delivery::{NativeNotificationTarget, managed_delivery},
    overview::OverviewProof,
    render::document::RenderedPage,
};
use anyhow::{Result, anyhow, ensure};
use nuono_plugin::{Bot, Event, ImageSource, PluginTaskScope};
use std::{
    collections::{BTreeMap, VecDeque},
    future::Future,
    io::{self, Write},
    sync::atomic::{AtomicBool, Ordering},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::oneshot, task::JoinSet};

const MAX_UIDS: usize = 64;
const MAX_COMBINED_BYTES: usize = 8 * 1024 * 1024;
const QUERY_CONCURRENCY: usize = 4;

pub type PeriodServiceHandle = Arc<Mutex<Option<Arc<PeriodService>>>>;

// Credential references never enter a document, cache, debug output or serialized report.
pub(crate) struct BoundPeriod {
    pub proof: OverviewProof,
    pub snapshot: PeriodSnapshot,
}

/// 从已绑定国服会话拉取指定周期的资源简报详情与玩家基础档案。
pub(crate) async fn fetch_bound_period(
    session: &crate::bind::session::RoleSession,
    selector: &PeriodSelector,
) -> Result<BoundPeriod> {
    session.require_cn("资源简报")?;
    session.ensure_current().await?;
    let client = session.kuro_client();
    let uid = session.uid();
    let server = session.server_id();
    let periods = client.period_list().await?;
    let selected = selector.select(&periods)?;
    session.ensure_current().await?;

    let detail_fut = client.period_detail(selected.kind, selected.index, uid, server);
    let base_fut = client.role_base_info(uid, server);
    let (detail_res, base_res) = tokio::join!(detail_fut, base_fut);
    let detail = detail_res?;
    let (player_name, union_level, world_level) = match base_res {
        Ok(info) => (
            Some(info.name).filter(|s| !s.trim().is_empty()),
            (info.level > 0).then_some(info.level),
            (info.world_level > 0).then_some(info.world_level),
        ),
        Err(_) => (None, None, None),
    };
    Ok(BoundPeriod {
        proof: session.overview_proof(),
        snapshot: PeriodSnapshot {
            uid: uid.to_owned(),
            selected,
            detail,
            available_periods: periods,
            player_name,
            union_level,
            world_level,
        },
    })
}

pub struct PeriodPage {
    pub rendered: RenderedPage,
    owner: ResolvedOwner,
    requested_uid: Option<String>,
    uids: Vec<String>,
    proofs: Vec<OverviewProof>,
}

pub struct PeriodService {
    login: Arc<LoginService>,
    renderer: Arc<CardRenderer>,
    tasks: Arc<PluginTaskScope>,
    avatars: Option<crate::user_avatar::AvatarStoreHandle>,
}

impl PeriodService {
    pub fn new(
        login: Arc<LoginService>,
        renderer: Arc<CardRenderer>,
        tasks: Arc<PluginTaskScope>,
    ) -> Arc<Self> {
        Arc::new(Self {
            login,
            renderer,
            tasks,
            avatars: None,
        })
    }

    pub fn with_avatars(
        self: Arc<Self>,
        avatars: crate::user_avatar::AvatarStoreHandle,
    ) -> Arc<Self> {
        Arc::new(Self {
            login: self.login.clone(),
            renderer: self.renderer.clone(),
            tasks: self.tasks.clone(),
            avatars: Some(avatars),
        })
    }

    pub async fn query(
        self: &Arc<Self>,
        bot: &Bot,
        event: &Event<'_>,
        request: PeriodRequest,
    ) -> Result<PeriodPage> {
        ensure!(
            (1..=128).contains(&request.page),
            PeriodUserError("页码必须在 1–128 之间".into())
        );
        if let Some(uid) = &request.uid {
            ensure!(
                !uid.is_empty() && uid.len() <= 20 && uid.bytes().all(|byte| byte.is_ascii_digit()),
                PeriodUserError("UID 必须是 1–20 位数字".into())
            );
        }
        let native_owner = NativeOwner::from_event(event)?;
        let target = NativeNotificationTarget::from_event(event)?;
        let avatar = match self
            .avatars
            .as_ref()
            .and_then(|handle| handle.lock().unwrap_or_else(|p| p.into_inner()).clone())
        {
            Some(store) => store.for_event(bot, event, false).await.ok(),
            None => None,
        };
        let service = self.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("period-report-query", async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(90), service.run(native_owner, target, request, avatar)) => {
                    result.unwrap_or_else(|_| Err(PeriodUserError("资源简报处理超时，请选择单个 UID 重试".into()).into()))
                }
            };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("资源简报查询已取消"))?
    }

    async fn run(
        &self,
        native_owner: NativeOwner,
        target: NativeNotificationTarget,
        request: PeriodRequest,
        avatar: Option<crate::user_avatar::AvatarFrame>,
    ) -> Result<PeriodPage> {
        let owner = self.login.owner_for_native(&native_owner).await?;
        target.validate_for_owner(&owner)?;
        let mut uids = self
            .login
            .bindings_for_owner(&owner)
            .await?
            .into_iter()
            .map(|binding| binding.game_uid)
            .collect::<Vec<_>>();
        uids.sort();
        uids.dedup();
        if let Some(uid) = &request.uid {
            uids.retain(|candidate| candidate == uid);
        }
        ensure!(
            !uids.is_empty(),
            PeriodUserError("尚未绑定该鸣潮账号，请先使用 ww登录".into())
        );
        ensure!(
            uids.len() <= MAX_UIDS,
            PeriodUserError(format!(
                "一次最多查询 {MAX_UIDS} 个 UID，请用 UID=已绑定UID 查询单个账号"
            ))
        );
        ensure!(
            uids.iter().all(|uid| !uid.is_empty()
                && uid.len() <= 40
                && uid.bytes().all(|byte| byte.is_ascii_digit())),
            PeriodUserError("存在无效的历史 UID，请核对绑定".into())
        );

        let mut pending = VecDeque::from(uids.clone());
        let mut running = JoinSet::new();
        let mut results = BTreeMap::new();
        let mut budget = ReportBudget(MAX_COMBINED_BYTES);
        for _ in 0..QUERY_CONCURRENCY {
            if let Some(uid) = pending.pop_front() {
                spawn_query(
                    &mut running,
                    self.login.clone(),
                    owner.clone(),
                    uid,
                    request.selector.clone(),
                );
            }
        }
        let deadline = tokio::time::sleep(Duration::from_secs(60));
        tokio::pin!(deadline);
        // This JoinSet belongs to the managed query. Caller/plugin cancellation
        // drops it and aborts outstanding reads instead of detaching requests.
        while !running.is_empty() {
            tokio::select! {
                biased;
                _ = &mut deadline => { running.abort_all(); break; }
                completed = running.join_next() => {
                    if let Some(Ok((uid, result))) = completed {
                        if let Ok(Some(value)) = &result {
                            serde_json::to_writer(&mut budget, &value.snapshot.detail)
                                .map_err(|_| PeriodUserError("多账号简报数据超过容量限制，请选择单个 UID 查询".into()))?;
                        }
                        results.insert(uid, result);
                    }
                    if let Some(uid) = pending.pop_front() {
                        spawn_query(&mut running, self.login.clone(), owner.clone(), uid, request.selector.clone());
                    }
                }
            }
        }
        drop(running);
        let mut records = Vec::new();
        let mut proofs = Vec::new();
        let mut failures = Vec::new();
        for uid in &uids {
            match results.remove(uid) {
                Some(Ok(Some(value))) => {
                    records.push(value.snapshot);
                    proofs.push(value.proof);
                }
                Some(Ok(None)) => failures.push((uid.clone(), "未取得绑定账号，请核对登录".into())),
                Some(Err(error)) => {
                    let message = crate::utils::error_reply::reply_text(
                        &error,
                        "未取得简报，请核对登录或稍后重试",
                    );
                    failures.push((uid.clone(), message));
                }
                None => failures.push((uid.clone(), "查询超时或已取消，请单独重试".into())),
            }
        }
        self.login
            .ensure_period_scope(&owner, &uids, request.uid.as_deref())
            .await?;
        if records.is_empty() {
            return Err(PeriodUserError(
                failures
                    .into_iter()
                    .map(|(uid, error)| format!("UID {uid}：{error}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
            .into());
        }
        let total_pages = records.len();
        ensure!(
            request.page <= total_pages,
            PeriodUserError(format!("当前简报共 {total_pages} 页，请选择有效页码"))
        );
        let selected_record = records.swap_remove(request.page - 1);
        let rendered = self
            .renderer
            .period_card(selected_record, failures, request.page, total_pages, avatar)
            .await?;
        let page = PeriodPage {
            rendered,
            owner,
            requested_uid: request.uid,
            uids,
            proofs,
        };
        self.ensure_current(&page).await?;
        Ok(page)
    }

    async fn ensure_current(&self, page: &PeriodPage) -> Result<()> {
        self.login
            .ensure_period_scope(&page.owner, &page.uids, page.requested_uid.as_deref())
            .await?;
        for proof in &page.proofs {
            self.login
                .ensure_overview_current(&page.owner, Some(&proof.uid), proof)
                .await?;
        }
        self.login.ensure_owner_current(&page.owner).await
    }

    pub async fn deliver(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        mut page: PeriodPage,
        continuation: String,
    ) -> Result<()> {
        let service = self.clone();
        let confirmed = Arc::new(AtomicBool::new(false));
        let delivered = confirmed.clone();
        managed_delivery(
            &self.tasks,
            "period-report-delivery",
            async move {
                let bytes = std::mem::take(&mut page.rendered.bytes);
                let segment = ImageSource::bytes(bytes).into_native_segment().await?;
                target.validate_for_owner(&page.owner)?;
                service.ensure_current(&page).await?;
                bot.send_native_routed_notify(&target.route, &target.target, vec![segment])
                    .await?;
                delivered.store(true, Ordering::Release);
                if continuation.trim().is_empty() {
                    return Ok(());
                }
                if service.ensure_current(&page).await.is_err() {
                    return Ok(());
                }
                target.validate_for_owner(&page.owner)?;
                if bot
                    .send_native_routed_notify(&target.route, &target.target, continuation)
                    .await
                    .is_err()
                {
                    tracing::warn!("资源简报图片已发送，分页提示未确认完成");
                }
                Ok(())
            },
            Some(confirmed),
        )
        .await
    }

    pub async fn send<F>(&self, delivery: F) -> Result<()>
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        managed_delivery(&self.tasks, "period-report-delivery", delivery, None).await
    }
}

fn spawn_query(
    running: &mut JoinSet<(String, Result<Option<BoundPeriod>>)>,
    login: Arc<LoginService>,
    owner: ResolvedOwner,
    uid: String,
    selector: PeriodSelector,
) {
    running.spawn(async move {
        let result = login.period_for_owner(&owner, &uid, &selector).await;
        (uid, result)
    });
}

struct ReportBudget(usize);
impl Write for ReportBudget {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.0 {
            return Err(io::Error::other("period report budget"));
        }
        self.0 -= bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
