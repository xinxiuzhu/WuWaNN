//! 鸣潮活动日历数据投影与官图下载模块。

use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use chrono::{DateTime, Duration, Utc};
use nuono_canvas::{Color, Image};
use nuono_plugin::PluginAssets;

use super::{
    CalendarCardData, CycleChallengeView, EventView, GachaItemView, GachaPoolView, TimePhase,
};
use crate::integrations::public_content::calendar::{
    CalendarActivity, CalendarModuleContent, CalendarSnapshot, CalendarTab, beijing_time,
    date_range,
};

/// 官图下载上限与字节预算。
const MAX_CALENDAR_ASSET_URLS: usize = 128;
const MAX_SINGLE_ASSET_BYTES: usize = 16 * 1024 * 1024;
const MAX_TOTAL_ASSET_BYTES: usize = 48 * 1024 * 1024;

/// 从 `CalendarSnapshot` 收集需要下载缓存在 `data/wuwann/assets/calendar/` 的官图 URL。
pub(crate) fn collect_calendar_asset_urls(snapshot: &CalendarSnapshot) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut urls = Vec::new();
    let mut push = |url: Option<&str>| {
        if let Some(u) = url.map(str::trim).filter(|u| u.starts_with("https://"))
            && urls.len() < MAX_CALENDAR_ASSET_URLS
            && seen.insert(u.to_owned())
        {
            urls.push(u.to_owned());
        }
    };

    if let Some(banner) = pick_hero_banner(snapshot) {
        push(banner.url.as_deref());
    }
    for module in snapshot.content.side_modules.as_deref().unwrap_or_default() {
        let title = module.title.as_deref().unwrap_or("").trim();
        match (title, &module.content) {
            ("角色活动唤取" | "武器活动唤取", Some(CalendarModuleContent::Tabs(group))) =>
            {
                let is_weapon = title == "武器活动唤取";
                for tab in group.tabs.as_deref().unwrap_or_default() {
                    for img in tab.imgs.as_deref().unwrap_or_default() {
                        if is_weapon
                            && let Some(detail_url) = img
                                .link_config
                                .as_ref()
                                .and_then(|lc| lc.entry_id.as_deref())
                                .and_then(|id| snapshot.entry_details.get(id))
                                .and_then(|d| d.detail_image_url.as_deref())
                        {
                            push(Some(detail_url));
                        }
                        push(img.img.as_deref());
                    }
                }
            }
            ("版本活动", Some(CalendarModuleContent::Activities(activities))) => {
                for act in activities {
                    push(act.content_url.as_deref());
                }
            }
            _ => {}
        }
    }
    urls
}

/// 并发拉取并落盘缓存日历官图到 `data/wuwann/assets/calendar/`（单张失败静默降级）。
pub(crate) async fn prepare_calendar_images(
    store: Option<&PluginAssets>,
    urls: Vec<String>,
) -> BTreeMap<String, Arc<[u8]>> {
    crate::render::assets::fetch_cached_https_images(
        store,
        "calendar",
        "bin",
        urls,
        MAX_SINGLE_ASSET_BYTES,
        MAX_TOTAL_ASSET_BYTES,
    )
    .await
}

/// 在渲染线程批量解码已缓存官图。
pub(crate) fn decode_calendar_images(raw: &BTreeMap<String, Arc<[u8]>>) -> BTreeMap<String, Image> {
    crate::render::assets::decode_image_map(raw)
}

fn pick_hero_banner(
    snapshot: &CalendarSnapshot,
) -> Option<&crate::integrations::public_content::calendar::CalendarBanner> {
    let banners = snapshot.content.banner.as_deref()?;
    let with_url: Vec<_> = banners
        .iter()
        .filter(|b| b.url.as_deref().is_some_and(|u| u.starts_with("https://")))
        .collect();
    with_url
        .iter()
        .find(|b| b.describe.as_deref().is_some_and(|d| d.contains("版本PV")))
        .or_else(|| {
            with_url
                .iter()
                .find(|b| b.describe.as_deref().is_some_and(|d| d.contains("版本")))
        })
        .or_else(|| with_url.first())
        .copied()
}

