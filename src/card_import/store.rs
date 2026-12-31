//! 国际服配装卡导入存储：基于宿主账号级 KV 保存草稿与确认快照，草稿可编辑，确认后不可变。
//! 不写入角色绑定、登录凭据、正式面板缓存或榜单表。

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, SubsecRound, Utc};
use nuono_plugin::{Database, db::PluginStateCollection};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use super::model::CardDraft;
use crate::{
    catalog::Catalog,
    database::{WwRepository, action_state::account_collection},
    identity::ResolvedOwner,
};

pub(crate) const CARD_IMPORT_COLLECTION: &str = "card_imports";
pub(crate) const CARD_IMPORT_BOOK_KEY: &str = "book";
const MAX_CARD_BYTES: usize = 256 * 1024;
const MAX_ENTRIES_PER_USER: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportOrigin {
    pub source: String,
    pub image_sha256: String,
    pub ocr_provider: String,
}

impl ImportOrigin {
    pub fn validate(&self) -> Result<()> {
        token(&self.source, "导入来源")?;
        token(&self.ocr_provider, "OCR 服务")?;
        ensure!(
            self.image_sha256.len() == 64
                && self
                    .image_sha256
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "原图摘要无效"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportScope {
    pub region: String,
    pub server: String,
    pub uid: String,
    pub character_id: u32,
    pub source: String,
}

impl ImportScope {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.region == "global",
            "截图导入本批仅支持独立的 global 数据区"
        );
        ensure!(
            matches!(
                self.server.as_str(),
                "america" | "europe" | "asia" | "hmt" | "sea"
            ),
            "请明确指定服务器：america / europe / asia / hmt / sea"
        );
        ensure!(
            (6..=20).contains(&self.uid.len()) && self.uid.bytes().all(|c| c.is_ascii_digit()),
            "导入 UID 无效"
        );
        ensure!(self.character_id > 0, "请先确认角色");
        token(&self.source, "导入来源")
    }
}

fn token(value: &str, label: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.len() <= 64
            && value
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-')),
        "{label} 无效"
    );
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredDraft {
    pub id: String,
    pub revision: i64,
    pub card: CardDraft,
    pub origin: ImportOrigin,
    pub confirmed_snapshot_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImportedSnapshot {
    pub id: String,
    pub draft_id: String,
    pub draft_revision: i64,
    pub scope: ImportScope,
    pub card: CardDraft,
    pub origin: ImportOrigin,
    pub saved_at: DateTime<Utc>,
}

/// 保存在宿主账号 KV 中的单条配装卡记录。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StoredCardEntry {
    pub id: String,
    pub revision: i64,
    pub confirmed: bool,
    pub card: CardDraft,
    pub origin: ImportOrigin,
    pub scope: Option<ImportScope>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CardBook {
    pub entries: Vec<StoredCardEntry>,
}

impl CardBook {
    /// 账号合并时合并双方的配装卡记录，按 ID 去重并裁剪超限旧草稿。
    pub(crate) fn merge_from(&mut self, other: Self) {
        let mut by_id: HashMap<String, StoredCardEntry> =
            self.entries.drain(..).map(|e| (e.id.clone(), e)).collect();
        for entry in other.entries {
            by_id
                .entry(entry.id.clone())
                .and_modify(|existing| {
                    if (entry.confirmed, entry.updated_at_ms, entry.revision)
                        > (
                            existing.confirmed,
                            existing.updated_at_ms,
                            existing.revision,
                        )
                    {
                        *existing = entry.clone();
                    }
                })
                .or_insert(entry);
        }
        self.entries = by_id.into_values().collect();
        self.prune();
    }

    fn prune(&mut self) {
        if self.entries.len() <= MAX_ENTRIES_PER_USER {
            return;
        }
        // 优先保留已确认快照，按更新时间淘汰最老的未确认草稿。
        self.entries.sort_by(|a, b| {
            b.confirmed
                .cmp(&a.confirmed)
                .then(b.updated_at_ms.cmp(&a.updated_at_ms))
                .then(b.id.cmp(&a.id))
        });
        self.entries.truncate(MAX_ENTRIES_PER_USER);
    }
}

#[derive(Clone)]
pub struct CardImportStore {
    db: Database,
}

impl CardImportStore {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    fn collection(owner: &ResolvedOwner) -> Result<PluginStateCollection> {
        account_collection(CARD_IMPORT_COLLECTION, owner.storage_key())
    }

    async fn load_book(&self, owner: &ResolvedOwner) -> Result<CardBook> {
        WwRepository::ensure_owner_on(&self.db, owner).await?;
        let Some(record) = self
            .db
            .state_record(&Self::collection(owner)?, CARD_IMPORT_BOOK_KEY)
            .await?
        else {
            return Ok(CardBook::default());
        };
        Ok(serde_json::from_value(record.value)?)
    }

    async fn mutate_book<R>(
        &self,
        owner: &ResolvedOwner,
        f: impl FnOnce(&mut CardBook) -> Result<R>,
    ) -> Result<R> {
        let tx = self.db.begin().await?;
        WwRepository::lock_owner_on(&tx, owner).await?;
        let collection = Self::collection(owner)?;
        let existing = tx.state_record(&collection, CARD_IMPORT_BOOK_KEY).await?;
        let mut book: CardBook = match &existing {
            Some(record) => serde_json::from_value(record.value.clone())?,
            None => CardBook::default(),
        };
        let result = f(&mut book)?;
        book.prune();
        let value = serde_json::to_value(&book)?;
        match existing {
            Some(record) => {
                let updated = tx
                    .state_compare_exchange(
                        &collection,
                        CARD_IMPORT_BOOK_KEY,
                        &record.stamp(),
                        1,
                        value,
                        None,
                    )
                    .await?;
                ensure!(updated.is_some(), "配装卡记录已并发变化，请重试");
            }
            None => {
                let created = tx
                    .state_create(&collection, CARD_IMPORT_BOOK_KEY, 1, value, None)
                    .await?;
                ensure!(created.is_some(), "配装卡记录已并发创建，请重试");
            }
        }
        tx.commit().await?;
        Ok(result)
    }

    pub async fn create_draft(
        &self,
        owner: &ResolvedOwner,
        card: CardDraft,
        origin: ImportOrigin,
    ) -> Result<StoredDraft> {
        checked_card(&card)?;
        origin.validate()?;
        let now = Utc::now().trunc_subsecs(3);
        let id = uuid::Uuid::new_v4().to_string();
        let entry = StoredCardEntry {
            id: id.clone(),
            revision: 1,
            confirmed: false,
            card: card.clone(),
            origin: origin.clone(),
            scope: None,
            created_at_ms: now.timestamp_millis(),
            updated_at_ms: now.timestamp_millis(),
        };
        self.mutate_book(owner, |book| {
            book.entries.push(entry);
            Ok(())
        })
        .await?;
        Ok(StoredDraft {
            id,
            revision: 1,
            card,
            origin,
            confirmed_snapshot_id: None,
            created_at: now,
            updated_at: now,
        })
    }

    pub async fn draft(&self, owner: &ResolvedOwner, id: &str) -> Result<Option<StoredDraft>> {
        let book = self.load_book(owner).await?;
        book.entries
            .into_iter()
            .find(|e| e.id == id)
            .map(decode_draft)
            .transpose()
    }

    pub async fn recent_drafts(
        &self,
        owner: &ResolvedOwner,
        limit: u64,
    ) -> Result<Vec<StoredDraft>> {
        let mut entries = self.load_book(owner).await?.entries;
        entries.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms).then(b.id.cmp(&a.id)));
        entries
            .into_iter()
            .take(limit.clamp(1, 50) as usize)
            .map(decode_draft)
            .collect()
    }

