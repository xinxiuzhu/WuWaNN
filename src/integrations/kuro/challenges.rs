//! Read-only personal challenge records from the four original detail endpoints.
//! No public-cookie/index fallback, inferred unlock state, or synthetic records.
//! Optional values distinguish omitted/null fields from explicit false, zero,
//! and empty arrays. Unknown returned metadata is retained within fixed budgets.

use std::{
    collections::BTreeMap,
    io::{self, Write},
};

use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::account_overview::{optional_bool, optional_i64, optional_u32, optional_u64};
use super::{KuroClient, KuroTransport};

const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_LIST_ITEMS: usize = 2048;
const MAX_TOTAL_LIST_ITEMS: usize = 16_384;
const MAX_TOTAL_VALUES: usize = 32_768;
const MAX_OBJECT_FIELDS: usize = 128;
const MAX_NAME_BYTES: usize = 1024;
const MAX_URL_BYTES: usize = 8192;
const MAX_DESCRIPTION_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroTowerRecord {
    #[serde(default, deserialize_with = "optional_bool")]
    pub is_unlock: Option<bool>,
    /// Raw source value; do not infer an absolute timestamp or time unit.
    #[serde(default, deserialize_with = "optional_i64")]
    pub season_end_time: Option<i64>,
    #[serde(default)]
    pub difficulty_list: Option<Vec<KuroTowerDifficulty>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroTowerDifficulty {
    #[serde(default, deserialize_with = "optional_u32")]
    pub difficulty: Option<u32>,
    #[serde(default)]
    pub difficulty_name: Option<String>,
    #[serde(default)]
    pub tower_area_list: Option<Vec<KuroTowerArea>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroTowerArea {
    #[serde(default, deserialize_with = "optional_u32")]
    pub area_id: Option<u32>,
    #[serde(default)]
    pub area_name: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub star: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub max_star: Option<u32>,
    #[serde(default)]
    pub floor_list: Option<Vec<KuroTowerFloor>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroTowerFloor {
    #[serde(default, deserialize_with = "optional_u32")]
    pub floor: Option<u32>,
    #[serde(default)]
    pub pic_url: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub star: Option<u32>,
    #[serde(default)]
    pub role_list: Option<Vec<KuroTowerRole>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroTowerRole {
    #[serde(default, deserialize_with = "optional_u32")]
    pub role_id: Option<u32>,
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroHologramRecord {
    /// Original group keys; each group retains every returned difficulty in order.
    #[serde(default)]
    pub challenge_info: Option<BTreeMap<String, Vec<KuroHologramChallenge>>>,
    #[serde(default, deserialize_with = "optional_bool")]
    pub open: Option<bool>,
    #[serde(default, deserialize_with = "optional_bool")]
    pub is_unlock: Option<bool>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroHologramChallenge {
    #[serde(default, deserialize_with = "optional_u32")]
    pub challenge_id: Option<u32>,
    #[serde(default)]
    pub boss_head_icon: Option<String>,
    #[serde(default)]
    pub boss_icon_url: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub boss_level: Option<u32>,
    #[serde(default)]
    pub boss_name: Option<String>,
    /// Seconds, as consumed by the original hologram renderer.
    #[serde(default, deserialize_with = "optional_u64")]
    pub pass_time: Option<u64>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub difficulty: Option<u32>,
    #[serde(default)]
    pub roles: Option<Vec<KuroHologramRole>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroHologramRole {
    #[serde(default)]
    pub role_name: Option<String>,
    #[serde(default)]
    pub role_head_icon: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub role_level: Option<u32>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroSlashRecord {
    #[serde(default, deserialize_with = "optional_bool")]
    pub is_unlock: Option<bool>,
    /// Remaining milliseconds, not an absolute Unix timestamp.
    #[serde(default, deserialize_with = "optional_i64")]
    pub season_end_time: Option<i64>,
    #[serde(default)]
    pub difficulty_list: Option<Vec<KuroSlashDifficulty>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroSlashDifficulty {
    #[serde(default, deserialize_with = "optional_u64")]
    pub all_score: Option<u64>,
    #[serde(default)]
    pub challenge_list: Option<Vec<KuroSlashChallenge>>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub difficulty: Option<u32>,
    #[serde(default)]
    pub difficulty_name: Option<String>,
    #[serde(default, rename = "homePageBG")]
    pub home_page_bg: Option<String>,
    #[serde(default, deserialize_with = "optional_u64")]
    pub max_score: Option<u64>,
    #[serde(default)]
    pub team_icon: Option<String>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroSlashChallenge {
    #[serde(default, deserialize_with = "optional_u32")]
    pub challenge_id: Option<u32>,
    #[serde(default)]
    pub challenge_name: Option<String>,
    /// Preserve null half slots and source ordering.
    #[serde(default)]
    pub half_list: Option<Vec<Option<KuroSlashHalf>>>,
    #[serde(default)]
    pub rank: Option<String>,
    #[serde(default, deserialize_with = "optional_u64")]
    pub score: Option<u64>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroSlashHalf {
    #[serde(default)]
    pub buff_description: Option<String>,
    #[serde(default)]
    pub buff_icon: Option<String>,
    #[serde(default)]
    pub buff_name: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub buff_quality: Option<u32>,
    #[serde(default)]
    pub role_list: Option<Vec<KuroSlashRole>>,
    #[serde(default, deserialize_with = "optional_u64")]
    pub score: Option<u64>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroSlashRole {
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub role_id: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub level: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub chain: Option<u32>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroMatrixRecord {
    /// Raw source value; do not infer an absolute timestamp or time unit.
    #[serde(default, deserialize_with = "optional_i64")]
    pub end_time: Option<i64>,
    #[serde(default, deserialize_with = "optional_bool")]
    pub is_unlock: Option<bool>,
    #[serde(default)]
    pub mode_details: Option<Vec<KuroMatrixMode>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroMatrixMode {
    #[serde(default, deserialize_with = "optional_u32")]
    pub boss_count: Option<u32>,
    #[serde(default, deserialize_with = "optional_bool")]
    pub has_record: Option<bool>,
    #[serde(default, deserialize_with = "optional_bool")]
    pub is_unlock: Option<bool>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub mode_id: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub pass_boss: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub rank: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub round: Option<u32>,
    #[serde(default, deserialize_with = "optional_u64")]
    pub score: Option<u64>,
    #[serde(default)]
    pub teams: Option<Vec<KuroMatrixTeam>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroMatrixTeam {
    #[serde(default, deserialize_with = "optional_u32")]
    pub boss_count: Option<u32>,
    #[serde(default)]
    pub buffs: Option<Vec<KuroMatrixBuff>>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub pass_boss: Option<u32>,
    #[serde(default)]
    pub role_icons: Option<Vec<String>>,
    #[serde(default)]
    pub role_list: Option<Vec<KuroMatrixRole>>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub round: Option<u32>,
    #[serde(default, deserialize_with = "optional_u64")]
    pub score: Option<u64>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroMatrixBuff {
    #[serde(default)]
    pub buff_icon: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub buff_id: Option<u32>,
    #[serde(default)]
    pub buff_name: Option<String>,
    #[serde(default)]
    pub desc: Option<String>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroMatrixRole {
    #[serde(default, deserialize_with = "optional_u32")]
    pub role_id: Option<u32>,
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

impl<T: KuroTransport> KuroClient<T> {
    pub async fn tower_record(
        &self,
        uid: &str,
        server_id: Option<&str>,
    ) -> Result<KuroTowerRecord> {
        self.challenge_record("/aki/roleBox/akiBox/towerDataDetail", uid, server_id)
            .await
    }

    pub async fn hologram_record(
        &self,
        uid: &str,
        server_id: Option<&str>,
    ) -> Result<KuroHologramRecord> {
        self.challenge_record("/aki/roleBox/akiBox/challengeDetails", uid, server_id)
            .await
    }

    pub async fn slash_record(
        &self,
        uid: &str,
        server_id: Option<&str>,
    ) -> Result<KuroSlashRecord> {
        self.challenge_record("/aki/roleBox/akiBox/slashDetail", uid, server_id)
            .await
    }

    pub async fn matrix_record(
        &self,
        uid: &str,
        server_id: Option<&str>,
    ) -> Result<KuroMatrixRecord> {
        self.challenge_record("/aki/roleBox/akiBox/newTowerDetail", uid, server_id)
            .await
    }

    async fn challenge_record<R: DeserializeOwned>(
        &self,
        path: &str,
        uid: &str,
        server_id: Option<&str>,
    ) -> Result<R> {
        ensure!(
            !uid.is_empty() && uid.len() <= 40 && uid.bytes().all(|byte| byte.is_ascii_digit()),
            "鸣潮UID格式无效"
        );
        if let Some(server) = server_id {
            ensure!(
                server.len() <= 128 && !server.chars().any(char::is_control),
                "区服标识格式无效"
            );
        }
        // 四类个人挑战详情接口均仅需角色访问凭据（由 kurohead 托管注入，不附带账号 token）。
        let response = self
            .transport
            .post_form(
                path,
                super::client::role_access_headers(),
                vec![
                    ("gameId".into(), "3".into()),
                    (
                        "serverId".into(),
                        challenge_server_id(uid, server_id).into(),
                    ),
                    ("roleId".into(), uid.into()),
                ],
            )
            .await?;
        let data = decode_challenge_envelope(response)?;
        serde_json::from_value(data).map_err(|_| anyhow!("挑战记录字段格式无效"))
    }
}

// Exact original get_server_id fallback. The stored explicit server is
// authoritative when present; integer overflow can only be an unmapped
// international UID because the bounded input is already all ASCII digits.
fn challenge_server_id<'a>(uid: &str, server_id: Option<&'a str>) -> &'a str {
    if let Some(server) = server_id.filter(|server| !server.is_empty()) {
        return server;
    }
    match uid.parse::<u64>().ok() {
        Some(value) if value < 200_000_000 => "76402e5b20be2c39f095a152090afddc",
        Some(value) => match value / 100_000_000 {
            5 => "591d6af3a3090d8ea00d8f86cf6d7501",
            6 => "6eb2a235b30d05efd77bedb5cf60999e",
            7 => "86d52186155b148b5c138ceb41be9650",
            8 => "919752ae5ea09c1ced910dd668a63ffb",
            9 => "10cd7254d57e58ae560b15d51e34b4c8",
            _ => "919752ae5ea09c1ced910dd668a63ffb",
        },
        None => "919752ae5ea09c1ced910dd668a63ffb",
    }
}

pub(super) fn decode_challenge_envelope(response: Value) -> Result<Value> {
    bounded_challenge_value(&response)?;
    let object = response
        .as_object()
        .ok_or_else(|| anyhow!("挑战记录响应格式无效"))?;
    let code = object
        .get("code")
        .and_then(|value| match value {
            Value::Number(value) => value.as_i64(),
            Value::String(value) => value.parse::<i64>().ok(),
            _ => None,
        })
        .ok_or_else(|| anyhow!("挑战记录响应缺少有效状态码"))?;
    // Never propagate message/msg, serde errors, credentials, or arbitrary
    // upstream response fragments into command output.
    ensure!(
        matches!(code, 0 | 200),
        "库洛挑战记录接口返回失败（状态码 {code}）"
    );
    let data = object
        .get("data")
        .ok_or_else(|| anyhow!("挑战记录数据未返回"))?;
    let data = match data {
        Value::String(text) => {
            serde_json::from_str(text).map_err(|_| anyhow!("挑战记录数据格式无效"))?
        }
        value => value.clone(),
    };
    ensure!(data.is_object(), "挑战记录数据未返回或格式无效");
    bounded_challenge_value(&data)?;
    Ok(data)
}

fn bounded_challenge_value(value: &Value) -> Result<()> {
    struct ByteBudget(usize);
    impl Write for ByteBudget {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > self.0 {
                return Err(io::Error::other("challenge response budget"));
            }
            self.0 -= bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    // HTTP transport owns its network-body bound. This separate bound covers
    // typed parsing, stringified data, and every retained extra field.
    serde_json::to_writer(ByteBudget(MAX_RESPONSE_BYTES), value)
        .map_err(|_| anyhow!("挑战记录响应超过字节限制"))?;
    let mut values_left = MAX_TOTAL_VALUES;
    let mut list_items_left = MAX_TOTAL_LIST_ITEMS;
    validate_challenge_value(value, 0, None, &mut values_left, &mut list_items_left)
}

fn validate_challenge_value(
    value: &Value,
    depth: usize,
    key: Option<&str>,
    values_left: &mut usize,
    list_items_left: &mut usize,
) -> Result<()> {
    ensure!(depth <= 16, "挑战记录字段嵌套超过限制");
    *values_left = values_left
        .checked_sub(1)
        .ok_or_else(|| anyhow!("挑战记录字段总数超过限制"))?;
    match value {
        Value::Object(object) => {
            ensure!(
                object.len() <= MAX_OBJECT_FIELDS,
                "挑战记录对象字段数量超过限制"
            );
            for (name, value) in object {
                ensure!(
                    name.len() <= 256 && !name.chars().any(char::is_control),
                    "挑战记录字段名称无效"
                );
                validate_challenge_value(
                    value,
                    depth + 1,
                    Some(name),
                    values_left,
                    list_items_left,
                )?;
            }
        }
        Value::Array(items) => {
            ensure!(items.len() <= MAX_LIST_ITEMS, "挑战记录列表条数超过限制");
            *list_items_left = list_items_left
                .checked_sub(items.len())
                .ok_or_else(|| anyhow!("挑战记录列表总条数超过限制"))?;
            for value in items {
                validate_challenge_value(value, depth + 1, key, values_left, list_items_left)?;
            }
        }
        Value::String(text) => {
            let limit = match key {
                Some("data") => MAX_RESPONSE_BYTES,
                Some("desc" | "buffDescription") => MAX_DESCRIPTION_BYTES,
                Some("homePageBG") => MAX_URL_BYTES,
                Some(name)
                    if name.contains("Icon") || name.contains("icon") || name.ends_with("Url") =>
                {
                    MAX_URL_BYTES
                }
                _ => MAX_NAME_BYTES,
            };
            let controls_valid = key == Some("data")
                || text.chars().all(|character| {
                    !character.is_control()
                        || (matches!(key, Some("desc" | "buffDescription"))
                            && matches!(character, '\n' | '\r' | '\t'))
                });
            ensure!(
                text.len() <= limit && controls_valid,
                "挑战记录文本字段无效或超过限制"
            );
        }
        _ => {}
    }
    Ok(())
}
