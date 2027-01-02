//! 探索、皮肤、打牌、伴行与各类挑战战绩的受权会话拉取编排。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

use anyhow::{Result, anyhow, ensure};

use crate::abyss::{
    ChallengeQuery,
    model::{ChallengeRoleMetadata, ChallengeSnapshot},
};
use crate::bind::session::RoleSession;
use crate::charinfo::CharacterSummary;

use super::{
    AccountOverview, CachedRoleGear, ChallengeRankContext, OverviewData, OverviewKind,
    OverviewPlayerProfile,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChallengeAuxMode {
    Standard,
    WithRank,
    ForUpload,
}

pub(crate) async fn fetch_overview(
    session: &RoleSession,
    kind: OverviewKind,
) -> Result<AccountOverview> {
    fetch_overview_with_mode(session, kind, ChallengeAuxMode::Standard).await
}

pub(crate) async fn fetch_overview_with_challenge_rank(
    session: &RoleSession,
    kind: OverviewKind,
) -> Result<AccountOverview> {
    fetch_overview_with_mode(session, kind, ChallengeAuxMode::WithRank).await
}

pub(crate) async fn fetch_overview_for_challenge_upload(
    session: &RoleSession,
    kind: OverviewKind,
) -> Result<AccountOverview> {
    fetch_overview_with_mode(session, kind, ChallengeAuxMode::ForUpload).await
}

async fn fetch_overview_with_mode(
    session: &RoleSession,
    kind: OverviewKind,
    mode: ChallengeAuxMode,
) -> Result<AccountOverview> {
    session.require_cn("探索/皮肤/战绩总览")?;
    session.ensure_current().await?;
    let client = session.kuro_client();
    let uid = session.uid();
    let server = session.server_id();
    // 触发库街区从游戏服同步最新战绩，避免玩家刚打完矩阵/深塔/海墟仍读到库街区旧缓存。
    refresh_kuro_overview_data(&client, uid, server).await?;
    let mut player_profile = None;
    let mut cached_role_gear = BTreeMap::new();
    let mut challenge_rank = None;

    let data = match kind {
        OverviewKind::Explore => {
            let (explore_res, base_res) = tokio::join!(
                client.explore(uid, server),
                client.role_base_info(uid, server),
            );
            let explore = explore_res?;
            if let Ok(info) = base_res {
                player_profile = Some(OverviewPlayerProfile {
                    nickname: Some(info.name).filter(|s| !s.trim().is_empty()),
                    union_level: (info.level > 0).then_some(info.level),
                    world_level: (info.world_level > 0).then_some(info.world_level),
                });
            }
            OverviewData::Explore(explore)
        }
        OverviewKind::Skins => {
            let (skins_res, base_res) = tokio::join!(
                client.skins(uid, server),
                client.role_base_info(uid, server)
            );
            let skins = skins_res?;
            if let Ok(info) = base_res {
                player_profile = Some(OverviewPlayerProfile {
                    nickname: Some(info.name).filter(|s| !s.trim().is_empty()),
                    union_level: (info.level > 0).then_some(info.level),
                    world_level: (info.world_level > 0).then_some(info.world_level),
                });
            }
            OverviewData::Skins(skins)
        }
        OverviewKind::More => {
            let (more_res, base_res) = tokio::join!(
                client.more_activity(uid, server),
                client.role_base_info(uid, server),
            );
            let more = more_res?;
            if let Ok(info) = base_res {
                player_profile = Some(OverviewPlayerProfile {
                    nickname: Some(info.name).filter(|s| !s.trim().is_empty()),
                    union_level: (info.level > 0).then_some(info.level),
                    world_level: (info.world_level > 0).then_some(info.world_level),
                });
            }
            OverviewData::More(more)
        }
        OverviewKind::Companion => OverviewData::Companion(
            crate::companion::session::fetch_companion_snapshot(session).await?,
        ),
        OverviewKind::Challenge(query) => {
            let include_rank = matches!(
                mode,
                ChallengeAuxMode::WithRank | ChallengeAuxMode::ForUpload
            );
            let include_upload = mode == ChallengeAuxMode::ForUpload;
            if matches!(
                query,
                ChallengeQuery::Tower(_)
                    | ChallengeQuery::Hologram
                    | ChallengeQuery::Slash(_)
                    | ChallengeQuery::Matrix
            ) || (include_rank
                && matches!(query, ChallengeQuery::Slash(_) | ChallengeQuery::Matrix))
                || include_upload
            {
                let detail = async {
                    let snapshot = fetch_challenge_snapshot(session, query).await?;
                    Ok::<_, anyhow::Error>((snapshot, chrono::Utc::now()))
                };
                let auxiliary = async {
                    if matches!(
                        query,
                        ChallengeQuery::Tower(_)
                            | ChallengeQuery::Hologram
                            | ChallengeQuery::Slash(_)
                            | ChallengeQuery::Matrix
                    ) {
                        let roster_fut = tokio::time::timeout(
                            Duration::from_secs(12),
                            client.character_roster(uid, server),
                        );
                        let base_fut = tokio::time::timeout(
                            Duration::from_secs(12),
                            client.role_base_info(uid, server),
                        );
                        let (roster_res, base_res) = tokio::join!(roster_fut, base_fut);
                        let profile = match base_res {
                            Ok(Ok(info)) => Some(OverviewPlayerProfile {
                                nickname: Some(info.name).filter(|s| !s.trim().is_empty()),
                                union_level: (info.level > 0).then_some(info.level),
                                world_level: (info.world_level > 0).then_some(info.world_level),
                            }),
                            _ => None,
                        };
                        let name = profile.as_ref().and_then(|p| p.nickname.clone());
                        match roster_res {
                            Ok(Ok(roster)) => (profile, name, roster.role_list),
                            _ => (profile, name, Vec::new()),
                        }
                    } else {
                        let (name, roster) = fetch_challenge_rank_auxiliary(session).await;
                        (None, name, roster)
                    }
                };
                let (detail, (aux_profile, name, roster)) = tokio::join!(detail, auxiliary);
                if aux_profile.is_some() {
                    player_profile = aux_profile;
                }
                let (snapshot, observed_at) = detail?;
                let gear_role_ids = collect_challenge_gear_role_ids(&snapshot, &roster);
                if !gear_role_ids.is_empty()
                    && let Ok(Some(binding)) = session
                        .repository()
                        .binding_for_owner(session.owner(), uid)
                        .await
                    && binding.server_id.as_deref() == server
                {
                    let id_list: Vec<u32> = gear_role_ids.into_iter().collect();
                    for block in id_list.chunks(64) {
                        if let Ok(entries) = session
                            .repository()
                            .cached_characters(session.owner(), &binding, block)
                            .await
                        {
                            for entry in entries {
                                let Some(snap) = entry.snapshot else {
                                    continue;
                                };
                                let detail = snap.detail;
                                if detail.role.role_id != entry.summary.role_id {
                                    continue;
                                }
                                let chain = detail
                                    .chain_list
                                    .iter()
                                    .filter(|c| c.unlocked)
                                    .count()
                                    .min(6) as u8;
                                let weapon_resonance = detail
                                    .weapon_data
                                    .reson_level
                                    .and_then(|r| u8::try_from(r).ok())
                                    .filter(|&r| (1..=5).contains(&r));
                                cached_role_gear.insert(
                                    detail.role.role_id,
                                    CachedRoleGear {
                                        chain,
                                        weapon_resonance,
                                    },
                                );
                            }
                        }
                    }
                }
                let mut upload_chains = BTreeMap::new();
                if include_upload
                    && matches!(&snapshot, ChallengeSnapshot::Matrix(_))
                    && let Ok(Ok(chains)) = tokio::time::timeout(
                        Duration::from_secs(25),
                        fetch_challenge_upload_chains(session, &snapshot, &roster),
                    )
                    .await
                {
                    upload_chains = chains;
                }
                challenge_rank = Some(ChallengeRankContext {
                    name,
                    roster,
                    observed_at,
                    upload_chains,
                });
                OverviewData::Challenge(snapshot)
            } else {
                OverviewData::Challenge(fetch_challenge_snapshot(session, query).await?)
            }
        }
    };

    Ok(AccountOverview {
        proof: session.overview_proof(),
        data,
        player_profile,
        cached_role_gear,
        challenge_rank,
    })
}

/// 触发库街区同步最新战绩数据；仅在未登录、维护或限流时中断，其余偶发抖动降级继续查询。
async fn refresh_kuro_overview_data(
    client: &crate::integrations::kuro::KuroClient<crate::integrations::kuro::ManagedKuroTransport>,
    uid: &str,
    server: Option<&str>,
) -> Result<()> {
    match tokio::time::timeout(
        Duration::from_secs(6),
        client.refresh_panel_data(uid, server),
    )
    .await
    {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => {
            if crate::integrations::kuro::is_kuro_unauthorized(&error)
                || crate::integrations::kuro::is_kuro_service_unavailable(&error)
                || error.chain().any(|cause| {
                    cause
                        .downcast_ref::<nuono_plugin::PluginServiceError>()
                        .is_some_and(nuono_plugin::PluginServiceError::is_rate_limited)
                })
            {
                return Err(error);
            }
            tracing::debug!(uid, %error, "库街区战绩前置同步未确认，继续尝试读取战绩");
            Ok(())
        }
        Err(_) => {
            tracing::debug!(uid, "库街区战绩前置同步超时，继续尝试读取战绩");
            Ok(())
        }
    }
}

fn collect_challenge_gear_role_ids(
    snapshot: &ChallengeSnapshot,
    roster: &[CharacterSummary],
) -> BTreeSet<u32> {
    let mut gear_role_ids = BTreeSet::new();
    match snapshot {
        ChallengeSnapshot::Tower { region, record } => {
            if let Some(diffs) = record.difficulty_list.as_deref() {
                for diff in diffs {
                    if diff.difficulty_name.as_deref() != Some(region.name()) {
                        continue;
                    }
                    for area in diff.tower_area_list.as_deref().unwrap_or_default() {
                        for floor in area.floor_list.as_deref().unwrap_or_default() {
                            for role in floor.role_list.as_deref().unwrap_or_default() {
                                if let Some(id) = role.role_id
                                    && id > 0
                                {
                                    gear_role_ids.insert(id);
                                }
                            }
                        }
                    }
                }
            }
        }
        ChallengeSnapshot::Hologram(record) => {
            let mut counts: HashMap<&str, usize> = HashMap::new();
            for c in roster {
                let name = c.role_name.trim();
                if !name.is_empty() {
                    *counts.entry(name).or_insert(0) += 1;
                }
            }
            let mut unique_id: HashMap<&str, u32> = HashMap::new();
            for c in roster {
                let name = c.role_name.trim();
                if counts.get(name).copied() == Some(1) && c.role_id > 0 {
                    unique_id.insert(name, c.role_id);
                }
            }
            if let Some(groups) = &record.challenge_info {
                for challenges in groups.values() {
                    for ch in challenges {
                        for role in ch.roles.as_deref().unwrap_or_default() {
                            if let Some(name) = role.role_name.as_deref().map(str::trim)
                                && let Some(&id) = unique_id.get(name)
                            {
                                gear_role_ids.insert(id);
                            }
                        }
                    }
                }
            }
        }
        ChallengeSnapshot::Slash { filter, record } => {
            if let Some(diffs) = record.difficulty_list.as_deref() {
                for diff in diffs {
                    for ch in diff.challenge_list.as_deref().unwrap_or_default() {
                        if !ch.challenge_id.is_some_and(|id| filter.contains(id)) {
                            continue;
                        }
                        for half in ch.half_list.as_deref().unwrap_or_default().iter().flatten() {
                            for role in half.role_list.as_deref().unwrap_or_default() {
                                if let Some(id) = role.role_id
                                    && id > 0
                                {
                                    gear_role_ids.insert(id);
                                }
                            }
                        }
                    }
                }
            }
        }
        ChallengeSnapshot::Matrix(record) => {
            let metadata = ChallengeRoleMetadata::from_roster(roster);
            for m in record.mode_details.as_deref().unwrap_or_default() {
                if m.mode_id != Some(1) {
                    continue;
                }
                for team in m.teams.as_deref().unwrap_or_default() {
                    for role in team.role_list.as_deref().unwrap_or_default() {
                        if let Some(id) = role.role_id
                            && id > 0
                        {
                            gear_role_ids.insert(id);
                        }
                    }
                    for icon in team.role_icons.as_deref().unwrap_or_default() {
                        if let Some(identity) = metadata.by_icon(icon.trim())
                            && identity.id > 0
                        {
                            gear_role_ids.insert(identity.id);
                        }
                    }
                }
            }
        }
    }
    gear_role_ids
}

async fn fetch_challenge_snapshot(
    session: &RoleSession,
    query: ChallengeQuery,
) -> Result<ChallengeSnapshot> {
    let client = session.kuro_client();
    let uid = session.uid();
    let server = session.server_id();
    Ok(match query {
        ChallengeQuery::Tower(region) => ChallengeSnapshot::Tower {
            region,
            record: client.tower_record(uid, server).await?,
        },
        ChallengeQuery::Hologram => {
            ChallengeSnapshot::Hologram(client.hologram_record(uid, server).await?)
        }
        ChallengeQuery::Slash(filter) => ChallengeSnapshot::Slash {
            filter,
            record: client.slash_record(uid, server).await?,
        },
        ChallengeQuery::Matrix => {
            ChallengeSnapshot::Matrix(client.matrix_record(uid, server).await?)
        }
    })
}

async fn fetch_challenge_upload_chains(
    session: &RoleSession,
    snapshot: &ChallengeSnapshot,
    roster: &[CharacterSummary],
) -> Result<BTreeMap<u32, u8>> {
    let ChallengeSnapshot::Matrix(record) = snapshot else {
        return Ok(BTreeMap::new());
    };
    let mut seen = BTreeSet::new();
    let ids: Vec<_> = super::upload_projection::matrix_upload_role_ids(record, roster)?
        .into_iter()
        .filter(|id| seen.insert(*id))
        .collect();
    let mut chains = BTreeMap::new();
    for block in ids.chunks(4) {
        session.ensure_current().await?;
        let (a, b, c, d) = tokio::join!(
            fetch_challenge_upload_chain(session, block.first().copied()),
            fetch_challenge_upload_chain(session, block.get(1).copied()),
            fetch_challenge_upload_chain(session, block.get(2).copied()),
            fetch_challenge_upload_chain(session, block.get(3).copied()),
        );
        for result in [a, b, c, d].into_iter().flatten() {
            let (id, count) = result?;
            chains.insert(id, count);
        }
    }
    session.ensure_current().await?;
    Ok(chains)
}

async fn fetch_challenge_upload_chain(
    session: &RoleSession,
    id: Option<u32>,
) -> Option<Result<(u32, u8)>> {
    let id = id?;
    let client = session.kuro_client();
    let uid = session.uid();
    let server = session.server_id();
    Some(
        async move {
            let detail = tokio::time::timeout(
                Duration::from_secs(10),
                client.character_detail(uid, server, id),
            )
            .await
            .map_err(|_| anyhow!("本人矩阵链数查询超时"))??;
            ensure!(detail.role.role_id == id, "本人角色详情与上传队伍不匹配");
            let mut orders = BTreeSet::new();
            ensure!(
                detail.chain_list.len() <= 6
                    && detail
                        .chain_list
                        .iter()
                        .all(|node| (1..=6).contains(&node.order) && orders.insert(node.order)),
                "本人角色链节点无效"
            );
            let count = u8::try_from(
                detail
                    .chain_list
                    .iter()
                    .filter(|node| node.unlocked)
                    .count(),
            )?;
            ensure!(count <= 6, "本人角色链数无效");
            Ok((id, count))
        }
        .await,
    )
}

async fn fetch_challenge_rank_auxiliary(
    session: &RoleSession,
) -> (Option<String>, Vec<CharacterSummary>) {
    let client = session.kuro_client();
    let uid = session.uid();
    let server = session.server_id();
    let profile = async {
        let data = client.role_base_info_payload(uid, server).await?;
        ensure!(data.is_object(), "挑战账号资料格式无效");
        if let Some(id) = data.get("id").filter(|value| !value.is_null()) {
            let actual_uid = id
                .as_str()
                .map(str::to_owned)
                .or_else(|| id.as_u64().map(|value| value.to_string()))
                .ok_or_else(|| anyhow!("挑战账号UID格式无效"))?;
            ensure!(actual_uid == uid, "挑战资料与本人绑定不匹配");
        }
        data.get("name")
            .filter(|value| !value.is_null())
            .map(|value| -> Result<String> {
                let name = value
                    .as_str()
                    .ok_or_else(|| anyhow!("挑战账号名称格式无效"))?;
                ensure!(
                    name.len() <= 1024 && !name.chars().any(char::is_control),
                    "挑战账号名称无效"
                );
                Ok(name.to_owned())
            })
            .transpose()
    };
    let roster = client.character_roster(uid, server);
    let budget = Duration::from_secs(12);
    let (profile, roster) = tokio::join!(
        tokio::time::timeout(budget, profile),
        tokio::time::timeout(budget, roster),
    );
    let name = match profile {
        Ok(Ok(name)) => name,
        _ => None,
    };
    let roster = match roster {
        Ok(Ok(roster)) => roster.role_list,
        _ => Vec::new(),
    };
    (name, roster)
}
