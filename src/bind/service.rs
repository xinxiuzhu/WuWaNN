//! 鸣潮账号与受权业务门面：全部库街区登录、凭据与限流通过宿主通用服务总线委托给 `kurohead`。

use anyhow::Result;
use async_trait::async_trait;
use chrono::Utc;
use nuono_plugin::{Event, PluginSecretStore};

use crate::baseinfo::{BoundRoleService, RoleDetail};
use crate::database::WwRepository;
use crate::identity::{NativeOwner, ResolvedOwner};
use crate::integrations::kuro::{KuroLoginLink, KuroheadBusClient};
use crate::native_delivery::NativeNotificationTarget;

use super::session::SessionResolver;

#[derive(Clone)]
pub struct LoginService {
    pub(super) repository: WwRepository,
    sessions: SessionResolver,
    secrets: Option<PluginSecretStore>,
}

impl LoginService {
    pub fn new(repository: WwRepository, kurohead: KuroheadBusClient) -> Self {
        let sessions = SessionResolver::new(repository.clone(), kurohead);
        Self {
            repository,
            sessions,
            secrets: None,
        }
    }

    pub fn with_secrets(mut self, secrets: PluginSecretStore) -> Self {
        self.secrets = Some(secrets);
        self
    }

    /// `ww登录` 快捷入口：先校验群或个人 `nuono_entitlements` 准入，顺带缓存发送者昵称，再委托 `kurohead` 获取或复用登录短链接。
    pub async fn create_login_url(&self, event: &Event<'_>) -> Result<KuroLoginLink> {
        let owner = self.owner_for_event(event).await?;
        if let Some(nick) = event.sender_card().or_else(|| {
            let nick = event.sender_nick().trim();
            (!nick.is_empty()).then_some(nick)
        }) {
            self.repository.save_owner_display_name(&owner, nick).await;
        }
        let target = login_target_for_owner(event, &owner)?;
        let group = group_target_from_event(event)?;
        self.repository
            .verify_login_entitlement(&owner, group.as_ref())
            .await?;

        let target_json = serde_json::to_string(&target).ok();
        let link = self
            .sessions
            .kurohead()
            .create_ww_login_url(owner.storage_key(), target_json.as_deref())
            .await
            .map_err(anyhow::Error::new)?;
        Ok(link)
    }

    /// 仅限私聊导出当前本人所有有效库洛账号的迁移凭据（国服 `token, did` / 国际服 `auto_token, did`）。
    pub async fn export_credentials_for_event(
        &self,
        event: &Event<'_>,
    ) -> Result<Vec<crate::integrations::kuro::ExportedKuroCredential>> {
        anyhow::ensure!(event.is_private(), "请由本人私聊机器人获取登录信息");
        let owner = self.owner_for_event(event).await?;
        self.sessions.kurohead().ensure_available()?;
        let credentials = self
            .sessions
            .kurohead()
            .export_credentials(owner.storage_key(), None)
            .await
            .map_err(anyhow::Error::new)?;
        self.ensure_owner_current(&owner).await?;
        Ok(credentials)
    }

    pub async fn owner_for_event(&self, event: &Event<'_>) -> Result<ResolvedOwner> {
        self.repository
            .resolve_owner(&NativeOwner::from_event(event)?)
            .await
    }

    pub async fn ensure_owner_current(&self, owner: &ResolvedOwner) -> Result<()> {
        self.repository.ensure_owner_current(owner).await
    }

    pub(crate) async fn public_visitor_for_owner(
        &self,
        owner: &ResolvedOwner,
        target: &crate::public_visitor::VisitorReadTarget,
        kind: crate::public_visitor::VisitorKind,
    ) -> Result<Option<crate::public_visitor::VisitorSnapshot>> {
        self.sessions.public_visitor(owner, target, kind).await
    }

    pub(crate) async fn ensure_public_visitor_current(
        &self,
        owner: &ResolvedOwner,
        proof: &crate::public_visitor::VisitorProof,
    ) -> Result<()> {
        self.sessions
            .ensure_public_visitor_current(owner, proof)
            .await
    }

    pub(crate) async fn guest_equipment_for_owner(
        &self,
        owner: &ResolvedOwner,
        target: &crate::public_visitor::VisitorReadTarget,
    ) -> Result<Option<crate::public_visitor::GuestEquipmentSnapshot>> {
        target.ensure_current(&self.repository, owner).await?;
        let Some(session) = self.sessions.bound(owner, None).await? else {
            return Ok(None);
        };
        let snapshot =
            crate::public_visitor::session::fetch_guest_equipment(&session, target).await?;
        self.ensure_public_visitor_current(owner, &snapshot.proof)
            .await?;
        Ok(Some(snapshot))
    }

