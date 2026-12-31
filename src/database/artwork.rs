use anyhow::{Result, anyhow, ensure};
use chrono::{DateTime, Utc};
use nuono_plugin::db::{PluginStateCollection, PluginStateScope, PluginStateStamp, Transaction};
use nuono_plugin_orm::{DatabaseOrmExt, TransactionOrmExt, sea_orm};
use sea_orm::{
    ActiveModelTrait,
    ActiveValue::Set,
    ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect,
    sea_query::{Expr, ExprTrait},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{WwRepository, aggregate_artworks::entity as artworks};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtworkKind {
    Panel,
    Stamina,
}

impl ArtworkKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Panel => "panel",
            Self::Stamina => "stamina",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "panel" => Ok(Self::Panel),
            "stamina" => Ok(Self::Stamina),
            _ => Err(anyhow!("未知的鸣潮图片类型")),
        }
    }
}

impl std::str::FromStr for ArtworkKind {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        Self::parse(value)
    }
}

impl std::fmt::Display for ArtworkKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtworkBlob {
    pub sha256: String,
    pub bytes: i64,
    pub width: i64,
    pub height: i64,
    pub media_type: String,
}

impl ArtworkBlob {
    pub fn validate(&self) -> Result<()> {
        validate_hash(&self.sha256)?;
        ensure!(
            (1..=8 * 1024 * 1024).contains(&self.bytes),
            "图片大小超出限制"
        );
        ensure!(
            (1..=4096).contains(&self.width) && (1..=4096).contains(&self.height),
            "图片尺寸超出限制"
        );
        ensure!(
            matches!(
                self.media_type.as_str(),
                "image/png" | "image/jpeg" | "image/webp"
            ),
            "图片编码不受支持"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedArtwork {
    pub id: String,
    pub kind: ArtworkKind,
    pub character_id: i64,
    pub blob: ArtworkBlob,
    pub enabled: bool,
    pub revision: i64,
    pub created_at: DateTime<Utc>,
}

impl TryFrom<artworks::Model> for SharedArtwork {
    type Error = anyhow::Error;

    fn try_from(row: artworks::Model) -> Result<Self> {
        Ok(Self {
            id: row.id,
            kind: ArtworkKind::parse(&row.kind)?,
            character_id: row.character_id,
            blob: ArtworkBlob {
                sha256: row.blob_sha256,
                bytes: row.bytes,
                width: row.width,
                height: row.height,
                media_type: row.media_type,
            },
            enabled: row.enabled,
            revision: row.revision,
            created_at: crate::database::storage_scalars::application_time(row.created_at),
        })
    }
}

fn validate_hash(hash: &str) -> Result<()> {
    ensure!(
        hash.len() == 64
            && hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "图片摘要无效"
    );
    Ok(())
}

fn validate_character(character_id: i64) -> Result<()> {
    ensure!(character_id > 0, "角色编号无效");
    Ok(())
}

fn next_revision(revision: i64) -> Result<i64> {
    revision
        .checked_add(1)
        .ok_or_else(|| anyhow!("图片库版本已达上限"))
}

fn artwork_id(kind: ArtworkKind, character_id: i64, initial_blob_hash: &str) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            kind,
            character_id,
            initial_blob_hash
        ))?)
    ))
}

impl WwRepository {
    /// Indexed cursor scan for maintenance across all shared character galleries.
    pub async fn shared_artworks_global_page(
        &self,
        kind: ArtworkKind,
        after: Option<&str>,
        limit: u64,
    ) -> Result<Vec<SharedArtwork>> {
        let mut query = artworks::Entity::find()
            .filter(artworks::Column::Kind.eq(kind.as_str()))
            .filter(artworks::Column::Enabled.eq(true));
        if let Some(after) = after {
            validate_hash(after)?;
            query = query.filter(artworks::Column::Id.gt(after));
        }
        query
            .order_by_asc(artworks::Column::Id)
            .limit(limit.clamp(1, 200))
            .all(&self.db.orm())
            .await?
            .into_iter()
            .map(TryInto::try_into)
            .collect()
    }

