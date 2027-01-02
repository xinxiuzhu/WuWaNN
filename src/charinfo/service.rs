mod report;
use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::{Bot, ImageSource, PluginTaskScope, domain::MessageSegment};
pub use report::{
    PanelReportKind, PanelReportOptions, PanelTarget, PreparedPanelReport, PreparedPersonalRank,
    ReportSubject,
};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{sync::oneshot, task::JoinSet};

use super::model::{CharacterDetail, CharacterRoster, CharacterSummary};
use super::refresh::{RefreshGate, RefreshPolicy};
pub use crate::database::PanelIdentity;
use crate::{
    catalog::Catalog,
    database::{Binding, CharacterSnapshot, RosterPage, SaveSnapshotOutcome, WwRepository},
    identity::{NativeOwner, ResolvedOwner},
    native_delivery::{NativeNotificationTarget, managed_delivery},
};

#[async_trait]
pub trait PanelApi: Send + Sync {
    fn identity(&self) -> &PanelIdentity;
    /// 拉取面板前触发上游战绩数据同步（默认无操作，仅国服库街区实现）。
    async fn refresh_data(&self) -> Result<()> {
        Ok(())
    }
    async fn roster(&self) -> Result<CharacterRoster>;
    async fn character(&self, id: u32) -> Result<CharacterDetail>;
    /// 可选读取角色基础资料中的联觉等级与世界等级，供面板与总览顶栏展示。
    async fn base_levels(&self) -> Result<Option<(Option<u32>, Option<u32>)>> {
        Ok(None)
    }
}

#[async_trait]
pub trait PanelSource: Send + Sync {
    async fn open(&self, owner: &ResolvedOwner, uid: &str) -> Result<Arc<dyn PanelApi>>;

    /// 当本地暂无已绑定 UID 时，按需从底层库洛账号服务增量同步已登录角色。
    async fn sync_unlinked_accounts(&self, _owner: &ResolvedOwner) -> Result<usize> {
        Ok(0)
    }
}

#[derive(Debug)]
pub struct RefreshFailure {
    pub character_id: u32,
    pub name: String,
    pub message: String,
}

#[derive(Debug, Default)]
pub struct RefreshReport {
    pub game_uid: String,
    pub updated: Vec<u32>,
    pub unchanged: Vec<u32>,
    pub failed: Vec<RefreshFailure>,
    pub superseded: bool,
}

impl RefreshReport {
    pub fn summary(&self) -> String {
        let mut text = format!(
            "UID {}：更新 {} 个角色，{} 个角色数据未变化",
            self.game_uid,
            self.updated.len(),
            self.unchanged.len()
        );
        if !self.failed.is_empty() {
            text.push_str(&format!(
                "\n{} 个角色刷新失败，已有面板保留：",
                self.failed.len()
            ));
            text.push_str(
                &self
                    .failed
                    .iter()
                    .take(12)
                    .map(|f| f.name.as_str())
                    .collect::<Vec<_>>()
                    .join("、"),
            );
        }
        if self.superseded {
            text.push_str("\n账号关联或刷新任务已更新，本次剩余结果已取消");
        }
        text
    }
}

pub type PanelServiceHandle = Arc<Mutex<Option<Arc<PanelService>>>>;

pub struct CharacterView {
    pub snapshot: CharacterSnapshot,
    /// 本次查询是否刚刚从库街区实时刷新成功（用于在面板图顶部展示“已实时刷新”状态徽章）。
    pub freshly_refreshed: bool,
}

/// The exact owned read and scoring configuration used to draw a scored panel.
pub struct ScoredPanelContext {
    pub owner: ResolvedOwner,
    pub binding: Binding,
    pub snapshot: CharacterSnapshot,
    pub configuration: Arc<crate::scoring_config::ScoringConfigSnapshot>,
}

pub(crate) struct PreparedRosterOverview {
    pub(crate) pages: Vec<RosterPage>,
    pub(crate) auth_status: super::refresh_card::RefreshAuthStatus,
    pub(crate) is_overseas: bool,
    owner: ResolvedOwner,
    binding: Binding,
    roster: crate::database::echoes::EchoRosterProof,
    proofs: Vec<crate::database::echoes::EchoRoleProof>,
}

#[derive(Clone)]
pub struct PanelService {
    repository: WwRepository,
    source: Arc<dyn PanelSource>,
    catalog: crate::utils::hot_data::CatalogHandle,
    names: Arc<crate::character_aliases::CharacterNameResolver>,
    tasks: Arc<PluginTaskScope>,
    config: Option<nuono_plugin::config::PluginConfigHandle>,
    refresh_gate: RefreshGate,
    remote_panels: Option<report::RemotePanels>,
    scoring_config: Option<Arc<crate::scoring_config::ScoringConfigService>>,
    pcap: Option<Arc<crate::pcap::PcapService>>,
    assets: Option<nuono_plugin::PluginAssets>,
}

