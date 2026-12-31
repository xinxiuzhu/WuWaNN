//! The original resource-period GET list and POST detail protocols.
//! Missing values remain unknown and no upstream message is forwarded.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::account_overview::{decode_overview_envelope, optional_i64, optional_u32};
use super::{KuroClient, KuroTransport};

const MAX_PERIODS_PER_KIND: usize = 256;
const MAX_RESOURCES: usize = 256;
const MAX_NODES_PER_RESOURCE: usize = 2048;
const MAX_TOTAL_NODES: usize = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KuroPeriodKind {
    Month,
    Week,
    Version,
}

impl KuroPeriodKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Month => "month",
            Self::Week => "week",
            Self::Version => "version",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Month => "月报",
            Self::Week => "周报",
            Self::Version => "版本报",
        }
    }

    fn path(self) -> &'static str {
        match self {
            Self::Month => "/aki/resource/month",
            Self::Week => "/aki/resource/week",
            Self::Version => "/aki/resource/version",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KuroPeriodList {
    pub months: Option<Vec<KuroPeriod>>,
    pub weeks: Option<Vec<KuroPeriod>>,
    pub versions: Option<Vec<KuroPeriod>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

impl KuroPeriodList {
    pub fn periods(&self, kind: KuroPeriodKind) -> Option<&[KuroPeriod]> {
        match kind {
            KuroPeriodKind::Month => self.months.as_deref(),
            KuroPeriodKind::Week => self.weeks.as_deref(),
            KuroPeriodKind::Version => self.versions.as_deref(),
        }
    }

    fn validate(&self) -> Result<()> {
        for periods in [&self.months, &self.weeks, &self.versions]
            .into_iter()
            .flatten()
        {
            ensure!(
                periods.len() <= MAX_PERIODS_PER_KIND,
                "资源简报期次条数超过限制"
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KuroPeriod {
    pub title: Option<String>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub index: Option<i64>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KuroPeriodDetail {
    #[serde(default, deserialize_with = "optional_i64")]
    pub total_coin: Option<i64>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub total_star: Option<i64>,
    pub coin_list: Option<Vec<KuroPeriodNode>>,
    pub star_list: Option<Vec<KuroPeriodNode>>,
    pub item_list: Option<Vec<KuroPeriodResourceItem>>,
    pub copy_writing: Option<String>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

impl KuroPeriodDetail {
    fn validate(&self) -> Result<()> {
        let mut node_count = 0usize;
        for nodes in [&self.coin_list, &self.star_list].into_iter().flatten() {
            ensure!(
                nodes.len() <= MAX_NODES_PER_RESOURCE,
                "资源简报来源条数超过限制"
            );
            node_count += nodes.len();
        }
        if let Some(items) = &self.item_list {
            ensure!(items.len() <= MAX_RESOURCES, "资源简报资源类型条数超过限制");
            for item in items {
                if let Some(nodes) = &item.detail {
                    ensure!(
                        nodes.len() <= MAX_NODES_PER_RESOURCE,
                        "资源简报来源条数超过限制"
                    );
                    node_count += nodes.len();
                }
            }
        }
        ensure!(node_count <= MAX_TOTAL_NODES, "资源简报来源总条数超过限制");
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KuroPeriodResourceItem {
    #[serde(default, rename = "type", deserialize_with = "optional_u32")]
    pub resource_type: Option<u32>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub total: Option<i64>,
    pub detail: Option<Vec<KuroPeriodNode>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KuroPeriodNode {
    #[serde(rename = "type")]
    pub resource_type: Option<String>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub num: Option<i64>,
    #[serde(default, deserialize_with = "optional_i64")]
    pub sort: Option<i64>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

impl<T: KuroTransport> KuroClient<T> {
    pub async fn period_list(&self) -> Result<KuroPeriodList> {
        let response = self
            .transport
            .get_with_headers(
                "/aki/resource/period/list",
                super::client::account_and_role_headers(),
            )
            .await?;
        let data = decode_overview_envelope(response)
            .map_err(|_| anyhow!("资源简报接口返回失败或响应格式无效"))?;
        let periods: KuroPeriodList =
            serde_json::from_value(data).map_err(|_| anyhow!("资源简报期次数据格式无效"))?;
        periods.validate()?;
        Ok(periods)
    }

    pub async fn period_detail(
        &self,
        kind: KuroPeriodKind,
        index: i64,
        uid: &str,
        server_id: Option<&str>,
    ) -> Result<KuroPeriodDetail> {
        ensure!(
            !uid.is_empty() && uid.len() <= 20 && uid.bytes().all(|b| b.is_ascii_digit()),
            "资源简报UID格式无效"
        );
        if let Some(server) = server_id {
            ensure!(
                server.len() <= 128 && !server.chars().any(char::is_control),
                "区服标识格式无效"
            );
        }
        let response = self
            .transport
            .post_form(
                kind.path(),
                super::client::account_and_role_headers(),
                vec![
                    ("serverId".into(), server_id.unwrap_or_default().into()),
                    ("roleId".into(), uid.into()),
                    ("period".into(), index.to_string()),
                ],
            )
            .await?;
        let data = decode_overview_envelope(response)
            .map_err(|_| anyhow!("资源简报接口返回失败或响应格式无效"))?;
        let detail: KuroPeriodDetail =
            serde_json::from_value(data).map_err(|_| anyhow!("资源简报详情格式无效"))?;
        detail.validate()?;
        Ok(detail)
    }
}
