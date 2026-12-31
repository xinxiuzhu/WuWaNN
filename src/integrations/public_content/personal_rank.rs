//! Original personal character-rank protocol: ordered score and damage records.
//! The result identifies an uploaded record; it is not a new local calculation.
use super::character_rank::{RemoteCharacterRankRow, validate_source};
use crate::charinfo::simulation::validate_uid;
use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::PluginHttpClient;
use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;

const MAX_BYTES: usize = 128 * 1024;
#[derive(Clone, Debug, Serialize)]
pub struct PersonalRankRequest {
    pub char_id: u32,
    pub waves_id: String,
}
#[derive(Clone, Debug)]
pub struct PersonalRankRecords {
    pub uid: String,
    pub character_id: u32,
    /// The source response orders the score record first, damage record second.
    pub score: Option<RemoteCharacterRankRow>,
    pub damage: Option<RemoteCharacterRankRow>,
}
#[derive(Clone, Debug, Default)]
pub struct PersonalRankDisplay {
    pub score: Option<u64>,
    pub damage: Option<u64>,
}
impl PersonalRankDisplay {
    pub fn is_empty(&self) -> bool {
        self.score.is_none() && self.damage.is_none()
    }
}
#[async_trait]
pub trait PersonalRankApi: Send + Sync {
    async fn read(
        &self,
        base: &str,
        request: &PersonalRankRequest,
        token: &str,
    ) -> Result<PersonalRankRecords>;
}
#[derive(Clone)]
pub struct PersonalRankClient {
    http: PluginHttpClient,
    permits: Arc<Semaphore>,
}
#[derive(Deserialize)]
struct Envelope {
    code: i64,
    data: Option<Vec<RemoteCharacterRankRow>>,
}
impl PersonalRankClient {
    pub fn new(http: PluginHttpClient) -> Self {
        Self {
            http,
            permits: Arc::new(Semaphore::new(4)),
        }
    }
}
#[async_trait]
impl PersonalRankApi for PersonalRankClient {
    async fn read(
        &self,
        base: &str,
        request: &PersonalRankRequest,
        token: &str,
    ) -> Result<PersonalRankRecords> {
        validate_uid(&request.waves_id)?;
        ensure!(request.char_id > 0, "个人排名角色 ID 无效");
        let base = validate_source(base)?;
        ensure!(
            !token.trim().is_empty() && token.len() <= 8192,
            "个人排名服务授权未配置"
        );
        let mut authorization = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| anyhow!("个人排名服务授权无效"))?;
        authorization.set_sensitive(true);
        let _permit = tokio::time::timeout(Duration::from_secs(3), self.permits.acquire())
            .await
            .map_err(|_| anyhow!("个人排名查询繁忙"))?
            .map_err(|_| anyhow!("个人排名查询已关闭"))?;
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut response = self
                .http
                .raw()
                .post(format!("{base}/top/waves/one"))
                .header(AUTHORIZATION, authorization)
                .json(request)
                .timeout(Duration::from_secs(10))
                .send()
                .await
                .map_err(|_| anyhow!("个人排名查询未完成"))?;
            ensure!(
                response.status() == reqwest::StatusCode::OK,
                "个人排名服务未返回成功结果"
            );
            ensure!(
                response
                    .content_length()
                    .is_none_or(|n| n <= MAX_BYTES as u64),
                "个人排名响应超过预算"
            );
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| anyhow!("个人排名响应未完成"))?
            {
                ensure!(
                    chunk.len() <= MAX_BYTES.saturating_sub(bytes.len()),
                    "个人排名响应超过预算"
                );
                bytes.extend_from_slice(&chunk);
            }
            let value: Value =
                serde_json::from_slice(&bytes).map_err(|_| anyhow!("个人排名响应格式无效"))?;
            let mut pending = vec![(&value, 0usize)];
            let mut nodes = 0;
            while let Some((value, depth)) = pending.pop() {
                nodes += 1;
                ensure!(nodes <= 4096 && depth <= 16, "个人排名响应结构超过预算");
                match value {
                    Value::Array(values) => {
                        pending.extend(values.iter().map(|value| (value, depth + 1)))
                    }
                    Value::Object(values) => {
                        pending.extend(values.values().map(|value| (value, depth + 1)))
                    }
                    _ => {}
                }
            }
            let envelope: Envelope =
                serde_json::from_value(value).map_err(|_| anyhow!("个人排名响应字段无效"))?;
            ensure!(envelope.code == 0, "个人排名查询未成功");
            let rows = envelope
                .data
                .ok_or_else(|| anyhow!("个人排名响应缺少记录"))?;
            ensure!(rows.len() <= 16, "个人排名响应记录数量超过预算");
            for row in &rows {
                validate_row(row, request)?;
            }
            let mut rows = rows.into_iter();
            Ok(PersonalRankRecords {
                uid: request.waves_id.clone(),
                character_id: request.char_id,
                score: rows.next(),
                damage: rows.next(),
            })
        })
        .await
        .map_err(|_| anyhow!("个人排名查询超时"))?
    }
}

pub(crate) fn validate_row(
    row: &RemoteCharacterRankRow,
    request: &PersonalRankRequest,
) -> Result<()> {
    ensure!(
        row.waves_id.as_deref() == Some(request.waves_id.as_str())
            && row.char_id == Some(request.char_id),
        "个人排名返回 UID 或角色不一致"
    );
    for text in [
        &row.user_id,
        &row.username,
        &row.alias_name,
        &row.kuro_name,
        &row.waves_id,
        &row.sonata_name,
        &row.phantom_score_bg,
        &row.expected_name,
    ]
    .into_iter()
    .flatten()
    {
        ensure!(
            text.len() <= 1024
                && text.chars().count() <= 256
                && !text.chars().any(char::is_control),
            "个人排名文本字段无效"
        );
    }
    ensure!(
        row.rank
            .is_none_or(|rank| (-1..=1_000_000_000).contains(&rank)),
        "个人排名名次无效"
    );
    for number in [row.phantom_score, row.expected_damage]
        .into_iter()
        .flatten()
    {
        ensure!(
            number.is_finite() && (0.0..=1e15).contains(&number),
            "个人排名数值字段无效"
        );
    }
    ensure!(
        row.level.is_none_or(|v| (1..=90).contains(&v))
            && row.chain.is_none_or(|v| v <= 6)
            && row.weapon_id.is_none_or(|v| v > 0)
            && row.weapon_level.is_none_or(|v| (1..=90).contains(&v))
            && row.weapon_reson_level.is_none_or(|v| (1..=5).contains(&v)),
        "个人排名角色装备字段无效"
    );
    Ok(())
}
