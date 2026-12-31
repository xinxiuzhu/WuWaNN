//! 鸣潮受权会话解析器：每次请求按需通过宿主通用服务总线调用 `kurohead`，绝不缓存上游句柄、绝不接触明文凭据。

use std::future::Future;
use std::sync::Arc;

use anyhow::{Result, ensure};

use crate::baseinfo::RoleDetail;
use crate::charinfo::{CharacterDetail, CharacterRoster, PanelApi, PanelIdentity};
use crate::database::{Account, BoundAccount, RoleSyncMode, WwRepository};
use crate::identity::ResolvedOwner;
use crate::integrations::kuro::{
    KuroClient, KuroDailyAccountInfo, KuroDailyInfo, KuroRoleSummary, KuroheadBusClient,
    ManagedKuroTransport, OverseasRoleSnapshot,
};
use crate::utils::error_reply::{ErrorCode, user_error};

/// 一次业务调用期内的受托管会话，不持有任何明文 `token`、`did` 或 `b-at`。
#[derive(Clone)]
pub(crate) struct SessionResolver {
    repository: WwRepository,
    kurohead: KuroheadBusClient,
}

pub(crate) struct AccountSession {
    repository: WwRepository,
    owner: ResolvedOwner,
    pub account: Account,
    kurohead: KuroheadBusClient,
}

pub(crate) struct RoleSession {
    pub account: AccountSession,
    pub uid: String,
    pub server_id: Option<String>,
}

impl SessionResolver {
    pub fn new(repository: WwRepository, kurohead: KuroheadBusClient) -> Self {
        Self {
            repository,
            kurohead,
        }
    }

    pub fn kurohead(&self) -> &KuroheadBusClient {
        &self.kurohead
    }

    async fn binding(
        &self,
        owner: &ResolvedOwner,
        uid: Option<&str>,
    ) -> Result<Option<BoundAccount>> {
        match uid {
            Some(uid) => self.repository.bound_account(owner, uid).await,
            None => self.repository.default_bound_account(owner).await,
        }
    }

    async fn build_account_session(
        &self,
        owner: &ResolvedOwner,
        kuro_user_id: Option<&str>,
    ) -> Result<AccountSession> {
        self.repository.ensure_owner_current(owner).await?;
        let resolved_kuro_id = self
            .kurohead
            .resolve_account(owner.storage_key(), kuro_user_id)
            .await
            .map_err(anyhow::Error::new)?;
        let account = Account {
            owner_user_id: owner.storage_key(),
            kuro_account_id: resolved_kuro_id,
            display_name: None,
        };
        self.repository.ensure_owner_current(owner).await?;
        Ok(AccountSession {
            repository: self.repository.clone(),
            owner: owner.clone(),
            account,
            kurohead: self.kurohead.clone(),
        })
    }

    /// 增量同步用户在 `kurohead` 新登录但尚未落入 `wuwa_bindings` 的账号角色。
    ///
    /// 先做纯本地比对：仅对尚未出现在 `wuwa_bindings.kuro_account_id` 中的活跃账号拉取上游角色，
    /// 已同步账号零网络请求；适用于首次登录或「已有国服又补登国际服」后的 `ww查看` / `ww体力`。
    pub(crate) async fn sync_unlinked_kurohead_accounts(
        &self,
        owner: &ResolvedOwner,
    ) -> Result<usize> {
        if self.kurohead.ensure_available().is_err() {
            return Ok(0);
        }
        let accounts = match self
            .kurohead
            .list_active_account_refs(owner.storage_key())
            .await
        {
            Ok(list) => list,
            Err(_) => return Ok(0),
        };
        if accounts.is_empty() {
            return Ok(0);
        }
        let linked = self.repository.linked_kuro_account_ids(owner).await?;
        let detached = self.repository.detached_kuro_account_ids(owner).await?;
        let mut newly_synced = 0;
        for acc in accounts {
            if linked.contains(&acc.kuro_user_id) || detached.contains(&acc.kuro_user_id) {
                continue;
            }
            let Ok((kuro_user_id, roles)) = self
                .kurohead
                .list_ww_roles(owner.storage_key(), Some(&acc.kuro_user_id))
                .await
            else {
                continue;
            };
            if !roles.is_empty() {
                let synced = self
                    .repository
                    .sync_kuro_roles_with_mode(
                        owner,
                        &kuro_user_id,
                        &roles,
                        None,
                        RoleSyncMode::SkipDetached,
                    )
                    .await?;
                newly_synced += synced.len();
            }
        }
        Ok(newly_synced)
    }

