//! Proofs retain saved originals independently from the simulated renderer input.
use super::*;
use crate::{
    charinfo::{
        damage::BattleScenario,
        simulation::{SimulationRequest, validate_uid},
    },
    integrations::public_content::{
        character_rank::validate_source,
        panel::{PublicPanelApi, PublicPanelClient, PublicPanelData},
        personal_rank::{
            PersonalRankApi, PersonalRankClient, PersonalRankDisplay, PersonalRankRequest,
            validate_row as validate_personal_rank_row,
        },
    },
};
use anyhow::Context;
use nuono_plugin::PluginHttpClient;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug)]
pub enum PanelReportKind {
    Panel,
    Weights,
    Damage,
}
#[derive(Clone, Debug)]
pub enum PanelTarget {
    Uid(String),
    User(NativeOwner),
    Theoretical,
}

/// Selection, simulation and battle settings belonging to one panel report.
pub struct PanelReportOptions {
    pub main_target: Option<PanelTarget>,
    pub comparison: Option<PanelTarget>,
    pub simulation: Option<SimulationRequest>,
    pub scenario: BattleScenario,
}

#[derive(Clone)]
pub struct ReportSubject {
    pub uid: String,
    pub snapshot: CharacterSnapshot,
}
#[derive(Clone)]
pub struct PreparedPanelReport {
    pub left: ReportSubject,
    pub right: Option<ReportSubject>,
    pub scenario: BattleScenario,
    pub right_scenario: BattleScenario,
    pub notes: Vec<String>,
    pub simulated: bool,
    pub personal_rank: Option<PersonalRankDisplay>,
    proof: ReportProof,
}
#[derive(Clone)]
struct RemoteProof {
    base: String,
    token_digest: String,
}
#[derive(Clone)]
struct OwnedProof {
    owner: ResolvedOwner,
    binding: Binding,
    snapshot: CharacterSnapshot,
    default: bool,
}
#[derive(Clone)]
struct ReportProof {
    caller: ResolvedOwner,
    caller_binding: Option<Binding>,
    selected_users: Vec<(ResolvedOwner, Binding)>,
    reads: Vec<OwnedProof>,
    remote: Option<RemoteProof>,
    personal_rank_source: Option<RemoteProof>,
}

/// Provenance and deduplicated reads share the same single-report lifetime.
struct ReportReadState {
    proof: ReportProof,
    remote: BTreeMap<String, PublicPanelData>,
    owned: BTreeMap<(i64, String, Option<String>, u32), CharacterSnapshot>,
}

#[derive(Clone)]
pub(super) struct RemotePanels {
    api: Arc<dyn PublicPanelApi>,
    personal_rank: Option<Arc<dyn PersonalRankApi>>,
}

/// Rank metadata is bound to one exact saved panel and caller scope. Only the
/// display projection is public; the owner/snapshot/source proof stays immutable.
#[derive(Clone)]
pub struct PreparedPersonalRank {
    owner: ResolvedOwner,
    binding: Binding,
    snapshot: CharacterSnapshot,
    display: Option<PersonalRankDisplay>,
    source: Option<RemoteProof>,
    explicitly_selected: bool,
}
impl PreparedPersonalRank {
    pub fn display(&self) -> Option<&PersonalRankDisplay> {
        self.display.as_ref()
    }
}