    pub async fn patch_draft(
        &self,
        owner: &ResolvedOwner,
        id: &str,
        expected_revision: i64,
        candidate: CardDraft,
    ) -> Result<StoredDraft> {
        checked_card(&candidate)?;
        ensure!(expected_revision > 0, "草稿版本无效");
        let revision = expected_revision.checked_add(1).context("草稿版本溢出")?;
        let now = Utc::now().trunc_subsecs(3);
        self.mutate_book(owner, |book| {
            let entry = book
                .entries
                .iter_mut()
                .find(|e| e.id == id)
                .context("草稿不存在")?;
            ensure!(
                !entry.confirmed && entry.revision == expected_revision,
                "草稿不存在、已保存或版本已变化，请重新核对"
            );
            entry.card = candidate;
            entry.revision = revision;
            entry.updated_at_ms = now.timestamp_millis();
            decode_draft(entry.clone())
        })
        .await
    }

    pub async fn confirm_draft(
        &self,
        owner: &ResolvedOwner,
        id: &str,
        expected_revision: i64,
        scope: ImportScope,
    ) -> Result<ImportedSnapshot> {
        scope.validate()?;
        ensure!(expected_revision > 0, "草稿版本无效");
        let now = Utc::now().trunc_subsecs(3);
        self.mutate_book(owner, |book| {
            let entry = book
                .entries
                .iter_mut()
                .find(|e| e.id == id)
                .context("草稿不存在或不属于当前用户")?;
            ensure!(
                entry.revision == expected_revision,
                "草稿版本已变化，请重新核对"
            );
            ensure!(entry.origin.source == scope.source, "不能改变截图来源");
            ensure!(
                entry.card.uid.value.as_deref() == Some(scope.uid.as_str()),
                "请先核对并修正草稿 UID"
            );
            ensure!(
                entry.card.character_id.value == Some(scope.character_id),
                "请先核对并修正草稿角色"
            );
            if entry.confirmed {
                let snapshot = decode_snapshot(entry.clone())?;
                ensure!(
                    snapshot.scope == scope,
                    "该草稿已经保存到其他范围，不能复用确认"
                );
                return Ok(snapshot);
            }
            checked_card(&entry.card)?;
            entry.confirmed = true;
            entry.scope = Some(scope);
            entry.updated_at_ms = now.timestamp_millis();
            decode_snapshot(entry.clone())
        })
        .await
    }

