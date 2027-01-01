//! Bounded cloud OCR adapters. These adapters only upload supplied image bytes.
//!
//! Protocols are selected explicitly: Paddle's synchronous `ocrResults`, AI Studio
//! jobs + JSONL, the old normalized `text/box/confidence` array, and OCR.space's
//! word overlay. Responses are never searched recursively for plausible text.

use std::{fmt, io::Cursor, sync::Arc, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use nuono_plugin::PluginHttpClient;
use reqwest::{Url, header::HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrDocument {
    pub width: u32,
    pub height: u32,
    pub lines: Vec<OcrLine>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrLine {
    pub text: String,
    /// Original image pixels: `[left, top, right, bottom]`, never width/height.
    pub bbox: [f64; 4],
    /// A missing confidence is unknown, not an implicit perfect score.
    pub confidence: Option<f64>,
}

/// Bytes prepared for upload without changing the coordinate system. In
/// particular, free OCR.space requests may need JPEG encoding below 1 MB.
pub struct PreparedImage {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub mime_type: &'static str,
    pub reencoded: bool,
}

/// Explicit diagnostics only. This payload may contain private recognized text
/// and presigned URLs. Never log it or treat it as a validated OCR document.
pub struct OcrDiagnosticResponse {
    pub width: u32,
    pub height: u32,
    pub body: Vec<u8>,
}

/// Preserve pixel dimensions while fitting the configured provider upload limit.
/// This never resizes the image, so OCR boxes still address the original card.
pub fn prepare_image(
    image: &[u8],
    provider: OcrProvider,
    max_bytes: usize,
) -> OcrResult<PreparedImage> {
    if image.is_empty() || image.len() > 20 * 1024 * 1024 || max_bytes == 0 {
        return Err(OcrError::InputTooLarge);
    }
    let (width, height, mime, _) = image_info(image)?;
    if image.len() <= max_bytes && !(provider == OcrProvider::OcrSpace && mime == "image/webp") {
        return Ok(PreparedImage {
            bytes: image.to_vec(),
            width,
            height,
            mime_type: mime,
            reencoded: false,
        });
    }
    // Decode only after checking dimensions and byte limits above. JPEG has no
    // alpha; composite transparency onto white rather than turning it black.
    let decoded = image::load_from_memory(image)
        .map_err(|_| OcrError::InvalidImage)?
        .to_rgba8();
    let mut rgb = image::RgbImage::new(width, height);
    for (source, target) in decoded.pixels().zip(rgb.pixels_mut()) {
        let alpha = u32::from(source[3]);
        for channel in 0..3 {
            target[channel] =
                ((u32::from(source[channel]) * alpha + 255 * (255 - alpha) + 127) / 255) as u8;
        }
    }
    for quality in [95, 90, 85, 80, 75, 70] {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality)
            .encode_image(&rgb)
            .map_err(|_| OcrError::InvalidImage)?;
        if bytes.len() <= max_bytes {
            return Ok(PreparedImage {
                bytes,
                width,
                height,
                mime_type: "image/jpeg",
                reencoded: true,
            });
        }
    }
    // Do not silently shrink the card or degrade text below quality 70.
    Err(OcrError::InputTooLarge)
}

/// 将超大截图逐步缩放并压缩为 JPEG 以满足服务商体积限制，返回 `(原图宽, 原图高, 压缩字节)`。
fn scale_image_for_limit(image: &[u8], max_bytes: usize) -> OcrResult<(u32, u32, Vec<u8>)> {
    if image.is_empty() || image.len() > 20 * 1024 * 1024 || max_bytes == 0 {
        return Err(OcrError::InputTooLarge);
    }
    let decoded = image::load_from_memory(image).map_err(|_| OcrError::InvalidImage)?;
    let (orig_w, orig_h) = (decoded.width(), decoded.height());
    let mut current = if orig_w > 2400 || orig_h > 2400 {
        decoded.resize(2400, 2400, image::imageops::FilterType::Lanczos3)
    } else {
        decoded
    };
    for _ in 0..8 {
        let rgb = current.to_rgb8();
        for quality in [88, 78] {
            let mut bytes = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality)
                .encode_image(&rgb)
                .map_err(|_| OcrError::InvalidImage)?;
            if bytes.len() <= max_bytes {
                return Ok((orig_w, orig_h, bytes));
            }
        }
        let next_w = ((current.width() as f32) * 0.8).round().max(320.0) as u32;
        let next_h = ((current.height() as f32) * 0.8).round().max(320.0) as u32;
        if next_w == current.width() && next_h == current.height() {
            break;
        }
        current = current.resize(next_w, next_h, image::imageops::FilterType::Lanczos3);
    }
    Err(OcrError::InputTooLarge)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrProvider {
    #[default]
    PaddleSync,
    PaddleJobs,
    PaddleLegacy,
    OcrSpace,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrAuthScheme {
    #[default]
    Token,
    Bearer,
    None,
}

/// Non-secret settings. The API key is passed separately from the secret store.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OcrConfig {
    pub provider: OcrProvider,
    pub endpoint: String,
    pub auth_scheme: OcrAuthScheme,
    pub model: String,
    /// Provider-native recognition language: Paddle `ch`, OCR.space `cht`, etc.
    /// This is independent from the user's UI/reply language.
    pub language: String,
    pub engine: u8,
    pub request_timeout_secs: u64,
    pub total_timeout_secs: u64,
    /// 可选：异步任务持续处于排队状态超过该秒数时提前中止（供备用 OCR 快速降级使用）。
    pub queue_abort_secs: Option<u64>,
    pub poll_interval_ms: u64,
    pub max_input_bytes: usize,
    pub max_response_bytes: usize,
    pub max_concurrency: usize,
}

impl Default for OcrConfig {
    fn default() -> Self {
        Self {
            provider: OcrProvider::PaddleSync,
            endpoint: String::new(),
            auth_scheme: OcrAuthScheme::Token,
            model: "PP-OCRv6".into(),
            language: "ch".into(),
            engine: 2,
            request_timeout_secs: 60,
            total_timeout_secs: 180,
            queue_abort_secs: None,
            poll_interval_ms: 2000,
            max_input_bytes: 8 * 1024 * 1024,
            max_response_bytes: 8 * 1024 * 1024,
            max_concurrency: 2,
        }
    }
}

/// Errors deliberately exclude response bodies, URLs and authentication headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OcrError {
    InvalidConfig(&'static str),
    MissingCredential,
    InvalidImage,
    InputTooLarge,
    Busy,
    Timeout,
    Transport,
    RateLimited { retry_after_seconds: Option<u64> },
    Http { status: u16 },
    ResponseTooLarge,
    InvalidResponse(&'static str),
    ProviderRejected { code: Option<i64> },
    NoPositionedText,
}

impl fmt::Display for OcrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(reason) => write!(f, "OCR 配置无效：{reason}"),
            Self::MissingCredential => f.write_str("OCR 服务访问令牌尚未配置"),
            Self::InvalidImage => f.write_str("OCR 只接受尺寸有效的 PNG、JPEG 或 WebP 图片"),
            Self::InputTooLarge => f.write_str("图片超过 OCR 上传大小或像素限制"),
            Self::Busy => f.write_str("OCR 正在处理其他图片，请稍后重试"),
            Self::Timeout => f.write_str("OCR 请求超时，未保存识别结果"),
            Self::Transport => f.write_str("OCR 服务连接失败"),
            Self::RateLimited { .. } => f.write_str("OCR 服务额度不足或请求过于频繁，请稍后重试"),
            Self::Http { status } => write!(f, "OCR 服务返回 HTTP {status}"),
            Self::ResponseTooLarge => f.write_str("OCR 响应超过大小限制"),
            Self::InvalidResponse(reason) => write!(f, "OCR 响应格式不受支持：{reason}"),
            Self::ProviderRejected { code } => write!(f, "OCR 服务未完成识别（错误代码 {code:?}）"),
            Self::NoPositionedText => f.write_str("OCR 没有返回带坐标的文字，无法解析配装卡"),
        }
    }
}

