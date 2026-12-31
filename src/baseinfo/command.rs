use crate::graphics::{CardRendererHandle, current_renderer};
use crate::utils::error_reply::{ErrorCode, reply_text_with_prefix};
use anyhow::Result;
use async_trait::async_trait;
use nuono_plugin::{Bot, CommandHandler, Event, MatchData};

use super::service::{BoundRoleServiceHandle, RoleServiceHandle};

pub struct RoleQueryHandler {
    roles: RoleServiceHandle,
    bound_roles: Option<BoundRoleServiceHandle>,
    renderer: CardRendererHandle,
}

impl RoleQueryHandler {
    pub fn new(roles: RoleServiceHandle, renderer: CardRendererHandle) -> Self {
        Self {
            roles,
            bound_roles: None,
            renderer,
        }
    }

    pub fn with_bound_roles(mut self, bound_roles: BoundRoleServiceHandle) -> Self {
        self.bound_roles = Some(bound_roles);
        self
    }
}

#[async_trait]
impl CommandHandler for RoleQueryHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let requested_uid = data.args.trim();
        if !requested_uid.is_empty() && !requested_uid.chars().all(|ch| ch.is_ascii_digit()) {
            bot.send("鸣潮 UID 只能包含数字").await?;
            return Ok(());
        }

        let mut owner_proof = None;
        let result = if let Some(bound_roles) = &self.bound_roles {
            let service = bound_roles
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone();
            match (service, requested_uid) {
                (Some(service), uid) => match service.owner_for_event(event).await {
                    Ok(owner) => {
                        owner_proof = Some((service.clone(), owner));
                        if uid.is_empty() {
                            service.default_role_for_event(event).await
                        } else {
                            service.role_for_event(event, uid).await
                        }
                    }
                    Err(error) => Err(error),
                },
                (None, _) => Ok(None),
            }
        } else {
            Ok(None)
        };

        let result = match result {
            Ok(result) => result,
            Err(error) => {
                tracing::warn!(uid = requested_uid, error = %error, "鸣潮绑定角色查询失败");
                bot.send(reply_text_with_prefix(
                    &error,
                    event.command_prefix(),
                    "鸣潮角色查询未完成，请稍后重试。",
                ))
                .await?;
                return Ok(());
            }
        };

        let result = match (result, requested_uid) {
            (Some(role), _) => Ok(role),
            (None, "") => {
                if self.bound_roles.is_some() {
                    bot.send("用法：ww 查询 <鸣潮 UID>\n已登录用户可直接使用 ww 查询默认角色")
                        .await?;
                } else {
                    bot.send("用法：ww 查询 <鸣潮 UID>").await?;
                }
                return Ok(());
            }
            (None, uid) => {
                let roles = self
                    .roles
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone()
                    .ok_or_else(|| ErrorCode::LoginRequired.error());
                match roles {
                    Ok(roles) => roles.role_detail(uid).await,
                    Err(error) => Err(error),
                }
            }
        };

        match result {
            Ok(role) => {
                let png = current_renderer(&self.renderer)?.role(role).await?;
                if let Some((service, owner)) = owner_proof {
                    service.ensure_owner_current(&owner).await?;
                }
                bot.send_image(png).await?;
            }
            Err(error) => {
                tracing::warn!(uid = requested_uid, error = %error, "鸣潮角色查询失败");
                bot.send(reply_text_with_prefix(
                    &error,
                    event.command_prefix(),
                    "鸣潮角色查询未完成，请稍后重试。",
                ))
                .await?;
            }
        }
        Ok(())
    }
}
