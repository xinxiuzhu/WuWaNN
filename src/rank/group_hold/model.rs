use super::super::HoldFilter;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupHoldRequest {
    pub filter: HoldFilter,
}

pub use crate::utils::error_reply::UserError as GroupHoldUserError;