impl PanelService {
    pub(crate) fn lookup_catalog(&self) -> Arc<Catalog> {
        self.catalog.get()
    }

    pub(crate) fn lookup_tasks(&self) -> Arc<PluginTaskScope> {
        self.tasks.clone()
    }

    pub(crate) fn panel_lookup(&self) -> super::lookup::PanelLookup {
        super::lookup::PanelLookup::new(self.repository.clone())
    }

    pub fn new(
        repository: WwRepository,
        source: Arc<dyn PanelSource>,
        catalog: impl Into<crate::utils::hot_data::CatalogHandle>,
        tasks: Arc<PluginTaskScope>,
    ) -> Self {
        let catalog = catalog.into();
        let names = Arc::new(
            crate::character_aliases::CharacterNameResolver::new(
                repository.clone(),
                catalog.clone(),
            )
            .with_task_scope(tasks.clone()),
        );
        Self {
            repository,
            source,
            catalog,
            names,
            tasks,
            config: None,
            refresh_gate: RefreshGate::default(),
            remote_panels: None,
            scoring_config: None,
            pcap: None,
            assets: None,
        }
    }

    pub fn with_pcap(mut self, pcap: Arc<crate::pcap::PcapService>) -> Self {
        self.pcap = Some(pcap);
        self
    }

    /// 绑定受管素材目录，用于角色刷新时顺带后台采集库街区官方返回的新版本图标。
    pub fn with_assets(mut self, assets: nuono_plugin::PluginAssets) -> Self {
        self.assets = Some(assets);
        self
    }

    pub(crate) async fn create_pcap_upload_url(
        &self,
        owner: &ResolvedOwner,
        requested_server: Option<&str>,
    ) -> Result<String> {
        let pcap = self.pcap.as_ref().ok_or_else(|| {
            crate::utils::error_reply::user_error(
                "国际服抓包上传服务尚未启用，可使用 ww分析 附图导入配装。",
            )
        })?;
        Ok(pcap.create_upload_url(owner, requested_server).await?.url)
    }

    /// 国际服 `ww刷新面板`：从最新保存的 PCAP 基准快照一键复原全部或指定角色；
    /// 若该国际服 UID 尚未上传过 `.pcap`，返回 `Ok(None)` 交由上层引导上传。
    pub(crate) async fn restore_overseas_from_pcap(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        query: Option<&str>,
    ) -> Result<Option<RefreshReport>> {
        let Some(pcap) = self.pcap.as_ref() else {
            return Ok(None);
        };
        let Some(server_id) = binding.server_id.as_deref() else {
            return Ok(None);
        };
        let ids = match query {
            Some(q) => Some(self.names.resolve(q).await?),
            None => None,
        };
        pcap.restore_from_baseline(owner, &binding.game_uid, server_id, ids.as_deref())
            .await
    }

    pub fn with_config(mut self, config: nuono_plugin::config::PluginConfigHandle) -> Self {
        self.config = Some(config);
        self
    }

    pub(crate) async fn resolve_character_name(&self, query: &str) -> Result<Vec<u32>> {
        self.ensure_active()?;
        self.names.resolve(query).await
    }

    pub fn with_scoring_configuration(
        mut self,
        configuration: Arc<crate::scoring_config::ScoringConfigService>,
    ) -> Self {
        self.scoring_config = Some(configuration);
        self
    }

    pub async fn scoring_configuration(
        &self,
    ) -> Result<Arc<crate::scoring_config::ScoringConfigSnapshot>> {
        match &self.scoring_config {
            Some(service) => service.snapshot().await,
            None => Ok(Arc::new(
                crate::scoring_config::ScoringConfigSnapshot::default(),
            )),
        }
    }

    pub async fn deliver_scored_panel(
        &self,
        bot: Bot,
        target: NativeNotificationTarget,
        context: ScoredPanelContext,
        bytes: Vec<u8>,
    ) -> Result<()> {
        self.deliver_scored_panel_with_notice(bot, target, context, bytes, None)
            .await
    }

