//! Event handlers keep native ownership and private-file/link boundaries outside the parser.
use std::{
    fmt,
    sync::{Arc, Mutex},
};

use anyhow::{Result, anyhow};
use nuono_plugin::{
    CommandHandler, PluginHttpClient, Trigger,
    media::{FileDelivery, InboundFile, MAX_FILE_BYTES},
    prelude::*,
};
use tokio::sync::oneshot;

use super::{
    GachaService,
    analysis::analyze_pulls,
    cloud::CloudGachaService,
    model::{MAX_DOCUMENT_BYTES, selector_uid, validate_selector},
    owner_from_event,
};
use crate::{
    database::{GachaImportOutcome, GachaOwner, WwRepository},
    graphics::CardRenderer,
    group::{GroupAction, GroupServiceHandle},
    identity::NativeOwner,
    integrations::kuro::GachaLink,
    native_delivery::NativeNotificationTarget,
    user_avatar::AvatarStore,
};

pub struct GachaCommandContext {
    pub service: Arc<GachaService>,
    pub cloud: Arc<CloudGachaService>,
    pub repository: WwRepository,
    pub renderer: Arc<CardRenderer>,
    pub avatars: Arc<AvatarStore>,
    pub http: PluginHttpClient,
    pub group: GroupServiceHandle,
}

pub type GachaCommandHandle = Arc<Mutex<Option<Arc<GachaCommandContext>>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Query,
    CloudLogin,
    Import,
    ImportMcgf,
    Update,
    File,
    Export,
}

impl Action {
    fn private(self) -> bool {
        matches!(self, Self::File | Self::Export)
    }
}

#[derive(Debug)]
struct UserMessage(String);
impl fmt::Display for UserMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for UserMessage {}
fn invalid(message: &'static str) -> anyhow::Error {
    UserMessage(message.to_owned()).into()
}
fn user_message(message: impl Into<String>) -> anyhow::Error {
    UserMessage(message.into()).into()
}

struct Handler {
    handle: GachaCommandHandle,
    action: Action,
}

#[async_trait]
impl CommandHandler for Handler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        // Run before identity resolution, parsing, attachment reads, or database access.
        if self.action.private() && !event.is_private() {
            bot.send("抽卡链接、文件导入及导出请在私聊中操作；群内可查看自己的抽卡记录。不要在群里发送记录链接。").await?;
            return Ok(());
        }
        let context = self
            .handle
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let Some(context) = context else {
            bot.send("鸣潮抽卡服务尚未初始化或已停用").await?;
            return Ok(());
        };
        let scope = context.service.tasks();
        let check_scope = scope.clone();
        let raw = event.raw().clone();
        let domain = event.domain_event().cloned();
        let command_prefix = event.command_prefix().to_owned();
        let command_text = event.command_text().to_owned();
        let bot = bot.clone();
        let action = self.action;
        let (mut send, receive) = oneshot::channel();
        if !scope.try_spawn("gacha-command", async move {
            let event = Event::with_domain(&raw, domain.as_ref())
                .with_command_context(&command_prefix, &command_text);
            let work = async {
                if let Err(error) = execute(action, &context, &bot, &event, &data).await {
                    if check_scope.is_closed() { return Ok(()); }
                    // Never reflect unknown transport, file, database, or source JSON errors.
                    // They may contain a supplied URL or a platform credential.
                    if error.downcast_ref::<UserMessage>().is_none()
                        && !matches!(action, Action::Import | Action::Update)
                    {
                        tracing::warn!(action = ?action, error = %error, "抽卡指令执行失败");
                    }
                    let message = error.downcast_ref::<UserMessage>().map_or(
                        "抽卡操作未完成，请核对文件格式、目标 UID 或有效链接后重试。已保存的数据可用 ww抽卡记录 查询。",
                        |message| message.0.as_str(),
                    );
                    let target = NativeNotificationTarget::from_event(&event)?;
                    bot.send_native_routed_notify(&target.route, &target.target, message).await?;
                }
                Ok::<(), anyhow::Error>(())
            };
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = work => result,
            };
            let _ = send.send(result);
        }) { return Ok(()); }
        // Scope shutdown cancels the whole workflow, including native file/HTTP operations.
        match receive.await {
            Ok(result) => result,
            Err(_) => Ok(()),
        }
    }
}

