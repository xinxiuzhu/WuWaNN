use super::*;
use crate::rank::character::model::{CharacterRankMetric, CharacterRankScope, RankReport, RankRow};
use crate::{graphics::panel_icons::PanelUi, rank::character::model::CharacterRankQuery};
use nuono_canvas::Image;
use std::collections::BTreeMap;
use std::path::Path;

#[test]
fn renders_empty_character_rank_card_without_panic() {
    let data = CharacterRankCardData {
        role_id: 1409,
        character_name: "卡提希娅".into(),
        attribute_id: 4,
        scope: CharacterRankScope::Group,
        metric: CharacterRankMetric::Damage,
        page: 1,
        expected_label: Some("共鸣解放·风蚀核爆 期望".into()),
        candidate_count: Some(0),
        avg_score: None,
        avg_expected: None,
        self_prev_gap: None,
        rows: vec![],
        self_row: None,
        issue_summary: None,
    };
    let img = render_character_rank_card_rgba(
        &data,
        None,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
    .unwrap();
    assert_eq!(img.width(), CANVAS_WIDTH);
    assert!(img.height() > 300);
}

#[test]
#[ignore = "手工预览：渲染 ww角色排行（群伤害榜 + 全服评分总榜）高清预览图"]
fn preview_live_character_rank_cards() {
    let catalog = Catalog::bundled().expect("加载目录失败");
    let panel_ui = PanelUi::bundled().expect("加载面板图标集失败");
    let artifact_dir =
        Path::new("/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f");

    let local_res = Path::new("data/wuwann/resources");
    let artwork = std::fs::read(local_res.join("role_pile/role_pile_1409.png"))
        .ok()
        .and_then(|bytes| Image::decode(&bytes).ok());

    let weapon_dir = local_res.join("waves_weapon");
    let avatar_dir = local_res.join("waves_avatar");

    let mut weapon_icons = BTreeMap::new();
    let sig_wid = catalog
        .iter_entries(CatalogKind::Weapon)
        .into_iter()
        .find(|(_, e)| e.name.contains("不屈命定") || e.name.contains("赫奕流明"))
        .map(|(id, _)| id)
        .unwrap_or(21020015);
    let alt_wid = catalog
        .iter_entries(CatalogKind::Weapon)
        .into_iter()
        .find(|(_, e)| e.name.contains("千古洑流"))
        .map(|(id, _)| id)
        .unwrap_or(21020015);
    for wid in [sig_wid, alt_wid] {
        for cand in [
            weapon_dir.join(format!("weapon_{wid}.png")),
            weapon_dir.join(format!("{wid}.png")),
        ] {
            if let Ok(bytes) = std::fs::read(&cand)
                && let Ok(img) = Image::decode(&bytes)
            {
                weapon_icons.insert(wid, img);
                break;
            }
        }
    }

    // 加载官方合鸣套装真图标
    let mut sonata_icons = BTreeMap::new();
    for name in ["愿戴荣光之旅", "啸谷长风", "流云逝尽之空"] {
        if let Some(rgba) = panel_ui.sonata(name)
            && let Ok(img) = Image::from_rgba8(rgba.width(), rgba.height(), rgba.as_raw().to_vec())
        {
            sonata_icons.insert(name.to_owned(), img);
        }
    }

    // 用本地角色头像素材模拟真实群友圆形头像
    let sample_avatar_ids = [
        1409u32, 1304, 1505, 1603, 1205, 1107, 1305, 1506, 1207, 1407, 1607, 1106, 1507, 1306, 1203,
    ];
    let avatar_pool: Vec<Image> = sample_avatar_ids
        .iter()
        .filter_map(|id| {
            let path = avatar_dir.join(format!("role_head_{id}.png"));
            std::fs::read(path)
                .ok()
                .and_then(|b| Image::decode(&b).ok())
        })
        .collect();

    type SampleSpec<'a> = (
        Option<&'a str>,
        &'a str,
        u32,
        u32,
        u32,
        &'a str,
        f64,
        &'a str,
        f64,
    );
    let sample_specs: &[SampleSpec<'_>] = &[
        (
            Some("千秋"),
            "102308639",
            6,
            sig_wid,
            5,
            "愿戴荣光之旅",
            248.6,
            "ACE",
            256_950.0,
        ),
        (
            Some("星落未央"),
            "114820391",
            6,
            sig_wid,
            5,
            "愿戴荣光之旅",
            236.4,
            "SSS",
            251_297.0,
        ),
        (
            Some("风蚀大帝"),
            "108934512",
            6,
            sig_wid,
            3,
            "愿戴荣光之旅",
            228.9,
            "SSS",
            223_329.0,
        ),
        (
            Some("汐汐子"),
            "124072328",
            6,
            sig_wid,
            1,
            "愿戴荣光之旅",
            221.2,
            "SSS",
            214_530.0,
        ),
        (
            Some("今州第一剑"),
            "109381244",
            3,
            sig_wid,
            5,
            "愿戴荣光之旅",
            214.8,
            "SS",
            195_599.0,
        ),
        (
            Some("黎那汐塔游侠"),
            "118293011",
            3,
            sig_wid,
            1,
            "愿戴荣光之旅",
            209.5,
            "SS",
            188_262.0,
        ),
        (
            Some("折枝画师"),
            "105623819",
            2,
            sig_wid,
            1,
            "愿戴荣光之旅",
            204.2,
            "SS",
            179_458.0,
        ),
        (
            Some("黑海岸执事"),
            "112094832",
            2,
            sig_wid,
            1,
            "啸谷长风",
            198.6,
            "SS",
            171_594.0,
        ),
        (
            Some("满链梦中人"),
            "101928374",
            1,
            sig_wid,
            1,
            "愿戴荣光之旅",
            194.1,
            "S",
            160_817.0,
        ),
        (
            Some("长离本命"),
            "129384712",
            0,
            sig_wid,
            1,
            "愿戴荣光之旅",
            238.5,
            "SSS",
            138_420.0,
        ),
        (
            Some("月下独酌"),
            "117263541",
            0,
            sig_wid,
            1,
            "愿戴荣光之旅",
            183.7,
            "S",
            124_890.0,
        ),
        (
            Some("深塔凹分怪"),
            "104829173",
            0,
            alt_wid,
            5,
            "啸谷长风",
            176.2,
            "S",
            114_510.0,
        ),
        (
            Some("声骸永动机"),
            "121938475",
            0,
            alt_wid,
            1,
            "愿戴荣光之旅",
            164.8,
            "A",
            98_340.0,
        ),
        (
            Some("鸣潮咸鱼"),
            "115647382",
            0,
            alt_wid,
            1,
            "流云逝尽之空",
            148.5,
            "B",
            84_900.0,
        ),
    ];

    // 1. 群伤害排行预览（通过群成员列表补全真实群名片/昵称 + 真实头像 + UID + 榜尾本人）
    let group_rows: Vec<RankRow> = sample_specs
        .iter()
        .enumerate()
        .map(
            |(i, &(name, uid, chain, wid, wr, sonata, score, grade, dmg))| RankRow {
                rank: Some(i as i64 + 1),
                uid: Some(uid.into()),
                username: name.map(str::to_owned),
                role_id: Some(1409),
                level: Some(90),
                chain: Some(chain),
                weapon_id: Some(wid),
                weapon_rank: Some(wr),
                sonata: Some(sonata.into()),
                score: Some(score),
                grade: Some(grade.into()),
                expected: Some(dmg),
                expected_name: Some("共鸣解放 · 3剑下落期望伤害".into()),
                ..RankRow::default()
            },
        )
        .collect();

    let self_extra = RankRow {
        rank: Some(27),
        uid: Some("129876543".into()),
        username: Some("路过的漂泊者".into()),
        role_id: Some(1409),
        level: Some(90),
        chain: Some(0),
        weapon_id: Some(alt_wid),
        weapon_rank: Some(1),
        sonata: Some("啸谷长风".into()),
        score: Some(152.4),
        grade: Some("A".into()),
        expected: Some(72_180.0),
        expected_name: Some("共鸣解放 · 3剑下落期望伤害".into()),
        ..RankRow::default()
    };

    let group_report = RankReport {
        query: CharacterRankQuery {
            character: "卡提希娅".into(),
            scope: CharacterRankScope::Group,
            scope_explicit: false,
            metric: CharacterRankMetric::Damage,
            page: 1,
        },
        role_ids: vec![1409],
        rows: group_rows,
        self_row: Some(self_extra),
        candidate_count: Some(34),
        missing_snapshots: 0,
        skipped_count: 0,
        avg_score: Some(192.4),
        avg_expected: Some(154_597.0),
        self_prev_gap: Some(6_420.0),
    };
    let group_data = build_character_rank_card_data(&group_report, &catalog, Some("129876543"));
    let mut group_avatars = BTreeMap::new();
    for (idx, row) in group_data.rows.iter().enumerate() {
        if let Some(img) = avatar_pool.get(idx % avatar_pool.len()) {
            group_avatars.insert(row.avatar_key.clone(), img.clone());
        }
    }
    if let Some(sr) = &group_data.self_row
        && let Some(img) = avatar_pool.last()
    {
        group_avatars.insert(sr.avatar_key.clone(), img.clone());
    }

    let group_rgba = render_character_rank_card_rgba(
        &group_data,
        artwork.as_ref(),
        &weapon_icons,
        &sonata_icons,
        &group_avatars,
    )
    .expect("渲染群角色排行失败");
    let group_out = artifact_dir.join("wuwann_char_rank_group_preview.png");
    group_rgba.save(&group_out).expect("保存群排行预览失败");
    eprintln!(
        "Wrote {} ({}x{})",
        group_out.display(),
        group_rgba.width(),
        group_rgba.height()
    );

    // 2. 全服伤害总榜预览（含区服、武器等级、来源机器人、每行独立期望招式与榜尾本人行）
    let bot_aliases = [
        "诺诺Bot",
        "星声Bot",
        "守岸人助手",
        "黑海岸主机",
        "今州情报站",
        "漂泊者小窝",
        "星声管家",
        "共鸣终端",
    ];
    let global_rows: Vec<RankRow> = sample_specs
        .iter()
        .enumerate()
        .map(
            |(i, &(name, uid, chain, wid, wr, sonata, score, grade, dmg))| RankRow {
                rank: Some(i as i64 + 1),
                uid: Some(uid.into()),
                kuro_name: name.map(str::to_owned),
                alias_name: Some(bot_aliases[i % bot_aliases.len()].into()),
                role_id: Some(1409),
                level: Some(90),
                chain: Some(chain),
                weapon_id: Some(wid),
                weapon_level: Some(90),
                weapon_rank: Some(wr),
                sonata: Some(sonata.into()),
                score: Some(score),
                grade: Some(grade.into()),
                expected: Some(dmg),
                expected_name: Some("共鸣解放·3剑下落".into()),
                ..RankRow::default()
            },
        )
        .collect();
    let global_self = RankRow {
        rank: Some(142),
        uid: Some("109988776".into()),
        kuro_name: Some("诺诺漂泊者".into()),
        alias_name: Some("诺诺Bot".into()),
        role_id: Some(1409),
        level: Some(90),
        chain: Some(2),
        weapon_id: Some(sig_wid),
        weapon_level: Some(90),
        weapon_rank: Some(1),
        sonata: Some("愿戴荣光之旅".into()),
        score: Some(198.4),
        grade: Some("SS".into()),
        expected: Some(168_420.0),
        expected_name: Some("共鸣解放·3剑下落".into()),
        ..RankRow::default()
    };
    let global_report = RankReport {
        query: CharacterRankQuery {
            character: "卡提希娅".into(),
            scope: CharacterRankScope::All,
            scope_explicit: true,
            metric: CharacterRankMetric::Damage,
            page: 1,
        },
        role_ids: vec![1409],
        rows: global_rows,
        self_row: Some(global_self),
        candidate_count: None,
        missing_snapshots: 0,
        skipped_count: 0,
        avg_score: None,
        avg_expected: None,
        self_prev_gap: None,
    };
    let global_data = build_character_rank_card_data(&global_report, &catalog, Some("109988776"));
    let mut global_avatars = BTreeMap::new();
    for (idx, row) in global_data.rows.iter().enumerate() {
        if let Some(img) = avatar_pool.get(idx % avatar_pool.len()) {
            global_avatars.insert(row.avatar_key.clone(), img.clone());
        }
    }
    if let Some(sr) = &global_data.self_row
        && let Some(img) = avatar_pool.first()
    {
        global_avatars.insert(sr.avatar_key.clone(), img.clone());
    }
    let global_rgba = render_character_rank_card_rgba(
        &global_data,
        artwork.as_ref(),
        &weapon_icons,
        &sonata_icons,
        &global_avatars,
    )
    .expect("渲染全服总榜失败");
    let global_out = artifact_dir.join("wuwann_char_rank_global_v2_1200.png");
    global_rgba.save(&global_out).expect("保存总榜预览失败");
    eprintln!(
        "Wrote {} ({}x{})",
        global_out.display(),
        global_rgba.width(),
        global_rgba.height()
    );
}
