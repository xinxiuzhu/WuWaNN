use super::*;
use crate::integrations::kuro::KuroExploreInfo;
use std::collections::BTreeMap;
use std::path::Path;

fn sample_info() -> KuroExploreInfo {
    let json = serde_json::json!({
        "open": true,
        "exploreList": [
            {
                "country": {
                    "countryId": 1,
                    "countryName": "瑝珑",
                    "bgColor": "#A89141",
                    "detailPageDarkColor": "#8C713A",
                    "detailPageLightColor": "#F3EAAB",
                    "detailPageProgressColor": "#D5A500"
                },
                "countryProgress": 78.37,
                "areaInfoList": [
                    {
                        "areaId": 2,
                        "areaName": "云陵谷",
                        "areaProgress": 100,
                        "itemList": [
                            {"name": "信标", "progress": 100, "type": 2},
                            {"name": "奇藏", "progress": 100, "type": 1}
                        ]
                    },
                    {
                        "areaId": 3,
                        "areaName": "梦枢天罗",
                        "areaProgress": 91,
                        "itemList": [
                            {"name": "受控异象区", "progress": 94, "type": 82},
                            {"name": "危锁奇藏", "progress": 78, "type": 71},
                            {"name": "无主的梁鸢", "progress": 47, "type": 67},
                            {"name": "静心座", "progress": 0, "type": 73}
                        ]
                    }
                ]
            },
            {
                "country": {
                    "countryId": 5,
                    "countryName": "新联邦",
                    "bgColor": "#AA6541",
                    "detailPageDarkColor": "#6C3820"
                },
                "countryProgress": 0,
                "areaInfoList": [
                    {
                        "areaId": 4001006,
                        "areaName": "浅海湾",
                        "areaProgress": 0,
                        "itemList": [{"name": "霓虹信标", "progress": 0, "type": 86}]
                    }
                ]
            }
        ]
    });
    KuroExploreInfo::from_value(json).expect("解析示例探索数据失败")
}

#[test]
fn renders_explore_card_full_and_single_region() {
    let info = sample_info();
    let data = build_explore_card_data(
        "102308639",
        &info,
        None,
        false,
        None,
        &BTreeMap::new(),
        None,
    )
    .expect("构造全境数据失败");
    assert_eq!(data.regions.len(), 2);
    let rgba = render_explore_card_rgba(&data).expect("渲染全境图鉴失败");
    assert_eq!(rgba.width(), CANVAS_WIDTH);
    assert!(rgba.height() > 500);

    let single = build_explore_card_data(
        "102308639",
        &info,
        None,
        false,
        Some("瑝珑"),
        &BTreeMap::new(),
        None,
    )
    .expect("构造单区数据失败");
    assert_eq!(single.regions.len(), 1);
    assert!(single.single_region_mode);
    let single_rgba = render_explore_card_rgba(&single).expect("渲染单区图鉴失败");
    assert_eq!(single_rgba.width(), CANVAS_WIDTH);
}

#[test]
fn story_order_auto_numbers_existing_and_future_regions() {
    let json = serde_json::json!({
        "open": true,
        "exploreList": [
            {"country": {"countryId": 1, "countryName": "瑝珑"}, "countryProgress": 78.37, "areaInfoList": []},
            {"country": {"countryId": 4, "countryName": "罗伊冰原"}, "countryProgress": 31.83, "areaInfoList": []},
            {"country": {"countryId": 3, "countryName": "黎那汐塔"}, "countryProgress": 86.73, "areaInfoList": []},
            {"country": {"countryId": 5, "countryName": "新联邦"}, "countryProgress": 0, "areaInfoList": []},
            {"country": {"countryId": 900, "countryName": "黑海岸"}, "countryProgress": 100, "areaInfoList": []},
            {"country": {"countryId": 6, "countryName": "未来新大陆"}, "countryProgress": 12.5, "areaInfoList": []}
        ]
    });
    let info = KuroExploreInfo::from_value(json).expect("解析失败");
    let all = build_explore_card_data(
        "102308639",
        &info,
        None,
        false,
        None,
        &BTreeMap::new(),
        None,
    )
    .expect("构造全境失败");
    let summary: Vec<(usize, &str)> = all
        .regions
        .iter()
        .map(|r| (r.index, r.name.as_str()))
        .collect();
    assert_eq!(
        summary,
        vec![
            (1, "瑝珑"),
            (2, "黑海岸"),
            (3, "黎那汐塔"),
            (4, "罗伊冰原"),
            (5, "新联邦"),
            (6, "未来新大陆"),
        ]
    );

    let by_num = build_explore_card_data(
        "102308639",
        &info,
        None,
        false,
        Some("2"),
        &BTreeMap::new(),
        None,
    )
    .expect("按编号2查询失败");
    assert_eq!(by_num.regions[0].name, "黑海岸");
    assert_eq!(by_num.regions[0].index, 2);

    let future = build_explore_card_data(
        "102308639",
        &info,
        None,
        false,
        Some("#6"),
        &BTreeMap::new(),
        None,
    )
    .expect("按编号#6查询失败");
    assert_eq!(future.regions[0].name, "未来新大陆");
}

