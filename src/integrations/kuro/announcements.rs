//! Public community announcements. Event IDs and post IDs are deliberately separate
//! from game/user identifiers; Beijing wall-clock publication times become UTC.

use std::collections::HashMap;
use std::io::{self, Write};

use anyhow::{Context, Result, anyhow, ensure};
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{KuroClient, KuroTransport};

const LIST_PATH: &str = "/forum/companyEvent/findEventList";
const DETAIL_PATH: &str = "/forum/getPostDetail";
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const MAX_ID_BYTES: usize = 40;
const MAX_TITLE_BYTES: usize = 4096;
const MAX_TEXT_BYTES: usize = 128 * 1024;
const MAX_URL_BYTES: usize = 8192;
const MAX_CATEGORY_ITEMS: usize = 100;
const MAX_BLOCKS: usize = 1024;
const MAX_COVERS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnouncementSummary {
    pub event_id: String,
    pub post_id: String,
    pub event_type: u8,
    pub title: String,
    pub published_at: Option<DateTime<Utc>>,
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnouncementDetail {
    pub post_id: String,
    pub title: String,
    pub published_at: Option<DateTime<Utc>>,
    pub blocks: Vec<AnnouncementBlock>,
    pub cover_urls: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AnnouncementBlock {
    Text { text: String },
    Image { url: String },
    Link { label: String, url: String },
}

/// Normalize only public announcement/post IDs, never native platform identities.
/// Decimal strings avoid precision loss for IDs larger than a JSON integer.
pub fn normalize_announcement_id(value: &str) -> Result<String> {
    ensure!(
        !value.is_empty()
            && value.len() <= MAX_ID_BYTES
            && value.bytes().all(|byte| byte.is_ascii_digit()),
        "公告编号必须是至多 {MAX_ID_BYTES} 位的非负十进制整数"
    );
    let trimmed = value.trim_start_matches('0');
    Ok(if trimmed.is_empty() { "0" } else { trimmed }.to_owned())
}

impl<T: KuroTransport> KuroClient<T> {
    /// Fetch one complete, bounded snapshot. The upstream default page is used;
    /// this does not claim to enumerate announcement history.
    pub async fn announcement_list(&self) -> Result<Vec<AnnouncementSummary>> {
        let (activities, news, announcements) = tokio::try_join!(
            self.announcement_category(1),
            self.announcement_category(2),
            self.announcement_category(3),
        )?;
        let mut result = Vec::<AnnouncementSummary>::new();
        let mut positions = HashMap::<String, usize>::new();
        for item in activities.into_iter().chain(news).chain(announcements) {
            if let Some(index) = positions.get(&item.event_id) {
                ensure!(result[*index] == item, "公告列表存在相同编号的冲突内容");
            } else {
                positions.insert(item.event_id.clone(), result.len());
                result.push(item);
            }
        }
        Ok(result)
    }

    async fn announcement_category(&self, category: u8) -> Result<Vec<AnnouncementSummary>> {
        let response = self
            .transport
            .post_form(
                LIST_PATH,
                public_headers(),
                vec![
                    ("gameId".into(), "3".into()),
                    ("eventType".into(), category.to_string()),
                    ("pageSize".into(), "10".into()),
                ],
            )
            .await
            .with_context(|| format!("获取第 {category} 类公告失败"))?;
        let data = decode_envelope(response)?;
        let entries = data
            .get("list")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("公告列表响应缺少 list 数组"))?;
        ensure!(entries.len() <= MAX_CATEGORY_ITEMS, "公告列表条数超过限制");
        entries.iter().map(parse_summary).collect()
    }

    pub async fn announcement_detail(&self, post_id: &str) -> Result<AnnouncementDetail> {
        let post_id = normalize_announcement_id(post_id)?;
        let response = self
            .transport
            .post_form(
                DETAIL_PATH,
                public_headers(),
                vec![
                    ("isOnlyPublisher".into(), "1".into()),
                    ("postId".into(), post_id.clone()),
                    ("showOrderType".into(), "2".into()),
                ],
            )
            .await?;
        let data = decode_envelope(response)?;
        let detail = data
            .get("postDetail")
            .and_then(Value::as_object)
            .ok_or_else(|| anyhow!("公告详情响应缺少 postDetail 对象"))?;
        if let Some(returned_id) = detail.get("postId") {
            ensure!(
                parse_id(returned_id)? == post_id,
                "公告详情返回了不同的帖子编号"
            );
        }
        let title = required_text(detail, "postTitle", MAX_TITLE_BYTES)?;
        let published_at = parse_time(detail.get("postTime"), true)?;
        let mut cover_urls = Vec::new();
        for cover in optional_array(detail, "coverImages", MAX_COVERS)? {
            let url = parse_url(if cover.is_string() {
                cover
            } else {
                cover
                    .as_object()
                    .and_then(|object| object.get("url"))
                    .ok_or_else(|| anyhow!("公告封面缺少 URL"))?
            })?;
            if !cover_urls.contains(&url) {
                cover_urls.push(url);
            }
        }
        let mut blocks = optional_array(detail, "postContent", MAX_BLOCKS)?
            .iter()
            .map(parse_block)
            .collect::<Result<Vec<_>>>()?;
        if !blocks
            .iter()
            .any(|block| matches!(block, AnnouncementBlock::Image { .. }))
            && let Some(url) = cover_urls.first()
        {
            ensure!(blocks.len() < MAX_BLOCKS, "公告正文块数量超过限制");
            blocks.insert(0, AnnouncementBlock::Image { url: url.clone() });
        }
        ensure!(!blocks.is_empty(), "公告详情没有正文或封面");
        Ok(AnnouncementDetail {
            post_id,
            title,
            published_at,
            blocks,
            cover_urls,
        })
    }
}

fn public_headers() -> Vec<(String, String)> {
    vec![
        ("source".into(), "h5".into()),
        ("version".into(), "3.7.0".into()),
        ("token".into(), String::new()),
        ("devcode".into(), String::new()),
        ("did".into(), String::new()),
        ("b-at".into(), String::new()),
    ]
}

// The transport currently returns parsed JSON. Bound all subsequent processing,
// including string-encoded data, without making another unbounded serialization.
fn decode_envelope(value: Value) -> Result<Value> {
    struct Budget(usize);
    impl Write for Budget {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > self.0 {
                return Err(io::Error::other("announcement response too large"));
            }
            self.0 -= bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Budget(MAX_RESPONSE_BYTES), &value)
        .map_err(|_| anyhow!("公告响应超过 {MAX_RESPONSE_BYTES} 字节限制"))?;
    let object = value
        .as_object()
        .ok_or_else(|| anyhow!("公告响应不是对象"))?;
    let code = object
        .get("code")
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        })
        .ok_or_else(|| anyhow!("公告响应缺少有效状态码"))?;
    ensure!(
        matches!(code, 0 | 200),
        "库洛公告接口返回失败（状态码 {code}）"
    );
    let data = object
        .get("data")
        .ok_or_else(|| anyhow!("公告响应缺少 data"))?;
    let data = match data {
        Value::String(text) => {
            serde_json::from_str(text).map_err(|_| anyhow!("公告 data 不是有效 JSON"))?
        }
        data => data.clone(),
    };
    ensure!(data.is_object(), "公告 data 不是对象");
    Ok(data)
}

