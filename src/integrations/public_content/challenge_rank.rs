//! Fixed-617 challenge ranking/upload JSON protocols. No player credentials or
//! native identity belong in these wire DTOs. Upload HTTP responses are not an
//! attestation that a third-party service accepted or ranked the submission.
use anyhow::{Result, anyhow, ensure};
use nuono_plugin::PluginHttpClient;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use tokio::sync::Semaphore;

pub const DEFAULT_CHALLENGE_RANK_BASE_URL: &str = "https://rank.kokos.icu";
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_UPLOAD_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_REQUEST_BYTES: usize = 256 * 1024;
const MAX_RANK_ROWS: usize = 256;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatrixRankRequest {
    pub page: u8,
    pub page_num: u8,
    pub waves_id: String,
    pub version: String,
    pub waves_id_list: Option<Vec<String>>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SlashRankRequest {
    pub page: u8,
    pub page_num: u8,
    pub waves_id: String,
    pub version: String,
}
#[derive(Clone, Debug, Deserialize)]
pub struct RemoteMatrixRankData {
    pub rank_list: Vec<RemoteMatrixRankRow>,
    pub page: Option<u32>,
    pub page_num: Option<u32>,
    pub start_date: Option<String>,
    /// Filled from the actual envelope, not a default success-code convention.
    #[serde(skip)]
    pub response_code: Option<i64>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct RemoteMatrixRankRow {
    pub team: Option<RemoteMatrixTeam>,
    pub total_score: Option<i64>,
    pub team_count: Option<u32>,
    pub rank: Option<i64>,
    pub user_id: Option<String>,
    pub waves_id: Option<String>,
    pub kuro_name: Option<String>,
    pub alias_name: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct RemoteMatrixTeam {
    pub buff_icon: Option<String>,
    pub char_detail: Option<Vec<RemoteMatrixCharacter>>,
    pub score: Option<i64>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct RemoteMatrixCharacter {
    pub char_id: Option<u32>,
    /// Source -1 denotes unknown, independently of an explicitly returned zero.
    pub chain: Option<i64>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct RemoteSlashRankData {
    pub rank_list: Vec<RemoteSlashRankRow>,
    pub page: Option<u32>,
    pub page_num: Option<u32>,
    pub start_date: Option<String>,
    #[serde(skip)]
    pub response_code: Option<i64>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct RemoteSlashRankRow {
    pub half_list: Option<Vec<Option<RemoteSlashHalf>>>,
    pub score: Option<i64>,
    pub rank: Option<i64>,
    pub user_id: Option<String>,
    pub waves_id: Option<String>,
    pub kuro_name: Option<String>,
    pub alias_name: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct RemoteSlashHalf {
    pub buff_icon: Option<String>,
    pub buff_name: Option<String>,
    pub buff_quality: Option<u32>,
    pub char_detail: Option<Vec<RemoteSlashCharacter>>,
    pub score: Option<i64>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct RemoteSlashCharacter {
    pub char_id: Option<u32>,
    pub level: Option<u32>,
    pub chain: Option<i64>,
}
/// Includes the complete public envelope; arbitrary messages are never included
/// in user-facing transport errors, and missing data is not a successful [] list.
#[derive(Clone, Debug, Deserialize)]
pub struct ChallengeRankResponse<T> {
    pub code: Option<i64>,
    pub message: Option<String>,
    pub data: Option<T>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SlashUploadRequest {
    pub waves_id: String,
    pub challenge_id: u32,
    pub challenge_name: String,
    pub half_list: Vec<SlashUploadHalf>,
    pub rank: String,
    pub score: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SlashUploadHalf {
    pub buff_icon: String,
    pub buff_name: String,
    pub buff_quality: u32,
    pub char_ids: Vec<u32>,
    pub score: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MatrixUploadRequest {
    pub waves_id: String,
    pub team: MatrixUploadTeam,
    pub total_score: u64,
    pub team_count: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MatrixUploadTeam {
    pub char_infos: Vec<MatrixUploadCharacter>,
    pub score: u64,
    pub buff_icon: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MatrixUploadCharacter {
    pub char_id: u32,
    pub chain: u8,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AbyssUploadRequest {
    pub waves_id: String,
    pub abyss_record: Vec<AbyssUploadFloor>,
    pub version: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AbyssUploadFloor {
    pub area_type: String,
    pub area_name: String,
    pub floor: u32,
    pub char_ids: Vec<u32>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploadBusinessAcceptance {
    Unknown,
}
#[derive(Clone, Debug)]
pub struct ChallengeUploadHttpOutcome {
    pub http_status: u16,
    /// Preserves a numeric field if actually present, without assigning an
    /// undocumented success meaning to code 0 or any other value.
    pub response_code: Option<i64>,
    pub acceptance: UploadBusinessAcceptance,
}

pub fn validate_source(base: &str) -> Result<String> {
    let url = reqwest::Url::parse(base.trim()).map_err(|_| anyhow!("挑战排行来源地址无效"))?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "挑战排行来源地址无效"
    );
    Ok(url.as_str().trim_end_matches('/').into())
}
fn valid_uid(uid: &str, allow_empty: bool) -> bool {
    (allow_empty || !uid.is_empty())
        && uid.len() <= 20
        && uid.bytes().all(|byte| byte.is_ascii_digit())
}
fn validate_page(page: u8, page_num: u8, uid: &str, version: &str) -> Result<()> {
    ensure!(
        (1..=5).contains(&page)
            && page_num == 20
            && valid_uid(uid, true)
            && version == crate::rank::SOURCE_RANK_VERSION,
        "挑战排行请求无效"
    );
    Ok(())
}
fn validate_text(text: &str, bytes: usize) -> Result<()> {
    ensure!(
        text.len() <= bytes && !text.chars().any(char::is_control),
        "挑战排行文本字段无效"
    );
    Ok(())
}
fn validate_optional_text(text: &Option<String>, bytes: usize) -> Result<()> {
    if let Some(text) = text {
        validate_text(text, bytes)?;
    }
    Ok(())
}
fn validate_score(score: Option<i64>) -> Result<()> {
    ensure!(score.is_none_or(|score| score >= 0), "挑战排行分数字段无效");
    Ok(())
}
fn validate_chain(chain: Option<i64>) -> Result<()> {
    ensure!(
        chain.is_none_or(|chain| (-1..=6).contains(&chain)),
        "挑战排行共鸣链字段无效"
    );
    Ok(())
}
fn validate_char_ids(ids: &[u32]) -> Result<()> {
    ensure!(
        ids.len() <= 64 && ids.iter().all(|id| *id > 0),
        "挑战上传角色字段无效"
    );
    Ok(())
}
fn validate_json(value: &Value) -> Result<()> {
    let mut nodes = 0usize;
    let mut stack = vec![(value, 0usize)];
    while let Some((node, depth)) = stack.pop() {
        nodes += 1;
        ensure!(nodes <= 100_000 && depth <= 24, "挑战排行响应结构超过预算");
        match node {
            Value::Array(values) => stack.extend(values.iter().map(|value| (value, depth + 1))),
            Value::Object(values) => stack.extend(values.values().map(|value| (value, depth + 1))),
            _ => {}
        }
    }
    Ok(())
}
fn decode_json(bytes: &[u8]) -> Result<Value> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|_| anyhow!("挑战排行响应格式无效"))?;
    validate_json(&value)?;
    Ok(value)
}
fn transport_error(upload: bool, message: &str) -> anyhow::Error {
    if upload {
        anyhow!("{message}；上传接收情况未知")
    } else {
        anyhow!(message.to_owned())
    }
}

#[derive(Clone)]
pub struct ChallengeRankClient {
    http: PluginHttpClient,
    upload_http: Result<PluginHttpClient, ()>,
    base: String,
    permits: Arc<Semaphore>,
}
impl ChallengeRankClient {
    pub fn new(http: PluginHttpClient, base: String) -> Result<Self> {
        Ok(Self {
            upload_http: http.without_redirects_and_retries().map_err(|_| ()),
            http,
            base: validate_source(&base)?,
            permits: Arc::new(Semaphore::new(4)),
        })
    }
    /// Validate the dedicated upload transport before a caller marks a send as
    /// started. Read-only rankings continue using the original HTTP client.
    pub fn ensure_upload_ready(&self) -> Result<()> {
        ensure!(
            self.upload_http.is_ok(),
            "挑战上传 HTTP 客户端不可用，本次未开始上传"
        );
        Ok(())
    }
    async fn post(
        &self,
        endpoint: &str,
        request: &impl Serialize,
        token: &str,
        max_response_bytes: usize,
        upload: bool,
    ) -> Result<(u16, Vec<u8>)> {
        let http = if upload {
            self.upload_http
                .as_ref()
                .map_err(|_| anyhow!("挑战上传 HTTP 客户端不可用，本次未开始上传"))?
        } else {
            &self.http
        };
        ensure!(
            !token.trim().is_empty() && token.len() <= 8192,
            "挑战排行授权无效"
        );
        let mut authorization = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| anyhow!("挑战排行授权无效"))?;
        authorization.set_sensitive(true);
        let bytes = serde_json::to_vec(request).map_err(|_| anyhow!("挑战排行请求字段无效"))?;
        ensure!(bytes.len() <= MAX_REQUEST_BYTES, "挑战排行请求超过完整预算");
        let _permit = tokio::time::timeout(Duration::from_secs(5), self.permits.acquire())
            .await
            .map_err(|_| anyhow!("挑战排行请求繁忙"))?
            .map_err(|_| anyhow!("挑战排行已关闭"))?;
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut response = http
                .raw()
                .post(format!("{}{endpoint}", self.base))
                .header(AUTHORIZATION, authorization)
                .header(CONTENT_TYPE, "application/json")
                .body(bytes)
                .timeout(Duration::from_secs(10))
                .send()
                .await
                .map_err(|_| transport_error(upload, "挑战服务请求未完成"))?;
            ensure!(
                response
                    .content_length()
                    .is_none_or(|len| len <= max_response_bytes as u64),
                transport_error(upload, "挑战服务响应超过完整预算")
            );
            let status = response.status().as_u16();
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| transport_error(upload, "挑战服务响应未完成"))?
            {
                ensure!(
                    bytes.len().saturating_add(chunk.len()) <= max_response_bytes,
                    transport_error(upload, "挑战服务响应超过完整预算")
                );
                bytes.extend_from_slice(&chunk);
            }
            Ok((status, bytes))
        })
        .await
        .map_err(|_| transport_error(upload, "挑战服务请求超时"))?
    }
    async fn query<T: DeserializeOwned>(
        &self,
        endpoint: &str,
        request: &impl Serialize,
        token: &str,
    ) -> Result<(T, Option<i64>)> {
        let (status, bytes) = self
            .post(endpoint, request, token, MAX_RESPONSE_BYTES, false)
            .await?;
        ensure!(status == 200, "挑战排行服务未返回成功结果");
        let envelope: ChallengeRankResponse<T> = serde_json::from_value(decode_json(&bytes)?)
            .map_err(|_| anyhow!("挑战排行响应字段无效"))?;
        validate_optional_text(&envelope.message, 4096)?;
        let data = envelope
            .data
            .ok_or_else(|| anyhow!("挑战排行响应缺少数据"))?;
        Ok((data, envelope.code))
    }
    pub async fn matrix_rank(
        &self,
        request: &MatrixRankRequest,
        token: &str,
    ) -> Result<RemoteMatrixRankData> {
        validate_page(
            request.page,
            request.page_num,
            &request.waves_id,
            &request.version,
        )?;
        if let Some(uids) = &request.waves_id_list {
            ensure!(
                !uids.is_empty()
                    && uids.len() <= 2048
                    && uids.iter().all(|uid| valid_uid(uid, false))
                    && uids.iter().collect::<BTreeSet<_>>().len() == uids.len(),
                "挑战排行授权范围无效"
            );
        }
        let (mut data, response_code): (RemoteMatrixRankData, _) =
            self.query("/top/waves/matrix/rank", request, token).await?;
        data.response_code = response_code;
        data.validate()?;
        Ok(data)
    }
    pub async fn slash_rank(
        &self,
        request: &SlashRankRequest,
        token: &str,
    ) -> Result<RemoteSlashRankData> {
        validate_page(
            request.page,
            request.page_num,
            &request.waves_id,
            &request.version,
        )?;
        let (mut data, response_code): (RemoteSlashRankData, _) =
            self.query("/top/waves/slash/rank", request, token).await?;
        data.response_code = response_code;
        data.validate()?;
        Ok(data)
    }
    async fn upload(
        &self,
        endpoint: &str,
        request: &impl Serialize,
        token: &str,
    ) -> Result<ChallengeUploadHttpOutcome> {
        let (http_status, bytes) = self
            .post(endpoint, request, token, MAX_UPLOAD_RESPONSE_BYTES, true)
            .await?;
        // The original handlers accepted arbitrary HTTP bodies, with no ack
        // schema. Keep a real numeric code if present, but never retain the body
        // or infer acknowledgement from HTTP 200, JSON, or code 0.
        let response_code = match serde_json::from_slice::<Value>(&bytes) {
            Ok(value) => {
                validate_json(&value)
                    .map_err(|_| transport_error(true, "挑战上传响应结构超过预算"))?;
                value.get("code").and_then(Value::as_i64)
            }
            Err(_) => None,
        };
        Ok(ChallengeUploadHttpOutcome {
            http_status,
            response_code,
            acceptance: UploadBusinessAcceptance::Unknown,
        })
    }
    pub async fn upload_slash(
        &self,
        request: &SlashUploadRequest,
        token: &str,
    ) -> Result<ChallengeUploadHttpOutcome> {
        ensure!(
            valid_uid(&request.waves_id, false)
                && request.challenge_id > 0
                && request.half_list.len() <= 32
                && !request.rank.is_empty(),
            "海墟上传请求无效"
        );
        validate_text(&request.challenge_name, 1024)?;
        validate_text(&request.rank, 64)?;
        for half in &request.half_list {
            validate_text(&half.buff_icon, 4096)?;
            validate_text(&half.buff_name, 1024)?;
            validate_char_ids(&half.char_ids)?;
        }
        self.upload("/top/waves/slash/upload", request, token).await
    }
    pub async fn upload_matrix(
        &self,
        request: &MatrixUploadRequest,
        token: &str,
    ) -> Result<ChallengeUploadHttpOutcome> {
        ensure!(
            valid_uid(&request.waves_id, false)
                && !request.team.char_infos.is_empty()
                && request.team.char_infos.len() <= 64
                && request.team_count > 0
                && request.team_count <= 512
                && request
                    .team
                    .char_infos
                    .iter()
                    .all(|role| role.char_id > 0 && role.chain <= 6),
            "矩阵上传请求无效"
        );
        validate_text(&request.team.buff_icon, 4096)?;
        self.upload("/top/waves/matrix/upload", request, token)
            .await
    }
    pub async fn upload_abyss(
        &self,
        request: &AbyssUploadRequest,
        token: &str,
    ) -> Result<ChallengeUploadHttpOutcome> {
        ensure!(
            valid_uid(&request.waves_id, false)
                && request.version == crate::rank::SOURCE_RANK_VERSION
                && !request.abyss_record.is_empty()
                && request.abyss_record.len() <= 64,
            "深塔上传请求无效"
        );
        for floor in &request.abyss_record {
            ensure!(
                matches!(floor.area_type.as_str(), "l4" | "m4" | "r4" | "a")
                    && (1..=64).contains(&floor.floor)
                    && !floor.char_ids.is_empty(),
                "深塔上传关卡字段无效"
            );
            validate_text(&floor.area_name, 1024)?;
            validate_char_ids(&floor.char_ids)?;
        }
        self.upload("/top/waves/abyss/upload", request, token).await
    }
}

fn validate_rank_row(
    rank: Option<i64>,
    user_id: &Option<String>,
    waves_id: &Option<String>,
    kuro_name: &Option<String>,
    alias_name: &Option<String>,
) -> Result<()> {
    ensure!(rank.is_none_or(|rank| rank >= 0), "挑战排名字段无效");
    for text in [user_id, waves_id, kuro_name, alias_name] {
        validate_optional_text(text, 1024)?;
    }
    Ok(())
}
impl RemoteMatrixRankData {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.rank_list.len() <= MAX_RANK_ROWS,
            "矩阵排行超过完整条目预算"
        );
        validate_optional_text(&self.start_date, 1024)?;
        for row in &self.rank_list {
            validate_rank_row(
                row.rank,
                &row.user_id,
                &row.waves_id,
                &row.kuro_name,
                &row.alias_name,
            )?;
            validate_score(row.total_score)?;
            if let Some(team) = &row.team {
                validate_optional_text(&team.buff_icon, 4096)?;
                validate_score(team.score)?;
                if let Some(roles) = &team.char_detail {
                    ensure!(roles.len() <= 64, "矩阵角色列表超过完整预算");
                    for role in roles {
                        validate_chain(role.chain)?;
                    }
                }
            }
        }
        Ok(())
    }
}
impl RemoteSlashRankData {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.rank_list.len() <= MAX_RANK_ROWS,
            "海墟排行超过完整条目预算"
        );
        validate_optional_text(&self.start_date, 1024)?;
        for row in &self.rank_list {
            validate_rank_row(
                row.rank,
                &row.user_id,
                &row.waves_id,
                &row.kuro_name,
                &row.alias_name,
            )?;
            validate_score(row.score)?;
            if let Some(halves) = &row.half_list {
                ensure!(halves.len() <= 32, "海墟半场列表超过完整预算");
                for half in halves.iter().flatten() {
                    validate_optional_text(&half.buff_icon, 4096)?;
                    validate_optional_text(&half.buff_name, 1024)?;
                    validate_score(half.score)?;
                    if let Some(roles) = &half.char_detail {
                        ensure!(roles.len() <= 64, "海墟角色列表超过完整预算");
                        for role in roles {
                            validate_chain(role.chain)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
