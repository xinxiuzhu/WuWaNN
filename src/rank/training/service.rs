use anyhow::{Result, anyhow, ensure};
use chrono::Utc;
use nuono_plugin::{Bot, Event, ImageSource, PluginConfigHandle, PluginTaskScope};
use std::{
    collections::BTreeMap,
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Semaphore, oneshot};

use super::model::{
    self, TrainingAccount, TrainingInventory, TrainingLayout, TrainingQuery, TrainingScope,
    TrainingUserError,
};
use crate::{
    bind::LoginService,
    cached_target::{self, CachedTargetProof},
    charinfo::PanelService,
    database::{
        AvatarIdentity, Binding, WwRepository,
        echoes::{EchoReadBatch, EchoRoleProof, EchoRosterProof},
        training::{
            TrainingRankProof, TrainingRankRead, TrainingRankScope, TrainingRoleScore,
            TrainingSaveMode, TrainingSaveOutcome, TrainingSubmissionInput,
        },
    },
    graphics::CardRenderer,
    identity::{NativeOwner, ResolvedOwner},
    native_delivery::{NativeNotificationTarget, managed_delivery},
    public_visitor::{GuestEquipmentBatch, VisitorService},
    rank::training::rank_card::{self as training_rank_card, TrainingRankCardData},
    render::document::RenderedPage,
    scoring_config::{ScoringConfigService, ScoringConfigSnapshot},
    user_avatar::AvatarStoreHandle,
};

