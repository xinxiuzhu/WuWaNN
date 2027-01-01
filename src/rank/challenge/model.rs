use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};

use crate::{
    abyss::model::ChallengeSnapshot,
    charinfo::model::CharacterSummary,
    database::challenge_rank::{
        ChallengeRankBuff, ChallengeRankInput, ChallengeRankKind, ChallengeRankPeriod,
        ChallengeRankRole, ChallengeRankSelection, ChallengeRankTeam,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChallengeScope {
    Group,
    Bot,
    Global,
}

#[derive(Clone, Debug)]
pub struct ChallengeRankQuery {
    pub scope: ChallengeScope,
    pub selection: ChallengeRankSelection,
    /// Source response page, distinct from the PNG pages of a complete report.
    pub legacy_remote_page: Option<u8>,
}

pub use crate::utils::error_reply::UserError as ChallengeRankUserError;

impl ChallengeRankQuery {
    pub fn validate(&self) -> Result<()> {
        if self.scope == ChallengeScope::Global {
            ensure!(
                self.selection.period == ChallengeRankPeriod::Current,
                ChallengeRankUserError("总排行接口仅支持本期，不支持上期或指定历史期次。".into())
            );
        }
        if let ChallengeRankPeriod::Explicit(period) = &self.selection.period {
            let valid = match self.selection.kind {
                ChallengeRankKind::Endless => {
                    !period.is_empty()
                        && period.len() <= 20
                        && period.bytes().all(|b| b.is_ascii_digit())
                        && period
                            .parse::<i64>()
                            .is_ok_and(|v| v > 0 && v.to_string() == *period)
                }
                ChallengeRankKind::Matrix => {
                    let parts = period.split('.').collect::<Vec<_>>();
                    period.len() <= 32
                        && parts.len() == 2
                        && parts.iter().all(|p| {
                            !p.is_empty()
                                && p.bytes().all(|b| b.is_ascii_digit())
                                && p.parse::<u32>()
                                    .is_ok_and(|v| v <= 999 && v.to_string() == *p)
                        })
                }
            };
            ensure!(
                valid,
                ChallengeRankUserError(
                    "海墟期次须为来源小时编号；矩阵版本须为主.次版本，例如3.7。".into()
                )
            );
        }
        if let Some(page) = self.legacy_remote_page {
            ensure!(
                (self.selection.kind == ChallengeRankKind::Matrix
                    || self.scope == ChallengeScope::Global)
                    && (1..=5).contains(&page),
                ChallengeRankUserError("远端排行页参数只支持1–5；完整图片明细自动分页。".into())
            );
        }
        Ok(())
    }
}

pub(crate) enum PersonalProjection {
    Ready(ChallengeRankInput),
    Unchanged,
}

fn roster_icon(role: &CharacterSummary) -> Option<&str> {
    role.extra
        .get("roleIconUrl")
        .or_else(|| role.extra.get("iconUrl"))
        .and_then(serde_json::Value::as_str)
}

fn icon_filename(url: &str) -> Option<&str> {
    let stripped = url
        .trim()
        .split(['?', '#'])
        .next()
        .unwrap_or_default();
    let name = stripped.rsplit('/').next().unwrap_or_default();
    (!name.is_empty()).then_some(name)
}

fn role_from_icon(icon: &str, roster: &[CharacterSummary]) -> ChallengeRankRole {
    let exact = roster
        .iter()
        .filter(|role| roster_icon(role) == Some(icon))
        .collect::<Vec<_>>();
    let role = if exact.len() == 1 {
        Some(exact[0])
    } else if let Some(target_file) = icon_filename(icon) {
        let by_file = roster
            .iter()
            .filter(|role| roster_icon(role).and_then(icon_filename) == Some(target_file))
            .collect::<Vec<_>>();
        (by_file.len() == 1).then(|| by_file[0])
    } else {
        None
    };
    ChallengeRankRole {
        role_id: role.map(|r| r.role_id),
        level: role.map(|r| r.level),
        chain: role.and_then(|r| r.chain_unlock_num),
        icon_url: Some(icon.to_owned()),
    }
}

/// One personal response becomes one complete saved record. No rank lookup,
/// third-party upload, inferred score, or other owner's panel participates.
pub(crate) fn save_projection(
    snapshot: &ChallengeSnapshot,
    name: Option<String>,
    roster: &[CharacterSummary],
    observed_at: DateTime<Utc>,
) -> Result<PersonalProjection> {
    match snapshot {
        ChallengeSnapshot::Slash { record, .. } => {
            if record.is_unlock == Some(false) {
                return Ok(PersonalProjection::Unchanged);
            }
            let Some(difficulties) = &record.difficulty_list else {
                return Ok(PersonalProjection::Unchanged);
            };
            let matches = difficulties
                .iter()
                .flat_map(|d| d.challenge_list.iter().flatten().map(move |c| (d, c)))
                .filter(|(_, c)| c.challenge_id == Some(12))
                .collect::<Vec<_>>();
            let Some(&(difficulty, challenge)) = matches.first() else {
                return Ok(PersonalProjection::Unchanged);
            };
            let Some(score) = challenge.score else {
                return Ok(PersonalProjection::Unchanged);
            };
            if score == 0 {
                return Ok(PersonalProjection::Unchanged);
            }
            let Some(remaining) = record.season_end_time else {
                return Ok(PersonalProjection::Unchanged);
            };
            let observed_millis = observed_at.timestamp_millis();
            let finish_millis = observed_millis
                .checked_add(remaining)
                .ok_or_else(|| ChallengeRankUserError("赛季时刻超出可保存范围。".into()))?;
            // 按最近整点取整赛季小时编号，避免接口耗时或时钟误差在整点边界（:59:59 vs :00:01）把同一期玩家拆成两期。
            let season = (finish_millis + 1_800_000).div_euclid(3_600_000);
            ensure!(
                season >= 0,
                ChallengeRankUserError("海墟赛季编号无效，未保存。".into())
            );
            let Some(halves) = &challenge.half_list else {
                return Ok(PersonalProjection::Unchanged);
            };
            let teams = halves
                .iter()
                .map(|half| {
                    half.as_ref().map(|h| ChallengeRankTeam {
                        score: h.score,
                        buffs: Some(vec![ChallengeRankBuff {
                            id: h
                                .buff_icon
                                .as_deref()
                                .and_then(|url| url.rsplit('/').next())
                                .and_then(|filename| filename.split('.').next())
                                .and_then(|id| id.parse::<u32>().ok()),
                            quality: h.buff_quality,
                            name: h.buff_name.clone(),
                            description: h.buff_description.clone(),
                            icon_url: h.buff_icon.clone(),
                        }]),
                        roles: h.role_list.as_ref().map(|roles| {
                            roles
                                .iter()
                                .map(|r| {
                                    let source = r.role_id.and_then(|id| {
                                        roster.iter().find(|role| role.role_id == id)
                                    });
                                    ChallengeRankRole {
                                        role_id: r.role_id,
                                        level: r.level.or_else(|| source.map(|role| role.level)),
                                        chain: r.chain.or_else(|| {
                                            source.and_then(|role| role.chain_unlock_num)
                                        }),
                                        icon_url: r.icon_url.clone(),
                                    }
                                })
                                .collect()
                        }),
                        boss_count: None,
                        pass_boss: None,
                        round: None,
                        role_icons: None,
                    })
                })
                .collect();
            Ok(PersonalProjection::Ready(ChallengeRankInput {
                kind: ChallengeRankKind::Endless,
                period: season.to_string(),
                region: 12,
                difficulty: difficulty.difficulty,
                name,
                score,
                rank_level: challenge.rank.clone(),
                source_end_time: Some(remaining),
                observed_at,
                team_count: u32::try_from(halves.len()).ok(),
                highest_team_index: None,
                highest_team_score: None,
                teams,
                expected_revision: None,
            }))
        }
        ChallengeSnapshot::Matrix(record) => {
            if record.is_unlock == Some(false) {
                return Ok(PersonalProjection::Unchanged);
            }
            let Some(modes) = &record.mode_details else {
                return Ok(PersonalProjection::Unchanged);
            };
            let matching = modes
                .iter()
                .filter(|m| m.mode_id == Some(1))
                .collect::<Vec<_>>();
            let Some(&mode) = matching.first() else {
                return Ok(PersonalProjection::Unchanged);
            };
            if mode.has_record != Some(true) || mode.is_unlock == Some(false) {
                return Ok(PersonalProjection::Unchanged);
            }
            let (Some(score), Some(teams)) = (mode.score, mode.teams.as_ref()) else {
                return Ok(PersonalProjection::Unchanged);
            };
            if teams.is_empty() || teams.iter().any(|t| t.score.is_none()) {
                return Ok(PersonalProjection::Unchanged);
            }
            // Python max retains the first source team on equal scores.
            let mut highest = 0usize;
            for (index, team) in teams.iter().enumerate().skip(1) {
                if team.score > teams[highest].score {
                    highest = index;
                }
            }
            let projected = teams
                .iter()
                .map(|t| {
                    let mut roles = t.role_list.as_ref().map(|roles| {
                        roles
                            .iter()
                            .map(|r| {
                                let source = r
                                    .role_id
                                    .and_then(|id| roster.iter().find(|role| role.role_id == id));
                                ChallengeRankRole {
                                    role_id: r.role_id,
                                    level: source.map(|r| r.level),
                                    chain: source.and_then(|r| r.chain_unlock_num),
                                    icon_url: r.icon_url.clone(),
                                }
                            })
                            .collect::<Vec<_>>()
                    });
                    if let Some(icons) = &t.role_icons {
                        let known_roles = roles.get_or_insert_with(Vec::new);
                        let mut matched = vec![false; known_roles.len()];
                        for icon in icons {
                            // Never derive an ID from a URL filename. Match only
                            // an exact icon from this owner's fresh role list.
                            let projected = role_from_icon(icon, roster);
                            let existing =
                                known_roles.iter().enumerate().position(|(index, role)| {
                                    !matched[index]
                                        && (role.icon_url.as_deref() == Some(icon.as_str())
                                            || (role.icon_url.is_none()
                                                && projected.role_id.is_some()
                                                && role.role_id == projected.role_id))
                                });
                            if let Some(index) = existing {
                                matched[index] = true;
                                if known_roles[index].icon_url.is_none() {
                                    known_roles[index].icon_url = Some(icon.clone());
                                }
                            } else {
                                known_roles.push(projected);
                                matched.push(true);
                            }
                        }
                    }
                    Some(ChallengeRankTeam {
                        score: t.score,
                        buffs: t.buffs.as_ref().map(|buffs| {
                            buffs
                                .iter()
                                .map(|b| ChallengeRankBuff {
                                    id: b.buff_id,
                                    quality: None,
                                    name: b.buff_name.clone(),
                                    description: b.desc.clone(),
                                    icon_url: b.buff_icon.clone(),
                                })
                                .collect()
                        }),
                        roles,
                        boss_count: t.boss_count,
                        pass_boss: t.pass_boss,
                        round: t.round,
                        role_icons: t.role_icons.clone(),
                    })
                })
                .collect::<Vec<_>>();
            let has_role_evidence = projected[highest]
                .as_ref()
                .and_then(|t| t.roles.as_ref())
                .is_some_and(|roles| {
                    roles.iter().any(|r| {
                        r.role_id.is_some_and(|id| id > 0)
                            || r.icon_url
                                .as_deref()
                                .is_some_and(|url| !url.trim().is_empty())
                    })
                });
            if !has_role_evidence {
                return Ok(PersonalProjection::Unchanged);
            }
            let version = crate::rank::SOURCE_RANK_VERSION
                .split('.')
                .take(2)
                .collect::<Vec<_>>()
                .join(".");
            Ok(PersonalProjection::Ready(ChallengeRankInput {
                kind: ChallengeRankKind::Matrix,
                period: version,
                region: 1,
                difficulty: None,
                name,
                score,
                rank_level: mode.rank.map(|rank| format!("原编码{rank}")),
                source_end_time: record.end_time,
                observed_at,
                team_count: u32::try_from(teams.len()).ok(),
                highest_team_index: Some(highest),
                highest_team_score: teams[highest].score,
                teams: projected,
                expected_revision: None,
            }))
        }
        _ => Ok(PersonalProjection::Unchanged),
    }
}
