//! The original /top/global/get read protocol. No player credentials or local
//! owner associations are forwarded to the public panel service.
use crate::charinfo::{model::CharacterDetail, simulation::validate_uid};
use anyhow::{Context, Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::PluginHttpClient;
use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use tokio::sync::Semaphore;

#[derive(Clone)]
pub struct PublicPanelData {
    pub uid: String,
    pub details: Vec<CharacterDetail>,
}
#[async_trait]
pub trait PublicPanelApi: Send + Sync {
    async fn read(&self, base: &str, uid: &str, token: &str) -> Result<PublicPanelData>;
}
#[derive(Clone)]
pub struct PublicPanelClient {
    http: PluginHttpClient,
    permits: Arc<Semaphore>,
}
#[derive(Deserialize)]
struct Envelope {
    code: i64,
    data: Option<Data>,
}
#[derive(Deserialize)]
struct Data {
    waves_id: String,
    data: Vec<CharacterDetail>,
}
#[derive(Serialize)]
struct Request<'a> {
    waves_id: &'a str,
}
impl PublicPanelClient {
    pub fn new(http: PluginHttpClient) -> Self {
        Self {
            http,
            permits: Arc::new(Semaphore::new(4)),
        }
    }
}
#[async_trait]
impl PublicPanelApi for PublicPanelClient {
    async fn read(&self, base: &str, uid: &str, token: &str) -> Result<PublicPanelData> {
        validate_uid(uid)?;
        let base = super::character_rank::validate_source(base)?;
        ensure!(
            !token.trim().is_empty() && token.len() <= 8192,
            "公开面板服务授权未配置"
        );
        let mut auth = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| anyhow!("公开面板服务授权无效"))?;
        auth.set_sensitive(true);
        let _permit = tokio::time::timeout(Duration::from_secs(5), self.permits.acquire())
            .await
            .map_err(|_| anyhow!("公开面板请求繁忙"))?
            .map_err(|_| anyhow!("公开面板服务已关闭"))?;
        tokio::time::timeout(Duration::from_secs(15), async {
            let mut response = self
                .http
                .raw()
                .post(format!("{base}/top/global/get"))
                .header(AUTHORIZATION, auth)
                .json(&Request { waves_id: uid })
                .timeout(Duration::from_secs(10))
                .send()
                .await
                .map_err(|_| anyhow!("公开面板查询未完成"))?;
            ensure!(
                response.status() == reqwest::StatusCode::OK,
                "公开面板服务未返回成功结果"
            );
            const MAX_BYTES: usize = 8 * 1024 * 1024;
            ensure!(
                response
                    .content_length()
                    .is_none_or(|n| n <= MAX_BYTES as u64),
                "公开面板响应超过预算"
            );
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| anyhow!("公开面板响应未完成"))?
            {
                ensure!(
                    chunk.len() <= MAX_BYTES.saturating_sub(bytes.len()),
                    "公开面板响应超过预算"
                );
                bytes.extend_from_slice(&chunk);
            }
            let value: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|_| anyhow!("公开面板响应格式无效"))?;
            let mut stack = vec![(&value, 0usize)];
            let mut count = 0;
            while let Some((value, depth)) = stack.pop() {
                count += 1;
                ensure!(count <= 100_000 && depth <= 24, "公开面板结构超过预算");
                match value {
                    serde_json::Value::Array(v) => stack.extend(v.iter().map(|v| (v, depth + 1))),
                    serde_json::Value::Object(v) => {
                        stack.extend(v.values().map(|v| (v, depth + 1)))
                    }
                    _ => {}
                }
            }
            let envelope: Envelope =
                serde_json::from_value(value).map_err(|_| anyhow!("公开面板字段无效"))?;
            ensure!(envelope.code == 0, "公开面板查询未成功");
            let mut data = envelope.data.context("公开面板没有返回角色数据")?;
            ensure!(
                data.waves_id == uid && data.data.len() <= 1000,
                "公开面板返回UID或数量不一致"
            );
            let mut ids = BTreeSet::new();
            for detail in &mut data.data {
                ensure!(ids.insert(detail.role.role_id), "公开面板角色重复");
                let summary = detail.role.clone();
                detail.normalize(&summary)?;
            }
            Ok(PublicPanelData {
                uid: data.waves_id,
                details: data.data,
            })
        })
        .await
        .map_err(|_| anyhow!("公开面板查询超时"))?
    }
}
