//! Explicit global scoring overrides. Immutable public templates remain separate.
pub mod command;
pub mod model;
pub mod service;

pub use model::*;
pub use service::{ScoringConfigService, ScoringConfigServiceHandle};

pub use crate::utils::error_reply::UserError as ScoringConfigUserError;
