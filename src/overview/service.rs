use super::{OverviewData, OverviewKind, OverviewProof};
use crate::{
    bind::LoginService,
    graphics::CardRenderer,
    identity::{NativeOwner, ResolvedOwner},
    native_delivery::{NativeNotificationTarget, managed_delivery},
    render::document::RenderedPage,
};
use anyhow::{Result, anyhow, ensure};
use nuono_plugin::{Bot, Event, ImageSource, PluginTaskScope};
use std::{
    future::Future,
    sync::atomic::{AtomicBool, Ordering},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::oneshot;

pub type OverviewServiceHandle = Arc<Mutex<Option<Arc<OverviewService>>>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverviewRequest {
    pub kind: OverviewKind,
    pub uid: Option<String>,
    pub page: usize,
    /// `ww探索 <大区名>` 的可选大区筛选关键词。
    pub region_filter: Option<String>,
}

pub use crate::utils::error_reply::UserError as OverviewUserError;

pub struct OverviewPage {
    pub rendered: RenderedPage,
    owner: ResolvedOwner,
    requested_uid: Option<String>,
    proof: Option<OverviewProof>,
    challenge_submission: Option<crate::rank::challenge::service::PersonalChallengeSubmission>,
    submission_notice: Option<String>,
}

pub struct OverviewService {
    login: Arc<LoginService>,
    renderer: Arc<CardRenderer>,
    tasks: Arc<PluginTaskScope>,
    avatars: Mutex<Option<crate::user_avatar::AvatarStoreHandle>>,
    visitor: Mutex<Option<Arc<crate::public_visitor::VisitorService>>>,
    challenge_ranking: Option<Arc<crate::rank::challenge::service::ChallengeRankService>>,
    challenge_upload: Option<Arc<super::upload::ChallengeUploadService>>,
    abyss_import: Option<Arc<crate::abyss_import::AbyssImportService>>,
}

impl OverviewService {
    pub fn new(
        login: Arc<LoginService>,
        renderer: Arc<CardRenderer>,
        tasks: Arc<PluginTaskScope>,
    ) -> Arc<Self> {
        Arc::new(Self {
            login,
            renderer,
            tasks,
            avatars: Mutex::new(None),
            visitor: Mutex::new(None),
            challenge_ranking: None,
            challenge_upload: None,
            abyss_import: None,
        })
    }

    pub fn with_avatars(
        self: Arc<Self>,
        avatars: crate::user_avatar::AvatarStoreHandle,
    ) -> Arc<Self> {
        *self.avatars.lock().unwrap_or_else(|p| p.into_inner()) = Some(avatars);
        self
    }

    pub fn with_visitor(
        self: Arc<Self>,
        visitor: Arc<crate::public_visitor::VisitorService>,
    ) -> Arc<Self> {
        *self.visitor.lock().unwrap_or_else(|p| p.into_inner()) = Some(visitor);
        self
    }

    pub(crate) fn visitor(&self) -> Option<Arc<crate::public_visitor::VisitorService>> {
        self.visitor
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub(crate) fn with_challenge_ranking(
        self: Arc<Self>,
        ranking: Arc<crate::rank::challenge::service::ChallengeRankService>,
    ) -> Arc<Self> {
        Arc::new(Self {
            login: self.login.clone(),
            renderer: self.renderer.clone(),
            tasks: self.tasks.clone(),
            avatars: Mutex::new(
                self.avatars
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone(),
            ),
            visitor: Mutex::new(self.visitor()),
            challenge_ranking: Some(ranking),
            challenge_upload: self.challenge_upload.clone(),
            abyss_import: self.abyss_import.clone(),
        })
    }

    pub(crate) fn with_challenge_upload(
        self: Arc<Self>,
        upload: Arc<super::upload::ChallengeUploadService>,
    ) -> Arc<Self> {
        Arc::new(Self {
            login: self.login.clone(),
            renderer: self.renderer.clone(),
            tasks: self.tasks.clone(),
            avatars: Mutex::new(
                self.avatars
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone(),
            ),
            visitor: Mutex::new(self.visitor()),
            challenge_ranking: self.challenge_ranking.clone(),
            challenge_upload: Some(upload),
            abyss_import: self.abyss_import.clone(),
        })
    }

    pub(crate) fn with_abyss_import(
        self: Arc<Self>,
        abyss_import: Arc<crate::abyss_import::AbyssImportService>,
    ) -> Arc<Self> {
        Arc::new(Self {
            login: self.login.clone(),
            renderer: self.renderer.clone(),
            tasks: self.tasks.clone(),
            avatars: Mutex::new(
                self.avatars
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone(),
            ),
            visitor: Mutex::new(self.visitor()),
            challenge_ranking: self.challenge_ranking.clone(),
            challenge_upload: self.challenge_upload.clone(),
            abyss_import: Some(abyss_import),
        })
    }

    pub(crate) fn abyss_import(&self) -> Option<Arc<crate::abyss_import::AbyssImportService>> {
        self.abyss_import.clone()
    }

    pub async fn query(
        self: &Arc<Self>,
        bot: &Bot,
        event: &Event<'_>,
        request: OverviewRequest,
    ) -> Result<OverviewPage> {
        self.query_internal(bot, event, request, false).await
    }

    pub(crate) async fn query_for_upload(
        self: &Arc<Self>,
        bot: &Bot,
        event: &Event<'_>,
        request: OverviewRequest,
    ) -> Result<OverviewPage> {
        use crate::abyss::{ChallengeQuery, TowerRegion};
        ensure!(
            matches!(
                request.kind,
                OverviewKind::Challenge(
                    ChallengeQuery::Slash(_)
                        | ChallengeQuery::Matrix
                        | ChallengeQuery::Tower(TowerRegion::Deep)
                )
            ),
            OverviewUserError(
                "上传协议支持海墟、矩阵奇点扩张和深塔深境区；其他记录仍可普通查询。".into()
            )
        );
        self.query_internal(bot, event, request, true).await
    }

    async fn query_internal(
        self: &Arc<Self>,
        bot: &Bot,
        event: &Event<'_>,
        request: OverviewRequest,
        upload: bool,
    ) -> Result<OverviewPage> {
        ensure!(
            (1..=128).contains(&request.page),
            OverviewUserError("页码必须在 1–128 之间".into())
        );
        if let Some(uid) = &request.uid {
            ensure!(
                !uid.is_empty() && uid.len() <= 20 && uid.bytes().all(|b| b.is_ascii_digit()),
                OverviewUserError("UID 必须是 1–20 位数字".into())
            );
        }
        let native_owner = NativeOwner::from_event(event)?;
        let target = NativeNotificationTarget::from_event(event)?;
        let group = crate::database::group_conversation(&target)
            .is_ok()
            .then(|| target.clone());
        // 所有概览卡片（探索、外观、打牌、伴行及各类挑战）均展示发送者平台头像，不再按白名单遗漏。
        let store = self
            .avatars
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .and_then(|handle| handle.lock().unwrap_or_else(|p| p.into_inner()).clone());
        let avatar = match store {
            Some(store) => store.for_event(bot, event, false).await.ok(),
            None => None,
        };
        let sender_nick = event
            .sender_card()
            .or_else(|| {
                let n = event.sender_nick().trim();
                (!n.is_empty()).then_some(n)
            })
            .map(str::to_owned);
        let service = self.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("account-overview-query", async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(
                    Duration::from_secs(if upload { 90 } else { 60 }),
                    service.run(native_owner, target, request, group, upload, avatar, sender_nick),
                ) => result.unwrap_or_else(|_| Err(OverviewUserError("查询超时，请稍后重试".into()).into())),
            };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("账户概览查询已取消"))?
    }

    #[allow(clippy::too_many_arguments)]
    async fn run(
        &self,
        native_owner: NativeOwner,
        target: NativeNotificationTarget,
        request: OverviewRequest,
        group: Option<NativeNotificationTarget>,
        upload: bool,
        avatar: Option<crate::user_avatar::AvatarFrame>,
        sender_nick: Option<String>,
    ) -> Result<OverviewPage> {
        let owner = self.login.owner_for_native(&native_owner).await?;
        target.validate_for_owner(&owner)?;
        let upload_source = if upload {
            Some(
                self.challenge_upload
                    .as_ref()
                    .ok_or_else(|| anyhow!("成绩上传未初始化"))?
                    .capture_source()
                    .await?,
            )
        } else {
            None
        };
        let fetched = if upload {
            self.login
                .overview_for_upload_for_owner(&owner, request.uid.as_deref(), request.kind)
                .await?
        } else if self.challenge_ranking.is_some() {
            self.login
                .overview_with_challenge_rank_for_owner(
                    &owner,
                    request.uid.as_deref(),
                    request.kind,
                )
                .await?
        } else {
            self.login
                .overview_for_owner(&owner, request.uid.as_deref(), request.kind)
                .await?
        };
        let Some(snapshot) = fetched else {
            // 未登录库街区的国际服或手动绑定用户，在查询海墟/深塔时自动回退展示本地截图录入的战绩。
            if !upload
                && let OverviewKind::Challenge(query) = request.kind
                && let Some(importer) = &self.abyss_import
                && let Some(rendered) = importer
                    .try_render_local_fallback(
                        &owner,
                        request.uid.as_deref(),
                        query,
                        sender_nick,
                        avatar,
                    )
                    .await?
            {
                return Ok(OverviewPage {
                    rendered,
                    owner,
                    requested_uid: request.uid,
                    proof: None,
                    challenge_submission: None,
                    submission_notice: None,
                });
            }
            return Err(OverviewUserError("尚未绑定该鸣潮账号，请先使用 ww登录".into()).into());
        };
        let challenge_snapshot = match &snapshot.data {
            OverviewData::Challenge(info) if self.challenge_ranking.is_some() || upload => {
                Some(info.clone())
            }
            _ => None,
        };
        let challenge_context = snapshot.challenge_rank;
        let report_roster = challenge_context
            .as_ref()
            .map(|context| context.roster.clone())
            .unwrap_or_default();
        let proof = snapshot.proof;
        let player_profile = snapshot.player_profile;
        let cached_role_gear = snapshot.cached_role_gear;
        let document_uid = proof.uid.clone();
        let rendered = match snapshot.data {
            OverviewData::Explore(info) => {
                self.renderer
                    .explore_card(
                        &document_uid,
                        &info,
                        player_profile,
                        false,
                        request.region_filter.as_deref(),
                        avatar,
                    )
                    .await?
            }
            OverviewData::Skins(info) => {
                self.renderer
                    .skin_card(&document_uid, &info, player_profile, false, avatar)
                    .await?
            }
            OverviewData::More(info) => {
                self.renderer
                    .poker_card(&document_uid, &info, player_profile, false, avatar)
                    .await?
            }
            OverviewData::Challenge(crate::abyss::model::ChallengeSnapshot::Tower {
                region,
                record,
            }) => {
                self.renderer
                    .tower_card(
                        &document_uid,
                        region,
                        &record,
                        &report_roster,
                        &cached_role_gear,
                        player_profile,
                        false,
                        avatar,
                    )
                    .await?
            }
            OverviewData::Challenge(crate::abyss::model::ChallengeSnapshot::Hologram(record)) => {
                self.renderer
                    .hologram_card(
                        &document_uid,
                        &record,
                        &report_roster,
                        &cached_role_gear,
                        player_profile,
                        false,
                        avatar,
                    )
                    .await?
            }
            OverviewData::Challenge(crate::abyss::model::ChallengeSnapshot::Slash {
                filter,
                record,
            }) => {
                if let Some(importer) = &self.abyss_import {
                    importer.harvest_slash_tokens(&record);
                }
                self.renderer
                    .slash_card(
                        &document_uid,
                        filter,
                        &record,
                        &report_roster,
                        &cached_role_gear,
                        player_profile,
                        false,
                        avatar,
                    )
                    .await?
            }
            OverviewData::Challenge(crate::abyss::model::ChallengeSnapshot::Matrix(record)) => {
                if let Some(importer) = &self.abyss_import {
                    importer.harvest_matrix_buffs(&record);
                }
                self.renderer
                    .matrix_card(
                        &document_uid,
                        &record,
                        &report_roster,
                        &cached_role_gear,
                        player_profile,
                        false,
                        avatar,
                    )
                    .await?
            }
            OverviewData::Companion(info) => {
                self.renderer
                    .companion_card(&document_uid, &info, avatar)
                    .await?
            }
        };
        self.login
            .ensure_overview_current(&owner, request.uid.as_deref(), &proof)
            .await?;
        let mut challenge_submission = None;
        let mut submission_notice = None;
        if let (Some(ranking), Some(info), Some(context)) = (
            &self.challenge_ranking,
            challenge_snapshot.as_ref().filter(|snapshot| {
                matches!(
                    snapshot,
                    crate::abyss::model::ChallengeSnapshot::Slash { .. }
                        | crate::abyss::model::ChallengeSnapshot::Matrix(_)
                )
            }),
            challenge_context.as_ref(),
        ) {
            // 普通查询（ww矩阵 / ww海墟 / ww无尽）在后台静默落库排行榜成绩，不再多发一条文字刷屏；
            // 仅用户显式执行 ww上传* 时才由下方 challenge_upload 附带上传结果提示。
            match ranking
                .submit_personal(
                    &owner,
                    request.uid.as_deref(),
                    info,
                    &proof,
                    context.name.clone(),
                    &context.roster,
                    context.observed_at,
                    group,
                )
                .await
            {
                Ok(submission) => {
                    challenge_submission = Some(submission);
                }
                Err(error) => {
                    tracing::warn!(%error, "本人挑战报告已生成，本地排行榜成绩保存未确认完成");
                }
            }
        }
        if let (Some(uploader), Some(source), Some(info), Some(context)) = (
            &self.challenge_upload,
            &upload_source,
            &challenge_snapshot,
            &challenge_context,
        ) {
            let notice = match uploader
                .upload(
                    &owner,
                    request.uid.as_deref(),
                    &proof,
                    source,
                    info,
                    &context.roster,
                    &context.upload_chains,
                )
                .await
            {
                Ok(notice) => notice,
                Err(error) => crate::utils::error_reply::reply_text(
                    &error,
                    "成绩上传失败，请稍后查看榜单确认是否已更新。",
                ),
            };
            submission_notice = Some(match submission_notice {
                Some(previous) => format!("{previous}\n{notice}"),
                None => notice,
            });
        }
        Ok(OverviewPage {
            rendered,
            owner,
            requested_uid: request.uid,
            proof: Some(proof),
            challenge_submission,
            submission_notice,
        })
    }

    pub async fn deliver(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        page: OverviewPage,
        continuation: String,
    ) -> Result<()> {
        let service = self.clone();
        let confirmed = Arc::new(AtomicBool::new(false));
        let delivered = confirmed.clone();
        managed_delivery(
            &self.tasks,
            "account-overview-delivery",
            async move {
                let segment = ImageSource::bytes(page.rendered.bytes)
                    .into_native_segment()
                    .await?;
                target.validate_for_owner(&page.owner)?;
                if let Some(proof) = &page.proof {
                    service
                        .login
                        .ensure_overview_current(
                            &page.owner,
                            page.requested_uid.as_deref(),
                            proof,
                        )
                        .await?;
                }
                if let (Some(ranking), Some(submission)) =
                    (&service.challenge_ranking, &page.challenge_submission)
                    && let Some(proof) = &submission.proof
                {
                    ranking
                        .ensure_personal_submission_current(&page.owner, proof)
                        .await?;
                }
                bot.send_native_routed_notify(&target.route, &target.target, vec![segment])
                    .await?;
                delivered.store(true, Ordering::Release);
                // A second message must not outlive a binding revoked after the image send.
                if let Some(proof) = &page.proof
                    && service
                        .login
                        .ensure_overview_current(
                            &page.owner,
                            page.requested_uid.as_deref(),
                            proof,
                        )
                        .await
                        .is_err()
                {
                    return Ok(());
                }
                target.validate_for_owner(&page.owner)?;
                if let (Some(ranking), Some(submission)) =
                    (&service.challenge_ranking, &page.challenge_submission)
                    && let Some(proof) = &submission.proof
                    && ranking
                        .ensure_personal_submission_current(&page.owner, proof)
                        .await
                        .is_err()
                {
                    return Ok(());
                }
                let continuation = match (page.submission_notice, continuation.is_empty()) {
                    (Some(notice), true) => notice,
                    (Some(notice), false) => format!("{notice}\n{continuation}"),
                    (None, true) => return Ok(()),
                    (None, false) => continuation,
                };
                if bot
                    .send_native_routed_notify(&target.route, &target.target, continuation)
                    .await
                    .is_err()
                {
                    tracing::warn!("账户概览图片已发送，分页提示未确认完成");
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
        managed_delivery(&self.tasks, "account-overview-delivery", delivery, None).await
    }
}
