use super::artwork::{ArtworkPlan, ArtworkProof, PublicArtworkStore};
use crate::{
    graphics::CardRenderer,
    integrations::{
        kuro::KuroApiBaseResolver,
        public_content::{
            PublicContentTransport,
            calendar::CalendarClient,
            codes::{CodesClient, RedemptionCode},
            pools::{PoolRecord, PoolsClient},
            schedules::{ScheduleClient, ScheduleKind, ScheduleQuery},
        },
    },
    native_delivery::{NativeNotificationTarget, managed_delivery},
    render::document::RenderedPage,
    up::PoolQuery,
};
use anyhow::{Result, anyhow, ensure};
use chrono::Utc;
use nuono_plugin::{Bot, ImageSource, PluginAssets, PluginHttpClient, PluginTaskScope};
use std::{
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{Semaphore, oneshot};

pub type PublicContentServiceHandle = Arc<Mutex<Option<Arc<PublicContentService>>>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContentQuery {
    Codes,
    Pools(PoolQuery),
    Calendar,
    Schedule(ScheduleQuery),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentRequest {
    pub query: ContentQuery,
    pub page: usize,
}

pub use crate::utils::error_reply::UserError as ContentUserError;

pub struct ContentPage {
    pub rendered: RenderedPage,
    copyable_codes: Option<String>,
    calendar_source: Option<String>,
    artwork_proof: Option<ArtworkProof>,
    pub(crate) continuation_command: Option<String>,
}

struct CodeCache {
    loaded_at: Instant,
    codes: Arc<Vec<RedemptionCode>>,
}

struct PoolCache {
    loaded_at: Instant,
    records: Arc<Vec<PoolRecord>>,
}

pub struct PublicContentService {
    transport: Arc<dyn PublicContentTransport>,
    codes: CodesClient,
    code_cache: Mutex<Option<CodeCache>>,
    pools: PoolsClient,
    pool_cache: Mutex<Option<PoolCache>>,
    renderer: Arc<CardRenderer>,
    tasks: Arc<PluginTaskScope>,
    api_base: KuroApiBaseResolver,
    artwork: Mutex<Option<Arc<PublicArtworkStore>>>,
    artwork_refresh: Semaphore,
}

impl PublicContentService {
    pub fn new(
        transport: Arc<dyn PublicContentTransport>,
        renderer: Arc<CardRenderer>,
        tasks: Arc<PluginTaskScope>,
        api_base: KuroApiBaseResolver,
    ) -> Arc<Self> {
        Arc::new(Self {
            codes: CodesClient::new(transport.clone()),
            code_cache: Mutex::new(None),
            pools: PoolsClient::new(transport.clone()),
            transport,
            pool_cache: Mutex::new(None),
            renderer,
            tasks,
            api_base,
            artwork: Mutex::new(None),
            artwork_refresh: Semaphore::new(1),
        })
    }

    /// Host-owned HTTP and atomic assets retain the plugin lifecycle and limits.
    pub fn with_artwork(
        self: &Arc<Self>,
        assets: PluginAssets,
        http: PluginHttpClient,
    ) -> Result<()> {
        let store = PublicArtworkStore::new(assets, self.tasks.clone(), http)?;
        let mut current = self.artwork.lock().unwrap_or_else(|p| p.into_inner());
        ensure!(current.is_none(), "公开图片管理已初始化");
        *current = Some(store);
        Ok(())
    }

    fn artwork_store(&self) -> Option<Arc<PublicArtworkStore>> {
        self.artwork
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub async fn query(self: &Arc<Self>, request: ContentRequest) -> Result<ContentPage> {
        ensure!(
            (1..=256).contains(&request.page),
            ContentUserError("页码必须在 1–256 之间".into())
        );
        let service = self.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("public-content-query", async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(60), service.run(request)) => {
                    result.unwrap_or_else(|_| Err(ContentUserError("公开内容查询超时，请稍后重试".into()).into()))
                }
            };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("公开内容查询已取消"))?
    }

    async fn redemption_codes(&self) -> Result<Arc<Vec<RedemptionCode>>> {
        if let Some(cache) = self
            .code_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            && cache.loaded_at.elapsed() < Duration::from_secs(1800)
        {
            return Ok(cache.codes.clone());
        }
        // 请求静态 CDN 数据时不持锁；30 分钟缓存彻底避免触发上游频控。
        let codes = Arc::new(self.codes.codes(Utc::now()).await?);
        *self
            .code_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(CodeCache {
            loaded_at: Instant::now(),
            codes: codes.clone(),
        });
        Ok(codes)
    }

    async fn pool_records(&self) -> Result<Arc<Vec<PoolRecord>>> {
        if let Some(cache) = self
            .pool_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            && cache.loaded_at.elapsed() < Duration::from_secs(3600)
        {
            return Ok(cache.records.clone());
        }
        // No database or mutex is held during HTTP. Successful empty arrays
        // remain empty; a failed request cannot overwrite the last raw snapshot.
        let records = Arc::new(self.pools.pools().await?);
        *self
            .pool_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(PoolCache {
            loaded_at: Instant::now(),
            records: records.clone(),
        });
        Ok(records)
    }

    async fn calendar_base(&self) -> Result<String> {
        let base = self.api_base.resolve().await;
        let parsed = reqwest::Url::parse(base.trim()).map_err(|_| anyhow!("日历来源地址无效"))?;
        ensure!(
            matches!(parsed.scheme(), "http" | "https")
                && parsed.host_str().is_some()
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && parsed.query().is_none()
                && parsed.fragment().is_none(),
            "日历来源地址无效"
        );
        Ok(parsed.as_str().trim_end_matches('/').to_owned())
    }

    async fn ensure_source_current(&self, page: &ContentPage) -> Result<()> {
        ensure!(
            !self.tasks.is_closed(),
            ContentUserError("鸣潮插件已停用".into())
        );
        if let Some(source) = &page.calendar_source {
            ensure!(
                &self.calendar_base().await? == source,
                ContentUserError("日历来源已更新，请重新查询".into())
            );
        }
        if let Some(proof) = &page.artwork_proof {
            self.artwork_store()
                .ok_or_else(|| anyhow!("公开图片服务已停用"))?
                .ensure_current(proof)
                .await?;
        }
        Ok(())
    }

    async fn run(&self, request: ContentRequest) -> Result<ContentPage> {
        let queried_at = Utc::now();
        let page = match request.query {
            ContentQuery::Codes => {
                let codes = self.redemption_codes().await?;
                let text = crate::code::format_codes_text(&codes, queried_at);
                ContentPage {
                    rendered: RenderedPage {
                        bytes: Vec::new(),
                        page: 1,
                        total_pages: 1,
                        source_notice: None,
                    },
                    copyable_codes: Some(text),
                    calendar_source: None,
                    artwork_proof: None,
                    continuation_command: None,
                }
            }
            ContentQuery::Pools(query) => {
                ensure!(
                    matches!(query.star, 4 | 5),
                    ContentUserError("卡池星级请选择 4 星或 5 星".into())
                );
                let records = self.pool_records().await?;
                let rendered = self.renderer.pool_card(&records, query, queried_at).await?;
                ContentPage {
                    rendered,
                    copyable_codes: None,
                    calendar_source: None,
                    artwork_proof: None,
                    continuation_command: None,
                }
            }
            ContentQuery::Calendar => {
                let base = self.calendar_base().await?;
                let snapshot = CalendarClient::new(self.transport.clone(), base.clone())
                    .calendar()
                    .await?;
                let rendered = self.renderer.calendar_card(&snapshot, queried_at).await?;
                ContentPage {
                    rendered,
                    copyable_codes: None,
                    calendar_source: Some(base),
                    artwork_proof: None,
                    continuation_command: None,
                }
            }
            ContentQuery::Schedule(query) => {
                let snapshot = ScheduleClient::new(self.transport.clone())
                    .schedule(query, queried_at)
                    .await?;
                let rendered = match snapshot.kind {
                    ScheduleKind::Tower => {
                        self.renderer
                            .tower_schedule_card(&snapshot, queried_at)
                            .await?
                    }
                    ScheduleKind::Slash => {
                        self.renderer
                            .slash_schedule_card(&snapshot, queried_at)
                            .await?
                    }
                    ScheduleKind::Matrix => self.renderer.matrix_schedule_card(&snapshot).await?,
                };
                ContentPage {
                    rendered,
                    copyable_codes: None,
                    calendar_source: None,
                    artwork_proof: None,
                    continuation_command: None,
                }
            }
        };
        self.ensure_source_current(&page).await?;
        Ok(page)
    }

    /// Explicit admin command only. Ordinary queries never call this method.
    pub async fn refresh_artwork(self: &Arc<Self>, query: ContentQuery) -> Result<String> {
        let service = self.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("public-artwork-refresh",async move {
            let result=tokio::select! {biased; _=send.closed()=>return,
                result=tokio::time::timeout(Duration::from_secs(240),service.refresh_artwork_run(query))=>result.unwrap_or_else(|_|Err(ContentUserError("公开图片刷新超时，已停止；成功写入图片保留".into()).into())),};
            let _=send.send(result);
        }),"鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("公开图片刷新已取消"))?
    }
    async fn refresh_artwork_run(&self, query: ContentQuery) -> Result<String> {
        // Admit before even fetching the public candidate list. Duplicate admin
        // commands cannot fan out calendar metadata requests while a refresh runs.
        let _permit = self
            .artwork_refresh
            .try_acquire()
            .map_err(|_| ContentUserError("公开图片刷新正在进行，请稍后重试".into()))?;
        let store = self
            .artwork_store()
            .ok_or_else(|| ContentUserError("公开图片管理未初始化".into()))?;
        let plan = match query {
            ContentQuery::Calendar => {
                let snapshot =
                    CalendarClient::new(self.transport.clone(), self.calendar_base().await?)
                        .calendar()
                        .await?;
                ArtworkPlan::calendar(&snapshot)
            }
            ContentQuery::Pools(query) => {
                let records = self.pool_records().await?;
                ArtworkPlan::pools(&records, query, Utc::now())
            }
            _ => return Err(ContentUserError("此公共资料没有可管理的图片".into()).into()),
        };
        store.refresh(plan).await
    }

    pub async fn deliver(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        mut page: ContentPage,
        continuation: String,
    ) -> Result<()> {
        let service = self.clone();
        let confirmed = Arc::new(AtomicBool::new(false));
        let delivered = confirmed.clone();
        managed_delivery(
            &self.tasks,
            "public-content-delivery",
            async move {
                let bytes = std::mem::take(&mut page.rendered.bytes);
                let has_image = !bytes.is_empty();
                if has_image {
                    let segment = ImageSource::bytes(bytes).into_native_segment().await?;
                    service.ensure_source_current(&page).await?;
                    bot.send_native_routed_notify(&target.route, &target.target, vec![segment])
                        .await?;
                    delivered.store(true, Ordering::Release);
                    if service.ensure_source_current(&page).await.is_err() {
                        return Ok(());
                    }
                }
                let mut text = page.copyable_codes.take().unwrap_or_default();
                if let Some(notice) = page.rendered.source_notice.take() {
                    if !text.is_empty() {
                        text.push_str("\n\n");
                    }
                    text.push_str(&notice);
                }
                if !continuation.is_empty() {
                    if !text.is_empty() {
                        text.push_str("\n\n");
                    }
                    text.push_str(&continuation);
                }
                for chunk in public_text_chunks(&text) {
                    if service.ensure_source_current(&page).await.is_err() {
                        break;
                    }
                    if chunk.trim().is_empty() {
                        continue;
                    }
                    match bot
                        .send_native_routed_notify(&target.route, &target.target, chunk)
                        .await
                    {
                        Ok(_) => {
                            delivered.store(true, Ordering::Release);
                        }
                        Err(err) if !has_image && !delivered.load(Ordering::Acquire) => {
                            return Err(err.into());
                        }
                        Err(_) => {
                            tracing::warn!("公开内容已发送，部分文字提示未确认完成");
                            break;
                        }
                    }
                }
                Ok(())
            },
            Some(confirmed),
        )
        .await
    }

    pub async fn send<F>(&self, delivery: F) -> Result<()>
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        managed_delivery(&self.tasks, "public-content-delivery", delivery, None).await
    }
}

// A code line fits this budget and stays intact at newline boundaries. Long
// reward/description lines may span messages without dropping Unicode text.
fn public_text_chunks(mut text: &str) -> Vec<&str> {
    const MAX_BYTES: usize = 1800;
    let mut chunks = Vec::new();
    while text.len() > MAX_BYTES {
        let mut end = MAX_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        if let Some(newline) = text[..end].rfind('\n').filter(|position| *position > 0) {
            end = newline + 1;
        }
        chunks.push(&text[..end]);
        text = &text[end..];
    }
    if !text.is_empty() {
        chunks.push(text);
    }
    chunks
}
