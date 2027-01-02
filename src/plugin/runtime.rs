//! 鸣潮插件运行期服务装配与统一释放容器。

use std::sync::{Arc, Mutex};

use nuono_plugin::prelude::*;

use crate::bind::{KuroheadBusClient, LoginService, daily::DailyQueryService};
use crate::database::WwRepository;
use crate::graphics::CardRenderer;
use crate::stamina::command::StaminaSettings;

/// 统一停用清理登记表：凡通过受管槽位创建的运行期句柄，均自动登记并在停用时一并释放。
pub(super) struct ClearRegistry {
    clearers: Vec<Box<dyn Fn() + Send + Sync>>,
}

impl ClearRegistry {
    pub(super) fn new() -> Self {
        Self {
            clearers: Vec::new(),
        }
    }

    pub(super) fn clear_all(&self) {
        for clear in &self.clearers {
            clear();
        }
    }
}

/// 受管单值句柄槽位：仅允许通过 `ClearRegistry` 构造，从类型层面防止遗漏清理。
pub(super) struct MountedSlot<T>(Arc<Mutex<Option<T>>>);

impl<T: Send + 'static> MountedSlot<T> {
    pub(super) fn mounted(registry: &mut ClearRegistry, value: T) -> Self {
        Self::with_value(registry, Some(value))
    }

    #[cfg(test)]
    fn empty(registry: &mut ClearRegistry) -> Self {
        Self::with_value(registry, None)
    }

    fn with_value(registry: &mut ClearRegistry, value: Option<T>) -> Self {
        let inner = Arc::new(Mutex::new(value));
        let clear_ref = inner.clone();
        registry.clearers.push(Box::new(move || {
            *clear_ref.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }));
        Self(inner)
    }

    pub(super) fn handle(&self) -> Arc<Mutex<Option<T>>> {
        self.0.clone()
    }
}

/// 受管列表句柄槽位：停用时自动清空内部元素。
pub(super) struct MountedVecSlot<T>(Arc<Mutex<Vec<T>>>);

impl<T: Send + 'static> MountedVecSlot<T> {
    pub(super) fn new(registry: &mut ClearRegistry) -> Self {
        let inner = Arc::new(Mutex::new(Vec::new()));
        let clear_ref = inner.clone();
        registry.clearers.push(Box::new(move || {
            clear_ref.lock().unwrap_or_else(|p| p.into_inner()).clear();
        }));
        Self(inner)
    }

    pub(super) fn handle(&self) -> Arc<Mutex<Vec<T>>> {
        self.0.clone()
    }

    pub(super) fn replace(&self, items: Vec<T>) {
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = items;
    }
}

