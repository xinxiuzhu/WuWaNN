//! `ww卡片` / `ww查询` 账号完整档案服务与指令入口。
use std::{
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::{
    Bot, Command, CommandHandler, Event, ImageSource, MatchData, PluginTaskScope, TriggerType,
};
use tokio::sync::oneshot;

use crate::{
    bind::LoginService,
    charinfo::CharacterRoster,
    graphics::CardRenderer,
    identity::{NativeOwner, ResolvedOwner},
    integrations::kuro::{KuroCalabashInfo, KuroCompanionAccountInfo},
    native_delivery::{NativeNotificationTarget, managed_delivery},
    overview::{OverviewProof, service::OverviewUserError},
    render::document::RenderedPage,
};

pub type AccountOverviewServiceHandle = Arc<Mutex<Option<Arc<AccountOverviewService>>>>;

pub(crate) struct AccountProfileSnapshot {
    pub proof: OverviewProof,
    pub account: KuroCompanionAccountInfo,
    pub roles: CharacterRoster,
    pub calabash: KuroCalabashInfo,
    pub cached_roles: Vec<AccountProfileRoleCache>,
}

pub(crate) struct AccountProfileRoleCache {
    pub role_id: u32,
    pub chain_count: u32,
    pub weapon_id: u32,
    pub weapon_star_level: u32,
    pub weapon_resonance: Option<u32>,
}

/// 从已绑定会话拉取本人账号档案、角色目录、数据坞及本地已缓存练度（兼容国服与国际服）。
pub(crate) async fn fetch_account_profile(
    session: &crate::bind::session::RoleSession,
) -> Result<AccountProfileSnapshot> {
    session.ensure_current().await?;
    let uid = session.uid();
    let server = session.server_id();
    if session.is_overseas() {
        let snapshot = session.overseas_snapshot().await?;
        ensure!(
            snapshot.role_id == uid,
            "国际服账号总览 UID 与当前绑定不一致"
        );
        let account = snapshot.to_companion_account_info();
        session.ensure_current().await?;
        return Ok(AccountProfileSnapshot {
            proof: session.overview_proof(),
            account,
            roles: CharacterRoster {
                role_list: Vec::new(),
                show_role_id_list: None,
                show_to_guest: false,
            },
            calabash: KuroCalabashInfo::default(),
            cached_roles: Vec::new(),
        });
    }
    let client = session.kuro_client();
    let (account, roles, calabash) = tokio::try_join!(
        client.companion_account(uid, server),
        client.character_roster(uid, server),
        client.calabash_info(uid, server),
    )?;
    if let Some(id) = account.id {
        ensure!(id.to_string() == uid, "账号总览UID与绑定不一致");
    }
    let binding = session
        .repository()
        .binding_for_owner(session.owner(), uid)
        .await?
        .ok_or_else(|| crate::utils::error_reply::ErrorCode::RetryLater.error())?;
    ensure!(
        binding.server_id.as_deref() == server,
        "账号区服已更新，请重新查询"
    );
    let ids: Vec<_> = roles.role_list.iter().map(|role| role.role_id).collect();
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
            cached_roles.push(AccountProfileRoleCache {
                role_id: detail.role.role_id,
                chain_count: detail
                    .chain_list
                    .iter()
                    .filter(|chain| chain.unlocked)
                    .count()
                    .min(6) as u32,
                weapon_id: detail.weapon_data.weapon.weapon_id,
                weapon_star_level: detail.weapon_data.weapon.weapon_star_level,
                weapon_resonance: detail.weapon_data.reson_level,
            });
        }
    }
    session.ensure_current().await?;
    Ok(AccountProfileSnapshot {
        proof: session.overview_proof(),
        account,
        roles,
        calabash,
        cached_roles,
    })
}

#[derive(Clone)]
pub struct AccountOverviewRequest {
    pub uid: Option<String>,
}

pub struct AccountOverviewPage {
    pub rendered: RenderedPage,
    owner: ResolvedOwner,
    requested_uid: Option<String>,
    proof: OverviewProof,
}

pub struct AccountOverviewService {
    login: Arc<LoginService>,
    renderer: Arc<CardRenderer>,
    tasks: Arc<PluginTaskScope>,
    visitor: Mutex<Option<Arc<crate::public_visitor::VisitorService>>>,
    avatars: Option<crate::user_avatar::AvatarStoreHandle>,
}

