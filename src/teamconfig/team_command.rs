//! 账号配队预设管理与轻量三人配队联合伤害指令：
//! - `ww配队` / `ww我的配队`：查看已保存的常用配队列表；
//! - `ww保存配队 <队名> <角色1> <角色2> [角色3]`：新增或更新常用配队；
//! - `ww删除配队 <队名>`：删除指定常用配队；
//! - `ww队伤 <队名或角色列表> [vs <队名或角色列表>]`：基于真实缓存面板计算单队联合伤害或双队横评。

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

use anyhow::{Result, anyhow};
use async_trait::async_trait;
use nuono_plugin::{
    Bot, Command, CommandHandler, Database, Event, ImageSource, MatchData, PermissionLevel,
    PluginTaskScope, TriggerType,
};

use super::{
    presets::SavedTeamStore,
    team_damage::{TeamMemberInput, calculate_team_damage, compare_teams},
    team_damage_card::{render_team_comparison_card, render_team_damage_card},
};
use crate::{
    catalog::{Catalog, CatalogKind},
    character_aliases::CharacterNameResolver,
    charinfo::{
        damage::{EnemyDefenseLevel, EnemyScenario},
        simulation::SimulationRequest,
    },
    database::WwRepository,
    graphics::CardRenderer,
    identity::{NativeOwner, ResolvedOwner},
    native_delivery::{NativeNotificationTarget, managed_delivery},
    utils::error_reply::{UserError, public_error_message_with_prefix, user_bail, user_ensure},
};

pub type TeamDamageServiceHandle = Arc<Mutex<Option<Arc<TeamDamageService>>>>;

/// 账号配队管理与配队伤害服务。
pub struct TeamDamageService {
    repository: WwRepository,
    presets: SavedTeamStore,
    names: Arc<CharacterNameResolver>,
    renderer: Arc<CardRenderer>,
    tasks: Arc<PluginTaskScope>,
}

/// 单名解析后的成员目标（候选角色 ID + 可选的手工模态锁定）。
struct ResolvedMemberSpec {
    candidates: Vec<u32>,
    mode_override: Option<String>,
}

/// 单侧配队目标的解析结果（队名 + 每位成员对应的解析目标）。
struct ResolvedSpec {
    label: String,
    members: Vec<ResolvedMemberSpec>,
}

impl TeamDamageService {
    pub fn new(
        db: Database,
        repository: WwRepository,
        names: Arc<CharacterNameResolver>,
        renderer: Arc<CardRenderer>,
        tasks: Arc<PluginTaskScope>,
    ) -> Arc<Self> {
        Arc::new(Self {
            repository,
            presets: SavedTeamStore::new(db),
            names,
            renderer,
            tasks,
        })
    }

    /// 列出当前账号保存的全部常用配队。
    pub async fn list_teams(&self, owner: &ResolvedOwner, prefix: &str) -> Result<String> {
        let book = self.presets.load(owner).await?;
        let catalog = self.renderer.catalog();
        if book.teams.is_empty() {
            return Ok(format!(
                "当前还没有保存常用配队。\n保存示例：{prefix}保存配队 今折守 今汐 折枝 守岸人\n直接算伤：{prefix}队伤 今汐 折枝 守岸人\n双队对比：{prefix}队伤 今折守 vs 今散维"
            ));
        }
        let mut lines = Vec::with_capacity(book.teams.len() + 3);
        lines.push(format!("已保存 {} 套常用配队：", book.teams.len()));
        for (idx, team) in book.teams.values().enumerate() {
            let names: Vec<String> = team
                .member_ids
                .iter()
                .map(|id| role_display_name(&catalog, *id))
                .collect();
            lines.push(format!("{}. {}：{}", idx + 1, team.name, names.join(" · ")));
        }
        lines.push(format!(
            "用法：{prefix}队伤 <队名>  |  {prefix}队伤 <队A> vs <队B>  |  {prefix}删除配队 <队名>"
        ));
        Ok(lines.join("\n"))
    }

