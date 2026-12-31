//! The legacy game's record API. Links are parsed locally; their URLs are never fetched.
use std::{
    collections::BTreeMap,
    fmt,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use anyhow::{Result, anyhow, bail, ensure};
use async_trait::async_trait;
use nuono_plugin::PluginHttpClient;
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crate::gachalog::model::{
    ImportDocument, ImportFormat, MAX_DOCUMENT_BYTES, MAX_PULLS, NormalizedPull, pool_name,
    validate_metadata, validate_uid,
};

const PATH: &str = "/gacha/record/query";
const CN_ORIGIN: &str = "https://gmserver-api.aki-game2.com";
const GLOBAL_ORIGIN: &str = "https://gmserver-api.aki-game2.net";

/// `record_id` authorizes a remote read and is deliberately absent from Debug and serialization.
#[derive(Clone)]
pub struct GachaLink {
    record_id: String,
    player_id: Option<String>,
    server_id: Option<String>,
}

impl fmt::Debug for GachaLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GachaLink")
            .field("player_id", &self.player_id)
            .field("has_server_id", &self.server_id.is_some())
            .finish_non_exhaustive()
    }
}

impl GachaLink {
    /// 直接从已验证的 `record_id`、`player_id`、`server_id` 字段构造抽卡查询凭据（供云鸣潮同步使用）。
    pub fn from_parts(
        record_id: String,
        player_id: Option<String>,
        server_id: Option<String>,
    ) -> Result<Self> {
        let record_id = record_id.trim().to_owned();
        ensure!(
            record_id.len() == 32 && record_id.bytes().all(|b| b.is_ascii_alphanumeric()),
            "抽卡凭据缺少有效 recordId"
        );
        let player_id = player_id
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        if let Some(uid) = &player_id {
            validate_uid(uid)?;
        }
        let server_id = server_id
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        if let Some(id) = &server_id {
            ensure!(
                id.len() == 32 && id.bytes().all(|b| b.is_ascii_alphanumeric()),
                "抽卡凭据区服参数无效"
            );
        }
        Ok(Self {
            record_id,
            player_id,
            server_id,
        })
    }

    pub fn parse(input: &str) -> Result<Self> {
        ensure!(input.len() <= 16 * 1024, "抽卡链接超过长度限制");
        let input = input.trim();
        let mut fields = BTreeMap::<String, String>::new();
        if input.starts_with('{') {
            if let Ok(crate::gachalog::formats::UniqueValue(Value::Object(object))) =
                serde_json::from_str(input)
            {
                for (key, value) in object {
                    if recognized(&key) {
                        let value = match value {
                            Value::String(value) => value,
                            Value::Number(value) if value.is_u64() => value.to_string(),
                            _ => bail!("抽卡链接参数格式无效"),
                        };
                        put(&mut fields, &key, value)?;
                    }
                }
            } else {
                ensure!(
                    serde_json::from_str::<Value>(input).is_err(),
                    "抽卡链接 JSON 存在重复参数或格式无效"
                );
                // The game's copied JavaScript object also uses unquoted keys.
                ensure!(input.ends_with('}'), "抽卡链接参数格式无效");
                for pair in input[1..input.len() - 1].split(',') {
                    let Some((key, value)) = pair.split_once(':') else {
                        bail!("抽卡链接参数格式无效");
                    };
                    let key = key.trim().trim_matches(['\'', '"']);
                    if recognized(key) {
                        put(
                            &mut fields,
                            key,
                            value.trim().trim_matches(['\'', '"']).to_owned(),
                        )?;
                    }
                }
            }
        } else if input.contains("://") {
            let url = reqwest::Url::parse(input).map_err(|_| anyhow!("抽卡链接格式无效"))?;
            ensure!(matches!(url.scheme(), "http" | "https"), "抽卡链接格式无效");
            for (key, value) in url.query_pairs() {
                if recognized(&key) {
                    put(&mut fields, &key, value.into_owned())?;
                }
            }
            // Some versions put the route and parameters after '#'. It is still only parsed.
            if let Some(query) = url
                .fragment()
                .and_then(|fragment| fragment.split_once('?').map(|p| p.1))
            {
                parse_query(&mut fields, query)?;
            }
        } else if input.contains('=') {
            parse_query(&mut fields, input.trim_start_matches('?'))?;
        } else {
            fields.insert("record_id".into(), input.into());
        }
        let record_id = fields
            .remove("record_id")
            .ok_or_else(|| anyhow!("抽卡链接缺少有效 recordId"))?;
        ensure!(
            record_id.len() == 32 && record_id.bytes().all(|b| b.is_ascii_alphanumeric()),
            "抽卡链接缺少有效 recordId"
        );
        let player_id = fields.remove("player_id");
        if let Some(uid) = &player_id {
            validate_uid(uid)?;
        }
        let server_id = fields.remove("server_id");
        if let Some(id) = &server_id {
            ensure!(
                id.len() == 32 && id.bytes().all(|b| b.is_ascii_alphanumeric()),
                "抽卡链接区服参数无效"
            );
        }
        Ok(Self {
            record_id,
            player_id,
            server_id,
        })
    }