impl AccountOverviewService {
    pub fn new(
        login: Arc<LoginService>,
        renderer: Arc<CardRenderer>,
        tasks: Arc<PluginTaskScope>,
    ) -> Arc<Self> {
        Arc::new(Self {
            login,
            renderer,
            tasks,
            visitor: Mutex::new(None),
            avatars: None,
        })
    }

    pub fn with_avatars(
        self: Arc<Self>,
        avatars: crate::user_avatar::AvatarStoreHandle,
    ) -> Arc<Self> {
        Arc::new(Self {
            login: self.login.clone(),
            renderer: self.renderer.clone(),
            tasks: self.tasks.clone(),
            visitor: Mutex::new(self.visitor()),
            avatars: Some(avatars),
        })
    }

    pub fn with_visitor(
        self: Arc<Self>,
        visitor: Arc<crate::public_visitor::VisitorService>,
    ) -> Arc<Self> {
        *self.visitor.lock().unwrap_or_else(|p| p.into_inner()) = Some(visitor);
        self
    }

    fn visitor(&self) -> Option<Arc<crate::public_visitor::VisitorService>> {
        self.visitor
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub async fn query(
        self: &Arc<Self>,
        bot: &Bot,
        event: &Event<'_>,
        request: AccountOverviewRequest,
    ) -> Result<AccountOverviewPage> {
        if let Some(uid) = &request.uid {
            ensure!(
                !uid.is_empty() && uid.len() <= 20 && uid.bytes().all(|b| b.is_ascii_digit()),
                OverviewUserError("UID必须为1–20位数字".into())
            );
        }
        let native = NativeOwner::from_event(event)?;
        let target = NativeNotificationTarget::from_event(event)?;
        let avatar_store = self
            .avatars
            .as_ref()
            .and_then(|handle| handle.lock().unwrap_or_else(|p| p.into_inner()).clone());
        let avatar = match avatar_store {
            Some(store) => match store.for_event(bot, event, false).await {
                Ok(frame) => Some(frame),
                Err(_) => Some(store.fallback(crate::user_avatar::AvatarState::Failed)),
            },
            None => None,
        };
        let service = self.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("account-profile-query", async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(60), service.run(native, target, request, avatar)) =>
                    result.unwrap_or_else(|_| Err(OverviewUserError("账号总览查询超时，请稍后重试".into()).into())),
            };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("账号总览查询已取消"))?
    }

    async fn run(
        &self,
        native: NativeOwner,
        target: NativeNotificationTarget,
        request: AccountOverviewRequest,
        avatar: Option<crate::user_avatar::AvatarFrame>,
    ) -> Result<AccountOverviewPage> {
        let owner = self.login.owner_for_native(&native).await?;
        target.validate_for_owner(&owner)?;
        let snapshot = self
            .login
            .account_profile(&owner, request.uid.as_deref())
            .await?
            .ok_or_else(|| crate::utils::error_reply::ErrorCode::BindingRequired.error())?;
        let proof = snapshot.proof.clone();
        let rendered = self.renderer.account_card(&snapshot, avatar).await?;
        self.login
            .ensure_overview_current(&owner, request.uid.as_deref(), &proof)
            .await?;
        Ok(AccountOverviewPage {
            rendered,
            owner,
            requested_uid: request.uid,
            proof,
        })
    }

    pub async fn deliver(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        page: AccountOverviewPage,
    ) -> Result<()> {
        let service = self.clone();
        let confirmed = Arc::new(AtomicBool::new(false));
        let delivered = confirmed.clone();
        managed_delivery(
            &self.tasks,
            "account-profile-delivery",
            async move {
                let segment = ImageSource::bytes(page.rendered.bytes)
                    .into_native_segment()
                    .await?;
                target.validate_for_owner(&page.owner)?;
                service
                    .login
                    .ensure_overview_current(
                        &page.owner,
                        page.requested_uid.as_deref(),
                        &page.proof,
                    )
                    .await?;
                bot.send_native_routed_notify(&target.route, &target.target, vec![segment])
                    .await?;
                delivered.store(true, Ordering::Release);
                Ok(())
            },
            Some(confirmed),
        )
        .await
    }

    async fn send<F>(&self, delivery: F) -> Result<()>
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        managed_delivery(&self.tasks, "account-profile-notice", delivery, None).await
    }
}

