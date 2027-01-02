use std::{io::Cursor, sync::Arc, time::Duration};

use anyhow::{Result, anyhow, ensure};
use chrono::Utc;
use image::{ImageFormat, imageops::FilterType};
use nuono_plugin::{Bot, PluginAssets, PluginHttpClient, PluginTaskScope, RuntimeBotRoute};
use tokio::sync::{Mutex, Semaphore, oneshot};

use super::gallery_card::{GalleryCardData, GalleryCardItem, render_gallery_card};
use crate::{
    catalog::CatalogKind,
    database::{ArtworkBlob, ArtworkKind, SharedArtwork, WwRepository},
    graphics::CardRenderer,
    identity::NativeOwner,
};

/// 共享图库接收的原图大小上限（15 MiB）。
pub const MAX_INPUT_IMAGE_BYTES: usize = 15 * 1024 * 1024;
/// 共享图库落盘大小上限（与数据库约束保持一致，8 MiB）。
pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
/// 上传解码允许的最大原始边长（防止图片炸弹，同时放行 4K/8K 高清壁纸）。
const MAX_DECODE_DIMENSION: u32 = 12_000;
/// 超过该边长的共享图在入库前自动等比缩放，既满足渲染清晰度又显著减小落盘体积。
const AUTO_RESIZE_MAX_EDGE: u32 = 2560;
const AUTO_COMPRESS_JPEG_QUALITY: u8 = 90;
pub const MAX_UPLOAD_IMAGES: usize = 8;

#[derive(Debug)]
pub struct PreparedArtwork {
    pub blob: ArtworkBlob,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Default)]
pub struct ArtworkUploadProgress {
    pub artworks: Vec<SharedArtwork>,
    pub failed_images: Vec<usize>,
}

#[derive(Debug, Default)]
pub struct ArtworkCompressionProgress {
    pub processed: u64,
    pub compressed: u64,
    pub unchanged: u64,
    pub stale: u64,
    pub failed: u64,
    pub saved_bytes: u64,
    pub next_cursor: Option<String>,
}

#[derive(Clone)]
pub struct SharedArtworkService {
    repository: WwRepository,
    names: Option<Arc<crate::character_aliases::CharacterNameResolver>>,
    renderer: Option<Arc<CardRenderer>>,
    assets: PluginAssets,
    tasks: Arc<PluginTaskScope>,
    http: PluginHttpClient,
    operations: Arc<Semaphore>,
    compression: Arc<Mutex<()>>,
}

impl SharedArtworkService {
    /// Keep audit values bounded while retaining the full native identity in the registry.
    pub async fn actor_for_event(&self, event: &nuono_plugin::Event<'_>) -> Result<String> {
        let owner = self
            .repository
            .resolve_owner(&NativeOwner::from_event(event)?)
            .await?;
        owner.key().map(|id| id.to_string())
    }

    pub fn new(
        repository: WwRepository,
        assets: PluginAssets,
        tasks: Arc<PluginTaskScope>,
        http: PluginHttpClient,
    ) -> Self {
        Self {
            repository,
            names: None,
            renderer: None,
            assets,
            tasks,
            http,
            operations: Arc::new(Semaphore::new(2)),
            compression: Arc::new(Mutex::new(())),
        }
    }

    pub fn with_name_resolver(
        mut self,
        names: Arc<crate::character_aliases::CharacterNameResolver>,
    ) -> Self {
        self.names = Some(names);
        self
    }

    pub fn with_renderer(mut self, renderer: Arc<CardRenderer>) -> Self {
        self.renderer = Some(renderer);
        self
    }