impl std::error::Error for OcrError {}
pub type OcrResult<T> = Result<T, OcrError>;

/// Clones share both the connection pool and concurrency budget. Keep one instance
/// in the import service; do not construct a new client per incoming command.
#[derive(Clone)]
pub struct CloudOcr {
    config: OcrConfig,
    endpoint: Url,
    http: PluginHttpClient,
    permits: Arc<Semaphore>,
}

impl CloudOcr {
    pub fn new(host: &PluginHttpClient, config: OcrConfig) -> OcrResult<Self> {
        let endpoint = validate_config(&config)?;
        let http = host
            .rebuild_builder()
            .timeout(Duration::from_secs(config.request_timeout_secs))
            .connect_timeout(Duration::from_secs(10.min(config.request_timeout_secs)))
            .follow_redirects(false)
            .retry_protocol_nacks(false)
            .try_build()
            .map_err(|_| OcrError::InvalidConfig("无法创建 HTTP 客户端"))?;
        Ok(Self {
            permits: Arc::new(Semaphore::new(config.max_concurrency)),
            config,
            endpoint,
            http,
        })
    }

    pub async fn recognize(&self, image: &[u8], token: Option<&str>) -> OcrResult<OcrDocument> {
        let response = self.recognize_for_diagnostics(image, token).await?;
        normalize_response(
            self.config.provider,
            &response.body,
            response.width,
            response.height,
        )
    }

