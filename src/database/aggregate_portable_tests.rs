//! Real registered ten-table migration, including framework identities and retained import proofs.
use nuono_plugin_orm::sea_orm::{ConnectionTrait, DbBackend, Statement, Value};
use nuono_storage::{Database, portable};

async fn execute(db: &impl ConnectionTrait, sql: &str, values: Vec<Value>) {
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        sql,
        values,
    ))
    .await
    .unwrap();
}
#[tokio::test]
#[ignore = "requires NUONO_TEST_DATABASE_BACKEND=postgres and an isolated PostgreSQL test administrator URL"]
async fn ten_table_sqlite_postgres_sqlite_preserves_every_registered_value_constraint_and_sequence()
{
    use nuono_plugin::domain::{IdentityKind, IdentityRef, IdentityScheme, Platform};
    let pg = nuono_storage::test_support::test_db(2).await;
    assert_eq!(
        pg.backend(),
        DbBackend::Postgres,
        "run this acceptance case with the isolated PostgreSQL test backend"
    );
    let database: String = pg
        .orm()
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT current_database() AS name",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "name")
        .unwrap();
    assert!(
        database.starts_with("nuono_test_"),
        "only test_support's disposable database can become an empty target"
    );
    let sqlite = Database::from_config(&nuono_storage::config::DatabaseConfig {
        url: "sqlite::memory:".into(),
        max_connections: 1,
    })
    .await
    .unwrap();
    super::register_test_storage(&sqlite).await;
    let native = |id: &str| {
        IdentityRef::new(
            Platform::OneBot,
            IdentityKind::User,
            IdentityScheme::Native,
            id,
            None::<String>,
        )
        .unwrap()
    };
    let identity = sqlite
        .resolve_plugin_identity(&native("9007199254740993001"))
        .await
        .unwrap();
    let spare = sqlite
        .resolve_plugin_identity(&native("9007199254740993002"))
        .await
        .unwrap();
    let identity_user_id = identity.active_user_id().unwrap();
    let spare_user_id = spare.active_user_id().unwrap();
    let binding = 9_007_199_254_740_995_i64;
    let ms = 1_700_000_000_123_i64;
    let json = r#"{"large":9007199254740993,"zero":0,"empty":"","null":null,"unicode":"鸣潮🌍","unknown_source_field":{"retained":true}}"#;
    execute(sqlite.orm(),"INSERT INTO wuwa_bindings(id,owner_user_id,server_id,game_uid,kuro_account_id,verified,created_at,updated_at) VALUES ($1,$2,'server-a','123456789','kuro_ext_1001',TRUE,$3,$3)",vec![binding.into(),identity_user_id.into(),ms.into()]).await;
    execute(sqlite.orm(),"INSERT INTO wuwa_bindings(id,owner_user_id,server_id,game_uid,created_at,updated_at) VALUES ($1,$2,'server-b','123456780',0,0)",vec![(binding+100).into(),spare_user_id.into()]).await;
    execute(
        sqlite.orm(),
        "DELETE FROM wuwa_bindings WHERE id=$1",
        vec![(binding + 100).into()],
    )
    .await;
    execute(sqlite.orm(),"INSERT INTO wuwa_characters(binding_id,character_id,role_name,star_level,attribute_id,attribute_name,weapon_type_id,weapon_type_name,roster_revision,roster_level,roster_breach,roster_chain_unlocked,panel_level,panel_breach,chain_unlocked,weapon_id,weapon_name,weapon_type,weapon_star_level,weapon_level,weapon_breach,weapon_reson_level,skill_normal_lv,skill_resonance_lv,skill_circuit_lv,skill_liberation_lv,skill_intro_lv,echo_cost,panel_revision,panel_refresh_revision,panel_schema_version,panel_rules_version,panel_resource_version,panel_server_id,panel_source,panel_hash,panel_checked_at,panel_changed_at) VALUES ($1,1304,'今汐',5,5,'衍射',1,'长刃',1,90,6,2,90,6,2,21010026,'时和岁稔',1,5,90,6,1,10,10,10,10,10,4,1,1,1,2,'portable','server-a','kuro_api',$2,$3,$3)",vec![binding.into(),"a".repeat(64).into(),ms.into()]).await;
    execute(sqlite.orm(),"INSERT INTO wuwa_character_echoes(binding_id,character_id,slot,phantom_prop_id,phantom_id,echo_name,echo_cost,echo_quality,echo_level,fetter_group_id,fetter_name,fetter_num,main1_name,main1_value,main2_name,main2_value,sub1_name,sub1_value,sub2_name,sub2_value) VALUES ($1,1304,0,6000005,1000005,'角',4,5,25,5,'浮星祛暗',5,'暴击','22%','攻击','150','暴击伤害','21%','共鸣效率','11.6%')",vec![binding.into()]).await;
    execute(sqlite.orm(),"INSERT INTO wuwa_gacha_records(id,binding_id,sequence,pool_id,position,resource_id,quality_level,resource_type,name,item_count,pulled_at,source,source_order,extra_json,origin_json,deleted,created_at,updated_at) VALUES ('portable-pull',$1,1,1,0,1512,5,'角色','莉莉',1,'2026-11-12 09:03:32','wwuid_json',0,$2,NULL,TRUE,$3,$3)",vec![binding.into(),json.into(),ms.into()]).await;
    execute(sqlite.orm(),"INSERT INTO wuwa_rankings(binding_id,kind,period,region,record_key,revision,score,score_text,observed_at,submitted_at,source_kind,content_digest,detail_json) VALUES ($1,'training','',0,'training',1,3.5,NULL,$2,$2,'current',$3,$4)",vec![binding.into(),ms.into(),"c".repeat(64).into(),json.into()]).await;
    let unsigned_scores = [0_u64, 9_007_199_254_740_993, u64::MAX];
    for (index, score) in unsigned_scores.into_iter().enumerate() {
        execute(sqlite.orm(), "INSERT INTO wuwa_rankings(binding_id,kind,period,region,record_key,revision,score,score_text,observed_at,submitted_at,source_kind,content_digest,detail_json) VALUES ($1,'endless','portable-period',12,$2,1,NULL,$3,$4,$4,'current',$5,$6)", vec![binding.into(), format!("unsigned-{index}").into(), format!("{score:020}").into(), ms.into(), "e".repeat(64).into(), serde_json::json!({"score":score.to_string()}).to_string().into()]).await;
    }
    execute(sqlite.orm(),"INSERT INTO wuwa_group_members(group_id,binding_id,enabled,revision,created_at,updated_at) VALUES (101,$1,FALSE,2,$2,$2)",vec![binding.into(),ms.into()]).await;
    execute(sqlite.orm(),"INSERT INTO wuwa_artworks(id,kind,character_id,blob_sha256,bytes,width,height,media_type,enabled,revision,actor,aliases_json,created_at,updated_at) VALUES ($1,'panel',1001,$2,8,1,1,'image/png',FALSE,3,NULL,'[\"deadbeef\"]',$3,$3)",vec!["b".repeat(64).into(),"c".repeat(64).into(),ms.into()]).await;
    let schema = portable::registered_schema(sqlite.orm()).await.unwrap();
    let image = portable::export(sqlite.orm(), &schema).await.unwrap();
    let expected = [
        "wuwa_bindings",
        "wuwa_characters",
        "wuwa_character_echoes",
        "wuwa_gacha_records",
        "wuwa_rankings",
        "wuwa_group_members",
        "wuwa_artworks",
    ];
    let actual = image
        .tables
        .iter()
        .filter(|table| table.definition.name.starts_with("wuwa_"))
        .collect::<Vec<_>>();
    assert_eq!(actual.len(), 7);
    for name in expected {
        assert!(
            actual
                .iter()
                .any(|table| table.definition.name == name && !table.rows.is_empty()),
            "missing populated table {name}"
        );
    }
    let high = image
        .tables
        .iter()
        .find(|table| table.definition.name == "wuwa_bindings")
        .unwrap();
    assert!(
        high.sequences
            .iter()
            .any(|sequence| sequence.high_water.parse::<i64>().unwrap() >= binding + 100)
    );
    // test_support created this exact disposable database; no deployment database is touched.
    pg.orm()
        .execute_unprepared("DROP SCHEMA public CASCADE; CREATE SCHEMA public")
        .await
        .unwrap();
    portable::import(pg.orm(), &schema, &image).await.unwrap();
    portable::verify(pg.orm(), &schema, &image).await.unwrap();
    let pg_image = portable::export(pg.orm(), &schema).await.unwrap();
    let mut expected_pg = image.clone();
    expected_pg.deployment.as_mut().unwrap().source_backend = "postgres".into();
    assert_eq!(
        pg_image, expected_pg,
        "all rows, JSON text, ownership manifests and high-water marks must survive"
    );
    let mut options = nuono_plugin_orm::sea_orm::ConnectOptions::new("sqlite::memory:");
    options
        .min_connections(1)
        .max_connections(1)
        .map_sqlx_sqlite_opts(|options| options.foreign_keys(true));
    let returned = nuono_plugin_orm::sea_orm::Database::connect(options)
        .await
        .unwrap();
    portable::import(&returned, &schema, &pg_image)
        .await
        .unwrap();
    portable::verify(&returned, &schema, &pg_image)
        .await
        .unwrap();
    assert_eq!(portable::export(&returned, &schema).await.unwrap(), image);
    for conn in [pg.orm(), &returned] {
        let scores = conn
            .query_all_raw(Statement::from_string(
                conn.get_database_backend(),
                "SELECT score_text FROM wuwa_rankings WHERE kind='endless' ORDER BY score_text",
            ))
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.try_get::<String>("", "score_text").unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            scores,
            unsigned_scores.map(|score| format!("{score:020}")),
            "unsigned ranking precision and order must survive in both backends"
        );
        assert!(conn.execute_raw(Statement::from_sql_and_values(conn.get_database_backend(),"INSERT INTO wuwa_characters(binding_id,character_id,role_name,star_level,attribute_id,weapon_type_id,roster_revision,roster_level) VALUES ($1,9999,'测试角色',5,1,1,1,1)",vec![(binding+999).into()])).await.is_err(),"declared foreign keys must remain active");
        assert!(conn.execute_raw(Statement::from_sql_and_values(conn.get_database_backend(),"INSERT INTO wuwa_gacha_records(id,binding_id,sequence,pool_id,position,resource_id,quality_level,resource_type,name,item_count,pulled_at,source,source_order,extra_json,created_at,updated_at) VALUES ('duplicate-sequence',$1,1,1,0,1512,5,'角色','莉莉',1,'2026-11-12 09:03:32','wwuid_json',0,'{}',0,0)",vec![binding.into()])).await.is_err(),"unique sequence constraints must remain active");
    }
    execute(
        &returned,
        "INSERT INTO wuwa_bindings(owner_user_id,server_id,game_uid,created_at,updated_at) VALUES ($1,'server-c','123456799',0,0)",
        vec![spare_user_id.into()],
    )
    .await;
    let next: i64 = returned
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT id FROM wuwa_bindings WHERE owner_user_id=$1 AND game_uid='123456799'",
            vec![spare_user_id.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "id")
        .unwrap();
    assert!(
        next > binding + 100,
        "deleted high-water IDs must never be reused after both transfers"
    );
    returned.close().await.unwrap();
    sqlite.shutdown().await.unwrap();
    pg.shutdown().await.unwrap();
}
