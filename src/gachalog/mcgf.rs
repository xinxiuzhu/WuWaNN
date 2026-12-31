//! 微信小程序「鸣潮工坊」抽卡记录拉取与五星锚点安全合并。
//!
//! 鸣潮工坊接口仅保存五星记录及每金的 `draw_total`（未记录最后一金之后的当前垫抽和三四星明细），
//! 因此本模块在合并时对单池做严格的重叠校验与五星锚点对齐：
//! - 本地已有记录的卡池：仅向前补全更早的五星周期及缺失垫抽占位，绝不覆盖已有真实记录；
//! - 本地为空的卡池：按工坊五星周期重建历史记录，并提示用户后续用抽卡链接补齐当前垫抽；
//! - 单池校验失败时仅跳过该池并原样保留本地记录。

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::OnceLock,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use chrono::{Duration as ChronoDuration, NaiveDateTime, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

use super::model::{
    ImportDocument, ImportFormat, MAX_PULLS, NormalizedPull, pool_name, validate_uid,
};
use crate::database::{GachaRecord, GachaSnapshot};

const MCGF_API_URL: &str = "https://api3.sanyueqi.cn/api/v2/game_user/get_sr_draw_v3";
const MCGF_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_MCGF_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const MAX_DRAW_TOTAL: u32 = 80;

const FILLER_RESOURCE_ID: i64 = 21_040_023;
const FILLER_NAME: &str = "源能臂铠·测肆";
const FILLER_RESOURCE_TYPE: &str = "武器";
const MCGF_SOURCE: &str = "鸣潮工坊";

const UNION_ID_ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_";

/// 工坊接口解析出的单条五星记录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McgfFiveStar {
    pub pool_id: u8,
    pub resource_id: i64,
    pub resource_type: String,
    pub name: String,
    pub time: String,
    pub draw_total: u32,
    pub source_idx: usize,
}

/// 工坊接口解析结果。
#[derive(Clone, Debug)]
pub struct McgfParsed {
    pub uid: Option<String>,
    pub five_stars: Vec<McgfFiveStar>,
    pub skipped_pools: BTreeMap<String, String>,
}

/// 工坊数据与本地快照对齐后的待导入结果。
#[derive(Clone, Debug)]
pub struct McgfMergeOutput {
    pub document: ImportDocument,
    pub added_pulls: usize,
    pub source_five_stars: usize,
    pub skipped_pools: Vec<String>,
    pub rebuilt_without_local: bool,
}

/// 生成 28 位由字母、数字和下划线组成的随机 `union_id`。
fn generate_union_id() -> String {
    let mut bytes = [0u8; 32];
    bytes[..16].copy_from_slice(Uuid::new_v4().as_bytes());
    bytes[16..].copy_from_slice(Uuid::new_v4().as_bytes());
    bytes
        .iter()
        .take(28)
        .map(|&b| UNION_ID_ALPHABET[usize::from(b) % UNION_ID_ALPHABET.len()] as char)
        .collect()
}

/// 生成 32 位小写十六进制随机 `sign`。
fn generate_sign() -> String {
    Uuid::new_v4().simple().to_string()
}

/// 复用鸣潮工坊专用 HTTP 客户端，避免每次请求重建 TLS 栈与连接池。
fn mcgf_http_client() -> Result<&'static reqwest::Client> {
    static CLIENT: OnceLock<std::result::Result<reqwest::Client, String>> = OnceLock::new();
    match CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            .timeout(MCGF_TIMEOUT)
            .build()
            .map_err(|err| err.to_string())
    }) {
        Ok(client) => Ok(client),
        Err(err) => bail!("初始化鸣潮工坊请求客户端失败：{err}"),
    }
}

