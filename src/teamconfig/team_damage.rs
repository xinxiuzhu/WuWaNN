//! 轻量三人配队联合伤害与多队横评计算引擎。
//!
//! 设计原则：
//! - 基于玩家当前已缓存的真实角色面板（真实共鸣链、真实武器与谐振阶、真实合鸣套装与首位声骸），
//!   让队内各成员通过统一 [`DamageArchive`] 引擎互加真实增益；
//! - 对每位已缓存成员分别执行「单人基准」与「入队满增益」两次结算，测算增伤幅度与队内伤害占比；
//! - 治疗/护盾定位角色不混入队伍总伤害，单独标示其治疗/护盾量及对输出位的辅助贡献；
//! - 尚未缓存面板的成员可按 0 链 1 阶默认队友配装参与增益，并明确标记来源，不编造其个人伤害。

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;

use crate::{
    catalog::{Catalog, CatalogKind},
    charinfo::{
        damage::{
            BattleOutcome, BattleScenario, DamageArchive, EnemyScenario, EquipmentChoice,
            TeamConfigurationSupport, TeamMember, TeamSelection, TeamStateValue,
            schema::{EntryRule, Expr},
        },
        model::CharacterDetail,
    },
    teamconfig::{TeamConfigArchive, model::SourceState},
    utils::error_reply::{UserError, user_bail, user_ensure},
};

/// 单名配队成员的面板输入来源。
#[derive(Clone, Debug)]
pub enum MemberPanelSource {
    /// 玩家当前缓存的真实角色面板。
    Cached(Box<CharacterDetail>),
    /// 玩家尚未缓存该角色面板，仅以 0 链 1 阶默认配装作为队友提供增益。
    UnownedDefault {
        role_id: u32,
        role_name: String,
        attribute_id: u32,
    },
}

impl MemberPanelSource {
    #[must_use]
    pub fn role_id(&self) -> u32 {
        match self {
            Self::Cached(detail) => detail.role.role_id,
            Self::UnownedDefault { role_id, .. } => *role_id,
        }
    }

    #[must_use]
    pub fn role_name(&self) -> &str {
        match self {
            Self::Cached(detail) => &detail.role.role_name,
            Self::UnownedDefault { role_name, .. } => role_name,
        }
    }

    #[must_use]
    pub fn is_cached(&self) -> bool {
        matches!(self, Self::Cached(_))
    }
}

/// 单名配队成员的计算输入（面板来源 + 可选的手工模态锁定）。
#[derive(Clone, Debug)]
pub struct TeamMemberInput {
    pub source: MemberPanelSource,
    /// 可选的手工锁定模态/效应（例如 `心(电磁)`、`心(同奏)`、`爱弥斯(聚爆)`、`菲比(告解)`）。
    pub mode_override: Option<String>,
}

impl TeamMemberInput {
    /// 从已缓存的真实角色面板构造默认自动择优成员输入。
    #[must_use]
    pub fn cached(detail: CharacterDetail) -> Self {
        Self {
            source: MemberPanelSource::Cached(Box::new(detail)),
            mode_override: None,
        }
    }

    /// 构造未缓存面板的 0 链 1 阶默认队友输入。
    #[must_use]
    pub fn unowned(role_id: u32, role_name: impl Into<String>, attribute_id: u32) -> Self {
        Self {
            source: MemberPanelSource::UnownedDefault {
                role_id,
                role_name: role_name.into(),
                attribute_id,
            },
            mode_override: None,
        }
    }

    /// 为当前成员附带手工模态锁定。
    #[must_use]
    pub fn with_mode(mut self, mode: impl Into<String>) -> Self {
        self.mode_override = Some(mode.into());
        self
    }

    #[must_use]
    pub fn role_id(&self) -> u32 {
        self.source.role_id()
    }

    #[must_use]
    pub fn role_name(&self) -> &str {
        self.source.role_name()
    }

    #[must_use]
    pub fn is_cached(&self) -> bool {
        self.source.is_cached()
    }
}

/// 成员在本次配队结算中的双模态/效应选用状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemberModeSelection {
    /// 单模态角色，或未切换默认状态。
    Default,
    /// 引擎按当前配队联合期望伤害自动择优切换后的模态标签。
    Auto(String),
    /// 用户通过 `角色(模态)` 手工锁定的模态标签。
    Locked(String),
}

impl MemberModeSelection {
    #[must_use]
    pub fn label(&self) -> Option<&str> {
        match self {
            Self::Default => None,
            Self::Auto(s) | Self::Locked(s) => Some(s.as_str()),
        }
    }
}

/// 单名成员在队内的结算表现分类。
#[derive(Clone, Debug, PartialEq)]
pub enum MemberOutputKind {
    /// 伤害类基准招式（计入队伍总伤害与占比）。
    Damage {
        solo_crit: f64,
        solo_expected: f64,
        team_crit: f64,
        team_expected: f64,
        crit_rate: Option<f64>,
        /// 相对单人期望伤害的提升百分比（如 `68.4` 表示 `+68.4%`）。
        lift_pct: f64,
        /// 在队伍总期望伤害中的占比百分比（`0.0..=100.0`）。
        share_pct: f64,
    },
    /// 治疗类基准招式（独立展示，不计入总伤害）。
    Healing {
        solo_value: f64,
        team_value: f64,
        lift_pct: f64,
    },
    /// 护盾类基准招式（独立展示，不计入总伤害）。
    Shield {
        solo_value: f64,
        team_value: f64,
        lift_pct: f64,
    },
    /// 仅作为未缓存面板的默认辅助位参与团队增益。
    UnownedSupport,
    /// 当前面板或规则暂不支持结算。
    Unavailable(String),
}

/// 单名配队成员的完整结算报告。
#[derive(Clone, Debug)]
pub struct MemberDamageReport {
    pub role_id: u32,
    pub role_name: String,
    pub attribute_id: u32,
    pub cached: bool,
    pub level: Option<u32>,
    pub chain: u8,
    pub weapon_name: String,
    pub weapon_rank: u8,
    pub sonata_label: Option<String>,
    pub main_echo_name: Option<String>,
    pub entry_title: String,
    /// 本成员在双模态/多效应场景下实际采用的模态状态。
    pub mode_selection: MemberModeSelection,
    /// 本成员在队内实际吃到的有效队友增益来源名称列表。
    pub received_buff_from: Vec<String>,
    pub output: MemberOutputKind,
}

/// 单支 2–3 人配队的联合伤害估算报告。
#[derive(Clone, Debug)]
pub struct TeamDamageReport {
    pub label: String,
    pub enemy: EnemyScenario,
    pub members: Vec<MemberDamageReport>,
    pub total_solo_expected: f64,
    pub total_team_expected: f64,
    pub total_team_crit: f64,
    pub total_lift_pct: f64,
    pub dps_member_count: usize,
    pub unowned_count: usize,
    pub methodology_note: String,
}

/// 两支配队横评的胜负结论。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComparisonWinner {
    Left,
    Right,
    Tie,
}

