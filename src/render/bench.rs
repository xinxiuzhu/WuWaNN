//! 核心卡片 Release 渲染性能基准（手工运行，对比优化前后冷启动与稳态平均耗时及产物大小）。

use std::time::Instant;

use chrono::Utc;
use image::RgbaImage;
use nuono_plugin::{ImageOutputFormat, ImageOutputSettings};

use crate::{
    bind::daily_card::{presentation_canvas_direct, render_presentation_with_output},
    charinfo::panel_v2::{
        ChainNodeData, CharacterPanelData, DamageRowData, EchoCardData, EchoStatItem,
        EchoSummaryStat, RankingStripData, SkillNodeData, StatRow, SubstatTier, WeaponPanelInfo,
        render_character_panel_v2,
    },
    database::UserPreferences,
    graphics::{CardAssets, encode_canvas},
    help::{
        HelpEntry, HelpSection,
        card::{build_help_card_data, render_help_card_canvas, render_help_card_with_output},
    },
    integrations::kuro::{
        KuroDailyAccountInfo, KuroDailyInfo, KuroDailyProgress, KuroSlashChallenge,
        KuroSlashDifficulty, KuroSlashHalf, KuroSlashRecord, KuroTowerArea, KuroTowerDifficulty,
        KuroTowerFloor, KuroTowerRecord,
    },
    render::{
        card_primitives::encode_canvas_with_output,
        theme::{PlayerCapsuleInfo, StatGlyph, element_badge_image},
    },
    stamina::presentation::DailyPresentation,
    update::{
        bundled as bundled_update_history,
        card::{render_update_history_canvas, render_update_history_card_with_output},
    },
};

fn sample_daily_presentation() -> DailyPresentation {
    DailyPresentation {
        game_uid: "102308639".to_owned(),
        daily: KuroDailyInfo {
            role_name: "千秋".to_owned(),
            role_id: Some("102308639".to_owned()),
            server_id: Some("76402e5b20be2c39f095a152090afddc".to_owned()),
            energy_current: Some(218),
            energy_total: Some(240),
            energy_full_at: Some(Utc::now().timestamp() + 7200),
            liveness_current: Some(100),
            liveness_total: Some(100),
            sign_in_text: "已签到".to_owned(),
            has_signed_in: Some(true),
            battle_pass: vec![KuroDailyProgress {
                name: "先约电台".to_owned(),
                current: Some(54),
                total: Some(70),
            }],
            weekly_frame: Some(KuroDailyProgress {
                name: "周度游历".to_owned(),
                current: Some(4200),
                total: Some(6000),
            }),
        },
        account: KuroDailyAccountInfo {
            name: "千秋".to_owned(),
            uid: Some("102308639".to_owned()),
            active_days: Some(365),
            weekly_instance_count: Some(0),
            weekly_instance_limit: Some(3),
            store_energy: Some(178),
            store_energy_limit: Some(480),
            rogue_score: Some(6000),
            rogue_score_limit: Some(6000),
        },
        preferences: UserPreferences {
            owner_user_id: 1,
            binding_id: 1,
            server_id: "76402e5b20be2c39f095a152090afddc".to_owned(),
            game_uid: "102308639".to_owned(),
            stamina_threshold: 200,
            stamina_repeat_minutes: 60,
            timezone: "Asia/Shanghai".to_owned(),
            stamina_background_id: None,
            presentation_revision: 1,
        },
        stamina_push_enabled: true,
        checked_at: Utc::now(),
        tower: Some(KuroTowerRecord {
            is_unlock: Some(true),
            difficulty_list: Some(vec![KuroTowerDifficulty {
                difficulty: Some(3),
                difficulty_name: Some("深境区".into()),
                tower_area_list: Some(vec![
                    KuroTowerArea {
                        area_name: Some("残响之塔".into()),
                        star: Some(12),
                        max_star: Some(12),
                        floor_list: Some(
                            (1..=4)
                                .map(|floor| KuroTowerFloor {
                                    floor: Some(floor),
                                    star: Some(3),
                                    ..Default::default()
                                })
                                .collect(),
                        ),
                        ..Default::default()
                    },
                    KuroTowerArea {
                        area_name: Some("深境之塔".into()),
                        star: Some(12),
                        max_star: Some(12),
                        floor_list: Some(
                            (1..=4)
                                .map(|floor| KuroTowerFloor {
                                    floor: Some(floor),
                                    star: Some(3),
                                    ..Default::default()
                                })
                                .collect(),
                        ),
                        ..Default::default()
                    },
                    KuroTowerArea {
                        area_name: Some("回音之塔".into()),
                        star: Some(9),
                        max_star: Some(12),
                        floor_list: Some(vec![
                            KuroTowerFloor {
                                floor: Some(1),
                                star: Some(3),
                                ..Default::default()
                            },
                            KuroTowerFloor {
                                floor: Some(2),
                                star: Some(3),
                                ..Default::default()
                            },
                            KuroTowerFloor {
                                floor: Some(3),
                                star: Some(3),
                                ..Default::default()
                            },
                            KuroTowerFloor {
                                floor: Some(4),
                                star: Some(0),
                                ..Default::default()
                            },
                        ]),
                        ..Default::default()
                    },
                ]),
                ..Default::default()
            }]),
            ..Default::default()
        }),
        slash: Some(KuroSlashRecord {
            is_unlock: Some(true),
            difficulty_list: Some(vec![KuroSlashDifficulty {
                difficulty: Some(1),
                difficulty_name: Some("再生海域".into()),
                all_score: Some(128_400),
                challenge_list: Some(
                    (7..=12)
                        .map(|floor| KuroSlashChallenge {
                            challenge_id: Some(floor),
                            score: Some(if floor <= 10 { 32_100 } else { 0 }),
                            half_list: Some(vec![Some(KuroSlashHalf {
                                score: Some(if floor <= 10 { 16_050 } else { 0 }),
                                ..Default::default()
                            })]),
                            ..Default::default()
                        })
                        .collect(),
                ),
                ..Default::default()
            }]),
            ..Default::default()
        }),
    }
}

