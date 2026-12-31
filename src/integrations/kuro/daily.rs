use anyhow::{Result, anyhow};
use serde_json::Value;

use super::{
    KuroClient, KuroTransport,
    client::{decode_json_data, json_integer},
    response::KuroEnvelope,
};

/// A named widget counter, used by the radio and weekly exploration progress.
/// Missing values remain unknown: an absent counter is not a completed zero task.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KuroDailyProgress {
    pub name: String,
    pub current: Option<i64>,
    pub total: Option<i64>,
}

impl KuroDailyProgress {
    pub(super) fn from_value(value: &Value) -> Option<Self> {
        value.as_object()?;
        Some(Self {
            name: value
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            current: value.get("cur").and_then(json_integer),
            total: value.get("total").and_then(json_integer),
        })
    }
}

/// The account endpoint's supplementary note counters, separate from the widget.
/// Fetch only for the full card so background energy checks keep one widget read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KuroDailyAccountInfo {
    pub name: String,
    pub uid: Option<String>,
    pub active_days: Option<i64>,
    /// Raw `weeklyInstCount`; the legacy card displays limit minus this value.
    pub weekly_instance_count: Option<i64>,
    pub weekly_instance_limit: Option<i64>,
    pub store_energy: Option<i64>,
    pub store_energy_limit: Option<i64>,
    pub rogue_score: Option<i64>,
    pub rogue_score_limit: Option<i64>,
}

impl KuroDailyAccountInfo {
    fn from_value(data: &Value) -> Result<Self> {
        if !data.is_object() {
            return Err(anyhow!("库洛每日账户数据格式错误"));
        }
        Ok(Self {
            name: data
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("漂泊者")
                .to_string(),
            uid: data.get("id").and_then(json_identifier),
            active_days: data.get("activeDays").and_then(json_integer),
            weekly_instance_count: data.get("weeklyInstCount").and_then(json_integer),
            weekly_instance_limit: data.get("weeklyInstCountLimit").and_then(json_integer),
            store_energy: data.get("storeEnergy").and_then(json_integer),
            store_energy_limit: data.get("storeEnergyLimit").and_then(json_integer),
            // The upstream spelling is rougeScore, not rogueScore.
            rogue_score: data.get("rougeScore").and_then(json_integer),
            rogue_score_limit: data.get("rougeScoreLimit").and_then(json_integer),
        })
    }
}

pub(super) fn json_identifier(value: &Value) -> Option<String> {
    match value {
        Value::String(value) if !value.trim().is_empty() => Some(value.clone()),
        Value::Number(value) => value.as_u64().map(|value| value.to_string()),
        _ => None,
    }
}

impl<T: KuroTransport> KuroClient<T> {
    pub async fn daily_account_info(
        &self,
        uid: &str,
        server_id: Option<&str>,
    ) -> Result<KuroDailyAccountInfo> {
        let value = self
            .transport
            .post_form(
                "/aki/roleBox/akiBox/baseData",
                super::client::role_access_headers(),
                vec![
                    ("gameId".to_string(), "3".to_string()),
                    (
                        "serverId".to_string(),
                        server_id.unwrap_or_default().to_string(),
                    ),
                    ("roleId".to_string(), uid.to_string()),
                ],
            )
            .await?;
        let envelope: KuroEnvelope<Value> = serde_json::from_value(value)?;
        if !matches!(envelope.code, 0 | 200) {
            return Err(anyhow!(envelope.message));
        }
        let data =
            decode_json_data(envelope.data).ok_or_else(|| anyhow!("库洛每日账户数据为空"))?;
        KuroDailyAccountInfo::from_value(&data)
    }
}