/// 两支配队的并排伤害对比报告。
#[derive(Clone, Debug)]
pub struct TeamComparisonReport {
    pub left: TeamDamageReport,
    pub right: TeamDamageReport,
    pub expected_delta: f64,
    pub expected_delta_pct: f64,
    pub winner: ComparisonWinner,
}

/// 从真实缓存角色面板构造用于团队互加增益的 [`TeamMember`]（提取真实链数、武器阶数、有效合鸣与首位声骸）。
#[must_use]
pub fn teammate_from_detail(
    detail: &CharacterDetail,
    archive: &TeamConfigArchive,
    support: &TeamConfigurationSupport,
) -> TeamMember {
    let role_id = detail.role.role_id;
    let chain = resolved_chain(detail);
    let rank = detail.weapon_data.reson_level.unwrap_or(1).clamp(1, 5) as u8;

    let mut member = TeamMember::new(role_id, chain, rank);
    apply_default_states(&mut member, archive);

    // 1. 提取实际触发的合鸣套装（优先 5 件套，其次 3 件套）。
    member.sonata = match active_sonata_name(detail, support) {
        Some(name) => EquipmentChoice::Explicit(name),
        None => EquipmentChoice::Disabled,
    };

    // 2. 提取首位主声骸 ID。
    member.echo = match first_echo_id(detail) {
        Some(eid) => EquipmentChoice::Explicit(eid),
        None => EquipmentChoice::Disabled,
    };

    // 3. 提取实际武器：仅当该武器有队友增益或为其声明默认专武时显式传入，避免误触发专武 `_do_weapon`。
    let wid = detail.weapon_data.weapon.weapon_id;
    let declared_default_wid = archive
        .character(role_id)
        .and_then(|c| c.default_equipment.weapon.as_ref())
        .map(|w| w.id);
    if wid > 0 && (support.weapons.contains_key(&wid) || declared_default_wid == Some(wid)) {
        member.weapon = EquipmentChoice::Explicit(wid);
    } else {
        member.weapon = EquipmentChoice::Disabled;
    }

    member
}

/// 为尚未缓存面板的成员构造 0 链 1 阶默认配装队友。
#[must_use]
pub fn default_teammate(role_id: u32, archive: &TeamConfigArchive) -> TeamMember {
    let mut member = TeamMember::new(role_id, 0, 1);
    apply_default_states(&mut member, archive);
    member
}

/// 计算单支 2–3 人配队的联合基准伤害报告。
///
/// 对具备双模态/双效应条目或枚举队友模态的角色，未显式指定模态时会自动按当前队友组合遍历
/// 可选模态并选取队伍总期望伤害最高的一组；若用户通过 `角色(模态)` 显式锁定，则严格按锁定模态结算。
pub fn calculate_team_damage(
    damage: &DamageArchive,
    archive: &TeamConfigArchive,
    catalog: &Catalog,
    label: impl Into<String>,
    inputs: &[TeamMemberInput],
    enemy: EnemyScenario,
) -> Result<TeamDamageReport> {
    enemy.validate().map_err(|err| UserError(err.to_string()))?;
    user_ensure!(
        (2..=3).contains(&inputs.len()),
        "配队计算需要 2 到 3 名角色"
    );
    let mut seen_ids = BTreeSet::new();
    for input in inputs {
        user_ensure!(seen_ids.insert(input.role_id()), "同一配队不能包含重复角色");
    }
    user_ensure!(
        inputs.iter().any(TeamMemberInput::is_cached),
        "所选配队中尚未有已缓存的角色面板，请先执行 ww刷新全部面板 再计算队伤"
    );

    let support = damage.team_configuration_support();
    let base_profiles: Vec<TeamMember> = inputs
        .iter()
        .map(|input| match &input.source {
            MemberPanelSource::Cached(detail) => teammate_from_detail(detail, archive, &support),
            MemberPanelSource::UnownedDefault { role_id, .. } => {
                default_teammate(*role_id, archive)
            }
        })
        .collect();

    // 为每位成员构建可选模态集合（自动择优时包含全部合法双模态；手工锁定时收窄为单一选项并校验）。
    let mut options_per_member = Vec::with_capacity(inputs.len());
    for input in inputs {
        options_per_member.push(resolve_member_mode_options(damage, archive, input)?);
    }

    // 枚举全队模态组合（绝大多数配队仅 1–2 组，最多 12 组），选取联合期望伤害最优方案。
    let combinations = cartesian_mode_combinations(&options_per_member);
    let label_owned = label.into();
    let mut best: Option<(EvaluationScore, TeamDamageReport)> = None;

    for combo in combinations {
        let (score, report) = evaluate_team_with_modes(
            damage,
            archive,
            catalog,
            &support,
            &label_owned,
            inputs,
            &base_profiles,
            &combo,
            enemy,
        );
        let is_better = match &best {
            None => true,
            Some((best_score, _)) => score.is_strictly_better_than(best_score),
        };
        if is_better {
            best = Some((score, report));
        }
    }

    let (_, report) = best.expect("配队模态组合列表非空");
    Ok(report)
}

/// 模态枚举择优打分：优先比较总期望伤害，平票时依次比较总治疗/护盾量与默认模态命中数。
#[derive(Clone, Copy, Debug)]
struct EvaluationScore {
    total_team_expected: f64,
    total_support_value: f64,
    default_count: usize,
}

impl EvaluationScore {
    fn is_strictly_better_than(&self, other: &Self) -> bool {
        if (self.total_team_expected - other.total_team_expected).abs() > 1e-6 {
            return self.total_team_expected > other.total_team_expected;
        }
        if (self.total_support_value - other.total_support_value).abs() > 1e-6 {
            return self.total_support_value > other.total_support_value;
        }
        self.default_count > other.default_count
    }
}