fn phase_of(range: Option<(DateTime<Utc>, DateTime<Utc>)>, now: DateTime<Utc>) -> TimePhase {
    let Some((start, end)) = range else {
        return TimePhase::Permanent;
    };
    if now < start {
        TimePhase::Upcoming
    } else if now > end {
        TimePhase::Ended
    } else {
        TimePhase::Active
    }
}

/// 解析 28 日固定轮换周期挑战（逆境深塔 / 冥歌海墟）。
fn build_cycle_challenges(now: DateTime<Utc>) -> Vec<CycleChallengeView> {
    let specs = [
        (
            "逆境深塔",
            "周期挑战 · 28日轮换",
            "2025-02-03 04:00",
            Color::from_hex(0xD4921A),
            Color::from_hex(0xF6D57E),
            true,
        ),
        (
            "冥歌海墟",
            "周期挑战 · 28日轮换",
            "2025-03-17 04:00",
            Color::from_hex(0x2F7EC9),
            Color::from_hex(0x7EC8FF),
            false,
        ),
    ];
    let period_secs = 28 * 86_400i64;
    let mut out = Vec::with_capacity(specs.len());
    for (title, subtitle, anchor, accent, accent_light, is_tower) in specs {
        let Ok(anchor_dt) = beijing_time(anchor) else {
            continue;
        };
        let Some(elapsed_ns) = now.signed_duration_since(anchor_dt).num_nanoseconds() else {
            continue;
        };
        let idx = elapsed_ns.div_euclid(period_secs * 1_000_000_000);
        let start = anchor_dt + Duration::seconds(idx * period_secs);
        let end = start + Duration::days(28);
        out.push(CycleChallengeView {
            title: title.to_owned(),
            subtitle: subtitle.to_owned(),
            start,
            end,
            accent,
            accent_light,
            is_tower,
        });
    }
    out
}

/// 从 `CalendarSnapshot` 与已解码官图组装渲染模型。
pub(crate) fn build_calendar_card_data(
    snapshot: &CalendarSnapshot,
    now: DateTime<Utc>,
    images_by_url: &BTreeMap<String, Image>,
) -> CalendarCardData {
    let hero_banner = pick_hero_banner(snapshot);
    let hero_caption = hero_banner
        .and_then(|b| {
            b.describe
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| b.title.as_deref().filter(|s| !s.trim().is_empty()))
        })
        .unwrap_or("索拉里斯版本速览")
        .trim()
        .to_owned();
    let hero_image = hero_banner
        .and_then(|b| b.url.as_deref())
        .map(str::trim)
        .and_then(|url| images_by_url.get(url).cloned());

    let mut char_pools = Vec::new();
    let mut weapon_pools = Vec::new();
    let mut timed_events = Vec::new();
    let mut permanent_events = Vec::new();

    for module in snapshot.content.side_modules.as_deref().unwrap_or_default() {
        let title = module.title.as_deref().unwrap_or("").trim();
        match (title, &module.content) {
            ("角色活动唤取", Some(CalendarModuleContent::Tabs(group))) => {
                for tab in group.tabs.as_deref().unwrap_or_default() {
                    if let Some(pool) = parse_gacha_tab(tab, snapshot, now, images_by_url, false) {
                        char_pools.push(pool);
                    }
                }
            }
            ("武器活动唤取", Some(CalendarModuleContent::Tabs(group))) => {
                for tab in group.tabs.as_deref().unwrap_or_default() {
                    if let Some(pool) = parse_gacha_tab(tab, snapshot, now, images_by_url, true) {
                        weapon_pools.push(pool);
                    }
                }
            }
            ("版本活动", Some(CalendarModuleContent::Activities(activities))) => {
                // 先算出本期所有限时活动的最晚截止时间，供「终焉矩阵」等写明开服时间+版本结束的活动补齐区间
                let version_end = activities
                    .iter()
                    .filter_map(|act| {
                        act.count_down
                            .as_ref()
                            .and_then(|cd| date_range(cd.date_range.as_deref()).ok().flatten())
                            .map(|(_, end)| end)
                    })
                    .max();
                for act in activities {
                    let ev = parse_activity(act, snapshot, version_end, now, images_by_url);
                    match ev.phase {
                        TimePhase::Active | TimePhase::Upcoming => timed_events.push(ev),
                        TimePhase::Permanent => permanent_events.push(ev),
                        TimePhase::Ended => {}
                    }
                }
            }
            _ => {}
        }
    }

    // 限时活动排序：进行中按「最先截止」排最前，即将开启按「最早开服」排成清晰的阶梯时间轴
    timed_events.sort_by_key(|ev| match (ev.phase, ev.range) {
        (TimePhase::Active, Some((start, end))) => (0u8, end.timestamp(), start.timestamp()),
        (TimePhase::Upcoming, Some((start, end))) => (1u8, start.timestamp(), end.timestamp()),
        _ => (2u8, i64::MAX, i64::MAX),
    });

    CalendarCardData {
        now,
        hero_caption,
        hero_image,
        cycles: build_cycle_challenges(now),
        char_pools,
        weapon_pools,
        timed_events,
        permanent_events,
    }
}