pub fn commands(handle: GachaCommandHandle) -> Vec<Command> {
    [
        ("抽卡记录", "抽卡记录分析", Action::Query, "ww抽卡记录"),
        (
            "抽卡登录",
            "云鸣潮抽卡登录",
            Action::CloudLogin,
            "ww抽卡登录",
        ),
        (
            "导入抽卡链接",
            "导入抽卡链接",
            Action::Import,
            "ww导入抽卡链接 <链接>",
        ),
        (
            "导入鸣潮工坊",
            "导入鸣潮工坊",
            Action::ImportMcgf,
            "ww导入鸣潮工坊",
        ),
        ("刷新抽卡", "刷新抽卡记录", Action::Update, "ww刷新抽卡"),
        (
            "导出抽卡记录",
            "导出抽卡记录",
            Action::Export,
            "ww导出抽卡记录",
        ),
    ]
    .into_iter()
    .map(|(name, title, action, usage)| {
        let desc = match action {
            Action::CloudLogin => "生成一次性网页链接登录云·鸣潮，保存凭据后可直接更新抽卡记录",
            Action::ImportMcgf => "从微信小程序鸣潮工坊导入已登录本人的历史五星抽卡记录并安全合并",
            Action::Update => "使用已保存的云·鸣潮凭据一键同步最新抽卡记录（私聊也可附链接）",
            _ => "仅操作当前原生发送者的鸣潮抽卡记录",
        };
        let mut command = Command::new(
            name,
            Arc::new(Handler {
                handle: handle.clone(),
                action,
            }),
        )
        .display_name(title)
        .description(desc)
        .usage(usage)
        .permission(PermissionLevel::Everyone)
        .match_type(if action == Action::Import {
            TriggerType::Prefix
        } else {
            TriggerType::Command
        })
        .priority(10)
        .block(true);
        if action == Action::Import {
            command = command.alias("导入抽卡记录").hide_from_help();
        } else if action == Action::ImportMcgf {
            command = command.alias("导入工坊");
        } else if action == Action::CloudLogin {
            command = command.alias("云鸣潮登录").alias("云游戏抽卡登录");
        } else if action == Action::Update {
            command = command.aliases(["刷新抽卡记录", "更新抽卡", "更新抽卡记录"]);
        }
        command
    })
    .collect()
}

pub fn file_triggers(handle: GachaCommandHandle) -> Vec<Trigger> {
    vec![
        Trigger::new(
            TriggerType::File,
            "json",
            "",
            true,
            false,
            Arc::new(Handler {
                handle,
                action: Action::File,
            }),
        )
        .priority(30),
    ]
}

