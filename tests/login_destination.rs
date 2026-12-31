//! `ww登录` 快捷入口通过宿主通用服务总线透传到 `kurohead` 后的原生会话路由与目标校验。

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use kurohead::{
    KuroheadPlugin, database::KuroheadRepository, http_pool::KuroTransport,
    overseas::OverseasTransport, protocol::KUROHEAD_PLUGIN_ID, provider::KuroheadService,
};
use nuono_plugin::{
    CommandHandler, Database, Event, MatchData, Plugin, PluginSecretStore, PluginServiceRegistry,
    PluginServiceResult,
    domain::{ConversationRef, DeliveryTarget, Platform},
};
use nuono_plugin_test::TestBot;
use serde_json::{Value, json};
use wuwann::{
    bind::{KuroheadBusClient, LoginCommandHandler, LoginService},
    database::WwRepository,
};

#[path = "support/login_destination.rs"]
mod fixtures;
use fixtures::cases;

struct NoopKuroTransport;

#[async_trait]
impl KuroTransport for NoopKuroTransport {
    async fn post_form(
        &self,
        _path: &str,
        _headers: Vec<(String, String)>,
        _body: Vec<(String, String)>,
    ) -> PluginServiceResult<Value> {
        Ok(json!({ "code": 200, "data": [] }))
    }

    async fn get(
        &self,
        _path: &str,
        _headers: Vec<(String, String)>,
    ) -> PluginServiceResult<Value> {
        Ok(json!({ "code": 200, "data": {} }))
    }
}

#[async_trait]
impl OverseasTransport for NoopKuroTransport {
    async fn post_sdk_form(
        &self,
        _path: &str,
        _body: Vec<(String, String)>,
    ) -> PluginServiceResult<Value> {
        Ok(json!({ "codes": 0 }))
    }

    async fn post_launcher_json(&self, _path: &str, _body: Value) -> PluginServiceResult<Value> {
        Ok(json!({ "code": 0, "data": {} }))
    }
}

#[tokio::test]
async fn login_command_forwards_to_kurohead_and_keeps_originating_native_conversation() {
    let host = nuono_storage::test_support::test_db(3).await;

    let kurohead_desc = KuroheadPlugin.describe();
    host.sync_plugin(
        &kurohead_desc.id,
        &kurohead_desc.version,
        &serde_json::json!({}),
    )
    .await
    .unwrap();
    host.register_plugin_storage(
        &kurohead_desc.id,
        &kurohead_desc.version,
        &kurohead_desc.effective_storage_declaration().unwrap(),
    )
    .await
    .unwrap();

    let ww_desc = wuwann::WuWaNNPlugin.describe();
    host.sync_plugin(&ww_desc.id, &ww_desc.version, &serde_json::json!({}))
        .await
        .unwrap();
    host.register_plugin_storage(
        &ww_desc.id,
        &ww_desc.version,
        &ww_desc.effective_storage_declaration().unwrap(),
    )
    .await
    .unwrap();

    let kurohead_repo =
        KuroheadRepository::new(Database::for_plugin(host.clone(), KUROHEAD_PLUGIN_ID));
    let kurohead_service = Arc::new(KuroheadService::new(
        kurohead_repo,
        PluginSecretStore::new(host.clone(), KUROHEAD_PLUGIN_ID, vec![]),
        Arc::new(NoopKuroTransport),
        Arc::new(NoopKuroTransport),
        "https://login.invalid",
    ));
    let registry = PluginServiceRegistry::new();
    registry.register(KUROHEAD_PLUGIN_ID, kurohead_service);

    let repository = WwRepository::new(Database::for_plugin(host.clone(), "wuwann"));
    let service = Arc::new(LoginService::new(
        repository,
        KuroheadBusClient::from_registry(registry),
    ));
    let handler = LoginCommandHandler::new(Arc::new(Mutex::new(Some(service.clone()))));

    for (raw, domain) in cases() {
        let event = Event::with_domain(&raw, Some(&domain));
        let owner = service.owner_for_event(&event).await.unwrap();
        let target = service.login_target_for_event(&event).await.unwrap();
        assert_eq!(
            target.target,
            DeliveryTarget::conversation(domain.conversation.clone().unwrap()).unwrap()
        );
        assert_eq!(target.route, owner.native().route().clone());

        let bot = TestBot::new();
        bot.connect_route(target.route.clone());
        handler
            .handle(bot.bot(), &event, MatchData::default())
            .await
            .unwrap();
        let actions = bot.actions();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0]["action"], "send_msg");
        let params = &actions[0]["params"];
        let destination = domain
            .conversation
            .as_ref()
            .unwrap()
            .identity()
            .value()
            .as_str();
        let destination_key = match (domain.bot.platform(), domain.conversation.as_ref().unwrap()) {
            (Platform::Feishu, _) => {
                assert_eq!(params["native_receive_id_type"], "chat_id");
                "native_receive_id"
            }
            (Platform::QqOfficial, ConversationRef::Group { .. }) => "group_openid",
            (Platform::QqOfficial, ConversationRef::Direct { .. }) => "openid",
            (_, ConversationRef::Direct { .. }) => "user_id",
            (_, ConversationRef::Group { .. }) => "group_id",
            (_, ConversationRef::Channel { .. }) => "channel_id",
            (_, _) => unreachable!("未处理的会话类型"),
        };
        let value = params.get(destination_key).unwrap();
        assert_eq!(
            value
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| value.to_string()),
            destination
        );
        let message = params["message"].as_array().unwrap();
        let mentions: Vec<_> = message
            .iter()
            .filter(|segment| segment["type"] == "at")
            .collect();
        if event.is_private() {
            assert!(mentions.is_empty());
        } else {
            assert_eq!(mentions.len(), 1);
            assert_eq!(
                mentions[0]["data"]["qq"],
                domain.actor.as_ref().unwrap().value().as_str()
            );
            assert!(!target.is_private());
        }
        assert!(bot.sent_texts().iter().any(|text| {
            text.contains("https://login.invalid/api/plugin/kurohead/i/")
                && !text.contains("?ticket=")
                && !text.contains("&game=ww")
        }));
    }
    host.shutdown().await.unwrap();
}
