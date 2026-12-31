use std::collections::BTreeSet;

use chrono::{DateTime, Utc};

use crate::{charinfo::model::CharacterDetail, integrations::kuro::KuroRoleCostRequest};

#[derive(Clone, Debug)]
pub struct DevelopRoleInput {
    pub role_id: u32,
    pub detail: Option<CharacterDetail>,
    pub checked_at: Option<DateTime<Utc>>,
    /// This detail was read for the current request, without being persisted.
    pub live_detail: bool,
    /// Exact node keys from trustworthy unlock evidence, not breach inference.
    pub unlocked_nodes: Option<BTreeSet<u8>>,
}

#[derive(Clone, Debug)]
pub struct DevelopMaterialCost {
    pub id: u32,
    pub name: String,
    pub quantity: u64,
    pub quality: Option<u32>,
    pub material_type: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct DevelopSkillPlan {
    pub node: u8,
    pub name: String,
    pub kind: String,
    pub start_level: u32,
    pub target_level: u32,
    pub estimated: bool,
}

#[derive(Clone, Debug)]
pub struct DevelopWeaponPlan {
    pub id: u32,
    pub name: String,
    pub star_level: u32,
    pub start_level: u32,
    pub target_level: u32,
    pub estimated: bool,
}

#[derive(Clone, Debug)]
pub struct DevelopRolePlan {
    pub role_id: u32,
    pub name: String,
    pub start_level: u32,
    pub target_level: u32,
    pub checked_at: Option<DateTime<Utc>>,
    pub live_detail: bool,
    pub estimated: bool,
    pub skills: Vec<DevelopSkillPlan>,
    pub weapon: Option<DevelopWeaponPlan>,
    pub role_costs: Vec<DevelopMaterialCost>,
    pub skill_costs: Vec<DevelopMaterialCost>,
    pub weapon_costs: Vec<DevelopMaterialCost>,
    pub all_costs: Vec<DevelopMaterialCost>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct DevelopReport {
    pub roles: Vec<DevelopRolePlan>,
    pub total: Vec<DevelopMaterialCost>,
    pub notes: Vec<String>,
    pub catalog_version: String,
    pub experience_version: String,
}

#[derive(Clone, Debug)]
pub struct DevelopOnlinePlan {
    pub requests: Vec<KuroRoleCostRequest>,
    pub notes: Vec<String>,
}

pub use crate::utils::error_reply::UserError as DevelopUserError;
