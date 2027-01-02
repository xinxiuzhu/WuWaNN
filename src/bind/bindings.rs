use std::sync::{Arc, Mutex};

use anyhow::Result;
use async_trait::async_trait;
use nuono_plugin::{Bot, CommandHandler, Event, MatchData};

use super::LoginService;
use super::binding_card::BindingListCardData;
use crate::database::Binding;
use crate::graphics::{CardRendererHandle, PanelPlayerProfile};
use crate::identity::ResolvedOwner;
use crate::integrations::kuro::format_uid_display;
use crate::user_avatar::{AvatarState, AvatarStoreHandle};
use crate::utils::error_reply::{DEFAULT_PREFIX, ErrorCode, error_reply, reply_text_with_prefix};

pub struct BindingCommandHandler {
    service: Arc<Mutex<Option<Arc<LoginService>>>>,
    renderer: CardRendererHandle,
    avatars: AvatarStoreHandle,
}

impl BindingCommandHandler {
    pub fn new(
        service: Arc<Mutex<Option<Arc<LoginService>>>>,
        renderer: CardRendererHandle,
        avatars: AvatarStoreHandle,
    ) -> Self {
        Self {
            service,
            renderer,
            avatars,
        }
    }
}

async fn resolve_player(
    avatars: &AvatarStoreHandle,
    bot: &Bot,
    event: &Event<'_>,
) -> PanelPlayerProfile {
    let nickname = event
        .sender_card()
        .or_else(|| {
            let nick = event.sender_nick().trim();
            (!nick.is_empty()).then_some(nick)
        })
        .map(str::to_owned);
    let store = avatars.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let avatar = match store {
        Some(store) => match store.for_event(bot, event, false).await {
            Ok(frame) => Some(frame),
            Err(_) => Some(store.fallback(AvatarState::Failed)),
        },
        None => None,
    };
    PanelPlayerProfile {
        nickname,
        avatar,
        ..Default::default()
    }
}

fn format_selector_display(selector: &str) -> String {
    match selector.split_once('@') {
        Some((uid, server)) => format_uid_display(uid, Some(server)),
        None => format_uid_display(selector, None),
    }
}

/// 将 `ww切换1` / `ww切换 2` 中的短序号解析为 1 起算下标（4 位以内纯数字，绝不与 9 位 UID 冲突）。
fn parse_binding_index(value: &str) -> Option<usize> {
    if value.is_empty() || value.len() > 4 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse::<usize>().ok().filter(|idx| *idx >= 1)
}

fn binding_selector(binding: &Binding) -> String {
    match binding
        .server_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(server) => format!("{}@{server}", binding.game_uid),
        None => binding.game_uid.clone(),
    }
}

/// 按稳定键 `(server_id, game_uid)` 选取当前默认账号之后的下一个账号，避免按 `is_default / updated_at` 排序导致 3 个以上账号来回互切。
fn next_binding(bindings: &[Binding]) -> Option<&Binding> {
    if bindings.len() < 2 {
        return None;
    }
    let mut ordered: Vec<&Binding> = bindings.iter().collect();
    ordered.sort_by(|a, b| {
        a.server_id
            .as_deref()
            .unwrap_or("")
            .cmp(b.server_id.as_deref().unwrap_or(""))
            .then_with(|| a.game_uid.cmp(&b.game_uid))
    });
    let current_pos = ordered.iter().position(|b| b.is_default).unwrap_or(0);
    Some(ordered[(current_pos + 1) % ordered.len()])
}