fn parse_summary(value: &Value) -> Result<AnnouncementSummary> {
    let object = value
        .as_object()
        .ok_or_else(|| anyhow!("公告列表项不是对象"))?;
    let event_id = parse_id(
        object
            .get("id")
            .ok_or_else(|| anyhow!("公告缺少事件编号"))?,
    )?;
    let post_id = parse_id(
        object
            .get("postId")
            .ok_or_else(|| anyhow!("公告缺少帖子编号"))?,
    )?;
    let event_type = object
        .get("eventType")
        .ok_or_else(|| anyhow!("公告缺少分类"))?;
    let event_type = parse_id(event_type)?
        .parse::<u8>()
        .map_err(|_| anyhow!("公告分类无效"))?;
    ensure!((1..=3).contains(&event_type), "公告分类无效");
    let title = required_text(object, "postTitle", MAX_TITLE_BYTES)?;
    let published_at = parse_time(object.get("publishTime"), false)?;
    let cover_url = match object.get("coverUrl") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if text.trim().is_empty() => None,
        Some(value) => Some(parse_url(value)?),
    };
    Ok(AnnouncementSummary {
        event_id,
        post_id,
        event_type,
        title,
        published_at,
        cover_url,
    })
}

fn parse_id(value: &Value) -> Result<String> {
    match value {
        Value::String(text) => normalize_announcement_id(text),
        // Floating-point JSON numbers, including 1.0 and 1e3, are rejected.
        Value::Number(number) => number
            .as_u64()
            .ok_or_else(|| anyhow!("公告编号必须是无精度损失的非负整数"))
            .and_then(|number| normalize_announcement_id(&number.to_string())),
        _ => Err(anyhow!("公告编号必须是整数或十进制字符串")),
    }
}

