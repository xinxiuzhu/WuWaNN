//! 公开访客资料与访客装备的受权会话拉取编排。

use anyhow::{Result, ensure};

use crate::abyss::{ChallengeQuery, SlashFilter, model::ChallengeSnapshot};
use crate::bind::session::RoleSession;

use super::{
    GuestEquipmentSnapshot, VisitorAccount, VisitorData, VisitorKind, VisitorProof,
    VisitorReadTarget, VisitorSnapshot, VisitorUserError, read_equipment,
};

/// 通过已登录国服账号会话拉取目标 UID 的公开访客装备快照。
pub(crate) async fn fetch_guest_equipment(
    session: &RoleSession,
    target: &VisitorReadTarget,
) -> Result<GuestEquipmentSnapshot> {
    session.require_cn("公开访客装备查询")?;
    target
        .ensure_current(session.repository(), session.owner())
        .await?;
    session.ensure_current().await?;
    let proof = VisitorProof {
        caller: session.owner().clone(),
        source: session.overview_proof(),
        target: target.clone(),
    };
    let client = session.kuro_client();
    let snapshot = read_equipment(&client, proof).await?;
    session.ensure_current().await?;
    target
        .ensure_current(session.repository(), session.owner())
        .await?;
    Ok(snapshot)
}

/// 通过已登录国服账号会话拉取目标 UID 的公开访客资料（账号、探索、皮肤、打牌、战绩）。
pub(crate) async fn fetch_public_visitor(
    session: &RoleSession,
    target: &VisitorReadTarget,
    kind: VisitorKind,
) -> Result<VisitorSnapshot> {
    session.require_cn("公开访客资料查询")?;
    target
        .ensure_current(session.repository(), session.owner())
        .await?;
    session.ensure_current().await?;
    let client = session.kuro_client();
    let uid = target.uid();
    let server = target.server_id();
    let data = match kind {
        VisitorKind::Account => {
            let account = client.visitor_account(uid, server).await?;
            let roles = client.visitor_roster(uid, server).await?;
            let calabash = if account.creat_time.is_some() {
                Some(client.visitor_calabash(uid, server).await?)
            } else {
                None
            };
            VisitorData::Account(VisitorAccount {
                account,
                roles,
                calabash,
            })
        }
        VisitorKind::Explore => {
            let info = client.visitor_explore(uid, server).await?;
            ensure!(
                info.open == Some(true),
                VisitorUserError("对方未开启探索数据对外展示".into())
            );
            VisitorData::Explore(info)
        }
        VisitorKind::Skins => {
            let info = client.visitor_skins(uid, server).await?;
            ensure!(
                info.show_to_guest != Some(false),
                VisitorUserError("对方未开启皮肤收藏对外展示".into())
            );
            VisitorData::Skins(info)
        }
        VisitorKind::More => VisitorData::More(client.visitor_more(uid, server).await?),
        VisitorKind::Challenge(ChallengeQuery::Tower(region)) => {
            let record = client.visitor_tower_index(uid, server).await?;
            ensure!(
                record.is_unlock == Some(true),
                VisitorUserError("公开深塔记录未开启、未解锁或未返回".into())
            );
            VisitorData::Challenge(ChallengeSnapshot::Tower { region, record })
        }
        VisitorKind::Challenge(ChallengeQuery::Hologram) => {
            let record = client.visitor_hologram(uid, server).await?;
            ensure!(
                record.is_unlock == Some(true),
                VisitorUserError("对方未解锁全息战略".into())
            );
            ensure!(
                record.open == Some(true),
                VisitorUserError("对方未开启全息战略对外展示".into())
            );
            VisitorData::Challenge(ChallengeSnapshot::Hologram(record))
        }
        VisitorKind::Challenge(ChallengeQuery::Slash(_)) => {
            let mut record = client.visitor_slash_index(uid, server).await?;
            ensure!(
                record.is_unlock == Some(true),
                VisitorUserError("公开海墟记录未开启、未解锁或未返回".into())
            );
            for difficulty in record.difficulty_list.iter_mut().flatten() {
                if let Some(challenges) = &mut difficulty.challenge_list {
                    challenges.retain(|challenge| challenge.challenge_id == Some(12));
                }
            }
            VisitorData::Challenge(ChallengeSnapshot::Slash {
                filter: SlashFilter::Floor(12),
                record,
            })
        }
        VisitorKind::Challenge(ChallengeQuery::Matrix) => {
            let record = client.visitor_matrix_index(uid, server).await?;
            ensure!(
                record.is_unlock == Some(true),
                VisitorUserError("公开矩阵记录未开启、未解锁或未返回".into())
            );
            VisitorData::Challenge(ChallengeSnapshot::Matrix(record))
        }
    };
    session.ensure_current().await?;
    target
        .ensure_current(session.repository(), session.owner())
        .await?;
    Ok(VisitorSnapshot {
        proof: VisitorProof {
            caller: session.owner().clone(),
            source: session.overview_proof(),
            target: target.clone(),
        },
        data,
    })
}