async fn execute(
    action: Action,
    context: &Arc<GachaCommandContext>,
    bot: &Bot,
    event: &Event<'_>,
    data: &MatchData,
) -> Result<()> {
    let owner =
        owner_from_event(event).map_err(|_| invalid("暂时无法识别你的账号，请稍后再试。"))?;
    if !event.is_private()
        && let Ok(native) = NativeOwner::from_event(event)
        && let Ok(resolved) = context.repository.resolve_owner(&native).await
        && let Ok(target) = NativeNotificationTarget::from_event(event)
    {
        let _ = context
            .repository
            .auto_enroll_owner_bindings_in_group(&resolved, &target)
            .await;
    }
    if action == Action::File || (action == Action::Import && has_file(event)) {
        return import_file(context, bot, event, data, owner, action).await;
    }
    match action {
        Action::CloudLogin => {
            let native = NativeOwner::from_event(event)
                .map_err(|_| invalid("暂时无法识别你的账号，请稍后再试。"))?;
            let target = NativeNotificationTarget::from_event(event)?;
            let display_name = event
                .sender_card()
                .or_else(|| {
                    let nick = event.sender_nick().trim();
                    (!nick.is_empty()).then_some(nick)
                })
                .map(str::to_owned);
            let link = context
                .cloud
                .create_login_url(&native, Some(target.clone()), display_name)
                .await
                .map_err(|_| invalid("云鸣潮抽卡登录链接暂时无法生成，请稍后重试。"))?;
            let mut message: Vec<nuono_plugin::domain::MessageSegment> = Vec::new();
            if !event.is_private() {
                message.push(nuono_plugin::domain::MessageSegment::At {
                    user_id: native.identity().value().to_string(),
                });
                message.push(nuono_plugin::domain::MessageSegment::text(" "));
            }
            let validity = crate::web::format_ticket_validity_hint(link.expires_at_ms, link.reused);
            message.push(nuono_plugin::domain::MessageSegment::text(format!(
                "请复制地址到浏览器打开登录云·鸣潮（同步抽卡记录）：\n{}\n{validity}\n登录完成后会自动推送抽卡记录图，后续直接发送 ww刷新抽卡 即可一键更新。",
                link.url
            )));
            bot.send_native_routed_notify(&target.route, &target.target, message)
                .await?;
            // 顺手预热发送者平台头像缓存，让抽卡登录完成后自动推送的记录图直接带上真实头像。
            let _ = context.avatars.for_event(bot, event, false).await;
        }
        Action::Import => {
            let args = data.args.trim();
            if args.is_empty() {
                return Err(invalid(
                    "请附上有效的抽卡记录链接（如 ww导入抽卡链接 <链接>），或直接使用 ww抽卡登录 一键同步。",
                ));
            }
            let (specified, input) = split_link_args(args)?;
            let link = GachaLink::parse(input)
                .map_err(|_| invalid("抽卡链接或参数格式无效，请重新复制游戏记录链接。"))?;
            if specified
                .as_deref()
                .zip(link.player_id())
                .is_some_and(|(a, b)| selector_uid(a) != b)
            {
                return Err(invalid("指定 UID 与链接中的 UID 不一致，本次未查询。"));
            }
            let selected = specified.or_else(|| link.player_id().map(str::to_owned));
            let uid = selected_uid(context, event, selected).await?;
            drop(link);
            let outcome = context
                .service
                .import_link(owner, uid.clone(), input.to_owned())
                .await?;
            let mut reply = import_reply(&uid, outcome);
            if !event.is_private() {
                reply.push_str("\n提示：为防抽卡链接泄露，建议撤回刚才发送的链接消息。");
            }
            bot.send(reply).await?;
            maybe_join_group(context, event, &uid).await;
        }
        Action::Update => {
            let args = data.args.trim();
            // 无参数或仅传 UID 选择器时，直接走已保存的云·鸣潮凭证自动刷新（群聊/私聊皆可用）。
            if args.is_empty() || validate_selector(args).is_ok() {
                let native = NativeOwner::from_event(event)
                    .map_err(|_| invalid("暂时无法识别你的账号，请稍后再试。"))?;
                let requested = (!args.is_empty()).then_some(args);
                let refreshed = context
                    .cloud
                    .refresh_for_owner(&native, requested)
                    .await
                    .map_err(|err| user_message(err.to_string()))?;
                bot.send(import_reply(&refreshed.uid, refreshed.outcome))
                    .await?;
                maybe_join_group(context, event, &refreshed.uid).await;
                return Ok(());
            }
            // 带抽卡链接更新必须走私聊，避免群聊泄露个人记录链接。
            if !event.is_private() {
                return Err(invalid(
                    "通过抽卡链接更新请在私聊中操作，切勿在群里发送链接；若已使用 ww抽卡登录，在群内直接发送 ww刷新抽卡 即可一键同步。",
                ));
            }
            let (specified, input) = split_link_args(args)?;
            let link = GachaLink::parse(input)
                .map_err(|_| invalid("抽卡链接或参数格式无效，请重新复制游戏记录链接。"))?;
            if specified
                .as_deref()
                .zip(link.player_id())
                .is_some_and(|(a, b)| selector_uid(a) != b)
            {
                return Err(invalid("指定 UID 与链接中的 UID 不一致，本次未查询。"));
            }
            let selected = specified.or_else(|| link.player_id().map(str::to_owned));
            let uid = selected_uid(context, event, selected).await?;
            drop(link);
            let outcome = context
                .service
                .import_link(owner, uid.clone(), input.to_owned())
                .await?;
            bot.send(import_reply(&uid, outcome)).await?;
        }
        Action::ImportMcgf => {
            // 必须先完成库街区登录并核验本人 UID，防止导入他人数据。
            let uid = verified_logged_in_uid(context, event, optional_uid(&data.args)?).await?;
            let shown_uid = display_uid(&uid);
            let result = context.service.import_mcgf(owner, uid.clone()).await?;
            let reply = if result.empty_remote {
                format!(
                    "UID {shown_uid} 在微信小程序「鸣潮工坊」中暂无抽卡数据，请先在小程序同步抽卡分析后再试。"
                )
            } else if result.added_pulls == 0 {
                let mut msg = format!(
                    "UID {shown_uid} 已获取鸣潮工坊五星记录 {} 条，本地记录已覆盖或无需补充。",
                    result.source_five_stars
                );
                if !result.skipped_pools.is_empty() {
                    msg.push_str("\n以下卡池已安全跳过（保留本地原记录）：\n");
                    msg.push_str(&result.skipped_pools.join("\n"));
                }
                msg
            } else {
                let mut msg = match result.outcome {
                    Some(outcome) => import_reply(&uid, outcome),
                    None => format!(
                        "UID {shown_uid} 已从鸣潮工坊补充 {} 条历史抽卡记录。",
                        result.added_pulls
                    ),
                };
                if result.rebuilt_without_local {
                    msg.push_str(
                        "\n提示：鸣潮工坊仅含五星历史数据，当前垫抽数需后续通过 ww抽卡登录 或私聊抽卡链接补齐。",
                    );
                }
                if !result.skipped_pools.is_empty() {
                    msg.push_str("\n以下卡池已安全跳过（保留本地原记录）：\n");
                    msg.push_str(&result.skipped_pools.join("\n"));
                }
                msg
            };
            bot.send(reply).await?;
        }
        Action::Query => {
            let uid = selected_uid(context, event, optional_uid(&data.args)?).await?;
            let raw_uid = selector_uid(&uid);
            let snapshot = context.service.snapshot(owner, uid.clone()).await?;
            let pulls = snapshot
                .records
                .iter()
                .map(|record| record.export_pull())
                .collect::<Vec<_>>();
            let analysis = context
                .service
                .tasks()
                .render("gacha-analysis", move || analyze_pulls(&pulls))
                .await?;
            let avatar = context.avatars.for_event(bot, event, false).await.ok();
            let nickname = event
                .sender()
                .and_then(|s| s.get("card").and_then(serde_json::Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    let nick = event.sender_nick().trim();
                    (!nick.is_empty()).then_some(nick)
                })
                .map(str::to_owned);
            let pages = context
                .renderer
                .gacha_cards(raw_uid, nickname, &analysis, avatar)
                .await?;
            for png in pages {
                if context.service.tasks().is_closed() {
                    return Err(anyhow!("stopped"));
                }
                bot.send_image(png).await?;
            }
            maybe_join_group(context, event, raw_uid).await;
        }
        Action::Export => {
            let target = NativeNotificationTarget::from_event(event)?;
            if !target.is_private() {
                return Err(invalid("抽卡导出请在私聊中操作。"));
            }
            let uid = selected_uid(context, event, optional_uid(&data.args)?).await?;
            let raw_uid = selector_uid(&uid);
            let shown_uid = display_uid(&uid);
            let bytes = context.service.export(owner, uid.clone()).await?;
            if bytes.len() > MAX_FILE_BYTES {
                return Err(invalid(
                    "抽卡记录 JSON 文件过大，超出当前平台单文件发送上限。",
                ));
            }
            match bot
                .send_native_file_routed(
                    &target.route,
                    &target.target,
                    bytes,
                    &format!("ww-gacha-{raw_uid}.json"),
                    Some("application/json"),
                )
                .await?
            {
                FileDelivery::Sent { .. } => {
                    if bot
                        .send_native_routed_notify(
                            &target.route,
                            &target.target,
                            format!("UID {shown_uid} 的完整抽卡 JSON 文件已发送。"),
                        )
                        .await
                        .is_err()
                    {
                        tracing::warn!(uid = raw_uid, "抽卡文件已送达，但确认消息发送失败");
                    }
                }
                _ => {
                    return Err(invalid("当前平台暂不支持直接发送 JSON 文件，请稍后再试。"));
                }
            }
        }
        Action::File => unreachable!(),
    }
    Ok(())
}