fn required_text(object: &Map<String, Value>, key: &str, limit: usize) -> Result<String> {
    let text = object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("公告字段 {key} 必须是文本"))?;
    ensure!(text.len() <= limit, "公告字段 {key} 长度超过限制");
    Ok(text.to_owned())
}

fn optional_array<'a>(
    object: &'a Map<String, Value>,
    key: &str,
    limit: usize,
) -> Result<&'a [Value]> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(items)) => {
            ensure!(items.len() <= limit, "公告字段 {key} 数量超过限制");
            Ok(items)
        }
        _ => Err(anyhow!("公告字段 {key} 必须是数组")),
    }
}

fn parse_url(value: &Value) -> Result<String> {
    let text = value
        .as_str()
        .ok_or_else(|| anyhow!("公告素材 URL 必须是文本"))?;
    ensure!(
        !text.trim().is_empty() && text.len() <= MAX_URL_BYTES,
        "公告素材 URL 为空或过长"
    );
    ensure!(text == text.trim(), "公告素材 URL 含有首尾空白");
    let parsed = reqwest::Url::parse(text).map_err(|_| anyhow!("公告素材 URL 无效"))?;
    ensure!(
        matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some(),
        "公告素材 URL 必须使用 HTTP(S)"
    );
    Ok(text.to_owned())
}

