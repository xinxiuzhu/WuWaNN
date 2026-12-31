//! Synthetic, isolated database contracts for explicit empty-panel evidence.
use super::GroupHoldRead;
use crate::{
    charinfo::{CharacterDetail, CharacterRoster},
    database::{
        Account, PanelIdentity, PanelRefresh, SaveSnapshotOutcome, WwRepository,
        aggregate_bindings::bindings as contexts,
    },
    identity::{NativeOwner, ResolvedOwner},
    integrations::kuro::KuroRoleSummary,
};
use chrono::{DateTime, Duration, Utc};
use nuono_plugin::{
    RuntimeBotRoute,
    domain::{
        ConversationRef, DeliveryTarget, IdentityKind, IdentityRef, IdentityScheme, Platform,
    },
};
use nuono_plugin_orm::{
    DatabaseOrmExt,
    sea_orm::{ColumnTrait, EntityTrait, QueryFilter, sea_query::Expr},
};

const SERVER: &str = "synthetic-server-a";

async fn setup() -> (
    nuono_storage::Database,
    WwRepository,
    crate::native_delivery::NativeNotificationTarget,
) {
    let host = nuono_storage::test_support::test_db(3).await;
    let db = crate::database::compact_catalog::test_database(host.clone());
    crate::database::register_test_storage(&host).await;
    let target = crate::native_delivery::NativeNotificationTarget::new(
        route(),
        DeliveryTarget::conversation(
            ConversationRef::group(
                IdentityRef::new(
                    Platform::OneBot,
                    IdentityKind::Group,
                    IdentityScheme::Native,
                    "synthetic-group",
                    None::<String>,
                )
                .unwrap(),
            )
            .unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    (host, WwRepository::new(db), target)
}

fn route() -> RuntimeBotRoute {
    RuntimeBotRoute::new("onebot", "empty-panel-fixture", "synthetic-bot")
}

async fn owner(repo: &WwRepository, id: &str) -> ResolvedOwner {
    repo.resolve_owner(
        &NativeOwner::new(
            route(),
            IdentityRef::new(
                Platform::OneBot,
                IdentityKind::User,
                IdentityScheme::Native,
                id,
                None::<String>,
            )
            .unwrap(),
        )
        .unwrap(),
    )
    .await
    .unwrap()
}

async fn login_and_join(
    repo: &WwRepository,
    owner: &ResolvedOwner,
    target: &crate::native_delivery::NativeNotificationTarget,
    account: &str,
    uids: &[&str],
) {
    let roles: Vec<_> = uids
        .iter()
        .map(|uid| KuroRoleSummary {
            uid: (*uid).into(),
            server_id: Some(SERVER.into()),
            name: "Synthetic account".into(),
            level: 90,
            world_level: 8,
        })
        .collect();
    repo.sync_kuro_roles(owner, account, &roles, None)
        .await
        .unwrap();
    for uid in uids {
        repo.join_group_binding(owner, uid, target).await.unwrap();
    }
}

fn identity(account: &str, server: &str) -> PanelIdentity {
    PanelIdentity {
        kuro_account_id: account.into(),
        server_id: Some(server.into()),
    }
}

fn detail() -> CharacterDetail {
    let mut detail: CharacterDetail = serde_json::from_str(include_str!(
        "../../../tests/fixtures/character_detail.json"
    ))
    .unwrap();
    detail.role.chain_unlock_num = Some(2);
    detail
}

fn roster() -> CharacterRoster {
    CharacterRoster {
        role_list: vec![detail().role],
        show_role_id_list: None,
        show_to_guest: false,
    }
}

fn at() -> DateTime<Utc> {
    "2026-10-05T00:00:00Z".parse().unwrap()
}

async fn context(repo: &WwRepository, owner: &ResolvedOwner, uid: &str) -> contexts::Model {
    WwRepository::resolve_binding_on(&repo.db.orm(), owner.storage_key(), uid, None)
        .await
        .unwrap()
        .unwrap()
}

async fn mark_reviewed_empty(
    repo: &WwRepository,
    owner: &ResolvedOwner,
    uid: &str,
    checked_at: DateTime<Utc>,
) {
    // Represents an explicitly reviewed historical empty cache, never a failed API response.
    let binding = context(repo, owner, uid).await;
    assert_eq!(
        contexts::Entity::update_many()
            .col_expr(
                contexts::Column::PanelEmptyCachedAt,
                Expr::value(crate::database::storage_scalars::store_time(Some(
                    checked_at
                ))),
            )
            .filter(contexts::Column::Id.eq(binding.id))
            .exec(&repo.db.orm())
            .await
            .unwrap()
            .rows_affected,
        1
    );
}

async fn save_one(repo: &WwRepository, refresh: &PanelRefresh) {
    assert!(repo.save_panel_roster(refresh, &roster()).await.unwrap());
    assert_eq!(
        repo.save_character_snapshot(refresh, &detail(), "synthetic-public-pack", at())
            .await
            .unwrap(),
        SaveSnapshotOutcome::Changed
    );
}

async fn read(
    repo: &WwRepository,
    owner: &ResolvedOwner,
    target: &crate::native_delivery::NativeNotificationTarget,
) -> GroupHoldRead {
    repo.group_hold_read(owner, target, true).await.unwrap()
}

#[tokio::test]
#[ignore = "requires SQLite test backend or isolated PostgreSQL"]
async fn empty_panel_denominator_requires_explicit_scoped_evidence_and_deduplicates_uids() {
    let (host, repo, target) = setup().await;
    let alice = owner(&repo, "10001").await;
    let bob = owner(&repo, "10002").await;
    let uids = [
        "100000001",
        "100000002",
        "100000003",
        "100000004",
        "100000005",
    ];
    login_and_join(&repo, &alice, &target, "alice-account", &uids).await;
    login_and_join(&repo, &bob, &target, "bob-account", &[uids[2]]).await;

    // UID 1 has never cached a panel. UID 2 published a roster but every detail failed.
    let roster_only = repo
        .begin_panel_refresh(&alice, uids[1], identity("alice-account", SERVER))
        .await
        .unwrap();
    assert!(
        repo.save_panel_roster(&roster_only, &roster())
            .await
            .unwrap()
    );
    let empty_response = CharacterRoster {
        role_list: vec![],
        show_role_id_list: None,
        show_to_guest: false,
    };
    assert!(
        repo.save_panel_roster(&roster_only, &empty_response)
            .await
            .is_err()
    );
    assert_eq!(
        repo.delete_character_snapshots(&alice, uids[1], None)
            .await
            .unwrap(),
        0
    );
    assert!(
        context(&repo, &alice, uids[1])
            .await
            .panel_empty_cached_at
            .is_none()
    );
    for uid in [uids[2], uids[3], uids[4]] {
        let refresh = repo
            .begin_panel_refresh(&alice, uid, identity("alice-account", SERVER))
            .await
            .unwrap();
        if uid == uids[3] {
            save_one(&repo, &refresh).await;
        }
    }
    // An empty cache in a different server is a different binding and cannot
    // supply evidence to this group's server-A membership.
    let other = crate::database::Binding {
        owner_user_id: alice.storage_key(),
        game_uid: uids[4].into(),
        server_id: Some("synthetic-server-b".into()),
        is_default: false,
    };
    let account = repo
        .bound_account(&alice, uids[4])
        .await
        .unwrap()
        .unwrap()
        .account;
    repo.bind_account_role(&alice, &account, &other)
        .await
        .unwrap();
    let selector = format!("{}@synthetic-server-b", uids[4]);
    repo.begin_panel_refresh(
        &alice,
        &selector,
        identity("alice-account", "synthetic-server-b"),
    )
    .await
    .unwrap();
    mark_reviewed_empty(&repo, &alice, &selector, at()).await;
    let missing = read(&repo, &alice, &target).await;
    assert_eq!(missing.statistics.member_links, 6);
    assert_eq!(missing.statistics.eligible_uid_count, 5);
    assert_eq!(missing.statistics.duplicate_uid_links, 1);
    assert_eq!(missing.statistics.sample_count, 1);
    assert_eq!(missing.statistics.missing_cache_uids, 4);
    assert_eq!(missing.statistics.roster_only_roles.get(&1304), Some(&1));

    mark_reviewed_empty(&repo, &alice, uids[2], at()).await;
    assert!(
        repo.ensure_group_hold_current(&alice, &missing.proof, true)
            .await
            .is_err()
    );
    let cached = read(&repo, &alice, &target).await;
    assert_eq!(cached.statistics.sample_count, 2);
    assert_eq!(cached.statistics.missing_cache_uids, 3);
    assert_eq!(cached.statistics.roles.len(), 1);
    assert_eq!(cached.statistics.roles[0].role_id, 1304);
    assert_eq!(cached.statistics.roles[0].players, 1);
    assert_eq!(cached.statistics.roles[0].chains[2], 1);
    assert_eq!(cached.statistics.first_checked_at, Some(at()));
    assert_eq!(cached.statistics.last_checked_at, Some(at()));
    repo.ensure_group_hold_current(&alice, &cached.proof, true)
        .await
        .unwrap();

    // Changing only the empty-cache timestamp must revoke the previous report proof.
    mark_reviewed_empty(&repo, &alice, uids[2], at() + Duration::seconds(1)).await;
    assert!(
        repo.ensure_group_hold_current(&alice, &cached.proof, true)
            .await
            .is_err()
    );
    let duplicate = repo
        .begin_panel_refresh(&bob, uids[2], identity("bob-account", SERVER))
        .await
        .unwrap();
    assert!(duplicate.revision > 0);
    mark_reviewed_empty(&repo, &bob, uids[2], at()).await;
    let merged = read(&repo, &alice, &target).await;
    assert_eq!(merged.statistics.sample_count, 2);
    assert_eq!(merged.statistics.duplicate_uid_links, 1);
    assert_eq!(merged.statistics.roles[0].players, 1);
    assert_eq!(merged.statistics.first_checked_at, Some(at()));
    assert_eq!(
        merged.statistics.last_checked_at,
        Some(at() + Duration::seconds(1))
    );

    // Matching the server is insufficient when the context belongs to a retired account.
    mark_reviewed_empty(&repo, &alice, &format!("{}@{SERVER}", uids[4]), at()).await;
    contexts::Entity::update_many()
        .col_expr(
            contexts::Column::PanelAccountId,
            Expr::value("retired-account"),
        )
        .filter(contexts::Column::OwnerUserId.eq(alice.storage_key()))
        .filter(contexts::Column::GameUid.eq(uids[4]))
        .filter(contexts::Column::ServerId.eq(SERVER))
        .exec(&repo.db.orm())
        .await
        .unwrap();
    assert_eq!(
        read(&repo, &alice, &target).await.statistics.sample_count,
        2
    );
    host.shutdown().await.unwrap();
}

#[tokio::test]
#[ignore = "requires SQLite test backend or isolated PostgreSQL"]
async fn last_snapshot_delete_first_save_and_identity_changes_manage_empty_cache_evidence() {
    let (host, repo, target) = setup().await;
    let alice = owner(&repo, "10001").await;
    let uid = "100000001";
    login_and_join(&repo, &alice, &target, "first-account", &[uid]).await;
    let first = repo
        .begin_panel_refresh(&alice, uid, identity("first-account", SERVER))
        .await
        .unwrap();
    save_one(&repo, &first).await;
    assert!(
        context(&repo, &alice, uid)
            .await
            .panel_empty_cached_at
            .is_none()
    );
    let populated = read(&repo, &alice, &target).await;
    assert_eq!(populated.statistics.sample_count, 1);
    assert_eq!(populated.statistics.roles[0].players, 1);

    assert_eq!(
        repo.delete_character_snapshots(&alice, uid, None)
            .await
            .unwrap(),
        1
    );
    let empty_at = context(&repo, &alice, uid)
        .await
        .panel_empty_cached_at
        .unwrap();
    assert!(
        repo.ensure_group_hold_current(&alice, &populated.proof, true)
            .await
            .is_err()
    );
    let empty = read(&repo, &alice, &target).await;
    assert_eq!(empty.statistics.sample_count, 1);
    assert_eq!(empty.statistics.missing_cache_uids, 0);
    assert!(empty.statistics.roles.is_empty());
    assert_eq!(
        repo.save_character_snapshot(&first, &detail(), "synthetic-public-pack", at())
            .await
            .unwrap(),
        SaveSnapshotOutcome::Stale
    );

    // A refresh that obtains a roster but no successful detail preserves a same-identity cache.
    let failed_details = repo
        .begin_panel_refresh(&alice, uid, identity("first-account", SERVER))
        .await
        .unwrap();
    assert!(
        repo.save_panel_roster(&failed_details, &roster())
            .await
            .unwrap()
    );
    assert_eq!(
        context(&repo, &alice, uid).await.panel_empty_cached_at,
        Some(empty_at)
    );
    let retained = read(&repo, &alice, &target).await;
    assert_eq!(retained.statistics.sample_count, 1);
    assert!(retained.statistics.roles.is_empty());
    save_one(&repo, &failed_details).await;
    assert!(
        context(&repo, &alice, uid)
            .await
            .panel_empty_cached_at
            .is_none()
    );
    assert!(
        repo.ensure_group_hold_current(&alice, &retained.proof, true)
            .await
            .is_err()
    );

    assert_eq!(
        repo.delete_character_snapshots(&alice, uid, None)
            .await
            .unwrap(),
        1
    );
    let replacement = Account {
        owner_user_id: alice.storage_key(),
        kuro_account_id: "replacement-account".into(),
        display_name: Some("Synthetic replacement".into()),
    };
    let mut binding = repo.binding_for_owner(&alice, uid).await.unwrap().unwrap();
    repo.bind_account_role(&alice, &replacement, &binding)
        .await
        .unwrap();
    assert!(
        context(&repo, &alice, uid)
            .await
            .panel_empty_cached_at
            .is_some()
    );
    let account_changed = repo
        .begin_panel_refresh(&alice, uid, identity("replacement-account", SERVER))
        .await
        .unwrap();
    assert!(
        context(&repo, &alice, uid)
            .await
            .panel_empty_cached_at
            .is_none()
    );
    assert_eq!(
        read(&repo, &alice, &target).await.statistics.sample_count,
        0
    );

    save_one(&repo, &account_changed).await;
    assert_eq!(
        repo.delete_character_snapshots(&alice, uid, None)
            .await
            .unwrap(),
        1
    );
    binding.server_id = Some("synthetic-server-b".into());
    repo.bind_account_role(&alice, &replacement, &binding)
        .await
        .unwrap();
    let b = format!("{uid}@synthetic-server-b");
    assert!(
        repo.binding_for_owner(&alice, uid).await.is_err(),
        "a bare UID must reject multiple servers"
    );
    repo.join_group_binding(&alice, &b, &target).await.unwrap();
    let server_b = repo
        .begin_panel_refresh(
            &alice,
            &b,
            identity("replacement-account", "synthetic-server-b"),
        )
        .await
        .unwrap();
    assert!(
        context(&repo, &alice, &b)
            .await
            .panel_empty_cached_at
            .is_none()
    );
    let server_changed = read(&repo, &alice, &target).await;
    assert_eq!(server_changed.statistics.sample_count, 1);
    assert_eq!(server_changed.statistics.missing_cache_uids, 1);
    save_one(&repo, &server_b).await;

    // Deleting the last panel of server B cannot create empty-cache evidence for C.
    binding.server_id = Some("synthetic-server-c".into());
    repo.bind_account_role(&alice, &replacement, &binding)
        .await
        .unwrap();
    let c = format!("{uid}@synthetic-server-c");
    repo.join_group_binding(&alice, &c, &target).await.unwrap();
    repo.begin_panel_refresh(
        &alice,
        &c,
        identity("replacement-account", "synthetic-server-c"),
    )
    .await
    .unwrap();
    assert_eq!(
        repo.delete_character_snapshots(&alice, &b, None)
            .await
            .unwrap(),
        1
    );
    assert!(
        context(&repo, &alice, &b)
            .await
            .panel_empty_cached_at
            .is_some()
    );
    assert!(
        context(&repo, &alice, &c)
            .await
            .panel_empty_cached_at
            .is_none()
    );
    let separate = read(&repo, &alice, &target).await;
    assert_eq!(separate.statistics.sample_count, 2);
    assert_eq!(separate.statistics.missing_cache_uids, 1);
    host.shutdown().await.unwrap();
}
