use super::damage::{
    BattleScenario, EnemyDefenseLevel, EquipmentChoice, TeamMember, TeamSelection, TeamStateValue,
};
use super::service::{
    PanelReportKind, PanelReportOptions, PanelService, PanelServiceHandle, PanelTarget,
    PreparedPanelReport, PreparedRosterOverview, RefreshReport, ScoredPanelContext,
};
use super::simulation::validate_uid;
use crate::utils::error_reply::{user_anyhow as anyhow, user_bail as bail, user_ensure as ensure};
use crate::{
    database::{Binding, CharacterSnapshot, RosterPage},
    graphics::{CardRendererHandle, current_renderer},
    identity::{NativeOwner, ResolvedOwner},
};
use anyhow::Result;
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, TriggerType};
use std::{collections::BTreeSet, sync::Arc};

const LEGACY_DAMAGE_TRIGGER: &str = r"^(?P<char>.+?)伤害(?P<damage>\d*)(?:\s+(?P<params>.*))?$";
/// 仅匹配“角色名+面板/面包”，排除已取消的“刷新/更新+角色名+面板”写法（单角色查看已自动刷新）。
const LEGACY_PANEL_TRIGGER: &str =
    r"^(?P<char>(?:[^刷更]|刷(?:[^新]|$)|更(?:[^新]|$)).*?)(?:面板|面包)$";
const PANEL_SELECTOR_TRIGGER: &str =
    r"(?i)^(?P<char>.+?)(?:面板|面包)\s+(?P<select>(?:(?:source|uid|server|snapshot)=[^\s]+\s*)+)$";
// English card accepts one role key. Reject internal whitespace before name lookup;
// shared localized-name/OCR normalization remains unchanged.
const ENGLISH_CARD_SELECTOR_TRIGGER: &str =
    r"(?i)^(?P<char>[^\s=]+)\s+card\s+(?P<select>(?:(?:source|uid|server|snapshot)=[^\s]+\s*)+)$";
const ENGLISH_CARD_SUFFIX_TRIGGER: &str = r"(?i)^(?P<char>[^\s=]+)\s+card\s*$";

#[derive(Clone, Copy)]
pub enum PanelAction {
    Refresh,
    View,
    Weights,
    Damage,
    Roster,
    Delete,
    LegacyPanel,
    LegacyWeights,
    LegacyDamage,
    LegacyDelete,
    LegacyRoleQuery,
    Simulate,
    Compare,
    LegacyReport,
    TheoreticalPanel,
    TheoreticalDamage,
}

pub struct PanelCommandHandler {
    service: PanelServiceHandle,
    renderer: CardRendererHandle,
    avatars: crate::user_avatar::AvatarStoreHandle,
    action: PanelAction,
}
impl PanelCommandHandler {
    pub fn new(
        service: PanelServiceHandle,
        renderer: CardRendererHandle,
        avatars: crate::user_avatar::AvatarStoreHandle,
        action: PanelAction,
    ) -> Self {
        Self {
            service,
            renderer,
            avatars,
            action,
        }
    }
}

/// 从当前消息事件提取玩家展示昵称（优先群名片，其次平台昵称）并读取缓存或在线平台头像。
pub(super) async fn resolve_panel_player(
    avatars: &crate::user_avatar::AvatarStoreHandle,
    bot: &Bot,
    event: &Event<'_>,
) -> crate::graphics::PanelPlayerProfile {
    let nickname = event
        .sender_card()
        .or_else(|| {
            let nick = event.sender_nick().trim();
            (!nick.is_empty()).then_some(nick)
        })
        .map(str::to_owned);
    let avatar_store = avatars.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let avatar = match avatar_store {
        Some(store) => match store.for_event(bot, event, false).await {
            Ok(frame) => Some(frame),
            Err(_) => Some(store.fallback(crate::user_avatar::AvatarState::Failed)),
        },
        None => None,
    };
    crate::graphics::PanelPlayerProfile {
        nickname,
        avatar,
        ..Default::default()
    }
}

enum Reply {
    Text(String),
    Character(Binding, Box<CharacterSnapshot>, bool),
    Weights(Binding, Box<CharacterSnapshot>),
    DefaultWeights(u32),
    Damage(Binding, Box<CharacterSnapshot>, BattleScenario),
    Roster(RosterPage, super::refresh_card::RefreshAuthStatus),
    RefreshOverview(Box<PreparedRosterOverview>, RefreshReport),
    Report(Box<PreparedPanelReport>, PanelReportKind),
}

fn action_args(action: PanelAction, data: &MatchData) -> (PanelAction, String) {
    match action {
        PanelAction::LegacyPanel => (
            PanelAction::View,
            data.regex_named_groups
                .get("char")
                .map_or("", String::as_str)
                .trim()
                .into(),
        ),
        PanelAction::LegacyDelete => (
            PanelAction::Delete,
            data.regex_named_groups
                .get("char")
                .map_or("", String::as_str)
                .trim()
                .into(),
        ),
        PanelAction::LegacyWeights => (
            PanelAction::Weights,
            data.regex_named_groups
                .get("char")
                .map_or("", String::as_str)
                .trim()
                .into(),
        ),
        PanelAction::LegacyRoleQuery => {
            let character = data
                .regex_named_groups
                .get("char")
                .map_or("", String::as_str)
                .trim();
            let selectors = data
                .regex_named_groups
                .get("select")
                .map_or("", String::as_str)
                .trim();
            (
                PanelAction::View,
                format!("{character} {selectors}").trim().into(),
            )
        }
        PanelAction::LegacyDamage => {
            let group = |key: &str| {
                data.regex_named_groups
                    .get(key)
                    .map_or("", String::as_str)
                    .trim()
            };
            let entry = if group("damage").is_empty() {
                "1"
            } else {
                group("damage")
            };
            (
                PanelAction::Damage,
                format!("{} {entry} {}", group("char"), group("params")),
            )
        }
        _ => (action, data.args.trim().into()),
    }
}

const DAMAGE_USAGE: &str = "用法：ww伤害 <角色名/ID> [序号] [敌人等级=90] [抗性=10%] [防御=2级] [队伍=默认/单人/守岸人+长离]，或 ww散华伤害6";

fn team_switch(value: &str) -> Result<bool> {
    match value {
        "开" => Ok(true),
        "关" => Ok(false),
        _ => bail!("队友开关须为开或关"),
    }
}

fn team_equipment<T>(
    value: &str,
    explicit: impl FnOnce(&str) -> Result<T>,
) -> Result<EquipmentChoice<T>> {
    match value {
        "默认" => Ok(EquipmentChoice::Default),
        "无" => Ok(EquipmentChoice::Disabled),
        "" => bail!("队友装备参数不能为空"),
        other => Ok(EquipmentChoice::Explicit(explicit(other)?)),
    }
}

