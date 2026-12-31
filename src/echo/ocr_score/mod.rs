//! 声骸截图 OCR 识图评分模块（与主面板共用官方 `ScoringArchive` 评分规则）。

pub mod card;
pub mod command;
pub mod parser;
pub mod service;

pub use service::EchoOcrScoreService;
