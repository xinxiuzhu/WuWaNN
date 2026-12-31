use super::*;
use crate::integrations::public_content::calendar::{CalendarSnapshot, beijing_time};
use std::collections::BTreeMap;
use std::path::Path;

#[test]
fn renders_calendar_card_with_empty_and_sample_data() {
    let now = beijing_time("2026-12-26 23:25").expect("解析时间失败");
    let snapshot = CalendarSnapshot {
        content: Default::default(),
        entry_details: BTreeMap::new(),
        entry_failures: Vec::new(),
    };
    let data = build_calendar_card_data(&snapshot, now, &BTreeMap::new());
    assert_eq!(data.cycles.len(), 2);
    let rgba = render_calendar_card_rgba(&data).expect("渲染空日历失败");
    assert_eq!(rgba.width(), CANVAS_WIDTH);
    assert!(rgba.height() > 500);
}

#[test]
#[ignore = "手工预览：渲染真实库洛官方活动日历并输出到制品目录"]
fn preview_live_calendar_card() {
    let artifact_dir =
        Path::new("/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f");
    let sample_path = artifact_dir.join("scratch/calendar_live_sample.json");
    let manifest_path = artifact_dir.join("scratch/calendar_cache/manifest.json");
    let snapshot: CalendarSnapshot =
        serde_json::from_str(&std::fs::read_to_string(&sample_path).expect("读取样本失败"))
            .expect("解析日历快照失败");
    let manifest: BTreeMap<String, String> =
        serde_json::from_str(&std::fs::read_to_string(&manifest_path).expect("读取缓存清单失败"))
            .expect("清单解析失败");

    let mut images = BTreeMap::new();
    for (url, path) in manifest {
        if let Ok(img) = Image::open(&path) {
            images.insert(url, img);
        }
    }
    eprintln!("已加载 {} 张日历官图", images.len());

    let now = beijing_time("2026-12-26 23:25").expect("解析时间失败");
    let data = build_calendar_card_data(&snapshot, now, &images);
    let rgba = render_calendar_card_rgba(&data).expect("渲染日历失败");
    eprintln!("活动日历尺寸: {}x{}", rgba.width(), rgba.height());
    rgba.save(artifact_dir.join("wuwann_calendar_preview.png"))
        .expect("保存全图失败");

    let top_h = rgba.height().min(1440);
    image::imageops::crop_imm(&rgba, 0, 0, rgba.width(), top_h)
        .to_image()
        .save(artifact_dir.join("wuwann_calendar_zoom_top.png"))
        .expect("保存上半特写失败");

    let bot_h = rgba.height().min(1380);
    let bot_y = rgba.height().saturating_sub(bot_h);
    image::imageops::crop_imm(&rgba, 0, bot_y, rgba.width(), bot_h)
        .to_image()
        .save(artifact_dir.join("wuwann_calendar_zoom_bot.png"))
        .expect("保存下半特写失败");
}
