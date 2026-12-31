//! End-to-end storage contracts run against either isolated backend.
use super::*;
use crate::{
    gachalog::model::{ImportDocument, ImportFormat, NormalizedPull},
    identity::NativeOwner,
};
use chrono::{Duration, Utc};
use nuono_plugin::{
    RuntimeBotRoute,
    domain::{BotIdentity, IdentityKind, IdentityRef, IdentityScheme, Platform},
};
use sha2::{Digest, Sha256};

const PASSWORD: &str = "synthetic-tests-password";
fn native(platform: Platform, id: &str) -> NativeOwner {
    let scheme = match &platform {
        Platform::Telegram => IdentityScheme::Numeric,
        Platform::Discord => IdentityScheme::Snowflake,
        _ => IdentityScheme::Native,
    };
    NativeOwner::new(
        RuntimeBotRoute::new(platform.as_str(), "aggregate-test", "bot"),
        IdentityRef::new(platform, IdentityKind::User, scheme, id, None::<String>).unwrap(),
    )
    .unwrap()
}
fn gacha(native: &NativeOwner) -> GachaOwner {
    GachaOwner {
        route: native.route().clone(),
        identity: native.identity().clone(),
    }
}
fn document(uid: &str) -> ImportDocument {
    ImportDocument {
        uid: uid.into(),
        format: ImportFormat::Wwuid,
        info: serde_json::json!({"uid":uid}),
        pulls: vec![NormalizedPull {
            pool_id: 1,
            resource_id: 1304,
            quality: 5,
            resource_type: "角色".into(),
            name: "测试角色🙂".into(),
            count: 1,
            time: "2026-11-01 12:34:56".into(),
            timezone_offset_minutes: Some(480),
            external_id: Some("external-1".into()),
            id_namespace: Some("wwuid-test".into()),
            gacha_id: None,
            source: "wwuid".into(),
            source_order: 0,
            extra: serde_json::json!({"source_integer":9_007_199_254_740_993_i64}),
            local_record_ref: None,
        }],
    }
}
async fn setup() -> (nuono_storage::Database, WwRepository) {
    let host = nuono_storage::test_support::test_db(4).await;
    register_test_storage(&host).await;
    let repo = WwRepository::new(compact_catalog::test_database(host.clone()));
    (host, repo)
}
async fn account(host: &nuono_storage::Database, name: &str) -> i64 {
    host.create_user(nuono_storage::db::NewUser {
        username: name.into(),
        email: None,
        password: PASSWORD.into(),
        role: "user".into(),
        status: "active".into(),
        email_verified: false,
    })
    .await
    .unwrap()
    .id
}
async fn session(host: &nuono_storage::Database, id: i64, token: &str) {
    let user = host.find_user_by_id(id).await.unwrap().unwrap();
    let key = format!("auth_session_{:x}", Sha256::digest(token.as_bytes()));
    host.create_session_for_verified_user(&user, &key, Utc::now() + Duration::hours(1))
        .await
        .unwrap();
}
async fn bind(host: &nuono_storage::Database, id: i64, native: &NativeOwner, token: &str) {
    session(host, id, token).await;
    let bot = BotIdentity::new(
        "aggregate-test",
        IdentityRef::new(
            native.identity().platform().clone(),
            IdentityKind::Bot,
            IdentityScheme::Native,
            "bot",
            None::<String>,
        )
        .unwrap(),
        None,
    )
    .unwrap();
    let issued = host
        .begin_platform_binding(id, Some(bot.clone()), token, None)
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
        .platform_binding(id, &issued.request.id, token)
        .await
        .unwrap();
    host.confirm_platform_binding_with_claim(
        id,
        &candidate.id,
        token,
        candidate.candidate.unwrap().revision.parse().unwrap(),
        candidate.data_claim_digest.as_deref(),
    )
    .await
    .unwrap();
}
async fn import(
    repo: &WwRepository,
    owner: &GachaOwner,
    selector: &str,
    doc: ImportDocument,
) -> GachaImportOutcome {
    let before = repo.gacha_snapshot(owner, selector, true).await.unwrap();
    let revision = before.revision;
    let plan = prepare_gacha_import(&before, &doc).unwrap();
    repo.apply_gacha_import(&plan, revision, Utc::now())
        .await
        .unwrap()
}

