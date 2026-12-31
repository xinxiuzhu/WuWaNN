//! 渲染底板与成品卡片统一硬盘缓存及轻量并发防击穿模块。
//!
//! 设计原则：
//! - 严禁在进程堆内存中囤积大尺寸底板或成品图片字节，全部大块缓存统一落盘并交由操作系统页缓存加速；
//! - 写入统一采用「同目录临时文件 + 原子重命名」，避免并发读取到半截文件；
//! - 各缓存分区均设硬性磁盘容量上限，超限时按文件修改时间从旧到新自动清理至安全水位；
//! - 内存中仅保留极轻量的「正在渲染中」并发合并占位符（渲染完毕立刻释放），同一张图高并发请求只算一次。

use std::{
    collections::HashMap,
    fmt::Write as _,
    future::Future,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex, RwLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

use anyhow::Result;
use nuono_canvas::Image;
use nuono_plugin::ImageOutputSettings;
use sha2::{Digest, Sha256};
use tokio::sync::Notify;

/// 缓存格式版本标识（随插件版本一起混入键摘要，升级后自动失效旧缓存）。
const CACHE_SCHEMA_VERSION: &str = concat!("wuwann-rc1-", env!("CARGO_PKG_VERSION"));

const MAGIC_RAW_IMG: &[u8; 4] = b"WNIM";
const MAGIC_RAW_PACK: &[u8; 4] = b"WNPK";
const MAGIC_MULTI_PAGE: &[u8; 4] = b"WNPG";
const FORMAT_VER: u16 = 1;

/// 默认分区磁盘上限：底板层 256 MiB、公共只读卡 256 MiB、个人高频卡 512 MiB。
const TEMPLATE_CACHE_CAP_BYTES: u64 = 256 * 1024 * 1024;
const PUBLIC_CACHE_CAP_BYTES: u64 = 256 * 1024 * 1024;
const PERSONAL_CACHE_CAP_BYTES: u64 = 512 * 1024 * 1024;

/// 命中读盘时超过该间隔才回写一次文件修改时间，避免高频热读放大磁盘元数据写入。
const TOUCH_INTERVAL: Duration = Duration::from_secs(300);

/// 每累计写入若干次触发一次目录容量巡检，避免每次写入都扫描整个目录。
const EVICT_WRITE_STRIDE: u64 = 16;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);
static TEMPLATE_WRITE_COUNT: AtomicU64 = AtomicU64::new(0);

/// 进程级预烘焙底板硬盘缓存目录（由 `CardRenderer` 加载插件数据目录时注入）。
static TEMPLATE_CACHE_ROOT: LazyLock<RwLock<Option<PathBuf>>> = LazyLock::new(|| RwLock::new(None));

type SyncLockMap = Mutex<HashMap<String, Weak<Mutex<()>>>>;

/// 同步底板烘焙并发合并锁表：同一底板键同时仅允许一个线程烘焙，其余线程等待落盘后直读。
static TEMPLATE_SYNC_LOCKS: LazyLock<SyncLockMap> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// 配置进程级预烘焙底板硬盘缓存根目录（通常为 `data_dir/render_cache`）。
pub(crate) fn configure_template_cache_root(root: Option<PathBuf>) {
    if let Some(ref dir) = root {
        let _ = std::fs::create_dir_all(dir.join("templates"));
    }
    *TEMPLATE_CACHE_ROOT
        .write()
        .unwrap_or_else(|p| p.into_inner()) = root;
}

/// 读取当前已配置的预烘焙底板硬盘缓存根目录。
pub(crate) fn current_template_cache_root() -> Option<PathBuf> {
    TEMPLATE_CACHE_ROOT
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
}

/// 计算缓存键的 128 位安全文件名摘要（32 位小写十六进制，天然防路径穿越）。
pub(crate) fn hash_cache_key(namespace: &str, raw_key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(CACHE_SCHEMA_VERSION.as_bytes());
    hasher.update(b"\x1f");
    hasher.update(namespace.as_bytes());
    hasher.update(b"\x1f");
    hasher.update(raw_key.as_bytes());
    let digest = hasher.finalize();
    hex_16(&digest[..16])
}

