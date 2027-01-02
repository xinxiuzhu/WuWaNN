//! 全插件卡片共用的受限并发官图抓取与渲染线程解码工具。

use std::{collections::BTreeMap, sync::Arc};

use nuono_canvas::Image;
use nuono_plugin::PluginAssets;
use sha2::{Digest, Sha256};
use tokio::{sync::Semaphore, task::JoinSet};

const MAX_CONCURRENT_FETCHES: usize = 8;

/// 以滑动窗口并发（最多 8 路）拉取并落盘缓存 HTTPS 官图，单张失败静默跳过，严格遵守单图与总字节预算。
pub(crate) async fn fetch_cached_https_images(
    store: Option<&PluginAssets>,
    cache_dir: &str,
    default_ext: &str,
    urls: Vec<String>,
    max_single_bytes: usize,
    max_total_bytes: usize,
) -> BTreeMap<String, Arc<[u8]>> {
    let Some(store) = store else {
        return BTreeMap::new();
    };
    if urls.is_empty() {
        return BTreeMap::new();
    }

    let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_FETCHES));
    let mut join_set = JoinSet::new();

    for url in urls {
        let store = store.clone();
        let cache_dir = cache_dir.to_owned();
        let default_ext = default_ext.to_owned();
        let permits = permits.clone();
        join_set.spawn(async move {
            let Ok(_permit) = permits.acquire_owned().await else {
                return (url, None);
            };
            let bytes =
                fetch_single_asset(&store, &cache_dir, &default_ext, &url, max_single_bytes).await;
            (url, bytes)
        });
    }

    let mut result = BTreeMap::new();
    let mut total_bytes = 0usize;
    while let Some(joined) = join_set.join_next().await {
        let Ok((url, Some(bytes))) = joined else {
            continue;
        };
        if total_bytes.saturating_add(bytes.len()) > max_total_bytes {
            join_set.abort_all();
            break;
        }
        total_bytes += bytes.len();
        result.insert(url, bytes);
    }
    result
}

/// 判断资源标识是否为安全的插件受管本地静态资源键（如 `resources/avatar/avatar_1409.png`）。
pub(crate) fn is_local_resource_key(raw: &str) -> bool {
    raw.starts_with("resources/")
        && raw.len() <= 256
        && !raw.contains("..")
        && !raw.contains('\\')
        && !raw.chars().any(char::is_control)
}

async fn fetch_single_asset(
    store: &PluginAssets,
    cache_dir: &str,
    default_ext: &str,
    url: &str,
    max_single_bytes: usize,
) -> Option<Arc<[u8]>> {
    if is_local_resource_key(url) {
        let bytes = store.read(url).await.ok()?;
        if bytes.is_empty() || bytes.len() > max_single_bytes {
            return None;
        }
        return Some(bytes);
    }
    let parsed = reqwest::Url::parse(url).ok()?;
    if url.len() > 8192 || parsed.scheme() != "https" || parsed.host_str().is_none() {
        return None;
    }
    let digest = Sha256::digest(url.as_bytes());
    let mut hex = String::with_capacity(32);
    for b in &digest[..16] {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    let ext = parsed
        .path()
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .filter(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg" | "webp"))
        .unwrap_or_else(|| default_ext.to_owned());
    let cache_key = format!("{cache_dir}/{hex}.{ext}");
    if store.fetch(&cache_key, url).await.is_err() {
        return None;
    }
    let bytes = store.read(&cache_key).await.ok()?;
    if bytes.is_empty() || bytes.len() > max_single_bytes {
        return None;
    }
    Some(bytes)
}

/// 在渲染隔离线程中将已拉取的原始图片字节批量解码为 `nuono_canvas::Image`。
pub(crate) fn decode_image_map(raw: &BTreeMap<String, Arc<[u8]>>) -> BTreeMap<String, Image> {
    let mut out = BTreeMap::new();
    for (url, bytes) in raw {
        if let Ok(img) = Image::decode(bytes) {
            out.insert(url.clone(), img);
        }
    }
    out
}
