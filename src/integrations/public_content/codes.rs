//! 公开兑换码静态 CDN 查询（4399 静态 JS 数据文件，无 API 签名与分钟级限流风险）。
use std::sync::Arc;

use anyhow::{Result, anyhow, ensure};
use chrono::{DateTime, Datelike, TimeZone, Timelike, Utc};
use chrono_tz::Asia::Shanghai;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::PublicContentTransport;

const STATIC_CDN_URL: &str =
    "https://newsimg.5054399.com/comm/mlcxqcommon/static/wap/js/data_102.js";
const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_CODES: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedemptionCode {
    pub code: String,
    pub reward: Option<String>,
    pub description: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub expiration_text: Option<String>,
}

#[derive(Clone)]
pub struct CodesClient {
    transport: Arc<dyn PublicContentTransport>,
}

impl CodesClient {
    pub fn new(transport: Arc<dyn PublicContentTransport>) -> Self {
        Self { transport }
    }

    pub async fn codes(&self, now: DateTime<Utc>) -> Result<Vec<RedemptionCode>> {
        let bj = now.with_timezone(&Shanghai);
        let time_tag = format!(
            "{}{}{}{}{}",
            bj.year().saturating_sub(1900),
            bj.month0(),
            bj.day(),
            bj.hour(),
            bj.minute()
        );
        let url = format!(
            "{STATIC_CDN_URL}?{time_tag}&callback=?&_={}",
            now.timestamp_millis()
        );
        let raw_text = self
            .transport
            .get_text(
                &url,
                vec![
                    (
                        "User-Agent".into(),
                        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/125.0 Safari/537.36".into(),
                    ),
                    ("Referer".into(), "https://www.4399.com/".into()),
                    ("Accept".into(), "*/*".into()),
                ],
            )
            .await
            .map_err(|_| anyhow!("获取公开兑换码失败，请稍后重试"))?;
        ensure!(
            raw_text.len() <= MAX_RESPONSE_BYTES,
            "兑换码响应超过内容限制"
        );
        parse_static_codes_js(&raw_text, now)
    }
}

/// 解析 4399 静态 CDN JS（形如 `var xxx = [...];`）并自动剔除已失效或已过期条目。
pub(crate) fn parse_static_codes_js(raw: &str, now: DateTime<Utc>) -> Result<Vec<RedemptionCode>> {
    let json_part = raw
        .split_once('=')
        .map(|(_, rhs)| rhs)
        .unwrap_or(raw)
        .trim()
        .trim_end_matches(';')
        .trim();
    let rows: Vec<Value> =
        serde_json::from_str(json_part).map_err(|_| anyhow!("兑换码静态数据格式无效"))?;

    let mut result = Vec::new();
    for row in rows.into_iter().take(MAX_CODES) {
        let Some(obj) = row.as_object() else {
            continue;
        };
        // 标记为已失效的兑换码直接跳过
        if obj
            .get("is_fail")
            .and_then(Value::as_str)
            .is_some_and(|v| v.trim() == "1")
        {
            continue;
        }
        let code = obj
            .get("order")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        if code.is_empty() || code.eq_ignore_ascii_case("MINGCHAO") {
            continue;
        }

        let expires_at = obj
            .get("expire_time")
            .and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
            })
            .filter(|&ts| ts > 0)
            .and_then(|ts| Utc.timestamp_opt(ts, 0).single());
        if expires_at.is_some_and(|exp| now > exp) {
            continue;
        }

        let reward = clean_opt(obj.get("reward").and_then(Value::as_str));
        let expiration_text = clean_opt(obj.get("label").and_then(Value::as_str));
        let description = clean_opt(obj.get("type").and_then(Value::as_str));

        result.push(RedemptionCode {
            code: code.to_owned(),
            reward,
            description,
            expires_at,
            expiration_text,
        });
    }
    Ok(result)
}

fn clean_opt(value: Option<&str>) -> Option<String> {
    let trimmed = value?.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_static_cdn_js_and_filters_expired_or_failed() {
        let raw = r#"var code_data = [
            {"order":"ABBYANDAPPLE","reward":"头像","label":"有效期截止至2027年2月2日4点","is_fail":"0","expire_time":"1801512000"},
            {"order":"MINGCHAO666","reward":"星声*50","label":"","is_fail":"0","expire_time":"0"},
            {"order":"OLD_FAILED","reward":"星声*100","label":"已过期","is_fail":"1","expire_time":"1797177599"},
            {"order":"MINGCHAO","reward":"无效","label":"","is_fail":"0","expire_time":"0"}
        ];"#;
        let now = Utc.timestamp_opt(1_798_435_200, 0).single().unwrap();
        let parsed = parse_static_codes_js(raw, now).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].code, "ABBYANDAPPLE");
        assert_eq!(parsed[1].code, "MINGCHAO666");
    }
}
