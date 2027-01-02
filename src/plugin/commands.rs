//! 鸣潮插件指令树组装与框架管理员权限校验包装。

use std::sync::{Arc, Mutex};

use anyhow::Result;
use nuono_plugin::{CommandHandler, prelude::*};

use crate::bind::{
    LoginCommandHandler, bindings::BindingCommandHandler, daily::DailyCommandHandler,
};
use crate::database::WwRepository;
use crate::stamina::command::{StaminaAction, StaminaCommandHandler};

use super::runtime::MountedHandles;

/// 跨平台框架管理员校验包装器：使用宿主已验证账号替代旧版纯平台数字权限判断。
struct FrameworkAdminCommand {
    repository: Arc<Mutex<Option<WwRepository>>>,
    handler: Arc<dyn CommandHandler>,
}

#[async_trait]
impl CommandHandler for FrameworkAdminCommand {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let repository = self
            .repository
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let Some(repository) = repository else {
            bot.send("管理功能暂未就绪，请稍后再试。").await?;
            return Ok(());
        };
        let native = crate::identity::NativeOwner::from_event(event)?;
        let owner = repository.resolve_owner(&native).await?;
        if repository.ensure_administrator(&owner).await.is_err() {
            bot.send("抱歉，该功能仅限管理员使用。").await?;
            return Ok(());
        }
        self.handler.handle(bot, event, data).await
    }
}

/// 组装账号绑定、登录、凭据迁移、头像与个人档案指令。
fn account_commands(handles: &MountedHandles) -> Vec<Command> {
    let mut commands = vec![
        Command::new(
            "登录",
            Arc::new(
                LoginCommandHandler::new(handles.login_service.handle())
                    .with_avatars(handles.avatars.handle()),
            ),
        )
        .display_name("鸣潮登录")
        .aliases(["登陆", "登入", "登龙", "login"])
        .description("打开安全网页登录并绑定鸣潮账号")
        .usage("ww登录")
        .priority(5)
        .block(true),
        Command::new(
            "绑定",
            Arc::new(BindingCommandHandler::new(
                handles.login_service.handle(),
                handles.renderer.handle(),
                handles.avatars.handle(),
            )),
        )
        .display_name("绑定 / 查看 UID")
        .aliases(["查看", "删除", "删除全部特征码", "删除全部UID"])
        .description("管理已绑定的鸣潮角色，查看账号总览卡片")
        .usage("ww绑定 <UID> / ww查看")
        .priority(5)
        .block(true),
        Command::new(
            r"^(?:绑定|删除)\s*(?P<target>(?:(?:特征码|[Uu][Ii][Dd])\s*)?\d{9}(?:@[A-Za-z0-9_-]{1,128})?)$",
            Arc::new(BindingCommandHandler::new(
                handles.login_service.handle(),
                handles.renderer.handle(),
                handles.avatars.handle(),
            )),
        )
        .match_type(TriggerType::Regex)
        .hide_from_help()
        .priority(5)
        .block(true),
        Command::new(
            "切换",
            Arc::new(BindingCommandHandler::new(
                handles.login_service.handle(),
                handles.renderer.handle(),
                handles.avatars.handle(),
            )),
        )
        .display_name("切换默认账号")
        .match_type(TriggerType::Prefix)
        .description("直接切换到下一个账号，或按序号/UID 切换（支持 ww切换 / ww切换1）")
        .usage("ww切换 [序号 / UID]")
        .priority(5)
        .block(true),
        Command::new(
            "获取token",
            Arc::new(crate::bind::ExportTokenCommandHandler::new(
                handles.login_service.handle(),
            )),
        )
        .aliases(["导出token", "gettoken"])
        .chat_scope(nuono_plugin::CommandChatScope::PrivateOnly)
        .description("仅限私聊导出本人跨机器人迁移凭据（支持国服与国际服）")
        .usage("ww获取token")
        .hide_from_help()
        .priority(10)
        .block(true),
        Command::new(
            "刷新头像",
            Arc::new(crate::user_avatar::RefreshAvatarCommand::new(
                handles.avatars.handle(),
            )),
        )
        .match_type(TriggerType::Prefix)
        .description("刷新本人平台头像，30 秒内重复调用复用结果")
        .usage("ww刷新头像")
        .hide_from_help()
        .priority(10)
        .block(true),
        Command::new(
            "允许被查",
            Arc::new(crate::public_visitor::PeerLookupCommand::new(
                handles.visitor.handle(),
                crate::public_visitor::PeerLookupAction::Allow,
            )),
        )
        .display_name("隐私被查开关")
        .aliases(["开启被查", "允许偷窥", "开启偷窥"])
        .description("允许或禁止群友通过 @你 查看战绩与展柜（体力与抽卡始终保密）")
        .usage("ww允许被查 / ww禁止被查 / ww被查状态")
        .priority(10)
        .block(true),
        Command::new(
            "禁止被查",
            Arc::new(crate::public_visitor::PeerLookupCommand::new(
                handles.visitor.handle(),
                crate::public_visitor::PeerLookupAction::Deny,
            )),
        )
        .aliases(["关闭被查", "禁止偷窥", "关闭偷窥"])
        .description("禁止其他群友通过 @你 查看战绩、展柜与面板")
        .hide_from_help()
        .priority(10)
        .block(true),
        Command::new(
            "重置被查",
            Arc::new(crate::public_visitor::PeerLookupCommand::new(
                handles.visitor.handle(),
                crate::public_visitor::PeerLookupAction::Reset,
            )),
        )
        .description("重置个人被查偏好为跟随机器人默认策略")
        .hide_from_help()
        .priority(10)
        .block(true),
        Command::new(
            "被查状态",
            Arc::new(crate::public_visitor::PeerLookupCommand::new(
                handles.visitor.handle(),
                crate::public_visitor::PeerLookupAction::Status,
            )),
        )
        .aliases(["隐私状态", "偷窥状态"])
        .description("查看当前是否允许被群友 @ 查询")
        .hide_from_help()
        .priority(10)
        .block(true),
    ];
    commands.extend(crate::baseinfo::overview::commands(
        handles.account_overview.handle(),
    ));
    commands
}