    pub async fn snapshot(
        &self,
        owner: &ResolvedOwner,
        id: &str,
    ) -> Result<Option<ImportedSnapshot>> {
        let book = self.load_book(owner).await?;
        book.entries
            .into_iter()
            .find(|e| e.id == id && e.confirmed)
            .map(decode_snapshot)
            .transpose()
    }

    pub async fn latest(
        &self,
        owner: &ResolvedOwner,
        scope: &ImportScope,
    ) -> Result<Option<ImportedSnapshot>> {
        scope.validate()?;
        let mut matched: Vec<StoredCardEntry> = self
            .load_book(owner)
            .await?
            .entries
            .into_iter()
            .filter(|e| e.confirmed && e.scope.as_ref() == Some(scope))
            .collect();
        matched.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms).then(b.id.cmp(&a.id)));
        matched.into_iter().next().map(decode_snapshot).transpose()
    }

    /// 每个完整身份范围仅保留最新一条快照，避免高频更新的账号掩盖其他服/UID。
    pub async fn latest_scopes(
        &self,
        owner: &ResolvedOwner,
        character_id: Option<u32>,
        server: Option<&str>,
        uid: Option<&str>,
        limit: u64,
    ) -> Result<Vec<ImportedSnapshot>> {
        let mut all = self
            .snapshots(
                owner,
                character_id,
                server,
                uid,
                MAX_ENTRIES_PER_USER as u64,
            )
            .await?;
        let mut seen = HashMap::<ImportScope, ImportedSnapshot>::new();
        for snap in all.drain(..) {
            seen.entry(snap.scope.clone())
                .and_modify(|existing| {
                    if (snap.saved_at, &snap.id) > (existing.saved_at, &existing.id) {
                        *existing = snap.clone();
                    }
                })
                .or_insert(snap);
        }
        let mut result: Vec<_> = seen.into_values().collect();
        result.sort_by(|a, b| b.saved_at.cmp(&a.saved_at).then(b.id.cmp(&a.id)));
        result.truncate(limit.clamp(1, 100) as usize);
        Ok(result)
    }

    pub async fn snapshots(
        &self,
        owner: &ResolvedOwner,
        character_id: Option<u32>,
        server: Option<&str>,
        uid: Option<&str>,
        limit: u64,
    ) -> Result<Vec<ImportedSnapshot>> {
        let mut entries: Vec<StoredCardEntry> = self
            .load_book(owner)
            .await?
            .entries
            .into_iter()
            .filter(|e| {
                if !e.confirmed {
                    return false;
                }
                let Some(scope) = &e.scope else {
                    return false;
                };
                if character_id.is_some_and(|id| scope.character_id != id) {
                    return false;
                }
                if server.is_some_and(|s| scope.server != s) {
                    return false;
                }
                if uid.is_some_and(|u| scope.uid != u) {
                    return false;
                }
                true
            })
            .collect();
        entries.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms).then(b.id.cmp(&a.id)));
        entries
            .into_iter()
            .take(limit.clamp(1, 100) as usize)
            .map(decode_snapshot)
            .collect()
    }
}

