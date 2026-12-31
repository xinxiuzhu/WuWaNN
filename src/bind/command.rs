//! `ww登录` 快捷入口：校验群/个人准入权益后通过宿主服务总线透传调用 `kurohead` 底层登录流程。

use std::sync::{Arc, Mutex};

use anyhow::Result;
use async_trait::async_trait;
use nuono_plugin::domain::MessageSegment;
use nuono_plugin::{Bot, CommandHandler, Event, MatchData};

use super::LoginService;
use crate::integrations::kuro::{KuroLoginLink, KuroRegion};
use crate::user_avatar::AvatarStoreHandle;
use crate::utils::error_reply::reply_text_with_prefix;

pub type LoginServiceHandle = Arc<Mutex<Option<Arc<LoginService>>>>;

pub struct LoginCommandHandler {
    service: LoginServiceHandle,
    avatars: Option<AvatarStoreHandle>,
}

impl LoginCommandHandler {
    pub fn new(service: LoginServiceHandle) -> Self {
        Self {
            service,
            avatars: None,
        }
    }

    pub fn with_avatars(mut self, avatars: AvatarStoreHandle) -> Self {
        self.avatars = Some(avatars);
        self
    }
}

#[async_trait]
impl CommandHandler for LoginCommandHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, _data: MatchData) -> Result<()> {
        let Some(service) = self
            .service
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
        else {
            bot.send("鸣潮登录服务尚未初始化，暂时无法生成登录地址")
                .await?;
            return Ok(());
        };

        let target = match service.login_target_for_event(event).await {
            Ok(target) => target,
            Err(error) => {
                tracing::warn!("鸣潮登录身份与会话未能确认");
                bot.send(reply_text_with_prefix(
                    &error,
                    event.command_prefix(),
                    "暂时无法识别你的账号，请稍后重新发送登录指令。",
                ))
                .await?;
                return Ok(());
            }
        };

        let link = match service.create_login_url(event).await {
            Ok(link) => link,
            Err(error) => {
                tracing::warn!(error = %error, "鸣潮登录地址未能生成");
                bot.send(reply_text_with_prefix(
                    &error,
                    event.command_prefix(),
                    "鸣潮登录地址暂时无法生成，请稍后重试。",
                ))
                .await?;
                return Ok(());
            }
        };
        let message = login_message(event, &link)?;
        bot.send_native_routed_notify(&target.route, &target.target, message)
            .await?;
        // 顺手预热发送者平台头像缓存（含事件携带的头像提示），让登录完成自动刷新总览图直接带出真实头像。
        if let Some(store) = self
            .avatars
            .as_ref()
            .and_then(|handle| handle.lock().unwrap_or_else(|p| p.into_inner()).clone())
        {
            let _ = store.for_event(bot, event, false).await;
        }
        Ok(())
    }
}

fn login_message(event: &Event<'_>, link: &KuroLoginLink) -> Result<Vec<MessageSegment>> {
    let mut message = Vec::new();
    if !event.is_private() {
        let owner = crate::identity::NativeOwner::from_event(event)?;
        message.push(MessageSegment::At {
            user_id: owner.identity().value().to_string(),
        });
        message.push(MessageSegment::text(" "));
    }
    let validity = crate::web::format_ticket_validity_hint(link.expires_at_ms, link.reused);
    message.push(MessageSegment::text(format!(
        "请复制地址到浏览器打开登录鸣潮（国服 / 国际服）：\n{}\n{validity}",
        link.url
    )));
    Ok(message)
}

/// 仅限私聊触发的 `ww获取token` 指令处理器：导出本人可粘贴迁移凭据，群聊中由宿主与本地双重拦截。
pub struct ExportTokenCommandHandler {
    service: LoginServiceHandle,
}

impl ExportTokenCommandHandler {
    pub fn new(service: LoginServiceHandle) -> Self {
        Self { service }
    }
}

#[async_trait]
impl CommandHandler for ExportTokenCommandHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, _data: MatchData) -> Result<()> {
        if !event.is_private() {
            bot.send("为保护账号安全，请私聊机器人发送该指令。")
                .await?;
            return Ok(());
        }
        let Some(service) = self
            .service
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
        else {
            bot.send("鸣潮登录服务尚未初始化").await?;
            return Ok(());
        };
        let credentials = match service.export_credentials_for_event(event).await {
            Ok(list) => list,
            Err(error) => {
                bot.send(reply_text_with_prefix(
                    &error,
                    event.command_prefix(),
                    "导出登录信息失败，请稍后重试。",
                ))
                .await?;
                return Ok(());
            }
        };
        if credentials.is_empty() {
            bot.send("当前没有已登录的账号，请先发送 ww登录。")
                .await?;
            return Ok(());
        }

        let bindings = service.bindings_for_event(event).await.unwrap_or_default();
        let mut sections = Vec::with_capacity(credentials.len());
        for item in credentials {
            let label = match item.region {
                KuroRegion::Cn => "token, did:",
                KuroRegion::Overseas => "auto_token, did:",
            };
            let uid_hint = bindings
                .iter()
                .filter(|b| match item.region {
                    KuroRegion::Cn => b
                        .server_id
                        .as_deref()
                        .is_none_or(|s| !crate::integrations::kuro::is_overseas_server_id(s)),
                    KuroRegion::Overseas => b
                        .server_id
                        .as_deref()
                        .is_some_and(crate::integrations::kuro::is_overseas_server_id),
                })
                .map(|b| b.game_uid.as_str())
                .collect::<Vec<_>>()
                .join(" / ");
            let header = if uid_hint.is_empty() {
                format!("{}账号: {}", item.region.display_name(), item.kuro_user_id)
            } else {
                format!("{}鸣潮uid: {}", item.region.display_name(), uid_hint)
            };
            sections.push(format!(
                "{header}\n{label}\n{}, {}\n-------------------------",
                item.credential, item.did
            ));
        }
        bot.send(format!(
            "{}\n提示：可直接整段粘贴到新机器人的登录页导入，请妥善保管切勿转发他人。",
            sections.join("\n")
        ))
        .await?;
        Ok(())
    }
}
