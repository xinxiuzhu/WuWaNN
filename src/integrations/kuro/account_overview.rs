//! Read-only typed snapshots for the original exploreIndex and skinData APIs.
//! Absent/null fields stay unknown; an explicit empty array is a known empty list.

use std::{
    collections::BTreeMap,
    io::{self, Write},
};

use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use serde_json::Value;

use super::{KuroClient, KuroTransport};

const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_NAME_BYTES: usize = 1024;
const MAX_URL_BYTES: usize = 8192;
const MAX_REGIONS: usize = 32;
const MAX_AREAS_PER_REGION: usize = 256;
const MAX_AREAS: usize = 1024;
const MAX_PROGRESS_PER_AREA: usize = 64;
const MAX_PROGRESS_ITEMS: usize = 16_384;
const MAX_SKINS_PER_CATEGORY: usize = 2048;
const MAX_SKINS: usize = 8192;
const MAX_EXTRA_FIELDS: usize = 128;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroExploreInfo {
    #[serde(default, deserialize_with = "optional_bool")]
    pub open: Option<bool>,
    #[serde(default, rename = "exploreList")]
    pub regions: Option<Vec<KuroExploreRegion>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroExploreRegion {
    pub country: Option<KuroExploreCountry>,
    #[serde(default, deserialize_with = "optional_progress")]
    pub country_progress: Option<f64>,
    #[serde(default, rename = "areaInfoList")]
    pub areas: Option<Vec<KuroExploreArea>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroExploreCountry {
    #[serde(default, deserialize_with = "optional_u64")]
    pub country_id: Option<u64>,
    pub country_name: Option<String>,
    pub bg_color: Option<String>,
    pub detail_page_dark_color: Option<String>,
    pub detail_page_light_color: Option<String>,
    pub detail_page_area_mask_color: Option<String>,
    pub detail_page_font_color: Option<String>,
    pub detail_page_pic: Option<String>,
    pub detail_page_image: Option<String>,
    pub detail_page_area_pic: Option<String>,
    pub detail_page_progress_color: Option<String>,
    pub home_page_icon: Option<String>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroExploreArea {
    #[serde(default, deserialize_with = "optional_u64")]
    pub area_id: Option<u64>,
    pub area_name: Option<String>,
    pub area_pic: Option<String>,
    #[serde(default, deserialize_with = "optional_progress")]
    pub area_progress: Option<f64>,
    #[serde(default, rename = "itemList")]
    pub items: Option<Vec<KuroExploreProgress>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KuroExploreProgress {
    pub name: Option<String>,
    pub icon: Option<String>,
    #[serde(default, deserialize_with = "optional_progress")]
    pub progress: Option<f64>,
    #[serde(default, rename = "type", deserialize_with = "optional_u32")]
    pub item_type: Option<u32>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

/// The five categories actually declared by the original SkinData model.
/// Future categories remain in bounded additional_fields instead of inventing
/// endpoint names, ownership, or zero counters for unreturned collections.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroSkinInfo {
    #[serde(default, rename = "roleSkinList")]
    pub role_skins: Option<Vec<KuroRoleSkin>>,
    #[serde(default, rename = "weaponSkinList")]
    pub weapon_skins: Option<Vec<KuroWeaponSkin>>,
    #[serde(default, rename = "calabashSkinList")]
    pub calabash_skins: Option<Vec<KuroCalabashSkin>>,
    #[serde(default, rename = "equipSkinList")]
    pub equip_skins: Option<Vec<KuroEquipSkin>>,
    #[serde(default, rename = "roleDecorationList")]
    pub role_decorations: Option<Vec<KuroRoleDecoration>>,
    #[serde(default, deserialize_with = "optional_bool")]
    pub show_to_guest: Option<bool>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroRoleSkin {
    pub acronym: Option<String>,
    #[serde(default, deserialize_with = "optional_bool")]
    pub is_addition: Option<bool>,
    pub pic_url: Option<String>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub priority: Option<i64>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub quality: Option<u32>,
    pub quality_name: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub role_id: Option<u32>,
    pub role_name: Option<String>,
    pub skin_icon: Option<String>,
    #[serde(default, deserialize_with = "optional_u64")]
    pub skin_id: Option<u64>,
    pub skin_name: Option<String>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroWeaponSkin {
    #[serde(default, deserialize_with = "optional_bool")]
    pub is_addition: Option<bool>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub priority: Option<i64>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub quality: Option<u32>,
    pub quality_name: Option<String>,
    pub skin_icon: Option<String>,
    #[serde(default, deserialize_with = "optional_u64")]
    pub skin_id: Option<u64>,
    pub skin_name: Option<String>,
    pub weapon_type_icon: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub weapon_type_id: Option<u32>,
    pub weapon_type_name: Option<String>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroCalabashSkin {
    #[serde(default, deserialize_with = "optional_u32")]
    pub quality: Option<u32>,
    pub quality_icon: Option<String>,
    pub skin_icon: Option<String>,
    #[serde(default, deserialize_with = "optional_u64")]
    pub skin_id: Option<u64>,
    pub skin_name: Option<String>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroEquipSkin {
    #[serde(default, deserialize_with = "optional_u32")]
    pub quality: Option<u32>,
    pub skin_icon: Option<String>,
    #[serde(default, deserialize_with = "optional_u64")]
    pub skin_id: Option<u64>,
    pub skin_name: Option<String>,
    pub skin_type: Option<String>,
    pub skin_type_icon: Option<String>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroRoleDecoration {
    pub icon: Option<String>,
    #[serde(default, deserialize_with = "optional_u64")]
    pub id: Option<u64>,
    pub name: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub quality: Option<u32>,
    pub skin_owners: Option<Vec<u32>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

impl KuroExploreInfo {
    pub fn from_value(value: Value) -> Result<Self> {
        bounded_value(&value)?;
        let info: Self =
            serde_json::from_value(value).map_err(|_| anyhow!("探索数据字段格式无效"))?;
        let regions = info.regions.as_deref().unwrap_or_default();
        ensure!(regions.len() <= MAX_REGIONS, "探索地域数量超过限制");
        let mut areas = 0usize;
        let mut items = 0usize;
        for region in regions {
            let region_areas = region.areas.as_deref().unwrap_or_default();
            ensure!(
                region_areas.len() <= MAX_AREAS_PER_REGION,
                "探索区域数量超过限制"
            );
            areas += region_areas.len();
            ensure!(areas <= MAX_AREAS, "探索区域总数超过限制");
            for area in region_areas {
                let area_items = area.items.as_deref().unwrap_or_default();
                ensure!(
                    area_items.len() <= MAX_PROGRESS_PER_AREA,
                    "探索子进度数量超过限制"
                );
                items += area_items.len();
                ensure!(items <= MAX_PROGRESS_ITEMS, "探索子进度总数超过限制");
            }
        }
        Ok(info)
    }
}

impl KuroSkinInfo {
    pub fn from_value(value: Value) -> Result<Self> {
        bounded_value(&value)?;
        let info: Self =
            serde_json::from_value(value).map_err(|_| anyhow!("皮肤收藏字段格式无效"))?;
        let mut total = 0usize;
        for (_, count) in info.category_counts() {
            if let Some(count) = count {
                ensure!(count <= MAX_SKINS_PER_CATEGORY, "皮肤分类条数超过限制");
                total += count;
            }
        }
        ensure!(total <= MAX_SKINS, "皮肤收藏总条数超过限制");
        for decoration in info.role_decorations.as_deref().unwrap_or_default() {
            ensure!(
                decoration.skin_owners.as_deref().unwrap_or_default().len() <= 256,
                "装饰关联角色数量超过限制"
            );
        }
        Ok(info)
    }

    /// Counts describe only returned categories. None is never an owned zero.
    /// These are API item counts, not inferred catalogue completeness.
    pub fn category_counts(&self) -> [(&'static str, Option<usize>); 5] {
        [
            ("共鸣者服饰", self.role_skins.as_ref().map(Vec::len)),
            ("武器皮肤", self.weapon_skins.as_ref().map(Vec::len)),
            ("终端皮肤", self.calabash_skins.as_ref().map(Vec::len)),
            ("装备皮肤", self.equip_skins.as_ref().map(Vec::len)),
            ("角色装饰", self.role_decorations.as_ref().map(Vec::len)),
        ]
    }
}

impl<T: KuroTransport> KuroClient<T> {
    pub async fn explore(&self, uid: &str, server_id: Option<&str>) -> Result<KuroExploreInfo> {
        let data = self
            .overview_read("/aki/roleBox/akiBox/exploreIndex", uid, server_id, true)
            .await?;
        KuroExploreInfo::from_value(data)
    }

    pub async fn skins(&self, uid: &str, server_id: Option<&str>) -> Result<KuroSkinInfo> {
        let data = self
            .overview_read("/aki/roleBox/akiBox/skinData", uid, server_id, false)
            .await?;
        KuroSkinInfo::from_value(data)
    }

    async fn overview_read(
        &self,
        path: &str,
        uid: &str,
        server_id: Option<&str>,
        exploration: bool,
    ) -> Result<Value> {
        ensure!(
            !uid.is_empty() && uid.len() <= 40 && uid.bytes().all(|b| b.is_ascii_digit()),
            "鸣潮UID格式无效"
        );
        if let Some(server) = server_id {
            ensure!(
                server.len() <= 128 && !server.chars().any(char::is_control),
                "区服标识格式无效"
            );
        }
        let mut body = vec![
            ("gameId".into(), "3".into()),
            ("serverId".into(), server_id.unwrap_or_default().into()),
            ("roleId".into(), uid.into()),
        ];
        if exploration {
            body.push(("countryCode".into(), "1".into()));
        }
        // 探索与皮肤概览接口均仅需角色访问凭据（由 kurohead 托管注入，不附带账号 token）。
        let response = self
            .transport
            .post_form(path, super::client::role_access_headers(), body)
            .await?;
        decode_overview_envelope(response)
    }
}

pub(super) fn decode_overview_envelope(value: Value) -> Result<Value> {
    bounded_value(&value)?;
    let object = value
        .as_object()
        .ok_or_else(|| anyhow!("账户概览响应格式无效"))?;
    let code = object
        .get("code")
        .and_then(|v| match v {
            Value::Number(v) => v.as_i64(),
            Value::String(v) => v.parse::<i64>().ok(),
            _ => None,
        })
        .ok_or_else(|| anyhow!("账户概览响应缺少有效状态码"))?;
    // Never attach message/msg, serde errors or arbitrary upstream content.
    ensure!(
        matches!(code, 0 | 200),
        "库洛账户概览接口返回失败（状态码 {code}）"
    );
    let data = object
        .get("data")
        .ok_or_else(|| anyhow!("账户概览数据未返回"))?;
    let data = match data {
        Value::String(v) => serde_json::from_str(v).map_err(|_| anyhow!("账户概览数据格式无效"))?,
        data => data.clone(),
    };
    ensure!(data.is_object(), "账户概览数据未返回或格式无效");
    bounded_value(&data)?;
    Ok(data)
}

// The transport already returns Value; this bounds subsequent typed parsing and
// retained metadata, not the HTTP client's earlier network-body allocation.
pub(super) fn bounded_value(value: &Value) -> Result<()> {
    struct Budget(usize);
    impl Write for Budget {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > self.0 {
                return Err(io::Error::other("overview budget"));
            }
            self.0 -= bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Budget(MAX_RESPONSE_BYTES), value)
        .map_err(|_| anyhow!("账户概览响应超过字节限制"))?;
    validate_value(value, 0, None)
}

fn validate_value(value: &Value, depth: usize, key: Option<&str>) -> Result<()> {
    ensure!(depth <= 16, "账户概览字段嵌套超过限制");
    match value {
        Value::Object(object) => {
            ensure!(object.len() <= MAX_EXTRA_FIELDS, "账户概览字段数量超过限制");
            for (key, child) in object {
                ensure!(
                    key.len() <= 256 && !key.chars().any(char::is_control),
                    "账户概览字段名称无效"
                );
                validate_value(child, depth + 1, Some(key))?;
            }
        }
        Value::Array(items) => {
            ensure!(
                items.len() <= MAX_SKINS_PER_CATEGORY,
                "账户概览列表条数超过限制"
            );
            for item in items {
                validate_value(item, depth + 1, key)?;
            }
        }
        Value::String(text) => {
            let limit = match key {
                Some("data") => MAX_RESPONSE_BYTES,
                Some("copyWriting") => 64 * 1024,
                Some(key)
                    if key.to_ascii_lowercase().contains("icon")
                        || key.to_ascii_lowercase().contains("url")
                        || key.to_ascii_lowercase().contains("pic")
                        || key.to_ascii_lowercase().contains("image") =>
                {
                    MAX_URL_BYTES
                }
                _ => MAX_NAME_BYTES,
            };
            // Stringified data is parsed separately and may contain JSON newlines.
            let controls_valid = key == Some("data")
                || text.chars().all(|character| {
                    !character.is_control()
                        || (key == Some("copyWriting") && matches!(character, '\n' | '\r' | '\t'))
                });
            ensure!(
                text.len() <= limit && controls_valid,
                "账户概览文本字段无效或超过限制"
            );
        }
        _ => {}
    }
    Ok(())
}

fn optional_number<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Value>, D::Error> {
    let value = Option::<Value>::deserialize(deserializer)?;
    match value {
        Some(Value::String(text)) if text.len() <= 64 => Ok(Some(Value::String(text))),
        Some(Value::Number(value)) => Ok(Some(Value::Number(value))),
        None | Some(Value::Null) => Ok(None),
        _ => Err(D::Error::custom("numeric field invalid")),
    }
}
pub(super) fn optional_u64<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<u64>, D::Error> {
    optional_number(d)?
        .map(|v| {
            match v {
                Value::Number(v) => v.as_u64(),
                Value::String(v) if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) => {
                    v.parse().ok()
                }
                _ => None,
            }
            .ok_or_else(|| D::Error::custom("unsigned field invalid"))
        })
        .transpose()
}
pub(super) fn optional_u32<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<u32>, D::Error> {
    optional_u64(d)?
        .map(|v| u32::try_from(v).map_err(|_| D::Error::custom("unsigned field out of range")))
        .transpose()
}
pub(super) fn optional_i64<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<i64>, D::Error> {
    optional_number(d)?
        .map(|v| {
            match v {
                Value::Number(v) => v.as_i64(),
                Value::String(v) => v.parse().ok(),
                _ => None,
            }
            .ok_or_else(|| D::Error::custom("integer field invalid"))
        })
        .transpose()
}
fn optional_progress<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<f64>, D::Error> {
    optional_number(d)?
        .map(|v| {
            let number = match v {
                Value::Number(v) => v.as_f64(),
                Value::String(v) => v.parse().ok(),
                _ => None,
            }
            .ok_or_else(|| D::Error::custom("progress invalid"))?;
            if number.is_finite() && (0.0..=100.0).contains(&number) {
                Ok(number)
            } else {
                Err(D::Error::custom("progress out of range"))
            }
        })
        .transpose()
}
pub(super) fn optional_bool<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<bool>, D::Error> {
    let value = Option::<Value>::deserialize(d)?;
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(v)) => Ok(Some(v)),
        Some(Value::Number(v)) if v.as_u64() == Some(0) => Ok(Some(false)),
        Some(Value::Number(v)) if v.as_u64() == Some(1) => Ok(Some(true)),
        Some(Value::String(v)) if v == "1" || v.eq_ignore_ascii_case("true") => Ok(Some(true)),
        Some(Value::String(v)) if v == "0" || v.eq_ignore_ascii_case("false") => Ok(Some(false)),
        _ => Err(D::Error::custom("boolean field invalid")),
    }
}
