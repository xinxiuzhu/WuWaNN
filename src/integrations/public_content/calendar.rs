//! Public wiki calendar, with no player credentials or image downloads.
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::{self, Write},
    sync::Arc,
    time::Duration,
};

use anyhow::{Result, anyhow, ensure};
use chrono::{DateTime, Datelike, NaiveDateTime, TimeZone, Utc};
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use serde_json::Value;
use tokio::task::JoinSet;

use super::PublicContentTransport;

const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_MODULES: usize = 64;
const MAX_ITEMS: usize = 512;
const MAX_ENTRIES: usize = 128;
const MAX_ENTRY_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

pub const ORIGINAL_VERSION: &str = "3.7.0";
pub const ORIGINAL_VERSION_START: &str = "2026-09-30 11:00:00";
pub const ORIGINAL_VERSION_END: &str = "2026-11-12 04:00:00";

#[derive(Clone)]
pub struct CalendarClient {
    transport: Arc<dyn PublicContentTransport>,
    base_url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalendarSnapshot {
    pub content: CalendarContent,
    pub entry_details: BTreeMap<String, CalendarEntryDetail>,
    pub entry_failures: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarContent {
    pub banner: Option<Vec<CalendarBanner>>,
    pub side_modules: Option<Vec<CalendarModule>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarBanner {
    pub title: Option<String>,
    pub describe: Option<String>,
    pub url: Option<String>,
    pub link_url: Option<String>,
    pub link_config: Option<CalendarLink>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarLink {
    pub link_url: Option<String>,
    #[serde(default, deserialize_with = "optional_integer")]
    pub link_type: Option<i64>,
    #[serde(default, deserialize_with = "optional_identifier")]
    pub entry_id: Option<String>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarModule {
    pub title: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub content: Option<CalendarModuleContent>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CalendarModuleContent {
    Activities(Vec<CalendarActivity>),
    Tabs(CalendarTabs),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CalendarTabs {
    pub tabs: Option<Vec<CalendarTab>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarTab {
    pub name: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub imgs: Option<Vec<CalendarImage>>,
    pub count_down: Option<CalendarCountDown>,
    pub repeat_config: Option<CalendarRepeat>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarImage {
    pub title: Option<String>,
    pub img: Option<String>,
    pub link_config: Option<CalendarLink>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarActivity {
    pub title: Option<String>,
    pub description: Option<String>,
    pub content_url: Option<String>,
    pub count_down: Option<CalendarCountDown>,
    pub link_config: Option<CalendarLink>,
    pub repeat_config: Option<CalendarRepeat>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarCountDown {
    pub date_range: Option<Vec<String>>,
    pub repeat_config: Option<CalendarRepeat>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarRepeat {
    pub end_date: Option<String>,
    pub is_never_end: Option<bool>,
    #[serde(default, deserialize_with = "optional_integer")]
    pub repeat_interval: Option<i64>,
    pub data_ranges: Option<Vec<CalendarProgress>>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarProgress {
    #[serde(default, deserialize_with = "optional_integer")]
    pub progress_type: Option<i64>,
    // The original field is dataRange, rather than dateRange.
    pub data_range: Option<Vec<String>>,
    pub title: Option<String>,
    #[serde(flatten)]
    pub additional_fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEntryDetail {
    #[serde(default, deserialize_with = "optional_identifier")]
    pub id: Option<String>,
    pub name: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub link_url: Option<String>,
    /// 词条详情页「基础信息」中的高清原图（例如 256×256 透明底武器特写图）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_image_url: Option<String>,
    /// 武器词条的类型（如 迅刀 / 长刃 / 佩枪 / 臂铠 / 音感仪）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weapon_type: Option<String>,
    /// 活动说明正文里写明的官方开启时间（如 `2026-12-29 04:00`，用于补齐未填 `countDown` 的周期/版本活动）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub announced_start: Option<String>,
}

impl CalendarClient {
    pub fn new(transport: Arc<dyn PublicContentTransport>, base_url: String) -> Self {
        Self {
            transport,
            base_url: base_url.trim_end_matches('/').into(),
        }
    }

    pub async fn calendar(&self) -> Result<CalendarSnapshot> {
        let response = self
            .transport
            .post_form_json(
                &format!("{}/wiki/core/homepage/getPage", self.base_url),
                public_headers(),
                Vec::new(),
            )
            .await?;
        let data = decode_envelope(response)?;
        let content = data
            .get("contentJson")
            .ok_or_else(|| anyhow!("公共日历内容未返回"))?;
        let content = match content {
            Value::String(text) => {
                serde_json::from_str(text).map_err(|_| anyhow!("公共日历内容格式无效"))?
            }
            value => value.clone(),
        };
        bounded_value(&content)?;
        let content: CalendarContent =
            serde_json::from_value(content).map_err(|_| anyhow!("公共日历内容格式无效"))?;
        validate_content(&content)?;
        let entry_ids = entry_ids(&content);
        ensure!(entry_ids.len() <= MAX_ENTRIES, "公共日历词条数量超过限制");
        let mut pending = VecDeque::from_iter(entry_ids.iter().cloned());
        let mut tasks = JoinSet::new();
        for _ in 0..4 {
            if let Some(id) = pending.pop_front() {
                spawn_entry(&mut tasks, self.clone(), id);
            }
        }
        let mut entry_details = BTreeMap::new();
        let mut budget = Budget(MAX_ENTRY_RESPONSE_BYTES);
        let deadline = tokio::time::sleep(Duration::from_secs(20));
        tokio::pin!(deadline);
        // The owner's managed query drops this JoinSet on cancellation. No
        // detached fetch or cross-request entry cache is kept by the client.
        while !tasks.is_empty() {
            tokio::select! {
                biased;
                _ = &mut deadline => {
                    tasks.abort_all();
                    break;
                }
                completed = tasks.join_next() => {
                    if let Some(Ok((id, Ok(detail)))) = completed {
                        serde_json::to_writer(&mut budget, &detail)
                            .map_err(|_| anyhow!("公共日历词条总数据超过限制"))?;
                        entry_details.insert(id, detail);
                    }
                    if let Some(id) = pending.pop_front() {
                        spawn_entry(&mut tasks, self.clone(), id);
                    }
                }
            }
        }
        drop(tasks);
        // Every real ID without an obtained detail remains visible, including
        // individual failures and reads still running/queued at the deadline.
        let entry_failures = entry_ids
            .into_iter()
            .filter(|id| !entry_details.contains_key(id))
            .collect();
        Ok(CalendarSnapshot {
            content,
            entry_details,
            entry_failures,
        })
    }

    async fn entry(&self, id: &str) -> Result<CalendarEntryDetail> {
        let response = self
            .transport
            .post_form_json(
                &format!("{}/wiki/core/catalogue/item/getEntryDetail", self.base_url),
                public_headers(),
                vec![("id".into(), id.into())],
            )
            .await?;
        let data = decode_envelope(response)?;
        let (detail_image_url, weapon_type) = extract_weapon_detail_from_entry(&data);
        let announced_start = extract_announced_start_from_entry(&data);
        let mut detail: CalendarEntryDetail =
            serde_json::from_value(data).map_err(|_| anyhow!("公共日历词条格式无效"))?;
        if detail.detail_image_url.is_none() {
            detail.detail_image_url = detail_image_url;
        }
        if detail.weapon_type.is_none() {
            detail.weapon_type = weapon_type;
        }
        if detail.announced_start.is_none() {
            detail.announced_start = announced_start;
        }
        Ok(detail)
    }
}

/// 从活动说明词条 `data.content.modules` 中提取形如 `2026年12月29日04:00` 的官方开启时间。
fn extract_announced_start_from_entry(data: &Value) -> Option<String> {
    let modules = data
        .get("content")
        .and_then(|c| c.get("modules"))
        .and_then(Value::as_array)?;
    for module in modules {
        let Some(comps) = module.get("components").and_then(Value::as_array) else {
            continue;
        };
        for comp in comps {
            let Some(text) = comp.get("content").and_then(Value::as_str) else {
                continue;
            };
            if let Some(dt) = parse_cn_datetime_from_text(text) {
                return Some(dt);
            }
        }
    }
    None
}

fn parse_cn_datetime_from_text(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 4 < bytes.len() {
        if bytes[i..i + 4].iter().all(u8::is_ascii_digit)
            && text[i + 4..].starts_with('年')
            && let Ok(year) = text[i..i + 4].parse::<u32>()
            && (2020..=2100).contains(&year)
        {
            let rest = &text[i + 4 + '年'.len_utf8()..];
            if let Some((month, rest)) = take_digits_then(rest, '月')
                && let Some((day, rest)) = take_digits_then(rest, '日')
                && (1..=12).contains(&month)
                && (1..=31).contains(&day)
            {
                let rest = rest.trim_start();
                if let Some((hour, rest)) = take_digits_then(rest, ':')
                    && let Some(min) = take_leading_digits(rest)
                    && hour <= 23
                    && min <= 59
                {
                    return Some(format!("{year:04}-{month:02}-{day:02} {hour:02}:{min:02}"));
                }
            }
        }
        i += 1;
    }
    None
}

fn take_digits_then(s: &str, sep: char) -> Option<(u32, &str)> {
    let digits_len = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len == 0 || digits_len > 2 {
        return None;
    }
    let val = s[..digits_len].parse::<u32>().ok()?;
    let after = &s[digits_len..];
    after.strip_prefix(sep).map(|rest| (val, rest))
}

fn take_leading_digits(s: &str) -> Option<u32> {
    let digits_len = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len == 0 || digits_len > 2 {
        return None;
    }
    s[..digits_len].parse::<u32>().ok()
}

/// 从词条详情 `data.content.modules` 的「武器信息 / 基础信息」提取 256×256 透明武器原图与武器类型。
fn extract_weapon_detail_from_entry(data: &Value) -> (Option<String>, Option<String>) {
    let Some(modules) = data
        .get("content")
        .and_then(|c| c.get("modules"))
        .and_then(Value::as_array)
    else {
        return (None, None);
    };
    let basic_html = modules
        .iter()
        .find(|m| m.get("title").and_then(Value::as_str) == Some("武器信息"))
        .and_then(|m| m.get("components"))
        .and_then(Value::as_array)
        .and_then(|comps| {
            comps
                .iter()
                .find(|c| c.get("title").and_then(Value::as_str) == Some("基础信息"))
                .or_else(|| comps.first())
        })
        .and_then(|c| c.get("content"))
        .and_then(Value::as_str);

    let Some(html) = basic_html else {
        return (None, None);
    };

    let image_url = extract_first_https_img_src(html);
    let weapon_type = extract_weapon_type(html);
    (image_url, weapon_type)
}

fn extract_first_https_img_src(html: &str) -> Option<String> {
    let mut rest = html;
    while let Some(pos) = rest.find("src=\"https://") {
        let after = &rest[pos + 5..];
        if let Some(end) = after.find('"') {
            let url = &after[..end];
            let lower = url.to_ascii_lowercase();
            let path = lower.split('?').next().unwrap_or(&lower);
            if path.ends_with(".png")
                || path.ends_with(".webp")
                || path.ends_with(".jpg")
                || path.ends_with(".jpeg")
            {
                return Some(url.to_owned());
            }
            rest = &after[end..];
        } else {
            break;
        }
    }
    None
}

fn extract_weapon_type(html: &str) -> Option<String> {
    let idx = html.find("武器类型")?;
    let tail = &html[idx..];
    let window_end = tail
        .char_indices()
        .nth(160)
        .map(|(i, _)| i)
        .unwrap_or(tail.len());
    let snippet = &tail[..window_end];
    ["迅刀", "长刃", "佩枪", "臂铠", "音感仪"]
        .into_iter()
        .find(|kind| snippet.contains(kind))
        .map(str::to_owned)
}

fn spawn_entry(
    tasks: &mut JoinSet<(String, Result<CalendarEntryDetail>)>,
    client: CalendarClient,
    id: String,
) {
    tasks.spawn(async move {
        let result = client.entry(&id).await;
        (id, result)
    });
}

fn public_headers() -> Vec<(String, String)> {
    vec![
        ("source".into(), "h5".into()),
        ("wiki_type".into(), "9".into()),
        ("devCode".into(), uuid::Uuid::new_v4().simple().to_string()),
        ("Content-Type".into(), "application/x-www-form-urlencoded; charset=utf-8".into()),
        ("User-Agent".into(), "Mozilla/5.0 (iPhone; CPU iPhone OS 18_6 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) KuroGameBox/3.7.0".into()),
    ]
}

fn entry_ids(content: &CalendarContent) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    let mut add = |link: Option<&CalendarLink>| {
        if let Some(link) = link
            && link.link_type == Some(1)
            && let Some(id) = &link.entry_id
            && !id.is_empty()
        {
            ids.insert(id.clone());
        }
    };
    if let Some(banners) = &content.banner {
        for banner in banners {
            add(banner.link_config.as_ref());
        }
    }
    if let Some(modules) = &content.side_modules {
        for module in modules {
            match &module.content {
                Some(CalendarModuleContent::Activities(items)) => {
                    for item in items {
                        add(item.link_config.as_ref());
                    }
                }
                Some(CalendarModuleContent::Tabs(group)) => {
                    if let Some(tabs) = &group.tabs {
                        for tab in tabs {
                            if let Some(images) = &tab.imgs {
                                for image in images {
                                    add(image.link_config.as_ref());
                                }
                            }
                        }
                    }
                }
                None => {}
            }
        }
    }
    ids
}

pub fn beijing_time(value: &str) -> Result<DateTime<Utc>> {
    ensure!(value.len() <= 32, "公共日历日期过长");
    let local = NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M")
        .or_else(|_| NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S"))
        .map_err(|_| anyhow!("公共日历日期格式无效"))?;
    ensure!(
        (2000..=2100).contains(&local.year()),
        "公共日历年份超过支持范围"
    );
    chrono_tz::Asia::Shanghai
        .from_local_datetime(&local)
        .single()
        .map(|value| value.with_timezone(&Utc))
        .ok_or_else(|| anyhow!("公共日历北京时间无效"))
}

pub fn date_range(range: Option<&[String]>) -> Result<Option<(DateTime<Utc>, DateTime<Utc>)>> {
    let Some(range) = range else {
        return Ok(None);
    };
    if range.is_empty() {
        return Ok(None);
    }
    ensure!(range.len() == 2, "公共日历日期范围须包含开始与结束时间");
    let start = beijing_time(&range[0])?;
    let end = beijing_time(&range[1])?;
    ensure!(
        end > start && end.signed_duration_since(start).num_days() <= 3660,
        "公共日历日期范围无效或超过十年限制"
    );
    Ok(Some((start, end)))
}

fn validate_content(content: &CalendarContent) -> Result<()> {
    let mut count = 0usize;
    if let Some(banners) = &content.banner {
        ensure!(banners.len() <= MAX_ITEMS, "公共日历横幅数量超过限制");
        count += banners.len();
    }
    if let Some(modules) = &content.side_modules {
        ensure!(modules.len() <= MAX_MODULES, "公共日历栏目数量超过限制");
        for module in modules {
            match &module.content {
                Some(CalendarModuleContent::Activities(items)) => {
                    ensure!(items.len() <= MAX_ITEMS, "公共日历活动数量超过限制");
                    count += items.len();
                    for item in items {
                        validate_count_down(item.count_down.as_ref())?;
                        validate_repeat(item.repeat_config.as_ref())?;
                    }
                }
                Some(CalendarModuleContent::Tabs(group)) => {
                    if let Some(tabs) = &group.tabs {
                        ensure!(tabs.len() <= MAX_ITEMS, "公共日历卡池分组数量超过限制");
                        count += tabs.len();
                        for tab in tabs {
                            validate_count_down(tab.count_down.as_ref())?;
                            validate_repeat(tab.repeat_config.as_ref())?;
                            if let Some(images) = &tab.imgs {
                                ensure!(images.len() <= MAX_ITEMS, "公共日历条目数量超过限制");
                                count += images.len();
                            }
                        }
                    }
                }
                None => {}
            }
        }
    }
    ensure!(count <= 2048, "公共日历总条目数量超过限制");
    Ok(())
}

fn validate_count_down(value: Option<&CalendarCountDown>) -> Result<()> {
    if let Some(value) = value {
        date_range(value.date_range.as_deref())?;
        validate_repeat(value.repeat_config.as_ref())?;
    }
    Ok(())
}

fn validate_repeat(value: Option<&CalendarRepeat>) -> Result<()> {
    if let Some(value) = value {
        // endDate has no declared wall-clock format in the source model. Keep
        // its bounded text as returned; only actual two-endpoint ranges drive
        // status calculations, rather than inventing a time for a date-only end.
        if let Some(ranges) = &value.data_ranges {
            ensure!(ranges.len() <= MAX_ITEMS, "公共日历重复窗口数量超过限制");
            for range in ranges {
                date_range(range.data_range.as_deref())?;
            }
        }
    }
    Ok(())
}

fn decode_envelope(value: Value) -> Result<Value> {
    bounded_value(&value)?;
    let object = value
        .as_object()
        .ok_or_else(|| anyhow!("公共日历响应格式无效"))?;
    let code = object
        .get("code")
        .and_then(|code| match code {
            Value::Number(code) => code.as_i64(),
            Value::String(code) => code.parse().ok(),
            _ => None,
        })
        .ok_or_else(|| anyhow!("公共日历状态码未返回"))?;
    ensure!(matches!(code, 0 | 200), "公共日历接口返回失败");
    let data = object
        .get("data")
        .ok_or_else(|| anyhow!("公共日历数据未返回"))?;
    let data = match data {
        Value::String(text) => {
            serde_json::from_str(text).map_err(|_| anyhow!("公共日历数据格式无效"))?
        }
        value => value.clone(),
    };
    ensure!(data.is_object(), "公共日历数据格式无效");
    bounded_value(&data)?;
    Ok(data)
}

struct Budget(usize);
impl Write for Budget {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.0 {
            return Err(io::Error::other("calendar budget"));
        }
        self.0 -= bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn bounded_value(value: &Value) -> Result<()> {
    serde_json::to_writer(Budget(MAX_RESPONSE_BYTES), value)
        .map_err(|_| anyhow!("公共日历数据超过字节限制"))?;
    fn visit(value: &Value, depth: usize, key: Option<&str>) -> Result<()> {
        ensure!(depth <= 16, "公共日历字段嵌套超过限制");
        match value {
            Value::Object(object) => {
                ensure!(object.len() <= 128, "公共日历字段数量超过限制");
                for (key, value) in object {
                    ensure!(
                        key.len() <= 256 && !key.chars().any(char::is_control),
                        "公共日历字段名称无效"
                    );
                    visit(value, depth + 1, Some(key))?;
                }
            }
            Value::Array(items) => {
                ensure!(items.len() <= 2048, "公共日历列表条数超过限制");
                for value in items {
                    visit(value, depth + 1, key)?;
                }
            }
            Value::String(text) => {
                let limit = match key {
                    Some("data" | "contentJson") => MAX_RESPONSE_BYTES,
                    Some(key) if key.to_ascii_lowercase().contains("url") || key == "img" => 8192,
                    Some("description" | "describe" | "content") => 256 * 1024,
                    _ => 4096,
                };
                ensure!(
                    text.len() <= limit
                        && !text
                            .chars()
                            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t')),
                    "公共日历文本无效或超过限制"
                );
            }
            _ => {}
        }
        Ok(())
    }
    visit(value, 0, None)
}

fn optional_integer<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<i64>, D::Error> {
    let value = Option::<Value>::deserialize(deserializer)?;
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(value)) => value
            .as_i64()
            .map(Some)
            .ok_or_else(|| D::Error::custom("invalid integer")),
        Some(Value::String(value)) if value.len() <= 32 => value
            .parse::<i64>()
            .map(Some)
            .map_err(|_| D::Error::custom("invalid integer")),
        _ => Err(D::Error::custom("invalid integer")),
    }
}

fn optional_identifier<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<String>, D::Error> {
    let value = Option::<Value>::deserialize(deserializer)?;
    let text = match value {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(value)) => value,
        Some(Value::Number(value)) if value.as_u64().is_some() => value.to_string(),
        _ => return Err(D::Error::custom("invalid identifier")),
    };
    if text.len() <= 128 && !text.chars().any(char::is_control) {
        Ok(Some(text))
    } else {
        Err(D::Error::custom("invalid identifier"))
    }
}
