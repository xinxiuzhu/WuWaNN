//! 索拉里斯探索图鉴数据投影、区域主题色解析与官图缓存模块。

use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use anyhow::Result;
use nuono_canvas::{Color, Image};
use nuono_plugin::PluginAssets;

use super::{ExploreAreaView, ExploreCardData, ExploreRegionView, ExploreSubItemView, RegionTheme};
use crate::{
    integrations::kuro::{KuroExploreCountry, KuroExploreInfo, KuroExploreRegion},
    overview::service::OverviewUserError,
    render::theme::PlayerCapsuleInfo,
};

/// 探索官图下载上限与单张/总字节上限。
const MAX_EXPLORE_ASSET_URLS: usize = 256;
const MAX_SINGLE_ASSET_BYTES: usize = 16 * 1024 * 1024;
const MAX_TOTAL_ASSET_BYTES: usize = 64 * 1024 * 1024;

/// 计算大区主线顺位排序键：
/// - 历史特例：黑海岸（`countryId = 900`）排在瑝珑（1）与黎那汐塔（3）之间，固定占第 2 位；
/// - 其余所有大区直接按库洛官方 `countryId` 升序排列（1 瑝珑、3 黎那汐塔、4 罗伊冰原、5 新联邦、
///   未来 6/7/8... 自动顺延，彻底零人工维护）。
fn region_story_sort_key(region: &KuroExploreRegion, original_idx: usize) -> (u64, usize) {
    let country = region.country.as_ref();
    let country_id = country.and_then(|c| c.country_id);
    let is_black_shores = country_id == Some(900)
        || country
            .and_then(|c| c.country_name.as_deref())
            .is_some_and(|name| name.contains("黑海岸"));
    if is_black_shores {
        return (2, original_idx);
    }
    match country_id {
        Some(id) if id > 0 => (id, original_idx),
        _ => (u64::MAX, original_idx),
    }
}

/// 把接口返回的大区按主线顺位排序并分配 `1..=N` 连续编号。
fn ordered_regions(info: &KuroExploreInfo) -> Vec<(usize, &KuroExploreRegion)> {
    let mut indexed: Vec<(usize, &KuroExploreRegion)> = info
        .regions
        .as_deref()
        .unwrap_or_default()
        .iter()
        .enumerate()
        .collect();
    indexed.sort_by_key(|(orig_idx, region)| region_story_sort_key(region, *orig_idx));
    indexed
        .into_iter()
        .enumerate()
        .map(|(pos, (_, region))| (pos + 1, region))
        .collect()
}

/// 按可选编号（`1` / `#1`）或大区名（精确／子串）筛选大区列表。
fn select_regions<'a>(
    info: &'a KuroExploreInfo,
    region_filter: Option<&str>,
) -> Vec<(usize, &'a KuroExploreRegion)> {
    let ordered = ordered_regions(info);
    let Some(raw_filter) = region_filter.map(str::trim).filter(|s| !s.is_empty()) else {
        return ordered;
    };
    let normalized_num = raw_filter
        .trim_start_matches('#')
        .trim_start_matches('第')
        .trim();
    if !normalized_num.is_empty()
        && normalized_num.bytes().all(|b| b.is_ascii_digit())
        && let Ok(num) = normalized_num.parse::<usize>()
    {
        return ordered.into_iter().filter(|(idx, _)| *idx == num).collect();
    }
    let needle = raw_filter.to_lowercase();
    let exact: Vec<(usize, &KuroExploreRegion)> = ordered
        .iter()
        .copied()
        .filter(|(_, r)| {
            r.country
                .as_ref()
                .and_then(|c| c.country_name.as_deref())
                .is_some_and(|name| name.trim().to_lowercase() == needle)
        })
        .collect();
    if !exact.is_empty() {
        return exact;
    }
    ordered
        .into_iter()
        .filter(|(_, r)| {
            r.country
                .as_ref()
                .and_then(|c| c.country_name.as_deref())
                .is_some_and(|name| name.to_lowercase().contains(&needle))
        })
        .collect()
}

