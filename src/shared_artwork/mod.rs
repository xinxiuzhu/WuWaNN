//! Shared character galleries. Files hold immutable bytes; the host database owns visibility.
pub mod command;
mod gallery_card;
mod service;

pub use service::SharedArtworkService;

pub fn blob_path(sha256: &str) -> anyhow::Result<String> {
    anyhow::ensure!(crate::utils::valid_digest(sha256), "图片摘要无效");
    Ok(format!("shared/{sha256}.img"))
}
