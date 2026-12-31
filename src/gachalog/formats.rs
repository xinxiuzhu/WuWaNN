//! 抽卡记录 JSON 格式解析与保重复序列对齐合并。
use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use serde::{
    Deserialize, Serialize,
    de::{MapAccess, SeqAccess, Visitor},
};
use serde_json::{Map, Value, json};

use super::model::{
    ImportDocument, ImportFormat, LocalRecordRef, MAX_DOCUMENT_BYTES, MAX_PULLS, NormalizedPull,
    POOL_NAMES, pool_id, pool_name, validate_metadata, validate_uid,
};

const ALIGNMENT_CELLS: usize = 4_000_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Provenance {
    timezone_offset_minutes: Option<i32>,
    external_id: Option<String>,
    id_namespace: Option<String>,
    gacha_id: Option<String>,
    source: String,
    source_order: u64,
    extra: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    local_record_ref: Option<LocalRecordRef>,
}

pub fn parse_import(bytes: &[u8]) -> Result<ImportDocument> {
    ensure!(
        bytes.len() <= MAX_DOCUMENT_BYTES,
        "抽卡文件超过 16 MiB 限制"
    );
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => std::borrow::Cow::Borrowed(text),
        Err(_) => {
            let (text, _, failed) = encoding_rs::GBK.decode(bytes);
            ensure!(!failed, "抽卡文件须为 UTF-8 或有效 GBK 文本");
            text
        }
    };
    let UniqueValue(value) = serde_json::from_str(&text).context("抽卡 JSON 格式无效")?;
    validate_metadata(&value, MAX_DOCUMENT_BYTES)?;
    if value.get("pulls").is_some() {
        let document: ImportDocument =
            serde_json::from_value(value).map_err(|_| anyhow::anyhow!("规范化抽卡格式无效"))?;
        document.validate()?;
        return Ok(document);
    }
    let info = value.get("info").context("抽卡文件缺少 info")?;
    validate_metadata(info, 16 * 1024)?;
    let uid = string(info, "uid")?.to_owned();
    validate_uid(&uid)?;
    let app = string(info, "export_app")?;
    let format = match app {
        "WuWaNN" => ImportFormat::WuWaNN,
        "WutheringWavesUID" => ImportFormat::Wwuid,
        "Waves-Plugin" => ImportFormat::WavesPlugin,
        _ => bail!("不支持的抽卡导出格式"),
    };
    string(info, "export_app_version")?;
    integer(info, "export_timestamp", false)?;
    let timezone = match format {
        ImportFormat::WavesPlugin => {
            string(info, "lang")?;
            string(info, "wwgf_version")?;
            let hours = integer(info, "region_time_zone", false)?;
            ensure!((-14..=14).contains(&hours), "抽卡时区超出范围");
            Some(hours as i32 * 60)
        }
        _ => {
            string(info, "export_time")?;
            string(info, "version")?;
            None
        }
    };
    let rows = value
        .get("list")
        .and_then(Value::as_array)
        .context("抽卡文件缺少 list 数组")?;
    ensure!(rows.len() <= MAX_PULLS, "抽卡记录超过导入数量限制");
    let mut pulls = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        pulls.push(
            parse_row(row, format, timezone, index as u64)
                .with_context(|| format!("第 {} 条抽卡记录无效", index + 1))?,
        );
    }
    let document = ImportDocument {
        uid,
        format,
        info: info.clone(),
        pulls,
    };
    document.validate()?;
    Ok(document)
}

/// Serde's ordinary Value accepts duplicate map keys by overwriting earlier values.
/// Draw-history input must reject that ambiguity before any record can be discarded.
pub(crate) struct UniqueValue(pub(crate) Value);