/// 收集本次渲染需要的全部探索官图 URL（大区纹章、子区域实景图、探索子项官方图标）。
pub(crate) fn collect_explore_asset_urls(
    info: &KuroExploreInfo,
    region_filter: Option<&str>,
) -> Vec<String> {
    let regions = select_regions(info, region_filter);
    let single_mode = region_filter.is_some_and(|s| !s.trim().is_empty());
    let mut seen = HashSet::new();
    let mut urls = Vec::new();
    let mut push = |url: Option<&str>| {
        if let Some(u) = url.map(str::trim).filter(|u| u.starts_with("https://"))
            && urls.len() < MAX_EXPLORE_ASSET_URLS
            && seen.insert(u.to_owned())
        {
            urls.push(u.to_owned());
        }
    };

    for (_, region) in &regions {
        if let Some(country) = region.country.as_ref() {
            push(country.detail_page_image.as_deref());
            push(country.home_page_icon.as_deref());
            push(country.detail_page_area_pic.as_deref());
        }
    }
    for (_, region) in &regions {
        for area in region.areas.as_deref().unwrap_or_default() {
            push(area.area_pic.as_deref());
        }
    }
    // 仅单区深度精查模式需要展示子项图标，全境总览模式只用大区纹章与子区实景图，大幅减轻下载与解码开销
    if single_mode {
        for (_, region) in &regions {
            for area in region.areas.as_deref().unwrap_or_default() {
                for item in area.items.as_deref().unwrap_or_default() {
                    push(item.icon.as_deref());
                }
            }
        }
    }
    urls
}

/// 并发抓取并落盘缓存探索官图（单张失败静默跳过，绝不阻断出图）。
pub(crate) async fn prepare_explore_images(
    store: Option<&PluginAssets>,
    urls: Vec<String>,
) -> BTreeMap<String, Arc<[u8]>> {
    crate::render::assets::fetch_cached_https_images(
        store,
        "explore",
        "bin",
        urls,
        MAX_SINGLE_ASSET_BYTES,
        MAX_TOTAL_ASSET_BYTES,
    )
    .await
}

/// 在渲染线程中把已缓存字节批量解码为 `nuono_canvas::Image`。
pub(crate) fn decode_explore_images(raw: &BTreeMap<String, Arc<[u8]>>) -> BTreeMap<String, Image> {
    crate::render::assets::decode_image_map(raw)
}

