//! Original calculator protocol: explicit bound credentials, no account lookup.
//! refreshData is a remote refresh operation and must not be retried or treated
//! as a read cache by callers. No method here stores, coalesces, or retries data.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::account_overview::{
    bounded_value, optional_bool, optional_i64, optional_u32, optional_u64,
};
use super::{KuroClient, KuroTransport};

const MAX_REQUEST_ITEMS: usize = 128;
const MAX_REQUEST_BYTES: usize = 128 * 1024;
const MAX_TOTAL_VALUES: usize = 32_768;
const MAX_TOTAL_LIST_ITEMS: usize = 16_384;

/// The source declares no schema for refreshData.data. Its successful status
/// is explicit, while the bounded actual payload may be absent or null.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KuroDevelopRefresh {
    pub data: Option<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroOnlineRole {
    #[serde(default, deserialize_with = "optional_u32")]
    pub role_id: Option<u32>,
    #[serde(default)]
    pub role_name: Option<String>,
    #[serde(default)]
    pub role_icon_url: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub star_level: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub attribute_id: Option<u32>,
    #[serde(default)]
    pub attribute_name: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub weapon_type_id: Option<u32>,
    #[serde(default)]
    pub weapon_type_name: Option<String>,
    #[serde(default)]
    pub acronym: Option<String>,
    #[serde(default, deserialize_with = "optional_bool")]
    pub is_preview: Option<bool>,
    #[serde(default, deserialize_with = "optional_bool")]
    pub is_new: Option<bool>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub priority: Option<i64>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroOnlineWeapon {
    #[serde(default, deserialize_with = "optional_u32")]
    pub weapon_id: Option<u32>,
    #[serde(default)]
    pub weapon_name: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub weapon_type: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub weapon_star_level: Option<u32>,
    #[serde(default)]
    pub weapon_icon: Option<String>,
    #[serde(default, deserialize_with = "optional_bool")]
    pub is_preview: Option<bool>,
    #[serde(default, deserialize_with = "optional_bool")]
    pub is_new: Option<bool>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub priority: Option<i64>,
    #[serde(default)]
    pub acronym: Option<String>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroOnlinePhantom {
    #[serde(default, deserialize_with = "optional_u32")]
    pub phantom_id: Option<u32>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub cost: Option<u32>,
    #[serde(default)]
    pub risk: Option<String>,
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(default, deserialize_with = "optional_bool")]
    pub is_preview: Option<bool>,
    #[serde(default, deserialize_with = "optional_bool")]
    pub is_new: Option<bool>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub priority: Option<i64>,
    #[serde(default)]
    pub fetter_ids: Option<String>,
    #[serde(default)]
    pub acronym: Option<String>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroCultivateSkillLevel {
    #[serde(default, rename = "type")]
    pub skill_type: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub level: Option<u32>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroRoleCultivateStatus {
    #[serde(default, deserialize_with = "optional_u32")]
    pub role_id: Option<u32>,
    #[serde(default)]
    pub role_name: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub role_level: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub role_break_level: Option<u32>,
    #[serde(default)]
    pub skill_level_list: Option<Vec<KuroCultivateSkillLevel>>,
    #[serde(default)]
    pub skill_break_list: Option<Vec<String>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroCultivateCost {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(default, deserialize_with = "optional_u64")]
    pub num: Option<u64>,
    #[serde(default, rename = "type", deserialize_with = "optional_u32")]
    pub cost_type: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub quality: Option<u32>,
    #[serde(default, deserialize_with = "optional_bool")]
    pub is_preview: Option<bool>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroCultivateStrategy {
    #[serde(default)]
    pub post_id: Option<String>,
    #[serde(default)]
    pub post_title: Option<String>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroRoleCostDetail {
    #[serde(default)]
    pub all_cost: Option<Vec<KuroCultivateCost>>,
    #[serde(default)]
    pub missing_cost: Option<Vec<KuroCultivateCost>>,
    #[serde(default)]
    pub synthetic: Option<Vec<KuroCultivateCost>>,
    #[serde(default)]
    pub missing_role_cost: Option<Vec<KuroCultivateCost>>,
    #[serde(default)]
    pub missing_skill_cost: Option<Vec<KuroCultivateCost>>,
    #[serde(default)]
    pub missing_weapon_cost: Option<Vec<KuroCultivateCost>>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub role_id: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub weapon_id: Option<u32>,
    #[serde(default)]
    pub strategy_list: Option<Vec<KuroCultivateStrategy>>,
    #[serde(default, deserialize_with = "optional_bool")]
    pub show_strategy: Option<bool>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroBatchRoleCost {
    #[serde(default, deserialize_with = "optional_u32")]
    pub role_num: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub weapon_num: Option<u32>,
    #[serde(default)]
    pub cost_list: Option<Vec<KuroRoleCostDetail>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroSkillLevelUp {
    pub start_level: u32,
    pub end_level: u32,
}

/// Exact content fields of the original role-develop template. Skills are in
/// Kuro order: normal, skill, liberation, intro, circuit. No guessed inventory,
/// owned status, missing material count, or required proprietary weapon enters
/// this request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroRoleCostRequest {
    pub role_id: u32,
    pub role_start_level: u32,
    pub role_end_level: u32,
    pub skill_level_up_list: Vec<KuroSkillLevelUp>,
    pub advance_skill_list: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weapon_id: Option<u32>,
    pub weapon_start_level: u32,
    pub weapon_end_level: u32,
    /// Optional original template marker; not interpreted as authorization.
    #[serde(default, rename = "_category", skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
}

impl KuroRoleCostRequest {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.role_id > 0, "培养角色ID无效");
        ensure!(
            (1..=90).contains(&self.role_start_level)
                && (self.role_start_level..=90).contains(&self.role_end_level),
            "角色培养等级范围无效"
        );
        ensure!(
            self.skill_level_up_list.len() == 5
                && self.skill_level_up_list.iter().all(|skill| {
                    (1..=20).contains(&skill.start_level)
                        && (skill.start_level..=20).contains(&skill.end_level)
                }),
            "培养技能顺序或等级范围无效"
        );
        ensure!(
            (1..=90).contains(&self.weapon_start_level)
                && (self.weapon_start_level..=90).contains(&self.weapon_end_level)
                && self.weapon_id.is_none_or(|id| id > 0),
            "武器培养目标或等级范围无效"
        );
        let mut nodes = BTreeSet::new();
        for node in &self.advance_skill_list {
            ensure!(
                matches!(
                    node.as_str(),
                    "2-1" | "2-2" | "2-3" | "2-4" | "2-5" | "3-1" | "3-2" | "3-3" | "3-4" | "3-5"
                ) && nodes.insert(node.as_str()),
                "培养技能节点无效或重复"
            );
        }
        ensure!(
            self.category
                .as_deref()
                .is_none_or(|category| matches!(category, "all" | "self")),
            "培养类别标记无效"
        );
        Ok(())
    }
}

impl<T: KuroTransport> KuroClient<T> {
    /// 远程刷新计算器与背包状态，单次 POST 不重试。
    pub async fn calculator_refresh_data(
        &self,
        uid: &str,
        server_id: Option<&str>,
    ) -> Result<KuroDevelopRefresh> {
        let response = self
            .develop_role_request("/aki/calculator/refreshData", uid, server_id, Vec::new())
            .await?;
        Ok(KuroDevelopRefresh {
            data: decode_develop_envelope(response)?,
        })
    }

    pub async fn get_online_list_role(&self) -> Result<Vec<KuroOnlineRole>> {
        self.develop_catalog("/aki/calculator/listRole").await
    }

    pub async fn get_online_list_weapon(&self) -> Result<Vec<KuroOnlineWeapon>> {
        self.develop_catalog("/aki/calculator/listWeapon").await
    }

    pub async fn get_online_list_phantom(&self) -> Result<Vec<KuroOnlinePhantom>> {
        self.develop_catalog("/aki/calculator/listPhantom").await
    }

    pub async fn get_owned_role(&self, uid: &str, server_id: Option<&str>) -> Result<Vec<u32>> {
        let response = self
            .develop_role_request("/aki/calculator/queryOwnedRole", uid, server_id, Vec::new())
            .await?;
        let data = required_develop_data(response)?;
        let values = data
            .as_array()
            .ok_or_else(|| anyhow!("已拥有角色列表格式无效"))?;
        values
            .iter()
            .map(|value| {
                match value {
                    Value::Number(value) => value.as_u64().and_then(|id| u32::try_from(id).ok()),
                    Value::String(value)
                        if value.len() <= 64
                            && !value.is_empty()
                            && value.bytes().all(|byte| byte.is_ascii_digit()) =>
                    {
                        value.parse::<u32>().ok()
                    }
                    _ => None,
                }
                .ok_or_else(|| anyhow!("已拥有角色ID格式无效"))
            })
            .collect()
    }

    pub async fn get_develop_role_cultivate_status(
        &self,
        uid: &str,
        server_id: Option<&str>,
        ids: &[u32],
    ) -> Result<Vec<KuroRoleCultivateStatus>> {
        ensure!(
            !ids.is_empty() && ids.len() <= MAX_REQUEST_ITEMS && ids.iter().all(|id| *id > 0),
            "培养状态查询角色数量或ID无效"
        );
        let response = self
            .develop_role_request(
                "/aki/calculator/roleCultivateStatus",
                uid,
                server_id,
                vec![(
                    "ids".into(),
                    ids.iter().map(u32::to_string).collect::<Vec<_>>().join(","),
                )],
            )
            .await?;
        parse_develop_response(response)
    }

    pub async fn get_batch_role_cost(
        &self,
        uid: &str,
        server_id: Option<&str>,
        content: &[KuroRoleCostRequest],
    ) -> Result<KuroBatchRoleCost> {
        ensure!(
            !content.is_empty() && content.len() <= MAX_REQUEST_ITEMS,
            "批量培养角色数量无效或超过限制"
        );
        let mut ids = BTreeSet::new();
        for role in content {
            role.validate()?;
            ensure!(ids.insert(role.role_id), "批量培养包含重复角色");
        }
        let content = serde_json::to_string(content).map_err(|_| anyhow!("培养请求编码失败"))?;
        ensure!(content.len() <= MAX_REQUEST_BYTES, "培养请求超过字节限制");
        let response = self
            .develop_role_request(
                "/aki/calculator/batchRoleCost",
                uid,
                server_id,
                vec![("content".into(), content)],
            )
            .await?;
        parse_develop_response(response)
    }

    async fn develop_catalog<R: DeserializeOwned>(&self, path: &str) -> Result<R> {
        // 目录接口仅需账号级凭据（由 kurohead 托管注入）。
        let response = self
            .transport
            .post_form(path, super::client::account_headers(), Vec::new())
            .await?;
        parse_develop_response(response)
    }

    async fn develop_role_request(
        &self,
        path: &str,
        uid: &str,
        server_id: Option<&str>,
        extra_form: Vec<(String, String)>,
    ) -> Result<Value> {
        ensure!(
            !uid.is_empty() && uid.len() <= 40 && uid.bytes().all(|byte| byte.is_ascii_digit()),
            "培养UID格式无效"
        );
        if let Some(server) = server_id {
            ensure!(
                server.len() <= 128 && !server.chars().any(char::is_control),
                "区服标识格式无效"
            );
        }
        let mut body = vec![
            ("roleId".into(), uid.into()),
            ("serverId".into(), develop_server_id(uid, server_id).into()),
        ];
        body.extend(extra_form);
        // 角色培养计算接口同时需要账号级与角色级凭据（由 kurohead 托管注入）。
        self.transport
            .post_form(path, super::client::account_and_role_headers(), body)
            .await
    }
}

// requests.py:113..118 / api.py:4..14: explicit server first, then the original
// CN/international UID partition. No credential or account inference occurs.
fn develop_server_id<'a>(uid: &str, server_id: Option<&'a str>) -> &'a str {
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

fn decode_develop_envelope(response: Value) -> Result<Option<Value>> {
    bounded_develop_value(&response)?;
    let object = response
        .as_object()
        .ok_or_else(|| anyhow!("培养响应格式无效"))?;
    let code = object
        .get("code")
        .and_then(|value| match value {
            Value::Number(value) => value.as_i64(),
            Value::String(value) => value.parse::<i64>().ok(),
            _ => None,
        })
        .ok_or_else(|| anyhow!("培养响应缺少有效状态码"))?;
    ensure!(
        matches!(code, 0 | 200),
        "库洛培养接口返回失败（状态码 {code}）"
    );
    // Never include message/msg, token, DID, b-at, response fragments, or serde
    // error strings in a user-facing error. Null data is valid only for refresh.
    Ok(object.get("data").filter(|data| !data.is_null()).cloned())
}

fn required_develop_data(response: Value) -> Result<Value> {
    let data = decode_develop_envelope(response)?.ok_or_else(|| anyhow!("培养数据未返回"))?;
    let data = match data {
        Value::String(text) => {
            serde_json::from_str(&text).map_err(|_| anyhow!("培养数据格式无效"))?
        }
        data => data,
    };
    bounded_develop_value(&data)?;
    Ok(data)
}

fn parse_develop_response<R: DeserializeOwned>(response: Value) -> Result<R> {
    serde_json::from_value(required_develop_data(response)?)
        .map_err(|_| anyhow!("培养数据字段格式无效"))
}

fn bounded_develop_value(value: &Value) -> Result<()> {
    // Shared limits: four MiB serialized bytes, depth 16, 128 fields per object,
    // 2048 entries per array, bounded names/URLs, and control validation.
    bounded_value(value).map_err(|_| anyhow!("培养响应无效或超过限制"))?;
    let mut values_left = MAX_TOTAL_VALUES;
    let mut list_items_left = MAX_TOTAL_LIST_ITEMS;
    count_develop_value(value, &mut values_left, &mut list_items_left)
}

fn count_develop_value(
    value: &Value,
    values_left: &mut usize,
    list_items_left: &mut usize,
) -> Result<()> {
    *values_left = values_left
        .checked_sub(1)
        .ok_or_else(|| anyhow!("培养响应字段总数超过限制"))?;
    match value {
        Value::Object(object) => {
            for value in object.values() {
                count_develop_value(value, values_left, list_items_left)?;
            }
        }
        Value::Array(items) => {
            *list_items_left = list_items_left
                .checked_sub(items.len())
                .ok_or_else(|| anyhow!("培养响应列表总条数超过限制"))?;
            for value in items {
                count_develop_value(value, values_left, list_items_left)?;
            }
        }
        _ => {}
    }
    Ok(())
}
