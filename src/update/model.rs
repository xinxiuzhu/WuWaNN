//! 编译期生成的 WuWaNN 仓库最近提交记录模型与解析器。

use std::{
    collections::BTreeSet,
    sync::{Arc, OnceLock},
};

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, FixedOffset};
use serde::Deserialize;

const DATA: &str = include_str!(concat!(env!("OUT_DIR"), "/update_history.json"));

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateEntry {
    pub commit_sha: String,
    pub committed_at: DateTime<FixedOffset>,
    pub subject: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateHistory {
    pub repository: String,
    pub revision: String,
    pub display_limit: usize,
    pub entries: Vec<UpdateEntry>,
}

fn lowercase_sha(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl UpdateHistory {
    pub fn from_json(data: &str) -> Result<Self> {
        ensure!(
            !data.is_empty() && data.len() <= 256 * 1024,
            "更新记录数据大小无效"
        );
        let history: Self = serde_json::from_str(data).context("更新记录格式无效")?;
        ensure!(
            !history.repository.is_empty()
                && (history.revision.is_empty() || lowercase_sha(&history.revision, 40))
                && history.display_limit > 0
                && history.entries.len() <= history.display_limit,
            "更新记录元数据无效"
        );
        let mut seen = BTreeSet::new();
        for entry in &history.entries {
            ensure!(
                lowercase_sha(&entry.commit_sha, 40)
                    && seen.insert(entry.commit_sha.as_str())
                    && !entry.subject.is_empty()
                    && entry.subject.len() <= 4 * 1024
                    && !entry.subject.chars().any(char::is_control),
                "更新记录条目无效"
            );
        }
        Ok(history)
    }
}

/// 缓存编译期内置的更新记录，多次挂载插件时只解析一次。
pub fn bundled() -> Result<Arc<UpdateHistory>> {
    static HISTORY: OnceLock<std::result::Result<Arc<UpdateHistory>, String>> = OnceLock::new();
    HISTORY
        .get_or_init(|| {
            UpdateHistory::from_json(DATA)
                .map(Arc::new)
                .map_err(|err| format!("内置更新记录解析失败: {err}"))
        })
        .as_ref()
        .cloned()
        .map_err(anyhow::Error::msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_history_parses_successfully() {
        let history = bundled().unwrap();
        assert_eq!(
            history.repository,
            "https://github.com/xinxiuzhu/nuono-wutheringwaves"
        );
        assert!(history.display_limit >= 1);
    }
}