    /// 针对手机翻拍大图等场景：当超出服务商单次字节上限（如 OCR.space 免费 1 MB）时按比例缩图上传，
    /// 并将返回的文字坐标精准映射回原图像素坐标系。
    pub async fn recognize_with_scaling(
        &self,
        image: &[u8],
        token: Option<&str>,
    ) -> OcrResult<OcrDocument> {
        match self.recognize(image, token).await {
            Err(OcrError::InputTooLarge) => {
                let (orig_w, orig_h, scaled_bytes) =
                    scale_image_for_limit(image, self.config.max_input_bytes)?;
                let mut doc = self.recognize(&scaled_bytes, token).await?;
                let sx = f64::from(orig_w) / f64::from(doc.width.max(1));
                let sy = f64::from(orig_h) / f64::from(doc.height.max(1));
                for line in &mut doc.lines {
                    line.bbox[0] *= sx;
                    line.bbox[1] *= sy;
                    line.bbox[2] *= sx;
                    line.bbox[3] *= sy;
                }
                doc.width = orig_w;
                doc.height = orig_h;
                Ok(doc)
            }
            other => other,
        }
    }

    /// Perform the same bounded upload as `recognize`, retaining the final raw
    /// response for an explicitly requested private diagnostic capture. Callers
    /// must run `normalize_response` before accepting any recognition result.
    pub async fn recognize_for_diagnostics(
        &self,
        image: &[u8],
        token: Option<&str>,
    ) -> OcrResult<OcrDiagnosticResponse> {
        let _permit = self.permits.try_acquire().map_err(|_| OcrError::Busy)?;
        let auth = self.authentication(token)?;
        let prepared = prepare_image(image, self.config.provider, self.config.max_input_bytes)?;
        let filename = match prepared.mime_type {
            "image/jpeg" => "card.jpg",
            "image/webp" => "card.webp",
            _ => "card.png",
        };
        let body = tokio::time::timeout(
            Duration::from_secs(self.config.total_timeout_secs),
            self.recognize_inner(&prepared.bytes, prepared.mime_type, filename, auth),
        )
        .await
        .map_err(|_| OcrError::Timeout)??;
        Ok(OcrDiagnosticResponse {
            width: prepared.width,
            height: prepared.height,
            body,
        })
    }

    fn authentication(&self, token: Option<&str>) -> OcrResult<Option<HeaderValue>> {
        let scheme = match self.config.provider {
            OcrProvider::OcrSpace => "",
            OcrProvider::PaddleJobs => "Bearer ",
            _ => match self.config.auth_scheme {
                OcrAuthScheme::Token => "token ",
                OcrAuthScheme::Bearer => "Bearer ",
                OcrAuthScheme::None => return Ok(None),
            },
        };
        let token = token
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(OcrError::MissingCredential)?;
        // Tokens are raw credentials; the configured scheme is the only prefix.
        let mut value = HeaderValue::from_str(&format!("{scheme}{token}"))
            .map_err(|_| OcrError::InvalidConfig("令牌包含非法字符"))?;
        value.set_sensitive(true);
        Ok(Some(value))
    }

    async fn recognize_inner(
        &self,
        image: &[u8],
        mime: &'static str,
        filename: &'static str,
        auth: Option<HeaderValue>,
    ) -> OcrResult<Vec<u8>> {
        if self.config.provider == OcrProvider::PaddleJobs {
            return self.recognize_job(image, mime, filename, auth).await;
        }
        let request = self.http.raw().post(self.endpoint.clone());
        let request = if self.config.provider == OcrProvider::OcrSpace {
            if mime == "image/webp" {
                return Err(OcrError::InvalidImage);
            }
            request
                .header("apikey", auth.ok_or(OcrError::MissingCredential)?)
                .multipart(
                    reqwest::multipart::Form::new()
                        .part("file", image_part(image, mime, filename)?)
                        .text("language", self.config.language.clone())
                        .text("OCREngine", self.config.engine.to_string())
                        .text("isOverlayRequired", "true")
                        .text("detectOrientation", "false")
                        .text("scale", "true")
                        .text("isCreateSearchablePdf", "false"),
                )
        } else {
            let request = with_auth(request, auth);
            request.json(&json!({
                "file": STANDARD.encode(image), "fileType": 1,
                "useDocOrientationClassify": false, "useDocUnwarping": false,
                "useTextlineOrientation": false,
                "textDetLimitSideLen": 1500,
                "textDetLimitType": "max",
                "textDetThresh": 0.3,
                "textDetBoxThresh": 0.6,
                "textDetUnclipRatio": 1.5,
                "textRecScoreThresh": 0.5,
                "lang": self.config.language
            }))
        };
        self.send_bounded(request).await
    }