impl<'de> Deserialize<'de> for UniqueValue {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        struct UniqueVisitor;
        impl<'de> Visitor<'de> for UniqueVisitor {
            type Value = UniqueValue;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("JSON value with unique object keys")
            }
            fn visit_bool<E: serde::de::Error>(
                self,
                value: bool,
            ) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::Bool(value)))
            }
            fn visit_i64<E: serde::de::Error>(
                self,
                value: i64,
            ) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(value.into()))
            }
            fn visit_u64<E: serde::de::Error>(
                self,
                value: u64,
            ) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(value.into()))
            }
            fn visit_f64<E: serde::de::Error>(
                self,
                value: f64,
            ) -> std::result::Result<Self::Value, E> {
                serde_json::Number::from_f64(value)
                    .map(|number| UniqueValue(Value::Number(number)))
                    .ok_or_else(|| E::custom("JSON 数字无效"))
            }
            fn visit_str<E: serde::de::Error>(
                self,
                value: &str,
            ) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::String(value.to_owned())))
            }
            fn visit_string<E: serde::de::Error>(
                self,
                value: String,
            ) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::String(value)))
            }
            fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::Null))
            }
            fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut values = Vec::new();
                while let Some(UniqueValue(value)) = seq.next_element()? {
                    values.push(value);
                }
                Ok(UniqueValue(Value::Array(values)))
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut values = Map::new();
                while let Some((key, UniqueValue(value))) =
                    map.next_entry::<String, UniqueValue>()?
                {
                    if values.insert(key, value).is_some() {
                        return Err(serde::de::Error::custom(
                            "JSON 包含重复字段，未丢弃任何记录",
                        ));
                    }
                }
                Ok(UniqueValue(Value::Object(values)))
            }
        }
        deserializer.deserialize_any(UniqueVisitor)
    }
}

fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .with_context(|| format!("字段 {key} 必须是字符串"))
}

fn integer(value: &Value, key: &str, allow_string: bool) -> Result<i64> {
    let field = value.get(key).with_context(|| format!("缺少字段 {key}"))?;
    field
        .as_i64()
        .or_else(|| allow_string.then(|| field.as_str()?.parse().ok()).flatten())
        .with_context(|| format!("字段 {key} 必须是整数"))
}

fn parse_row(
    row: &Value,
    format: ImportFormat,
    timezone: Option<i32>,
    order: u64,
) -> Result<NormalizedPull> {
    let object = row.as_object().context("抽卡记录必须是对象")?;
    let waves = format == ImportFormat::WavesPlugin;
    let keys = if waves {
        [
            "gacha_type",
            "item_id",
            "rank_type",
            "item_type",
            "name",
            "count",
            "time",
        ]
    } else {
        [
            "cardPoolType",
            "resourceId",
            "qualityLevel",
            "resourceType",
            "name",
            "count",
            "time",
        ]
    };
    let pool_value = row.get(keys[0]).context("缺少卡池类型")?;
    let pool = match pool_value {
        Value::String(name) => pool_id(name),
        Value::Number(number) => number
            .as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .filter(|n| pool_name(*n).is_some()),
        _ => None,
    }
    .context("未知卡池类型，未丢弃任何记录")?;
    let mut extra = Map::new();
    for (key, value) in object {
        if !keys.contains(&key.as_str()) && !matches!(key.as_str(), "id" | "gacha_id" | "nuono") {
            extra.insert(key.clone(), value.clone());
        }
    }
    let external = row
        .get("id")
        .map(|value| value.as_str().context("抽取 ID 必须是字符串"))
        .transpose()?
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    let gacha_id = row
        .get("gacha_id")
        .map(|value| value.as_str().context("原始卡池编号必须是字符串"))
        .transpose()?
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    if waves {
        ensure!(
            row.get("id").is_some() && row.get("gacha_id").is_some(),
            "Waves-Plugin 记录缺少 ID 字段"
        );
    }
    let raw_resource_type = string(row, keys[3])?.trim();
    let normalized_resource_type = match raw_resource_type {
        "角色" | "共鸣者" | "共鳴者" => "角色".to_owned(),
        "武器" => "武器".to_owned(),
        other => match other.to_ascii_lowercase().as_str() {
            "resonator" | "character" | "role" | "char" => "角色".to_owned(),
            "weapon" => "武器".to_owned(),
            _ => other.to_owned(),
        },
    };
    let mut pull = NormalizedPull {
        local_record_ref: None,
        pool_id: pool,
        resource_id: integer(row, keys[1], waves)?,
        quality: u8::try_from(integer(row, keys[2], waves)?).context("抽卡星级超出范围")?,
        resource_type: normalized_resource_type,
        name: string(row, "name")?.to_owned(),
        count: u32::try_from(integer(row, "count", waves)?).context("抽卡数量超出范围")?,
        time: string(row, "time")?.to_owned(),
        timezone_offset_minutes: timezone,
        id_namespace: external.as_ref().map(|_| {
            match format {
                ImportFormat::WavesPlugin => "Waves-Plugin",
                ImportFormat::WuWaNN => "WuWaNN",
                ImportFormat::Wwuid | ImportFormat::Native => "WutheringWavesUID",
            }
            .to_owned()
        }),
        external_id: external,
        gacha_id,
        source: match format {
            ImportFormat::WavesPlugin => "Waves-Plugin",
            ImportFormat::WuWaNN => "WuWaNN",
            ImportFormat::Wwuid | ImportFormat::Native => "WutheringWavesUID",
        }
        .to_owned(),
        source_order: order,
        extra: Value::Object(extra),
    };
    if let Some(value) = row.get("nuono") {
        ensure!(!waves, "Waves-Plugin 记录不能覆盖规范化来源信息");
        let provenance: Provenance = serde_json::from_value(value.clone())
            .map_err(|_| anyhow::anyhow!("抽卡来源扩展格式无效"))?;
        ensure!(
            pull.external_id.is_none() && pull.gacha_id.is_none(),
            "抽卡来源扩展与原始 ID 字段冲突"
        );
        let incoming = provenance
            .extra
            .as_object()
            .context("抽卡扩展元数据必须为对象")?;
        let extra = pull.extra.as_object_mut().expect("constructed object");
        for (key, value) in incoming {
            ensure!(
                extra.get(key).is_none_or(|old| old == value),
                "抽卡扩展元数据冲突"
            );
            extra.insert(key.clone(), value.clone());
        }
        pull.timezone_offset_minutes = provenance.timezone_offset_minutes;
        pull.external_id = provenance.external_id;
        pull.id_namespace = provenance.id_namespace;
        pull.gacha_id = provenance.gacha_id;
        pull.source = provenance.source;
        pull.source_order = provenance.source_order;
        pull.local_record_ref = provenance.local_record_ref;
    }
    pull.validate()?;
    Ok(pull)
}

