//! 伤害计算与队友组合的公开数据结构、场景参数与渲染投影类型。

use std::{collections::BTreeMap, fmt};

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::charinfo::combat::{Attribute, CalculationPolicy};

/// 规则引擎版本标识。
pub const DAMAGE_RULES_VERSION: &str = "wuwann-rule-engine-v2";

/// 敌人防御级别（对应鸣潮 4.0 起引入的 1 级降低 / 2 级常态 / 3 级提高三档防御倍率）。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum EnemyDefenseLevel {
    /// 1 级防御（降低，防御乘区系数 `0×`）。
    Reduced,
    /// 2 级防御（常态默认，防御乘区系数 `1×`）。
    #[default]
    Normal,
    /// 3 级防御（提高，防御乘区系数 `2×`，4.0 起部分高防敌人机制）。
    Elevated,
}

impl EnemyDefenseLevel {
    /// 返回代入敌人防御公式 `(8 * 敌人等级 + 792) * factor` 的倍率系数。
    #[must_use]
    pub const fn factor(self) -> f64 {
        match self {
            Self::Reduced => 0.0,
            Self::Normal => 1.0,
            Self::Elevated => 2.0,
        }
    }

    /// 返回游戏内对应的数字档位（`1` / `2` / `3`）。
    #[must_use]
    pub const fn tier(self) -> u8 {
        match self {
            Self::Reduced => 1,
            Self::Normal => 2,
            Self::Elevated => 3,
        }
    }

    /// 从数字档位（`1` / `2` / `3`）构造敌人防御级别。
    #[must_use]
    pub const fn from_tier(tier: u8) -> Option<Self> {
        match tier {
            1 => Some(Self::Reduced),
            2 => Some(Self::Normal),
            3 => Some(Self::Elevated),
            _ => None,
        }
    }

    /// 根据敌方等级与面板防御数值反推防御级别（常态基线为 `8 * min(lv, 100) + 792`）。
    ///
    /// 适用于 1 级百科基础防御（`0 / 800 / 1600`）与深塔、矩阵等实战等级缩放防御。
    #[must_use]
    pub fn from_scaled_defense(level: u32, defense: f64) -> Self {
        let base = f64::from(level.clamp(1, 100)) * 8.0 + 792.0;
        if defense <= base * 0.5 {
            Self::Reduced
        } else if defense >= base * 1.5 {
            Self::Elevated
        } else {
            Self::Normal
        }
    }

    /// 返回完整中文标签（用于伤害增益明细与模拟提示）。
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Reduced => "1级(降低)",
            Self::Normal => "2级(常态)",
            Self::Elevated => "3级(提高)",
        }
    }

    /// 返回卡片胶囊使用的精简中文标签。
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Reduced => "1级低防",
            Self::Normal => "2级防",
            Self::Elevated => "3级高防",
        }
    }

    /// 解析用户输入的敌人防御级别文本（支持档位数字、中文简写与状态词）。
    ///
    /// # Errors
    /// 当输入不在支持的 1～3 级防御表达范围内时返回说明错误。
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        match trimmed {
            "降低" | "下降" | "低防" | "防御降低" | "防御下降" => {
                return Ok(Self::Reduced);
            }
            "常态" | "默认" | "普通" | "常规" | "正常" | "防御常态" | "防御默认" =>
            {
                return Ok(Self::Normal);
            }
            "提高" | "提升" | "高防" | "防御提高" | "防御提升" => {
                return Ok(Self::Elevated);
            }
            _ => {}
        }
        let core = ["敌人防御", "敌防", "防御级别", "防御等级", "防御级", "防御"]
            .into_iter()
            .find_map(|prefix| trimmed.strip_prefix(prefix))
            .unwrap_or(trimmed);
        let core = core
            .strip_suffix("防御")
            .or_else(|| core.strip_suffix('防'))
            .unwrap_or(core);
        let core = core.strip_suffix('级').unwrap_or(core);
        match core {
            "1" | "一" => Ok(Self::Reduced),
            "2" | "二" => Ok(Self::Normal),
            "3" | "三" => Ok(Self::Elevated),
            _ => bail!("敌人防御级别无效，支持 1级(降低) / 2级(常态) / 3级(提高)"),
        }
    }
}

