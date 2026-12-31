//! 群排行成员归属关系表实体（`wuwa_group_members`）：仅维护群组与角色绑定的参与关系，与推送订阅彻底解耦。

pub mod entity {
    use nuono_plugin_orm::sea_orm;
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "wuwa_group_members")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i64,
        pub group_id: i64,
        pub binding_id: i64,
        pub enabled: bool,
        pub revision: i64,
        pub created_at: crate::database::storage_scalars::UtcMillis,
        pub updated_at: crate::database::storage_scalars::UtcMillis,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}