    pub(crate) async fn owner_for_native(&self, owner: &NativeOwner) -> Result<ResolvedOwner> {
        self.repository.resolve_owner(owner).await
    }

    pub(crate) async fn overview_for_owner(
        &self,
        owner: &ResolvedOwner,
        uid: Option<&str>,
        kind: crate::overview::OverviewKind,
    ) -> Result<Option<crate::overview::AccountOverview>> {
        self.sessions
            .query_bound(owner, uid, |session| async move {
                crate::overview::session::fetch_overview(&session, kind).await
            })
            .await
    }

    pub(crate) async fn account_profile(
        &self,
        owner: &ResolvedOwner,
        uid: Option<&str>,
    ) -> Result<Option<crate::baseinfo::overview::AccountProfileSnapshot>> {
        let snapshot = self
            .sessions
            .query_bound(owner, uid, |session| async move {
                crate::baseinfo::overview::fetch_account_profile(&session).await
            })
            .await?;
        if let Some(snapshot) = &snapshot {
            self.ensure_overview_current(owner, uid, &snapshot.proof)
                .await?;
        }
        Ok(snapshot)
    }

    pub(crate) async fn training_account_for_owner(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
    ) -> Result<Option<crate::rank::training::TrainingAccount>> {
        self.sessions
            .query_bound(owner, Some(uid), |session| async move {
                crate::rank::training::session::fetch_training_account(&session).await
            })
            .await
    }

    pub(crate) async fn overview_with_challenge_rank_for_owner(
        &self,
        owner: &ResolvedOwner,
        uid: Option<&str>,
        kind: crate::overview::OverviewKind,
    ) -> Result<Option<crate::overview::AccountOverview>> {
        self.sessions
            .query_bound(owner, uid, |session| async move {
                crate::overview::session::fetch_overview_with_challenge_rank(&session, kind).await
            })
            .await
    }

    pub(crate) async fn overview_for_upload_for_owner(
        &self,
        owner: &ResolvedOwner,
        uid: Option<&str>,
        kind: crate::overview::OverviewKind,
    ) -> Result<Option<crate::overview::AccountOverview>> {
        self.sessions
            .query_bound(owner, uid, |session| async move {
                crate::overview::session::fetch_overview_for_challenge_upload(&session, kind).await
            })
            .await
    }

    pub(crate) async fn period_for_owner(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        selector: &crate::period::PeriodSelector,
    ) -> Result<Option<crate::period::service::BoundPeriod>> {
        self.sessions
            .query_bound(owner, Some(uid), |session| {
                let selector = selector.clone();
                async move { crate::period::service::fetch_bound_period(&session, &selector).await }
            })
            .await
    }

    pub(crate) async fn develop_for_owner(
        &self,
        owner: &ResolvedOwner,
        uid: Option<&str>,
        groups: &[Vec<u32>],
        catalog: std::sync::Arc<crate::catalog::Catalog>,
        tasks: std::sync::Arc<nuono_plugin::PluginTaskScope>,
    ) -> Result<Option<crate::develop::DevelopSnapshot>> {
        self.sessions
            .query_bound(owner, uid, |session| {
                let catalog = catalog.clone();
                let tasks = tasks.clone();
                async move {
                    crate::develop::session::fetch_develop(&session, groups, catalog, tasks).await
                }
            })
            .await
    }

    pub(crate) async fn ensure_period_scope(
        &self,
        owner: &ResolvedOwner,
        expected_uids: &[String],
        requested_uid: Option<&str>,
    ) -> Result<()> {
        use std::collections::BTreeSet;
        let current = self
            .repository
            .bindings_for_owner(owner)
            .await?
            .into_iter()
            .map(|binding| binding.game_uid)
            .collect::<BTreeSet<_>>();
        let matches = match requested_uid {
            Some(uid) => {
                expected_uids.len() == 1 && expected_uids[0] == uid && current.contains(uid)
            }
            None => current == expected_uids.iter().cloned().collect(),
        };
        anyhow::ensure!(
            matches,
            crate::period::PeriodUserError("账号绑定集合已更新，请重新查询资源简报".into())
        );
        self.repository.ensure_owner_current(owner).await
    }

    pub(crate) async fn ensure_overview_current(
        &self,
        owner: &ResolvedOwner,
        uid: Option<&str>,
        proof: &crate::overview::OverviewProof,
    ) -> Result<()> {
        self.sessions
            .ensure_overview_current(owner, uid, proof)
            .await
    }

    pub async fn login_target_for_event(
        &self,
        event: &Event<'_>,
    ) -> Result<NativeNotificationTarget> {
        let owner = self.owner_for_event(event).await?;
        login_target_for_owner(event, &owner)
    }