impl fmt::Display for EnemyDefenseLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// 理论敌人设定。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnemyScenario {
    pub level: u32,
    /// 抗性比例，例如 `0.10` 表示 `10%` 初始抗性。
    pub resistance: f64,
    /// 敌人防御级别（默认 2 级常态，4.0 部分高防敌人为 3 级提高）。
    pub defense_level: EnemyDefenseLevel,
}

impl Default for EnemyScenario {
    fn default() -> Self {
        Self {
            level: 90,
            resistance: 0.1,
            defense_level: EnemyDefenseLevel::Normal,
        }
    }
}

impl EnemyScenario {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=100).contains(&self.level),
            "理论敌人等级须在1至100之间"
        );
        ensure!(
            self.resistance.is_finite() && (-1.0..=1.0).contains(&self.resistance),
            "理论敌人抗性须在-100%至100%之间"
        );
        Ok(())
    }

    /// 返回适用于卡片标签与口径备注的精简敌人条件摘要（例如 `Lv.100 · 10%抗 · 3级高防`）。
    #[must_use]
    pub fn summary_badge(&self) -> String {
        format!(
            "Lv.{} · {}%抗 · {}",
            self.level,
            (self.resistance * 100.0).round() as i64,
            self.defense_level.short_label()
        )
    }
}

/// 单人伤害查询场景参数。
#[derive(Clone, Debug, PartialEq)]
pub struct DamageScenario {
    /// 角色伤害条目序号（从 1 开始）。
    pub entry_number: u8,
    pub enemy: EnemyScenario,
    pub normal_policy: CalculationPolicy,
}

impl Default for DamageScenario {
    fn default() -> Self {
        Self {
            entry_number: 1,
            enemy: EnemyScenario::default(),
            normal_policy: CalculationPolicy::default(),
        }
    }
}

impl DamageScenario {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.entry_number >= 1, "伤害条目序号须大于等于1");
        self.enemy.validate()
    }
}

/// 队伍选择模式。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", content = "members", rename_all = "snake_case")]
pub enum TeamSelection {
    /// 沿用伤害条目自身声明的默认配队。
    EntryDefault,
    /// 强制单人（不施加任何队友增益）。
    Solo,
    /// 本次查询临时自定义队友列表（最多 2 人）。
    Override(Vec<TeamMember>),
}

/// 队友单项装备选择（合鸣 / 首位声骸 / 武器）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", content = "value", rename_all = "snake_case")]
pub enum EquipmentChoice<T> {
    Default,
    Disabled,
    Explicit(T),
}

/// 队友特有可调状态值（如守岸人领域开关、祝福层数、模式选择）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TeamStateValue {
    Bool(bool),
    Int(i32),
    Choice(String),
}

/// 一名自定义队友的配置。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamMember {
    pub role_id: u32,
    pub chain: u8,
    pub rank: u8,
    pub character_buff: bool,
    pub outro: bool,
    pub sonata: EquipmentChoice<String>,
    pub echo: EquipmentChoice<u32>,
    pub weapon: EquipmentChoice<u32>,
    pub states: BTreeMap<String, TeamStateValue>,
}

impl TeamMember {
    pub fn new(role_id: u32, chain: u8, rank: u8) -> Self {
        Self {
            role_id,
            chain,
            rank,
            character_buff: true,
            outro: true,
            sonata: EquipmentChoice::Default,
            echo: EquipmentChoice::Default,
            weapon: EquipmentChoice::Default,
            states: BTreeMap::new(),
        }
    }
}

/// 完整战斗计算场景（含队伍选择、敌人设定与常态属性策略）。
#[derive(Clone, Debug, PartialEq)]
pub struct BattleScenario {
    pub entry_number: u8,
    pub enemy: EnemyScenario,
    pub normal_policy: CalculationPolicy,
    pub team: TeamSelection,
}

impl Default for BattleScenario {
    fn default() -> Self {
        Self {
            entry_number: 1,
            enemy: EnemyScenario::default(),
            normal_policy: CalculationPolicy::default(),
            team: TeamSelection::EntryDefault,
        }
    }
}

/// 队伍来源标识。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TeamOrigin {
    EntryDefault,
    ExplicitSolo,
    ExplicitOverride,
}

/// 单个生效队友的展示摘要。
#[derive(Clone, Debug, PartialEq)]
pub struct TeamMemberSummary {
    pub role_id: u32,
    pub name: String,
    pub chain: u8,
    pub rank: u8,
    pub character_buff: bool,
    pub outro: bool,
    pub sonata: String,
    pub echo: String,
    pub weapon: String,
    pub states: BTreeMap<String, TeamStateValue>,
}

