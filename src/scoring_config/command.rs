use super::{ScoringConfigServiceHandle, ScoringConfigUserError, service::ScoringConfigRequest};
use crate::{identity::NativeOwner, native_delivery::NativeNotificationTarget};
use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, PermissionLevel, TriggerType};
use std::sync::Arc;

fn split_argument(text: &str) -> Result<(&str, &str)> {
    let text = text.trim();
    let position = text
        .find(char::is_whitespace)
        .ok_or_else(|| ScoringConfigUserError("参数不完整，请查看 ww评分配置 的用法".into()))?;
    let (first, rest) = text.split_at(position);
    let rest = rest.trim();
    ensure!(
        !rest.is_empty(),
        ScoringConfigUserError("参数不完整，请查看 ww评分配置 的用法".into())
    );
    Ok((first, rest))
}
fn revision(text: &str) -> Result<i64> {
    let revision = text
        .parse::<i64>()
        .map_err(|_| ScoringConfigUserError("修订须为非负整数，请先查看当前修订".into()))?;
    ensure!(
        revision >= 0,
        ScoringConfigUserError("修订须为非负整数".into())
    );
    Ok(revision)
}
pub fn request_from_match(data: &MatchData) -> Result<ScoringConfigRequest> {
    let action = data.named("action").unwrap_or("");
    let args = data.named("args").unwrap_or("").trim();
    ensure!(
        args.len() <= super::MAX_CONFIGURATION_BYTES + 128,
        ScoringConfigUserError("评分配置输入超过1MiB".into())
    );
    Ok(match action {
        "" => {
            ensure!(
                args.is_empty(),
                ScoringConfigUserError(
                    "请使用 查看、模板、预览、保存、启用、停用、重置、导出、导入预检或导入确认"
                        .into()
                )
            );
            ScoringConfigRequest::Overview
        }
        "修订" => {
            ensure!(
                args.is_empty(),
                ScoringConfigUserError("用法：ww评分配置修订".into())
            );
            ScoringConfigRequest::Revision
        }
        "查看" => {
            ensure!(
                !args.is_empty(),
                ScoringConfigUserError("用法：ww评分配置查看 <角色名或ID>".into())
            );
            ScoringConfigRequest::Show(args.into())
        }
        "模板" if args.is_empty() => ScoringConfigRequest::Templates,
        "模板" => ScoringConfigRequest::Template(args.into()),
        "预览" => {
            ensure!(
                !args.is_empty(),
                ScoringConfigUserError("用法：ww评分配置预览 <角色名或ID>".into())
            );
            ScoringConfigRequest::Preview {
                character: args.into(),
                candidate: None,
            }
        }
        "候选预览" => {
            let (character, json) = split_argument(args)?;
            ScoringConfigRequest::Preview {
                character: character.into(),
                candidate: Some(json.into()),
            }
        }
        "保存" => {
            let (expected, json) = split_argument(args)?;
            ScoringConfigRequest::Save {
                expected_revision: revision(expected)?,
                json: json.into(),
            }
        }
        "启用" | "停用" | "重置" => {
            let (character, expected) = split_argument(args)?;
            let expected_revision = revision(expected)?;
            if action == "重置" {
                ScoringConfigRequest::Reset {
                    character: character.into(),
                    expected_revision,
                }
            } else {
                ScoringConfigRequest::SetEnabled {
                    character: character.into(),
                    enabled: action == "启用",
                    expected_revision,
                }
            }
        }
        "导入预检" => {
            ensure!(
                !args.is_empty(),
                ScoringConfigUserError("用法：ww评分配置导入预检 <完整包JSON>".into())
            );
            ScoringConfigRequest::ImportPrecheck(args.into())
        }
        "导入确认" => {
            let (reviewed_hash, json) = split_argument(args)?;
            ScoringConfigRequest::ImportApply {
                reviewed_hash: reviewed_hash.into(),
                json: json.into(),
            }
        }
        "导出" => ScoringConfigRequest::Export((!args.is_empty()).then(|| args.into())),
        _ => {
            return Err(ScoringConfigUserError(
                "评分配置操作不支持，请查看 ww评分配置 的用法".into(),
            )
            .into());
        }
    })
}

pub struct ScoringConfigHandler {
    service: ScoringConfigServiceHandle,
}
impl ScoringConfigHandler {
    pub fn new(service: ScoringConfigServiceHandle) -> Self {
        Self { service }
    }
}
#[async_trait]
impl CommandHandler for ScoringConfigHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("评分配置尚未初始化或已停用"))?;
        let target = NativeNotificationTarget::from_event(event)?;
        let native = NativeOwner::from_event(event)?;
        let result = match request_from_match(&data) {
            Ok(request) => {
                if request.requires_private() && !target.is_private() {
                    Err(
                        ScoringConfigUserError("完整配置、导入和本人预览请在私聊操作".into())
                            .into(),
                    )
                } else {
                    match service.execute(native, request).await {
                        Ok(reply) => service.deliver(bot.clone(), target.clone(), reply).await,
                        Err(error) => Err(error),
                    }
                }
            }
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            let message = crate::utils::error_reply::public_error_message_with_prefix(&error, event.command_prefix()).unwrap_or_else(|| {
                tracing::warn!("鸣潮评分配置操作或交付未确认完成");
                "评分配置操作或交付未确认完成，部分结果可能已发送。变更请先查看当前修订与配置，避免直接重复提交。".into()
            });
            service.send(bot.clone(), target, message).await?;
        }
        Ok(())
    }
}

pub fn commands(service: ScoringConfigServiceHandle) -> Vec<Command> {
    vec![
        Command::new(r"^评分配置(?P<action>修订|查看|模板|预览|候选预览|导出)?(?:\s+(?P<args>[\s\S]*))?$", Arc::new(ScoringConfigHandler::new(service.clone())))
            .match_type(TriggerType::Regex).priority(3).block(true)
            .usage("ww评分配置 / ww评分配置修订 / ww评分配置查看 <角色或ID> / ww评分配置模板 [模板键] / ww评分配置预览 <角色或ID> / ww评分配置候选预览 <角色或ID> <完整角色JSON> / ww评分配置导出 [角色或ID]")
            .description("查看全局评分配置、只读模板与本人离线预览；不修改面板")
            .hide_from_help()
            .permission(PermissionLevel::Everyone),
        Command::new(r"^评分配置(?P<action>保存|启用|停用|重置|导入预检|导入确认)(?:\s+(?P<args>[\s\S]*))?$", Arc::new(ScoringConfigHandler::new(service)))
            .match_type(TriggerType::Regex).priority(4).block(true)
            .usage("ww评分配置保存 <全局修订> <完整角色JSON> / ww评分配置启用|停用|重置 <角色或ID> <全局修订> / ww评分配置导入预检 <完整包JSON> / ww评分配置导入确认 <完整摘要> <同一完整包JSON>")
            .description("管理员原子修改全局权重、条件与开关；来源封存、版本CAS与导入回执")
            .permission(PermissionLevel::BotAdmin),
    ]
}