/// 从鸣潮工坊小程序接口拉取指定 UID 的抽卡分析 JSON。
///
/// 返回 `Ok(None)` 表示工坊接口正常响应但尚无该 UID 的上传记录。
pub async fn fetch_mcgf_json(uid: &str) -> Result<Option<Value>> {
    validate_uid(uid)?;
    let client = mcgf_http_client()?;

    let time_ms = Utc::now().timestamp_millis().to_string();
    let union_id = generate_union_id();
    let sign = generate_sign();

    let mut response = client
        .get(MCGF_API_URL)
        .query(&[("uid", uid), ("union_id", union_id.as_str())])
        .header("Connection", "keep-alive")
        .header("time", time_ms)
        .header("sign", sign)
        .header(
            "User-Agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/132.0.0.0 Safari/537.36 MicroMessenger/7.0.20.1781(0x6700143B) NetType/WIFI MiniProgramEnv/Windows WindowsWechat/WMPF WindowsWechat(0x63090a13) UnifiedPCWindowsWechat(0xf2541411) XWEB/16965",
        )
        .header("xweb_xhr", "1")
        .header("Content-Type", "application/json")
        .header("version", "100")
        .header("platform", "weixin")
        .header("Accept", "*/*")
        .header("Sec-Fetch-Site", "cross-site")
        .header("Sec-Fetch-Mode", "cors")
        .header("Sec-Fetch-Dest", "empty")
        .header(
            "Referer",
            "https://servicewechat.com/wx715e22143bcda767/36/page-frame.html",
        )
        .header("Accept-Language", "zh-CN,zh;q=0.9")
        .header(
            "WWUIDMSG",
            "We welcome data sharing. We can also provide method to import wwuid gacha data into your mini program.",
        )
        .send()
        .await
        .context("请求鸣潮工坊接口失败")?;

    ensure!(
        response.status().is_success(),
        "鸣潮工坊接口返回异常状态码 {}",
        response.status().as_u16()
    );

    if let Some(len) = response.content_length() {
        ensure!(
            len as usize <= MAX_MCGF_RESPONSE_BYTES,
            "鸣潮工坊响应体积超出限制"
        );
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.context("读取鸣潮工坊响应体失败")? {
        ensure!(
            chunk.len() <= MAX_MCGF_RESPONSE_BYTES.saturating_sub(body.len()),
            "鸣潮工坊响应体积超出限制"
        );
        body.extend_from_slice(&chunk);
    }

    let payload: Value = serde_json::from_slice(&body).context("鸣潮工坊响应不是合法 JSON")?;
    let code = payload.get("code").and_then(Value::as_i64);
    let data = payload.get("data");
    if code == Some(0) && data.is_none_or(Value::is_null) {
        return Ok(None);
    }

    let Some(info) = data.and_then(Value::as_object) else {
        bail!("鸣潮工坊返回数据结构异常");
    };
    let returned_uid = info
        .get("uid")
        .and_then(|v| {
            v.as_str()
                .map(str::to_owned)
                .or_else(|| v.as_i64().map(|n| n.to_string()))
        })
        .unwrap_or_default();
    if returned_uid.is_empty() {
        return Ok(None);
    }
    ensure!(returned_uid == uid, "鸣潮工坊返回的 UID 与目标 UID 不一致");

    Ok(Some(payload))
}

fn map_mcgf_pool(raw: &str) -> Option<u8> {
    match raw.trim() {
        "角色精准调谐" | "1" => Some(1),
        "武器精准调谐" | "角色精准调谐-2" | "2" => Some(2),
        "角色调谐（常驻池）" | "角色常驻唤取" | "角色常驻调谐" | "3" => {
            Some(3)
        }
        "武器调谐（常驻池）" | "武器常驻唤取" | "武器常驻调谐" | "全频调谐" | "4" => {
            Some(4)
        }
        "新手调谐" | "5" => Some(5),
        "新手自选唤取" | "6" => Some(6),
        "新手自选唤取（感恩定向唤取）" | "感恩定向唤取" | "7" => Some(7),
        "角色新旅唤取" | "8" => Some(8),
        "武器新旅唤取" | "9" => Some(9),
        "角色联动唤取" | "10" => Some(10),
        "武器联动唤取" | "11" => Some(11),
        "角色忆旅唤取" | "12" => Some(12),
        "武器忆旅唤取" | "13" => Some(13),
        _ => None,
    }
}

fn parse_valid_time(value: Option<&Value>, card_name: &str) -> Result<String> {
    let text = value
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    ensure!(text.len() == 19, "工坊五星[{card_name}]的时间格式异常");
    let parsed = NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S")
        .map_err(|_| anyhow!("工坊五星[{card_name}]的时间格式异常"))?;
    ensure!(
        parsed.format("%Y-%m-%d %H:%M:%S").to_string() == text,
        "工坊五星[{card_name}]的时间格式异常"
    );
    Ok(text.to_owned())
}

fn parse_i64_field(value: Option<&Value>) -> Option<i64> {
    let v = value?;
    if v.is_boolean() {
        return None;
    }
    v.as_i64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
}

fn parse_draw_total(value: Option<&Value>, pool_id: u8, card_name: &str) -> Result<u32> {
    let raw = parse_i64_field(value)
        .ok_or_else(|| anyhow!("工坊卡池[{pool_id}]五星[{card_name}]缺少有效抽数"))?;
    let total = u32::try_from(raw)
        .map_err(|_| anyhow!("工坊卡池[{pool_id}]五星[{card_name}]抽数超出范围"))?;
    ensure!(
        (1..=MAX_DRAW_TOTAL).contains(&total),
        "工坊卡池[{pool_id}]五星[{card_name}]抽数 {total} 超出合理范围"
    );
    Ok(total)
}

fn parse_mcgf_card(card: &Value, pool_id: u8, source_idx: usize) -> Result<McgfFiveStar> {
    let obj = card
        .as_object()
        .ok_or_else(|| anyhow!("工坊五星记录格式异常"))?;
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("工坊五星记录缺少名称，无法安全导入"))?
        .to_owned();
    let time = parse_valid_time(obj.get("time"), &name)?;
    let resource_id = parse_i64_field(obj.get("resourceId").or_else(|| obj.get("item_id")))
        .filter(|&id| id >= 0)
        .ok_or_else(|| anyhow!("工坊五星[{name}]缺少资源ID，无法安全导入"))?;
    let draw_total = parse_draw_total(obj.get("draw_total"), pool_id, &name)?;
    let resource_type = match obj
        .get("resourceType")
        .and_then(Value::as_str)
        .map(str::trim)
    {
        Some("角色") => "角色".to_owned(),
        Some("武器") => "武器".to_owned(),
        _ => {
            if resource_id.to_string().starts_with("21") {
                "武器".to_owned()
            } else {
                "角色".to_owned()
            }
        }
    };
    Ok(McgfFiveStar {
        pool_id,
        resource_id,
        resource_type,
        name,
        time,
        draw_total,
        source_idx,
    })
}