fn has_file(event: &Event<'_>) -> bool {
    event
        .message()
        .and_then(serde_json::Value::as_array)
        .is_some_and(|segments| segments.iter().any(|segment| segment["type"] == "file"))
}

fn optional_uid(args: &str) -> Result<Option<String>> {
    let args = args.trim();
    if args.is_empty() {
        return Ok(None);
    }
    validate_selector(args).map_err(|_| {
        invalid("请使用数字 UID 或 UID@区服；未指定区服的导入记录可用 UID@unassigned 查询。")
    })?;
    Ok(Some(args.to_owned()))
}

fn split_link_args(args: &str) -> Result<(Option<String>, &str)> {
    if let Some(index) = args.find(char::is_whitespace) {
        let (first, rest) = args.split_at(index);
        if validate_selector(first).is_ok() && !rest.trim().is_empty() {
            return Ok((optional_uid(first)?, rest.trim()));
        }
    }
    Ok((None, args))
}

async fn selected_uid(
    context: &GachaCommandContext,
    event: &Event<'_>,
    selected: Option<String>,
) -> Result<String> {
    if let Some(uid) = selected {
        validate_selector(&uid)?;
        return Ok(uid);
    }
    let owner = context
        .repository
        .resolve_owner(&NativeOwner::from_event(event)?)
        .await?;
    context
        .repository
        .default_binding(&owner)
        .await?
        .map(|binding| {
            binding
                .server_id
                .map_or(binding.game_uid.clone(), |server| {
                    format!("{}@{server}", binding.game_uid)
                })
        })
        .ok_or_else(|| invalid("还没绑定账号，请先发送 ww登录，或直接附带 UID 再试。"))
}

