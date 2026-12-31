//! Authorized third-party rankings. This protocol never accepts Kuro credentials.
use anyhow::{Result, anyhow, ensure};
use nuono_plugin::PluginHttpClient;
use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;

pub const DEFAULT_GACHA_RANK_BASE_URL: &str = "https://rank.kokos.icu";
const MAX_RESPONSE: usize = 4 * 1024 * 1024;
#[derive(Clone, Debug, Serialize)]
pub struct GachaRankRequest {
    pub page: u8,
    pub page_num: u8,
    pub waves_id: String,
    pub version: String,
    pub rank_type: String,
    pub waves_id_list: Vec<String>,
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RemoteGachaRankRow {
    pub rank: Option<u64>,
    pub waves_id: Option<String>,
    /// Third-party display metadata only. Never an owner key or native recipient.
    pub user_id: Option<String>,
    pub kuro_name: Option<String>,
    pub alias_name: Option<String>,
    pub value: Option<f64>,
    pub total_pulls: Option<u64>,
    pub avg_gold: Option<f64>,
    pub avg_up: Option<f64>,
    pub max_consecutive_up: Option<u64>,
    pub max_consecutive_non_up: Option<u64>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct RemoteGachaRankData {
    /// A missing/null list is not a successful empty response.
    pub rank_list: Vec<RemoteGachaRankRow>,
    #[serde(default)]
    pub total_page: Option<u64>,
    #[serde(default)]
    pub user_rank: Option<RemoteGachaRankRow>,
}
#[derive(Deserialize)]
struct Envelope {
    code: i64,
    data: Option<RemoteGachaRankData>,
}

#[derive(Clone)]
pub struct GachaRankClient {
    http: PluginHttpClient,
    base: String,
    permits: Arc<Semaphore>,
}
pub fn validate_source(base: &str) -> Result<String> {
    let url = reqwest::Url::parse(base.trim()).map_err(|_| anyhow!("抽卡排行来源地址无效"))?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "抽卡排行来源地址无效"
    );
    Ok(url.as_str().trim_end_matches('/').into())
}
impl GachaRankClient {
    pub fn new(http: PluginHttpClient, base: String) -> Result<Self> {
        Ok(Self {
            http,
            base: validate_source(&base)?,
            permits: Arc::new(Semaphore::new(4)),
        })
    }
    pub async fn rank(
        &self,
        request: &GachaRankRequest,
        token: &str,
    ) -> Result<RemoteGachaRankData> {
        ensure!(
            (1..=10).contains(&request.page) && request.page_num == 20,
            "抽卡排行请求页码无效"
        );
        ensure!(
            matches!(
                request.rank_type.as_str(),
                "character_event"
                    | "weapon_event"
                    | "lucky_rank"
                    | "unlucky_rank"
                    | "character_event_rate"
                    | "weapon_event_rate"
            ),
            "抽卡排行指标无效"
        );
        ensure!(
            request.waves_id_list.len() <= 2048
                && request.waves_id.len() <= 128
                && request.waves_id_list.iter().all(|uid| !uid.is_empty()
                    && uid.len() <= 128
                    && !uid.chars().any(char::is_control))
                && !request.waves_id.chars().any(char::is_control)
                && request.version.len() <= 128
                && !token.trim().is_empty()
                && token.len() <= 8192,
            "抽卡排行请求无效"
        );
        ensure!(
            serde_json::to_vec(request)?.len() <= 512 * 1024,
            "抽卡排行请求超过预算"
        );
        let mut authorization = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| anyhow!("抽卡排行授权无效"))?;
        authorization.set_sensitive(true);
        let _permit = tokio::time::timeout(Duration::from_secs(5), self.permits.acquire())
            .await
            .map_err(|_| anyhow!("抽卡排行请求繁忙"))?
            .map_err(|_| anyhow!("抽卡排行请求已关闭"))?;
        let url = format!("{}/top/waves/gacha/rank", self.base);
        // No reqwest/header/serde body errors are exposed: each can include secrets or upstream text.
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
                .map_err(|_| anyhow!("抽卡排行请求未完成"))?;
            ensure!(
                response.status() == reqwest::StatusCode::OK,
                "抽卡排行服务未返回成功结果"
            );
            if let Some(length) = response.content_length() {
                ensure!(length <= MAX_RESPONSE as u64, "抽卡排行响应超过预算");
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| anyhow!("抽卡排行响应未完成"))?
            {
                ensure!(
                    bytes.len().saturating_add(chunk.len()) <= MAX_RESPONSE,
                    "抽卡排行响应超过预算"
                );
                bytes.extend_from_slice(&chunk);
            }
            let value: Value =
                serde_json::from_slice(&bytes).map_err(|_| anyhow!("抽卡排行响应格式无效"))?;
            validate_tree(&value)?;
            let envelope: Envelope =
                serde_json::from_value(value).map_err(|_| anyhow!("抽卡排行响应字段无效"))?;
            ensure!(envelope.code == 0, "抽卡排行服务未返回成功结果");
            let data = envelope
                .data
                .ok_or_else(|| anyhow!("抽卡排行响应缺少数据"))?;
            ensure!(
                data.rank_list.len() <= 20 && data.total_page.is_none_or(|n| n <= 1_000_000),
                "抽卡排行响应条数无效"
            );
            for row in data.rank_list.iter().chain(data.user_rank.iter()) {
                row.validate()?;
            }
            Ok(data)
        })
        .await
        .map_err(|_| anyhow!("抽卡排行请求超时"))?
    }
}
impl RemoteGachaRankRow {
    fn validate(&self) -> Result<()> {
        for text in [
            &self.waves_id,
            &self.user_id,
            &self.kuro_name,
            &self.alias_name,
        ]
        .into_iter()
        .flatten()
        {
            ensure!(
                text.len() <= 1024
                    && text.chars().count() <= 256
                    && !text.chars().any(char::is_control),
                "抽卡排行文本字段无效"
            );
        }
        ensure!(
            self.waves_id.as_ref().is_none_or(|uid| uid.len() <= 128),
            "抽卡排行UID过长"
        );
        for value in [self.value, self.avg_gold, self.avg_up]
            .into_iter()
            .flatten()
        {
            ensure!(
                value.is_finite() && (0.0..=1_000_000_000_000.0).contains(&value),
                "抽卡排行数值无效"
            );
        }
        Ok(())
    }
}
fn validate_tree(value: &Value) -> Result<()> {
    let mut stack = vec![(value, 0usize)];
    let mut count = 0;
    while let Some((value, depth)) = stack.pop() {
        count += 1;
        ensure!(depth <= 24 && count <= 100_000, "抽卡排行响应结构超过预算");
        match value {
            Value::Array(values) => stack.extend(values.iter().map(|v| (v, depth + 1))),
            Value::Object(values) => stack.extend(values.values().map(|v| (v, depth + 1))),
            _ => {}
        }
    }
    Ok(())
}
