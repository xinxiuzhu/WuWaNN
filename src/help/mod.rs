pub mod card;
pub mod command;
pub mod model;
pub mod service;

pub use model::{HelpEntry, HelpSection};

pub use crate::utils::error_reply::UserError as HelpUserError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelpQuery {
    Commands(HelpSection),
    Updates,
    Replacement,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HelpRequest {
    pub query: HelpQuery,
    pub page: usize,
}
