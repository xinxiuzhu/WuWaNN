//! 绑定、角色面板与装备声骸持久化实体；缓存、展示偏好与定时任务版本号相互独立。
pub mod bindings {
    use nuono_plugin_orm::sea_orm;
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "wuwa_bindings")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i64,
        pub owner_user_id: i64,
        pub game_uid: String,
        pub server_id: String,
        pub is_default: bool,
        pub is_bound: bool,
        pub kuro_account_id: Option<String>,
        pub verified: bool,
        pub stamina_threshold: i64,
        pub stamina_repeat_minutes: i64,
        pub timezone: String,
        pub stamina_background_id: Option<i64>,
        pub presentation_revision: i64,
        pub gacha_revision: i64,
        pub gacha_next_sequence: i64,
        pub panel_revision: i64,
        pub panel_roster_revision: i64,
        pub panel_account_id: Option<String>,
        pub panel_refresh_key: Option<String>,
        pub panel_empty_cached_at: Option<crate::database::storage_scalars::UtcMillis>,
        pub stamina_revision: i64,
        pub stamina_enabled: bool,
        pub stamina_next_check_at: Option<crate::database::storage_scalars::UtcMillis>,
        pub stamina_last_energy: Option<i64>,
        pub stamina_episode_key: Option<String>,
        pub created_at: crate::database::storage_scalars::UtcMillis,
        pub updated_at: crate::database::storage_scalars::UtcMillis,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

pub mod characters {
    use nuono_plugin_orm::sea_orm;
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "wuwa_characters")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub binding_id: i64,
        #[sea_orm(primary_key, auto_increment = false)]
        pub character_id: i64,
        pub role_name: String,
        pub star_level: i16,
        pub attribute_id: i64,
        pub attribute_name: Option<String>,
        pub weapon_type_id: i64,
        pub weapon_type_name: Option<String>,
        pub roster_revision: Option<i64>,
        pub roster_level: Option<i16>,
        pub roster_breach: Option<i16>,
        pub roster_chain_unlocked: Option<i16>,
        pub panel_level: Option<i16>,
        pub panel_breach: Option<i16>,
        pub chain_unlocked: Option<i16>,
        pub weapon_id: Option<i64>,
        pub weapon_name: Option<String>,
        pub weapon_type: Option<i64>,
        pub weapon_star_level: Option<i16>,
        pub weapon_level: Option<i16>,
        pub weapon_breach: Option<i16>,
        pub weapon_reson_level: Option<i16>,
        pub skill_normal_lv: Option<i16>,
        pub skill_resonance_lv: Option<i16>,
        pub skill_circuit_lv: Option<i16>,
        pub skill_liberation_lv: Option<i16>,
        pub skill_intro_lv: Option<i16>,
        pub echo_cost: Option<i16>,
        pub panel_revision: Option<i64>,
        pub panel_refresh_revision: Option<i64>,
        pub panel_schema_version: Option<i64>,
        pub panel_rules_version: Option<i64>,
        pub panel_resource_version: Option<String>,
        pub panel_server_id: Option<String>,
        pub panel_source: Option<String>,
        pub panel_hash: Option<String>,
        pub panel_checked_at: Option<crate::database::storage_scalars::UtcMillis>,
        pub panel_changed_at: Option<crate::database::storage_scalars::UtcMillis>,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

pub mod character_echoes {
    use nuono_plugin_orm::sea_orm;
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "wuwa_character_echoes")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub binding_id: i64,
        #[sea_orm(primary_key, auto_increment = false)]
        pub character_id: i64,
        #[sea_orm(primary_key, auto_increment = false)]
        pub slot: i16,
        pub phantom_prop_id: i64,
        pub phantom_id: i64,
        pub echo_name: String,
        pub echo_cost: i16,
        pub echo_quality: i16,
        pub echo_level: i16,
        pub fetter_group_id: i64,
        pub fetter_name: String,
        pub fetter_num: i16,
        pub main1_name: Option<String>,
        pub main1_value: Option<String>,
        pub main2_name: Option<String>,
        pub main2_value: Option<String>,
        pub sub1_name: Option<String>,
        pub sub1_value: Option<String>,
        pub sub2_name: Option<String>,
        pub sub2_value: Option<String>,
        pub sub3_name: Option<String>,
        pub sub3_value: Option<String>,
        pub sub4_name: Option<String>,
        pub sub4_value: Option<String>,
        pub sub5_name: Option<String>,
        pub sub5_value: Option<String>,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
