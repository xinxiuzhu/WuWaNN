//! Production rendering paths, without legacy test fixtures, a database or HTTP.
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use image::{GenericImageView, ImageFormat};
use nuono_plugin::{
    ImageOutputFormat, ImageOutputSettings, ImageOutputSettingsSource, ImageSource, NuonoResult,
    PluginHttpClient, PluginImageOutput, PluginTaskScope,
};
use wuwann::{
    gachalog::analysis::GachaAnalysis,
    graphics::CardRenderer,
    integrations::kuro::{AnnouncementBlock, AnnouncementDetail, KuroDailyInfo},
    render::document::{ReportBlock, ReportDocument},
};

struct Source {
    state: Mutex<(ImageOutputSettings, Option<ImageOutputSettings>)>,
    reads: AtomicUsize,
}

impl Source {
    fn new(settings: ImageOutputSettings) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new((settings, None)),
            reads: AtomicUsize::new(0),
        })
    }

    fn set(&self, settings: ImageOutputSettings) {
        *self.state.lock().unwrap() = (settings, None);
    }

    fn switch_after_next_read(&self, next: ImageOutputSettings) {
        self.state.lock().unwrap().1 = Some(next);
    }
}

#[nuono_plugin::async_trait]
impl ImageOutputSettingsSource for Source {
    async fn settings(&self) -> NuonoResult<ImageOutputSettings> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let mut state = self.state.lock().unwrap();
        let captured = state.0;
        if let Some(next) = state.1.take() {
            state.0 = next;
        }
        Ok(captured)
    }
}

fn settings(format: ImageOutputFormat, jpeg_quality: u8) -> ImageOutputSettings {
    ImageOutputSettings {
        format,
        jpeg_quality,
    }
}

async fn renderer(source: Arc<Source>) -> (Arc<PluginTaskScope>, Arc<CardRenderer>) {
    let tasks = Arc::new(
        PluginTaskScope::new("image-output-integration")
            .with_image_output(PluginImageOutput::from_source(source)),
    );
    let renderer = CardRenderer::bundled_with_task_scope(tasks.clone())
        .await
        .unwrap();
    (tasks, renderer)
}

#[tokio::test]
async fn existing_renderer_reads_live_format_and_real_jpeg_quality_without_resizing() {
    let source = Source::new(ImageOutputSettings::default());
    let (tasks, renderer) = renderer(source.clone()).await;
    let empty = GachaAnalysis {
        total_pulls: 0,
        pools: Vec::new(),
    };
    let png = renderer
        .gacha_cards("100000001", None, &empty, None)
        .await
        .unwrap()
        .remove(0);
    assert_eq!(image::guess_format(&png).unwrap(), ImageFormat::Png);
    let dimensions = image::load_from_memory(&png).unwrap().dimensions();
    source.set(settings(ImageOutputFormat::Jpeg, 20));
    let low = renderer
        .gacha_cards("100000001", None, &empty, None)
        .await
        .unwrap()
        .remove(0);
    source.set(settings(ImageOutputFormat::Jpeg, 95));
    let high = renderer
        .gacha_cards("100000001", None, &empty, None)
        .await
        .unwrap()
        .remove(0);
    assert!(high.len() > low.len());
    for bytes in [&low, &high] {
        assert_eq!(image::guess_format(bytes).unwrap(), ImageFormat::Jpeg);
        assert_eq!(
            image::load_from_memory(bytes).unwrap().dimensions(),
            dimensions
        );
    }
    assert_eq!(source.reads.load(Ordering::SeqCst), 3);
    tasks.shutdown().await;
}

