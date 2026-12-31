pub mod command;
pub(crate) mod explore_card;
pub mod service;
pub(crate) mod session;
pub(crate) mod skin_card;
pub(crate) mod upload;
pub(crate) mod upload_projection;

use crate::{
    database::Account,
    integrations::kuro::{KuroExploreInfo, KuroMoreActivity, KuroSkinInfo},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverviewKind {
    Explore,
    Skins,
    More,
    Companion,
    Challenge(crate::abyss::ChallengeQuery),
}

pub(crate) enum OverviewData {
    Explore(KuroExploreInfo),
    Skins(KuroSkinInfo),
    More(KuroMoreActivity),
    Companion(crate::companion::model::CompanionSnapshot),
    Challenge(crate::abyss::model::ChallengeSnapshot),
}

/// 玩家基础档案（用于统一玩家胶囊顶栏展示昵称、联觉与世界等级）。
#[derive(Clone, Debug, Default)]
pub(crate) struct OverviewPlayerProfile {
    pub nickname: Option<String>,
    pub union_level: Option<u32>,
    pub world_level: Option<u32>,
}

/// 本地已刷新面板缓存的单个角色配置（共鸣链 + 武器谐振精炼阶数）。
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct CachedRoleGear {
    pub chain: u8,
    pub weapon_resonance: Option<u8>,
}

// Binding references stay within one operation and are never serialized or logged.
#[derive(Clone)]
pub(crate) struct OverviewProof {
    pub account: Account,
    pub uid: String,
    pub server_id: Option<String>,
}

pub(crate) struct AccountOverview {
    pub proof: OverviewProof,
    pub data: OverviewData,
    pub player_profile: Option<OverviewPlayerProfile>,
    pub cached_role_gear: std::collections::BTreeMap<u32, CachedRoleGear>,
    pub challenge_rank: Option<ChallengeRankContext>,
}

pub(crate) struct ChallengeRankContext {
    pub name: Option<String>,
    pub roster: Vec<crate::charinfo::CharacterSummary>,
    pub observed_at: chrono::DateTime<chrono::Utc>,
    /// 本次本人会话实时观测到的角色共鸣链状态，供上传榜单校验使用。
    pub upload_chains: std::collections::BTreeMap<u32, u8>,
}
