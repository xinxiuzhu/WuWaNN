//! Public aggregate samples from the original rank server; no player credentials.
use std::{collections::BTreeMap, sync::Arc, time::Duration};

use anyhow::{Result, anyhow, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use serde_json::Value;

use super::PublicContentTransport;

pub const DEFAULT_RANK_BASE_URL: &str = "https://rank.kokos.icu";
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_RECORDS: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublicRankKind {
    Hold,
    Tower,
    Slash,
}
impl PublicRankKind {
    fn path(self) -> &'static str {
        match self {
            Self::Hold => "/api/waves/hold/rates",
            Self::Tower => "/api/waves/abyss/appear_rate",
            Self::Slash => "/api/waves/slash/appear_rate",
        }
    }
}

#[derive(Clone)]
pub struct RankClient {
    transport: Arc<dyn PublicContentTransport>,
    base_url: String,
}

#[derive(Debug, Clone)]
pub struct RankSnapshot {
    pub source_url: String,
    pub checked_at: DateTime<Utc>,
    pub data: RankData,
}
#[derive(Debug, Clone)]
pub enum RankData {
    Hold(HoldRates),
    Tower(TowerRates),
    Slash(SlashRates),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HoldRates {
    #[serde(default, deserialize_with = "optional_u64")]
    pub total_player_count: Option<u64>,
    pub char_hold_rate: Option<Vec<CharacterHoldRate>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CharacterHoldRate {
    #[serde(default, deserialize_with = "optional_u32")]
    pub char_id: Option<u32>,
    #[serde(default, deserialize_with = "optional_u64")]
    pub player_count: Option<u64>,
    pub hold_rate: Option<f64>,
    pub chain_hold_rate: Option<BTreeMap<String, Option<f64>>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TowerRates {
    pub appear_rate_list: Option<Vec<RateGroup>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlashRates {
    pub half_rate_list: Option<Vec<RateGroup>>,
    pub appear_rate_list: Option<Vec<RateGroup>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RateGroup {
    pub area_type: Option<String>,
    pub rates: Option<Vec<CharacterAppearRate>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CharacterAppearRate {
    #[serde(default, deserialize_with = "optional_u32")]
    pub char_id: Option<u32>,
    pub rate: Option<f64>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

fn optional_u64<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<u64>, D::Error> {
    let value = Option::<Value>::deserialize(deserializer)?;
    value
        .map(|value| match value {
            Value::Number(number) => number
                .as_u64()
                .ok_or_else(|| D::Error::custom("公开统计整数无效")),
            Value::String(text)
                if !text.is_empty()
                    && text.len() <= 20
                    && text.bytes().all(|byte| byte.is_ascii_digit()) =>
            {
                text.parse()
                    .map_err(|_| D::Error::custom("公开统计整数无效"))
            }
            _ => Err(D::Error::custom("公开统计整数无效")),
        })
        .transpose()
}
fn optional_u32<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<u32>, D::Error> {
    optional_u64(deserializer)?
        .map(|value| u32::try_from(value).map_err(|_| D::Error::custom("公开统计角色 ID 无效")))
        .transpose()
}

fn validate_value(value: &Value, depth: usize, count: &mut usize) -> Result<()> {
    *count = count
        .checked_add(1)
        .ok_or_else(|| anyhow!("公开统计内容过多"))?;
    ensure!(depth <= 24 && *count <= 100_000, "公开统计结构超过预算");
    match value {
        Value::Array(values) => {
            ensure!(values.len() <= MAX_RECORDS, "公开统计记录超过预算");
            for value in values {
                validate_value(value, depth + 1, count)?;
            }
        }
        Value::Object(values) => {
            ensure!(values.len() <= MAX_RECORDS, "公开统计字段超过预算");
            for (key, value) in values {
                ensure!(
                    key.len() <= 256 && !key.chars().any(char::is_control),
                    "公开统计字段无效"
                );
                validate_value(value, depth + 1, count)?;
            }
        }
        Value::String(text) => ensure!(
            text.len() <= 64 * 1024
                && !text
                    .chars()
                    .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t')),
            "公开统计文字无效"
        ),
        _ => {}
    }
    Ok(())
}
fn validate_rate(value: Option<f64>, maximum: f64) -> Result<()> {
    ensure!(
        value.is_none_or(|value| value.is_finite() && (0.0..=maximum).contains(&value)),
        "公开统计比例无效"
    );
    Ok(())
}
fn validate_groups(groups: Option<&[RateGroup]>) -> Result<()> {
    for group in groups.into_iter().flatten() {
        for rate in group.rates.as_deref().into_iter().flatten() {
            validate_rate(rate.rate, 1.0)?;
        }
    }
    Ok(())
}

impl RankClient {
    pub fn new(transport: Arc<dyn PublicContentTransport>, base_url: String) -> Self {
        Self {
            transport,
            base_url,
        }
    }
    pub async fn hold_rates(&self) -> Result<RankSnapshot> {
        self.read(PublicRankKind::Hold).await
    }
    pub async fn tower_rates(&self) -> Result<RankSnapshot> {
        self.read(PublicRankKind::Tower).await
    }
    pub async fn slash_rates(&self) -> Result<RankSnapshot> {
        self.read(PublicRankKind::Slash).await
    }

    async fn read(&self, kind: PublicRankKind) -> Result<RankSnapshot> {
        let base = reqwest::Url::parse(self.base_url.trim())
            .map_err(|_| anyhow!("公开统计来源地址无效"))?;
        ensure!(
            matches!(base.scheme(), "http" | "https")
                && base.host_str().is_some()
                && base.username().is_empty()
                && base.password().is_none()
                && base.query().is_none()
                && base.fragment().is_none(),
            "公开统计来源地址无效"
        );
        let source_url = format!("{}{}", base.as_str().trim_end_matches('/'), kind.path());
        let response = tokio::time::timeout(
            Duration::from_secs(20),
            self.transport.get_json(&source_url),
        )
        .await
        .map_err(|_| anyhow!("公开统计来源查询超时"))??;
        ensure!(
            serde_json::to_vec(&response)?.len() <= MAX_BYTES,
            "公开统计响应超过预算"
        );
        validate_value(&response, 0, &mut 0)?;
        ensure!(response.is_object(), "公开统计响应格式无效");
        // Only source data is projected. Never return the arbitrary upstream message.
        let data = response
            .get("data")
            .ok_or_else(|| anyhow!("公开统计数据未返回"))?;
        ensure!(data.is_object(), "公开统计数据未返回或格式无效");
        let data = match kind {
            PublicRankKind::Hold => {
                let data: HoldRates = serde_json::from_value(data.clone())
                    .map_err(|_| anyhow!("公开持有率数据格式无效"))?;
                for role in data.char_hold_rate.as_deref().into_iter().flatten() {
                    validate_rate(role.hold_rate, 100.0)?;
                    for rate in role
                        .chain_hold_rate
                        .as_ref()
                        .into_iter()
                        .flat_map(BTreeMap::values)
                    {
                        validate_rate(*rate, 100.0)?;
                    }
                }
                RankData::Hold(data)
            }
            PublicRankKind::Tower => {
                let data: TowerRates = serde_json::from_value(data.clone())
                    .map_err(|_| anyhow!("公开深塔出场率数据格式无效"))?;
                validate_groups(data.appear_rate_list.as_deref())?;
                RankData::Tower(data)
            }
            PublicRankKind::Slash => {
                let data: SlashRates = serde_json::from_value(data.clone())
                    .map_err(|_| anyhow!("公开冥海出场率数据格式无效"))?;
                validate_groups(data.half_rate_list.as_deref())?;
                validate_groups(data.appear_rate_list.as_deref())?;
                RankData::Slash(data)
            }
        };
        Ok(RankSnapshot {
            source_url,
            checked_at: Utc::now(),
            data,
        })
    }
}