    /// 当用户已在 `kurohead` 登录（支持同时绑定国服与国际服多账号）但 `wuwa_bindings` 尚未同步角色时，
    /// 遍历全部活跃库洛账号拉取鸣潮角色并锚定外部 `kuro_user_id`（跳过用户曾主动解绑的角色）。
    async fn try_sync_from_kurohead(
        &self,
        owner: &ResolvedOwner,
    ) -> Result<Option<AccountSession>> {
        let accounts = match self
            .kurohead
            .list_active_account_refs(owner.storage_key())
            .await
        {
            Ok(list) => list,
            Err(err) if err.is_unauthorized() => return Ok(None),
            Err(err) => return Err(anyhow::Error::new(err)),
        };
        let detached = self.repository.detached_kuro_account_ids(owner).await?;
        let mut first_session = None;
        for acc in accounts {
            if detached.contains(&acc.kuro_user_id) {
                continue;
            }
            let (kuro_user_id, roles) = match self
                .kurohead
                .list_ww_roles(owner.storage_key(), Some(&acc.kuro_user_id))
                .await
            {
                Ok(res) => res,
                Err(err) if err.is_unauthorized() => continue,
                Err(err) => return Err(anyhow::Error::new(err)),
            };
            if !roles.is_empty() {
                self.repository
                    .sync_kuro_roles_with_mode(
                        owner,
                        &kuro_user_id,
                        &roles,
                        None,
                        RoleSyncMode::SkipDetached,
                    )
                    .await?;
            }
            if first_session.is_none() {
                first_session = Some(AccountSession {
                    repository: self.repository.clone(),
                    owner: owner.clone(),
                    account: Account {
                        owner_user_id: owner.storage_key(),
                        kuro_account_id: kuro_user_id,
                        display_name: None,
                    },
                    kurohead: self.kurohead.clone(),
                });
            }
        }
        Ok(first_session)
    }

    pub async fn bound(
        &self,
        owner: &ResolvedOwner,
        uid: Option<&str>,
    ) -> Result<Option<RoleSession>> {
        // 先确保 kurohead 底层服务可用，未启用时直接给出清晰的降级提示。
        self.kurohead.ensure_available()?;

        for _ in 0..3 {
            let bound = match self.binding(owner, uid).await? {
                Some(bound) => bound,
                None => {
                    // 尝试从 kurohead 自动同步当前账号下已登录的鸣潮角色。
                    let synced = self.try_sync_from_kurohead(owner).await?;
                    if synced.is_some()
                        && let Some(fresh) = self.binding(owner, uid).await?
                    {
                        fresh
                    } else {
                        let orphan = match uid {
                            Some(uid) => self.repository.binding_for_owner(owner, uid).await?,
                            None => self.repository.default_binding(owner).await?,
                        };
                        if orphan.is_some() {
                            return Err(ErrorCode::LoginRequired.error());
                        }
                        return Ok(None);
                    }
                }
            };

            let account = self
                .build_account_session(owner, Some(&bound.account.kuro_account_id))
                .await?;

            let mut server_id = bound.binding.server_id.clone();
            self.repository.ensure_owner_current(owner).await?;
            if !bound.verified {
                let roles = account.ww_roles().await?;
                let Some(role) = roles.into_iter().find(|r| r.uid == bound.binding.game_uid) else {
                    if self.binding_changed(owner, uid, &bound).await? {
                        continue;
                    }
                    return Err(user_error("当前库街区账号不包含该鸣潮 UID，请登录对应账号"));
                };
                if !self
                    .repository
                    .verify_bound_account(
                        owner,
                        &bound.binding.game_uid,
                        &bound.account.kuro_account_id,
                        role.server_id.as_deref(),
                    )
                    .await?
                {
                    continue;
                }
                server_id = role.server_id;
            }
            self.repository.ensure_owner_current(owner).await?;
            return Ok(Some(RoleSession {
                account,
                uid: bound.binding.game_uid,
                server_id,
            }));
        }
        Err(ErrorCode::RetryLater.error())
    }

