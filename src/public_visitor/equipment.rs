//! One fresh official guest scope. No saved target panel or ranking writes.
use std::{collections::BTreeSet, sync::Arc, time::Duration};

use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use tokio::time::{Instant, timeout_at};

use super::{VisitorProof, VisitorUserError, proof::EquipmentVisibilityProof};
use crate::{
    charinfo::{CharacterDetail, CharacterRoster},
    identity::ResolvedOwner,
    integrations::kuro::{KuroAccessLimited, KuroClient, KuroTransport},
    native_delivery::NativeNotificationTarget,
};

pub(crate) const MAX_GUEST_EQUIPMENT_ROLES: usize = 64;
pub(crate) const MAX_GUEST_EQUIPMENT_BYTES: usize = 32 * 1024 * 1024;

/// Only the authenticated session bridge can return this internal snapshot.
/// The public batch adds the original incoming delivery target before exposure.
pub(crate) struct GuestEquipmentSnapshot {
    pub(crate) proof: VisitorProof,
    pub(super) uid: String,
    pub(super) server_id: String,
    pub(super) roster: Arc<CharacterRoster>,
    pub(super) details: Arc<[CharacterDetail]>,
    pub(super) queried_at: DateTime<Utc>,
    pub(super) visibility: EquipmentVisibilityProof,
    pub(super) payload_bytes: usize,
}

/// Cloning shares bounded public data and never deep-copies equipment payloads.
/// No constructor, credential proof or mutable payload access is public.
#[derive(Clone)]
pub struct GuestEquipmentBatch {
    snapshot: Arc<GuestEquipmentSnapshot>,
    delivery: NativeNotificationTarget,
}

impl GuestEquipmentBatch {
    pub(super) fn new(
        snapshot: GuestEquipmentSnapshot,
        delivery: NativeNotificationTarget,
    ) -> Result<Self> {
        delivery.validate_for_owner(&snapshot.proof.caller)?;
        let batch = Self {
            snapshot: Arc::new(snapshot),
            delivery,
        };
        batch.validate()?;
        Ok(batch)
    }

    pub fn uid(&self) -> &str {
        &self.snapshot.uid
    }
    pub fn server_id(&self) -> Option<&str> {
        Some(&self.snapshot.server_id)
    }
    pub fn roster(&self) -> &CharacterRoster {
        &self.snapshot.roster
    }
    pub fn details(&self) -> &[CharacterDetail] {
        &self.snapshot.details
    }
    pub fn queried_at(&self) -> DateTime<Utc> {
        self.snapshot.queried_at
    }
    pub fn caller(&self) -> &ResolvedOwner {
        &self.snapshot.proof.caller
    }
    pub fn delivery_target(&self) -> &NativeNotificationTarget {
        &self.delivery
    }
    pub fn validate_delivery_target(&self, target: &NativeNotificationTarget) -> Result<()> {
        ensure!(
            target == &self.delivery,
            VisitorUserError("当前聊天环境已变化，请重新查询".into())
        );
        target.validate_for_owner(self.caller())
    }

    pub(super) fn proof(&self) -> &VisitorProof {
        &self.snapshot.proof
    }
    pub(super) fn validate(&self) -> Result<()> {
        let snapshot = &self.snapshot;
        ensure!(
            snapshot.uid == snapshot.proof.target.uid()
                && !snapshot.server_id.is_empty()
                && snapshot.payload_bytes <= MAX_GUEST_EQUIPMENT_BYTES,
            VisitorUserError("面板数据量过大，暂时无法生成完整报告".into())
        );
        snapshot
            .visibility
            .validate(&snapshot.roster, &snapshot.details)?;
        self.delivery.validate_for_owner(self.caller())
    }
}

fn unfinished(stage: &str, completed: usize, total: usize, error: anyhow::Error) -> anyhow::Error {
    let text = if error.downcast_ref::<KuroAccessLimited>().is_some() {
        format!(
            "库街区已限制访问，公开装备查询立即停止；已获取{completed}/{total}个展示角色，本次未完成，不生成残缺排行。"
        )
    } else {
        format!(
            "公开装备查询未完成：{stage}；已获取{completed}/{total}个展示角色，不生成残缺排行。"
        )
    };
    // Retain typed local evidence without displaying arbitrary upstream messages.
    error.context(VisitorUserError(text))
}