/// 解析鸣潮工坊 JSON 中所有一级卡池的五星记录。
pub fn parse_mcgf_response(payload: &Value) -> Result<McgfParsed> {
    let data = payload
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow!("工坊抽卡数据缺少 data 字段"))?;
    let uid = data.get("uid").and_then(|v| {
        v.as_str()
            .map(str::to_owned)
            .or_else(|| v.as_i64().map(|n| n.to_string()))
    });

    let card_analysis = data
        .get("card_analysis_json")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow!("工坊抽卡分析数据格式异常"))?;

    let mut skipped_pools: BTreeMap<String, String> = BTreeMap::new();
    let mut raw_by_pool: BTreeMap<u8, Vec<&Value>> = BTreeMap::new();

    // 仅遍历一级卡池汇总对象，避免嵌套版本统计里的重复条目干扰计数。
    for section in card_analysis.values() {
        let Some(section_obj) = section.as_object() else {
            continue;
        };
        let Some(cards) = section_obj.get("five_cards").and_then(Value::as_array) else {
            continue;
        };
        for card in cards {
            let pool_raw = card
                .get("cardPoolType")
                .and_then(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .or_else(|| v.as_i64().map(|n| n.to_string()))
                })
                .unwrap_or_default();
            let Some(pool_id) = map_mcgf_pool(&pool_raw) else {
                let key = if pool_raw.is_empty() {
                    "未知".to_owned()
                } else {
                    pool_raw
                };
                skipped_pools
                    .entry(key)
                    .or_insert_with(|| "该卡池类型暂不支持".to_owned());
                continue;
            };
            raw_by_pool.entry(pool_id).or_default().push(card);
        }
    }

    let mut five_stars = Vec::new();
    for (pool_id, cards) in raw_by_pool {
        let mut parsed_pool = Vec::with_capacity(cards.len());
        let mut pool_error = None;
        for (idx, card) in cards.into_iter().enumerate() {
            match parse_mcgf_card(card, pool_id, idx) {
                Ok(parsed) => parsed_pool.push(parsed),
                Err(err) => {
                    pool_error = Some(err.to_string());
                    break;
                }
            }
        }
        if let Some(reason) = pool_error {
            skipped_pools.insert(pool_display(pool_id), reason);
            continue;
        }
        five_stars.extend(parsed_pool);
    }

    // 国际服卡池修正：存在全频调谐（pool 4）时，落在 pool 2 的角色归入常驻角色池（pool 3）。
    let has_global_pool = five_stars.iter().any(|item| item.pool_id == 4);
    if has_global_pool {
        for item in &mut five_stars {
            if item.pool_id == 2 && item.resource_type == "角色" {
                item.pool_id = 3;
            }
        }
    }

    Ok(McgfParsed {
        uid,
        five_stars,
        skipped_pools,
    })
}

