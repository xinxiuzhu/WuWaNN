use super::*;
use crate::catalog::Catalog;
use crate::charinfo::CharacterSummary;
use crate::integrations::kuro::KuroMatrixBuff;
use crate::integrations::kuro::*;
use crate::overview::{CachedRoleGear, OverviewPlayerProfile};
use std::collections::BTreeMap;

#[test]
fn gold_cost_counts_only_five_star_characters_and_chains_excluding_rover() {
    // 6链五星角色 = 1 + 6 = 7 金（不统计武器金数）
    let c6 = MatrixRoleSlot {
        role_id: 1409,
        name: Some("卡提希娅".to_owned()),
        star_level: 5,
        chain: Some(6),
        portrait: None,
    };
    assert_eq!(c6.gold_cost(), 7);
    assert!(c6.is_counted_five_star());

    // 0链五星角色 = 1 金
    let c0 = MatrixRoleSlot {
        role_id: 1505,
        name: Some("守岸人".to_owned()),
        star_level: 5,
        chain: Some(0),
        portrait: None,
    };
    assert_eq!(c0.gold_cost(), 1);
    assert!(c0.is_counted_five_star());

    // 免费主角漂泊者（6链）= 0 金，且不计入限定人数
    let rover = MatrixRoleSlot {
        role_id: 1501,
        name: Some("漂泊者·衍射".to_owned()),
        star_level: 5,
        chain: Some(6),
        portrait: None,
    };
    assert_eq!(rover.gold_cost(), 0);
    assert!(!rover.is_counted_five_star());

    // 常驻五星（如 5 链维里奈、6 链卡卡罗）= 0 金，且不计入限定人数
    let verina = MatrixRoleSlot {
        role_id: 1503,
        name: Some("维里奈".to_owned()),
        star_level: 5,
        chain: Some(5),
        portrait: None,
    };
    assert_eq!(verina.gold_cost(), 0);
    assert!(!verina.is_counted_five_star());

    let calcharo_by_name = MatrixRoleSlot {
        role_id: 0,
        name: Some("卡卡罗".to_owned()),
        star_level: 5,
        chain: Some(6),
        portrait: None,
    };
    assert_eq!(calcharo_by_name.gold_cost(), 0);
    assert!(!calcharo_by_name.is_counted_five_star());

    // 4星角色 = 0 金
    let four_star = MatrixRoleSlot {
        role_id: 1602,
        name: Some("丹瑾".to_owned()),
        star_level: 4,
        chain: Some(6),
        portrait: None,
    };
    assert_eq!(four_star.gold_cost(), 0);
    assert!(!four_star.is_counted_five_star());
}