/// 在给定全队模态方案下执行一次完整的三人联算。
#[allow(clippy::too_many_arguments)]
fn evaluate_team_with_modes(
    damage: &DamageArchive,
    archive: &TeamConfigArchive,
    catalog: &Catalog,
    support: &TeamConfigurationSupport,
    label: &str,
    inputs: &[TeamMemberInput],
    base_profiles: &[TeamMember],
    chosen: &[MemberModeOption],
    enemy: EnemyScenario,
) -> (EvaluationScore, TeamDamageReport) {
    // 基于各成员选定模态覆盖队友枚举状态（例如心的 `模态=同奏/电磁`、菲比的 `模式=告解/赦罪`）。
    let teammate_profiles: Vec<TeamMember> = base_profiles
        .iter()
        .zip(chosen.iter())
        .map(|(base, opt)| {
            let mut tm = base.clone();
            if let Some((key, value)) = &opt.teammate_state {
                tm.states
                    .insert(key.clone(), TeamStateValue::Choice(value.clone()));
            }
            tm
        })
        .collect();

    let mut members = Vec::with_capacity(inputs.len());
    let mut total_solo_expected = 0.0_f64;
    let mut total_team_expected = 0.0_f64;
    let mut total_team_crit = 0.0_f64;
    let mut total_support_value = 0.0_f64;
    let mut dps_member_count = 0usize;
    let mut unowned_count = 0usize;

    for (idx, (input, opt)) in inputs.iter().zip(chosen.iter()).enumerate() {
        let mode_selection = opt.report_selection();
        match &input.source {
            MemberPanelSource::UnownedDefault {
                role_id,
                role_name,
                attribute_id,
            } => {
                unowned_count += 1;
                let default_weapon = archive
                    .character(*role_id)
                    .and_then(|c| c.default_equipment.weapon.as_ref())
                    .and_then(|w| catalog.entry_for(CatalogKind::Weapon, w.id))
                    .map(|e| e.name.clone())
                    .unwrap_or_else(|| "默认配装".into());
                let default_sonata = archive
                    .character(*role_id)
                    .and_then(|c| c.default_equipment.sonata.clone());
                let default_echo = archive
                    .character(*role_id)
                    .and_then(|c| c.default_equipment.echo.clone());
                let entry_title = match mode_selection.label() {
                    Some(mode) => format!("未缓存面板 · 0+1默认辅助({mode})"),
                    None => "未缓存面板 · 仅按0+1提供增益".into(),
                };
                members.push(MemberDamageReport {
                    role_id: *role_id,
                    role_name: role_name.clone(),
                    attribute_id: *attribute_id,
                    cached: false,
                    level: None,
                    chain: 0,
                    weapon_name: default_weapon,
                    weapon_rank: 1,
                    sonata_label: default_sonata,
                    main_echo_name: default_echo,
                    entry_title,
                    mode_selection,
                    received_buff_from: Vec::new(),
                    output: MemberOutputKind::UnownedSupport,
                });
            }
            MemberPanelSource::Cached(detail) => {
                let role_id = detail.role.role_id;
                let entry_number = opt
                    .entry_number
                    .unwrap_or_else(|| damage.source_ranking_entry(role_id).unwrap_or(1));
                let others: Vec<TeamMember> = teammate_profiles
                    .iter()
                    .enumerate()
                    .filter(|&(j, _)| j != idx)
                    .map(|(_, tm)| tm.clone())
                    .collect();

                let solo_scenario = BattleScenario {
                    entry_number,
                    enemy,
                    team: TeamSelection::Solo,
                    ..Default::default()
                };
                let team_scenario = BattleScenario {
                    entry_number,
                    enemy,
                    team: TeamSelection::Override(others),
                    ..Default::default()
                };

                let solo_res = damage.calculate_outcome(detail, &solo_scenario);
                let team_res = damage.calculate_outcome(detail, &team_scenario);

                let (entry_title, received_buff_from, output) = match (solo_res, team_res) {
                    (Ok(solo_proj), Ok(team_proj)) => {
                        let mut title =
                            strip_teammate_preset_prefix(&outcome_title(&team_proj.outcome));
                        // 若该角色仅切换了队友模态且自身招式标题未包含该模态名，补充提示便于核对。
                        if let Some((_, val)) = &opt.teammate_state
                            && val != "自动"
                            && !title.contains(val.as_str())
                        {
                            title = format!("{title}（队友:{val}）");
                        }
                        let received: Vec<String> = team_proj
                            .team
                            .members
                            .iter()
                            .filter(|m| m.character_buff)
                            .map(|m| format_buff_source_name(m.role_id, &m.name, inputs, chosen))
                            .collect();
                        let out = build_member_output(&solo_proj.outcome, &team_proj.outcome);
                        match out {
                            MemberOutputKind::Damage {
                                solo_expected,
                                team_crit,
                                team_expected,
                                ..
                            } => {
                                total_solo_expected += solo_expected;
                                total_team_expected += team_expected;
                                total_team_crit += team_crit;
                                dps_member_count += 1;
                            }
                            MemberOutputKind::Healing { team_value, .. }
                            | MemberOutputKind::Shield { team_value, .. } => {
                                total_support_value += team_value;
                            }
                            MemberOutputKind::UnownedSupport | MemberOutputKind::Unavailable(_) => {
                            }
                        }
                        (title, received, out)
                    }
                    (Err(err), _) | (_, Err(err)) => (
                        "基准条目暂不可用".into(),
                        Vec::new(),
                        MemberOutputKind::Unavailable(err.to_string()),
                    ),
                };

                let sonata_label =
                    active_sonata_name(detail, support).or_else(|| dominant_sonata_name(detail));
                let main_echo_name = first_echo_name(detail);
                members.push(MemberDamageReport {
                    role_id,
                    role_name: detail.role.role_name.clone(),
                    attribute_id: detail.role.attribute_id,
                    cached: true,
                    level: Some(detail.role.level),
                    chain: resolved_chain(detail),
                    weapon_name: detail.weapon_data.weapon.weapon_name.clone(),
                    weapon_rank: detail.weapon_data.reson_level.unwrap_or(1).clamp(1, 5) as u8,
                    sonata_label,
                    main_echo_name,
                    entry_title,
                    mode_selection,
                    received_buff_from,
                    output,
                });
            }
        }
    }

    // 回填各输出成员在总期望伤害中的占比。
    if total_team_expected > 0.0 {
        for member in &mut members {
            if let MemberOutputKind::Damage {
                team_expected,
                share_pct,
                ..
            } = &mut member.output
            {
                *share_pct = (*team_expected / total_team_expected) * 100.0;
            }
        }
    }

    let total_lift_pct = if total_solo_expected > 0.0 {
        ((total_team_expected - total_solo_expected) / total_solo_expected) * 100.0
    } else {
        0.0
    };

    let has_dual_mode = members
        .iter()
        .any(|m| !matches!(m.mode_selection, MemberModeSelection::Default));
    let mode_clause = if has_dual_mode {
        "；双模态角色已按当前队友自动择优或按括号锁定"
    } else {
        ""
    };
    let enemy_badge = enemy.summary_badge();
    let methodology_note = if unowned_count > 0 {
        format!(
            "目标敌人：{enemy_badge} · 口径：按已缓存真实面板与实战配装互加增益，以各角色排行基准招式单轮输出聚合估算{mode_clause}（含 {unowned_count} 名未缓存成员按0+1默认辅助计入增益，非全流程排轴 DPS）"
        )
    } else {
        format!(
            "目标敌人：{enemy_badge} · 口径：按全员当前缓存面板与实战配装（链数/武器/合鸣/首位声骸）互加增益，以各角色排行基准招式单轮输出聚合估算{mode_clause}（非全流程排轴 DPS）"
        )
    };

    let default_count = chosen.iter().filter(|opt| opt.is_default).count();
    let score = EvaluationScore {
        total_team_expected,
        total_support_value,
        default_count,
    };
    let report = TeamDamageReport {
        label: label.to_owned(),
        enemy,
        members,
        total_solo_expected,
        total_team_expected,
        total_team_crit,
        total_lift_pct,
        dps_member_count,
        unowned_count,
        methodology_note,
    };
    (score, report)
}

/// 成员单个可选模态方案（将自身输出条目与队友枚举模态统一绑定，防止同角色双模态分裂）。
#[derive(Clone, Debug)]
struct MemberModeOption {
    /// 展示与匹配用的短模态标签；单模态角色为 `None`。
    label: Option<String>,
    /// 该角色作为队友时生效的枚举状态 `(state_key, choice_value)`。
    teammate_state: Option<(String, String)>,
    /// 该角色作为已缓存输出位时对应的基准条目编号。
    entry_number: Option<u8>,
    /// 是否由用户通过 `角色(模态)` 显式锁定。
    locked: bool,
    /// 是否为默认模态/默认排行条目（平票时优先保留）。
    is_default: bool,
}

