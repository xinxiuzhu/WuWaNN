//! Typed public schema for the original account card's calabashData endpoint.
use std::collections::BTreeMap;

use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    KuroClient, KuroTransport,
    account_overview::{decode_overview_envelope, optional_bool, optional_u32},
};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroCalabashInfo {
    #[serde(default, deserialize_with = "optional_u32")]
    pub level: Option<u32>,
    pub base_catch: Option<String>,
    pub strengthen_catch: Option<String>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub catch_quality: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub cost: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub max_count: Option<u32>,
    #[serde(default, deserialize_with = "optional_u32")]
    pub unlock_count: Option<u32>,
    #[serde(default, deserialize_with = "optional_bool")]
    pub is_unlock: Option<bool>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

impl<T: KuroTransport> KuroClient<T> {
    pub async fn calabash_info(
        &self,
        uid: &str,
        server_id: Option<&str>,
    ) -> Result<KuroCalabashInfo> {
        ensure!(
            !uid.is_empty() && uid.len() <= 20 && uid.bytes().all(|b| b.is_ascii_digit()),
            "数据坞UID格式无效"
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
                "/aki/roleBox/akiBox/calabashData",
                super::client::role_access_headers(),
                vec![
                    ("gameId".into(), "3".into()),
                    ("serverId".into(), server_id.unwrap_or_default().into()),
                    ("roleId".into(), uid.into()),
                ],
            )
            .await?;
        let data = decode_overview_envelope(response)
            .map_err(|_| anyhow!("数据坞接口返回失败或响应格式无效"))?;
        serde_json::from_value(data).map_err(|_| anyhow!("数据坞数据格式无效"))
    }
}
