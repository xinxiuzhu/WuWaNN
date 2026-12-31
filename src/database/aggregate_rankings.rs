//! Submitted game results. Ownership is always resolved through the current binding.
use super::{
    Binding, WwRepository,
    aggregate_bindings::bindings,
    aggregate_group_members::entity as memberships,
    storage_scalars::{JsonText, UtcMillis},
};
use crate::{identity::ResolvedOwner, native_delivery::NativeNotificationTarget};
use anyhow::{Result, anyhow, ensure};
use nuono_plugin::RuntimeBotRoute;
use nuono_plugin_orm::{
    DatabaseOrmExt,
    sea_orm::{
        self, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
        sea_query::OnConflict,
    },
};
use serde::Serialize;

pub mod entity {
    use nuono_plugin_orm::sea_orm;
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "wuwa_rankings")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i64,
        pub binding_id: i64,
        pub kind: String,
        pub period: String,
        pub region: i64,
        pub record_key: String,
        pub revision: i64,
        pub score: Option<f64>,
        pub score_text: Option<String>,
        pub observed_at: Option<super::UtcMillis>,
        pub submitted_at: Option<super::UtcMillis>,
        pub source_kind: String,
        pub content_digest: String,
        pub detail_json: super::JsonText,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
#[derive(Clone, Debug, Serialize, nuono_plugin_orm::sea_orm::FromQueryResult)]
pub(crate) struct Header {
    pub id: i64,
    pub binding_id: i64,
    pub kind: String,
    pub period: String,
    pub region: i64,
    pub record_key: String,
    pub revision: i64,
    pub score: Option<f64>,
    pub score_text: Option<String>,
    pub observed_at: Option<UtcMillis>,
    pub submitted_at: Option<UtcMillis>,
    pub source_kind: String,
    pub content_digest: String,
}
pub(crate) fn headers() -> nuono_plugin_orm::sea_orm::Select<entity::Entity> {
    use entity::Column::*;
    entity::Entity::find()
        .select_only()
        .columns([
            Id,
            BindingId,
            Kind,
            Period,
            Region,
            RecordKey,
            Revision,
            Score,
            ScoreText,
            ObservedAt,
            SubmittedAt,
            SourceKind,
            ContentDigest,
        ])
        .order_by_asc(entity::Column::Id)
}
pub(crate) async fn find_on(
    db: &impl ConnectionTrait,
    binding: &Binding,
    kind: &str,
    key: &str,
) -> Result<Option<entity::Model>> {
    let binding = WwRepository::require_binding_on(db, binding).await?;
    Ok(entity::Entity::find()
        .filter(entity::Column::BindingId.eq(binding.id))
        .filter(entity::Column::Kind.eq(kind))
        .filter(entity::Column::RecordKey.eq(key))
        .one(db)
        .await?)
}
/// Caller holds the binding write lock and has compared the previous revision.
pub(crate) async fn save_on(db: &impl ConnectionTrait, row: entity::ActiveModel) -> Result<()> {
    entity::Entity::insert(row)
        .on_conflict(
            OnConflict::columns([
                entity::Column::BindingId,
                entity::Column::Kind,
                entity::Column::RecordKey,
            ])
            .update_columns([
                entity::Column::Period,
                entity::Column::Region,
                entity::Column::Revision,
                entity::Column::Score,
                entity::Column::ScoreText,
                entity::Column::ObservedAt,
                entity::Column::SubmittedAt,
                entity::Column::SourceKind,
                entity::Column::ContentDigest,
                entity::Column::DetailJson,
            ])
            .to_owned(),
        )
        .exec(db)
        .await?;
    Ok(())
}
pub(crate) fn score_text(value: u64) -> String {
    format!("{value:020}")
}
pub(crate) fn parse_score(value: &str) -> Result<u64> {
    let parsed = value.parse::<u64>().map_err(|_| anyhow!("挑战分数无效"))?;
    ensure!(
        score_text(parsed) == value,
        "挑战分数必须使用完整20位十进制"
    );
    Ok(parsed)
}
/// JSON keeps unsigned scores as decimal strings so both databases preserve all 64 bits.
pub(crate) mod u64_string {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    pub fn serialize<S: Serializer>(value: &u64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&value.to_string())
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        let value = String::deserialize(d)?;
        let n = value.parse::<u64>().map_err(D::Error::custom)?;
        if n.to_string() != value {
            return Err(D::Error::custom("noncanonical unsigned integer"));
        }
        Ok(n)
    }
}
pub(crate) mod optional_u64_string {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    pub fn serialize<S: Serializer>(value: &Option<u64>, s: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(n) => s.serialize_some(&n.to_string()),
            None => s.serialize_none(),
        }
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
        Option::<String>::deserialize(d)?
            .map(|value| {
                let n = value.parse::<u64>().map_err(D::Error::custom)?;
                if n.to_string() != value {
                    return Err(D::Error::custom("noncanonical unsigned integer"));
                }
                Ok(n)
            })
            .transpose()
    }
}
pub(crate) struct RankedBinding {
    pub binding: bindings::Model,
    pub owner: ResolvedOwner,
}
pub(crate) struct ScopeBindings {
    pub rows: Vec<RankedBinding>,
    pub digest: String,
}
/// Only explicitly enrolled group bindings, or this bot's currently valid identities.
pub(crate) async fn scope_bindings(
    repo: &WwRepository,
    actor: &ResolvedOwner,
    route: &RuntimeBotRoute,
    target: Option<&NativeNotificationTarget>,
    requires_login: bool,
) -> Result<ScopeBindings> {
    repo.ensure_owner_current(actor).await?;
    ensure!(actor.native().route() == route, "排行榜机器人路由不一致");
    let mut query = bindings::Entity::find()
        .filter(bindings::Column::IsBound.eq(true))
        .order_by_asc(bindings::Column::Id);
    let mut policy = None;
    let mut members = Vec::new();
    let login = if let Some(target) = target {
        super::groups::require_group_owner(actor, target)?;
        let group = repo.ensure_group(target).await?;
        let config = repo.db.group_configuration_for_task(&group).await?;
        ensure!(config.enabled, "本群已停用鸣潮插件");
        let login = config
            .values
            .get("rank_requires_login")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(requires_login);
        policy = Some((group.id, group.revision, config.revision, login));
        members = memberships::Entity::find()
            .select_only()
            .columns([
                memberships::Column::BindingId,
                memberships::Column::Revision,
            ])
            .filter(memberships::Column::GroupId.eq(group.id))
            .filter(memberships::Column::Enabled.eq(true))
            .order_by_asc(memberships::Column::BindingId)
            .limit(2049)
            .into_tuple::<(i64, i64)>()
            .all(&repo.db.orm())
            .await?;
        ensure!(
            members.len() <= 2048,
            "完整排行范围超过2048个绑定关联，未截断"
        );
        query = query.filter(bindings::Column::Id.is_in(members.iter().map(|r| r.0)));
        login
    } else {
        requires_login
    };
    if login {
        query = query.filter(bindings::Column::Verified.eq(true));
    }
    let mut rows = Vec::new();
    let mut cursor = 0;
    // Paginate unrelated bots rather than truncating before checking current identity ownership.
    loop {
        let page = query
            .clone()
            .filter(bindings::Column::Id.gt(cursor))
            .limit(256)
            .all(&repo.db.orm())
            .await?;
        if page.is_empty() {
            break;
        }
        for binding in page {
            cursor = binding.id;
            let owner = if target.is_some() {
                repo.owner_for_key(binding.owner_user_id).await?
            } else {
                repo.owner_for_route(binding.owner_user_id, route).await?
            };
            if let Some(owner) = owner {
                rows.push(RankedBinding { binding, owner });
                ensure!(rows.len() <= 2048, "完整排行范围超过2048个绑定关联，未截断");
            }
        }
    }
    let authority = rows
        .iter()
        .map(|r| {
            (
                &r.owner.access,
                r.owner.revision(),
                r.binding.id,
                r.binding.owner_user_id,
                &r.binding.game_uid,
                &r.binding.server_id,
                r.binding.is_default,
                r.binding.verified,
            )
        })
        .collect::<Vec<_>>();
    let digest = super::training::digest(&(
        route,
        target,
        requires_login,
        login,
        policy,
        members,
        authority,
    ))?;
    repo.ensure_owner_current(actor).await?;
    Ok(ScopeBindings { rows, digest })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    #[test]
    fn unsigned_score_preserves_extremes_and_sort_order() {
        let values = [0, 1, i64::MAX as u64, (i64::MAX as u64) + 1, u64::MAX];
        let encoded = values.map(score_text);
        for (value, text) in values.iter().zip(&encoded) {
            assert_eq!(parse_score(text).unwrap(), *value);
        }
        assert!(encoded.windows(2).all(|v| v[0] < v[1]));
        assert!(parse_score("1").is_err());
        assert!(parse_score("18446744073709551616").is_err());
    }
    #[test]
    fn unsigned_json_round_trips_above_signed_range() {
        #[derive(Debug, Serialize, Deserialize, PartialEq)]
        struct Scores {
            #[serde(with = "u64_string")]
            total: u64,
            #[serde(with = "optional_u64_string")]
            team: Option<u64>,
        }
        let value = Scores {
            total: u64::MAX,
            team: Some(u64::MAX - 1),
        };
        let json = serde_json::to_value(&value).unwrap();
        assert!(json["total"].is_string());
        assert_eq!(serde_json::from_value::<Scores>(json).unwrap(), value);
    }
}