/// 核验发送者已完成库街区登录并持有已验证（`verified == true`）的本人绑定 UID。
async fn verified_logged_in_uid(
    context: &GachaCommandContext,
    event: &Event<'_>,
    selected: Option<String>,
) -> Result<String> {
    let owner = context
        .repository
        .resolve_owner(&NativeOwner::from_event(event)?)
        .await?;
    let bound = match selected {
        Some(sel) => {
            validate_selector(&sel)?;
            let (uid, server) = sel
                .split_once('@')
                .map_or((sel.as_str(), None), |(u, s)| (u, Some(s)));
            context
                .repository
                .bound_account_on_server(&owner, uid, server)
                .await?
        }
        None => context.repository.default_bound_account(&owner).await?,
    };
    let Some(bound) = bound.filter(|b| b.verified) else {
        return Err(invalid(
            "导入鸣潮工坊抽卡记录前，请先发送 ww登录 完成库街区账号登录（用于核验并获取本人 UID）。",
        ));
    };
    Ok(bound
        .binding
        .server_id
        .map_or(bound.binding.game_uid.clone(), |server| {
            format!("{}@{server}", bound.binding.game_uid)
        }))
}

fn file_expected_uid(
    event: &Event<'_>,
    data: &MatchData,
    action: Action,
) -> Result<Option<String>> {
    let text = event
        .message()
        .and_then(serde_json::Value::as_array)
        .map(|segments| {
            segments
                .iter()
                .filter(|segment| segment["type"] == "text")
                .filter_map(|segment| segment["data"]["text"].as_str())
                .collect::<String>()
        })
        .unwrap_or_else(|| event.text().to_owned());
    let text = text.trim();
    let prefix = event.command_prefix();
    let body = text
        .get(..prefix.len())
        .filter(|start| start.eq_ignore_ascii_case(prefix))
        .and_then(|_| text.get(prefix.len()..))
        .ok_or_else(|| invalid("指令格式有误，请重新发送。"))?
        .trim();
    let remainder = ["导入抽卡链接", "导入抽卡记录"]
        .into_iter()
        .find_map(|name| body.strip_prefix(name));
    match remainder {
        Some(args) => optional_uid(args.trim()),
        None if action == Action::File => Ok(None),
        None => optional_uid(&data.args),
    }
}