    pub fn player_id(&self) -> Option<&str> {
        self.player_id.as_deref()
    }

    fn request(&self, uid: &str, pool: u8) -> Result<GachaRequest> {
        validate_uid(uid)?;
        ensure!(
            uid.len() == 9 && uid.parse::<u32>().is_ok_and(|value| value > 0),
            "库洛抽卡查询需要九位游戏 UID"
        );
        ensure!(
            self.player_id.as_deref().is_none_or(|value| value == uid),
            "抽卡链接 UID 与目标 UID 不一致"
        );
        ensure!(pool_name(pool).is_some(), "未知抽卡卡池");
        let global = uid.parse::<u32>()? >= 200_000_000;
        let inferred = if !global {
            "76402e5b20be2c39f095a152090afddc"
        } else {
            match uid.as_bytes()[0] {
                b'5' => "591d6af3a3090d8ea00d8f86cf6d7501",
                b'6' => "6eb2a235b30d05efd77bedb5cf60999e",
                b'7' => "86d52186155b148b5c138ceb41be9650",
                b'9' => "10cd7254d57e58ae560b15d51e34b4c8",
                _ => "919752ae5ea09c1ced910dd668a63ffb",
            }
        };
        Ok(GachaRequest {
            global,
            pool_id: pool,
            player_id: uid.into(),
            server_id: self.server_id.clone().unwrap_or_else(|| inferred.into()),
            record_id: self.record_id.clone(),
        })
    }
}

fn recognized(key: &str) -> bool {
    matches!(
        key,
        "recordId" | "record_id" | "playerId" | "player_id" | "serverId" | "server_id"
    )
}
fn put(fields: &mut BTreeMap<String, String>, key: &str, value: String) -> Result<()> {
    let key = match key {
        "recordId" => "record_id",
        "playerId" => "player_id",
        "serverId" => "server_id",
        key => key,
    };
    if let Some(old) = fields.get(key) {
        ensure!(old == &value, "抽卡链接存在冲突参数");
    }
    fields.insert(key.into(), value);
    Ok(())
}
fn parse_query(fields: &mut BTreeMap<String, String>, query: &str) -> Result<()> {
    let values: Vec<(String, String)> =
        serde_urlencoded::from_str(query).map_err(|_| anyhow!("抽卡链接参数格式无效"))?;
    for (key, value) in values {
        if recognized(&key) {
            put(fields, &key, value)?;
        }
    }
    Ok(())
}

#[derive(Clone)]
pub struct GachaRequest {
    global: bool,
    pool_id: u8,
    player_id: String,
    server_id: String,
    record_id: String,
}
impl fmt::Debug for GachaRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GachaRequest")
            .field("global", &self.global)
            .field("pool_id", &self.pool_id)
            .field("player_id", &self.player_id)
            .finish_non_exhaustive()
    }
}
impl GachaRequest {
    pub fn is_global(&self) -> bool {
        self.global
    }
    pub fn pool_id(&self) -> u8 {
        self.pool_id
    }
    /// Contains a secret; use only as the HTTPS request body, never for logging or persistence.
    pub fn body(&self) -> Value {
        json!({"playerId":self.player_id,"cardPoolType":self.pool_id.to_string(),
            "serverId":self.server_id,"languageCode":"zh-Hans","recordId":self.record_id})
    }
}

