use std::sync::{Arc, Mutex};

use anyhow::{Result, ensure};
use nuono_plugin::{CommandHandler, config::PluginConfigHandle, prelude::*};

use crate::{
    database::WwRepository,
    identity::{NativeOwner, ResolvedOwner},
    utils::error_reply::{DEFAULT_PREFIX, ErrorCode, reply_text_with_prefix, user_error},
};

pub type GroupServiceHandle = Arc<Mutex<Option<Arc<GroupService>>>>;

#[derive(Clone, Copy, Debug)]
pub enum GroupAction {
    Policy,
    Status,
    Join,
    Leave,
    RemoveUid,
}

pub struct GroupService {
    repository: WwRepository,
    config: Option<PluginConfigHandle>,
}

pub fn global_requires_login(config: Option<&PluginConfigHandle>) -> bool {
    config
        .and_then(|config| {
            config
                .snapshot()
                .get("rank_requires_login")
                .and_then(serde_json::Value::as_bool)
        })
        .unwrap_or(false)
}

fn parse_rank_policy_with_prefix(args: &str, prefix: &str) -> Result<Option<bool>> {
    match args.trim() {
        "1" => Ok(Some(false)),
        "2" => Ok(Some(true)),
        "默认" | "default" => Ok(None),
        _ => Err(user_error(format!(
            "用法：{prefix}设置群排行 1（无需登录）/ 2（需要登录）/ 默认"
        ))),
    }
}

fn validate_uid(uid: &str) -> Result<&str> {
    ensure!(
        uid.len() == 9 && uid.bytes().all(|b| b.is_ascii_digit()),
        user_error("请填写九位鸣潮 UID")
    );
    Ok(uid)
}

impl GroupService {
    pub fn new(repository: WwRepository, config: Option<PluginConfigHandle>) -> Self {
        Self { repository, config }
    }

    async fn selected_uid(&self, owner: &ResolvedOwner, args: &str) -> Result<String> {
        if !args.trim().is_empty() {
            return Ok(validate_uid(args.trim())?.into());
        }
        Ok(self
            .repository
            .default_binding(owner)
            .await?
            .ok_or_else(|| ErrorCode::BindingRequired.error())?
            .game_uid)
    }

    /// Configuration authority comes from the framework grants for this native actor and group.
    pub async fn execute(
        &self,
        event: &Event<'_>,
        action: GroupAction,
        args: &str,
    ) -> Result<String> {
        let prefix = if event.command_prefix().trim().is_empty() {
            DEFAULT_PREFIX
        } else {
            event.command_prefix()
        };
        let target = crate::native_delivery::NativeNotificationTarget::from_event(event)?;
        let owner = self
            .repository
            .resolve_owner(&NativeOwner::from_event(event)?)
            .await?;
        match action {
            GroupAction::Policy => {
                let policy = parse_rank_policy_with_prefix(args, prefix)?;
                self.repository
                    .set_group_rank_policy(&owner, &target, policy)
                    .await?;
                let effective =
                    policy.unwrap_or_else(|| global_requires_login(self.config.as_ref()));
                Ok(format!(
                    "已将本群排行设为{}{}",
                    login_label(effective),
                    if policy.is_none() {
                        "（跟随全局设置）"
                    } else {
                        ""
                    }
                ))
            }
            GroupAction::Status => {
                ensure!(
                    args.trim().is_empty(),
                    user_error(format!("用法：{prefix}群排行设置"))
                );
                let policy = self.repository.group_policy(&target).await?;
                let uids = self.repository.own_group_uids(&owner, &target).await?;
                Ok(format!(
                    "本群排行：{}{}\n你在本群参与的 UID：{}",
                    login_label(policy.requires_login(global_requires_login(self.config.as_ref()))),
                    if policy.rank_requires_login.is_none() {
                        "（跟随全局设置）"
                    } else {
                        ""
                    },
                    if uids.is_empty() {
                        "暂无".into()
                    } else {
                        uids.join("、")
                    }
                ))
            }
            GroupAction::Join => {
                let uid = self.selected_uid(&owner, args).await?;
                self.repository
                    .join_group_binding(&owner, &uid, &target)
                    .await?;
                Ok(format!("已将鸣潮 UID {uid} 加入本群排行"))
            }
            GroupAction::Leave => {
                let uid = if args.trim() == "全部" {
                    None
                } else {
                    Some(self.selected_uid(&owner, args).await?)
                };
                let removed = self
                    .repository
                    .leave_group_bindings(&owner, uid.as_deref(), &target)
                    .await?;
                Ok(format!(
                    "已退出本群的 {removed} 条 UID 关系，鸣潮账号绑定保留"
                ))
            }
            GroupAction::RemoveUid => {
                let uid = validate_uid(args.trim())?;
                let removed = self
                    .repository
                    .remove_group_uid(&owner, &target, uid)
                    .await?;
                Ok(format!(
                    "已清理鸣潮 UID {uid} 在本群的 {removed} 条关系，鸣潮账号绑定保留"
                ))
            }
        }
    }
}

fn login_label(required: bool) -> &'static str {
    if required {
        "需要登录"
    } else {
        "无需登录"
    }
}

struct GroupCommandHandler {
    service: GroupServiceHandle,
    action: GroupAction,
}

#[async_trait]
impl CommandHandler for GroupCommandHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let reply = match service {
            Some(service) => {
                let owner = service
                    .repository
                    .resolve_owner(&NativeOwner::from_event(event)?)
                    .await?;
                let reply = match service.execute(event, self.action, &data.args).await {
                    Ok(reply) => reply,
                    Err(error) => {
                        tracing::warn!(%error, "鸣潮群关系操作失败");
                        reply_text_with_prefix(
                            &error,
                            event.command_prefix(),
                            "群关系操作未完成，请核对 UID 和参数后重试。",
                        )
                    }
                };
                service.repository.ensure_owner_current(&owner).await?;
                reply
            }
            None => "鸣潮群关系服务尚未初始化".into(),
        };
        bot.send(reply).await?;
        Ok(())
    }
}

pub fn commands(service: GroupServiceHandle) -> Vec<Command> {
    [
        (
            "设置群排行",
            GroupAction::Policy,
            "ww设置群排行 1 / 2 / 默认",
            PermissionLevel::Everyone,
        ),
        (
            "群排行设置",
            GroupAction::Status,
            "ww群排行设置",
            PermissionLevel::Everyone,
        ),
        (
            "加入群排行",
            GroupAction::Join,
            "ww加入群排行 [鸣潮 UID]",
            PermissionLevel::Everyone,
        ),
        (
            "退出群排行",
            GroupAction::Leave,
            "ww退出群排行 [鸣潮 UID / 全部]",
            PermissionLevel::Everyone,
        ),
        (
            "清理",
            GroupAction::RemoveUid,
            "ww清理 <鸣潮 UID>",
            PermissionLevel::Everyone,
        ),
    ]
    .into_iter()
    .map(|(name, action, usage, permission)| {
        let mut command = Command::new(
            name,
            Arc::new(GroupCommandHandler {
                service: service.clone(),
                action,
            }),
        )
        .description("管理本群鸣潮排行设置与 UID 关系")
        .usage(usage)
        .hide_from_help()
        .permission(permission)
        .match_type(TriggerType::Prefix)
        .priority(10)
        .block(true);
        if matches!(action, GroupAction::RemoveUid) {
            command = command.alias("清理群排行");
        }
        if matches!(action, GroupAction::Status) {
            command = command.match_type(TriggerType::FullMatch);
        }
        command
    })
    .collect()
}
