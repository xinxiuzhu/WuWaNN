//! 国际服/客户端抓包（PCAP）网页上传、解析与统一主表落库模块。

pub mod command;
pub mod parser;
pub mod service;
pub mod web;

pub use command::{PcapCommandHandler, commands, file_triggers};
pub(crate) use service::PCAP_BASELINE_COLLECTION;
pub use service::{
    DEFAULT_PCAP_API_URL, MAX_PCAP_FILE_BYTES, PcapBaseline, PcapParserTransport, PcapService,
    PcapServiceHandle, PcapUploadOutcome,
};