#[test]
fn rejects_unknown_region_filter() {
    let info = sample_info();
    let err = build_explore_card_data(
        "102308639",
        &info,
        None,
        false,
        Some("不存在的大区"),
        &BTreeMap::new(),
        None,
    )
    .expect_err("未知大区应返回用户提示");
    assert!(err.to_string().contains("未找到匹配的大区"));
}

#[test]
#[ignore = "手工预览：渲染真实库洛全量官图探索图鉴并输出到制品目录"]
fn preview_live_explore_atlas() {
    let artifact_dir =
        Path::new("/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f");
    let sample_path = artifact_dir.join("scratch/explore_live_sample.json");
    let manifest_path = artifact_dir.join("scratch/explore_cache/manifest.json");
    let raw_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&sample_path).expect("读取样本失败"))
            .expect("JSON 解析失败");
    let info = KuroExploreInfo::from_value(raw_json).expect("模型解析失败");
    let manifest: BTreeMap<String, String> =
        serde_json::from_str(&std::fs::read_to_string(&manifest_path).expect("读取缓存清单失败"))
            .expect("清单解析失败");

    let mut images = BTreeMap::new();
    for (url, path) in manifest {
        if let Ok(img) = Image::open(&path) {
            images.insert(url, img);
        }
    }
    eprintln!("已加载 {} 张真实官方素材", images.len());

    let mut data = build_explore_card_data("102308639", &info, None, false, None, &images, None)
        .expect("构造探索图鉴数据失败");
    data.player.nickname = "千秋".to_owned();
    data.player.union_level = Some(80);
    data.player.world_level = Some(8);
    let avatar_path = Path::new(
        "/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource/waves_avatar/1409.png",
    );
    if avatar_path.exists()
        && let Ok(av) = Image::open(avatar_path)
    {
        data.player.avatar = Some(av);
    }

    let full_rgba = render_explore_card_rgba(&data).expect("渲染全境图鉴失败");
    eprintln!("全境图鉴尺寸: {}x{}", full_rgba.width(), full_rgba.height());
    full_rgba
        .save(artifact_dir.join("wuwann_explore_v2_full.png"))
        .expect("保存全图失败");

    let zoom_top_h = full_rgba.height().min(1520);
    image::imageops::crop_imm(&full_rgba, 0, 0, full_rgba.width(), zoom_top_h)
        .to_image()
        .save(artifact_dir.join("wuwann_explore_v2_zoom_top.png"))
        .expect("保存顶部特写失败");

    let mid_y = (full_rgba.height() / 3).min(full_rgba.height().saturating_sub(1200));
    let mid_h = full_rgba.height().saturating_sub(mid_y).min(1200);
    image::imageops::crop_imm(&full_rgba, 0, mid_y, full_rgba.width(), mid_h)
        .to_image()
        .save(artifact_dir.join("wuwann_explore_v2_zoom_mid.png"))
        .expect("保存中部特写失败");

    let bot_h = full_rgba.height().min(1100);
    let bot_y = full_rgba.height().saturating_sub(bot_h);
    image::imageops::crop_imm(&full_rgba, 0, bot_y, full_rgba.width(), bot_h)
        .to_image()
        .save(artifact_dir.join("wuwann_explore_v2_zoom_bot.png"))
        .expect("保存底部特写失败");

    let mut single_data =
        build_explore_card_data("102308639", &info, None, false, Some("瑝珑"), &images, None)
            .expect("构造单区数据失败");
    single_data.player = data.player.clone();
    let single_rgba = render_explore_card_rgba(&single_data).expect("渲染单区图鉴失败");
    eprintln!(
        "单区(瑝珑)图鉴尺寸: {}x{}",
        single_rgba.width(),
        single_rgba.height()
    );
    single_rgba
        .save(artifact_dir.join("wuwann_explore_v2_single_huanglong.png"))
        .expect("保存单区预览失败");
}
