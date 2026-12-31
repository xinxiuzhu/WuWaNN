use super::*;
use crate::integrations::public_content::rank::CharacterAppearRate;
use crate::integrations::public_content::rank::{
    CharacterHoldRate, HoldRates, RateGroup, SlashRates, TowerRates,
};
use crate::rank::model::{HoldFilter, SlashFilter, TowerFilter};
use nuono_canvas::Image;
use std::collections::BTreeMap;

#[test]
fn renders_empty_hold_and_appear_cards_without_panic() {
    let hold_data = HoldRateCardData {
        scope: HoldRateScope::PublicGlobal,
        filter: HoldFilter::Five,
        total_players: Some(0),
        checked_at: Some(Utc::now()),
        rows: Vec::new(),
        footer_note: None,
    };
    let img =
        render_hold_rate_card_rgba(&hold_data, &BTreeMap::new()).expect("render empty hold card");
    assert_eq!(img.width(), CANVAS_WIDTH);

    let appear_data = AppearRateCardData {
        mode: AppearMode::Tower,
        filter_badge: "全三塔对比".to_owned(),
        checked_at: Utc::now(),
        columns: vec![],
        rows: Vec::new(),
    };
    let img2 = render_appear_rate_card_rgba(&appear_data, &BTreeMap::new())
        .expect("render empty appear card");
    assert_eq!(img2.width(), CANVAS_WIDTH);
}

