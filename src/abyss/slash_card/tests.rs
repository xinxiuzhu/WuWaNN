use std::collections::BTreeMap;

use super::*;
use crate::{
    catalog::Catalog,
    charinfo::CharacterSummary,
    integrations::kuro::KuroSlashRecord,
    overview::{CachedRoleGear, OverviewPlayerProfile},
};
use sha2::{Digest, Sha256};
use std::path::Path;

#[test]
fn renders_empty_slash_card_without_panic() {
    let catalog = Catalog::bundled().expect("加载目录失败");
    let data = build_slash_card_data(
        "102308639",
        SlashFilter::Regeneration,
        &KuroSlashRecord::default(),
        &[],
        &BTreeMap::new(),
        &catalog,
        None,
        false,
        None,
        &BTreeMap::new(),
    );
    let rgba = render_slash_card_rgba(&data).expect("渲染空海墟卡失败");
    assert_eq!(rgba.width(), CANVAS_WIDTH);
}

#[tokio::test]
#[ignore = "手工预览：拉取真实冥歌海墟与无尽湍渊实测数据并渲染 ww海墟 / ww无尽 双视图"]
async fn preview_live_slash_cards() {
    let artifact_dir =
        Path::new("/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f");
    let raw_json = std::fs::read_to_string(artifact_dir.join("scratch/slash_endless_sample.json"))
        .expect("读取 slash_endless_sample.json 失败");
    let record: KuroSlashRecord =
        serde_json::from_str(&raw_json).expect("解析 KuroSlashRecord 失败");

    let meta_raw = std::fs::read_to_string(artifact_dir.join("scratch/slash_endless_meta.json"))
        .expect("读取 slash_endless_meta.json 失败");
    let meta_val: serde_json::Value =
        serde_json::from_str(&meta_raw).expect("解析 slash_endless_meta.json 失败");

    let cache_dir = artifact_dir.join("scratch/slash_cache");
    let _ = std::fs::create_dir_all(&cache_dir);

    let urls = collect_slash_asset_urls(&record, SlashFilter::Regeneration);
    let client = reqwest::Client::builder()
        .user_agent("Mozilla/5.0")
        .build()
        .expect("构造 HTTP 客户端失败");

    let mut images = BTreeMap::new();
    for url in &urls {
        let digest = Sha256::digest(url.as_bytes());
        let mut hex = String::with_capacity(32);
        for b in &digest[..16] {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        let path = cache_dir.join(format!("{hex}.png"));
        let bytes = if path.exists() {
            std::fs::read(&path).ok()
        } else {
            match client.get(url).send().await {
                Ok(resp) => resp.bytes().await.ok().map(|b| {
                    let _ = std::fs::write(&path, &b);
                    b.to_vec()
                }),
                Err(_) => None,
            }
        };
        if let Some(bytes) = bytes
            && let Ok(img) = Image::decode(&bytes)
        {
            images.insert(url.clone(), img);
        }
    }

    let roster: Vec<CharacterSummary> = meta_val["roster"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|r| CharacterSummary {
            role_id: r["roleId"].as_u64().unwrap_or(0) as u32,
            level: r["level"].as_u64().unwrap_or(90) as u32,
            breach: Some(6),
            role_name: r["roleName"].as_str().unwrap_or("").into(),
            star_level: r["starLevel"].as_u64().unwrap_or(5) as u32,
            attribute_id: 5,
            attribute_name: None,
            weapon_type_id: 2,
            weapon_type_name: None,
            chain_unlock_num: r["chainUnlockNum"].as_u64().map(|v| v as u32),
            extra: BTreeMap::new(),
        })
        .collect();

    // 结合账号实测共鸣链与默认精炼生成演示练度角标
    let cached_gear: BTreeMap<u32, CachedRoleGear> = roster
        .iter()
        .map(|c| {
            let chain = c.chain_unlock_num.unwrap_or(0).min(6) as u8;
            let res = if c.star_level == 4 { 5 } else { 1 };
            (
                c.role_id,
                CachedRoleGear {
                    chain,
                    weapon_resonance: Some(res),
                },
            )
        })
        .collect();

    let avatar =
        std::fs::read(artifact_dir.join(".user_uploaded/media_1798306993572_f6524114.jpg"))
            .ok()
            .and_then(|bytes| Image::decode(&bytes).ok());
    let catalog = Catalog::bundled().expect("加载目录失败");
    let uid = meta_val["uid"].as_str().unwrap_or("124072328");
    let profile = OverviewPlayerProfile {
        nickname: meta_val["nickname"].as_str().map(str::to_owned),
        union_level: meta_val["level"].as_u64().map(|v| v as u32),
        world_level: meta_val["worldLevel"].as_u64().map(|v| v as u32),
    };

    // 1. ww海墟（再生海域全通含无尽湍渊 SSS）
    let regen_data = build_slash_card_data(
        uid,
        SlashFilter::Regeneration,
        &record,
        &roster,
        &cached_gear,
        &catalog,
        Some(&profile),
        false,
        avatar.clone(),
        &images,
    );
    let regen_rgba = render_slash_card_rgba(&regen_data).expect("渲染再生海域失败");
    eprintln!(
        "官方素材·ww海墟(再生海域)尺寸: {}x{}",
        regen_rgba.width(),
        regen_rgba.height()
    );
    regen_rgba
        .save(artifact_dir.join("wuwann_slash_regen_preview.png"))
        .expect("保存再生海域预览失败");

    // 2. ww无尽（无尽湍渊 5,760 SSS 专属超大展柜海报）
    let endless_data = build_slash_card_data(
        uid,
        SlashFilter::Floor(12),
        &record,
        &roster,
        &cached_gear,
        &catalog,
        Some(&profile),
        false,
        avatar,
        &images,
    );
    let endless_rgba = render_slash_card_rgba(&endless_data).expect("渲染无尽湍渊失败");
    eprintln!(
        "官方素材·ww无尽(无尽湍渊)尺寸: {}x{}",
        endless_rgba.width(),
        endless_rgba.height()
    );
    endless_rgba
        .save(artifact_dir.join("wuwann_slash_endless_preview.png"))
        .expect("保存无尽湍渊预览失败");
}
