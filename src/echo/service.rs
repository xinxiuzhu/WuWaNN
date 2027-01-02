use std::{
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{Result, anyhow, ensure};
use nuono_plugin::{Bot, Event, ImageSource, PluginConfigHandle, PluginTaskScope};
use tokio::sync::oneshot;

use super::{
    echo_card::EchoCardMode,
    model::{
        EchoInventory, EchoRequest, EchoUserError, LOGICAL_PAGE_SIZE, score_batch,
        score_batch_with_configuration,
    },
};
use crate::{
    cached_target::{self, CachedTargetProof},
    database::{
        WwRepository,
        echoes::{EchoReadBatch, EchoRoleProof, EchoRosterProof},
    },
    graphics::CardRenderer,
    identity::{NativeOwner, ResolvedOwner},
    native_delivery::{NativeNotificationTarget, managed_delivery},
    public_visitor::{GuestEquipmentBatch, VisitorService},
    render::document::RenderedPage,
};

pub type EchoServiceHandle = Arc<Mutex<Option<Arc<EchoService>>>>;

pub struct EchoPage {
    pub rendered: RenderedPage,
    pub logical_page: usize,
    pub logical_pages: usize,
    target: NativeNotificationTarget,
    source: EchoSourceProof,
    scoring_configuration: Arc<crate::scoring_config::ScoringConfigSnapshot>,
}
struct CachedEchoProof {
    selection: CachedTargetProof,
    roster: EchoRosterProof,
    proofs: Vec<EchoRoleProof>,
}
enum EchoSourceProof {
    Cached(Box<CachedEchoProof>),
    Guest(Arc<GuestEquipmentBatch>),
}
impl EchoPage {
    pub(crate) fn is_native_mention(&self) -> bool {
        matches!(&self.source, EchoSourceProof::Cached(proof) if proof.selection.native_mention)
    }
    fn caller(&self) -> &ResolvedOwner {
        match &self.source {
            EchoSourceProof::Cached(proof) => &proof.selection.caller,
            EchoSourceProof::Guest(batch) => batch.caller(),
        }
    }
}

pub struct EchoService {
    repository: WwRepository,
    renderer: Arc<CardRenderer>,
    tasks: Arc<PluginTaskScope>,
    scoring_config: Option<Arc<crate::scoring_config::ScoringConfigService>>,
    config: Mutex<Option<PluginConfigHandle>>,
    visitor: Mutex<Option<Arc<VisitorService>>>,
    avatars: Option<crate::user_avatar::AvatarStoreHandle>,
}

impl EchoService {
    pub fn new_with_scoring_configuration(
        repository: WwRepository,
        renderer: Arc<CardRenderer>,
        tasks: Arc<PluginTaskScope>,
        scoring_config: Arc<crate::scoring_config::ScoringConfigService>,
    ) -> Arc<Self> {
        Arc::new(Self {
            repository,
            renderer,
            tasks,
            scoring_config: Some(scoring_config),
            config: Mutex::new(None),
            visitor: Mutex::new(None),
            avatars: None,
        })
    }

    pub fn with_avatars(
        self: Arc<Self>,
        avatars: crate::user_avatar::AvatarStoreHandle,
    ) -> Arc<Self> {
        Arc::new(Self {
            repository: self.repository.clone(),
            renderer: self.renderer.clone(),
            tasks: self.tasks.clone(),
            scoring_config: self.scoring_config.clone(),
            config: Mutex::new(
                self.config
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone(),
            ),
            visitor: Mutex::new(self.visitor()),
            avatars: Some(avatars),
        })
    }

    pub fn with_config(self: Arc<Self>, config: PluginConfigHandle) -> Arc<Self> {
        *self.config.lock().unwrap_or_else(|p| p.into_inner()) = Some(config);
        self
    }

    pub fn with_visitor(self: Arc<Self>, visitor: Arc<VisitorService>) -> Arc<Self> {
        *self.visitor.lock().unwrap_or_else(|p| p.into_inner()) = Some(visitor);
        self
    }

    fn visitor(&self) -> Option<Arc<VisitorService>> {
        self.visitor
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn mentions_enabled(&self) -> bool {
        cached_target::mentions_enabled(
            self.config
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref(),
        )
    }

    pub async fn owner_for_event(&self, event: &Event<'_>) -> Result<ResolvedOwner> {
        self.repository
            .resolve_owner(&NativeOwner::from_event(event)?)
            .await
    }

    pub async fn ensure_caller_current(&self, owner: &ResolvedOwner) -> Result<()> {
        self.repository.ensure_owner_current(owner).await
    }

    pub async fn query(
        self: &Arc<Self>,
        bot: &Bot,
        event: &Event<'_>,
        request: EchoRequest,
    ) -> Result<EchoPage> {
        if let Some(uid) = &request.uid {
            ensure!(
                (1..=20).contains(&uid.len()) && uid.bytes().all(|b| b.is_ascii_digit()),
                EchoUserError("UID 必须是 1–20 位纯数字。".into())
            );
        }
        let native = NativeOwner::from_event(event)?;
        let mentioned = cached_target::mentioned_owner(event)?;
        let target = NativeNotificationTarget::from_event(event)?;
        // Explicit foreign UIDs have an official fresh source. Native mentions retain
        // their separately labelled saved-cache path and never trigger guest HTTP.
        let guest = if mentioned.is_none() && request.uid.is_some() {
            match self.visitor() {
                Some(visitor) => {
                    visitor
                        .equipment_if_public(event, request.uid.as_deref())
                        .await?
                }
                None => None,
            }
        } else {
            None
        };
        let player = if mentioned.is_none() && guest.is_none() {
            let nickname = event
                .sender_card()
                .or_else(|| {
                    let nick = event.sender_nick().trim();
                    (!nick.is_empty()).then_some(nick)
                })
                .map(str::to_owned);
            let avatar_store = self
                .avatars
                .as_ref()
                .and_then(|handle| handle.lock().unwrap_or_else(|p| p.into_inner()).clone());
            let avatar = match avatar_store {
                Some(store) => match store.for_event(bot, event, false).await {
                    Ok(frame) => Some(frame),
                    Err(_) => Some(store.fallback(crate::user_avatar::AvatarState::Failed)),
                },
                None => None,
            };
            crate::graphics::PanelPlayerProfile {
                nickname,
                avatar,
                ..Default::default()
            }
        } else {
            crate::graphics::PanelPlayerProfile::default()
        };
        let service = self.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("equipped-echo-query", async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(60), service.run(native, target, mentioned, guest, request, player)) => result.unwrap_or_else(|_| Err(EchoUserError("声骸排行查询超时，请稍后重试。".into()).into())),
            };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("声骸排行查询已取消"))?
    }

    async fn run(
        &self,
        native: NativeOwner,
        target: NativeNotificationTarget,
        mentioned: Option<NativeOwner>,
        guest: Option<GuestEquipmentBatch>,
        request: EchoRequest,
        player: crate::graphics::PanelPlayerProfile,
    ) -> Result<EchoPage> {
        if let Some(batch) = guest {
            batch.validate_delivery_target(&target)?;
            return self.run_guest(Arc::new(batch), target, request).await;
        }
        let caller = self.repository.resolve_owner(&native).await?;
        target.validate_for_owner(&caller)?;
        let selection = CachedTargetProof::resolve(
            &self.repository,
            caller,
            mentioned,
            request.uid.as_deref(),
            self.mentions_enabled(),
        )
        .await?;
        let owner = &selection.owner;
        let binding = &selection.binding;
        let roster = self.repository.echo_roster_proof(owner, binding).await?;
        let scoring_configuration = match &self.scoring_config {
            Some(service) => service.snapshot().await?,
            None => Arc::new(crate::scoring_config::ScoringConfigSnapshot::default()),
        };
        let mut inventory = EchoInventory::default();
        let mut proofs = Vec::with_capacity(roster.role_ids.len());
        for ids in roster.role_ids.chunks(64) {
            let EchoReadBatch {
                roles,
                proofs: batch_proofs,
            } = self
                .repository
                .echo_snapshot_batch(owner, binding, ids)
                .await?;
            proofs.extend(batch_proofs);
            let scoring = self.renderer.scoring_archive();
            let configuration = scoring_configuration.clone();
            let batch = self
                .tasks
                .render("equipped-echo-score-batch", move || {
                    if configuration.characters.is_empty() {
                        score_batch(&scoring, roles)
                    } else {
                        score_batch_with_configuration(&scoring, roles, &configuration)
                    }
                })
                .await?;
            inventory.merge(batch)?;
        }
        inventory.sort();
        let logical_pages = inventory.ranked.len().div_ceil(LOGICAL_PAGE_SIZE).max(1);
        let logical_page = request.logical_page.max(1).min(logical_pages);
        let uid = binding.game_uid.clone();
        let mode = if selection.native_mention {
            EchoCardMode::NativeMention
        } else {
            EchoCardMode::Personal
        };
        let player = if selection.native_mention {
            crate::graphics::PanelPlayerProfile::default()
        } else {
            player
        };
        let rendered = self
            .renderer
            .echo_ranking(&uid, mode, &inventory, logical_page, player)
            .await?;
        let page = EchoPage {
            rendered,
            logical_page,
            logical_pages,
            target,
            source: EchoSourceProof::Cached(Box::new(CachedEchoProof {
                selection,
                roster,
                proofs,
            })),
            scoring_configuration,
        };
        self.ensure_current(&page).await?;
        Ok(page)
    }

    async fn run_guest(
        &self,
        batch: Arc<GuestEquipmentBatch>,
        target: NativeNotificationTarget,
        request: EchoRequest,
    ) -> Result<EchoPage> {
        let visitor = self
            .visitor()
            .ok_or_else(|| anyhow!("访客声骸服务未配置"))?;
        visitor.ensure_equipment_current(&batch).await?;
        let scoring_configuration = match &self.scoring_config {
            Some(service) => service.snapshot().await?,
            None => Arc::new(crate::scoring_config::ScoringConfigSnapshot::default()),
        };
        let archive = self.renderer.scoring_archive();
        let configuration = scoring_configuration.clone();
        let details = batch.details().to_vec();
        let mut inventory = self
            .tasks
            .render("guest-equipped-echo-score", move || {
                super::model::score_details(&archive, &configuration, details).map_err(|_| {
                    EchoUserError(
                        "部分角色数据拉取不完整，暂时无法生成声骸排行，请稍后重试。".into(),
                    )
                    .into()
                })
            })
            .await?;
        inventory.sort();
        let logical_pages = inventory.ranked.len().div_ceil(LOGICAL_PAGE_SIZE).max(1);
        let logical_page = request.logical_page.max(1).min(logical_pages);
        let uid = batch.uid().to_owned();
        let rendered = self
            .renderer
            .echo_ranking(
                &uid,
                EchoCardMode::PublicGuest,
                &inventory,
                logical_page,
                crate::graphics::PanelPlayerProfile::default(),
            )
            .await?;
        let page = EchoPage {
            rendered,
            logical_page,
            logical_pages,
            target,
            source: EchoSourceProof::Guest(batch),
            scoring_configuration,
        };
        self.ensure_current(&page).await?;
        Ok(page)
    }

    async fn ensure_current(&self, page: &EchoPage) -> Result<()> {
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        match &page.source {
            EchoSourceProof::Cached(proof) => {
                let CachedEchoProof {
                    selection,
                    roster,
                    proofs,
                } = proof.as_ref();
                selection
                    .ensure_current(&self.repository, self.mentions_enabled())
                    .await?;
                self.repository
                    .ensure_echo_read_current(
                        &selection.owner,
                        &selection.binding,
                        roster,
                        proofs,
                        selection.default_selected,
                    )
                    .await?;
            }
            EchoSourceProof::Guest(batch) => {
                batch.validate_delivery_target(&page.target)?;
                self.visitor()
                    .ok_or_else(|| anyhow!("访客声骸服务未配置"))?
                    .ensure_equipment_current(batch)
                    .await?;
            }
        }
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        if let Some(scoring) = &self.scoring_config {
            scoring.ensure_current(&page.scoring_configuration).await?;
        }
        self.repository.ensure_owner_current(page.caller()).await?;
        ensure!(
            !page.is_native_mention() || self.mentions_enabled(),
            cached_target::CachedTargetError("@他人 查询功能已关闭，请重新查询")
        );
        Ok(())
    }

    pub async fn deliver(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        mut page: EchoPage,
        continuation: String,
    ) -> Result<()> {
        ensure!(target == page.target, "声骸通知目标不一致");
        let service = self.clone();
        let confirmed = Arc::new(AtomicBool::new(false));
        let delivered = confirmed.clone();
        managed_delivery(
            &self.tasks,
            "equipped-echo-delivery",
            async move {
                let segment = ImageSource::bytes(std::mem::take(&mut page.rendered.bytes))
                    .into_native_segment()
                    .await?;
                target.validate_for_owner(page.caller())?;
                service.ensure_current(&page).await?;
                bot.send_native_routed_notify(&target.route, &target.target, vec![segment])
                    .await?;
                delivered.store(true, Ordering::Release);
                if continuation.is_empty() || service.ensure_current(&page).await.is_err() {
                    return Ok(());
                }
                target.validate_for_owner(page.caller())?;
                if bot
                    .send_native_routed_notify(&target.route, &target.target, continuation)
                    .await
                    .is_err()
                {
                    tracing::warn!("声骸排行图片已确认发送，后续分页提示未完成");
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
        managed_delivery(&self.tasks, "equipped-echo-error", delivery, None).await
    }
}