pub fn request_from_match(data: &MatchData) -> Result<AccountOverviewRequest> {
    let parameters = data.named("params").unwrap_or(data.args.as_str());
    ensure!(
        parameters.len() <= 256,
        OverviewUserError("账号总览参数过长".into())
    );
    let mut uid = None;
    for token in parameters.split_whitespace() {
        let value = if let Some((name, value)) = token.split_once('=') {
            ensure!(
                name.eq_ignore_ascii_case("UID"),
                OverviewUserError("仅支持 UID=UID 参数".into())
            );
            value
        } else {
            token
        };
        ensure!(
            uid.is_none()
                && !value.is_empty()
                && value.len() <= 20
                && value.bytes().all(|b| b.is_ascii_digit()),
            OverviewUserError("UID必须为1–20位数字，不能重复".into())
        );
        uid = Some(value.to_owned());
    }
    Ok(AccountOverviewRequest { uid })
}

pub struct AccountOverviewHandler {
    service: AccountOverviewServiceHandle,
}

enum AccountQueryPage {
    Own(Box<AccountOverviewPage>),
    Public(
        Arc<crate::public_visitor::VisitorService>,
        Box<crate::public_visitor::VisitorPage>,
    ),
}

impl AccountOverviewHandler {
    pub fn new(service: AccountOverviewServiceHandle) -> Self {
        Self { service }
    }
}

#[async_trait]
impl CommandHandler for AccountOverviewHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let target = NativeNotificationTarget::from_event(event)?;
        let prefix = event
            .text()
            .trim()
            .strip_suffix(data.full_match.trim())
            .unwrap_or("")
            .to_owned();
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("账号总览服务尚未初始化或已停用"))?;
        let result = async {
            let data = crate::public_visitor::service::clean_match(event, data)?;
            let request = request_from_match(&data)?;
            if let Some(visitor) = service.visitor()
                && let Some(page) = visitor
                    .query_if_public(
                        bot,
                        event,
                        crate::public_visitor::VisitorKind::Account,
                        request.uid.as_deref(),
                        1,
                        None,
                    )
                    .await?
            {
                return Ok(AccountQueryPage::Public(visitor, Box::new(page)));
            }
            // 未安装公开访客服务时禁止将 @他人 退化为本人账号查询。
            if service.visitor().is_none() && !event.native_user_mentions()?.is_empty() {
                return Err(OverviewUserError("公开提及查询尚未初始化".into()).into());
            }
            let page = service.query(bot, event, request).await?;
            Ok::<_, anyhow::Error>(AccountQueryPage::Own(Box::new(page)))
        }
        .await;
        let failure = match result {
            Ok(AccountQueryPage::Public(visitor, page)) => {
                let text = crate::public_visitor::service::continuation(
                    &prefix,
                    crate::public_visitor::VisitorKind::Account,
                    &page,
                );
                visitor
                    .deliver(bot.clone(), target.clone(), *page, text)
                    .await
                    .err()
            }
            Ok(AccountQueryPage::Own(page)) => service
                .deliver(bot.clone(), target.clone(), *page)
                .await
                .err(),
            Err(error) => Some(error),
        };
        if let Some(error) = failure {
            let text = crate::utils::error_reply::public_error_message_with_prefix(&error, &prefix)
                .unwrap_or_else(|| {
                    tracing::warn!("账号总览查询未完成");
                    "账号总览查询未完成，请稍后重试。".into()
                });
            let bot = bot.clone();
            service
                .send(async move {
                    bot.send_native_routed_notify(&target.route, &target.target, text)
                        .await?;
                    Ok(())
                })
                .await?;
        }
        Ok(())
    }
}

pub fn commands(service: AccountOverviewServiceHandle) -> Vec<Command> {
    vec![
        Command::new(
            r"^(?P<view>查询|卡片)(?P<params>(?:\s*(?:(?i:UID=)[0-9]{1,20}|[0-9]{9}|\[CQ:at,[^\]]+\]|<at\b[^>]*>[^<]*</at>|<@[^\r\n>]+>|@[^\r\n]+))*)\s*$",
            Arc::new(AccountOverviewHandler::new(service)),
        )
        .match_type(TriggerType::Regex)
        .display_name("账号档案名片")
        .priority(1)
        .block(true)
        .usage("ww卡片 [UID]")
        .description("一图展示漂泊者完整账号档案与共鸣者名册；提及他人或指定其他UID时查询库街区公开访客数据"),
    ]
}
