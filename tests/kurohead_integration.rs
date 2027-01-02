//! 双库（SQLite + PostgreSQL 18）核心验收测试：
//! 1. 不装或停用 `kurohead` 时，`wuwann` 游客功能全部可用，登录态功能优雅降级提示；
//! 2. 模拟 `kurohead` 主动退登或返回 220 确认失效，验证 `wuwann` 自动暂停体力巡检；
//!    同时对照验证普通限流（`RateLimited`）与网络异常（`Upstream`）绝不误暂停体力巡检；
//! 3. 联调 `kurohead` + `wuwann` 同事务账号合并，验证外部 `kuro_user_id` 锚点无序依赖且合并后直接打通总线查询。

use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use async_trait::async_trait;
use chrono::{Duration, Utc};
use kurohead::{
    KuroheadPlugin,
    database::KuroheadRepository,
    http_pool::KuroTransport,
    overseas::OverseasTransport,
    protocol::{KUROHEAD_PLUGIN_ID, KuroAccountStatus, KuroGame},
    provider::{KuroheadService, OverseasWebLoginOutcome},
};
use nuono_host_ext::PluginRole;
use nuono_plugin::{
    Database, Plugin, PluginHttpClient, PluginSecretStore, PluginServiceError,
    PluginServiceRegistry, PluginServiceResult, RuntimeBotRoute,
    domain::{
        BotIdentity, ConversationRef, DeliveryTarget, IdentityKind, IdentityRef, IdentityScheme,
        Platform,
    },
};
use nuono_plugin_test::TestBot;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use wuwann::{
    WuWaNNPlugin,
    ann::{AnnouncementSource, PublicAnnouncementSource},
    bind::{KuroheadBusClient, LoginService},
    database::{
        Account, Binding, GachaImportOutcome, GachaOwner, WwRepository, prepare_gacha_import,
    },
    gachalog::model::{ImportDocument, ImportFormat, NormalizedPull},
    identity::NativeOwner,
    integrations::kuro::{is_kuro_service_unavailable, is_kuro_unauthorized},
    native_delivery::NativeNotificationTarget,
    stamina::StaminaWorker,
    utils::error_reply::reply_text,
};

#[derive(Default)]
struct StubOverseasTransport;

#[async_trait]
impl OverseasTransport for StubOverseasTransport {
    async fn post_sdk_form(
        &self,
        path: &str,
        _body: Vec<(String, String)>,
    ) -> PluginServiceResult<Value> {
        match path {
            "/sdkcom/v2/login/emailPwd.lg" => Ok(json!({
                "codes": 0,
                "sdkuserid": "77889900",
                "code": "os_auth_code",
                "auto_token": "os_auto_token_secret",
                "email": "global@example.com"
            })),
            "/sdkcom/v2/auth/getToken.lg" => Ok(json!({
                "codes": 0,
                "access_token": "os_access_token_secret",
                "expires_in": 3600
            })),
            "/sdkcom/v2/user/oauth/code/generate.lg" => Ok(json!({
                "codes": 0,
                "oauthCode": "os_oauth_code"
            })),
            _ => Ok(json!({ "codes": 0 })),
        }
    }

    async fn post_launcher_json(&self, path: &str, body: Value) -> PluginServiceResult<Value> {
        match path {
            "/game/queryPlayerInfo" => Ok(json!({
                "code": 0,
                "data": {
                    "Asia": serde_json::to_string(&json!({
                        "roleId": 900555666,
                        "roleName": "GlobalRover",
                        "level": 80,
                        "sex": 1,
                        "headPhoto": 1001
                    })).unwrap(),
                    "America": serde_json::to_string(&json!({
                        "roleId": 500111222,
                        "roleName": "NaRover",
                        "level": 50,
                        "sex": 0,
                        "headPhoto": 1002
                    })).unwrap()
                }
            })),
            "/game/queryRole" => {
                let region = body.get("region").and_then(Value::as_str).unwrap_or("Asia");
                let player_id = body
                    .get("playerId")
                    .and_then(Value::as_u64)
                    .unwrap_or(900555666);
                let payload = serde_json::to_string(&json!({
                    "Base": {
                        "Name": "GlobalRover",
                        "Id": player_id,
                        "CreatTime": 1716422400,
                        "ActiveDays": 200,
                        "Level": 80,
                        "WorldLevel": 8,
                        "RoleNum": 28,
                        "SoundBox": 120,
                        "Energy": 238,
                        "MaxEnergy": 240,
                        "StoreEnergy": 300,
                        "MaxStoreEnergy": 480,
                        "EnergyRecoverTime": 1800000000,
                        "StoreEnergyRecoverTime": 1800010000,
                        "Liveness": 100,
                        "LivenessMaxCount": 100,
                        "WeeklyInstCount": 1,
                        "BasicBoxes": { "1": 5, "2": 10, "3": 4, "4": 2 },
                        "PhantomBoxes": { "1": 2, "2": 3, "3": 1 }
                    },
                    "BattlePass": {
                        "Level": 60
                    }
                }))
                .unwrap();
                Ok(json!({ "code": 0, "data": { region: payload } }))
            }
            _ => Ok(json!({ "code": 0, "data": {} })),
        }
    }
}

const TEST_PASSWORD: &str = "joint-merge-password-123";

async fn register_wuwann(host: &nuono_storage::Database) {
    let desc = WuWaNNPlugin.describe();
    host.sync_plugin(&desc.id, &desc.version, &json!({}))
        .await
        .unwrap();
    host.register_plugin_storage(
        &desc.id,
        &desc.version,
        &desc.effective_storage_declaration().unwrap(),
    )
    .await
    .unwrap();
    let _ = nuono_app::account_merge::register_account_merge_participant(
        &desc.id,
        nuono_host_ext::account_merge_from_descriptor(&desc).unwrap(),
    );
}

async fn register_kurohead(host: &nuono_storage::Database) {
    let desc = KuroheadPlugin.describe();
    host.sync_plugin(&desc.id, &desc.version, &json!({}))
        .await
        .unwrap();
    host.register_plugin_storage(
        &desc.id,
        &desc.version,
        &desc.effective_storage_declaration().unwrap(),
    )
    .await
    .unwrap();
    let _ = nuono_app::account_merge::register_account_merge_participant(
        &desc.id,
        nuono_host_ext::account_merge_from_descriptor(&desc).unwrap(),
    );
}

#[derive(Default)]
struct ControllableKuroTransport {
    revoke_220_tokens: Mutex<Vec<String>>,
    rate_limit_tokens: Mutex<Vec<String>>,
    network_error_tokens: Mutex<Vec<String>>,
    force_all_220: AtomicBool,
    token_to_role: Mutex<HashMap<String, (String, String)>>,
    signin_done: AtomicBool,
    call_counts: Mutex<HashMap<String, usize>>,
}

impl ControllableKuroTransport {
    fn call_count(&self, path: &str) -> usize {
        self.call_counts
            .lock()
            .unwrap()
            .get(path)
            .copied()
            .unwrap_or(0)
    }

    fn map_token(&self, token: &str, kuro_user_id: &str, role_id: &str) {
        self.token_to_role.lock().unwrap().insert(
            token.to_owned(),
            (kuro_user_id.to_owned(), role_id.to_owned()),
        );
    }

    fn revoke_token(&self, token: &str) {
        self.revoke_220_tokens
            .lock()
            .unwrap()
            .push(token.to_owned());
    }

    fn rate_limit_token(&self, token: &str) {
        self.rate_limit_tokens
            .lock()
            .unwrap()
            .push(token.to_owned());
    }

    fn fail_network_for_token(&self, token: &str) {
        self.network_error_tokens
            .lock()
            .unwrap()
            .push(token.to_owned());
    }

    fn extract_token(headers: &[(String, String)]) -> String {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("token"))
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    }
}

