//! Immutable public theoretical panels. No UID, player storage or network is used.
//!
//! The original JSON bytes are retained inside the provenance archive rather
//! than installed as player/1/rawData.json. Callers receive an independent clone
//! and must identify it as a theoretical template when rendering or simulating.
use super::model::CharacterDetail;
use crate::catalog::{Catalog, CatalogKind};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

const DATA: &[u8] = include_bytes!("../../assets/panels/theoretical-source-w.json");

#[derive(Deserialize)]
struct Source {
    source_data: String,
}

/// Byte bounds precede parsing; tree bounds precede conversion to business DTOs.
/// Exact immutable hashes also bind object keys, original formatting and order.
fn bounded_json(bytes: &[u8], max_bytes: usize, max_nodes: usize) -> Result<Value> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= max_bytes,
        "极限模板来源超过完整字节预算"
    );
    let value: Value = serde_json::from_slice(bytes).context("极限模板来源 JSON 无效")?;
    let mut pending = vec![(&value, 0usize)];
    let mut nodes = 0usize;
    while let Some((value, depth)) = pending.pop() {
        nodes += 1;
        ensure!(
            nodes <= max_nodes && depth <= 24,
            "极限模板来源结构超过预算"
        );
        match value {
            Value::Array(values) => pending.extend(values.iter().map(|v| (v, depth + 1))),
            Value::Object(values) => pending.extend(values.values().map(|v| (v, depth + 1))),
            _ => {}
        }
    }
    Ok(value)
}

fn decode(catalog: &Catalog) -> Result<BTreeMap<u32, CharacterDetail>> {
    let source: Source = serde_json::from_value(bounded_json(DATA, 2 * 1024 * 1024, 256)?)
        .context("极限模板来源字段无效")?;
    let mut details: Vec<CharacterDetail> = serde_json::from_value(bounded_json(
        source.source_data.as_bytes(),
        2 * 1024 * 1024,
        30_000,
    )?)
    .context("极限模板角色详情无效")?;
    let mut characters = BTreeMap::new();
    for detail in &mut details {
        let summary = detail.role.clone();
        if let Some(entry) = catalog.entry_for(CatalogKind::Character, summary.role_id) {
            ensure!(
                entry.data["attributeId"].as_u64() == Some(u64::from(summary.attribute_id))
                    && entry.data["weaponTypeId"].as_u64()
                        == Some(u64::from(summary.weapon_type_id)),
                "极限模板角色属性或武器类型与目录不一致"
            );
        }
        detail.normalize(&summary)?;
    }
    for detail in details {
        ensure!(
            characters.insert(detail.role.role_id, detail).is_none(),
            "极限模板来源包含重复角色"
        );
    }
    Ok(characters)
}

/// 按候选角色 ID 选出对应的极限模板快照（每次返回独立克隆，不污染玩家数据）。
pub fn character(catalog: &Catalog, ids: &[u32]) -> Result<CharacterDetail> {
    ensure!(
        !ids.is_empty() && ids.len() <= 64 && ids.iter().all(|id| *id > 0),
        "极限模板角色候选无效"
    );
    let selected = ids.iter().copied().collect::<BTreeSet<_>>();
    static CHARACTERS: OnceLock<BTreeMap<u32, CharacterDetail>> = OnceLock::new();
    if CHARACTERS.get().is_none() {
        let characters = decode(catalog)?;
        let _ = CHARACTERS.set(characters);
    }
    let characters = CHARACTERS.get().context("极限模板来源未初始化")?;
    let matching = selected
        .iter()
        .filter_map(|id| characters.get(id))
        .collect::<Vec<_>>();
    ensure!(!matching.is_empty(), "未找到该角色的极限模板，请等待适配");
    ensure!(
        matching.len() == 1,
        "名称对应多个极限模板，请指定明确角色 ID"
    );
    Ok((*matching[0]).clone())
}
