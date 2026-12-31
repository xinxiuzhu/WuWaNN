//! 鸣潮卡片绘图核心基础设施：负责渲染上下文、受管素材懒加载、编码工具与各业务域渲染子模块编排。

#[path = "../panel_icons/mod.rs"]
pub(crate) mod panel_icons;

mod account;
mod challenge;
mod charinfo;
mod daily;
mod media;
mod public;
mod rank;

pub use charinfo::PanelPlayerProfile;

use std::{
    collections::BTreeMap,
    io::Cursor,
    sync::{Arc, Mutex},
    time::Instant,
};

use anyhow::{Context, Result, ensure};
use image::{DynamicImage, ImageFormat, RgbaImage};
use nuono_plugin::{
    ImageOutputFormat, ImageOutputSettings, PluginAssets, PluginConfigHandle, PluginContext,
    PluginHttpClient, PluginTaskScope,
};
use tokio::sync::OnceCell;

use crate::database::WwRepository;

pub const DAILY_CARD_WIDTH: u32 = 1600;
pub const DAILY_CARD_HEIGHT: u32 = 1080;
pub const DAILY_CARDS_PER_PAGE: usize = 3;

/// 插件级出图格式配置键名（`follow` / `png` / `jpeg`）。
pub(crate) const CONFIG_IMAGE_OUTPUT_FORMAT: &str = "image_output_format";
/// 插件级 JPEG 压缩质量配置键名（1-100）。
pub(crate) const CONFIG_IMAGE_JPEG_QUALITY: &str = "image_jpeg_quality";
/// 插件单独指定 JPEG 时的默认压缩质量。
pub(crate) const DEFAULT_PLUGIN_JPEG_QUALITY: u8 = 85;

pub type CardRendererHandle = Arc<Mutex<Option<Arc<CardRenderer>>>>;

#[derive(Clone)]
enum CardAssetSource {
    Managed(PluginAssets),
    Bundled,
}

impl CardAssetSource {
    async fn load(&self, tasks: Arc<PluginTaskScope>) -> Result<CardAssets> {
        match self {
            Self::Managed(store) => {
                let panel_ui = panel_icons::PanelUi::load(store, &tasks).await?;
                Ok(CardAssets { panel_ui })
            }
            Self::Bundled => tasks.render("card-assets", CardAssets::bundled).await,
        }
    }
}

/// 官方库街区 Wiki 分类图标目录的内存短期缓存（目录编号 -> `(抓取时刻, 名称 -> 官方图片 URL)`）。
type WikiIconIndexCache = Arc<Mutex<BTreeMap<String, (Instant, BTreeMap<String, String>)>>>;

pub struct CardRenderer {
    tasks: Arc<PluginTaskScope>,
    assets: Arc<OnceCell<Arc<CardAssets>>>,
    asset_source: CardAssetSource,
    data: crate::utils::hot_data::RuntimeData,
    store: Option<PluginAssets>,
    http: Option<PluginHttpClient>,
    api_base: crate::integrations::kuro::KuroApiBaseResolver,
    artwork: Arc<crate::artwork::ArtworkStore>,
    config: Mutex<Option<PluginConfigHandle>>,
    wiki_cache: Arc<Mutex<crate::render::page::PageCache>>,
    wiki_icon_index: WikiIconIndexCache,
    card_cache: Arc<crate::render::disk_cache::DiskCardCache>,
}

impl CardRenderer {
    /// 首次绘图时按需初始化共享美术素材，由插件任务作用域托管生命周期，避免取消调用引发重复解码；
    /// 初始化失败时不污染缓存，修复受管素材后可自动重试。
    pub(super) async fn card_assets(&self) -> Result<Arc<CardAssets>> {
        ensure!(!self.tasks.is_closed(), "插件已停用，不能加载绘图素材");
        if let Some(assets) = self.assets.get() {
            return Ok(assets.clone());
        }
        let assets = self.assets.clone();
        let source = self.asset_source.clone();
        let tasks = self.tasks.clone();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        ensure!(
            self.tasks.try_spawn("card-assets-init", async move {
                let result = assets
                    .get_or_try_init(|| async { source.load(tasks).await.map(Arc::new) })
                    .await
                    .cloned();
                let _ = sender.send(result);
            }),
            "插件已停用，不能初始化绘图素材"
        );
        let assets = receiver
            .await
            .context("插件已停用，绘图素材初始化已取消")??;
        ensure!(!self.tasks.is_closed(), "插件已停用，绘图素材初始化已取消");
        Ok(assets)
    }

