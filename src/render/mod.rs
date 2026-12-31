//! 全插件共用的分页图文报告模型、图标规划与页面排版渲染引擎。
//!
//! 业务模块只需构造结构化的 [`ReportDocument`]，无需关心画布尺寸、分页折行、
//! 图标解码缓存与图片编码细节，也不再借道 `wiki` 模块。

pub(crate) mod assets;
#[cfg(test)]
mod bench;
pub(crate) mod card_primitives;
pub(crate) mod disk_cache;
pub mod document;
pub(crate) mod icons;
pub mod page;
pub(crate) mod rich_text;
pub(crate) mod theme;

pub use document::{PageRangeError, RenderedPage, ReportBlock, ReportDocument};
