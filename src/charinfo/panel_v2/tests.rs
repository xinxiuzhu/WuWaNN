use super::*;
use crate::render::theme::StatGlyph;
use nuono_canvas::{FontBook, Image};
use std::path::Path;

fn load_optional_image(path: impl AsRef<Path>) -> Option<Image> {
    let bytes = std::fs::read(path.as_ref()).ok()?;
    Image::decode(&bytes).ok()
}

#[test]
fn render_cartethyia_v2_preview() -> Result<()> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let gsuid_res = Path::new("/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource");
    let kit_assets = Path::new("/Users/nuono/nuonobot/ww-panel-arc-orbit-kit/assets");

    let sonata_icon =
        load_optional_image(manifest_dir.join("assets/panel_ui/symbols/sonata/愿戴荣光之旅.png"));
    let element_icon = crate::render::theme::element_badge_image(4);

    let (portrait, portrait_is_full_bleed) = if let Ok(env_portrait) =
        std::env::var("WUWANN_PREVIEW_PORTRAIT")
        && !env_portrait.trim().is_empty()
        && let Some(custom) = load_optional_image(env_portrait.trim())
    {
        (Some(custom), true)
    } else if let Some(custom) =
        load_optional_image(kit_assets.join("user-cartethyia-archway.webp"))
    {
        (Some(custom), true)
    } else {
        (
            load_optional_image(gsuid_res.join("role_pile/role_pile_1409.png")),
            false,
        )
    };

    let avatar = load_optional_image(kit_assets.join("qq-avatar-reference.png"))
        .or_else(|| load_optional_image(gsuid_res.join("waves_avatar/role_head_1409.png")));
    let weapon_icon = load_optional_image(gsuid_res.join("waves_weapon/weapon_21020056.png"));

    let echo_icon =
        |id: &str| load_optional_image(gsuid_res.join(format!("phantom/phantom_{id}.png")));
    let chain_icon = |order: u32| {
        load_optional_image(gsuid_res.join(format!("role_detail/chains/1409/chain_{order}.png")))
    };
    let skill_icon =
        |file: &str| load_optional_image(gsuid_res.join(format!("role_detail/skill/1409/{file}")));

    let sample = CharacterPanelData {
        player: PlayerCapsuleInfo {
            nickname: "千秋".to_owned(),
            uid: "102308639".to_owned(),
            region_badge: None,
            union_level: Some(80),
            world_level: Some(8),
            avatar,
        },
        freshness_badge: None,
        character_name: "卡提希娅".to_owned(),
        character_subtitle: "C A R T E T H Y I A".to_owned(),
        level: 90,
        stars: 5,
        attribute_id: 4,
        weapon_type_name: "迅刀".to_owned(),
        portrait,
        portrait_is_full_bleed,
        element_icon,
        stats: vec![
            StatRow {
                label: "生命".to_owned(),
                value: "50,430".to_owned(),
                glyph: StatGlyph::Hp,
                tier: SubstatTier::GradeS,
            },
            StatRow {
                label: "攻击".to_owned(),
                value: "1,064".to_owned(),
                glyph: StatGlyph::Atk,
                tier: SubstatTier::Muted,
            },
            StatRow {
                label: "防御".to_owned(),
                value: "611".to_owned(),
                glyph: StatGlyph::Def,
                tier: SubstatTier::Muted,
            },
            StatRow {
                label: "共鸣效率".to_owned(),
                value: "121.6%".to_owned(),
                glyph: StatGlyph::EnergyRegen,
                tier: SubstatTier::GradeB,
            },
            StatRow {
                label: "偏谐值累积效率".to_owned(),
                value: "100.0%".to_owned(),
                glyph: StatGlyph::TuneEfficiency,
                tier: SubstatTier::Muted,
            },
            StatRow {
                label: "暴击率".to_owned(),
                value: "75.5%".to_owned(),
                glyph: StatGlyph::CritRate,
                tier: SubstatTier::GradeS,
            },
            StatRow {
                label: "暴击伤害".to_owned(),
                value: "276.2%".to_owned(),
                glyph: StatGlyph::CritDmg,
                tier: SubstatTier::GradeS,
            },
            StatRow {
                label: "气动伤害加成".to_owned(),
                value: "30.0%".to_owned(),
                glyph: StatGlyph::ElementDmg,
                tier: SubstatTier::GradeS,
            },
            StatRow {
                label: "治疗效果加成".to_owned(),
                value: "0.0%".to_owned(),
                glyph: StatGlyph::Healing,
                tier: SubstatTier::Muted,
            },
        ],
        weapon: WeaponPanelInfo {
            name: "不屈命定之冠".to_owned(),
            level: 90,
            max_level: 90,
            stars: 5,
            refinement: 1,
            main_stat_label: "攻击".to_owned(),
            main_stat_value: "412".to_owned(),
            sub_stat_label: "生命".to_owned(),
            sub_stat_value: "72.2%".to_owned(),
            icon: weapon_icon,
        },
        echo_total_score: 179.27,
        echo_total_grade: "S".to_owned(),
        echo_sets: vec![EchoSetBadge {
            label: "愿戴荣光之旅 ×5".to_owned(),
            icon: sonata_icon.clone(),
        }],
        echo_summary_stats: vec![
            EchoSummaryStat {
                label: "生命".to_owned(),
                value: "21,393".to_owned(),
                tier: SubstatTier::GradeS,
            },
            EchoSummaryStat {
                label: "攻击".to_owned(),
                value: "340".to_owned(),
                tier: SubstatTier::Muted,
            },
            EchoSummaryStat {
                label: "防御".to_owned(),
                value: "0".to_owned(),
                tier: SubstatTier::Muted,
            },
            EchoSummaryStat {
                label: "共鸣效率".to_owned(),
                value: "21.6%".to_owned(),
                tier: SubstatTier::GradeB,
            },
            EchoSummaryStat {
                label: "暴击率".to_owned(),
                value: "62.5%".to_owned(),
                tier: SubstatTier::GradeS,
            },
            EchoSummaryStat {
                label: "暴击伤害".to_owned(),
                value: "126.2%".to_owned(),
                tier: SubstatTier::GradeS,
            },
            EchoSummaryStat {
                label: "气动加成".to_owned(),
                value: "30.0%".to_owned(),
                tier: SubstatTier::GradeS,
            },
            EchoSummaryStat {
                label: "治疗加成".to_owned(),
                value: "0.0%".to_owned(),
                tier: SubstatTier::Muted,
            },
            EchoSummaryStat {
                label: "普攻加成".to_owned(),
                value: "36.0%".to_owned(),
                tier: SubstatTier::GradeA,
            },
            EchoSummaryStat {
                label: "重击加成".to_owned(),
                value: "0.0%".to_owned(),
                tier: SubstatTier::Muted,
            },
            EchoSummaryStat {
                label: "技能伤害".to_owned(),
                value: "7.1%".to_owned(),
                tier: SubstatTier::Muted,
            },
            EchoSummaryStat {
                label: "解放伤害".to_owned(),
                value: "10.1%".to_owned(),
                tier: SubstatTier::GradeB,
            },
        ],
        echoes: vec![
            EchoCardData {
                name: "芙露德莉斯".to_owned(),
                cost: 4,
                level: 25,
                score: 39.79,
                grade: "SS".to_owned(),
                main_stats: vec![
                    EchoStatItem {
                        label: "暴击伤害".to_owned(),
                        value: "44.0%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "攻击".to_owned(),
                        value: "150".to_owned(),
                        tier: SubstatTier::Muted,
                        max_roll: false,
                    },
                ],
                sub_stats: vec![
                    EchoStatItem {
                        label: "普攻加成".to_owned(),
                        value: "9.4%".to_owned(),
                        tier: SubstatTier::GradeA,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "暴击伤害".to_owned(),
                        value: "17.4%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "生命".to_owned(),
                        value: "430".to_owned(),
                        tier: SubstatTier::GradeB,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "暴击率".to_owned(),
                        value: "6.9%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "生命".to_owned(),
                        value: "9.4%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                ],
                icon: echo_icon("6000106"),
                sonata_icon: sonata_icon.clone(),
            },
            EchoCardData {
                name: "梦魇·凯尔匹".to_owned(),
                cost: 4,
                level: 25,
                score: 34.37,
                grade: "A".to_owned(),
                main_stats: vec![
                    EchoStatItem {
                        label: "暴击率".to_owned(),
                        value: "22.0%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "攻击".to_owned(),
                        value: "150".to_owned(),
                        tier: SubstatTier::Muted,
                        max_roll: false,
                    },
                ],
                sub_stats: vec![
                    EchoStatItem {
                        label: "普攻加成".to_owned(),
                        value: "10.1%".to_owned(),
                        tier: SubstatTier::GradeA,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "生命".to_owned(),
                        value: "430".to_owned(),
                        tier: SubstatTier::GradeB,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "暴击率".to_owned(),
                        value: "6.9%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "暴击伤害".to_owned(),
                        value: "18.6%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "技能伤害".to_owned(),
                        value: "7.1%".to_owned(),
                        tier: SubstatTier::Muted,
                        max_roll: false,
                    },
                ],
                icon: echo_icon("6000113"),
                sonata_icon: sonata_icon.clone(),
            },
            EchoCardData {
                name: "慈悲节使".to_owned(),
                cost: 1,
                level: 25,
                score: 33.23,
                grade: "A".to_owned(),
                main_stats: vec![
                    EchoStatItem {
                        label: "生命".to_owned(),
                        value: "22.8%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "生命".to_owned(),
                        value: "2,280".to_owned(),
                        tier: SubstatTier::Muted,
                        max_roll: false,
                    },
                ],
                sub_stats: vec![
                    EchoStatItem {
                        label: "暴击伤害".to_owned(),
                        value: "17.4%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "普攻加成".to_owned(),
                        value: "7.1%".to_owned(),
                        tier: SubstatTier::GradeA,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "攻击".to_owned(),
                        value: "40".to_owned(),
                        tier: SubstatTier::Muted,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "共鸣效率".to_owned(),
                        value: "12.4%".to_owned(),
                        tier: SubstatTier::GradeB,
                        max_roll: true,
                    },
                    EchoStatItem {
                        label: "暴击率".to_owned(),
                        value: "9.3%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                ],
                icon: echo_icon("6000100"),
                sonata_icon: sonata_icon.clone(),
            },
            EchoCardData {
                name: "小翼龙·冷凝".to_owned(),
                cost: 1,
                level: 25,
                score: 38.65,
                grade: "S".to_owned(),
                main_stats: vec![
                    EchoStatItem {
                        label: "生命".to_owned(),
                        value: "22.8%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "生命".to_owned(),
                        value: "2,280".to_owned(),
                        tier: SubstatTier::Muted,
                        max_roll: false,
                    },
                ],
                sub_stats: vec![
                    EchoStatItem {
                        label: "生命".to_owned(),
                        value: "540".to_owned(),
                        tier: SubstatTier::GradeB,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "暴击率".to_owned(),
                        value: "9.9%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "暴击伤害".to_owned(),
                        value: "13.8%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "解放伤害".to_owned(),
                        value: "10.1%".to_owned(),
                        tier: SubstatTier::GradeB,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "生命".to_owned(),
                        value: "7.9%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                ],
                icon: echo_icon("6000103"),
                sonata_icon: sonata_icon.clone(),
            },
            EchoCardData {
                name: "苦信者的作俑".to_owned(),
                cost: 1,
                level: 25,
                score: 33.23,
                grade: "A".to_owned(),
                main_stats: vec![
                    EchoStatItem {
                        label: "生命".to_owned(),
                        value: "22.8%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "生命".to_owned(),
                        value: "2,280".to_owned(),
                        tier: SubstatTier::Muted,
                        max_roll: false,
                    },
                ],
                sub_stats: vec![
                    EchoStatItem {
                        label: "暴击率".to_owned(),
                        value: "7.5%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "普攻加成".to_owned(),
                        value: "9.4%".to_owned(),
                        tier: SubstatTier::GradeA,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "共鸣效率".to_owned(),
                        value: "9.2%".to_owned(),
                        tier: SubstatTier::GradeB,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "暴击伤害".to_owned(),
                        value: "15.0%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "生命".to_owned(),
                        value: "470".to_owned(),
                        tier: SubstatTier::GradeB,
                        max_roll: false,
                    },
                ],
                icon: echo_icon("6000110"),
                sonata_icon,
            },
        ],
        chains: vec![
            ChainNodeData {
                order: 1,
                name: "因命运\n戴上冠冕".to_owned(),
                unlocked: true,
                icon: chain_icon(1),
            },
            ChainNodeData {
                order: 2,
                name: "听风潮\n斩断利刃".to_owned(),
                unlocked: true,
                icon: chain_icon(2),
            },
            ChainNodeData {
                order: 3,
                name: "以自身\n束悬高塔".to_owned(),
                unlocked: true,
                icon: chain_icon(3),
            },
            ChainNodeData {
                order: 4,
                name: "为救赎倾覆牺牲".to_owned(),
                unlocked: false,
                icon: chain_icon(4),
            },
            ChainNodeData {
                order: 5,
                name: "以希望重塑未来".to_owned(),
                unlocked: false,
                icon: chain_icon(5),
            },
            ChainNodeData {
                order: 6,
                name: "为自由献上一切".to_owned(),
                unlocked: false,
                icon: chain_icon(6),
            },
        ],
        core_skills: vec![
            SkillNodeData {
                category: "常态攻击".to_owned(),
                level: Some(10),
                unlocked: true,
                icon: skill_icon("skill_以剑奉读此身.png"),
            },
            SkillNodeData {
                category: "共鸣技能".to_owned(),
                level: Some(10),
                unlocked: true,
                icon: skill_icon("skill_此剑以人之名.png"),
            },
            SkillNodeData {
                category: "共鸣回路".to_owned(),
                level: Some(10),
                unlocked: true,
                icon: skill_icon("skill_暴风雨.png"),
            },
            SkillNodeData {
                category: "共鸣解放".to_owned(),
                level: Some(10),
                unlocked: true,
                icon: skill_icon("skill_听风潮为你祝颂.png"),
            },
            SkillNodeData {
                category: "变奏技能".to_owned(),
                level: Some(10),
                unlocked: true,
                icon: skill_icon("skill_此剑，为潮水的过去.png"),
            },
        ],
        inherent_skills: vec![
            SkillNodeData {
                category: "以心织就颂愿".to_owned(),
                level: None,
                unlocked: true,
                icon: skill_icon("skill_以心织就颂愿.png"),
            },
            SkillNodeData {
                category: "以风刻痕留蚀".to_owned(),
                level: None,
                unlocked: true,
                icon: skill_icon("skill_以风刻痕留蚀.png"),
            },
        ],
        damage_rows: vec![
            DamageRowData {
                label: "小卡普攻3段".to_owned(),
                crit_value: 51_638,
                expected_value: 46_861,
                highlight: false,
            },
            DamageRowData {
                label: "小卡普攻4段".to_owned(),
                crit_value: 45_545,
                expected_value: 41_332,
                highlight: false,
            },
            DamageRowData {
                label: "小卡重击".to_owned(),
                crit_value: 37_642,
                expected_value: 34_160,
                highlight: false,
            },
            DamageRowData {
                label: "小卡空中攻击".to_owned(),
                crit_value: 34_083,
                expected_value: 30_931,
                highlight: false,
            },
            DamageRowData {
                label: "3剑下落".to_owned(),
                crit_value: 204_319,
                expected_value: 185_419,
                highlight: false,
            },
            DamageRowData {
                label: "小卡共鸣技能".to_owned(),
                crit_value: 59_379,
                expected_value: 53_887,
                highlight: false,
            },
            DamageRowData {
                label: "r2".to_owned(),
                crit_value: 828_985,
                expected_value: 740_734,
                highlight: true,
            },
            DamageRowData {
                label: "风主01/r2".to_owned(),
                crit_value: 923_164,
                expected_value: 824_887,
                highlight: true,
            },
        ],
        damage_note: "当前按默认配队与毕业手法估算，实际伤害取决于队伍、敌人及触发条件。"
            .to_owned(),
        ranking: Some(RankingStripData {
            score_rank: "7,353".to_owned(),
            damage_rank: "16,615".to_owned(),
        }),
    };

    let canvas = if let Ok(font_files) = std::env::var("WUWANN_PREVIEW_FONT_FILES")
        && !font_files.trim().is_empty()
    {
        let mut custom_fonts = FontBook::new();
        for raw in font_files.split(',') {
            let p = Path::new(raw.trim());
            if p.exists() {
                custom_fonts.load_file(p)?;
            }
        }
        if let Ok(family) = std::env::var("WUWANN_PREVIEW_FONT_FAMILY")
            && !family.trim().is_empty()
        {
            custom_fonts.set_default_family(family.trim());
        }
        render_character_panel_v2_with_fonts(&sample, &custom_fonts)?
    } else if let Ok(font_dir) = std::env::var("WUWANN_PREVIEW_FONT_DIR")
        && !font_dir.trim().is_empty()
    {
        let dir = Path::new(&font_dir);
        let mut custom_fonts = FontBook::new();
        for file in [
            "MiSans-Demibold.ttf",
            "MiSans-Semibold.ttf",
            "MiSans-Bold.ttf",
        ] {
            let p = dir.join(file);
            if p.exists() {
                custom_fonts.load_file(&p)?;
            }
        }
        custom_fonts.set_default_family("MiSans");
        render_character_panel_v2_with_fonts(&sample, &custom_fonts)?
    } else {
        render_character_panel_v2(&sample)?
    };
    let png = canvas.encode_png()?;
    assert!(!png.is_empty());
    assert_eq!(canvas.width(), CANVAS_WIDTH);

    if let Ok(out_path) = std::env::var("WUWANN_PREVIEW_OUT")
        && !out_path.trim().is_empty()
    {
        std::fs::write(out_path, &png)?;
    }
    Ok(())
}

#[tokio::test]
async fn db_panel_without_inherent_skills_falls_back_to_catalog_nodes_and_icons() -> Result<()> {
    use std::sync::Arc;

    let catalog = crate::catalog::Catalog::bundled()?;
    let combat = crate::charinfo::combat::CombatArchive::from_catalog(&catalog)?;
    let scoring = crate::charinfo::scoring::ScoringArchive::bundled(&catalog)?;
    let nodes = crate::graphics::panel_icons::inherent_skill_nodes(&catalog, 1311);
    assert_eq!(
        nodes,
        vec![(4, "循流引兴替".to_owned()), (5, "信步拾清欢".to_owned())]
    );

    let root = std::env::temp_dir().join(format!(
        "wuwann-inherent-skill-test-{}",
        uuid::Uuid::new_v4()
    ));
    let assets = nuono_plugin::PluginAssets::new(&root, nuono_plugin::PluginHttpClient::new());
    let sample_png = crate::graphics::encode_png(image::RgbaImage::from_pixel(
        32,
        32,
        image::Rgba([255, 255, 255, 255]),
    ))?;
    for (tree_id, _) in &nodes {
        assets
            .replace(format!("resources/skill/1311/{tree_id}.png"), &sample_png)
            .await?;
    }

    let make_detail = |level: u32, breach: u32| -> crate::charinfo::model::CharacterDetail {
        serde_json::from_value(serde_json::json!({
            "role": {
                "roleId": 1311,
                "roleName": "心",
                "starLevel": 5,
                "attributeId": 3,
                "attributeName": "导电",
                "weaponTypeId": 4,
                "weaponTypeName": "音感仪",
                "level": level,
                "breach": breach
            },
            "level": level,
            "weaponData": {
                "weapon": {
                    "weaponId": 21050016,
                    "weaponName": "玉阙玄华",
                    "weaponType": 4,
                    "weaponStarLevel": 5
                },
                "level": 90,
                "breach": 6,
                "resonLevel": 1
            },
            "chainList": [],
            "skillList": [],
            "phantomData": null
        }))
        .unwrap()
    };

    let tasks = Arc::new(nuono_plugin::PluginTaskScope::new("inherent-skill-test"));
    let ui = crate::graphics::panel_icons::PanelUi::bundled()?;
    let detail_lv90 = make_detail(90, 6);
    let icons = crate::graphics::panel_icons::PanelIcons::prepare(
        Some(assets),
        tasks.clone(),
        ui,
        catalog.clone(),
        &detail_lv90,
    )
    .await?;

    let snapshot_lv90 = crate::database::CharacterSnapshot {
        detail: detail_lv90,
        source: crate::database::PanelDataSource::KuroApi,
        revision: 1,
        refresh_revision: 1,
        resource_version: "test".into(),
        checked_at: chrono::Utc::now(),
        changed_at: chrono::Utc::now(),
    };
    let proj_lv90 =
        crate::charinfo::card::PanelProjection::calculate(&combat, &scoring, &snapshot_lv90.detail);
    let data_lv90 = CharacterPanelData::from_live(&LivePanelInput {
        uid: "102308639",
        player_nickname: None,
        player_avatar: None,
        player_union_level: Some(80),
        player_world_level: Some(8),
        snapshot: &snapshot_lv90,
        projection: &proj_lv90,
        damage_items: &[],
        personal_rank: None,
        portrait: None,
        portrait_is_full_bleed: false,
        freshly_refreshed: true,
        icons: &icons,
        catalog: &catalog,
    });
    assert_eq!(data_lv90.inherent_skills.len(), 2);
    assert_eq!(data_lv90.inherent_skills[0].category, "循流引兴替");
    assert_eq!(data_lv90.inherent_skills[1].category, "信步拾清欢");
    assert!(
        data_lv90
            .inherent_skills
            .iter()
            .all(|s| s.unlocked && s.icon.is_some())
    );

    let snapshot_lv50 = crate::database::CharacterSnapshot {
        detail: make_detail(50, 2),
        ..snapshot_lv90.clone()
    };
    let proj_lv50 =
        crate::charinfo::card::PanelProjection::calculate(&combat, &scoring, &snapshot_lv50.detail);
    let data_lv50 = CharacterPanelData::from_live(&LivePanelInput {
        uid: "102308639",
        player_nickname: None,
        player_avatar: None,
        player_union_level: None,
        player_world_level: None,
        snapshot: &snapshot_lv50,
        projection: &proj_lv50,
        damage_items: &[],
        personal_rank: None,
        portrait: None,
        portrait_is_full_bleed: false,
        freshly_refreshed: true,
        icons: &icons,
        catalog: &catalog,
    });
    assert_eq!(
        data_lv50
            .inherent_skills
            .iter()
            .map(|s| s.unlocked)
            .collect::<Vec<_>>(),
        vec![true, false]
    );

    tasks.shutdown().await;
    let _ = tokio::fs::remove_dir_all(root).await;
    Ok(())
}

#[test]
fn render_element_silk_panel_previews() -> Result<()> {
    let changli_out = std::env::var("WUWANN_CHANGLI_SILK_OUT").ok();
    let six_out = std::env::var("WUWANN_SIX_ELEMENTS_OUT").ok();
    if changli_out.as_deref().unwrap_or("").trim().is_empty()
        && six_out.as_deref().unwrap_or("").trim().is_empty()
    {
        return Ok(());
    }

    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let gsuid_res = Path::new("/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource");

    let sonata_icon =
        load_optional_image(manifest_dir.join("assets/panel_ui/symbols/sonata/熔山裂谷.png"));
    let element_icon = crate::render::theme::element_badge_image(2);
    let portrait = load_optional_image(gsuid_res.join("role_pile/role_pile_1205.png"));
    let avatar = load_optional_image(gsuid_res.join("waves_avatar/role_head_1205.png"));
    let weapon_icon = load_optional_image(gsuid_res.join("waves_weapon/weapon_21020016.png"));

    let echo_icon =
        |id: &str| load_optional_image(gsuid_res.join(format!("phantom/phantom_{id}.png")));
    let chain_icon = |order: u32| {
        load_optional_image(gsuid_res.join(format!("role_detail/chains/1205/chain_{order}.png")))
    };
    let skill_icon =
        |file: &str| load_optional_image(gsuid_res.join(format!("role_detail/skill/1205/{file}")));

    let sample = CharacterPanelData {
        player: PlayerCapsuleInfo {
            nickname: "荧惑".to_owned(),
            uid: "102308639".to_owned(),
            region_badge: None,
            union_level: Some(80),
            world_level: Some(8),
            avatar,
        },
        freshness_badge: Some(PanelFreshnessBadge {
            freshly_refreshed: true,
            label: "实时刷新 · 13:05".to_owned(),
        }),
        character_name: "长离".to_owned(),
        character_subtitle: "C H A N G   L I".to_owned(),
        level: 90,
        stars: 5,
        attribute_id: 2,
        weapon_type_name: "迅刀".to_owned(),
        portrait,
        portrait_is_full_bleed: false,
        element_icon,
        stats: vec![
            StatRow {
                label: "生命".to_owned(),
                value: "14,965".to_owned(),
                glyph: StatGlyph::Hp,
                tier: SubstatTier::Muted,
            },
            StatRow {
                label: "攻击".to_owned(),
                value: "2,418".to_owned(),
                glyph: StatGlyph::Atk,
                tier: SubstatTier::GradeS,
            },
            StatRow {
                label: "防御".to_owned(),
                value: "1,158".to_owned(),
                glyph: StatGlyph::Def,
                tier: SubstatTier::Muted,
            },
            StatRow {
                label: "共鸣效率".to_owned(),
                value: "124.8%".to_owned(),
                glyph: StatGlyph::EnergyRegen,
                tier: SubstatTier::GradeB,
            },
            StatRow {
                label: "偏谐值累积效率".to_owned(),
                value: "100.0%".to_owned(),
                glyph: StatGlyph::TuneEfficiency,
                tier: SubstatTier::Muted,
            },
            StatRow {
                label: "暴击率".to_owned(),
                value: "74.2%".to_owned(),
                glyph: StatGlyph::CritRate,
                tier: SubstatTier::GradeS,
            },
            StatRow {
                label: "暴击伤害".to_owned(),
                value: "281.4%".to_owned(),
                glyph: StatGlyph::CritDmg,
                tier: SubstatTier::GradeS,
            },
            StatRow {
                label: "热熔伤害加成".to_owned(),
                value: "70.0%".to_owned(),
                glyph: StatGlyph::ElementDmg,
                tier: SubstatTier::GradeS,
            },
            StatRow {
                label: "共鸣技能伤害加成".to_owned(),
                value: "42.6%".to_owned(),
                glyph: StatGlyph::SkillDmg,
                tier: SubstatTier::GradeA,
            },
        ],
        weapon: WeaponPanelInfo {
            name: "赫奕流明".to_owned(),
            level: 90,
            max_level: 90,
            stars: 5,
            refinement: 1,
            main_stat_label: "攻击".to_owned(),
            main_stat_value: "587".to_owned(),
            sub_stat_label: "暴击伤害".to_owned(),
            sub_stat_value: "48.6%".to_owned(),
            icon: weapon_icon,
        },
        echo_total_score: 192.46,
        echo_total_grade: "SS".to_owned(),
        echo_sets: vec![EchoSetBadge {
            label: "熔山裂谷 ×5".to_owned(),
            icon: sonata_icon.clone(),
        }],
        echo_summary_stats: vec![
            EchoSummaryStat {
                label: "暴击率".to_owned(),
                value: "61.2%".to_owned(),
                tier: SubstatTier::GradeS,
            },
            EchoSummaryStat {
                label: "暴击伤害".to_owned(),
                value: "82.8%".to_owned(),
                tier: SubstatTier::GradeS,
            },
            EchoSummaryStat {
                label: "热熔加成".to_owned(),
                value: "60.0%".to_owned(),
                tier: SubstatTier::GradeS,
            },
            EchoSummaryStat {
                label: "技能伤害".to_owned(),
                value: "42.6%".to_owned(),
                tier: SubstatTier::GradeA,
            },
            EchoSummaryStat {
                label: "攻击".to_owned(),
                value: "67.2%".to_owned(),
                tier: SubstatTier::GradeS,
            },
            EchoSummaryStat {
                label: "小攻击".to_owned(),
                value: "390".to_owned(),
                tier: SubstatTier::GradeB,
            },
            EchoSummaryStat {
                label: "解放伤害".to_owned(),
                value: "18.8%".to_owned(),
                tier: SubstatTier::GradeB,
            },
            EchoSummaryStat {
                label: "共鸣效率".to_owned(),
                value: "24.8%".to_owned(),
                tier: SubstatTier::GradeB,
            },
            EchoSummaryStat {
                label: "普攻加成".to_owned(),
                value: "8.6%".to_owned(),
                tier: SubstatTier::Muted,
            },
            EchoSummaryStat {
                label: "生命".to_owned(),
                value: "4,560".to_owned(),
                tier: SubstatTier::Muted,
            },
            EchoSummaryStat {
                label: "防御".to_owned(),
                value: "7.9%".to_owned(),
                tier: SubstatTier::Muted,
            },
            EchoSummaryStat {
                label: "重击加成".to_owned(),
                value: "6.4%".to_owned(),
                tier: SubstatTier::Muted,
            },
        ],
        echoes: vec![
            EchoCardData {
                name: "梦魇·燎照之骑".to_owned(),
                cost: 4,
                level: 25,
                score: 43.18,
                grade: "SSS".to_owned(),
                main_stats: vec![
                    EchoStatItem {
                        label: "暴击率".to_owned(),
                        value: "22.0%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "攻击".to_owned(),
                        value: "150".to_owned(),
                        tier: SubstatTier::Muted,
                        max_roll: false,
                    },
                ],
                sub_stats: vec![
                    EchoStatItem {
                        label: "暴击率".to_owned(),
                        value: "10.5%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: true,
                    },
                    EchoStatItem {
                        label: "暴击伤害".to_owned(),
                        value: "19.8%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "技能伤害".to_owned(),
                        value: "10.9%".to_owned(),
                        tier: SubstatTier::GradeA,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "攻击".to_owned(),
                        value: "10.1%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "共鸣效率".to_owned(),
                        value: "10.8%".to_owned(),
                        tier: SubstatTier::GradeB,
                        max_roll: false,
                    },
                ],
                icon: echo_icon("6000091"),
                sonata_icon: sonata_icon.clone(),
            },
            EchoCardData {
                name: "暗鬃狼".to_owned(),
                cost: 3,
                level: 25,
                score: 39.64,
                grade: "SS".to_owned(),
                main_stats: vec![
                    EchoStatItem {
                        label: "热熔加成".to_owned(),
                        value: "30.0%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "攻击".to_owned(),
                        value: "100".to_owned(),
                        tier: SubstatTier::Muted,
                        max_roll: false,
                    },
                ],
                sub_stats: vec![
                    EchoStatItem {
                        label: "暴击率".to_owned(),
                        value: "8.7%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "暴击伤害".to_owned(),
                        value: "17.4%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "技能伤害".to_owned(),
                        value: "11.6%".to_owned(),
                        tier: SubstatTier::GradeA,
                        max_roll: true,
                    },
                    EchoStatItem {
                        label: "攻击".to_owned(),
                        value: "7.9%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "防御".to_owned(),
                        value: "7.9%".to_owned(),
                        tier: SubstatTier::Muted,
                        max_roll: false,
                    },
                ],
                icon: echo_icon("390077033"),
                sonata_icon: sonata_icon.clone(),
            },
            EchoCardData {
                name: "绿熔蜥".to_owned(),
                cost: 3,
                level: 25,
                score: 37.82,
                grade: "S".to_owned(),
                main_stats: vec![
                    EchoStatItem {
                        label: "热熔加成".to_owned(),
                        value: "30.0%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "攻击".to_owned(),
                        value: "100".to_owned(),
                        tier: SubstatTier::Muted,
                        max_roll: false,
                    },
                ],
                sub_stats: vec![
                    EchoStatItem {
                        label: "暴击率".to_owned(),
                        value: "7.5%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "暴击伤害".to_owned(),
                        value: "16.2%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "技能伤害".to_owned(),
                        value: "10.1%".to_owned(),
                        tier: SubstatTier::GradeA,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "解放伤害".to_owned(),
                        value: "10.1%".to_owned(),
                        tier: SubstatTier::GradeB,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "普攻加成".to_owned(),
                        value: "8.6%".to_owned(),
                        tier: SubstatTier::Muted,
                        max_roll: false,
                    },
                ],
                icon: echo_icon("390077028"),
                sonata_icon: sonata_icon.clone(),
            },
            EchoCardData {
                name: "火鬃狼".to_owned(),
                cost: 1,
                level: 25,
                score: 36.42,
                grade: "S".to_owned(),
                main_stats: vec![
                    EchoStatItem {
                        label: "攻击".to_owned(),
                        value: "18.0%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "生命".to_owned(),
                        value: "2,280".to_owned(),
                        tier: SubstatTier::Muted,
                        max_roll: false,
                    },
                ],
                sub_stats: vec![
                    EchoStatItem {
                        label: "暴击率".to_owned(),
                        value: "6.9%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "暴击伤害".to_owned(),
                        value: "15.0%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "技能伤害".to_owned(),
                        value: "10.0%".to_owned(),
                        tier: SubstatTier::GradeA,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "共鸣效率".to_owned(),
                        value: "8.4%".to_owned(),
                        tier: SubstatTier::GradeB,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "攻击".to_owned(),
                        value: "40".to_owned(),
                        tier: SubstatTier::GradeB,
                        max_roll: false,
                    },
                ],
                icon: echo_icon("390070100"),
                sonata_icon: sonata_icon.clone(),
            },
            EchoCardData {
                name: "热熔棱镜".to_owned(),
                cost: 1,
                level: 25,
                score: 35.40,
                grade: "A".to_owned(),
                main_stats: vec![
                    EchoStatItem {
                        label: "攻击".to_owned(),
                        value: "18.0%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "生命".to_owned(),
                        value: "2,280".to_owned(),
                        tier: SubstatTier::Muted,
                        max_roll: false,
                    },
                ],
                sub_stats: vec![
                    EchoStatItem {
                        label: "暴击率".to_owned(),
                        value: "5.6%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "暴击伤害".to_owned(),
                        value: "14.4%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "攻击".to_owned(),
                        value: "13.2%".to_owned(),
                        tier: SubstatTier::GradeS,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "解放伤害".to_owned(),
                        value: "8.7%".to_owned(),
                        tier: SubstatTier::GradeB,
                        max_roll: false,
                    },
                    EchoStatItem {
                        label: "重击加成".to_owned(),
                        value: "6.4%".to_owned(),
                        tier: SubstatTier::Muted,
                        max_roll: false,
                    },
                ],
                icon: echo_icon("390077012"),
                sonata_icon,
            },
        ],
        chains: vec![
            ChainNodeData {
                order: 1,
                name: "隐我所思".to_owned(),
                unlocked: true,
                icon: chain_icon(1),
            },
            ChainNodeData {
                order: 2,
                name: "循我所望".to_owned(),
                unlocked: true,
                icon: chain_icon(2),
            },
            ChainNodeData {
                order: 3,
                name: "据我所闻".to_owned(),
                unlocked: false,
                icon: chain_icon(3),
            },
            ChainNodeData {
                order: 4,
                name: "饰我所言".to_owned(),
                unlocked: false,
                icon: chain_icon(4),
            },
            ChainNodeData {
                order: 5,
                name: "舍我所得".to_owned(),
                unlocked: false,
                icon: chain_icon(5),
            },
            ChainNodeData {
                order: 6,
                name: "成我所谋".to_owned(),
                unlocked: false,
                icon: chain_icon(6),
            },
        ],
        core_skills: vec![
            SkillNodeData {
                category: "常态攻击".to_owned(),
                level: Some(10),
                unlocked: true,
                icon: skill_icon("skill_天道持枢.png"),
            },
            SkillNodeData {
                category: "共鸣技能".to_owned(),
                level: Some(10),
                unlocked: true,
                icon: skill_icon("skill_赫羽三相.png"),
            },
            SkillNodeData {
                category: "共鸣回路".to_owned(),
                level: Some(10),
                unlocked: true,
                icon: skill_icon("skill_焚身以火.png"),
            },
            SkillNodeData {
                category: "共鸣解放".to_owned(),
                level: Some(10),
                unlocked: true,
                icon: skill_icon("skill_离火照丹心.png"),
            },
            SkillNodeData {
                category: "变奏技能".to_owned(),
                level: Some(10),
                unlocked: true,
                icon: skill_icon("skill_奇正相生.png"),
            },
        ],
        inherent_skills: vec![
            SkillNodeData {
                category: "潜谋".to_owned(),
                level: None,
                unlocked: true,
                icon: skill_icon("skill_潜谋.png"),
            },
            SkillNodeData {
                category: "散势".to_owned(),
                level: None,
                unlocked: true,
                icon: skill_icon("skill_散势.png"),
            },
        ],
        damage_rows: vec![
            DamageRowData {
                label: "心眼·征 / 冲".to_owned(),
                crit_value: 46_280,
                expected_value: 42_115,
                highlight: false,
            },
            DamageRowData {
                label: "赫羽三相·两段".to_owned(),
                crit_value: 84_920,
                expected_value: 77_277,
                highlight: false,
            },
            DamageRowData {
                label: "焚身以火（满离火重击）".to_owned(),
                crit_value: 148_630,
                expected_value: 135_253,
                highlight: true,
            },
            DamageRowData {
                label: "离火照丹心（共鸣解放）".to_owned(),
                crit_value: 214_850,
                expected_value: 195_514,
                highlight: true,
            },
            DamageRowData {
                label: "常规合轴一轮爆发".to_owned(),
                crit_value: 682_400,
                expected_value: 620_984,
                highlight: true,
            },
        ],
        damage_note: "当前按默认配队与毕业手法估算，实际伤害取决于队伍、敌人及触发条件。"
            .to_owned(),
        ranking: Some(RankingStripData {
            score_rank: "1,284".to_owned(),
            damage_rank: "2,106".to_owned(),
        }),
    };

    let fonts = crate::render::theme::wuwann_font_book();

    if let Some(out) = changli_out.as_deref().filter(|s| !s.trim().is_empty()) {
        let canvas = render_character_panel_v2_with_fonts(&sample, fonts)?;
        std::fs::write(out.trim(), canvas.encode_png()?)?;
    }

    if let Some(out) = six_out.as_deref().filter(|s| !s.trim().is_empty()) {
        use nuono_canvas::{
            Canvas, Color, FitMode, FontWeight, Rect, ResizeFilter, TextAnchor, TextStyle,
        };
        let tile_w = 400_u32;
        let tile_h = 340_u32;
        let mut board = Canvas::new(tile_w * 3, tile_h * 2, Color::from_hex(0x16181C))?;
        let attrs = [
            (1_u32, "冷凝 · Glacio"),
            (2_u32, "热熔 · Fusion"),
            (3_u32, "导电 · Electro"),
            (4_u32, "气动 · Aero"),
            (5_u32, "衍射 · Spectro"),
            (6_u32, "湮灭 · Havoc"),
        ];
        for (idx, &(attr_id, title)) in attrs.iter().enumerate() {
            let col = (idx % 3) as i32;
            let row = (idx / 3) as i32;
            let palette =
                crate::render::theme::ElementPalette::for_character_panel_liquid_glass(attr_id);
            let tone = crate::render::theme::element_silk_tone(attr_id);
            let mut tile =
                crate::render::theme::new_element_silk_canvas_dark(tile_w, tile_h, attr_id)?;
            let card = Rect::new(34.0, 96.0, tile_w as f32 - 68.0, 198.0);
            crate::render::theme::draw_glass_panel(&mut tile, card, 14.0, &palette, true);
            if let Some(icon) = crate::render::theme::element_badge_image(attr_id)
                && let Ok(wm) = icon.resize_fit(132, 132, FitMode::Contain, ResizeFilter::Lanczos3)
            {
                tile.paste_with(
                    &wm,
                    (card.x + (card.width - wm.width() as f32) / 2.0).round() as i32,
                    (card.y + (card.height - wm.height() as f32) / 2.0).round() as i32,
                    0.18,
                    nuono_canvas::BlendMode::SourceOver,
                );
            }
            let _ = crate::render::theme::draw_section_header_on_warm_backdrop(
                &mut tile,
                fonts,
                &palette,
                34.0,
                26.0,
                tile_w as f32 - 68.0,
                palette.name,
                Some(title),
                crate::render::theme::element_badge_image(attr_id).as_ref(),
                true,
            );
            let info = format!(
                "图标取色 #{:02X}{:02X}{:02X} → 丝绸 #{:02X}{:02X}{:02X}",
                tone.icon_color.r,
                tone.icon_color.g,
                tone.icon_color.b,
                tone.mid.r,
                tone.mid.g,
                tone.mid.b,
            );
            tile.draw_text(
                fonts,
                &info,
                card.x + card.width / 2.0,
                card.y + card.height / 2.0,
                &TextStyle::new(16.0, palette.text_primary)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
            board.paste(&tile.into_image(), col * tile_w as i32, row * tile_h as i32);
        }
        std::fs::write(out.trim(), board.encode_png()?)?;
    }

    Ok(())
}

#[test]
fn header_freshness_badge_clears_uid_and_level_divider() -> Result<()> {
    let fonts = crate::render::theme::wuwann_font_book();
    let palette = crate::render::theme::ElementPalette::for_character_panel_liquid_glass(3);
    let mut canvas = crate::render::theme::new_element_silk_canvas_dark(CANVAS_WIDTH, 220, 3)?;
    let player = PlayerCapsuleInfo {
        nickname: "小杨小杨喜气洋洋".to_owned(),
        uid: "106673484".to_owned(),
        region_badge: None,
        union_level: Some(80),
        world_level: Some(8),
        avatar: None,
    };
    let header = crate::render::theme::draw_player_capsule_header_on_warm_backdrop(
        &mut canvas,
        fonts,
        &palette,
        &player,
        MARGIN_X,
        38.0,
        CONTENT_W,
    );
    let div_x = header
        .levels_div_x
        .expect("存在联觉与世界等级时应返回等级分隔线横坐标");

    let label = "缓存 · 01-01 16:53";
    let style = nuono_canvas::TextStyle::new(15.0, palette.text_muted)
        .weight(nuono_canvas::FontWeight::SemiBold)
        .anchor(nuono_canvas::TextAnchor::LeftCenter);
    let label_w = crate::render::theme::FastFontMeasure::measure_fast(fonts, label, &style).width;
    let pill_w = label_w + 34.0;
    let pill_x = header.uid_right + 16.0;
    assert!(
        pill_x + pill_w <= div_x - 16.0,
        "状态胶囊右边界 {} 超出等级分隔线左侧安全区 {}（uid_right={}, pill_w={}, div_x={}）",
        pill_x + pill_w,
        div_x - 16.0,
        header.uid_right,
        pill_w,
        div_x
    );

    if let Ok(out) = std::env::var("WUWANN_HEADER_PREVIEW_OUT")
        && !out.trim().is_empty()
    {
        let sample = CharacterPanelData {
            player,
            freshness_badge: Some(PanelFreshnessBadge {
                freshly_refreshed: false,
                label: label.to_owned(),
            }),
            character_name: "相里要".to_owned(),
            character_subtitle: "X I A N G L I   Y A O".to_owned(),
            level: 90,
            stars: 5,
            attribute_id: 3,
            weapon_type_name: "臂铠".to_owned(),
            portrait: None,
            portrait_is_full_bleed: false,
            element_icon: crate::render::theme::element_badge_image(3),
            stats: vec![],
            weapon: WeaponPanelInfo {
                name: "诸方玄枢".to_owned(),
                level: 90,
                max_level: 90,
                stars: 5,
                refinement: 1,
                main_stat_label: "攻击".to_owned(),
                main_stat_value: "587".to_owned(),
                sub_stat_label: "暴击率".to_owned(),
                sub_stat_value: "24.3%".to_owned(),
                icon: None,
            },
            echo_total_score: 0.0,
            echo_total_grade: "C".to_owned(),
            echo_sets: vec![],
            echo_summary_stats: vec![],
            echoes: vec![],
            chains: vec![],
            core_skills: vec![],
            inherent_skills: vec![],
            damage_rows: vec![],
            damage_note: String::new(),
            ranking: None,
        };
        let full = render_character_panel_v2_with_fonts(&sample, fonts)?;
        let mut header_canvas = nuono_canvas::Canvas::new(CANVAS_WIDTH, 220, nuono_canvas::Color::TRANSPARENT)?;
        header_canvas.paste(&full.into_image(), 0, 0);
        std::fs::write(out.trim(), header_canvas.encode_png()?)?;
    }

    Ok(())
}
