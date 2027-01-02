use super::VisitorUserError;
use crate::{
    database::{Binding, WwRepository},
    identity::ResolvedOwner,
    overview::OverviewProof,
};
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use std::collections::BTreeSet;

/// UID-only targets do not imply ownership. Native mentions retain the exact
/// already-existing owner/default binding, with no account/credential lookup.
#[derive(Clone)]
pub(crate) struct VisitorReadTarget {
    uid: String,
    server_id: Option<String>,
    native_binding: Option<(ResolvedOwner, Binding)>,
}
impl VisitorReadTarget {
    pub(super) fn uid_only(uid: String) -> Result<Self> {
        let target = Self {
            uid,
            server_id: None,
            native_binding: None,
        };
        target.validate_uid()?;
        Ok(target)
    }
    pub(super) fn mentioned(owner: ResolvedOwner, binding: Binding) -> Result<Self> {
        ensure!(
            binding.owner_user_id == owner.storage_key(),
            VisitorUserError("公开目标绑定归属不一致".into())
        );
        let target = Self {
            uid: binding.game_uid.clone(),
            server_id: binding.server_id.clone(),
            native_binding: Some((owner, binding)),
        };
        target.validate_uid()?;
        Ok(target)
    }
    pub(crate) fn uid(&self) -> &str {
        &self.uid
    }
    pub(crate) fn server_id(&self) -> Option<&str> {
        self.server_id.as_deref()
    }
    pub(crate) fn is_native_mention(&self) -> bool {
        self.native_binding.is_some()
    }
    /// 返回 `@他人` 命中时的目标账号及其默认绑定；纯 UID 查询返回 `None`。
    pub(crate) fn mentioned_owner(&self) -> Option<(&ResolvedOwner, &Binding)> {
        self.native_binding
            .as_ref()
            .map(|(owner, binding)| (owner, binding))
    }
    fn validate_uid(&self) -> Result<()> {
        ensure!(
            !self.uid.is_empty()
                && self.uid.len() <= 20
                && self.uid.bytes().all(|b| b.is_ascii_digit()),
            VisitorUserError("公开目标UID必须为1–20位数字".into())
        );
        Ok(())
    }
    pub(crate) async fn ensure_current(
        &self,
        repository: &WwRepository,
        caller: &ResolvedOwner,
    ) -> Result<()> {
        self.validate_uid()?;
        repository.ensure_owner_current(caller).await?;
        if let Some((owner, binding)) = &self.native_binding {
            ensure!(
                owner.native().route() == caller.native().route(),
                VisitorUserError("当前聊天渠道不匹配，请重新查询".into())
            );
            repository.ensure_owner_current(owner).await?;
            ensure!(
                repository.default_binding_for_owner(owner).await?.as_ref() == Some(binding),
                VisitorUserError("对方的默认账号绑定已更新，请重新查询".into())
            );
            repository.ensure_owner_current(owner).await?;
        }
        Ok(())
    }
}

/// Source is strictly the caller's default role session. Target is independent.
/// No Serialize/Debug implementation may expose credential reference keys.
#[derive(Clone)]
pub(crate) struct VisitorProof {
    pub caller: ResolvedOwner,
    pub source: OverviewProof,
    pub target: VisitorReadTarget,
}

/// Both official guest roster reads agreed on this exact scope. Send-time
/// verification is local; it never repeats HTTP for each rendered image.
#[derive(Clone)]
pub(super) struct EquipmentVisibilityProof {
    ids: BTreeSet<u32>,
    confirmed_at: DateTime<Utc>,
}
impl EquipmentVisibilityProof {
    pub(super) fn new(ids: BTreeSet<u32>, confirmed_at: DateTime<Utc>) -> Self {
        Self { ids, confirmed_at }
    }
    pub(super) fn validate(
        &self,
        roster: &crate::charinfo::CharacterRoster,
        details: &[crate::charinfo::CharacterDetail],
    ) -> Result<()> {
        let roster_ids: BTreeSet<_> = roster.role_list.iter().map(|role| role.role_id).collect();
        let detail_ids: BTreeSet<_> = details.iter().map(|detail| detail.role.role_id).collect();
        ensure!(
            roster.show_to_guest
                && !self.ids.is_empty()
                && self.ids.len() <= super::equipment::MAX_GUEST_EQUIPMENT_ROLES
                && self.ids == roster_ids
                && self.ids == detail_ids
                && details.len() == self.ids.len()
                && roster.role_list.len() == self.ids.len()
                && self.confirmed_at <= Utc::now(),
            VisitorUserError("公开装备批次没有完整且已复核的展示范围".into())
        );
        Ok(())
    }
}
