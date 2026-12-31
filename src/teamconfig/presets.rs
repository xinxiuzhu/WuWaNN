//! 账号级常用配队预设存储：基于宿主账号级 KV 管理每名玩家的常用 2–3 人配队，
//! 支持原子增删改查以及账号合并时按更新时间去重合并。

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use chrono::Utc;
use nuono_plugin::{Database, db::PluginStateCollection};
use serde::{Deserialize, Serialize};

use crate::{
    database::{WwRepository, action_state::account_collection},
    identity::ResolvedOwner,
    utils::error_reply::user_ensure,
};

pub(crate) const SAVED_TEAMS_COLLECTION: &str = "saved_teams";
pub(crate) const SAVED_TEAMS_BOOK_KEY: &str = "book";
pub const MAX_SAVED_TEAMS: usize = 16;
pub const MAX_TEAM_NAME_CHARS: usize = 24;

/// 单套已保存的配队预设。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedTeam {
    pub name: String,
    pub member_ids: Vec<u32>,
    pub updated_at_ms: i64,
}

/// 账号下保存的全部配队预设集合。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedTeamBook {
    pub schema_version: u32,
    pub teams: BTreeMap<String, SavedTeam>,
}

impl Default for SavedTeamBook {
    fn default() -> Self {
        Self {
            schema_version: 1,
            teams: BTreeMap::new(),
        }
    }
}

impl SavedTeamBook {
    /// 合并另一份配队预设簿（用于账号合并）：同名配队保留较新修改，总数超出上限时淘汰最旧条目。
    pub fn merge_from(&mut self, other: Self) {
        if self.schema_version == 0 {
            self.schema_version = 1;
        }
        for (name, incoming) in other.teams {
            match self.teams.get(&name) {
                Some(current) if current.updated_at_ms >= incoming.updated_at_ms => {}
                _ => {
                    self.teams.insert(name, incoming);
                }
            }
        }
        self.prune();
    }

    fn prune(&mut self) {
        if self.teams.len() <= MAX_SAVED_TEAMS {
            return;
        }
        let mut by_age: Vec<(String, i64)> = self
            .teams
            .iter()
            .map(|(name, team)| (name.clone(), team.updated_at_ms))
            .collect();
        by_age.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let keep: BTreeSet<String> = by_age
            .into_iter()
            .take(MAX_SAVED_TEAMS)
            .map(|(name, _)| name)
            .collect();
        self.teams.retain(|name, _| keep.contains(name));
    }
}

/// 规范化并校验配队名称。
pub fn normalize_team_name(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    user_ensure!(!trimmed.is_empty(), "请输入配队名称");
    user_ensure!(
        trimmed.chars().count() <= MAX_TEAM_NAME_CHARS && trimmed.len() <= 96,
        "配队名称最多 {MAX_TEAM_NAME_CHARS} 个字符"
    );
    user_ensure!(
        !trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '\\' | '[' | ']')),
        "配队名称不能包含空格、斜杠、中括号或控制字符"
    );
    let lower = trimmed.to_ascii_lowercase();
    user_ensure!(
        !matches!(lower.as_str(), "vs" | "对比" | "默认" | "单人" | "solo"),
        "该名称为系统保留词，请换一个配队名称"
    );
    Ok(trimmed.to_owned())
}

/// 校验配队成员 ID（必须为 2–3 名不重复角色）。
pub fn validate_member_ids(member_ids: &[u32]) -> Result<()> {
    user_ensure!(
        (2..=3).contains(&member_ids.len()),
        "一套配队需要 2 到 3 名角色"
    );
    let mut seen = BTreeSet::new();
    for &id in member_ids {
        user_ensure!(id > 0, "角色 ID 无效");
        user_ensure!(seen.insert(id), "同一配队不能包含重复角色");
    }
    Ok(())
}

/// 账号配队预设持久化存储。
#[derive(Clone)]
pub struct SavedTeamStore {
    db: Database,
}

impl SavedTeamStore {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    fn collection(owner: &ResolvedOwner) -> Result<PluginStateCollection> {
        account_collection(SAVED_TEAMS_COLLECTION, owner.storage_key())
    }

    /// 读取当前账号保存的全部配队预设。
    pub async fn load(&self, owner: &ResolvedOwner) -> Result<SavedTeamBook> {
        WwRepository::ensure_owner_on(&self.db, owner).await?;
        let Some(record) = self
            .db
            .state_record(&Self::collection(owner)?, SAVED_TEAMS_BOOK_KEY)
            .await?
        else {
            return Ok(SavedTeamBook::default());
        };
        Ok(serde_json::from_value(record.value)?)
    }