#[tokio::test]
async fn wiki_cache_uses_effective_encoding_policy_and_does_not_reuse_other_formats() {
    let source = Source::new(ImageOutputSettings::default());
    let (tasks, renderer) = renderer(source.clone()).await;
    let document = ReportDocument {
        key: "image-output-offline".into(),
        title: "离线图鉴".into(),
        subtitle: "相同正文与图片布局".into(),
        portrait_id: None,
        blocks: vec![ReportBlock::Text("此图鉴不下载任何资源。".repeat(5))],
    };
    let png = renderer.wiki_page(document.clone(), 1).await.unwrap();
    assert_eq!(renderer.wiki_cache_usage().0, 1);
    source.set(settings(ImageOutputFormat::Png, 99));
    let cached = renderer.wiki_page(document.clone(), 1).await.unwrap();
    assert_eq!(cached.bytes, png.bytes);
    assert_eq!(renderer.wiki_cache_usage().0, 1);
    assert_eq!(renderer.wiki_cache_usage().2, 1);
    source.set(settings(ImageOutputFormat::Jpeg, 90));
    let jpeg = renderer.wiki_page(document.clone(), 1).await.unwrap();
    assert_eq!(image::guess_format(&jpeg.bytes).unwrap(), ImageFormat::Jpeg);
    assert_eq!(renderer.wiki_cache_usage().0, 2);
    source.set(settings(ImageOutputFormat::Jpeg, 20));
    let lower = renderer.wiki_page(document, 1).await.unwrap();
    assert_eq!(renderer.wiki_cache_usage().0, 3);
    assert_ne!(lower.bytes, jpeg.bytes);
    for page in [&jpeg, &lower] {
        assert_eq!(page.total_pages, png.total_pages);
        assert_eq!(
            image::load_from_memory(&page.bytes).unwrap().dimensions(),
            image::load_from_memory(&png.bytes).unwrap().dimensions()
        );
    }
    assert_eq!(source.reads.load(Ordering::SeqCst), 4);
    tasks.shutdown().await;
}

#[tokio::test]
async fn all_announcement_pages_keep_one_snapshot_when_the_host_changes_during_the_request() {
    let source = Source::new(settings(ImageOutputFormat::Jpeg, 80));
    let (tasks, renderer) = renderer(source.clone()).await;
    source.switch_after_next_read(ImageOutputSettings::default());
    let detail = AnnouncementDetail {
        post_id: "123456".into(),
        title: "完整多页公告".into(),
        published_at: None,
        blocks: (0..100)
            .map(|index| AnnouncementBlock::Text {
                text: format!(
                    "段落 {index}：{}",
                    "公告文字保持完整，不访问外部平台。".repeat(5)
                ),
            })
            .collect(),
        cover_urls: vec![],
    };
    let pages = renderer.announcement_detail(&detail).await.unwrap();
    assert!(pages.len() > 1);
    for page in pages {
        assert_eq!(image::guess_format(&page).unwrap(), ImageFormat::Jpeg);
        assert!(image::load_from_memory(&page).unwrap().height() > 0);
    }
    assert_eq!(source.reads.load(Ordering::SeqCst), 1);
    let empty = GachaAnalysis {
        total_pulls: 0,
        pools: Vec::new(),
    };
    let next = renderer
        .gacha_cards("100000001", None, &empty, None)
        .await
        .unwrap()
        .remove(0);
    assert_eq!(image::guess_format(&next).unwrap(), ImageFormat::Png);
    assert_eq!(source.reads.load(Ordering::SeqCst), 2);
    tasks.shutdown().await;
}

#[tokio::test]
async fn hosted_jpeg_does_not_transcode_existing_png_media_or_default_standalone_entrypoints() {
    let source = Source::new(settings(ImageOutputFormat::Jpeg, 80));
    let (tasks, renderer) = renderer(source).await;
    let daily = KuroDailyInfo {
        role_name: "离线便笺".into(),
        ..Default::default()
    };
    let hosted = renderer.daily(daily.clone()).await.unwrap();
    assert_eq!(image::guess_format(&hosted).unwrap(), ImageFormat::Jpeg);
    let standalone = wuwann::bind::daily_card::render_daily_card(&daily).unwrap();
    assert_eq!(image::guess_format(&standalone).unwrap(), ImageFormat::Png);
    let original = include_bytes!("../assets/brand/wuwa_logo.png");
    let segment = ImageSource::bytes(original.to_vec())
        .into_segment()
        .await
        .unwrap();
    let wire = segment.to_json();
    let source = wire["data"]["file"].as_str().unwrap();
    let upload =
        nuono_plugin::media::resolve_image(source, PluginHttpClient::new().raw(), original.len())
            .await
            .unwrap();
    assert_eq!(upload.bytes, original.as_slice());
    assert_eq!(upload.content_type, "image/png");
    tasks.shutdown().await;
}