impl BindingCommandHandler {
    /// 渲染并发送最新的 `ww查看` 账号列表图；渲染器不可用时才回退文字列表。
    async fn send_binding_list_card(
        &self,
        service: &LoginService,
        owner: &ResolvedOwner,
        bot: &Bot,
        event: &Event<'_>,
        prefix: &str,
        fallback_text: Option<&str>,
    ) -> Result<()> {
        let bindings = service.bindings_for_event(event).await?;
        service.ensure_owner_current(owner).await?;
        if bindings.is_empty() {
            bot.send(error_reply(ErrorCode::BindingRequired, prefix))
                .await?;
            return Ok(());
        }
        let renderer = self
            .renderer
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        if let Some(renderer) = renderer {
            let (items, player) = tokio::join!(
                service.binding_card_items(owner, &bindings),
                resolve_player(&self.avatars, bot, event),
            );
            let card_data = BindingListCardData {
                command_prefix: prefix.to_owned(),
                player_nickname: player.nickname.clone(),
                items,
            };
            match renderer.binding_list_card(card_data, player).await {
                Ok(bytes) => {
                    bot.send_image(bytes).await?;
                    return Ok(());
                }
                Err(error) => {
                    tracing::warn!(%error, "渲染 ww查看 账号列表卡片失败，回退文字展示");
                }
            }
        }
        if let Some(text) = fallback_text {
            bot.send(text).await?;
            return Ok(());
        }
        let text = bindings
            .into_iter()
            .enumerate()
            .map(|(idx, binding)| {
                let uid = format_uid_display(&binding.game_uid, binding.server_id.as_deref());
                if binding.is_default {
                    format!("{}. {uid}（默认）", idx + 1)
                } else {
                    format!("{}. {uid}", idx + 1)
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        bot.send(text).await?;
        Ok(())
    }
}

#[async_trait]
impl CommandHandler for BindingCommandHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let Some(service) = self
            .service
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
        else {
            bot.send("鸣潮登录服务尚未初始化").await?;
            return Ok(());
        };
        let owner = service.owner_for_event(event).await?;
        let prefix = if event.command_prefix().trim().is_empty() {
            DEFAULT_PREFIX
        } else {
            event.command_prefix()
        };
        let raw_args = data.named("target").unwrap_or(&data.args);
        let normalized_args = normalize_uid_argument(raw_args);
        let args = normalized_args.as_str();
        let command = data.full_match.trim();
        if command.contains("查看") {
            return self
                .send_binding_list_card(&service, &owner, bot, event, prefix, None)
                .await;
        }

        if command.contains("切换") {
            if args.is_empty() {
                let bindings = service.bindings_for_event(event).await?;
                if bindings.is_empty() {
                    service.ensure_owner_current(&owner).await?;
                    bot.send(error_reply(ErrorCode::BindingRequired, prefix))
                        .await?;
                    return Ok(());
                }
                let Some(next) = next_binding(&bindings) else {
                    service.ensure_owner_current(&owner).await?;
                    bot.send(format!(
                        "当前仅绑定了 1 个鸣潮账号，可发送 {prefix}登录 绑定新号。"
                    ))
                    .await?;
                    return Ok(());
                };
                let selector = binding_selector(next);
                let display = format_uid_display(&next.game_uid, next.server_id.as_deref());
                match service.switch_binding_for_event(event, &selector).await {
                    Ok(()) => {
                        let fallback = format!("已切换默认鸣潮账号：{display}");
                        return self
                            .send_binding_list_card(
                                &service,
                                &owner,
                                bot,
                                event,
                                prefix,
                                Some(&fallback),
                            )
                            .await;
                    }
                    Err(error) => {
                        service.ensure_owner_current(&owner).await?;
                        bot.send(reply_text_with_prefix(
                            &error,
                            prefix,
                            "切换账号失败，请先发送 ww查看 确认后再试。",
                        ))
                        .await?;
                        return Ok(());
                    }
                }
            }
            if let Some(index) = parse_binding_index(args) {
                let bindings = service.bindings_for_event(event).await?;
                if bindings.is_empty() {
                    service.ensure_owner_current(&owner).await?;
                    bot.send(error_reply(ErrorCode::BindingRequired, prefix))
                        .await?;
                    return Ok(());
                }
                let Some(target) = bindings.get(index - 1) else {
                    service.ensure_owner_current(&owner).await?;
                    bot.send(format!(
                        "序号超出范围，当前共 {} 个已绑定账号，请发送 {prefix}查看 核对序号。",
                        bindings.len()
                    ))
                    .await?;
                    return Ok(());
                };
                let selector = binding_selector(target);
                let display = format_uid_display(&target.game_uid, target.server_id.as_deref());
                match service.switch_binding_for_event(event, &selector).await {
                    Ok(()) => {
                        let fallback = format!("已切换默认鸣潮账号（序号 {index}）：{display}");
                        return self
                            .send_binding_list_card(
                                &service,
                                &owner,
                                bot,
                                event,
                                prefix,
                                Some(&fallback),
                            )
                            .await;
                    }
                    Err(error) => {
                        service.ensure_owner_current(&owner).await?;
                        bot.send(reply_text_with_prefix(
                            &error,
                            prefix,
                            "切换账号失败，请先发送 ww查看 确认后再试。",
                        ))
                        .await?;
                        return Ok(());
                    }
                }
            }
            if valid_uid(args) {
                match service.switch_binding_for_event(event, args).await {
                    Ok(()) => {
                        let fallback =
                            format!("已切换默认鸣潮 UID：{}", format_selector_display(args));
                        return self
                            .send_binding_list_card(
                                &service,
                                &owner,
                                bot,
                                event,
                                prefix,
                                Some(&fallback),
                            )
                            .await;
                    }
                    Err(error) => {
                        service.ensure_owner_current(&owner).await?;
                        bot.send(reply_text_with_prefix(
                            &error,
                            prefix,
                            "切换账号失败，请先发送 ww查看 确认后再试。",
                        ))
                        .await?;
                        return Ok(());
                    }
                }
            }
            service.ensure_owner_current(&owner).await?;
            bot.send(format!(
                "用法：{prefix}切换（切换下一个）、{prefix}切换1 或 {prefix}切换 <UID>"
            ))
            .await?;
            return Ok(());
        }

        let result = if command.contains("删除全部特征码") || command.contains("删除全部UID")
        {
            if !args.is_empty() {
                format!("用法：{prefix}删除全部特征码 / {prefix}删除全部UID")
            } else {
                match service.delete_all_bindings_for_event(event).await {
                    Ok(0) => "当前没有已绑定的鸣潮 UID。".to_string(),
                    Ok(count) => format!("已删除全部 {count} 个鸣潮 UID。"),
                    Err(error) => {
                        reply_text_with_prefix(&error, prefix, "删除失败，请查看绑定状态后重试。")
                    }
                }
            }
        } else if command.contains("删除") {
            if !valid_uid(args) {
                format!("用法：{prefix}删除 <鸣潮 UID>")
            } else {
                match service.delete_binding_for_event(event, args).await {
                    Ok(()) => format!("已删除鸣潮 UID：{}", format_selector_display(args)),
                    Err(error) => {
                        reply_text_with_prefix(&error, prefix, "删除失败，请查看绑定状态后重试。")
                    }
                }
            }
        } else if !valid_uid(args) {
            format!("用法：{prefix}绑定 <鸣潮 UID>")
        } else {
            match service.bind_role_for_event(event, args).await {
                Ok(()) => format!(
                    "鸣潮 UID {} 绑定成功，已设为默认角色",
                    format_selector_display(args)
                ),
                Err(error) => reply_text_with_prefix(
                    &error,
                    prefix,
                    "绑定失败，请核对 UID 和登录状态后重试。",
                ),
            }
        };
        service.ensure_owner_current(&owner).await?;
        bot.send(result).await?;
        Ok(())
    }
}

fn valid_uid(value: &str) -> bool {
    let (uid, server) = value
        .split_once('@')
        .map_or((value, None), |(uid, server)| (uid, Some(server)));
    uid.len() == 9
        && uid.bytes().all(|b| b.is_ascii_digit())
        && server.is_none_or(|server| {
            !server.is_empty()
                && server.len() <= 128
                && server
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
}

fn normalize_uid_argument(value: &str) -> String {
    let compact: String = value.chars().filter(|ch| !ch.is_whitespace()).collect();
    if let Some(uid) = compact.strip_prefix("特征码") {
        uid.to_owned()
    } else if compact
        .get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("uid"))
    {
        compact[3..].to_owned()
    } else {
        compact
    }
}

#[cfg(test)]
mod selector_tests {
    use super::{parse_binding_index, valid_uid};
    #[test]
    fn complete_server_selectors_are_accepted_and_ambiguous_spelling_is_rejected() {
        assert!(valid_uid("100000001@asia"));
        assert!(valid_uid("100000001"));
        assert!(!valid_uid("100000001@"));
        assert!(!valid_uid("100000001@asia@europe"));
        assert!(!valid_uid("100000001@asia 确认"));
    }

    #[test]
    fn binding_index_parser_accepts_short_indices_and_rejects_zero_or_uids() {
        assert_eq!(parse_binding_index("1"), Some(1));
        assert_eq!(parse_binding_index("2"), Some(2));
        assert_eq!(parse_binding_index("01"), Some(1));
        assert_eq!(parse_binding_index("12"), Some(12));
        assert_eq!(parse_binding_index("0"), None);
        assert_eq!(parse_binding_index(""), None);
        assert_eq!(parse_binding_index("115920443"), None);
        assert_eq!(parse_binding_index("1a"), None);
    }
}
