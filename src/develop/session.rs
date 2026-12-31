//! 角色培养规划的受权会话拉取编排（优先在线养成计算器，不可用时自动降级本地估算）。

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, ensure};
use nuono_plugin::PluginTaskScope;

use crate::bind::session::RoleSession;
use crate::catalog::Catalog;
use crate::integrations::kuro::KuroBatchRoleCost;
use crate::utils::error_reply::ErrorCode;

use super::{
    DevelopData, DevelopEvidence, DevelopSnapshot, calculator,
    model::{DevelopOnlinePlan, DevelopRoleInput},
    service::cached_inputs,
};

/// 结合本地缓存与国服在线养成计算器组装角色培养快照。
pub(crate) async fn fetch_develop(
    session: &RoleSession,
    groups: &[Vec<u32>],
    catalog: Arc<Catalog>,
    tasks: Arc<PluginTaskScope>,
) -> Result<DevelopSnapshot> {
    let uid = session.uid();
    let server = session.server_id();
    let binding = session
        .repository()
        .binding_for_owner(session.owner(), uid)
        .await?
        .ok_or_else(|| ErrorCode::RetryLater.error())?;
    ensure!(
        binding.server_id.as_deref() == server,
        ErrorCode::RetryLater.error()
    );
    let (inputs, mut cached) = cached_inputs(
        session.repository(),
        session.owner(),
        Some(&binding),
        groups,
    )
    .await?;
    let is_cn_uid = uid.parse::<u64>().is_ok_and(|id| id < 200_000_000);
    let online = if is_cn_uid {
        tokio::time::timeout(
            Duration::from_secs(35),
            fetch_develop_online(session, catalog, &inputs, tasks),
        )
        .await
        .ok()
        .and_then(Result::ok)
    } else {
        None
    };
    let data = if let Some((cost, plan)) = online {
        cached.retain(|snapshot| {
            plan.requests
                .iter()
                .any(|request| request.role_id == snapshot.detail.role.role_id)
        });
        DevelopData::Online { cost, plan }
    } else {
        let note = if is_cn_uid {
            "在线培养读取未完成，按本人已存面板或目录起始状态估算；未读取库存。"
        } else {
            "原在线计算器仅支持国服 UID；当前使用本地估算，未读取库存。"
        }
        .into();
        DevelopData::Estimate { inputs, note }
    };
    Ok(DevelopSnapshot {
        data,
        evidence: DevelopEvidence {
            binding: Some(binding),
            proof: Some(session.overview_proof()),
            cached,
        },
    })
}

async fn fetch_develop_online(
    session: &RoleSession,
    catalog: Arc<Catalog>,
    inputs: &[DevelopRoleInput],
    tasks: Arc<PluginTaskScope>,
) -> Result<(KuroBatchRoleCost, DevelopOnlinePlan)> {
    session.ensure_current().await?;
    let client = session.kuro_client();
    let uid = session.uid();
    let server = session.server_id();
    client.calculator_refresh_data(uid, server).await?;
    let (roles, weapons, owned) = tokio::try_join!(
        client.get_online_list_role(),
        client.get_online_list_weapon(),
        client.get_owned_role(uid, server),
    )?;
    let pairs = [[1501, 1502], [1604, 1605], [1406, 1408], [1309, 1310]];
    let mut ids = Vec::with_capacity(inputs.len());
    for input in inputs {
        let candidates = pairs.iter().find(|pair| pair.contains(&input.role_id));
        let id = if owned.contains(&input.role_id) {
            Some(input.role_id)
        } else {
            candidates.and_then(|pair| pair.iter().copied().find(|id| owned.contains(id)))
        };
        if let Some(id) = id {
            ids.push(id);
        }
    }
    let statuses = async {
        if ids.is_empty() {
            Ok(Vec::new())
        } else {
            client
                .get_develop_role_cultivate_status(uid, server, &ids)
                .await
        }
    };
    let (statuses, inputs) = tokio::try_join!(
        statuses,
        fetch_develop_online_equipment(session, inputs, &ids)
    )?;
    let plan = tasks
        .render("develop-online-plan", move || {
            calculator::online_plan(&catalog, &inputs, &owned, &statuses, &roles, &weapons)
        })
        .await?;
    session.ensure_current().await?;
    let cost = client
        .get_batch_role_cost(uid, server, &plan.requests)
        .await?;
    calculator::validate_online_result(&plan, &cost)?;
    Ok((cost, plan))
}

async fn fetch_develop_online_equipment(
    session: &RoleSession,
    inputs: &[DevelopRoleInput],
    owned_ids: &[u32],
) -> Result<Vec<DevelopRoleInput>> {
    let client = session.kuro_client();
    let uid = session.uid();
    let server = session.server_id();
    let fill = |input: Option<DevelopRoleInput>| {
        let client = client.clone();
        async move {
            let Some(mut input) = input else {
                return Ok(None);
            };
            let pairs = [[1501, 1502], [1604, 1605], [1406, 1408], [1309, 1310]];
            let pair = pairs.iter().find(|pair| pair.contains(&input.role_id));
            let role_id = owned_ids
                .iter()
                .copied()
                .find(|id| *id == input.role_id || pair.is_some_and(|pair| pair.contains(id)));
            if let Some(role_id) = role_id
                && input
                    .detail
                    .as_ref()
                    .is_none_or(|detail| detail.role.role_id != role_id)
            {
                let mut detail = client.character_detail(uid, server, role_id).await?;
                ensure!(detail.role.role_id == role_id, "培养详情与请求角色不一致");
                let summary = detail.role.clone();
                detail.normalize(&summary)?;
                input.role_id = role_id;
                input.detail = Some(detail);
                input.checked_at = Some(chrono::Utc::now());
                input.live_detail = true;
            }
            Ok::<_, anyhow::Error>(Some(input))
        }
    };
    let mut inputs = inputs.iter().cloned();
    let (first, second) = tokio::try_join!(fill(inputs.next()), fill(inputs.next()))?;
    Ok(first.into_iter().chain(second).collect())
}