fn add_content(bytes: &mut usize, added: usize) -> Result<()> {
    *bytes = bytes
        .checked_add(added)
        .ok_or_else(|| super::error("公开装备查询内容预算溢出，本次未完成，不生成残缺排行"))?;
    ensure!(
        *bytes <= MAX_GUEST_EQUIPMENT_BYTES,
        VisitorUserError("公开装备查询内容超过32MiB，本次未完成，不截断角色或生成残缺排行".into())
    );
    Ok(())
}

/// 由发起方本人的默认受权会话发起公开装备读取，角色范围严格限定在官方公开展示名单内。
pub(crate) async fn read_equipment<T: KuroTransport>(
    client: &KuroClient<T>,
    proof: VisitorProof,
) -> Result<GuestEquipmentSnapshot> {
    let deadline = Instant::now() + Duration::from_secs(180);
    let uid = proof.target.uid().to_owned();
    let server_id = client.visitor_equipment_server(&uid, proof.target.server_id());
    let (roster, first_bytes) = timeout_at(
        deadline,
        client.visitor_equipment_roster(&uid, Some(&server_id)),
    )
    .await
    .map_err(|_| super::error("公开装备目录查询超过180秒，本次未完成"))?
    .map_err(|error| unfinished("公开角色目录未返回或未开启展示", 0, 0, error))?;
    let mut payload_bytes = 0;
    add_content(&mut payload_bytes, first_bytes)?;
    let total = roster.role_list.len();
    ensure!(
        total > 0,
        VisitorUserError("本次公开展示名单为空，没有可查询的公开装备角色".into())
    );
    ensure!(
        total <= MAX_GUEST_EQUIPMENT_ROLES,
        VisitorUserError("公开展示角色超过64个，本次未完成；未截断名单或请求部分角色".into())
    );
    let ids: BTreeSet<_> = roster.role_list.iter().map(|role| role.role_id).collect();
    let mut details = Vec::with_capacity(total);
    for role in &roster.role_list {
        let completed = details.len();
        // 严格串行读取，不做并发扇出、重试或跳过失败角色。
        let (mut detail, bytes) = timeout_at(
            deadline,
            client.visitor_equipment_character(&uid, Some(&server_id), role.role_id),
        )
        .await
        .map_err(|_| {
            super::error(&format!("公开装备查询超过180秒，已获取{completed}/{total}个展示角色；本次未完成，不生成残缺排行"))
        })?
        .map_err(|error| {
            unfinished(&format!("角色ID {}详情未返回", role.role_id), completed, total, error)
        })?;
        add_content(&mut payload_bytes, bytes)?;
        detail.normalize(role).map_err(|error| {
            unfinished(
                &format!("角色ID {}详情无法可靠核对", role.role_id),
                completed,
                total,
                error,
            )
        })?;
        details.push(detail);
    }
    // 结束前复核一次公开展示名单，避免查询期间展示范围变化导致结果失真。
    let (confirmed, final_bytes) = timeout_at(
        deadline,
        client.visitor_equipment_roster(&uid, Some(&server_id)),
    )
    .await
    .map_err(|_| super::error("公开装备展示名单复核超过180秒，本次未完成"))?
    .map_err(|error| unfinished("公开展示名单复核失败", total, total, error))?;
    add_content(&mut payload_bytes, final_bytes)?;
    let confirmed_ids: BTreeSet<_> = confirmed
        .role_list
        .iter()
        .map(|role| role.role_id)
        .collect();
    ensure!(
        confirmed_ids == ids,
        VisitorUserError(
            "公开展示名单在查询期间已变化，本次未完成；请重新查询，不使用旧展示范围生成排行".into()
        )
    );
    let queried_at = Utc::now();
    let visibility = EquipmentVisibilityProof::new(ids, queried_at);
    visibility.validate(&roster, &details)?;
    Ok(GuestEquipmentSnapshot {
        proof,
        uid,
        server_id,
        roster: Arc::new(roster),
        details: Arc::from(details),
        queried_at,
        visibility,
        payload_bytes,
    })
}