fn sample_custom_wallpaper() -> RgbaImage {
    let mut img = RgbaImage::new(1600, 1080);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let r = ((x * 255) / 1600) as u8;
        let g = ((y * 200) / 1080) as u8;
        let b = (((x + y) * 180) / 2680) as u8;
        *px = image::Rgba([r / 2 + 24, g / 2 + 32, b / 2 + 48, 255]);
    }
    img
}

fn sample_panel_v2_data() -> CharacterPanelData {
    let echo = |name: &str, cost: u32, score: f64, grade: &str| EchoCardData {
        name: name.to_owned(),
        cost,
        level: 25,
        stars: 5,
        score,
        grade: grade.to_owned(),
        main_stats: vec![
            EchoStatItem {
                label: "暴击率".into(),
                value: "22.0%".into(),
                tier: SubstatTier::GradeS,
                max_roll: false,
            },
            EchoStatItem {
                label: "攻击".into(),
                value: "150".into(),
                tier: SubstatTier::GradeB,
                max_roll: false,
            },
        ],
        sub_stats: vec![
            EchoStatItem {
                label: "暴击率".into(),
                value: "10.5%".into(),
                tier: SubstatTier::GradeS,
                max_roll: true,
            },
            EchoStatItem {
                label: "暴击伤害".into(),
                value: "21.0%".into(),
                tier: SubstatTier::GradeS,
                max_roll: true,
            },
            EchoStatItem {
                label: "生命百分比".into(),
                value: "9.4%".into(),
                tier: SubstatTier::GradeA,
                max_roll: false,
            },
            EchoStatItem {
                label: "共鸣效率".into(),
                value: "10.0%".into(),
                tier: SubstatTier::GradeB,
                max_roll: false,
            },
            EchoStatItem {
                label: "防御".into(),
                value: "50".into(),
                tier: SubstatTier::Muted,
                max_roll: false,
            },
        ],
        icon: None,
        sonata_icon: None,
    };

    CharacterPanelData {
        player: PlayerCapsuleInfo {
            nickname: "千秋".into(),
            uid: "102308639".into(),
            region_badge: None,
            union_level: Some(80),
            world_level: Some(8),
            avatar: None,
        },
        freshness_badge: None,
        character_name: "卡提希娅".into(),
        character_subtitle: "C A R T E T H Y I A".into(),
        level: 90,
        stars: 5,
        attribute_id: 4,
        weapon_type_name: "迅刀".into(),
        portrait: None,
        portrait_is_full_bleed: false,
        element_icon: element_badge_image(4),
        stats: vec![
            StatRow {
                label: "生命".into(),
                value: "50,430".into(),
                glyph: StatGlyph::Hp,
                tier: SubstatTier::GradeS,
            },
            StatRow {
                label: "攻击".into(),
                value: "1,064".into(),
                glyph: StatGlyph::Atk,
                tier: SubstatTier::Muted,
            },
            StatRow {
                label: "防御".into(),
                value: "611".into(),
                glyph: StatGlyph::Def,
                tier: SubstatTier::Muted,
            },
            StatRow {
                label: "共鸣效率".into(),
                value: "121.6%".into(),
                glyph: StatGlyph::EnergyRegen,
                tier: SubstatTier::GradeB,
            },
            StatRow {
                label: "暴击率".into(),
                value: "75.5%".into(),
                glyph: StatGlyph::CritRate,
                tier: SubstatTier::GradeS,
            },
            StatRow {
                label: "暴击伤害".into(),
                value: "276.2%".into(),
                glyph: StatGlyph::CritDmg,
                tier: SubstatTier::GradeS,
            },
            StatRow {
                label: "气动伤害加成".into(),
                value: "30.0%".into(),
                glyph: StatGlyph::ElementDmg,
                tier: SubstatTier::GradeS,
            },
            StatRow {
                label: "普攻伤害加成".into(),
                value: "18.6%".into(),
                glyph: StatGlyph::BasicDmg,
                tier: SubstatTier::GradeA,
            },
            StatRow {
                label: "重击伤害加成".into(),
                value: "0.0%".into(),
                glyph: StatGlyph::HeavyDmg,
                tier: SubstatTier::Muted,
            },
            StatRow {
                label: "共鸣技能伤害加成".into(),
                value: "9.4%".into(),
                glyph: StatGlyph::SkillDmg,
                tier: SubstatTier::Muted,
            },
            StatRow {
                label: "共鸣解放伤害加成".into(),
                value: "11.6%".into(),
                glyph: StatGlyph::LiberationDmg,
                tier: SubstatTier::GradeA,
            },
            StatRow {
                label: "治疗效果加成".into(),
                value: "0.0%".into(),
                glyph: StatGlyph::Healing,
                tier: SubstatTier::Muted,
            },
        ],
        weapon: WeaponPanelInfo {
            name: "不屈命定之冠".into(),
            level: 90,
            max_level: 90,
            stars: 5,
            refinement: 1,
            main_stat_label: "基础攻击".into(),
            main_stat_value: "413".into(),
            sub_stat_label: "生命百分比".into(),
            sub_stat_value: "77.0%".into(),
            icon: None,
        },
        echo_total_score: 223.45,
        echo_total_grade: "ACE".into(),
        echo_sets: vec![crate::charinfo::panel_v2::EchoSetBadge {
            label: "愿戴荣光之旅 ×5".into(),
            icon: None,
        }],
        echo_summary_stats: vec![
            EchoSummaryStat {
                label: "双暴有效".into(),
                value: "10 条".into(),
                tier: SubstatTier::GradeS,
            },
            EchoSummaryStat {
                label: "有效生命".into(),
                value: "+46.2%".into(),
                tier: SubstatTier::GradeA,
            },
            EchoSummaryStat {
                label: "共鸣效率".into(),
                value: "+21.6%".into(),
                tier: SubstatTier::GradeB,
            },
        ],
        echoes: vec![
            echo("共鸣回响·芙露德莉斯", 4, 48.2, "ACE"),
            echo("梦魇·凯尔匹", 4, 45.6, "SSS"),
            echo("游弋蝶", 1, 44.1, "SS"),
            echo("巡游骑士", 1, 43.0, "SS"),
            echo("风鬃狼", 1, 42.55, "S"),
        ],
        chains: (1..=6)
            .map(|order| ChainNodeData {
                order,
                name: format!("第{order}链"),
                unlocked: order <= 3,
                icon: None,
            })
            .collect(),
        core_skills: ["普攻", "共鸣技能", "共鸣回路", "共鸣解放", "变奏技能"]
            .into_iter()
            .map(|category| SkillNodeData {
                category: category.into(),
                level: Some(10),
                unlocked: true,
                icon: None,
            })
            .collect(),
        inherent_skills: ["固有技能一", "固有技能二"]
            .into_iter()
            .map(|category| SkillNodeData {
                category: category.into(),
                level: None,
                unlocked: true,
                icon: None,
            })
            .collect(),
        damage_rows: vec![
            DamageRowData {
                label: "普攻一段伤害".into(),
                crit_value: 28_420,
                expected_value: 24_910,
                highlight: false,
            },
            DamageRowData {
                label: "共鸣技能伤害".into(),
                crit_value: 96_310,
                expected_value: 84_550,
                highlight: false,
            },
            DamageRowData {
                label: "共鸣解放总伤".into(),
                crit_value: 342_800,
                expected_value: 301_200,
                highlight: true,
            },
            DamageRowData {
                label: "完整循环总伤（单人）".into(),
                crit_value: 1_128_400,
                expected_value: 991_600,
                highlight: true,
            },
        ],
        damage_note: "基准：90级10%抗性目标 · 3链1精".into(),
        ranking: Some(RankingStripData {
            score_rank: "前 1.2%".into(),
            damage_rank: "前 0.8%".into(),
        }),
    }
}

