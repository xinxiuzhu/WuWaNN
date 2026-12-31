use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{charinfo::model::CharacterSummary, integrations::kuro::KuroCompanionAccountInfo};

pub(crate) const EXCLUDED_ROLE_IDS: [u32; 6] = [1406, 1408, 1501, 1502, 1604, 1605];
pub(crate) const EXCLUDED_WEAPON_ID: u32 = 21020046;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CompanionSnapshot {
    pub account: KuroCompanionAccountInfo,
    pub roles: Vec<CharacterSummary>,
    pub cached_roles: Vec<CompanionRoleCache>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CompanionRoleCache {
    pub role_id: u32,
    pub chain_count: u32,
    pub weapon_id: u32,
    pub weapon_star_level: u32,
    pub weapon_resonance: Option<u32>,
    pub checked_at: DateTime<Utc>,
}