    /// Explicit uploads may revive their own record without clearing a previous delete-all marker.
    pub async fn put_shared_artwork(
        &self,
        kind: ArtworkKind,
        character_id: i64,
        blob: &ArtworkBlob,
        actor: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<SharedArtwork> {
        validate_character(character_id)?;
        blob.validate()?;
        ensure!(
            actor.is_none_or(|value| !value.is_empty() && value.len() <= 512),
            "图片操作者身份无效"
        );
        let id = artwork_id(kind, character_id, &blob.sha256)?;
        let tx = self.db.begin().await?;
        let scope = Self::lock_artwork_scope(&tx, kind, character_id).await?;
        let existing = artworks::Entity::find_by_id(id.clone())
            .one(&tx.orm())
            .await?;
        let row = if let Some(existing) = existing {
            ensure!(
                existing.kind == kind.as_str() && existing.character_id == character_id,
                "图片身份发生冲突"
            );
            let current = SharedArtwork::try_from(existing.clone())?;
            if current.enabled && current.blob == *blob {
                return Ok(current);
            }
            let revision = next_revision(existing.revision)?;
            let mut update: artworks::ActiveModel = existing.into();
            update.blob_sha256 = Set(blob.sha256.clone());
            update.bytes = Set(blob.bytes);
            update.width = Set(blob.width);
            update.height = Set(blob.height);
            update.media_type = Set(blob.media_type.clone());
            update.enabled = Set(true);
            update.revision = Set(revision);
            update.actor = Set(actor.map(str::to_owned));
            update.updated_at = Set(crate::database::storage_scalars::store_time(now));
            update.update(&tx.orm()).await?
        } else {
            artworks::ActiveModel {
                id: Set(id),
                kind: Set(kind.as_str().into()),
                character_id: Set(character_id),
                blob_sha256: Set(blob.sha256.clone()),
                bytes: Set(blob.bytes),
                width: Set(blob.width),
                height: Set(blob.height),
                media_type: Set(blob.media_type.clone()),
                enabled: Set(true),
                revision: Set(0),
                actor: Set(actor.map(str::to_owned)),
                aliases_json: Set(serde_json::json!([]).into()),
                created_at: Set(crate::database::storage_scalars::store_time(now)),
                updated_at: Set(crate::database::storage_scalars::store_time(now)),
            }
            .insert(&tx.orm())
            .await?
        };
        Self::advance_artwork_scope(&tx, &scope).await?;
        tx.commit().await?;
        row.try_into()
    }

    pub async fn shared_artwork(&self, id: &str) -> Result<Option<SharedArtwork>> {
        validate_hash(id)?;
        artworks::Entity::find_by_id(id.to_owned())
            .one(&self.db.orm())
            .await?
            .map(SharedArtwork::try_from)
            .transpose()
    }

    /// 按顺序号（`1` / `#1`）、8 位短前缀或完整 64 位摘要解析启用中的共享图片编号；出现歧义时拒绝猜测。
    pub async fn resolve_shared_artwork_id(
        &self,
        kind: ArtworkKind,
        character_id: i64,
        query: &str,
    ) -> Result<Option<String>> {
        validate_character(character_id)?;
        let normalized = query.trim().trim_start_matches('#').to_ascii_lowercase();
        ensure!(!normalized.is_empty(), "请提供要删除的图片序号或短编号");

        // 支持直接输入画廊卡片上的顺序号（1, 2, 3...），与列表排序完全一致。
        if normalized.len() < 8 && normalized.bytes().all(|b| b.is_ascii_digit()) {
            let index: u64 = normalized
                .parse()
                .map_err(|_| anyhow!("图片序号超出有效范围"))?;
            ensure!(index >= 1, "图片序号从 1 开始");
            return Ok(self
                .shared_artwork_at(kind, character_id, index - 1)
                .await?
                .map(|art| art.id));
        }

        ensure!(
            matches!(normalized.len(), 8 | 64)
                && normalized
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "图片编号请填写列表上的序号（如 1）或 8 位短编号"
        );
        let records = Self::active_artworks(kind, character_id)
            .select_only()
            .column(artworks::Column::Id);
        if normalized.len() == 64 {
            return Ok(records
                .filter(artworks::Column::Id.eq(&normalized))
                .into_tuple::<String>()
                .one(&self.db.orm())
                .await?);
        }
        let mut found = std::collections::BTreeSet::new();
        let mut after = String::new();
        loop {
            let rows = Self::active_artworks(kind, character_id)
                .filter(artworks::Column::Id.gt(&after))
                .order_by_asc(artworks::Column::Id)
                .limit(200)
                .all(&self.db.orm())
                .await?;
            if rows.is_empty() {
                break;
            }
            for row in rows {
                after = row.id.clone();
                if row.id.starts_with(&normalized)
                    || artwork_aliases(&row.aliases_json)?
                        .iter()
                        .any(|alias| alias == &normalized)
                {
                    found.insert(row.id);
                }
            }
            ensure!(
                found.len() <= 1,
                "图片编号存在歧义，请使用完整 64 位图片编号"
            );
        }
        Ok(found.into_iter().next())
    }

    /// 按偏移分页读取某角色启用中的共享图（与 `#1`, `#2` 顺序编号严格对齐）。
    pub async fn shared_artworks_offset_page(
        &self,
        kind: ArtworkKind,
        character_id: i64,
        offset: u64,
        limit: u64,
    ) -> Result<Vec<SharedArtwork>> {
        validate_character(character_id)?;
        ensure!(offset <= i64::MAX as u64, "翻页偏移超出限制");
        Self::active_artworks(kind, character_id)
            .order_by_asc(artworks::Column::Id)
            .offset(offset)
            .limit(limit.clamp(1, 200))
            .all(&self.db.orm())
            .await?
            .into_iter()
            .map(TryInto::try_into)
            .collect()
    }

    pub async fn shared_artworks_page(
        &self,
        kind: ArtworkKind,
        character_id: i64,
        after: Option<&str>,
        limit: u64,
    ) -> Result<Vec<SharedArtwork>> {
        validate_character(character_id)?;
        let mut query = Self::active_artworks(kind, character_id);
        if let Some(after) = after {
            validate_hash(after)?;
            query = query.filter(artworks::Column::Id.gt(after));
        }
        query
            .order_by_asc(artworks::Column::Id)
            .limit(limit.clamp(1, 200))
            .all(&self.db.orm())
            .await?
            .into_iter()
            .map(SharedArtwork::try_from)
            .collect()
    }

    pub async fn shared_artwork_count(&self, kind: ArtworkKind, character_id: i64) -> Result<u64> {
        validate_character(character_id)?;
        Ok(Self::active_artworks(kind, character_id)
            .count(&self.db.orm())
            .await?)
    }

    pub async fn shared_artwork_at(
        &self,
        kind: ArtworkKind,
        character_id: i64,
        offset: u64,
    ) -> Result<Option<SharedArtwork>> {
        validate_character(character_id)?;
        ensure!(offset <= i64::MAX as u64, "图片序号超出限制");
        Self::active_artworks(kind, character_id)
            .order_by_asc(artworks::Column::Id)
            .offset(offset)
            .limit(1)
            .one(&self.db.orm())
            .await?
            .map(SharedArtwork::try_from)
            .transpose()
    }

    /// 统计某一类型全部角色下处于启用状态的共享图片总数。
    pub async fn shared_artwork_global_count(&self, kind: ArtworkKind) -> Result<u64> {
        Ok(artworks::Entity::find()
            .filter(artworks::Column::Kind.eq(kind.as_str()))
            .filter(artworks::Column::Enabled.eq(true))
            .count(&self.db.orm())
            .await?)
    }

    /// 按偏移量读取某一类型全部角色共享图库中的单张启用图片。
    pub async fn shared_artwork_global_at(
        &self,
        kind: ArtworkKind,
        offset: u64,
    ) -> Result<Option<SharedArtwork>> {
        ensure!(offset <= i64::MAX as u64, "图片序号超出限制");
        artworks::Entity::find()
            .filter(artworks::Column::Kind.eq(kind.as_str()))
            .filter(artworks::Column::Enabled.eq(true))
            .order_by_asc(artworks::Column::Id)
            .offset(offset)
            .limit(1)
            .one(&self.db.orm())
            .await?
            .map(SharedArtwork::try_from)
            .transpose()
    }

    pub async fn disable_shared_artwork(&self, id: &str, now: DateTime<Utc>) -> Result<bool> {
        let Some(known) = self.shared_artwork(id).await? else {
            return Ok(false);
        };
        let tx = self.db.begin().await?;
        let scope = Self::lock_artwork_scope(&tx, known.kind, known.character_id).await?;
        let Some(row) = artworks::Entity::find_by_id(id.to_owned())
            .one(&tx.orm())
            .await?
        else {
            return Ok(false);
        };
        if !row.enabled {
            return Ok(false);
        }
        let revision = next_revision(row.revision)?;
        let mut update: artworks::ActiveModel = row.into();
        update.enabled = Set(false);
        update.revision = Set(revision);
        update.updated_at = Set(crate::database::storage_scalars::store_time(now));
        update.update(&tx.orm()).await?;
        Self::advance_artwork_scope(&tx, &scope).await?;
        tx.commit().await?;
        Ok(true)
    }

    pub async fn disable_shared_artworks(
        &self,
        kind: ArtworkKind,
        character_id: i64,
        now: DateTime<Utc>,
    ) -> Result<u64> {
        validate_character(character_id)?;
        let tx = self.db.begin().await?;
        let scope = Self::lock_artwork_scope(&tx, kind, character_id).await?;
        ensure!(
            Self::active_artworks(kind, character_id)
                .filter(artworks::Column::Revision.eq(i64::MAX))
                .one(&tx.orm())
                .await?
                .is_none(),
            "图片版本已达上限"
        );
        let changed = artworks::Entity::update_many()
            .col_expr(artworks::Column::Enabled, Expr::value(false))
            .col_expr(
                artworks::Column::Revision,
                Expr::col(artworks::Column::Revision).add(1),
            )
            .col_expr(
                artworks::Column::UpdatedAt,
                Expr::value(crate::database::storage_scalars::store_time(now)),
            )
            .filter(artworks::Column::Kind.eq(kind.as_str()))
            .filter(artworks::Column::CharacterId.eq(character_id))
            .filter(artworks::Column::Enabled.eq(true))
            .exec(&tx.orm())
            .await?
            .rows_affected;
        if changed > 0 {
            Self::advance_artwork_scope(&tx, &scope).await?;
        }
        tx.commit().await?;
        Ok(changed)
    }

    pub async fn replace_shared_artwork_blob(
        &self,
        expected: &SharedArtwork,
        new_blob: &ArtworkBlob,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        validate_hash(&expected.id)?;
        validate_character(expected.character_id)?;
        new_blob.validate()?;
        if !expected.enabled {
            return Ok(false);
        }
        let revision = next_revision(expected.revision)?;
        let tx = self.db.begin().await?;
        let scope = Self::lock_artwork_scope(&tx, expected.kind, expected.character_id).await?;
        let changed = artworks::Entity::update_many()
            .col_expr(
                artworks::Column::BlobSha256,
                Expr::value(new_blob.sha256.clone()),
            )
            .col_expr(artworks::Column::Bytes, Expr::value(new_blob.bytes))
            .col_expr(artworks::Column::Width, Expr::value(new_blob.width))
            .col_expr(artworks::Column::Height, Expr::value(new_blob.height))
            .col_expr(
                artworks::Column::MediaType,
                Expr::value(new_blob.media_type.clone()),
            )
            .col_expr(artworks::Column::Revision, Expr::value(revision))
            .col_expr(
                artworks::Column::UpdatedAt,
                Expr::value(crate::database::storage_scalars::store_time(now)),
            )
            .filter(artworks::Column::Id.eq(&expected.id))
            .filter(artworks::Column::Kind.eq(expected.kind.as_str()))
            .filter(artworks::Column::CharacterId.eq(expected.character_id))
            .filter(artworks::Column::Revision.eq(expected.revision))
            .filter(artworks::Column::Enabled.eq(true))
            .exec(&tx.orm())
            .await?
            .rows_affected;
        if changed == 0 {
            return Ok(false);
        }
        Self::advance_artwork_scope(&tx, &scope).await?;
        tx.commit().await?;
        Ok(true)
    }

    fn active_artworks(kind: ArtworkKind, character_id: i64) -> sea_orm::Select<artworks::Entity> {
        artworks::Entity::find()
            .filter(artworks::Column::Kind.eq(kind.as_str()))
            .filter(artworks::Column::CharacterId.eq(character_id))
            .filter(artworks::Column::Enabled.eq(true))
    }

    pub(super) async fn lock_artwork_scope(
        tx: &Transaction,
        kind: ArtworkKind,
        character_id: i64,
    ) -> Result<ArtworkScope> {
        let collection = artwork_scopes()?;
        let key = format!("{}:{character_id}", kind.as_str());
        tx.state_create(
            &collection,
            &key,
            1,
            serde_json::json!({"revision":"0"}),
            None,
        )
        .await?;
        let row = tx
            .state_record(&collection, &key)
            .await?
            .ok_or_else(|| anyhow!("图片库作用域不存在"))?;
        ensure!(row.value_version == 1, "图片库状态版本不受支持");
        let value: ArtworkScopeValue = serde_json::from_value(row.value.clone())?;
        let locked = tx
            .state_compare_exchange(&collection, &key, &row.stamp(), 1, row.value, None)
            .await?
            .ok_or_else(|| anyhow!("图片库状态已改变，请重试"))?;
        Ok(ArtworkScope {
            key,
            revision: value.revision,
            stamp: locked.stamp(),
        })
    }
    async fn advance_artwork_scope(tx: &Transaction, scope: &ArtworkScope) -> Result<()> {
        let value = ArtworkScopeValue {
            revision: next_revision(scope.revision)?,
        };
        ensure!(
            tx.state_compare_exchange(
                &artwork_scopes()?,
                &scope.key,
                &scope.stamp,
                1,
                serde_json::to_value(value)?,
                None
            )
            .await?
            .is_some(),
            "图片库状态已改变，请重试"
        );
        Ok(())
    }
}
fn artwork_scopes() -> Result<PluginStateCollection> {
    Ok(PluginStateCollection::new(
        "wuwann",
        "artwork_scopes",
        PluginStateScope::global(),
    )?)
}
#[derive(Serialize, Deserialize)]
struct ArtworkScopeValue {
    #[serde(with = "nuono_plugin::domain::scalar::i64_string")]
    revision: i64,
}
pub(super) struct ArtworkScope {
    key: String,
    pub revision: i64,
    stamp: PluginStateStamp,
}
fn artwork_aliases(value: &serde_json::Value) -> Result<std::collections::BTreeSet<String>> {
    let aliases: std::collections::BTreeSet<String> = serde_json::from_value(value.clone())?;
    ensure!(
        aliases.len() <= 128
            && aliases.iter().all(|a| a.len() == 8
                && a.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))),
        "图片历史别名格式或数量无效"
    );
    Ok(aliases)
}
