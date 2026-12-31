//! Original character ranking JSON protocol; returned identifiers are display metadata.
use anyhow::{Result, anyhow, ensure};
use nuono_plugin::PluginHttpClient;
use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;

pub const DEFAULT_CHARACTER_RANK_BASE_URL: &str = "https://rank.kokos.icu";
const MAX_BYTES: usize = 4 * 1024 * 1024;
#[derive(Clone, Debug, Serialize)]
pub struct CharacterRankRequest {
    pub char_id: u32,
    pub page: u8,
    pub page_num: u8,
    pub rank_type: u8,
    pub waves_id: String,
    pub version: String,
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RemoteCharacterRankRow {
    pub rank: Option<i64>,
    pub user_id: Option<String>,
    pub username: Option<String>,
    pub alias_name: Option<String>,
    pub kuro_name: Option<String>,
    pub waves_id: Option<String>,
    pub char_id: Option<u32>,
    pub level: Option<u32>,
    pub chain: Option<u32>,
    pub weapon_id: Option<u32>,
    pub weapon_level: Option<u32>,
    pub weapon_reson_level: Option<u32>,
    pub sonata_name: Option<String>,
    pub phantom_score: Option<f64>,
    pub phantom_score_bg: Option<String>,
    pub expected_damage: Option<f64>,
    pub expected_name: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct RemoteCharacterRankData {
    pub details: Vec<RemoteCharacterRankRow>,
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub page_num: Option<u32>,
}
#[derive(Deserialize)]
struct Envelope {
    code: i64,
    data: Option<RemoteCharacterRankData>,
}
#[derive(Clone)]
pub struct CharacterRankClient {
    http: PluginHttpClient,
    base: String,
    permits: Arc<Semaphore>,
}
pub fn validate_source(base: &str) -> Result<String> {
    let url = reqwest::Url::parse(base.trim()).map_err(|_| anyhow!("角色总排行来源地址无效"))?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "角色总排行来源地址无效"
    );
    Ok(url.as_str().trim_end_matches('/').into())
}
impl CharacterRankClient {
    pub fn new(http: PluginHttpClient, base: String) -> Result<Self> {
        Ok(Self {
            http,
            base: validate_source(&base)?,
            permits: Arc::new(Semaphore::new(4)),
        })
    }
    pub async fn rank(
        &self,
        request: &CharacterRankRequest,
        token: &str,
    ) -> Result<RemoteCharacterRankData> {
        ensure!(
            request.char_id > 0
                && (1..=5).contains(&request.page)
                && request.page_num == 20
                && matches!(request.rank_type, 1 | 2)
                && request.version == crate::rank::SOURCE_RANK_VERSION
                && request.waves_id.len() <= 20
                && request.waves_id.bytes().all(|b| b.is_ascii_digit())
                && !token.trim().is_empty()
                && token.len() <= 8192,
            "角色总排行请求无效"
        );
        let mut authorization = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| anyhow!("角色总排行授权无效"))?;
        authorization.set_sensitive(true);
        let _permit = tokio::time::timeout(Duration::from_secs(5), self.permits.acquire())
            .await
            .map_err(|_| anyhow!("角色总排行请求繁忙"))?
            .map_err(|_| anyhow!("角色总排行已关闭"))?;
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut response = self
                .http
                .raw()
                .post(format!("{}/top/waves/rank", self.base))
                .header(AUTHORIZATION, authorization)
                .json(request)
                .timeout(Duration::from_secs(10))
                .send()
                .await
                .map_err(|_| anyhow!("角色总排行请求未完成"))?;
            ensure!(
                response.status() == reqwest::StatusCode::OK,
                "角色总排行服务未返回成功结果"
            );
            ensure!(
                response
                    .content_length()
                    .is_none_or(|n| n <= MAX_BYTES as u64),
                "角色总排行响应超过完整预算"
            );
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| anyhow!("角色总排行响应未完成"))?
            {
                ensure!(
                    bytes.len().saturating_add(chunk.len()) <= MAX_BYTES,
                    "角色总排行响应超过完整预算"
                );
                bytes.extend_from_slice(&chunk);
            }
            let value: Value =
                serde_json::from_slice(&bytes).map_err(|_| anyhow!("角色总排行响应格式无效"))?;
            let mut stack = vec![(&value, 0usize)];
            let mut nodes = 0;
            while let Some((value, depth)) = stack.pop() {
                nodes += 1;
                ensure!(
                    nodes <= 100_000 && depth <= 24,
                    "角色总排行响应结构超过预算"
                );
                match value {
                    Value::Array(v) => stack.extend(v.iter().map(|v| (v, depth + 1))),
                    Value::Object(v) => stack.extend(v.values().map(|v| (v, depth + 1))),
                    _ => {}
                }
            }
            let envelope: Envelope =
                serde_json::from_value(value).map_err(|_| anyhow!("角色总排行响应字段无效"))?;
            ensure!(envelope.code == 0, "角色总排行服务未返回成功结果");
            let data = envelope
                .data
                .ok_or_else(|| anyhow!("角色总排行响应缺少数据"))?;
            ensure!(data.details.len() <= 21, "角色总排行响应超过21项完整页预算");
            for row in &data.details {
                row.validate()?;
            }
            Ok(data)
        })
        .await
        .map_err(|_| anyhow!("角色总排行请求超时"))?
    }
}
impl RemoteCharacterRankRow {
    fn validate(&self) -> Result<()> {
        for text in [
            &self.user_id,
            &self.username,
            &self.alias_name,
            &self.kuro_name,
            &self.waves_id,
            &self.sonata_name,
            &self.phantom_score_bg,
            &self.expected_name,
        ]
        .into_iter()
        .flatten()
        {
            ensure!(
                text.len() <= 1024
                    && text.chars().count() <= 256
                    && !text.chars().any(char::is_control),
                "角色总排行文本字段无效"
            );
        }
        for number in [self.phantom_score, self.expected_damage]
            .into_iter()
            .flatten()
        {
            ensure!(
                number.is_finite() && number.abs() <= 1e15,
                "角色总排行数值字段无效"
            );
        }
        Ok(())
    }
}
