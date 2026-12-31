//! 终焉矩阵（奇点扩张）资源 URL 采集、缓存拉取与战绩数据投影。

use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use nuono_canvas::Image;
use nuono_plugin::PluginAssets;

use crate::{
    abyss::{
        model::ChallengeRoleMetadata,
        tower_card::{decode_tower_images, prepare_tower_images},
    },
    catalog::{Catalog, CatalogKind},
    charinfo::CharacterSummary,
    integrations::kuro::{KuroMatrixMode, KuroMatrixRecord, KuroMatrixTeam},
    overview::{CachedRoleGear, OverviewPlayerProfile},
    render::theme::PlayerCapsuleInfo,
};

use super::{
    MAX_MATRIX_ASSET_URLS, MatrixBuffView, MatrixCardData, MatrixRoleSlot, MatrixSingularityView,
    MatrixTeamView, SINGULARITY_MODE_ID,
};

/// 收集终焉矩阵（奇点扩张）全部角色头像与增益图标 URL。
pub(crate) fn collect_matrix_asset_urls(
    record: &KuroMatrixRecord,
    roster: &[CharacterSummary],
) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut urls = Vec::new();
    let Some(modes) = record.mode_details.as_deref() else {
        return urls;
    };
    let roster_icon_by_id: BTreeMap<u32, &str> = roster
        .iter()
        .filter_map(|c| {
            let icon = c
                .extra
                .get("roleIconUrl")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            Some((c.role_id, icon))
        })
        .collect();

    let mut push_url = |raw: Option<&str>| {
        if urls.len() >= MAX_MATRIX_ASSET_URLS {
            return;
        }
        let Some(u) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return;
        };
        if seen.insert(u.to_owned()) {
            urls.push(u.to_owned());
        }
    };

    for mode in modes {
        if mode.mode_id != Some(SINGULARITY_MODE_ID) {
            continue;
        }
        for team in mode.teams.as_deref().unwrap_or_default() {
            if let Some(roles) = team.role_list.as_deref() {
                for r in roles {
                    let fallback = r.role_id.and_then(|id| roster_icon_by_id.get(&id).copied());
                    push_url(r.icon_url.as_deref().or(fallback));
                }
            }
            if let Some(icons) = team.role_icons.as_deref() {
                for icon in icons {
                    push_url(Some(icon.as_str()));
                }
            }
            for buff in team.buffs.as_deref().unwrap_or_default() {
                push_url(buff.buff_icon.as_deref());
            }
        }
    }
    urls
}

/// 并发加载并缓存矩阵角色头像与增益图标（复用 `data/wuwann/assets/abyss/` 目录）。
pub(crate) async fn prepare_matrix_images(
    store: Option<&PluginAssets>,
    urls: Vec<String>,
) -> BTreeMap<String, Arc<[u8]>> {
    prepare_tower_images(store, urls).await
}

/// 解码矩阵角色头像与增益图标字节流。
pub(crate) fn decode_matrix_images(raw: &BTreeMap<String, Arc<[u8]>>) -> BTreeMap<String, Image> {
    decode_tower_images(raw)
}