    async fn binding_changed(
        &self,
        owner: &ResolvedOwner,
        uid: Option<&str>,
        previous: &BoundAccount,
    ) -> Result<bool> {
        Ok(self
            .binding(owner, uid)
            .await?
            .as_ref()
            .is_none_or(|current| {
                !same_credentials(&previous.account, &current.account)
                    || previous.binding.game_uid != current.binding.game_uid
                    || previous.binding.server_id != current.binding.server_id
            }))
    }

    pub async fn query_bound<T, F, Fut>(
        &self,
        owner: &ResolvedOwner,
        uid: Option<&str>,
        query: F,
    ) -> Result<Option<T>>
    where
        F: Fn(RoleSession) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        for _ in 0..3 {
            let Some(session) = self.bound(owner, uid).await? else {
                return Ok(None);
            };
            let account = session.account.account.clone();
            let game_uid = session.uid.clone();
            let server_id = session.server_id.clone();
            self.repository.ensure_owner_current(owner).await?;
            match query(session).await {
                Ok(value) => {
                    let current = self.binding(owner, uid).await?;
                    if current.as_ref().is_some_and(|current| {
                        same_credentials(&account, &current.account)
                            && game_uid == current.binding.game_uid
                            && server_id == current.binding.server_id
                    }) {
                        return Ok(Some(value));
                    }
                    if current.is_none() {
                        return Ok(None);
                    }
                }
                Err(error) => {
                    let current = self.binding(owner, uid).await?;
                    if current.as_ref().is_some_and(|current| {
                        same_credentials(&account, &current.account)
                            && game_uid == current.binding.game_uid
                            && server_id == current.binding.server_id
                    }) {
                        return Err(error);
                    }
                }
            }
        }
        Err(ErrorCode::RetryLater.error())
    }

    pub async fn ensure_overview_current(
        &self,
        owner: &ResolvedOwner,
        requested_uid: Option<&str>,
        proof: &crate::overview::OverviewProof,
    ) -> Result<()> {
        self.repository.ensure_owner_current(owner).await?;
        let current = self.binding(owner, requested_uid).await?;
        ensure!(
            current.as_ref().is_some_and(|current| {
                same_credentials(&proof.account, &current.account)
                    && proof.uid == current.binding.game_uid
                    && proof.server_id == current.binding.server_id
            }),
            ErrorCode::RetryLater.error()
        );
        self.repository.ensure_owner_current(owner).await
    }

    pub(crate) async fn public_visitor(
        &self,
        owner: &ResolvedOwner,
        target: &crate::public_visitor::VisitorReadTarget,
        kind: crate::public_visitor::VisitorKind,
    ) -> Result<Option<crate::public_visitor::VisitorSnapshot>> {
        target.ensure_current(&self.repository, owner).await?;
        let target = target.clone();
        let snapshot = self
            .query_bound(owner, None, |session| {
                let target = target.clone();
                async move {
                    crate::public_visitor::session::fetch_public_visitor(&session, &target, kind)
                        .await
                }
            })
            .await?;
        if let Some(snapshot) = &snapshot {
            self.ensure_public_visitor_current(owner, &snapshot.proof)
                .await?;
        }
        Ok(snapshot)
    }

    pub(crate) async fn ensure_public_visitor_current(
        &self,
        owner: &ResolvedOwner,
        proof: &crate::public_visitor::VisitorProof,
    ) -> Result<()> {
        ensure!(owner == &proof.caller, "访客查询的会话所有者不一致");
        self.ensure_overview_current(owner, None, &proof.source)
            .await?;
        proof.target.ensure_current(&self.repository, owner).await
    }

    pub async fn discover_latest(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
    ) -> Result<Option<RoleSession>> {
        self.repository.ensure_owner_current(owner).await?;
        let accounts = match self
            .kurohead
            .list_active_account_refs(owner.storage_key())
            .await
        {
            Ok(list) => list,
            Err(err) if err.is_unauthorized() => return Ok(None),
            Err(err) => return Err(anyhow::Error::new(err)),
        };
        if accounts.is_empty() {
            return Ok(None);
        }
        for acc in accounts {
            let session = AccountSession {
                repository: self.repository.clone(),
                owner: owner.clone(),
                account: Account {
                    owner_user_id: owner.storage_key(),
                    kuro_account_id: acc.kuro_user_id,
                    display_name: None,
                },
                kurohead: self.kurohead.clone(),
            };
            match session.discover(uid).await {
                Ok(role) => {
                    self.repository.ensure_owner_current(owner).await?;
                    return Ok(Some(role));
                }
                Err(_) => continue,
            }
        }
        Err(user_error(
            "当前已登录的库洛账号未找到指定鸣潮 UID，请核对 UID 或重新登录对应区服账号",
        ))
    }
}

