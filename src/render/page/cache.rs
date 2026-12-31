//! 通用分页卡片的纯硬盘 LRU 缓存与缓存键计算（进程内存仅保存极轻量索引元数据，图片实体全量落盘）。

use std::{
    collections::VecDeque,
    fmt::Write as _,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{Result, ensure};
use nuono_plugin::ImageOutputSettings;
use sha2::{Digest, Sha256};

use super::super::{
    disk_cache::write_file_atomic,
    document::{RenderedPage, ReportDocument},
    icons::DocumentIcons,
};
use super::{CACHE_MAX_BYTES, CACHE_MAX_PAGES, MAX_PAGES, layout::validate};

const RENDERER_VERSION: &[u8] = b"nuono-wiki-card-v4-canvas-codex";
static WIKI_CACHE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct CacheKey {
    pub(super) digest: [u8; 32],
    pub(super) page: usize,
}

impl CacheKey {
    fn file_name(&self) -> String {
        let mut hex = String::with_capacity(48);
        for &b in &self.digest[..16] {
            let _ = write!(&mut hex, "{b:02x}");
        }
        let _ = write!(&mut hex, "-p{}.card", self.page);
        hex
    }
}

struct DiskCachedEntry {
    key: CacheKey,
    path: PathBuf,
    byte_len: usize,
    page: usize,
    total_pages: usize,
    source_notice: Option<String>,
}

/// 公共图鉴分页的纯硬盘 LRU 缓存：内存中不保存图片字节，命中时按路径直读硬盘文件。
pub(crate) struct PageCache {
    dir: PathBuf,
    ephemeral: bool,
    entries: VecDeque<DiskCachedEntry>,
    bytes: usize,
    hits: u64,
}

impl Default for PageCache {
    fn default() -> Self {
        let seq = WIKI_CACHE_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("wuwann-wiki-cache-{}-{}", std::process::id(), seq));
        let _ = std::fs::create_dir_all(&dir);
        Self {
            dir,
            ephemeral: true,
            entries: VecDeque::new(),
            bytes: 0,
            hits: 0,
        }
    }
}

impl PageCache {
    /// 使用插件持久化数据目录下的独立子目录创建图鉴硬盘缓存。
    pub(crate) fn in_dir(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        Self {
            dir,
            ephemeral: false,
            entries: VecDeque::new(),
            bytes: 0,
            hits: 0,
        }
    }

    pub(crate) fn get(&mut self, key: &CacheKey) -> Option<RenderedPage> {
        let index = self.entries.iter().position(|entry| entry.key == *key)?;
        let entry = self.entries.remove(index)?;
        match std::fs::read(&entry.path) {
            Ok(bytes) if !bytes.is_empty() => {
                let rendered = RenderedPage {
                    bytes,
                    page: entry.page,
                    total_pages: entry.total_pages,
                    source_notice: entry.source_notice.clone(),
                };
                self.entries.push_back(entry);
                self.hits = self.hits.saturating_add(1);
                Some(rendered)
            }
            _ => {
                self.bytes = self.bytes.saturating_sub(entry.byte_len);
                let _ = std::fs::remove_file(&entry.path);
                None
            }
        }
    }

    pub(crate) fn insert(&mut self, key: CacheKey, page: RenderedPage) {
        let byte_len = page.bytes.len();
        if byte_len == 0 || byte_len > CACHE_MAX_BYTES {
            return;
        }
        if let Some(index) = self.entries.iter().position(|entry| entry.key == key)
            && let Some(previous) = self.entries.remove(index)
        {
            self.bytes = self.bytes.saturating_sub(previous.byte_len);
            let _ = std::fs::remove_file(&previous.path);
        }
        while self.entries.len() >= CACHE_MAX_PAGES || self.bytes + byte_len > CACHE_MAX_BYTES {
            let Some(previous) = self.entries.pop_front() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(previous.byte_len);
            let _ = std::fs::remove_file(&previous.path);
        }
        let path = self.dir.join(key.file_name());
        if write_file_atomic(&path, &page.bytes).is_ok() {
            self.bytes += byte_len;
            self.entries.push_back(DiskCachedEntry {
                key,
                path,
                byte_len,
                page: page.page,
                total_pages: page.total_pages,
                source_notice: page.source_notice,
            });
        }
    }

    pub(crate) fn usage(&self) -> (usize, usize, u64) {
        (self.entries.len(), self.bytes, self.hits)
    }

    /// 清空全部缓存分页及硬盘文件，在运行期热重载静态目录或规则包后调用。
    pub(crate) fn clear(&mut self) {
        for entry in self.entries.drain(..) {
            let _ = std::fs::remove_file(&entry.path);
        }
        self.bytes = 0;
        if let Ok(read_dir) = std::fs::read_dir(&self.dir) {
            for item in read_dir.flatten() {
                let _ = std::fs::remove_file(item.path());
            }
        }
    }
}

impl Drop for PageCache {
    fn drop(&mut self) {
        if self.ephemeral {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

pub(crate) fn cache_key_with_output(
    document: &ReportDocument,
    page: usize,
    output: &ImageOutputSettings,
) -> Result<CacheKey> {
    validate(document)?;
    ensure!(page > 0 && page <= MAX_PAGES, "页码需在 1–{MAX_PAGES} 之间");
    let mut digest = Sha256::new();
    output.validate()?;
    digest.update(RENDERER_VERSION);
    digest.update(output.cache_tag());
    digest.update(serde_json::to_vec(document)?);
    Ok(CacheKey {
        digest: digest.finalize().into(),
        page,
    })
}

pub(crate) fn image_cache_key(mut key: CacheKey, images: &DocumentIcons) -> CacheKey {
    let mut digest = Sha256::new();
    digest.update(key.digest);
    digest.update(images.digest);
    key.digest = digest.finalize().into();
    key
}