/// 本次计算的队伍摘要。
#[derive(Clone, Debug, PartialEq)]
pub struct TeamSummary {
    pub origin: TeamOrigin,
    pub members: Vec<TeamMemberSummary>,
    pub formal_group: bool,
    pub effective_group: bool,
    pub notes: Vec<String>,
}

impl TeamSummary {
    pub fn display_rows(&self) -> Vec<(String, String)> {
        let mut rows = vec![(
            "队伍选择".into(),
            match self.origin {
                TeamOrigin::EntryDefault if self.members.is_empty() => {
                    "条目默认 · 单人（无默认队友）"
                }
                TeamOrigin::EntryDefault => "条目默认",
                TeamOrigin::ExplicitSolo => "单人",
                TeamOrigin::ExplicitOverride => "本次自定义",
            }
            .into(),
        )];
        for (index, member) in self.members.iter().enumerate() {
            rows.push((
                format!("队友{}", index + 1),
                format!("{} · {}链 · 精{}", member.name, member.chain, member.rank),
            ));
            rows.push((
                "角色增益 / 延奏".into(),
                format!(
                    "{} / {}",
                    enabled_text(member.character_buff),
                    enabled_text(member.outro)
                ),
            ));
            for (key, state) in &member.states {
                let value = match state {
                    TeamStateValue::Bool(v) => enabled_text(*v).to_owned(),
                    TeamStateValue::Int(v) => v.to_string(),
                    TeamStateValue::Choice(v) => v.clone(),
                };
                rows.push((key.clone(), value));
            }
            rows.push(("合鸣".into(), member.sonata.clone()));
            rows.push(("首位声骸".into(), member.echo.clone()));
            rows.push(("武器".into(), member.weapon.clone()));
        }
        rows
    }
}

fn enabled_text(value: bool) -> &'static str {
    if value { "开" } else { "关" }
}

/// 队友配置说明图所需的支持范围摘要。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TeamConfigurationSupport {
    pub summary: String,
    pub characters: BTreeMap<u32, String>,
    pub sonatas: BTreeMap<String, String>,
    pub echoes: BTreeMap<u32, String>,
    pub weapons: BTreeMap<u32, String>,
}

/// 伤害基础模板（攻击 / 生命 / 防御）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BattleBasis {
    Attack,
    Life,
    Defense,
}

impl BattleBasis {
    pub fn from_str_tag(tag: &str) -> Self {
        match tag {
            "temp_life" => Self::Life,
            "temp_def" => Self::Defense,
            _ => Self::Attack,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Attack => "攻击",
            Self::Life => "生命",
            Self::Defense => "防御",
        }
    }
}

/// 战斗动作标签（用于展示本次触发了哪些动作钩子）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DamageAction {
    Damage,
    Attack,
    Heavy,
    Skill,
    Liberation,
    Phantom,
    DodgeCounter,
    Variation,
    Healing,
    SkillCreateHealing,
    TuneBreak,
}

impl DamageAction {
    pub fn from_tag(tag: &str) -> Option<Self> {
        Some(match tag {
            "cast_damage" => Self::Damage,
            "cast_attack" => Self::Attack,
            "cast_hit" => Self::Heavy,
            "cast_skill" => Self::Skill,
            "cast_liberation" => Self::Liberation,
            "cast_phantom" => Self::Phantom,
            "cast_dodge_counter" => Self::DodgeCounter,
            "cast_variation" => Self::Variation,
            "cast_healing" => Self::Healing,
            "skill_create_healing" => Self::SkillCreateHealing,
            "cast_tune_break" => Self::TuneBreak,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Damage => "造成伤害",
            Self::Attack => "施放普攻",
            Self::Heavy => "施放重击",
            Self::Skill => "施放共鸣技能",
            Self::Liberation => "施放共鸣解放",
            Self::Phantom => "施放声骸技能",
            Self::DodgeCounter => "施放闪避反击",
            Self::Variation => "施放变奏技能",
            Self::Healing => "施放治疗",
            Self::SkillCreateHealing => "共鸣技能治疗",
            Self::TuneBreak => "施放谐度破坏技",
        }
    }
}

/// 暴击结算模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CriticalDisposition {
    Normal,
    Guaranteed,
    SourceCriticalOnly,
}

