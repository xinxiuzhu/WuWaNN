//! 长迹伴行积分的受权会话拉取编排。

use anyhow::{Result, ensure};

use crate::bind::session::RoleSession;
use crate::utils::error_reply::ErrorCode;

use super::model::{CompanionRoleCache, CompanionSnapshot, EXCLUDED_ROLE_IDS};

/// 从库街区拉取账号与角色列表，并叠加本地已缓存的角色练度详情。
pub(crate) async fn fetch_companion_snapshot(session: &RoleSession) -> Result<CompanionSnapshot> {
    let client = session.kuro_client();
    let uid = session.uid();
    let server = session.server_id();
    let (account, roster) = tokio::try_join!(
        client.companion_account(uid, server),
        client.character_roster(uid, server),
    )?;
    let binding = session
        .repository()
        .binding_for_owner(session.owner(), uid)
        .await?
        .ok_or_else(|| ErrorCode::RetryLater.error())?;
    ensure!(
        binding.server_id.as_deref() == server,
        ErrorCode::RetryLater.error()
    );
    let ids: Vec<_> = roster
        .role_list
        .iter()
        .filter(|role| !EXCLUDED_ROLE_IDS.contains(&role.role_id))
        .map(|role| role.role_id)
        .collect();
    let mut cached_roles = Vec::with_capacity(ids.len());
    for block in ids.chunks(64) {
        for entry in session
            .repository()
            .cached_characters(session.owner(), &binding, block)
            .await?
        {
            let Some(snapshot) = entry.snapshot else {
                continue;
            };
            let detail = snapshot.detail;
            ensure!(
                detail.role.role_id == entry.summary.role_id,
                "已存角色面板与目录不一致，请刷新面板"
            );
            cached_roles.push(CompanionRoleCache {
                role_id: detail.role.role_id,
                chain_count: detail
                    .chain_list
                    .iter()
                    .filter(|node| node.unlocked)
                    .count()
                    .min(6) as u32,
                weapon_id: detail.weapon_data.weapon.weapon_id,
                weapon_star_level: detail.weapon_data.weapon.weapon_star_level,
                weapon_resonance: detail.weapon_data.reson_level,
                checked_at: snapshot.checked_at,
            });
        }
    }
    session.ensure_current().await?;
    Ok(CompanionSnapshot {
        account,
        roles: roster.role_list,
        cached_roles,
    })
}
