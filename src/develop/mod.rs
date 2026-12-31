//! 账号角色培养规划（支持在线库存缺口与本地静态估算）。
pub mod calculator;
pub mod card;
pub mod command;
pub mod model;
pub mod service;
pub(crate) mod session;

pub use model::DevelopUserError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DevelopMode {
    Automatic,
    Local,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevelopRequest {
    pub names: Vec<String>,
    pub uid: Option<String>,
    pub page: usize,
    pub mode: DevelopMode,
}

pub(crate) enum DevelopData {
    Static(model::DevelopReport),
    Estimate {
        inputs: Vec<model::DevelopRoleInput>,
        note: String,
    },
    Online {
        cost: crate::integrations::kuro::KuroBatchRoleCost,
        plan: model::DevelopOnlinePlan,
    },
}

pub(crate) struct DevelopEvidence {
    pub binding: Option<crate::database::Binding>,
    pub proof: Option<crate::overview::OverviewProof>,
    pub cached: Vec<crate::database::CharacterSnapshot>,
}

pub(crate) struct DevelopSnapshot {
    pub data: DevelopData,
    pub evidence: DevelopEvidence,
}