fn team_equipment_id(value: &str) -> Result<u32> {
    let id = value
        .parse::<u32>()
        .map_err(|_| anyhow!("队友武器或声骸须为默认、无或数字ID"))?;
    ensure!(id > 0, "队友装备ID必须大于0");
    Ok(id)
}

fn team_member_request(value: &str) -> Result<TeamMember> {
    let (name, options) = if let Some((name, options)) = value.split_once('(') {
        let options = options
            .strip_suffix(')')
            .ok_or_else(|| anyhow!("队友参数括号不完整"))?;
        ensure!(!options.is_empty(), "队友参数括号不能为空");
        (name, Some(options))
    } else {
        (value, None)
    };
    ensure!(
        !name.is_empty() && !name.contains(['(', ')']),
        "队友名称无效"
    );
    let role_id = match name {
        "守岸人" => 1505,
        "长离" => 1205,
        "丹瑾" => 1602,
        _ => name.parse::<u32>().map_err(|_| {
            anyhow!("当前仅支持守岸人、长离、丹瑾等已适配队友；可用组合以条目支持范围为准")
        })?,
    };
    ensure!(role_id > 0, "队友信息无效");
    let mut member = TeamMember::new(role_id, 0, 1);
    let mut keys = BTreeSet::new();
    if let Some(options) = options {
        for option in options.split(',') {
            let (key, value) = option
                .split_once('=')
                .ok_or_else(|| anyhow!("队友参数须为键=值，并使用英文逗号分隔"))?;
            ensure!(keys.insert(key), "队友参数不能重复指定");
            match key {
                "链" => {
                    member.chain = value.parse().map_err(|_| anyhow!("队友链数须为整数0至6"))?
                }
                "谐振" => {
                    member.rank = value.parse().map_err(|_| anyhow!("队友谐振须为整数1至5"))?
                }
                "角色增益" => member.character_buff = team_switch(value)?,
                "延奏" => member.outro = team_switch(value)?,
                "领域" => {
                    member
                        .states
                        .insert("领域".into(), TeamStateValue::Bool(team_switch(value)?));
                }
                "武器" => member.weapon = team_equipment(value, team_equipment_id)?,
                "声骸" => member.echo = team_equipment(value, team_equipment_id)?,
                "套装" => member.sonata = team_equipment(value, |name| Ok(name.to_owned()))?,
                _ => bail!("未知队友参数；支持链、谐振、领域、角色增益、延奏、武器、声骸、套装"),
            }
        }
    }
    Ok(member)
}

fn team_request(value: &str) -> Result<TeamSelection> {
    match value {
        "默认" => Ok(TeamSelection::EntryDefault),
        "单人" => Ok(TeamSelection::Solo),
        "" => bail!("队伍不能为空；请选择默认、单人或队友"),
        members => {
            let parts = members.split('+').collect::<Vec<_>>();
            ensure!((1..=2).contains(&parts.len()), "最多指定两名队友");
            let members = parts
                .into_iter()
                .map(team_member_request)
                .collect::<Result<Vec<_>>>()?;
            Ok(TeamSelection::Override(members))
        }
    }
}

fn damage_request(args: &str) -> Result<(String, BattleScenario)> {
    ensure!(args.len() <= 512, "伤害查询参数过长");
    let mut tokens = args.split_whitespace().collect::<Vec<_>>();
    ensure!(!tokens.is_empty(), "{DAMAGE_USAGE}");
    let mut scenario = BattleScenario::default();
    let mut enemy_seen = false;
    let mut resistance_seen = false;
    let mut defense_seen = false;
    let mut team_seen = false;
    while let Some(option) = tokens.last().copied().filter(|value| value.contains('=')) {
        tokens.pop();
        let (key, value) = option.split_once('=').unwrap();
        match key {
            "敌人等级" => {
                ensure!(!enemy_seen, "敌人等级不能重复指定");
                enemy_seen = true;
                scenario.enemy.level = value.parse().map_err(|_| anyhow!("敌人等级须为整数"))?;
            }
            "抗性" => {
                ensure!(!resistance_seen, "抗性不能重复指定");
                resistance_seen = true;
                let points: f64 = value
                    .strip_suffix('%')
                    .ok_or_else(|| anyhow!("抗性需要百分比单位，例如 抗性=10%"))?
                    .parse()
                    .map_err(|_| anyhow!("抗性百分比无效"))?;
                ensure!(points.is_finite(), "抗性必须为有限数值");
                scenario.enemy.resistance = points * 0.01;
            }
            "防御" | "防御等级" | "防御级别" | "敌人防御" | "敌防" => {
                ensure!(!defense_seen, "敌人防御级别不能重复指定");
                defense_seen = true;
                scenario.enemy.defense_level =
                    EnemyDefenseLevel::parse(value).map_err(|err| anyhow!("{err}"))?;
            }
            "队伍" => {
                ensure!(!team_seen, "队伍不能重复指定");
                team_seen = true;
                scenario.team = team_request(value)?;
            }
            _ => bail!("未知伤害参数：{key}；{DAMAGE_USAGE}"),
        }
    }
    if tokens.len() > 1
        && tokens
            .last()
            .is_some_and(|value| value.chars().all(|ch| ch.is_ascii_digit()))
    {
        scenario.entry_number = tokens
            .pop()
            .unwrap()
            .parse()
            .map_err(|_| anyhow!("伤害序号超出范围"))?;
    }
    ensure!(!tokens.is_empty(), "{DAMAGE_USAGE}");
    ensure!(
        tokens.iter().all(|value| !value.contains('=')),
        "伤害参数需放在角色和序号之后；{DAMAGE_USAGE}"
    );
    scenario
        .enemy
        .validate()
        .map_err(|error| crate::utils::error_reply::user_error(error.to_string()))?;
    Ok((tokens.join(" "), scenario))
}

/// Both native `队伍=` and legacy `换队友` resolve the same catalog aliases,
/// declared state defaults and actual teammate rules. Parentheses from the
/// earlier native syntax are retained as an alias for source square brackets.
async fn native_damage_request(
    service: &PanelService,
    args: &str,
) -> Result<(String, BattleScenario)> {
    ensure!(args.len() <= 2560, "伤害查询参数过长");
    let mut ordinary = Vec::new();
    let mut selected = None;
    for token in damage_tokens(args)? {
        if let Some(body) = token.strip_prefix("队伍=") {
            ensure!(selected.is_none(), "队伍不能重复指定");
            ensure!(!body.is_empty(), "队伍不能为空；请选择默认、单人或队友");
            selected = Some(body.replace('(', "[").replace(')', "]"));
        } else {
            ordinary.push(token);
        }
    }
    let (character, mut scenario) = damage_request(&ordinary.join(" "))?;
    if let Some(selected) = selected {
        scenario.team = service
            .parse_simulation_request(&format!("队友{selected}"))
            .await?
            .team
            .ok_or_else(|| anyhow!("队伍参数未解析"))?;
    }
    Ok((character, scenario))
}