impl MemberModeOption {
    fn report_selection(&self) -> MemberModeSelection {
        let Some(label) = &self.label else {
            return MemberModeSelection::Default;
        };
        if self.locked {
            return MemberModeSelection::Locked(label.clone());
        }
        // 队友状态停留在 `"自动"` 且未手工锁定时，保持界面简洁不额外贴标签。
        if label == "自动" {
            return MemberModeSelection::Default;
        }
        MemberModeSelection::Auto(label.clone())
    }
}

/// 规则包中自动发现的同招式双模态条目变体。
#[derive(Clone, Debug)]
struct RoleEntryVariant {
    number: u8,
    mode_label: String,
    /// 仅当与排行基准条目在 `Mode` 或 `use_type` 上不同（或就是排行基准本身）时参与自动择优。
    auto_selectable: bool,
    is_rank_default: bool,
}

/// 队友规则中声明的枚举模态状态（如 `心.模态=[同奏, 电磁]`、`菲比.模式=[告解, 赦罪]`、`安娜.模态=[自动, 震谐, 恒谐]`）。
#[derive(Clone, Debug)]
struct TeammateModeState {
    key: String,
    default: String,
    choices: Vec<String>,
}

const AUTO_MODE_KWARGS: &[&str] = &["Mode", "use_type"];
const ALL_MODE_KWARGS: &[&str] = &["Mode", "use_type", "Interfered"];

fn discover_teammate_mode_state(
    archive: &TeamConfigArchive,
    role_id: u32,
) -> Option<TeammateModeState> {
    let character = archive.character(role_id)?;
    let state = character
        .states
        .iter()
        .find(|s| matches!(s.kind.as_str(), "enum" | "choice") && s.choices.len() > 1)?;
    let default = state
        .default
        .as_str()
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| state.choices[0].clone());
    Some(TeammateModeState {
        key: state.key.clone(),
        default,
        choices: state.choices.clone(),
    })
}

fn discover_role_entry_variants(damage: &DamageArchive, role_id: u32) -> Vec<RoleEntryVariant> {
    let rank_number = damage.source_ranking_entry(role_id).unwrap_or(1);
    let Some(role_rule) = damage.rule_pack().role(role_id) else {
        return Vec::new();
    };
    let Some(rank_entry) = role_rule.entries.iter().find(|e| e.number == rank_number) else {
        return Vec::new();
    };
    let Expr::HelperCall {
        name: rank_helper,
        kwargs: rank_kwargs,
        ..
    } = &rank_entry.call
    else {
        return Vec::new();
    };

    let mut matched: Vec<(&EntryRule, &BTreeMap<String, Expr>)> = Vec::new();
    for entry in &role_rule.entries {
        let Expr::HelperCall { name, kwargs, .. } = &entry.call else {
            continue;
        };
        if name != rank_helper {
            continue;
        }
        if non_mode_kwargs_equal(rank_kwargs, kwargs) {
            matched.push((entry, kwargs));
        }
    }

    if matched.len() <= 1 {
        return Vec::new();
    }

    let has_interfered_sibling = matched
        .iter()
        .any(|(_, kw)| matches!(kw.get("Interfered"), Some(Expr::Bool(true))));

    matched
        .into_iter()
        .map(|(entry, kwargs)| {
            let differs_in_auto_mode = AUTO_MODE_KWARGS
                .iter()
                .any(|k| !opt_expr_eq(rank_kwargs.get(*k), kwargs.get(*k)));
            let is_rank_default = entry.number == rank_number;
            RoleEntryVariant {
                number: entry.number,
                mode_label: extract_entry_mode_label(&entry.title, kwargs, has_interfered_sibling),
                auto_selectable: is_rank_default || differs_in_auto_mode,
                is_rank_default,
            }
        })
        .collect()
}

fn non_mode_kwargs_equal(a: &BTreeMap<String, Expr>, b: &BTreeMap<String, Expr>) -> bool {
    let mut keys = BTreeSet::new();
    for k in a.keys().chain(b.keys()) {
        if !ALL_MODE_KWARGS.contains(&k.as_str()) {
            keys.insert(k.as_str());
        }
    }
    keys.into_iter().all(|k| opt_expr_eq(a.get(k), b.get(k)))
}

fn opt_expr_eq(a: Option<&Expr>, b: Option<&Expr>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => literal_expr_eq(x, y),
        _ => false,
    }
}

fn literal_expr_eq(a: &Expr, b: &Expr) -> bool {
    match (a, b) {
        (Expr::Num(x), Expr::Num(y)) => (x - y).abs() < 1e-9,
        (Expr::Str(x), Expr::Str(y)) => x == y,
        (Expr::Bool(x), Expr::Bool(y)) => x == y,
        (Expr::Null(_), Expr::Null(_)) => true,
        (Expr::Var(x), Expr::Var(y)) => x == y,
        (Expr::List(xs), Expr::List(ys)) => {
            xs.len() == ys.len() && xs.iter().zip(ys.iter()).all(|(x, y)| literal_expr_eq(x, y))
        }
        _ => false,
    }
}

fn extract_entry_mode_label(
    title: &str,
    kwargs: &BTreeMap<String, Expr>,
    has_interfered_sibling: bool,
) -> String {
    if let Some(Expr::Str(use_type)) = kwargs.get("use_type") {
        return use_type.clone();
    }
    if let Some(inner) = extract_trailing_paren(title) {
        let primary = inner.split('-').next().unwrap_or(inner).trim();
        if !primary.is_empty() {
            return primary.to_owned();
        }
    }
    if matches!(kwargs.get("Interfered"), Some(Expr::Bool(true))) || title.starts_with("响应集谐")
    {
        return "响应集谐".into();
    }
    if has_interfered_sibling {
        return "常态".into();
    }
    String::new()
}

fn extract_trailing_paren(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    if let Some(body) = trimmed.strip_suffix(')')
        && let Some((_, inner)) = body.rsplit_once('(')
    {
        return Some(inner.trim());
    }
    if let Some(body) = trimmed.strip_suffix('）')
        && let Some((_, inner)) = body.rsplit_once('（')
    {
        return Some(inner.trim());
    }
    None
}

