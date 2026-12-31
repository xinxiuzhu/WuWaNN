use super::{KuroClient, KuroTransport, response::KuroEnvelope};
use crate::charinfo::{CharacterDetail, CharacterRoster};
use anyhow::{Result, anyhow};
use serde_json::Value;

const DEFAULT_CN_SERVER_ID: &str = "76402e5b20be2c39f095a152090afddc";

fn resolve_panel_server<'a>(uid: &str, server: Option<&'a str>) -> &'a str {
    if let Some(id) = server.map(str::trim).filter(|s| !s.is_empty()) {
        return id;
    }
    if uid.trim().parse::<u64>().is_ok_and(|n| n < 200_000_000) {
        return DEFAULT_CN_SERVER_ID;
    }
    ""
}

/// 仅提取顶层字段名或类型摘要用于排障，绝不输出任何用户值或凭据。
fn describe_payload_shape(value: &Value) -> String {
    match value {
        Value::Object(map) if map.is_empty() => "返回空对象 {}".into(),
        Value::Object(map) => {
            let mut keys: Vec<&str> = map.keys().take(8).map(String::as_str).collect();
            keys.sort_unstable();
            let suffix = if map.len() > 8 { "…" } else { "" };
            format!("顶层字段=[{}{suffix}]", keys.join(", "))
        }
        Value::Null => "返回 null".into(),
        Value::Array(items) => format!("返回数组(len={})", items.len()),
        Value::String(_) => "返回纯文本".into(),
        Value::Number(_) => "返回数值".into(),
        Value::Bool(_) => "返回布尔值".into(),
    }
}

impl<T: KuroTransport> KuroClient<T> {
    async fn panel_read_value(
        &self,
        path: &str,
        uid: &str,
        server: Option<&str>,
        character: Option<u32>,
    ) -> Result<Value> {
        let mut body = vec![
            ("gameId".into(), "3".into()),
            ("roleId".into(), uid.into()),
            ("serverId".into(), resolve_panel_server(uid, server).into()),
        ];
        if let Some(id) = character {
            body.extend([
                ("channelId".into(), "19".into()),
                ("countryCode".into(), "1".into()),
                ("id".into(), id.to_string()),
            ]);
        }
        let value = self
            .transport
            .post_form(path, super::client::role_access_headers(), body)
            .await?;
        let envelope: KuroEnvelope<Value> = serde_json::from_value(value)?;
        if !matches!(envelope.code, 0 | 200) {
            let msg = envelope.message.trim();
            return Err(if msg.is_empty() {
                anyhow!("库街区接口返回异常状态码（code={}）", envelope.code)
            } else {
                anyhow!("{}（code={}）", msg, envelope.code)
            });
        }
        super::client::decode_json_data(envelope.data).ok_or_else(|| anyhow!("库洛角色数据为空"))
    }

    /// 触发库街区从游戏服同步最新角色战绩数据，与 WWUID 刷新流程保持一致。
    pub async fn refresh_panel_data(&self, uid: &str, server: Option<&str>) -> Result<()> {
        let body = vec![
            ("gameId".into(), "3".into()),
            ("roleId".into(), uid.into()),
            ("serverId".into(), resolve_panel_server(uid, server).into()),
        ];
        let value = self
            .transport
            .post_form(
                "/aki/roleBox/akiBox/refreshData",
                super::client::role_access_headers(),
                body,
            )
            .await?;
        let envelope: KuroEnvelope<Value> = serde_json::from_value(value)?;
        if !matches!(envelope.code, 0 | 200) {
            let msg = envelope.message.trim();
            return Err(if msg.is_empty() {
                anyhow!("库街区战绩同步失败（code={}）", envelope.code)
            } else {
                anyhow!("{}（code={}）", msg, envelope.code)
            });
        }
        Ok(())
    }

    pub async fn character_roster(
        &self,
        uid: &str,
        server: Option<&str>,
    ) -> Result<CharacterRoster> {
        let data = self
            .panel_read_value("/aki/roleBox/akiBox/roleData", uid, server, None)
            .await?;
        let shape = describe_payload_shape(&data);
        let roster: CharacterRoster = serde_json::from_value(data)
            .map_err(|err| anyhow!("库街区角色列表解析失败：{err}（{shape}）"))?;
        roster.validate()?;
        Ok(roster)
    }

    pub async fn character_detail(
        &self,
        uid: &str,
        server: Option<&str>,
        character: u32,
    ) -> Result<CharacterDetail> {
        let data = self
            .panel_read_value(
                "/aki/roleBox/akiBox/getRoleDetail",
                uid,
                server,
                Some(character),
            )
            .await?;
        let shape = describe_payload_shape(&data);
        if !data.is_object() || data.get("role").is_none_or(Value::is_null) {
            return Err(anyhow!(
                "库街区未返回该角色详细面板（{shape}；可能战绩未同步、未开启展示或令牌异常）"
            ));
        }
        serde_json::from_value(data)
            .map_err(|err| anyhow!("库街区角色详情结构解析失败：{err}（{shape}）"))
    }
}