impl PanelService {
    pub fn with_public_panels(mut self, http: PluginHttpClient) -> Self {
        self.remote_panels = Some(RemotePanels {
            personal_rank: Some(Arc::new(PersonalRankClient::new(http.clone()))),
            api: Arc::new(PublicPanelClient::new(http)),
        });
        self
    }
    pub fn with_public_panel_api(mut self, api: Arc<dyn PublicPanelApi>) -> Self {
        self.remote_panels = Some(RemotePanels {
            api,
            personal_rank: None,
        });
        self
    }
    fn panel_source_base(&self) -> Result<String> {
        let config = self
            .config
            .as_ref()
            .map(nuono_plugin::PluginConfigHandle::snapshot);
        let base = config
            .as_ref()
            .and_then(|c| c.get("rank_base_url"))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                crate::utils::error_reply::user_error("暂未开启全服排行服务，请联系管理员开启。")
            })?;
        validate_source(base)
    }
    async fn public_panel_token(&self) -> Result<String> {
        self.remote_panels
            .as_ref()
            .context("公开面板查询未初始化")?;
        self.config
            .as_ref()
            .map(nuono_plugin::PluginConfigHandle::snapshot)
            .and_then(|c| {
                c.get("rank_service_token")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(ToOwned::to_owned)
            })
            .context("暂未开启公开 UID 面板查询服务")
    }

    /// Main UID is selected only for an explicit single-player query. Comparison
    /// keeps the caller on the left and the explicit target on the right.
    pub async fn prepare_panel_report(
        self: &Arc<Self>,
        owner: &ResolvedOwner,
        binding: Option<&Binding>,
        character: &str,
        options: PanelReportOptions,
    ) -> Result<PreparedPanelReport> {
        self.ensure_active()?;
        let service = self.clone();
        let owner = owner.clone();
        let binding = binding.cloned();
        let character = character.to_owned();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("panel-report-query",async move {
            let result=tokio::select!{_ = send.closed()=>return,result=tokio::time::timeout(Duration::from_secs(90),service.run_panel_report(owner,binding,character,options))=>result.unwrap_or_else(|_|Err(anyhow!("面板模拟查询超时")))};let _=send.send(result);
        }),"鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("面板模拟查询已取消"))?
    }
    async fn run_panel_report(
        &self,
        owner: ResolvedOwner,
        binding: Option<Binding>,
        character: String,
        options: PanelReportOptions,
    ) -> Result<PreparedPanelReport> {
        let PanelReportOptions {
            main_target,
            comparison,
            simulation,
            mut scenario,
        } = options;
        self.ensure_active()?;
        self.ensure_owner_current(&owner).await?;
        ensure!(
            self.repository.default_binding(&owner).await? == binding,
            "默认绑定已变化，请重新查询"
        );
        let mut reads = ReportReadState {
            proof: ReportProof {
                caller: owner.clone(),
                caller_binding: binding.clone(),
                selected_users: Vec::new(),
                reads: Vec::new(),
                remote: None,
                personal_rank_source: None,
            },
            remote: BTreeMap::new(),
            owned: BTreeMap::new(),
        };
        let right_scenario = scenario.clone();
        let simulated = simulation.is_some();
        ensure!(
            main_target.is_none() || comparison.is_none(),
            "比较左侧须为本人默认UID"
        );
        if comparison.is_some() {
            ensure!(
                binding.is_some(),
                "面板比较需要本人默认绑定，请先使用 ww登录"
            );
        }
        let main_user = matches!(main_target.as_ref(), Some(PanelTarget::User(_)));
        let comparison_user = matches!(comparison.as_ref(), Some(PanelTarget::User(_)));
        let theoretical = matches!(main_target.as_ref(), Some(PanelTarget::Theoretical));
        let main_uid = if let Some(target) = main_target.filter(|_| !theoretical) {
            Some(
                self.resolve_report_target(&owner, target, &mut reads.proof)
                    .await?,
            )
        } else {
            None
        };
        let main_read = if main_user {
            reads.proof.selected_users.last().cloned()
        } else {
            None
        };
        let left_uid = if theoretical {
            Some("极限理论模板")
        } else {
            main_uid
                .as_deref()
                .or_else(|| binding.as_ref().map(|b| b.game_uid.as_str()))
        }
        .context("请指定公开UID，或先使用 ww登录建立默认绑定")?;
        let compare_uid = if let Some(target) = comparison {
            Some(
                self.resolve_report_target(&owner, target, &mut reads.proof)
                    .await?,
            )
        } else {
            None
        };
        let comparison_read = if comparison_user {
            reads.proof.selected_users.last().cloned()
        } else {
            None
        };
        if let Some(plan) = &simulation {
            scenario.enemy = plan.enemy(&scenario.enemy)?;
            if let Some(team) = &plan.team {
                scenario.team = team.clone();
            }
        }
        let catalog = self.catalog.get();
        let mut left = if theoretical {
            let ids = self.names.resolve(&character).await?;
            let detail = super::super::theory::character(&catalog, &ids)?;
            let now = chrono::Utc::now();
            ReportSubject {
                uid: left_uid.into(),
                snapshot: CharacterSnapshot {
                    detail,
                    source: crate::database::PanelDataSource::KuroApi,
                    revision: 0,
                    refresh_revision: 0,
                    resource_version: catalog.version().into(),
                    checked_at: now,
                    changed_at: now,
                },
            }
        } else {
            self.report_subject(
                &owner,
                binding.as_ref(),
                main_read.as_ref(),
                left_uid,
                &character,
                &mut reads,
            )
            .await?
        };
        let mut notes = Vec::new();
        if theoretical {
            notes.push("极限理论面板（满配参考模板，非真实玩家数据）".into());
        }
        let right = if let Some(uid) = compare_uid {
            Some(
                self.report_subject(
                    &owner,
                    binding.as_ref(),
                    comparison_read.as_ref(),
                    &uid,
                    &character,
                    &mut reads,
                )
                .await?,
            )
        } else {
            None
        };
        if let Some(plan) = simulation {
            let mut donors = Vec::new();
            for copy in &plan.copies {
                if theoretical && copy.uid.is_none() {
                    let ids = self.names.resolve(&copy.character).await?;
                    donors.push(super::super::theory::character(&catalog, &ids)?);
                    continue;
                }
                let uid = copy.uid.as_deref().unwrap_or(left_uid);
                donors.push(
                    self.report_subject(
                        &owner,
                        binding.as_ref(),
                        if copy.uid.is_none() {
                            main_read.as_ref()
                        } else {
                            None
                        },
                        uid,
                        &copy.character,
                        &mut reads,
                    )
                    .await?
                    .snapshot
                    .detail,
                );
            }
            let (detail, changes) = plan.apply(&catalog, &left.snapshot.detail, &donors)?;
            left.snapshot.detail = detail;
            notes.extend(changes);
            notes.insert(0, "左侧为本次模拟，保存的面板和排行榜数据保持原样".into());
        } else if right.is_some() {
            notes.push("左侧为本人面板，右侧为明确指定 UID 的面板".into());
        }
        if reads.proof.remote.is_some() {
            notes.push("外部 UID 来自公开面板服务，时间表示本次获取时间".into());
        }
        ensure!(
            notes.len() <= 32 && notes.iter().all(|n| n.len() <= 1024),
            "模拟说明超过预算"
        );
        self.ensure_report_current(&reads.proof).await?;
        Ok(PreparedPanelReport {
            left,
            right,
            scenario,
            right_scenario,
            notes,
            simulated,
            personal_rank: None,
            proof: reads.proof,
        })
    }
    pub async fn parse_simulation_request(&self, text: &str) -> Result<SimulationRequest> {
        self.ensure_active()?;
        ensure!(
            text.len() <= 2048 && !text.contains('\0'),
            "替换参数过长或无效"
        );
        let mut ordinary = String::new();
        let mut team = None;
        for part in text.split('换').map(str::trim).filter(|p| !p.is_empty()) {
            if let Some(body) = part.strip_prefix("队友") {
                ensure!(team.is_none(), "队友替换不能重复指定");
                let parsed_team = if let Some(runtime) = self.catalog.runtime_data() {
                    let snap = runtime.snapshot();
                    super::super::team_change::parse_with_archive(
                        &snap.catalog,
                        &snap.team_config,
                        &self.names,
                        body.trim(),
                    )
                    .await?
                } else {
                    let catalog = self.catalog.get();
                    super::super::team_change::parse(&catalog, &self.names, body.trim()).await?
                };
                team = Some(parsed_team);
            } else {
                ordinary.push('换');
                ordinary.push_str(part);
            }
        }
        let mut plan = if ordinary.is_empty() {
            ensure!(team.is_some(), "没有明确的替换操作");
            SimulationRequest::default()
        } else {
            SimulationRequest::parse(&ordinary)
                .map_err(|error| crate::utils::error_reply::user_error(error.to_string()))?
        };
        plan.team = team;
        self.ensure_active()?;
        Ok(plan)
    }
    pub async fn optional_default_binding(&self, owner: &ResolvedOwner) -> Result<Option<Binding>> {
        if let Some(binding) = self.repository.default_binding(owner).await? {
            return Ok(Some(binding));
        }
        if self
            .source
            .sync_unlinked_accounts(owner)
            .await
            .unwrap_or(0)
            > 0
        {
            return self.repository.default_binding(owner).await;
        }
        Ok(None)
    }
    async fn resolve_report_target(
        &self,
        caller: &ResolvedOwner,
        target: PanelTarget,
        proof: &mut ReportProof,
    ) -> Result<String> {
        match target {
            PanelTarget::Uid(uid) => {
                validate_uid(&uid)?;
                Ok(uid)
            }
            PanelTarget::Theoretical => anyhow::bail!("理论模板不能当作真实玩家UID比较"),
            PanelTarget::User(native) => {
                ensure!(
                    native.route() == caller.native().route(),
                    "查询目标必须来自当前机器人实例"
                );
                let selected = self
                    .repository
                    .owner_for_native(&native)
                    .await?
                    .context("被提及用户尚未建立当前平台的原生绑定，请对方先使用 ww登录")?;
                ensure!(selected.native() == &native, "被提及用户身份与登记不一致");
                if selected.storage_key() != caller.storage_key() {
                    ensure!(
                        self.repository.peer_lookup_preference(&selected).await? != Some(false),
                        "对方已开启防被查（ww禁止被查），无法通过 @ 查看对方角色面板"
                    );
                }
                let selected_binding = self
                    .repository
                    .default_binding(&selected)
                    .await?
                    .context("被提及用户没有默认鸣潮UID")?;
                validate_uid(&selected_binding.game_uid)?;
                let uid = selected_binding.game_uid.clone();
                proof.selected_users.push((selected, selected_binding));
                Ok(uid)
            }
        }
    }
    async fn report_subject(
        &self,
        owner: &ResolvedOwner,
        default: Option<&Binding>,
        selected: Option<&(ResolvedOwner, Binding)>,
        uid: &str,
        character: &str,
        reads: &mut ReportReadState,
    ) -> Result<ReportSubject> {
        let ReportReadState {
            proof,
            remote,
            owned,
        } = reads;
        validate_uid(uid)?;
        let ids = self.names.resolve(character).await?;
        let read_owner = selected.map_or(owner, |(owner, _)| owner);
        let read_default = selected.map(|(_, binding)| binding).or(default);
        if let Some(binding) = self.repository.binding_for_owner(read_owner, uid).await? {
            let read_key = read_owner.key()?;
            let current = ids
                .iter()
                .filter_map(|id| owned.get(&(read_key, uid.into(), binding.server_id.clone(), *id)))
                .collect::<Vec<_>>();
            ensure!(current.len() <= 1, "角色名称对应多个面板，请使用更明确的角色名");
            let snapshot = if let Some(existing) = current.first() {
                (*existing).clone()
            } else {
                self.character_by_ids(read_owner, &binding, character, &ids)
                    .await?
            };
            let key = (
                read_key,
                uid.into(),
                binding.server_id.clone(),
                snapshot.detail.role.role_id,
            );
            if owned.insert(key, snapshot.clone()).is_none() {
                proof.reads.push(OwnedProof {
                    owner: read_owner.clone(),
                    binding: binding.clone(),
                    snapshot: snapshot.clone(),
                    default: read_default == Some(&binding),
                });
            }
            return Ok(ReportSubject {
                uid: uid.into(),
                snapshot,
            });
        }
        let base = self.panel_source_base()?;
        let token = self.public_panel_token().await?;
        let expected = RemoteProof {
            base: base.clone(),
            token_digest: format!("{:x}", Sha256::digest(token.as_bytes())),
        };
        if let Some(previous) = &proof.remote {
            ensure!(
                previous.base == expected.base && previous.token_digest == expected.token_digest,
                "公开面板来源或授权已变化"
            );
        } else {
            proof.remote = Some(expected);
        }
        if !remote.contains_key(uid) {
            let data = self
                .remote_panels
                .as_ref()
                .context("公开面板查询未初始化")?
                .api
                .read(&base, uid, &token)
                .await?;
            ensure!(data.uid == uid, "公开面板UID不一致");
            remote.insert(uid.into(), data);
        }
        drop(token);
        let data = &remote[uid];
        let selected = data
            .details
            .iter()
            .filter(|d| ids.contains(&d.role.role_id))
            .collect::<Vec<_>>();
        ensure!(
            selected.len() == 1,
            "公开展示中未找到该角色或角色名存在歧义，请使用更明确的角色名"
        );
        let catalog = self.catalog.get();
        let now = chrono::Utc::now();
        Ok(ReportSubject {
            uid: uid.into(),
            snapshot: CharacterSnapshot {
                detail: selected[0].clone(),
                source: crate::database::PanelDataSource::KuroApi,
                revision: 0,
                refresh_revision: 0,
                resource_version: catalog.version().into(),
                checked_at: now,
                changed_at: now,
            },
        })
    }
    async fn ensure_report_current(&self, proof: &ReportProof) -> Result<()> {
        self.ensure_active()?;
        self.ensure_owner_current(&proof.caller).await?;
        ensure!(
            self.repository.default_binding(&proof.caller).await? == proof.caller_binding,
            "默认 UID 或账号关联已变化，请重新查询"
        );
        for (selected, binding) in &proof.selected_users {
            self.repository.ensure_owner_current(selected).await?;
            ensure!(
                self.repository.default_binding(selected).await?.as_ref() == Some(binding),
                "被提及用户的默认UID或归属已变化，请重新查询"
            );
        }
        for read in &proof.reads {
            if read.default {
                self.repository
                    .ensure_cached_character_current(&read.owner, &read.binding, &read.snapshot)
                    .await?;
            } else {
                self.repository
                    .ensure_cached_character_for_binding_current(
                        &read.owner,
                        &read.binding,
                        &read.snapshot,
                    )
                    .await?;
            }
        }
        for remote in proof.remote.iter().chain(proof.personal_rank_source.iter()) {
            let token = self.public_panel_token().await?;
            ensure!(
                self.panel_source_base()? == remote.base
                    && format!("{:x}", Sha256::digest(token.as_bytes())) == remote.token_digest,
                "公开面板来源或授权已变化，请重新查询"
            );
        }
        self.ensure_active()?;
        Ok(())
    }
    pub async fn deliver_panel_report(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        report: PreparedPanelReport,
        configuration: Arc<crate::scoring_config::ScoringConfigSnapshot>,
        pages: Vec<Vec<u8>>,
    ) -> Result<()> {
        ensure!(
            (1..=16).contains(&pages.len())
                && pages.iter().map(Vec::len).sum::<usize>() <= 32 * 1024 * 1024,
            "面板模拟报告超过图片预算"
        );
        target.validate_for_owner(&report.proof.caller)?;
        let service = self.clone();
        let total = pages.len();
        let sent = Arc::new(AtomicUsize::new(0));
        let confirmed = sent.clone();
        let destination = target.clone();
        let sender = bot.clone();
        let result = managed_delivery(
            &self.tasks,
            "panel-report-delivery",
            async move {
                for png in pages {
                    let image = ImageSource::bytes(png).into_native_segment().await?;
                    service.ensure_report_current(&report.proof).await?;
                    if let Some(scoring) = &service.scoring_config {
                        scoring.ensure_current(&configuration).await?;
                    }
                    service.ensure_active()?;
                    sender
                        .send_native_routed_notify(
                            &destination.route,
                            &destination.target,
                            vec![image],
                        )
                        .await?;
                    confirmed.fetch_add(1, Ordering::Release);
                }
                Ok(())
            },
            None,
        )
        .await;
        let count = sent.load(Ordering::Acquire);
        if result.is_err() && count > 0 && !self.tasks.is_closed() {
            let _ = managed_delivery(
                &self.tasks,
                "panel-report-partial-notice",
                async move {
                    bot.send_native_routed_notify(
                        &target.route,
                        &target.target,
                        format!(
                            "面板报告已确认发送 {count}/{total} 页，后续页未确认完成，请重新查询。"
                        ),
                    )
                    .await?;
                    Ok(())
                },
                None,
            )
            .await;
        }
        result
    }
}