    async fn recognize_job(
        &self,
        image: &[u8],
        mime: &'static str,
        filename: &'static str,
        auth: Option<HeaderValue>,
    ) -> OcrResult<Vec<u8>> {
        let form = reqwest::multipart::Form::new()
            .part("file", image_part(image, mime, filename)?)
            .text("model", self.config.model.clone())
            .text(
                "optionalPayload",
                json!({
                    "useDocOrientationClassify": false,
                    "useDocUnwarping": false,
                    "useTextlineOrientation": false
                })
                .to_string(),
            );
        let submitted = self
            .send_json(
                with_auth(self.http.raw().post(self.endpoint.clone()), auth.clone())
                    .multipart(form),
            )
            .await?;
        check_business_code(&submitted, "code", "msg")?;
        let job_id = submitted
            .pointer("/data/jobId")
            .and_then(|v| {
                v.as_str()
                    .map(ToOwned::to_owned)
                    .or_else(|| v.as_i64().map(|n| n.to_string()))
            })
            .filter(|id| {
                !id.is_empty()
                    && id.len() <= 200
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
            })
            .ok_or(OcrError::InvalidResponse("jobs 缺少有效 jobId"))?;
        let mut poll_url = self.endpoint.clone();
        poll_url
            .path_segments_mut()
            .map_err(|_| OcrError::InvalidConfig("jobs 地址不能追加任务 ID"))?
            .pop_if_empty()
            .push(&job_id);
        let submitted_at = std::time::Instant::now();
        let result_url = loop {
            let polled = self
                .send_json(with_auth(
                    self.http.raw().get(poll_url.clone()),
                    auth.clone(),
                ))
                .await?;
            check_business_code(&polled, "code", "msg")?;
            match polled.pointer("/data/state").and_then(Value::as_str) {
                Some("done") => {
                    let value = polled
                        .pointer("/data/resultUrl/jsonUrl")
                        .and_then(Value::as_str)
                        .ok_or(OcrError::InvalidResponse("jobs 缺少结果地址"))?;
                    break validate_result_url(value, &self.endpoint)?;
                }
                Some("failed" | "cancelled" | "canceled") => {
                    return Err(OcrError::ProviderRejected { code: None });
                }
                Some("pending" | "queued" | "waiting") => {
                    if self
                        .config
                        .queue_abort_secs
                        .is_some_and(|limit| submitted_at.elapsed().as_secs() >= limit)
                    {
                        return Err(OcrError::Busy);
                    }
                    tokio::time::sleep(Duration::from_millis(self.config.poll_interval_ms)).await;
                }
                Some("running" | "processing" | "created") => {
                    tokio::time::sleep(Duration::from_millis(self.config.poll_interval_ms)).await;
                }
                _ => return Err(OcrError::InvalidResponse("未知 jobs 状态")),
            }
        };
        // Result URLs are typically presigned object-storage URLs. Never attach
        // the OCR API token, even if a result happens to share the API's host.
        self.send_bounded(self.http.raw().get(result_url)).await
    }

    async fn send_json(&self, request: reqwest::RequestBuilder) -> OcrResult<Value> {
        let bytes = self.send_bounded(request).await?;
        serde_json::from_slice(&bytes).map_err(|_| OcrError::InvalidResponse("无效 JSON"))
    }

