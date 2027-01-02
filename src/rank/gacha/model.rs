use crate::{
    database::AvatarIdentity, integrations::public_content::gacha_rank::RemoteGachaRankRow,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GachaRankScope {
    Group,
    Bot,
    All,
}
impl GachaRankScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Group => "当前群／频道",
            Self::Bot => "当前机器人",
            Self::All => "第三方全服",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GachaRankMetric {
    CharacterLucky,
    WeaponLucky,
    ConsecutiveUp,
    ConsecutiveNonUp,
    CharacterUnlucky,
    WeaponUnlucky,
}
impl GachaRankMetric {
    pub fn title(self) -> &'static str {
        match self {
            Self::CharacterLucky => "欧狗榜",
            Self::WeaponLucky => "武器欧狗榜",
            Self::ConsecutiveUp => "连金榜",
            Self::ConsecutiveNonUp => "连歪榜",
            Self::CharacterUnlucky => "非酋榜",
            Self::WeaponUnlucky => "武器非酋榜",
        }
    }
    pub fn wire(self) -> &'static str {
        match self {
            Self::CharacterLucky => "character_event",
            Self::WeaponLucky => "weapon_event",
            Self::ConsecutiveUp => "lucky_rank",
            Self::ConsecutiveNonUp => "unlucky_rank",
            Self::CharacterUnlucky => "character_event_rate",
            Self::WeaponUnlucky => "weapon_event_rate",
        }
    }
    pub fn ascending(self) -> bool {
        matches!(self, Self::CharacterLucky | Self::WeaponLucky)
    }
    pub fn weapon(self) -> bool {
        matches!(self, Self::WeaponLucky | Self::WeaponUnlucky)
    }
    pub fn value_label(self) -> &'static str {
        match self {
            Self::CharacterLucky | Self::CharacterUnlucky => "平均UP抽数",
            Self::WeaponLucky | Self::WeaponUnlucky => "平均出金抽数",
            Self::ConsecutiveUp => "最多连续UP",
            Self::ConsecutiveNonUp => "最多连续非UP",
        }
    }
    pub fn from_name(name: &str) -> Option<Self> {
        [
            Self::CharacterLucky,
            Self::WeaponLucky,
            Self::ConsecutiveUp,
            Self::ConsecutiveNonUp,
            Self::CharacterUnlucky,
            Self::WeaponUnlucky,
        ]
        .into_iter()
        .find(|m| m.title() == name)
    }
    pub fn value(self, row: &RankRow) -> Option<f64> {
        match self {
            Self::CharacterLucky | Self::CharacterUnlucky => row.avg_up,
            Self::WeaponLucky | Self::WeaponUnlucky => row.avg_gold,
            Self::ConsecutiveUp => row.max_consecutive_up.map(|n| n as f64),
            Self::ConsecutiveNonUp => row.max_consecutive_non_up.map(|n| n as f64),
        }
    }
}
#[derive(Clone, Debug)]
pub struct GachaRankQuery {
    pub scope: GachaRankScope,
    pub scope_explicit: bool,
    pub metric: GachaRankMetric,
    pub page: u8,
}
impl GachaRankQuery {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=10).contains(&self.page),
            GachaRankUserError("排行页码必须为1–10".into())
        );
        Ok(())
    }
}
#[derive(Clone, Debug)]
pub struct RankRow {
    pub rank: Option<u64>,
    pub uid: Option<String>,
    pub name: Option<String>,
    pub alias: Option<String>,
    pub value: Option<f64>,
    pub total_pulls: Option<u64>,
    pub avg_gold: Option<f64>,
    pub avg_up: Option<f64>,
    pub max_consecutive_up: Option<u64>,
    pub max_consecutive_non_up: Option<u64>,
    pub local: bool,
    pub avatar_subject: Option<AvatarIdentity>,
    pub remote_user_id: Option<String>,
}
impl From<RemoteGachaRankRow> for RankRow {
    fn from(row: RemoteGachaRankRow) -> Self {
        Self {
            rank: row.rank,
            uid: row.waves_id,
            name: row.kuro_name,
            alias: row.alias_name,
            value: row.value,
            total_pulls: row.total_pulls,
            avg_gold: row.avg_gold,
            avg_up: row.avg_up,
            max_consecutive_up: row.max_consecutive_up,
            max_consecutive_non_up: row.max_consecutive_non_up,
            local: false,
            avatar_subject: None,
            remote_user_id: row.user_id,
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct PoolStats {
    pub total_pulls: u64,
    pub avg_gold: Option<f64>,
    pub avg_up: Option<f64>,
    pub max_consecutive_up: u64,
    pub max_consecutive_non_up: u64,
}
#[derive(Clone, Debug, Default)]
pub struct DatasetStats {
    pub character: PoolStats,
    pub weapon: PoolStats,
}
impl DatasetStats {
    pub fn row(&self, uid: &str, metric: GachaRankMetric) -> RankRow {
        let pool = if metric.weapon() {
            &self.weapon
        } else {
            &self.character
        };
        let mut row = RankRow {
            rank: None,
            uid: Some(uid.into()),
            name: None,
            alias: None,
            value: None,
            total_pulls: Some(pool.total_pulls),
            avg_gold: pool.avg_gold,
            avg_up: pool.avg_up,
            max_consecutive_up: Some(pool.max_consecutive_up),
            max_consecutive_non_up: Some(pool.max_consecutive_non_up),
            local: true,
            avatar_subject: None,
            remote_user_id: None,
        };
        row.value = metric.value(&row);
        row
    }
}
pub struct RankReport {
    pub query: GachaRankQuery,
    pub rows: Vec<RankRow>,
    pub self_row: Option<RankRow>,
    pub total_pages: Option<u64>,
    pub candidate_count: Option<usize>,
    pub notes: Vec<String>,
}
pub use crate::utils::error_reply::UserError as GachaRankUserError;