fn pool_display(pool_id: u8) -> String {
    pool_name(pool_id)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("卡池{pool_id}"))
}

fn minus_one_second(time_str: &str) -> String {
    NaiveDateTime::parse_from_str(time_str, "%Y-%m-%d %H:%M:%S")
        .map(|dt| {
            (dt - ChronoDuration::seconds(1))
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|_| time_str.to_owned())
}

fn filler_time(current_time: &str, previous_five_time: Option<&str>) -> String {
    if previous_five_time.is_some_and(|prev| prev == current_time) {
        current_time.to_owned()
    } else {
        minus_one_second(current_time)
    }
}

fn make_filler_pull(pool_id: u8, time: String, source_order: u64) -> NormalizedPull {
    NormalizedPull {
        pool_id,
        resource_id: FILLER_RESOURCE_ID,
        quality: 3,
        resource_type: FILLER_RESOURCE_TYPE.to_owned(),
        name: FILLER_NAME.to_owned(),
        count: 1,
        time,
        timezone_offset_minutes: None,
        external_id: None,
        id_namespace: None,
        gacha_id: None,
        source: MCGF_SOURCE.to_owned(),
        source_order,
        extra: json!({ "isFiller": true }),
        local_record_ref: None,
    }
}

fn make_five_star_pull(card: &McgfFiveStar, source_order: u64) -> NormalizedPull {
    NormalizedPull {
        pool_id: card.pool_id,
        resource_id: card.resource_id,
        quality: 5,
        resource_type: card.resource_type.clone(),
        name: card.name.clone(),
        count: 1,
        time: card.time.clone(),
        timezone_offset_minutes: None,
        external_id: None,
        id_namespace: None,
        gacha_id: None,
        source: MCGF_SOURCE.to_owned(),
        source_order,
        extra: json!({}),
        local_record_ref: None,
    }
}

fn five_key(time: &str, name: &str) -> (String, String) {
    (time.to_owned(), name.to_owned())
}

/// 校验本地五星与工坊五星在重叠时间区间内是否完全一致且无断档。
fn validate_external_overlap(
    local_fives: &[&GachaRecord],
    source_fives: &[&McgfFiveStar],
    pool_id: u8,
) -> Result<()> {
    if local_fives.is_empty() || source_fives.is_empty() {
        return Ok(());
    }
    let source_start = source_fives[0].time.as_str();
    let source_end = source_fives[source_fives.len() - 1].time.as_str();
    let local_start = local_fives[0].pull.time.as_str();
    let local_end = local_fives[local_fives.len() - 1].pull.time.as_str();

    let mut source_counts: HashMap<(String, String), usize> = HashMap::new();
    for item in source_fives {
        *source_counts
            .entry(five_key(&item.time, &item.name))
            .or_default() += 1;
    }

    let mut local_in_source: HashMap<(String, String), usize> = HashMap::new();
    for item in local_fives {
        let t = item.pull.time.as_str();
        if t >= source_start && t <= source_end {
            *local_in_source
                .entry(five_key(t, &item.pull.name))
                .or_default() += 1;
        }
    }
    for (key, local_cnt) in &local_in_source {
        let src_cnt = source_counts.get(key).copied().unwrap_or(0);
        if *local_cnt > src_cnt {
            bail!(
                "工坊与本地卡池[{}]在相同时间范围内的五星记录不一致，已拒绝覆盖",
                pool_display(pool_id)
            );
        }
    }

    let overlap_end = if local_end <= source_end {
        local_end
    } else {
        source_end
    };
    if local_start <= overlap_end {
        let mut source_in_local: HashMap<(String, String), usize> = HashMap::new();
        for item in source_fives {
            let t = item.time.as_str();
            if t >= local_start && t <= overlap_end {
                *source_in_local.entry(five_key(t, &item.name)).or_default() += 1;
            }
        }
        let mut local_overlap: HashMap<(String, String), usize> = HashMap::new();
        for item in local_fives {
            let t = item.pull.time.as_str();
            if t >= local_start && t <= overlap_end {
                *local_overlap
                    .entry(five_key(t, &item.pull.name))
                    .or_default() += 1;
            }
        }
        for (key, src_cnt) in &source_in_local {
            let loc_cnt = local_overlap.get(key).copied().unwrap_or(0);
            if *src_cnt > loc_cnt {
                bail!(
                    "本地卡池[{}]在工坊覆盖区间内存在五星断档，已拒绝不完整合并",
                    pool_display(pool_id)
                );
            }
        }
    }
    Ok(())
}

/// 在工坊五星序列（旧到新）中寻找与本地最老五星（及后续最多 2 个五星）一致的锚点索引。
fn find_five_star_anchor(
    local_fives: &[&GachaRecord],
    source_fives: &[&McgfFiveStar],
) -> Option<usize> {
    let oldest = local_fives.first()?;
    let oldest_key = five_key(&oldest.pull.time, &oldest.pull.name);
    for (idx, candidate) in source_fives.iter().enumerate() {
        if five_key(&candidate.time, &candidate.name) != oldest_key {
            continue;
        }
        let compare_count = 3
            .min(local_fives.len())
            .min(source_fives.len().saturating_sub(idx));
        let mut all_match = true;
        for offset in 1..compare_count {
            let src = source_fives[idx + offset];
            let loc = local_fives[offset];
            if five_key(&src.time, &src.name) != five_key(&loc.pull.time, &loc.pull.name) {
                all_match = false;
                break;
            }
        }
        if all_match {
            return Some(idx);
        }
    }
    None
}

enum PoolEntry<'a> {
    Local(&'a GachaRecord),
    Rebuilt(Box<NormalizedPull>),
}

fn append_rebuilt_five<'a>(
    target: &mut Vec<PoolEntry<'a>>,
    card: &McgfFiveStar,
    previous_five_time: Option<&str>,
    next_order: &mut u64,
) -> String {
    let f_time = filler_time(&card.time, previous_five_time);
    for _ in 0..card.draw_total.saturating_sub(1) {
        target.push(PoolEntry::Rebuilt(Box::new(make_filler_pull(
            card.pool_id,
            f_time.clone(),
            *next_order,
        ))));
        *next_order += 1;
    }
    target.push(PoolEntry::Rebuilt(Box::new(make_five_star_pull(
        card,
        *next_order,
    ))));
    *next_order += 1;
    card.time.clone()
}