impl PanelService {
    pub fn with_personal_rank_api(mut self, api: Arc<dyn PersonalRankApi>) -> Result<Self> {
        self.remote_panels
            .as_mut()
            .context("个人排名查询需要先初始化公开面板来源")?
            .personal_rank = Some(api);
        Ok(self)
    }

    /// An optional rank request must never make a valid saved character panel
    /// unavailable. Ownership/snapshot failures still stop delivery as usual.
    pub async fn prepare_personal_rank(
        self: &Arc<Self>,
        owner: &ResolvedOwner,
        binding: &Binding,
        snapshot: &CharacterSnapshot,
    ) -> Result<PreparedPersonalRank> {
        self.prepare_personal_rank_for_binding(owner, binding, snapshot, false)
            .await
    }

    /// A unified query may explicitly select any of this owner's bindings.
    /// Switching the default afterwards does not change that selection; owner,
    /// exact binding and saved-snapshot proofs are still checked before delivery.
    pub async fn prepare_selected_personal_rank(
        self: &Arc<Self>,
        owner: &ResolvedOwner,
        binding: &Binding,
        snapshot: &CharacterSnapshot,
    ) -> Result<PreparedPersonalRank> {
        self.prepare_personal_rank_for_binding(owner, binding, snapshot, true)
            .await
    }