#[test]
fn renders_locked_and_visitor_matrix_cards_without_panic() {
    let locked_record: KuroMatrixRecord =
        serde_json::from_str(r#"{"isUnlock": false, "reward": 0, "totalReward": 0}"#)
            .expect("parse locked matrix json");
    let catalog = Catalog::bundled().expect("bundled catalog");
    let data = build_matrix_card_data(
        "124072328",
        &locked_record,
        &[],
        &BTreeMap::new(),
        &catalog,
        None,
        false,
        None,
        &BTreeMap::new(),
    );
    let img = render_matrix_card_rgba(&data).expect("render locked card");
    assert_eq!(img.width(), CANVAS_WIDTH);
    assert!(img.height() >= 450);

    let visitor_record = KuroMatrixRecord {
        is_unlock: Some(true),
        mode_details: Some(vec![KuroMatrixMode {
            mode_id: Some(1),
            is_unlock: Some(true),
            has_record: Some(true),
            score: Some(86_420),
            round: Some(8),
            pass_boss: Some(39),
            boss_count: Some(40),
            ..Default::default()
        }]),
        ..Default::default()
    };
    let visitor_data = build_matrix_card_data(
        "124072328",
        &visitor_record,
        &[],
        &BTreeMap::new(),
        &catalog,
        None,
        true,
        None,
        &BTreeMap::new(),
    );
    let visitor_img = render_matrix_card_rgba(&visitor_data).expect("render visitor card");
    assert_eq!(visitor_img.width(), CANVAS_WIDTH);
    assert!(visitor_img.height() >= 450);
    if let Ok(out) = std::env::var("WUWANN_MATRIX_VISITOR_OUT")
        && !out.trim().is_empty()
    {
        visitor_img.save(out.trim()).expect("save visitor preview");
    }
}

#[test]
#[ignore = "手工预览：渲染 8 轮 8 队与 8 轮 12 队奇点扩张单列横条画册"]
fn preview_live_matrix_cards() {
    let brain = "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f";
    let meta_raw = std::fs::read_to_string(format!("{brain}/scratch/slash_endless_meta.json"))
        .expect("read slash_endless_meta.json");
    let meta: serde_json::Value = serde_json::from_str(&meta_raw).expect("parse meta");
    let slash_raw = std::fs::read_to_string(format!("{brain}/scratch/slash_endless_sample.json"))
        .expect("read slash_endless_sample.json");
    let slash_json: serde_json::Value =
        serde_json::from_str(&slash_raw).expect("parse slash_endless_sample.json");

    let mut icon_by_id: BTreeMap<u32, String> = BTreeMap::new();
    if let Some(diffs) = slash_json.get("difficultyList").and_then(|v| v.as_array()) {
        for d in diffs {
            for ch in d
                .get("challengeList")
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
            {
                for half in ch
                    .get("halfList")
                    .and_then(|v| v.as_array())
                    .into_iter()
                    .flatten()
                {
                    for r in half
                        .get("roleList")
                        .and_then(|v| v.as_array())
                        .into_iter()
                        .flatten()
                    {
                        if let (Some(id), Some(url)) = (
                            r.get("roleId").and_then(|v| v.as_u64()),
                            r.get("iconUrl").and_then(|v| v.as_str()),
                        ) {
                            icon_by_id
                                .entry(id as u32)
                                .or_insert_with(|| url.to_owned());
                        }
                    }
                }
            }
        }
    }

    let mut roster = Vec::new();
    let mut all_icons: Vec<(String, u32, String)> = Vec::new();
    let mut role_icon_by_name: BTreeMap<String, String> = BTreeMap::new();
    let mut cached_gear = BTreeMap::new();
    if let Some(arr) = meta.get("roster").and_then(|v| v.as_array()) {
        for item in arr {
            let role_id = item.get("roleId").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let role_name = item
                .get("roleName")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_owned();
            let star_level = item.get("starLevel").and_then(|v| v.as_u64()).unwrap_or(5) as u32;
            let icon_url = icon_by_id.get(&role_id).cloned().unwrap_or_default();
            let chain = item
                .get("chainUnlockNum")
                .and_then(|v| v.as_u64())
                .map(|c| c as u32);
            let mut extra = BTreeMap::new();
            if !icon_url.is_empty() {
                extra.insert(
                    "roleIconUrl".to_owned(),
                    serde_json::Value::String(icon_url.clone()),
                );
                role_icon_by_name.insert(role_name.clone(), icon_url.clone());
                all_icons.push((role_name.clone(), role_id, icon_url));
            }
            if let Some(c) = chain {
                cached_gear.insert(
                    role_id,
                    CachedRoleGear {
                        chain: c.min(6) as u8,
                        weapon_resonance: None,
                    },
                );
            }
            roster.push(CharacterSummary {
                role_id,
                role_name,
                level: 90,
                breach: None,
                star_level,
                attribute_id: 0,
                attribute_name: None,
                weapon_type_id: 0,
                weapon_type_name: None,
                chain_unlock_num: chain,
                extra,
            });
        }
    }

    let matrix_icon_dir = "data/wuwann/resources/matrix";
    let buff_keys = ["local://buff_1", "local://buff_2", "local://buff_3"];
    let mut images = BTreeMap::new();
    for (key, fname) in [
        (buff_keys[0], "1783652642131.png"),
        (buff_keys[1], "1783653328017.png"),
        (buff_keys[2], "1783653097050.png"),
    ] {
        if let Ok(raw) = std::fs::read(format!("{matrix_icon_dir}/{fname}"))
            && let Ok(img) = Image::decode(&raw)
        {
            images.insert(key.to_owned(), img);
        }
    }

    let pick_team = |names: &[&str], offset: usize| -> Vec<String> {
        let mut out = Vec::new();
        for n in names {
            if let Some(u) = role_icon_by_name.get(*n) {
                out.push(u.clone());
            }
        }
        let total = all_icons.len().max(1);
        let mut cursor = offset % total;
        while out.len() < 3 && !all_icons.is_empty() {
            let u = &all_icons[cursor].2;
            if !out.contains(u) {
                out.push(u.clone());
            }
            cursor = (cursor + 1) % total;
        }
        out
    };

    let make_team = |round: u32,
                     score: u64,
                     pass: u32,
                     names: &[&str],
                     offset: usize,
                     buff_idx: usize,
                     buff_name: &str,
                     buff_desc: &str| {
        KuroMatrixTeam {
            score: Some(score),
            round: Some(round),
            pass_boss: Some(pass),
            boss_count: Some(5),
            role_icons: Some(pick_team(names, offset)),
            buffs: Some(vec![KuroMatrixBuff {
                buff_name: Some(buff_name.to_owned()),
                desc: Some(buff_desc.to_owned()),
                buff_icon: Some(buff_keys[buff_idx % buff_keys.len()].to_owned()),
                ..Default::default()
            }]),
            ..Default::default()
        }
    };

    let teams_8 = vec![
        make_team(
            1,
            12_840,
            5,
            &["卡提希娅", "夏空", "守岸人"],
            0,
            0,
            "风蚀超载协议",
            "触发风蚀效应后全队气动伤害加深 40%，共鸣解放无视目标 20% 防御力",
        ),
        make_team(
            2,
            14_620,
            5,
            &["弗洛洛", "坎特蕾拉", "洛可可"],
            3,
            1,
            "湮灭回响矩阵",
            "施放声骸技能时触发矩阵共鸣波，全队湮灭与共鸣技能伤害提升 45%",
        ),
        make_team(
            3,
            16_420,
            5,
            &["赞妮", "菲比", "守岸人"],
            6,
            2,
            "光噪共振增幅",
            "目标处于光噪效应状态下，全队重击与衍射伤害暴击伤害提升 60%",
        ),
        make_team(
            4,
            13_180,
            5,
            &["今汐", "折枝", "维里奈"],
            9,
            0,
            "冷凝晶裂协议",
            "协同攻击命中后叠层，满层时共鸣技能伤害加深 50%，持续 12 秒",
        ),
        make_team(
            5,
            11_940,
            5,
            &["长离", "露帕", "布兰特"],
            12,
            1,
            "热熔连携增幅",
            "切人施放变奏技能后全队热熔伤害提升 35%，共鸣解放冷却缩短 20%",
        ),
        make_team(
            6,
            10_680,
            5,
            &["珂莱塔", "折枝", "守岸人"],
            15,
            2,
            "霜锋共振协议",
            "共鸣技能暴击后无视目标 25% 防御力并额外造成冷凝冲击波伤害",
        ),
        make_team(
            7,
            9_420,
            5,
            &["椿", "散华", "维里奈"],
            18,
            0,
            "暗涌爆发协议",
            "普攻伤害命中目标时叠加易伤标记，最高使全队普攻伤害提升 55%",
        ),
        make_team(
            8,
            7_740,
            4,
            &["忌炎", "莫特斐", "白芷"],
            21,
            1,
            "气动穿云协议",
            "施放共鸣解放后重击伤害提升 48%，且每 2 秒回复全队 6 点共鸣能量",
        ),
    ];
    let record_8 = KuroMatrixRecord {
        is_unlock: Some(true),
        mode_details: Some(vec![KuroMatrixMode {
            mode_id: Some(1),
            is_unlock: Some(true),
            has_record: Some(true),
            score: Some(96_840),
            round: Some(8),
            pass_boss: Some(39),
            boss_count: Some(40),
            teams: Some(teams_8),
            ..Default::default()
        }]),
        ..Default::default()
    };

    let teams_12 = vec![
        make_team(
            1,
            11_420,
            5,
            &["卡提希娅", "夏空", "守岸人"],
            0,
            0,
            "风蚀超载协议",
            "触发风蚀效应后全队气动伤害加深 40%，共鸣解放无视目标 20% 防御力",
        ),
        make_team(
            2,
            12_860,
            5,
            &["弗洛洛", "坎特蕾拉", "散华"],
            3,
            1,
            "湮灭回响矩阵",
            "施放声骸技能时触发矩阵共鸣波，全队湮灭与共鸣技能伤害提升 45%",
        ),
        make_team(
            3,
            15_680,
            5,
            &["赞妮", "菲比", "维里奈"],
            6,
            2,
            "光噪共振增幅",
            "目标处于光噪效应状态下，全队重击与衍射伤害暴击伤害提升 60%",
        ),
        make_team(
            4,
            12_240,
            5,
            &["今汐", "折枝", "守岸人"],
            9,
            0,
            "冷凝晶裂协议",
            "协同攻击命中后叠层，满层时共鸣技能伤害加深 50%，持续 12 秒",
        ),
        make_team(
            5,
            10_960,
            5,
            &["长离", "露帕", "布兰特"],
            12,
            1,
            "热熔连携增幅",
            "切人施放变奏技能后全队热熔伤害提升 35%，共鸣解放冷却缩短 20%",
        ),
        make_team(
            5,
            8_420,
            5,
            &["尤诺", "琳奈", "莫宁"],
            15,
            2,
            "协奏辉光协议",
            "协奏能量充满并切人登场时，全队暴击率提升 20%、攻击力提升 30%",
        ),
        make_team(
            6,
            10_180,
            5,
            &["珂莱塔", "折枝", "白芷"],
            18,
            0,
            "霜锋共振协议",
            "共鸣技能暴击后无视目标 25% 防御力并额外造成冷凝冲击波伤害",
        ),
        make_team(
            6,
            7_640,
            4,
            &["椿", "散华", "维里奈"],
            21,
            1,
            "暗涌爆发协议",
            "普攻伤害命中目标时叠加易伤标记，最高使全队普攻伤害提升 55%",
        ),
        make_team(
            7,
            9_520,
            5,
            &["忌炎", "莫特斐", "守岸人"],
            2,
            2,
            "气动穿云协议",
            "施放共鸣解放后重击伤害提升 48%，且每 2 秒回复全队 6 点共鸣能量",
        ),
        make_team(
            7,
            6_840,
            4,
            &["相里要", "吟霖", "维里奈"],
            5,
            0,
            "导电超频矩阵",
            "共鸣解放伤害提升 50%，命中首领时附加高频导电连锁雷击",
        ),
        make_team(
            8,
            7_420,
            5,
            &["千咲", "爱弥斯", "丹瑾"],
            8,
            1,
            "终焉共振协议",
            "首领进入瘫痪状态期间，全队所有伤害额外加深 65% 并刷新延奏触发",
        ),
        make_team(
            8,
            5_280,
            3,
            &["卡卡罗", "吟霖", "白芷"],
            11,
            2,
            "决胜超载协议",
            "共鸣解放期间全队攻击速度提升 18%，暴击伤害提升 45%",
        ),
    ];
    let record_12 = KuroMatrixRecord {
        is_unlock: Some(true),
        mode_details: Some(vec![KuroMatrixMode {
            mode_id: Some(1),
            is_unlock: Some(true),
            has_record: Some(true),
            score: Some(118_460),
            round: Some(8),
            pass_boss: Some(56),
            boss_count: Some(60),
            teams: Some(teams_12),
            ..Default::default()
        }]),
        ..Default::default()
    };

    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut urls = collect_matrix_asset_urls(&record_8, &roster);
    for u in collect_matrix_asset_urls(&record_12, &roster) {
        if !urls.contains(&u) {
            urls.push(u);
        }
    }
    let urls: Vec<String> = urls.into_iter().filter(|u| u.starts_with("http")).collect();

    let cache_dir = std::path::PathBuf::from(format!("{brain}/scratch/slash_cache"));
    let _ = std::fs::create_dir_all(&cache_dir);
    rt.block_on(async {
        use sha2::{Digest, Sha256};
        let client = reqwest::Client::builder()
            .user_agent("Mozilla/5.0")
            .build()
            .expect("build reqwest client");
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
    });

    let avatar = std::fs::read(format!(
        "{brain}/.user_uploaded/media_1798306993572_f6524114.jpg"
    ))
    .ok()
    .and_then(|bytes| Image::decode(&bytes).ok());

    let profile = OverviewPlayerProfile {
        nickname: Some("Scalian".to_owned()),
        union_level: Some(80),
        world_level: Some(8),
    };
    let catalog = Catalog::bundled().expect("bundled catalog");

    for (record, out_name) in [
        (&record_8, "wuwann_matrix_8round_preview.png"),
        (&record_12, "wuwann_matrix_12team_preview.png"),
    ] {
        let data = build_matrix_card_data(
            "124072328",
            record,
            &roster,
            &cached_gear,
            &catalog,
            Some(&profile),
            false,
            avatar.clone(),
            &images,
        );
        let img = render_matrix_card_rgba(&data).expect("render matrix preview");
        let out_path = format!("{brain}/{out_name}");
        img.save(&out_path).expect("save matrix preview");
        eprintln!("Wrote {out_path} ({}x{})", img.width(), img.height());
    }
}