    /// 保存或更新一套常用配队。
    pub async fn save_team(
        &self,
        owner: &ResolvedOwner,
        raw_args: &str,
        prefix: &str,
    ) -> Result<String> {
        let tokens = split_tokens(raw_args);
        user_ensure!(
            (3..=4).contains(&tokens.len()),
            "用法：{prefix}保存配队 <队名> <角色1> <角色2> [角色3]\n示例：{prefix}保存配队 今折守 今汐 折枝 守岸人"
        );
        let team_name = tokens[0];
        let member_tokens = &tokens[1..];
        let candidates = self.resolve_role_candidates(member_tokens).await?;
        let preferred_cached = self.cached_rover_ids(owner).await;
        let catalog = self.renderer.catalog();

        let mut member_ids = Vec::with_capacity(candidates.len());
        let mut seen = BTreeSet::new();
        for ids in candidates {
            let chosen = pick_canonical_role_id(&ids, &preferred_cached)?;
            user_ensure!(seen.insert(chosen), "同一配队不能包含重复角色");
            member_ids.push(chosen);
        }
        let (saved, existed) = self.presets.upsert(owner, team_name, member_ids).await?;
        let display: Vec<String> = saved
            .member_ids
            .iter()
            .map(|id| role_display_name(&catalog, *id))
            .collect();
        let verb = if existed { "已更新" } else { "已保存" };
        Ok(format!(
            "{verb}配队「{}」：{}\n发送 {prefix}队伤 {} 即可按当前缓存面板计算联合伤害。",
            saved.name,
            display.join(" · "),
            saved.name
        ))
    }

    /// 删除一套已保存的配队。
    pub async fn delete_team(&self, owner: &ResolvedOwner, raw_args: &str) -> Result<String> {
        let name = raw_args.trim();
        user_ensure!(!name.is_empty(), "用法：ww删除配队 <队名>");
        match self.presets.remove(owner, name).await? {
            Some(removed) => Ok(format!("已删除配队「{}」。", removed.name)),
            None => Ok(format!("未找到名为「{name}」的已保存配队。")),
        }
    }

    /// 计算并渲染单队联合伤害或双队横向对比卡片。
    async fn calculate_and_render(
        &self,
        owner: &ResolvedOwner,
        raw_args: &str,
        prefix: &str,
    ) -> Result<Vec<u8>> {
        let trimmed = raw_args.trim();
        if trimmed.is_empty() {
            let book = self.presets.load(owner).await?;
            let saved_hint = if book.teams.is_empty() {
                String::new()
            } else {
                let names: Vec<&str> = book.teams.keys().take(5).map(String::as_str).collect();
                format!("\n已保存配队：{}", names.join("、"))
            };
            user_bail!(
                "用法：\n• {prefix}队伤 今汐 折枝 守岸人 [100级] [防御3级]\n• {prefix}队伤 心(同奏) 锁暝 守岸人 vs 心(电磁) 雷主 穗穗\n• {prefix}队伤 <已保存队名> [防御=3级]\n• {prefix}队伤 <队A> vs <队B> [100级] [防御3级]{saved_hint}"
            );
        }

        let binding = self
            .repository
            .default_binding(owner)
            .await?
            .ok_or_else(|| {
                UserError(format!(
                    "当前账号还没有绑定鸣潮 UID，请先使用 {prefix}登录 或 {prefix}绑定。"
                ))
            })?;

        let (team_expr, enemy) = extract_enemy_options(trimmed)?;
        let (left_raw, right_raw) = split_comparison(&team_expr)?;
        let left_spec = self.resolve_team_spec(owner, left_raw).await?;
        let right_spec = match right_raw {
            Some(rhs) => Some(self.resolve_team_spec(owner, rhs).await?),
            None => None,
        };

        let mut query_ids = BTreeSet::new();
        for member in &left_spec.members {
            query_ids.extend(member.candidates.iter().copied());
        }
        if let Some(rhs) = &right_spec {
            for member in &rhs.members {
                query_ids.extend(member.candidates.iter().copied());
            }
        }
        let all_ids: Vec<u32> = query_ids.into_iter().collect();
        let cached_entries = self
            .repository
            .cached_characters(owner, &binding, &all_ids)
            .await?;
        let cached_map: BTreeMap<u32, crate::charinfo::model::CharacterDetail> = cached_entries
            .into_iter()
            .filter_map(|entry| {
                entry
                    .snapshot
                    .map(|snap| (entry.summary.role_id, snap.detail))
            })
            .collect();

        // 从同一份热重载快照读取目录、伤害与队友规则，保证跨档案一致性。
        let snap = self.renderer.runtime_data().snapshot();
        let catalog = snap.catalog.clone();
        let damage = snap.damage.clone();
        let archive = snap.team_config.clone();

        let left_inputs = build_member_inputs(&left_spec.members, &cached_map, &catalog)?;
        let left_label = format_team_label(&left_spec.label, &left_inputs);
        let right_inputs_and_label = match &right_spec {
            Some(rhs) => {
                let inputs = build_member_inputs(&rhs.members, &cached_map, &catalog)?;
                let lbl = format_team_label(&rhs.label, &inputs);
                Some((lbl, inputs))
            }
            None => None,
        };

        // 汇总角色头像列表并并行预加载。
        let mut role_pairs: Vec<(u32, String)> = left_inputs
            .iter()
            .map(|s| (s.role_id(), s.role_name().to_owned()))
            .collect();
        if let Some((_, rhs_inputs)) = &right_inputs_and_label {
            role_pairs.extend(
                rhs_inputs
                    .iter()
                    .map(|s| (s.role_id(), s.role_name().to_owned())),
            );
        }
        let avatars = self.renderer.load_team_avatars(&role_pairs).await;
        let output_settings = self.renderer.image_output_settings().await?;
        let uid = binding.game_uid.clone();

        match right_inputs_and_label {
            None => {
                self.tasks
                    .render("team-damage-single", move || {
                        let report = calculate_team_damage(
                            &damage,
                            &archive,
                            &catalog,
                            left_label,
                            &left_inputs,
                            enemy,
                        )?;
                        render_team_damage_card(&uid, &report, &avatars, &output_settings)
                    })
                    .await
            }
            Some((right_label, right_inputs)) => {
                self.tasks
                    .render("team-damage-compare", move || {
                        let left = calculate_team_damage(
                            &damage,
                            &archive,
                            &catalog,
                            left_label,
                            &left_inputs,
                            enemy,
                        )?;
                        let right = calculate_team_damage(
                            &damage,
                            &archive,
                            &catalog,
                            right_label,
                            &right_inputs,
                            enemy,
                        )?;
                        let comparison = compare_teams(left, right);
                        render_team_comparison_card(&uid, &comparison, &avatars, &output_settings)
                    })
                    .await
            }
        }
    }