    /// 读取当前生效的卡片输出格式与压缩质量：插件显式指定 PNG/JPEG 时优先采用插件配置，否则跟随宿主全局设置。
    pub async fn image_output_settings(&self) -> Result<ImageOutputSettings> {
        let config = self
            .config
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(handle) = config {
            let snapshot = handle.snapshot();
            if let Some(overridden) = resolve_plugin_image_output(&snapshot) {
                return Ok(overridden);
            }
        }
        self.tasks.image_output_settings().await
    }

    pub fn runtime_data(&self) -> crate::utils::hot_data::RuntimeData {
        self.data.clone()
    }

    pub fn catalog(&self) -> Arc<crate::catalog::Catalog> {
        self.data.catalog()
    }

    pub fn scoring_archive(&self) -> Arc<crate::charinfo::scoring::ScoringArchive> {
        self.data.scoring()
    }

    pub fn team_configuration_support(&self) -> crate::charinfo::damage::TeamConfigurationSupport {
        self.data.damage().team_configuration_support()
    }

    /// 原子热重载静态目录、评分权重、伤害与队友规则，并清空全部公共/个人硬盘成品缓存与图鉴页缓存。
    pub async fn reload_runtime_data(&self) -> Result<crate::utils::hot_data::ReloadReport> {
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用，无法执行热重载");
        let report = self.data.reload(&self.tasks).await?;
        self.wiki_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        self.card_cache.invalidate_all();
        Ok(report)
    }

    /// 返回当前生效运行期数据的规模、版本摘要与外部覆盖文件清单。
    pub fn runtime_data_status(&self) -> crate::utils::hot_data::DataStatusReport {
        self.data.status()
    }

    /// 公共图鉴缓存使用统计（缓存页数、字节数与命中次数）。
    pub fn wiki_cache_usage(&self) -> (usize, usize, u64) {
        self.wiki_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .usage()
    }

    /// 绑定宿主共享配置句柄，确保单次绘图读取一致的配置快照。
    pub fn with_config(self: Arc<Self>, handle: PluginConfigHandle) -> Arc<Self> {
        *self.config.lock().unwrap_or_else(|p| p.into_inner()) = Some(handle);
        self
    }

    /// 插件加载时准备计算档案，图像与字体在首次绘图时初始化并共享。
    pub async fn load(context: &PluginContext) -> Result<Arc<Self>> {
        let data = crate::utils::hot_data::RuntimeData::load(context).await?;
        let api_base = crate::integrations::kuro::KuroApiBaseResolver::new(Some(
            crate::integrations::kuro::KuroheadBusClient::from_context(context),
        ));
        Self::load_with_runtime_data(context, data, api_base).await
    }

    pub async fn load_with_runtime_data(
        context: &PluginContext,
        data: crate::utils::hot_data::RuntimeData,
        api_base: crate::integrations::kuro::KuroApiBaseResolver,
    ) -> Result<Arc<Self>> {
        let cache_root = context.data_dir().join("render_cache");
        crate::render::disk_cache::configure_template_cache_root(Some(cache_root.clone()));
        Ok(Arc::new(Self {
            store: Some(context.assets().clone()),
            http: Some(context.http().clone()),
            api_base,
            tasks: context.tasks().clone(),
            assets: Arc::new(OnceCell::new()),
            asset_source: CardAssetSource::Managed(context.assets().clone()),
            data,
            config: Mutex::new(Some(context.config_handle().clone())),
            wiki_cache: Arc::new(Mutex::new(crate::render::page::PageCache::in_dir(
                cache_root.join("wiki"),
            ))),
            wiki_icon_index: Arc::new(Mutex::new(BTreeMap::new())),
            card_cache: Arc::new(crate::render::disk_cache::DiskCardCache::persistent(
                cache_root,
            )),
            artwork: Arc::new(crate::artwork::ArtworkStore::with_shared_assets(
                WwRepository::new(context.db().clone()),
                context.assets().clone(),
                context.tasks().clone(),
            )?),
        }))
    }