/// 将任意可序列化结构与输出格式编码为稳定的十六进制内容指纹。
pub(crate) fn fingerprint_serializable<T: serde::Serialize + ?Sized>(
    tag: &str,
    generation: u64,
    output: &ImageOutputSettings,
    value: &T,
) -> Option<String> {
    let payload = serde_json::to_vec(value).ok()?;
    let mut hasher = Sha256::new();
    hasher.update(CACHE_SCHEMA_VERSION.as_bytes());
    hasher.update(b"\x1f");
    hasher.update(tag.as_bytes());
    hasher.update(b"\x1f");
    hasher.update(generation.to_le_bytes());
    hasher.update(output.cache_tag().as_bytes());
    hasher.update(b"\x1f");
    hasher.update(&payload);
    let digest = hasher.finalize();
    Some(hex_16(&digest[..16]))
}

/// 增量指纹构造器：便于组合标量、字节摘要、序列化载荷与编码配置。
pub(crate) struct FingerprintBuilder {
    hasher: Sha256,
}

impl FingerprintBuilder {
    pub(crate) fn new(tag: &str, generation: u64, output: &ImageOutputSettings) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(CACHE_SCHEMA_VERSION.as_bytes());
        hasher.update(b"\x1f");
        hasher.update(tag.as_bytes());
        hasher.update(b"\x1f");
        hasher.update(generation.to_le_bytes());
        hasher.update(output.cache_tag().as_bytes());
        hasher.update(b"\x1f");
        Self { hasher }
    }

    pub(crate) fn str(mut self, value: &str) -> Self {
        self.hasher.update((value.len() as u64).to_le_bytes());
        self.hasher.update(value.as_bytes());
        self
    }

    pub(crate) fn u64(mut self, value: u64) -> Self {
        self.hasher.update(value.to_le_bytes());
        self
    }

    pub(crate) fn bool(mut self, value: bool) -> Self {
        self.hasher.update([u8::from(value)]);
        self
    }

    pub(crate) fn json<T: serde::Serialize + ?Sized>(mut self, value: &T) -> Option<Self> {
        let bytes = serde_json::to_vec(value).ok()?;
        self.hasher.update((bytes.len() as u64).to_le_bytes());
        self.hasher.update(&bytes);
        Some(self)
    }

    /// 零分配将任意 `Debug` 值流式喂入 SHA-256，用于未实现 `Serialize` 的内部渲染入参。
    pub(crate) fn debug<T: std::fmt::Debug + ?Sized>(mut self, value: &T) -> Self {
        struct Sha256Writer<'a>(&'a mut Sha256);
        impl std::fmt::Write for Sha256Writer<'_> {
            fn write_str(&mut self, s: &str) -> std::fmt::Result {
                self.0.update(s.as_bytes());
                Ok(())
            }
        }
        let _ = write!(Sha256Writer(&mut self.hasher), "{value:?}");
        self.hasher.update(b"\x1f");
        self
    }

    pub(crate) fn finish(self) -> String {
        let digest = self.hasher.finalize();
        hex_16(&digest[..16])
    }
}

