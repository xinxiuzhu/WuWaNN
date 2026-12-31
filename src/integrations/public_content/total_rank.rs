//! Original third-party total echo-score ranking protocol. No player data upload.
use crate::rank::SOURCE_RANK_VERSION;
use anyhow::{Result, anyhow, ensure};
use nuono_plugin::PluginHttpClient;
use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;

pub const DEFAULT_TOTAL_RANK_BASE_URL: &str = "https://rank.kokos.icu";
pub const MAX_TOTAL_RANK_PAGE: u32 = 1_000_000;
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, Serialize)]
pub struct TotalRankRequest {
    pub page: u32,
    pub page_num: u32,
    pub version: String,
    pub waves_id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RemoteCharScoreDetail {
    pub char_id: Option<u32>,
    pub phantom_score: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RemoteTotalRankRow {
    pub rank: Option<i64>,
    /// Third-party display metadata; never a local owner or a native notification target.
    pub user_id: Option<String>,
    pub username: Option<String>,
    pub alias_name: Option<String>,
    pub kuro_name: Option<String>,
    pub waves_id: Option<String>,
    pub total_score: Option<f64>,
    pub char_score_details: Option<Vec<RemoteCharScoreDetail>>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RemoteTotalRankData {
    /// Missing/null is incomplete; an explicitly returned empty array is a successful empty page.
    pub score_details: Vec<RemoteTotalRankRow>,
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub page_num: Option<u32>,
}

#[derive(Deserialize)]
struct Envelope {
    code: i64,
    data: Option<RemoteTotalRankData>,
}

#[derive(Clone)]
pub struct TotalRankClient {
    http: PluginHttpClient,
    base: String,
    permits: Arc<Semaphore>,
}

pub fn validate_source(base: &str) -> Result<String> {
    let url = reqwest::Url::parse(base.trim()).map_err(|_| anyhow!("练度总排行来源地址无效"))?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "练度总排行来源地址无效"
    );
    Ok(url.as_str().trim_end_matches('/').into())
}

impl TotalRankClient {
    pub fn new(http: PluginHttpClient, base: String) -> Result<Self> {
        Ok(Self {
            http,
            base: validate_source(&base)?,
            permits: Arc::new(Semaphore::new(4)),
        })
    }

    pub async fn rank(
        &self,
        request: &TotalRankRequest,
        token: &str,
    ) -> Result<RemoteTotalRankData> {
        ensure!(
            (1..=MAX_TOTAL_RANK_PAGE).contains(&request.page)
                && request.page_num == 20
                && request.version == SOURCE_RANK_VERSION
                && request.waves_id.len() <= 20
                && request.waves_id.bytes().all(|b| b.is_ascii_digit())
                && !token.trim().is_empty()
                && token.len() <= 8192,
            "练度总排行请求无效"
        );
        let mut authorization = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| anyhow!("练度总排行授权无效"))?;
        authorization.set_sensitive(true);
        let _permit = tokio::time::timeout(Duration::from_secs(5), self.permits.acquire())
            .await
            .map_err(|_| anyhow!("练度总排行请求繁忙"))?
            .map_err(|_| anyhow!("练度总排行请求已关闭"))?;
        let url = format!("{}/top/waves/total/rank", self.base);
        tokio::time::timeout(Duration::from_secs(20), async {
            let mut response = self
                .http
                .raw()
                .post(url)
                .header(AUTHORIZATION, authorization)
                .json(request)
                .timeout(Duration::from_secs(20))
                .send()
                .await
                .map_err(|_| anyhow!("练度总排行请求未完成"))?;
            ensure!(
                response.status() == reqwest::StatusCode::OK,
                "练度总排行服务未返回成功结果"
            );
            if let Some(length) = response.content_length() {
                ensure!(
                    length <= MAX_RESPONSE_BYTES as u64,
                    "练度总排行响应超过完整查询预算"
                );
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| anyhow!("练度总排行响应未完成"))?
            {
                ensure!(
                    bytes.len().saturating_add(chunk.len()) <= MAX_RESPONSE_BYTES,
                    "练度总排行响应超过完整查询预算"
                );
                bytes.extend_from_slice(&chunk);
            }
            let value: Value =
                serde_json::from_slice(&bytes).map_err(|_| anyhow!("练度总排行响应格式无效"))?;
            validate_tree(&value)?;
            let envelope: Envelope =
                serde_json::from_value(value).map_err(|_| anyhow!("练度总排行响应字段无效"))?;
            ensure!(envelope.code == 0, "练度总排行服务未返回成功结果");
            let data = envelope
                .data
                .ok_or_else(|| anyhow!("练度总排行响应缺少数据"))?;
            ensure!(
                data.score_details.len() <= 21,
                "练度总排行响应条数超过本页预算"
            );
            for row in &data.score_details {
                row.validate()?;
            }
            Ok(data)
        })
        .await
        .map_err(|_| anyhow!("练度总排行请求超时"))?
    }
}

impl RemoteTotalRankRow {
    fn validate(&self) -> Result<()> {
        for text in [
            &self.user_id,
            &self.username,
            &self.alias_name,
            &self.kuro_name,
            &self.waves_id,
        ]
        .into_iter()
        .flatten()
        {
            ensure!(
                text.len() <= 1024
                    && text.chars().count() <= 256
                    && !text.chars().any(char::is_control),
                "练度总排行文本字段无效"
            );
        }
        ensure!(
            self.waves_id.as_ref().is_none_or(|uid| uid.len() <= 128),
            "练度总排行UID过长"
        );
        validate_score(self.total_score)?;
        if let Some(characters) = &self.char_score_details {
            ensure!(
                characters.len() <= 2048,
                "练度总排行角色明细超过完整查询预算"
            );
            for character in characters {
                validate_score(character.phantom_score)?;
            }
        }
        Ok(())
    }
}

fn validate_score(value: Option<f64>) -> Result<()> {
    ensure!(
        value.is_none_or(|value| value.is_finite() && value.abs() <= 1_000_000_000_000.0),
        "练度总排行分数字段无效"
    );
    Ok(())
}

fn validate_tree(value: &Value) -> Result<()> {
    let mut stack = vec![(value, 0usize)];
    let mut count = 0;
    while let Some((value, depth)) = stack.pop() {
        count += 1;
        ensure!(
            depth <= 24 && count <= 150_000,
            "练度总排行响应结构超过完整查询预算"
        );
        match value {
            Value::Array(values) => stack.extend(values.iter().map(|v| (v, depth + 1))),
            Value::Object(values) => stack.extend(values.values().map(|v| (v, depth + 1))),
            _ => {}
        }
    }
    Ok(())
}