#[tokio::test]
async fn imported_draws_keep_tombstones_aliases_replay_and_server_isolation() {
    let (host, repo) = setup().await;
    let owner = gacha(&native(Platform::OneBot, "gacha-owner"));
    let uid = "100000001";
    assert!(matches!(
        import(&repo, &owner, &format!("{uid}@server-a"), document(uid)).await,
        GachaImportOutcome::Applied { added: 1, .. }
    ));
    assert!(matches!(
        import(&repo, &owner, &format!("{uid}@server-a"), document(uid)).await,
        GachaImportOutcome::AlreadyApplied { .. }
    ));
    let snapshot = repo
        .gacha_snapshot(&owner, &format!("{uid}@server-a"), true)
        .await
        .unwrap();
    let record = snapshot.records[0].record_id.clone();
    repo.mutate_gacha_records(
        &owner,
        &format!("{uid}@server-a"),
        snapshot.revision,
        &[GachaEditDelta::Delete {
            record_id: record.clone(),
        }],
        Utc::now(),
    )
    .await
    .unwrap();
    let mut changed = document(uid);
    changed.info["exported_at"] = serde_json::json!("new export");
    assert!(matches!(
        import(&repo, &owner, &format!("{uid}@server-a"), changed).await,
        GachaImportOutcome::AlreadyApplied {
            added: 0,
            protected: 1,
            ..
        }
    ));
    let deleted = repo
        .gacha_snapshot(&owner, &format!("{uid}@server-a"), true)
        .await
        .unwrap();
    assert_eq!(deleted.records.len(), 1);
    assert!(deleted.records[0].deleted);
    assert_eq!(deleted.records[0].record_id, record);
    assert!(
        repo.gacha_snapshot(&owner, &format!("{uid}@server-a"), false)
            .await
            .unwrap()
            .records
            .is_empty()
    );
    import(&repo, &owner, &format!("{uid}@server-b"), document(uid)).await;
    assert!(repo.gacha_snapshot(&owner, uid, false).await.is_err());
    assert_ne!(
        deleted.binding_id,
        repo.gacha_snapshot(&owner, &format!("{uid}@server-b"), false)
            .await
            .unwrap()
            .binding_id
    );
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn large_external_draw_import_crosses_insert_batches_without_loss() {
    let (host, repo) = setup().await;
    let owner = gacha(&native(Platform::OneBot, "batch-owner"));
    let selector = "100000009@server-a";
    let mut doc = document("100000009");
    let template = doc.pulls[0].clone();
    doc.pulls = (0..121)
        .map(|index| {
            let mut pull = template.clone();
            pull.external_id = Some(format!("batch-{index:04}"));
            pull.source_order = index;
            pull
        })
        .collect();
    assert!(matches!(
        import(&repo, &owner, selector, doc.clone()).await,
        GachaImportOutcome::Applied { added: 121, .. }
    ));
    let saved = repo.gacha_snapshot(&owner, selector, true).await.unwrap();
    assert_eq!(saved.records.len(), 121);
    let ids: std::collections::BTreeSet<_> = saved
        .records
        .iter()
        .map(|record| &record.record_id)
        .collect();
    assert_eq!(ids.len(), 121);
    assert!(matches!(
        import(&repo, &owner, selector, doc).await,
        GachaImportOutcome::AlreadyApplied { .. }
    ));
    let reloaded = repo.gacha_snapshot(&owner, selector, true).await.unwrap();
    assert_eq!(reloaded.revision, saved.revision);
    assert_eq!(reloaded.records, saved.records);
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn guest_claim_cross_platform_sharing_and_unbinding_revoke_old_owners() {
    let (host, repo) = setup().await;
    let one = native(Platform::OneBot, "claim-owner");
    let two = native(Platform::Telegram, "1234567");
    let uid = "100000002@server-a";
    import(&repo, &gacha(&one), uid, document("100000002")).await;
    let guest = repo.resolve_owner(&one).await.unwrap();
    let id = account(&host, "aggregate_owner").await;
    bind(&host, id, &one, "claim-login").await;
    assert!(repo.ensure_owner_current(&guest).await.is_err());
    let claimed = repo.resolve_owner(&one).await.unwrap();
    assert_eq!(claimed.storage_key(), id);
    assert_ne!(guest.storage_key(), claimed.storage_key());
    bind(&host, id, &two, "second-platform").await;
    let shared = repo.resolve_owner(&two).await.unwrap();
    assert_eq!(shared.storage_key(), claimed.storage_key());
    assert_eq!(
        repo.gacha_snapshot(&gacha(&two), uid, false)
            .await
            .unwrap()
            .records
            .len(),
        1
    );
    host.unbind_platform_identity(id, shared.access.identity_id, shared.access.revision)
        .await
        .unwrap();
    assert!(repo.ensure_owner_current(&shared).await.is_err());
    let new_guest = repo.resolve_owner(&two).await.unwrap();
    assert_ne!(new_guest.storage_key(), shared.storage_key());
    assert!(
        repo.gacha_snapshot(&gacha(&two), uid, false)
            .await
            .unwrap()
            .records
            .is_empty()
    );
    assert_eq!(
        repo.gacha_snapshot(&gacha(&one), uid, false)
            .await
            .unwrap()
            .records
            .len(),
        1
    );
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn account_merge_moves_game_data_without_changing_binding_or_import_identity() {
    let (host, repo) = setup().await;
    let one = native(Platform::OneBot, "merge-source");
    let two = native(Platform::Telegram, "7654321");
    let source = account(&host, "aggregate_source").await;
    let target = account(&host, "aggregate_target").await;
    bind(&host, source, &one, "source-login").await;
    bind(&host, target, &two, "target-login").await;
    import(
        &repo,
        &gacha(&one),
        "100000003@server-a",
        document("100000003"),
    )
    .await;
    import(
        &repo,
        &gacha(&two),
        "100000004@server-a",
        document("100000004"),
    )
    .await;
    let before = repo
        .gacha_snapshot(&gacha(&one), "100000003@server-a", false)
        .await
        .unwrap();
    let job = host
        .prepare_account_merge(
            target,
            "target-login",
            nuono_storage::db::MergeCredentials {
                source_username: "aggregate_source",
                source_password: PASSWORD,
                source_second_factor: None,
                target_password: PASSWORD,
                target_second_factor: None,
            },
        )
        .await
        .unwrap();
    host.confirm_account_merge(
        target,
        "target-login",
        &job.id,
        job.revision.parse().unwrap(),
        &job.plan_digest,
    )
    .await
    .unwrap();
    let after = repo
        .gacha_snapshot(&gacha(&two), "100000003@server-a", false)
        .await
        .unwrap();
    assert_eq!(before.binding_id, after.binding_id);
    assert_eq!(before.records, after.records);
    assert_eq!(
        repo.resolve_owner(&one).await.unwrap().storage_key(),
        repo.resolve_owner(&two).await.unwrap().storage_key()
    );
    assert!(matches!(
        import(
            &repo,
            &gacha(&two),
            "100000003@server-a",
            document("100000003")
        )
        .await,
        GachaImportOutcome::AlreadyApplied { .. }
    ));
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn duplicate_game_uid_and_default_binding_deduplicate_cleanly_on_merge() {
    use nuono_plugin_orm::sea_orm::{ConnectionTrait, Statement};
    let (host, repo) = setup().await;
    let one = native(Platform::OneBot, "dup-uid-shadow");
    let two = native(Platform::Telegram, "1234567890");
    let target = account(&host, "ww_dup_target").await;
    bind(&host, target, &two, "ww-dup-target-login").await;

    // 占位账号与目标正式账号各自建立了鸣潮档案，且均绑定了同一个 (server-a, 900000001) 并设为默认。
    let shadow_owner = repo.resolve_owner(&one).await.unwrap();
    let target_owner = repo.resolve_owner(&two).await.unwrap();
    let now = Utc::now().timestamp_millis();

    // 源占位账号：900000001 为已验证且 is_default = 1，另有一条非冲突角色 900000002。
    host.orm()
        .execute_raw(Statement::from_sql_and_values(
            host.backend(),
            "INSERT INTO wuwa_bindings (owner_user_id, server_id, game_uid, is_default, is_bound, kuro_account_id, verified, created_at, updated_at) \
             VALUES ($1, 'server-a', '900000001', TRUE, TRUE, 'kuro-1', TRUE, $2, $3)",
            [
                shadow_owner.storage_key().into(),
                (now - 5_000).into(),
                (now - 1_000).into(),
            ],
        ))
        .await
        .unwrap();
    host.orm()
        .execute_raw(Statement::from_sql_and_values(
            host.backend(),
            "INSERT INTO wuwa_bindings (owner_user_id, server_id, game_uid, is_default, is_bound, kuro_account_id, verified, created_at, updated_at) \
             VALUES ($1, 'server-a', '900000002', FALSE, TRUE, NULL, FALSE, $2, $2)",
            [shadow_owner.storage_key().into(), (now - 4_000).into()],
        ))
        .await
        .unwrap();

    // 目标正式账号：同样绑定了 (server-a, 900000001) 但未验证，且也设为 is_default = 1，另有非冲突角色 900000003。
    host.orm()
        .execute_raw(Statement::from_sql_and_values(
            host.backend(),
            "INSERT INTO wuwa_bindings (owner_user_id, server_id, game_uid, is_default, is_bound, kuro_account_id, verified, created_at, updated_at) \
             VALUES ($1, 'server-a', '900000001', TRUE, TRUE, NULL, FALSE, $2, $2)",
            [target_owner.storage_key().into(), (now - 3_000).into()],
        ))
        .await
        .unwrap();
    host.orm()
        .execute_raw(Statement::from_sql_and_values(
            host.backend(),
            "INSERT INTO wuwa_bindings (owner_user_id, server_id, game_uid, is_default, is_bound, kuro_account_id, verified, created_at, updated_at) \
             VALUES ($1, 'server-a', '900000003', FALSE, TRUE, NULL, FALSE, $2, $2)",
            [target_owner.storage_key().into(), (now - 2_000).into()],
        ))
        .await
        .unwrap();

    // 通过分支 C 绑定触发合并：不报唯一键冲突，同 UID 去重保留已验证记录，且合并后默认项唯一。
    bind(&host, target, &one, "ww-dup-merge-session").await;

    let rows = host
        .orm()
        .query_all_raw(Statement::from_sql_and_values(
            host.backend(),
            "SELECT game_uid, verified, is_default FROM wuwa_bindings WHERE owner_user_id = $1 ORDER BY game_uid",
            [target_owner.storage_key().into()],
        ))
        .await
        .unwrap();
    assert_eq!(
        rows.len(),
        3,
        "去重后应保留 900000001 / 900000002 / 900000003 共 3 条"
    );
    let mut default_count = 0;
    let mut uid1_verified = false;
    for row in rows {
        let uid: String = row.try_get("", "game_uid").unwrap();
        let is_default = if host.backend() == nuono_plugin_orm::sea_orm::DbBackend::Postgres {
            row.try_get::<bool>("", "is_default").unwrap()
        } else {
            row.try_get::<i64>("", "is_default").unwrap() == 1
        };
        let verified = if host.backend() == nuono_plugin_orm::sea_orm::DbBackend::Postgres {
            row.try_get::<bool>("", "verified").unwrap()
        } else {
            row.try_get::<i64>("", "verified").unwrap() == 1
        };
        if is_default {
            default_count += 1;
        }
        if uid == "900000001" {
            uid1_verified = verified;
        }
    }
    assert_eq!(default_count, 1, "合并后目标账号的默认角色必须唯一");
    assert!(
        uid1_verified,
        "同 UID 去重时应保留已验证（verified = 1）的记录"
    );
    host.shutdown().await.unwrap();
}
