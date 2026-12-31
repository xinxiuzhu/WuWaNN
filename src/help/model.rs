//! 面向用户帮助图的指令元数据快照（不包含处理器与底层匹配闭包）。
use nuono_plugin::prelude::{Command, CommandChatScope, PermissionLevel, TriggerType};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelpSection {
    User,
    GroupAdmin,
    SuperUser,
    All,
}

impl HelpSection {
    pub fn title(self) -> &'static str {
        match self {
            Self::User => "普通用户帮助",
            Self::GroupAdmin => "群管理员帮助",
            Self::SuperUser => "主人帮助",
            Self::All => "全部命令帮助",
        }
    }

    pub fn accepts(self, permission: PermissionLevel) -> bool {
        match self {
            Self::User => permission == PermissionLevel::Everyone,
            Self::GroupAdmin => matches!(
                permission,
                PermissionLevel::GroupAdmin | PermissionLevel::GroupOwner
            ),
            Self::SuperUser => matches!(
                permission,
                PermissionLevel::BotAdmin | PermissionLevel::BotOwner
            ),
            Self::All => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelpEntry {
    /// 仅字面量触发指令具备可展示的命令名；正则触发依靠 `usage` 与 `description`。
    pub name: Option<String>,
    pub display_name: Option<String>,
    pub group: Option<String>,
    pub help_tag: Option<String>,
    pub aliases: Vec<String>,
    pub description: String,
    pub usage: String,
    pub permission: PermissionLevel,
    pub strip_prefix: bool,
    pub to_me: bool,
    pub private_only: bool,
    pub group_only: bool,
}

fn literal_regex_alias(value: &str) -> bool {
    !value.is_empty()
        && !value.chars().any(|ch| {
            matches!(
                ch,
                '.' | '^' | '$' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '\\'
            )
        })
}

impl HelpEntry {
    pub fn from_commands(commands: &[Command]) -> Vec<Self> {
        commands
            .iter()
            .filter(|command| command.enabled && !command.hidden_in_help)
            .map(|command| {
                let literal = matches!(
                    command.trigger_type,
                    TriggerType::Command
                        | TriggerType::EventCommand
                        | TriggerType::Prefix
                        | TriggerType::Suffix
                        | TriggerType::Keyword
                        | TriggerType::FullMatch
                );
                Self {
                    name: literal
                        .then(|| command.name.clone())
                        .filter(|name| !name.trim().is_empty()),
                    display_name: command
                        .display_name
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned),
                    group: command
                        .group
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned),
                    help_tag: command
                        .help_tag
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned),
                    aliases: command
                        .aliases
                        .iter()
                        .filter(|alias| {
                            !alias.trim().is_empty()
                                && (literal
                                    || (command.trigger_type == TriggerType::Regex
                                        && literal_regex_alias(alias)))
                        })
                        .cloned()
                        .collect(),
                    description: command.description.clone(),
                    usage: command.usage.clone(),
                    permission: command.permission,
                    strip_prefix: command.strip_prefix,
                    to_me: command.to_me,
                    private_only: command.chat_scope == CommandChatScope::PrivateOnly,
                    group_only: command.chat_scope == CommandChatScope::GroupOnly,
                }
            })
            .collect()
    }
}