fn damage_tokens(args: &str) -> Result<Vec<&str>> {
    let mut result = Vec::new();
    let mut bracket = None;
    let mut start = 0;
    for (index, ch) in args.char_indices() {
        match ch {
            '(' | '[' => {
                ensure!(bracket.is_none(), "队友参数括号不能嵌套");
                bracket = Some(if ch == '(' { ')' } else { ']' });
            }
            ')' | ']' => {
                ensure!(bracket == Some(ch), "队友参数括号不匹配");
                bracket = None;
            }
            ch if ch.is_whitespace() && bracket.is_none() => {
                if start < index {
                    result.push(&args[start..index]);
                }
                start = index + ch.len_utf8();
            }
            ch => ensure!(
                !ch.is_control() || ch.is_whitespace(),
                "伤害参数含无效控制字符"
            ),
        }
    }
    ensure!(bracket.is_none(), "队友参数括号未闭合");
    if start < args.len() {
        result.push(&args[start..]);
    }
    ensure!(result.len() <= 128, "伤害参数数量过多");
    Ok(result)
}

/// Fields parsed from one verified legacy command fragment.
struct LegacyReportRequest<'a> {
    character: String,
    uid: Option<String>,
    comparison: bool,
    kind: PanelReportKind,
    scenario: BattleScenario,
    changes: Option<&'a str>,
}

/// Reparse the verified clean fragment rather than regex captures containing
/// platform display names or projected At text.
fn legacy_report_request(text: &str) -> Result<LegacyReportRequest<'_>> {
    ensure!(text.len() <= 2560, "面板查询参数过长");
    let (head, changes) = text
        .split_once('换')
        .map_or((text, None), |(a, b)| (a, Some(b)));
    let mut head = head.trim();
    let mut comparison = false;
    for suffix in ["比较", "对比", "PK", "pk", "比"] {
        if let Some(value) = head.strip_suffix(suffix) {
            comparison = true;
            head = value.trim_end();
            break;
        }
    }
    let mut scenario = BattleScenario::default();
    let (character, kind) = if let Some(character) = head
        .strip_suffix("面板")
        .or_else(|| head.strip_suffix("面包"))
    {
        (character, PanelReportKind::Panel)
    } else if let Some(character) = head.strip_suffix("权重") {
        (character, PanelReportKind::Weights)
    } else if let Some((character, entry)) = head.rsplit_once("伤害") {
        ensure!(
            entry.bytes().all(|b| b.is_ascii_digit()),
            "伤害序号须为正整数"
        );
        if !entry.is_empty() {
            scenario.entry_number = entry.parse().map_err(|_| anyhow!("伤害序号无效"))?;
        }
        ensure!(scenario.entry_number > 0, "伤害序号须从1开始");
        (character, PanelReportKind::Damage)
    } else {
        bail!("角色查询须以面板、面包、权重或伤害序号结尾");
    };
    let (uid, character) =
        if character.len() >= 9 && character.as_bytes()[..9].iter().all(u8::is_ascii_digit) {
            validate_uid(&character[..9]).map_err(|_| anyhow!("玩家 UID 须为九位数字"))?;
            (Some(character[..9].into()), character[9..].trim())
        } else {
            (None, character.trim())
        };
    ensure!(!character.is_empty(), "面板查询需要角色名或ID");
    Ok(LegacyReportRequest {
        character: character.into(),
        uid,
        comparison,
        kind,
        scenario,
        changes,
    })
}

async fn report_execute(
    service: &Arc<PanelService>,
    event: &Event<'_>,
    action: PanelAction,
    args: &str,
    data: &MatchData,
) -> Result<(ResolvedOwner, Reply)> {
    let owner = service.owner_for_event(event).await?;
    let binding = service.optional_default_binding(&owner).await?;
    let mentions = event.native_user_mentions()?;
    ensure!(
        mentions.len() <= 1,
        "面板查询只能指定一个原生用户；多个目标请分别查询"
    );
    let mentioned = mentions
        .into_iter()
        .next()
        .map(|identity| NativeOwner::new(owner.native().route().clone(), identity))
        .transpose()?
        .map(PanelTarget::User);
    let mut kind = if matches!(action, PanelAction::Damage | PanelAction::TheoreticalDamage) {
        PanelReportKind::Damage
    } else if matches!(action, PanelAction::Weights) {
        PanelReportKind::Weights
    } else {
        PanelReportKind::Panel
    };
    let mut main_target = None;
    let mut comparison = None;
    let (mut character, scenario, simulation) = if matches!(action, PanelAction::LegacyReport) {
        let text = event.text_without_native_mentions_fragment(&data.full_match)?;
        let LegacyReportRequest {
            character,
            uid,
            comparison: pk,
            kind: report_kind,
            scenario,
            changes,
        } = legacy_report_request(&text)?;
        kind = report_kind;
        ensure!(
            uid.is_none() || mentioned.is_none(),
            "UID 和 @对方 不能同时使用"
        );
        let target = uid.map(PanelTarget::Uid).or(mentioned);
        if pk && !character.contains("极限") {
            ensure!(target.is_some(), "请指定要对比的 UID 或 @对方");
            comparison = target;
        } else {
            main_target = target;
        }
        let simulation = if let Some(changes) = changes {
            Some(service.parse_simulation_request(changes).await?)
        } else {
            None
        };
        (character, scenario, simulation)
    } else {
        let clean = event.text_without_native_mentions_fragment(args)?;
        ensure!(clean.len() <= 2560, "面板模拟参数过长");
        let (head, changes) = clean
            .split_once('换')
            .map_or((clean.as_str(), None), |(a, b)| (a, Some(b)));
        let mut parts = damage_tokens(head)?
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let mut entry = None;
        let mut uid = None;
        let mut index = 0;
        while index < parts.len() {
            if let Some(value) = parts[index].strip_prefix("伤害=") {
                ensure!(entry.is_none(), "伤害序号不能重复指定");
                entry = Some(value.parse::<u8>().map_err(|_| anyhow!("伤害序号无效"))?);
                kind = PanelReportKind::Damage;
                parts.remove(index);
            } else if parts[index].starts_with("UID=")
                || parts[index].len() == 9 && parts[index].bytes().all(|b| b.is_ascii_digit())
            {
                ensure!(uid.is_none(), "目标UID不能重复指定");
                let value = parts.remove(index);
                let value = value.strip_prefix("UID=").unwrap_or(&value);
                validate_uid(value).map_err(|_| anyhow!("玩家 UID 须为九位数字"))?;
                uid = Some(value.into());
            } else {
                index += 1;
            }
        }
        ensure!(
            uid.is_none() || mentioned.is_none(),
            "UID 和 @对方 不能同时使用"
        );
        let target = uid.map(PanelTarget::Uid).or(mentioned);
        if matches!(action, PanelAction::Compare) {
            ensure!(
                target.is_some(),
                "用法：ww面板比较 <角色名> <UID 或 @对方> [伤害=序号] [换…]"
            );
            comparison = target;
        } else {
            main_target = target;
        }
        let (character, mut scenario) = native_damage_request(service, &parts.join(" ")).await?;
        if let Some(entry) = entry {
            ensure!(entry > 0, "伤害序号须从1开始");
            scenario.entry_number = entry;
        }
        let simulation = if let Some(changes) = changes {
            Some(service.parse_simulation_request(changes).await?)
        } else {
            None
        };
        ensure!(
            simulation.as_ref().is_none_or(|plan| plan.team.is_none())
                || matches!(scenario.team, TeamSelection::EntryDefault),
            "队伍与换队友不能同时指定"
        );
        ensure!(
            !matches!(action, PanelAction::Simulate) || simulation.is_some(),
            "用法：ww模拟面板 <角色名/ID> 换角色3链 换武器武器名"
        );
        (character, scenario, simulation)
    };
    let theoretical = matches!(
        action,
        PanelAction::TheoreticalPanel | PanelAction::TheoreticalDamage
    ) || character.contains("极限");
    if theoretical {
        character = character.replace("极限", "");
        main_target = Some(PanelTarget::Theoretical);
        comparison = None;
    }
    ensure!(!character.trim().is_empty(), "面板查询需要角色名或ID");
    service.auto_enroll_group_for_event(&owner, event).await;
    let report = service
        .prepare_panel_report(
            &owner,
            binding.as_ref(),
            character.trim(),
            PanelReportOptions {
                main_target,
                comparison,
                simulation,
                scenario,
            },
        )
        .await?;
    Ok((owner, Reply::Report(Box::new(report), kind)))
}

