//! Explicit personal score/gacha uploads using only the managed ranking secret.
//! These protocols never carry Kuro credentials or complete player panel JSON.
use anyhow::{Result, anyhow, ensure};
use nuono_plugin::PluginHttpClient;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use serde::Serialize;
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub const MAX_UPLOAD_BYTES: usize = 512 * 1024;

#[derive(Clone, Debug, Serialize)]
pub struct CharacterUploadRow {
    pub char_id: u32,
    pub level: u32,
    pub chain: u8,
    pub weapon_id: u32,
    pub weapon_level: u32,
    pub weapon_reson_level: u32,
    pub sonata_name: String,
    pub phantom_score: f64,
    pub phantom_score_bg: String,
    pub expected_damage: f64,
    pub expected_name: String,
}

#[derive(Serialize)]
pub struct CharacterUploadRequest {
    pub user_id: String,
    pub waves_id: String,
    pub kuro_name: String,
    pub version: String,
    pub char_info: Vec<CharacterUploadRow>,
    pub role_num: usize,
    pub single_refresh: u8,
}

#[derive(Serialize)]
pub struct GachaUploadRequest {
    pub waves_id: String,
    /// The original endpoint accepts serialized statistics as a JSON string.
    pub gacha_details: String,
    pub datetime: String,
}

/// A reserved protocol category for gacha-user metadata, never a player panel
/// or a damage/scoring result. The real game UID remains `waves_id`.
#[derive(Serialize)]
pub struct GachaRegistrationRequest {
    pub user_id: String,
    pub waves_id: String,
    pub kuro_name: String,
    version: &'static str,
    char_info: [GachaRegistrationRow; 1],
    role_num: u8,
    single_refresh: u8,
}
#[derive(Serialize)]
struct GachaRegistrationRow {
    char_id: u32,
    level: u32,
    chain: u8,
    weapon_id: u32,
    weapon_level: u32,
    weapon_reson_level: u32,
    sonata_name: &'static str,
    phantom_score: f64,
    phantom_score_bg: &'static str,
    expected_damage: f64,
    expected_name: &'static str,
}
impl GachaRegistrationRequest {
    /// The pinned source uses this fixed category to register gacha identity.
    /// No character DTO, calculated outcome, or additional Kuro query is used.
    pub fn new(user_id: String, waves_id: String, kuro_name: String) -> Self {
        Self {
            user_id,
            waves_id,
            kuro_name,
            version: crate::rank::SOURCE_RANK_VERSION,
            char_info: [GachaRegistrationRow {
                char_id: 1000,
                level: 1,
                chain: 0,
                weapon_id: 10_000_000,
                weapon_level: 1,
                weapon_reson_level: 1,
                sonata_name: "",
                phantom_score: 0.0,
                phantom_score_bg: "c",
                expected_damage: 1.0,
                expected_name: "",
            }],
            role_num: 1,
            single_refresh: 1,
        }
    }
}

pub enum PersonalUploadPayload {
    Character(CharacterUploadRequest),
    Gacha(GachaUploadRequest),
    GachaRegistration(GachaRegistrationRequest),
}
impl PersonalUploadPayload {
    pub fn bytes(&self) -> Result<Vec<u8>> {
        let bytes = match self {
            Self::Character(request) => {
                validate_character(request)?;
                serde_json::to_vec(request)?
            }
            Self::Gacha(request) => {
                validate_uid(&request.waves_id)?;
                ensure!(
                    !request.gacha_details.is_empty()
                        && request.gacha_details.len() <= 16 * 1024
                        && !request.datetime.is_empty()
                        && request.datetime.len() <= 64,
                    "抽卡上传统计或时间字段无效"
                );
                let stats: serde_json::Value = serde_json::from_str(&request.gacha_details)?;
                ensure!(stats.is_object(), "抽卡上传统计必须是 JSON 对象");
                serde_json::to_vec(request)?
            }
            Self::GachaRegistration(request) => {
                validate_uid(&request.waves_id)?;
                ensure!(
                    native_user_id(&request.user_id) && text(&request.kuro_name, 256),
                    "抽卡用户登记元数据无效"
                );
                serde_json::to_vec(request)?
            }
        };
        ensure!(bytes.len() <= MAX_UPLOAD_BYTES, "上传内容超过完整请求预算");
        Ok(bytes)
    }
    fn path(&self) -> &'static str {
        match self {
            Self::Character(_) | Self::GachaRegistration(_) => "/top/waves/upload",
            Self::Gacha(_) => "/top/waves/gacha/upload",
        }
    }
}
fn validate_uid(uid: &str) -> Result<()> {
    crate::charinfo::simulation::validate_uid(uid)
}
fn text(value: &str, max: usize) -> bool {
    value.len() <= max && !value.chars().any(char::is_control)
}
fn native_user_id(value: &str) -> bool {
    value.starts_with("nuono/")
        && value.len() == 70
        && value[6..].bytes().all(|v| v.is_ascii_hexdigit())
}
fn validate_character(request: &CharacterUploadRequest) -> Result<()> {
    validate_uid(&request.waves_id)?;
    ensure!(
        native_user_id(&request.user_id)
            && text(&request.kuro_name, 256)
            && request.version == crate::rank::SOURCE_RANK_VERSION
            && (1..=1000).contains(&request.role_num)
            && !request.char_info.is_empty()
            && request.char_info.len() <= request.role_num
            && request.single_refresh <= 1
            && (request.single_refresh == 1 && request.char_info.len() == 1
                || request.single_refresh == 0 && request.char_info.len() == request.role_num),
        "角色排行上传元数据无效"
    );
    let mut ids = BTreeSet::new();
    for row in &request.char_info {
        ensure!(
            row.char_id > 0
                && row.char_id != 1000
                && ids.insert(row.char_id)
                && (1..=90).contains(&row.level)
                && row.chain <= 6
                && row.weapon_id > 0
                && (1..=90).contains(&row.weapon_level)
                && (1..=5).contains(&row.weapon_reson_level)
                && row.phantom_score.is_finite()
                && row.phantom_score >= 0.0
                && ["c", "b", "a", "s", "ss", "sss", "ace"]
                    .contains(&row.phantom_score_bg.as_str())
                && row.expected_damage.is_finite()
                && (0.0..=9_000_000_000_000_000.0).contains(&row.expected_damage)
                && text(&row.sonata_name, 256)
                && text(&row.expected_name, 1024),
            "角色排行上传字段无效"
        );
    }
    Ok(())
}

