//! 公共内容（日历、兑换码、UP 池、排行统计等）HTTP 传输层：完全无鉴权，不依赖 `kurohead` 服务。

use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::PluginHttpClient;
use reqwest::header::{HeaderName, HeaderValue};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;

use crate::integrations::kuro::InFlight;

const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

#[async_trait]
pub trait PublicContentTransport: Send + Sync {
    async fn get_json(&self, url: &str) -> Result<Value>;
    async fn get_text(&self, url: &str, headers: Vec<(String, String)>) -> Result<String>;
    async fn post_form_json(
        &self,
        url: &str,
        headers: Vec<(String, String)>,
        body: Vec<(String, String)>,
    ) -> Result<Value>;
}

/// 复用宿主连接池与代理配置，同时合并并发重复读请求，绝不携带任何玩家登录凭据。
pub struct HttpPublicContentTransport {
    http: PluginHttpClient,
    permits: Arc<Semaphore>,
    flights: InFlight<String, Value>,
    text_flights: InFlight<String, String>,
}

impl HttpPublicContentTransport {
    pub fn new(http: PluginHttpClient) -> Self {
        Self {
            http,
            permits: Arc::new(Semaphore::new(4)),
            flights: InFlight::new(),
            text_flights: InFlight::new(),
        }
    }

    async fn request(
        &self,
        method: &str,
        url: &str,
        headers: Vec<(String, String)>,
        body: Vec<(String, String)>,
    ) -> Result<Value> {
        let parsed = reqwest::Url::parse(url).map_err(|_| anyhow!("公共内容来源地址无效"))?;
        ensure!(
            matches!(parsed.scheme(), "http" | "https")
                && parsed.host_str().is_some()
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && parsed.fragment().is_none(),
            "公共内容来源地址无效"
        );
        let key = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(method, url, &headers, &body))?)
        );
        self.flights
            .run(key, self.send(method, url, headers, body))
            .await
    }

    async fn send(
        &self,
        method: &str,
        url: &str,
        headers: Vec<(String, String)>,
        body: Vec<(String, String)>,
    ) -> Result<Value> {
        let bytes = self.send_bytes(method, url, headers, body).await?;
        serde_json::from_slice(&bytes).map_err(|_| anyhow!("公共内容响应格式无效"))
    }

    async fn send_bytes(
        &self,
        method: &str,
        url: &str,
        headers: Vec<(String, String)>,
        body: Vec<(String, String)>,
    ) -> Result<Vec<u8>> {
        let _permit = tokio::time::timeout(Duration::from_secs(10), self.permits.acquire())
            .await
            .map_err(|_| anyhow!("公共内容查询繁忙，请稍后重试"))?
            .map_err(|_| anyhow!("公共内容查询已关闭"))?;
        let mut request = if method == "GET" {
            self.http.raw().get(url)
        } else if body.is_empty() {
            self.http.raw().post(url)
        } else {
            let encoded =
                serde_urlencoded::to_string(&body).map_err(|_| anyhow!("公共内容请求参数无效"))?;
            self.http
                .raw()
                .post(url)
                .header(
                    reqwest::header::CONTENT_TYPE,
                    "application/x-www-form-urlencoded; charset=utf-8",
                )
                .body(encoded)
        }
        .timeout(Duration::from_secs(20));
        for (name, value) in headers {
            let name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| anyhow!("公共内容请求头无效"))?;
            let value = HeaderValue::from_str(&value).map_err(|_| anyhow!("公共内容请求头无效"))?;
            request = request.header(name, value);
        }
        let mut response = request
            .send()
            .await
            .map_err(|_| anyhow!("公共内容来源暂不可用"))?;
        ensure!(response.status().is_success(), "公共内容来源返回失败");
        ensure!(
            response
                .content_length()
                .is_none_or(|length| length <= MAX_RESPONSE_BYTES as u64),
            "公共内容响应过大"
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| anyhow!("公共内容响应读取失败"))?
        {
            ensure!(
                chunk.len() <= MAX_RESPONSE_BYTES.saturating_sub(bytes.len()),
                "公共内容响应过大"
            );
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    async fn request_text(&self, url: &str, headers: Vec<(String, String)>) -> Result<String> {
        let parsed = reqwest::Url::parse(url).map_err(|_| anyhow!("公共内容来源地址无效"))?;
        ensure!(
            matches!(parsed.scheme(), "http" | "https")
                && parsed.host_str().is_some()
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && parsed.fragment().is_none(),
            "公共内容来源地址无效"
        );
        let key = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&("GET_TEXT", url, &headers))?)
        );
        self.text_flights
            .run(key, async {
                let bytes = self.send_bytes("GET", url, headers, Vec::new()).await?;
                String::from_utf8(bytes).map_err(|_| anyhow!("公共内容文本编码无效"))
            })
            .await
    }
}

#[async_trait]
impl PublicContentTransport for HttpPublicContentTransport {
    async fn get_json(&self, url: &str) -> Result<Value> {
        self.request("GET", url, Vec::new(), Vec::new()).await
    }

    async fn get_text(&self, url: &str, headers: Vec<(String, String)>) -> Result<String> {
        self.request_text(url, headers).await
    }

    async fn post_form_json(
        &self,
        url: &str,
        headers: Vec<(String, String)>,
        body: Vec<(String, String)>,
    ) -> Result<Value> {
        self.request("POST", url, headers, body).await
    }
}
