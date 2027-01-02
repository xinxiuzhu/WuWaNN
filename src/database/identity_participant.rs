//! 鸣潮插件账号合并参与方：直接按 Nuono 内部 `user_id` 合并 `wuwa_bindings` 及账号级 KV 状态（平台路由与配装卡）；
//! 推送订阅已迁至宿主 `nuono_plugin_subscriptions`，由框架账号合并流程自动原子迁移与去重。
//!
//! 关键不变量：
//! - `wuwa_bindings.kuro_account_id` 存放库洛侧稳定的外部 `userId`（TEXT），而非 `kurohead` 自增主键；
//!   因此 `kurohead` 与 `wuwann` 在同一数据库事务内可按任意顺序独立合并，互不耦合；
//! - 当源账号与目标账号绑定了同一个 `(server_id, game_uid)` 时自动去重（保留已验证/已绑定/更新时间较晚者）；
//! - 当两边均存在 `is_default = true` 时保留目标账号默认项，并将源账号绑定 `is_default` 置为 `false`。

use std::sync::Arc;

use nuono_host_ext::{
    AccountMergeContext, AccountMergeParticipant, AccountMergeRead, AccountMergeTransaction,
    MergeStateRecord,
};
use nuono_plugin::error::{NuonoError, Result};
use nuono_plugin_orm::sea_orm::{DbBackend, FromQueryResult, Statement};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    aggregate_bindings::bindings,
    local_challenge::{LOCAL_CHALLENGES_COLLECTION, LocalChallengeRecord},
    owners::{OWNER_ROUTES_COLLECTION, OWNER_ROUTES_KEY, OwnerRouteBook},
};
use crate::card_import::store::{CARD_IMPORT_BOOK_KEY, CARD_IMPORT_COLLECTION, CardBook};
use crate::pcap::{PCAP_BASELINE_COLLECTION, PcapBaseline};
use crate::teamconfig::presets::{SAVED_TEAMS_BOOK_KEY, SAVED_TEAMS_COLLECTION, SavedTeamBook};

pub(crate) struct IdentityParticipant;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    schema_version: u32,
    source_user_id: i64,
    target_user_id: i64,
    digest: String,
    summary: String,
}

fn invalid(message: impl Into<String>) -> NuonoError {
    NuonoError::Validation(message.into())
}

fn convert(error: impl std::fmt::Display) -> NuonoError {
    invalid(error.to_string())
}

fn bool_value(backend: DbBackend, value: bool) -> nuono_plugin_orm::sea_orm::Value {
    if backend == DbBackend::Postgres {
        value.into()
    } else {
        i64::from(value).into()
    }
}

async fn binding_rows(data: &dyn AccountMergeRead, user_id: i64) -> Result<Vec<bindings::Model>> {
    data.query(Statement::from_sql_and_values(
        data.backend(),
        "SELECT * FROM wuwa_bindings WHERE owner_user_id = $1 ORDER BY id",
        [user_id.into()],
    ))
    .await?
    .iter()
    .map(|r| bindings::Model::from_query_result(r, "").map_err(convert))
    .collect()
}

/// 比较同一 `(server_id, game_uid)` 的两条绑定，返回是否由源记录胜出：
/// 已验证优先，其次已绑定优先，最后更新时间严格更晚者胜出（平局保留目标记录）。
fn source_binding_wins(source: &bindings::Model, target: &bindings::Model) -> bool {
    (
        source.verified,
        source.is_bound,
        source.updated_at.timestamp_millis(),
    ) > (
        target.verified,
        target.is_bound,
        target.updated_at.timestamp_millis(),
    )
}

