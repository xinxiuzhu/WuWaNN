use super::*;
use crate::card_import::command::render_card;
use nuono_plugin::Locale;

fn setup() -> (std::sync::Arc<Catalog>, NameCatalog) {
    let catalog = Catalog::bundled().unwrap();
    let names = NameCatalog::bundled(&catalog).unwrap();
    (catalog, names)
}

#[test]
fn four_language_corrections_keep_stat_identity_and_unit() {
    let (catalog, names) = setup();
    for value in [
        "暴擊=8.7%；攻擊=40",
        "Crit. Rate=8.7%;ATK=40",
        "クリティカル=8.7%;攻撃力=40",
        "크리티컬=8.7%;공격력=40",
    ] {
        let mut card = CardDraft::default();
        apply_edit(&mut card, "echo1.sub", value, &names, &catalog).unwrap();
        assert_eq!(card.echoes[0].sub_stats.evidence, Evidence::Confirmed);
        assert_eq!(
            card.echoes[0].sub_stats.value,
            Some(vec![
                ImportStat {
                    id: StatId::CritRate,
                    value: 8.7,
                    unit: StatUnit::Percent
                },
                ImportStat {
                    id: StatId::Atk,
                    value: 40.0,
                    unit: StatUnit::Flat
                },
            ])
        );
    }
}

#[test]
fn multiword_names_and_numeric_ids_resolve_without_changing_identity() {
    let (catalog, names) = setup();
    let mut card = CardDraft::default();
    apply_edit(&mut card, "character", "Xiangli Yao", &names, &catalog).unwrap();
    apply_edit(&mut card, "weapon", "Unflickering Valor", &names, &catalog).unwrap();
    apply_edit(&mut card, "echo1.id", "Dragon of Dirge", &names, &catalog).unwrap();
    apply_edit(
        &mut card,
        "echo1.sonata",
        "Tidebreaking Courage",
        &names,
        &catalog,
    )
    .unwrap();
    assert_eq!(card.character_id.value, Some(1305));
    assert_eq!(card.weapon.id.value, Some(21020036));
    assert_eq!(card.echoes[0].id.value, Some(6000084));
    assert_eq!(card.echoes[0].sonata_id.value, Some(14));
    apply_edit(&mut card, "角色", "1206", &names, &catalog).unwrap();
    assert_eq!(card.character_id.value, Some(1206));
    assert_eq!(card.weapon.id.value, Some(21020036));
    let before = card.clone();
    assert!(apply_edit(&mut card, "character", "Rover: Spectro", &names, &catalog).is_err());
    assert_eq!(
        card, before,
        "ambiguous names must not choose a gender or element"
    );
}

#[test]
fn confirmed_empty_substats_and_unknown_remain_distinct() {
    let (catalog, names) = setup();
    let mut card = CardDraft::default();
    for empty in ["none", "empty", "无", "なし", "없음"] {
        apply_edit(&mut card, "声骸5副词条", empty, &names, &catalog).unwrap();
        assert_eq!(card.echoes[4].sub_stats.value, Some(vec![]));
        assert_eq!(card.echoes[4].sub_stats.evidence, Evidence::Confirmed);
        let json = serde_json::to_value(&card.echoes[4].sub_stats).unwrap();
        assert_eq!(json["value"], serde_json::json!([]));
        apply_edit(&mut card, "echo5.sub", "?", &names, &catalog).unwrap();
        assert_eq!(card.echoes[4].sub_stats, Field::unknown());
        assert!(serde_json::to_value(&card.echoes[4].sub_stats).unwrap()["value"].is_null());
    }
}

#[test]
fn invalid_corrections_leave_the_entire_draft_unchanged() {
    let (catalog, names) = setup();
    let mut card = CardDraft::default();
    apply_edit(&mut card, "角色", "布蘭特", &names, &catalog).unwrap();
    apply_edit(
        &mut card,
        "声骸1副词条",
        "攻擊=40;攻擊=8.6%",
        &names,
        &catalog,
    )
    .unwrap();
    let original = card.clone();
    for (field, value) in [
        ("uid", "not-a-uid"),
        ("weapon", "99999999"),
        ("level", "91"),
        ("chain", "7"),
        ("weapon.rank", "0"),
        ("skill.basic", "16"),
        ("echo0.sub", "none"),
        ("echo6.id", "6000084"),
        ("echo1.cost", "2"),
        ("echo1.sub", "ATK=40;ATK=50"),
        ("echo1.sub", "ATK=-1"),
        ("echo1.sub", "Crit. Rate=8.7"),
        ("echo1.sub", "ATK=NaN"),
        ("echo1.sub", "unrecognized stat=40"),
        ("not_a_field", "42"),
    ] {
        assert!(
            apply_edit(&mut card, field, value, &names, &catalog).is_err(),
            "{field} {value}"
        );
        assert_eq!(
            card, original,
            "invalid edit mutated draft: {field} {value}"
        );
    }
}

#[test]
fn review_output_uses_reply_locale_and_distinguishes_empty_from_unknown() {
    let (catalog, names) = setup();
    let mut card = CardDraft::default();
    apply_edit(&mut card, "character", "布蘭特", &names, &catalog).unwrap();
    apply_edit(&mut card, "weapon", "不滅航路", &names, &catalog).unwrap();
    apply_edit(&mut card, "echo5.sub", "none", &names, &catalog).unwrap();
    for (locale, character, unknown, empty) in [
        (Locale::ZhCn, "布兰特", "未知", "无"),
        (Locale::En, "Brant", "unknown", "none"),
        (Locale::Ja, "ブラント", "不明", "なし"),
        (Locale::Ko, "브렌트", "알 수 없음", "없음"),
    ] {
        let output = render_card(&card, &names, locale);
        assert!(output.contains(&format!("{character} [1206]")));
        assert!(output.contains(unknown));
        assert!(output.lines().any(|line| line == empty));
    }
}

#[test]
fn review_output_exposes_all_skill_levels_and_ascension_fields() {
    let (catalog, names) = setup();
    let mut card = CardDraft::default();
    for (field, level) in [
        ("skill.basic", "11"),
        ("skill.skill", "12"),
        ("skill.forte", "13"),
        ("skill.liberation", "14"),
        ("skill.intro", "15"),
    ] {
        apply_edit(&mut card, field, level, &names, &catalog).unwrap();
    }
    apply_edit(&mut card, "weapon.breach", "3", &names, &catalog).unwrap();
    let output = render_card(&card, &names, Locale::En).to_ascii_lowercase();
    for (label, level) in [
        ("basic", "11"),
        ("skill", "12"),
        ("forte", "13"),
        ("liberation", "14"),
        ("intro", "15"),
    ] {
        assert!(
            output
                .lines()
                .any(|line| line.contains(label) && line.contains(level)),
            "missing review field {label} {level}: {output}"
        );
    }
    assert!(
        output
            .lines()
            .any(|line| line.contains("character ascension") && line.contains("unknown"))
    );
    assert!(
        output
            .lines()
            .any(|line| line.contains("weapon ascension") && line.contains('3'))
    );
}
