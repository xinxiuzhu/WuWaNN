//! 识图 OCR 配置（声骸评分与配装卡识图共用，服务商 Token 通过密码字段安全保存）。
use super::ocr::{OcrAuthScheme, OcrConfig, OcrProvider};
use anyhow::Result;
use nuono_plugin::PluginConfigField;
use serde_json::Value;

const DEFAULT_OCR_SPACE_ENGINE: u8 = 2;
const DEFAULT_OCR_TOTAL_TIMEOUT_SECS: u64 = 180;
const DEFAULT_OCR_REQUEST_TIMEOUT_SECS: u64 = 60;
const DEFAULT_PADDLE_FALLBACK_WAIT_SECS: u64 = 10;
const DEFAULT_PADDLE_COOLDOWN_SECS: u64 = 60;

/// PaddleOCR 繁忙/失败时自动切换 OCR.space 的备用策略。
#[derive(Debug, Clone)]
pub struct OcrFallbackPolicy {
    pub space_config: OcrConfig,
    pub paddle_wait_secs: u64,
    pub queue_abort_secs: u64,
    pub cooldown_secs: u64,
}

pub fn fields() -> Vec<PluginConfigField> {
    let select = |key, label, description, default, options: &[(&str, &str)]| {
        PluginConfigField::select(
            key,
            label,
            description,
            default,
            options.iter().map(Into::into).collect(),
        )
    };
    vec![
        select(
            "ocr_provider",
            "OCR 服务协议",
            "选择声骸评分与配装卡识别所用的主 OCR 接口协议",
            "paddle_jobs",
            &[
                ("PaddleOCR 异步云接口（Jobs）", "paddle_jobs"),
                ("PaddleOCR 同步接口", "paddle_sync"),
                ("PaddleOCR 旧版接口", "paddle_legacy"),
                ("OCR.space 公开接口", "ocr_space"),
            ],
        )
        .with_hint("填写下方对应的 Token / API Key 即可使用")
        .with_section("识图 OCR")
        .with_order(10),
        select(
            "ocr_language",
            "识别语言",
            "截图内文字的识别语言，与聊天回复语言独立；默认自动识别，支持简体与繁体中文",
            "auto",
            &[
                ("自动识别", "auto"),
                ("简体中文", "zh-CN"),
                ("繁体中文", "zh-Hant"),
                ("英文", "en"),
                ("日文", "ja"),
                ("韩文", "ko"),
            ],
        )
        .with_hint("图片文字语言，支持简繁体及日英韩截图")
        .with_section("识图 OCR")
        .with_order(20),
        PluginConfigField::text(
            "ocr_model",
            "Paddle Jobs 模型",
            "PaddleOCR 异步云接口的模型名，例如 PP-OCRv6",
            "PP-OCRv6",
        )
        .with_visible_when("ocr_provider", "paddle_jobs")
        .with_hint("仅 PaddleOCR 异步云接口生效")
        .with_section("识图 OCR")
        .with_order(30),
        PluginConfigField::password(
            "paddle_ocr_token",
            "PaddleOCR Token",
            "Paddle 同步或异步（Jobs）云接口的访问 Token；留空保存不覆盖已保存的值",
        )
        .with_placeholder("填写 PaddleOCR 云服务 Token")
        .with_hint("使用 PaddleOCR 协议时必填")
        .with_section("识图 OCR")
        .with_order(35),
        PluginConfigField::password(
            "ocr_space_api_key",
            "OCR.space API Key",
            "OCR.space 免费或付费 API Key，用于主选 OCR.space 或作为 PaddleOCR 备用降级；留空保存不覆盖已保存的值",
        )
        .with_placeholder("填写 OCR.space API Key")
        .with_hint("主选 OCR.space 或开启备用降级时必填")
        .with_section("识图 OCR")
        .with_order(38),
        PluginConfigField::boolean(
            "ocr_space_fallback",
            "启用 OCR.space 备用降级",
            "主服务为 PaddleOCR 且上方已填写 OCR.space API Key 时，排队卡顿、超时或异常自动切换至 OCR.space",
            true,
        )
        .with_hint("声骸截图评分生效；需在上方填写 OCR.space API Key")
        .with_section("识图 OCR")
        .with_order(40),
        PluginConfigField::text(
            "ocr_endpoint",
            "自定义 OCR 接口地址",
            "Paddle Jobs 和 OCR.space 留空即使用官方默认地址；同步或旧版接口请填写完整 URL",
            "",
        )
        .with_placeholder("留空使用官方默认地址")
        .full_width()
        .with_hint("Paddle Jobs 与 OCR.space 可留空；同步/旧版须填写")
        .with_section("识图 OCR")
        .with_order(50),
    ]
}