fn hex_16(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

// ──────────────────────────── 原始预乘像素极速落盘（底板层） ────────────────────────────

/// 编码单张 `nuono_canvas::Image` 为零解码头部的 `.rawimg` 字节流。
fn encode_raw_image(image: &Image) -> Vec<u8> {
    let pixels = image.as_premultiplied_rgba8();
    let mut buf = Vec::with_capacity(16 + pixels.len());
    buf.extend_from_slice(MAGIC_RAW_IMG);
    buf.extend_from_slice(&FORMAT_VER.to_le_bytes());
    buf.extend_from_slice(&0_u16.to_le_bytes());
    buf.extend_from_slice(&image.width().to_le_bytes());
    buf.extend_from_slice(&image.height().to_le_bytes());
    buf.extend_from_slice(pixels);
    buf
}

/// 解码 `.rawimg` 字节流为 `nuono_canvas::Image`（跳过 PNG 解码与预乘计算）。
fn decode_raw_image(bytes: &[u8]) -> Option<Image> {
    if bytes.len() < 16 || &bytes[0..4] != MAGIC_RAW_IMG {
        return None;
    }
    let ver = u16::from_le_bytes([bytes[4], bytes[5]]);
    if ver != FORMAT_VER {
        return None;
    }
    let width = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let height = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if width == 0 || height == 0 || bytes.len() != 16 + expected {
        return None;
    }
    Image::from_premultiplied_rgba8(width, height, bytes[16..].to_vec()).ok()
}

/// 将多张预烘焙切片原子打包为单个 `.rawpack` 文件（如自定义壁纸底板 + 模糊层 + 12 枚海墟徽记）。
fn encode_raw_pack(images: &[&Image]) -> Option<Vec<u8>> {
    let count = u16::try_from(images.len()).ok()?;
    let total_payload: usize = images
        .iter()
        .map(|img| 8 + img.as_premultiplied_rgba8().len())
        .sum();
    let mut buf = Vec::with_capacity(8 + total_payload);
    buf.extend_from_slice(MAGIC_RAW_PACK);
    buf.extend_from_slice(&FORMAT_VER.to_le_bytes());
    buf.extend_from_slice(&count.to_le_bytes());
    for img in images {
        buf.extend_from_slice(&img.width().to_le_bytes());
        buf.extend_from_slice(&img.height().to_le_bytes());
        buf.extend_from_slice(img.as_premultiplied_rgba8());
    }
    Some(buf)
}

/// 解包单个 `.rawpack` 文件为多张 `nuono_canvas::Image`。
fn decode_raw_pack(bytes: &[u8]) -> Option<Vec<Image>> {
    if bytes.len() < 8 || &bytes[0..4] != MAGIC_RAW_PACK {
        return None;
    }
    let ver = u16::from_le_bytes([bytes[4], bytes[5]]);
    if ver != FORMAT_VER {
        return None;
    }
    let count = u16::from_le_bytes([bytes[6], bytes[7]]) as usize;
    let mut offset = 8usize;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        if offset + 8 > bytes.len() {
            return None;
        }
        let width = u32::from_le_bytes(bytes[offset..offset + 4].try_into().ok()?);
        let height = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().ok()?);
        offset += 8;
        let pixel_len = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        if width == 0 || height == 0 || offset + pixel_len > bytes.len() {
            return None;
        }
        let img = Image::from_premultiplied_rgba8(
            width,
            height,
            bytes[offset..offset + pixel_len].to_vec(),
        )
        .ok()?;
        offset += pixel_len;
        out.push(img);
    }
    if offset != bytes.len() {
        return None;
    }
    Some(out)
}

fn acquire_sync_lock(lock_key: &str) -> Arc<Mutex<()>> {
    let mut guard = TEMPLATE_SYNC_LOCKS
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if guard.len() > 256 {
        guard.retain(|_, weak| weak.strong_count() > 0);
    }
    if let Some(existing) = guard.get(lock_key).and_then(Weak::upgrade) {
        return existing;
    }
    let created = Arc::new(Mutex::new(()));
    guard.insert(lock_key.to_owned(), Arc::downgrade(&created));
    created
}

/// 读盘优先获取单张预烘焙底板（`.rawimg`）；未配置硬盘根目录时直接现场烘焙，零常驻堆内存。
pub(crate) fn get_or_bake_template_image(
    subdir: &str,
    raw_key: &str,
    bake: impl FnOnce() -> Option<Image>,
) -> Option<Image> {
    let Some(root) = current_template_cache_root() else {
        return bake();
    };
    let dir = root.join("templates").join(subdir);
    let file_key = hash_cache_key(subdir, raw_key);
    let path = dir.join(format!("{file_key}.rawimg"));

    if let Some(hit) = read_raw_image_file(&path) {
        return Some(hit);
    }

    let lock = acquire_sync_lock(&format!("{subdir}:{file_key}"));
    let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(hit) = read_raw_image_file(&path) {
        return Some(hit);
    }

    let baked = bake()?;
    let encoded = encode_raw_image(&baked);
    if write_file_atomic(&path, &encoded).is_ok() {
        maybe_evict_templates(&root.join("templates"));
    }
    Some(baked)
}

