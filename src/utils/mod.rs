//! 多个业务模块共用的身份、投递、静态目录、绘图与摘要辅助工具。
pub mod artwork;
pub(crate) mod cached_target;
pub mod catalog;
pub mod error_reply;
pub mod graphics;
pub mod hot_data;
pub mod identity;
pub mod native_delivery;

/// 计算字节切片的小写十六进制 SHA-256 摘要。
pub(crate) fn digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

/// 校验字符串是否为合法的 64 位小写十六进制 SHA-256 摘要。
pub(crate) fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
