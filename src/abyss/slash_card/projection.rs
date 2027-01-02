//! 冥歌海墟与无尽湍渊卡片数据投影与素材拉取模块。

use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use nuono_canvas::Image;
use nuono_plugin::PluginAssets;

use super::super::SlashFilter;
use super::super::tower_card::{decode_tower_images, prepare_tower_images};
use super::{SlashCardData, SlashFloorView, SlashHalfView, SlashRoleSlot};
use crate::{
    catalog::{Catalog, CatalogKind},
    charinfo::CharacterSummary,
    integrations::kuro::KuroSlashRecord,
    overview::{CachedRoleGear, OverviewPlayerProfile},
    render::theme::PlayerCapsuleInfo,
};

const MAX_SLASH_ASSET_URLS: usize = 128;

/// 收集所选海墟范围内全部出战角色头像与信物图标 URL。
pub(crate) fn collect_slash_asset_urls(
    record: &KuroSlashRecord,
    filter: SlashFilter,
) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut urls = Vec::new();
    let Some(diffs) = record.difficulty_list.as_deref() else {
        return urls;
    };
    let mut push_url = |raw: Option<&str>| {
        if urls.len() >= MAX_SLASH_ASSET_URLS {
            return;
        }
        if let Some(u) = raw
            .map(str::trim)
            .filter(|s| {
                (s.starts_with("https://") && !s.ends_with("/null"))
                    || crate::render::assets::is_local_resource_key(s)
            })
            && seen.insert(u.to_owned())
        {
            urls.push(u.to_owned());
        }
    };
    for diff in diffs {
        for ch in diff.challenge_list.as_deref().unwrap_or_default() {
            if !ch.challenge_id.is_some_and(|id| filter.contains(id)) {
                continue;
            }
            for half in ch.half_list.as_deref().unwrap_or_default().iter().flatten() {
                push_url(half.buff_icon.as_deref());
                for role in half.role_list.as_deref().unwrap_or_default().iter().take(3) {
                    push_url(role.icon_url.as_deref());
                }
            }
        }
    }
    urls
}

/// 复用 `abyss/` 本地缓存并发拉取海墟角色头像与信物图标。
pub(crate) async fn prepare_slash_images(
    store: Option<&PluginAssets>,
    urls: Vec<String>,
) -> BTreeMap<String, Arc<[u8]>> {
    prepare_tower_images(store, urls).await
}

pub(crate) fn decode_slash_images(raw: &BTreeMap<String, Arc<[u8]>>) -> BTreeMap<String, Image> {
    decode_tower_images(raw)
}