/// 从 `KuroExploreInfo` 与已解码官图组装渲染模型。
pub(crate) fn build_explore_card_data(
    uid: &str,
    info: &KuroExploreInfo,
    profile: Option<&crate::overview::OverviewPlayerProfile>,
    is_visitor: bool,
    region_filter: Option<&str>,
    images_by_url: &BTreeMap<String, Image>,
    player_avatar: Option<Image>,
) -> Result<ExploreCardData> {
    let selected = select_regions(info, region_filter);
    let single_region_mode = region_filter.is_some_and(|s| !s.trim().is_empty());
    if single_region_mode && selected.is_empty() {
        let available: Vec<String> = ordered_regions(info)
            .into_iter()
            .filter_map(|(idx, r)| {
                let name = r.country.as_ref()?.country_name.as_deref()?.trim();
                (!name.is_empty()).then(|| format!("{idx} {name}"))
            })
            .collect();
        let hint = if available.is_empty() {
            "当前探索数据为空。".to_owned()
        } else {
            format!(
                "未找到匹配的大区，可输入编号或名称：{}。",
                available.join("、")
            )
        };
        return Err(OverviewUserError(hint).into());
    }

    let mut regions = Vec::with_capacity(selected.len());
    for (region_index, region) in selected {
        let country = region.country.as_ref();
        let name = country
            .and_then(|c| c.country_name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("未知地域")
            .to_owned();
        let progress = region.country_progress.unwrap_or(0.0).clamp(0.0, 100.0);
        let theme = resolve_region_theme(&name, country);
        let crest = country
            .and_then(|c| c.detail_page_image.as_deref())
            .map(str::trim)
            .and_then(|url| images_by_url.get(url).cloned())
            .or_else(|| {
                country
                    .and_then(|c| c.home_page_icon.as_deref())
                    .map(str::trim)
                    .and_then(|url| images_by_url.get(url).cloned())
            });
        let compass = country
            .and_then(|c| c.detail_page_area_pic.as_deref())
            .map(str::trim)
            .and_then(|url| images_by_url.get(url).cloned());

        let mut full_areas = Vec::new();
        let mut partial_areas = Vec::new();
        let mut zero_areas = Vec::new();

        for area in region.areas.as_deref().unwrap_or_default() {
            let area_name = area
                .area_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("未知区域")
                .to_owned();
            let area_progress = area.area_progress.unwrap_or(0.0).clamp(0.0, 100.0);
            let photo = area
                .area_pic
                .as_deref()
                .map(str::trim)
                .and_then(|url| images_by_url.get(url).cloned());
            let raw_items = area.items.as_deref().unwrap_or_default();

            let all_full = if raw_items.is_empty() {
                area_progress >= 99.95
            } else {
                area_progress >= 99.95
                    && raw_items
                        .iter()
                        .all(|it| it.progress.unwrap_or(0.0) >= 99.95)
            };
            let all_zero = area_progress <= 0.05
                && raw_items
                    .iter()
                    .all(|it| it.progress.unwrap_or(0.0) <= 0.05);

            let build_items = |include_completed: bool| -> (Vec<ExploreSubItemView>, usize) {
                let uncompleted_count = raw_items
                    .iter()
                    .filter(|it| it.progress.unwrap_or(0.0) < 99.95)
                    .count();
                let mut list: Vec<ExploreSubItemView> = raw_items
                    .iter()
                    .filter(|it| include_completed || it.progress.unwrap_or(0.0) < 99.95)
                    .map(|it| ExploreSubItemView {
                        name: it
                            .name
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("未知项")
                            .to_owned(),
                        progress: it.progress.unwrap_or(0.0).clamp(0.0, 100.0),
                        icon: it
                            .icon
                            .as_deref()
                            .map(str::trim)
                            .and_then(|url| images_by_url.get(url).cloned()),
                    })
                    .collect();
                list.sort_by(|a, b| {
                    let a_done = a.progress >= 99.95;
                    let b_done = b.progress >= 99.95;
                    a_done.cmp(&b_done).then_with(|| {
                        b.progress
                            .partial_cmp(&a.progress)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                });
                (list, uncompleted_count)
            };

            if all_full {
                let (items, _) = if single_region_mode {
                    build_items(true)
                } else {
                    (Vec::new(), 0)
                };
                full_areas.push(ExploreAreaView {
                    name: area_name,
                    progress: 100.0,
                    photo,
                    items,
                    total_uncompleted: 0,
                });
            } else if all_zero {
                let (items, uncompleted_count) = if single_region_mode {
                    build_items(true)
                } else {
                    (Vec::new(), raw_items.len())
                };
                zero_areas.push(ExploreAreaView {
                    name: area_name,
                    progress: 0.0,
                    photo,
                    items,
                    total_uncompleted: uncompleted_count,
                });
            } else {
                let (items, uncompleted_count) = build_items(single_region_mode);
                partial_areas.push(ExploreAreaView {
                    name: area_name,
                    progress: area_progress,
                    photo,
                    items,
                    total_uncompleted: uncompleted_count,
                });
            }
        }

        // 探索中区域按进度由高到低排列，方便优先收尾
        partial_areas.sort_by(|a, b| {
            b.progress
                .partial_cmp(&a.progress)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let banner_photo = full_areas
            .iter()
            .chain(partial_areas.iter())
            .chain(zero_areas.iter())
            .find_map(|a| a.photo.clone());

        regions.push(ExploreRegionView {
            index: region_index,
            name,
            progress,
            theme,
            crest,
            compass,
            banner_photo,
            full_areas,
            partial_areas,
            zero_areas,
        });
    }

    let nickname = profile
        .and_then(|p| p.nickname.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(if is_visitor {
            "公开探索档案"
        } else {
            "探索档案"
        })
        .to_owned();

    Ok(ExploreCardData {
        player: PlayerCapsuleInfo {
            nickname,
            uid: uid.to_owned(),
            region_badge: is_visitor.then(|| "访客".to_owned()),
            union_level: profile.and_then(|p| p.union_level),
            world_level: profile.and_then(|p| p.world_level),
            avatar: player_avatar,
        },
        is_visitor,
        open_flag: info.open,
        single_region_mode,
        regions,
    })
}

/// 解析大区官方配色（优先直接采用库洛 API 返回的色值，缺省时按大区名回退）。
fn resolve_region_theme(name: &str, country: Option<&KuroExploreCountry>) -> RegionTheme {
    let fallback = match name {
        n if n.contains("瑝珑") => RegionTheme {
            bg: Color::from_hex(0xA89141),
            dark: Color::from_hex(0x705824),
            light: Color::from_hex(0xF3EAAB),
            progress: Color::from_hex(0xD5A500),
        },
        n if n.contains("罗伊") || n.contains("冰原") => RegionTheme {
            bg: Color::from_hex(0x7E9836),
            dark: Color::from_hex(0x4E611B),
            light: Color::from_hex(0xD5E2AB),
            progress: Color::from_hex(0x9BC10A),
        },
        n if n.contains("黎那汐塔") => RegionTheme {
            bg: Color::from_hex(0x9A6B4A),
            dark: Color::from_hex(0x5F3625),
            light: Color::from_hex(0xE8C8AE),
            progress: Color::from_hex(0xD48B56),
        },
        n if n.contains("新联邦") => RegionTheme {
            bg: Color::from_hex(0xAA6541),
            dark: Color::from_hex(0x6C3820),
            light: Color::from_hex(0xEFCBB3),
            progress: Color::from_hex(0xDF7A44),
        },
        n if n.contains("黑海岸") => RegionTheme {
            bg: Color::from_hex(0x4669A0),
            dark: Color::from_hex(0x1F3868),
            light: Color::from_hex(0xBED6F6),
            progress: Color::from_hex(0x4C9BF0),
        },
        _ => RegionTheme {
            bg: Color::from_hex(0x8C7338),
            dark: Color::from_hex(0x4E3F1E),
            light: Color::from_hex(0xEBDCA8),
            progress: Color::from_hex(0xC9982E),
        },
    };
    let parse = |opt: Option<&str>, fb: Color| -> Color {
        opt.and_then(|s| Color::parse_hex(s.trim()).ok())
            .unwrap_or(fb)
    };
    match country {
        Some(c) => RegionTheme {
            bg: parse(c.bg_color.as_deref(), fallback.bg),
            dark: parse(c.detail_page_dark_color.as_deref(), fallback.dark),
            light: parse(c.detail_page_light_color.as_deref(), fallback.light),
            progress: parse(c.detail_page_progress_color.as_deref(), fallback.progress),
        },
        None => fallback,
    }
}

/// 按亮度缩放颜色，用于生成深沉可读的氛围底色。
pub(super) fn scale_rgb(color: Color, factor: f32) -> Color {
    let f = factor.clamp(0.0, 2.0);
    Color::rgba(
        ((f32::from(color.r) * f).round()).clamp(0.0, 255.0) as u8,
        ((f32::from(color.g) * f).round()).clamp(0.0, 255.0) as u8,
        ((f32::from(color.b) * f).round()).clamp(0.0, 255.0) as u8,
        color.a,
    )
}

/// 把两色按比例混合（`t = 0` 偏 `a`，`t = 1` 偏 `b`）。
pub(super) fn mix_rgb(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    Color::rgba(
        (f32::from(a.r) * inv + f32::from(b.r) * t).round() as u8,
        (f32::from(a.g) * inv + f32::from(b.g) * t).round() as u8,
        (f32::from(a.b) * inv + f32::from(b.b) * t).round() as u8,
        255,
    )
}