    pub async fn daily_for_event(
        &self,
        event: &Event<'_>,
    ) -> Result<Option<crate::integrations::kuro::KuroDailyInfo>> {
        let owner_key = self.owner_for_event(event).await?;
        self.sessions
            .query_bound(
                &owner_key,
                None,
                |session| async move { session.daily().await },
            )
            .await
    }

    pub async fn daily_for_owner(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
    ) -> Result<Option<crate::integrations::kuro::KuroDailyInfo>> {
        self.sessions
            .query_bound(
                owner,
                Some(uid),
                |session| async move { session.daily().await },
            )
            .await
    }

    pub async fn daily_presentation_for_event(
        &self,
        event: &Event<'_>,
    ) -> Result<Option<crate::stamina::presentation::DailyPresentation>> {
        let owner = self.owner_for_event(event).await?;
        self.daily_presentation_for_owner(
            &owner,
            None,
            &NativeNotificationTarget::from_event(event)?,
        )
        .await
    }

    pub async fn daily_presentation_for_owner(
        &self,
        owner: &ResolvedOwner,
        uid: Option<&str>,
        target: &NativeNotificationTarget,
    ) -> Result<Option<crate::stamina::presentation::DailyPresentation>> {
        self.sessions
            .query_bound(owner, uid, |session| {
                let repository = self.repository.clone();
                let owner = owner.to_owned();
                let target = target.clone();
                async move {
                    // 将体力便笺、账户信息、用户偏好以及深塔/海墟四路请求全部并发发出，省去一轮完整网络往返。
                    let (daily_res, prefs_res, (tower, slash)) = tokio::join!(
                        session.daily_with_account(),
                        async {
                            tokio::try_join!(
                                repository.user_preferences(&owner, &session.uid),
                                repository.stamina_target_enabled(&owner, &session.uid, &target),
                            )
                        },
                        session.daily_challenges(),
                    );
                    let (daily, account) = daily_res?;
                    let (preferences, stamina_push_enabled) = prefs_res?;
                    Ok(crate::stamina::presentation::DailyPresentation {
                        game_uid: session.uid,
                        daily,
                        account,
                        preferences,
                        stamina_push_enabled,
                        checked_at: Utc::now(),
                        tower,
                        slash,
                    })
                }
            })
            .await
    }

    pub(crate) async fn sync_unlinked_accounts_for_owner(
        &self,
        owner: &ResolvedOwner,
    ) -> Result<usize> {
        self.sessions.sync_unlinked_kurohead_accounts(owner).await
    }

    pub(crate) async fn bindings_for_owner(
        &self,
        owner: &ResolvedOwner,
    ) -> Result<Vec<crate::database::Binding>> {
        self.repository.bindings_for_owner(owner).await
    }

    pub async fn bindings_for_event(
        &self,
        event: &Event<'_>,
    ) -> Result<Vec<crate::database::Binding>> {
        let owner_key = self.owner_for_event(event).await?;
        let _ = self
            .sessions
            .sync_unlinked_kurohead_accounts(&owner_key)
            .await;
        if let Ok(Some(group)) = group_target_from_event(event) {
            let _ = self
                .repository
                .auto_enroll_owner_bindings_in_group(&owner_key, &group)
                .await;
        }
        self.repository.bindings_for_owner(&owner_key).await
    }

    /// 组装 `ww查看` 账号总览卡片所需的本地展示条目（序号与 `bindings` 严格一一对应，零额外网络请求）。
    pub async fn binding_card_items(
        &self,
        owner: &ResolvedOwner,
        bindings: &[crate::database::Binding],
    ) -> Vec<super::binding_card::BindingCardItem> {
        let mut items = Vec::with_capacity(bindings.len());
        for (idx, binding) in bindings.iter().enumerate() {
            let server_id = binding.server_id.as_deref();
            let (bound_account, level_profile, cached_characters) = tokio::join!(
                self.repository
                    .bound_account_on_server(owner, &binding.game_uid, server_id),
                self.repository
                    .cached_role_level_profile(owner, &binding.game_uid, server_id),
                self.repository.cached_character_count(owner, binding),
            );
            let verified = bound_account
                .ok()
                .flatten()
                .is_some_and(|account| account.verified);
            let server_label = server_id
                .and_then(crate::integrations::kuro::server_display_label)
                .unwrap_or("官服")
                .to_owned();
            items.push(super::binding_card::BindingCardItem {
                index: idx + 1,
                game_uid: binding.game_uid.clone(),
                server_label,
                is_default: binding.is_default,
                verified,
                union_level: level_profile.and_then(|profile| profile.union_level),
                world_level: level_profile.and_then(|profile| profile.world_level),
                cached_characters: cached_characters.unwrap_or(0),
            });
        }
        items
    }