    async fn ensure_personal_rank_read_current(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        snapshot: &CharacterSnapshot,
        explicitly_selected: bool,
    ) -> Result<()> {
        if explicitly_selected {
            self.ensure_active()?;
            self.repository
                .ensure_cached_character_for_binding_current(owner, binding, snapshot)
                .await?;
            self.ensure_active()?;
            Ok(())
        } else {
            self.ensure_character_read_current(owner, binding, snapshot)
                .await
        }
    }

    async fn prepare_personal_rank_for_binding(
        self: &Arc<Self>,
        owner: &ResolvedOwner,
        binding: &Binding,
        snapshot: &CharacterSnapshot,
        explicitly_selected: bool,
    ) -> Result<PreparedPersonalRank> {
        self.ensure_active()?;
        let service = self.clone();
        let owner = owner.clone();
        let binding = binding.clone();
        let snapshot = snapshot.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(
            self.tasks.try_spawn("personal-panel-rank", async move {
                let work = async {
                    service
                        .ensure_personal_rank_read_current(
                            &owner,
                            &binding,
                            &snapshot,
                            explicitly_selected,
                        )
                        .await?;
                    let (display, source) = service
                        .optional_personal_rank(&binding.game_uid, &snapshot)
                        .await;
                    service
                        .ensure_personal_rank_read_current(
                            &owner,
                            &binding,
                            &snapshot,
                            explicitly_selected,
                        )
                        .await?;
                    Ok(PreparedPersonalRank {
                        owner,
                        binding,
                        snapshot,
                        display,
                        source,
                        explicitly_selected,
                    })
                };
                let result = tokio::select! {
                    _ = send.closed() => return,
                    result = tokio::time::timeout(Duration::from_secs(30), work) =>
                        result.unwrap_or_else(|_| Err(anyhow!("角色面板排名准备超时"))),
                };
                let _ = send.send(result);
            }),
            "鸣潮插件已停用"
        );
        receive
            .await
            .map_err(|_| anyhow!("角色面板排名查询已取消"))?
    }

