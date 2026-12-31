//! Public source configuration documentation, saved team presets, and lightweight team damage.
pub mod command;
pub mod document;
pub mod model;
pub mod presets;
pub mod service;
pub mod team_command;
pub mod team_damage;
pub mod team_damage_card;

pub use model::TeamConfigArchive;
pub type TeamCalculationSupport = crate::charinfo::damage::TeamConfigurationSupport;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TeamConfigQuery {
    Overview,
    Equipment,
    Character(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TeamConfigRequest {
    pub query: TeamConfigQuery,
    pub page: usize,
}

pub use crate::utils::error_reply::UserError as TeamConfigUserError;