/// Compatible with the old seven-field format; `nuono` preserves provenance for reimport.
pub fn export_wwuid(uid: &str, pulls: &[NormalizedPull], now: DateTime<Utc>) -> Result<Vec<u8>> {
    validate_uid(uid)?;
    ensure!(pulls.len() <= MAX_PULLS, "抽卡记录超过单个导出文件数量限制");
    let mut list = Vec::with_capacity(pulls.len());
    for pull in pulls {
        pull.validate()?;
        list.push(json!({
            "cardPoolType":pool_name(pull.pool_id), "resourceId":pull.resource_id,
            "qualityLevel":pull.quality, "resourceType":pull.resource_type,
            "name":pull.name, "count":pull.count, "time":pull.time,
            "nuono": Provenance {
                timezone_offset_minutes:pull.timezone_offset_minutes,
                external_id:pull.external_id.clone(),id_namespace:pull.id_namespace.clone(),
                gacha_id:pull.gacha_id.clone(),source:pull.source.clone(),source_order:pull.source_order,
                extra:pull.extra.clone(),local_record_ref:pull.local_record_ref.clone()
            }
        }));
    }
    let bytes = serde_json::to_vec_pretty(&json!({"info":{
        "uid":uid,"export_app":"WuWaNN","export_app_version":env!("CARGO_PKG_VERSION"),
        "version":"v2.0","export_timestamp":now.timestamp(),
        "export_time":now.format("%Y-%m-%d %H:%M:%S").to_string(),"export_time_zone":"UTC"
    },"list":list}))?;
    ensure!(
        bytes.len() <= MAX_DOCUMENT_BYTES,
        "抽卡导出超过 16 MiB，请分批导出"
    );
    Ok(bytes)
}

