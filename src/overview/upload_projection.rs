//! Original upload wire projections, independent of local ranking storage.
use std::collections::BTreeMap;

use anyhow::{Result, anyhow, ensure};

use crate::{
    abyss::{TowerRegion, model::ChallengeSnapshot},
    charinfo::CharacterSummary,
    integrations::{
        kuro::{KuroMatrixRecord, KuroMatrixTeam},
        public_content::challenge_rank::{
            AbyssUploadFloor, AbyssUploadRequest, MatrixUploadCharacter, MatrixUploadRequest,
            MatrixUploadTeam, SlashUploadHalf, SlashUploadRequest,
        },
    },
};

pub(crate) enum ChallengeUploadPayload {
    Slash(SlashUploadRequest),
    Matrix(MatrixUploadRequest),
    Abyss(AbyssUploadRequest),
}

impl ChallengeUploadPayload {
    pub(crate) fn description(&self) -> String {
        match self {
            Self::Slash(request) => format!("海墟挑战{}", request.challenge_id),
            Self::Matrix(_) => "矩阵奇点扩张最高分队伍".into(),
            Self::Abyss(request) => format!("深境区{}条满星末层记录", request.abyss_record.len()),
        }
    }

    pub(crate) fn bytes(&self) -> Result<Vec<u8>> {
        let bytes = match self {
            Self::Slash(request) => serde_json::to_vec(request),
            Self::Matrix(request) => serde_json::to_vec(request),
            Self::Abyss(request) => serde_json::to_vec(request),
        }?;
        ensure!(bytes.len() <= 256 * 1024, "上传成绩超过完整请求预算");
        Ok(bytes)
    }
}

pub(crate) fn highest_matrix_team(record: &KuroMatrixRecord) -> Result<&KuroMatrixTeam> {
    let mode = record
        .mode_details
        .as_deref()
        .and_then(|modes| modes.iter().find(|mode| mode.mode_id == Some(1)))
        .ok_or_else(|| anyhow!("缺少奇点扩张记录，本次未上传。"))?;
    ensure!(
        mode.has_record == Some(true),
        "奇点扩张尚无明确战绩，本次未上传。"
    );
    let teams = mode
        .teams
        .as_deref()
        .ok_or_else(|| anyhow!("队伍资料未返回，本次未上传。"))?;
    ensure!(!teams.is_empty(), "没有奇点扩张队伍，本次未上传。");
    let mut highest = None;
    let mut score = 0;
    for team in teams {
        let current = team
            .score
            .ok_or_else(|| anyhow!("队伍分数存在未知项，本次未上传。"))?;
        if highest.is_none() || current > score {
            highest = Some(team);
            score = current;
        }
    }
    highest.ok_or_else(|| anyhow!("没有奇点扩张队伍，本次未上传。"))
}

pub(crate) fn matrix_upload_role_ids(
    record: &KuroMatrixRecord,
    roster: &[CharacterSummary],
) -> Result<Vec<u32>> {
    let team = highest_matrix_team(record)?;
    let icons = team
        .role_icons
        .as_deref()
        .ok_or_else(|| anyhow!("队伍图标未返回，本次未上传。"))?;
    ensure!(!icons.is_empty(), "队伍图标为空，本次未上传。");
    let ids: Vec<_> = icons
        .iter()
        .filter_map(|icon| {
            roster
                .iter()
                .find(|role| {
                    role.extra
                        .get("roleIconUrl")
                        .and_then(serde_json::Value::as_str)
                        == Some(icon.as_str())
                })
                .map(|role| role.role_id)
        })
        .collect();
    ensure!(!ids.is_empty(), "图标未匹配本人实际角色，本次未上传。");
    ensure!(ids.len() <= 64, "上传队伍超过完整角色预算，本次未上传。");
    Ok(ids)
}