fn build_pool_entries<'a>(
    pool_id: u8,
    local_oldest_first: &[&'a GachaRecord],
    source_oldest_first: &[&McgfFiveStar],
    next_order: &mut u64,
) -> Result<(Vec<PoolEntry<'a>>, usize)> {
    if source_oldest_first.is_empty() {
        return Ok((
            local_oldest_first
                .iter()
                .map(|r| PoolEntry::Local(r))
                .collect(),
            0,
        ));
    }

    if local_oldest_first.is_empty() {
        let mut rebuilt = Vec::new();
        let mut prev_time: Option<String> = None;
        for card in source_oldest_first {
            let next_t = append_rebuilt_five(&mut rebuilt, card, prev_time.as_deref(), next_order);
            prev_time = Some(next_t);
        }
        let added = rebuilt.len();
        return Ok((rebuilt, added));
    }

    let local_fives: Vec<&GachaRecord> = local_oldest_first
        .iter()
        .copied()
        .filter(|r| r.pull.quality == 5)
        .collect();
    if local_fives.is_empty() {
        bail!(
            "本地卡池[{}]有记录但尚无五星，无法与工坊建立可靠锚点",
            pool_display(pool_id)
        );
    }

    validate_external_overlap(&local_fives, source_oldest_first, pool_id)?;

    // 工坊没有比本地最老五星更早的记录，无需补全。
    if source_oldest_first[0].time > local_fives[0].pull.time {
        return Ok((
            local_oldest_first
                .iter()
                .map(|r| PoolEntry::Local(r))
                .collect(),
            0,
        ));
    }

    let Some(anchor_idx) = find_five_star_anchor(&local_fives, source_oldest_first) else {
        bail!(
            "本地卡池[{}]与工坊没有可靠五星锚点，已拒绝分离拼接",
            pool_display(pool_id)
        );
    };

    let mut result = Vec::new();
    let mut prev_time: Option<String> = None;
    for card in &source_oldest_first[..anchor_idx] {
        let next_t = append_rebuilt_five(&mut result, card, prev_time.as_deref(), next_order);
        prev_time = Some(next_t);
    }

    let oldest_local_id = &local_fives[0].record_id;
    let known_before_anchor: Vec<&GachaRecord> = local_oldest_first
        .iter()
        .copied()
        .take_while(|r| &r.record_id != oldest_local_id)
        .collect();
    let anchor = source_oldest_first[anchor_idx];
    let expected_before = usize::try_from(anchor.draw_total.saturating_sub(1)).unwrap_or(0);
    if known_before_anchor.len() > expected_before {
        bail!(
            "本地卡池[{}]锚点前已有 {} 抽，超过工坊记录的 {} 抽",
            pool_display(pool_id),
            known_before_anchor.len(),
            expected_before
        );
    }
    let missing = expected_before - known_before_anchor.len();
    let filler_anchor_time = known_before_anchor
        .first()
        .map(|r| r.pull.time.as_str())
        .unwrap_or(local_fives[0].pull.time.as_str());
    let f_time = filler_time(filler_anchor_time, prev_time.as_deref());
    for _ in 0..missing {
        result.push(PoolEntry::Rebuilt(Box::new(make_filler_pull(
            pool_id,
            f_time.clone(),
            *next_order,
        ))));
        *next_order += 1;
    }

    let added = result.len();
    for record in local_oldest_first {
        result.push(PoolEntry::Local(record));
    }
    Ok((result, added))
}