/// 从插件配置快照中读取对应 OCR 服务商的访问令牌。
pub fn token_for(value: &Value, provider: OcrProvider) -> Option<String> {
    value
        .get(secret_key(provider))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

pub fn settings(value: &Value, language: Option<&str>) -> Result<OcrConfig> {
    let string = |key: &str, default: &str| -> Result<String> {
        match value.get(key) {
            None => Ok(default.into()),
            Some(Value::String(value)) => Ok(value.trim().into()),
            _ => anyhow::bail!("{key} 必须为文本"),
        }
    };
    let provider: OcrProvider =
        serde_json::from_value(Value::String(string("ocr_provider", "paddle_jobs")?))?;
    let mut endpoint = string("ocr_endpoint", "")?;
    if endpoint.is_empty() {
        endpoint = match provider {
            OcrProvider::PaddleJobs => "https://paddleocr.aistudio-app.com/api/v2/ocr/jobs",
            OcrProvider::OcrSpace => "https://api.ocr.space/parse/image",
            _ => anyhow::bail!("请先在 WuWaNN 配置中填写 OCR 接口地址"),
        }
        .into();
    }
    let auth_scheme = if provider == OcrProvider::PaddleJobs {
        OcrAuthScheme::Bearer
    } else {
        OcrAuthScheme::Token
    };
    let selected = language
        .map(str::to_owned)
        .unwrap_or(string("ocr_language", "auto")?);
    let language = match (provider, selected.as_str()) {
        (OcrProvider::OcrSpace, "auto") => "auto",
        (OcrProvider::OcrSpace, "zh-CN") => "chs",
        (OcrProvider::OcrSpace, "zh-Hant") => "cht",
        (OcrProvider::OcrSpace, "en") => "eng",
        (OcrProvider::OcrSpace, "ja") => "jpn",
        (OcrProvider::OcrSpace, "ko") => "kor",
        (_, "auto") => "auto",
        (_, "zh-CN") => "ch",
        (_, "zh-Hant") => "chinese_cht",
        (_, "en") => "en",
        (_, "ja") => "japan",
        (_, "ko") => "korean",
        _ => anyhow::bail!("识别语言须为 auto / zh-CN / zh-Hant / en / ja / ko"),
    }
    .into();
    Ok(OcrConfig {
        provider,
        endpoint,
        auth_scheme,
        language,
        model: string("ocr_model", "PP-OCRv6")?,
        engine: DEFAULT_OCR_SPACE_ENGINE,
        total_timeout_secs: DEFAULT_OCR_TOTAL_TIMEOUT_SECS,
        request_timeout_secs: DEFAULT_OCR_REQUEST_TIMEOUT_SECS,
        max_input_bytes: if provider == OcrProvider::OcrSpace {
            1_000_000
        } else {
            8 * 1024 * 1024
        },
        ..OcrConfig::default()
    })
}

pub fn secret_key(provider: OcrProvider) -> &'static str {
    if provider == OcrProvider::OcrSpace {
        "ocr_space_api_key"
    } else {
        "paddle_ocr_token"
    }
}

/// 读取 OCR.space 自动降级策略（当主服务已是 OCR.space 或开关关闭时返回 `None`）。
pub fn fallback_policy(value: &Value, primary: OcrProvider) -> Option<OcrFallbackPolicy> {
    if primary == OcrProvider::OcrSpace {
        return None;
    }
    let enabled = value
        .get("ocr_space_fallback")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if !enabled {
        return None;
    }
    let space_config = OcrConfig {
        provider: OcrProvider::OcrSpace,
        endpoint: "https://api.ocr.space/parse/image".into(),
        auth_scheme: OcrAuthScheme::None,
        language: "chs".into(),
        engine: DEFAULT_OCR_SPACE_ENGINE,
        request_timeout_secs: 30,
        total_timeout_secs: 30,
        max_input_bytes: 950_000,
        ..OcrConfig::default()
    };
    Some(OcrFallbackPolicy {
        space_config,
        paddle_wait_secs: DEFAULT_PADDLE_FALLBACK_WAIT_SECS,
        queue_abort_secs: 3,
        cooldown_secs: DEFAULT_PADDLE_COOLDOWN_SECS,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_settings_keep_credentials_separate_and_map_language_codes() {
        let paddle = settings(&serde_json::json!({}), Some("zh-Hant")).unwrap();
        assert_eq!(paddle.language, "chinese_cht");
        assert_eq!(paddle.auth_scheme, OcrAuthScheme::Bearer);
        let space = settings(&serde_json::json!({"ocr_provider":"ocr_space"}), Some("ja")).unwrap();
        assert_eq!(space.language, "jpn");
        assert_eq!(space.max_input_bytes, 1_000_000);
        assert!(settings(&serde_json::json!({"ocr_provider":"paddle_sync"}), None).is_err());
        assert!(
            fields()
                .iter()
                .all(|field| !field.key.contains("token") && !field.key.contains("api_key"))
        );
    }
}