async fn delete_binding_and_children(
    tx: &dyn AccountMergeTransaction,
    binding_id: i64,
) -> Result<()> {
    tx.execute(Statement::from_sql_and_values(
        tx.backend(),
        "DELETE FROM wuwa_group_members WHERE binding_id = $1",
        [binding_id.into()],
    ))
    .await?;
    tx.execute(Statement::from_sql_and_values(
        tx.backend(),
        "DELETE FROM wuwa_gacha_records WHERE binding_id = $1",
        [binding_id.into()],
    ))
    .await?;
    tx.execute(Statement::from_sql_and_values(
        tx.backend(),
        "DELETE FROM wuwa_rankings WHERE binding_id = $1",
        [binding_id.into()],
    ))
    .await?;
    tx.execute(Statement::from_sql_and_values(
        tx.backend(),
        "DELETE FROM wuwa_character_echoes WHERE binding_id = $1",
        [binding_id.into()],
    ))
    .await?;
    tx.execute(Statement::from_sql_and_values(
        tx.backend(),
        "DELETE FROM wuwa_characters WHERE binding_id = $1",
        [binding_id.into()],
    ))
    .await?;
    tx.execute(Statement::from_sql_and_values(
        tx.backend(),
        "DELETE FROM wuwa_bindings WHERE id = $1",
        [binding_id.into()],
    ))
    .await?;
    Ok(())
}

async fn preview(
    data: &dyn AccountMergeRead,
    source_user_id: i64,
    target_user_id: i64,
) -> Result<Plan> {
    if source_user_id == target_user_id {
        return Err(invalid("鸣潮源账号与目标账号相同"));
    }
    let source_bindings = binding_rows(data, source_user_id).await?;
    let target_bindings = binding_rows(data, target_user_id).await?;
    let source_state = data.account_state(source_user_id).await?;
    let target_state = data.account_state(target_user_id).await?;

    let deduplicated = source_bindings
        .iter()
        .filter(|sb| {
            target_bindings
                .iter()
                .any(|tb| tb.server_id == sb.server_id && tb.game_uid == sb.game_uid)
        })
        .count();

    let snapshot = serde_json::json!({
        "source_user_id": source_user_id,
        "target_user_id": target_user_id,
        "source_bindings": source_bindings.iter().map(|b| (
            b.id,
            &b.game_uid,
            &b.server_id,
            &b.kuro_account_id,
            b.verified,
            b.is_default,
            b.is_bound,
            b.updated_at.timestamp_millis(),
            b.gacha_revision,
            b.panel_revision,
            b.presentation_revision,
            b.stamina_revision
        )).collect::<Vec<_>>(),
        "target_bindings": target_bindings.iter().map(|b| (
            b.id,
            &b.game_uid,
            &b.server_id,
            &b.kuro_account_id,
            b.verified,
            b.is_default,
            b.is_bound,
            b.updated_at.timestamp_millis(),
            b.gacha_revision,
            b.panel_revision,
            b.presentation_revision,
            b.stamina_revision
        )).collect::<Vec<_>>(),
        "source_state": source_state,
        "target_state": target_state,
    });
    let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&snapshot)?));
    Ok(Plan {
        schema_version: 1,
        source_user_id,
        target_user_id,
        digest,
        summary: format!(
            "转入 {} 个鸣潮角色（其中 {} 个重复角色按已验证/较新规则自动去重）及其面板、抽卡与排行",
            source_bindings.len(),
            deduplicated
        ),
    })
}

