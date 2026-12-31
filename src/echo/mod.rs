//! 全角色已保存面板的装备声骸排行与单图/多图声骸 OCR 识图评分。
pub mod command;
pub(crate) mod echo_card;
pub mod model;
pub mod ocr_score;
pub mod service;

pub use model::{EchoRequest, EchoUserError};
pub use service::EchoServiceHandle;