/// 统一组装体力提醒、实时便笺与日常自动化指令，收口为单一“体力与提醒”分组。
fn stamina_and_daily_commands(handles: &MountedHandles) -> Vec<Command> {
    let mut commands = vec![
        Command::new(
            "体力",
            Arc::new(
                DailyCommandHandler::new(handles.daily_service.handle(), handles.renderer.handle())
                    .with_avatars(handles.avatars.handle()),
            ),
        )
        .display_name("实时便笺 / 体力")
        .aliases(["每日", "mr", "实时便笺", "便笺", "便签"])
        .match_type(TriggerType::Prefix)
        .description("查看全部绑定 UID 的每日便笺，也可指定自己的 UID")
        .usage("ww体力 [UID]")
        .priority(5)
        .block(true),
        Command::new(
            "开启体力推送",
            Arc::new(StaminaCommandHandler::new(
                handles.stamina_settings.handle(),
                StaminaAction::Enable,
            )),
        )
        .display_name("体力提醒开关")
        .alias("开启体力")
        .description("开启或关闭当前鸣潮 UID 的体力提醒")
        .usage("ww开启体力 / ww关闭体力")
        .priority(10)
        .block(true),
        Command::new(
            "关闭体力推送",
            Arc::new(StaminaCommandHandler::new(
                handles.stamina_settings.handle(),
                StaminaAction::Disable,
            )),
        )
        .alias("关闭体力")
        .description("关闭当前鸣潮 UID 的体力提醒")
        .hide_from_help()
        .priority(10)
        .block(true),
        Command::new(
            "设置体力阈值",
            Arc::new(StaminaCommandHandler::new(
                handles.stamina_settings.handle(),
                StaminaAction::Threshold,
            )),
        )
        .alias("设置阈值")
        .match_type(TriggerType::Prefix)
        .description("设置体力提醒阈值")
        .hide_from_help()
        .priority(10)
        .block(true),
        Command::new(
            "设置催命间隔",
            Arc::new(StaminaCommandHandler::new(
                handles.stamina_settings.handle(),
                StaminaAction::Repeat,
            )),
        )
        .match_type(TriggerType::Prefix)
        .description("设置体力满额重复提醒间隔")
        .hide_from_help()
        .priority(10)
        .block(true),
        Command::new(
            "开启催命",
            Arc::new(StaminaCommandHandler::new(
                handles.stamina_settings.handle(),
                StaminaAction::RepeatOn,
            )),
        )
        .description("开启体力重复提醒")
        .hide_from_help()
        .priority(10)
        .block(true),
        Command::new(
            "关闭催命",
            Arc::new(StaminaCommandHandler::new(
                handles.stamina_settings.handle(),
                StaminaAction::RepeatOff,
            )),
        )
        .description("关闭体力重复提醒")
        .hide_from_help()
        .priority(10)
        .block(true),
        Command::new(
            "推送状态",
            Arc::new(StaminaCommandHandler::new(
                handles.stamina_settings.handle(),
                StaminaAction::Status,
            )),
        )
        .display_name("提醒阈值与状态")
        .alias("体力设置")
        .description("查看当前体力提醒设置或调整阈值")
        .usage("ww推送状态 / ww设置阈值")
        .priority(10)
        .block(true),
    ];
    for (name, action) in [
        ("设置时区", StaminaAction::Timezone),
        ("设置体力背景", StaminaAction::Background),
        ("重置体力背景", StaminaAction::BackgroundReset),
    ] {
        let mut cmd = Command::new(
            name,
            Arc::new(StaminaCommandHandler::new(
                handles.stamina_settings.handle(),
                action,
            )),
        )
        .match_type(TriggerType::Prefix)
        .description("设置当前鸣潮 UID 的时区或便笺背景")
        .priority(10)
        .block(true);
        if matches!(action, StaminaAction::Background) {
            cmd = cmd.display_name("便笺自定义背景").usage("ww设置体力背景");
        } else {
            cmd = cmd.hide_from_help();
        }
        commands.push(cmd);
    }
    commands
}