    pub async fn switch_binding_for_event(&self, event: &Event<'_>, uid: &str) -> Result<()> {
        let owner_key = self.owner_for_event(event).await?;
        let group = group_target_from_event(event)?;
        self.repository
            .set_default_binding_in_group(&owner_key, uid, group.as_ref())
            .await
    }

    pub async fn delete_binding_for_event(&self, event: &Event<'_>, uid: &str) -> Result<()> {
        let owner_key = self.owner_for_event(event).await?;
        self.repository.delete_binding(&owner_key, uid).await?;
        if let Some(secrets) = &self.secrets {
            let _ = crate::gachalog::cloud::delete_credential_for_uid(
                self.repository.db(),
                secrets,
                &owner_key,
                uid,
            )
            .await;
        }
        Ok(())
    }

    pub async fn delete_all_bindings_for_event(&self, event: &Event<'_>) -> Result<u64> {
        let owner_key = self.owner_for_event(event).await?;
        let removed = self.repository.delete_all_bindings(&owner_key).await?;
        if let Some(secrets) = &self.secrets {
            let _ = crate::gachalog::cloud::delete_all_credentials_for_owner(
                self.repository.db(),
                secrets,
                &owner_key,
            )
            .await;
        }
        Ok(removed)
    }

    pub async fn bind_role_for_event(&self, event: &Event<'_>, uid: &str) -> Result<()> {
        let owner_key = self.owner_for_event(event).await?;
        let group = group_target_from_event(event)?;
        if self.sessions.bound(&owner_key, Some(uid)).await?.is_some() {
            return self
                .repository
                .set_default_binding_in_group(&owner_key, uid, group.as_ref())
                .await;
        }
        let role = self
            .sessions
            .discover_latest(&owner_key, uid)
            .await?
            .ok_or_else(|| crate::utils::error_reply::ErrorCode::LoginRequired.error())?;
        self.repository
            .bind_account_role_in_group(
                &owner_key,
                &role.account.account,
                &crate::database::Binding {
                    owner_user_id: owner_key.storage_key(),
                    game_uid: role.uid,
                    server_id: role.server_id,
                    is_default: true,
                },
                group.as_ref(),
            )
            .await
    }

    async fn role_for_owner(
        &self,
        owner_key: &ResolvedOwner,
        uid: &str,
    ) -> Result<Option<RoleDetail>> {
        if let Some(role) = self
            .sessions
            .query_bound(owner_key, Some(uid), |session| async move {
                session.role_detail().await
            })
            .await?
        {
            return Ok(Some(role));
        }
        match self.sessions.discover_latest(owner_key, uid).await? {
            Some(session) => {
                let detail = session.role_detail().await?;
                self.repository.ensure_owner_current(owner_key).await?;
                Ok(Some(detail))
            }
            None => Ok(None),
        }
    }
}

#[async_trait]
impl BoundRoleService for LoginService {
    async fn owner_for_event(&self, event: &Event<'_>) -> Result<ResolvedOwner> {
        LoginService::owner_for_event(self, event).await
    }

    async fn ensure_owner_current(&self, owner: &ResolvedOwner) -> Result<()> {
        LoginService::ensure_owner_current(self, owner).await
    }

    async fn default_role_for_event(&self, event: &Event<'_>) -> Result<Option<RoleDetail>> {
        let owner_key = self.owner_for_event(event).await?;
        self.sessions
            .query_bound(&owner_key, None, |session| async move {
                session.role_detail().await
            })
            .await
    }

    async fn role_for_event(&self, event: &Event<'_>, uid: &str) -> Result<Option<RoleDetail>> {
        let owner_key = self.owner_for_event(event).await?;
        self.role_for_owner(&owner_key, uid).await
    }
}

#[async_trait]
impl crate::charinfo::PanelSource for LoginService {
    async fn open(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
    ) -> Result<std::sync::Arc<dyn crate::charinfo::PanelApi>> {
        self.sessions
            .query_bound(owner, Some(uid), |session| async move {
                session.panel_api().await
            })
            .await?
            .ok_or_else(|| crate::utils::error_reply::ErrorCode::BindingRequired.error())
    }

    async fn sync_unlinked_accounts(&self, owner: &ResolvedOwner) -> Result<usize> {
        self.sync_unlinked_accounts_for_owner(owner).await
    }
}

pub(crate) fn group_target_from_event(
    event: &Event<'_>,
) -> Result<Option<NativeNotificationTarget>> {
    let target = NativeNotificationTarget::from_event(event)?;
    Ok((!target.is_private()).then_some(target))
}

fn login_target_for_owner(
    event: &Event<'_>,
    owner: &ResolvedOwner,
) -> Result<NativeNotificationTarget> {
    let target = NativeNotificationTarget::from_event(event)?;
    target.validate_for_owner(owner)?;
    Ok(target)
}