    async fn resolve_team_spec(&self, owner: &ResolvedOwner, raw: &str) -> Result<ResolvedSpec> {
        let trimmed = raw.trim();
        user_ensure!(!trimmed.is_empty(), "请填写配队名称或 2–3 名角色名");
        if let Some(saved) = self.presets.find(owner, trimmed).await? {
            return Ok(ResolvedSpec {
                label: saved.name,
                members: saved
                    .member_ids
                    .into_iter()
                    .map(|id| ResolvedMemberSpec {
                        candidates: expand_rover_sibling_ids(id),
                        mode_override: None,
                    })
                    .collect(),
            });
        }
        let tokens = split_tokens(trimmed);
        user_ensure!(
            (2..=3).contains(&tokens.len()),
            "未找到已保存配队「{trimmed}」；若直接输入角色，请提供 2 到 3 名角色名（用空格或顿号隔开）"
        );
        let members = self.resolve_member_specs(&tokens).await?;
        Ok(ResolvedSpec {
            label: String::new(),
            members,
        })
    }

    async fn resolve_member_specs(&self, tokens: &[&str]) -> Result<Vec<ResolvedMemberSpec>> {
        let mut out = Vec::with_capacity(tokens.len());
        for token in tokens {
            // 若词元本身就能直接匹配角色名/别名（例如带括号别名），优先原样解析；否则再拆分 `角色(模态)`。
            if let Ok(ids) = self.names.resolve(token).await
                && !ids.is_empty()
            {
                out.push(ResolvedMemberSpec {
                    candidates: ids,
                    mode_override: None,
                });
                continue;
            }
            let (base_name, mode_override) = split_member_mode_suffix(token)?;
            let ids = self.names.resolve(base_name).await.map_err(|_| {
                UserError(format!(
                    "未能识别角色「{base_name}」，请检查角色名、别名或直接使用角色 ID"
                ))
            })?;
            user_ensure!(!ids.is_empty(), "未能识别角色「{base_name}」");
            out.push(ResolvedMemberSpec {
                candidates: ids,
                mode_override,
            });
        }
        Ok(out)
    }