    /// 解析角色中文名称与属性 ID，供图库总览卡与回复提示展示。
    pub fn character_meta(&self, character_id: i64) -> (String, u32) {
        if let Ok(id_u32) = u32::try_from(character_id)
            && let Some(label) = crate::artwork::traveler_pool_label(id_u32)
        {
            return (label.to_owned(), 5);
        }
        let catalog = self
            .renderer
            .as_ref()
            .map(|r| r.catalog())
            .or_else(|| crate::catalog::Catalog::bundled().ok());
        let Some(catalog) = catalog else {
            return (format!("角色 {character_id}"), 0);
        };
        let Ok(id_u32) = u32::try_from(character_id) else {
            return (format!("角色 {character_id}"), 0);
        };
        let Some(entry) = catalog.entry_for(CatalogKind::Character, id_u32) else {
            return (format!("角色 {character_id}"), 0);
        };
        let attr = entry
            .data
            .get("attributeId")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok())
            .or_else(|| {
                entry
                    .data
                    .get("attribute")
                    .and_then(|v| v.as_str())
                    .map(attribute_name_to_id)
            })
            .unwrap_or(0);
        (entry.name.clone(), attr)
    }

    pub async fn resolve_character(&self, query: &str) -> Result<Vec<u32>> {
        match &self.names {
            Some(names) => names.resolve(query).await,
            None => {
                crate::character_aliases::CharacterNameResolver::new(
                    self.repository.clone(),
                    crate::catalog::Catalog::bundled()?,
                )
                .with_task_scope(self.tasks.clone())
                .resolve(query)
                .await
            }
        }
    }

    /// 在插件渲染配额下解码、必要时等比缩放并自动压缩为 WebP / 高质量 JPEG 落盘。
    pub async fn prepare_bytes(&self, bytes: Vec<u8>) -> Result<PreparedArtwork> {
        self.tasks
            .render("shared-artwork-validate", move || normalize(bytes))
            .await
    }

    /// Installation precedes the database transaction. Unreferenced files are harmless if it fails.
    pub async fn install_prepared(&self, image: &PreparedArtwork) -> Result<()> {
        image.blob.validate()?;
        ensure!(
            image.bytes.len() as i64 == image.blob.bytes
                && crate::utils::digest(&image.bytes) == image.blob.sha256,
            "图片内容与摘要不一致"
        );
        let path = super::blob_path(&image.blob.sha256)?;
        match tokio::fs::symlink_metadata(self.assets.path(&path)?).await {
            Ok(metadata) => {
                ensure!(
                    metadata.is_file() && !metadata.file_type().is_symlink(),
                    "已有图片资产不是普通文件，无法自动修复"
                );
                // The filename is this validated payload's digest. Repair only this exact
                // content-addressed asset; bundled defaults retain missing-only installation.
                if self
                    .assets
                    .read(&path)
                    .await
                    .ok()
                    .is_none_or(|bytes| bytes.as_ref() != image.bytes)
                {
                    self.assets.replace(&path, &image.bytes).await?;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.assets.install(&path, &image.bytes).await?;
            }
            Err(error) => return Err(error.into()),
        }
        let installed = self.assets.read(&path).await?;
        ensure!(
            installed.as_ref() == image.bytes,
            "已有图片资产与摘要不一致"
        );
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upload(
        &self,
        bot: Bot,
        route: RuntimeBotRoute,
        message_id: Option<String>,
        kind: ArtworkKind,
        character_id: i64,
        sources: Vec<String>,
        actor: Option<String>,
    ) -> Result<ArtworkUploadProgress> {
        ensure!(character_id > 0, "角色 ID 必须大于 0");
        ensure!(
            !sources.is_empty() && sources.len() <= MAX_UPLOAD_IMAGES,
            "请在同一条上传命令中附上 1–8 张图片"
        );
        let service = self.clone();
        self.managed(Duration::from_secs(120), async move {
            let mut progress = ArtworkUploadProgress::default();
            let inbound_limit = nuono_plugin::media::MAX_IMAGE_BYTES.min(MAX_INPUT_IMAGE_BYTES);
            for (index, source) in sources.into_iter().enumerate() {
                let result = async {
                    let upload = bot
                        .read_inbound_image(
                            &route,
                            &source,
                            message_id.as_deref(),
                            &service.http,
                            inbound_limit,
                        )
                        .await?;
                    let prepared = service.prepare_bytes(upload.bytes).await?;
                    service.install_prepared(&prepared).await?;
                    service
                        .repository
                        .put_shared_artwork(
                            kind,
                            character_id,
                            &prepared.blob,
                            actor.as_deref(),
                            Utc::now(),
                        )
                        .await
                }
                .await;
                match result {
                    Ok(artwork) => progress.artworks.push(artwork),
                    Err(_) => {
                        // Do not log native sources or platform error bodies containing credentials.
                        tracing::warn!(image_index = index + 1, kind = %kind, character_id,
                            "共享图库上传未完成，可重试同一图片");
                        progress.failed_images.push(index + 1);
                    }
                }
            }
            Ok(progress)
        })
        .await
    }

    /// 按页码（从 1 开始）读取角色共享图库列表，单页最多返回 `page_size` 张。
    pub async fn list_page(
        &self,
        kind: ArtworkKind,
        character_id: i64,
        page: usize,
        page_size: usize,
    ) -> Result<(u64, usize, usize, Vec<SharedArtwork>)> {
        let page_size = page_size.clamp(1, 24);
        let total = self
            .repository
            .shared_artwork_count(kind, character_id)
            .await?;
        let total_pages = (total as usize).div_ceil(page_size).max(1);
        let current_page = page.clamp(1, total_pages);
        let offset = ((current_page - 1) * page_size) as u64;
        let records = self
            .repository
            .shared_artworks_offset_page(kind, character_id, offset, page_size as u64)
            .await?;
        Ok((total, current_page, total_pages, records))
    }

    /// 渲染单张 1200px 缩略图网格画廊总览卡，避免刷屏并直观展示编号与横竖方向。
    pub async fn render_gallery(
        &self,
        kind: ArtworkKind,
        character_id: i64,
        prefix: &str,
        page: usize,
        total_pages: usize,
        total_count: u64,
        page_size: usize,
        records: &[SharedArtwork],
    ) -> Result<Vec<u8>> {
        let (character_name, attribute_id) = self.character_meta(character_id);
        let start_index = (page.saturating_sub(1)) * page_size + 1;
        let mut items = Vec::with_capacity(records.len());
        for (offset, record) in records.iter().enumerate() {
            let raw_bytes = self.read(record).await.ok().map(|b| b.to_vec());
            items.push(GalleryCardItem {
                index: start_index + offset,
                id: record.id.clone(),
                width: record.blob.width,
                height: record.blob.height,
                bytes: record.blob.bytes,
                raw_bytes,
            });
        }
        let output = match self.renderer.as_ref() {
            Some(renderer) => renderer.image_output_settings().await?,
            None => nuono_plugin::image_output::ImageOutputSettings::default(),
        };
        let data = GalleryCardData {
            kind,
            character_name,
            attribute_id,
            prefix: prefix.to_owned(),
            page,
            total_pages,
            total_count,
            items,
        };
        self.tasks
            .render("shared-artwork-gallery-card", move || {
                render_gallery_card(&data, &output)
            })
            .await
    }

    async fn read(&self, artwork: &SharedArtwork) -> Result<Arc<[u8]>> {
        artwork.blob.validate()?;
        let bytes = self
            .assets
            .read(super::blob_path(&artwork.blob.sha256)?)
            .await?;
        ensure!(
            bytes.len() as i64 == artwork.blob.bytes
                && crate::utils::digest(&bytes) == artwork.blob.sha256,
            "图片资产损坏"
        );
        Ok(bytes)
    }

    pub async fn delete(&self, kind: ArtworkKind, character_id: i64, query: &str) -> Result<bool> {
        let Some(id) = self
            .repository
            .resolve_shared_artwork_id(kind, character_id, query)
            .await?
        else {
            return Ok(false);
        };
        self.repository
            .disable_shared_artwork(&id, Utc::now())
            .await
    }

    pub async fn delete_all(&self, kind: ArtworkKind, character_id: i64) -> Result<u64> {
        self.repository
            .disable_shared_artworks(kind, character_id, Utc::now())
            .await
    }

    /// One indexed page per run, so large galleries don't monopolize an instance.
    /// CAS prevents compression from undoing a concurrent delete/replacement.
    pub async fn compress(
        &self,
        kind: ArtworkKind,
        character_id: Option<i64>,
        after: Option<String>,
    ) -> Result<ArtworkCompressionProgress> {
        if let Some(after) = &after {
            ensure!(
                crate::utils::valid_digest(after),
                "压缩游标必须是完整图片编号"
            );
        }
        let service = self.clone();
        self.managed(Duration::from_secs(120), async move {
            let _guard = service
                .compression
                .try_lock()
                .map_err(|_| anyhow!("已有图片压缩任务在运行"))?;
            let records = match character_id {
                Some(id) => {
                    service
                        .repository
                        .shared_artworks_page(kind, id, after.as_deref(), 33)
                        .await?
                }
                None => {
                    service
                        .repository
                        .shared_artworks_global_page(kind, after.as_deref(), 33)
                        .await?
                }
            };
            let mut progress = ArtworkCompressionProgress::default();
            if records.len() > 32 {
                progress.next_cursor = Some(records[31].id.clone());
            }
            for record in records.into_iter().take(32) {
                progress.processed += 1;
                let result = service.compress_one(&record).await;
                match result {
                    Ok(Some((saved, true))) => {
                        progress.compressed += 1;
                        progress.saved_bytes += saved;
                    }
                    Ok(Some((_, false))) => progress.stale += 1,
                    Ok(None) => progress.unchanged += 1,
                    Err(_) => progress.failed += 1,
                }
            }
            Ok(progress)
        })
        .await
    }

    async fn compress_one(&self, record: &SharedArtwork) -> Result<Option<(u64, bool)>> {
        let bytes = self.read(record).await?;
        let prepared = self
            .tasks
            .render("shared-artwork-compress", move || normalize(bytes.to_vec()))
            .await?;
        if prepared.blob.bytes >= record.blob.bytes {
            return Ok(None);
        }
        self.install_prepared(&prepared).await?;
        let replaced = self
            .repository
            .replace_shared_artwork_blob(record, &prepared.blob, Utc::now())
            .await?;
        Ok(Some((
            (record.blob.bytes - prepared.blob.bytes) as u64,
            replaced,
        )))
    }

    async fn managed<T: Send + 'static>(
        &self,
        timeout: Duration,
        operation: impl std::future::Future<Output = Result<T>> + Send + 'static,
    ) -> Result<T> {
        let permit = self
            .operations
            .clone()
            .try_acquire_owned()
            .map_err(|_| anyhow!("图库任务繁忙，请稍后重试"))?;
        let (mut send, receive) = oneshot::channel();
        ensure!(
            self.tasks
                .try_spawn("shared-artwork-operation", async move {
                    let _permit = permit;
                    let result = tokio::select! {
                        _ = send.closed() => return,
                        result = tokio::time::timeout(timeout, operation) => match result {
                            Ok(result) => result,
                            Err(_) => Err(anyhow!("图库任务超时；已提交的图片保留，可重试")),
                        },
                    };
                    let _ = send.send(result);
                }),
            "鸣潮插件已停用，图库任务未启动"
        );
        receive
            .await
            .map_err(|_| anyhow!("图库任务已停止；已提交的图片保留"))?
    }
}