/// 为单名成员构建合法模态集合；若带有 `mode_override`，校验并锁定为唯一匹配项。
fn resolve_member_mode_options(
    damage: &DamageArchive,
    archive: &TeamConfigArchive,
    input: &TeamMemberInput,
) -> Result<Vec<MemberModeOption>> {
    let role_id = input.role_id();
    let role_name = input.role_name();
    let rank_number = damage.source_ranking_entry(role_id).unwrap_or(1);
    let tm_state = discover_teammate_mode_state(archive, role_id);
    let entry_variants = discover_role_entry_variants(damage, role_id);

    // 统一构造该角色的“全量可选模态”（包含仅支持手工锁定的响应集谐条目）与“自动择优模态”。
    let mut all_options: Vec<(MemberModeOption, bool)> = Vec::new();
    if let Some(state) = &tm_state {
        for choice in &state.choices {
            let matched_entry = entry_variants
                .iter()
                .find(|v| v.mode_label == *choice)
                .map(|v| v.number)
                .or(Some(rank_number));
            all_options.push((
                MemberModeOption {
                    label: Some(choice.clone()),
                    teammate_state: Some((state.key.clone(), choice.clone())),
                    entry_number: input
                        .is_cached()
                        .then_some(matched_entry.unwrap_or(rank_number)),
                    locked: false,
                    is_default: *choice == state.default,
                },
                true,
            ));
        }
    } else if !entry_variants.is_empty() {
        for variant in &entry_variants {
            if variant.mode_label.is_empty() {
                continue;
            }
            all_options.push((
                MemberModeOption {
                    label: Some(variant.mode_label.clone()),
                    teammate_state: None,
                    entry_number: input.is_cached().then_some(variant.number),
                    locked: false,
                    is_default: variant.is_rank_default,
                },
                variant.auto_selectable,
            ));
        }
    }

    // 1. 若用户通过 `角色(模态)` 显式锁定模态，严格校验并返回单一锁定方案。
    if let Some(raw_override) = &input.mode_override {
        if all_options.is_empty() {
            user_bail!("角色「{role_name}」没有可切换的双模态/效应条目");
        }
        if !input.is_cached() && tm_state.is_none() {
            user_bail!(
                "角色「{role_name}」当前未缓存面板且无队友枚举模态，无法手工切换自身输出模态"
            );
        }
        let mut matched = select_matching_mode_option(role_name, raw_override, &all_options)?;
        matched.locked = true;
        return Ok(vec![matched]);
    }

    // 2. 自动择优模式：仅保留 `auto_selectable` 选项；若可选项 ≤ 1 则退回单模态默认项。
    let auto_options: Vec<MemberModeOption> = all_options
        .into_iter()
        .filter(|(_, auto)| *auto)
        .map(|(opt, _)| opt)
        .collect();

    if auto_options.len() <= 1 || (!input.is_cached() && tm_state.is_none()) {
        return Ok(vec![MemberModeOption {
            label: None,
            teammate_state: tm_state.map(|s| (s.key, s.default)),
            entry_number: input.is_cached().then_some(rank_number),
            locked: false,
            is_default: true,
        }]);
    }

    Ok(auto_options)
}

fn select_matching_mode_option(
    role_name: &str,
    raw_override: &str,
    candidates: &[(MemberModeOption, bool)],
) -> Result<MemberModeOption> {
    let labels: Vec<&str> = candidates
        .iter()
        .filter_map(|(opt, _)| opt.label.as_deref())
        .collect();
    let trimmed = raw_override.trim();
    user_ensure!(!trimmed.is_empty(), "角色「{role_name}」的模态名称不能为空");

    // 仅在目标角色确实支持对应规范名称时，容忍常见口语简写（如把“同奏”说成“同谐”、把“响应集谐”简写为“集谐”）。
    let normalized = match trimmed {
        "同谐" if labels.contains(&"同奏") => "同奏",
        "集谐" | "响应" if labels.contains(&"响应集谐") && !labels.contains(&trimmed) => {
            "响应集谐"
        }
        "常规" | "普通" | "非响应" if labels.contains(&"常态") => "常态",
        other => other,
    };

    if let Some((opt, _)) = candidates
        .iter()
        .find(|(opt, _)| opt.label.as_deref() == Some(normalized))
    {
        return Ok(opt.clone());
    }

    let partial: Vec<&MemberModeOption> = candidates
        .iter()
        .filter(|(opt, _)| {
            opt.label
                .as_deref()
                .is_some_and(|lbl| lbl.contains(normalized))
        })
        .map(|(opt, _)| opt)
        .collect();
    if let [only] = partial.as_slice() {
        return Ok((*only).clone());
    }

    user_bail!(
        "角色「{role_name}」不支持模态「{trimmed}」，可选：{}",
        labels.join("、")
    );
}

fn cartesian_mode_combinations(
    options_per_member: &[Vec<MemberModeOption>],
) -> Vec<Vec<MemberModeOption>> {
    let mut acc: Vec<Vec<MemberModeOption>> = vec![Vec::with_capacity(options_per_member.len())];
    for opts in options_per_member {
        let mut next = Vec::with_capacity(acc.len() * opts.len());
        for prefix in &acc {
            for opt in opts {
                let mut row = prefix.clone();
                row.push(opt.clone());
                next.push(row);
            }
        }
        acc = next;
    }
    acc
}

fn format_buff_source_name(
    buff_role_id: u32,
    buff_name: &str,
    inputs: &[TeamMemberInput],
    chosen: &[MemberModeOption],
) -> String {
    if let Some((_, opt)) = inputs
        .iter()
        .zip(chosen.iter())
        .find(|(input, _)| input.role_id() == buff_role_id)
        && let Some((_, val)) = &opt.teammate_state
        && val != "自动"
    {
        return format!("{buff_name}({val})");
    }
    buff_name.to_owned()
}

/// 并排比较两支配队的联合伤害输出。
#[must_use]
pub fn compare_teams(left: TeamDamageReport, right: TeamDamageReport) -> TeamComparisonReport {
    let expected_delta = left.total_team_expected - right.total_team_expected;
    let base = right.total_team_expected.max(1.0);
    let expected_delta_pct = (expected_delta / base) * 100.0;
    let winner = if expected_delta.abs() < 1.0 {
        ComparisonWinner::Tie
    } else if expected_delta > 0.0 {
        ComparisonWinner::Left
    } else {
        ComparisonWinner::Right
    };
    TeamComparisonReport {
        left,
        right,
        expected_delta,
        expected_delta_pct,
        winner,
    }
}

fn resolved_chain(detail: &CharacterDetail) -> u8 {
    detail
        .role
        .chain_unlock_num
        .unwrap_or_else(|| detail.chain_list.iter().filter(|c| c.unlocked).count() as u32)
        .min(6) as u8
}

/// 去除部分基准招式标题自带的预设队友前缀（如 `0+1守/0+0长离/冰川伤害` -> `冰川伤害`），
/// 保留轮次前缀（如 `2轮/谱曲终末尾刀`）。
fn strip_teammate_preset_prefix(title: &str) -> String {
    let segments: Vec<&str> = title.split('/').collect();
    if segments.len() <= 1 {
        return title.to_owned();
    }
    let mut start = 0usize;
    while start + 1 < segments.len() {
        let seg = segments[start].trim();
        let is_preset_teammate = seg.starts_with(|c: char| c.is_ascii_digit())
            && !seg.ends_with('轮')
            && !seg.ends_with('层');
        if is_preset_teammate {
            start += 1;
        } else {
            break;
        }
    }
    segments[start..].join("/")
}