    pub async fn deliver_scored_panel_with_notice(
        &self,
        bot: Bot,
        target: NativeNotificationTarget,
        context: ScoredPanelContext,
        bytes: Vec<u8>,
        notice: Option<String>,
    ) -> Result<()> {
        ensure!(
            notice
                .as_ref()
                .is_none_or(|text| text.len() <= 1024 && !text.contains('\0')),
            "面板刷新提示无效"
        );
        let ScoredPanelContext {
            owner,
            binding,
            snapshot,
            configuration,
        } = context;
        let service = self.clone();
        managed_delivery(
            &self.tasks,
            "scored-panel-delivery",
            async move {
                let image = ImageSource::bytes(bytes).into_native_segment().await?;
                target.validate_for_owner(&owner)?;
                service
                    .ensure_character_read_current(&owner, &binding, &snapshot)
                    .await?;
                if let Some(scoring) = &service.scoring_config {
                    scoring.ensure_current(&configuration).await?;
                }
                service.ensure_active()?;
                let mut segments = vec![image];
                if let Some(notice) = notice {
                    segments.push(MessageSegment::text(notice));
                }
                bot.send_native_routed_notify(&target.route, &target.target, segments)
                    .await?;
                Ok(())
            },
            None,
        )
        .await
    }

    pub fn with_name_resolver(
        mut self,
        names: Arc<crate::character_aliases::CharacterNameResolver>,
    ) -> Self {
        self.names = names;
        self
    }

    pub async fn owner_for_event(&self, event: &nuono_plugin::Event<'_>) -> Result<ResolvedOwner> {
        self.repository
            .resolve_owner(&NativeOwner::from_event(event)?)
            .await
    }

    /// 在群聊中查询或刷新面板时静默将触发者的已绑定 UID 纳入本群排行（尊重主动退群记录）。
    pub async fn auto_enroll_group_for_event(
        &self,
        owner: &ResolvedOwner,
        event: &nuono_plugin::Event<'_>,
    ) {
        if let Ok(target) = NativeNotificationTarget::from_event(event)
            && !target.is_private()
        {
            let _ = self
                .repository
                .auto_enroll_owner_bindings_in_group(owner, &target)
                .await;
        }
    }

    pub async fn ensure_owner_current(&self, owner: &ResolvedOwner) -> Result<()> {
        self.repository.ensure_owner_current(owner).await
    }

    pub fn ensure_active(&self) -> Result<()> {
        ensure!(!self.tasks.is_closed(), "插件已停用，不能发送伤害结果");
        Ok(())
    }

    pub async fn ensure_character_read_current(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        expected: &CharacterSnapshot,
    ) -> Result<()> {
        self.ensure_active()?;
        self.repository
            .ensure_cached_character_current(owner, binding, expected)
            .await?;
        self.ensure_active()?;
        Ok(())
    }

    /// 解析当前绑定账号的登录与数据来源状态，用于在刷新总览卡片顶部区分展示。
    pub(crate) async fn resolve_auth_status(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
    ) -> Result<super::refresh_card::RefreshAuthStatus> {
        if let Some(server_id) = binding.server_id.as_deref()
            && crate::integrations::kuro::is_overseas_server_id(server_id)
        {
            return Ok(super::refresh_card::RefreshAuthStatus::OverseasPcap {
                server_label: crate::integrations::kuro::overseas_server_label(server_id)
                    .to_owned(),
            });
        }
        let verified = self
            .repository
            .bound_account_on_server(owner, &binding.game_uid, binding.server_id.as_deref())
            .await?
            .is_some_and(|account| account.verified);
        if verified {
            Ok(super::refresh_card::RefreshAuthStatus::KuroLoggedIn)
        } else {
            Ok(super::refresh_card::RefreshAuthStatus::GuestOrUnlogged)
        }
    }