/// Editable fields remain explicit; resource IDs/names need not exist in a bundled catalog.
pub fn import_schema() -> Value {
    json!({"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object",
        "required":["info","list"],"properties":{
            "info":{"type":"object","required":["uid","export_app","export_app_version","export_timestamp","export_time","version"],"properties":{
                "uid":{"type":"string","pattern":"^[0-9]{1,32}$"},
                "export_app":{"enum":["WuWaNN","WutheringWavesUID"]},"export_app_version":{"type":"string"},
                "export_timestamp":{"type":"integer"},"export_time":{"type":"string"},"version":{"type":"string"}}},
            "list":{"type":"array","maxItems":MAX_PULLS,"items":{"type":"object",
                "required":["cardPoolType","resourceId","qualityLevel","resourceType","name","count","time"],
                "properties":{"cardPoolType":{"type":"string","enum":POOL_NAMES},
                    "resourceId":{"type":"integer","minimum":0},"qualityLevel":{"enum":[3,4,5]},
                    "resourceType":{"enum":["角色","武器"]},"name":{"type":"string","minLength":1,"maxLength":256},
                    "count":{"type":"integer","minimum":1,"maximum":1000000},
                    "time":{"type":"string","pattern":"^[0-9]{4}-[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2}:[0-9]{2}$"},
                    "nuono":{"type":"object","description":"保留的原始来源、抽取 ID 和时区元数据"}}}}}})
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MergeEntry {
    pub existing: Option<usize>,
    pub incoming: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergePlan {
    pub entries: Vec<MergeEntry>,
    pub added: usize,
}

/// Returns a shortest common supersequence per pool. No record is removed on content equality.
/// Matching entries reference both inputs; callers preserve current edits and deletion tombstones.
pub fn merge_plan(existing: &[NormalizedPull], incoming: &[NormalizedPull]) -> Result<MergePlan> {
    ensure!(
        existing.len() <= MAX_PULLS && incoming.len() <= MAX_PULLS,
        "抽卡合并超过数量限制"
    );
    let old_ids = collect_ids(existing)?;
    let new_ids = collect_ids(incoming)?;
    let mut reserved = HashSet::new();
    for (key, &old_index) in &old_ids {
        if let Some(&new_index) = new_ids.get(key) {
            ensure!(
                existing[old_index].same_content(&incoming[new_index])
                    && existing[old_index].compatible_timezone(&incoming[new_index]),
                "相同抽取 ID 的内容或时区冲突"
            );
            reserved.insert(*key);
        }
    }
    let matches = |a: usize, b: usize| {
        let a = &existing[a];
        let b = &incoming[b];
        if !a.same_content(b) || !a.compatible_timezone(b) {
            return false;
        }
        match (a.external_key(), b.external_key()) {
            (Some(x), Some(y)) => x == y,
            (Some(x), None) | (None, Some(x)) => !reserved.contains(&x),
            (None, None) => true,
        }
    };
    let mut entries = Vec::with_capacity(existing.len() + incoming.len());
    let mut budget = ALIGNMENT_CELLS;
    for pool in 1..=13 {
        let a: Vec<_> = existing
            .iter()
            .enumerate()
            .filter_map(|(i, p)| (p.pool_id == pool).then_some(i))
            .collect();
        let b: Vec<_> = incoming
            .iter()
            .enumerate()
            .filter_map(|(i, p)| (p.pool_id == pool).then_some(i))
            .collect();
        align_pool(
            &a,
            &b,
            existing,
            incoming,
            &matches,
            true,
            &mut budget,
            &mut entries,
        )?;
    }
    let matched_ids: HashSet<_> = entries
        .iter()
        .filter_map(|entry| {
            entry.existing.zip(entry.incoming).and_then(|(a, b)| {
                (existing[a].external_key() == incoming[b].external_key())
                    .then(|| existing[a].external_key())
                    .flatten()
            })
        })
        .collect();
    ensure!(
        reserved.is_subset(&matched_ids),
        "抽取 ID 的列表顺序冲突，未自动合并"
    );
    let added = entries
        .iter()
        .filter(|entry| entry.existing.is_none())
        .count();
    Ok(MergePlan { entries, added })
}

/// Match against every retained source alias, rather than choosing a single format's ID.
/// Known aliases are mandatory anchors; unknown IDs may claim an unmapped namespace only.
pub fn merge_plan_with_aliases(
    existing: &[NormalizedPull],
    incoming: &[NormalizedPull],
    aliases: &[Vec<(String, String)>],
) -> Result<MergePlan> {
    merge_plan_with_aliases_and_local_anchors(
        existing,
        incoming,
        aliases,
        &vec![None; incoming.len()],
    )
}

/// Repository-verified local references provide additional exact row anchors.
/// This is a pure alignment primitive; callers must validate ownership and current hashes first.
pub fn merge_plan_with_aliases_and_local_anchors(
    existing: &[NormalizedPull],
    incoming: &[NormalizedPull],
    aliases: &[Vec<(String, String)>],
    local_anchors: &[Option<usize>],
) -> Result<MergePlan> {
    ensure!(
        local_anchors.len() == incoming.len(),
        "本地抽卡引用数量无效"
    );
    ensure!(
        existing.len() <= MAX_PULLS
            && incoming.len() <= MAX_PULLS
            && aliases.len() == existing.len(),
        "抽卡合并快照或别名数量无效"
    );
    collect_ids(incoming)?;
    let mut owners = HashMap::new();
    let mut by_namespace = Vec::with_capacity(existing.len());
    for (index, pull) in existing.iter().enumerate() {
        pull.validate()?;
        let mut row = HashMap::new();
        for (namespace, id) in aliases[index]
            .iter()
            .map(|(ns, id)| (ns.as_str(), id.as_str()))
            .chain(pull.external_key())
        {
            ensure!(
                row.insert(namespace, id).is_none_or(|old| old == id),
                "同一记录存在冲突来源 ID"
            );
            ensure!(
                owners
                    .insert((namespace, id), index)
                    .is_none_or(|old| old == index),
                "不同记录占用了同一来源 ID"
            );
        }
        by_namespace.push(row);
    }
    let mut reserved = HashMap::new();
    let mut incoming_owner = HashMap::new();
    for (new, old) in local_anchors
        .iter()
        .enumerate()
        .filter_map(|(new, old)| old.map(|old| (new, old)))
    {
        ensure!(
            old < existing.len()
                && existing[old].same_content(&incoming[new])
                && existing[old].compatible_timezone(&incoming[new]),
            "本地抽卡引用匹配视图无效"
        );
        ensure!(
            reserved.insert(old, new).is_none(),
            "同一文件重复引用本地抽卡记录"
        );
        incoming_owner.insert(new, old);
    }
    for (index, pull) in incoming.iter().enumerate() {
        if let Some(old) = pull
            .external_key()
            .and_then(|key| owners.get(&key))
            .copied()
        {
            ensure!(
                existing[old].same_content(pull) && existing[old].compatible_timezone(pull),
                "相同抽取 ID 的内容或时区冲突"
            );
            ensure!(
                reserved
                    .insert(old, index)
                    .is_none_or(|previous| previous == index),
                "同一文件的多个来源 ID 指向同一原始抽取，请核对重复导出"
            );
            incoming_owner.insert(index, old);
        }
    }
    let matches = |a: usize, b: usize| {
        if !existing[a].same_content(&incoming[b]) || !existing[a].compatible_timezone(&incoming[b])
        {
            return false;
        }
        if reserved.get(&a).is_some_and(|index| *index != b)
            || incoming_owner.get(&b).is_some_and(|index| *index != a)
        {
            return false;
        }
        incoming[b]
            .external_key()
            .is_none_or(|(ns, id)| by_namespace[a].get(ns).is_none_or(|old| *old == id))
    };
    let exact_edge_safe = aliases.iter().all(Vec::is_empty)
        && existing
            .iter()
            .chain(incoming)
            .all(|pull| pull.external_key().is_none());
    let mut entries = Vec::with_capacity(existing.len() + incoming.len());
    let mut budget = ALIGNMENT_CELLS;
    for pool in 1..=13 {
        let a: Vec<_> = existing
            .iter()
            .enumerate()
            .filter_map(|(i, p)| (p.pool_id == pool).then_some(i))
            .collect();
        let b: Vec<_> = incoming
            .iter()
            .enumerate()
            .filter_map(|(i, p)| (p.pool_id == pool).then_some(i))
            .collect();
        let b_positions: HashMap<_, _> = b
            .iter()
            .enumerate()
            .map(|(position, index)| (*index, position))
            .collect();
        let (mut left, mut right) = (0, 0);
        for (a_position, &old_index) in a.iter().enumerate() {
            if let Some(&new_index) = reserved.get(&old_index) {
                let b_position = *b_positions
                    .get(&new_index)
                    .context("抽卡来源 ID 跨卡池冲突")?;
                ensure!(b_position >= right, "抽取 ID 的列表顺序冲突，未自动合并");
                align_pool(
                    &a[left..a_position],
                    &b[right..b_position],
                    existing,
                    incoming,
                    &matches,
                    exact_edge_safe,
                    &mut budget,
                    &mut entries,
                )?;
                entries.push(aligned(old_index, new_index));
                left = a_position + 1;
                right = b_position + 1;
            }
        }
        align_pool(
            &a[left..],
            &b[right..],
            existing,
            incoming,
            &matches,
            exact_edge_safe,
            &mut budget,
            &mut entries,
        )?;
    }
    let added = entries
        .iter()
        .filter(|entry| entry.existing.is_none())
        .count();
    Ok(MergePlan { entries, added })
}

fn collect_ids(pulls: &[NormalizedPull]) -> Result<HashMap<(&str, &str), usize>> {
    let mut ids = HashMap::new();
    for (index, pull) in pulls.iter().enumerate() {
        pull.validate()?;
        if let Some(key) = pull.external_key() {
            ensure!(
                ids.insert(key, index).is_none(),
                "同一份记录存在重复抽取 ID，请先核对原文件"
            );
        }
    }
    Ok(ids)
}

fn aligned(a: usize, b: usize) -> MergeEntry {
    MergeEntry {
        existing: Some(a),
        incoming: Some(b),
    }
}
fn old(a: usize) -> MergeEntry {
    MergeEntry {
        existing: Some(a),
        incoming: None,
    }
}
fn new(b: usize) -> MergeEntry {
    MergeEntry {
        existing: None,
        incoming: Some(b),
    }
}

/// Used only for a true equivalence relation (including IDs/TZ), never wildcard compatibility.
#[derive(Clone, PartialEq, Eq, Hash)]
struct MatchToken {
    fingerprint: String,
    external: Option<(String, String)>,
    timezone: Option<i32>,
}

fn exact_tokens(pulls: &[NormalizedPull], indices: &[usize]) -> Result<Vec<MatchToken>> {
    indices
        .iter()
        .map(|&i| {
            let p = &pulls[i];
            Ok(MatchToken {
                fingerprint: p.fingerprint()?,
                external: p
                    .external_key()
                    .map(|(ns, id)| (ns.to_owned(), id.to_owned())),
                timezone: p.timezone_offset_minutes,
            })
        })
        .collect()
}

fn prefix_table(pattern: &[MatchToken]) -> Vec<usize> {
    let mut pi = vec![0; pattern.len()];
    for i in 1..pattern.len() {
        let mut j = pi[i - 1];
        while j > 0 && pattern[i] != pattern[j] {
            j = pi[j - 1];
        }
        if pattern[i] == pattern[j] {
            j += 1;
        }
        pi[i] = j;
    }
    pi
}

/// First full occurrence, or suffix(text)/prefix(pattern) overlap when none exists.
fn kmp(text: &[MatchToken], pattern: &[MatchToken]) -> (Option<usize>, usize) {
    if pattern.is_empty() {
        return (Some(0), 0);
    }
    let pi = prefix_table(pattern);
    let mut j = 0;
    for (i, token) in text.iter().enumerate() {
        while j > 0 && *token != pattern[j] {
            j = pi[j - 1];
        }
        if *token == pattern[j] {
            j += 1;
        }
        if j == pattern.len() {
            return (Some(i + 1 - j), j);
        }
    }
    (None, j)
}

#[allow(clippy::too_many_arguments)]
fn align_pool(
    a: &[usize],
    b: &[usize],
    existing: &[NormalizedPull],
    incoming: &[NormalizedPull],
    matches: &impl Fn(usize, usize) -> bool,
    exact_edge_safe: bool,
    budget: &mut usize,
    output: &mut Vec<MergeEntry>,
) -> Result<()> {
    if a.is_empty() {
        output.extend(b.iter().copied().map(new));
        return Ok(());
    }
    if b.is_empty() {
        output.extend(a.iter().copied().map(old));
        return Ok(());
    }
    if a.len() == b.len() && a.iter().zip(b).all(|(&x, &y)| matches(x, y)) {
        output.extend(a.iter().zip(b).map(|(&x, &y)| aligned(x, y)));
        return Ok(());
    }
    let at = exact_tokens(existing, a)?;
    let bt = exact_tokens(incoming, b)?;
    let (contains_b, ab_overlap) = kmp(&at, &bt);
    if let Some(start) = contains_b.filter(|start| {
        a[*start..*start + b.len()]
            .iter()
            .zip(b)
            .all(|(&x, &y)| matches(x, y))
    }) {
        output.extend(a[..start].iter().copied().map(old));
        output.extend(
            a[start..start + b.len()]
                .iter()
                .zip(b)
                .map(|(&x, &y)| aligned(x, y)),
        );
        output.extend(a[start + b.len()..].iter().copied().map(old));
        return Ok(());
    }
    let (contains_a, ba_overlap) = kmp(&bt, &at);
    if let Some(start) = contains_a.filter(|start| {
        a.iter()
            .zip(&b[*start..*start + a.len()])
            .all(|(&x, &y)| matches(x, y))
    }) {
        output.extend(b[..start].iter().copied().map(new));
        output.extend(
            a.iter()
                .zip(&b[start..start + a.len()])
                .map(|(&x, &y)| aligned(x, y)),
        );
        output.extend(b[start + a.len()..].iter().copied().map(new));
        return Ok(());
    }
    // IDs/TZ enrichments may prevent exact tokens from matching. Content-only tokens
    // propose a full containment, but every pair must pass the complete alias predicate.
    // Covering the entire shorter sequence is optimal; this never guesses a partial overlap.
    if !exact_edge_safe {
        let neutral = |tokens: &[MatchToken]| {
            tokens
                .iter()
                .map(|token| MatchToken {
                    fingerprint: token.fingerprint.clone(),
                    external: None,
                    timezone: None,
                })
                .collect::<Vec<_>>()
        };
        let neutral_a = neutral(&at);
        let neutral_b = neutral(&bt);
        if let Some(start) = kmp(&neutral_a, &neutral_b).0.filter(|start| {
            a[*start..*start + b.len()]
                .iter()
                .zip(b)
                .all(|(&x, &y)| matches(x, y))
        }) {
            output.extend(a[..start].iter().copied().map(old));
            output.extend(
                a[start..start + b.len()]
                    .iter()
                    .zip(b)
                    .map(|(&x, &y)| aligned(x, y)),
            );
            output.extend(a[start + b.len()..].iter().copied().map(old));
            return Ok(());
        }
        if let Some(start) = kmp(&neutral_b, &neutral_a).0.filter(|start| {
            a.iter()
                .zip(&b[*start..*start + a.len()])
                .all(|(&x, &y)| matches(x, y))
        }) {
            output.extend(b[..start].iter().copied().map(new));
            output.extend(
                a.iter()
                    .zip(&b[start..start + a.len()])
                    .map(|(&x, &y)| aligned(x, y)),
            );
            output.extend(b[start + a.len()..].iter().copied().map(new));
            return Ok(());
        }
    }
    // Overlap is only a safe shortcut when the unmatched sides have no further matches.
    // Otherwise an internal alignment may explain more records than one edge overlap.
    let unique_a: HashSet<_> = at.iter().map(|token| &token.fingerprint).collect();
    let unique_b: HashSet<_> = bt.iter().map(|token| &token.fingerprint).collect();
    if unique_a.is_disjoint(&unique_b) {
        merge_disjoint(a, b, existing, incoming, output);
        return Ok(());
    }
    let cells = (a.len() + 1)
        .checked_mul(b.len() + 1)
        .context("抽卡对齐预算超限")?;
    if cells > *budget {
        // A large edge-overlap is accepted only if all cross-side candidate tokens occur
        // within that overlap and carry no ambiguous wildcard IDs or timezones.
        if exact_edge_safe
            && (exact_edge(a, b, &at, &bt, ab_overlap, true, existing, incoming, output)
                || exact_edge(
                    a, b, &at, &bt, ba_overlap, false, existing, incoming, output,
                ))
        {
            return Ok(());
        }
        bail!("抽卡记录的模糊对齐超过预算，请分卡池或缩小导入范围，未丢弃记录");
    }
    *budget -= cells;
    let width = b.len() + 1;
    let mut dp = vec![0u32; cells];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            dp[i * width + j] = if matches(a[i], b[j]) {
                1 + dp[(i + 1) * width + j + 1]
            } else {
                dp[(i + 1) * width + j].max(dp[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if matches(a[i], b[j]) {
            output.push(aligned(a[i], b[j]));
            i += 1;
            j += 1;
        } else if dp[(i + 1) * width + j] > dp[i * width + j + 1]
            || (dp[(i + 1) * width + j] == dp[i * width + j + 1]
                && existing[a[i]].time >= incoming[b[j]].time)
        {
            output.push(old(a[i]));
            i += 1;
        } else {
            output.push(new(b[j]));
            j += 1;
        }
    }
    output.extend(a[i..].iter().copied().map(old));
    output.extend(b[j..].iter().copied().map(new));
    Ok(())
}

fn merge_disjoint(
    a: &[usize],
    b: &[usize],
    existing: &[NormalizedPull],
    incoming: &[NormalizedPull],
    output: &mut Vec<MergeEntry>,
) {
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if existing[a[i]].time >= incoming[b[j]].time {
            output.push(old(a[i]));
            i += 1;
        } else {
            output.push(new(b[j]));
            j += 1;
        }
    }
    output.extend(a[i..].iter().copied().map(old));
    output.extend(b[j..].iter().copied().map(new));
}

#[allow(clippy::too_many_arguments)]
fn exact_edge(
    a: &[usize],
    b: &[usize],
    at: &[MatchToken],
    bt: &[MatchToken],
    overlap: usize,
    forward: bool,
    existing: &[NormalizedPull],
    incoming: &[NormalizedPull],
    output: &mut Vec<MergeEntry>,
) -> bool {
    if overlap == 0 {
        return false;
    }
    // Unknown IDs/TZ on both sides are an equivalence relation too, but mixed metadata
    // permits additional matches that the exact token scan cannot safely rule out.
    let metadata: HashSet<_> = a
        .iter()
        .map(|&i| {
            (
                existing[i].external_id.is_some(),
                existing[i].timezone_offset_minutes,
            )
        })
        .chain(b.iter().map(|&i| {
            (
                incoming[i].external_id.is_some(),
                incoming[i].timezone_offset_minutes,
            )
        }))
        .collect();
    if metadata.len() != 1 {
        return false;
    }
    let (left, right, n) = if forward {
        (at, bt, at.len())
    } else {
        (bt, at, bt.len())
    };
    let left_outer: HashSet<_> = left[..n - overlap].iter().collect();
    let right_all: HashSet<_> = right.iter().collect();
    let right_outer: HashSet<_> = right[overlap..].iter().collect();
    let left_all: HashSet<_> = left.iter().collect();
    if !left_outer.is_disjoint(&right_all) || !right_outer.is_disjoint(&left_all) {
        return false;
    }
    if forward {
        output.extend(a[..a.len() - overlap].iter().copied().map(old));
        output.extend(
            a[a.len() - overlap..]
                .iter()
                .zip(&b[..overlap])
                .map(|(&x, &y)| aligned(x, y)),
        );
        output.extend(b[overlap..].iter().copied().map(new));
    } else {
        output.extend(b[..b.len() - overlap].iter().copied().map(new));
        output.extend(
            a[..overlap]
                .iter()
                .zip(&b[b.len() - overlap..])
                .map(|(&x, &y)| aligned(x, y)),
        );
        output.extend(a[overlap..].iter().copied().map(old));
    }
    true
}

/// Supplement matching metadata only. The caller keeps the immutable origin and provenance ledger.
pub fn merge_metadata(
    existing: &NormalizedPull,
    incoming: &NormalizedPull,
) -> Result<NormalizedPull> {
    existing.validate()?;
    incoming.validate()?;
    ensure!(
        existing.same_content(incoming) && existing.compatible_timezone(incoming),
        "不能合并不同抽取内容或时区"
    );
    if let (Some(a), Some(b)) = (existing.external_key(), incoming.external_key()) {
        ensure!(a == b, "不能合并不同抽取 ID");
    }
    let mut merged = existing.clone();
    if merged.external_id.is_none() {
        merged.external_id = incoming.external_id.clone();
        merged.id_namespace = incoming.id_namespace.clone();
    }
    if merged.timezone_offset_minutes.is_none() {
        merged.timezone_offset_minutes = incoming.timezone_offset_minutes;
    }
    if merged.gacha_id.is_none() {
        merged.gacha_id = incoming.gacha_id.clone();
    }
    Ok(merged)
}