    /// 单元测试和独立出图示例使用，无需数据库。
    pub async fn bundled() -> Result<Arc<Self>> {
        let tasks = Arc::new(PluginTaskScope::new("wuwann"));
        Self::bundled_with_task_scope(tasks).await
    }

    /// 使用调用方生命周期和渲染配额构造内置离线渲染器。
    pub async fn bundled_with_task_scope(tasks: Arc<PluginTaskScope>) -> Result<Arc<Self>> {
        let data = tasks
            .render(
                "card-archives",
                crate::utils::hot_data::RuntimeData::bundled,
            )
            .await?;
        Ok(Arc::new(Self {
            artwork: Arc::new(crate::artwork::ArtworkStore::new(None, tasks.clone())?),
            store: None,
            http: None,
            api_base: crate::integrations::kuro::KuroApiBaseResolver::default(),
            config: Mutex::new(None),
            tasks,
            assets: Arc::new(OnceCell::new()),
            asset_source: CardAssetSource::Bundled,
            data,
            wiki_cache: Arc::new(Mutex::new(Default::default())),
            wiki_icon_index: Arc::new(Mutex::new(BTreeMap::new())),
            card_cache: Arc::new(crate::render::disk_cache::DiskCardCache::ephemeral()),
        }))
    }

    /// 独立渲染入口：接入数据库仓储与宿主受管本地立绘文件。
    pub async fn with_shared_assets(
        repository: WwRepository,
        store: PluginAssets,
        tasks: Arc<PluginTaskScope>,
    ) -> Result<Arc<Self>> {
        let data = tasks
            .render(
                "card-archives",
                crate::utils::hot_data::RuntimeData::bundled,
            )
            .await?;
        Ok(Arc::new(Self {
            artwork: Arc::new(crate::artwork::ArtworkStore::with_shared_assets(
                repository,
                store.clone(),
                tasks.clone(),
            )?),
            store: Some(store),
            http: None,
            api_base: crate::integrations::kuro::KuroApiBaseResolver::default(),
            config: Mutex::new(None),
            tasks,
            assets: Arc::new(OnceCell::new()),
            asset_source: CardAssetSource::Bundled,
            data,
            wiki_cache: Arc::new(Mutex::new(Default::default())),
            wiki_icon_index: Arc::new(Mutex::new(BTreeMap::new())),
            card_cache: Arc::new(crate::render::disk_cache::DiskCardCache::ephemeral()),
        }))
    }
}

pub fn current_renderer(handle: &CardRendererHandle) -> Result<Arc<CardRenderer>> {
    handle
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .ok_or_else(|| anyhow::anyhow!("鸣潮绘图服务尚未初始化"))
}

pub(crate) struct CardAssets {
    pub panel_ui: Arc<panel_icons::PanelUi>,
}

impl CardAssets {
    pub(crate) fn bundled() -> Result<Self> {
        Ok(Self {
            panel_ui: panel_icons::PanelUi::bundled()?,
        })
    }
}

pub(crate) fn decode_image(bytes: &[u8]) -> Result<DynamicImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader.decode()?)
}

pub(crate) fn encode_card(canvas: RgbaImage, output: &ImageOutputSettings) -> Result<Vec<u8>> {
    let (width, height) = canvas.dimensions();
    let image = nuono_plugin::nuono_canvas::Image::from_rgba8(width, height, canvas.into_raw())
        .context("转换卡片像素为 nuono-canvas 图像失败")?;
    nuono_plugin::image_output::encode(&image, output)
}

/// 零中间拷贝直接将 `nuono-canvas` 画布按宿主输出设置编码为 PNG/JPEG（省去 `into_rgba8` 与 `from_rgba8` 两次整图预乘往返）。
pub(crate) fn encode_canvas(
    canvas: nuono_canvas::Canvas,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let image = canvas.into_image();
    nuono_plugin::image_output::encode(&image, output)
}

