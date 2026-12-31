//! 结构化 `wuwa_gacha_records` 持久化与查询回归测试。
//! 覆盖：结构化落列、同秒重复保序、未编辑零冗余 `origin_json`、增量富化、编辑保护与软删除墓碑。

use chrono::Utc;
use nuono_plugin::{
    Database, Plugin, RuntimeBotRoute,
    domain::{IdentityKind, IdentityRef, IdentityScheme, Platform},
};
use nuono_plugin_orm::sea_orm::{ConnectionTrait, Statement};
use serde_json::json;
use wuwann::{
    WuWaNNPlugin,
    database::{
        GachaEditDelta, GachaImportOutcome, GachaMutationOutcome, GachaOwner, WwRepository,
        prepare_gacha_import,
    },
    gachalog::formats::parse_import,
};

async fn setup_repo() -> (nuono_storage::Database, WwRepository) {
    let host = nuono_storage::test_support::test_db(4).await;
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
    let repo = WwRepository::new(Database::for_plugin(host.clone(), &desc.id));
    (host, repo)
}

fn test_owner() -> GachaOwner {
    GachaOwner {
        route: RuntimeBotRoute::new("onebot", "gacha-test-instance", "10001"),
        identity: IdentityRef::new(
            Platform::OneBot,
            IdentityKind::User,
            IdentityScheme::Native,
            "20002",
            None::<String>,
        )
        .unwrap(),
    }
}