fn parse_gacha_tab(
    tab: &CalendarTab,
    snapshot: &CalendarSnapshot,
    now: DateTime<Utc>,
    images_by_url: &BTreeMap<String, Image>,
    prefer_detail_cutout: bool,
) -> Option<GachaPoolView> {
    let imgs = tab.imgs.as_deref().unwrap_or_default();
    if imgs.is_empty() {
        return None;
    }
    let pool_name = tab
        .name
        .as_deref()
        .or(tab.title.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("活动唤取")
        .to_owned();
    let range = tab
        .count_down
        .as_ref()
        .and_then(|cd| date_range(cd.date_range.as_deref()).ok().flatten());
    let phase = phase_of(range, now);

    let mut parsed_items = Vec::with_capacity(imgs.len());
    for img in imgs {
        let entry_detail = img
            .link_config
            .as_ref()
            .and_then(|lc| lc.entry_id.as_deref())
            .and_then(|id| snapshot.entry_details.get(id));
        let entry_name =
            entry_detail.and_then(|detail| detail.name.as_deref().or(detail.title.as_deref()));
        let raw_name = entry_name
            .or(img.title.as_deref())
            .unwrap_or(&pool_name)
            .replace("-前瞻", "")
            .trim()
            .to_owned();
        let name = if raw_name.is_empty() {
            pool_name.clone()
        } else {
            raw_name
        };

        let detail_cutout = if prefer_detail_cutout {
            entry_detail
                .and_then(|d| d.detail_image_url.as_deref())
                .map(str::trim)
                .and_then(|url| images_by_url.get(url).cloned())
        } else {
            None
        };
        let is_transparent_cutout = detail_cutout.is_some();
        let image = detail_cutout.or_else(|| {
            img.img
                .as_deref()
                .map(str::trim)
                .and_then(|url| images_by_url.get(url).cloned())
        });
        let weapon_type = entry_detail.and_then(|d| d.weapon_type.clone());
        parsed_items.push(GachaItemView {
            name,
            image,
            is_transparent_cutout,
            weapon_type,
        });
    }
    let mut iter = parsed_items.into_iter();
    let five_star = iter.next();
    let four_stars: Vec<GachaItemView> = iter.collect();
    Some(GachaPoolView {
        pool_name,
        range,
        phase,
        five_star,
        four_stars,
    })
}

fn parse_activity(
    act: &CalendarActivity,
    snapshot: &CalendarSnapshot,
    version_end: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    images_by_url: &BTreeMap<String, Image>,
) -> EventView {
    let title = act
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("版本活动")
        .to_owned();
    let mut range = act
        .count_down
        .as_ref()
        .and_then(|cd| date_range(cd.date_range.as_deref()).ok().flatten());
    if range.is_none()
        && let Some(end) = version_end
        && let Some(start_str) = act
            .link_config
            .as_ref()
            .and_then(|lc| lc.entry_id.as_deref())
            .and_then(|id| snapshot.entry_details.get(id))
            .and_then(|d| d.announced_start.as_deref())
        && let Ok(start) = beijing_time(start_str)
        && end > start
    {
        range = Some((start, end));
    }
    let phase = phase_of(range, now);
    let image = act
        .content_url
        .as_deref()
        .map(str::trim)
        .and_then(|url| images_by_url.get(url).cloned());
    EventView {
        title,
        image,
        range,
        phase,
    }
}