async fn execute(
    service: &PanelService,
    event: &Event<'_>,
    action: PanelAction,
    args: &str,
) -> Result<(ResolvedOwner, Reply)> {
    let owner = service.owner_for_event(event).await?;
    service.auto_enroll_group_for_event(&owner, event).await;
    if matches!(action, PanelAction::Weights) {
        if args.is_empty() {
            bail!("用法：ww权重 <角色名/ID>，或 ww散华权重");
        }
        if let Some(binding) = service.optional_default_binding(&owner).await?
            && let Some(snapshot) = service.optional_character(&owner, &binding, args).await?
        {
            return Ok((owner, Reply::Weights(binding, Box::new(snapshot))));
        }
        let role_id = service.resolve_single_character_id(args).await?;
        return Ok((owner, Reply::DefaultWeights(role_id)));
    }
    let binding = if matches!(action, PanelAction::View) {
        service.optional_default_binding(&owner).await?.ok_or_else(|| anyhow!(
            "请指定角色查询面板：ww面板 长离 / ww changli card；可先登录绑定账号或发送 ww分析 导入截图"
        ))?
    } else {
        service.default_binding(&owner).await?
    };
    let reply: Result<Reply> = match action {
        PanelAction::Refresh => {
            let is_overseas = binding
                .server_id
                .as_deref()
                .is_some_and(crate::integrations::kuro::is_overseas_server_id);
            let report = if is_overseas {
                match service
                    .restore_overseas_from_pcap(&owner, &binding, None)
                    .await?
                {
                    Some(report) => report,
                    None => {
                        let server = binding.server_id.as_deref();
                        let url = service.create_pcap_upload_url(&owner, server).await?;
                        let server_label = server
                            .map(crate::integrations::kuro::overseas_server_label)
                            .unwrap_or("国际服");
                        return Ok((
                            owner,
                            Reply::Text(format!(
                                "当前国际服（{server_label} · UID {}）尚未保存过抓包基准数据，请先上传一次 .pcap 文件（10 分钟内有效，单次使用）：\n{url}\n也可以在私聊直接发送 .pcap 文件；上传后随时可通过 ww刷新全部面板 一键复原。",
                                binding.game_uid
                            )),
                        ));
                    }
                }
            } else {
                service.refresh(&owner, &binding.game_uid, None).await?
            };
            let summary = report.summary();
            if !report.superseded {
                let overview = service.prepare_roster_overview(&owner, &binding).await?;
                if overview.pages.iter().all(|page| page.entries.is_empty()) {
                    Ok(Reply::Text(format!(
                        "{summary}\n当前角色列表为空，没有可展示的角色概览。"
                    )))
                } else {
                    Ok(Reply::RefreshOverview(Box::new(overview), report))
                }
            } else {
                Ok(Reply::Text(summary))
            }
        }
        PanelAction::View if !args.is_empty() => {
            let view = service.character_for_view(&owner, &binding, args).await?;
            Ok(Reply::Character(
                binding.clone(),
                Box::new(view.snapshot),
                view.freshly_refreshed,
            ))
        }
        PanelAction::Weights => unreachable!("weights action is handled before binding check"),
        PanelAction::Damage => {
            let (character, scenario) = native_damage_request(service, args).await?;
            Ok(Reply::Damage(
                binding.clone(),
                Box::new(service.character(&owner, &binding, &character).await?),
                scenario,
            ))
        }
        PanelAction::View | PanelAction::Roster => {
            let page = if args.is_empty() {
                1
            } else {
                args.parse::<u64>()
                    .map_err(|_| anyhow!("用法：ww面板列表 <页码>"))?
            };
            ensure!(
                page > 0
                    && (page - 1)
                        .checked_mul(super::refresh_card::REFRESH_ROLES_PER_PAGE as u64)
                        .is_some(),
                "面板列表页码无效，请使用从 1 开始的页码"
            );
            let roster = service.roster_page(&owner, &binding, page).await?;
            if roster.entries.is_empty() {
                Ok(Reply::Text("尚无角色面板，请先使用 ww刷新全部面板".into()))
            } else {
                let auth_status = service.resolve_auth_status(&owner, &binding).await?;
                Ok(Reply::Roster(roster, auth_status))
            }
        }
        PanelAction::Delete => {
            let selected = (!matches!(args, "" | "全部" | "所有")).then_some(args);
            Ok(Reply::Text(format!(
                "已删除 UID {} 的 {} 个角色面板",
                binding.game_uid,
                service.delete(&owner, &binding, selected).await?
            )))
        }
        _ => unreachable!("legacy syntax is resolved before executing"),
    };
    Ok((owner, reply?))
}