pub(super) fn same_credentials(left: &Account, right: &Account) -> bool {
    left.owner_user_id == right.owner_user_id && left.kuro_account_id == right.kuro_account_id
}

impl AccountSession {
    pub(crate) async fn ensure_current(&self) -> Result<()> {
        self.repository.ensure_owner_current(&self.owner).await
    }

    pub async fn ww_roles(&self) -> Result<Vec<KuroRoleSummary>> {
        let (_, roles) = self
            .kurohead
            .list_ww_roles(
                self.owner.storage_key(),
                Some(&self.account.kuro_account_id),
            )
            .await
            .map_err(anyhow::Error::new)?;
        Ok(roles)
    }

    pub async fn discover(self, uid: &str) -> Result<RoleSession> {
        self.ensure_current().await?;
        let roles = self.ww_roles().await?;
        let role = roles
            .into_iter()
            .find(|role| role.uid == uid)
            .ok_or_else(|| {
                user_error("当前库街区账号未找到指定鸣潮 UID，请核对 UID 或登录对应账号")
            })?;
        Ok(RoleSession {
            account: self,
            uid: role.uid,
            server_id: role.server_id,
        })
    }
}

impl RoleSession {
    pub(crate) fn uid(&self) -> &str {
        &self.uid
    }

    pub(crate) fn server_id(&self) -> Option<&str> {
        self.server_id.as_deref()
    }

    pub(crate) fn repository(&self) -> &WwRepository {
        &self.account.repository
    }

    pub(crate) fn owner(&self) -> &ResolvedOwner {
        &self.account.owner
    }

    pub(crate) async fn ensure_current(&self) -> Result<()> {
        self.account.ensure_current().await
    }

    pub(crate) fn overview_proof(&self) -> crate::overview::OverviewProof {
        crate::overview::OverviewProof {
            account: self.account.account.clone(),
            uid: self.uid.clone(),
            server_id: self.server_id.clone(),
        }
    }

    pub(crate) fn is_overseas(&self) -> bool {
        self.account.account.kuro_account_id.starts_with("os:")
    }