/// 读盘优先获取一组打包预烘焙切片（`.rawpack`）；未配置硬盘根目录时直接现场烘焙，零常驻堆内存。
pub(crate) fn get_or_bake_template_pack(
    subdir: &str,
    raw_key: &str,
    expected_count: usize,
    bake: impl FnOnce() -> Vec<Image>,
) -> Vec<Image> {
    let Some(root) = current_template_cache_root() else {
        return bake();
    };
    let dir = root.join("templates").join(subdir);
    let file_key = hash_cache_key(subdir, raw_key);
    let path = dir.join(format!("{file_key}.rawpack"));

    if let Some(hit) = read_raw_pack_file(&path, expected_count) {
        return hit;
    }

    let lock = acquire_sync_lock(&format!("{subdir}:{file_key}"));
    let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(hit) = read_raw_pack_file(&path, expected_count) {
        return hit;
    }

    let baked = bake();
    if baked.len() == expected_count {
        let refs: Vec<&Image> = baked.iter().collect();
        if let Some(encoded) = encode_raw_pack(&refs)
            && write_file_atomic(&path, &encoded).is_ok()
        {
            maybe_evict_templates(&root.join("templates"));
        }
    }
    baked
}

fn read_raw_image_file(path: &Path) -> Option<Image> {
    let bytes = std::fs::read(path).ok()?;
    match decode_raw_image(&bytes) {
        Some(img) => {
            touch_if_stale(path);
            Some(img)
        }
        None => {
            let _ = std::fs::remove_file(path);
            None
        }
    }
}

fn read_raw_pack_file(path: &Path, expected_count: usize) -> Option<Vec<Image>> {
    let bytes = std::fs::read(path).ok()?;
    match decode_raw_pack(&bytes) {
        Some(imgs) if imgs.len() == expected_count => {
            touch_if_stale(path);
            Some(imgs)
        }
        _ => {
            let _ = std::fs::remove_file(path);
            None
        }
    }
}

fn maybe_evict_templates(templates_dir: &Path) {
    let n = TEMPLATE_WRITE_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
    if n.is_multiple_of(EVICT_WRITE_STRIDE) {
        evict_dir_recursive_to_cap(templates_dir, TEMPLATE_CACHE_CAP_BYTES);
    }
}

// ──────────────────────────── 成品卡片硬盘缓存 + 异步防击穿 ────────────────────────────

/// 成品卡片硬盘缓存分区。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CardCacheScope {
    /// 公共只读卡（帮助、更新记录、公告、排期情报、日历、卡池、持有率/出场率）。
    Public,
    /// 个人高频卡（角色面板、刷新总览、练度、声骸、抽卡记录），按数据内容指纹自动失效。
    Personal,
}

impl CardCacheScope {
    fn dir_name(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Personal => "personal",
        }
    }

    fn cap_bytes(self) -> u64 {
        match self {
            Self::Public => PUBLIC_CACHE_CAP_BYTES,
            Self::Personal => PERSONAL_CACHE_CAP_BYTES,
        }
    }
}

type InflightMap = Mutex<HashMap<String, Arc<Notify>>>;

/// 挂在 `CardRenderer` 上的成品卡片纯硬盘缓存 + 轻量并发合并器。
///
/// 进程内存里**零成品图片字节**，仅在某张图实际渲染的几十毫秒内保存一个 `Notify` 占位符，
/// 渲染完成或取消后立刻移除。
pub(crate) struct DiskCardCache {
    root: PathBuf,
    ephemeral: bool,
    generation: AtomicU64,
    public_writes: AtomicU64,
    personal_writes: AtomicU64,
    inflight: Arc<InflightMap>,
}