#[async_trait]
impl CommandHandler for PanelCommandHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let (mut action, args) = action_args(self.action, &data);
        let Some(service) = service else {
            bot.send("鸣潮面板服务尚未初始化").await?;
            return Ok(());
        };
        if matches!(
            self.action,
            PanelAction::LegacyPanel | PanelAction::LegacyWeights | PanelAction::LegacyDamage
        ) && matches!(
            action,
            PanelAction::View | PanelAction::Weights | PanelAction::Damage
        ) && event
            .native_user_mentions()
            .map_or(true, |users| !users.is_empty())
        {
            // Legacy damage args insert an entry separator that is absent from
            // the event. Clean the verified original match so UTF-16 entity
            // positions and projected At segments keep their exact evidence.
            action = PanelAction::LegacyReport;
        }
        if matches!(action, PanelAction::Damage) {
            service.ensure_active()?;
        }
        let needs_report = matches!(
            action,
            PanelAction::Simulate
                | PanelAction::Compare
                | PanelAction::LegacyReport
                | PanelAction::TheoreticalPanel
                | PanelAction::TheoreticalDamage
        ) || matches!(
            action,
            PanelAction::View | PanelAction::Weights | PanelAction::Damage
        ) && (args.contains('换')
            || args.contains("极限")
            || args.split_whitespace().any(|p| {
                p.starts_with("UID=") || p.len() == 9 && p.bytes().all(|b| b.is_ascii_digit())
            })
            || event
                .native_user_mentions()
                .map_or(true, |users| !users.is_empty()));
        // Named account/source filters belong to the owned unified query.
        // Preserve the old positional UID, mention and simulation report paths.
        let explicit_source = data.regex_named_groups.contains_key("select")
            || args.split_whitespace().any(|part| {
                part.split_once('=').is_some_and(|(key, _)| {
                    key == "uid"
                        || ["source", "server", "snapshot"]
                            .iter()
                            .any(|known| key.eq_ignore_ascii_case(known))
                })
            });
        let english_uid = matches!(self.action, PanelAction::LegacyRoleQuery)
            && data
                .full_match
                .split_whitespace()
                .any(|word| word.eq_ignore_ascii_case("card"))
            && args.split_whitespace().any(|part| {
                part.split_once('=')
                    .is_some_and(|(key, _)| key.eq_ignore_ascii_case("uid"))
            });
        let explicit_owned_view = (explicit_source || english_uid)
            && !args.contains('换')
            && !args.contains("极限")
            && event
                .native_user_mentions()
                .is_ok_and(|users| users.is_empty());
        if matches!(action, PanelAction::View)
            && (!needs_report || explicit_owned_view)
            && !args.is_empty()
        {
            if let Err(error) = super::unified_command::handle(
                &service,
                &self.renderer,
                &self.avatars,
                bot,
                event,
                &args,
            )
            .await
            {
                tracing::warn!("鸣潮统一面板查询未确认完成");
                bot.send(crate::utils::error_reply::reply_text_with_prefix(
                    &error,
                    event.command_prefix(),
                    &crate::card_import::command::say(
                        event.locale(),
                        "面板查询未完成",
                        "Panel query was not completed",
                        "パネルを表示できませんでした",
                        "패널 조회를 완료하지 못했습니다",
                    ),
                ))
                .await?;
            }
            return Ok(());
        }
        let reply = if needs_report {
            report_execute(&service, event, action, &args, &data).await
        } else {
            execute(&service, event, action, &args).await
        };
        match reply {
            Ok((owner, Reply::Text(text))) => {
                service.ensure_owner_current(&owner).await?;
                bot.send(text).await?;
            }
            Ok((owner, Reply::Character(binding, snapshot, freshly_refreshed))) => {
                let configuration = service.scoring_configuration().await?;
                let (prepared, mut player) = tokio::join!(
                    service.prepare_personal_rank(&owner, &binding, &snapshot),
                    resolve_panel_player(&self.avatars, bot, event),
                );
                let prepared = prepared?;
                service
                    .enrich_player_levels(&owner, &binding, &mut player)
                    .await;
                let pages = current_renderer(&self.renderer)?
                    .character_with_personal_rank_pages_for_player(
                        binding.game_uid.clone(),
                        (*snapshot).clone(),
                        configuration.clone(),
                        prepared.display().cloned(),
                        player,
                        freshly_refreshed,
                    )
                    .await?;
                service
                    .deliver_ranked_panel_pages_with_notice(
                        bot.clone(),
                        crate::native_delivery::NativeNotificationTarget::from_event(event)?,
                        prepared,
                        configuration,
                        pages,
                        None,
                    )
                    .await?;
            }
            Ok((owner, Reply::Roster(page, auth_status))) => {
                let configuration = service.scoring_configuration().await?;
                let mut player = resolve_panel_player(&self.avatars, bot, event).await;
                service
                    .enrich_player_levels_for_uid(&owner, &page.game_uid, &mut player)
                    .await;
                let png = current_renderer(&self.renderer)?
                    .roster(page, auth_status, configuration, player)
                    .await?;
                service.ensure_owner_current(&owner).await?;
                bot.send_image(png).await?;
            }
            Ok((_owner, Reply::RefreshOverview(overview, report))) => {
                let renderer = current_renderer(&self.renderer)?;
                let player = resolve_panel_player(&self.avatars, bot, event).await;
                let pages = service
                    .render_refresh_overview_pages(&renderer, &overview, &report, player)
                    .await?;
                // 总览图顶部已完整展示成功/失败数量与状态，只发图不附带冗余文字。
                service
                    .deliver_roster_overview(
                        bot.clone(),
                        crate::native_delivery::NativeNotificationTarget::from_event(event)?,
                        *overview,
                        pages,
                    )
                    .await?;
            }
            Ok((owner, Reply::Weights(binding, snapshot))) => {
                let configuration = service.scoring_configuration().await?;
                let png = current_renderer(&self.renderer)?
                    .weights_with_configuration(
                        binding.game_uid.clone(),
                        (*snapshot).clone(),
                        configuration.clone(),
                    )
                    .await?;
                service
                    .deliver_scored_panel(
                        bot.clone(),
                        crate::native_delivery::NativeNotificationTarget::from_event(event)?,
                        ScoredPanelContext {
                            owner,
                            binding,
                            snapshot: *snapshot,
                            configuration,
                        },
                        png,
                    )
                    .await?;
            }
            Ok((owner, Reply::DefaultWeights(role_id))) => {
                let configuration = service.scoring_configuration().await?;
                let png = current_renderer(&self.renderer)?
                    .default_weights_with_configuration(role_id, configuration)
                    .await?;
                service.ensure_owner_current(&owner).await?;
                bot.send_image(png).await?;
            }
            Ok((owner, Reply::Damage(binding, snapshot, scenario))) => {
                let pages = current_renderer(&self.renderer)?
                    .outcome_pages(binding.game_uid.clone(), (*snapshot).clone(), scenario)
                    .await?;
                service
                    .deliver_damage_pages(
                        bot.clone(),
                        crate::native_delivery::NativeNotificationTarget::from_event(event)?,
                        owner,
                        binding,
                        *snapshot,
                        pages,
                    )
                    .await?;
            }
            Ok((_owner, Reply::Report(mut report, kind))) => {
                let configuration = service.scoring_configuration().await?;
                service.enrich_panel_report_rank(&mut report, kind).await?;
                let pages = current_renderer(&self.renderer)?
                    .panel_report_pages(&report, kind, configuration.clone())
                    .await?;
                service
                    .deliver_panel_report(
                        bot.clone(),
                        crate::native_delivery::NativeNotificationTarget::from_event(event)?,
                        *report,
                        configuration,
                        pages,
                    )
                    .await?;
            }
            Err(error) => {
                tracing::warn!(%error, "鸣潮面板操作失败");
                if matches!(action, PanelAction::Damage) || needs_report {
                    service.ensure_active()?;
                }
                bot.send(crate::utils::error_reply::reply_text_with_prefix(
                    &error,
                    event.command_prefix(),
                    "面板操作未完成，请稍后重试。",
                ))
                .await?;
            }
        }
        Ok(())
    }
}