#[async_trait]
pub trait GachaTransport: Send + Sync {
    /// Return bounded raw bytes. Errors must not include request credentials or upstream text.
    async fn query_pool(&self, request: &GachaRequest) -> Result<Vec<u8>>;
}

pub struct HttpGachaTransport {
    client: PluginHttpClient,
    cn_endpoint: reqwest::Url,
    global_endpoint: reqwest::Url,
}
impl HttpGachaTransport {
    pub fn new() -> Result<Self> {
        Self::with_http(&PluginHttpClient::new())
    }

    /// 复用宿主 `PluginHttpClient` 的代理与连接池配置，同时强制禁用重定向防止泄露 `recordId`。
    pub fn with_http(http: &PluginHttpClient) -> Result<Self> {
        Self::with_http_and_origins(http, CN_ORIGIN, GLOBAL_ORIGIN)
    }

    /// 仅接受可信配置中的固定 Origin，绝不接受聊天消息拼出的地址。
    pub fn with_origins(cn: &str, global: &str) -> Result<Self> {
        Self::with_http_and_origins(&PluginHttpClient::new(), cn, global)
    }

    fn with_http_and_origins(http: &PluginHttpClient, cn: &str, global: &str) -> Result<Self> {
        fn endpoint(input: &str) -> Result<reqwest::Url> {
            let mut url = reqwest::Url::parse(input).map_err(|_| anyhow!("抽卡 API 地址无效"))?;
            ensure!(
                matches!(url.scheme(), "http" | "https")
                    && url.host_str().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && matches!(url.path(), "" | "/"),
                "抽卡 API 必须是无凭据的 HTTP(S) origin"
            );
            url.set_path(PATH);
            Ok(url)
        }
        let client = http
            .rebuild_builder()
            .timeout(Duration::from_secs(20))
            .follow_redirects(false)
            .try_build()
            .map_err(|_| anyhow!("无法创建抽卡 HTTP 客户端"))?;
        Ok(Self {
            client,
            cn_endpoint: endpoint(cn)?,
            global_endpoint: endpoint(global)?,
        })
    }
}
#[async_trait]
impl GachaTransport for HttpGachaTransport {
    async fn query_pool(&self, request: &GachaRequest) -> Result<Vec<u8>> {
        let endpoint = if request.global {
            &self.global_endpoint
        } else {
            &self.cn_endpoint
        };
        let mut response = self
            .client
            .raw()
            .post(endpoint.clone())
            .json(&request.body())
            .send()
            .await
            .map_err(|_| anyhow!("库洛抽卡网络请求失败或超时"))?;
        ensure!(
            response.status().is_success(),
            "库洛抽卡服务返回 HTTP {}",
            response.status().as_u16()
        );
        ensure!(
            response
                .content_length()
                .is_none_or(|n| n <= MAX_DOCUMENT_BYTES as u64),
            "库洛抽卡响应超过大小限制"
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| anyhow!("库洛抽卡响应读取失败"))?
        {
            ensure!(
                chunk.len() <= MAX_DOCUMENT_BYTES.saturating_sub(bytes.len()),
                "库洛抽卡响应超过大小限制"
            );
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
}

pub struct GachaClient {
    transport: Arc<dyn GachaTransport>,
    permits: Semaphore,
}
impl GachaClient {
    pub fn new(transport: Arc<dyn GachaTransport>) -> Self {
        Self {
            transport,
            permits: Semaphore::new(4),
        }
    }
    /// All thirteen pools must succeed before the caller receives an import document.
    /// The upstream endpoint exposes a recent window; this does not claim full account history.
    pub async fn fetch(&self, link: &GachaLink, uid: &str) -> Result<ImportDocument> {
        // Validate before issuing any request, including a link/UID mismatch.
        link.request(uid, 1)?;
        let operation = async {
            let budget = AtomicUsize::new(0);
            let replies = tokio::try_join!(
                self.pool(link, uid, 1, &budget),
                self.pool(link, uid, 2, &budget),
                self.pool(link, uid, 3, &budget),
                self.pool(link, uid, 4, &budget),
                self.pool(link, uid, 5, &budget),
                self.pool(link, uid, 6, &budget),
                self.pool(link, uid, 7, &budget),
                self.pool(link, uid, 8, &budget),
                self.pool(link, uid, 9, &budget),
                self.pool(link, uid, 10, &budget),
                self.pool(link, uid, 11, &budget),
                self.pool(link, uid, 12, &budget),
                self.pool(link, uid, 13, &budget),
            )?;
            let pools = [
                replies.0, replies.1, replies.2, replies.3, replies.4, replies.5, replies.6,
                replies.7, replies.8, replies.9, replies.10, replies.11, replies.12,
            ];
            let mut pulls = Vec::new();
            let mut bytes = 0_usize;
            for (size, pool) in pools {
                bytes = bytes
                    .checked_add(size)
                    .ok_or_else(|| anyhow!("库洛抽卡响应超过大小限制"))?;
                ensure!(
                    bytes <= MAX_DOCUMENT_BYTES,
                    "库洛抽卡全部响应超过 16 MiB 限制"
                );
                ensure!(
                    pool.len() <= MAX_PULLS.saturating_sub(pulls.len()),
                    "库洛抽卡记录超过数量限制"
                );
                pulls.extend(pool);
            }
            let request = link.request(uid, 1)?;
            let document = ImportDocument {
                uid: uid.into(),
                format: ImportFormat::Native,
                info: json!({"source": if request.global { "kuro-global" } else { "kuro-cn" },
                    "server_id":request.server_id,"history_complete":false}),
                pulls,
            };
            document.validate()?;
            Ok(document)
        };
        tokio::time::timeout(Duration::from_secs(65), operation)
            .await
            .map_err(|_| anyhow!("库洛抽卡查询超时，原有记录已保留"))?
    }
    async fn pool(
        &self,
        link: &GachaLink,
        uid: &str,
        pool: u8,
        budget: &AtomicUsize,
    ) -> Result<(usize, Vec<NormalizedPull>)> {
        let _permit = self
            .permits
            .acquire()
            .await
            .map_err(|_| anyhow!("抽卡查询已停止"))?;
        let request = link.request(uid, pool)?;
        let bytes = self
            .transport
            .query_pool(&request)
            .await
            .map_err(|_| anyhow!("第 {pool} 类抽卡查询失败，原有记录已保留"))?;
        ensure!(
            bytes.len() <= MAX_DOCUMENT_BYTES,
            "库洛抽卡响应超过大小限制"
        );
        budget
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(bytes.len())
                    .filter(|next| *next <= MAX_DOCUMENT_BYTES)
            })
            .map_err(|_| anyhow!("库洛抽卡全部响应超过 16 MiB 限制"))?;
        let response: Value =
            serde_json::from_slice(&bytes).map_err(|_| anyhow!("库洛抽卡响应不是有效 JSON"))?;
        let code = response
            .get("code")
            .and_then(Value::as_i64)
            .ok_or_else(|| anyhow!("库洛抽卡响应缺少状态码"))?;
        if code == -1 {
            bail!("抽卡链接已失效，请重新获取链接");
        }
        ensure!(
            matches!(code, 0 | 200),
            "第 {pool} 类抽卡查询失败，原有记录已保留"
        );
        let data = response
            .get("data")
            .ok_or_else(|| anyhow!("库洛抽卡响应缺少 data"))?;
        let decoded;
        let data = if let Some(text) = data.as_str() {
            decoded = serde_json::from_str::<Value>(text)
                .map_err(|_| anyhow!("库洛抽卡 data 格式无效"))?;
            &decoded
        } else {
            data
        };
        let rows = data
            .as_array()
            .ok_or_else(|| anyhow!("库洛抽卡 data 不是数组"))?;
        ensure!(rows.len() <= MAX_PULLS, "库洛抽卡记录超过数量限制");
        rows.iter()
            .enumerate()
            .map(|(index, row)| native_pull(row, &request, index as u64))
            .collect::<Result<Vec<_>>>()
            .map(|pulls| (bytes.len(), pulls))
    }
}