fn measure_bench(label: &str, runs: usize, mut f: impl FnMut() -> Vec<u8>) {
    let t0 = Instant::now();
    let first = f();
    let cold_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let mut total_ms = 0.0;
    let mut size = first.len();
    for _ in 0..runs {
        let start = Instant::now();
        let bytes = f();
        total_ms += start.elapsed().as_secs_f64() * 1000.0;
        size = bytes.len();
    }
    let warm_ms = total_ms / runs as f64;
    println!(
        "{label:<28} | cold: {cold_ms:7.2} ms | warm({runs}x avg): {warm_ms:7.2} ms | size: {:6.1} KB",
        size as f64 / 1024.0
    );
}

#[test]
#[ignore = "手工基准：对比核心卡片 Release 渲染耗时"]
fn bench_core_cards_release() {
    let png_out = ImageOutputSettings {
        format: ImageOutputFormat::Png,
        jpeg_quality: 90,
    };
    let jpg_out = ImageOutputSettings {
        format: ImageOutputFormat::Jpeg,
        jpeg_quality: 90,
    };

    let assets = CardAssets::bundled().unwrap();
    let daily = sample_daily_presentation();
    let custom_bg = sample_custom_wallpaper();

    let help_entries = HelpEntry::from_commands(&crate::plugin::preview_commands());
    let help_data = build_help_card_data(&help_entries, HelpSection::User, "ww", None, None);

    let history = bundled_update_history().unwrap();
    let panel_data = sample_panel_v2_data();

    // 开启纯硬盘底板缓存目录（模拟生产 `data_dir/render_cache`），验证零内存囤图下的真实耗时。
    let bench_dir =
        std::env::temp_dir().join(format!("wuwann-bench-disk-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&bench_dir);
    crate::render::disk_cache::configure_template_cache_root(Some(bench_dir.clone()));

    println!("\n=== WuWaNN 纯硬盘底板缓存核心卡片渲染基准（无成品缓存，纯重绘+编码同口径） ===");
    measure_bench("daily_default (PNG)", 5, || {
        render_presentation_with_output(&daily, &assets, None, false, &png_out).unwrap()
    });
    measure_bench("daily_default (JPEG 90)", 5, || {
        render_presentation_with_output(&daily, &assets, None, false, &jpg_out).unwrap()
    });
    measure_bench("daily_custom_bg (PNG)", 5, || {
        render_presentation_with_output(&daily, &assets, Some(&custom_bg), false, &png_out).unwrap()
    });
    measure_bench("daily_custom_bg (JPEG 90)", 5, || {
        render_presentation_with_output(&daily, &assets, Some(&custom_bg), false, &jpg_out).unwrap()
    });
    measure_bench("help_card (PNG)", 5, || {
        let canvas = render_help_card_canvas(&help_data).unwrap();
        encode_canvas(canvas, &png_out).unwrap()
    });
    measure_bench("help_card (JPEG 90)", 5, || {
        let canvas = render_help_card_canvas(&help_data).unwrap();
        encode_canvas(canvas, &jpg_out).unwrap()
    });
    measure_bench("update_history (PNG)", 5, || {
        let canvas = render_update_history_canvas(&history, 1).unwrap();
        encode_canvas(canvas, &png_out).unwrap()
    });
    measure_bench("update_history (JPEG 90)", 5, || {
        let canvas = render_update_history_canvas(&history, 1).unwrap();
        encode_canvas(canvas, &jpg_out).unwrap()
    });
    measure_bench("panel_v2 (PNG)", 5, || {
        let canvas = render_character_panel_v2(&panel_data).unwrap();
        encode_canvas_with_output(canvas, &png_out).unwrap()
    });
    measure_bench("panel_v2 (JPEG 90)", 5, || {
        let canvas = render_character_panel_v2(&panel_data).unwrap();
        encode_canvas_with_output(canvas, &jpg_out).unwrap()
    });

    println!("\n=== 纯绘制（含硬盘读底板）vs PNG 编码拆解（稳态 5 次均值） ===");
    let measure_split = |label: &str, mut draw: Box<dyn FnMut() -> nuono_canvas::Canvas>| {
        let mut draw_ms = 0.0;
        let mut enc_ms = 0.0;
        for _ in 0..5 {
            let t0 = Instant::now();
            let canvas = draw();
            draw_ms += t0.elapsed().as_secs_f64() * 1000.0;
            let t1 = Instant::now();
            let _ = encode_canvas(canvas, &png_out).unwrap();
            enc_ms += t1.elapsed().as_secs_f64() * 1000.0;
        }
        println!(
            "{label:<28} | draw: {:6.2} ms | png_encode: {:6.2} ms | total: {:6.2} ms",
            draw_ms / 5.0,
            enc_ms / 5.0,
            (draw_ms + enc_ms) / 5.0
        );
    };
    measure_split(
        "daily_default",
        Box::new(|| presentation_canvas_direct(&daily, None, false, None).unwrap()),
    );
    measure_split(
        "daily_custom_bg",
        Box::new(|| presentation_canvas_direct(&daily, Some(&custom_bg), false, None).unwrap()),
    );
    measure_split(
        "help_card",
        Box::new(|| render_help_card_canvas(&help_data).unwrap()),
    );
    measure_split(
        "update_history",
        Box::new(|| render_update_history_canvas(&history, 1).unwrap()),
    );
    measure_split(
        "panel_v2",
        Box::new(|| render_character_panel_v2(&panel_data).unwrap()),
    );

    println!("\n=== 成品卡片纯硬盘缓存命中实测（零进程堆内存囤图） ===");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let card_cache = crate::render::disk_cache::DiskCardCache::persistent(bench_dir.clone());
    measure_bench("help_card_disk (PNG)", 5, || {
        rt.block_on(card_cache.get_or_render_single(
            crate::render::disk_cache::CardCacheScope::Public,
            "bench-help-png",
            || async { render_help_card_with_output(&help_data, &png_out) },
        ))
        .unwrap()
    });
    measure_bench("update_history_disk (PNG)", 5, || {
        rt.block_on(card_cache.get_or_render_single(
            crate::render::disk_cache::CardCacheScope::Public,
            "bench-update-png",
            || async {
                render_update_history_card_with_output(&history, 1, &png_out).map(|p| p.bytes)
            },
        ))
        .unwrap()
    });
    measure_bench("panel_v2_disk (PNG)", 5, || {
        rt.block_on(card_cache.get_or_render_single(
            crate::render::disk_cache::CardCacheScope::Personal,
            "bench-panel-png",
            || async {
                let canvas = render_character_panel_v2(&panel_data)?;
                encode_canvas_with_output(canvas, &png_out)
            },
        ))
        .unwrap()
    });

    crate::render::disk_cache::configure_template_cache_root(None);
    let _ = std::fs::remove_dir_all(&bench_dir);
}
