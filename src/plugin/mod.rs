//! 鸣潮插件入口：实现两段式 `Plugin` 契约，声明静态元数据并在挂载阶段装配业务服务、指令、Web 路由与定时任务。

mod commands;
mod descriptor;
mod runtime;

use std::sync::Arc;

use nuono_plugin::{Schedule, prelude::*};

use crate::bind::LoginService;
use crate::database::WwRepository;
use crate::graphics::CardRenderer;
use crate::stamina::StaminaWorker;

use self::runtime::{ClearRegistry, mount_services};

/// 鸣潮插件静态入口。
#[derive(Debug, Default)]
pub struct WuWaNNPlugin;

/// 挂载后的运行期生命周期实例：在 `on_enable` 启动后台调度并在 `on_disable` 统一清理全部服务槽位。
struct MountedWuWaNN {
    context: PluginContext,
    repository: WwRepository,
    login: Arc<LoginService>,
    panel_service: Arc<crate::charinfo::PanelService>,
    announcement_source: Arc<crate::ann::PublicAnnouncementSource>,
    api_base: crate::integrations::kuro::KuroApiBaseResolver,
    renderer: Arc<CardRenderer>,
    avatar_store: Arc<crate::user_avatar::AvatarStore>,
    resource_service: Arc<crate::resource::ResourceService>,
    master_notifications: Arc<crate::master::MasterNotificationService>,
    login_listener_registered: bool,
    registry: ClearRegistry,
}

#[async_trait]
impl Plugin for WuWaNNPlugin {
    fn describe(&self) -> PluginDescriptor {
        descriptor::describe()
    }

    async fn mount(&self, ctx: PluginContext) -> NuonoResult<MountedPlugin> {
        let bundle = mount_services(&ctx).await?;
        let commands = commands::build_commands(&bundle.handles);
        let mut triggers =
            crate::gachalog::command::file_triggers(bundle.handles.gacha_commands.handle());
        triggers.extend(crate::pcap::file_triggers(bundle.handles.pcap.handle()));

        Ok(MountedPlugin::new()
            .with_commands(commands)
            .with_triggers(triggers)
            .with_web(crate::web::router(bundle.pcap_service, bundle.cloud_gacha))
            .with_lifecycle(MountedWuWaNN {
                context: ctx,
                repository: bundle.repository,
                login: bundle.login,
                panel_service: bundle.panel_service,
                announcement_source: bundle.announcement_source,
                api_base: bundle.api_base,
                renderer: bundle.renderer,
                avatar_store: bundle.avatar_store,
                resource_service: bundle.resource_service,
                master_notifications: bundle.master_notifications,
                login_listener_registered: false,
                registry: bundle.registry,
            }))
    }
}

#[async_trait]
impl MountedLifecycle for MountedWuWaNN {
    async fn on_enable(&mut self) -> NuonoResult<()> {
        let ctx = &self.context;
        self.api_base.refresh().await;
        let repository = self.repository.clone();
        let login_service = self.login.clone();
        let announcement_source = self.announcement_source.clone();
        let renderer = self.renderer.clone();
        self.master_notifications.start()?;
        if !self.login_listener_registered {
            ctx.event_bus().subscribe(Arc::new(
                crate::bind::PostLoginRefreshHandler::new(
                    repository.clone(),
                    self.panel_service.clone(),
                    renderer.clone(),
                    ctx.bot().map(|bot| (**bot).clone()),
                )
                .with_avatars(self.avatar_store.clone()),
            ));
            self.login_listener_registered = true;
        }
        if let Some(bot) = ctx.bot().cloned() {
            // 启动时与每 6 小时自动在后台增量检查并补齐全部 11 类公开素材（含攻略图、皮肤与渲染素材）。
            self.resource_service.spawn_startup_sync();
            let resources_for_schedule = self.resource_service.clone();
            ctx.schedule(
                "public-resource-auto-sync",
                Schedule::every(std::time::Duration::from_secs(6 * 60 * 60))?,
                move || {
                    let service = resources_for_schedule.clone();
                    async move {
                        service.spawn_startup_sync();
                        Ok(())
                    }
                },
            )?;
            let announcements = crate::ann::AnnouncementWorker::new(
                repository.clone(),
                announcement_source,
                renderer,
                bot.clone(),
                Some(ctx.config_handle().clone()),
            );
            ctx.schedule(
                "announcement-deliveries",
                Schedule::every(std::time::Duration::from_secs(30))?,
                move || {
                    let worker = announcements.clone();
                    async move { worker.tick().await }
                },
            )?;
            let worker = StaminaWorker::new(
                repository.clone(),
                login_service.clone(),
                bot.clone(),
                Some(ctx.config_handle().clone()),
            );
            ctx.schedule(
                "stamina-reminders",
                Schedule::every(std::time::Duration::from_secs(30))?,
                move || {
                    let worker = worker.clone();
                    async move { worker.tick().await }
                },
            )?;
        }
        Ok(())
    }