fn verify_pool_type(row: &Value, expected_pool_id: u8) -> Result<()> {
    let raw = row
        .get("cardPoolType")
        .ok_or_else(|| anyhow!("库洛抽卡缺少卡池类型字段"))?;
    let parsed_id = if let Some(num) = raw.as_i64() {
        u8::try_from(num).ok()
    } else if let Some(text) = raw.as_str() {
        let trimmed = text.trim();
        ensure!(!trimmed.is_empty(), "库洛抽卡卡池类型为空");
        // 库洛接口实际返回的 cardPoolType 常为中文卡池名（如“角色精准调谐”）或数字字符串；
        // 国际服多语言或新卡池名若暂未收录到本地映射表，按本次请求的卡池编号收纳，仅拒绝明确属于其他卡池的记录。
        crate::gachalog::model::pool_id(trimmed)
    } else {
        bail!("库洛抽卡卡池类型无效");
    };
    if let Some(actual_id) = parsed_id {
        ensure!(
            actual_id == expected_pool_id,
            "库洛抽卡响应包含其他卡池的数据"
        );
    }
    Ok(())
}

/// 将库洛或第三方抽卡记录中的 `resourceType` 归一化为标准值（"角色" 或 "武器"）。
pub(crate) fn normalize_resource_type(raw: &str, resource_id: i64, pool_id: u8) -> String {
    let trimmed = raw.trim();
    match trimmed {
        "角色" | "共鸣者" | "共鳴者" => return "角色".to_owned(),
        "武器" => return "武器".to_owned(),
        _ => {}
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "resonator" | "character" | "role" | "char" => return "角色".to_owned(),
        "weapon" => return "武器".to_owned(),
        _ => {}
    }
    let inferred = if resource_id.to_string().starts_with("21") {
        "武器"
    } else if resource_id > 0 && resource_id < 100_000 {
        "角色"
    } else if matches!(pool_id, 2 | 4 | 9 | 11 | 13) {
        "武器"
    } else {
        "角色"
    };
    tracing::warn!(
        raw_resource_type = trimmed,
        resource_id,
        pool_id,
        inferred,
        "库洛抽卡记录返回非常规 resourceType，已自动归一化"
    );
    inferred.to_owned()
}