fn checked_card(card: &CardDraft) -> Result<serde_json::Value> {
    let catalog = Catalog::bundled()?;
    card.validate(&catalog)?;
    let payload = serde_json::to_value(card)?;
    ensure!(
        serde_json::to_vec(&payload)?.len() <= MAX_CARD_BYTES,
        "配装草稿过大"
    );
    Ok(payload)
}

fn millis(value: i64) -> Result<DateTime<Utc>> {
    DateTime::from_timestamp_millis(value).context("卡片导入时间无效")
}

fn decode_draft(entry: StoredCardEntry) -> Result<StoredDraft> {
    checked_card(&entry.card)?;
    entry.origin.validate()?;
    Ok(StoredDraft {
        confirmed_snapshot_id: entry.confirmed.then(|| entry.id.clone()),
        id: entry.id,
        revision: entry.revision,
        card: entry.card,
        origin: entry.origin,
        created_at: millis(entry.created_at_ms)?,
        updated_at: millis(entry.updated_at_ms)?,
    })
}

fn decode_snapshot(entry: StoredCardEntry) -> Result<ImportedSnapshot> {
    ensure!(entry.confirmed, "卡片尚未确认");
    checked_card(&entry.card)?;
    entry.origin.validate()?;
    let scope = entry.scope.context("保存范围缺失")?;
    scope.validate()?;
    ensure!(entry.origin.source == scope.source, "保存来源不一致");
    Ok(ImportedSnapshot {
        draft_id: entry.id.clone(),
        id: entry.id,
        draft_revision: entry.revision,
        scope,
        card: entry.card,
        origin: entry.origin,
        saved_at: millis(entry.updated_at_ms)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card_import::model::Field;

    #[tokio::test]
    async fn confirmation_keeps_one_entry_and_rejects_stale_or_later_edits() {
        let (host, _, owner) = crate::database::compact_catalog::test_fixture("card-imports").await;
        let store = CardImportStore::new(Database::new(host));
        let card = CardDraft {
            uid: Field::confirmed("100000001".to_owned()),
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
        assert!(store.snapshot(&owner, &draft.id).await.unwrap().is_none());
        assert!(
            store
                .snapshots(&owner, None, None, None, 10)
                .await
                .unwrap()
                .is_empty()
        );
        let revised = store
            .patch_draft(&owner, &draft.id, 1, card.clone())
            .await
            .unwrap();
        assert_eq!(revised.revision, 2);
        assert!(
            store
                .patch_draft(&owner, &draft.id, 1, card.clone())
                .await
                .is_err()
        );
        let scope = ImportScope {
            region: "global".into(),
            server: "asia".into(),
            uid: "100000001".into(),
            character_id: 1206,
            source: "official_discord_card".into(),
        };
        assert!(
            store
                .confirm_draft(&owner, &draft.id, 1, scope.clone())
                .await
                .is_err()
        );
        let saved = store
            .confirm_draft(&owner, &draft.id, 2, scope.clone())
            .await
            .unwrap();
        let replay = store
            .confirm_draft(&owner, &draft.id, 2, scope.clone())
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(&saved).unwrap(),
            serde_json::to_value(replay).unwrap()
        );
        assert_eq!(saved.id, draft.id);
        assert_eq!(saved.draft_revision, 2);
        assert_eq!(saved.card, card);
        assert!(store.patch_draft(&owner, &draft.id, 2, card).await.is_err());
        let mut different_scope = scope.clone();
        different_scope.server = "europe".into();
        assert!(
            store
                .confirm_draft(&owner, &draft.id, 2, different_scope)
                .await
                .is_err()
        );
        assert_eq!(
            store
                .draft(&owner, &draft.id)
                .await
                .unwrap()
                .unwrap()
                .confirmed_snapshot_id,
            Some(saved.id.clone())
        );
        assert_eq!(
            store.latest(&owner, &scope).await.unwrap().unwrap().id,
            saved.id
        );
        assert_eq!(
            store
                .latest_scopes(&owner, None, None, None, 10)
                .await
                .unwrap()
                .len(),
            1
        );
    }
}
