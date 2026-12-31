use super::{RankQuery, RankRequest, RankUserError, rates_card};
use crate::{
    graphics::CardRenderer,
    integrations::public_content::{
        PublicContentTransport,
        rank::{PublicRankKind, RankClient, RankData, RankSnapshot},
    },
    native_delivery::{NativeNotificationTarget, managed_delivery},
    render::document::RenderedPage,
};
use anyhow::{Result, anyhow, ensure};
use nuono_plugin::{Bot, ImageSource, PluginConfigHandle, PluginTaskScope};
use std::{
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

pub type RankServiceHandle = Arc<Mutex<Option<Arc<RankService>>>>;
pub struct RankPage {
    pub rendered: RenderedPage,
    source: String,
}
struct CachedRates {
    kind: PublicRankKind,
    source: String,
    loaded_at: Instant,
    snapshot: Arc<RankSnapshot>,
}
pub struct RankService {
    transport: Arc<dyn PublicContentTransport>,
    renderer: Arc<CardRenderer>,
    tasks: Arc<PluginTaskScope>,
    config: Option<PluginConfigHandle>,
    cache: Mutex<Vec<CachedRates>>,
}
impl RankService {
    pub fn new(
        transport: Arc<dyn PublicContentTransport>,
        renderer: Arc<CardRenderer>,
        tasks: Arc<PluginTaskScope>,
        config: Option<PluginConfigHandle>,
    ) -> Arc<Self> {
        Arc::new(Self {
            transport,
            renderer,
            tasks,
            config,
            cache: Mutex::new(Vec::new()),
        })
    }
    fn source(&self) -> Result<String> {
        let config = self.config.as_ref().map(PluginConfigHandle::snapshot);
        let base = config
            .as_ref()
            .and_then(|value| value.get("rank_base_url"))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RankUserError("暂未开启全服统计服务，请联系管理员开启。".into()))?;
        let base = reqwest::Url::parse(base).map_err(|_| anyhow!("公开统计来源地址无效"))?;
        ensure!(
            matches!(base.scheme(), "http" | "https")
                && base.host_str().is_some()
                && base.username().is_empty()
                && base.password().is_none()
                && base.query().is_none()
                && base.fragment().is_none(),
            "公开统计来源地址无效"
        );
        Ok(base.as_str().trim_end_matches('/').into())
    }
    fn ensure_source_current(&self, source: &str) -> Result<()> {
        ensure!(
            self.source()? == source,
            RankUserError("统计来源已更新，请重新查询".into())
        );
        Ok(())
    }
    pub async fn query(self: &Arc<Self>, request: RankRequest) -> Result<RankPage> {
        let service = self.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("public-rates-query", async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(60), service.run(request)) => {
                    result.unwrap_or_else(|_| Err(RankUserError("公开统计查询超时，请稍后重试".into()).into()))
                }
            };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("公开统计查询已取消"))?
    }
    async fn rates(&self, query: RankQuery, source: &str) -> Result<Arc<RankSnapshot>> {
        let kind = query.kind();
        if let Some(snapshot) = self
            .cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .find(|entry| {
                entry.kind == kind
                    && entry.source == source
                    && entry.loaded_at.elapsed() < Duration::from_secs(3600)
            })
            .map(|entry| entry.snapshot.clone())
        {
            return Ok(snapshot);
        }
        let client = RankClient::new(self.transport.clone(), source.into());
        let snapshot = Arc::new(match kind {
            PublicRankKind::Hold => client.hold_rates().await?,
            PublicRankKind::Tower => client.tower_rates().await?,
            PublicRankKind::Slash => client.slash_rates().await?,
        });
        self.ensure_source_current(source)?;
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        // 仅按三种统计源各自缓存一份快照，与筛选条件和渲染结果解耦。
        cache.retain(|entry| entry.kind != kind);
        cache.push(CachedRates {
            kind,
            source: source.into(),
            loaded_at: Instant::now(),
            snapshot: snapshot.clone(),
        });
        Ok(snapshot)
    }
    async fn run(&self, request: RankRequest) -> Result<RankPage> {
        let source = self.source()?;
        let snapshot = self.rates(request.query, &source).await?;
        let catalog = self.renderer.catalog();
        let rendered = match (&snapshot.data, request.query) {
            (RankData::Hold(hold), RankQuery::Hold(filter)) => {
                let data = rates_card::build_public_hold_rate_data(
                    hold,
                    filter,
                    snapshot.checked_at,
                    &catalog,
                );
                self.renderer.hold_rate_card(data).await?
            }
            (RankData::Tower(tower), RankQuery::Tower(filter)) => {
                let data = rates_card::build_tower_appear_rate_data(
                    tower,
                    filter,
                    snapshot.checked_at,
                    &catalog,
                );
                self.renderer.appear_rate_card(data).await?
            }
            (RankData::Slash(slash), RankQuery::Slash(filter)) => {
                let data = rates_card::build_slash_appear_rate_data(
                    slash,
                    filter,
                    snapshot.checked_at,
                    &catalog,
                );
                self.renderer.appear_rate_card(data).await?
            }
            _ => anyhow::bail!("公开统计快照类型与查询指令不匹配"),
        };
        self.ensure_source_current(&source)?;
        Ok(RankPage { rendered, source })
    }
    pub async fn deliver(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        mut page: RankPage,
    ) -> Result<()> {
        let service = self.clone();
        let confirmed = Arc::new(AtomicBool::new(false));
        let delivered = confirmed.clone();
        managed_delivery(
            &self.tasks,
            "public-rates-delivery",
            async move {
                let segment = ImageSource::bytes(std::mem::take(&mut page.rendered.bytes))
                    .into_native_segment()
                    .await?;
                service.ensure_source_current(&page.source)?;
                bot.send_native_routed_notify(&target.route, &target.target, vec![segment])
                    .await?;
                delivered.store(true, Ordering::Release);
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
        managed_delivery(&self.tasks, "public-rates-reply", delivery, None).await
    }
}