fn build_member_output(solo: &BattleOutcome, team: &BattleOutcome) -> MemberOutputKind {
    match (extract_scalar(solo), extract_scalar(team)) {
        (
            ScalarMetric::Damage {
                crit: solo_crit,
                expected: solo_expected,
                ..
            },
            ScalarMetric::Damage {
                crit: team_crit,
                expected: team_expected,
                crit_rate,
            },
        ) => {
            let lift_pct = if solo_expected > 0.0 {
                ((team_expected - solo_expected) / solo_expected) * 100.0
            } else {
                0.0
            };
            MemberOutputKind::Damage {
                solo_crit,
                solo_expected,
                team_crit,
                team_expected,
                crit_rate,
                lift_pct,
                share_pct: 0.0,
            }
        }
        (ScalarMetric::Healing(solo_value), ScalarMetric::Healing(team_value)) => {
            let lift_pct = if solo_value > 0.0 {
                ((team_value - solo_value) / solo_value) * 100.0
            } else {
                0.0
            };
            MemberOutputKind::Healing {
                solo_value,
                team_value,
                lift_pct,
            }
        }
        (ScalarMetric::Shield(solo_value), ScalarMetric::Shield(team_value)) => {
            let lift_pct = if solo_value > 0.0 {
                ((team_value - solo_value) / solo_value) * 100.0
            } else {
                0.0
            };
            MemberOutputKind::Shield {
                solo_value,
                team_value,
                lift_pct,
            }
        }
        (_, ScalarMetric::Locked(reason)) | (ScalarMetric::Locked(reason), _) => {
            MemberOutputKind::Unavailable(reason)
        }
        _ => MemberOutputKind::Unavailable("单人与入队结算类型不一致".into()),
    }
}

enum ScalarMetric {
    Damage {
        crit: f64,
        expected: f64,
        crit_rate: Option<f64>,
    },
    Healing(f64),
    Shield(f64),
    Locked(String),
}

fn extract_scalar(outcome: &BattleOutcome) -> ScalarMetric {
    match outcome {
        BattleOutcome::Damage(d) => ScalarMetric::Damage {
            crit: d.critical_damage,
            expected: d.expected_damage,
            crit_rate: Some(d.crit_rate),
        },
        BattleOutcome::CombinedDamage(c) => ScalarMetric::Damage {
            crit: c.critical_damage,
            expected: c.expected_damage,
            crit_rate: c.components.first().map(|comp| comp.crit_rate),
        },
        BattleOutcome::SplitDamage(s) => ScalarMetric::Damage {
            crit: s.components.iter().map(|c| c.critical_damage).sum(),
            expected: s.components.iter().map(|c| c.expected_damage).sum(),
            crit_rate: s.components.first().map(|comp| comp.crit_rate),
        },
        BattleOutcome::Healing(h) => ScalarMetric::Healing(h.healing_value),
        BattleOutcome::Shield(s) => ScalarMetric::Shield(s.shield_value),
        BattleOutcome::Locked(l) => {
            ScalarMetric::Locked(format!("需要解锁 {} 链后生效", l.required_chain))
        }
    }
}

fn outcome_title(outcome: &BattleOutcome) -> String {
    match outcome {
        BattleOutcome::Damage(d) => d.title.clone(),
        BattleOutcome::CombinedDamage(c) => c.title.clone(),
        BattleOutcome::SplitDamage(s) => s.title.clone(),
        BattleOutcome::Healing(h) => h.title.clone(),
        BattleOutcome::Shield(s) => s.title.clone(),
        BattleOutcome::Locked(l) => l.title.clone(),
    }
}

fn apply_default_states(member: &mut TeamMember, archive: &TeamConfigArchive) {
    let Some(declared) = archive.character(member.role_id) else {
        return;
    };
    for state in &declared.states {
        if let Some(val) = source_state_default(state) {
            member.states.insert(state.key.clone(), val);
        }
    }
}

fn source_state_default(state: &SourceState) -> Option<TeamStateValue> {
    match state.kind.as_str() {
        "bool" => state.default.as_bool().map(TeamStateValue::Bool),
        "int" => state
            .default
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .map(TeamStateValue::Int),
        "enum" | "choice" => state
            .default
            .as_str()
            .map(|s| TeamStateValue::Choice(s.to_owned())),
        _ => None,
    }
}

fn sonata_piece_counts(detail: &CharacterDetail) -> BTreeMap<String, usize> {
    let mut distinct_ids: BTreeMap<String, BTreeSet<u32>> = BTreeMap::new();
    let mut fallback_counts: BTreeMap<String, usize> = BTreeMap::new();
    let Some(slots) = detail
        .phantom_data
        .as_ref()
        .and_then(|p| p.equip_phantom_list.as_ref())
    else {
        return BTreeMap::new();
    };
    for echo in slots.iter().flatten() {
        let name = echo.fetter_detail.name.trim();
        if name.is_empty() {
            continue;
        }
        let pid = echo.phantom_prop.phantom_prop_id;
        if pid > 0 {
            distinct_ids.entry(name.to_owned()).or_default().insert(pid);
        } else {
            *fallback_counts.entry(name.to_owned()).or_default() += 1;
        }
    }
    let mut out = BTreeMap::new();
    for (name, ids) in distinct_ids {
        let count = ids.len() + fallback_counts.remove(&name).unwrap_or(0);
        out.insert(name, count);
    }
    for (name, count) in fallback_counts {
        out.insert(name, count);
    }
    out
}

fn active_sonata_name(
    detail: &CharacterDetail,
    support: &TeamConfigurationSupport,
) -> Option<String> {
    let counts = sonata_piece_counts(detail);
    // 优先匹配已激活 5 件套且具备队友增益的合鸣，其次匹配 3 件套或任意 5 件套。
    if let Some((name, _)) = counts
        .iter()
        .find(|(name, count)| **count >= 5 && support.sonatas.contains_key(*name))
    {
        return Some(name.clone());
    }
    if let Some((name, _)) = counts
        .iter()
        .find(|(name, count)| **count >= 3 && support.sonatas.contains_key(*name))
    {
        return Some(name.clone());
    }
    counts
        .into_iter()
        .filter(|(_, count)| *count >= 5)
        .map(|(name, _)| name)
        .next()
}

fn dominant_sonata_name(detail: &CharacterDetail) -> Option<String> {
    sonata_piece_counts(detail)
        .into_iter()
        .max_by_key(|(_, count)| *count)
        .filter(|(_, count)| *count >= 2)
        .map(|(name, count)| format!("{name}({count})"))
}

fn first_echo_id(detail: &CharacterDetail) -> Option<u32> {
    detail
        .phantom_data
        .as_ref()
        .and_then(|p| p.equip_phantom_list.as_ref())
        .and_then(|slots| slots.first())
        .and_then(|slot| slot.as_ref())
        .map(|echo| echo.phantom_prop.phantom_prop_id)
        .filter(|&id| id > 0)
}