    async fn send_bounded(&self, request: reqwest::RequestBuilder) -> OcrResult<Vec<u8>> {
        let mut response = request.send().await.map_err(transport_error)?;
        if response.status().as_u16() == 429 {
            let retry_after_seconds = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse().ok());
            return Err(OcrError::RateLimited {
                retry_after_seconds,
            });
        }
        if !response.status().is_success() {
            return Err(OcrError::Http {
                status: response.status().as_u16(),
            });
        }
        if response
            .content_length()
            .is_some_and(|n| n > self.config.max_response_bytes as u64)
        {
            return Err(OcrError::ResponseTooLarge);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
            if body.len().saturating_add(chunk.len()) > self.config.max_response_bytes {
                return Err(OcrError::ResponseTooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}

fn validate_config(config: &OcrConfig) -> OcrResult<Url> {
    let endpoint =
        Url::parse(&config.endpoint).map_err(|_| OcrError::InvalidConfig("服务地址无效"))?;
    if !matches!(endpoint.scheme(), "http" | "https")
        || endpoint.host_str().is_none()
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return Err(OcrError::InvalidConfig(
            "服务地址需为不含用户名、密码、查询或片段的 HTTP(S) URL",
        ));
    }
    if !(1..=120).contains(&config.request_timeout_secs)
        || !(1..=300).contains(&config.total_timeout_secs)
        || !(50..=10_000).contains(&config.poll_interval_ms)
        || !(1..=8).contains(&config.max_concurrency)
        || !(1..=20 * 1024 * 1024).contains(&config.max_input_bytes)
        || !(1024..=16 * 1024 * 1024).contains(&config.max_response_bytes)
    {
        return Err(OcrError::InvalidConfig("超时、并发或大小限制超出范围"));
    }
    if config.model.trim().is_empty() || config.model.len() > 128 {
        return Err(OcrError::InvalidConfig("模型名无效"));
    }
    if config.language.is_empty()
        || config.language.len() > 32
        || !config
            .language
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err(OcrError::InvalidConfig("识别语言代码无效"));
    }
    if config.provider == OcrProvider::OcrSpace {
        if !(1..=3).contains(&config.engine) {
            return Err(OcrError::InvalidConfig("OCR.space 引擎应为 1、2 或 3"));
        }
        if !matches!(
            config.language.as_str(),
            "chs" | "cht" | "eng" | "jpn" | "kor" | "auto"
        ) || (config.language == "auto" && config.engine == 1)
        {
            return Err(OcrError::InvalidConfig(
                "OCR.space 使用 chs/cht/eng/jpn/kor，自动语言需引擎 2 或 3",
            ));
        }
    }
    Ok(endpoint)
}

fn validate_result_url(value: &str, endpoint: &Url) -> OcrResult<Url> {
    let url = Url::parse(value).map_err(|_| OcrError::InvalidResponse("jobs 结果地址无效"))?;
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return Err(OcrError::InvalidResponse("jobs 结果地址含认证信息或片段"));
    }
    let same_origin = url.origin() == endpoint.origin();
    // A configured local service may return its own HTTP result. Remote result
    // downloads must use HTTPS, and cannot point at a literal private address.
    if !same_origin {
        if url.scheme() != "https" || url.host_str().is_none_or(is_private_host) {
            return Err(OcrError::InvalidResponse(
                "jobs 结果地址需为公开 HTTPS 地址或配置服务的同源地址",
            ));
        }
    } else if !matches!(url.scheme(), "http" | "https") {
        return Err(OcrError::InvalidResponse("jobs 结果地址协议无效"));
    }
    Ok(url)
}

fn is_private_host(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || !host.contains('.') && !host.contains(':')
    {
        return true;
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(ip) => {
                ip.is_private()
                    || ip.is_loopback()
                    || ip.is_link_local()
                    || ip.is_unspecified()
                    || ip.is_multicast()
                    || ip.is_broadcast()
            }
            std::net::IpAddr::V6(ip) => {
                ip.is_loopback()
                    || ip.is_unspecified()
                    || ip.is_unique_local()
                    || ip.is_unicast_link_local()
                    || ip.is_multicast()
                    || ip
                        .to_ipv4_mapped()
                        .is_some_and(|v4| is_private_host(&v4.to_string()))
            }
        };
    }
    false
}

fn with_auth(
    request: reqwest::RequestBuilder,
    auth: Option<HeaderValue>,
) -> reqwest::RequestBuilder {
    match auth {
        Some(auth) => request.header(reqwest::header::AUTHORIZATION, auth),
        None => request,
    }
}

fn image_part(
    image: &[u8],
    mime: &'static str,
    filename: &'static str,
) -> OcrResult<reqwest::multipart::Part> {
    reqwest::multipart::Part::bytes(image.to_vec())
        .file_name(filename)
        .mime_str(mime)
        .map_err(|_| OcrError::InvalidImage)
}

fn transport_error(error: reqwest::Error) -> OcrError {
    if error.is_timeout() {
        OcrError::Timeout
    } else {
        OcrError::Transport
    }
}

fn image_info(bytes: &[u8]) -> OcrResult<(u32, u32, &'static str, &'static str)> {
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| OcrError::InvalidImage)?;
    let (mime, filename) = match reader.format() {
        Some(image::ImageFormat::Png) => ("image/png", "card.png"),
        Some(image::ImageFormat::Jpeg) => ("image/jpeg", "card.jpg"),
        Some(image::ImageFormat::WebP) => ("image/webp", "card.webp"),
        _ => return Err(OcrError::InvalidImage),
    };
    let (width, height) = reader
        .into_dimensions()
        .map_err(|_| OcrError::InvalidImage)?;
    if width == 0
        || height == 0
        || width > 8192
        || height > 8192
        || u64::from(width) * u64::from(height) > 32_000_000
    {
        return Err(OcrError::InputTooLarge);
    }
    Ok((width, height, mime, filename))
}

