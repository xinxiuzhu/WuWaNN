//! 角色立绘与共享图库加载器：优先读取玩家自定义共享立绘，回退至外置受管目录 `resources/role_pile/`。
//!
//! 角色立绘不再静态编入二进制，而是由启动后台同步或库街区刷新按需写入 `data/wuwann/resources/role_pile/`，
//! 新版本角色零改代码即可自动生效。

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use anyhow::{Result, anyhow, ensure};
use image::RgbaImage;
use nuono_plugin::{PluginAssets, PluginTaskScope};
use sha2::{Digest, Sha256};

use crate::database::{ArtworkBlob, ArtworkKind, WwRepository};

type Frame = (String, Arc<RgbaImage>);

pub(crate) struct ArtworkStore {
    assets: Option<PluginAssets>,
    repository: Option<WwRepository>,
    tasks: Arc<PluginTaskScope>,
    cache: Arc<Mutex<VecDeque<Frame>>>,
}

impl ArtworkStore {
    pub fn new(assets: Option<PluginAssets>, tasks: Arc<PluginTaskScope>) -> Result<Self> {
        Ok(Self {
            assets,
            repository: None,
            tasks,
            cache: Arc::new(Mutex::new(VecDeque::new())),
        })
    }

    pub fn with_shared_assets(
        repository: WwRepository,
        assets: PluginAssets,
        tasks: Arc<PluginTaskScope>,
    ) -> Result<Self> {
        let mut store = Self::new(Some(assets), tasks)?;
        store.repository = Some(repository);
        Ok(store)
    }

    /// 读取角色立绘（优先共享图库中的自定义图，缺失时回退至本地已同步官方立绘）。
    pub async fn prepare(&self, id: u32) -> Result<Arc<RgbaImage>> {
        if let Some(frame) = self.prepare_shared(ArtworkKind::Stamina, id).await? {
            return Ok(frame);
        }
        self.prepare_default(ArtworkKind::Stamina, id).await
    }

    /// 读取玩家上传的角色面板自定义全出血竖图。
    pub async fn prepare_panel(&self, id: u32) -> Result<Option<Arc<RgbaImage>>> {
        self.prepare_shared(ArtworkKind::Panel, id).await
    }

    /// 从该类型全部已上传的共享图库中随机读取一张图片（图库为空时返回 `None`）。
    pub async fn prepare_random_shared(&self, kind: ArtworkKind) -> Result<Option<Arc<RgbaImage>>> {
        let Some(repository) = &self.repository else {
            return Ok(None);
        };
        let assets = self
            .assets
            .as_ref()
            .ok_or_else(|| anyhow!("共享图片存储尚未初始化"))?;
        // 计数与偏移查询分两步执行，若并发删除导致偏移错位则重试一次。
        for _ in 0..2 {
            let count = repository.shared_artwork_global_count(kind).await?;
            if count == 0 {
                return Ok(None);
            }
            let offset = (uuid::Uuid::new_v4().as_u128() % u128::from(count)) as u64;
            if let Some(record) = repository.shared_artwork_global_at(kind, offset).await? {
                record.blob.validate()?;
                let bytes = assets
                    .read(format!("shared/{}.img", record.blob.sha256))
                    .await?;
                return self.decode(kind, bytes, Some(record.blob)).await.map(Some);
            }
        }
        Err(anyhow!("共享图库在选择图片时发生变化"))
    }

    /// 读取外置受管资源目录中的官方角色立绘（`resources/role_pile/role_pile_{id}.{png,webp}`）。
    pub async fn prepare_default(&self, kind: ArtworkKind, id: u32) -> Result<Arc<RgbaImage>> {
        let assets = self
            .assets
            .as_ref()
            .ok_or_else(|| anyhow!("外置角色立绘目录未挂载"))?;
        let candidates = [
            format!("resources/role_pile/role_pile_{id}.png"),
            format!("resources/role_pile/role_pile_{id}.webp"),
        ];
        for key in candidates {
            if let Ok(bytes) = assets.read(&key).await
                && !bytes.is_empty()
                && bytes.len() <= 8 * 1024 * 1024
            {
                return self.decode(kind, bytes, None).await;
            }
        }
        Err(anyhow!("角色 {id} 立绘尚未同步到本地资源目录"))
    }