fn first_echo_name(detail: &CharacterDetail) -> Option<String> {
    detail
        .phantom_data
        .as_ref()
        .and_then(|p| p.equip_phantom_list.as_ref())
        .and_then(|slots| slots.first())
        .and_then(|slot| slot.as_ref())
        .map(|echo| echo.phantom_prop.name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::charinfo::theory;

    fn load_detail(catalog: &Catalog, id: u32, chain: u32) -> CharacterDetail {
        let mut detail = theory::character(catalog, &[id]).unwrap();
        detail.role.chain_unlock_num = Some(chain);
        for node in &mut detail.chain_list {
            node.unlocked = node.order <= chain;
        }
        detail
    }

    #[test]
    fn team_damage_applies_real_teammate_buffs_and_separates_healers() {
        let catalog = Catalog::bundled().unwrap();
        let damage = DamageArchive::from_catalog(&catalog).unwrap();
        let archive = TeamConfigArchive::with_rule_pack(&catalog, damage.rule_pack()).unwrap();

        let jinhsi = load_detail(&catalog, 1304, 0);
        let zhezhi = load_detail(&catalog, 1105, 0);
        let verina = load_detail(&catalog, 1503, 0);

        let report = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "今折维",
            &[
                TeamMemberInput::cached(jinhsi),
                TeamMemberInput::cached(zhezhi),
                TeamMemberInput::cached(verina),
            ],
            EnemyScenario::default(),
        )
        .unwrap();

        assert_eq!(report.members.len(), 3);
        assert_eq!(
            report.dps_member_count, 2,
            "维里奈基准条目为治疗，不应计入输出人数"
        );
        assert!(
            report.total_team_expected > report.total_solo_expected,
            "入队满增益总期望应显著高于单人之和: team={}, solo={}",
            report.total_team_expected,
            report.total_solo_expected
        );
        assert!(report.total_lift_pct > 15.0, "今折维组合应有明显辅助增伤");
        let jinhsi_out = &report.members[0].output;
        let MemberOutputKind::Damage {
            solo_expected,
            team_expected,
            share_pct,
            ..
        } = jinhsi_out
        else {
            panic!("今汐应输出伤害结果");
        };
        assert!(team_expected > solo_expected);
        assert!(*share_pct > 40.0 && *share_pct <= 100.0);
        assert!(matches!(
            report.members[2].output,
            MemberOutputKind::Healing { .. }
        ));
    }

    #[test]
    fn team_comparison_and_unowned_fallback_work_cleanly() {
        let catalog = Catalog::bundled().unwrap();
        let damage = DamageArchive::from_catalog(&catalog).unwrap();
        let archive = TeamConfigArchive::with_rule_pack(&catalog, damage.rule_pack()).unwrap();

        let jinhsi = load_detail(&catalog, 1304, 0);
        let zhezhi = load_detail(&catalog, 1105, 0);
        let shorekeeper = load_detail(&catalog, 1505, 0);

        let team_a = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "今折守",
            &[
                TeamMemberInput::cached(jinhsi.clone()),
                TeamMemberInput::cached(zhezhi),
                TeamMemberInput::cached(shorekeeper.clone()),
            ],
            EnemyScenario::default(),
        )
        .unwrap();

        let team_b = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "今散守(缺散华面板)",
            &[
                TeamMemberInput::cached(jinhsi),
                TeamMemberInput::unowned(1102, "散华", 1),
                TeamMemberInput::cached(shorekeeper),
            ],
            EnemyScenario::default(),
        )
        .unwrap();

        assert_eq!(team_b.unowned_count, 1);
        assert!(matches!(
            team_b.members[1].output,
            MemberOutputKind::UnownedSupport
        ));
        let cmp = compare_teams(team_a, team_b);
        assert_eq!(cmp.winner, ComparisonWinner::Left);
        assert!(cmp.expected_delta > 0.0);
    }

    #[test]
    fn shorekeeper_insight_is_classified_as_damage_and_preset_prefix_is_stripped() {
        assert_eq!(
            strip_teammate_preset_prefix("0+1守/0+0长离/冰川伤害"),
            "冰川伤害"
        );
        assert_eq!(
            strip_teammate_preset_prefix("01菲/终夜尾刀伤害"),
            "终夜尾刀伤害"
        );
        assert_eq!(
            strip_teammate_preset_prefix("2轮/谱曲终末尾刀"),
            "2轮/谱曲终末尾刀"
        );

        let catalog = Catalog::bundled().unwrap();
        let damage = DamageArchive::from_catalog(&catalog).unwrap();
        let archive = TeamConfigArchive::with_rule_pack(&catalog, damage.rule_pack()).unwrap();
        let jinhsi = load_detail(&catalog, 1304, 0);
        let shorekeeper = load_detail(&catalog, 1505, 0);
        let report = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "今守",
            &[
                TeamMemberInput::cached(jinhsi),
                TeamMemberInput::cached(shorekeeper),
            ],
            EnemyScenario::default(),
        )
        .unwrap();
        assert!(
            matches!(report.members[1].output, MemberOutputKind::Damage { .. }),
            "守岸人 #3 洞悉伤害应归类为必暴伤害而非治疗: {:?}",
            report.members[1].output
        );
    }

    #[test]
    fn team_damage_applies_elevated_defense_to_dps_while_leaving_healing_unchanged() {
        use crate::charinfo::damage::EnemyDefenseLevel;

        let catalog = Catalog::bundled().unwrap();
        let damage = DamageArchive::from_catalog(&catalog).unwrap();
        let archive = TeamConfigArchive::with_rule_pack(&catalog, damage.rule_pack()).unwrap();

        let jinhsi = load_detail(&catalog, 1304, 0);
        let zhezhi = load_detail(&catalog, 1105, 0);
        let verina = load_detail(&catalog, 1503, 0);
        let sources = [
            TeamMemberInput::cached(jinhsi),
            TeamMemberInput::cached(zhezhi),
            TeamMemberInput::cached(verina),
        ];

        let normal_enemy = EnemyScenario {
            level: 100,
            resistance: 0.1,
            defense_level: EnemyDefenseLevel::Normal,
        };
        let high_def_enemy = EnemyScenario {
            level: 100,
            resistance: 0.1,
            defense_level: EnemyDefenseLevel::Elevated,
        };

        let normal = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "今折维",
            &sources,
            normal_enemy,
        )
        .unwrap();
        let high_def = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "今折维",
            &sources,
            high_def_enemy,
        )
        .unwrap();

        assert_eq!(high_def.enemy, high_def_enemy);
        assert!(
            high_def.total_team_expected < normal.total_team_expected * 0.70,
            "3级高防应显著压低常规无无视防御配队总期望: high={:.0}, normal={:.0}",
            high_def.total_team_expected,
            normal.total_team_expected
        );
        let (
            MemberOutputKind::Healing {
                team_value: heal_norm,
                ..
            },
            MemberOutputKind::Healing {
                team_value: heal_high,
                ..
            },
        ) = (&normal.members[2].output, &high_def.members[2].output)
        else {
            panic!("维里奈应保持治疗位结算");
        };
        assert!(
            (heal_norm - heal_high).abs() < 1e-6,
            "敌人防御级别不应影响治疗量"
        );
    }

    #[test]
    fn dual_mode_xin_auto_switches_between_unison_and_electro_teams_and_supports_locking() {
        let catalog = Catalog::bundled().unwrap();
        let damage = DamageArchive::from_catalog(&catalog).unwrap();
        let archive = TeamConfigArchive::with_rule_pack(&catalog, damage.rule_pack()).unwrap();

        let xin = load_detail(&catalog, 1311, 0);
        let suoming = load_detail(&catalog, 1312, 0);
        let shorekeeper = load_detail(&catalog, 1505, 0);
        let electro_rover = load_detail(&catalog, 1310, 6);
        let suisui = load_detail(&catalog, 1110, 0);

        // 1. 同奏队：自动切换为同奏模态（同时联动心自身条目 #8 与队友态 模态=同奏）
        let unison_report = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "心锁守",
            &[
                TeamMemberInput::cached(xin.clone()),
                TeamMemberInput::cached(suoming.clone()),
                TeamMemberInput::cached(shorekeeper.clone()),
            ],
            EnemyScenario::default(),
        )
        .unwrap();
        assert_eq!(
            unison_report.members[0].mode_selection,
            MemberModeSelection::Auto("同奏".into()),
            "心搭配锁暝+守岸人应自动切换为同奏模态"
        );
        assert!(
            unison_report.members[0].entry_title.contains("同奏"),
            "心在同奏队应使用同奏招式条目: {}",
            unison_report.members[0].entry_title
        );
        assert!(
            unison_report.members[1]
                .received_buff_from
                .iter()
                .any(|b| b == "心(同奏)"),
            "锁暝增益来源应标注心(同奏): {:?}",
            unison_report.members[1].received_buff_from
        );

        // 2. 电磁队：自动切换为电磁模态（同时联动心自身条目 #7 与队友态 模态=电磁）
        let electro_report = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "心雷穗",
            &[
                TeamMemberInput::cached(xin.clone()),
                TeamMemberInput::cached(electro_rover),
                TeamMemberInput::cached(suisui),
            ],
            EnemyScenario::default(),
        )
        .unwrap();
        assert_eq!(
            electro_report.members[0].mode_selection,
            MemberModeSelection::Auto("电磁".into()),
            "心搭配雷主+穗穗应自动切换为电磁模态"
        );
        assert!(
            electro_report.members[0].entry_title.contains("电磁"),
            "心在电磁队应使用电磁招式条目: {}",
            electro_report.members[0].entry_title
        );

        // 3. 手工锁定与口语别名“同谐”支持，以及非法模态报错校验
        let locked_electro = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "锁电磁",
            &[
                TeamMemberInput::cached(xin.clone()).with_mode("电磁"),
                TeamMemberInput::cached(suoming.clone()),
                TeamMemberInput::cached(shorekeeper.clone()),
            ],
            EnemyScenario::default(),
        )
        .unwrap();
        let locked_unison_alias = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "锁同谐",
            &[
                TeamMemberInput::cached(xin.clone()).with_mode("同谐"),
                TeamMemberInput::cached(suoming.clone()),
                TeamMemberInput::cached(shorekeeper.clone()),
            ],
            EnemyScenario::default(),
        )
        .unwrap();
        assert_eq!(
            locked_electro.members[0].mode_selection,
            MemberModeSelection::Locked("电磁".into())
        );
        assert_eq!(
            locked_unison_alias.members[0].mode_selection,
            MemberModeSelection::Locked("同奏".into())
        );
        assert!(
            locked_unison_alias.total_team_expected > locked_electro.total_team_expected,
            "心锁守阵容下同奏模态总期望应高于电磁模态: unison={:.0}, electro={:.0}",
            locked_unison_alias.total_team_expected,
            locked_electro.total_team_expected
        );

        // 非法模态名与无双模态角色锁定必须明确报 UserError
        let err = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "非法模态",
            &[
                TeamMemberInput::cached(xin).with_mode("火星"),
                TeamMemberInput::cached(suoming.clone()),
            ],
            EnemyScenario::default(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("同奏") && err.to_string().contains("电磁"));

        let err2 = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "单模态强锁",
            &[
                TeamMemberInput::cached(suoming),
                TeamMemberInput::cached(shorekeeper).with_mode("同奏"),
            ],
            EnemyScenario::default(),
        )
        .unwrap_err();
        assert!(err2.to_string().contains("没有可切换"));
    }

    #[test]
    fn dual_mode_aemeath_and_manual_interfered_lock_behave_faithfully() {
        let catalog = Catalog::bundled().unwrap();
        let damage = DamageArchive::from_catalog(&catalog).unwrap();
        let archive = TeamConfigArchive::with_rule_pack(&catalog, damage.rule_pack()).unwrap();

        let aemeath = load_detail(&catalog, 1210, 0);
        let mornye = load_detail(&catalog, 1209, 0);
        let lynae = load_detail(&catalog, 1509, 0);
        let daniya = load_detail(&catalog, 1211, 0);
        let chisa = load_detail(&catalog, 1508, 0);

        // 爱弥斯搭配琳奈+莫宁（震谐队）自动选震谐
        let rupture = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "爱琳莫",
            &[
                TeamMemberInput::cached(aemeath.clone()),
                TeamMemberInput::cached(lynae.clone()),
                TeamMemberInput::cached(mornye.clone()),
            ],
            EnemyScenario::default(),
        )
        .unwrap();
        assert_eq!(
            rupture.members[0].mode_selection,
            MemberModeSelection::Auto("震谐".into())
        );
        // 莫宁/琳奈未手工锁定时不得自动虚增“响应集谐”条目
        assert_eq!(
            rupture.members[1].mode_selection,
            MemberModeSelection::Default
        );
        assert_eq!(
            rupture.members[2].mode_selection,
            MemberModeSelection::Default
        );

        // 爱弥斯搭配达妮娅+千咲（聚爆队）自动选聚爆
        let burst = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "爱达千",
            &[
                TeamMemberInput::cached(aemeath),
                TeamMemberInput::cached(daniya),
                TeamMemberInput::cached(chisa),
            ],
            EnemyScenario::default(),
        )
        .unwrap();
        assert_eq!(
            burst.members[0].mode_selection,
            MemberModeSelection::Auto("聚爆".into())
        );

        // 陆·赫斯手工锁定“响应集谐”可正常切换并显著提升期望伤害
        let luuk = load_detail(&catalog, 1510, 0);
        let luuk_normal = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "陆琳莫",
            &[
                TeamMemberInput::cached(luuk.clone()),
                TeamMemberInput::cached(lynae.clone()),
                TeamMemberInput::cached(mornye.clone()),
            ],
            EnemyScenario::default(),
        )
        .unwrap();
        let luuk_interfered = calculate_team_damage(
            &damage,
            &archive,
            &catalog,
            "陆(响应集谐)琳莫",
            &[
                TeamMemberInput::cached(luuk).with_mode("集谐"),
                TeamMemberInput::cached(lynae),
                TeamMemberInput::cached(mornye),
            ],
            EnemyScenario::default(),
        )
        .unwrap();
        assert_eq!(
            luuk_normal.members[0].mode_selection,
            MemberModeSelection::Default
        );
        assert_eq!(
            luuk_interfered.members[0].mode_selection,
            MemberModeSelection::Locked("响应集谐".into())
        );
        assert!(luuk_interfered.total_team_expected > luuk_normal.total_team_expected);
    }
}