    async fn resolve_role_candidates(&self, tokens: &[&str]) -> Result<Vec<Vec<u32>>> {
        let mut out = Vec::with_capacity(tokens.len());
        for token in tokens {
            let ids = self.names.resolve(token).await.map_err(|_| {
                crate::utils::error_reply::UserError(format!(
                    "未能识别角色「{token}」，请检查角色名、别名或直接使用角色 ID"
                ))
            })?;
            user_ensure!(!ids.is_empty(), "未能识别角色「{token}」");
            out.push(ids);
        }
        Ok(out)
    }

    async fn cached_rover_ids(&self, owner: &ResolvedOwner) -> BTreeSet<u32> {
        let rover_ids = [1309, 1310, 1406, 1408, 1501, 1502, 1604, 1605];
        let Ok(Some(binding)) = self.repository.default_binding(owner).await else {
            return BTreeSet::new();
        };
        let Ok(entries) = self
            .repository
            .cached_characters(owner, &binding, &rover_ids)
            .await
        else {
            return BTreeSet::new();
        };
        entries
            .into_iter()
            .filter(|e| e.snapshot.is_some())
            .map(|e| e.summary.role_id)
            .collect()
    }

    async fn send_text(
        &self,
        bot: Bot,
        target: NativeNotificationTarget,
        message: String,
    ) -> Result<()> {
        managed_delivery(
            &self.tasks,
            "team-damage-text",
            async move {
                bot.send_native_routed_notify(&target.route, &target.target, message)
                    .await?;
                Ok(())
            },
            None,
        )
        .await
    }

    async fn send_image(
        &self,
        bot: Bot,
        target: NativeNotificationTarget,
        bytes: Vec<u8>,
    ) -> Result<()> {
        managed_delivery(
            &self.tasks,
            "team-damage-image",
            async move {
                let segment = ImageSource::bytes(bytes).into_native_segment().await?;
                bot.send_native_routed_notify(&target.route, &target.target, vec![segment])
                    .await?;
                Ok(())
            },
            None,
        )
        .await
    }
}

#[derive(Clone, Copy)]
enum TeamAction {
    List,
    Save,
    Delete,
    Damage,
}

struct TeamActionHandler {
    service: TeamDamageServiceHandle,
    action: TeamAction,
}

#[async_trait]
impl CommandHandler for TeamActionHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let target = NativeNotificationTarget::from_event(event)?;
        let prefix = event.command_prefix();
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("配队伤害服务尚未初始化或已停用"))?;

        let owner_res = async {
            let native = NativeOwner::from_event(event)?;
            service.repository.resolve_owner(&native).await
        }
        .await;

        let outcome: Result<()> = match owner_res {
            Err(err) => Err(err),
            Ok(owner) => match self.action {
                TeamAction::List => match service.list_teams(&owner, prefix).await {
                    Ok(reply) => service.send_text(bot.clone(), target.clone(), reply).await,
                    Err(err) => Err(err),
                },
                TeamAction::Save => match service.save_team(&owner, &data.args, prefix).await {
                    Ok(reply) => service.send_text(bot.clone(), target.clone(), reply).await,
                    Err(err) => Err(err),
                },
                TeamAction::Delete => match service.delete_team(&owner, &data.args).await {
                    Ok(reply) => service.send_text(bot.clone(), target.clone(), reply).await,
                    Err(err) => Err(err),
                },
                TeamAction::Damage => match service
                    .calculate_and_render(&owner, &data.args, prefix)
                    .await
                {
                    Ok(bytes) => service.send_image(bot.clone(), target.clone(), bytes).await,
                    Err(err) => Err(err),
                },
            },
        };

        if let Err(error) = outcome {
            let message = public_error_message_with_prefix(&error, prefix).unwrap_or_else(|| {
                tracing::warn!("配队或队伤指令执行失败: {error:#}");
                "配队计算暂未完成，请稍后重试。".into()
            });
            service.send_text(bot.clone(), target, message).await?;
        }
        Ok(())
    }
}