fn attribute_name_to_id(name: &str) -> u32 {
    match name.trim() {
        "冷凝" => 1,
        "热熔" => 2,
        "导电" => 3,
        "气动" => 4,
        "衍射" => 5,
        "湮灭" => 6,
        _ => 0,
    }
}

fn decode_artwork_image(bytes: &[u8]) -> Result<image::DynamicImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DECODE_DIMENSION);
    limits.max_image_height = Some(MAX_DECODE_DIMENSION);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader.decode()?)
}

fn has_transparency(image: &image::DynamicImage) -> bool {
    if !image.color().has_alpha() {
        return false;
    }
    image.to_rgba8().pixels().any(|pixel| pixel.0[3] < u8::MAX)
}

fn encode_webp(image: &image::DynamicImage) -> Result<Vec<u8>> {
    let mut output = Cursor::new(Vec::new());
    image.write_to(&mut output, ImageFormat::WebP)?;
    Ok(output.into_inner())
}

fn encode_jpeg(image: &image::DynamicImage, quality: u8) -> Result<Vec<u8>> {
    let rgb = image.to_rgb8();
    let mut output = Cursor::new(Vec::new());
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut output, quality);
    encoder.encode(
        rgb.as_raw(),
        rgb.width(),
        rgb.height(),
        image::ExtendedColorType::Rgb8,
    )?;
    Ok(output.into_inner())
}

