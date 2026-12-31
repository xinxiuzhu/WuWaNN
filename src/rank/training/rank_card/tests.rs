use std::collections::BTreeMap;

use nuono_canvas::Image;

use super::*;

fn sample_roles(base: f64, count: usize, with_chain: bool) -> Vec<TrainingRankRoleTile> {
    let pool: &[(u32, &str, u32, u8)] = &[
        (1409, "卡提希娅", 4, 6),
        (1506, "赞妮", 5, 6),
        (1305, "今汐", 5, 6),
        (1207, "露帕", 2, 3),
        (1607, "坎特蕾拉", 6, 2),
        (1107, "珂莱塔", 1, 6),
        (1505, "守岸人", 5, 2),
        (1205, "长离", 2, 3),
        (1603, "椿", 6, 6),
        (1407, "夏空", 4, 0),
        (1304, "忌炎", 4, 3),
        (1206, "布兰特", 2, 2),
        (1105, "折枝", 1, 1),
        (1507, "菲比", 5, 2),
    ];
    (0..count)
        .map(|i| {
            let (id, name, attr, ch) = pool[i % pool.len()];
            let score = (base - i as f64 * 4.7).max(176.2);
            TrainingRankRoleTile {
                role_id: id,
                name: name.to_owned(),
                attribute_id: attr,
                score,
                chain: with_chain.then_some(ch),
            }
        })
        .collect()
}

fn load_local_char_portraits(ids: &[u32]) -> BTreeMap<u32, Image> {
    let mut map = BTreeMap::new();
    let root = std::path::Path::new(
        "/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource/waves_avatar",
    );
    for &id in ids {
        let path = root.join(format!("role_head_{id}.png"));
        if let Ok(bytes) = std::fs::read(&path)
            && let Ok(img) = Image::decode(&bytes)
        {
            map.insert(id, img);
        }
    }
    map
}

#[test]
fn renders_training_rank_cards_in_memory() {
    let data = TrainingRankCardData {
        scope: TrainingRankCardScope::Group,
        candidate_count: Some(26),
        positive_count: Some(18),
        self_prev_gap: Some(24.5),
        rows: vec![
            TrainingRankRowView {
                avatar_key: "r1:1001".into(),
                rank: 1,
                is_self: false,
                display_name: Some("星海漂泊者".into()),
                uid: "104352819".into(),
                bot_alias: Some("诺诺Bot".into()),
                remote_user_id: None,
                total_score: 2846.5,
                best_role_score: Some(238.4),
                qualified_count: 14,
                top_roles: sample_roles(238.4, 14, true),
            },
            TrainingRankRowView {
                avatar_key: "r2:1002".into(),
                rank: 2,
                is_self: true,
                display_name: Some("黑海岸管理员".into()),
                uid: "115920443".into(),
                bot_alias: None,
                remote_user_id: None,
                total_score: 2418.2,
                best_role_score: Some(226.1),
                qualified_count: 11,
                top_roles: sample_roles(226.1, 11, true),
            },
        ],
        self_row: None,
        footer_note: Some("另有 8 位候选成员尚未提交有效练度".into()),
    };
    let img = render_training_rank_card_rgba(&data, &BTreeMap::new(), &BTreeMap::new()).unwrap();
    assert_eq!(img.width(), CANVAS_WIDTH);
    assert!(img.height() > 400);
}

#[test]
fn splits_21st_global_training_row_into_self_row() {
    use crate::integrations::public_content::total_rank::{
        RemoteCharScoreDetail, RemoteTotalRankData, RemoteTotalRankRow,
    };
    use crate::rank::total::model::{TotalRankQuery, TotalRankReport};

    let catalog = Catalog::bundled().expect("目录加载失败");
    let mut details: Vec<RemoteTotalRankRow> = (1..=20)
        .map(|i| RemoteTotalRankRow {
            rank: Some(i),
            user_id: Some(format!("10000{i}")),
            username: None,
            alias_name: Some("小助手".into()),
            kuro_name: Some(format!("玩家{i}")),
            waves_id: Some(format!("1000000{i:02}")),
            total_score: Some(3000.0 - i as f64 * 10.0),
            char_score_details: Some(vec![RemoteCharScoreDetail {
                char_id: Some(1409),
                phantom_score: Some(235.5),
            }]),
        })
        .collect();
    details.push(RemoteTotalRankRow {
        rank: Some(188),
        user_id: Some("987654321".into()),
        username: None,
        alias_name: Some("诺诺".into()),
        kuro_name: Some("本人账号".into()),
        waves_id: Some("109988776".into()),
        total_score: Some(1680.4),
        char_score_details: Some(vec![RemoteCharScoreDetail {
            char_id: Some(1305),
            phantom_score: Some(212.0),
        }]),
    });
    let report = TotalRankReport {
        query: TotalRankQuery { page: 1 },
        data: RemoteTotalRankData {
            score_details: details,
            page: Some(1),
            page_num: Some(20),
        },
        self_uid: Some("109988776".into()),
    };
    let card = build_global_training_rank_data(&report, &catalog);
    assert_eq!(card.rows.len(), 20);
    let me = card.self_row.expect("第 21 条应拆入 self_row");
    assert_eq!(me.rank, 188);
    assert!(me.is_self);
    assert_eq!(me.bot_alias.as_deref(), Some("诺诺"));
    assert_eq!(me.best_role_score, Some(212.0));
}

