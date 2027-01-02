// 供集成测试与插件对外暴露的核心模块。
pub mod ann;
pub mod baseinfo;
pub mod bind;
pub mod card_import;
pub mod charinfo;
pub mod database;
pub mod develop;
pub mod gachalog;
pub mod integrations;
pub mod pcap;
pub mod period;
pub mod rank;
pub mod render;
pub mod stamina;
pub mod utils;
pub mod wiki;

// 仅在插件内部协作使用的业务模块，收口为 `pub(crate)` 避免无意扩大公开 API 暴露面。
pub(crate) mod abyss;
pub(crate) mod abyss_import;
pub(crate) mod calendar;
pub(crate) mod character_aliases;
pub(crate) mod code;
pub(crate) mod companion;
pub(crate) mod echo;
pub(crate) mod group;
pub(crate) mod help;
pub(crate) mod master;
pub(crate) mod more;
pub(crate) mod overview;
mod plugin;
pub(crate) mod public_content;
pub(crate) mod public_visitor;
pub(crate) mod resource;
pub(crate) mod scoring_config;
pub(crate) mod shared_artwork;
pub(crate) mod teamconfig;
pub(crate) mod up;
pub(crate) mod update;
pub(crate) mod upload;
pub(crate) mod user;
pub(crate) mod web;

pub use plugin::WuWaNNPlugin;
// 保持对外根模块导出入口简洁，具体实现位于各业务子目录。
pub use user::avatar as user_avatar;
pub(crate) use utils::cached_target;
pub use utils::{artwork, catalog, graphics, identity, native_delivery};

use nuono_plugin::prelude::register_plugin;

register_plugin!(WuWaNNPlugin);

#[cfg(test)]
mod sdk_configuration_contract {
    #[test]
    fn declared_configuration_is_valid() {
        let plugin = super::nuono_create_plugin();
        let desc = plugin.describe();
        nuono_plugin::config_validation::validate_config_fields(&desc.config_fields).unwrap();
        assert!(
            desc.config_fields
                .iter()
                .all(|f| f.section.as_deref().is_some_and(|s| !s.is_empty())),
            "所有配置项都必须归属明确分组，避免落入未分类的常规设置"
        );
        assert!(
            desc.config_resources.is_empty(),
            "内部别名与评分规则存放在插件 KV，不应以原始 JSON 框暴露在插件设置页"
        );
        // 核验三态出图格式与画质配置，以及已移除的废弃全局面板背景字段。
        let format_field = desc
            .config_fields
            .iter()
            .find(|f| f.key == crate::graphics::CONFIG_IMAGE_OUTPUT_FORMAT)
            .expect("应声明出图格式配置项");
        assert_eq!(format_field.default, serde_json::json!("follow"));
        let format_ui = format_field.effective_ui();
        let format_values: Vec<&str> = format_ui.options.iter().map(|o| o.value.as_str()).collect();
        assert_eq!(format_values, vec!["follow", "png", "jpeg"]);
        let quality_field = desc
            .config_fields
            .iter()
            .find(|f| f.key == crate::graphics::CONFIG_IMAGE_JPEG_QUALITY)
            .expect("应声明 JPEG 压缩质量配置项");
        assert_eq!(quality_field.min, Some(1));
        assert_eq!(quality_field.max, Some(100));
        assert_eq!(
            quality_field
                .ui
                .visible_when
                .as_ref()
                .map(|c| (c.key.as_str(), &c.value)),
            Some((
                crate::graphics::CONFIG_IMAGE_OUTPUT_FORMAT,
                &serde_json::json!("jpeg"),
            ))
        );
        for legacy in [
            "panel_custom_background_enabled",
            "panel_custom_background_path",
            "panel_blur_radius",
            "panel_blur_brightness",
            "panel_blur_contrast",
        ] {
            assert!(
                desc.config_fields.iter().all(|f| f.key != legacy),
                "已废弃的全局面板背景配置项 {legacy} 不应继续暴露"
            );
        }
    }
}

#[cfg(test)]
mod command_group_contract {
    use nuono_plugin::{Plugin, TriggerRegistry};

    #[test]
    fn business_groups_preserve_aliases_and_legacy_disabled_commands() {
        let desc = super::WuWaNNPlugin.describe();
        let commands = super::plugin::preview_commands();
        let groups: std::collections::HashSet<_> = commands
            .iter()
            .map(|c| c.group.as_deref().unwrap())
            .collect();
        assert!(groups.len() >= 10);
        assert!(
            commands
                .iter()
                .all(|c| !c.group.as_deref().unwrap().is_empty())
        );
        let binding = commands.iter().find(|c| c.name == "绑定").unwrap();
        assert_eq!(binding.group.as_deref(), Some("账号与登录"));
        assert!(binding.aliases.iter().any(|alias| alias == "查看"));
        let registry = TriggerRegistry::new();
        registry.register_command(binding.clone().plugin(&desc.id));
        registry.apply_disabled_commands(&desc.id, std::slice::from_ref(&binding.name));
        assert!(!registry.get_all_commands()[0].enabled);
        registry.apply_disabled_commands(&desc.id, &[]);
        assert!(registry.get_all_commands()[0].enabled);
        assert!(registry.toggle_command_scoped(Some(&desc.id), Some("账号与登录"), "绑定", false));
        assert!(!registry.get_all_commands()[0].enabled);
    }

