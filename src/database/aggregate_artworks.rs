//! Shared artwork records and bounded native alias metadata.
pub mod entity {
    use nuono_plugin_orm::sea_orm;
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "wuwa_artworks")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub kind: String,
        pub character_id: i64,
        pub blob_sha256: String,
        pub bytes: i64,
        pub width: i64,
        pub height: i64,
        pub media_type: String,
        pub enabled: bool,
        pub revision: i64,
        pub actor: Option<String>,
        pub aliases_json: crate::database::storage_scalars::JsonText,
        pub created_at: crate::database::storage_scalars::UtcMillis,
        pub updated_at: crate::database::storage_scalars::UtcMillis,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