/// 组装终焉矩阵（奇点扩张）渲染数据。
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_matrix_card_data(
    uid: &str,
    record: &KuroMatrixRecord,
    roster: &[CharacterSummary],
    cached_gear: &BTreeMap<u32, CachedRoleGear>,
    catalog: &Catalog,
    profile: Option<&OverviewPlayerProfile>,
    is_visitor: bool,
    player_avatar: Option<Image>,
    images_by_url: &BTreeMap<String, Image>,
) -> MatrixCardData {
    let metadata = ChallengeRoleMetadata::from_roster(roster);
    let roster_by_id: BTreeMap<u32, &CharacterSummary> =
        roster.iter().map(|c| (c.role_id, c)).collect();

    let raw_mode = record
        .mode_details
        .as_deref()
        .and_then(|list| list.iter().find(|m| m.mode_id == Some(SINGULARITY_MODE_ID)));

    let singularity = build_singularity_view(
        raw_mode,
        &metadata,
        &roster_by_id,
        cached_gear,
        catalog,
        images_by_url,
    );

    let nickname = profile
        .and_then(|p| p.nickname.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("漂泊者")
        .to_owned();

    MatrixCardData {
        player: PlayerCapsuleInfo {
            nickname,
            uid: uid.to_owned(),
            region_badge: is_visitor.then(|| "公开访客".to_owned()),
            union_level: profile.and_then(|p| p.union_level),
            world_level: profile.and_then(|p| p.world_level),
            avatar: player_avatar,
        },
        is_visitor,
        is_unlock: record.is_unlock,
        singularity,
    }
}

fn build_singularity_view(
    raw: Option<&KuroMatrixMode>,
    metadata: &ChallengeRoleMetadata,
    roster_by_id: &BTreeMap<u32, &CharacterSummary>,
    cached_gear: &BTreeMap<u32, CachedRoleGear>,
    catalog: &Catalog,
    images_by_url: &BTreeMap<String, Image>,
) -> MatrixSingularityView {
    let Some(raw) = raw else {
        return MatrixSingularityView {
            is_unlock: None,
            has_record: false,
            score: 0,
            round: None,
            pass_boss: None,
            boss_count: None,
            teams: Vec::new(),
        };
    };

    let teams: Vec<MatrixTeamView> = raw
        .teams
        .as_deref()
        .unwrap_or_default()
        .iter()
        .enumerate()
        .map(|(idx, team)| {
            build_team_view(
                idx + 1,
                team,
                metadata,
                roster_by_id,
                cached_gear,
                catalog,
                images_by_url,
            )
        })
        .collect();

    let score = raw.score.unwrap_or(0);
    let has_record = raw.has_record.unwrap_or(score > 0 || !teams.is_empty());

    MatrixSingularityView {
        is_unlock: raw.is_unlock,
        has_record,
        score,
        round: raw.round,
        pass_boss: raw.pass_boss,
        boss_count: raw.boss_count,
        teams,
    }
}

fn build_team_view(
    index: usize,
    team: &KuroMatrixTeam,
    metadata: &ChallengeRoleMetadata,
    roster_by_id: &BTreeMap<u32, &CharacterSummary>,
    cached_gear: &BTreeMap<u32, CachedRoleGear>,
    catalog: &Catalog,
    images_by_url: &BTreeMap<String, Image>,
) -> MatrixTeamView {
    let mut roles = Vec::new();
    if let Some(role_list) = team.role_list.as_deref().filter(|list| !list.is_empty()) {
        for r in role_list.iter().take(3) {
            let role_id = r.role_id.unwrap_or(0);
            let roster_hit = (role_id > 0)
                .then(|| roster_by_id.get(&role_id).copied())
                .flatten();
            let name = roster_hit.map(|c| c.role_name.clone()).or_else(|| {
                (role_id > 0)
                    .then(|| {
                        catalog
                            .entry_for(CatalogKind::Character, role_id)
                            .map(|e| e.name.clone())
                    })
                    .flatten()
            });
            let star_level = roster_hit
                .map(|c| c.star_level)
                .filter(|&s| s == 4 || s == 5)
                .unwrap_or(5);
            let gear = (role_id > 0)
                .then(|| cached_gear.get(&role_id).copied())
                .flatten();
            let chain = roster_hit
                .and_then(|c| c.chain_unlock_num)
                .and_then(|c| u8::try_from(c).ok())
                .filter(|&c| c <= 6)
                .or_else(|| gear.map(|g| g.chain));
            let icon_url = r.icon_url.as_deref().map(str::trim).or_else(|| {
                roster_hit.and_then(|c| {
                    c.extra
                        .get("roleIconUrl")
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim)
                })
            });
            let portrait = icon_url.and_then(|u| images_by_url.get(u).cloned());
            roles.push(MatrixRoleSlot {
                role_id,
                name,
                star_level,
                chain,
                portrait,
            });
        }
    } else if let Some(role_icons) = team.role_icons.as_deref() {
        for raw_url in role_icons.iter().take(3) {
            let url = raw_url.trim();
            if url.is_empty() {
                continue;
            }
            let identity = metadata.by_icon(url);
            let role_id = identity.map(|id| id.id).unwrap_or(0);
            let roster_hit = (role_id > 0)
                .then(|| roster_by_id.get(&role_id).copied())
                .flatten();
            let name = identity
                .map(|id| id.name.clone())
                .or_else(|| roster_hit.map(|c| c.role_name.clone()));
            let star_level = roster_hit
                .map(|c| c.star_level)
                .filter(|&s| s == 4 || s == 5)
                .unwrap_or(5);
            let gear = (role_id > 0)
                .then(|| cached_gear.get(&role_id).copied())
                .flatten();
            let chain = identity
                .and_then(|id| id.chain)
                .or_else(|| gear.map(|g| g.chain));
            let portrait = images_by_url.get(url).cloned();
            roles.push(MatrixRoleSlot {
                role_id,
                name,
                star_level,
                chain,
                portrait,
            });
        }
    }

    let buffs = team
        .buffs
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter_map(|b| {
            let name = b
                .buff_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let desc = b
                .desc
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let icon = b
                .buff_icon
                .as_deref()
                .map(str::trim)
                .and_then(|u| images_by_url.get(u).cloned());
            if name.is_none() && icon.is_none() {
                return None;
            }
            Some(MatrixBuffView {
                name: name.unwrap_or_else(|| "矩阵协议增益".to_owned()),
                desc,
                icon,
            })
        })
        .collect();

    MatrixTeamView {
        index,
        score: team.score.unwrap_or(0),
        round: team.round,
        pass_boss: team.pass_boss,
        boss_count: team.boss_count,
        roles,
        buffs,
    }
}
