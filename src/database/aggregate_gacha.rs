//! 抽卡记录持久化实体：核心业务字段全部以结构化列存储，仅在手动编辑或来源富化产生差异时写入 `origin_json`。
pub mod records {
    use nuono_plugin_orm::sea_orm;
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "wuwa_gacha_records")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub binding_id: i64,
        pub sequence: i64,
        pub pool_id: i16,
        pub position: i64,
        pub resource_id: i64,
        pub quality_level: i16,
        pub resource_type: String,
        pub name: String,
        pub item_count: i64,
        pub pulled_at: String,
        pub timezone_offset_minutes: Option<i64>,
        pub external_id: Option<String>,
        pub id_namespace: Option<String>,
        pub gacha_id: Option<String>,
        pub source: String,
        pub source_order: i64,
        pub extra_json: crate::database::storage_scalars::JsonText,
        pub origin_json: Option<crate::database::storage_scalars::JsonText>,
        pub deleted: bool,
        pub created_at: crate::database::storage_scalars::UtcMillis,
        pub updated_at: crate::database::storage_scalars::UtcMillis,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}