#[test]
#[ignore]
fn render_training_rank_previews_to_artifacts() {
    let out_dir = std::path::Path::new(
        "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f",
    );
    let all_ids = [
        1409, 1506, 1305, 1207, 1607, 1107, 1505, 1205, 1603, 1407, 1304, 1206, 1105, 1507,
    ];
    let portraits = load_local_char_portraits(&all_ids);

    // 全服练度总榜预览（含区服、来源机器人、前 10 角色、最高分与第 21 条榜尾本人行）
    let bot_names = [
        "早柚Bot",
        "守岸人助手",
        "诺诺Bot",
        "黑海岸主机",
        "今州情报站",
        "漂泊者小窝",
        "共鸣终端",
        "星声管家",
    ];
    let region_uids = [
        "100084112",
        "700192384",
        "109988776",
        "500482910",
        "800129384",
        "600981234",
        "900238411",
        "100772190",
    ];
    let global_rows: Vec<TrainingRankRowView> = (0..8)
        .map(|idx| {
            let rank = idx as u32 + 1;
            let uid = region_uids[idx].to_owned();
            let top_score = 248.5 - idx as f64 * 3.2;
            TrainingRankRowView {
                avatar_key: format!("r{rank}:{uid}"),
                rank,
                is_self: false,
                display_name: Some(
                    [
                        "深塔速通冠军",
                        "鸣潮全图鉴大佬",
                        "瑝珑第一剑仙",
                        "全员满链满精",
                        "黑海岸总督",
                        "风蚀体系宗师",
                        "声骸毕业终结者",
                        "拉古那歌剧家",
                    ][idx]
                        .to_owned(),
                ),
                uid,
                bot_alias: Some(bot_names[idx].to_owned()),
                remote_user_id: None,
                total_score: 3684.6 - idx as f64 * 124.3,
                best_role_score: Some(top_score),
                qualified_count: 16 - idx,
                top_roles: sample_roles(top_score, 16 - idx, false),
            }
        })
        .collect();
    let mut global_avatars = BTreeMap::new();
    for (idx, row) in global_rows.iter().enumerate() {
        if let Some(img) = portraits.get(&all_ids[idx % all_ids.len()]) {
            global_avatars.insert(row.avatar_key.clone(), img.clone());
        }
    }
    let self_key = "r168:109988776".to_owned();
    if let Some(img) = portraits.get(&1507) {
        global_avatars.insert(self_key.clone(), img.clone());
    }
    let global_data = TrainingRankCardData {
        scope: TrainingRankCardScope::Global { page: 1 },
        candidate_count: None,
        positive_count: None,
        self_prev_gap: None,
        rows: global_rows,
        self_row: Some(TrainingRankRowView {
            avatar_key: self_key,
            rank: 168,
            is_self: true,
            display_name: Some("诺诺漂泊者".into()),
            uid: "109988776".into(),
            bot_alias: Some("诺诺Bot".into()),
            remote_user_id: None,
            total_score: 2142.8,
            best_role_score: Some(224.6),
            qualified_count: 10,
            top_roles: sample_roles(224.6, 10, false),
        }),
        footer_note: None,
    };
    let global_rgba =
        render_training_rank_card_rgba(&global_data, &portraits, &global_avatars).unwrap();
    global_rgba
        .save(out_dir.join("wuwann_training_rank_global_v2_1200.png"))
        .unwrap();
}