pub(crate) fn encode_png(canvas: RgbaImage) -> Result<Vec<u8>> {
    let mut output = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(canvas).write_to(&mut output, ImageFormat::Png)?;
    Ok(output.into_inner())
}

fn resolve_plugin_image_output(snapshot: &serde_json::Value) -> Option<ImageOutputSettings> {
    let format = snapshot
        .get(CONFIG_IMAGE_OUTPUT_FORMAT)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .unwrap_or("follow");
    match format {
        "png" => Some(ImageOutputSettings {
            format: ImageOutputFormat::Png,
            jpeg_quality: parse_plugin_jpeg_quality(snapshot),
        }),
        "jpeg" => Some(ImageOutputSettings {
            format: ImageOutputFormat::Jpeg,
            jpeg_quality: parse_plugin_jpeg_quality(snapshot),
        }),
        _ => None,
    }
}

fn parse_plugin_jpeg_quality(snapshot: &serde_json::Value) -> u8 {
    snapshot
        .get(CONFIG_IMAGE_JPEG_QUALITY)
        .and_then(serde_json::Value::as_i64)
        .map(|value| value.clamp(1, 100) as u8)
        .unwrap_or(DEFAULT_PLUGIN_JPEG_QUALITY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn card_assets_are_lazy_shared_and_closed_with_the_scope() {
        let tasks = Arc::new(PluginTaskScope::new("lazy-card-assets-test"));
        let renderer = CardRenderer::bundled_with_task_scope(tasks.clone())
            .await
            .unwrap();
        assert!(renderer.assets.get().is_none());
        assert!(!renderer.team_configuration_support().characters.is_empty());
        assert!(
            renderer.assets.get().is_none(),
            "calculations must not load images"
        );

        let (first, concurrent) = tokio::join!(renderer.card_assets(), renderer.card_assets());
        let first = first.unwrap();
        let concurrent = concurrent.unwrap();
        assert!(Arc::ptr_eq(&first, &concurrent));
        let empty = crate::gachalog::analysis::GachaAnalysis {
            total_pulls: 0,
            pools: Vec::new(),
        };
        let png = renderer
            .gacha_cards("100000001", None, &empty, None)
            .await
            .unwrap()
            .remove(0);
        assert_eq!(image::guess_format(&png).unwrap(), ImageFormat::Png);

        tasks.shutdown().await;
        assert!(
            renderer.card_assets().await.is_err(),
            "cached assets cannot bypass shutdown"
        );
    }

    #[tokio::test]
    async fn failed_managed_card_assets_can_be_repaired_and_retried() {
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root = std::env::temp_dir().join(format!("ww-lazy-assets-{}", uuid::Uuid::new_v4()));
        let _cleanup = Cleanup(root.clone());
        let store = PluginAssets::new(root, nuono_plugin::PluginHttpClient::new());
        let (managed_key, original_bytes) = panel_icons::PanelUi::first_managed_entry();
        store
            .install(&managed_key, b"broken-panel-ui-asset")
            .await
            .unwrap();
        let tasks = Arc::new(PluginTaskScope::new("retry-card-assets-test"));
        let mut renderer = CardRenderer::bundled_with_task_scope(tasks.clone())
            .await
            .unwrap();
        Arc::get_mut(&mut renderer).unwrap().asset_source = CardAssetSource::Managed(store.clone());
        assert!(renderer.assets.get().is_none());
        assert!(renderer.card_assets().await.is_err());
        assert!(
            renderer.assets.get().is_none(),
            "errors must not poison the cache"
        );

        store.replace(&managed_key, original_bytes).await.unwrap();
        assert!(renderer.card_assets().await.is_ok());
        assert!(renderer.assets.get().is_some());
        tasks.shutdown().await;
    }

    #[tokio::test]
    async fn cancelled_first_draw_does_not_cancel_asset_initialization() {
        use std::{future::Future, task::Poll, time::Duration};

        let tasks = Arc::new(PluginTaskScope::new("cancel-card-assets-test"));
        let renderer = CardRenderer::bundled_with_task_scope(tasks.clone())
            .await
            .unwrap();
        let mut request = Box::pin(renderer.card_assets());
        std::future::poll_fn(|context| {
            assert!(request.as_mut().poll(context).is_pending());
            Poll::Ready(())
        })
        .await;
        drop(request);
        tokio::time::timeout(Duration::from_secs(30), async {
            while renderer.assets.get().is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("scope-owned initialization must survive a cancelled caller");
        tasks.shutdown().await;
    }

    #[tokio::test]
    async fn plugin_image_output_override_supports_follow_png_and_jpeg_live() {
        use nuono_plugin::{ImageOutputSettingsSource, NuonoResult, PluginImageOutput};
        use serde_json::json;

        struct FixedHost(ImageOutputSettings);
        #[nuono_plugin::async_trait]
        impl ImageOutputSettingsSource for FixedHost {
            async fn settings(&self) -> NuonoResult<ImageOutputSettings> {
                Ok(self.0)
            }
        }

        let host_settings = ImageOutputSettings {
            format: ImageOutputFormat::Jpeg,
            jpeg_quality: 72,
        };
        let tasks = Arc::new(
            PluginTaskScope::new("plugin-image-output-override-test").with_image_output(
                PluginImageOutput::from_source(Arc::new(FixedHost(host_settings))),
            ),
        );
        let config = PluginConfigHandle::new(json!({
            "image_output_format": "follow",
            "image_jpeg_quality": 85
        }));
        let renderer = CardRenderer::bundled_with_task_scope(tasks.clone())
            .await
            .unwrap()
            .with_config(config.clone());

        // 默认跟随框架时沿用宿主设置（此处为 JPEG q72）。
        assert_eq!(
            renderer.image_output_settings().await.unwrap(),
            host_settings
        );

        // 切换为插件 PNG 覆盖后即时生效，不再采用宿主 JPEG。
        config.publish(json!({
            "image_output_format": "png",
            "image_jpeg_quality": 90
        }));
        assert_eq!(
            renderer.image_output_settings().await.unwrap(),
            ImageOutputSettings {
                format: ImageOutputFormat::Png,
                jpeg_quality: 90,
            }
        );

        // 切换为插件 JPEG 覆盖并自定义压缩质量，超出范围的异常值也会被安全钳制到 1..=100。
        config.publish(json!({
            "image_output_format": "jpeg",
            "image_jpeg_quality": 64
        }));
        assert_eq!(
            renderer.image_output_settings().await.unwrap(),
            ImageOutputSettings {
                format: ImageOutputFormat::Jpeg,
                jpeg_quality: 64,
            }
        );

        config.publish(json!({
            "image_output_format": "jpeg",
            "image_jpeg_quality": 200
        }));
        assert_eq!(
            renderer.image_output_settings().await.unwrap(),
            ImageOutputSettings {
                format: ImageOutputFormat::Jpeg,
                jpeg_quality: 100,
            }
        );

        // 真实出图验证：插件 PNG 覆盖会产出 PNG，切回 JPEG q20 会产出更小体积的 JPEG。
        let empty = crate::gachalog::analysis::GachaAnalysis {
            total_pulls: 0,
            pools: Vec::new(),
        };
        config.publish(json!({ "image_output_format": "png" }));
        let png = renderer
            .gacha_cards("100000001", None, &empty, None)
            .await
            .unwrap()
            .remove(0);
        assert_eq!(image::guess_format(&png).unwrap(), ImageFormat::Png);

        config.publish(json!({
            "image_output_format": "jpeg",
            "image_jpeg_quality": 20
        }));
        let jpeg_low = renderer
            .gacha_cards("100000001", None, &empty, None)
            .await
            .unwrap()
            .remove(0);
        assert_eq!(image::guess_format(&jpeg_low).unwrap(), ImageFormat::Jpeg);

        config.publish(json!({
            "image_output_format": "jpeg",
            "image_jpeg_quality": 95
        }));
        let jpeg_high = renderer
            .gacha_cards("100000001", None, &empty, None)
            .await
            .unwrap()
            .remove(0);
        assert_eq!(image::guess_format(&jpeg_high).unwrap(), ImageFormat::Jpeg);
        assert!(jpeg_high.len() > jpeg_low.len());

        tasks.shutdown().await;
    }
}