impl DiskCardCache {
    /// 在插件持久化数据目录下初始化硬盘成品缓存（例如 `data_dir/render_cache`）。
    pub(crate) fn persistent(root: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(root.join(CardCacheScope::Public.dir_name()));
        let _ = std::fs::create_dir_all(root.join(CardCacheScope::Personal.dir_name()));
        Self {
            root,
            ephemeral: false,
            generation: AtomicU64::new(1),
            public_writes: AtomicU64::new(0),
            personal_writes: AtomicU64::new(0),
            inflight: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// 为离线单测创建独立临时目录（随渲染器销毁自动清理，避免用例间串味）。
    pub(crate) fn ephemeral() -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("wuwann-card-cache-{}-{}", std::process::id(), seq));
        let _ = std::fs::create_dir_all(root.join(CardCacheScope::Public.dir_name()));
        let _ = std::fs::create_dir_all(root.join(CardCacheScope::Personal.dir_name()));
        Self {
            root,
            ephemeral: true,
            generation: AtomicU64::new(1),
            public_writes: AtomicU64::new(0),
            personal_writes: AtomicU64::new(0),
            inflight: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// 返回当前数据代际编号（热重载静态目录或规则包时递增，自动隔离旧缓存）。
    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// 热重载后递增代际并清理公共/个人成品缓存目录，确保新规则立即生效。
    pub(crate) fn invalidate_all(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        for scope in [CardCacheScope::Public, CardCacheScope::Personal] {
            let dir = self.root.join(scope.dir_name());
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }

    /// 条件落盘版本：仅当 `should_cache` 为真时写入硬盘（如全部配图就绪，避免缓存残缺降级图）。
    pub(crate) async fn get_or_render_single_if<F, Fut>(
        &self,
        scope: CardCacheScope,
        fingerprint: &str,
        render: F,
    ) -> Result<Vec<u8>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<(Vec<u8>, bool)>>,
    {
        let path = self.single_path(scope, fingerprint);
        if let Some(hit) = read_single_async(&path).await {
            return Ok(hit);
        }

        let lock_key = format!("{}:s:{fingerprint}", scope.dir_name());
        let waiter = {
            let mut guard = self.inflight.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(notify) = guard.get(&lock_key) {
                Some(Arc::clone(notify))
            } else {
                guard.insert(lock_key.clone(), Arc::new(Notify::new()));
                None
            }
        };

        if let Some(notify) = waiter {
            notify.notified().await;
            if let Some(hit) = read_single_async(&path).await {
                return Ok(hit);
            }
            let (bytes, cacheable) = render().await?;
            if cacheable {
                self.persist_single(scope, path, &bytes).await;
            }
            return Ok(bytes);
        }

        let _guard = InflightGuard {
            map: Arc::clone(&self.inflight),
            key: lock_key,
        };
        if let Some(hit) = read_single_async(&path).await {
            return Ok(hit);
        }
        let (bytes, cacheable) = render().await?;
        if cacheable {
            self.persist_single(scope, path, &bytes).await;
        }
        Ok(bytes)
    }

    /// 获取或渲染单页成品卡片（读盘命中秒回；并发同键自动合并为单次渲染并原子落盘）。
    pub(crate) async fn get_or_render_single<F, Fut>(
        &self,
        scope: CardCacheScope,
        fingerprint: &str,
        render: F,
    ) -> Result<Vec<u8>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Vec<u8>>>,
    {
        self.get_or_render_single_if(
            scope,
            fingerprint,
            || async move { Ok((render().await?, true)) },
        )
        .await
    }

    /// 条件落盘版本的多页成品缓存（如多页公告配图未完整加载时不缓存残缺版本）。
    pub(crate) async fn get_or_render_pages_if<F, Fut>(
        &self,
        scope: CardCacheScope,
        fingerprint: &str,
        render: F,
    ) -> Result<Vec<Vec<u8>>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<(Vec<Vec<u8>>, bool)>>,
    {
        let path = self.pages_path(scope, fingerprint);
        if let Some(hit) = read_pages_async(&path).await {
            return Ok(hit);
        }

        let lock_key = format!("{}:m:{fingerprint}", scope.dir_name());
        let waiter = {
            let mut guard = self.inflight.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(notify) = guard.get(&lock_key) {
                Some(Arc::clone(notify))
            } else {
                guard.insert(lock_key.clone(), Arc::new(Notify::new()));
                None
            }
        };

        if let Some(notify) = waiter {
            notify.notified().await;
            if let Some(hit) = read_pages_async(&path).await {
                return Ok(hit);
            }
            let (pages, cacheable) = render().await?;
            if cacheable {
                self.persist_pages(scope, path, &pages).await;
            }
            return Ok(pages);
        }

        let _guard = InflightGuard {
            map: Arc::clone(&self.inflight),
            key: lock_key,
        };
        if let Some(hit) = read_pages_async(&path).await {
            return Ok(hit);
        }
        let (pages, cacheable) = render().await?;
        if cacheable {
            self.persist_pages(scope, path, &pages).await;
        }
        Ok(pages)
    }

    /// 获取或渲染多页成品卡片（如多页公告、角色面板分页、刷新总览分页、抽卡长图分页）。
    pub(crate) async fn get_or_render_pages<F, Fut>(
        &self,
        scope: CardCacheScope,
        fingerprint: &str,
        render: F,
    ) -> Result<Vec<Vec<u8>>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Vec<Vec<u8>>>>,
    {
        self.get_or_render_pages_if(
            scope,
            fingerprint,
            || async move { Ok((render().await?, true)) },
        )
        .await
    }

    fn single_path(&self, scope: CardCacheScope, fingerprint: &str) -> PathBuf {
        self.root
            .join(scope.dir_name())
            .join(format!("{fingerprint}.card"))
    }

    fn pages_path(&self, scope: CardCacheScope, fingerprint: &str) -> PathBuf {
        self.root
            .join(scope.dir_name())
            .join(format!("{fingerprint}.pages"))
    }

    async fn persist_single(&self, scope: CardCacheScope, path: PathBuf, bytes: &[u8]) {
        if bytes.is_empty() || bytes.len() as u64 > scope.cap_bytes() / 4 {
            return;
        }
        let data = bytes.to_vec();
        let dir = self.root.join(scope.dir_name());
        let should_evict = self.bump_write_counter(scope);
        let cap = scope.cap_bytes();
        let _ = tokio::task::spawn_blocking(move || {
            if write_file_atomic(&path, &data).is_ok() && should_evict {
                evict_dir_recursive_to_cap(&dir, cap);
            }
        })
        .await;
    }

    async fn persist_pages(&self, scope: CardCacheScope, path: PathBuf, pages: &[Vec<u8>]) {
        let Some(encoded) = encode_multi_page(pages) else {
            return;
        };
        if encoded.len() as u64 > scope.cap_bytes() / 4 {
            return;
        }
        let dir = self.root.join(scope.dir_name());
        let should_evict = self.bump_write_counter(scope);
        let cap = scope.cap_bytes();
        let _ = tokio::task::spawn_blocking(move || {
            if write_file_atomic(&path, &encoded).is_ok() && should_evict {
                evict_dir_recursive_to_cap(&dir, cap);
            }
        })
        .await;
    }

    fn bump_write_counter(&self, scope: CardCacheScope) -> bool {
        let counter = match scope {
            CardCacheScope::Public => &self.public_writes,
            CardCacheScope::Personal => &self.personal_writes,
        };
        (counter.fetch_add(1, Ordering::Relaxed) + 1).is_multiple_of(EVICT_WRITE_STRIDE)
    }
}

impl Drop for DiskCardCache {
    fn drop(&mut self) {
        if self.ephemeral {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

/// 并发合并守卫：无论正常结束、报错还是任务被取消，析构时必定释放键并唤醒全部等待协程。
struct InflightGuard {
    map: Arc<InflightMap>,
    key: String,
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        let notify = self
            .map
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.key);
        if let Some(notify) = notify {
            notify.notify_waiters();
        }
    }
}

async fn read_single_async(path: &Path) -> Option<Vec<u8>> {
    let path_owned = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(&path_owned).ok()?;
        if bytes.is_empty() {
            let _ = std::fs::remove_file(&path_owned);
            return None;
        }
        touch_if_stale(&path_owned);
        Some(bytes)
    })
    .await
    .ok()
    .flatten()
}

async fn read_pages_async(path: &Path) -> Option<Vec<Vec<u8>>> {
    let path_owned = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(&path_owned).ok()?;
        match decode_multi_page(&bytes) {
            Some(pages) => {
                touch_if_stale(&path_owned);
                Some(pages)
            }
            None => {
                let _ = std::fs::remove_file(&path_owned);
                None
            }
        }
    })
    .await
    .ok()
    .flatten()
}

