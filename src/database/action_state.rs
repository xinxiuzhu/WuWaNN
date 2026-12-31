//! 宿主插件状态存储集合命名辅助（供头像缓存、抽卡会话、面板缓存及账号路由索引复用）。
use anyhow::Result;
use nuono_plugin::{PluginStateScope, db::PluginStateCollection};

pub(crate) fn collection(name: &str) -> Result<PluginStateCollection> {
    Ok(PluginStateCollection::new(
        "wuwann",
        name,
        PluginStateScope::global(),
    )?)
}

pub(crate) fn account_collection(name: &str, user_id: i64) -> Result<PluginStateCollection> {
    Ok(PluginStateCollection::new(
        "wuwann",
        name,
        PluginStateScope::account(user_id)?,
    )?)
}
