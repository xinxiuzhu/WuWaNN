//! Private moreActivity snapshot; no public-cookie fallback or icon downloads.
use std::collections::BTreeMap;

use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::account_overview::{decode_overview_envelope, optional_bool, optional_i64};
use super::{KuroClient, KuroTransport};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroMoreActivity {
    pub permanent_rouge: Option<KuroPermanentRouge>,
    pub phantom_battle: Option<KuroPhantomBattle>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroPermanentRouge {
    #[serde(default, deserialize_with = "optional_i64")]
    pub max_score: Option<i64>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub score: Option<i64>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub sort: Option<i64>,
    pub title: Option<String>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroPhantomBattle {
    pub badge_list: Option<Vec<KuroPhantomBattleBadge>>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub badge_num: Option<i64>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub card_num: Option<i64>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub exp: Option<i64>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub exp_limit: Option<i64>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub level: Option<i64>,
    pub level_icon: Option<String>,
    pub level_name: Option<String>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub max_badge_num: Option<i64>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub max_card_num: Option<i64>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub sort: Option<i64>,
    pub title: Option<String>,
    // Rank and future badge metadata are not declared in the original model.
    // Retain their bounded actual returned structure instead of guessing IDs,
    // ranking tiers, or default values for a version-specific wire format.
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroPhantomBattleBadge {
    pub icon_url: Option<String>,
    pub name: Option<String>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub sort: Option<i64>,
    #[serde(default, deserialize_with = "optional_bool")]
    pub unlock: Option<bool>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

impl<T: KuroTransport> KuroClient<T> {
    pub async fn more_activity(
        &self,
        uid: &str,
        server_id: Option<&str>,
    ) -> Result<KuroMoreActivity> {
        ensure!(
            !uid.is_empty() && uid.len() <= 20 && uid.bytes().all(|byte| byte.is_ascii_digit()),
            "牌局UID格式无效"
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
                "/aki/roleBox/akiBox/moreActivity",
                super::client::role_access_headers(),
                vec![
                    ("gameId".into(), "3".into()),
                    ("serverId".into(), server_id.unwrap_or_default().into()),
                    ("roleId".into(), uid.into()),
                ],
            )
            .await?;
        let data = decode_overview_envelope(response)
            .map_err(|_| anyhow!("牌局接口返回失败或响应格式无效"))?;
        let info: KuroMoreActivity =
            serde_json::from_value(data).map_err(|_| anyhow!("牌局数据格式无效"))?;
        if let Some(battle) = &info.phantom_battle
            && let Some(badges) = &battle.badge_list
        {
            ensure!(badges.len() <= 2048, "牌局徽章条数超过限制");
        }
        Ok(info)
    }
}