pub type TrainingServiceHandle = Arc<Mutex<Option<Arc<TrainingService>>>>;
pub struct TrainingPages {
    pub pages: Vec<RenderedPage>,
    owner: ResolvedOwner,
    target: NativeNotificationTarget,
    proof: ReportProof,
}
struct PersonalProof {
    cached_target: Option<CachedTargetProof>,
    binding: Binding,
    default_selected: bool,
    roster: EchoRosterProof,
    roles: Vec<EchoRoleProof>,
    configuration: Arc<ScoringConfigSnapshot>,
    account: Option<TrainingAccount>,
    submission_revision: Option<i64>,
}
struct RankProof {
    proof: TrainingRankProof,
    requires_login: bool,
    configuration: Arc<ScoringConfigSnapshot>,
    actor: Option<PersonalProof>,
}
enum ReportProof {
    Personal(Box<PersonalProof>),
    Guest {
        batch: Arc<GuestEquipmentBatch>,
        configuration: Arc<ScoringConfigSnapshot>,
    },
    Rank(Box<RankProof>),
}
struct PersonalRead {
    inventory: TrainingInventory,
    proof: PersonalProof,
}
pub struct TrainingService {
    repository: WwRepository,
    panels: Arc<PanelService>,
    renderer: Arc<CardRenderer>,
    tasks: Arc<PluginTaskScope>,
    scoring_config: Arc<ScoringConfigService>,
    config: Option<PluginConfigHandle>,
    login: Option<Arc<LoginService>>,
    visitor: Mutex<Option<Arc<VisitorService>>>,
    avatars: Mutex<Option<AvatarStoreHandle>>,
    permits: Semaphore,
}
impl TrainingService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        repository: WwRepository,
        panels: Arc<PanelService>,
        renderer: Arc<CardRenderer>,
        tasks: Arc<PluginTaskScope>,
        scoring_config: Arc<ScoringConfigService>,
        config: Option<PluginConfigHandle>,
        login: Option<Arc<LoginService>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            repository,
            panels,
            renderer,
            tasks,
            scoring_config,
            config,
            login,
            visitor: Mutex::new(None),
            avatars: Mutex::new(None),
            permits: Semaphore::new(4),
        })
    }
    pub fn with_visitor(self: Arc<Self>, visitor: Arc<VisitorService>) -> Arc<Self> {
        *self.visitor.lock().unwrap_or_else(|p| p.into_inner()) = Some(visitor);
        self
    }
    pub fn with_avatars(self: Arc<Self>, avatars: AvatarStoreHandle) -> Arc<Self> {
        *self.avatars.lock().unwrap_or_else(|p| p.into_inner()) = Some(avatars);
        self
    }
    fn visitor(&self) -> Option<Arc<VisitorService>> {
        self.visitor
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
    fn requires_login(&self) -> bool {
        self.config
            .as_ref()
            .map(PluginConfigHandle::snapshot)
            .and_then(|c| {
                c.get("rank_requires_login")
                    .and_then(serde_json::Value::as_bool)
            })
            .unwrap_or(false)
    }
    pub async fn owner_for_event(&self, event: &Event<'_>) -> Result<ResolvedOwner> {
        self.repository
            .resolve_owner(&NativeOwner::from_event(event)?)
            .await
    }
    pub async fn ensure_caller_current(&self, owner: &ResolvedOwner) -> Result<()> {
        self.repository.ensure_owner_current(owner).await
    }
    fn mentions_enabled(&self) -> bool {
        cached_target::mentions_enabled(self.config.as_ref())
    }
    pub async fn query(
        self: &Arc<Self>,
        bot: &Bot,
        event: &Event<'_>,
        query: TrainingQuery,
    ) -> Result<TrainingPages> {
        if let TrainingQuery::Personal { uid: Some(uid), .. } = &query {
            ensure!(
                (1..=20).contains(&uid.len()) && uid.bytes().all(|b| b.is_ascii_digit()),
                TrainingUserError("UID 必须是 1–20 位纯数字。".into())
            );
        }
        let native = NativeOwner::from_event(event)?;
        let mentioned = cached_target::mentioned_owner(event)?;
        ensure!(
            mentioned.is_none() || matches!(&query, TrainingQuery::Personal { .. }),
            TrainingUserError("@对方 只能查看对方已保存的练度，不能用于查排行榜。".into())
        );
        let target = NativeNotificationTarget::from_event(event)?;
        // Native mentions retain the explicit saved-cache path. Only an explicit
        // foreign UID opts into the separate official fresh guest source.
        let guest = match (&query, mentioned.is_none(), self.visitor()) {
            (TrainingQuery::Personal { uid: Some(uid), .. }, true, Some(visitor)) => {
                visitor.equipment_if_public(event, Some(uid)).await?
            }
            _ => None,
        };
        let mut query = query;
        let group = match &mut query {
            TrainingQuery::Rank {
                scope,
                scope_explicit,
            } if *scope == TrainingScope::Group => {
                if crate::database::group_conversation(&target).is_ok() {
                    Some(target.clone())
                } else if !*scope_explicit {
                    // 私聊未显式指定「群」时自动切换为本机 Bot 练度排行。
                    *scope = TrainingScope::Bot;
                    None
                } else {
                    return Err(TrainingUserError(
                        "群练度排行请在群聊或频道查询，私聊可使用 ww练度bot排行".into(),
                    )
                    .into());
                }
            }
            _ => crate::database::group_conversation(&target)
                .is_ok()
                .then(|| target.clone()),
        };
        let group_id = event.group_id();
        let caller_name = event
            .sender()
            .and_then(|s| s.get("card").and_then(serde_json::Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                let nick = event.sender_nick().trim();
                (!nick.is_empty()).then_some(nick)
            })
            .map(str::to_owned);
        let service = self.clone();
        let bot = bot.clone();
        let timeout = Duration::from_secs(if guest.is_some() { 60 } else { 240 });
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("training-query",async move{
            let result=tokio::select!{biased;_=send.closed()=>return,result=tokio::time::timeout(timeout,service.run(bot,native,target,group,group_id,caller_name,mentioned,guest,query))=>result.unwrap_or_else(|_|Err(TrainingUserError("练度查询超时，已有面板与此前提交保留，请稍后重试".into()).into()))};
            let _=send.send(result);
        }),"鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("练度查询已取消"))?
    }
    #[allow(clippy::too_many_arguments)]
    async fn run(
        &self,
        bot: Bot,
        native: NativeOwner,
        target: NativeNotificationTarget,
        group: Option<NativeNotificationTarget>,
        group_id: Option<i64>,
        caller_name: Option<String>,
        mentioned: Option<NativeOwner>,
        guest: Option<GuestEquipmentBatch>,
        query: TrainingQuery,
    ) -> Result<TrainingPages> {
        let _permit = tokio::time::timeout(Duration::from_secs(5), self.permits.acquire())
            .await
            .map_err(|_| TrainingUserError("练度查询繁忙，请稍后重试".into()))?
            .map_err(|_| anyhow!("练度查询已关闭"))?;
        if let Some(batch) = guest {
            let TrainingQuery::Personal {
                refresh, layout, ..
            } = query
            else {
                anyhow::bail!("访客装备源只能用于只读练度报告");
            };
            batch.validate_delivery_target(&target)?;
            return self
                .run_guest(Arc::new(batch), target, refresh, layout)
                .await;
        }
        let owner = self.repository.resolve_owner(&native).await?;
        target.validate_for_owner(&owner)?;
        let configuration = self.scoring_config.snapshot().await?;
        match query {
            TrainingQuery::Personal {
                uid,
                refresh,
                layout,
            } => {
                let selection = CachedTargetProof::resolve(
                    &self.repository,
                    owner.clone(),
                    mentioned,
                    uid.as_deref(),
                    self.mentions_enabled(),
                )
                .await?;
                let native_mention = selection.native_mention;
                let avatar_owner = if native_mention {
                    &selection.owner
                } else {
                    &owner
                };
                let avatar_subject = crate::database::AvatarIdentity {
                    route: avatar_owner.native().route().clone(),
                    identity: avatar_owner.native().identity().clone(),
                };
                let mut read = if native_mention {
                    let mut read = self
                        .read_cache(
                            &selection.owner,
                            selection.binding.clone(),
                            true,
                            configuration,
                        )
                        .await?;
                    read.inventory
                        .notes
                        .push("当前展示的是对方已保存的面板练度。".into());
                    if refresh {
                        read.inventory
                            .notes
                            .push("查看他人练度不支持刷新，请由对方本人刷新面板。".into());
                    }
                    read.proof.cached_target = Some(selection);
                    read
                } else {
                    self.read_personal(
                        &owner,
                        selection.binding,
                        uid.is_none(),
                        configuration,
                        true,
                        refresh,
                    )
                    .await?
                };
                read.inventory.sort();
                let existing = if native_mention {
                    None
                } else {
                    self.repository
                        .training_submission(&owner, &read.proof.binding)
                        .await?
                };
                let expected_revision = existing.as_ref().map(|s| s.revision);
                let peek = uid.is_some() || native_mention;
                let PersonalRead {
                    inventory,
                    mut proof,
                } = read;
                let game_uid = proof.binding.game_uid.clone();
                let card_mode = if native_mention {
                    super::training_card::TrainingCardMode::NativeMention
                } else {
                    super::training_card::TrainingCardMode::Personal { peek }
                };
                let avatar_store = self
                    .avatars
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .as_ref()
                    .and_then(|h| h.lock().unwrap_or_else(|p| p.into_inner()).clone());
                let avatar = match avatar_store {
                    Some(store) => store.read(&bot, avatar_subject, None, false).await.ok(),
                    None => None,
                };
                let rendered = self
                    .renderer
                    .training_overview(
                        game_uid,
                        proof.account.as_ref(),
                        &inventory,
                        self.renderer.catalog(),
                        card_mode,
                        layout,
                        avatar,
                    )
                    .await?;
                let pages = vec![rendered];
                self.ensure_personal(&owner, &proof).await?;
                if !peek && inventory.complete() {
                    let input =
                        self.submission_input(&inventory, &proof, expected_revision, group)?;
                    match self
                        .repository
                        .save_training_submission(
                            &owner,
                            &proof.binding,
                            &input,
                            &proof.roster,
                            &proof.roles,
                            proof.default_selected,
                            TrainingSaveMode::SelfReport,
                            Utc::now(),
                        )
                        .await
                    {
                        Ok(TrainingSaveOutcome::Saved(saved)) => {
                            proof.submission_revision = Some(saved.revision);
                        }
                        Ok(TrainingSaveOutcome::KeptExisting(_)) => {}
                        Err(_) => {
                            return Err(TrainingUserError(
                                "练度图已生成，但更新练度记录失败，请稍后重试。".into(),
                            )
                            .into());
                        }
                    }
                }
                let result = TrainingPages {
                    pages,
                    owner,
                    target,
                    proof: ReportProof::Personal(Box::new(proof)),
                };
                self.ensure_current(&result).await?;
                Ok(result)
            }
            TrainingQuery::Rank { scope, .. } => {
                let mut group_nicknames = BTreeMap::new();
                let rank_scope = match scope {
                    TrainingScope::Group => {
                        let group_target = group.ok_or_else(|| {
                            TrainingUserError("群练度排行请在群聊或频道查询".into())
                        })?;
                        let _ = self
                            .repository
                            .auto_enroll_owner_bindings_in_group(&owner, &group_target)
                            .await;
                        let directory =
                            crate::rank::fetch_group_member_directory(&bot, group_id).await;
                        let _ = self
                            .repository
                            .sync_group_members_from_platform_ids(
                                &owner,
                                &group_target,
                                &directory.user_ids,
                            )
                            .await;
                        group_nicknames = directory.nicknames;
                        TrainingRankScope::Group(Box::new(group_target))
                    }
                    TrainingScope::Bot => TrainingRankScope::Bot(native.route().clone()),
                };
                let requires_login = self.requires_login();
                let first = self
                    .repository
                    .training_rank_read(&owner, &rank_scope, requires_login)
                    .await?;
                let mut actor_proof = None;
                // 先为同群中已有本地面板缓存、但尚未生成或已更新面板的成员静默补齐练度记录（纯本地计算，无网络请求）。
                let actor_key = owner.storage_key();
                for (member_owner, member_binding) in first.uncomputed_bindings.iter().take(64) {
                    if member_owner.storage_key() == actor_key
                        && first.eligible_actor_binding.as_ref() == Some(member_binding)
                    {
                        continue;
                    }
                    let _: Result<()> = async {
                        let read = self
                            .read_cache(
                                member_owner,
                                member_binding.clone(),
                                false,
                                configuration.clone(),
                            )
                            .await?;
                        if !read.inventory.complete() {
                            return Ok(());
                        }
                        let existing = self
                            .repository
                            .training_submission(member_owner, &read.proof.binding)
                            .await?;
                        let input = self.submission_input(
                            &read.inventory,
                            &read.proof,
                            existing.as_ref().map(|s| s.revision),
                            None,
                        )?;
                        let _ = self
                            .repository
                            .save_training_submission(
                                member_owner,
                                &read.proof.binding,
                                &input,
                                &read.proof.roster,
                                &read.proof.roles,
                                false,
                                TrainingSaveMode::SelfReport,
                                Utc::now(),
                            )
                            .await?;
                        Ok(())
                    }
                    .await;
                }
                if let Some(binding) = &first.eligible_actor_binding {
                    let latest = self
                        .repository
                        .training_rank_read(&owner, &rank_scope, requires_login)
                        .await?;
                    let attempt: Result<Option<PersonalProof>> = async {
                        let read = self
                            .read_personal(
                                &owner,
                                binding.clone(),
                                true,
                                configuration.clone(),
                                false,
                                false,
                            )
                            .await?;
                        if !read.inventory.complete() {
                            return Ok(None);
                        }
                        let existing = self
                            .repository
                            .training_submission(&owner, &read.proof.binding)
                            .await?;
                        let input = self.submission_input(
                            &read.inventory,
                            &read.proof,
                            existing.as_ref().map(|s| s.revision),
                            None,
                        )?;
                        let mut proof = read.proof;
                        self.ensure_personal(&owner, &proof).await?;
                        ensure!(
                            self.requires_login() == requires_login,
                            "练度排行策略已变化"
                        );
                        match self
                            .repository
                            .save_training_group_refresh(
                                &owner,
                                &proof.binding,
                                &input,
                                &proof.roster,
                                &proof.roles,
                                &latest.proof,
                                requires_login,
                                Utc::now(),
                            )
                            .await?
                        {
                            TrainingSaveOutcome::Saved(s) => {
                                proof.submission_revision = Some(s.revision);
                                Ok(Some(proof))
                            }
                            TrainingSaveOutcome::KeptExisting(Some(s)) => {
                                proof.submission_revision = Some(s.revision);
                                Ok(Some(proof))
                            }
                            TrainingSaveOutcome::KeptExisting(None) => Ok(Some(proof)),
                        }
                    }
                    .await;
                    if let Ok(proof) = attempt {
                        actor_proof = proof;
                    }
                }
                let read = self
                    .repository
                    .training_rank_read(&owner, &rank_scope, requires_login)
                    .await?;
                self.scoring_config.ensure_current(&configuration).await?;
                let catalog = self.renderer.catalog();
                let data = training_rank_card::build_local_training_rank_data(
                    scope,
                    &read,
                    &catalog,
                    owner.storage_key(),
                    &group_nicknames,
                    caller_name.as_deref(),
                );
                let player_avatars = self.load_rank_avatars(&bot, &owner, &read, &data).await;
                let rendered = self
                    .renderer
                    .training_rank_card(data, player_avatars)
                    .await?;
                let result = TrainingPages {
                    pages: vec![rendered],
                    owner,
                    target,
                    proof: ReportProof::Rank(Box::new(RankProof {
                        proof: read.proof,
                        requires_login,
                        configuration,
                        actor: actor_proof,
                    })),
                };
                self.ensure_current(&result).await?;
                Ok(result)
            }
        }
    }
    async fn run_guest(
        &self,
        batch: Arc<GuestEquipmentBatch>,
        target: NativeNotificationTarget,
        explicit_refresh: bool,
        layout: TrainingLayout,
    ) -> Result<TrainingPages> {
        let visitor = self
            .visitor()
            .ok_or_else(|| anyhow!("访客练度服务未配置"))?;
        visitor.ensure_equipment_current(&batch).await?;
        let configuration = self.scoring_config.snapshot().await?;
        let scoring = self.renderer.scoring_archive();
        let config = configuration.clone();
        let details = batch.details().to_vec();
        let queried_at = batch.queried_at();
        let mut inventory = self
            .tasks
            .render("guest-training-score", move || {
                model::score_details(&scoring, &config, details, queried_at).map_err(|_| {
                    TrainingUserError(
                        "对方角色数据拉取不完整，暂时无法生成练度图，请稍后重试。".into(),
                    )
                    .into()
                })
            })
            .await?;
        inventory.sort();
        inventory
            .notes
            .push("当前仅展示对方对外公开的角色练度。".into());
        if explicit_refresh {
            inventory
                .notes
                .push("查询他人 UID 仅展示对方公开角色，不会保存为本地面板。".into());
        }
        let uid = batch.uid().to_owned();
        let server_id = batch.server_id().map(str::to_owned);
        let rendered = self
            .renderer
            .training_overview(
                uid,
                None,
                &inventory,
                self.renderer.catalog(),
                super::training_card::TrainingCardMode::PublicGuest {
                    server_label: server_id,
                },
                layout,
                None,
            )
            .await?;
        let pages = vec![rendered];
        let result = TrainingPages {
            pages,
            owner: batch.caller().clone(),
            target,
            proof: ReportProof::Guest {
                batch,
                configuration,
            },
        };
        self.ensure_current(&result).await?;
        Ok(result)
    }
    async fn read_personal(
        &self,
        owner: &ResolvedOwner,
        binding: Binding,
        default_selected: bool,
        configuration: Arc<ScoringConfigSnapshot>,
        allow_refresh: bool,
        explicit_refresh: bool,
    ) -> Result<PersonalRead> {
        let mut read = self
            .read_cache(owner, binding, default_selected, configuration)
            .await?;
        if allow_refresh
            && (explicit_refresh || !default_selected || read.inventory.cached_count == 0)
        {
            let refreshed = self
                .panels
                .refresh(owner, &read.proof.binding.game_uid, None)
                .await;
            let note = match refreshed {
                Ok(r) => {
                    let mut n = format!(
                        "本次本人列表刷新：更新{}项、未变{}项；",
                        r.updated.len(),
                        r.unchanged.len()
                    );
                    if r.superseded {
                        n.push_str("关联或任务已变化，剩余请求取消；");
                    }
                    if !r.failed.is_empty() {
                        n.push_str("失败角色原面板保留：");
                        n.push_str(
                            &r.failed
                                .iter()
                                .map(|f| format!("{} · {}", f.name, f.character_id))
                                .collect::<Vec<_>>()
                                .join("、"),
                        );
                    }
                    n
                }
                Err(_) => "暂时无法刷新最新面板（可能在冷却中），已使用已保存的数据展示。".into(),
            };
            read = self
                .read_cache(
                    owner,
                    read.proof.binding.clone(),
                    default_selected,
                    read.proof.configuration.clone(),
                )
                .await?;
            read.inventory.notes.push(note);
        } else if allow_refresh && (explicit_refresh || !default_selected) {
            read.inventory
                .notes
                .push("当前仅展示已保存的角色面板。".into());
        }
        if let Some(login) = &self.login {
            match login.training_account_for_owner(owner,&read.proof.binding.game_uid).await{
                Ok(Some(account))=>{login.ensure_overview_current(owner,Some(&read.proof.binding.game_uid),&account.proof).await?;read.proof.account=Some(account);}
                Ok(None)|Err(_)=>read.inventory.notes.push("本人账号资料未能确认返回，名称、账号等级及世界等级显示未知；面板缓存评分仍单独核验。".into()),
            }
        } else {
            read.inventory
                .notes
                .push("离线查询没有读取账号资料，名称、账号等级及世界等级未知。".into());
        }
        Ok(read)
    }
    async fn read_cache(
        &self,
        owner: &ResolvedOwner,
        binding: Binding,
        default_selected: bool,
        configuration: Arc<ScoringConfigSnapshot>,
    ) -> Result<PersonalRead> {
        let roster = self.repository.echo_roster_proof(owner, &binding).await?;
        let mut inventory = TrainingInventory::default();
        let mut proofs = vec![];
        for ids in roster.role_ids.chunks(64) {
            let EchoReadBatch {
                roles,
                proofs: batch_proofs,
            } = self
                .repository
                .echo_snapshot_batch(owner, &binding, ids)
                .await?;
            proofs.extend(batch_proofs);
            let scoring = self.renderer.scoring_archive();
            let config = configuration.clone();
            inventory.merge(
                self.tasks
                    .render("training-score-batch", move || {
                        model::score_batch(&scoring, &config, roles)
                    })
                    .await?,
            )?;
        }
        let proof = PersonalProof {
            cached_target: None,
            binding,
            default_selected,
            roster,
            roles: proofs,
            configuration,
            account: None,
            submission_revision: None,
        };
        self.ensure_personal(owner, &proof).await?;
        Ok(PersonalRead { inventory, proof })
    }
    fn submission_input(
        &self,
        inventory: &TrainingInventory,
        proof: &PersonalProof,
        expected_revision: Option<i64>,
        group_target: Option<NativeNotificationTarget>,
    ) -> Result<TrainingSubmissionInput> {
        ensure!(inventory.complete(), "练度评分不完整，不能提交");
        let mut roles = vec![];
        for role in inventory
            .roles
            .iter()
            .filter(|r| r.checked_at.is_some() && r.score.is_some())
        {
            let d = role
                .detail
                .as_ref()
                .ok_or_else(|| anyhow!("练度角色资料不完整"))?;
            roles.push(TrainingRoleScore {
                role_id: role.role_id,
                score: role.score.ok_or_else(|| anyhow!("练度角色评分未知"))?,
                grade: role.grade.clone().ok_or_else(|| anyhow!("练度评级未知"))?,
                level: d.level,
                star_level: d.role.star_level,
                chain: role.chain().unwrap_or(0),
                weapon_id: Some(d.weapon_data.weapon.weapon_id),
                weapon_level: Some(d.weapon_data.level),
                weapon_rank: d.weapon_data.reson_level,
                sonata: role.sonata(),
                current_roster: role.current_roster,
            });
        }
        inventory.total()?;
        Ok(TrainingSubmissionInput {
            roles,
            name: proof.account.as_ref().and_then(|a| a.name.clone()),
            scoring_revision: proof.configuration.revision,
            complete: true,
            expected_revision,
            group_target,
        })
    }

    /// 并发加载上榜玩家的真实平台头像（限时 4 秒，缺失时由画册层回退首字徽章）。
    async fn load_rank_avatars(
        &self,
        bot: &Bot,
        caller: &ResolvedOwner,
        read: &TrainingRankRead,
        data: &TrainingRankCardData,
    ) -> BTreeMap<String, nuono_canvas::Image> {
        let Some(store) = self
            .avatars
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .and_then(|h| h.lock().unwrap_or_else(|p| p.into_inner()).clone())
        else {
            return BTreeMap::new();
        };

        let caller_subject = AvatarIdentity {
            route: caller.native().route().clone(),
            identity: caller.native().identity().clone(),
        };
        let mut requests = Vec::new();
        for (raw, view) in read.rows.iter().zip(data.rows.iter()) {
            if let Some(subject) = &raw.avatar_subject {
                requests.push((view.avatar_key.clone(), subject.clone()));
            } else if view.is_self {
                requests.push((view.avatar_key.clone(), caller_subject.clone()));
            }
        }
        if let (Some(raw), Some(view)) = (&read.self_row, &data.self_row) {
            let subject = raw
                .avatar_subject
                .clone()
                .unwrap_or_else(|| caller_subject.clone());
            requests.push((view.avatar_key.clone(), subject));
        }
        if requests.is_empty() {
            return BTreeMap::new();
        }

        let mut set = tokio::task::JoinSet::new();
        for (avatar_key, subject) in requests {
            let store = store.clone();
            let bot = bot.clone();
            set.spawn(async move {
                let frame = store.read(&bot, subject, None, false).await.ok()?;
                let img = frame.real_image()?;
                let canvas_img = nuono_canvas::Image::from_rgba8(
                    img.width(),
                    img.height(),
                    img.as_raw().to_vec(),
                )
                .ok()?;
                Some((avatar_key, canvas_img))
            });
        }

        let mut avatars = BTreeMap::new();
        let _ = tokio::time::timeout(Duration::from_secs(4), async {
            while let Some(joined) = set.join_next().await {
                if let Ok(Some((key, img))) = joined {
                    avatars.insert(key, img);
                }
            }
        })
        .await;
        avatars
    }
    async fn ensure_personal(&self, owner: &ResolvedOwner, proof: &PersonalProof) -> Result<()> {
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        let data_owner = if let Some(target) = &proof.cached_target {
            ensure!(&target.caller == owner, "缓存查询调用者证明不一致");
            target
                .ensure_current(&self.repository, self.mentions_enabled())
                .await?;
            ensure!(
                proof.account.is_none() && proof.submission_revision.is_none(),
                "原生缓存查询不允许读取目标凭据或提交练度"
            );
            &target.owner
        } else {
            owner
        };
        self.repository
            .ensure_echo_read_current(
                data_owner,
                &proof.binding,
                &proof.roster,
                &proof.roles,
                proof.default_selected,
            )
            .await?;
        self.scoring_config
            .ensure_current(&proof.configuration)
            .await?;
        if let (Some(login), Some(account)) = (&self.login, &proof.account) {
            login
                .ensure_overview_current(owner, Some(&proof.binding.game_uid), &account.proof)
                .await?;
        }
        if let Some(revision) = proof.submission_revision {
            self.repository
                .ensure_training_submission_current(owner, &proof.binding, revision)
                .await?;
        }
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        self.repository.ensure_owner_current(owner).await?;
        ensure!(
            proof.cached_target.is_none() || self.mentions_enabled(),
            cached_target::CachedTargetError("@他人 查询功能已关闭，请重新查询")
        );
        Ok(())
    }
    async fn ensure_current(&self, result: &TrainingPages) -> Result<()> {
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        result.target.validate_for_owner(&result.owner)?;
        self.repository.ensure_owner_current(&result.owner).await?;
        match &result.proof {
            ReportProof::Personal(p) => self.ensure_personal(&result.owner, p).await?,
            ReportProof::Guest {
                batch,
                configuration,
            } => {
                batch.validate_delivery_target(&result.target)?;
                ensure!(batch.caller() == &result.owner, "访客练度调用者证明不一致");
                self.visitor()
                    .ok_or_else(|| anyhow!("访客练度服务未配置"))?
                    .ensure_equipment_current(batch)
                    .await?;
                self.scoring_config.ensure_current(configuration).await?;
            }
            ReportProof::Rank(rank) => {
                let RankProof {
                    proof,
                    requires_login,
                    configuration,
                    actor,
                } = rank.as_ref();
                ensure!(
                    self.requires_login() == *requires_login,
                    "练度排行策略已变化"
                );
                self.repository
                    .ensure_training_rank_current(&result.owner, proof, *requires_login)
                    .await?;
                self.scoring_config.ensure_current(configuration).await?;
                if let Some(actor) = actor {
                    self.ensure_personal(&result.owner, actor).await?;
                }
            }
        }
        Ok(())
    }
    pub async fn deliver(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        mut result: TrainingPages,
    ) -> Result<()> {
        ensure!(target == result.target, "练度通知目标不一致");
        let service = self.clone();
        let count = Arc::new(AtomicUsize::new(0));
        let sent = count.clone();
        let complete = Arc::new(AtomicBool::new(false));
        let confirmed = complete.clone();
        let required = result.pages.len();
        let delivered = managed_delivery(
            &self.tasks,
            "training-delivery",
            async move {
                for index in 0..result.pages.len() {
                    let segment =
                        ImageSource::bytes(std::mem::take(&mut result.pages[index].bytes))
                            .into_native_segment()
                            .await?;
                    service.ensure_current(&result).await?;
                    bot.send_native_routed_notify(&target.route, &target.target, vec![segment])
                        .await?;
                    sent.fetch_add(1, Ordering::AcqRel);
                }
                confirmed.store(true, Ordering::Release);
                Ok(())
            },
            Some(complete),
        )
        .await;
        if delivered.is_err() && count.load(Ordering::Acquire) > 0 {
            return Err(TrainingUserError(format!(
                "已发送 {}/{} 张练度图，其余发送失败，请稍后重试。",
                count.load(Ordering::Acquire),
                required
            ))
            .into());
        }
        delivered
    }
    pub async fn send<F>(&self, delivery: F) -> Result<()>
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        managed_delivery(&self.tasks, "training-message", delivery, None).await
    }
}
