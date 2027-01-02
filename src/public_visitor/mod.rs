//! 公开访客与 `@他人` 代查模块（支持按全局策略与个人隐私偏好控制是否代查完整战绩）。
pub mod equipment;
pub mod privacy;
mod proof;
pub mod service;
pub(crate) mod session;

pub use equipment::GuestEquipmentBatch;
pub(crate) use equipment::{GuestEquipmentSnapshot, read_equipment};
pub use privacy::{PeerLookupAction, PeerLookupCommand};
pub(crate) use proof::{VisitorProof, VisitorReadTarget};
pub use service::{VisitorPage, VisitorService};

use crate::{
    abyss::{ChallengeQuery, model::ChallengeSnapshot},
    charinfo::CharacterRoster,
    integrations::kuro::{
        KuroCalabashInfo, KuroCompanionAccountInfo, KuroExploreInfo, KuroMoreActivity, KuroSkinInfo,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisitorKind {
    Account,
    Explore,
    Skins,
    More,
    Challenge(ChallengeQuery),
}

pub(crate) struct VisitorAccount {
    pub account: KuroCompanionAccountInfo,
    pub roles: CharacterRoster,
    pub calabash: Option<KuroCalabashInfo>,
}
pub(crate) enum VisitorData {
    Account(VisitorAccount),
    Explore(KuroExploreInfo),
    Skins(KuroSkinInfo),
    More(KuroMoreActivity),
    Challenge(ChallengeSnapshot),
}
pub(crate) struct VisitorSnapshot {
    pub proof: VisitorProof,
    pub data: VisitorData,
}

pub(crate) use crate::utils::error_reply::UserError as VisitorUserError;

pub(crate) fn error(text: &str) -> anyhow::Error {
    VisitorUserError(text.into()).into()
}