fn encode_multi_page(pages: &[Vec<u8>]) -> Option<Vec<u8>> {
    if pages.is_empty() {
        return None;
    }
    let count = u16::try_from(pages.len()).ok()?;
    let total: usize = pages.iter().map(|p| 4 + p.len()).sum();
    let mut out = Vec::with_capacity(8 + total);
    out.extend_from_slice(MAGIC_MULTI_PAGE);
    out.extend_from_slice(&FORMAT_VER.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    for page in pages {
        let len = u32::try_from(page.len()).ok()?;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(page);
    }
    Some(out)
}

fn decode_multi_page(bytes: &[u8]) -> Option<Vec<Vec<u8>>> {
    if bytes.len() < 8 || &bytes[0..4] != MAGIC_MULTI_PAGE {
        return None;
    }
    let ver = u16::from_le_bytes([bytes[4], bytes[5]]);
    if ver != FORMAT_VER {
        return None;
    }
    let count = u16::from_le_bytes([bytes[6], bytes[7]]) as usize;
    if count == 0 {
        return None;
    }
    let mut offset = 8usize;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        if offset + 4 > bytes.len() {
            return None;
        }
        let len = u32::from_le_bytes(bytes[offset..offset + 4].try_into().ok()?) as usize;
        offset += 4;
        if offset + len > bytes.len() {
            return None;
        }
        out.push(bytes[offset..offset + len].to_vec());
        offset += len;
    }
    if offset != bytes.len() {
        return None;
    }
    Some(out)
}