pub(crate) fn project(
    uid: &str,
    snapshot: &ChallengeSnapshot,
    roster: &[CharacterSummary],
    chains: &BTreeMap<u32, u8>,
) -> Result<ChallengeUploadPayload> {
    ensure!(
        !uid.is_empty() && uid.len() <= 20 && uid.bytes().all(|b| b.is_ascii_digit()),
        "本人UID无效"
    );
    match snapshot {
        ChallengeSnapshot::Slash { record, .. } => {
            ensure!(record.is_unlock != Some(false), "海墟未解锁，本次未上传。");
            // The upstream upload producer selects difficulty 2's first
            // challenge; local storage separately selects challengeId 12.
            let challenge = record
                .difficulty_list
                .as_deref()
                .and_then(|rows| rows.iter().find(|row| row.difficulty == Some(2)))
                .and_then(|row| row.challenge_list.as_deref())
                .and_then(|rows| rows.first())
                .ok_or_else(|| anyhow!("缺少原协议要求的海墟记录，本次未上传。"))?;
            let rank = challenge
                .rank
                .as_ref()
                .filter(|rank| !rank.is_empty())
                .ok_or_else(|| anyhow!("海墟评级未返回，本次未上传。"))?
                .to_lowercase();
            let halves = challenge
                .half_list
                .as_deref()
                .ok_or_else(|| anyhow!("海墟半场资料未返回，本次未上传。"))?;
            ensure!(!halves.is_empty(), "海墟半场资料为空，本次未上传。");
            let mut half_list = Vec::new();
            for half in halves.iter().flatten() {
                let roles = half
                    .role_list
                    .as_deref()
                    .ok_or_else(|| anyhow!("海墟角色资料未返回，本次未上传。"))?;
                let char_ids = roles
                    .iter()
                    .map(|role| {
                        role.role_id
                            .filter(|id| *id > 0)
                            .ok_or_else(|| anyhow!("海墟角色ID存在未知项，本次未上传。"))
                    })
                    .collect::<Result<Vec<_>>>()?;
                half_list.push(SlashUploadHalf {
                    buff_icon: half
                        .buff_icon
                        .clone()
                        .ok_or_else(|| anyhow!("海墟增益图标未返回，本次未上传。"))?,
                    buff_name: half
                        .buff_name
                        .clone()
                        .ok_or_else(|| anyhow!("海墟增益名称未返回，本次未上传。"))?,
                    buff_quality: half
                        .buff_quality
                        .ok_or_else(|| anyhow!("海墟增益品质未返回，本次未上传。"))?,
                    char_ids,
                    score: half
                        .score
                        .ok_or_else(|| anyhow!("海墟半场分数未返回，本次未上传。"))?,
                });
            }
            Ok(ChallengeUploadPayload::Slash(SlashUploadRequest {
                waves_id: uid.into(),
                challenge_id: challenge
                    .challenge_id
                    .filter(|id| *id > 0)
                    .ok_or_else(|| anyhow!("海墟挑战ID未返回，本次未上传。"))?,
                challenge_name: challenge
                    .challenge_name
                    .clone()
                    .ok_or_else(|| anyhow!("海墟挑战名称未返回，本次未上传。"))?,
                half_list,
                rank,
                score: challenge
                    .score
                    .ok_or_else(|| anyhow!("海墟总分未返回，本次未上传。"))?,
            }))
        }
        ChallengeSnapshot::Matrix(record) => {
            ensure!(record.is_unlock != Some(false), "矩阵未解锁，本次未上传。");
            let team = highest_matrix_team(record)?;
            let mode = record
                .mode_details
                .as_deref()
                .and_then(|rows| rows.iter().find(|row| row.mode_id == Some(1)))
                .ok_or_else(|| anyhow!("奇点扩张记录未返回，本次未上传。"))?;
            let ids = matrix_upload_role_ids(record, roster)?;
            let char_infos = ids
                .into_iter()
                .map(|id| {
                    let chain = chains.get(&id).copied().ok_or_else(|| {
                        anyhow!("最高队伍缺少本人本次查询的真实链数，本次未上传。")
                    })?;
                    ensure!(chain <= 6, "角色链数无效，本次未上传。");
                    Ok(MatrixUploadCharacter { char_id: id, chain })
                })
                .collect::<Result<Vec<_>>>()?;
            let buffs = team
                .buffs
                .as_deref()
                .ok_or_else(|| anyhow!("矩阵增益资料未返回，本次未上传。"))?;
            let buff_icon = match buffs.first() {
                None => String::new(), // Explicitly known empty buffs.
                Some(buff) => buff
                    .buff_icon
                    .clone()
                    .ok_or_else(|| anyhow!("矩阵增益图标未返回，本次未上传。"))?,
            };
            Ok(ChallengeUploadPayload::Matrix(MatrixUploadRequest {
                waves_id: uid.into(),
                team: MatrixUploadTeam {
                    char_infos,
                    score: team
                        .score
                        .ok_or_else(|| anyhow!("最高队伍分数未返回，本次未上传。"))?,
                    buff_icon,
                },
                total_score: mode
                    .score
                    .ok_or_else(|| anyhow!("矩阵总分未返回，本次未上传。"))?,
                team_count: u32::try_from(
                    mode.teams
                        .as_ref()
                        .ok_or_else(|| anyhow!("矩阵队伍未返回"))?
                        .len(),
                )?,
            }))
        }
        ChallengeSnapshot::Tower {
            region: TowerRegion::Deep,
            record,
        } => {
            ensure!(record.is_unlock != Some(false), "深塔未解锁，本次未上传。");
            let difficulties = record
                .difficulty_list
                .as_deref()
                .ok_or_else(|| anyhow!("深塔地区资料未返回，本次未上传。"))?;
            let mut abyss_record = Vec::new();
            for difficulty in difficulties
                .iter()
                .filter(|row| row.difficulty_name.as_deref() == Some("深境区"))
            {
                let areas = difficulty
                    .tower_area_list
                    .as_deref()
                    .ok_or_else(|| anyhow!("深境区塔资料未返回，本次未上传。"))?;
                for area in areas {
                    let Some(floors) = area.floor_list.as_deref() else {
                        continue;
                    };
                    if floors.len() <= 1 {
                        continue;
                    }
                    let floor = floors.last().ok_or_else(|| anyhow!("深境区楼层资料缺失"))?;
                    if floor.star != Some(3) {
                        continue;
                    }
                    let Some(roles) = floor.role_list.as_deref() else {
                        continue;
                    };
                    if roles.is_empty() {
                        continue;
                    }
                    let area_name = area
                        .area_name
                        .clone()
                        .ok_or_else(|| anyhow!("深塔名称未返回，本次未上传。"))?;
                    let letter = match area_name.as_str() {
                        "残响之塔" => "l",
                        "深境之塔" => "m",
                        "回音之塔" => "r",
                        _ => return Err(anyhow!("深塔名称不在原上传协议内，本次未上传。")),
                    };
                    ensure!(
                        floor.floor == Some(4),
                        "深塔楼层不在原上传协议内，本次未上传。"
                    );
                    let char_ids = roles
                        .iter()
                        .map(|role| {
                            role.role_id
                                .filter(|id| *id > 0)
                                .ok_or_else(|| anyhow!("深塔角色ID存在未知项，本次未上传。"))
                        })
                        .collect::<Result<Vec<_>>>()?;
                    abyss_record.push(AbyssUploadFloor {
                        area_type: format!("{letter}4"),
                        area_name,
                        floor: 4,
                        char_ids,
                    });
                }
            }
            ensure!(
                !abyss_record.is_empty(),
                "没有符合原协议的深境区满星末层，本次未上传。"
            );
            Ok(ChallengeUploadPayload::Abyss(AbyssUploadRequest {
                waves_id: uid.into(),
                abyss_record,
                version: crate::rank::SOURCE_RANK_VERSION.into(),
            }))
        }
        _ => Err(anyhow!("该挑战没有原上传协议，本次未上传。")),
    }
}
