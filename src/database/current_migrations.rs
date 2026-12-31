//! 鸣潮插件跨库基线迁移声明（SQLite 与 PostgreSQL 共享统一语义模型）。
use nuono_plugin::{PluginMigration, PluginMigrationForBackend};

pub fn migrations() -> Vec<PluginMigration> {
    migrations_for_backends()
        .into_iter()
        .map(|migration| PluginMigration {
            version: migration.version,
            description: migration.description,
            sql: migration.pg_sql,
        })
        .collect()
}

pub fn migrations_for_backends() -> Vec<PluginMigrationForBackend> {
    vec![PluginMigrationForBackend {
        version: 1,
        description: "initialize portable WuWaNN storage".into(),
        pg_sql: include_str!("first_release_postgres.sql").into(),
        sqlite_sql: include_str!("first_release_sqlite.sql").into(),
    }]
}

#[cfg(test)]
mod tests {
    use crate::database::{
        aggregate_bindings::bindings,
        aggregate_gacha::records,
        aggregate_group_members::entity as group_members,
        storage_scalars::{JsonText, UtcMillis},
    };
    use nuono_plugin_orm::{
        DatabaseOrmExt,
        sea_orm::{ActiveValue::Set, ConnectionTrait, EntityTrait, Statement},
    };

    #[tokio::test]
    async fn first_release_schema_keeps_json_text_milliseconds_and_full_width_ids() {
        let host = nuono_storage::test_support::test_db(2).await;
        let db = crate::database::compact_catalog::test_database(host.clone());
        crate::database::register_test_storage(&host).await;
        let repo = crate::database::WwRepository::new(db.clone());
        let native = crate::identity::NativeOwner::new(
            nuono_plugin::RuntimeBotRoute::new("onebot", "portable-fixture", "bot"),
            nuono_plugin::domain::IdentityRef::new(
                nuono_plugin::domain::Platform::OneBot,
                nuono_plugin::domain::IdentityKind::User,
                nuono_plugin::domain::IdentityScheme::Native,
                "portable-user",
                None::<String>,
            )
            .unwrap(),
        )
        .unwrap();
        let owner = repo.resolve_owner(&native).await.unwrap();
        let binding_id = i64::from(i32::MAX) + 37;
        let member_id = i64::from(i32::MAX) + 91;
        let millis = 1_791_234_567_891_i64;
        let at = UtcMillis::from_millis(millis).unwrap();
        let extra = serde_json::json!({"message":"跨库🙂", "native_id":9_007_199_254_740_993_i64});

        bindings::Entity::insert(bindings::ActiveModel {
            id: Set(binding_id),
            owner_user_id: Set(owner.storage_key()),
            server_id: Set("server-a".into()),
            game_uid: Set("100000099".into()),
            created_at: Set(at),
            updated_at: Set(at),
            ..Default::default()
        })
        .exec_without_returning(&db.orm())
        .await
        .unwrap();

        group_members::Entity::insert(group_members::ActiveModel {
            id: Set(member_id),
            group_id: Set(42),
            binding_id: Set(binding_id),
            enabled: Set(true),
            revision: Set(1),
            created_at: Set(at),
            updated_at: Set(at),
        })
        .exec_without_returning(&db.orm())
        .await
        .unwrap();

        records::Entity::insert(records::ActiveModel {
            id: Set("portable-json-test".into()),
            binding_id: Set(binding_id),
            sequence: Set(1),
            pool_id: Set(1),
            position: Set(0),
            resource_id: Set(1304),
            quality_level: Set(5),
            resource_type: Set("角色".into()),
            name: Set("今汐".into()),
            item_count: Set(1),
            pulled_at: Set("2026-11-12 09:03:32".into()),
            source: Set("test".into()),
            source_order: Set(0),
            extra_json: Set(JsonText::from(extra.clone())),
            deleted: Set(false),
            created_at: Set(at),
            updated_at: Set(at),
            ..Default::default()
        })
        .exec_without_returning(&db.orm())
        .await
        .unwrap();

        let member = group_members::Entity::find_by_id(member_id)
            .one(&db.orm())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(member.id, member_id);
        assert_eq!(member.binding_id, binding_id);
        assert_eq!(member.created_at.timestamp_millis(), millis);

        let raw = db
            .orm()
            .query_one_raw(Statement::from_string(
                db.orm().get_database_backend(),
                "SELECT extra_json, created_at FROM wuwa_gacha_records WHERE id = 'portable-json-test'"
                    .to_owned(),
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            raw.try_get::<String>("", "extra_json").unwrap(),
            extra.to_string()
        );
        assert_eq!(raw.try_get::<i64>("", "created_at").unwrap(), millis);
    }
}