/// 校验并自动压缩共享图：
/// - 接收上限放宽到 15 MiB，超大分辨率自动等比缩放到长边 2560；
/// - 优先自动转为 WebP，非透明图片同时对比高质量 JPEG 取更小体积，确保落盘满足 8 MiB / 4096 约束。
fn normalize(original_bytes: Vec<u8>) -> Result<PreparedArtwork> {
    ensure!(
        !original_bytes.is_empty() && original_bytes.len() <= MAX_INPUT_IMAGE_BYTES,
        "图片大小不能超过 15 MiB"
    );
    let format = image::guess_format(&original_bytes)?;
    ensure!(
        matches!(
            format,
            ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif
        ),
        "只支持 PNG、JPEG、WebP 或 GIF 图片"
    );
    let decoded = decode_artwork_image(&original_bytes)?;
    let resized = decoded.width() > AUTO_RESIZE_MAX_EDGE || decoded.height() > AUTO_RESIZE_MAX_EDGE;
    let mut image = if resized {
        decoded.resize(
            AUTO_RESIZE_MAX_EDGE,
            AUTO_RESIZE_MAX_EDGE,
            FilterType::Lanczos3,
        )
    } else {
        decoded
    };
    let transparent = has_transparency(&image);

    // 未缩放且原本就在落盘体积上限内的非 GIF 图，纳入候选集合避免压缩后反而变大。
    let mut best: Option<(Vec<u8>, &'static str)> =
        if !resized && format != ImageFormat::Gif && original_bytes.len() <= MAX_IMAGE_BYTES {
            let media_type = match format {
                ImageFormat::Png => "image/png",
                ImageFormat::Jpeg => "image/jpeg",
                ImageFormat::WebP => "image/webp",
                _ => unreachable!(),
            };
            Some((original_bytes, media_type))
        } else {
            None
        };

    fn consider(
        best: &mut Option<(Vec<u8>, &'static str)>,
        bytes: Vec<u8>,
        media_type: &'static str,
    ) {
        if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
            return;
        }
        let better = best
            .as_ref()
            .is_none_or(|(current, _)| bytes.len() < current.len());
        if better {
            *best = Some((bytes, media_type));
        }
    }

    if let Ok(webp) = encode_webp(&image) {
        consider(&mut best, webp, "image/webp");
    }
    if !transparent && let Ok(jpeg) = encode_jpeg(&image, AUTO_COMPRESS_JPEG_QUALITY) {
        consider(&mut best, jpeg, "image/jpeg");
    }

    // 极端情况下（例如高噪点超大透明图无损 WebP 仍超过 8 MiB），继续降采样一次确保可顺利保存。
    if best.is_none() {
        image = image.resize(1920, 1920, FilterType::Lanczos3);
        if let Ok(webp) = encode_webp(&image) {
            consider(&mut best, webp, "image/webp");
        }
        if !transparent && let Ok(jpeg) = encode_jpeg(&image, 85) {
            consider(&mut best, jpeg, "image/jpeg");
        }
    }

    let (bytes, media_type) = best.ok_or_else(|| anyhow!("图片压缩后仍超过 8 MiB 上限"))?;
    let blob = ArtworkBlob {
        sha256: crate::utils::digest(&bytes),
        bytes: bytes.len() as i64,
        width: i64::from(image.width()),
        height: i64::from(image.height()),
        media_type: media_type.into(),
    };
    blob.validate()?;
    Ok(PreparedArtwork { blob, bytes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, Rgba, RgbaImage};

    #[test]
    fn validates_and_auto_compresses_supported_formats() {
        let source =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(31, 19, Rgba([30, 50, 80, 255])));
        for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP] {
            let mut output = Cursor::new(Vec::new());
            source.to_rgb8().write_to(&mut output, format).unwrap();
            let bytes = output.into_inner();
            let normalized = normalize(bytes.clone()).unwrap();
            assert!(normalized.bytes.len() <= bytes.len());
            assert_eq!((normalized.blob.width, normalized.blob.height), (31, 19));
        }
        assert!(normalize(vec![]).is_err());
        assert!(normalize(b"not an image".to_vec()).is_err());
        assert!(normalize(vec![0; MAX_INPUT_IMAGE_BYTES + 1]).is_err());
    }

    #[test]
    fn gif_and_oversized_dimensions_are_auto_normalized() {
        let mut bytes = Vec::new();
        {
            let mut gif = image::codecs::gif::GifEncoder::new(&mut bytes);
            for color in [Rgba([255, 0, 0, 255]), Rgba([0, 255, 0, 255])] {
                gif.encode_frame(image::Frame::new(RgbaImage::from_pixel(17, 13, color)))
                    .unwrap();
            }
        }
        let normalized = normalize(bytes).unwrap();
        assert!(matches!(
            normalized.blob.media_type.as_str(),
            "image/webp" | "image/jpeg"
        ));
        assert_eq!((normalized.blob.width, normalized.blob.height), (17, 13));

        // 超过 4096 边长的高清图会自动等比缩放至 2560 以内，不再直接拒收。
        let wide = crate::graphics::encode_png(RgbaImage::new(4097, 2048)).unwrap();
        let normalized_wide = normalize(wide).unwrap();
        assert!(normalized_wide.blob.width <= AUTO_RESIZE_MAX_EDGE as i64);
        assert!(normalized_wide.blob.height <= AUTO_RESIZE_MAX_EDGE as i64);
    }
}