async fn merge_owner_routes(
    tx: &dyn AccountMergeTransaction,
    source_user_id: i64,
    target_user_id: i64,
) -> Result<()> {
    let source_records = tx.account_state(source_user_id).await?;
    if source_records.is_empty() {
        return Ok(());
    }
    let target_records = tx.account_state(target_user_id).await?;

    for src in source_records {
        let existing_target = target_records
            .iter()
            .find(|r| r.collection == src.collection && r.key == src.key);
        if src.collection == OWNER_ROUTES_COLLECTION && src.key == OWNER_ROUTES_KEY {
            let src_book: OwnerRouteBook = serde_json::from_value(src.value.clone())?;
            let mut merged = match existing_target {
                Some(dst) => serde_json::from_value::<OwnerRouteBook>(dst.value.clone())?,
                None => OwnerRouteBook {
                    schema_version: 1,
                    routes: Default::default(),
                },
            };
            for (id, route) in src_book.routes {
                merged.routes.entry(id).or_insert(route);
            }
            if merged.routes.len() > 128 {
                return Err(invalid("合并后鸣潮平台路由超过 128 个"));
            }
            tx.put_account_state(
                target_user_id,
                MergeStateRecord {
                    collection: OWNER_ROUTES_COLLECTION.to_owned(),
                    key: OWNER_ROUTES_KEY.to_owned(),
                    value_version: 1,
                    value: serde_json::to_value(&merged)?,
                },
            )
            .await?;
        } else if src.collection == CARD_IMPORT_COLLECTION && src.key == CARD_IMPORT_BOOK_KEY {
            let src_book: CardBook = serde_json::from_value(src.value.clone())?;
            let mut merged = match existing_target {
                Some(dst) => serde_json::from_value::<CardBook>(dst.value.clone())?,
                None => CardBook::default(),
            };
            merged.merge_from(src_book);
            tx.put_account_state(
                target_user_id,
                MergeStateRecord {
                    collection: CARD_IMPORT_COLLECTION.to_owned(),
                    key: CARD_IMPORT_BOOK_KEY.to_owned(),
                    value_version: 1,
                    value: serde_json::to_value(&merged)?,
                },
            )
            .await?;
        } else if src.collection == SAVED_TEAMS_COLLECTION && src.key == SAVED_TEAMS_BOOK_KEY {
            let src_book: SavedTeamBook = serde_json::from_value(src.value.clone())?;
            let mut merged = match existing_target {
                Some(dst) => serde_json::from_value::<SavedTeamBook>(dst.value.clone())?,
                None => SavedTeamBook::default(),
            };
            merged.merge_from(src_book);
            tx.put_account_state(
                target_user_id,
                MergeStateRecord {
                    collection: SAVED_TEAMS_COLLECTION.to_owned(),
                    key: SAVED_TEAMS_BOOK_KEY.to_owned(),
                    value_version: 1,
                    value: serde_json::to_value(&merged)?,
                },
            )
            .await?;
        } else if src.collection == PCAP_BASELINE_COLLECTION {
            let src_base: PcapBaseline = serde_json::from_value(src.value.clone())?;
            let keep_src = match existing_target {
                Some(dst) => {
                    let dst_base: PcapBaseline = serde_json::from_value(dst.value.clone())?;
                    src_base.saved_at_ms > dst_base.saved_at_ms
                }
                None => true,
            };
            if keep_src {
                tx.put_account_state(target_user_id, src.clone()).await?;
            }
        } else if src.collection == LOCAL_CHALLENGES_COLLECTION {
            let src_rec: LocalChallengeRecord = serde_json::from_value(src.value.clone())?;
            let keep_src = match existing_target {
                Some(dst) => {
                    let dst_rec: LocalChallengeRecord = serde_json::from_value(dst.value.clone())?;
                    src_rec.uploaded_at_ms > dst_rec.uploaded_at_ms
                }
                None => true,
            };
            if keep_src {
                tx.put_account_state(target_user_id, src.clone()).await?;
            }
        } else if existing_target.is_none() {
            tx.put_account_state(target_user_id, src.clone()).await?;
        }
        tx.delete_account_state(source_user_id, &src.collection, &src.key)
            .await?;
    }
    Ok(())
}