/// Replay a captured, redacted protocol response without making a network call.
/// `width`/`height` are the uploaded image's dimensions, not inferred from text.
pub fn normalize_response(
    provider: OcrProvider,
    bytes: &[u8],
    width: u32,
    height: u32,
) -> OcrResult<OcrDocument> {
    if width == 0 || height == 0 || bytes.len() > 16 * 1024 * 1024 {
        return Err(OcrError::InvalidResponse("图片尺寸或响应大小无效"));
    }
    let mut document = OcrDocument {
        width,
        height,
        lines: Vec::new(),
    };
    if provider == OcrProvider::PaddleJobs {
        let text = std::str::from_utf8(bytes)
            .map_err(|_| OcrError::InvalidResponse("jobs JSONL 非 UTF-8"))?;
        let records: Vec<_> = text.lines().filter(|s| !s.trim().is_empty()).collect();
        if records.is_empty() {
            return Err(OcrError::InvalidResponse("jobs JSONL 为空"));
        }
        for record in records {
            let value: Value =
                serde_json::from_str(record).map_err(|_| OcrError::InvalidResponse("无效 JSON"))?;
            if value.get("errorCode").is_some() {
                check_business_code(&value, "errorCode", "errorMsg")?;
            }
            parse_paddle(&value, &mut document)?;
        }
    } else {
        let value: Value =
            serde_json::from_slice(bytes).map_err(|_| OcrError::InvalidResponse("无效 JSON"))?;
        match provider {
            OcrProvider::PaddleSync => {
                check_business_code(&value, "errorCode", "errorMsg")?;
                parse_paddle(&value, &mut document)?;
            }
            OcrProvider::PaddleJobs => unreachable!(),
            OcrProvider::PaddleLegacy => parse_legacy(&value, &mut document)?,
            OcrProvider::OcrSpace => parse_space(&value, &mut document)?,
        }
    }
    if document.lines.is_empty() {
        return Err(OcrError::NoPositionedText);
    }
    Ok(document)
}

fn code(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.parse().ok())
}

fn check_business_code(
    value: &Value,
    key: &'static str,
    message_key: &'static str,
) -> OcrResult<()> {
    let result = value
        .get(key)
        .and_then(code)
        .ok_or(OcrError::InvalidResponse("缺少业务状态码"))?;
    if result == 0 {
        return Ok(());
    }
    if result == 429 || quota_message(value.get(message_key)) {
        return Err(OcrError::RateLimited {
            retry_after_seconds: None,
        });
    }
    Err(OcrError::ProviderRejected { code: Some(result) })
}

fn quota_message(value: Option<&Value>) -> bool {
    let Some(value) = value else {
        return false;
    };
    let matches = |s: &str| {
        let lower = s.to_ascii_lowercase();
        lower.contains("quota")
            || lower.contains("rate limit")
            || lower.contains("limit exceeded")
            || lower.contains("maximum number of requests")
            || s.contains("额度")
            || s.contains("配额")
    };
    value.as_str().is_some_and(matches)
        || value
            .as_array()
            .is_some_and(|v| v.iter().filter_map(Value::as_str).any(matches))
}

fn parse_paddle(value: &Value, document: &mut OcrDocument) -> OcrResult<()> {
    let pages = value
        .pointer("/result/ocrResults")
        .and_then(Value::as_array)
        .ok_or(OcrError::InvalidResponse("缺少 result.ocrResults"))?;
    if pages.is_empty() {
        return Err(OcrError::NoPositionedText);
    }
    for item in pages {
        let page = item
            .get("prunedResult")
            .ok_or(OcrError::InvalidResponse("缺少 prunedResult"))?;
        let texts = page
            .get("rec_texts")
            .and_then(Value::as_array)
            .ok_or(OcrError::InvalidResponse("缺少 rec_texts"))?;
        let boxes = page
            .get("rec_polys")
            .and_then(Value::as_array)
            .ok_or(OcrError::NoPositionedText)?;
        if texts.len() != boxes.len() {
            return Err(OcrError::InvalidResponse("文字与坐标数量不一致"));
        }
        let scores = match page.get("rec_scores") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_array()
                    .filter(|scores| scores.len() == texts.len())
                    .ok_or(OcrError::InvalidResponse("文字与置信度数量不一致"))?,
            ),
        };
        for (index, text) in texts.iter().enumerate() {
            let text = text
                .as_str()
                .ok_or(OcrError::InvalidResponse("文字必须为字符串"))?;
            let bbox = polygon_bbox(&boxes[index])?;
            let confidence = confidence(scores.map(|s| &s[index]))?;
            push_line(document, text, bbox, confidence)?;
        }
    }
    Ok(())
}