/// 单条伤害计算结果投影。
#[derive(Clone, Debug, PartialEq)]
pub struct DamageProjection {
    pub role_id: u32,
    pub entry_number: u8,
    pub title: String,
    pub element: Attribute,
    pub basis: BattleBasis,
    pub actions: Vec<DamageAction>,
    pub effective_basis: f64,
    pub other_basis_ratio: f64,
    pub echo_basis_ratio: f64,
    pub basis_flat: f64,
    pub skill_multiplier: f64,
    pub skill_ratio: f64,
    pub skill_ratio_desc: f64,
    pub damage_bonus: f64,
    pub damage_deepen: f64,
    pub easy_damage: f64,
    pub final_damage: f64,
    pub crit_rate: f64,
    pub crit_damage_multiplier: f64,
    pub defense_multiplier: f64,
    pub resistance_multiplier: f64,
    pub critical_damage: f64,
    pub expected_damage: f64,
    pub result_multiplicity: u32,
    pub critical_disposition: CriticalDisposition,
    pub effects: Vec<(String, String)>,
    pub notes_list: Vec<String>,
}

impl DamageProjection {
    pub fn display_rows(&self) -> Vec<(String, String)> {
        vec![
            (
                format!("有效{}", self.basis.label()),
                format!("{:.0}", self.effective_basis),
            ),
            (
                "技能倍率".into(),
                format!("{:.2}%", self.skill_multiplier * 100.0),
            ),
            (
                "倍率提升区".into(),
                format!(
                    "{:.1}% × {:.1}%",
                    (1.0 + self.skill_ratio) * 100.0,
                    (1.0 + self.skill_ratio_desc) * 100.0
                ),
            ),
            (
                "伤害加成区".into(),
                format!("{:.1}%", (1.0 + self.damage_bonus) * 100.0),
            ),
            (
                "伤害加深区".into(),
                format!("{:.1}%", (1.0 + self.damage_deepen) * 100.0),
            ),
            (
                "暴击 / 暴伤".into(),
                format!(
                    "{:.1}% / {:.1}%",
                    self.crit_rate * 100.0,
                    self.crit_damage_multiplier * 100.0
                ),
            ),
            (
                "防御 / 抗性区".into(),
                format!(
                    "{:.2}% / {:.2}%",
                    self.defense_multiplier * 100.0,
                    self.resistance_multiplier * 100.0
                ),
            ),
        ]
    }

    pub fn contribution_rows(&self) -> Vec<(String, String)> {
        self.effects.clone()
    }

    pub fn notes(&self) -> Vec<String> {
        self.notes_list.clone()
    }
}

/// 单条治疗量投影。
#[derive(Clone, Debug, PartialEq)]
pub struct HealingProjection {
    pub role_id: u32,
    pub entry_number: u8,
    pub title: String,
    pub basis: BattleBasis,
    pub actions: Vec<DamageAction>,
    pub effective_basis: f64,
    pub skill_expression: String,
    pub healing_bonus: f64,
    pub healing_value: f64,
    pub effects: Vec<(String, String)>,
    pub notes_list: Vec<String>,
}

impl HealingProjection {
    pub fn display_rows(&self) -> Vec<(String, String)> {
        vec![
            (
                format!("有效{}", self.basis.label()),
                format!("{:.0}", self.effective_basis),
            ),
            ("治疗倍率".into(), self.skill_expression.clone()),
            (
                "治疗效果加成".into(),
                format!("{:.1}%", self.healing_bonus * 100.0),
            ),
        ]
    }

    pub fn contribution_rows(&self) -> Vec<(String, String)> {
        self.effects.clone()
    }

    pub fn notes(&self) -> Vec<String> {
        self.notes_list.clone()
    }
}

/// 单条护盾量投影。
#[derive(Clone, Debug, PartialEq)]
pub struct ShieldProjection {
    pub role_id: u32,
    pub entry_number: u8,
    pub title: String,
    pub basis: BattleBasis,
    pub actions: Vec<DamageAction>,
    pub effective_basis: f64,
    pub skill_expression: String,
    pub shield_bonus: f64,
    pub shield_value: f64,
    pub effects: Vec<(String, String)>,
    pub notes_list: Vec<String>,
}