async fn import_file(
    context: &GachaCommandContext,
    bot: &Bot,
    event: &Event<'_>,
    data: &MatchData,
    owner: GachaOwner,
    action: Action,
) -> Result<()> {
    let segments = event
        .message()
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| invalid("请在同一条消息中附上一个 JSON 文件。"))?;
    let files: Vec<_> = segments
        .iter()
        .filter(|segment| segment["type"] == "file")
        .collect();
    if files.len() != 1 {
        return Err(invalid("每次只能导入一个 JSON 文件，请分开发送。"));
    }
    let file = &files[0]["data"];
    let source = ["url", "file", "file_id", "file_key"]
        .into_iter()
        .filter_map(|key| file[key].as_str())
        .find(|value| !value.trim().is_empty())
        .ok_or_else(|| invalid("文件消息缺少可读取的来源，请重新发送附件。"))?;
    if let Some(name) = file["name"].as_str().or_else(|| file["file_name"].as_str())
        && !name.to_ascii_lowercase().ends_with(".json")
    {
        return Err(invalid("抽卡记录导入仅接受 JSON 文件。"));
    }
    let expected = file_expected_uid(event, data, action)?;
    let message_id = event.message_id_str();
    let bytes = match bot
        .read_inbound_file(
            &owner.route,
            source,
            message_id.as_deref(),
            &context.http,
            MAX_DOCUMENT_BYTES,
        )
        .await?
    {
        InboundFile::Available { bytes, .. } => bytes,
        InboundFile::Unsupported | _ => {
            return Err(invalid(
                "当前平台尚不能读取此文件，请改用支持文件传输的客户端在私聊发送 JSON 文件。",
            ));
        }
    };
    let imported = context
        .service
        .import_owned_bytes(owner, expected, bytes)
        .await?;
    bot.send(import_reply(&imported.game_uid, imported.outcome))
        .await?;
    Ok(())
}

/// 将内部选择器 `UID@server` 转为面向用户的友好 UID 展示文本，避免暴露 32 位区服哈希。
fn display_uid(selector: &str) -> String {
    crate::integrations::kuro::format_uid_display(selector, None)
}

fn import_reply(uid: &str, outcome: GachaImportOutcome) -> String {
    let shown_uid = display_uid(uid);
    match outcome {
        GachaImportOutcome::Applied {
            added,
            matched,
            protected,
            ..
        } => format!(
            "UID {shown_uid} 抽卡记录已保存：新增 {added} 条，匹配 {matched} 条，保留 {protected} 条已修改或已删除记录。"
        ),
        GachaImportOutcome::AlreadyApplied { .. } => {
            format!("UID {shown_uid} 的这份记录已导入，本次未增加重复记录。")
        }
        GachaImportOutcome::Conflict { .. } => "抽卡记录同时发生变更，本次未提交，请重试。".into(),
    }
}

async fn maybe_join_group(context: &GachaCommandContext, event: &Event<'_>, uid: &str) {
    if event.is_private() {
        return;
    }
    let raw_uid = selector_uid(uid);
    let Ok(native) = NativeOwner::from_event(event) else {
        return;
    };
    let Ok(owner) = context.repository.resolve_owner(&native).await else {
        return;
    };
    if !context
        .repository
        .bound_account(&owner, raw_uid)
        .await
        .ok()
        .flatten()
        .is_some_and(|bound| bound.verified)
    {
        return;
    }
    let group = context
        .group
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    if let Some(group) = group {
        let _ = group.execute(event, GroupAction::Join, raw_uid).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn file_uid_uses_host_prefix_and_plain_text_segments() {
        for (prefix, typed_prefix) in [("ww", "WW"), ("自定义", "自定义"), ("鸣潮", "鸣潮")]
        {
            let raw = json!({
                "raw_message":format!("{typed_prefix}导入抽卡记录 100000002[文件:gacha.json]"),
                "message":[
                    {"type":"text","data":{"text":format!("{typed_prefix}导入抽卡记录 100000002")}},
                    {"type":"file","data":{"name":"gacha.json","file":"synthetic-fixture"}}
                ]
            });
            let event = Event::new(&raw)
                .with_command_context(prefix, "导入抽卡记录 100000002[文件:gacha.json]");
            for action in [Action::File, Action::Import] {
                assert_eq!(
                    file_expected_uid(&event, &MatchData::default(), action)
                        .unwrap()
                        .as_deref(),
                    Some("100000002")
                );
            }
        }
    }

    #[test]
    fn file_uid_supports_unprefixed_handler_fixtures_and_rejects_mismatched_context() {
        let raw = json!({"raw_message":"导入抽卡记录 100000002"});
        assert_eq!(
            file_expected_uid(&Event::new(&raw), &MatchData::default(), Action::Import)
                .unwrap()
                .as_deref(),
            Some("100000002")
        );
        let raw = json!({"raw_message":"ww导入抽卡记录 100000002"});
        let event = Event::new(&raw).with_command_context("其他", "导入抽卡记录 100000002");
        assert!(file_expected_uid(&event, &MatchData::default(), Action::File).is_err());
    }
}