/// 从 `KuroSlashRecord`、本人角色目录、本地缓存武器精炼与已解码素材组装冥歌海墟视图数据。
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_slash_card_data(
    uid: &str,
    filter: SlashFilter,
    record: &KuroSlashRecord,
    roster: &[CharacterSummary],
    cached_gear: &BTreeMap<u32, CachedRoleGear>,
    catalog: &Catalog,
    profile: Option<&OverviewPlayerProfile>,
    is_visitor: bool,
    player_avatar: Option<Image>,
    images_by_url: &BTreeMap<String, Image>,
) -> SlashCardData {
    let mut roster_by_id: BTreeMap<u32, &CharacterSummary> = BTreeMap::new();
    for role in roster {
        if role.role_id > 0 {
            roster_by_id.insert(role.role_id, role);
        }
    }

    let mut sea_all_score = 0u64;
    let mut sea_max_score = 0u64;
    let mut endless_all_score = 0u64;
    let mut endless_max_score = 0u64;

    let mut endless_floor: Option<SlashFloorView> = None;
    let mut cleared_floors: Vec<SlashFloorView> = Vec::new();
    let mut uncleared_floors: Vec<SlashFloorView> = Vec::new();

    for diff in record.difficulty_list.as_deref().unwrap_or_default() {
        let diff_id = diff.difficulty.unwrap_or(99);
        let diff_name = diff
            .difficulty_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(match diff_id {
                1 => "再生海域-海隙",
                2 => "再生海域-湍渊",
                _ => "冥歌海墟",
            })
            .to_owned();

        match diff_id {
            1 => {
                sea_all_score = diff.all_score.unwrap_or(0);
                sea_max_score = diff.max_score.unwrap_or(0);
            }
            2 => {
                endless_all_score = diff.all_score.unwrap_or(0);
                endless_max_score = diff.max_score.unwrap_or(0);
            }
            _ => {}
        }

        for ch in diff.challenge_list.as_deref().unwrap_or_default() {
            let Some(cid) = ch.challenge_id else {
                continue;
            };
            if !filter.contains(cid) {
                continue;
            }
            let cname = ch
                .challenge_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("第 {cid} 层"));
            let rank = ch
                .rank
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_ascii_uppercase());

            let halves: Vec<SlashHalfView> =
                ch.half_list
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|opt_half| {
                        let half = opt_half.as_ref()?;
                        let roles =
                            half.role_list
                                .as_deref()
                                .unwrap_or_default()
                                .iter()
                                .take(3)
                                .map(|r| {
                                    let role_id = r.role_id.unwrap_or(0);
                                    let roster_hit = roster_by_id.get(&role_id).copied();
                                    let name = roster_hit
                                        .map(|c| c.role_name.clone())
                                        .or_else(|| {
                                            catalog
                                                .entry_for(CatalogKind::Character, role_id)
                                                .map(|e| e.name.clone())
                                        })
                                        .unwrap_or_else(|| format!("#{role_id}"));
                                    let level = r.level.filter(|&lv| lv > 0).or_else(|| {
                                        roster_hit.map(|c| c.level).filter(|&lv| lv > 0)
                                    });
                                    let star_level = roster_hit
                                        .map(|c| c.star_level)
                                        .filter(|&s| s == 4 || s == 5)
                                        .unwrap_or(5);
                                    let gear = cached_gear.get(&role_id).copied();
                                    let chain = r
                                        .chain
                                        .and_then(|c| u8::try_from(c).ok())
                                        .filter(|&c| c <= 6)
                                        .or_else(|| {
                                            roster_hit
                                                .and_then(|c| c.chain_unlock_num)
                                                .and_then(|c| u8::try_from(c).ok())
                                                .filter(|&c| c <= 6)
                                        })
                                        .or_else(|| gear.map(|g| g.chain));
                                    let weapon_resonance = gear.and_then(|g| g.weapon_resonance);
                                    let portrait = r
                                        .icon_url
                                        .as_deref()
                                        .map(str::trim)
                                        .and_then(|u| images_by_url.get(u).cloned());
                                    SlashRoleSlot {
                                        name,
                                        level,
                                        star_level,
                                        chain,
                                        weapon_resonance,
                                        portrait,
                                    }
                                })
                                .collect();
                        let buff_name = half
                            .buff_name
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned);
                        let buff_icon = half
                            .buff_icon
                            .as_deref()
                            .map(str::trim)
                            .and_then(|u| images_by_url.get(u).cloned());
                        Some(SlashHalfView {
                            score: half.score,
                            buff_name,
                            buff_quality: half.buff_quality,
                            buff_icon,
                            roles,
                        })
                    })
                    .collect();

            let view = SlashFloorView {
                challenge_id: cid,
                challenge_name: cname,
                difficulty_name: diff_name.clone(),
                is_endless: cid == 12 || diff_id == 2,
                score: ch.score.unwrap_or(0),
                rank,
                halves,
            };
            if view.is_endless {
                endless_floor = Some(view);
            } else if view.has_record() {
                cleared_floors.push(view);
            } else {
                uncleared_floors.push(view);
            }
        }
    }

    // 常规海墟层按层数降序（高难层优先映入眼帘）
    cleared_floors.sort_by_key(|f| std::cmp::Reverse(f.challenge_id));
    uncleared_floors.sort_by_key(|f| f.challenge_id);

    let nickname = profile
        .and_then(|p| p.nickname.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("漂泊者")
        .to_owned();
    let season_remaining_ms =
        if matches!(filter, SlashFilter::Regeneration | SlashFilter::Floor(12)) {
            record
                .season_end_time
                .filter(|&ms| ms > 0 && ms < 365 * 86_400_000)
        } else {
            None
        };

    SlashCardData {
        player: PlayerCapsuleInfo {
            nickname,
            uid: uid.to_owned(),
            region_badge: is_visitor.then(|| "公开访客".to_owned()),
            union_level: profile.and_then(|p| p.union_level),
            world_level: profile.and_then(|p| p.world_level),
            avatar: player_avatar,
        },
        filter,
        is_unlock: record.is_unlock,
        season_remaining_ms,
        sea_all_score,
        sea_max_score,
        endless_all_score,
        endless_max_score,
        endless_floor,
        cleared_floors,
        uncleared_floors,
    }
}