    pub(crate) async fn prepare_roster_overview(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
    ) -> Result<PreparedRosterOverview> {
        let service = self.clone();
        let owner = owner.clone();
        let binding = binding.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("refreshed-roster-read", async move {
            let operation = async {
                service.ensure_active()?;
                let auth_status = service.resolve_auth_status(&owner, &binding).await?;
                let is_overseas = matches!(
                    auth_status,
                    super::refresh_card::RefreshAuthStatus::OverseasPcap { .. }
                );
                let roster = service.repository.echo_roster_proof(&owner,&binding).await?;
                ensure!(roster.role_ids.len() <= 1000, "刷新总览角色数超过预算");
                let proofs = service.repository.echo_snapshot_proofs(&owner,&binding,&roster.role_ids).await?;
                let first = service.repository.cached_roster_page(&owner,&binding,1,8).await?;
                let count = first.total.div_ceil(8).max(1);
                ensure!(count <= 125, "刷新总览页数超过预算");
                let mut pages = vec![first];
                for page in 2..=count { pages.push(service.repository.cached_roster_page(&owner,&binding,page,8).await?); }
                let input = PreparedRosterOverview { pages,auth_status,is_overseas,owner,binding,roster,proofs };
                let input = service.tasks.render("refreshed-roster-budget", move || {
                    let mut bytes = 0usize;
                    for entry in input.pages.iter().flat_map(|page| &page.entries) {
                        bytes = bytes.saturating_add(serde_json::to_vec(&entry.summary)?.len());
                        if let Some(snapshot) = &entry.snapshot { bytes = bytes.saturating_add(serde_json::to_vec(&snapshot.detail)?.len()); }
                        ensure!(bytes <= 64 * 1024 * 1024, "刷新总览缓存超过预算");
                    }
                    Ok(input)
                }).await?;
                service.ensure_roster_overview_current(&input).await?;
                Ok(input)
            };
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(60), operation) =>
                    result.unwrap_or_else(|_| Err(anyhow!("刷新总览读取超时，请使用面板列表按页查看"))),
            };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("刷新总览读取已取消"))?
    }

    async fn ensure_roster_overview_current(
        &self,
        overview: &PreparedRosterOverview,
    ) -> Result<()> {
        self.ensure_active()?;
        self.repository
            .ensure_echo_read_current(
                &overview.owner,
                &overview.binding,
                &overview.roster,
                &overview.proofs,
                true,
            )
            .await?;
        self.ensure_active()
    }

    /// 补齐面板与总览顶栏展示的联觉等级与世界等级：优先命中本地缓存（6 小时内零上游请求），缺失或过期时按需拉取库街区基础资料并回写缓存。
    pub(crate) async fn enrich_player_levels(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        player: &mut crate::graphics::PanelPlayerProfile,
    ) {
        if player.union_level.is_some() && player.world_level.is_some() {
            return;
        }
        const CACHE_TTL_MS: i64 = 6 * 3600 * 1000;
        let cached = self
            .repository
            .cached_role_level_profile(owner, &binding.game_uid, binding.server_id.as_deref())
            .await;
        let now_ms = chrono::Utc::now().timestamp_millis();
        if let Some(profile) = cached
            && (profile.union_level.is_some() || profile.world_level.is_some())
            && now_ms.saturating_sub(profile.updated_at_ms) < CACHE_TTL_MS
        {
            player.union_level = player.union_level.or(profile.union_level);
            player.world_level = player.world_level.or(profile.world_level);
            return;
        }

        let is_overseas = binding
            .server_id
            .as_deref()
            .is_some_and(crate::integrations::kuro::is_overseas_server_id);
        if !is_overseas {
            let fetched = tokio::time::timeout(Duration::from_secs(5), async {
                let api = self.source.open(owner, &binding.game_uid).await?;
                api.base_levels().await
            })
            .await;
            if let Ok(Ok(Some((union_level, world_level)))) = fetched
                && (union_level.is_some() || world_level.is_some())
            {
                self.repository
                    .save_role_level_profile(
                        owner,
                        &binding.game_uid,
                        binding.server_id.as_deref(),
                        union_level,
                        world_level,
                    )
                    .await;
                player.union_level = player.union_level.or(union_level);
                player.world_level = player.world_level.or(world_level);
                return;
            }
        }

        // 上游暂时不可达时回退已保存的历史等级，不阻塞正常出图。
        if let Some(profile) = cached {
            player.union_level = player.union_level.or(profile.union_level);
            player.world_level = player.world_level.or(profile.world_level);
        }
    }

    /// 按 UID 查找绑定并补齐顶栏展示用的联觉等级与世界等级（供面板列表页调用）。
    pub(crate) async fn enrich_player_levels_for_uid(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        player: &mut crate::graphics::PanelPlayerProfile,
    ) {
        if let Ok(Some(binding)) = self.repository.binding_for_owner(owner, uid).await {
            self.enrich_player_levels(owner, &binding, player).await;
        }
    }

    /// 渲染 `ww刷新面板` 总览图分页（供指令入口与登录后自动刷新共用，保持 60s 超时与 32MiB 图片预算）。
    pub(crate) async fn render_refresh_overview_pages(
        &self,
        renderer: &crate::graphics::CardRenderer,
        overview: &PreparedRosterOverview,
        report: &RefreshReport,
        mut player: crate::graphics::PanelPlayerProfile,
    ) -> Result<Vec<(Vec<u8>, String)>> {
        self.enrich_player_levels(&overview.owner, &overview.binding, &mut player)
            .await;
        let configuration = self.scoring_configuration().await?;
        let all_entries: Vec<_> = overview
            .pages
            .iter()
            .flat_map(|page| page.entries.iter().cloned())
            .collect();
        let updated_ids: std::collections::BTreeSet<u32> = report.updated.iter().copied().collect();
        let failed_ids: std::collections::BTreeSet<u32> =
            report.failed.iter().map(|f| f.character_id).collect();
        let images = tokio::time::timeout(
            Duration::from_secs(60),
            renderer.refresh_overview(
                report.game_uid.clone(),
                all_entries,
                updated_ids,
                failed_ids,
                overview.auth_status.clone(),
                overview.is_overseas,
                configuration,
                player,
            ),
        )
        .await
        .map_err(|_| anyhow!("刷新概览渲染超时，缓存已保存，请重新查看面板列表"))??;
        let mut bytes = 0usize;
        let mut pages = Vec::with_capacity(images.len());
        for png in images {
            bytes = bytes
                .checked_add(png.len())
                .ok_or_else(|| anyhow!("刷新概览图片预算溢出，缓存已保存"))?;
            ensure!(
                bytes <= 32 * 1024 * 1024,
                "刷新概览超过32MiB完整图片预算，缓存已保存"
            );
            pages.push((png, String::new()));
        }
        Ok(pages)
    }

    pub(crate) async fn deliver_roster_overview(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        overview: PreparedRosterOverview,
        pages: Vec<(Vec<u8>, String)>,
    ) -> Result<()> {
        self.deliver_roster_overview_with_prefix(bot, target, overview, pages, Vec::new())
            .await
    }

    pub(crate) async fn deliver_roster_overview_with_prefix(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        overview: PreparedRosterOverview,
        pages: Vec<(Vec<u8>, String)>,
        prefix_segments: Vec<MessageSegment>,
    ) -> Result<()> {
        let total = pages.len();
        ensure!(
            (1..=25).contains(&total)
                && pages.iter().all(|(bytes, notice)| !bytes.is_empty()
                    && bytes.len() <= 10 * 1024 * 1024
                    && notice.len() <= 4096)
                && pages.iter().map(|(bytes, _)| bytes.len()).sum::<usize>() <= 32 * 1024 * 1024,
            "刷新总览图片超过预算"
        );
        target.validate_for_owner(&overview.owner)?;
        self.ensure_roster_overview_current(&overview).await?;
        let service = self.clone();
        let sender = bot.clone();
        let destination = target.clone();
        let confirmed = Arc::new(AtomicUsize::new(0));
        let delivered = confirmed.clone();
        let notice_owner = overview.owner.clone();
        let result = managed_delivery(
            &self.tasks,
            "refreshed-roster-delivery",
            async move {
                let mut prefix = Some(prefix_segments);
                for (index, (bytes, notice)) in pages.into_iter().enumerate() {
                    let image = ImageSource::bytes(bytes).into_native_segment().await?;
                    destination.validate_for_owner(&overview.owner)?;
                    service.ensure_roster_overview_current(&overview).await?;
                    let mut segments = if index == 0 {
                        prefix.take().unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    segments.push(image);
                    if !notice.is_empty() {
                        segments.push(MessageSegment::text(notice));
                    }
                    sender
                        .send_native_routed_notify(
                            &destination.route,
                            &destination.target,
                            segments,
                        )
                        .await?;
                    delivered.fetch_add(1, Ordering::Release);
                }
                Ok(())
            },
            None,
        )
        .await;
        let sent = confirmed.load(Ordering::Acquire);
        if result.is_err()
            && sent > 0
            && !self.tasks.is_closed()
            && self
                .repository
                .ensure_owner_current(&notice_owner)
                .await
                .is_ok()
        {
            let _ = managed_delivery(
                &self.tasks,
                "refreshed-roster-partial-notice",
                async move {
                    target.validate_for_owner(&notice_owner)?;
                    bot.send_native_routed_notify(
                        &target.route,
                        &target.target,
                        format!(
                            "已发送 {sent}/{total} 页，其余页面发送失败，可用 ww面板 翻页查看。"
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

    /// Required pages remain one cancellable delivery. Every page rechecks
    /// the ownership, binding and exact equipment used for the calculation.
    pub async fn deliver_damage_pages(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        owner: ResolvedOwner,
        binding: Binding,
        snapshot: CharacterSnapshot,
        pages: Vec<Vec<u8>>,
    ) -> Result<()> {
        let total = pages.len();
        ensure!((1..=16).contains(&total), "伤害报告页数无效");
        ensure!(
            pages.iter().map(Vec::len).sum::<usize>() <= 32 * 1024 * 1024,
            "伤害报告图片超过总预算"
        );
        self.ensure_active()?;
        let service = self.clone();
        let confirmed = Arc::new(AtomicUsize::new(0));
        let delivered = confirmed.clone();
        let sender = bot.clone();
        let destination = target.clone();
        let result = managed_delivery(
            &self.tasks,
            "damage-report-delivery",
            async move {
                for png in pages {
                    let image = ImageSource::bytes(png).into_native_segment().await?;
                    service
                        .ensure_character_read_current(&owner, &binding, &snapshot)
                        .await?;
                    sender
                        .send_native_routed_notify(
                            &destination.route,
                            &destination.target,
                            vec![image],
                        )
                        .await?;
                    delivered.fetch_add(1, Ordering::Release);
                }
                Ok(())
            },
            None,
        )
        .await;
        let sent = confirmed.load(Ordering::Acquire);
        if result.is_err() && sent > 0 && !self.tasks.is_closed() {
            tracing::warn!(sent, total, "伤害报告未完成全部页发送");
            let _ = managed_delivery(
                &self.tasks,
                "damage-report-partial-notice",
                async move {
                    bot.send_native_routed_notify(
                        &target.route,
                        &target.target,
                        format!("已发送 {sent}/{total} 页，其余页面发送失败，请稍后重试。"),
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

    pub async fn default_binding(&self, owner: &ResolvedOwner) -> Result<Binding> {
        self.optional_default_binding(owner)
            .await?
            .ok_or_else(|| crate::utils::error_reply::ErrorCode::BindingRequired.error())
    }

    pub async fn refresh(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        query: Option<&str>,
    ) -> Result<RefreshReport> {
        let ids = match query {
            Some(query) => Some(self.names.resolve(query).await?),
            None => None,
        };
        self.refresh_ids(owner, uid, ids, true).await
    }

    /// 供登录后自动全量刷新使用：跳过手动全量冷却，也不占用用户的手动刷新 CD。
    pub async fn refresh_without_cooldown(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        query: Option<&str>,
    ) -> Result<RefreshReport> {
        let ids = match query {
            Some(query) => Some(self.names.resolve(query).await?),
            None => None,
        };
        self.refresh_ids(owner, uid, ids, false).await
    }

    async fn refresh_ids(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        ids: Option<Vec<u32>>,
        enforce_cooldown: bool,
    ) -> Result<RefreshReport> {
        let service = self.clone();
        let owner = owner.to_owned();
        let uid = uid.to_owned();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("character-refresh", async move {
            let result = tokio::select! {
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(180), service.run_refresh(&owner, &uid, ids, enforce_cooldown)) => {
                    result.unwrap_or_else(|_| Err(crate::utils::error_reply::user_error("角色刷新超时，已完成的角色已保存，其余角色保留旧面板")))
                }
            };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("角色刷新已取消"))?
    }

    async fn run_refresh(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        ids: Option<Vec<u32>>,
        enforce_cooldown: bool,
    ) -> Result<RefreshReport> {
        self.repository.ensure_owner_current(owner).await?;
        if let Ok(Some(binding)) = self.repository.binding_for_owner(owner, uid).await
            && binding
                .server_id
                .as_deref()
                .is_some_and(crate::integrations::kuro::is_overseas_server_id)
        {
            return Err(crate::utils::error_reply::user_error(
                "国际服账号请使用 ww上传pcap 导入抓包面板（或私聊直传 .pcap 文件）；导入后可使用 ww刷新全部面板 从最新抓包基准一键复原。",
            ));
        }
        // 仅手动刷新计入并校验冷却；登录后自动全量刷新不占用用户的手动冷却时间。
        let permit = if enforce_cooldown {
            self.config
                .as_ref()
                .map(|config| {
                    self.refresh_gate.acquire(
                        owner,
                        uid,
                        ids.as_deref(),
                        &RefreshPolicy::from_config(config),
                    )
                })
                .transpose()?
        } else {
            None
        };
        let api = self.source.open(owner, uid).await?;
        let refresh = self
            .repository
            .begin_panel_refresh(owner, uid, api.identity().clone())
            .await?;
        self.repository.ensure_owner_current(owner).await?;
        if let Err(error) = api.refresh_data().await {
            if crate::integrations::kuro::is_kuro_unauthorized(&error)
                || crate::integrations::kuro::is_kuro_service_unavailable(&error)
                || error.chain().any(|cause| {
                    cause
                        .downcast_ref::<nuono_plugin::PluginServiceError>()
                        .is_some_and(nuono_plugin::PluginServiceError::is_rate_limited)
                })
            {
                return Err(error);
            }
            tracing::debug!(uid, %error, "库街区前置战绩同步未确认，继续尝试读取角色面板");
        }
        let roster = api.roster().await?;
        roster.validate()?;
        crate::utils::error_reply::user_ensure!(
            !roster.role_list.is_empty(),
            "库街区返回空角色列表，保留已有面板"
        );
        if let Some(assets) = &self.assets {
            crate::resource::cache::harvest_roster_assets(
                assets.clone(),
                self.tasks.clone(),
                &roster,
            );
        }
        let mut selected: VecDeque<_> = roster
            .role_list
            .iter()
            .filter(|s| ids.as_ref().is_none_or(|ids| ids.contains(&s.role_id)))
            .cloned()
            .collect();
        crate::utils::error_reply::user_ensure!(
            !selected.is_empty(),
            "当前 UID 未拥有所选角色，已有面板保留"
        );
        let mut report = RefreshReport {
            game_uid: uid.into(),
            ..Default::default()
        };
        if !self.repository.save_panel_roster(&refresh, &roster).await? {
            report.superseded = true;
            return Ok(report);
        }
        let mut requests = JoinSet::new();
        loop {
            while requests.len() < 4 {
                let Some(summary) = selected.pop_front() else {
                    break;
                };
                let api = api.clone();
                let repository = self.repository.clone();
                let owner = owner.clone();
                requests.spawn(async move {
                    let result = async {
                        repository.ensure_owner_current(&owner).await?;
                        let mut detail = api.character(summary.role_id).await?;
                        detail.normalize(&summary)?;
                        Ok::<_, anyhow::Error>(detail)
                    }
                    .await;
                    (summary, result)
                });
            }
            let Some(result) = requests.join_next().await else {
                break;
            };
            let (summary, result): (CharacterSummary, Result<CharacterDetail>) = result?;
            match result {
                Ok(detail) => {
                    let catalog = self.catalog.get();
                    if let Some(assets) = &self.assets {
                        crate::resource::cache::harvest_character_detail_assets(
                            assets.clone(),
                            self.tasks.clone(),
                            catalog.clone(),
                            &detail,
                        );
                    }
                    match self
                        .repository
                        .save_character_snapshot(
                            &refresh,
                            &detail,
                            catalog.version(),
                            chrono::Utc::now(),
                        )
                        .await?
                    {
                        SaveSnapshotOutcome::Changed => report.updated.push(summary.role_id),
                        SaveSnapshotOutcome::Unchanged => report.unchanged.push(summary.role_id),
                        SaveSnapshotOutcome::Stale => {
                            report.superseded = true;
                            break; // Dropping JoinSet cancels every remaining request.
                        }
                    }
                }
                Err(error) => {
                    tracing::debug!(uid, role_id = summary.role_id, role_name = %summary.role_name, %error, "单角色刷新失败，保留旧面板");
                    report.failed.push(RefreshFailure {
                        character_id: summary.role_id,
                        name: summary.role_name,
                        message: error.to_string(),
                    });
                }
            }
        }
        report.updated.sort_unstable();
        report.unchanged.sort_unstable();
        report.failed.sort_by_key(|f| f.character_id);
        if !report.failed.is_empty() {
            let mut reasons: Vec<&str> = Vec::new();
            for item in &report.failed {
                let msg = item.message.as_str();
                if !reasons.contains(&msg) {
                    reasons.push(msg);
                    if reasons.len() >= 3 {
                        break;
                    }
                }
            }
            let sample_roles = report
                .failed
                .iter()
                .take(5)
                .map(|f| format!("{}({})", f.name, f.character_id))
                .collect::<Vec<_>>()
                .join("、");
            let suffix = if report.failed.len() > 5 { "…" } else { "" };
            tracing::warn!(
                uid,
                updated = report.updated.len(),
                unchanged = report.unchanged.len(),
                failed = report.failed.len(),
                sample_roles = %format!("{sample_roles}{suffix}"),
                reason = %reasons.join("；"),
                "面板刷新存在失败角色，已保留旧面板"
            );
        }
        if !report.superseded
            && (!report.updated.is_empty() || !report.unchanged.is_empty())
            && let Some(permit) = &permit
        {
            permit.completed(report.updated.iter().chain(&report.unchanged).copied());
        }
        Ok(report)
    }

    pub async fn roster_page(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        page: u64,
    ) -> Result<RosterPage> {
        self.repository
            .cached_roster_page(
                owner,
                binding,
                page,
                super::refresh_card::REFRESH_ROLES_PER_PAGE as u64,
            )
            .await
    }

    pub async fn character(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        query: &str,
    ) -> Result<CharacterSnapshot> {
        let ids = self.names.resolve(query).await?;
        self.character_by_ids(owner, binding, query, &ids).await
    }

    /// 查询本地已缓存的单个角色面板；未缓存时返回 `Ok(None)` 供 `ww权重` 平滑回退到默认通用权重图。
    pub async fn optional_character(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        query: &str,
    ) -> Result<Option<CharacterSnapshot>> {
        let ids = self.names.resolve(query).await?;
        let mut entries = self
            .repository
            .cached_characters(owner, binding, &ids)
            .await?;
        crate::utils::error_reply::user_ensure!(
            entries.len() <= 1,
            "角色名称对应多个面板，请使用更明确的角色名（如光主、暗主）"
        );
        Ok(entries.pop().and_then(|e| e.snapshot))
    }

    /// 将角色名/别名解析为单个目标角色 ID（漂泊者男女同属性变体默认取首个 ID，跨角色歧义明确提示）。
    pub async fn resolve_single_character_id(&self, query: &str) -> Result<u32> {
        let ids = self.names.resolve(query).await?;
        let first = *ids
            .first()
            .ok_or_else(|| crate::utils::error_reply::user_error("未找到该角色，请检查角色名称"))?;
        if ids.len() > 1 {
            let catalog = self.catalog.get();
            let first_name = catalog
                .entry_for(crate::catalog::CatalogKind::Character, first)
                .map(|entry| entry.name.as_str());
            let same_role = ids.iter().all(|id| {
                catalog
                    .entry_for(crate::catalog::CatalogKind::Character, *id)
                    .map(|entry| entry.name.as_str())
                    == first_name
            });
            crate::utils::error_reply::user_ensure!(
                same_role,
                "角色名称对应多个角色，请使用更明确的角色名"
            );
        }
        Ok(first)
    }

    async fn character_by_ids(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        query: &str,
        ids: &[u32],
    ) -> Result<CharacterSnapshot> {
        let mut entries = self
            .repository
            .cached_characters(owner, binding, ids)
            .await?;
        crate::utils::error_reply::user_ensure!(
            entries.len() <= 1,
            "角色名称对应多个面板，请使用更明确的角色名（如光主、暗主）"
        );
        let is_overseas = binding
            .server_id
            .as_deref()
            .is_some_and(crate::integrations::kuro::is_overseas_server_id);
        entries.pop().and_then(|e| e.snapshot).ok_or_else(|| {
            if is_overseas {
                crate::utils::error_reply::user_error(format!(
                    "没有“{query}”的国际服面板，请先发送 ww上传pcap 上传 .pcap 抓包（或私聊直传 .pcap 文件 / ww分析 附图导入）"
                ))
            } else {
                crate::utils::error_reply::user_error(format!(
                    "没有“{query}”的面板，请先使用 ww刷新全部面板 或直接发送 ww{query}面板"
                ))
            }
        })
    }

    /// Source CharCardRefresh: only a caller's own national single-character
    /// view may refresh. Weight/damage/roster reads keep their offline behavior.
    pub async fn character_for_view(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        query: &str,
    ) -> Result<CharacterView> {
        self.ensure_active()?;
        let ids = self.names.resolve(query).await?;
        let cached = self.character_by_ids(owner, binding, query, &ids).await;
        let configuration = self.config.as_ref().map(|config| config.snapshot());
        let is_overseas = binding
            .server_id
            .as_deref()
            .is_some_and(crate::integrations::kuro::is_overseas_server_id);
        let automatic = !is_overseas
            && configuration.as_ref().is_some_and(|config| {
                config
                    .get("panel_auto_refresh")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(true)
            })
            && binding
                .game_uid
                .parse::<u64>()
                .is_ok_and(|uid| uid < 200_000_000);
        let recently_checked = configuration.as_ref().is_some_and(|config| {
            let interval = RefreshPolicy::from_snapshot(config).single_seconds();
            cached.as_ref().is_ok_and(|snapshot| {
                let age = chrono::Utc::now()
                    .signed_duration_since(snapshot.checked_at)
                    .num_seconds();
                interval > 0 && age >= 0 && (age as u64) < interval
            })
        });
        if !automatic || recently_checked {
            return cached.map(|snapshot| CharacterView {
                snapshot,
                freshly_refreshed: false,
            });
        }
        // Dropping this future closes the refresh caller; the managed worker
        // then releases its permit and outstanding requests. Partial saves stay
        // authoritative and are read back before delivery.
        let refreshed = tokio::time::timeout(
            Duration::from_secs(35),
            self.refresh_ids(owner, &binding.game_uid, Some(ids.clone()), true),
        )
        .await;
        self.ensure_active()?;
        self.ensure_owner_current(owner).await?;
        let snapshot = self.character_by_ids(owner, binding, query, &ids).await?;
        // 面板图顶部自带「已实时刷新 / 缓存面板」状态徽章，刷新失败也不额外附带文字提示。
        let freshly_refreshed = matches!(
            refreshed,
            Ok(Ok(report))
                if !report.superseded
                    && (report.updated.contains(&snapshot.detail.role.role_id)
                        || report.unchanged.contains(&snapshot.detail.role.role_id))
        );
        Ok(CharacterView {
            snapshot,
            freshly_refreshed,
        })
    }

    pub async fn delete(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        query: Option<&str>,
    ) -> Result<u64> {
        let ids = match query {
            Some(query) => Some(self.names.resolve(query).await?),
            None => None,
        };
        self.repository
            .delete_character_snapshots_on_server(
                owner,
                &binding.game_uid,
                binding.server_id.as_deref(),
                ids.as_deref(),
            )
            .await
    }
}