#[async_trait]
impl KuroTransport for ControllableKuroTransport {
    async fn post_form(
        &self,
        path: &str,
        headers: Vec<(String, String)>,
        body: Vec<(String, String)>,
    ) -> PluginServiceResult<Value> {
        let token = Self::extract_token(&headers);
        *self
            .call_counts
            .lock()
            .unwrap()
            .entry(path.to_owned())
            .or_default() += 1;
        if self.force_all_220.load(Ordering::SeqCst)
            || self.revoke_220_tokens.lock().unwrap().contains(&token)
        {
            return Ok(json!({ "code": 220, "msg": "登录已过期，请重新登录" }));
        }
        if self.rate_limit_tokens.lock().unwrap().contains(&token) {
            return Err(PluginServiceError::rate_limited(
                "库街区触发风控限流",
                Some(5_000),
            ));
        }
        if self.network_error_tokens.lock().unwrap().contains(&token) {
            return Err(PluginServiceError::upstream("库街区请求超时", None));
        }
        let body_map: HashMap<String, String> = body.into_iter().collect();
        let (kuro_uid, role_id) = self
            .token_to_role
            .lock()
            .unwrap()
            .get(&token)
            .cloned()
            .unwrap_or_else(|| ("kuro_ext_default".into(), "100100100".into()));
        match path {
            "/gamer/role/list" => {
                let game_id = body_map.get("gameId").map(String::as_str).unwrap_or("3");
                if game_id == "3" {
                    Ok(json!({
                        "code": 200,
                        "msg": "ok",
                        "data": [{
                            "roleId": role_id,
                            "roleName": "漂泊者",
                            "serverId": "76402e5b20be2c39f095a152090afddc",
                            "serverName": "鸣潮",
                            "level": 80,
                            "worldLevel": 8,
                            "userId": kuro_uid
                        }]
                    }))
                } else {
                    Ok(json!({ "code": 200, "msg": "ok", "data": [] }))
                }
            }
            "/aki/roleBox/requestToken" => Ok(json!({
                "code": 200,
                "msg": "ok",
                "data": { "accessToken": "mock-bat-token" }
            })),
            "/aki/roleBox/akiBox/roleData" => Ok(json!({
                "code": 200,
                "msg": "ok",
                "data": {
                    "roleList": [{
                        "roleId": 1304,
                        "level": 90,
                        "roleName": "今汐",
                        "starLevel": 5,
                        "attributeId": 5,
                        "weaponTypeId": 1,
                        "breach": 6,
                        "chainUnlockNum": 1,
                        "attributeName": "衍射",
                        "weaponTypeName": "长刃"
                    }],
                    "showRoleIdList": [1304],
                    "showToGuest": true
                }
            })),
            "/aki/roleBox/akiBox/getRoleDetail" => Ok(json!({
                "code": 200,
                "msg": "ok",
                "data": {
                    "role": {
                        "roleId": 1304,
                        "level": 90,
                        "roleName": "今汐",
                        "starLevel": 5,
                        "attributeId": 5,
                        "weaponTypeId": 1,
                        "breach": 6,
                        "chainUnlockNum": 1,
                        "attributeName": "衍射",
                        "weaponTypeName": "长刃"
                    },
                    "level": 90,
                    "chainList": [
                        { "order": 1, "unlocked": true, "name": "一链" },
                        { "order": 2, "unlocked": false, "name": "二链" },
                        { "order": 3, "unlocked": false, "name": "三链" },
                        { "order": 4, "unlocked": false, "name": "四链" },
                        { "order": 5, "unlocked": false, "name": "五链" },
                        { "order": 6, "unlocked": false, "name": "六链" }
                    ],
                    "weaponData": {
                        "weapon": {
                            "weaponId": 21010026,
                            "weaponName": "时和岁稔",
                            "weaponType": 1,
                            "weaponStarLevel": 5
                        },
                        "level": 90,
                        "breach": 6,
                        "resonLevel": 1
                    },
                    "phantomData": {
                        "cost": 4,
                        "equipPhantomList": [{
                            "phantomProp": {
                                "phantomPropId": 60000015,
                                "phantomId": 60000015,
                                "name": "角",
                                "quality": 5,
                                "cost": 4
                            },
                            "cost": 4,
                            "quality": 5,
                            "level": 25,
                            "fetterDetail": {
                                "groupId": 5,
                                "name": "浮星祛暗",
                                "num": 5
                            },
                            "mainProps": [
                                { "attributeName": "暴击", "attributeValue": "22%" },
                                { "attributeName": "攻击", "attributeValue": "150" }
                            ],
                            "subProps": [
                                { "attributeName": "暴击", "attributeValue": "8.7%" },
                                { "attributeName": "暴击伤害", "attributeValue": "17.4%" }
                            ]
                        }]
                    },
                    "skillList": [
                        { "skill": { "id": 1, "type": "常态攻击", "name": "普攻" }, "level": 10 },
                        { "skill": { "id": 2, "type": "共鸣技能", "name": "共鸣技能" }, "level": 10 },
                        { "skill": { "id": 3, "type": "共鸣回路", "name": "共鸣回路" }, "level": 10 },
                        { "skill": { "id": 4, "type": "共鸣解放", "name": "共鸣解放" }, "level": 10 },
                        { "skill": { "id": 5, "type": "变奏技能", "name": "变奏技能" }, "level": 6 }
                    ]
                }
            })),
            "/gamer/widget/game3/refresh" => Ok(json!({
                "code": 200,
                "msg": "ok",
                "data": {
                    "roleName": "漂泊者",
                    "roleId": body_map.get("roleId").cloned().unwrap_or(role_id),
                    "serverId": "76402e5b20be2c39f095a152090afddc",
                    "energyData": { "cur": 180, "total": 240, "refreshTimeStamp": 0 },
                    "livenessData": { "cur": 100, "total": 100 },
                    "hasSignIn": true,
                    "signInTxt": "已签到"
                }
            })),
            "/encourage/signIn/initSignInV2" => {
                let signed = self.signin_done.load(Ordering::SeqCst);
                Ok(json!({
                    "code": 200,
                    "msg": "ok",
                    "data": {
                        "isSigIn": signed,
                        "sigInNum": if signed { 1 } else { 0 },
                        "omissionNnm": 2,
                        "signInGoodsConfigs": [
                            { "goodsName": "星声", "goodsNum": 40 }
                        ]
                    }
                }))
            }
            "/encourage/signIn/v2" => {
                self.signin_done.store(true, Ordering::SeqCst);
                Ok(json!({ "code": 200, "msg": "ok", "data": {} }))
            }
            "/encourage/signIn/reSignInV2" => Ok(json!({ "code": 200, "msg": "ok", "data": {} })),
            "/encourage/level/getTaskProcess" => Ok(json!({
                "code": 200,
                "msg": "ok",
                "data": {
                    "dailyTask": [
                        { "remark": "用户签到", "completeTimes": 0, "needActionTimes": 1 },
                        { "remark": "浏览3篇帖子", "completeTimes": 0, "needActionTimes": 2 },
                        { "remark": "点赞5次", "completeTimes": 0, "needActionTimes": 2 },
                        { "remark": "分享1次帖子", "completeTimes": 0, "needActionTimes": 1 }
                    ]
                }
            })),
            "/forum/list" => Ok(json!({
                "code": 200,
                "msg": "ok",
                "data": {
                    "postList": [
                        { "postId": "p101", "userId": "u1" },
                        { "postId": "p102", "userId": "u2" },
                        { "postId": "p103", "userId": "u3" }
                    ]
                }
            })),
            "/user/signIn"
            | "/forum/getPostDetail"
            | "/forum/like"
            | "/encourage/level/shareTask" => Ok(json!({ "code": 200, "msg": "ok", "data": {} })),
            other => Ok(json!({ "code": 200, "msg": format!("mock:{other}"), "data": {} })),
        }
    }

    async fn get(
        &self,
        _path: &str,
        _headers: Vec<(String, String)>,
    ) -> PluginServiceResult<Value> {
        Ok(json!({ "code": 200, "data": {} }))
    }
}

fn native_owner(qq: &str) -> NativeOwner {
    NativeOwner::new(
        RuntimeBotRoute::new("onebot", "step3-test", "bot_1"),
        IdentityRef::new(
            Platform::OneBot,
            IdentityKind::User,
            IdentityScheme::Native,
            qq,
            None::<String>,
        )
        .unwrap(),
    )
    .unwrap()
}

fn private_target(owner: &NativeOwner) -> NativeNotificationTarget {
    NativeNotificationTarget {
        route: owner.route().clone(),
        target: DeliveryTarget::conversation(
            ConversationRef::direct(owner.identity().clone(), None).unwrap(),
        )
        .unwrap(),
    }
}

