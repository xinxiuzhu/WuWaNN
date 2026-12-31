use std::{io::Cursor, sync::Arc, time::Duration};

use anyhow::{Result, anyhow, ensure};
use chrono::Utc;
use image::{ImageFormat, imageops::FilterType};
use nuono_plugin::{Bot, PluginAssets, PluginHttpClient, PluginTaskScope, RuntimeBotRoute};
use tokio::sync::{Mutex, Semaphore, oneshot};

use crate::{
    database::{ArtworkBlob, ArtworkKind, SharedArtwork, WwRepository},
    identity::NativeOwner,
};

pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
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

    /// Decode under the plugin's render quota. Filename/MIME hints are never trusted.
    /// Animated GIF inputs become their first frame in PNG; other formats retain their bytes.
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
            for (index, source) in sources.into_iter().enumerate() {
                let result = async {
                    let upload = bot
                        .read_inbound_image(
                            &route,
                            &source,
                            message_id.as_deref(),
                            &service.http,
                            MAX_IMAGE_BYTES,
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

    pub async fn list(
        &self,
        kind: ArtworkKind,
        character_id: i64,
        after: Option<&str>,
    ) -> Result<(u64, Vec<SharedArtwork>)> {
        if let Some(after) = after {
            ensure!(
                crate::utils::valid_digest(after),
                "翻页游标必须是完整图片编号"
            );
        }
        Ok((
            self.repository
                .shared_artwork_count(kind, character_id)
                .await?,
            self.repository
                .shared_artworks_page(kind, character_id, after, 6)
                .await?,
        ))
    }

    pub async fn thumbnail(&self, artwork: &SharedArtwork) -> Result<Vec<u8>> {
        let bytes = self.read(artwork).await?;
        self.tasks
            .render("shared-artwork-thumbnail", move || {
                let image = crate::graphics::decode_image(&bytes)?;
                crate::graphics::encode_png(image.resize(480, 320, FilterType::Lanczos3).to_rgba8())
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
            .render("shared-artwork-compress", move || {
                let image = crate::graphics::decode_image(&bytes)?;
                let mut output = Cursor::new(Vec::new());
                image.write_to(&mut output, ImageFormat::WebP)?;
                normalize(output.into_inner())
            })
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

fn normalize(mut bytes: Vec<u8>) -> Result<PreparedArtwork> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES,
        "图片大小不能超过 8 MiB"
    );
    let format = image::guess_format(&bytes)?;
    ensure!(
        matches!(
            format,
            ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif
        ),
        "只支持 PNG、JPEG、WebP 或 GIF 图片"
    );
    let decoded = crate::graphics::decode_image(&bytes)?;
    let media_type = if format == ImageFormat::Gif {
        bytes = crate::graphics::encode_png(decoded.to_rgba8())?;
        "image/png"
    } else {
        match format {
            ImageFormat::Png => "image/png",
            ImageFormat::Jpeg => "image/jpeg",
            ImageFormat::WebP => "image/webp",
            _ => unreachable!(),
        }
    };
    let blob = ArtworkBlob {
        sha256: crate::utils::digest(&bytes),
        bytes: bytes.len() as i64,
        width: i64::from(decoded.width()),
        height: i64::from(decoded.height()),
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
    fn validates_actual_format_and_preserves_jpeg_png_webp_bytes() {
        let source =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(31, 19, Rgba([30, 50, 80, 255])));
        for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP] {
            let mut output = Cursor::new(Vec::new());
            source.to_rgb8().write_to(&mut output, format).unwrap();
            let bytes = output.into_inner();
            let normalized = normalize(bytes.clone()).unwrap();
            assert_eq!(normalized.bytes, bytes);
            assert_eq!((normalized.blob.width, normalized.blob.height), (31, 19));
        }
        assert!(normalize(vec![]).is_err());
        assert!(normalize(b"not an image".to_vec()).is_err());
        assert!(normalize(vec![0; MAX_IMAGE_BYTES + 1]).is_err());
    }

    #[test]
    fn gif_first_frame_becomes_png_and_huge_dimensions_are_rejected() {
        let mut bytes = Vec::new();
        {
            let mut gif = image::codecs::gif::GifEncoder::new(&mut bytes);
            for color in [Rgba([255, 0, 0, 255]), Rgba([0, 255, 0, 255])] {
                gif.encode_frame(image::Frame::new(RgbaImage::from_pixel(17, 13, color)))
                    .unwrap();
            }
        }
        let normalized = normalize(bytes).unwrap();
        assert_eq!(normalized.blob.media_type, "image/png");
        assert_eq!(
            crate::graphics::decode_image(&normalized.bytes)
                .unwrap()
                .to_rgba8()
                .get_pixel(0, 0),
            &Rgba([255, 0, 0, 255])
        );
        let huge = crate::graphics::encode_png(RgbaImage::new(4097, 1)).unwrap();
        assert!(normalize(huge).is_err());
    }
}
