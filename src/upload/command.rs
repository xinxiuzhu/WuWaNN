use std::sync::Arc;

use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, TriggerType};

use super::{PersonalUploadServiceHandle, UploadKind, UploadRequest, UploadUserError};
use crate::native_delivery::NativeNotificationTarget;

pub fn request_from_match(data: &MatchData) -> Result<UploadRequest> {
    let kind = data.named("kind").unwrap_or("");
    let params = data.named("params").unwrap_or("");
    ensure!(
        params.len() <= 1024 && !params.contains('\0'),
        UploadUserError("上传参数过长或无效。".into())
    );
    let mut uid = None;
    let mut nickname = None;
    let mut character = Vec::new();
    for token in params.split_whitespace() {
        if let Some(value) = token
            .strip_prefix("UID=")
            .or_else(|| token.strip_prefix("uid="))
        {
            ensure!(
                uid.is_none(),
                UploadUserError("上传 UID 不能重复指定。".into())
            );
            crate::charinfo::simulation::validate_uid(value)?;
            uid = Some(value.into());
        } else if let Some(value) = token.strip_prefix("昵称=") {
            ensure!(
                nickname.is_none() && !value.is_empty(),
                UploadUserError("昵称只能明确指定一次且不能为空。".into())
            );
            ensure!(
                value.len() <= 256 && !value.chars().any(char::is_control),
                UploadUserError("昵称最长256字节，不能包含控制字符或空白。".into())
            );
            nickname = Some(value.into());
        } else {
            character.push(token);
        }
    }
    let kind = match kind {
        "角色排行" | "面板排行" => {
            let character = character.join(" ");
            UploadKind::Characters {
                character: if character.is_empty() || character == "全部" {
                    None
                } else {
                    ensure!(
                        !character.contains('换') && !character.contains("极限"),
                        UploadUserError(
                            "排行上传只接受本人已存原面板，不能提交替换模拟或极限模板。".into()
                        )
                    );
                    Some(character)
                },
            }
        }
        "抽卡统计" => {
            ensure!(
                character.is_empty(),
                UploadUserError("用法：ww上传抽卡统计 [UID=本人绑定UID] [昵称=显示名]。".into())
            );
            UploadKind::Gacha
        }
        _ => return Err(UploadUserError("未知主动上传入口。".into()).into()),
    };
    Ok(UploadRequest {
        kind,
        uid,
        nickname: nickname.unwrap_or_default(),
    })
}

struct UploadHandler {
    service: PersonalUploadServiceHandle,
}
#[async_trait]
impl CommandHandler for UploadHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("主动排行上传服务尚未初始化或已停用"))?;
        let target = NativeNotificationTarget::from_event(event)?;
        let result = match request_from_match(&data) {
            Ok(request) => service.submit(event, request).await,
            Err(error) => Err(error),
        };
        let message = match result {
            Ok(message) => message,
            Err(error) => crate::utils::error_reply::public_error_message_with_prefix(
                &error,
                event.command_prefix(),
            )
            .unwrap_or_else(|| {
                tracing::warn!("主动排行上传准备未完成");
                "上传准备未完成，本次没有确认提交；请核对本人绑定、完整缓存和来源设置后重试。"
                    .into()
            }),
        };
        // Notification failure never repeats the POST or claims it was rolled back.
        service.notify(bot.clone(), target, message).await
    }
}

pub fn commands(service: PersonalUploadServiceHandle) -> Vec<Command> {
    vec![
        Command::new(
            r"^上传(?P<kind>角色排行|面板排行|抽卡统计)(?:\s+(?P<params>[\s\S]*))?$",
            Arc::new(UploadHandler { service }),
        )
        .match_type(TriggerType::Regex)
        .priority(11)
        .block(true)
        .description("手动上传本人角色评分或抽卡统计到全服排行")
        .usage("ww上传角色排行 [全部|角色名] / ww上传抽卡统计")
        .hide_from_help(),
    ]
}
