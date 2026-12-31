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

pub use model::{HoldFilter, RankQuery, RankRequest, RankUserError, SlashFilter, TowerFilter};
pub use service::{RankPage, RankService, RankServiceHandle};