fn parse_block(value: &Value) -> Result<AnnouncementBlock> {
    let object = value
        .as_object()
        .ok_or_else(|| anyhow!("公告正文块不是对象"))?;
    let kind = object.get("contentType").and_then(|kind| {
        kind.as_u64()
            .or_else(|| kind.as_str().and_then(|text| text.parse().ok()))
    });
    match kind {
        Some(1) => Ok(AnnouncementBlock::Text {
            text: required_text(object, "content", MAX_TEXT_BYTES)?,
        }),
        Some(2) => Ok(AnnouncementBlock::Image {
            url: parse_url(
                object
                    .get("url")
                    .ok_or_else(|| anyhow!("公告图片缺少 URL"))?,
            )?,
        }),
        Some(3) => {
            let link_obj = object.get("contentLink").and_then(Value::as_object);
            let url_val = link_obj
                .and_then(|link| link.get("url"))
                .or_else(|| object.get("url"));
            let label = link_obj
                .and_then(|link| link.get("title"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    object
                        .get("content")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                })
                .unwrap_or("查看详情链接");
            ensure!(label.len() <= MAX_TEXT_BYTES, "公告链接文本长度超过限制");
            match url_val {
                Some(Value::String(raw)) if !raw.trim().is_empty() => Ok(AnnouncementBlock::Link {
                    label: label.to_owned(),
                    url: parse_url(&Value::String(raw.trim().to_owned()))?,
                }),
                _ => Ok(AnnouncementBlock::Text {
                    text: label.to_owned(),
                }),
            }
        }
        Some(4) => {
            if let Some(url) = object.get("url")
                && url.as_str().is_some_and(|s| !s.trim().is_empty())
            {
                return Ok(AnnouncementBlock::Image {
                    url: parse_url(url)?,
                });
            }
            let text = object
                .get("content")
                .or_else(|| object.get("title"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            ensure!(text.len() <= MAX_TEXT_BYTES, "公告正文文本长度超过限制");
            Ok(AnnouncementBlock::Text { text })
        }
        _ => {
            let content = object
                .get("content")
                .or_else(|| object.get("title"))
                .and_then(Value::as_str)
                .unwrap_or("");
            ensure!(content.len() <= MAX_TEXT_BYTES, "公告正文文本长度超过限制");
            let notice = "[未识别的公告内容]";
            let text = if content.is_empty() {
                notice.to_owned()
            } else {
                format!("{notice}\n{content}")
            };
            ensure!(text.len() <= MAX_TEXT_BYTES, "公告正文文本长度超过限制");
            match object.get("url") {
                None | Some(Value::Null) => Ok(AnnouncementBlock::Text { text }),
                Some(Value::String(url)) if url.trim().is_empty() => {
                    Ok(AnnouncementBlock::Text { text })
                }
                Some(url) => Ok(AnnouncementBlock::Link {
                    label: text,
                    url: parse_url(url)?,
                }),
            }
        }
    }
}

fn parse_time(value: Option<&Value>, allow_beijing: bool) -> Result<Option<DateTime<Utc>>> {
    let value = match value {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(text)) if text.trim().is_empty() => return Ok(None),
        Some(value) => value,
    };
    let timestamp = match value {
        Value::Number(number) => number
            .as_u64()
            .ok_or_else(|| anyhow!("公告发布时间必须是非负整数"))?,
        Value::String(text) => {
            ensure!(text.len() <= 128, "公告发布时间过长");
            if text.bytes().all(|byte| byte.is_ascii_digit()) {
                text.parse::<u64>()
                    .map_err(|_| anyhow!("公告发布时间超出范围"))?
            } else {
                if let Ok(parsed) = DateTime::parse_from_rfc3339(text) {
                    return Ok(Some(parsed.with_timezone(&Utc)));
                }
                if allow_beijing {
                    for format in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"] {
                        if let Ok(parsed) = NaiveDateTime::parse_from_str(text, format) {
                            // Kuro's unqualified postTime is Beijing time, independent
                            // of the machine's configured local timezone.
                            return chrono_tz::Asia::Shanghai
                                .from_local_datetime(&parsed)
                                .single()
                                .map(|time| Some(time.with_timezone(&Utc)))
                                .ok_or_else(|| anyhow!("公告北京时间不存在或有歧义"));
                        }
                    }
                }
                return Err(anyhow!("公告发布时间格式无效"));
            }
        }
        _ => return Err(anyhow!("公告发布时间格式无效")),
    };
    let timestamp = i64::try_from(timestamp).map_err(|_| anyhow!("公告发布时间超出范围"))?;
    // Current Unix seconds have 10 digits; 12+ digits unambiguously represent
    // the upstream millisecond format. Reject the ambiguous 11-digit range.
    ensure!(
        !(10_000_000_000..100_000_000_000).contains(&timestamp),
        "公告发布时间单位不明确"
    );
    let parsed = if timestamp >= 100_000_000_000 {
        DateTime::from_timestamp_millis(timestamp)
    } else {
        DateTime::from_timestamp(timestamp, 0)
    };
    parsed
        .map(Some)
        .ok_or_else(|| anyhow!("公告发布时间超出范围"))
}
