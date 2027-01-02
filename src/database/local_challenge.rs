//! 本地截图导入挑战记录（海墟 / 深塔 / 矩阵）的账号级 KV 持久化。
//!
//! 用于保存国际服或未登录库街区玩家通过游戏内截图上传的挑战数据：
//! - 跨 SQLite 与 PostgreSQL 通用，无需额外 SQL 迁移；
//! - 账号合并时自动按较新上传时间保留；
//! - 仅用于本地卡片渲染与本地排行，不上传全服总榜。

use anyhow::{Result, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};

use super::{WwRepository, action_state::account_collection};
use crate::{
    identity::ResolvedOwner,
    integrations::kuro::{KuroMatrixRecord, KuroSlashRecord, KuroTowerRecord},
};

/// 账号级本地挑战记录所在的 KV 集合名。
pub(crate) const LOCAL_CHALLENGES_COLLECTION: &str = "local_challenges";

/// 支持本地截图导入的挑战玩法类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalChallengeKind {
    Slash,
    Tower,
    Matrix,
}

impl LocalChallengeKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Slash => "slash",
            Self::Tower => "tower",
            Self::Matrix => "matrix",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Slash => "海墟",
            Self::Tower => "深塔",
            Self::Matrix => "矩阵",
        }
    }
}

/// 本地保存的挑战记录载荷（复用与库街区一致的数据结构，直接驱动现有渲染器）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum LocalChallengePayload {
    Slash(KuroSlashRecord),
    Tower(KuroTowerRecord),
    Matrix(KuroMatrixRecord),
}

/// 单条本地截图导入挑战记录。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalChallengeRecord {
    pub schema_version: u32,
    pub kind: LocalChallengeKind,
    pub uid: String,
    #[serde(default)]
    pub player_name: Option<String>,
    #[serde(default)]
    pub period: Option<String>,
    pub uploaded_at_ms: i64,
    pub payload: LocalChallengePayload,
}

impl LocalChallengeRecord {
    pub fn new(
        kind: LocalChallengeKind,
        uid: impl Into<String>,
        player_name: Option<String>,
        payload: LocalChallengePayload,
    ) -> Self {
        Self {
            schema_version: 1,
            kind,
            uid: uid.into(),
            player_name,
            period: None,
            uploaded_at_ms: Utc::now().timestamp_millis(),
            payload,
        }
    }

    pub fn with_period(mut self, period: Option<String>) -> Self {
        self.period = period;
        self
    }
}

fn storage_key(kind: LocalChallengeKind, uid: &str) -> Result<String> {
    let trimmed = uid.trim();
    ensure!(
        !trimmed.is_empty()
            && trimmed.len() <= 20
            && trimmed.bytes().all(|b| b.is_ascii_digit()),
        "挑战记录特征码必须是 1–20 位纯数字"
    );
    Ok(format!("{}:{trimmed}", kind.as_str()))
}

impl WwRepository {
    /// 读取指定账号与特征码对应的本地截图导入挑战记录。
    pub async fn load_local_challenge(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        kind: LocalChallengeKind,
    ) -> Result<Option<LocalChallengeRecord>> {
        let col = account_collection(LOCAL_CHALLENGES_COLLECTION, owner.storage_key())?;
        let key = storage_key(kind, uid)?;
        let Some(record) = self.db.state_record(&col, &key).await? else {
            return Ok(None);
        };
        let parsed: LocalChallengeRecord = serde_json::from_value(record.value)?;
        Ok(Some(parsed))
    }

    /// 保存或覆盖本地截图导入挑战记录（CAS 事务，确保账号身份一致性）。
    pub async fn save_local_challenge(
        &self,
        owner: &ResolvedOwner,
        record: &LocalChallengeRecord,
    ) -> Result<()> {
        let col = account_collection(LOCAL_CHALLENGES_COLLECTION, owner.storage_key())?;
        let key = storage_key(record.kind, &record.uid)?;
        let value = serde_json::to_value(record)?;
        for _ in 0..5 {
            let tx = self.db.begin().await?;
            tx.require_identity(&owner.access).await?;
            let existing = tx.state_record(&col, &key).await?;
            let saved = match existing {
                Some(prev) => tx
                    .state_compare_exchange(&col, &key, &prev.stamp(), 1, value.clone(), None)
                    .await?
                    .is_some(),
                None => tx
                    .state_create(&col, &key, 1, value.clone(), None)
                    .await?
                    .is_some(),
            };
            if saved {
                tx.commit().await?;
                return Ok(());
            }
        }
        ensure!(false, "本地挑战记录写入繁忙，请稍后重试");
        Ok(())
    }

    /// 删除指定特征码的本地截图导入挑战记录；返回 `true` 表示确实删除了已有记录。
    pub async fn delete_local_challenge(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        kind: LocalChallengeKind,
    ) -> Result<bool> {
        let col = account_collection(LOCAL_CHALLENGES_COLLECTION, owner.storage_key())?;
        let key = storage_key(kind, uid)?;
        for _ in 0..5 {
            let tx = self.db.begin().await?;
            tx.require_identity(&owner.access).await?;
            let Some(prev) = tx.state_record(&col, &key).await? else {
                tx.commit().await?;
                return Ok(false);
            };
            if tx.state_delete_if(&col, &key, &prev.stamp()).await? {
                tx.commit().await?;
                return Ok(true);
            }
        }
        ensure!(false, "本地挑战记录删除繁忙，请稍后重试");
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_challenge_crud_roundtrips_in_account_kv() {
        let host = nuono_storage::test_support::test_db(2).await;
        let db = crate::database::compact_catalog::test_database(host.clone());
        crate::database::register_test_storage(&host).await;
        let repo = WwRepository::new(db);
        let native = crate::identity::NativeOwner::new(
            nuono_plugin::RuntimeBotRoute::new("onebot", "local-challenge-test", "bot"),
            nuono_plugin::domain::IdentityRef::new(
                nuono_plugin::domain::Platform::OneBot,
                nuono_plugin::domain::IdentityKind::User,
                nuono_plugin::domain::IdentityScheme::Native,
                "local-challenge-user-1",
                None::<String>,
            )
            .unwrap(),
        )
        .unwrap();
        let owner = repo.resolve_owner(&native).await.unwrap();

        assert!(
            repo.load_local_challenge(&owner, "801795693", LocalChallengeKind::Slash)
                .await
                .unwrap()
                .is_none()
        );

        let slash = KuroSlashRecord {
            is_unlock: Some(true),
            ..Default::default()
        };
        let entry = LocalChallengeRecord::new(
            LocalChallengeKind::Slash,
            "801795693",
            Some("磨莫宁腿".into()),
            LocalChallengePayload::Slash(slash.clone()),
        );
        repo.save_local_challenge(&owner, &entry).await.unwrap();

        let loaded = repo
            .load_local_challenge(&owner, "801795693", LocalChallengeKind::Slash)
            .await
            .unwrap()
            .expect("should load saved local slash record");
        assert_eq!(loaded.uid, "801795693");
        assert_eq!(loaded.payload, LocalChallengePayload::Slash(slash));
        assert!(
            repo.load_local_challenge(&owner, "801795693", LocalChallengeKind::Tower)
                .await
                .unwrap()
                .is_none()
        );

        assert!(
            repo.delete_local_challenge(&owner, "801795693", LocalChallengeKind::Slash)
                .await
                .unwrap()
        );
        assert!(
            !repo
                .delete_local_challenge(&owner, "801795693", LocalChallengeKind::Slash)
                .await
                .unwrap()
        );
    }
}