    /// The ordinary single-player report may display submitted-record ranks.
    /// Comparisons, theoretical panels, replacement simulations and custom teams
    /// never request or inherit a player's ranking.
    pub async fn enrich_panel_report_rank(
        self: &Arc<Self>,
        report: &mut PreparedPanelReport,
        kind: PanelReportKind,
    ) -> Result<()> {
        report.personal_rank = None;
        report.proof.personal_rank_source = None;
        if !matches!(kind, PanelReportKind::Panel)
            || report.simulated
            || report.right.is_some()
            || !matches!(
                &report.scenario.team,
                super::super::damage::TeamSelection::EntryDefault
            )
            || validate_uid(&report.left.uid).is_err()
        {
            return Ok(());
        }
        self.ensure_active()?;
        let service = self.clone();
        let expected = report.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(
            self.tasks.try_spawn("personal-report-rank", async move {
                let work = async {
                    service.ensure_report_current(&expected.proof).await?;
                    let result = service
                        .optional_personal_rank(&expected.left.uid, &expected.left.snapshot)
                        .await;
                    service.ensure_report_current(&expected.proof).await?;
                    Ok(result)
                };
                let result = tokio::select! {
                    _ = send.closed() => return,
                    result = tokio::time::timeout(Duration::from_secs(30), work) =>
                        result.unwrap_or_else(|_| Err(anyhow!("角色面板排名准备超时"))),
                };
                let _ = send.send(result);
            }),
            "鸣潮插件已停用"
        );
        let (display, source) = receive
            .await
            .map_err(|_| anyhow!("角色面板排名查询已取消"))??;
        report.personal_rank = display;
        report.proof.personal_rank_source = source;
        self.ensure_report_current(&report.proof).await
    }

