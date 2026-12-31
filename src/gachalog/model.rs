//! Lossless, source-aware draw records. `count` is resource quantity, not draw count.
use anyhow::{Result, ensure};
use chrono::{DateTime, FixedOffset, NaiveDateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const MAX_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_PULLS: usize = 100_000;
pub const POOL_NAMES: [&str; 13] = [
    "角色精准调谐",
    "武器精准调谐",
    "角色调谐（常驻池）",
    "武器调谐（常驻池）",
    "新手调谐",
    "新手自选唤取",
    "新手自选唤取（感恩定向唤取）",
    "角色新旅唤取",
    "武器新旅唤取",
    "角色联动唤取",
    "武器联动唤取",
    "角色忆旅唤取",
    "武器忆旅唤取",
];
pub const DISPLAY_POOL_ORDER: [u8; 13] = [1, 10, 2, 11, 3, 4, 5, 6, 7, 8, 9, 12, 13];

pub fn pool_name(id: u8) -> Option<&'static str> {
    id.checked_sub(1)
        .and_then(|i| POOL_NAMES.get(usize::from(i)).copied())
}

pub fn pool_id(name: &str) -> Option<u8> {
    if let Ok(id) = name.parse::<u8>() {
        return pool_name(id).map(|_| id);
    }
    match name {
        "角色活动唤取" => Some(1),
        "武器活动唤取" => Some(2),
        "角色常驻换取" | "角色常驻唤取" | "角色常驻调谐" => Some(3),
        "武器常驻唤取" | "武器常驻调谐" => Some(4),
        "感恩定向唤取" => Some(7),
        _ => POOL_NAMES
            .iter()
            .position(|value| *value == name)
            .map(|i| i as u8 + 1),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportFormat {
    WuWaNN,
    Wwuid,
    WavesPlugin,
    Native,
}

/// A local export anchor, never an authorization credential or an upstream pull ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalRecordRef {
    pub dataset_key: String,
    pub record_id: String,
    pub current_hash: String,
}
impl LocalRecordRef {
    pub fn validate(&self) -> Result<()> {
        let digest = |value: &str| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        };
        ensure!(
            digest(&self.dataset_key) && digest(&self.current_hash),
            "本地抽卡引用摘要无效"
        );
        ensure!(
            self.record_id.len() == 36
                && uuid::Uuid::parse_str(&self.record_id)
                    .is_ok_and(|id| id.to_string() == self.record_id),
            "本地抽卡引用记录 ID 无效"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NormalizedPull {
    pub pool_id: u8,
    pub resource_id: i64,
    pub quality: u8,
    pub resource_type: String,
    pub name: String,
    pub count: u32,
    /// Original local wall-clock text, never rewritten using the host timezone.
    pub time: String,
    pub timezone_offset_minutes: Option<i32>,
    pub external_id: Option<String>,
    pub id_namespace: Option<String>,
    pub gacha_id: Option<String>,
    pub source: String,
    pub source_order: u64,
    pub extra: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_record_ref: Option<LocalRecordRef>,
}

impl NormalizedPull {
    /// Canonical exported view without its self-referential local anchor.
    pub fn current_hash(&self) -> Result<String> {
        let mut pull = self.clone();
        pull.local_record_ref = None;
        pull.validate()?;
        let mut canonical = serde_json::to_value(&pull)?;
        fn sort(value: &mut Value) {
            match value {
                Value::Object(map) => {
                    for value in map.values_mut() {
                        sort(value);
                    }
                    map.sort_keys();
                }
                Value::Array(values) => {
                    for value in values {
                        sort(value);
                    }
                }
                _ => {}
            }
        }
        sort(&mut canonical);
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&canonical)?)
        ))
    }
    pub fn validate(&self) -> Result<()> {
        if let Some(reference) = &self.local_record_ref {
            reference.validate()?;
        }
        ensure!(pool_name(self.pool_id).is_some(), "未知抽卡卡池");
        ensure!(self.resource_id >= 0, "资源编号必须非负");
        ensure!((3..=5).contains(&self.quality), "抽卡星级必须为 3、4 或 5");
        ensure!(
            matches!(self.resource_type.as_str(), "角色" | "武器"),
            "抽卡资源类型必须为角色或武器"
        );
        text(&self.name, 256, "资源名称无效")?;
        ensure!((1..=1_000_000).contains(&self.count), "资源数量超出范围");
        self.local_time()?;
        if let Some(offset) = self.timezone_offset_minutes {
            ensure!((-14 * 60..=14 * 60).contains(&offset), "抽卡时区超出范围");
        }
        ensure!(
            self.external_id.is_some() == self.id_namespace.is_some(),
            "抽取 ID 与命名空间必须同时存在"
        );
        if let Some(id) = &self.external_id {
            text(id, 256, "抽取 ID 无效")?;
        }
        if let Some(namespace) = &self.id_namespace {
            text(namespace, 128, "抽取 ID 命名空间无效")?;
        }
        if let Some(id) = &self.gacha_id {
            text(id, 128, "原始卡池编号无效")?;
        }
        text(&self.source, 128, "抽卡来源无效")?;
        validate_metadata(&self.extra, 4096)?;
        Ok(())
    }

    pub fn local_time(&self) -> Result<NaiveDateTime> {
        ensure!(self.time.len() == 19, "抽卡时间须为 YYYY-MM-DD HH:MM:SS");
        let value = NaiveDateTime::parse_from_str(&self.time, "%Y-%m-%d %H:%M:%S")
            .map_err(|_| anyhow::anyhow!("抽卡时间无效"))?;
        ensure!(
            value.format("%Y-%m-%d %H:%M:%S").to_string() == self.time,
            "抽卡时间格式无效"
        );
        Ok(value)
    }

    pub fn utc_time(&self) -> Result<Option<DateTime<Utc>>> {
        let local = self.local_time()?;
        self.timezone_offset_minutes
            .map(|minutes| {
                ensure!((-14 * 60..=14 * 60).contains(&minutes), "抽卡时区超出范围");
                let seconds = minutes
                    .checked_mul(60)
                    .ok_or_else(|| anyhow::anyhow!("抽卡时区无效"))?;
                let offset = FixedOffset::east_opt(seconds)
                    .ok_or_else(|| anyhow::anyhow!("抽卡时区无效"))?;
                offset
                    .from_local_datetime(&local)
                    .single()
                    .map(|time| time.with_timezone(&Utc))
                    .ok_or_else(|| anyhow::anyhow!("抽卡时间无效"))
            })
            .transpose()
    }

    /// The seven original gameplay fields. Timezone compatibility is checked separately.
    pub fn fingerprint(&self) -> Result<String> {
        self.validate()?;
        Ok(digest(&serde_json::to_vec(&(
            self.pool_id,
            self.resource_id,
            self.quality,
            &self.resource_type,
            &self.name,
            self.count,
            &self.time,
        ))?))
    }

    pub fn external_key(&self) -> Option<(&str, &str)> {
        self.id_namespace
            .as_deref()
            .zip(self.external_id.as_deref())
    }

    pub fn same_content(&self, other: &Self) -> bool {
        self.pool_id == other.pool_id
            && self.resource_id == other.resource_id
            && self.quality == other.quality
            && self.resource_type == other.resource_type
            && self.name == other.name
            && self.count == other.count
            && self.time == other.time
    }

    pub fn compatible_timezone(&self, other: &Self) -> bool {
        match (self.timezone_offset_minutes, other.timezone_offset_minutes) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportDocument {
    pub uid: String,
    pub format: ImportFormat,
    pub info: Value,
    pub pulls: Vec<NormalizedPull>,
}

impl ImportDocument {
    pub fn validate(&self) -> Result<()> {
        validate_uid(&self.uid)?;
        validate_metadata(&self.info, 16 * 1024)?;
        if let Some(uid) = self.info.get("uid") {
            ensure!(
                uid.as_str() == Some(self.uid.as_str()),
                "抽卡文档与来源信息的 UID 不一致"
            );
        }
        ensure!(self.pulls.len() <= MAX_PULLS, "抽卡记录超过导入数量限制");
        for pull in &self.pulls {
            pull.validate()?;
        }
        Ok(())
    }

    pub fn batch_hash(&self) -> Result<String> {
        self.validate()?;
        Ok(digest(&serde_json::to_vec(self)?))
    }
}

/// A server-qualified UID identifies a local dataset without inventing a server.
pub fn validate_selector(selector: &str) -> Result<()> {
    let (uid, server) = selector
        .split_once('@')
        .map_or((selector, None), |(uid, server)| (uid, Some(server)));
    validate_uid(uid)?;
    ensure!(
        server.is_none_or(|s| !s.is_empty()
            && s.len() <= 128
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))),
        "鸣潮区服选择无效"
    );
    Ok(())
}
pub fn selector_uid(selector: &str) -> &str {
    selector.split_once('@').map_or(selector, |(uid, _)| uid)
}