/// 注册常用配队管理与三人配队联合伤害指令。
pub fn commands(service: TeamDamageServiceHandle) -> Vec<Command> {
    vec![
        Command::new(
            "配队",
            Arc::new(TeamActionHandler {
                service: service.clone(),
                action: TeamAction::List,
            }),
        )
        .display_name("我的常用配队")
        .alias("我的配队")
        .match_type(TriggerType::FullMatch)
        .priority(12)
        .block(true)
        .usage("ww配队 / ww保存配队")
        .description("查看当前账号已保存的常用配队列表")
        .permission(PermissionLevel::Everyone),
        Command::new(
            "保存配队",
            Arc::new(TeamActionHandler {
                service: service.clone(),
                action: TeamAction::Save,
            }),
        )
        .aliases(["设置配队", "新建配队"])
        .match_type(TriggerType::Prefix)
        .priority(12)
        .block(true)
        .usage("ww保存配队 <队名> <角色1> <角色2> [角色3]")
        .description("保存或更新一套 2–3 人常用配队预设（最多 16 套）")
        .hide_from_help()
        .permission(PermissionLevel::Everyone),
        Command::new(
            "删除配队",
            Arc::new(TeamActionHandler {
                service: service.clone(),
                action: TeamAction::Delete,
            }),
        )
        .alias("移除配队")
        .match_type(TriggerType::Prefix)
        .priority(12)
        .block(true)
        .usage("ww删除配队 <队名>")
        .description("删除指定名称的已保存配队预设")
        .hide_from_help()
        .permission(PermissionLevel::Everyone),
        Command::new(
            "队伤",
            Arc::new(TeamActionHandler {
                service,
                action: TeamAction::Damage,
            }),
        )
        .display_name("配队联合伤害")
        .alias("配队伤害")
        .match_type(TriggerType::Prefix)
        .priority(12)
        .block(true)
        .usage("ww队伤 <队名或角色>")
        .description("基于当前缓存面板估算 2–3 人配队联合伤害，支持双模态自动择优/括号锁定、两队 vs 对比及敌人防御等级设定")
        .permission(PermissionLevel::Everyone),
    ]
}

fn split_tokens(input: &str) -> Vec<&str> {
    input
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | '、' | '+'))
        .filter(|s| !s.is_empty())
        .collect()
}

fn parse_compact_enemy_level(token: &str) -> Option<u32> {
    let body = ["敌人", "怪物", "怪"]
        .into_iter()
        .find_map(|prefix| token.strip_prefix(prefix))
        .unwrap_or(token);
    let digits = body.strip_suffix('级')?;
    if !digits.is_empty() && digits.len() <= 3 && digits.bytes().all(|b| b.is_ascii_digit()) {
        digits.parse().ok()
    } else {
        None
    }
}

fn parse_compact_enemy_resistance(token: &str) -> Option<f64> {
    let body = token
        .strip_prefix("抗性")
        .or_else(|| token.strip_prefix('抗'))?;
    let body = body.strip_suffix('%').unwrap_or(body);
    if body.is_empty() {
        return None;
    }
    let unsigned = body.strip_prefix(['+', '-']).unwrap_or(body);
    if !unsigned.bytes().next().is_some_and(|b| b.is_ascii_digit()) {
        return None;
    }
    let val = body.parse::<f64>().ok()?;
    val.is_finite().then_some(val * 0.01)
}