    /// 按名称查找单个配队预设。
    pub async fn find(&self, owner: &ResolvedOwner, name: &str) -> Result<Option<SavedTeam>> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let book = self.load(owner).await?;
        Ok(book.teams.get(trimmed).cloned())
    }

    /// 新增或更新配队预设，返回 `(保存后的配队, 是否覆盖已有配队)`。
    pub async fn upsert(
        &self,
        owner: &ResolvedOwner,
        raw_name: &str,
        member_ids: Vec<u32>,
    ) -> Result<(SavedTeam, bool)> {
        let name = normalize_team_name(raw_name)?;
        validate_member_ids(&member_ids)?;
        self.mutate(owner, |book| {
            let existed = book.teams.contains_key(&name);
            user_ensure!(
                existed || book.teams.len() < MAX_SAVED_TEAMS,
                "最多保存 {MAX_SAVED_TEAMS} 套常用配队，请先使用 ww删除配队 清理旧配队"
            );
            let team = SavedTeam {
                name: name.clone(),
                member_ids,
                updated_at_ms: Utc::now().timestamp_millis(),
            };
            book.teams.insert(name, team.clone());
            Ok((team, existed))
        })
        .await
    }

    /// 删除指定名称的配队预设，若存在则返回被删除的配队。
    pub async fn remove(&self, owner: &ResolvedOwner, raw_name: &str) -> Result<Option<SavedTeam>> {
        let trimmed = raw_name.trim();
        user_ensure!(!trimmed.is_empty(), "请指定要删除的配队名称");
        self.mutate(owner, |book| Ok(book.teams.remove(trimmed)))
            .await
    }

    async fn mutate<R>(
        &self,
        owner: &ResolvedOwner,
        f: impl FnOnce(&mut SavedTeamBook) -> Result<R>,
    ) -> Result<R> {
        let tx = self.db.begin().await?;
        WwRepository::lock_owner_on(&tx, owner).await?;
        let collection = Self::collection(owner)?;
        let existing = tx.state_record(&collection, SAVED_TEAMS_BOOK_KEY).await?;
        let mut book: SavedTeamBook = match &existing {
            Some(record) => serde_json::from_value(record.value.clone())?,
            None => SavedTeamBook::default(),
        };
        let outcome = f(&mut book)?;
        let value = serde_json::to_value(&book)?;
        match existing {
            Some(record) => {
                let updated = tx
                    .state_compare_exchange(
                        &collection,
                        SAVED_TEAMS_BOOK_KEY,
                        &record.stamp(),
                        1,
                        value,
                        None,
                    )
                    .await?;
                ensure!(updated.is_some(), "配队预设已并发变化，请重试");
            }
            None => {
                let created = tx
                    .state_create(&collection, SAVED_TEAMS_BOOK_KEY, 1, value, None)
                    .await?;
                ensure!(created.is_some(), "配队预设已并发创建，请重试");
            }
        }
        tx.commit().await?;
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_team_validation_rejects_invalid_names_and_duplicates() {
        assert!(normalize_team_name("今折守").is_ok());
        assert!(normalize_team_name("").is_err());
        assert!(normalize_team_name("vs").is_err());
        assert!(normalize_team_name("带 空格").is_err());
        assert!(validate_member_ids(&[1304, 1105, 1505]).is_ok());
        assert!(validate_member_ids(&[1304]).is_err());
        assert!(validate_member_ids(&[1304, 1105, 1505, 1102]).is_err());
        assert!(validate_member_ids(&[1304, 1304]).is_err());
    }

    #[test]
    fn saved_team_book_merge_keeps_newer_and_prunes_to_limit() {
        let mut target = SavedTeamBook::default();
        target.teams.insert(
            "今折守".into(),
            SavedTeam {
                name: "今折守".into(),
                member_ids: vec![1304, 1105, 1505],
                updated_at_ms: 100,
            },
        );
        let mut source = SavedTeamBook::default();
        source.teams.insert(
            "今折守".into(),
            SavedTeam {
                name: "今折守".into(),
                member_ids: vec![1304, 1105, 1503],
                updated_at_ms: 200,
            },
        );
        for i in 0..MAX_SAVED_TEAMS {
            source.teams.insert(
                format!("队{i}"),
                SavedTeam {
                    name: format!("队{i}"),
                    member_ids: vec![1304, 1505],
                    updated_at_ms: 10 + i as i64,
                },
            );
        }
        target.merge_from(source);
        assert_eq!(target.teams.len(), MAX_SAVED_TEAMS);
        assert_eq!(target.teams["今折守"].member_ids, vec![1304, 1105, 1503]);
        assert!(!target.teams.contains_key("队0"));
    }
}