fn native_pull(row: &Value, request: &GachaRequest, order: u64) -> Result<NormalizedPull> {
    fn integer(value: &Value, key: &str) -> Result<i64> {
        value
            .get(key)
            .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
            .ok_or_else(|| anyhow!("库洛抽卡整数字段无效"))
    }
    fn string(value: &Value, key: &str) -> Result<String> {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| anyhow!("库洛抽卡文本字段无效"))
    }
    let mut extra = row
        .as_object()
        .ok_or_else(|| anyhow!("库洛抽卡记录不是对象"))?
        .clone();
    verify_pool_type(row, request.pool_id)?;
    for key in [
        "cardPoolType",
        "resourceId",
        "qualityLevel",
        "resourceType",
        "name",
        "count",
        "time",
    ] {
        extra.remove(key);
    }
    validate_metadata(&Value::Object(extra.clone()), 4096)?;
    let resource_id = integer(row, "resourceId")?;
    let raw_resource_type = row
        .get("resourceType")
        .and_then(Value::as_str)
        .unwrap_or("");
    let pull = NormalizedPull {
        pool_id: request.pool_id,
        resource_id,
        quality: u8::try_from(integer(row, "qualityLevel")?)
            .map_err(|_| anyhow!("库洛抽卡星级无效"))?,
        resource_type: normalize_resource_type(raw_resource_type, resource_id, request.pool_id),
        name: string(row, "name")?,
        count: u32::try_from(integer(row, "count")?).map_err(|_| anyhow!("库洛抽卡数量无效"))?,
        time: string(row, "time")?,
        timezone_offset_minutes: None,
        external_id: None,
        id_namespace: None,
        gacha_id: None,
        local_record_ref: None,
        source: if request.global {
            "kuro-global"
        } else {
            "kuro-cn"
        }
        .into(),
        source_order: order,
        extra: Value::Object(extra),
    };
    pull.validate()?;
    Ok(pull)
}