impl ShieldProjection {
    pub fn display_rows(&self) -> Vec<(String, String)> {
        vec![
            (
                format!("有效{}", self.basis.label()),
                format!("{:.0}", self.effective_basis),
            ),
            ("护盾倍率".into(), self.skill_expression.clone()),
            (
                "护盾加成".into(),
                format!("{:.1}%", self.shield_bonus * 100.0),
            ),
        ]
    }

    pub fn contribution_rows(&self) -> Vec<(String, String)> {
        self.effects.clone()
    }

    pub fn notes(&self) -> Vec<String> {
        self.notes_list.clone()
    }
}

/// 多段汇总方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DamageAggregation {
    ComponentIntegerSum,
    RawSumThenInteger,
}

/// 多段汇总伤害投影。
#[derive(Clone, Debug, PartialEq)]
pub struct CombinedDamageProjection {
    pub role_id: u32,
    pub entry_number: u8,
    pub title: String,
    pub aggregation: DamageAggregation,
    pub critical_damage: f64,
    pub expected_damage: f64,
    pub components: Vec<DamageProjection>,
    pub notes_list: Vec<String>,
}

impl CombinedDamageProjection {
    pub fn display_rows(&self) -> Vec<(String, String)> {
        vec![
            ("分段数量".into(), self.components.len().to_string()),
            (
                "暴击伤害合计".into(),
                format!("{:.0}", self.critical_damage),
            ),
            (
                "期望伤害合计".into(),
                format!("{:.0}", self.expected_damage),
            ),
        ]
    }

    pub fn notes(&self) -> Vec<String> {
        self.notes_list.clone()
    }
}

/// 多段独立展示伤害投影（例如 `"a + b"` 形式）。
#[derive(Clone, Debug, PartialEq)]
pub struct SplitDamageProjection {
    pub role_id: u32,
    pub entry_number: u8,
    pub title: String,
    pub components: Vec<DamageProjection>,
    pub notes_list: Vec<String>,
}

impl SplitDamageProjection {
    pub fn display_rows(&self) -> Vec<(String, String)> {
        vec![("独立分段数".into(), self.components.len().to_string())]
    }

    pub fn notes(&self) -> Vec<String> {
        self.notes_list.clone()
    }
}

/// 未解锁条目投影（例如需要特定共鸣链才解锁的治疗/伤害）。
#[derive(Clone, Debug, PartialEq)]
pub struct LockedProjection {
    pub role_id: u32,
    pub entry_number: u8,
    pub title: String,
    pub confirmed_chain: u8,
    pub required_chain: u8,
    pub known_value: f64,
}

/// 统一战斗结算结果枚举。
#[derive(Clone, Debug, PartialEq)]
pub enum BattleOutcome {
    Damage(DamageProjection),
    CombinedDamage(CombinedDamageProjection),
    SplitDamage(SplitDamageProjection),
    Healing(HealingProjection),
    Shield(ShieldProjection),
    Locked(LockedProjection),
}

/// 含队伍摘要的完整战斗结算投影。
#[derive(Clone, Debug, PartialEq)]
pub struct OutcomeBattleProjection {
    pub outcome: BattleOutcome,
    pub team: TeamSummary,
}

/// 单条伤害计算投影（兼容旧版 `calculate_battle` 调用入口）。
#[derive(Clone, Debug, PartialEq)]
pub struct BattleProjection {
    pub damage: DamageProjection,
    pub team: TeamSummary,
}

impl BattleProjection {
    pub fn notes(&self) -> Vec<String> {
        let mut notes = self.damage.notes();
        for note in &self.team.notes {
            if !notes.contains(note) {
                notes.push(note.clone());
            }
        }
        notes
    }
}

/// 新版角色面板 (`panel_v2`) 使用的精简伤害参考单行。
#[derive(Clone, Debug, PartialEq)]
pub enum PanelDamageKind {
    /// 常规伤害（双列：暴击值 + 期望值）。
    Damage { crit: u64, expected: u64 },
    /// 治疗量（单列数值）。
    Healing { value: u64 },
    /// 护盾量（单列数值）。
    Shield { value: u64 },
}

/// 新版角色面板 (`panel_v2`) 展示用的单条伤害参考摘要。
#[derive(Clone, Debug, PartialEq)]
pub struct PanelDamageItem {
    pub entry_number: u8,
    pub title: String,
    pub kind: PanelDamageKind,
    /// 是否作为核心循环/排行项在面板上以鎏金高亮突出展示。
    pub highlight: bool,
    pub is_rank_entry: bool,
}