    async fn on_disable(&mut self) -> NuonoResult<()> {
        self.registry.clear_all();
        Ok(())
    }

    async fn on_unload(&mut self) -> NuonoResult<()> {
        self.on_disable().await
    }
}

#[cfg(test)]
pub(crate) fn preview_commands() -> Vec<Command> {
    let handles = runtime::MountedHandles::empty();
    commands::build_commands(&handles)
}

#[cfg(test)]
pub(crate) fn preview_help_entries() -> Vec<crate::help::HelpEntry> {
    let handles = runtime::MountedHandles::empty();
    let _ = commands::build_commands(&handles);
    handles
        .help_entries
        .handle()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    use nuono_plugin::PluginMigrationForBackend;

    #[test]
    fn schema_is_a_valid_declaration_before_runtime_initialization() {
        let desc = WuWaNNPlugin.describe();
        assert!(!desc.migrations.is_empty());
        PluginMigrationForBackend::validate_all(&desc.migrations).unwrap();
        assert!(desc.effective_storage_declaration().is_ok());
        assert_eq!(desc.effective_service_policy().prefix, ["ww"]);
        assert!(desc.help.is_some());
        assert_eq!(desc.subscription_topics.len(), 3);
    }

    #[test]
    fn clear_registry_clears_all_registered_slots_and_vec_slots() {
        let handles = runtime::MountedHandles::empty();
        assert!(handles.administration.handle().lock().unwrap().is_none());
        let mut reg = ClearRegistry::new();
        let slot = runtime::MountedSlot::mounted(&mut reg, 42_u32);
        let list = runtime::MountedVecSlot::new(&mut reg);
        list.replace(vec![1_u32, 2, 3]);
        assert_eq!(*slot.handle().lock().unwrap(), Some(42));
        assert_eq!(list.handle().lock().unwrap().len(), 3);
        reg.clear_all();
        assert!(slot.handle().lock().unwrap().is_none());
        assert!(list.handle().lock().unwrap().is_empty());
    }

    #[test]
    fn framework_admin_commands_keep_everyone_dispatch_after_policy_sync() {
        let registry = nuono_plugin::core::TriggerRegistry::new();
        registry.set_registration_scope(Some(descriptor::PLUGIN_ID));
        for command in preview_commands() {
            registry.register_command(command);
        }
        registry.set_registration_scope(None);
        registry.apply_command_policies(descriptor::PLUGIN_ID, &[], &Default::default());

        let snapshot = registry.dispatch_snapshot();
        for pattern in [
            "^上传.+?面板图",
            "上传面板图",
            "上传体力图",
            "^上传.+?体力图",
        ] {
            let entry = snapshot
                .iter()
                .find(|entry| entry.trigger.pattern == pattern)
                .unwrap_or_else(|| panic!("未找到共享图库指令：{pattern}"));
            let cmd = entry.command.as_deref().expect("应关联指令状态");
            assert_eq!(
                cmd.permission,
                PermissionLevel::Everyone,
                "指令 {pattern} 经 apply_command_policies 后不应恢复为 BotAdmin"
            );
            assert_eq!(cmd.min_permission, PermissionLevel::Everyone);
            assert!(
                entry.trigger.block,
                "指令 {pattern} 命中后必须阻断后续兜底正则"
            );
        }

        // 真实模拟分发匹配：确认“上传爱弥斯面板图（含附图）”首个命中的是共享图库上传而非面板兜底正则，
        // “上传体力图（含附图）”也能稳定命中，不会静默无响应。
        for (input, expected_pattern) in [
            ("上传爱弥斯面板图", "^上传.+?面板图"),
            ("上传爱弥斯面板图[图片]", "^上传.+?面板图"),
            ("上传体力图", "上传体力图"),
            ("上传体力图[图片]", "上传体力图"),
            ("上传守岸人体力图[图片]", "^上传.+?体力图"),
        ] {
            let mut matched: Vec<_> = snapshot
                .iter()
                .filter(|entry| entry.trigger.matches_text(input, false, None).is_some())
                .collect();
            matched.sort_by_key(|entry| (entry.trigger.prefix.is_empty(), entry.trigger.priority));
            let first = matched
                .first()
                .unwrap_or_else(|| panic!("消息 {input:?} 未命中任何触发器"));
            assert_eq!(
                first.trigger.pattern, expected_pattern,
                "消息 {input:?} 首个命中的触发器应为 {expected_pattern}"
            );
            assert!(first.trigger.block);
        }
    }
}
