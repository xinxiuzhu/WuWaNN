//! 公开统计持有率与出场率，以及群内与角色排行模块。
pub(crate) mod card_common;
pub mod challenge;
pub mod character;
pub mod command;
pub mod gacha;
pub mod group_hold;
pub mod model;
pub(crate) mod rates_card;
pub mod service;
pub mod total;
pub mod training;

/// 上游固定协议版本号，与原版 WWUID 同步，不可替换为当前插件 Crate 版本。
pub(crate) const SOURCE_RANK_VERSION: &str = "4.0.0";

/// 与 `SOURCE_RANK_VERSION` 对应的版本结束时间（东八区），供矩阵总排行展示刷新倒计时。
pub(crate) const SOURCE_RANK_VERSION_END_AT: &str = "2027-02-02 04:00:00";

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use nuono_plugin::Bot;

/// 群成员列表缓存快照：同时提供成员平台 ID 集合（用于群排行自动纳入）与群名片/昵称映射。
#[derive(Default)]
pub(crate) struct GroupMemberDirectory {
    pub user_ids: BTreeSet<String>,
    pub nicknames: BTreeMap<String, String>,
}

/// 单次拉取本群成员列表（限时 2 秒），供群排行自动纳入已绑定成员与补全显示昵称复用。
pub(crate) async fn fetch_group_member_directory(
    bot: &Bot,
    group_id: Option<i64>,
) -> GroupMemberDirectory {
    let mut directory = GroupMemberDirectory::default();
    let Some(gid) = group_id else {
        return directory;
    };
    let Ok(Ok(members)) =
        tokio::time::timeout(Duration::from_secs(2), bot.get_group_member_list(gid)).await
    else {
        return directory;
    };
    for member in members {
        let uid = match member.get("user_id") {
            Some(serde_json::Value::Number(n)) => n.to_string(),
            Some(serde_json::Value::String(s)) if !s.trim().is_empty() => s.trim().to_owned(),
            _ => continue,
        };
        let display = member
            .get("card")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                member
                    .get("nickname")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            });
        if let Some(name) = display {
            directory.nicknames.insert(uid.clone(), name.to_owned());
        }
        directory.user_ids.insert(uid);
    }
    directory
}

pub use model::{HoldFilter, RankQuery, RankRequest, RankUserError, SlashFilter, TowerFilter};
pub use service::{RankPage, RankService, RankServiceHandle};