#[tokio::test]
async fn guest_features_work_and_login_features_gracefully_degrade_when_kurohead_absent() {
    let desc = WuWaNNPlugin.describe();
    assert_eq!(desc.plugin_role, PluginRole::Feature);
    assert_eq!(desc.optional_dependencies, vec![KUROHEAD_PLUGIN_ID]);
    assert_eq!(
        desc.database_tables,
        vec![
            "wuwa_bindings",
            "wuwa_characters",
            "wuwa_character_echoes",
            "wuwa_gacha_records",
            "wuwa_rankings",
            "wuwa_group_members",
            "wuwa_artworks",
        ],
        "鸣潮插件必须为 7 张 wuwa_ 核心业务表（角色面板与装备声骸完全关系化）"
    );
    assert!(
        desc.web_routes
            .iter()
            .all(|r| !r.path.starts_with("/login") && !r.path.starts_with("/credentials")),
        "wuwann 不应再暴露旧登录与凭据导入导出 Web 路由"
    );
    assert!(
        desc.secret_fields
            .iter()
            .all(|f| f.key != "kuro_token" && f.key != "kuro_did"),
        "wuwann 不应再声明库洛凭据密钥字段"
    );
    for migration in desc.migrations {
        for (name, sql) in [("pg", &migration.pg_sql), ("sqlite", &migration.sqlite_sql)] {
            let lower = sql.to_ascii_lowercase();
            assert!(
                !lower.contains("ww_players") && !lower.contains("wuwa_players"),
                "{name} SQL 仍残留冗余 players 表"
            );
            assert!(
                !lower.contains("references nuono_"),
                "{name} SQL 禁止声明指向 nuono_* 核心表的硬外键"
            );
        }
    }

    let host = nuono_storage::test_support::test_db(2).await;
    register_wuwann(&host).await;
    let repo = WwRepository::new(Database::for_plugin(host.clone(), "wuwann"));

    // 1. 不安装/不注册 kurohead 时，游客功能（抽卡导入、公告源、内置百科目录）完全正常。
    let native = native_owner("guest_10001");
    let gacha_owner = GachaOwner {
        route: native.route().clone(),
        identity: native.identity().clone(),
    };
    let doc = ImportDocument {
        uid: "100555666".into(),
        format: ImportFormat::Wwuid,
        info: json!({ "uid": "100555666" }),
        pulls: vec![NormalizedPull {
            pool_id: 1,
            resource_id: 1304,
            quality: 5,
            resource_type: "角色".into(),
            name: "今汐".into(),
            count: 1,
            time: "2026-11-25 10:00:00".into(),
            timezone_offset_minutes: Some(480),
            external_id: Some("pull-guest-1".into()),
            id_namespace: Some("wwuid".into()),
            gacha_id: None,
            source: "wwuid".into(),
            source_order: 0,
            extra: json!({}),
            local_record_ref: None,
        }],
    };
    let before = repo
        .gacha_snapshot(&gacha_owner, "100555666@server-a", true)
        .await
        .unwrap();
    let plan = prepare_gacha_import(&before, &doc).unwrap();
    assert!(matches!(
        repo.apply_gacha_import(&plan, before.revision, Utc::now())
            .await
            .unwrap(),
        GachaImportOutcome::Applied { added: 1, .. }
    ));

    let ann_source = PublicAnnouncementSource::new(PluginHttpClient::new(), Default::default());
    assert!(!ann_source.current_key().unwrap().is_empty());
    assert!(wuwann::catalog::Catalog::bundled().is_ok());

    // 2. 登录态功能在 kurohead 缺席时返回清晰的降级提示。
    let login = LoginService::new(repo.clone(), KuroheadBusClient::unavailable());
    let owner = repo.resolve_owner(&native).await.unwrap();
    let daily_err = login
        .daily_for_owner(&owner, "100555666")
        .await
        .expect_err("未启用 kurohead 时体力查询必须优雅降级报错");
    assert!(is_kuro_service_unavailable(&daily_err));
    assert!(!is_kuro_unauthorized(&daily_err));
    let user_msg = reply_text(&daily_err, "fallback");
    assert!(user_msg.contains("kurohead"));
    assert!(user_msg.contains("游客功能"));

    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn kurohead_logout_or_220_auto_pauses_stamina_while_rate_limit_and_network_do_not() {
    let host = nuono_storage::test_support::test_db(4).await;
    register_kurohead(&host).await;
    register_wuwann(&host).await;

    let transport = Arc::new(ControllableKuroTransport::default());
    transport.map_token("token-user-a", "kuro_ext_A", "100111111");
    transport.map_token("token-user-b", "kuro_ext_B", "100222222");
    transport.map_token("token-user-c", "kuro_ext_C", "100333333");
    transport.map_token("token-user-d", "kuro_ext_D", "100444444");
    transport.map_token("token-user-e", "kuro_ext_E", "100555555");

    let kurohead_repo =
        KuroheadRepository::new(Database::for_plugin(host.clone(), KUROHEAD_PLUGIN_ID));
    let kurohead_secrets = PluginSecretStore::new(host.clone(), KUROHEAD_PLUGIN_ID, vec![]);
    let kurohead_service = Arc::new(KuroheadService::new(
        kurohead_repo.clone(),
        kurohead_secrets.clone(),
        transport.clone(),
        Arc::new(StubOverseasTransport),
        "http://127.0.0.1:9923",
    ));
    let registry = PluginServiceRegistry::new();
    registry.register(KUROHEAD_PLUGIN_ID, kurohead_service.clone());

    let ww_repo =
        WwRepository::new(Database::for_plugin(host.clone(), "wuwann")).with_subscriptions(
            nuono_plugin_test::sqlite_subscriptions(host.clone(), "wuwann"),
        );
    let login_service = Arc::new(LoginService::new(
        ww_repo.clone(),
        KuroheadBusClient::from_registry(registry.clone()),
    ));
    let bot = TestBot::new();
    let worker = StaminaWorker::new(
        ww_repo.clone(),
        login_service.clone(),
        bot.bot().clone(),
        None,
    );

    let now = Utc::now();
    let setup_stamina_user = |qq: &str, token: &str, kuro_uid: &str, game_uid: &str| {
        let ww_repo = ww_repo.clone();
        let kurohead_service = kurohead_service.clone();
        let qq = qq.to_owned();
        let token = token.to_owned();
        let kuro_uid = kuro_uid.to_owned();
        let game_uid = game_uid.to_owned();
        async move {
            let native = native_owner(&qq);
            let owner = ww_repo.resolve_owner(&native).await.unwrap();
            let user_id = owner.storage_key();
            kurohead_service
                .import_token_for_user(user_id, &token, Some("DID-MOCK-01"), None)
                .await
                .unwrap();
            let binding = Binding {
                owner_user_id: user_id,
                game_uid: game_uid.clone(),
                server_id: Some("76402e5b20be2c39f095a152090afddc".into()),
                is_default: true,
            };
            let account = Account {
                owner_user_id: user_id,
                kuro_account_id: kuro_uid,
                display_name: None,
            };
            ww_repo
                .bind_account_role(&owner, &account, &binding)
                .await
                .unwrap();
            let target = private_target(&native);
            ww_repo
                .set_stamina_target(
                    &owner,
                    &game_uid,
                    &target,
                    true,
                    now - Duration::minutes(10),
                )
                .await
                .unwrap();
            owner
        }
    };

    let owner_a = setup_stamina_user("stamina_a", "token-user-a", "kuro_ext_A", "100111111").await;
    let owner_b = setup_stamina_user("stamina_b", "token-user-b", "kuro_ext_B", "100222222").await;
    let owner_c = setup_stamina_user("stamina_c", "token-user-c", "kuro_ext_C", "100333333").await;
    let owner_d = setup_stamina_user("stamina_d", "token-user-d", "kuro_ext_D", "100444444").await;
    let owner_e = setup_stamina_user("stamina_e", "token-user-e", "kuro_ext_E", "100555555").await;

    let due_before = ww_repo.due_stamina_jobs(now, None, 32).await.unwrap();
    assert_eq!(due_before.len(), 5);

    // 场景 A：用户 A 在 kurohead 主动退出登录 -> Unauthorized -> 自动暂停体力巡检。
    assert!(
        kurohead_service
            .logout_account(owner_a.storage_key(), "kuro_ext_A")
            .await
            .unwrap()
    );
    // 场景 B：用户 B 命中上游 220 -> kurohead 回收私钥并返回 Unauthorized -> 自动暂停体力巡检。
    let b_row_before = kurohead_repo
        .find_account(owner_b.storage_key(), "kuro_ext_B")
        .await
        .unwrap()
        .unwrap();
    transport.revoke_token("token-user-b");
    // 场景 C：用户 C 命中普通限流（RateLimited）-> 不得误暂停体力巡检。
    transport.rate_limit_token("token-user-c");
    // 场景 D：用户 D 命中上游网络超时（Upstream）-> 不得误暂停体力巡检。
    transport.fail_network_for_token("token-user-d");

    // 执行一轮体力巡检。
    worker.tick_at(now).await.unwrap();

    // 校验 A（主动退登）与 B（220 确认失效）：均已自动暂停。
    assert!(
        ww_repo
            .stamina_job(&owner_a, "100111111")
            .await
            .unwrap()
            .is_none(),
        "kurohead 退登后 wuwann 必须自动暂停对应绑定的体力巡检"
    );
    let b_row_after = kurohead_repo
        .find_account(owner_b.storage_key(), "kuro_ext_B")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(b_row_after.status, KuroAccountStatus::Invalid);
    assert!(
        kurohead_secrets
            .get_private(&b_row_before.token_secret_key)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        ww_repo
            .stamina_job(&owner_b, "100222222")
            .await
            .unwrap()
            .is_none(),
        "kurohead 命中 220 回收后 wuwann 必须自动暂停对应绑定的体力巡检"
    );

    // 校验 C（限流）与 D（网络超时）：凭据保持 active 且体力巡检配置未被误暂停！
    assert!(
        ww_repo
            .stamina_job(&owner_c, "100333333")
            .await
            .unwrap()
            .is_some(),
        "普通限流绝不能误暂停 wuwann 体力巡检"
    );
    assert!(
        ww_repo
            .stamina_job(&owner_d, "100444444")
            .await
            .unwrap()
            .is_some(),
        "普通网络超时绝不能误暂停 wuwann 体力巡检"
    );
    assert_eq!(
        kurohead_repo
            .find_account(owner_c.storage_key(), "kuro_ext_C")
            .await
            .unwrap()
            .unwrap()
            .status,
        KuroAccountStatus::Active
    );
    assert_eq!(
        kurohead_repo
            .find_account(owner_d.storage_key(), "kuro_ext_D")
            .await
            .unwrap()
            .unwrap()
            .status,
        KuroAccountStatus::Active
    );

    // 校验直接调用返回的错误语义区分：B 为 Unauthorized，C 为 RateLimited，D 为 Upstream。
    let err_b = login_service
        .daily_for_owner(&owner_b, "100222222")
        .await
        .unwrap_err();
    assert!(is_kuro_unauthorized(&err_b));
    let err_c = login_service
        .daily_for_owner(&owner_c, "100333333")
        .await
        .unwrap_err();
    assert!(!is_kuro_unauthorized(&err_c));
    assert!(
        err_c
            .downcast_ref::<PluginServiceError>()
            .is_some_and(PluginServiceError::is_rate_limited)
    );
    let err_d = login_service
        .daily_for_owner(&owner_d, "100444444")
        .await
        .unwrap_err();
    assert!(!is_kuro_unauthorized(&err_d));
    assert!(matches!(
        err_d.downcast_ref::<PluginServiceError>(),
        Some(PluginServiceError::Upstream { .. })
    ));

    // 校验 E（正常用户）与站长停用 kurohead 后摘除处理器：返回 ServiceUnavailable 且不误删体力配置。
    assert!(
        ww_repo
            .stamina_job(&owner_e, "100555555")
            .await
            .unwrap()
            .is_some()
    );
    registry.unregister_plugin(KUROHEAD_PLUGIN_ID);
    let err_e = login_service
        .daily_for_owner(&owner_e, "100555555")
        .await
        .unwrap_err();
    assert!(is_kuro_service_unavailable(&err_e));
    assert!(!is_kuro_unauthorized(&err_e));
    assert!(
        ww_repo
            .stamina_job(&owner_e, "100555555")
            .await
            .unwrap()
            .is_some()
    );

    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn joint_kurohead_and_wuwann_single_transaction_account_merge() {
    let host = nuono_storage::test_support::test_db(4).await;
    register_kurohead(&host).await;
    register_wuwann(&host).await;

    let transport = Arc::new(ControllableKuroTransport::default());
    transport.map_token("tk-shared-active", "kuro_shared", "100888888");
    transport.map_token("tk-shared-stale", "kuro_shared", "100888888");
    transport.map_token("tk-shadow-only", "kuro_shadow_only", "100777777");
    transport.map_token("tk-target-only", "kuro_target_only", "100999999");

    let kurohead_repo =
        KuroheadRepository::new(Database::for_plugin(host.clone(), KUROHEAD_PLUGIN_ID));
    let kurohead_secrets = PluginSecretStore::new(host.clone(), KUROHEAD_PLUGIN_ID, vec![]);
    let kurohead_service = Arc::new(KuroheadService::new(
        kurohead_repo.clone(),
        kurohead_secrets,
        transport.clone(),
        Arc::new(StubOverseasTransport),
        "http://127.0.0.1:9923",
    ));
    let registry = PluginServiceRegistry::new();
    registry.register(KUROHEAD_PLUGIN_ID, kurohead_service.clone());

    let ww_repo =
        WwRepository::new(Database::for_plugin(host.clone(), "wuwann")).with_subscriptions(
            nuono_plugin_test::sqlite_subscriptions(host.clone(), "wuwann"),
        );
    let login_service =
        LoginService::new(ww_repo.clone(), KuroheadBusClient::from_registry(registry));

    // 1. 构造占位用户（shadow）与正式注册用户（registered）。
    let shadow_native = native_owner("merge_shadow_8801");
    let shadow_owner = ww_repo.resolve_owner(&shadow_native).await.unwrap();
    let shadow_user_id = shadow_owner.storage_key();

    let registered = host
        .create_user(nuono_storage::db::NewUser {
            username: "joint_merge_target".into(),
            email: None,
            password: TEST_PASSWORD.into(),
            role: "user".into(),
            status: "active".into(),
            email_verified: false,
        })
        .await
        .unwrap();
    let target_user_id = registered.id;
    assert_ne!(shadow_user_id, target_user_id);

    let target_native = NativeOwner::new(
        RuntimeBotRoute::new("telegram", "step3-test", "bot_tg"),
        IdentityRef::new(
            Platform::Telegram,
            IdentityKind::User,
            IdentityScheme::Numeric,
            "778899",
            None::<String>,
        )
        .unwrap(),
    )
    .unwrap();
    let bind_platform = |user_id: i64, owner: &NativeOwner, session_token: &str| {
        let host = host.clone();
        let registered = registered.clone();
        let owner = owner.clone();
        let session_token = session_token.to_owned();
        async move {
            let session_key = format!(
                "auth_session_{:x}",
                Sha256::digest(session_token.as_bytes())
            );
            host.create_session_for_verified_user(
                &registered,
                &session_key,
                Utc::now() + Duration::hours(1),
            )
            .await
            .unwrap();
            let bot = BotIdentity::new(
                "step3-test",
                IdentityRef::new(
                    owner.identity().platform().clone(),
                    IdentityKind::Bot,
                    IdentityScheme::Native,
                    owner.route().bot_self_id.as_str(),
                    None::<String>,
                )
                .unwrap(),
                None,
            )
            .unwrap();
            let issued = host
                .begin_platform_binding(user_id, Some(bot.clone()), &session_token, None)
                .await
                .unwrap();
            assert!(
                host.observe_platform_binding(
                    issued.command.strip_prefix("nuono 绑定 ").unwrap(),
                    &bot,
                    owner.identity()
                )
                .await
                .unwrap()
            );
            let candidate = host
                .platform_binding(user_id, &issued.request.id, &session_token)
                .await
                .unwrap();
            host.confirm_platform_binding_with_claim(
                user_id,
                &candidate.id,
                &session_token,
                candidate.candidate.unwrap().revision.parse().unwrap(),
                candidate.data_claim_digest.as_deref(),
            )
            .await
            .unwrap();
        }
    };
    bind_platform(target_user_id, &target_native, "bind-tg-first").await;
    let target_owner = ww_repo.resolve_owner(&target_native).await.unwrap();
    assert_eq!(target_owner.storage_key(), target_user_id);

    // 2. 分别向 kurohead 与 wuwann 写入冲突 + 独有数据。
    kurohead_service
        .import_token_for_user(target_user_id, "tk-shared-stale", Some("DID-OLD"), None)
        .await
        .unwrap();
    kurohead_repo
        .mark_account_invalid(target_user_id, "kuro_shared")
        .await
        .unwrap();
    kurohead_service
        .import_token_for_user(target_user_id, "tk-target-only", Some("DID-TGT"), None)
        .await
        .unwrap();
    kurohead_service
        .import_token_for_user(shadow_user_id, "tk-shared-active", Some("DID-NEW"), None)
        .await
        .unwrap();
    kurohead_service
        .import_token_for_user(shadow_user_id, "tk-shadow-only", Some("DID-SHD"), None)
        .await
        .unwrap();

    ww_repo
        .upsert_binding(
            &target_owner,
            &Binding {
                owner_user_id: target_user_id,
                game_uid: "100888888".into(),
                server_id: Some("76402e5b20be2c39f095a152090afddc".into()),
                is_default: true,
            },
        )
        .await
        .unwrap();
    ww_repo
        .bind_account_role(
            &target_owner,
            &Account {
                owner_user_id: target_user_id,
                kuro_account_id: "kuro_target_only".into(),
                display_name: None,
            },
            &Binding {
                owner_user_id: target_user_id,
                game_uid: "100999999".into(),
                server_id: Some("76402e5b20be2c39f095a152090afddc".into()),
                is_default: false,
            },
        )
        .await
        .unwrap();

    ww_repo
        .bind_account_role(
            &shadow_owner,
            &Account {
                owner_user_id: shadow_user_id,
                kuro_account_id: "kuro_shared".into(),
                display_name: None,
            },
            &Binding {
                owner_user_id: shadow_user_id,
                game_uid: "100888888".into(),
                server_id: Some("76402e5b20be2c39f095a152090afddc".into()),
                is_default: true,
            },
        )
        .await
        .unwrap();
    ww_repo
        .bind_account_role(
            &shadow_owner,
            &Account {
                owner_user_id: shadow_user_id,
                kuro_account_id: "kuro_shadow_only".into(),
                display_name: None,
            },
            &Binding {
                owner_user_id: shadow_user_id,
                game_uid: "100777777".into(),
                server_id: Some("76402e5b20be2c39f095a152090afddc".into()),
                is_default: false,
            },
        )
        .await
        .unwrap();
    let shadow_target = private_target(&shadow_native);
    ww_repo
        .set_stamina_target(&shadow_owner, "100777777", &shadow_target, true, Utc::now())
        .await
        .unwrap();

    // 3. 在同一宿主事务内触发分支 C 合并，同时驱动 KuroheadMergeParticipant 与 wuwann IdentityParticipant。
    bind_platform(target_user_id, &shadow_native, "joint-branch-c").await;

    // 4. 核验 kurohead：源占位清空，目标拥有 3 条去重记录且 kuro_shared 为 active 胜出方。
    assert!(
        kurohead_repo
            .list_accounts(shadow_user_id)
            .await
            .unwrap()
            .is_empty()
    );
    let merged_kuro = kurohead_repo.list_accounts(target_user_id).await.unwrap();
    assert_eq!(merged_kuro.len(), 3);
    assert_eq!(
        merged_kuro
            .iter()
            .find(|a| a.kuro_user_id == "kuro_shared")
            .unwrap()
            .status,
        KuroAccountStatus::Active
    );

    // 5. 核验 wuwann：合并后目标拥有 3 条唯一绑定、仅 1 个默认项，且外部 kuro_account_id 锚点直接打通 kurohead 查询！
    let merged_owner = ww_repo.resolve_owner(&shadow_native).await.unwrap();
    assert_eq!(merged_owner.storage_key(), target_user_id);
    let merged_bindings = ww_repo.bindings_for_owner(&merged_owner).await.unwrap();
    assert_eq!(merged_bindings.len(), 3);
    assert_eq!(
        merged_bindings.iter().filter(|b| b.is_default).count(),
        1,
        "合并后必须仅保留唯一一个默认绑定"
    );
    let winner = ww_repo
        .bound_account(&merged_owner, "100888888")
        .await
        .unwrap()
        .expect("去重后 100888888 应保留外部 kuro_shared 锚点");
    assert!(winner.verified);
    assert_eq!(winner.account.kuro_account_id, "kuro_shared");

    // 6. 端到端验证：合并后直接用目标账号查体力，能无缝通过宿主通用总线调用 kurohead 返回最新有效数据！
    let daily = login_service
        .daily_for_owner(&merged_owner, "100888888")
        .await
        .unwrap()
        .expect("合并后通过 kurohead 总线查询体力必须成功");
    assert_eq!(daily.energy_current, Some(180));
    assert_eq!(daily.energy_total, Some(240));

    // 7. 核验宿主统一订阅（stamina）已随账号合并自动归属目标账号。
    assert!(
        ww_repo
            .stamina_target_enabled(&merged_owner, "100777777", &shadow_target)
            .await
            .unwrap(),
        "账号合并后原占位账号的体力订阅必须自动归属到合并目标账号"
    );

    host.shutdown().await.unwrap();
}

struct StubAnnouncementSource {
    items: Mutex<Vec<wuwann::integrations::kuro::AnnouncementSummary>>,
}

#[async_trait]
impl AnnouncementSource for StubAnnouncementSource {
    fn current_key(&self) -> anyhow::Result<String> {
        Ok("stub-official".into())
    }

    async fn list(
        &self,
        _source_key: &str,
        _fresh: bool,
    ) -> anyhow::Result<Vec<wuwann::integrations::kuro::AnnouncementSummary>> {
        Ok(self.items.lock().unwrap().clone())
    }

    async fn detail(
        &self,
        _source_key: &str,
        post_id: &str,
    ) -> anyhow::Result<wuwann::integrations::kuro::AnnouncementDetail> {
        Ok(wuwann::integrations::kuro::AnnouncementDetail {
            post_id: post_id.into(),
            title: format!("公告 {post_id}"),
            published_at: Some(Utc::now()),
            blocks: Vec::new(),
            cover_urls: Vec::new(),
        })
    }
}

struct StubAnnouncementRenderer;

#[async_trait]
impl wuwann::ann::AnnouncementRenderer for StubAnnouncementRenderer {
    async fn list(
        &self,
        _items: &[wuwann::integrations::kuro::AnnouncementSummary],
    ) -> anyhow::Result<Vec<u8>> {
        Ok(vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
    }

    async fn detail(
        &self,
        _detail: &wuwann::integrations::kuro::AnnouncementDetail,
    ) -> anyhow::Result<Vec<Vec<u8>>> {
        Ok(vec![vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]])
    }
}

#[tokio::test]
async fn wuwann_framework_subscriptions_announcements_and_binding_cleanup() {
    use nuono_plugin::{SubscriptionQuery, SubscriptionRequest, SubscriptionTarget};
    use wuwann::{
        ann::AnnouncementWorker,
        database::{TOPIC_ANNOUNCEMENT, TOPIC_STAMINA},
        integrations::kuro::AnnouncementSummary,
    };

    let host = nuono_storage::test_support::test_db(4).await;
    register_wuwann(&host).await;
    let subscriptions = nuono_plugin_test::sqlite_subscriptions(host.clone(), "wuwann");
    let ww_repo = WwRepository::new(Database::for_plugin(host.clone(), "wuwann"))
        .with_subscriptions(subscriptions.clone());

    let route_a = RuntimeBotRoute::new("onebot", "ann-a", "10001");
    let route_b = RuntimeBotRoute::new("onebot", "ann-b", "10002");
    let admin = NativeOwner::new(
        route_a.clone(),
        IdentityRef::new(
            Platform::OneBot,
            IdentityKind::User,
            IdentityScheme::Native,
            "80001",
            None::<String>,
        )
        .unwrap(),
    )
    .unwrap();
    let owner = ww_repo.resolve_owner(&admin).await.unwrap();
    let group_a = NativeNotificationTarget {
        route: route_a.clone(),
        target: DeliveryTarget::conversation(
            ConversationRef::group(
                IdentityRef::new(
                    Platform::OneBot,
                    IdentityKind::Group,
                    IdentityScheme::Native,
                    "70001",
                    None::<String>,
                )
                .unwrap(),
            )
            .unwrap(),
        )
        .unwrap(),
    };

    let t0 = Utc::now();
    // 群 A 模拟聊天指令携带 native_target 订阅；群 B 模拟后台面板一键开关（不携带 data_json）。
    let (target_a, conv_a) = group_a.to_subscription_target().unwrap();
    let mut req_a = SubscriptionRequest::for_group(TOPIC_ANNOUNCEMENT, target_a)
        .unwrap()
        .data(json!({
            "source_key": "stub-official",
            "start_seq": 0,
            "native_target": group_a,
        }))
        .unwrap();
    if let Some(conv) = conv_a {
        req_a = req_a.conversation(conv);
    }
    subscriptions.subscribe(req_a).await.unwrap();
    let target_b = SubscriptionTarget::group("onebot", "", "70002").with_preferred_route(&route_b);
    subscriptions
        .subscribe(SubscriptionRequest::for_group(TOPIC_ANNOUNCEMENT, target_b).unwrap())
        .await
        .unwrap();

    let source = Arc::new(StubAnnouncementSource {
        items: Mutex::new(vec![AnnouncementSummary {
            event_id: "100".into(),
            post_id: "100".into(),
            event_type: 1,
            title: "基线公告".into(),
            published_at: Some(t0),
            cover_url: None,
        }]),
    });
    let renderer = Arc::new(StubAnnouncementRenderer);

    let bot_both = TestBot::new();
    bot_both.connect_route(route_a.clone());
    bot_both.connect_route(route_b.clone());
    let worker_both = AnnouncementWorker::new(
        ww_repo.clone(),
        source.clone(),
        renderer.clone(),
        bot_both.bot().clone(),
        None,
    );

    // 首次巡检仅建基线，两个群均不补发旧公告。
    worker_both.tick_at(t0).await.unwrap();
    bot_both.assert_no_actions();

    // 发现新公告 101：聊天订阅的群 A 与后台一键订阅的群 B 均成功收到并推进宿主游标。
    let t1 = t0 + Duration::minutes(15);
    source.items.lock().unwrap().push(AnnouncementSummary {
        event_id: "101".into(),
        post_id: "101".into(),
        event_type: 1,
        title: "版本更新公告".into(),
        published_at: Some(t1),
        cover_url: None,
    });
    worker_both.tick_at(t1).await.unwrap();
    assert_eq!(bot_both.sent_messages().len(), 2);
    let rows = subscriptions
        .list_all(SubscriptionQuery::for_topic(TOPIC_ANNOUNCEMENT))
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter().all(
            |r| r.delivery_cursor.as_deref() == Some("101") && r.last_delivered_at_ms.is_some()
        ),
        "两个订阅群均应记录最新公告游标与投递时间"
    );

    // 断开群 B 路由，再发新公告 102：群 A 成功推进游标，群 B 记录宿主失败计数与错误信息。
    let bot_only_a = TestBot::new();
    bot_only_a.connect_route(route_a.clone());
    let worker_only_a = AnnouncementWorker::new(
        ww_repo.clone(),
        source.clone(),
        renderer,
        bot_only_a.bot().clone(),
        None,
    );
    let t2 = t1 + Duration::minutes(15);
    source.items.lock().unwrap().push(AnnouncementSummary {
        event_id: "102".into(),
        post_id: "102".into(),
        event_type: 1,
        title: "活动预告".into(),
        published_at: Some(t2),
        cover_url: None,
    });
    worker_only_a.tick_at(t2).await.unwrap();
    assert_eq!(bot_only_a.sent_messages().len(), 1);
    let after_partial = subscriptions
        .list_all(SubscriptionQuery::for_topic(TOPIC_ANNOUNCEMENT))
        .await
        .unwrap();
    let row_a = after_partial
        .iter()
        .find(|r| r.target.native_target_id == "70001")
        .unwrap();
    let row_b = after_partial
        .iter()
        .find(|r| r.target.native_target_id == "70002")
        .unwrap();
    assert_eq!(row_a.delivery_cursor.as_deref(), Some("102"));
    assert_eq!(row_a.consecutive_failures, 0);
    assert_eq!(row_b.delivery_cursor.as_deref(), Some("101"));
    assert!(row_b.consecutive_failures >= 1);
    assert!(row_b.last_error.is_some());

    // 验证角色解绑会同时清理 wuwa_group_members 与宿主 stamina 订阅。
    let role_uid = "100666777";
    let server_id = "76402e5b20be2c39f095a152090afddc";
    ww_repo
        .bind_account_role(
            &owner,
            &Account {
                owner_user_id: owner.storage_key(),
                kuro_account_id: "kuro_cleanup_1".into(),
                display_name: None,
            },
            &Binding {
                owner_user_id: owner.storage_key(),
                game_uid: role_uid.into(),
                server_id: Some(server_id.into()),
                is_default: true,
            },
        )
        .await
        .unwrap();
    ww_repo
        .join_group_binding(&owner, role_uid, &group_a)
        .await
        .unwrap();
    let pm = private_target(&admin);
    ww_repo
        .set_stamina_target(&owner, role_uid, &pm, true, t2)
        .await
        .unwrap();
    assert_eq!(
        ww_repo.own_group_uids(&owner, &group_a).await.unwrap(),
        vec![role_uid]
    );
    assert!(
        ww_repo
            .stamina_target_enabled(&owner, role_uid, &pm)
            .await
            .unwrap()
    );

    ww_repo
        .delete_binding_on_server(&owner, role_uid, Some(server_id))
        .await
        .unwrap();
    assert!(
        ww_repo
            .own_group_uids(&owner, &group_a)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        subscriptions
            .list_all(SubscriptionQuery::for_topic(TOPIC_STAMINA))
            .await
            .unwrap()
            .is_empty()
    );

    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn overseas_login_syncs_roles_queries_daily_profile_and_exports_in_private_only() {
    use nuono_plugin::domain::{DomainEvent, DomainEventKind, DomainMessage};
    use nuono_plugin::{CommandHandler, Event, MatchData};
    use nuono_plugin_test::{platform_group_event, platform_private_event};
    use wuwann::baseinfo::BoundRoleService;
    use wuwann::bind::ExportTokenCommandHandler;

    let host = nuono_storage::test_support::test_db(4).await;
    register_kurohead(&host).await;
    register_wuwann(&host).await;

    let kuro_repo = KuroheadRepository::new(Database::for_plugin(host.clone(), KUROHEAD_PLUGIN_ID));
    let kuro_secrets = PluginSecretStore::new(host.clone(), KUROHEAD_PLUGIN_ID, vec![]);
    let kuro_service = Arc::new(KuroheadService::new(
        kuro_repo.clone(),
        kuro_secrets,
        Arc::new(ControllableKuroTransport::default()),
        Arc::new(StubOverseasTransport),
        "https://login.example.com",
    ));
    let registry = PluginServiceRegistry::new();
    registry.register(KUROHEAD_PLUGIN_ID, kuro_service.clone());

    let ww_repo =
        WwRepository::new(Database::for_plugin(host.clone(), "wuwann")).with_subscriptions(
            nuono_plugin_test::sqlite_subscriptions(host.clone(), "wuwann"),
        );
    let login_service = Arc::new(LoginService::new(
        ww_repo.clone(),
        KuroheadBusClient::from_registry(registry),
    ));

    let owner = ww_repo
        .resolve_owner(&native_owner("990077"))
        .await
        .unwrap();
    let (ticket, _, _) = kuro_repo
        .get_or_create_login_ticket(owner.storage_key(), Some(KuroGame::WutheringWaves), None)
        .await
        .unwrap();
    let outcome = kuro_service
        .complete_overseas_login(&ticket, "global@example.com", "my-pass", None)
        .await
        .unwrap();
    assert!(matches!(outcome, OverseasWebLoginOutcome::Completed(_)));

    let route = RuntimeBotRoute::new("onebot", "bot-os", "10000");
    let actor = IdentityRef::new(
        Platform::OneBot,
        IdentityKind::User,
        IdentityScheme::Native,
        "990077",
        None::<String>,
    )
    .unwrap();
    let bot_id = BotIdentity::new(
        &route.instance_id,
        IdentityRef::new(
            Platform::OneBot,
            IdentityKind::Bot,
            IdentityScheme::Native,
            &route.bot_self_id,
            None::<String>,
        )
        .unwrap(),
        None,
    )
    .unwrap();
    let now = Utc::now();

    let mut raw_pm = platform_private_event("onebot", "10000", "990077", "msg-pm-1", "ww获取token");
    raw_pm["route"] = serde_json::to_value(&route).unwrap();
    let pm_domain = DomainEvent::new(
        "evt-pm-1",
        now,
        now,
        bot_id.clone(),
        Some(actor.clone()),
        Some(ConversationRef::direct(actor.clone(), None).unwrap()),
        DomainEventKind::Message(
            DomainMessage::new("msg-pm-1", vec![], actor.clone(), Value::Null).unwrap(),
        ),
        Value::Null,
    )
    .unwrap();
    let pm_event = Event::with_domain(&raw_pm, Some(&pm_domain));
    let pm_target = NativeNotificationTarget::from_event(&pm_event).unwrap();

    // 1. 首次查询每日体力：自动从 kurohead 同步国际服 Asia 与 America 两个角色，并直接返回体力/活跃度/电台与补充账户信息。
    let presentation = login_service
        .daily_presentation_for_owner(&owner, None, &pm_target)
        .await
        .unwrap()
        .expect("国际服登录后必须自动同步并返回每日便笺");
    assert_eq!(presentation.daily.energy_current, Some(238));
    assert_eq!(presentation.daily.liveness_current, Some(100));
    assert_eq!(presentation.daily.battle_pass[0].current, Some(60));
    assert_eq!(presentation.account.store_energy, Some(300));
    assert_eq!(presentation.account.weekly_instance_count, Some(1));

    let bindings = ww_repo.bindings_for_owner(&owner).await.unwrap();
    assert_eq!(bindings.len(), 2, "国际服跨区角色应全部自动同步");
    let servers: std::collections::BTreeSet<_> = bindings
        .iter()
        .filter_map(|b| b.server_id.as_deref())
        .collect();
    assert_eq!(
        servers,
        std::collections::BTreeSet::from(["america", "asia"]),
        "国际服区服标识应统一规范为小写"
    );

    // 2. 查询基础信息简卡（role_detail）成功返回等级、世界等级与体力。
    let detail = login_service
        .default_role_for_event(&pm_event)
        .await
        .unwrap()
        .expect("国际服角色简卡查询必须成功");
    assert_eq!(detail.level, 80);
    assert_eq!(detail.world_level, 8);
    assert_eq!(detail.energy_current, Some(238));

    // 3. `ww获取token` 私聊成功导出 auto_token, did；群聊直接拒绝防泄露。
    let export_handler =
        ExportTokenCommandHandler::new(Arc::new(Mutex::new(Some(login_service.clone()))));
    let pm_bot = TestBot::new().in_private(990077);
    export_handler
        .handle(pm_bot.bot(), &pm_event, MatchData::default())
        .await
        .unwrap();
    let pm_reply = pm_bot.sent_texts().join("\n");
    assert!(
        pm_reply.contains("os_auto_token_secret"),
        "私聊应导出国际服 auto_token：{pm_reply}"
    );
    assert!(!pm_reply.contains("my-pass"), "绝不能包含或泄露用户密码");

    let mut raw_group = platform_group_event(
        "onebot",
        "10000",
        "990077",
        "88888",
        "msg-grp-1",
        "ww获取token",
    );
    raw_group["route"] = serde_json::to_value(&route).unwrap();
    let group_id = IdentityRef::new(
        Platform::OneBot,
        IdentityKind::Group,
        IdentityScheme::Native,
        "88888",
        None::<String>,
    )
    .unwrap();
    let group_domain = DomainEvent::new(
        "evt-grp-1",
        now,
        now,
        bot_id,
        Some(actor.clone()),
        Some(ConversationRef::group(group_id).unwrap()),
        DomainEventKind::Message(
            DomainMessage::new("msg-grp-1", vec![], actor, Value::Null).unwrap(),
        ),
        Value::Null,
    )
    .unwrap();
    let group_event = Event::with_domain(&raw_group, Some(&group_domain));
    let group_bot = TestBot::new().in_group(88888);
    export_handler
        .handle(group_bot.bot(), &group_event, MatchData::default())
        .await
        .unwrap();
    let group_reply = group_bot.sent_texts().join("\n");
    assert!(
        !group_reply.contains("os_auto_token_secret"),
        "群聊严禁输出凭据：{group_reply}"
    );
    assert!(group_reply.contains("私聊"));

    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn overseas_pcap_and_card_ocr_unify_into_main_panel_tables() {
    use async_trait::async_trait;
    use nuono_plugin::PluginTaskScope;
    use wuwann::card_import::{
        model::{CardDraft, DraftWeapon, Field, ImportStat, StatId, StatUnit},
        service::CardImportService,
        store::{ImportOrigin, ImportScope},
    };
    use wuwann::catalog::Catalog;
    use wuwann::charinfo::{
        lookup::{PanelLookup, PanelRegion, PanelSelector},
        scoring::ScoringArchive,
    };
    use wuwann::database::PanelDataSource;
    use wuwann::pcap::{PcapParserTransport, PcapService};

    struct StubPcapTransport;

    #[async_trait]
    impl PcapParserTransport for StubPcapTransport {
        async fn parse_file(
            &self,
            _api_url: &str,
            _filename: &str,
            _bytes: Vec<u8>,
        ) -> anyhow::Result<Value> {
            Ok(json!({
                "data": {
                    "BasicInfoNotify": {
                        "id": 700555666,
                        "attributes": [
                            {"key": 0, "int32_value": 80},
                            {"key": 7, "string_value": "AsiaRover"},
                            {"key": 11, "int32_value": 8}
                        ]
                    },
                    "PbGetRoleListNotify": {
                        "role_list": [
                            {
                                "role_id": 1304,
                                "level": 90,
                                "breakthrough": 6,
                                "resonant_chain_group_index": 2,
                                "skills": [
                                    {"key": 1001201, "value": 8},
                                    {"key": 1001202, "value": 10},
                                    {"key": 1001203, "value": 10},
                                    {"key": 1001206, "value": 10},
                                    {"key": 1001207, "value": 6}
                                ]
                            }
                        ]
                    },
                    "WeaponItemResponse": {
                        "weapon_item_list": [
                            {
                                "id": 21010026,
                                "incr_id": 101,
                                "weapon_level": 90,
                                "weapon_breach": 6,
                                "weapon_reson_level": 1,
                                "role_id": 1304
                            }
                        ]
                    },
                    "PhantomItemResponse": {
                        "equip_info": [
                            {"role_id": 1304, "phantom_item_incr_id": [5001, 0, 0, 0, 0]}
                        ],
                        "phantom_item_list": [
                            {
                                "incr_id": 5001,
                                "id": 60000015,
                                "fetter_group_id": 3,
                                "phantom_level": 25,
                                "phantom_main_prop": [
                                    {"phantom_prop_id": 5001, "value": 2200},
                                    {"phantom_prop_id": 50001, "value": 150}
                                ],
                                "phantom_sub_prop": [
                                    {"phantom_prop_id": 11, "value": 870}
                                ]
                            }
                        ]
                    }
                }
            }))
        }
    }

    let host = nuono_storage::test_support::test_db(4).await;
    register_wuwann(&host).await;
    let db = Database::for_plugin(host.clone(), "wuwann");
    let repo = WwRepository::new(db.clone());
    let catalog = Catalog::bundled().unwrap();
    let scoring = ScoringArchive::bundled(&catalog).unwrap();
    let tasks = Arc::new(PluginTaskScope::new("test-pcap-ocr"));

    let owner = repo.resolve_owner(&native_owner("778899")).await.unwrap();

    // 1. 通过一次性链接上传 PCAP，自动按 7 开头 UID 识别为 asia 区并写入 wuwa_characters + wuwa_character_echoes 主表。
    let pcap_service = PcapService::with_transport(
        db.clone(),
        repo.clone(),
        catalog.clone(),
        nuono_plugin::PluginHttpClient::new(),
        Arc::new(StubPcapTransport),
        tasks.clone(),
        None,
    );
    let first_link = pcap_service.create_upload_url(&owner, None).await.unwrap();
    assert!(!first_link.reused);
    assert!(!first_link.url.contains("?ticket="));
    // 10 分钟有效期内未失败时应直接复用原短链接。
    let reused_link = pcap_service.create_upload_url(&owner, None).await.unwrap();
    assert!(reused_link.reused);
    assert_eq!(reused_link.url, first_link.url);
    let ticket = first_link
        .url
        .rsplit("/api/plugin/wuwann/pcap/")
        .next()
        .unwrap()
        .to_owned();
    assert_eq!(ticket.len(), 12);
    // 明确拒绝 .pcapng（上游解析不支持），同时保留有效票据允许用户重选 .pcap。
    let pcapng_err = pcap_service
        .process_upload(&ticket, "bad.pcapng", vec![0x0a, 0x0d, 0x0d, 0x0a], None)
        .await
        .unwrap_err()
        .to_string();
    assert!(pcapng_err.contains(".pcapng"));

    let outcome = pcap_service
        .process_upload(&ticket, "session.pcap", vec![0xd4, 0xc3, 0xb2, 0xa1], None)
        .await
        .unwrap();
    assert_eq!(outcome.uid, "700555666");
    assert_eq!(outcome.server_id, "asia");
    assert_eq!(outcome.total_characters, 1);
    assert_eq!(outcome.updated_characters, 1);

    // 私聊/直传文件入口复用同一解析与落库逻辑，且重复导入同一抓包识别为无变化。
    let direct_outcome = pcap_service
        .process_direct_file(&owner, "direct.pcap", vec![0xd4, 0xc3, 0xb2, 0xa1])
        .await
        .unwrap();
    assert_eq!(direct_outcome.uid, "700555666");
    assert_eq!(direct_outcome.unchanged_characters, 1);

    // 一次性票据使用后立即失效，防重放。
    assert!(
        pcap_service
            .process_upload(&ticket, "session.pcap", vec![1, 2, 3], None)
            .await
            .is_err()
    );

    // 2. 确认卡片 OCR 导入另一角色（散华 1102）并落入同一国际服绑定主表，同时保留已有 PCAP 角色（今汐 1304）。
    let card_service = CardImportService::new(db.clone(), catalog.clone(), scoring);
    let mut draft_card = CardDraft {
        uid: Field::confirmed("700555666".into()),
        character_id: Field::confirmed(1102),
        character_level: Field::confirmed(90),
        chain: Field::confirmed(6),
        weapon: DraftWeapon {
            id: Field::confirmed(21020011),
            level: Field::confirmed(90),
            breach: Field::confirmed(6),
            rank: Field::confirmed(5),
        },
        ..CardDraft::default()
    };
    draft_card.echoes[0].id = Field::confirmed(390070051);
    draft_card.echoes[0].sonata_id = Field::confirmed(3);
    draft_card.echoes[0].cost = Field::confirmed(1);
    draft_card.echoes[0].level = Field::confirmed(25);
    draft_card.echoes[0].main_stats = Field::confirmed(vec![ImportStat {
        id: StatId::Atk,
        value: 18.0,
        unit: StatUnit::Percent,
    }]);
    let draft = card_service
        .create_draft(
            &owner,
            draft_card,
            ImportOrigin {
                source: "discord_card".into(),
                image_sha256: "a".repeat(64),
                ocr_provider: "paddle".into(),
            },
        )
        .await
        .unwrap();
    card_service
        .confirm_draft(
            &owner,
            &draft.id,
            draft.revision,
            ImportScope {
                region: "global".into(),
                server: "asia".into(),
                uid: "700555666".into(),
                character_id: 1102,
                source: "discord_card".into(),
            },
        )
        .await
        .unwrap();

    // 3. 验证主表列表同时包含 PCAP 角色与 OCR 角色，且各自 panel_source 准确隔离。
    let binding = repo
        .binding_for_owner_on_server(&owner, "700555666", Some("asia"))
        .await
        .unwrap()
        .expect("应已自动建立国际服主表绑定");
    let page = repo
        .cached_roster_page(&owner, &binding, 1, 8)
        .await
        .unwrap();
    assert_eq!(page.total, 2, "主表应同时保留 PCAP 今汐 与 OCR 散华");

    let lookup = PanelLookup::new(repo.clone());
    let jinhsi = lookup
        .find(
            &owner,
            &[1304],
            &PanelSelector {
                source: Some(PanelRegion::Global),
                server: Some("asia".into()),
                uid: None,
            },
        )
        .await
        .unwrap();
    let jinhsi_snap = jinhsi
        .single()
        .and_then(|c| c.snapshot.as_ref())
        .expect("统一查询应命中主表中的 PCAP 今汐面板");
    assert_eq!(jinhsi_snap.source, PanelDataSource::Pcap);
    assert_eq!(jinhsi_snap.detail.role.role_name, "今汐");

    let sanhua = lookup
        .find(
            &owner,
            &[1102],
            &PanelSelector {
                source: Some(PanelRegion::Global),
                server: Some("asia".into()),
                uid: None,
            },
        )
        .await
        .unwrap();
    let sanhua_snap = sanhua
        .single()
        .and_then(|c| c.snapshot.as_ref())
        .expect("统一查询应命中主表中的 OCR 散华面板");
    assert_eq!(sanhua_snap.source, PanelDataSource::CardOcr);
    assert_eq!(sanhua_snap.detail.role.role_name, "散华");

    // 4. 删除今汐面板后，直接从最新 PCAP 基准快照一键复原（无需重新抓包上传）。
    let deleted = repo
        .delete_character_snapshots_on_server(&owner, "700555666", Some("asia"), Some(&[1304]))
        .await
        .unwrap();
    assert_eq!(deleted, 1);
    assert!(
        lookup
            .find(
                &owner,
                &[1304],
                &PanelSelector {
                    source: Some(PanelRegion::Global),
                    server: Some("asia".into()),
                    uid: None,
                },
            )
            .await
            .unwrap()
            .candidates
            .is_empty(),
        "删除后主表不应再返回今汐面板"
    );
    let restored = pcap_service
        .restore_from_baseline(&owner, "700555666", "asia", Some(&[1304]))
        .await
        .unwrap()
        .expect("应命中已保存的 PCAP 基准快照");
    assert_eq!(restored.updated, vec![1304]);
    let restored_jinhsi = lookup
        .find(
            &owner,
            &[1304],
            &PanelSelector {
                source: Some(PanelRegion::Global),
                server: Some("asia".into()),
                uid: None,
            },
        )
        .await
        .unwrap();
    let restored_snap = restored_jinhsi
        .single()
        .and_then(|c| c.snapshot.as_ref())
        .expect("复原后主表应立刻恢复今汐 PCAP 面板");
    assert_eq!(restored_snap.source, PanelDataSource::Pcap);
    assert_eq!(restored_snap.detail.role.role_name, "今汐");

    tasks.shutdown().await;
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn kurohead_base_url_drives_short_links_and_ten_minute_reuse_across_wuwann() {
    use nuono_plugin::PluginTaskScope;
    use wuwann::gachalog::{GachaService, cloud::CloudGachaService};
    use wuwann::integrations::kuro::{GachaClient, HttpGachaTransport};
    use wuwann::pcap::PcapService;
    use wuwann::utils::catalog::Catalog;

    let host = nuono_storage::test_support::test_db(4).await;
    register_kurohead(&host).await;
    register_wuwann(&host).await;

    let kuro_repo = KuroheadRepository::new(Database::for_plugin(host.clone(), KUROHEAD_PLUGIN_ID));
    let kuro_secrets = PluginSecretStore::new(host.clone(), KUROHEAD_PLUGIN_ID, vec![]);
    let kuro_service = Arc::new(KuroheadService::new(
        kuro_repo,
        kuro_secrets,
        Arc::new(ControllableKuroTransport::default()),
        Arc::new(StubOverseasTransport),
        "https://nuono.win/",
    ));
    let registry = PluginServiceRegistry::new();
    registry.register(KUROHEAD_PLUGIN_ID, kuro_service);

    let ww_db = Database::for_plugin(host.clone(), "wuwann");
    let ww_repo = WwRepository::new(ww_db.clone());
    let kurohead_bus = KuroheadBusClient::from_registry(registry);
    let owner = ww_repo
        .resolve_owner(&native_owner("908877"))
        .await
        .unwrap();

    // 1. ww登录直接通过 KuroHead 签发短链，并遵循 10 分钟复用。
    let first_ww = kurohead_bus
        .create_ww_login_url(owner.storage_key(), None)
        .await
        .unwrap();
    assert!(
        first_ww
            .url
            .starts_with("https://nuono.win/api/plugin/kurohead/i/"),
        "应使用 KuroHead 配置的统一域名和短路径，实际为: {}",
        first_ww.url
    );
    assert!(!first_ww.reused);
    assert_eq!(
        first_ww
            .url
            .strip_prefix("https://nuono.win/api/plugin/kurohead/i/")
            .unwrap()
            .len(),
        12
    );
    let second_ww = kurohead_bus
        .create_ww_login_url(owner.storage_key(), None)
        .await
        .unwrap();
    assert!(second_ww.reused);
    assert_eq!(second_ww.url, first_ww.url);

    // 2. ww抽卡登录自动复用 KuroHead 域名，10 分钟内复用原短链。
    let ww_secrets = PluginSecretStore::new(host.clone(), "wuwann", vec![]);
    let http = PluginHttpClient::new();
    let tasks = Arc::new(PluginTaskScope::new("test-kurohead-base-url"));
    let gacha = GachaService::new(
        ww_repo.clone(),
        Arc::new(GachaClient::new(Arc::new(
            HttpGachaTransport::with_http(&http).unwrap(),
        ))),
        tasks.clone(),
    );
    let cloud = Arc::new(
        (*CloudGachaService::new(
            ww_db.clone(),
            ww_secrets,
            ww_repo.clone(),
            gacha,
            http.clone(),
        ))
        .clone()
        .with_kurohead(kurohead_bus.clone()),
    );
    let cloud_first = cloud
        .create_login_url(owner.native(), None, None)
        .await
        .unwrap();
    assert!(
        cloud_first
            .url
            .starts_with("https://nuono.win/api/plugin/wuwann/gacha/"),
        "云鸣潮抽卡登录应继承 KuroHead 反代域名，实际为: {}",
        cloud_first.url
    );
    assert!(!cloud_first.reused);
    let cloud_second = cloud
        .create_login_url(owner.native(), None, None)
        .await
        .unwrap();
    assert!(cloud_second.reused);
    assert_eq!(cloud_second.url, cloud_first.url);

    // 3. ww上传pcap 同样继承 KuroHead 反代域名，并在上传失败后重发指令自动换新短链。
    let catalog = Catalog::bundled().unwrap();
    let pcap = Arc::new(
        (*PcapService::new(ww_db, ww_repo, catalog, http, tasks.clone(), None))
            .clone()
            .with_kurohead(kurohead_bus),
    );
    let pcap_first = pcap.create_upload_url(&owner, None).await.unwrap();
    assert!(
        pcap_first
            .url
            .starts_with("https://nuono.win/api/plugin/wuwann/pcap/"),
        "PCAP 上传页应继承 KuroHead 反代域名，实际为: {}",
        pcap_first.url
    );
    assert!(!pcap_first.reused);
    let pcap_ticket = pcap_first
        .url
        .strip_prefix("https://nuono.win/api/plugin/wuwann/pcap/")
        .unwrap()
        .to_owned();
    assert_eq!(pcap_ticket.len(), 12);

    // 模拟一次非法文件上传失败后，再打指令应自动作废旧票据并签发新链接。
    assert!(
        pcap.process_upload(&pcap_ticket, "bad.pcapng", vec![1, 2, 3, 4], None)
            .await
            .is_err()
    );
    let pcap_rotated = pcap.create_upload_url(&owner, None).await.unwrap();
    assert!(!pcap_rotated.reused);
    assert_ne!(pcap_rotated.url, pcap_first.url);
    assert!(
        pcap.load_ticket(&pcap_ticket).await.is_err(),
        "换新后的旧上传短链应已立即作废"
    );

    tasks.shutdown().await;
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn kurohead_login_auto_refreshes_and_delivers_roster_card() {
    use nuono_plugin::{EventBus, PluginTaskScope};
    use wuwann::bind::PostLoginRefreshHandler;
    use wuwann::charinfo::PanelService;
    use wuwann::graphics::CardRenderer;
    use wuwann::utils::hot_data::RuntimeData;

    let host = nuono_storage::test_support::test_db(4).await;
    register_kurohead(&host).await;
    register_wuwann(&host).await;

    let transport = Arc::new(ControllableKuroTransport::default());
    transport.map_token("tk-auto-refresh", "kuro_auto_01", "100889900");

    let event_bus = Arc::new(EventBus::new());
    let kuro_tasks = Arc::new(PluginTaskScope::new("test-kuro-post-login"));
    let ww_tasks = Arc::new(PluginTaskScope::new("test-ww-post-login"));

    let kuro_repo = KuroheadRepository::new(Database::for_plugin(host.clone(), KUROHEAD_PLUGIN_ID));
    let kuro_secrets = PluginSecretStore::new(host.clone(), KUROHEAD_PLUGIN_ID, vec![]);
    let kuro_service = Arc::new(
        KuroheadService::new(
            kuro_repo,
            kuro_secrets,
            transport.clone(),
            Arc::new(StubOverseasTransport),
            "https://nuono.win",
        )
        .with_event_bus(event_bus.clone(), kuro_tasks.clone()),
    );
    let registry = PluginServiceRegistry::new();
    registry.register(KUROHEAD_PLUGIN_ID, kuro_service.clone());

    let ww_db = Database::for_plugin(host.clone(), "wuwann");
    let ww_repo = WwRepository::new(ww_db);
    let kurohead_bus = KuroheadBusClient::from_registry(registry);
    let login_svc = Arc::new(LoginService::new(ww_repo.clone(), kurohead_bus.clone()));
    let runtime_data = RuntimeData::bundled().unwrap();
    let renderer = CardRenderer::bundled_with_task_scope(ww_tasks.clone())
        .await
        .unwrap();
    let panel_svc = Arc::new(PanelService::new(
        ww_repo.clone(),
        login_svc,
        runtime_data,
        ww_tasks.clone(),
    ));
    let native = native_owner("556677");
    let test_bot = TestBot::new();
    test_bot.connect_route(native.route().clone());

    event_bus.subscribe(Arc::new(PostLoginRefreshHandler::new(
        ww_repo.clone(),
        panel_svc,
        renderer,
        Some(test_bot.bot().clone()),
    )));

    // 模拟用户在群内发起 ww登录，保存群通知目标。
    let owner = ww_repo.resolve_owner(&native).await.unwrap();
    let group_target = NativeNotificationTarget {
        route: native.route().clone(),
        target: DeliveryTarget::conversation(
            ConversationRef::group(
                IdentityRef::new(
                    Platform::OneBot,
                    IdentityKind::Group,
                    IdentityScheme::Native,
                    "889900",
                    None::<String>,
                )
                .unwrap(),
            )
            .unwrap(),
        )
        .unwrap(),
    };
    let target_json = serde_json::to_string(&group_target).unwrap();

    let link = kurohead_bus
        .create_ww_login_url(owner.storage_key(), Some(&target_json))
        .await
        .unwrap();
    let ticket = link
        .url
        .strip_prefix("https://nuono.win/api/plugin/kurohead/i/")
        .expect("应签发短链登录路径")
        .to_owned();

    // 模拟用户在网页提交完成国服登录，触发 kuro.login_completed 异步自动刷新与发图。
    kuro_service
        .import_token_for_ticket(&ticket, "tk-auto-refresh", Some("DID-AUTO"))
        .await
        .unwrap();

    // 等待后台自动刷新并向群内发出总览图回执。
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        if !test_bot.sent_messages().is_empty() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "登录后应在后台完成全角色刷新并推送 ww刷新面板 总览图"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    // 1. 角色已自动绑定并加入发起登录的群。
    let bindings = ww_repo.bindings_for_owner(&owner).await.unwrap();
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].game_uid, "100889900");
    assert_eq!(
        ww_repo.own_group_uids(&owner, &group_target).await.unwrap(),
        vec!["100889900"]
    );

    // 2. 今汐（1304）面板已自动拉取并缓存入库。
    let page = ww_repo
        .cached_roster_page(&owner, &bindings[0], 1, 8)
        .await
        .unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.entries[0].summary.role_id, 1304);
    assert!(page.entries[0].snapshot.is_some());

    // 3. 群内收到了 @用户 + 登录成功文案 + ww刷新面板 总览图。
    let sent = test_bot.sent_messages();
    assert_eq!(sent.len(), 1);
    let serialized = sent[0].to_string();
    assert!(serialized.contains("556677"), "群内回执应 @ 发起登录的用户");
    assert!(
        serialized.contains("鸣潮登录成功"),
        "回执应包含登录成功与自动刷新提示，实际: {serialized}"
    );
    assert!(
        serialized.contains("image") || serialized.contains("base64://"),
        "回执应包含渲染后的 ww刷新面板 图片段，实际: {serialized}"
    );

    ww_tasks.shutdown().await;
    kuro_tasks.shutdown().await;
    host.shutdown().await.unwrap();
}