    async fn optional_personal_rank(
        &self,
        uid: &str,
        snapshot: &CharacterSnapshot,
    ) -> (Option<PersonalRankDisplay>, Option<RemoteProof>) {
        let result = tokio::time::timeout(Duration::from_secs(14), async {
            let remote = self
                .remote_panels
                .as_ref()
                .context("个人排名查询未初始化")?;
            let api = remote
                .personal_rank
                .as_ref()
                .context("个人排名查询未初始化")?;
            let base = self.panel_source_base()?;
            let token = self.public_panel_token().await?;
            let request = PersonalRankRequest {
                char_id: snapshot.detail.role.role_id,
                waves_id: uid.into(),
            };
            validate_uid(uid)?;
            let source = RemoteProof {
                base: base.clone(),
                token_digest: format!("{:x}", Sha256::digest(token.as_bytes())),
            };
            let records = api.read(&base, &request, &token).await?;
            drop(token);
            ensure!(
                records.uid == uid && records.character_id == request.char_id,
                "个人排名返回 UID 或角色不一致"
            );
            let rank = |row: Option<
                &crate::integrations::public_content::character_rank::RemoteCharacterRankRow,
            >|
             -> Result<Option<u64>> {
                let Some(row) = row else {
                    return Ok(None);
                };
                validate_personal_rank_row(row, &request)?;
                let detail = &snapshot.detail;
                let weapon = &detail.weapon_data;
                if !row.level.is_none_or(|v| v == detail.level)
                    || !row.chain.is_none_or(|v| v as usize == detail.chain_count())
                    || !row.weapon_id.is_none_or(|v| v == weapon.weapon.weapon_id)
                    || !row.weapon_level.is_none_or(|v| v == weapon.level)
                    || !row
                        .weapon_reson_level
                        .is_none_or(|v| weapon.reson_level.is_none_or(|actual| v == actual))
                {
                    return Ok(None);
                }
                Ok(row.rank.filter(|rank| *rank > 0).map(|rank| rank as u64))
            };
            let display = PersonalRankDisplay {
                score: rank(records.score.as_ref())?,
                damage: rank(records.damage.as_ref())?,
            };
            if display.is_empty() {
                return Ok((None, None));
            }
            self.ensure_personal_rank_source(&source).await?;
            Ok::<_, anyhow::Error>((Some(display), Some(source)))
        })
        .await;
        match result {
            Ok(Ok(rank)) => rank,
            _ => {
                // Do not copy upstream errors or credential-bearing URLs into the
                // card, nor substitute zero for an absent rank.
                tracing::debug!(
                    character_id = snapshot.detail.role.role_id,
                    "个人排名不可用，继续展示角色面板"
                );
                (None, None)
            }
        }
    }

