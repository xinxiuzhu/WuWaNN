//! The public history file actually used by the original pool commands.
//! Returned resource IDs and names are retained independently, including IDs
//! unknown to the bundled catalog and unequal name/ID array lengths.
use std::{sync::Arc, time::Duration};

use anyhow::{Result, anyhow, ensure};
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Asia::Shanghai;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    PublicContentTransport,
    pool_sources::{POOL_PATH, ranked_sources},
};

pub const POOLS_URL: &str = "https://raw.githubusercontent.com/MoonShadow1976/WutheringWaves_OverSea_StaticAssets/main/pool_list/data/compressed_pool.json";
const MAX_POOLS: usize = 4096;
const MAX_ITEMS: usize = 64;
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const FETCH_WINDOW: Duration = Duration::from_secs(40);
const SOURCE_WINDOW: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolRecord {
    pub name: Option<String>,
    pub title: Option<String>,
    pub pool_type: Option<String>,
    pub bbs_url: Option<String>,
    pub image_url: Option<String>,
    pub five_star_ids: Option<Vec<String>>,
    pub five_star_names: Option<Vec<String>>,
    pub four_star_ids: Option<Vec<String>>,
    pub four_star_names: Option<Vec<String>>,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub start_time_text: Option<String>,
    pub end_time_text: Option<String>,
}

#[derive(Clone)]
pub struct PoolsClient {
    transport: Arc<dyn PublicContentTransport>,
}

impl PoolsClient {
    pub fn new(transport: Arc<dyn PublicContentTransport>) -> Self {
        Self { transport }
    }

    /// Fetch raw history only. The service may cache successful DTOs for one
    /// hour; every display must calculate status again with its own current time.
    pub async fn pools(&self) -> Result<Vec<PoolRecord>> {
        tokio::time::timeout(FETCH_WINDOW, self.fetch())
            .await
            .map_err(|_| anyhow!("公开卡池来源查询超时，请稍后重试"))?
    }

    async fn fetch(&self) -> Result<Vec<PoolRecord>> {
        let sources = ranked_sources(self.transport.clone()).await;
        let mut last_error = anyhow!("获取公开卡池资料失败，请稍后重试");
        for source in sources {
            let response = tokio::time::timeout(
                SOURCE_WINDOW,
                self.transport.get_json(&source.url(POOL_PATH)),
            )
            .await;
            match response {
                Ok(Ok(response)) => match parse_response(response) {
                    Ok(records) => return Ok(records),
                    Err(error) => last_error = error,
                },
                Ok(Err(_)) => last_error = anyhow!("公开卡池来源暂不可用"),
                Err(_) => last_error = anyhow!("公开卡池来源读取超时"),
            }
            // Log only a fixed public source label, never a raw server body.
            tracing::debug!(source = source.label, "公共卡池候选未完成，尝试下一来源");
        }
        Err(last_error)
    }
}

fn parse_response(response: Value) -> Result<Vec<PoolRecord>> {
    ensure!(
        serde_json::to_vec(&response)?.len() <= MAX_RESPONSE_BYTES,
        "卡池响应超过内容限制"
    );
    let rows = response
        .as_array()
        .ok_or_else(|| anyhow!("卡池资料不是列表"))?;
    ensure!(rows.len() <= MAX_POOLS, "卡池资料条数超过限制");
    rows.iter().map(parse_pool).collect()
}

fn parse_pool(row: &Value) -> Result<PoolRecord> {
    ensure!(row.is_object(), "卡池条目格式无效");
    let start_time_text = optional_text(row, "start_time", 128)?;
    let end_time_text = optional_text(row, "end_time", 128)?;
    Ok(PoolRecord {
        name: optional_text(row, "name", 1024)?,
        title: optional_text(row, "title", 1024)?,
        pool_type: optional_text(row, "pool_type", 256)?,
        bbs_url: optional_text(row, "bbs", 8192)?,
        image_url: optional_text(row, "pic", 8192)?,
        five_star_ids: optional_array(row, "five_star_ids", 128)?,
        five_star_names: optional_array(row, "five_star_names", 1024)?,
        four_star_ids: optional_array(row, "four_star_ids", 128)?,
        four_star_names: optional_array(row, "four_star_names", 1024)?,
        starts_at: start_time_text.as_deref().and_then(beijing_time),
        ends_at: end_time_text.as_deref().and_then(beijing_time),
        start_time_text,
        end_time_text,
    })
}

fn optional_text(row: &Value, key: &str, maximum: usize) -> Result<Option<String>> {
    match row.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => {
            bounded_text(value, maximum)?;
            Ok(Some(value.clone()))
        }
        _ => Err(anyhow!("卡池文本字段格式无效")),
    }
}

fn optional_array(row: &Value, key: &str, maximum: usize) -> Result<Option<Vec<String>>> {
    match row.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(values)) => {
            ensure!(values.len() <= MAX_ITEMS, "卡池资源列表超过限制");
            values
                .iter()
                .map(|value| {
                    let text = value
                        .as_str()
                        .ok_or_else(|| anyhow!("卡池资源字段不是文本"))?;
                    bounded_text(text, maximum)?;
                    Ok(text.to_owned())
                })
                .collect::<Result<Vec<_>>>()
                .map(Some)
        }
        _ => Err(anyhow!("卡池资源字段不是列表")),
    }
}

fn bounded_text(text: &str, maximum: usize) -> Result<()> {
    ensure!(
        text.len() <= maximum
            && !text
                .chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t')),
        "卡池文本超过限制或含无效字符"
    );
    Ok(())
}

fn beijing_time(text: &str) -> Option<DateTime<Utc>> {
    let naive = NaiveDateTime::parse_from_str(text.trim(), "%Y-%m-%d %H:%M:%S").ok()?;
    Shanghai
        .from_local_datetime(&naive)
        .single()
        .map(|time| time.with_timezone(&Utc))
}