fn parse_legacy(value: &Value, document: &mut OcrDocument) -> OcrResult<()> {
    // The explicit legacy protocol is an array, or `{errorCode:0,result:[...]}`.
    let rows = if value.is_array() {
        value
    } else {
        check_business_code(value, "errorCode", "errorMsg")?;
        value
            .get("result")
            .ok_or(OcrError::InvalidResponse("legacy 缺少 result"))?
    }
    .as_array()
    .ok_or(OcrError::InvalidResponse(
        "legacy 应为 text/box/confidence 数组",
    ))?;
    for row in rows {
        let text = row
            .get("text")
            .and_then(Value::as_str)
            .ok_or(OcrError::InvalidResponse("legacy 缺少 text"))?;
        let bbox = polygon_bbox(row.get("box").ok_or(OcrError::NoPositionedText)?)?;
        push_line(document, text, bbox, confidence(row.get("confidence"))?)?;
    }
    Ok(())
}

fn parse_space(value: &Value, document: &mut OcrDocument) -> OcrResult<()> {
    if quota_message(value.get("ErrorMessage")) {
        return Err(OcrError::RateLimited {
            retry_after_seconds: None,
        });
    }
    let exit = value
        .get("OCRExitCode")
        .and_then(code)
        .ok_or(OcrError::InvalidResponse("缺少 OCRExitCode"))?;
    if value.get("IsErroredOnProcessing").and_then(Value::as_bool) != Some(false)
        || !matches!(exit, 1 | 2)
    {
        return Err(OcrError::ProviderRejected { code: Some(exit) });
    }
    let pages = value
        .get("ParsedResults")
        .and_then(Value::as_array)
        .ok_or(OcrError::InvalidResponse("缺少 ParsedResults"))?;
    if pages.is_empty() {
        return Err(OcrError::NoPositionedText);
    }

    let mut raw_words: Vec<(String, [f64; 4])> = Vec::new();
    for page in pages {
        if let Some(exit) = page.get("FileParseExitCode").and_then(code)
            && !matches!(exit, 1 | 2)
        {
            continue;
        }
        if page
            .pointer("/TextOverlay/HasOverlay")
            .and_then(Value::as_bool)
            != Some(true)
        {
            continue;
        }
        let Some(lines) = page.pointer("/TextOverlay/Lines").and_then(Value::as_array) else {
            continue;
        };
        for line in lines {
            let Some(words) = line.get("Words").and_then(Value::as_array) else {
                continue;
            };
            for word in words {
                let Some(text) = word.get("WordText").and_then(Value::as_str) else {
                    continue;
                };
                if text.trim().is_empty() {
                    continue;
                }
                let Ok(left) = number(word.get("Left")) else {
                    continue;
                };
                let Ok(top) = number(word.get("Top")) else {
                    continue;
                };
                let Ok(width) = number(word.get("Width")) else {
                    continue;
                };
                let Ok(height) = number(word.get("Height")) else {
                    continue;
                };
                if width <= 0.0 || height <= 0.0 {
                    continue;
                }
                raw_words.push((text.to_owned(), [left, top, left + width, top + height]));
            }
        }
    }

    if raw_words.is_empty() {
        return Err(OcrError::NoPositionedText);
    }

    // 开启 `scale=true` 时，部分低分辨率图片在 OCR.space 内部会被等比放大并返回放大坐标系；
    // 若最大坐标明显超出原图尺寸，则按统一比例折算回原图像素坐标。
    let doc_w = f64::from(document.width);
    let doc_h = f64::from(document.height);
    let max_right = raw_words
        .iter()
        .map(|(_, b)| b[2])
        .fold(0.0_f64, f64::max);
    let max_bottom = raw_words
        .iter()
        .map(|(_, b)| b[3])
        .fold(0.0_f64, f64::max);
    let scale_down = if max_right > doc_w * 1.08 || max_bottom > doc_h * 1.08 {
        (max_right / doc_w).max(max_bottom / doc_h).max(1.0)
    } else {
        1.0
    };

    for (text, mut bbox) in raw_words {
        if scale_down > 1.0 {
            for coord in &mut bbox {
                *coord /= scale_down;
            }
        }
        push_line(document, &text, bbox, None)?;
    }
    Ok(())
}