#[test]
#[ignore = "手工预览：渲染 ww持有率 与 ww深塔出场率 / ww无尽出场率 全套统一 UI 预览图"]
fn preview_live_hold_and_appear_cards() {
    let brain = "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f";
    let catalog = Catalog::bundled().expect("bundled catalog");
    let avatar_dir =
        "/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource/waves_avatar";

    let total_players = 148_620u64;
    let samples: &[(u32, f64, [f64; 7])] = &[
        (1503, 97.6, [18.4, 24.2, 26.8, 14.5, 8.2, 4.6, 3.3]),
        (1505, 94.8, [46.2, 16.4, 27.8, 4.1, 1.4, 0.9, 3.2]),
        (1304, 86.4, [42.5, 19.6, 15.2, 7.8, 2.6, 1.4, 10.9]),
        (1409, 84.2, [34.8, 12.6, 18.4, 14.2, 2.8, 1.6, 15.6]),
        (1603, 81.9, [48.6, 14.2, 17.8, 6.4, 1.9, 1.1, 10.0]),
        (1205, 79.5, [54.2, 18.4, 14.6, 4.8, 1.8, 1.0, 5.2]),
        (1107, 76.8, [51.4, 15.2, 16.8, 6.2, 1.8, 1.1, 7.5]),
        (1507, 74.3, [44.8, 14.6, 19.2, 8.4, 2.2, 1.2, 9.6]),
        (1506, 72.1, [58.4, 15.8, 14.2, 4.2, 1.5, 0.9, 5.0]),
        (1105, 69.8, [68.5, 16.2, 8.4, 3.1, 1.2, 0.7, 1.9]),
        (1607, 68.4, [52.6, 18.4, 15.6, 5.8, 1.7, 0.9, 5.0]),
        (1608, 66.2, [41.2, 14.8, 18.6, 10.2, 2.4, 1.4, 11.4]),
        (1305, 65.4, [58.2, 18.6, 11.4, 5.2, 1.9, 1.1, 3.6]),
        (1203, 64.1, [26.8, 22.4, 19.6, 12.8, 8.4, 5.6, 4.4]),
        (1407, 61.8, [66.2, 15.4, 11.2, 3.2, 1.1, 0.7, 2.2]),
        (1301, 59.6, [28.4, 21.6, 18.2, 12.4, 8.6, 5.8, 5.0]),
        (1405, 57.2, [31.2, 22.8, 17.4, 11.6, 7.8, 4.8, 4.4]),
        (1404, 55.8, [54.6, 17.8, 11.2, 6.8, 2.2, 1.4, 6.0]),
        (1302, 53.4, [64.2, 16.8, 9.6, 4.1, 1.6, 0.9, 2.8]),
        (1206, 51.2, [58.4, 16.2, 14.4, 4.8, 1.6, 0.9, 3.7]),
        (1104, 49.5, [32.4, 23.2, 17.8, 10.8, 7.4, 4.6, 3.8]),
        (1606, 46.8, [67.4, 15.2, 10.8, 3.1, 1.1, 0.6, 1.8]),
        (1207, 44.2, [61.2, 16.4, 12.6, 4.4, 1.4, 0.8, 3.2]),
    ];

    let mut raw_list = Vec::new();
    let mut portraits = BTreeMap::new();
    for &(char_id, hold_rate, chains) in samples {
        let mut map = BTreeMap::new();
        for (i, v) in chains.iter().enumerate() {
            map.insert(i.to_string(), Some(*v));
        }
        raw_list.push(CharacterHoldRate {
            char_id: Some(char_id),
            player_count: None,
            hold_rate: Some(hold_rate),
            chain_hold_rate: Some(map),
            additional_fields: BTreeMap::new(),
        });
        for fname in [format!("role_head_{char_id}.png"), format!("{char_id}.png")] {
            if let Ok(bytes) = std::fs::read(format!("{avatar_dir}/{fname}"))
                && let Ok(img) = Image::decode(&bytes)
            {
                portraits.insert(char_id, img);
                break;
            }
        }
    }

    // 1. 角色持有率（无单角色人数、清爽无水印右翼）
    let hold_data = build_public_hold_rate_data(
        &HoldRates {
            total_player_count: Some(total_players),
            char_hold_rate: Some(raw_list),
            additional_fields: BTreeMap::new(),
        },
        HoldFilter::Five,
        Utc::now(),
        &catalog,
    );
    let hold_img =
        render_hold_rate_card_rgba(&hold_data, &portraits).expect("render hold rate preview");
    let hold_out = format!("{brain}/wuwann_hold_rate_preview.png");
    hold_img.save(&hold_out).expect("save hold preview");
    eprintln!(
        "Wrote {hold_out} ({}x{})",
        hold_img.width(),
        hold_img.height()
    );

    // 2. 深塔三区出场率对比预览
    let mk_rates = |pairs: &[(u32, f64)]| -> Vec<CharacterAppearRate> {
        pairs
            .iter()
            .map(|&(id, r)| CharacterAppearRate {
                char_id: Some(id),
                rate: Some(r),
                additional_fields: BTreeMap::new(),
            })
            .collect()
    };
    let tower_rates = TowerRates {
        appear_rate_list: Some(vec![
            RateGroup {
                area_type: Some("l4".to_owned()),
                rates: Some(mk_rates(&[
                    (1505, 0.784),
                    (1503, 0.642),
                    (1409, 0.586),
                    (1107, 0.524),
                    (1105, 0.482),
                    (1407, 0.468),
                    (1304, 0.342),
                    (1603, 0.284),
                    (1507, 0.246),
                    (1205, 0.218),
                ])),
                additional_fields: BTreeMap::new(),
            },
            RateGroup {
                area_type: Some("m4".to_owned()),
                rates: Some(mk_rates(&[
                    (1505, 0.896),
                    (1409, 0.764),
                    (1507, 0.682),
                    (1506, 0.628),
                    (1407, 0.594),
                    (1608, 0.542),
                    (1607, 0.486),
                    (1503, 0.448),
                    (1304, 0.364),
                    (1107, 0.312),
                ])),
                additional_fields: BTreeMap::new(),
            },
            RateGroup {
                area_type: Some("r4".to_owned()),
                rates: Some(mk_rates(&[
                    (1503, 0.718),
                    (1608, 0.642),
                    (1607, 0.588),
                    (1603, 0.512),
                    (1205, 0.468),
                    (1206, 0.424),
                    (1207, 0.392),
                    (1505, 0.364),
                    (1107, 0.284),
                    (1304, 0.242),
                ])),
                additional_fields: BTreeMap::new(),
            },
        ]),
        additional_fields: BTreeMap::new(),
    };
    let tower_data =
        build_tower_appear_rate_data(&tower_rates, TowerFilter::All, Utc::now(), &catalog);
    let tower_img =
        render_appear_rate_card_rgba(&tower_data, &portraits).expect("render tower appear preview");
    let tower_out = format!("{brain}/wuwann_tower_appear_preview.png");
    tower_img.save(&tower_out).expect("save tower preview");
    eprintln!(
        "Wrote {tower_out} ({}x{})",
        tower_img.width(),
        tower_img.height()
    );

    // 3. 冥海无尽上下半出场率对比预览
    let slash_rates = SlashRates {
        half_rate_list: Some(vec![
            RateGroup {
                area_type: Some("upper".to_owned()),
                rates: Some(mk_rates(&[
                    (1603, 0.742),
                    (1608, 0.686),
                    (1607, 0.612),
                    (1505, 0.584),
                    (1503, 0.526),
                    (1606, 0.468),
                    (1205, 0.342),
                    (1409, 0.284),
                ])),
                additional_fields: BTreeMap::new(),
            },
            RateGroup {
                area_type: Some("lower".to_owned()),
                rates: Some(mk_rates(&[
                    (1409, 0.788),
                    (1407, 0.692),
                    (1505, 0.646),
                    (1507, 0.564),
                    (1506, 0.512),
                    (1503, 0.462),
                    (1205, 0.386),
                    (1206, 0.324),
                ])),
                additional_fields: BTreeMap::new(),
            },
        ]),
        appear_rate_list: None,
        additional_fields: BTreeMap::new(),
    };
    let slash_data =
        build_slash_appear_rate_data(&slash_rates, SlashFilter::Halves, Utc::now(), &catalog);
    let slash_img =
        render_appear_rate_card_rgba(&slash_data, &portraits).expect("render slash appear preview");
    let slash_out = format!("{brain}/wuwann_slash_appear_preview.png");
    slash_img.save(&slash_out).expect("save slash preview");
    eprintln!(
        "Wrote {slash_out} ({}x{})",
        slash_img.width(),
        slash_img.height()
    );
}