// ──────────────────────────── 原子写盘与目录 LRU 清理 ────────────────────────────

pub(crate) fn write_file_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("缓存文件路径缺少父目录"))?;
    std::fs::create_dir_all(parent)?;
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("cache");
    let tmp = parent.join(format!(".tmp-{}-{seq}-{file_name}", std::process::id()));
    if let Err(err) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn touch_if_stale(path: &Path) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    let Ok(modified) = meta.modified() else {
        return;
    };
    let now = SystemTime::now();
    if now
        .duration_since(modified)
        .is_ok_and(|elapsed| elapsed >= TOUCH_INTERVAL)
        && let Ok(file) = std::fs::OpenOptions::new().write(true).open(path)
    {
        let _ = file.set_modified(now);
    }
}

fn collect_files_recursive(dir: &Path, out: &mut Vec<(PathBuf, u64, SystemTime)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            collect_files_recursive(&path, out);
        } else if meta.is_file() {
            let name = entry.file_name();
            if name.to_str().is_some_and(|s| s.starts_with(".tmp-")) {
                continue;
            }
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            out.push((path, meta.len(), mtime));
        }
    }
}

/// 将指定目录下所有缓存文件总大小按修改时间从旧到新裁剪至上限的 80%。
pub(crate) fn evict_dir_recursive_to_cap(dir: &Path, cap_bytes: u64) {
    let mut files = Vec::new();
    collect_files_recursive(dir, &mut files);
    let mut total: u64 = files.iter().map(|(_, len, _)| *len).sum();
    if total <= cap_bytes {
        return;
    }
    let target = cap_bytes.saturating_mul(80) / 100;
    files.sort_by_key(|(_, _, mtime)| *mtime);
    for (path, len, _) in files {
        if total <= target {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn sample_image(w: u32, h: u32, fill: [u8; 4]) -> Image {
        let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
        buf.as_chunks_mut::<4>().0.fill(fill);
        Image::from_premultiplied_rgba8(w, h, buf).unwrap()
    }

    #[test]
    fn raw_image_and_pack_roundtrip_exact_bytes() {
        let img1 = sample_image(12, 8, [10, 20, 30, 255]);
        let img2 = sample_image(6, 5, [40, 50, 60, 200]);

        let raw = encode_raw_image(&img1);
        let dec = decode_raw_image(&raw).unwrap();
        assert_eq!((dec.width(), dec.height()), (12, 8));
        assert_eq!(dec.as_premultiplied_rgba8(), img1.as_premultiplied_rgba8());

        let pack = encode_raw_pack(&[&img1, &img2]).unwrap();
        let dec_pack = decode_raw_pack(&pack).unwrap();
        assert_eq!(dec_pack.len(), 2);
        assert_eq!(
            dec_pack[0].as_premultiplied_rgba8(),
            img1.as_premultiplied_rgba8()
        );
        assert_eq!(
            dec_pack[1].as_premultiplied_rgba8(),
            img2.as_premultiplied_rgba8()
        );
    }

    #[test]
    fn multi_page_roundtrip_exact_bytes() {
        let pages = vec![vec![1, 2, 3, 4], vec![9, 8, 7]];
        let encoded = encode_multi_page(&pages).unwrap();
        assert_eq!(decode_multi_page(&encoded).unwrap(), pages);
    }

    #[tokio::test]
    async fn singleflight_coalesces_concurrent_requests_and_persists_to_disk() {
        let cache = Arc::new(DiskCardCache::ephemeral());
        let renders = Arc::new(AtomicUsize::new(0));

        let mut handles = Vec::new();
        for _ in 0..20 {
            let c = Arc::clone(&cache);
            let r = Arc::clone(&renders);
            handles.push(tokio::spawn(async move {
                c.get_or_render_single(CardCacheScope::Public, "help-card-key", || async move {
                    r.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    Ok(b"fake-png-payload".to_vec())
                })
                .await
                .unwrap()
            }));
        }

        for h in handles {
            assert_eq!(h.await.unwrap(), b"fake-png-payload");
        }
        assert_eq!(renders.load(Ordering::SeqCst), 1);

        // 二次独立请求直接命中硬盘，不触发渲染闭包。
        let hit = cache
            .get_or_render_single(CardCacheScope::Public, "help-card-key", || async {
                panic!("应命中硬盘缓存，不应重新渲染")
            })
            .await
            .unwrap();
        assert_eq!(hit, b"fake-png-payload");
    }

    #[test]
    fn evict_dir_removes_oldest_files_when_over_cap() {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("wuwann-evict-test-{seq}"));
        std::fs::create_dir_all(&dir).unwrap();

        let p1 = dir.join("a.card");
        let p2 = dir.join("b.card");
        let p3 = dir.join("c.card");
        write_file_atomic(&p1, &[1u8; 400]).unwrap();
        write_file_atomic(&p2, &[2u8; 400]).unwrap();
        write_file_atomic(&p3, &[3u8; 400]).unwrap();

        let base = SystemTime::now() - Duration::from_secs(600);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&p1)
            .unwrap()
            .set_modified(base)
            .unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&p2)
            .unwrap()
            .set_modified(base + Duration::from_secs(100))
            .unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&p3)
            .unwrap()
            .set_modified(base + Duration::from_secs(200))
            .unwrap();

        evict_dir_recursive_to_cap(&dir, 900);
        assert!(!p1.exists(), "最旧文件应被淘汰");
        assert!(!p2.exists(), "应清理至 80% 安全水位以下");
        assert!(p3.exists(), "最新文件应保留");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