    async fn ensure_personal_rank_source(&self, source: &RemoteProof) -> Result<()> {
        self.ensure_active()?;
        let token = self.public_panel_token().await?;
        ensure!(
            self.panel_source_base()? == source.base
                && format!("{:x}", Sha256::digest(token.as_bytes())) == source.token_digest,
            "个人排名来源或授权已变化，请重新查询"
        );
        Ok(())
    }

    pub async fn deliver_ranked_panel_with_notice(
        &self,
        bot: Bot,
        target: NativeNotificationTarget,
        prepared: PreparedPersonalRank,
        configuration: Arc<crate::scoring_config::ScoringConfigSnapshot>,
        bytes: Vec<u8>,
        notice: Option<String>,
    ) -> Result<()> {
        self.deliver_ranked_panel_pages_with_notice(
            bot,
            target,
            prepared,
            configuration,
            vec![bytes],
            notice,
        )
        .await
    }

    pub async fn deliver_ranked_panel_pages_with_notice(
        &self,
        bot: Bot,
        target: NativeNotificationTarget,
        prepared: PreparedPersonalRank,
        configuration: Arc<crate::scoring_config::ScoringConfigSnapshot>,
        pages: Vec<Vec<u8>>,
        notice: Option<String>,
    ) -> Result<()> {
        ensure!(
            (1..=16).contains(&pages.len())
                && pages.iter().all(|page| !page.is_empty())
                && pages
                    .iter()
                    .try_fold(0usize, |sum, page| sum.checked_add(page.len()))
                    .is_some_and(|sum| sum <= 32 * 1024 * 1024),
            "角色面板图片超过预算"
        );
        ensure!(
            notice
                .as_ref()
                .is_none_or(|text| text.len() <= 1024 && !text.contains('\0')),
            "面板刷新提示无效"
        );
        target.validate_for_owner(&prepared.owner)?;
        let service = self.clone();
        let total = pages.len();
        let sent = Arc::new(AtomicUsize::new(0));
        let confirmed = sent.clone();
        let sender = bot.clone();
        let destination = target.clone();
        let result = managed_delivery(
            &self.tasks,
            "ranked-panel-delivery",
            async move {
                for (index, page) in pages.into_iter().enumerate() {
                    let image = ImageSource::bytes(page).into_native_segment().await?;
                    service
                        .ensure_personal_rank_read_current(
                            &prepared.owner,
                            &prepared.binding,
                            &prepared.snapshot,
                            prepared.explicitly_selected,
                        )
                        .await?;
                    if let Some(source) = &prepared.source {
                        service.ensure_personal_rank_source(source).await?;
                    }
                    if let Some(scoring) = &service.scoring_config {
                        scoring.ensure_current(&configuration).await?;
                    }
                    service.ensure_active()?;
                    let mut segments = vec![image];
                    if total > 1 {
                        segments.push(MessageSegment::text(format!(
                            "角色面板 {}/{total}",
                            index + 1
                        )));
                    }
                    if index + 1 == total
                        && let Some(notice) = &notice
                    {
                        segments.push(MessageSegment::text(notice.clone()));
                    }
                    sender
                        .send_native_routed_notify(
                            &destination.route,
                            &destination.target,
                            segments,
                        )
                        .await?;
                    confirmed.fetch_add(1, Ordering::Release);
                }
                Ok(())
            },
            None,
        )
        .await;
        let count = sent.load(Ordering::Acquire);
        if result.is_err() && count > 0 && !self.tasks.is_closed() {
            let _ = managed_delivery(
                &self.tasks,
                "ranked-panel-partial-notice",
                async move {
                    bot.send_native_routed_notify(
                        &target.route,
                        &target.target,
                        format!(
                            "角色面板已确认发送 {count}/{total} 页，后续页未确认完成，请重新查询。"
                        ),
                    )
                    .await?;
                    Ok(())
                },
                None,
            )
            .await;
        }
        result
    }
}