pub fn validate_uid(uid: &str) -> Result<()> {
    ensure!(
        !uid.is_empty() && uid.len() <= 32 && uid.bytes().all(|b| b.is_ascii_digit()),
        "游戏 UID 无效"
    );
    Ok(())
}

fn text(value: &str, max: usize, message: &'static str) -> Result<()> {
    ensure!(
        !value.trim().is_empty()
            && value.chars().count() <= max
            && !value.chars().any(char::is_control),
        message
    );
    // These fields are labels/identifiers, never a place to store authenticated links.
    ensure!(
        !contains_credential_url(value),
        "抽卡元数据不能包含凭据链接"
    );
    Ok(())
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn validate_metadata(value: &Value, limit: usize) -> Result<()> {
    ensure!(value.is_object(), "抽卡元数据必须为对象");
    ensure!(
        serde_json::to_vec(value)?.len() <= limit,
        "抽卡元数据超过大小限制"
    );
    fn visit(value: &Value, depth: usize) -> Result<()> {
        ensure!(depth <= 16, "抽卡元数据嵌套过深");
        match value {
            Value::Object(map) => {
                for (key, value) in map {
                    // The typed local reference's UUID is not Kuro's authenticated recordId.
                    // Its closed schema permits only this UUID and two SHA256 digests.
                    if key == "local_record_ref" {
                        if !value.is_null() {
                            let reference: LocalRecordRef =
                                serde_json::from_value(value.clone())
                                    .map_err(|_| anyhow::anyhow!("本地抽卡引用格式无效"))?;
                            reference.validate()?;
                        }
                        continue;
                    }
                    ensure!(!credential_key(key), "抽卡元数据不能包含凭据字段");
                    visit(value, depth + 1)?;
                }
            }
            Value::Array(items) => {
                for value in items {
                    visit(value, depth + 1)?;
                }
            }
            Value::String(value) => ensure!(
                !contains_credential_url(value),
                "抽卡元数据不能包含凭据链接"
            ),
            _ => {}
        }
        Ok(())
    }
    visit(value, 0)
}

fn credential_key(key: &str) -> bool {
    let key: String = key
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    matches!(
        key.as_str(),
        "recordid"
            | "token"
            | "accesstoken"
            | "refreshtoken"
            | "authtoken"
            | "authorization"
            | "cookie"
            | "setcookie"
            | "password"
            | "passwd"
            | "secret"
            | "clientsecret"
            | "apikey"
            | "credential"
            | "credentials"
            | "did"
            | "deviceid"
            | "sessionid"
            | "sessionkey"
            | "bat"
            | "btoken"
    ) || key.ends_with("token")
        || key.ends_with("secret")
}

fn contains_credential_url(value: &str) -> bool {
    // URLs are not required by either import format. Reject all query-bearing URL text,
    // including percent-encoded parameter names, rather than persist unknown auth tokens.
    let lower = value.to_ascii_lowercase();
    (lower.contains("http://") || lower.contains("https://"))
        && (lower.contains('?')
            || lower.contains('#')
            || lower.contains('@')
            || lower.contains("%3f")
            || lower.contains("%23"))
}
