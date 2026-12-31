//! 公开周期图内置资源校验与回执尺寸核验。
#[path = "artwork_bundled.rs"]
mod bundled;

use super::artwork::{ArtworkImage, digest};
use crate::graphics::decode_image;
use anyhow::{Result, anyhow, ensure};
use serde::Deserialize;
use std::collections::BTreeSet;

const REVISION: &str = "617a28a513ab172a4d7641bfe39675b981d77105";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format_version: u32,
    source_revision: String,
    file_count: usize,
    bytes: usize,
    files: Vec<File>,
    source_files: Vec<SourceFile>,
    source_digest_sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    name: String,
    source_path: String,
    sha256: String,
    bytes: usize,
    width: u32,
    height: u32,
    format: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceFile {
    path: String,
    sha256: String,
}

fn manifest() -> Result<Manifest> {
    ensure!(
        bundled::MANIFEST.len() <= 32 * 1024 && digest(bundled::MANIFEST) == bundled::MANIFEST_SHA,
        "日历美术清单不一致"
    );
    let manifest: Manifest = serde_json::from_slice(bundled::MANIFEST)?;
    ensure!(
        manifest.format_version == 1
            && manifest.source_revision == REVISION
            && manifest.file_count == 24
            && manifest.files.len() == 24
            && bundled::FILES.len() == 24
            && manifest.source_files.len() == 28
            && manifest.bytes == 1_922_477
            && manifest.source_digest_sha256 == bundled::SOURCE_DIGEST,
        "日历美术固定来源不一致"
    );
    let mut seen = BTreeSet::new();
    let mut total = 0usize;
    for (file, (name, raw)) in manifest.files.iter().zip(bundled::FILES) {
        ensure!(
            file.name == *name
                && seen.insert(name)
                && file.bytes == raw.len()
                && file.bytes <= 4 * 1024 * 1024
                && digest(raw) == file.sha256
                && file.width > 0
                && file.width <= 4096
                && file.height > 0
                && file.height <= 4096
                && matches!(file.format.as_str(), "png" | "jpeg" | "webp")
                && manifest
                    .source_files
                    .iter()
                    .any(|s| s.path == file.source_path && s.sha256 == file.sha256),
            "日历美术原始字节不一致"
        );
        total += raw.len();
    }
    ensure!(total == manifest.bytes, "日历美术总量不一致");
    Ok(manifest)
}

pub(crate) fn local_bytes(name: &str) -> Result<&'static [u8]> {
    manifest()?;
    ensure!(
        matches!(name, "tower.png" | "shenhai.png" | "matrix.png"),
        "周期图名称无效"
    );
    bundled::FILES
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, bytes)| *bytes)
        .ok_or_else(|| anyhow!("周期图缺失"))
}

/// 核验已安装公开图片的真实解码宽高与回执记录一致。
#[cfg(test)]
pub(crate) fn verify_artwork_image(item: &ArtworkImage) -> Result<()> {
    let raw = item
        .bytes
        .as_deref()
        .ok_or_else(|| anyhow!("公开图片尚未校验通过"))?;
    let expected = item
        .dimensions
        .ok_or_else(|| anyhow!("公开图片缺少回执尺寸"))?;
    let decoded = decode_image(raw)?;
    ensure!(
        (decoded.width(), decoded.height()) == expected,
        "公开图片尺寸与回执不符"
    );
    Ok(())
}