    pub(crate) async fn overseas_snapshot(&self) -> Result<OverseasRoleSnapshot> {
        let server_id = self
            .server_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| user_error("国际服角色缺少大区信息，请重新登录后再试"))?;
        self.account
            .kurohead
            .overseas_role_info(
                self.account.owner.storage_key(),
                Some(&self.account.account.kuro_account_id),
                &self.uid,
                server_id,
            )
            .await
            .map_err(anyhow::Error::new)
    }

    pub(crate) fn require_cn(&self, feature: &str) -> Result<()> {
        if self.is_overseas() {
            return Err(user_error(format!(
                "当前角色为国际服，暂不支持{feature}（该数据仅国服库街区提供）"
            )));
        }
        Ok(())
    }

    pub(crate) fn kuro_client(&self) -> KuroClient<ManagedKuroTransport> {
        KuroClient::new(ManagedKuroTransport::new(
            self.account.kurohead.clone(),
            self.account.owner.storage_key(),
            self.account.account.kuro_account_id.clone(),
            Some(self.uid.clone()),
            self.server_id.clone(),
        ))
    }

    pub async fn panel_api(self) -> Result<Arc<dyn PanelApi>> {
        self.require_cn("在线角色面板刷新")?;
        self.account.ensure_current().await?;
        let client = self.kuro_client();
        Ok(Arc::new(KuroPanelApi {
            repository: self.account.repository,
            owner: self.account.owner,
            identity: PanelIdentity {
                kuro_account_id: self.account.account.kuro_account_id,
                server_id: self.server_id,
            },
            client,
            uid: self.uid,
        }))
    }

    pub async fn role_detail(&self) -> Result<RoleDetail> {
        self.account.ensure_current().await?;
        if self.is_overseas() {
            let snapshot = self.overseas_snapshot().await?;
            ensure!(
                snapshot.role_id == self.uid,
                "国际服角色信息 UID 与当前绑定不一致"
            );
            return Ok(snapshot.to_role_detail());
        }
        self.kuro_client()
            .role_base_info(&self.uid, self.server_id.as_deref())
            .await
    }

    pub async fn daily(&self) -> Result<KuroDailyInfo> {
        self.account.ensure_current().await?;
        if self.is_overseas() {
            let snapshot = self.overseas_snapshot().await?;
            ensure!(
                snapshot.role_id == self.uid,
                "国际服每日响应 UID 与绑定不一致，请稍后重试"
            );
            return Ok(snapshot.to_daily_info());
        }
        self.kuro_client()
            .daily_info(&self.uid, self.server_id.as_deref())
            .await
    }

    pub async fn daily_with_account(&self) -> Result<(KuroDailyInfo, KuroDailyAccountInfo)> {
        self.account.ensure_current().await?;
        if self.is_overseas() {
            let snapshot = self.overseas_snapshot().await?;
            ensure!(
                snapshot.role_id == self.uid,
                "国际服每日响应 UID 与绑定不一致，请稍后重试"
            );
            return Ok((snapshot.to_daily_info(), snapshot.to_daily_account_info()));
        }
        let client = self.kuro_client();
        let (daily, account) = tokio::try_join!(
            client.daily_info(&self.uid, self.server_id.as_deref()),
            client.daily_account_info(&self.uid, self.server_id.as_deref()),
        )?;
        ensure!(
            daily.role_id.as_deref().is_none_or(|uid| uid == self.uid),
            "每日响应 UID 与绑定不一致，请稍后重试"
        );
        ensure!(
            account.uid.as_deref().is_none_or(|uid| uid == self.uid),
            "账号响应 UID 与绑定不一致，请稍后重试"
        );
        ensure!(
            daily
                .server_id
                .as_deref()
                .zip(self.server_id.as_deref())
                .is_none_or(|(actual, expected)| actual == expected),
            "每日响应服务器与绑定不一致，请稍后重试"
        );
        Ok((daily, account))
    }

    /// 供 `ww体力` 卡片独立拉取本期逆境深塔与冥歌海墟记录，单接口失败互不影响且不阻断体力查询。
    pub async fn daily_challenges(
        &self,
    ) -> (
        Option<crate::integrations::kuro::KuroTowerRecord>,
        Option<crate::integrations::kuro::KuroSlashRecord>,
    ) {
        if self.is_overseas() {
            return (None, None);
        }
        let client = self.kuro_client();
        let server = self.server_id.as_deref();
        let (tower, slash) = tokio::join!(
            client.tower_record(&self.uid, server),
            client.slash_record(&self.uid, server),
        );
        let tower = match tower {
            Ok(record) => Some(record),
            Err(error) => {
                tracing::debug!(uid = %self.uid, %error, "体力卡片附带查询逆境深塔失败，降级为暂不可用");
                None
            }
        };
        let slash = match slash {
            Ok(record) => Some(record),
            Err(error) => {
                tracing::debug!(uid = %self.uid, %error, "体力卡片附带查询冥歌海墟失败，降级为暂不可用");
                None
            }
        };
        (tower, slash)
    }
}

struct KuroPanelApi {
    repository: WwRepository,
    owner: ResolvedOwner,
    identity: PanelIdentity,
    client: KuroClient<ManagedKuroTransport>,
    uid: String,
}

#[async_trait::async_trait]
impl PanelApi for KuroPanelApi {
    fn identity(&self) -> &PanelIdentity {
        &self.identity
    }
    async fn refresh_data(&self) -> Result<()> {
        self.repository.ensure_owner_current(&self.owner).await?;
        self.client
            .refresh_panel_data(&self.uid, self.identity.server_id.as_deref())
            .await
    }
    async fn roster(&self) -> Result<CharacterRoster> {
        self.repository.ensure_owner_current(&self.owner).await?;
        self.client
            .character_roster(&self.uid, self.identity.server_id.as_deref())
            .await
    }
    async fn character(&self, id: u32) -> Result<CharacterDetail> {
        self.repository.ensure_owner_current(&self.owner).await?;
        self.client
            .character_detail(&self.uid, self.identity.server_id.as_deref(), id)
            .await
    }
    async fn base_levels(&self) -> Result<Option<(Option<u32>, Option<u32>)>> {
        self.repository.ensure_owner_current(&self.owner).await?;
        let info = self
            .client
            .role_base_info(&self.uid, self.identity.server_id.as_deref())
            .await?;
        Ok(Some((
            (info.level > 0).then_some(info.level),
            (info.world_level > 0).then_some(info.world_level),
        )))
    }
}