    async fn prepare_shared(&self, kind: ArtworkKind, id: u32) -> Result<Option<Arc<RgbaImage>>> {
        let Some(repository) = &self.repository else {
            return Ok(None);
        };
        let assets = self
            .assets
            .as_ref()
            .ok_or_else(|| anyhow!("共享图片存储尚未初始化"))?;
        // 计数与偏移查询分两步执行，若并发删除导致偏移错位则重试一次。
        for _ in 0..2 {
            let count = repository.shared_artwork_count(kind, i64::from(id)).await?;
            if count == 0 {
                return Ok(None);
            }
            let offset = (uuid::Uuid::new_v4().as_u128() % u128::from(count)) as u64;
            if let Some(record) = repository
                .shared_artwork_at(kind, i64::from(id), offset)
                .await?
            {
                record.blob.validate()?;
                let bytes = assets
                    .read(format!("shared/{}.img", record.blob.sha256))
                    .await?;
                return self.decode(kind, bytes, Some(record.blob)).await.map(Some);
            }
        }
        Err(anyhow!("共享图库在选择图片时发生变化"))
    }

    async fn decode(
        &self,
        kind: ArtworkKind,
        bytes: Arc<[u8]>,
        expected: Option<ArtworkBlob>,
    ) -> Result<Arc<RgbaImage>> {
        let cache = self.cache.clone();
        self.tasks
            .render("character-artwork", move || {
                ensure!(
                    !bytes.is_empty() && bytes.len() <= 8 * 1024 * 1024,
                    "图片大小超出限制"
                );
                let hash = format!("{:x}", Sha256::digest(&bytes));
                if let Some(expected) = &expected {
                    ensure!(
                        bytes.len() as i64 == expected.bytes && hash == expected.sha256,
                        "共享图片长度或内容摘要不匹配"
                    );
                    let media_type = match image::guess_format(&bytes)? {
                        image::ImageFormat::Png => "image/png",
                        image::ImageFormat::Jpeg => "image/jpeg",
                        image::ImageFormat::WebP => "image/webp",
                        _ => return Err(anyhow!("共享图片编码不受支持")),
                    };
                    ensure!(
                        media_type == expected.media_type,
                        "共享图片编码与记录不匹配"
                    );
                }
                let dimensions = expected.as_ref().map_or_else(
                    || "role_pile".into(),
                    |blob| format!("{}x{}", blob.width, blob.height),
                );
                let key = format!("{kind}:{hash}:{dimensions}");
                {
                    let mut cache = cache.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(index) = cache.iter().position(|(stored, _)| stored == &key) {
                        let entry = cache.remove(index).expect("已定位的缓存下标必然有效");
                        let frame = entry.1.clone();
                        cache.push_back(entry);
                        return Ok(frame);
                    }
                }
                let source = crate::graphics::decode_image(&bytes)?;
                if let Some(expected) = &expected {
                    ensure!(
                        i64::from(source.width()) == expected.width
                            && i64::from(source.height()) == expected.height,
                        "共享图片尺寸与记录不匹配"
                    );
                }
                let frame = Arc::new(match kind {
                    // 面板立绘适配 9:16 高清竖框，保留原始宽高比（最高 1080×1920）不裁切不压扁。
                    ArtworkKind::Panel => source.thumbnail(1080, 1920).to_rgba8(),
                    // 体力壁纸适配 1600×1080 宽幅布局，保留原始宽高比最高 1920×1200。
                    ArtworkKind::Stamina => source.thumbnail(1920, 1200).to_rgba8(),
                });
                let mut cache = cache.lock().unwrap_or_else(|p| p.into_inner());
                if let Some((_, existing)) = cache.iter().find(|(stored, _)| stored == &key) {
                    return Ok(existing.clone());
                }
                while cache.len() >= 8 {
                    cache.pop_front();
                }
                cache.push_back((key, frame.clone()));
                Ok(frame)
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn prepare_default_reads_external_role_pile_and_enforces_lru_cache() {
        let root = std::env::temp_dir().join(format!("ww-role-pile-test-{}", uuid::Uuid::new_v4()));
        let assets = PluginAssets::new(&root, nuono_plugin::PluginHttpClient::new());
        let tasks = Arc::new(PluginTaskScope::new("role-pile-artwork-test"));
        let store = ArtworkStore::new(Some(assets.clone()), tasks.clone()).unwrap();

        for idx in 0u32..10 {
            let role_id = 1300 + idx;
            let bytes = crate::graphics::encode_png(RgbaImage::from_pixel(
                32,
                32,
                image::Rgba([idx as u8 * 20, 80, 160, 255]),
            ))
            .unwrap();
            assets
                .replace(
                    format!("resources/role_pile/role_pile_{role_id}.png"),
                    &bytes,
                )
                .await
                .unwrap();
        }

        let first = store
            .prepare_default(ArtworkKind::Panel, 1300)
            .await
            .unwrap();
        let cached = store
            .prepare_default(ArtworkKind::Panel, 1300)
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&first, &cached));

        for idx in 1u32..10 {
            store
                .prepare_default(ArtworkKind::Panel, 1300 + idx)
                .await
                .unwrap();
        }
        assert_eq!(store.cache.lock().unwrap().len(), 8);
        assert!(
            store
                .prepare_default(ArtworkKind::Panel, 9999)
                .await
                .is_err()
        );

        tasks.shutdown().await;
        assert!(
            store
                .prepare_default(ArtworkKind::Panel, 1300)
                .await
                .is_err()
        );
        let _ = tokio::fs::remove_dir_all(root).await;
    }

    #[tokio::test]
    #[ignore = "requires SQLite test backend or isolated PostgreSQL"]
    async fn shared_artwork_overrides_external_role_pile_while_prepare_default_bypasses_it() {
        let host = nuono_storage::test_support::test_db(4).await;
        let db = crate::database::compact_catalog::test_database(host.clone());
        crate::database::register_test_storage(&host).await;
        let repo = WwRepository::new(db);
        let root = std::env::temp_dir().join(format!(
            "ww-default-shared-artwork-{}",
            uuid::Uuid::new_v4()
        ));
        let assets = PluginAssets::new(&root, nuono_plugin::PluginHttpClient::new());
        let tasks = Arc::new(PluginTaskScope::new("default-shared-artwork-test"));
        let store =
            ArtworkStore::with_shared_assets(repo.clone(), assets.clone(), tasks.clone()).unwrap();

        let default_color = image::Rgba([20, 40, 220, 255]);
        let default_bytes =
            crate::graphics::encode_png(RgbaImage::from_pixel(16, 16, default_color)).unwrap();
        assets
            .replace("resources/role_pile/role_pile_1311.png", &default_bytes)
            .await
            .unwrap();

        let shared_color = image::Rgba([250, 5, 245, 255]);
        let shared_bytes =
            crate::graphics::encode_png(RgbaImage::from_pixel(16, 16, shared_color)).unwrap();
        let blob = ArtworkBlob {
            sha256: format!("{:x}", Sha256::digest(&shared_bytes)),
            bytes: shared_bytes.len() as i64,
            width: 16,
            height: 16,
            media_type: "image/png".into(),
        };
        assets
            .install(format!("shared/{}.img", blob.sha256), &shared_bytes)
            .await
            .unwrap();
        repo.put_shared_artwork(ArtworkKind::Stamina, 1311, &blob, None, chrono::Utc::now())
            .await
            .unwrap();

        let explicit = store.prepare(1311).await.unwrap();
        assert!(explicit.pixels().all(|pixel| *pixel == shared_color));
        let fallback = store
            .prepare_default(ArtworkKind::Stamina, 1311)
            .await
            .unwrap();
        assert!(fallback.pixels().all(|pixel| *pixel == default_color));

        tasks.shutdown().await;
        let _ = tokio::fs::remove_dir_all(root).await;
        host.shutdown().await.unwrap();
    }
}