pub fn commands(
    service: PanelServiceHandle,
    renderer: CardRendererHandle,
    avatars: crate::user_avatar::AvatarStoreHandle,
) -> Vec<Command> {
    let handler = |action| {
        Arc::new(PanelCommandHandler::new(
            service.clone(),
            renderer.clone(),
            avatars.clone(),
            action,
        ))
    };
    vec![
        Command::new(LEGACY_PANEL_TRIGGER, handler(PanelAction::LegacyPanel))
            .match_type(TriggerType::Regex)
            .display_name("角色面板")
            .description("查看角色练度、装备与声骸评分（自动同步最新数据）")
            .usage("ww今汐面板")
            .priority(4),
        Command::new("刷新全部面板", handler(PanelAction::Refresh))
            .display_name("刷新全部面板")
            .aliases(["更新全部面板", "刷新全部面包", "更新全部面包", "全部面板刷新"])
            .description("刷新已绑定 UID 的全部角色面板（默认冷却 300 秒），失败时保留旧数据")
            .usage("ww刷新全部面板")
            .priority(3),
        Command::new(
            LEGACY_DAMAGE_TRIGGER,
            handler(PanelAction::LegacyDamage),
        )
        .match_type(TriggerType::Regex)
        .display_name("角色理论伤害")
        .description("按角色名称和动作序号计算理论伤害")
        .usage("ww今汐伤害 [序号]")
        .priority(4),
        Command::new("^(?P<char>.+?)权重$", handler(PanelAction::LegacyWeights))
            .match_type(TriggerType::Regex)
            .display_name("声骸评分权重")
            .description("查看角色声骸评分权重与单件评分")
            .usage("ww今汐权重")
            .priority(4),
        Command::new("模拟面板", handler(PanelAction::Simulate))
            .display_name("面板模拟换装")
            .alias("面板模拟")
            .description("在本次查询内模拟等级、共鸣链、武器、套装和声骸，不修改已保存数据")
            .usage("ww今汐面板换角色3链")
            .priority(1),
        Command::new("面板比较", handler(PanelAction::Compare))
            .display_name("面板对比 PK")
            .aliases(["面板PK", "面板pk", "面板对比"])
            .description("指定目标 UID 或 @群友，对比角色面板或同一伤害序号")
            .usage("ww面板比较 今汐 <UID>")
            .priority(1),
        Command::new("极限面板", handler(PanelAction::TheoreticalPanel))
            .display_name("极限理论面板")
            .description("查看角色极限理论模板，支持在本次查询中替换装备")
            .usage("ww极限面板 今汐")
            .priority(1),
        Command::new("面板列表", handler(PanelAction::Roster))
            .display_name("已存角色列表")
            .description("分页查看已保存角色列表")
            .usage("ww面板列表 [页码]")
            .priority(3),
        Command::new("删除面板", handler(PanelAction::Delete))
            .display_name("删除角色面板")
            .alias("删除角色数据")
            .description("删除当前 UID 的已保存面板")
            .usage("ww删除面板 <角色/全部>")
            .priority(3),
        Command::new(PANEL_SELECTOR_TRIGGER, handler(PanelAction::LegacyRoleQuery))
            .match_type(TriggerType::Regex)
            .description("按明确账号和来源查看面板")
            .usage("ww长离面板 source=global uid=123456789")
            .hide_from_help()
            .priority(1),
        Command::new(ENGLISH_CARD_SELECTOR_TRIGGER, handler(PanelAction::LegacyRoleQuery))
            .match_type(TriggerType::Regex)
            .description("按明确账号和来源查看面板")
            .usage("ww changli card source=global uid=123456789")
            .hide_from_help()
            .priority(1),
        Command::new(ENGLISH_CARD_SUFFIX_TRIGGER, handler(PanelAction::LegacyRoleQuery))
            .match_type(TriggerType::Regex)
            .description("按“角色键 card”查询面板；角色键内不含空格、大小写兼容，多个账号时选择")
            .usage("ww changli card / ww xiangliyao card")
            .hide_from_help()
            .priority(3),
        Command::new("极限伤害", handler(PanelAction::TheoreticalDamage))
            .description("使用公开理论模板计算指定伤害序号")
            .usage("ww极限伤害 今汐 1 [换队友守岸人01散华61]")
            .hide_from_help()
            .priority(1),
        Command::new("^(?P<char>.*极限.*)(?P<query>面板|面包|伤害(?P<damage>\\d*))$", handler(PanelAction::LegacyReport))
            .match_type(TriggerType::Regex)
            .description("原极限理论查询写法")
            .usage("ww极限今汐面板 / ww今汐极限伤害1")
            .hide_from_help()
            .priority(2),
        // 该兜底规则排在具体命令之后，借助 SDK 原始提及信息识别带 @ 用户的面板查询。
        Command::new("^(?P<char>.+?)(?P<query>面板|面包|权重|伤害(?P<damage>\\d*))(?P<mention_tail>[\\s\\S]+)$", handler(PanelAction::LegacyReport))
            .match_type(TriggerType::Regex)
            .description("查看明确原生提及用户的已保存面板")
            .usage("ww今汐面板 @用户")
            .hide_from_help()
            .priority(40),
        Command::new("^(?P<uid>\\d{9})?(?P<char>.+?)(?P<query>面板|面包|伤害(?P<damage>\\d*))(?P<pk>pk|PK|对比|比|比较)?(?P<mention_tail>[^换]*)\\s*(?P<changes>换.+)$", handler(PanelAction::LegacyReport))
            .match_type(TriggerType::Regex)
            .description("按原角色查询语法进行本次替换模拟")
            .usage("ww今汐面板换角色3链 / ww今汐伤害1换武器时和岁稔")
            .hide_from_help()
            .priority(2),
        Command::new("^(?P<uid>\\d{9})?(?P<char>.+?)(?P<query>面板|面包|伤害(?P<damage>\\d*))(?P<pk>pk|PK|对比|比|比较)(?P<mention_tail>.*)$", handler(PanelAction::LegacyReport))
            .match_type(TriggerType::Regex)
            .description("按原前置UID语法比较面板或伤害")
            .usage("ww123456789今汐面板PK / ww123456789今汐伤害1PK")
            .hide_from_help()
            .priority(2),
        Command::new("^(?P<uid>\\d{9})(?P<char>.+?)(?P<query>面板|面包|伤害(?P<damage>\\d*))$", handler(PanelAction::LegacyReport))
            .match_type(TriggerType::Regex)
            .description("明确指定UID查看已展示的角色面板或伤害")
            .usage("ww123456789今汐面板")
            .hide_from_help()
            .priority(2),
        Command::new("^(?P<uid>\\d{9})(?P<char>.+?)(?P<query>权重)(?P<changes>\\s*(?:换.+)?)$", handler(PanelAction::LegacyReport))
            .match_type(TriggerType::Regex)
            .description("按原前置UID语法查看角色评分权重，可进行本次换装")
            .usage("ww123456789今汐权重 [换角色3链]")
            .hide_from_help()
            .priority(2),
        Command::new("^(?P<char>.+?)(?P<query>权重)\\s*(?P<changes>换.+)$", handler(PanelAction::LegacyReport))
            .match_type(TriggerType::Regex)
            .description("按原角色权重语法进行本次换装")
            .usage("ww今汐权重换角色3链")
            .hide_from_help()
            .priority(2),
        Command::new("面板", handler(PanelAction::View))
            .alias("面包")
            .description("查看已保存装备与常态属性，计算假设在图中标明")
            .usage("ww面板 [角色名/ID]")
            .hide_from_help()
            .priority(3),
        Command::new("角色面板", handler(PanelAction::View))
            .match_type(TriggerType::Prefix)
            .description("兼容原角色面板前缀，查看本人已保存角色")
            .usage("ww角色面板今汐 / ww角色面板 今汐")
            .hide_from_help()
            .priority(1),
        // 排除 UID= 与 9 位纯数字 UID（交由账号档案处理），其余数字作为角色 ID。
        Command::new(r"^查询\s*(?P<char>[0-9]{1,8}|[0-9]{10,20}|(?:[^0-9Uu\s=]|[Uu](?:[^Ii\s=]|[Ii](?:[^Dd\s=]|[Dd][^\s=])))[\s\S]*|[Uu](?:[Ii][Dd]?)?)\s*$", handler(PanelAction::LegacyRoleQuery))
            .match_type(TriggerType::Regex)
            .description("兼容原查询角色前缀；9位UID及UID=参数由账号总览处理")
            .usage("ww查询今汐 / ww查询 1501；ww查询 123456789 为账号总览")
            .hide_from_help()
            .priority(3),
        Command::new("权重", handler(PanelAction::Weights))
            .aliases(["评分权重", "声骸权重"])
            .description("查看角色的声骸评分权重与单件评分")
            .usage("ww权重 <角色名/ID>")
            .hide_from_help()
            .priority(3),
        Command::new("伤害", handler(PanelAction::Damage))
            .alias("理论伤害")
            .description("按已保存装备计算指定场景的理论伤害，图中列出动作与假设")
            .usage(
                "ww伤害 <角色名/ID> [序号] [敌人等级=90] [抗性=10%] [防御=2级] [队伍=默认/单人/守岸人+长离]",
            )
            .hide_from_help()
            .priority(3),
        Command::new(
            "^删除(?P<char>.*?)数据$",
            handler(PanelAction::LegacyDelete),
        )
        .match_type(TriggerType::Regex)
        .description("删除指定角色面板")
        .usage("ww删除今汐数据")
        .hide_from_help()
        .priority(4),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_card_syntax_requires_one_role_key_and_preserves_chinese_view() {
        let commands = commands(
            Arc::new(std::sync::Mutex::new(None)),
            Arc::new(std::sync::Mutex::new(None)),
            Arc::new(std::sync::Mutex::new(None)),
        );
        let english = commands
            .iter()
            .find(|c| c.name == ENGLISH_CARD_SUFFIX_TRIGGER)
            .unwrap();
        for (input, name) in [
            ("changli card", "changli"),
            ("xiangliyao card", "xiangliyao"),
            ("XiangliYao   CARD", "XiangliYao"),
            ("長離 card", "長離"),
            ("장리 card", "장리"),
        ] {
            // Host strips ww; the plugin captures exactly one key before mapping the action.
            let data = english.to_triggers()[0]
                .matches(&nuono_plugin_test::private_message(123, input))
                .unwrap();
            let (action, args) = action_args(PanelAction::LegacyRoleQuery, &data);
            assert!(matches!(action, PanelAction::View));
            assert_eq!(args, name);
        }
        let selector = commands
            .iter()
            .find(|c| c.name == ENGLISH_CARD_SELECTOR_TRIGGER)
            .unwrap();
        let data = selector.to_triggers()[0]
            .matches(&nuono_plugin_test::private_message(
                123,
                "XiangliYao card source=global UID=712345678",
            ))
            .unwrap();
        let (action, args) = action_args(PanelAction::LegacyRoleQuery, &data);
        assert!(matches!(action, PanelAction::View));
        assert_eq!(args, "XiangliYao source=global UID=712345678");

        let legacy = commands
            .iter()
            .find(|command| command.name == LEGACY_PANEL_TRIGGER)
            .unwrap();
        for (input, expected) in [("长离面板", "长离"), ("绯雪面板", "绯雪"), ("心面板", "心")]
        {
            let data = legacy.to_triggers()[0]
                .matches(&nuono_plugin_test::private_message(123, input))
                .unwrap();
            let (action, args) = action_args(PanelAction::LegacyPanel, &data);
            assert!(matches!(action, PanelAction::View));
            assert_eq!(args, expected);
        }
        // 已取消“刷新/更新+角色+面板”及旧“刷新面板”写法，不能再被任何面板指令误命中。
        for removed in [
            "刷新绯雪面板",
            "更新今汐面板",
            "刷新面板",
            "更新面板",
            "刷新面包",
            "更新面包",
        ] {
            assert!(
                commands
                    .iter()
                    .flat_map(Command::to_triggers)
                    .all(|trigger| trigger
                        .matches(&nuono_plugin_test::private_message(123, removed))
                        .is_none()),
                "removed single-role refresh syntax must not dispatch: {removed}"
            );
        }

        for invalid in [
            "card",
            "card   ",
            "cardchangli",
            "changlicard",
            "card changli",
            "CARD Xiangli Yao",
            "card changli source=global",
            "card Xiangli Yao UID=712345678",
            "Xiangli Yao card",
            "Xiangli  Yao CARD source=global",
            "Xiangli\tYao card",
            "Xiangli\nYao card",
            "Xiangli\u{3000}Yao card UID=712345678",
            "xiangliyao source=global card",
        ] {
            assert!(
                commands
                    .iter()
                    .flat_map(Command::to_triggers)
                    .all(|trigger| trigger
                        .matches(&nuono_plugin_test::private_message(123, invalid))
                        .is_none()),
                "invalid card syntax must not dispatch: {invalid}"
            );
        }
        assert!(commands.iter().all(|c| !c.usage.contains("ww card ")));
    }

    #[test]
    fn damage_arguments_keep_numeric_role_ids_alias_spaces_and_explicit_enemy_units() {
        let (role, default) = damage_request("1501").unwrap();
        assert_eq!(role, "1501");
        assert_eq!(default.entry_number, 1);
        assert_eq!(default.enemy.level, 90);
        assert_eq!(default.enemy.resistance, 0.1);
        assert_eq!(default.enemy.defense_level, EnemyDefenseLevel::Normal);
        let (role, specified) = damage_request("光 主 2 抗性=-10% 敌人等级=80 防御=3级").unwrap();
        assert_eq!(role, "光 主");
        assert_eq!(specified.entry_number, 2);
        assert_eq!(specified.enemy.level, 80);
        assert_eq!(specified.enemy.resistance, -0.1);
        assert_eq!(specified.enemy.defense_level, EnemyDefenseLevel::Elevated);
        let (_, elevated_word) = damage_request("1501 防御级别=提高").unwrap();
        assert_eq!(
            elevated_word.enemy.defense_level,
            EnemyDefenseLevel::Elevated
        );
        let (_, reduced_word) = damage_request("1501 敌防=1").unwrap();
        assert_eq!(reduced_word.enemy.defense_level, EnemyDefenseLevel::Reduced);
        for input in [
            "",
            "1501 抗性=0.1",
            "1501 抗性=NaN%",
            "1501 抗性=inf%",
            "1501 敌人等级=abc",
            "1501 敌人等级=0",
            "1501 敌人等级=101",
            "1501 抗性=200%",
            "1501 防御=4级",
            "1501 防御=3级 敌防=2级",
            "1501 256",
            "1501 抗性=10% 抗性=20%",
            "1501 敌人等级=80 敌人等级=90",
            "1501 队伍=散华",
            "抗性=10% 光主 2",
        ] {
            let error = damage_request(input).unwrap_err();
            assert!(
                crate::utils::error_reply::public_error_message(&error).is_some(),
                "{input}"
            );
        }
    }

    #[test]
    fn team_arguments_keep_explicit_solo_member_order_and_independent_switches() {
        let (_, scenario) = damage_request("散华 6 队伍=单人 抗性=10%").unwrap();
        assert!(matches!(scenario.team, TeamSelection::Solo));
        let (_, scenario) = damage_request(
            "1102 2 队伍=守岸人(链=2,谐振=5,领域=关,延奏=关,武器=无)+长离(角色增益=关,套装=隐世回光,声骸=6000060)",
        ).unwrap();
        let TeamSelection::Override(members) = scenario.team else {
            panic!("explicit members must not fall back to defaults")
        };
        assert_eq!(
            members
                .iter()
                .map(|member| member.role_id)
                .collect::<Vec<_>>(),
            [1505, 1205]
        );
        assert_eq!((members[0].chain, members[0].rank), (2, 5));
        assert_eq!(members[0].states["领域"], TeamStateValue::Bool(false));
        assert!(!members[0].outro);
        assert!(members[0].character_buff);
        assert_eq!(members[0].weapon, EquipmentChoice::Disabled);
        assert!(!members[1].character_buff);
        assert!(members[1].outro);
        assert_eq!(
            members[1].sonata,
            EquipmentChoice::Explicit("隐世回光".into())
        );
        assert_eq!(members[1].echo, EquipmentChoice::Explicit(6000060));
        for input in [
            "1102 6 队伍=",
            "1102 6 队伍=单人 队伍=默认",
            "1102 6 队伍=守岸人+长离+1505",
            "1102 6 队伍=守岸人+",
            "1102 6 队伍=守岸人()",
            "1102 6 队伍=守岸人(链=1",
            "1102 6 队伍=守岸人(链=1,链=2)",
            "1102 6 队伍=守岸人(领域=false)",
            "1102 6 队伍=守岸人(武器=0)",
            "1102 6 队伍=守岸人(声骸=NaN)",
            "1102 6 队伍=守岸人(领域=开,未知=开)",
        ] {
            assert!(damage_request(input).is_err(), "{input}");
        }
    }

    #[test]
    fn legacy_damage_triggers_use_display_sequence_and_do_not_take_a_numeric_uid_override() {
        let all = commands(
            Arc::new(std::sync::Mutex::new(None)),
            Arc::new(std::sync::Mutex::new(None)),
            Arc::new(std::sync::Mutex::new(None)),
        );
        let command = all
            .iter()
            .find(|command| command.name == LEGACY_DAMAGE_TRIGGER)
            .unwrap();
        let trigger = &command.to_triggers()[0];
        for (input, role, number) in [
            ("光主伤害", "光主", 1),
            ("光主伤害2", "光主", 2),
            ("1501伤害2 敌人等级=80 抗性=-10%", "1501", 2),
            ("散华伤害6 队伍=单人", "散华", 6),
        ] {
            let data = trigger
                .matches(&nuono_plugin_test::private_message(123, input))
                .unwrap();
            let (_, args) = action_args(PanelAction::LegacyDamage, &data);
            let (selected, scenario) = damage_request(&args).unwrap();
            assert_eq!(selected, role);
            assert_eq!(scenario.entry_number, number);
        }
    }
}
