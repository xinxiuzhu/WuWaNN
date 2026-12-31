//! Personal ranking uploads require an explicit command by the native owner.
pub mod command;
mod projection;
mod service;

pub use service::{PersonalUploadService, PersonalUploadServiceHandle};

#[derive(Clone, Debug)]
pub enum UploadKind {
    Characters { character: Option<String> },
    Gacha,
}
#[derive(Clone, Debug)]
pub struct UploadRequest {
    pub kind: UploadKind,
    pub uid: Option<String>,
    /// Explicit display name for character metadata or gacha-user registration;
    /// empty is allowed and it is never inferred from native identity.
    pub nickname: String,
}
pub use crate::utils::error_reply::UserError as UploadUserError;
