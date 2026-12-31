use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use async_trait::async_trait;
use nuono_plugin::PluginHttpClient;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use crate::integrations::kuro::{
    AnnouncementDetail, AnnouncementSummary, KuroApiBaseResolver, KuroClient, PublicKuroTransport,
};

fn canonical_origin(base: &str) -> Result<String> {
    let url = reqwest::Url::parse(base.trim())?;
    ensure!(
        matches!(url.scheme(), "http" | "https") && url.host_str().is_some(),
        "公告 API 地址必须是 HTTP(S) URL"
    );
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "公告 API 地址不能包含凭据、查询参数或片段"
    );
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

pub fn announcement_source_key(base: &str) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(format!("{}\ncommunity-game-3-v1", canonical_origin(base)?))
    ))
}

#[async_trait]
pub trait AnnouncementSource: Send + Sync {
    /// 异步刷新外部继承的基础地址缓存，保证随后的 `current_key()` 读取最新来源。
    async fn refresh_source(&self) {}
    fn current_key(&self) -> Result<String>;
    /// `fresh` 为真时绕过短时交互缓存，供后台定时发现使用。
    async fn list(&self, source_key: &str, fresh: bool) -> Result<Vec<AnnouncementSummary>>;
    async fn detail(&self, source_key: &str, post_id: &str) -> Result<AnnouncementDetail>;
}

type ListCache = Option<(String, Instant, Vec<AnnouncementSummary>)>;
type DetailSlot = Arc<Mutex<Option<(Instant, AnnouncementDetail)>>>;
type DetailCache = Vec<(String, String, DetailSlot)>;

/// 无鉴权公告数据源：复用宿主 HTTP 客户端，地址优先读自身配置、留空时自动继承 `kurohead`。
pub struct PublicAnnouncementSource {
    http: PluginHttpClient,
    api_base: KuroApiBaseResolver,
    lists: Mutex<ListCache>,
    details: Mutex<DetailCache>,
}

impl PublicAnnouncementSource {
    pub fn new(http: PluginHttpClient, api_base: KuroApiBaseResolver) -> Arc<Self> {
        Arc::new(Self {
            http,
            api_base,
            lists: Mutex::new(None),
            details: Mutex::new(Vec::new()),
        })
    }

    fn base(&self) -> Result<String> {
        canonical_origin(&self.api_base.resolve_sync())
    }

    fn client(&self, expected: &str) -> Result<KuroClient<PublicKuroTransport>> {
        let base = self.base()?;
        ensure!(
            announcement_source_key(&base)? == expected,
            "公告来源已改变，请重试"
        );
        Ok(KuroClient::new(PublicKuroTransport::from_host(
            &self.http, &base,
        )?))
    }
}

#[async_trait]
impl AnnouncementSource for PublicAnnouncementSource {
    async fn refresh_source(&self) {
        self.api_base.refresh().await;
    }

    fn current_key(&self) -> Result<String> {
        announcement_source_key(&self.base()?)
    }

    async fn list(&self, key: &str, fresh: bool) -> Result<Vec<AnnouncementSummary>> {
        let client = self.client(key)?;
        let mut cache = self.lists.lock().await;
        if !fresh
            && let Some((source, fetched, list)) = &*cache
            && source == key
            && fetched.elapsed() < Duration::from_secs(30)
        {
            return Ok(list.clone());
        }
        let list = client.announcement_list().await?;
        ensure!(self.current_key()? == key, "公告来源已改变，请重试");
        *cache = Some((key.into(), Instant::now(), list.clone()));
        Ok(list)
    }

    async fn detail(&self, key: &str, post_id: &str) -> Result<AnnouncementDetail> {
        let client = self.client(key)?;
        let slot = {
            let mut cache = self.details.lock().await;
            if let Some((_, _, slot)) = cache
                .iter()
                .find(|(source, post, _)| source == key && post == post_id)
            {
                slot.clone()
            } else {
                if cache.len() >= 32
                    && let Some(index) = cache
                        .iter()
                        .position(|(_, _, slot)| Arc::strong_count(slot) == 1)
                {
                    cache.remove(index);
                }
                ensure!(cache.len() < 64, "公告详情并发请求过多，请稍后重试");
                let slot = Arc::new(Mutex::new(None));
                cache.push((key.into(), post_id.into(), slot.clone()));
                slot
            }
        };
        let mut cached = slot.lock().await;
        if let Some((time, detail)) = &*cached
            && time.elapsed() < Duration::from_secs(60)
        {
            return Ok(detail.clone());
        }
        let detail = client.announcement_detail(post_id).await?;
        ensure!(self.current_key()? == key, "公告来源已改变，请重试");
        *cached = Some((Instant::now(), detail.clone()));
        Ok(detail)
    }
}