    #[tokio::test]
    async fn mount_exposes_commands_triggers_and_pcap_web_router() {
        let desc = super::WuWaNNPlugin.describe();
        let host = nuono_storage::test_support::test_db(4).await;
        crate::database::register_test_storage(&host).await;

        let defaults = nuono_plugin::config_validation::config_defaults(&desc.config_fields);
        let test_host = nuono_plugin_test::TestHost::new().unwrap();
        let base = test_host.context(&desc.id, defaults).unwrap();
        let ctx =
            nuono_plugin::PluginContext::from_parts(nuono_plugin::plugin::PluginContextParts {
                db: crate::database::compact_catalog::test_database(host.clone()),
                event_bus: base.event_bus().clone(),
                permission_manager: base.permission_manager().clone(),
                config: base.config().clone(),
                config_handle: base.config_handle().clone(),
                config_updates: base.config_updates().clone(),
                secrets: nuono_plugin::PluginSecretStore::new(
                    host.clone(),
                    &desc.id,
                    desc.secret_fields.clone(),
                ),
                data_dir: base.data_dir().to_path_buf(),
                bot: base.bot().cloned(),
                http: base.http().clone(),
                embeddings: base.embeddings().clone(),
                llm: base.llm().clone(),
                account_conversations: base.account_conversations().clone(),
                locales: base.locales().clone(),
                assets: base.assets().clone(),
                cooldown_tracker: base.cooldown_tracker().clone(),
                command_stats: base.command_stats().clone(),
                framework_control: base.host_framework_control().clone(),
                tasks: base.tasks().clone(),
                media_links: base.media_links().clone(),
                services: base.services().clone(),
                subscriptions: base.subscriptions().clone(),
            });

        assert_eq!(desc.subscription_topics.len(), 3);

        let mut mounted = super::WuWaNNPlugin.mount(ctx.clone()).await.unwrap();
        if let Some(lifecycle) = mounted.lifecycle.as_mut() {
            lifecycle.on_enable().await.unwrap();
        }

        assert!(mounted.commands.len() >= 30);
        assert!(
            mounted.commands.iter().any(|c| c.name == "上传pcap"),
            "应保留独立的 ww上传pcap 网页上传指令"
        );
        assert!(
            mounted.commands.iter().any(|c| c.name == "抽卡登录"),
            "应注册 ww抽卡登录 指令"
        );
        assert!(
            mounted.commands.iter().any(|c| c.name == "导入鸣潮工坊"),
            "应注册 ww导入鸣潮工坊 指令"
        );
        assert!(
            mounted.commands.iter().any(|c| c.name == "重载数据"),
            "应注册 ww重载数据 管理员热重载指令"
        );
        assert!(
            mounted.commands.iter().any(|c| c.name == "数据状态"),
            "应注册 ww数据状态 管理员诊断指令"
        );
        assert!(
            mounted.commands.iter().any(|c| c.name == "配队"),
            "应注册 ww配队 指令"
        );
        assert!(
            mounted.commands.iter().any(|c| c.name == "保存配队"),
            "应注册 ww保存配队 指令"
        );
        assert!(
            mounted.commands.iter().any(|c| c.name == "删除配队"),
            "应注册 ww删除配队 指令"
        );
        assert!(
            mounted.commands.iter().any(|c| c.name == "队伤"),
            "应注册 ww队伤 联合伤害估算指令"
        );
        assert!(
            mounted.triggers.len() >= 2,
            "应同时挂载抽卡 JSON 与抓包 .pcap 文件触发器"
        );
        assert!(mounted.tools.is_empty());
        assert!(mounted.agent_skills.is_empty());
        let web_router = mounted
            .web_router
            .as_ref()
            .expect("wuwann 应挂载统一 Web 路由器");
        assert!(
            web_router
                .routes()
                .iter()
                .any(|r| r.path == "/pcap/:ticket"),
            "应暴露 /pcap/:ticket 短链上传页面路由"
        );
        assert!(
            !web_router.routes().iter().any(|r| r.path == "/pcap"),
            "废弃的查询参数 /pcap 路由应已移除"
        );
        assert!(
            web_router.routes().iter().any(|r| r.path == "/pcap/upload"),
            "应暴露 /pcap/upload 提交路由"
        );
        assert!(
            web_router
                .routes()
                .iter()
                .any(|r| r.path == "/gacha/:ticket"),
            "应暴露 /gacha/:ticket 短链云鸣潮抽卡登录页面路由"
        );
        assert!(
            web_router.routes().iter().any(|r| r.path == "/gacha/login"),
            "应暴露 /gacha/login 云鸣潮抽卡登录提交路由"
        );
        assert!(
            web_router
                .routes()
                .iter()
                .any(|r| r.path == "/gacha/login/sms"),
            "应暴露 /gacha/login/sms 验证码发送路由"
        );

        ctx.tasks().shutdown().await;
        if let Some(lifecycle) = mounted.lifecycle.as_mut() {
            lifecycle.on_disable().await.unwrap();
            lifecycle.on_unload().await.unwrap();
        }
        host.shutdown().await.unwrap();
    }
}