/// An HTTP response only confirms transport acknowledgement, not registration
/// or inclusion in a leaderboard. No upstream text is echoed into chat.
#[derive(Clone, Debug)]
pub struct UploadReceipt {
    pub http_status: u16,
    pub response_code: Option<i64>,
}

pub struct PersonalUploadClient {
    // Preserve the injected SDK transport settings, but fail closed when the
    // upload-only no-redirect/no-retry client cannot be constructed.
    http: Result<PluginHttpClient, ()>,
    permits: Arc<Semaphore>,
}
impl PersonalUploadClient {
    pub fn new(http: PluginHttpClient) -> Self {
        Self {
            http: http.without_redirects_and_retries().map_err(|_| ()),
            permits: Arc::new(Semaphore::new(2)),
        }
    }
    pub async fn acquire(&self) -> Result<OwnedSemaphorePermit> {
        self.transport()?;
        tokio::time::timeout(Duration::from_secs(5), self.permits.clone().acquire_owned())
            .await
            .map_err(|_| anyhow!("上传服务繁忙，本次未开始上传"))?
            .map_err(|_| anyhow!("上传服务已关闭"))
    }
    fn transport(&self) -> Result<&PluginHttpClient> {
        self.http
            .as_ref()
            .map_err(|_| anyhow!("上传专用网络客户端初始化失败，本次未开始上传"))
    }
    /// The service acquires a permit and revalidates the original owner/data
    /// proofs after waiting. This method performs exactly one POST, never retry.
    pub async fn send(
        &self,
        base: &str,
        token: &str,
        payload: &PersonalUploadPayload,
        _permit: &OwnedSemaphorePermit,
    ) -> Result<UploadReceipt> {
        let base = super::character_rank::validate_source(base)?;
        let bytes = payload.bytes()?;
        ensure!(
            !token.trim().is_empty() && token.len() <= 8192,
            "上传服务授权无效"
        );
        let mut auth = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| anyhow!("上传服务授权无效"))?;
        auth.set_sensitive(true);
        let http = self.transport()?;
        tokio::time::timeout(Duration::from_secs(15), async {
            let mut response = http
                .raw()
                .post(format!("{base}{}", payload.path()))
                .header(AUTHORIZATION, auth)
                .header(CONTENT_TYPE, "application/json")
                .body(bytes)
                .timeout(Duration::from_secs(10))
                .send()
                .await
                .map_err(|_| anyhow!("上传请求未完成；服务接收情况未知，请勿直接重复提交"))?;
            let status = response.status();
            const MAX_RESPONSE_BYTES: usize = 64 * 1024;
            ensure!(
                response
                    .content_length()
                    .is_none_or(|n| n <= MAX_RESPONSE_BYTES as u64),
                "上传响应超过预算；服务接收情况未知"
            );
            let mut body = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| anyhow!("上传响应未完成；服务接收情况未知"))?
            {
                ensure!(
                    chunk.len() <= MAX_RESPONSE_BYTES.saturating_sub(body.len()),
                    "上传响应超过预算；服务接收情况未知"
                );
                body.extend_from_slice(&chunk);
            }
            ensure!(
                status.is_success(),
                "上传服务返回 HTTP {}；本次未确认接收或入榜",
                status.as_u16()
            );
            let code = serde_json::from_slice::<serde_json::Value>(&body)
                .ok()
                .and_then(|value| value.get("code").and_then(serde_json::Value::as_i64));
            Ok(UploadReceipt {
                http_status: status.as_u16(),
                response_code: code,
            })
        })
        .await
        .map_err(|_| anyhow!("上传请求超时；服务接收情况未知，请勿直接重复提交"))?
    }
}