/// 从 `ww队伤` 原始参数中提取敌人条件参数（等级、抗性、1～3 级防御），
/// 返回剩余配队文本及统一作用于单队/双队对比的 [`EnemyScenario`]。
pub(crate) fn extract_enemy_options(input: &str) -> Result<(String, EnemyScenario)> {
    user_ensure!(input.len() <= 512, "配队参数过长");
    user_ensure!(
        !input.chars().any(|c| c.is_control() && !c.is_whitespace()),
        "配队参数包含非法控制字符"
    );

    let mut enemy = EnemyScenario::default();
    let mut level_seen = false;
    let mut res_seen = false;
    let mut def_seen = false;
    let mut kept = Vec::new();

    for token in input.split_whitespace() {
        // 1. 兼容与面板模拟一致的 `换怪...` / `换敌人...` 或省略 `换` 的 `怪100级防御3级`
        let enemy_clause = if [
            "换敌人信息",
            "换怪物信息",
            "换敌人",
            "换怪物",
            "换环境",
            "换怪",
        ]
        .into_iter()
        .any(|prefix| token.starts_with(prefix))
        {
            Some(token.to_owned())
        } else if ["敌人信息", "怪物信息", "敌人", "怪物", "怪"]
            .into_iter()
            .any(|prefix| token.starts_with(prefix))
            && SimulationRequest::parse(&format!("换{token}")).is_ok()
        {
            Some(format!("换{token}"))
        } else {
            None
        };
        if let Some(clause) = enemy_clause {
            let plan =
                SimulationRequest::parse(&clause).map_err(|err| UserError(err.to_string()))?;
            if let Some(lv) = plan.enemy_level {
                user_ensure!(!level_seen, "敌人等级不能重复指定");
                level_seen = true;
                enemy.level = lv;
            }
            if let Some(res) = plan.enemy_resistance {
                user_ensure!(!res_seen, "敌人抗性不能重复指定");
                res_seen = true;
                enemy.resistance = res;
            }
            if let Some(def) = plan.enemy_defense_level {
                user_ensure!(!def_seen, "敌人防御级别不能重复指定");
                def_seen = true;
                enemy.defense_level = def;
            }
            continue;
        }

        // 2. 支持显式 `键=值` 参数（如 `敌人等级=100`、`抗性=10%`、`防御=3级`）
        if let Some((key, value)) = token.split_once('=') {
            match key {
                "敌人等级" | "怪等级" | "等级" => {
                    user_ensure!(!level_seen, "敌人等级不能重复指定");
                    level_seen = true;
                    enemy.level = value
                        .trim_end_matches('级')
                        .parse()
                        .map_err(|_| UserError("敌人等级须为整数".into()))?;
                }
                "抗性" | "敌人抗性" => {
                    user_ensure!(!res_seen, "敌人抗性不能重复指定");
                    res_seen = true;
                    let points: f64 = value
                        .strip_suffix('%')
                        .ok_or_else(|| UserError("抗性需要百分比单位，例如 抗性=10%".into()))?
                        .parse()
                        .map_err(|_| UserError("抗性百分比无效".into()))?;
                    user_ensure!(points.is_finite(), "抗性必须为有限数值");
                    enemy.resistance = points * 0.01;
                }
                "防御" | "防御等级" | "防御级别" | "敌人防御" | "敌防" => {
                    user_ensure!(!def_seen, "敌人防御级别不能重复指定");
                    def_seen = true;
                    enemy.defense_level = EnemyDefenseLevel::parse(value)
                        .map_err(|err| UserError(err.to_string()))?;
                }
                _ => user_bail!("未知队伤参数：{key}；支持 敌人等级=100、抗性=10%、防御=3级"),
            }
            continue;
        }

        // 3. 支持自然紧凑词元（如 `100级`、`抗10%`、`防御3级`、`3级防`、`高防`）
        if let Some(lv) = parse_compact_enemy_level(token) {
            user_ensure!(!level_seen, "敌人等级不能重复指定");
            level_seen = true;
            enemy.level = lv;
            continue;
        }
        if let Some(res) = parse_compact_enemy_resistance(token) {
            user_ensure!(!res_seen, "敌人抗性不能重复指定");
            res_seen = true;
            enemy.resistance = res;
            continue;
        }
        if token.contains('防')
            && let Ok(def) = EnemyDefenseLevel::parse(token)
        {
            user_ensure!(!def_seen, "敌人防御级别不能重复指定");
            def_seen = true;
            enemy.defense_level = def;
            continue;
        }

        kept.push(token);
    }

    enemy.validate().map_err(|err| UserError(err.to_string()))?;
    let remaining = kept.join(" ");
    user_ensure!(!remaining.is_empty(), "请填写配队名称或 2–3 名角色名");
    Ok((remaining, enemy))
}

/// 按独立分隔词 `vs` / `VS` / `对比` 将参数拆分为单队或双队比较输入。
pub(crate) fn split_comparison(input: &str) -> Result<(&str, Option<&str>)> {
    let trimmed = input.trim();
    user_ensure!(trimmed.len() <= 512, "配队参数过长");
    user_ensure!(
        !trimmed
            .chars()
            .any(|c| c.is_control() && !c.is_whitespace()),
        "配队参数包含非法控制字符"
    );
    let mut split_pos: Option<(usize, usize)> = None;
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let rest = &trimmed[i..];
        let matched_len = if rest.get(..2).is_some_and(|s| s.eq_ignore_ascii_case("vs")) {
            Some(2)
        } else if rest.starts_with("对比") {
            Some("对比".len())
        } else {
            None
        };
        if let Some(mlen) = matched_len {
            let before_ok = i > 0
                && trimmed[..i]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_whitespace);
            let after_idx = i + mlen;
            let after_ok = after_idx < trimmed.len()
                && trimmed[after_idx..]
                    .chars()
                    .next()
                    .is_some_and(char::is_whitespace);
            if before_ok && after_ok {
                user_ensure!(split_pos.is_none(), "仅支持两支配队同时对比（最多一个 vs）");
                split_pos = Some((i, after_idx));
                i = after_idx;
                continue;
            }
        }
        let ch_len = rest.chars().next().map_or(1, char::len_utf8);
        i += ch_len;
    }

    match split_pos {
        None => Ok((trimmed, None)),
        Some((start, end)) => {
            let left = trimmed[..start].trim();
            let right = trimmed[end..].trim();
            user_ensure!(
                !left.is_empty() && !right.is_empty(),
                "vs 两侧都须填写队名或角色列表"
            );
            Ok((left, Some(right)))
        }
    }
}