/// 根据已挂载的服务槽位构建全部插件指令，并同步生成帮助目录条目。
pub(super) fn build_commands(handles: &MountedHandles) -> Vec<Command> {
    fn group(label: &'static str, commands: Vec<Command>) -> impl Iterator<Item = Command> {
        commands.into_iter().map(move |mut command| {
            // 未显式命名时，正则指令使用中文简介首句作为管理后台显示名称，不改变原始匹配正则。
            if command.trigger_type == TriggerType::Regex && command.display_name.is_none() {
                let title = command
                    .description
                    .split(['；', ';', '。', '\n'])
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if !title.is_empty() {
                    command = command.display_name(title);
                }
            }
            command.group(label)
        })
    }

    let mut commands = Vec::new();
    commands.extend(group("账号与登录", account_commands(handles)));
    commands.extend(group("体力与提醒", stamina_and_daily_commands(handles)));
    commands.extend(group(
        "角色与面板",
        crate::charinfo::command::commands(
            handles.panel_service.handle(),
            handles.renderer.handle(),
            handles.avatars.handle(),
        ),
    ));
    commands.extend(group(
        "群组与订阅",
        crate::group::commands(handles.group_service.handle()),
    ));
    commands.extend(group(
        "公告与兑换码",
        crate::ann::command::commands(handles.announcements.handle()),
    ));
    commands.extend(group(
        "抽卡记录",
        crate::gachalog::command::commands(handles.gacha_commands.handle()),
    ));
    commands.extend(group(
        "别名管理",
        crate::character_aliases::command::commands(handles.character_aliases.handle()),
    ));
    commands.extend(group(
        "百科与资源",
        crate::wiki::command::commands(handles.wiki.handle()),
    ));
    commands.extend(group(
        "探索与挑战",
        crate::abyss_import::command::commands(handles.abyss_import.handle()),
    ));
    commands.extend(group(
        "探索与挑战",
        crate::abyss::command::commands(handles.overviews.handle()),
    ));
    commands.extend(group(
        "探索与挑战",
        crate::abyss::schedule_command::commands(handles.public_content.handle()),
    ));
    commands.extend(group(
        "探索与挑战",
        crate::overview::command::commands(handles.overviews.handle()),
    ));
    commands.extend(group(
        "角色养成",
        crate::develop::command::commands(handles.develops.handle()),
    ));
    commands.extend(group(
        "探索与挑战",
        crate::period::command::commands(handles.periods.handle()),
    ));
    commands.extend(group(
        "探索与挑战",
        crate::companion::command::commands(handles.overviews.handle()),
    ));
    commands.extend(group(
        "探索与挑战",
        crate::more::command::commands(handles.overviews.handle()),
    ));
    commands.extend(group(
        "公告与兑换码",
        crate::code::command::commands(handles.public_content.handle()),
    ));
    commands.extend(group(
        "公告与兑换码",
        crate::up::command::commands(handles.public_content.handle()),
    ));
    commands.extend(group(
        "公告与兑换码",
        crate::calendar::command::commands(handles.public_content.handle()),
    ));
    commands.extend(group(
        "图片与外观",
        crate::public_content::artwork_command::commands(handles.public_content.handle()),
    ));
    commands.extend(group(
        "图片与外观",
        crate::shared_artwork::command::commands(handles.shared_artwork.handle()),
    ));
    commands.extend(group(
        "声骸与配队",
        crate::echo::command::commands(handles.echoes.handle()),
    ));
    commands.extend(group(
        "声骸与配队",
        crate::echo::ocr_score::command::commands(handles.echo_ocr_score.handle()),
    ));
    commands.extend(group(
        "声骸与配队",
        crate::teamconfig::command::commands(handles.team_config.handle()),
    ));
    commands.extend(group(
        "声骸与配队",
        crate::teamconfig::team_command::commands(handles.team_damage.handle()),
    ));
    commands.extend(group(
        "管理与维护",
        crate::master::command::commands(handles.master_notifications.handle()),
    ));
    commands.extend(group(
        "管理与维护",
        crate::master::data_reload::commands(handles.renderer.handle()),
    ));
    commands.extend(group(
        "管理与维护",
        crate::scoring_config::command::commands(handles.scoring_config.handle()),
    ));
    commands.extend(group(
        "排行与持有率",
        crate::rank::command::commands(handles.ranks.handle()),
    ));
    commands.extend(group(
        "排行与持有率",
        crate::rank::group_hold::command::commands(handles.group_holds.handle()),
    ));
    commands.extend(group(
        "排行与持有率",
        crate::rank::gacha::command::commands(handles.gacha_ranks.handle()),
    ));
    commands.extend(group(
        "排行与持有率",
        crate::rank::character::command::commands(handles.character_ranks.handle()),
    ));
    commands.extend(group(
        "排行与持有率",
        crate::rank::total::command::commands(handles.total_ranks.handle()),
    ));
    commands.extend(group(
        "角色与面板",
        crate::upload::command::commands(handles.personal_upload.handle()),
    ));
    commands.extend(group(
        "百科与资源",
        crate::resource::command::commands(handles.resources.handle()),
    ));
    commands.extend(group(
        "排行与持有率",
        crate::rank::training::command::commands(handles.training.handle()),
    ));
    commands.extend(group(
        "排行与持有率",
        crate::rank::challenge::command::commands(handles.challenge_ranks.handle()),
    ));
    commands.extend(group(
        "帮助",
        crate::help::command::commands(handles.help.handle()),
    ));
    commands.extend(group(
        "面板导入与编辑",
        crate::card_import::command::commands(handles.card_import.handle()),
    ));
    commands.extend(group(
        "面板导入与编辑",
        crate::pcap::commands(handles.pcap.handle()),
    ));

    handles
        .help_entries
        .replace(crate::help::HelpEntry::from_commands(&commands));

    for command in &mut commands {
        if command.permission == PermissionLevel::BotAdmin
            && let Some(handler) = command.handler.take()
        {
            command.handler = Some(Arc::new(FrameworkAdminCommand {
                repository: handles.administration.handle(),
                handler,
            }));
            // 管理员校验已统一收口到 FrameworkAdminCommand，必须同步放宽 min_permission；
            // 否则宿主在 apply_command_policies 时会把 permission 恢复为 BotAdmin，导致非管理员
            // 在分发层被静默跳过（不仅收不到提示，还会让 ww上传<角色>面板图 落入面板兜底正则）。
            command.permission = PermissionLevel::Everyone;
            command.min_permission = PermissionLevel::Everyone;
        }
    }
    commands
}