/// 将鸣潮工坊解析结果与当前本地抽卡快照安全对齐，生成可提交给 `prepare_gacha_import` 的规范文档。
pub fn build_mcgf_import_document(
    snapshot: &GachaSnapshot,
    parsed: &McgfParsed,
) -> Result<McgfMergeOutput> {
    if let Some(src_uid) = parsed.uid.as_deref() {
        ensure!(
            src_uid == snapshot.game_uid,
            "工坊数据 UID 与目标 UID 不一致"
        );
    }

    let active_local: Vec<(usize, &GachaRecord)> = snapshot
        .records
        .iter()
        .enumerate()
        .filter(|(_, r)| !r.deleted)
        .collect();
    let rebuilt_without_local = active_local.is_empty();

    let mut pool_ids: BTreeSet<u8> = BTreeSet::new();
    for (_, record) in &active_local {
        pool_ids.insert(record.pull.pool_id);
    }
    for card in &parsed.five_stars {
        pool_ids.insert(card.pool_id);
    }

    let mut skipped_pools = parsed.skipped_pools.clone();
    let mut pulls = Vec::new();
    let mut total_added = 0usize;
    let mut next_order = 0u64;

    for pool_id in pool_ids {
        // 先按时间降序、保持原列表相对顺序（最新在前），再整体反转为旧到新，与官服/工坊逻辑一致。
        let mut local_desc: Vec<(usize, &GachaRecord)> = active_local
            .iter()
            .copied()
            .filter(|(_, r)| r.pull.pool_id == pool_id)
            .collect();
        local_desc.sort_by(|(idx_a, a), (idx_b, b)| {
            b.pull.time.cmp(&a.pull.time).then_with(|| idx_a.cmp(idx_b))
        });
        let local_oldest_first: Vec<&GachaRecord> =
            local_desc.into_iter().rev().map(|(_, r)| r).collect();

        let mut source_desc: Vec<&McgfFiveStar> = parsed
            .five_stars
            .iter()
            .filter(|c| c.pool_id == pool_id)
            .collect();
        source_desc.sort_by(|a, b| {
            b.time
                .cmp(&a.time)
                .then_with(|| a.source_idx.cmp(&b.source_idx))
        });
        let source_oldest_first: Vec<&McgfFiveStar> = source_desc.into_iter().rev().collect();

        let (mut entries, added) = match build_pool_entries(
            pool_id,
            &local_oldest_first,
            &source_oldest_first,
            &mut next_order,
        ) {
            Ok(built) => built,
            Err(err) => {
                skipped_pools.insert(pool_display(pool_id), err.to_string());
                (
                    local_oldest_first
                        .iter()
                        .map(|r| PoolEntry::Local(r))
                        .collect(),
                    0,
                )
            }
        };
        total_added += added;

        // 反回“最新在前”的规范顺序，本地记录附带 `local_record_ref` 确保 1 对 1 锁定不重复。
        entries.reverse();
        for entry in entries {
            match entry {
                PoolEntry::Local(record) => {
                    pulls.push(record.export_pull_with_ref(snapshot.binding_id)?);
                }
                PoolEntry::Rebuilt(pull) => {
                    pulls.push(*pull);
                }
            }
        }
    }

    ensure!(pulls.len() <= MAX_PULLS, "合并后的抽卡记录总数超过上限");

    let document = ImportDocument {
        uid: snapshot.game_uid.clone(),
        format: ImportFormat::Native,
        info: json!({
            "uid": snapshot.game_uid,
            "export_app": "WuWaNN:mcgf",
            "source": MCGF_SOURCE,
        }),
        pulls,
    };
    document.validate()?;

    let skipped_notes = skipped_pools
        .into_iter()
        .map(|(pool, reason)| format!("[{pool}] {reason}"))
        .collect();

    Ok(McgfMergeOutput {
        document,
        added_pulls: total_added,
        source_five_stars: parsed.five_stars.len(),
        skipped_pools: skipped_notes,
        rebuilt_without_local,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_payload() -> Value {
        json!({
            "code": 0,
            "message": "ok",
            "data": {
                "uid": "100000001",
                "card_analysis_json": {
                    "role_up": {
                        "five_cards": [
                            {
                                "name": "今汐",
                                "time": "2025-07-02 12:00:00",
                                "cardPoolType": "角色精准调谐",
                                "draw_total": 10,
                                "resourceId": 1304,
                                "resourceType": "角色"
                            },
                            {
                                "name": "忌炎",
                                "time": "2025-05-24 10:00:00",
                                "cardPoolType": "角色精准调谐",
                                "draw_total": 5,
                                "resourceId": 1404,
                                "resourceType": "角色"
                            }
                        ]
                    },
                    "nested_should_ignore": {
                        "v1": {
                            "five_cards": [
                                {
                                    "name": "重复嵌套",
                                    "time": "2025-05-24 10:00:00",
                                    "cardPoolType": "角色精准调谐",
                                    "draw_total": 5,
                                    "resourceId": 1404
                                }
                            ]
                        }
                    }
                }
            }
        })
    }

    #[test]
    fn parses_top_level_five_stars_and_ignores_nested_versions() {
        let parsed = parse_mcgf_response(&sample_payload()).unwrap();
        assert_eq!(parsed.uid.as_deref(), Some("100000001"));
        assert_eq!(parsed.five_stars.len(), 2);
        assert_eq!(parsed.five_stars[0].pool_id, 1);
        assert_eq!(parsed.five_stars[0].name, "今汐");
        assert_eq!(parsed.five_stars[1].name, "忌炎");
    }

    #[test]
    fn applies_global_pool_redirect_when_pool_four_exists() {
        let payload = json!({
            "code": 0,
            "data": {
                "uid": "100000001",
                "card_analysis_json": {
                    "p2": {
                        "five_cards": [
                            {
                                "name": "维里奈",
                                "time": "2025-06-01 12:00:00",
                                "cardPoolType": "武器精准调谐",
                                "draw_total": 30,
                                "resourceId": 1503,
                                "resourceType": "角色"
                            }
                        ]
                    },
                    "p4": {
                        "five_cards": [
                            {
                                "name": "千古洑流",
                                "time": "2025-06-02 12:00:00",
                                "cardPoolType": "全频调谐",
                                "draw_total": 40,
                                "resourceId": 21020015,
                                "resourceType": "武器"
                            }
                        ]
                    }
                }
            }
        });
        let parsed = parse_mcgf_response(&payload).unwrap();
        assert_eq!(parsed.five_stars.len(), 2);
        let verina = parsed
            .five_stars
            .iter()
            .find(|c| c.name == "维里奈")
            .unwrap();
        assert_eq!(verina.pool_id, 3);
    }

    #[test]
    fn filler_time_preserves_same_second_double_gold_and_subtracts_otherwise() {
        assert_eq!(
            filler_time("2025-07-02 12:00:00", None),
            "2025-07-02 11:59:59"
        );
        assert_eq!(
            filler_time("2025-07-02 12:00:00", Some("2025-07-02 12:00:00")),
            "2025-07-02 12:00:00"
        );
    }

    #[test]
    fn generated_ids_match_protocol_format() {
        let uid = generate_union_id();
        assert_eq!(uid.len(), 28);
        assert!(uid.bytes().all(|b| UNION_ID_ALPHABET.contains(&b)));
        let sign = generate_sign();
        assert_eq!(sign.len(), 32);
        assert!(
            sign.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
    }

    fn make_local_record(
        id: &str,
        pool_id: u8,
        quality: u8,
        name: &str,
        time: &str,
    ) -> GachaRecord {
        let pull = NormalizedPull {
            pool_id,
            resource_id: if quality == 5 {
                1304
            } else {
                FILLER_RESOURCE_ID
            },
            quality,
            resource_type: if quality == 5 { "角色" } else { "武器" }.to_owned(),
            name: name.to_owned(),
            count: 1,
            time: time.to_owned(),
            timezone_offset_minutes: None,
            external_id: None,
            id_namespace: None,
            gacha_id: None,
            source: "Kuro".to_owned(),
            source_order: 0,
            extra: json!({}),
            local_record_ref: None,
        };
        GachaRecord {
            record_id: id.to_owned(),
            sequence: 1,
            position: 1,
            origin: pull.clone(),
            matching: pull.clone(),
            pull,
            deleted: false,
            aliases: Vec::new(),
        }
    }

    #[test]
    fn anchor_merge_prepends_older_five_stars_and_missing_fillers() {
        let l1 = make_local_record("r1", 1, 3, "三星A", "2025-07-02 11:59:00");
        let l2 = make_local_record("r2", 1, 5, "今汐", "2025-07-02 12:00:00");
        let l3 = make_local_record("r3", 1, 3, "三星B", "2025-07-03 08:00:00");
        let local_oldest = vec![&l1, &l2, &l3];

        let s1 = McgfFiveStar {
            pool_id: 1,
            resource_id: 1404,
            resource_type: "角色".into(),
            name: "忌炎".into(),
            time: "2025-05-24 10:00:00".into(),
            draw_total: 4,
            source_idx: 1,
        };
        let s2 = McgfFiveStar {
            pool_id: 1,
            resource_id: 1304,
            resource_type: "角色".into(),
            name: "今汐".into(),
            time: "2025-07-02 12:00:00".into(),
            draw_total: 3,
            source_idx: 0,
        };
        let source_oldest = vec![&s1, &s2];

        let mut order = 0;
        let (entries, added) =
            build_pool_entries(1, &local_oldest, &source_oldest, &mut order).unwrap();
        // s1 贡献 3 占位 + 1 五星 = 4；锚点 s2 需要 2 抽前置，本地已有 1 抽（l1），故再补 1 占位；合计新增 5 条。
        assert_eq!(added, 5);
        assert_eq!(entries.len(), 8);
    }

    #[test]
    fn overlap_mismatch_rejects_pool_safely() {
        let l1 = make_local_record("r1", 1, 5, "长离", "2025-06-15 12:00:00");
        let local_oldest = vec![&l1];

        let s1 = McgfFiveStar {
            pool_id: 1,
            resource_id: 1404,
            resource_type: "角色".into(),
            name: "忌炎".into(),
            time: "2025-05-24 10:00:00".into(),
            draw_total: 5,
            source_idx: 1,
        };
        let s2 = McgfFiveStar {
            pool_id: 1,
            resource_id: 1304,
            resource_type: "角色".into(),
            name: "今汐".into(),
            time: "2025-07-02 12:00:00".into(),
            draw_total: 5,
            source_idx: 0,
        };
        let source_oldest = vec![&s1, &s2];

        let mut order = 0;
        let err = build_pool_entries(1, &local_oldest, &source_oldest, &mut order)
            .err()
            .unwrap();
        assert!(err.to_string().contains("五星记录不一致"));
    }
}
