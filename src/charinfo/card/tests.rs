use super::*;
use crate::charinfo::card::components::wrap_plain;
use crate::charinfo::card::weights::effective_weight_rows;
use nuono_plugin::ImageOutputFormat;
use std::collections::BTreeMap;

fn jpeg_output() -> ImageOutputSettings {
    ImageOutputSettings {
        format: ImageOutputFormat::Jpeg,
        jpeg_quality: 80,
    }
}

#[test]
fn roster_output_selects_encoding_without_changing_canvas_dimensions() {
    let catalog = crate::catalog::Catalog::bundled().unwrap();
    let scoring = crate::charinfo::scoring::ScoringArchive::bundled(&catalog).unwrap();
    let roster = crate::database::RosterPage {
        game_uid: "123456789".into(),
        page: 1,
        total: 0,
        entries: vec![],
    };
    let data = crate::charinfo::refresh_card::RefreshOverviewData::from_roster_page(
        &roster,
        None,
        None,
        None,
        None,
        crate::charinfo::refresh_card::REFRESH_ROLES_PER_PAGE as u64,
        crate::charinfo::refresh_card::RefreshAuthStatus::KuroLoggedIn,
        &scoring,
        &crate::scoring_config::ScoringConfigSnapshot::default(),
        &BTreeMap::new(),
        &BTreeMap::new(),
    );
    let default = crate::charinfo::refresh_card::render_refresh_overview_with_output(
        &data,
        &ImageOutputSettings::default(),
    )
    .unwrap();
    let jpeg =
        crate::charinfo::refresh_card::render_refresh_overview_with_output(&data, &jpeg_output())
            .unwrap();
    assert_eq!(
        image::guess_format(&default).unwrap(),
        image::ImageFormat::Png
    );
    assert_eq!(
        image::guess_format(&jpeg).unwrap(),
        image::ImageFormat::Jpeg
    );
    assert_eq!(
        image::load_from_memory(&jpeg)
            .unwrap()
            .to_rgba8()
            .dimensions(),
        image::load_from_memory(&default)
            .unwrap()
            .to_rgba8()
            .dimensions(),
    );
}

#[test]
fn unavailable_outcomes_and_single_page_reports_preserve_explicit_encoding() {
    let mut snapshot = synthetic_snapshot();
    let output = jpeg_output();
    let score = ScoreView::Unavailable("missing score evidence".into());
    assert_eq!(
        image::guess_format(
            &render_weights_with_output("123456789", &snapshot, &score, None, &output).unwrap()
        )
        .unwrap(),
        image::ImageFormat::Jpeg
    );
    let damage = DamageView::Unavailable("missing damage evidence".into());
    assert_eq!(
        image::guess_format(
            &render_damage_with_output(
                "123456789",
                &snapshot,
                &crate::charinfo::damage::DamageScenario::default(),
                &damage,
                None,
                &output,
            )
            .unwrap()
        )
        .unwrap(),
        image::ImageFormat::Jpeg
    );
    for (role, entry) in [(1601, 5), (1103, 1), (1501, 1)] {
        snapshot.detail.role.role_id = role;
        let scenario = crate::charinfo::damage::BattleScenario {
            entry_number: entry,
            ..Default::default()
        };
        let view = OutcomeView::Unavailable("missing calculation evidence".into());
        let pages = render_outcome_pages_with_output(
            "123456789",
            &snapshot,
            &scenario,
            &view,
            None,
            &output,
        )
        .unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(
            image::guess_format(&pages[0]).unwrap(),
            image::ImageFormat::Jpeg
        );
        let default = render_outcome_pages("123456789", &snapshot, &scenario, &view, None).unwrap();
        assert_eq!(
            image::guess_format(&default[0]).unwrap(),
            image::ImageFormat::Png
        );
        assert_eq!(
            image::load_from_memory(&pages[0])
                .unwrap()
                .to_rgba8()
                .dimensions(),
            image::load_from_memory(&default[0])
                .unwrap()
                .to_rgba8()
                .dimensions(),
        );
    }
}

