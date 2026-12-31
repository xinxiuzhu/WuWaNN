//! Actual native subscriptions and delivery, without HTTP or real credentials.
use super::*;

use nuono_plugin::{
    RuntimeBotRoute,
    domain::{IdentityKind, IdentityRef, IdentityScheme, Platform},
};
use nuono_plugin_test::TestBot;
use serde_json::json;

#[tokio::test]
#[ignore = "requires SQLite test backend or isolated PostgreSQL"]
async fn diagnostics_use_only_local_labels_and_unsubscribed_or_closed_services_send_nothing() {
    let host = nuono_storage::test_support::test_db(3).await;
    let db = crate::database::compact_catalog::test_database(host.clone());
    crate::database::register_test_storage(&host).await;
    let repository = WwRepository::new(db).with_subscriptions(
        nuono_plugin_test::sqlite_subscriptions(host.clone(), "wuwann"),
    );
    let route = RuntimeBotRoute::new("onebot", "master-contract", "12345");
    let native = NativeOwner::new(
        route.clone(),
        IdentityRef::new(
            Platform::OneBot,
            IdentityKind::User,
            IdentityScheme::Native,
            "60003",
            None::<String>,
        )
        .unwrap(),
    )
    .unwrap();
    bind_framework_admin(&host, &native).await;
    let owner = repository.resolve_owner(&native).await.unwrap();
    let target = NativeNotificationTarget::private_for_owner(&owner).unwrap();
    let bot = TestBot::new();
    bot.connect_route(route);
    let tasks = Arc::new(PluginTaskScope::new("master-contract"));
    let service = MasterNotificationService::new(
        repository.clone(),
        Some(Arc::new(bot.bot().clone())),
        tasks.clone(),
    );
    let opaque = "synthetic-private-response-token-did-123456789";
    let response = json!({
        "code": 399,
        "msg": format!("Unexpected upstream response {opaque}"),
        "data": {"token": opaque, "did": opaque, "uid": "123456789"},
        "headers": {"Authorization": opaque}
    });
    let observation =
        KuroApiObservation::from_response("/aki/roleBox/akiBox/exploreIndex", &response).unwrap();
    assert_eq!(observation.endpoint_key(), "kuro.explore");
    assert_eq!(observation.error_key(), "unexpected_rejection");
    assert!(!format!("{observation:?}").contains(opaque));
    let unknown = KuroApiObservation::from_response(
        &format!("/unknown?token={opaque}"),
        &json!({"code":"270", "msg":opaque, "data":response}),
    )
    .unwrap();
    assert_eq!(unknown.endpoint_key(), "kuro.other");
    assert_eq!(unknown.error_key(), "risk_environment");
    assert!(!format!("{unknown:?}").contains(opaque));
    for excluded in [
        json!({"code":220,"msg":opaque}),
        json!({"code":399,"msg":format!("未开启对外展示 {opaque}")}),
    ] {
        assert!(KuroApiObservation::from_response("/unknown", &excluded).is_none());
    }

    // Test the actual batch method directly, avoiding a five-minute timer or
    // a concurrently running worker. Only readiness is set in this test.
    service.observe(observation);
    assert!(service.pending.lock().unwrap().is_empty());
    service.started.store(true, Ordering::Release);
    let counts = BTreeMap::from([(observation, 2), (unknown, 1)]);
    assert!(
        !service
            .deliver_counts(counts.clone(), CleanupCounts::default())
            .await
            .unwrap()
    );
    bot.assert_no_actions();

    service.subscribe(&native, &target).await.unwrap();
    let old_subscription = repository
        .master_notification_targets()
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert!(
        service
            .deliver_counts(counts.clone(), CleanupCounts::default())
            .await
            .unwrap()
    );
    let messages = bot.sent_texts();
    assert_eq!(messages.len(), 1);
    assert!(messages[0].contains("kuro.explore"));
    assert!(messages[0].contains("unexpected_rejection"));
    assert!(messages[0].contains("kuro.other"));
    assert!(messages[0].contains("risk_environment"));
    for forbidden in [opaque, "123456789", "Authorization", "Unexpected upstream"] {
        assert!(!messages[0].contains(forbidden));
    }
    bot.clear();

    service.unsubscribe(&native, &target).await.unwrap();
    assert!(
        !repository
            .master_notification_is_current(&old_subscription)
            .await
            .unwrap()
    );
    service
        .notify_target(
            Arc::new(bot.bot().clone()),
            old_subscription,
            "stale batch".into(),
        )
        .await
        .unwrap();
    assert!(
        !service
            .deliver_counts(counts.clone(), CleanupCounts::default())
            .await
            .unwrap()
    );
    bot.assert_no_actions();

    service.subscribe(&native, &target).await.unwrap();
    tasks.shutdown().await;
    service.observe(observation);
    service.observe_credential_cleanup(1, 2);
    assert!(service.pending.lock().unwrap().is_empty());
    assert_eq!(service.pending_cleanup.lock().unwrap().groups, 0);
    assert!(
        !service
            .deliver_counts(counts, CleanupCounts::default())
            .await
            .unwrap()
    );
    bot.assert_no_actions();
    host.shutdown().await.unwrap();
}

async fn bind_framework_admin(host: &nuono_storage::Database, native: &NativeOwner) {
    use sha2::{Digest, Sha256};
    let user = host
        .create_user(nuono_storage::db::NewUser {
            username: "notice_admin".into(),
            email: None,
            password: "notification-contract-password".into(),
            role: "admin".into(),
            status: "active".into(),
            email_verified: false,
        })
        .await
        .unwrap();
    let bot = nuono_plugin::domain::BotIdentity::new(
        &native.route().instance_id,
        IdentityRef::new(
            native.identity().platform().clone(),
            IdentityKind::Bot,
            IdentityScheme::Native,
            &native.route().bot_self_id,
            None::<String>,
        )
        .unwrap(),
        None,
    )
    .unwrap();
    let session = "notice-admin-session";
    let key = format!("auth_session_{:x}", Sha256::digest(session));
    host.create_session_for_verified_user(
        &user,
        &key,
        chrono::Utc::now() + chrono::Duration::hours(1),
    )
    .await
    .unwrap();
    let issued = host
        .begin_platform_binding(user.id, Some(bot.clone()), session, None)
        .await
        .unwrap();
    assert!(
        host.observe_platform_binding(
            issued.command.strip_prefix("nuono 绑定 ").unwrap(),
            &bot,
            native.identity()
        )
        .await
        .unwrap()
    );
    let candidate = host
        .platform_binding(user.id, &issued.request.id, session)
        .await
        .unwrap();
    host.confirm_platform_binding_with_claim(
        user.id,
        &candidate.id,
        session,
        candidate.candidate.unwrap().revision.parse().unwrap(),
        candidate.data_claim_digest.as_deref(),
    )
    .await
    .unwrap();
}