/// 挂载阶段装配的全部指令与触发器服务槽位。
pub(super) struct MountedHandles {
    pub(super) administration: MountedSlot<WwRepository>,
    pub(super) card_import: MountedSlot<Arc<crate::card_import::command::CardImportContext>>,
    pub(super) pcap: MountedSlot<Arc<crate::pcap::PcapService>>,
    pub(super) login_service: MountedSlot<Arc<LoginService>>,
    pub(super) daily_service: MountedSlot<Arc<DailyQueryService>>,
    pub(super) avatars: MountedSlot<Arc<crate::user_avatar::AvatarStore>>,
    pub(super) renderer: MountedSlot<Arc<CardRenderer>>,
    pub(super) stamina_settings: MountedSlot<Arc<StaminaSettings>>,
    pub(super) panel_service: MountedSlot<Arc<crate::charinfo::PanelService>>,
    pub(super) group_service: MountedSlot<Arc<crate::group::GroupService>>,
    pub(super) announcements: MountedSlot<Arc<crate::ann::AnnouncementService>>,
    pub(super) shared_artwork: MountedSlot<Arc<crate::shared_artwork::SharedArtworkService>>,
    pub(super) gacha_commands: MountedSlot<Arc<crate::gachalog::command::GachaCommandContext>>,
    pub(super) character_aliases:
        MountedSlot<Arc<crate::character_aliases::command::AliasCommandService>>,
    pub(super) wiki: MountedSlot<Arc<crate::wiki::service::WikiService>>,
    pub(super) abyss_import: MountedSlot<Arc<crate::abyss_import::AbyssImportService>>,
    pub(super) overviews: MountedSlot<Arc<crate::overview::service::OverviewService>>,
    pub(super) develops: MountedSlot<Arc<crate::develop::service::DevelopService>>,
    pub(super) echoes: MountedSlot<Arc<crate::echo::service::EchoService>>,
    pub(super) echo_ocr_score: MountedSlot<Arc<crate::echo::ocr_score::EchoOcrScoreService>>,
    pub(super) scoring_config: MountedSlot<Arc<crate::scoring_config::ScoringConfigService>>,
    pub(super) ranks: MountedSlot<Arc<crate::rank::service::RankService>>,
    pub(super) group_holds: MountedSlot<Arc<crate::rank::group_hold::GroupHoldService>>,
    pub(super) gacha_ranks: MountedSlot<Arc<crate::rank::gacha::GachaRankService>>,
    pub(super) character_ranks: MountedSlot<Arc<crate::rank::character::CharacterRankService>>,
    pub(super) total_ranks: MountedSlot<Arc<crate::rank::total::TotalRankService>>,
    pub(super) training: MountedSlot<Arc<crate::rank::training::TrainingService>>,
    pub(super) challenge_ranks: MountedSlot<Arc<crate::rank::challenge::ChallengeRankService>>,
    pub(super) team_config: MountedSlot<Arc<crate::teamconfig::service::TeamConfigService>>,
    pub(super) team_damage: MountedSlot<Arc<crate::teamconfig::team_command::TeamDamageService>>,
    pub(super) help: MountedSlot<Arc<crate::help::service::HelpService>>,
    pub(super) help_entries: MountedVecSlot<crate::help::HelpEntry>,
    pub(super) periods: MountedSlot<Arc<crate::period::service::PeriodService>>,
    pub(super) public_content: MountedSlot<Arc<crate::public_content::PublicContentService>>,
    pub(super) personal_upload: MountedSlot<Arc<crate::upload::PersonalUploadService>>,
    pub(super) resources: MountedSlot<Arc<crate::resource::ResourceService>>,
    pub(super) account_overview:
        MountedSlot<Arc<crate::baseinfo::overview::AccountOverviewService>>,
    pub(super) visitor: MountedSlot<Arc<crate::public_visitor::VisitorService>>,
    pub(super) master_notifications: MountedSlot<Arc<crate::master::MasterNotificationService>>,
}

/// 挂载阶段构造完毕的运行期依赖包，供 `mod.rs` 组装指令、触发器、Web 路由与生命周期实例。
pub(super) struct MountedBundle {
    pub(super) handles: MountedHandles,
    pub(super) registry: ClearRegistry,
    pub(super) repository: WwRepository,
    pub(super) login: Arc<LoginService>,
    pub(super) panel_service: Arc<crate::charinfo::PanelService>,
    pub(super) announcement_source: Arc<crate::ann::PublicAnnouncementSource>,
    pub(super) api_base: crate::integrations::kuro::KuroApiBaseResolver,
    pub(super) renderer: Arc<CardRenderer>,
    pub(super) avatar_store: Arc<crate::user_avatar::AvatarStore>,
    pub(super) resource_service: Arc<crate::resource::ResourceService>,
    pub(super) master_notifications: Arc<crate::master::MasterNotificationService>,
    pub(super) pcap_service: Arc<crate::pcap::PcapService>,
    pub(super) cloud_gacha: Arc<crate::gachalog::cloud::CloudGachaService>,
}