fn synthetic_snapshot() -> CharacterSnapshot {
    let fixtures: serde_json::Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/combat_normal.json")).unwrap();
    let detail = serde_json::from_value(fixtures["cases"][0]["input"].clone()).unwrap();
    let at = "2026-10-05T00:00:00Z".parse().unwrap();
    CharacterSnapshot {
        detail,
        source: crate::database::PanelDataSource::KuroApi,
        revision: 1,
        refresh_revision: 1,
        resource_version: "synthetic-card-labels".into(),
        checked_at: at,
        changed_at: at,
    }
}

#[test]
fn scoring_labels_and_weight_formulas_use_independent_source_values_and_effective_skill_weights() {
    let catalog = crate::catalog::Catalog::bundled().unwrap();
    let combat = crate::charinfo::combat::CombatArchive::from_catalog(&catalog).unwrap();
    let scoring = crate::charinfo::scoring::ScoringArchive::bundled(&catalog).unwrap();
    let fixtures: serde_json::Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/scoring_normal.json")).unwrap();
    for (name, total) in [
        ("character_1102", "36.17"),
        ("character_1601", "30.99"),
        ("same_echo_five_slots", "172.55"),
    ] {
        let source = fixtures["full_cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap();
        let mut snapshot = synthetic_snapshot();
        snapshot.detail = serde_json::from_value(source["input"].clone()).unwrap();
        let projection = PanelProjection::calculate(&combat, &scoring, &snapshot.detail);
        let ScoreView::Available(score) = &projection.score else {
            panic!("scoring fixture {name} must remain available");
        };
        assert_eq!(format!("{:.2}", score.total_score), total);
        if name == "character_1601" {
            let subs =
                effective_weight_rows(&score.template.sub_props, &score.template.skill_weight);
            let map: BTreeMap<_, _> = subs.into_iter().collect();
            assert!((map["普攻伤害加成"] - 0.72).abs() < 1e-6);
            assert!((map["共鸣技能伤害加成"] - 0.24).abs() < 1e-6);
            assert!((map["共鸣解放伤害加成"] - 0.48).abs() < 1e-6);
        }
        render_weights("123456789", &snapshot, &projection.score, None).unwrap();
    }
}

#[test]
fn unavailable_projection_never_invents_totals_or_zero_grade() {
    let catalog = crate::catalog::Catalog::bundled().unwrap();
    let combat = crate::charinfo::combat::CombatArchive::from_catalog(&catalog).unwrap();
    let scoring = crate::charinfo::scoring::ScoringArchive::bundled(&catalog).unwrap();
    let mut snapshot = synthetic_snapshot();
    snapshot.detail.role.role_id = 999999;
    let projection = PanelProjection::calculate(&combat, &scoring, &snapshot.detail);
    assert!(matches!(projection.combat, CombatView::Unavailable(_)));
    assert!(matches!(projection.score, ScoreView::Unavailable(_)));
    render_weights("123456789", &snapshot, &projection.score, None).unwrap();
}

#[test]
fn damage_page_uses_independent_numbers_and_unavailable_evidence_never_becomes_zero_damage() {
    let archive = crate::charinfo::damage::DamageArchive::from_catalog(
        &crate::catalog::Catalog::bundled().unwrap(),
    )
    .unwrap();
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/damage_rover.json")).unwrap();
    let source = fixture["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "spectro_1501_entry_2_full_equipment")
        .unwrap();
    let mut snapshot = synthetic_snapshot();
    snapshot.detail = serde_json::from_value(source["input"].clone()).unwrap();
    let scenario = crate::charinfo::damage::DamageScenario {
        entry_number: 2,
        ..Default::default()
    };
    let view = DamageView::calculate(&archive, &snapshot.detail, &scenario);
    let model = build_damage_card_model("123456789", &snapshot, 2, &view, None);
    assert_eq!(model.entry_title.as_deref(), Some("强化e-浮声千斩总伤"));
    assert!(
        model
            .metrics
            .iter()
            .chain(model.contributions.iter())
            .any(|(_, v)| v.contains("129.08%*2"))
            || model.notes.iter().any(|n| n.contains("129.08%*2")),
        "skill multiplier expression must be preserved intact"
    );
    render_damage_with_output(
        "123456789",
        &snapshot,
        &scenario,
        &view,
        None,
        &ImageOutputSettings::default(),
    )
    .unwrap();

    snapshot.detail.skill_list.clear();
    let invalid = DamageView::calculate(&archive, &snapshot.detail, &scenario);
    assert!(matches!(invalid, DamageView::Unavailable(_)));
    let invalid_model = build_damage_card_model("123456789", &snapshot, 2, &invalid, None);
    assert!(
        invalid_model
            .unavailable_reason
            .as_deref()
            .unwrap_or("")
            .contains("理论伤害暂不可用")
    );
    render_damage_with_output(
        "123456789",
        &snapshot,
        &scenario,
        &invalid,
        None,
        &ImageOutputSettings::default(),
    )
    .unwrap();
}

#[test]
fn wrapping_keeps_wide_and_multiline_labels_inside_card() {
    let fonts = wuwann_font_book();
    let lines = wrap_plain(
        fonts,
        "很长的角色名称与装备词条，需要完整换行\n共鸣效率 +12.4%",
        16.0,
        180.0,
    );
    assert!(lines.len() >= 2);
    assert!(lines.iter().any(|l| l.contains("+12.4%")));
}

#[test]
fn render_baizhi_and_changli_weights_previews() {
    let catalog = crate::catalog::Catalog::bundled().unwrap();
    let scoring = crate::charinfo::scoring::ScoringArchive::bundled(&catalog).unwrap();
    let config = crate::scoring_config::ScoringConfigSnapshot::default();
    let output = ImageOutputSettings::default();

    let load_avatar = |role_id: u32| -> Option<Image> {
        let gsuid = std::path::Path::new(
            "/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource",
        );
        if let Ok(bytes) =
            std::fs::read(gsuid.join(format!("waves_avatar/role_head_{role_id}.png")))
            && let Ok(img) = Image::decode(&bytes)
        {
            return Some(img);
        }
        None
    };

    // 1. 白芷（辅助，模拟带 5 件声骸的个人权重图，便于与用户截图直接对比）
    let (baizhi_role, mut baizhi_proj) = scoring
        .default_projection_with_configuration(1103, "白芷".to_owned(), &config)
        .unwrap();
    baizhi_proj.total_score = 205.87;
    baizhi_proj.total_grade = crate::charinfo::scoring::ScoreGrade::SS;
    baizhi_proj.echoes = vec![
        crate::charinfo::scoring::EchoScore {
            slot: 0,
            echo_id: 6000044,
            cost: 3,
            raw_score: 36.2,
            normalized_score: 38.07,
            grade: crate::charinfo::scoring::ScoreGrade::S,
            entries: Vec::new(),
        },
        crate::charinfo::scoring::EchoScore {
            slot: 1,
            echo_id: 6000045,
            cost: 3,
            raw_score: 39.4,
            normalized_score: 41.07,
            grade: crate::charinfo::scoring::ScoreGrade::SS,
            entries: Vec::new(),
        },
        crate::charinfo::scoring::EchoScore {
            slot: 2,
            echo_id: 6000046,
            cost: 1,
            raw_score: 38.0,
            normalized_score: 39.63,
            grade: crate::charinfo::scoring::ScoreGrade::SS,
            entries: Vec::new(),
        },
        crate::charinfo::scoring::EchoScore {
            slot: 3,
            echo_id: 6000047,
            cost: 1,
            raw_score: 44.1,
            normalized_score: 43.61,
            grade: crate::charinfo::scoring::ScoreGrade::SSS,
            entries: Vec::new(),
        },
        crate::charinfo::scoring::EchoScore {
            slot: 4,
            echo_id: 6000048,
            cost: 1,
            raw_score: 44.0,
            normalized_score: 43.49,
            grade: crate::charinfo::scoring::ScoreGrade::SSS,
            entries: Vec::new(),
        },
    ];
    let mut baizhi_snap = synthetic_snapshot();
    baizhi_snap.detail.role = baizhi_role;
    baizhi_snap.detail.role.chain_unlock_num = Some(6);
    let baizhi_bytes = render_weights_with_output(
        "125349895",
        &baizhi_snap,
        &ScoreView::Available(Box::new(baizhi_proj)),
        load_avatar(1103).as_ref(),
        &output,
    )
    .unwrap();
    assert!(!baizhi_bytes.is_empty());

    // 2. 长离（输出，多有效词条 + 技能通道系数，默认参考权重模式）
    let (changli_role, changli_proj) = scoring
        .default_projection_with_configuration(1205, "长离".to_owned(), &config)
        .unwrap();
    let changli_bytes = render_default_weights_with_output(
        &changli_role,
        &ScoreView::Available(Box::new(changli_proj)),
        load_avatar(1205).as_ref(),
        &output,
    )
    .unwrap();
    assert!(!changli_bytes.is_empty());

    if let Ok(dir) = std::env::var("WUWANN_WEIGHTS_PREVIEW_DIR") {
        let dir = std::path::Path::new(&dir);
        std::fs::write(dir.join("wuwann_weights_baizhi_v2.png"), &baizhi_bytes).unwrap();
        std::fs::write(dir.join("wuwann_weights_changli_v2.png"), &changli_bytes).unwrap();
    }
}

#[test]
#[ignore = "手工预览：使用内置真实角色测试样例渲染 ww权重 与 ww伤害 预览图"]
fn render_weight_and_damage_previews_to_artifacts() {
    let catalog = crate::catalog::Catalog::bundled().unwrap();
    let combat = crate::charinfo::combat::CombatArchive::from_catalog(&catalog).unwrap();
    let scoring = crate::charinfo::scoring::ScoringArchive::bundled(&catalog).unwrap();
    let damage_arch = crate::charinfo::damage::DamageArchive::from_catalog(&catalog).unwrap();

    // 1. 权重图预览（使用 5 件满配样例 same_echo_five_slots）
    let score_fixtures: serde_json::Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/scoring_normal.json")).unwrap();
    let score_case = score_fixtures["full_cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "same_echo_five_slots")
        .unwrap();
    let mut weight_snap = synthetic_snapshot();
    weight_snap.detail = serde_json::from_value(score_case["input"].clone()).unwrap();
    let score_proj = PanelProjection::calculate(&combat, &scoring, &weight_snap.detail);

    let load_preview_avatar = |role_id: u32| -> Option<Image> {
        let gsuid = std::path::Path::new(
            "/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource",
        );
        if let Ok(bytes) =
            std::fs::read(gsuid.join(format!("waves_avatar/role_head_{role_id}.png")))
            && let Ok(img) = Image::decode(&bytes)
        {
            return Some(img);
        }
        let bytes = std::fs::read(gsuid.join(format!("role_pile/role_pile_{role_id}.png"))).ok()?;
        let rgba = image::load_from_memory(&bytes).ok()?.to_rgba8();
        // 裁切立绘上半身核心区域作为头像预览
        let side = rgba.width().min(rgba.height());
        let x0 = (rgba.width() - side) / 2;
        let cropped = image::imageops::crop_imm(&rgba, x0, 0, side, side).to_image();
        Image::from_rgba8(cropped.width(), cropped.height(), cropped.into_raw()).ok()
    };
    let w_avatar = load_preview_avatar(weight_snap.detail.role.role_id);
    let weight_png = render_weights_with_output(
        "102308639",
        &weight_snap,
        &score_proj.score,
        w_avatar.as_ref(),
        &ImageOutputSettings::default(),
    )
    .unwrap();
    std::fs::write(
        "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f/wuwann_weight_preview.png",
        weight_png,
    )
    .unwrap();

    // 2. 伤害图预览（使用满配衍射漂泊者样例 spectro_1501_entry_2_full_equipment）
    let dmg_fixture: serde_json::Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/damage_rover.json")).unwrap();
    let dmg_case = dmg_fixture["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "spectro_1501_entry_2_full_equipment")
        .unwrap();
    let mut dmg_snap = synthetic_snapshot();
    dmg_snap.detail = serde_json::from_value(dmg_case["input"].clone()).unwrap();
    let scenario = crate::charinfo::damage::DamageScenario {
        entry_number: 2,
        ..Default::default()
    };
    let dmg_view = DamageView::calculate(&damage_arch, &dmg_snap.detail, &scenario);
    let d_avatar = load_preview_avatar(dmg_snap.detail.role.role_id);
    let dmg_png = render_damage_with_output(
        "102308639",
        &dmg_snap,
        &scenario,
        &dmg_view,
        d_avatar.as_ref(),
        &ImageOutputSettings::default(),
    )
    .unwrap();
    std::fs::write(
        "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f/wuwann_damage_preview.png",
        dmg_png,
    )
    .unwrap();
}
