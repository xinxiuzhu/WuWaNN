//! Private baseData snapshot used by the original companion-points report.
use std::collections::BTreeMap;

use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::account_overview::{decode_overview_envelope, optional_i64, optional_u32, optional_u64};
use super::{KuroClient, KuroTransport};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroCompanionAccountInfo {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "optional_u64")]
    pub id: Option<u64>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub creat_time: Option<i64>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub active_days: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub achievement_count: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub level: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub world_level: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub role_num: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub big_count: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub small_count: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub achievement_star: Option<u32>,
    pub box_list: Option<Vec<Option<KuroCompanionBox>>>,
    pub treasure_box_list: Option<Vec<Option<KuroCompanionTreasureBox>>>,
    pub phantom_box_list: Option<Vec<Option<KuroCompanionPhantomBox>>>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub weekly_inst_count: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub weekly_inst_count_limit: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub store_energy: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub store_energy_limit: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub rouge_score: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub rouge_score_limit: Option<u32>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroCompanionBox {
    pub box_name: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub num: Option<u32>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroCompanionTreasureBox {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub num: Option<u32>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroCompanionPhantomBox {
    #[serde(default, deserialize_with = "optional_u64")]
    pub id: Option<u64>,
    pub name: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub num: Option<u32>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

impl<T: KuroTransport> KuroClient<T> {
    pub async fn companion_account(
        &self,
        uid: &str,
        server_id: Option<&str>,
    ) -> Result<KuroCompanionAccountInfo> {
        ensure!(
            !uid.is_empty() && uid.len() <= 20 && uid.bytes().all(|byte| byte.is_ascii_digit()),
            "伴行积分UID格式无效"
        );
        if let Some(server) = server_id {
            ensure!(
                server.len() <= 128 && !server.chars().any(char::is_control),
                "区服标识格式无效"
            );
        }
        // 该接口仅需角色访问凭据（由 kurohead 托管注入，不附带账号 token）。
        let response = self
            .transport
            .post_form(
                "/aki/roleBox/akiBox/baseData",
                super::client::role_access_headers(),
                vec![
                    ("gameId".into(), "3".into()),
                    ("serverId".into(), server_id.unwrap_or_default().into()),
                    ("roleId".into(), uid.into()),
                ],
            )
            .await?;
        let data = decode_overview_envelope(response)
            .map_err(|_| anyhow!("伴行积分接口返回失败或响应格式无效"))?;
        let account: KuroCompanionAccountInfo =
            serde_json::from_value(data).map_err(|_| anyhow!("伴行积分账号数据格式无效"))?;
        let counts = [
            account.box_list.as_ref().map_or(0, Vec::len),
            account.treasure_box_list.as_ref().map_or(0, Vec::len),
            account.phantom_box_list.as_ref().map_or(0, Vec::len),
        ];
        ensure!(
            counts.into_iter().all(|count| count <= 2048),
            "账号宝箱列表条数超过限制"
        );
        Ok(account)
    }
}