impl MountedHandles {
    #[cfg(test)]
    pub(super) fn empty() -> Self {
        let mut reg = ClearRegistry::new();
        Self {
            administration: MountedSlot::empty(&mut reg),
            card_import: MountedSlot::empty(&mut reg),
            pcap: MountedSlot::empty(&mut reg),
            login_service: MountedSlot::empty(&mut reg),
            daily_service: MountedSlot::empty(&mut reg),
            avatars: MountedSlot::empty(&mut reg),
            renderer: MountedSlot::empty(&mut reg),
            stamina_settings: MountedSlot::empty(&mut reg),
            panel_service: MountedSlot::empty(&mut reg),
            group_service: MountedSlot::empty(&mut reg),
            announcements: MountedSlot::empty(&mut reg),
            shared_artwork: MountedSlot::empty(&mut reg),
            gacha_commands: MountedSlot::empty(&mut reg),
            character_aliases: MountedSlot::empty(&mut reg),
            wiki: MountedSlot::empty(&mut reg),
            abyss_import: MountedSlot::empty(&mut reg),
            overviews: MountedSlot::empty(&mut reg),
            develops: MountedSlot::empty(&mut reg),
            echoes: MountedSlot::empty(&mut reg),
            echo_ocr_score: MountedSlot::empty(&mut reg),
            scoring_config: MountedSlot::empty(&mut reg),
            ranks: MountedSlot::empty(&mut reg),
            group_holds: MountedSlot::empty(&mut reg),
            gacha_ranks: MountedSlot::empty(&mut reg),
            character_ranks: MountedSlot::empty(&mut reg),
            total_ranks: MountedSlot::empty(&mut reg),
            training: MountedSlot::empty(&mut reg),
            challenge_ranks: MountedSlot::empty(&mut reg),
            team_config: MountedSlot::empty(&mut reg),
            team_damage: MountedSlot::empty(&mut reg),
            help: MountedSlot::empty(&mut reg),
            help_entries: MountedVecSlot::new(&mut reg),
            periods: MountedSlot::empty(&mut reg),
            public_content: MountedSlot::empty(&mut reg),
            personal_upload: MountedSlot::empty(&mut reg),
            resources: MountedSlot::empty(&mut reg),
            account_overview: MountedSlot::empty(&mut reg),
            visitor: MountedSlot::empty(&mut reg),
            master_notifications: MountedSlot::empty(&mut reg),
        }
    }
}