fn number(value: Option<&Value>) -> OcrResult<f64> {
    value
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
        .ok_or(OcrError::InvalidResponse("坐标必须为有限数字"))
}

fn confidence(value: Option<&Value>) -> OcrResult<Option<f64>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        value => number(value).and_then(|n| {
            if (0.0..=1.0).contains(&n) {
                Ok(Some(n))
            } else {
                Err(OcrError::InvalidResponse("置信度不在 0..1"))
            }
        }),
    }
}

fn polygon_bbox(value: &Value) -> OcrResult<[f64; 4]> {
    let values = value
        .as_array()
        .ok_or(OcrError::InvalidResponse("坐标不是数组"))?;
    // Legacy services can explicitly supply an xyxy rectangle instead of polygon.
    if values.len() == 4 && values.iter().all(Value::is_number) {
        return Ok([
            number(values.first())?,
            number(values.get(1))?,
            number(values.get(2))?,
            number(values.get(3))?,
        ]);
    }
    if !(4..=16).contains(&values.len()) {
        return Err(OcrError::InvalidResponse("多边形顶点数量无效"));
    }
    let mut bbox = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for point in values {
        let point = point
            .as_array()
            .filter(|p| p.len() == 2)
            .ok_or(OcrError::InvalidResponse("多边形顶点无效"))?;
        let x = number(point.first())?;
        let y = number(point.get(1))?;
        bbox[0] = bbox[0].min(x);
        bbox[1] = bbox[1].min(y);
        bbox[2] = bbox[2].max(x);
        bbox[3] = bbox[3].max(y);
    }
    Ok(bbox)
}

fn push_line(
    document: &mut OcrDocument,
    text: &str,
    bbox: [f64; 4],
    confidence: Option<f64>,
) -> OcrResult<()> {
    if text.trim().is_empty() {
        return Ok(());
    }
    if text.len() > 8192 || document.lines.len() >= 8192 {
        return Err(OcrError::InvalidResponse("文字条目过多或过长"));
    }
    if bbox.iter().any(|n| !n.is_finite()) {
        return Err(OcrError::InvalidResponse("文字框坐标非法"));
    }
    // PaddleOCR 边缘外扩或 OCR.space 放大会偶尔让文字框超出画布几像素，直接裁剪到图内而非整页报废。
    let max_w = f64::from(document.width);
    let max_h = f64::from(document.height);
    let x0 = bbox[0].clamp(0.0, max_w);
    let y0 = bbox[1].clamp(0.0, max_h);
    let x1 = bbox[2].clamp(0.0, max_w);
    let y1 = bbox[3].clamp(0.0, max_h);
    if x1 <= x0 || y1 <= y0 {
        return Ok(());
    }
    document.lines.push(OcrLine {
        text: text.trim().to_owned(),
        bbox: [x0, y0, x1, y1],
        confidence,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_credentials_and_query_keys_are_not_configuration() {
        for endpoint in [
            "https://user:secret@example.com/ocr",
            "https://example.com/ocr?apikey=secret",
            "file:///private/card.png",
        ] {
            let config = OcrConfig {
                endpoint: endpoint.into(),
                ..OcrConfig::default()
            };
            assert!(validate_config(&config).is_err());
        }
    }

    #[test]
    fn job_download_requires_public_https_or_explicit_endpoint_origin() {
        let endpoint = Url::parse("http://127.0.0.1:5000/jobs").unwrap();
        assert!(
            validate_result_url("http://127.0.0.1:5000/result?signature=ok", &endpoint).is_ok()
        );
        assert!(
            validate_result_url("https://objects.example.com/result?signature=ok", &endpoint)
                .is_ok()
        );
        for url in [
            "http://objects.example.com/result",
            "http://127.0.0.1:6000/result",
            "https://localhost/result",
            "https://169.254.169.254/result",
            "https://[::1]/result",
            "https://[::ffff:127.0.0.1]/result",
            "https://user:secret@objects.example.com/result",
            "file:///private/result.jsonl",
        ] {
            assert!(validate_result_url(url, &endpoint).is_err(), "{url}");
        }
    }

    #[test]
    fn ocr_space_requires_its_own_language_codes() {
        let mut config = OcrConfig {
            provider: OcrProvider::OcrSpace,
            endpoint: "https://api.ocr.space/parse/image".into(),
            ..OcrConfig::default()
        };
        assert!(validate_config(&config).is_err()); // Paddle's default `ch`.
        for language in ["chs", "cht", "eng", "jpn", "kor", "auto"] {
            config.language = language.into();
            assert!(validate_config(&config).is_ok());
        }
        config.engine = 1;
        assert!(validate_config(&config).is_err()); // Auto is only engine 2/3.
    }
}