fn expand_rover_sibling_ids(id: u32) -> Vec<u32> {
    match id {
        1309 | 1310 => vec![1309, 1310],
        1406 | 1408 => vec![1406, 1408],
        1501 | 1502 => vec![1501, 1502],
        1604 | 1605 => vec![1604, 1605],
        other => vec![other],
    }
}

fn pick_canonical_role_id(candidates: &[u32], cached_rovers: &BTreeSet<u32>) -> Result<u32> {
    if let [only] = candidates {
        return Ok(*only);
    }
    if let Some(&cached) = candidates.iter().find(|id| cached_rovers.contains(id)) {
        return Ok(cached);
    }
    match candidates {
        [1309, 1310] => Ok(1309),
        [1406, 1408] => Ok(1406),
        [1501, 1502] => Ok(1501),
        [1604, 1605] => Ok(1604),
        _ => user_bail!("角色名称匹配到多个角色，请使用更明确的角色名或 ID"),
    }
}

/// 拆分成员词元末尾可选的 `(模态)` 或 `（模态）` 后缀。
pub(crate) fn split_member_mode_suffix(token: &str) -> Result<(&str, Option<String>)> {
    let trimmed = token.trim();
    let split_pair = if let Some(body) = trimmed.strip_suffix(')') {
        body.rsplit_once('(')
    } else if let Some(body) = trimmed.strip_suffix('）') {
        body.rsplit_once('（')
    } else {
        None
    };

    let Some((base, mode)) = split_pair else {
        return Ok((trimmed, None));
    };
    let base = base.trim();
    let mode = mode.trim();
    user_ensure!(
        !base.is_empty(),
        "成员参数「{trimmed}」缺少角色名称，例如 心(电磁)"
    );
    user_ensure!(
        !mode.is_empty(),
        "角色「{base}」的模态括号内不能为空，例如 {base}(电磁) 或 {base}(同奏)"
    );
    Ok((base, Some(mode.to_owned())))
}

fn build_member_inputs(
    member_specs: &[ResolvedMemberSpec],
    cached_map: &BTreeMap<u32, crate::charinfo::model::CharacterDetail>,
    catalog: &Catalog,
) -> Result<Vec<TeamMemberInput>> {
    let mut inputs = Vec::with_capacity(member_specs.len());
    let mut seen = BTreeSet::new();
    for spec in member_specs {
        let mut input =
            if let Some(detail) = spec.candidates.iter().find_map(|id| cached_map.get(id)) {
                user_ensure!(seen.insert(detail.role.role_id), "同一配队不能包含重复角色");
                TeamMemberInput::cached(detail.clone())
            } else {
                let role_id = pick_canonical_role_id(&spec.candidates, &BTreeSet::new())?;
                user_ensure!(seen.insert(role_id), "同一配队不能包含重复角色");
                let role_name = role_display_name(catalog, role_id);
                let attribute_id = role_attribute_id(catalog, role_id);
                TeamMemberInput::unowned(role_id, role_name, attribute_id)
            };
        if let Some(mode) = &spec.mode_override {
            input = input.with_mode(mode.clone());
        }
        inputs.push(input);
    }
    Ok(inputs)
}