/// 按依赖拓扑顺序装配全部运行期业务服务并登记统一清理回调。
pub(super) async fn mount_services(ctx: &PluginContext) -> NuonoResult<MountedBundle> {
    let mut reg = ClearRegistry::new();

    let runtime_data = crate::utils::hot_data::RuntimeData::load(ctx).await?;
    let kurohead = KuroheadBusClient::from_context(ctx);
    let api_base = crate::integrations::kuro::KuroApiBaseResolver::new(Some(kurohead.clone()));
    let resource_service = crate::resource::ResourceService::new(
        ctx.assets().clone(),
        ctx.http().clone(),
        runtime_data.clone(),
        ctx.tasks().clone(),
    );
    let resources = MountedSlot::mounted(&mut reg, resource_service.clone());
    let renderer =
        CardRenderer::load_with_runtime_data(ctx, runtime_data.clone(), api_base.clone()).await?;
    let renderer_slot = MountedSlot::mounted(&mut reg, renderer.clone());
    let card_import = MountedSlot::mounted(
        &mut reg,
        Arc::new(crate::card_import::command::CardImportContext::new(
            ctx,
            runtime_data.clone(),
            runtime_data.clone(),
        )?),
    );

    let repository =
        WwRepository::new(ctx.db().clone()).with_subscriptions(ctx.subscriptions().clone());
    let administration = MountedSlot::mounted(&mut reg, repository.clone());
    let group_service = MountedSlot::mounted(
        &mut reg,
        Arc::new(crate::group::GroupService::new(
            repository.clone(),
            Some(ctx.config_handle().clone()),
        )),
    );
    let avatar_store = crate::user_avatar::AvatarStore::new(
        repository.clone(),
        ctx.assets().clone(),
        ctx.http().clone(),
        ctx.tasks().clone(),
    )
    .await?;
    let avatars = MountedSlot::mounted(&mut reg, avatar_store.clone());

    let pcap_service = Arc::new(
        crate::pcap::PcapService::new_inner(
            ctx.db().clone(),
            repository.clone(),
            runtime_data.clone(),
            ctx.http().clone(),
            ctx.tasks().clone(),
            Some(ctx.config_handle().clone()),
        )
        .with_kurohead(kurohead.clone()),
    );
    let pcap = MountedSlot::mounted(&mut reg, pcap_service.clone());
    let monsters = crate::wiki::monster::MonsterArchive::load(ctx, runtime_data.catalog()).await?;
    let names = Arc::new(
        crate::character_aliases::CharacterNameResolver::new(
            repository.clone(),
            runtime_data.clone(),
        )
        .with_task_scope(ctx.tasks().clone()),
    );
    let scoring_configuration = crate::scoring_config::ScoringConfigService::new(
        repository.clone(),
        runtime_data.clone(),
        names.clone(),
        runtime_data.clone(),
        ctx.tasks().clone(),
    );
    let scoring_config = MountedSlot::mounted(&mut reg, scoring_configuration.clone());

    let ranks = MountedSlot::mounted(
        &mut reg,
        crate::rank::service::RankService::new(
            Arc::new(
                crate::integrations::public_content::HttpPublicContentTransport::new(
                    ctx.http().clone(),
                ),
            ),
            renderer.clone(),
            ctx.tasks().clone(),
            Some(ctx.config_handle().clone()),
        ),
    );
    let group_holds = MountedSlot::mounted(
        &mut reg,
        crate::rank::group_hold::GroupHoldService::new(
            repository.clone(),
            renderer.clone(),
            ctx.tasks().clone(),
            Some(ctx.config_handle().clone()),
        ),
    );
    let gacha_ranks = MountedSlot::mounted(
        &mut reg,
        crate::rank::gacha::GachaRankService::new(
            repository.clone(),
            ctx.http().clone(),
            renderer.clone(),
            ctx.tasks().clone(),
            Some(ctx.config_handle().clone()),
        )
        .with_avatars(avatars.handle()),
    );
    let character_ranks = MountedSlot::mounted(
        &mut reg,
        crate::rank::character::CharacterRankService::new(
            repository.clone(),
            ctx.http().clone(),
            renderer.clone(),
            ctx.tasks().clone(),
            Some(ctx.config_handle().clone()),
            names.clone(),
            scoring_configuration.clone(),
            avatars.handle(),
        ),
    );
    let total_ranks = MountedSlot::mounted(
        &mut reg,
        crate::rank::total::TotalRankService::new(
            repository.clone(),
            ctx.http().clone(),
            renderer.clone(),
            ctx.tasks().clone(),
            Some(ctx.config_handle().clone()),
        )
        .with_avatars(avatars.handle()),
    );

    let team_config = MountedSlot::mounted(
        &mut reg,
        crate::teamconfig::service::TeamConfigService::new(
            names.clone(),
            renderer.clone(),
            ctx.tasks().clone(),
        ),
    );
    let team_damage = MountedSlot::mounted(
        &mut reg,
        crate::teamconfig::team_command::TeamDamageService::new(
            ctx.db().clone(),
            repository.clone(),
            names.clone(),
            renderer.clone(),
            ctx.tasks().clone(),
        ),
    );
    let wiki = MountedSlot::mounted(
        &mut reg,
        crate::wiki::service::WikiService::with_monsters(
            runtime_data.clone(),
            names.clone(),
            renderer.clone(),
            ctx.tasks().clone(),
            monsters,
        )
        .await?
        .with_assets(ctx.assets().clone()),
    );
    let character_aliases = MountedSlot::mounted(
        &mut reg,
        Arc::new(crate::character_aliases::command::AliasCommandService::new(
            repository.clone(),
            names.clone(),
            ctx.permission_manager().clone(),
            ctx.tasks().clone(),
        )),
    );
    let artwork = crate::shared_artwork::SharedArtworkService::new(
        repository.clone(),
        ctx.assets().clone(),
        ctx.tasks().clone(),
        ctx.http().clone(),
    )
    .with_name_resolver(names.clone())
    .with_renderer(renderer.clone());
    let shared_artwork = MountedSlot::mounted(&mut reg, Arc::new(artwork));
    let master_notifications_svc = crate::master::MasterNotificationService::new(
        repository.clone(),
        ctx.bot().cloned(),
        ctx.tasks().clone(),
    );
    let master_notifications = MountedSlot::mounted(&mut reg, master_notifications_svc.clone());
    let announcement_source =
        crate::ann::PublicAnnouncementSource::new(ctx.http().clone(), api_base.clone());
    let announcements = MountedSlot::mounted(
        &mut reg,
        Arc::new(crate::ann::AnnouncementService::new(
            repository.clone(),
            announcement_source.clone(),
            renderer.clone(),
            Some(ctx.config_handle().clone()),
        )),
    );

    let login_svc = Arc::new(
        LoginService::new(repository.clone(), kurohead.clone()).with_secrets(ctx.secrets().clone()),
    );
    let login_service = MountedSlot::mounted(&mut reg, login_svc.clone());
    let daily_service = MountedSlot::mounted(
        &mut reg,
        Arc::new(
            DailyQueryService::new(login_svc.clone(), ctx.tasks().clone())
                .with_config(ctx.config_handle().clone()),
        ),
    );

    let gacha = crate::gachalog::GachaService::new(
        repository.clone(),
        Arc::new(crate::integrations::kuro::GachaClient::new(Arc::new(
            crate::integrations::kuro::HttpGachaTransport::with_http(ctx.http())?,
        ))),
        ctx.tasks().clone(),
    );
    let cloud_gacha = Arc::new(
        crate::gachalog::cloud::CloudGachaService::new_inner(
            ctx.db().clone(),
            ctx.secrets().clone(),
            repository.clone(),
            gacha.clone(),
            ctx.http().clone(),
        )
        .with_kurohead(kurohead)
        .with_delivery(ctx.bot().cloned(), renderer.clone())
        .with_avatars(avatar_store.clone()),
    );
    let gacha_commands = MountedSlot::mounted(
        &mut reg,
        Arc::new(crate::gachalog::command::GachaCommandContext {
            service: gacha,
            cloud: cloud_gacha.clone(),
            repository: repository.clone(),
            renderer: renderer.clone(),
            avatars: avatar_store.clone(),
            http: ctx.http().clone(),
            group: group_service.handle(),
        }),
    );

    let panel_svc = Arc::new(
        crate::charinfo::PanelService::new(
            repository.clone(),
            login_svc.clone(),
            runtime_data.clone(),
            ctx.tasks().clone(),
        )
        .with_name_resolver(names.clone())
        .with_config(ctx.config_handle().clone())
        .with_public_panels(ctx.http().clone())
        .with_scoring_configuration(scoring_configuration.clone())
        .with_pcap(pcap_service.clone())
        .with_assets(ctx.assets().clone()),
    );
    let panel_service = MountedSlot::mounted(&mut reg, panel_svc.clone());
    let personal_upload = MountedSlot::mounted(
        &mut reg,
        crate::upload::PersonalUploadService::new(
            repository.clone(),
            ctx.http().clone(),
            ctx.config_handle().clone(),
            names.clone(),
            renderer.clone(),
            scoring_configuration.clone(),
            ctx.tasks().clone(),
        ),
    );
    let challenge_ranks_svc = crate::rank::challenge::ChallengeRankService::new(
        repository.clone(),
        login_svc.clone(),
        renderer.clone(),
        ctx.tasks().clone(),
        Some(ctx.config_handle().clone()),
    )
    .with_remote(ctx.http().clone())
    .with_avatars(avatars.handle());
    let visitor_svc = crate::public_visitor::VisitorService::new(
        repository.clone(),
        login_svc.clone(),
        renderer.clone(),
        ctx.config_handle().clone(),
        ctx.tasks().clone(),
    )
    .with_avatars(avatars.handle());
    let visitor = MountedSlot::mounted(&mut reg, visitor_svc.clone());
    let echoes = MountedSlot::mounted(
        &mut reg,
        crate::echo::service::EchoService::new_with_scoring_configuration(
            repository.clone(),
            renderer.clone(),
            ctx.tasks().clone(),
            scoring_configuration.clone(),
        )
        .with_config(ctx.config_handle().clone())
        .with_visitor(visitor_svc.clone())
        .with_avatars(avatars.handle()),
    );
    let training = MountedSlot::mounted(
        &mut reg,
        crate::rank::training::TrainingService::new(
            repository.clone(),
            panel_svc.clone(),
            renderer.clone(),
            ctx.tasks().clone(),
            scoring_configuration.clone(),
            Some(ctx.config_handle().clone()),
            Some(login_svc.clone()),
        )
        .with_visitor(visitor_svc.clone())
        .with_avatars(avatars.handle()),
    );
    let challenge_ranks = MountedSlot::mounted(&mut reg, challenge_ranks_svc.clone());
    let abyss_import_svc = crate::abyss_import::AbyssImportService::new(
        repository.clone(),
        login_svc.clone(),
        runtime_data.clone().into(),
        renderer.clone(),
        ctx.assets().clone(),
        avatars.handle(),
        ctx.http().clone(),
        ctx.config_handle().clone(),
        ctx.tasks().clone(),
    );
    let abyss_import = MountedSlot::mounted(&mut reg, abyss_import_svc.clone());
    let overviews = MountedSlot::mounted(
        &mut reg,
        crate::overview::service::OverviewService::new(
            login_svc.clone(),
            renderer.clone(),
            ctx.tasks().clone(),
        )
        .with_visitor(visitor_svc.clone())
        .with_avatars(avatars.handle())
        .with_challenge_ranking(challenge_ranks_svc)
        .with_challenge_upload(crate::overview::upload::ChallengeUploadService::new(
            login_svc.clone(),
            ctx.http().clone(),
            ctx.config_handle().clone(),
            ctx.tasks().clone(),
        ))
        .with_abyss_import(abyss_import_svc),
    );
    let develops = MountedSlot::mounted(
        &mut reg,
        crate::develop::service::DevelopService::new(
            repository.clone(),
            login_svc.clone(),
            runtime_data.clone(),
            names.clone(),
            renderer.clone(),
            ctx.tasks().clone(),
        ),
    );
    let help_entries = MountedVecSlot::new(&mut reg);
    let history = ctx
        .tasks()
        .render("bundled-update-history", crate::update::bundled)
        .await?;
    let help = MountedSlot::mounted(
        &mut reg,
        crate::help::service::HelpService::new(
            help_entries.handle(),
            renderer.clone(),
            ctx.tasks().clone(),
            history,
        ),
    );
    let periods = MountedSlot::mounted(
        &mut reg,
        crate::period::service::PeriodService::new(
            login_svc.clone(),
            renderer.clone(),
            ctx.tasks().clone(),
        )
        .with_avatars(avatars.handle()),
    );
    let account_overview = MountedSlot::mounted(
        &mut reg,
        crate::baseinfo::overview::AccountOverviewService::new(
            login_svc.clone(),
            renderer.clone(),
            ctx.tasks().clone(),
        )
        .with_visitor(visitor_svc)
        .with_avatars(avatars.handle()),
    );

    let public_transport: Arc<dyn crate::integrations::public_content::PublicContentTransport> =
        Arc::new(
            crate::integrations::public_content::HttpPublicContentTransport::new(
                ctx.http().clone(),
            ),
        );
    let public_content_svc = crate::public_content::PublicContentService::new(
        public_transport,
        renderer.clone(),
        ctx.tasks().clone(),
        api_base.clone(),
    );
    public_content_svc.with_artwork(ctx.assets().clone(), ctx.http().clone())?;
    let public_content = MountedSlot::mounted(&mut reg, public_content_svc);
    let echo_ocr_score = MountedSlot::mounted(
        &mut reg,
        crate::echo::ocr_score::EchoOcrScoreService::new(
            repository.clone(),
            login_svc.clone(),
            runtime_data.clone().into(),
            runtime_data.clone().into(),
            scoring_configuration.clone(),
            names.clone(),
            renderer.clone(),
            avatars.handle(),
            ctx.http().clone(),
            ctx.config_handle().clone(),
            ctx.tasks().clone(),
        ),
    );
    let stamina_settings = MountedSlot::mounted(
        &mut reg,
        Arc::new(
            StaminaSettings::new(
                repository.clone(),
                login_svc.clone(),
                Some(ctx.config_handle().clone()),
            )
            .with_panel_source(login_svc.clone(), ctx.tasks().clone())
            .with_name_resolver(names),
        ),
    );

    let handles = MountedHandles {
        administration,
        card_import,
        pcap,
        login_service,
        daily_service,
        avatars,
        renderer: renderer_slot,
        stamina_settings,
        panel_service,
        group_service,
        announcements,
        shared_artwork,
        gacha_commands,
        character_aliases,
        wiki,
        abyss_import,
        overviews,
        develops,
        echoes,
        echo_ocr_score,
        scoring_config,
        ranks,
        group_holds,
        gacha_ranks,
        character_ranks,
        total_ranks,
        training,
        challenge_ranks,
        team_config,
        team_damage,
        help,
        help_entries,
        periods,
        public_content,
        personal_upload,
        resources,
        account_overview,
        visitor,
        master_notifications,
    };

    Ok(MountedBundle {
        handles,
        registry: reg,
        repository,
        login: login_svc,
        panel_service: panel_svc,
        announcement_source,
        api_base,
        renderer,
        avatar_store,
        resource_service,
        master_notifications: master_notifications_svc,
        pcap_service,
        cloud_gacha,
    })
}
