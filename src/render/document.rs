//! 通用分页图文报告的数据模型与页码错误定义。

use serde::{Deserialize, Serialize};

/// 供分页排版引擎渲染的结构化文档。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportDocument {
    pub key: String,
    pub title: String,
    pub subtitle: String,
    pub portrait_id: Option<u32>,
    pub blocks: Vec<ReportBlock>,
}

/// 分页报告的内容块。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReportBlock {
    Heading(String),
    Text(String),
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
}

/// 排版编码完成后的单页图片及分页元信息。
#[derive(Clone, Debug)]
pub struct RenderedPage {
    pub bytes: Vec<u8>,
    pub page: usize,
    pub total_pages: usize,
    /// 可选的公开来源或作者署名，随攻略等外部内容一并展示。
    pub source_notice: Option<String>,
}

/// 请求页码超出当前报告总页数时返回的错误。
#[derive(Debug)]
pub struct PageRangeError {
    pub requested: usize,
    pub available: usize,
}

impl std::fmt::Display for PageRangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "当前报告共有 {} 页，请选择 1–{} 之间的页码",
            self.available, self.available
        )
    }
}

impl std::error::Error for PageRangeError {}