fn format_team_label(explicit: &str, inputs: &[TeamMemberInput]) -> String {
    if !explicit.is_empty() {
        return explicit.to_owned();
    }
    inputs
        .iter()
        .map(|input| match &input.mode_override {
            Some(mode) => format!("{}({mode})", input.role_name()),
            None => input.role_name().to_owned(),
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn role_display_name(catalog: &Catalog, role_id: u32) -> String {
    catalog
        .entry_for(CatalogKind::Character, role_id)
        .map(|entry| entry.name.clone())
        .unwrap_or_else(|| format!("角色#{role_id}"))
}

fn role_attribute_id(catalog: &Catalog, role_id: u32) -> u32 {
    catalog
        .entry_for(CatalogKind::Character, role_id)
        .and_then(|entry| entry.data.get("attributeId").and_then(|v| v.as_u64()))
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_comparison_handles_single_vs_and_chinese_keyword() {
        assert_eq!(
            split_comparison("今汐 折枝 守岸人").unwrap(),
            ("今汐 折枝 守岸人", None)
        );
        assert_eq!(
            split_comparison("今折守 vs 今散维").unwrap(),
            ("今折守", Some("今散维"))
        );
        assert_eq!(
            split_comparison("今汐 折枝 守岸人 VS 今汐 散华 维里奈").unwrap(),
            ("今汐 折枝 守岸人", Some("今汐 散华 维里奈"))
        );
        assert_eq!(
            split_comparison("今折守 对比 今散维").unwrap(),
            ("今折守", Some("今散维"))
        );
        assert!(split_comparison("队A vs 队B vs 队C").is_err());
    }

    #[test]
    fn extract_enemy_options_parses_defense_tiers_without_corrupting_teams_or_role_ids() {
        let (rest, enemy) = extract_enemy_options("今汐 折枝 守岸人 100级 防御3级").unwrap();
        assert_eq!(rest, "今汐 折枝 守岸人");
        assert_eq!(enemy.level, 100);
        assert_eq!(enemy.defense_level, EnemyDefenseLevel::Elevated);

        let (rest, enemy) =
            extract_enemy_options("今折守 vs 今散维 敌人等级=100 抗性=20% 防御=提高").unwrap();
        assert_eq!(rest, "今折守 vs 今散维");
        assert_eq!(enemy.level, 100);
        assert!((enemy.resistance - 0.2).abs() < 1e-9);
        assert_eq!(enemy.defense_level, EnemyDefenseLevel::Elevated);

        // 数字角色 ID 不得被误判为敌人等级或防御级别
        let (rest, enemy) = extract_enemy_options("1304 1105 1505 高防 抗-10%").unwrap();
        assert_eq!(rest, "1304 1105 1505");
        assert_eq!(enemy.level, 90);
        assert!((enemy.resistance + 0.1).abs() < 1e-9);
        assert_eq!(enemy.defense_level, EnemyDefenseLevel::Elevated);

        let (rest, enemy) = extract_enemy_options("今折守 换怪100级抗10防御1级").unwrap();
        assert_eq!(rest, "今折守");
        assert_eq!(enemy.level, 100);
        assert_eq!(enemy.defense_level, EnemyDefenseLevel::Reduced);

        let (rest, enemy) = extract_enemy_options("今折守 怪100级3级防").unwrap();
        assert_eq!(rest, "今折守");
        assert_eq!(enemy.level, 100);
        assert_eq!(enemy.defense_level, EnemyDefenseLevel::Elevated);

        assert!(extract_enemy_options("今折守 防御3级 高防").is_err());
        assert!(extract_enemy_options("今折守 防御=4级").is_err());
        assert!(extract_enemy_options("今折守 未知=1").is_err());
        assert!(extract_enemy_options("100级 防御3级").is_err());
    }

    #[test]
    fn split_member_mode_suffix_handles_ascii_and_fullwidth_parens() {
        assert_eq!(
            split_member_mode_suffix("心(电磁)").unwrap(),
            ("心", Some("电磁".into()))
        );
        assert_eq!(
            split_member_mode_suffix("心（同奏）").unwrap(),
            ("心", Some("同奏".into()))
        );
        assert_eq!(split_member_mode_suffix("锁暝").unwrap(), ("锁暝", None));
        assert!(split_member_mode_suffix("心()").is_err());
        assert!(split_member_mode_suffix("(电磁)").is_err());

        // 与敌人参数和 vs 对比组合时不互相干扰
        let (rest, enemy) =
            extract_enemy_options("心(电磁) 锁暝 守岸人 vs 心(同奏) 锁暝 守岸人 100级 防御3级")
                .unwrap();
        assert_eq!(enemy.level, 100);
        assert_eq!(enemy.defense_level, EnemyDefenseLevel::Elevated);
        let (left, right) = split_comparison(&rest).unwrap();
        assert_eq!(left, "心(电磁) 锁暝 守岸人");
        assert_eq!(right, Some("心(同奏) 锁暝 守岸人"));
    }
}