async fn apply(
    tx: &dyn AccountMergeTransaction,
    source_user_id: i64,
    target_user_id: i64,
    approved: &serde_json::Value,
) -> Result<()> {
    let plan: Plan = serde_json::from_value(approved.clone())?;
    let current = preview(tx, source_user_id, target_user_id).await?;
    if plan.schema_version != 1
        || plan.digest != current.digest
        || plan.source_user_id != source_user_id
        || plan.target_user_id != target_user_id
    {
        return Err(invalid("鸣潮数据在确认后发生变化，请重新预览"));
    }

    let now = chrono::Utc::now().timestamp_millis();
    let backend = tx.backend();

    let source_bindings = binding_rows(tx, source_user_id).await?;
    let target_bindings = binding_rows(tx, target_user_id).await?;
    let target_has_default = target_bindings.iter().any(|b| b.is_default);
    let mut restored_default_binding_id: Option<i64> = None;

    // 1. 先处理同 (server_id, game_uid) 的重复绑定：保留已验证/较新一条，保留外部 kuro_account_id 不变。
    for sb in &source_bindings {
        let Some(tb) = target_bindings
            .iter()
            .find(|tb| tb.server_id == sb.server_id && tb.game_uid == sb.game_uid)
        else {
            continue;
        };
        if source_binding_wins(sb, tb) {
            if tb.is_default {
                restored_default_binding_id = Some(sb.id);
            }
            delete_binding_and_children(tx, tb.id).await?;
            tx.execute(Statement::from_sql_and_values(
                backend,
                "UPDATE wuwa_bindings SET owner_user_id = $1, is_default = $2, updated_at = $3 WHERE id = $4",
                [
                    target_user_id.into(),
                    bool_value(backend, false),
                    now.into(),
                    sb.id.into(),
                ],
            ))
            .await?;
        } else {
            delete_binding_and_children(tx, sb.id).await?;
        }
    }

    // 2. 迁移源账号下所有剩余绑定：若目标已有默认项，源绑定的 is_default 全部置为 false。
    if target_has_default {
        tx.execute(Statement::from_sql_and_values(
            backend,
            "UPDATE wuwa_bindings SET owner_user_id = $1, is_default = $2, updated_at = $3 WHERE owner_user_id = $4",
            [
                target_user_id.into(),
                bool_value(backend, false),
                now.into(),
                source_user_id.into(),
            ],
        ))
        .await?;
    } else {
        tx.execute(Statement::from_sql_and_values(
            backend,
            "UPDATE wuwa_bindings SET owner_user_id = $1, updated_at = $2 WHERE owner_user_id = $3",
            [target_user_id.into(), now.into(), source_user_id.into()],
        ))
        .await?;
    }

    // 3. 若目标原默认绑定在去重中被同 UID 的更优源绑定替代，则把默认标记交还给胜出绑定。
    if let Some(winner_id) = restored_default_binding_id {
        tx.execute(Statement::from_sql_and_values(
            backend,
            "UPDATE wuwa_bindings SET is_default = $1, updated_at = $2 WHERE id = $3",
            [bool_value(backend, true), now.into(), winner_id.into()],
        ))
        .await?;
    }

    // 4. 合并账号级 KV 状态（平台路由与配装卡记录）；个人推送订阅由框架统一合并。
    merge_owner_routes(tx, source_user_id, target_user_id).await?;
    Ok(())
}

#[async_trait::async_trait]
impl AccountMergeParticipant for IdentityParticipant {
    fn version(&self) -> i64 {
        1
    }

    async fn preflight(
        &self,
        context: &AccountMergeContext,
        data: &dyn AccountMergeRead,
    ) -> Result<serde_json::Value> {
        let plan = preview(data, context.source_user_id, context.target_user_id).await?;
        Ok(serde_json::to_value(plan)?)
    }

    async fn apply(
        &self,
        context: &AccountMergeContext,
        plan: &serde_json::Value,
        tx: &dyn AccountMergeTransaction,
    ) -> Result<()> {
        apply(tx, context.source_user_id, context.target_user_id, plan).await
    }
}

pub(crate) fn merge() -> Arc<dyn AccountMergeParticipant> {
    Arc::new(IdentityParticipant)
}