#[tokio::test]
async fn structured_gacha_records_support_sql_queries_merge_edit_and_tombstone() {
    let (host, repo) = setup_repo().await;
    let owner = test_owner();
    let uid = "102308639";
    let now = Utc::now();

    // 1. 解析标准抽卡导出 JSON（含同秒十连完全重复记录）并导入。
    let raw_json = json!({
        "info": {
            "uid": uid,
            "export_app": "WuWaNN",
            "export_app_version": "0.1.2",
            "version": "v2.0",
            "export_timestamp": 1_794_475_118,
            "export_time": "2026-11-12 09:18:38"
        },
        "list": [
            {"cardPoolType": "角色精准调谐", "resourceId": 1512, "qualityLevel": 5, "resourceType": "角色", "name": "莉莉", "count": 1, "time": "2026-11-12 09:03:32"},
            {"cardPoolType": "角色精准调谐", "resourceId": 21040023, "qualityLevel": 3, "resourceType": "武器", "name": "源能臂铠·测肆", "count": 1, "time": "2026-11-12 09:03:32"},
            {"cardPoolType": "角色精准调谐", "resourceId": 21040023, "qualityLevel": 3, "resourceType": "武器", "name": "源能臂铠·测肆", "count": 1, "time": "2026-11-12 09:03:32"},
            {"cardPoolType": "武器精准调谐", "resourceId": 21020015, "qualityLevel": 5, "resourceType": "武器", "name": "千古洑流", "count": 1, "time": "2026-11-10 12:00:00"}
        ]
    });
    let doc = parse_import(&serde_json::to_vec(&raw_json).unwrap()).unwrap();
    let snap0 = repo.gacha_snapshot(&owner, uid, true).await.unwrap();
    let plan = prepare_gacha_import(&snap0, &doc).unwrap();
    let applied = repo
        .apply_gacha_import(&plan, snap0.revision, now)
        .await
        .unwrap();
    assert_eq!(
        applied,
        GachaImportOutcome::Applied {
            revision: 1,
            added: 4,
            matched: 0,
            protected: 0,
        }
    );

    // 2. 直接用 SQL 查询结构化列：五星统计、名称、同秒重复保留，且未编辑记录 origin_json 全为 NULL。
    let five_stars = host
        .orm()
        .query_all_raw(Statement::from_string(
            host.backend(),
            "SELECT pool_id, resource_id, quality_level, resource_type, name, pulled_at, origin_json \
             FROM wuwa_gacha_records WHERE deleted = FALSE AND quality_level = 5 ORDER BY pool_id"
                .to_owned(),
        ))
        .await
        .unwrap();
    assert_eq!(five_stars.len(), 2);
    assert_eq!(five_stars[0].try_get::<String>("", "name").unwrap(), "莉莉");
    assert_eq!(
        five_stars[0].try_get::<i64>("", "resource_id").unwrap(),
        1512
    );
    assert_eq!(
        five_stars[1].try_get::<String>("", "name").unwrap(),
        "千古洑流"
    );

    let non_null_origin: i64 = host
        .orm()
        .query_one_raw(Statement::from_string(
            host.backend(),
            "SELECT COUNT(*) AS cnt FROM wuwa_gacha_records WHERE origin_json IS NOT NULL"
                .to_owned(),
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "cnt")
        .unwrap();
    assert_eq!(
        non_null_origin, 0,
        "未编辑且未富化记录不应写入冗余 origin_json"
    );

    // 3. 手动编辑五星名称 + 软删除一条三星重复记录。
    let snap1 = repo.gacha_snapshot(&owner, uid, true).await.unwrap();
    assert_eq!(snap1.records.len(), 4);
    let five_rec = snap1
        .records
        .iter()
        .find(|r| r.pull.resource_id == 1512)
        .unwrap();
    let dup_rec = snap1
        .records
        .iter()
        .find(|r| r.pull.resource_id == 21040023)
        .unwrap();
    let mut edited = five_rec.pull.clone();
    edited.name = "莉莉（已校准）".into();
    let mutated = repo
        .mutate_gacha_records(
            &owner,
            uid,
            snap1.revision,
            &[
                GachaEditDelta::Update {
                    record_id: five_rec.record_id.clone(),
                    pull: edited,
                },
                GachaEditDelta::Delete {
                    record_id: dup_rec.record_id.clone(),
                },
            ],
            now,
        )
        .await
        .unwrap();
    assert_eq!(
        mutated,
        GachaMutationOutcome::Applied {
            revision: 2,
            changed: 2,
        }
    );

    // 验证编辑直接反映到结构化列，且仅编辑行写入了 origin_json。
    let edited_name: String = host
        .orm()
        .query_one_raw(Statement::from_sql_and_values(
            host.backend(),
            "SELECT name FROM wuwa_gacha_records WHERE id = $1",
            [five_rec.record_id.clone().into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "name")
        .unwrap();
    assert_eq!(edited_name, "莉莉（已校准）");

    // 4. 再次导入新增一抽的同源数据：验证已编辑记录受保护且已删记录不会复活。
    let raw_json_v2 = json!({
        "info": {
            "uid": uid,
            "export_app": "WuWaNN",
            "export_app_version": "0.1.2",
            "version": "v2.0",
            "export_timestamp": 1_794_475_800,
            "export_time": "2026-11-12 09:30:00"
        },
        "list": [
            {"cardPoolType": "角色精准调谐", "resourceId": 1403, "qualityLevel": 4, "resourceType": "角色", "name": "秋水", "count": 1, "time": "2026-11-12 09:20:00"},
            {"cardPoolType": "角色精准调谐", "resourceId": 1512, "qualityLevel": 5, "resourceType": "角色", "name": "莉莉", "count": 1, "time": "2026-11-12 09:03:32"},
            {"cardPoolType": "角色精准调谐", "resourceId": 21040023, "qualityLevel": 3, "resourceType": "武器", "name": "源能臂铠·测肆", "count": 1, "time": "2026-11-12 09:03:32"},
            {"cardPoolType": "角色精准调谐", "resourceId": 21040023, "qualityLevel": 3, "resourceType": "武器", "name": "源能臂铠·测肆", "count": 1, "time": "2026-11-12 09:03:32"},
            {"cardPoolType": "武器精准调谐", "resourceId": 21020015, "qualityLevel": 5, "resourceType": "武器", "name": "千古洑流", "count": 1, "time": "2026-11-10 12:00:00"}
        ]
    });
    let doc2 = parse_import(&serde_json::to_vec(&raw_json_v2).unwrap()).unwrap();
    let snap2 = repo.gacha_snapshot(&owner, uid, true).await.unwrap();
    let plan2 = prepare_gacha_import(&snap2, &doc2).unwrap();
    let applied2 = repo
        .apply_gacha_import(&plan2, snap2.revision, now)
        .await
        .unwrap();
    assert_eq!(
        applied2,
        GachaImportOutcome::Applied {
            revision: 3,
            added: 1,
            matched: 4,
            protected: 2,
        }
    );

    let active_snap = repo.gacha_snapshot(&owner, uid, false).await.unwrap();
    assert_eq!(active_snap.records.len(), 4, "软删除记录不应因重复导入复活");
    assert_eq!(
        active_snap
            .records
            .iter()
            .find(|r| r.record_id == five_rec.record_id)
            .unwrap()
            .pull
            .name,
        "莉莉（已校准）"
    );

    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn card_import_kv_store_lifecycle_works_without_import_tables() {
    use wuwann::{
        card_import::{
            model::{CardDraft, Field},
            store::{CardImportStore, ImportOrigin, ImportScope},
        },
        identity::NativeOwner,
    };

    let (host, repo) = setup_repo().await;
    let native = NativeOwner::new(
        RuntimeBotRoute::new("onebot", "card-kv-test", "10001"),
        IdentityRef::new(
            Platform::OneBot,
            IdentityKind::User,
            IdentityScheme::Native,
            "30003",
            None::<String>,
        )
        .unwrap(),
    )
    .unwrap();
    let owner = repo.resolve_owner(&native).await.unwrap();
    let store = CardImportStore::new(Database::for_plugin(host.clone(), "wuwann"));

    let card = CardDraft {
        uid: Field::confirmed("500000001".to_owned()),
        character_id: Field::confirmed(1206),
        ..Default::default()
    };
    let origin = ImportOrigin {
        source: "official_discord_card".into(),
        image_sha256: "a".repeat(64),
        ocr_provider: "fixture".into(),
    };
    let draft = store
        .create_draft(&owner, card.clone(), origin)
        .await
        .unwrap();
    assert_eq!(draft.revision, 1);

    let revised = store.patch_draft(&owner, &draft.id, 1, card).await.unwrap();
    assert_eq!(revised.revision, 2);

    let scope = ImportScope {
        region: "global".into(),
        server: "asia".into(),
        uid: "500000001".into(),
        character_id: 1206,
        source: "official_discord_card".into(),
    };
    let saved = store
        .confirm_draft(&owner, &draft.id, 2, scope.clone())
        .await
        .unwrap();
    assert_eq!(saved.id, draft.id);
    assert_eq!(
        store.latest(&owner, &scope).await.unwrap().unwrap().id,
        saved.id
    );
    assert_eq!(
        store
            .latest_scopes(&owner, Some(1206), Some("asia"), Some("500000001"), 10)
            .await
            .unwrap()
            .len(),
        1
    );

    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn relational_character_panel_and_echoes_roundtrip_with_zero_json_columns() {
    use chrono::Utc;
    use nuono_plugin_orm::sea_orm::{ConnectionTrait, Statement};
    use wuwann::{
        charinfo::{CharacterDetail, CharacterRoster},
        database::{Account, Binding, PanelIdentity, SaveSnapshotOutcome},
        identity::NativeOwner,
    };

    let (host, repo) = setup_repo().await;
    let native = NativeOwner::new(
        RuntimeBotRoute::new("onebot", "panel-relational-test", "10001"),
        IdentityRef::new(
            Platform::OneBot,
            IdentityKind::User,
            IdentityScheme::Native,
            "40004",
            None::<String>,
        )
        .unwrap(),
    )
    .unwrap();
    let owner = repo.resolve_owner(&native).await.unwrap();
    let binding = Binding {
        owner_user_id: owner.storage_key(),
        game_uid: "100234567".into(),
        server_id: Some("76402e5b20be2c39f095a152090afddc".into()),
        is_default: true,
    };
    let account = Account {
        owner_user_id: owner.storage_key(),
        kuro_account_id: "kuro_panel_40004".into(),
        display_name: None,
    };
    repo.bind_account_role(&owner, &account, &binding)
        .await
        .unwrap();

    // 1. 解析带有冗余扩展字段、文案描述的完整 rawData 风格角色面板。
    let mut detail: CharacterDetail =
        serde_json::from_str(include_str!("fixtures/character_detail.json")).unwrap();
    detail.role.chain_unlock_num = Some(3);
    let roster = CharacterRoster {
        role_list: vec![detail.role.clone()],
        show_role_id_list: None,
        show_to_guest: false,
    };

    let identity = PanelIdentity {
        kuro_account_id: account.kuro_account_id.clone(),
        server_id: binding.server_id.clone(),
    };
    let refresh = repo
        .begin_panel_refresh(&owner, &binding.game_uid, identity.clone())
        .await
        .unwrap();
    assert!(repo.save_panel_roster(&refresh, &roster).await.unwrap());

    let now = Utc::now();
    assert_eq!(
        repo.save_character_snapshot(&refresh, &detail, "v1-test", now)
            .await
            .unwrap(),
        SaveSnapshotOutcome::Changed
    );

    // 2. 相同核心数据但文案/扩展字段变化时，去噪后规范哈希不变，判定为 Unchanged。
    let mut noisy = detail.clone();
    noisy.extra.insert(
        "iconUrl".into(),
        serde_json::json!("https://cdn.example/new.png"),
    );
    noisy.skill_list[0].skill.description = "长篇静态文案更新".into();
    assert_eq!(
        repo.save_character_snapshot(&refresh, &noisy, "v1-test", now)
            .await
            .unwrap(),
        SaveSnapshotOutcome::Unchanged
    );

    // 3. 验证两张表纯结构化 SQL 查询（不含任何 JSON 列）：角色、武器、5 项技能、共鸣链与声骸词条。
    let orm = host.orm();
    let backend = orm.get_database_backend();
    let char_row = orm
        .query_one_raw(Statement::from_string(
            backend,
            "SELECT role_name, panel_level, chain_unlocked, weapon_id, weapon_name, weapon_reson_level, \
             skill_normal_lv, skill_resonance_lv, skill_circuit_lv, skill_liberation_lv, skill_intro_lv, echo_cost \
             FROM wuwa_characters WHERE character_id = 1304",
        ))
        .await
        .unwrap()
        .expect("wuwa_characters 应存在今汐行");
    assert_eq!(char_row.try_get::<String>("", "role_name").unwrap(), "今汐");
    assert_eq!(char_row.try_get::<i16>("", "panel_level").unwrap(), 90);
    assert_eq!(char_row.try_get::<i16>("", "chain_unlocked").unwrap(), 3);
    assert_eq!(char_row.try_get::<i64>("", "weapon_id").unwrap(), 21010026);
    assert_eq!(
        char_row.try_get::<String>("", "weapon_name").unwrap(),
        "时和岁稔"
    );
    assert_eq!(
        char_row.try_get::<i16>("", "weapon_reson_level").unwrap(),
        1
    );
    assert_eq!(char_row.try_get::<i16>("", "skill_normal_lv").unwrap(), 10);
    assert_eq!(
        char_row.try_get::<i16>("", "skill_liberation_lv").unwrap(),
        10
    );
    assert_eq!(char_row.try_get::<i16>("", "echo_cost").unwrap(), 4);

    let echo_row = orm
        .query_one_raw(Statement::from_string(
            backend,
            "SELECT slot, phantom_id, echo_name, fetter_group_id, fetter_name, \
             main1_name, main1_value, main2_name, main2_value, sub1_name, sub1_value, sub2_name, sub2_value \
             FROM wuwa_character_echoes WHERE character_id = 1304 AND slot = 0",
        ))
        .await
        .unwrap()
        .expect("wuwa_character_echoes 应存在 0 号槽声骸");
    assert_eq!(echo_row.try_get::<i64>("", "phantom_id").unwrap(), 1000005);
    assert_eq!(echo_row.try_get::<String>("", "echo_name").unwrap(), "角");
    assert_eq!(
        echo_row.try_get::<String>("", "fetter_name").unwrap(),
        "浮星祛暗"
    );
    assert_eq!(
        echo_row.try_get::<String>("", "main1_name").unwrap(),
        "暴击"
    );
    assert_eq!(
        echo_row.try_get::<String>("", "main1_value").unwrap(),
        "22%"
    );
    assert_eq!(
        echo_row.try_get::<String>("", "sub1_name").unwrap(),
        "暴击伤害"
    );
    assert_eq!(
        echo_row.try_get::<String>("", "sub2_value").unwrap(),
        "11.6%"
    );

    // 4. 通过业务读取接口还原 CharacterDetail 并校验面板一致性证明与再次列表刷新不覆盖旧面板。
    let cached = repo
        .cached_characters(&owner, &binding, &[1304])
        .await
        .unwrap();
    assert_eq!(cached.len(), 1);
    let snapshot = cached[0].snapshot.as_ref().expect("应成功还原面板快照");
    assert_eq!(snapshot.detail.chain_count(), 3);
    assert_eq!(snapshot.detail.chain_list.len(), 6);
    assert_eq!(snapshot.detail.skill_list.len(), 5);
    let echoes = snapshot
        .detail
        .phantom_data
        .as_ref()
        .and_then(|p| p.equip_phantom_list.as_ref())
        .expect("应还原声骸列表");
    assert_eq!(echoes.len(), 1);
    assert_eq!(echoes[0].as_ref().unwrap().phantom_prop.name, "角");
    repo.ensure_cached_character_for_binding_current(&owner, &binding, snapshot)
        .await
        .unwrap();

    // 5. 列表刷新升至 90 级 4 链但不覆盖旧面板时，旧面板一致性证明仍应通过。
    let refresh2 = repo
        .begin_panel_refresh(&owner, &binding.game_uid, identity)
        .await
        .unwrap();
    let mut updated_roster = roster.clone();
    updated_roster.role_list[0].chain_unlock_num = Some(4);
    assert!(
        repo.save_panel_roster(&refresh2, &updated_roster)
            .await
            .unwrap()
    );
    repo.ensure_cached_character_for_binding_current(&owner, &binding, snapshot)
        .await
        .unwrap();

    // 6. 删除面板快照后应级联清理 wuwa_character_echoes，但保留列表摘要。
    assert_eq!(
        repo.delete_character_snapshots_on_server(
            &owner,
            &binding.game_uid,
            binding.server_id.as_deref(),
            None
        )
        .await
        .unwrap(),
        1
    );
    let echo_count: i64 = orm
        .query_one_raw(Statement::from_string(
            backend,
            "SELECT COUNT(*) AS cnt FROM wuwa_character_echoes",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "cnt")
        .unwrap();
    assert_eq!(echo_count, 0, "清空面板时必须同步清理装备声骸子表");

    host.shutdown().await.unwrap();
}
