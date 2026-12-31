//! 伤害与队友组合计算统一声明式规则 Schema，以及 `data/wuwann/damage/` 目录热加载逻辑。
//!
//! 所有角色伤害条目、队友增益/延奏/条件套、武器、合鸣套装与声骸效果共用同一套精简 JSON 规则结构，
//! 彻底告别硬编码 Rust 分批代码与旧版 SHA 死锁校验；新增角色只需放置 JSON 文件即可热生效。

use std::{collections::BTreeMap, path::Path};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;

/// 内置默认全量规则包（包含角色伤害、队友配置、武器、合鸣与声骸规则）。
const BUNDLED_RULES_JSON: &[u8] = include_bytes!("../../../assets/damage/rules.json");

/// 规则包总结构（支持内置默认与外部文件增量合并）。
#[derive(Clone, Debug, Default, Deserialize)]
pub(crate) struct DamageRulePack {
    #[serde(default = "default_format_version")]
    pub format_version: u32,
    /// 同模板角色别名映射（例如漂泊者男女主角互相复用伤害条目）。
    #[serde(default)]
    pub role_aliases: BTreeMap<String, u32>,
    /// 队友规则别名映射（例如男女主角共用队友增益）。
    #[serde(default)]
    pub teammate_aliases: BTreeMap<String, u32>,
    /// 合鸣套装规则（键为合鸣中文名）。
    #[serde(default)]
    pub sonatas: BTreeMap<String, SonataRule>,
    /// 声骸技能规则（键为声骸 ID 字符串）。
    #[serde(default)]
    pub echoes: BTreeMap<String, EchoRule>,
    /// 武器谐振与队友增益规则（键为武器 ID 字符串）。
    #[serde(default)]
    pub weapons: BTreeMap<String, WeaponRule>,
    /// 队友增益、延奏、可调状态与条件套声明（键为角色 ID 字符串）。
    #[serde(default)]
    pub teammates: BTreeMap<String, TeammateRule>,
    /// 角色伤害条目与辅助函数（键为角色 ID 字符串）。
    #[serde(default)]
    pub roles: BTreeMap<String, RoleRule>,
}

fn default_format_version() -> u32 {
    1
}

impl DamageRulePack {
    /// 加载内置默认规则包。
    pub(crate) fn bundled() -> Result<Self> {
        let pack: Self =
            serde_json::from_slice(BUNDLED_RULES_JSON).context("内置伤害规则包解析失败")?;
        ensure!(pack.format_version == 1, "不支持的伤害规则包格式版本");
        Ok(pack)
    }

    /// 加载内置默认规则包，并在 `data_dir/damage/` 存在覆盖文件时依次热加载合并，
    /// 返回合并后的规则包与实际生效的外部覆盖文件相对路径列表：
    /// 1. `data_dir/damage/rules.json`（整包覆盖）
    /// 2. `data_dir/damage/equipment.json`（武器/套装/声骸覆盖）
    /// 3. `data_dir/damage/roles/*.json`（单角色伤害与队友规则覆盖）
    pub(crate) fn load_detailed(data_dir: Option<&Path>) -> Result<(Self, Vec<String>)> {
        let mut pack = Self::bundled()?;
        let mut applied = Vec::new();
        let Some(root) = data_dir else {
            return Ok((pack, applied));
        };
        let damage_dir = root.join("damage");
        if !damage_dir.is_dir() {
            return Ok((pack, applied));
        }

        for file_name in ["rules.json", "equipment.json"] {
            let path = damage_dir.join(file_name);
            if path.is_file() {
                let bytes = std::fs::read(&path)
                    .with_context(|| format!("读取外部伤害规则失败: {}", path.display()))?;
                let overlay: Self = serde_json::from_slice(&bytes)
                    .with_context(|| format!("解析外部伤害规则失败: {}", path.display()))?;
                pack.merge(overlay);
                applied.push(format!("damage/{file_name}"));
            }
        }

        let roles_dir = damage_dir.join("roles");
        if roles_dir.is_dir() {
            let mut entries = std::fs::read_dir(&roles_dir)?
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
                .collect::<Vec<_>>();
            entries.sort();
            for path in entries {
                let fname = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("role.json");
                let bytes = std::fs::read(&path)
                    .with_context(|| format!("读取角色伤害规则失败: {}", path.display()))?;
                // 单文件既支持完整 RoleOverlay（同时带 role 与 teammate），也支持直接写单个 RoleRule。
                if let Ok(overlay) = serde_json::from_slice::<SingleRoleOverlay>(&bytes)
                    && (overlay.role.is_some() || overlay.teammate.is_some())
                {
                    if let Some(role) = overlay.role {
                        pack.roles.insert(role.role_id.to_string(), role);
                    }
                    if let Some(teammate) = overlay.teammate {
                        pack.teammates.insert(teammate.id.to_string(), teammate);
                    }
                    applied.push(format!("damage/roles/{fname}"));
                    continue;
                }
                let role: RoleRule = serde_json::from_slice(&bytes)
                    .with_context(|| format!("解析角色伤害规则失败: {}", path.display()))?;
                pack.roles.insert(role.role_id.to_string(), role);
                applied.push(format!("damage/roles/{fname}"));
            }
        }

        Ok((pack, applied))
    }

    fn merge(&mut self, other: Self) {
        self.role_aliases.extend(other.role_aliases);
        self.teammate_aliases.extend(other.teammate_aliases);
        self.sonatas.extend(other.sonatas);
        self.echoes.extend(other.echoes);
        self.weapons.extend(other.weapons);
        self.teammates.extend(other.teammates);
        self.roles.extend(other.roles);
    }

    /// 按角色 ID（自动兼容漂泊者男女主角别名）查找角色伤害定义。
    pub(crate) fn role(&self, role_id: u32) -> Option<&RoleRule> {
        let key = role_id.to_string();
        if let Some(rule) = self.roles.get(&key) {
            return Some(rule);
        }
        let target = self.role_aliases.get(&key)?;
        self.roles.get(&target.to_string())
    }

    /// 按角色 ID（自动兼容漂泊者男女主角别名）查找队友增益定义。
    pub(crate) fn teammate(&self, role_id: u32) -> Option<&TeammateRule> {
        let key = role_id.to_string();
        if let Some(rule) = self.teammates.get(&key) {
            return Some(rule);
        }
        let target = self.teammate_aliases.get(&key)?;
        self.teammates.get(&target.to_string())
    }

    /// 按武器 ID 查找武器规则。
    pub(crate) fn weapon(&self, weapon_id: u32) -> Option<&WeaponRule> {
        self.weapons.get(&weapon_id.to_string())
    }

    /// 按声骸 ID 查找声骸规则。
    pub(crate) fn echo(&self, echo_id: u32) -> Option<&EchoRule> {
        self.echoes.get(&echo_id.to_string())
    }

    /// 按名称查找带队友效果的声骸（用于队友默认声骸/自定义声骸覆盖）。
    pub(crate) fn echo_by_name(&self, name: &str) -> Option<&EchoRule> {
        let trimmed = name.trim().strip_prefix("共鸣回响·").unwrap_or(name.trim());
        self.echoes.values().find(|e| {
            let ename = e.name.strip_prefix("共鸣回响·").unwrap_or(&e.name);
            ename == trimmed || e.name == name.trim()
        })
    }

    /// 按名称查找合鸣套装规则。
    pub(crate) fn sonata(&self, name: &str) -> Option<&SonataRule> {
        self.sonatas.get(name)
    }
}

/// 单角色外部热更文件格式（可同时覆盖角色伤害条目与队友配置）。
#[derive(Clone, Debug, Deserialize)]
struct SingleRoleOverlay {
    #[serde(default)]
    role: Option<RoleRule>,
    #[serde(default)]
    teammate: Option<TeammateRule>,
}

/// 合鸣套装规则。
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct SonataRule {
    pub name: String,
    #[serde(default = "default_sonata_pieces")]
    pub pieces: u8,
    #[serde(default)]
    pub methods: BTreeMap<String, FuncDef>,
}

fn default_sonata_pieces() -> u8 {
    5
}

/// 声骸规则。
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct EchoRule {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub methods: BTreeMap<String, FuncDef>,
}

/// 武器规则。
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct WeaponRule {
    #[allow(dead_code)]
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub methods: BTreeMap<String, FuncDef>,
}

/// 队友可调状态声明。
#[derive(Clone, Debug, Deserialize)]
#[allow(dead_code)]
pub(crate) struct TeammateStateSpec {
    #[serde(rename = "type")]
    pub kind: String,
    pub default: Value,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub min: Option<i64>,
    #[serde(default)]
    pub max: Option<i64>,
    #[serde(default)]
    pub choices: Vec<String>,
}

/// 队友武器声明。
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct TeammateWeaponSpec {
    pub id: u32,
}

/// 队友条件套装备切换项。
#[derive(Clone, Debug, Default, Deserialize)]
pub(crate) struct TeammateEquipCase {
    #[serde(default)]
    pub env: Option<String>,
    #[serde(default)]
    pub damage: Option<String>,
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub chain: Option<u8>,
    #[serde(default)]
    pub sonata: Option<String>,
    #[serde(default)]
    pub echo: Option<String>,
    #[serde(default)]
    pub weapon: Option<TeammateWeaponSpec>,
}

/// 队友默认装备与条件套声明。
#[derive(Clone, Debug, Default, Deserialize)]
pub(crate) struct TeammateEquipSpec {
    #[serde(default)]
    pub sonata: Option<String>,
    #[serde(default)]
    pub echo: Option<String>,
    #[serde(default)]
    pub weapon: Option<TeammateWeaponSpec>,
    #[serde(default)]
    pub cases: Vec<TeammateEquipCase>,
}

/// 队友角色规则（同时服务于 `换队友` 战斗计算与 `ww队友配置` 说明图）。
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct TeammateRule {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    #[allow(dead_code)]
    pub star_level: Option<u8>,
    #[serde(default)]
    pub equip: TeammateEquipSpec,
    #[serde(default)]
    pub states: BTreeMap<String, TeammateStateSpec>,
    #[serde(default)]
    #[allow(dead_code)]
    pub targets: Vec<u32>,
    #[serde(default)]
    pub methods: BTreeMap<String, FuncDef>,
}

/// 角色伤害条目。
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct EntryRule {
    pub number: u8,
    pub title: String,
    pub call: Expr,
    /// 可选显式标记是否作为面板高亮核心项（缺省时由引擎按默认配队/排行条目自动判断）。
    #[serde(default)]
    pub highlight: Option<bool>,
}

/// 单个角色的完整伤害规则。
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct RoleRule {
    pub role_id: u32,
    #[serde(default)]
    pub rank_entry: Option<u8>,
    #[serde(default)]
    pub helpers: BTreeMap<String, FuncDef>,
    #[serde(default)]
    pub entries: Vec<EntryRule>,
}

/// 规则函数定义（含参数名、默认参数与语句体）。
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct FuncDef {
    #[serde(default)]
    pub params: Vec<String>,
    #[serde(default)]
    pub defaults: BTreeMap<String, Expr>,
    #[serde(default)]
    pub body: Vec<Stmt>,
}

/// 格式化模板片段。
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum FormatPart {
    Literal { lit: String },
    Value { expr: Expr, fmt: String },
}

/// 声明式语句节点。
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stmt {
    Set {
        name: String,
        expr: Expr,
    },
    Unpack {
        names: Vec<String>,
        expr: Expr,
    },
    SetAttr {
        field: String,
        expr: Expr,
    },
    SetBasis(Expr),
    SetDamageType(Expr),
    SetCharAttr(Expr),
    SetFlag {
        flag: String,
        value: bool,
        #[serde(default)]
        target_attr: Option<String>,
    },
    AddStat {
        stat: String,
        value: Expr,
        #[serde(default)]
        title: Option<Expr>,
        #[serde(default)]
        msg: Option<Expr>,
        #[serde(default)]
        target_attr: Option<String>,
    },
    SkillMulti {
        mode: String,
        value: Expr,
        #[serde(default)]
        title: Option<Expr>,
        #[serde(default)]
        msg: Option<Expr>,
    },
    AddEffect {
        title: Expr,
        msg: Expr,
        #[serde(default)]
        target_attr: Option<String>,
    },
    PhantomDmgBonus {
        need_phantom: Expr,
        need_element: Expr,
    },
    ApplyTeammateBuff(#[allow(dead_code)] bool),
    SetDefaultTeam(Vec<Expr>),
    AddTeammateId(Expr),
    PhaseDamage {
        actions: Expr,
        is_group: Expr,
    },
    EchoDamage {
        is_group: Expr,
    },
    WeaponDamage {
        actions: Expr,
        is_group: Expr,
    },
    ForkAttr {
        dst: String,
        src: String,
    },
    ExtendEffects {
        dst: String,
        src: String,
        start: Expr,
    },
    SonataAppliedAdd {
        sonata: Expr,
        key: Expr,
    },
    ListPush {
        name: String,
        value: Expr,
    },
    If {
        cond: Expr,
        then: Vec<Stmt>,
        #[serde(rename = "else", default)]
        else_body: Vec<Stmt>,
    },
    While {
        cond: Expr,
        body: Vec<Stmt>,
    },
    ForEach {
        #[serde(default)]
        index_var: Option<String>,
        var: String,
        iter: Expr,
        body: Vec<Stmt>,
    },
    Break(#[allow(dead_code)] bool),
    Continue(#[allow(dead_code)] bool),
    Return(Expr),
    #[serde(rename = "expr_stmt")]
    Eval(Expr),
}

/// 声明式表达式节点。
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Expr {
    Num(f64),
    Str(String),
    Bool(bool),
    Null(#[allow(dead_code)] bool),
    Var(String),
    Field(String),
    Attr(String),
    AttrOf(String, String),
    List(Vec<Expr>),
    Map(Vec<(Expr, Expr)>),
    Format(Vec<FormatPart>),
    Unary(String, Box<Expr>),
    Bin(String, Box<Expr>, Box<Expr>),
    Index(Box<Expr>, Box<Expr>),
    #[serde(rename = "if_expr")]
    Cond {
        cond: Box<Expr>,
        then: Box<Expr>,
        #[serde(rename = "else")]
        else_val: Box<Expr>,
    },
    Call(String, Vec<Expr>),
    HelperCall {
        name: String,
        #[serde(default)]
        args: Vec<Expr>,
        #[serde(default)]
        kwargs: BTreeMap<String, Expr>,
        #[serde(default)]
        target_attr: Option<String>,
    },
    SelfMethod {
        name: String,
        #[serde(default)]
        args: Vec<Expr>,
        #[serde(default)]
        kwargs: BTreeMap<String, Expr>,
    },
    ListComp {
        var: String,
        iter: Box<Expr>,
        body: Box<Expr>,
    },
    Agg {
        kind: String,
        var: String,
        iter: Box<Expr>,
        cond: Box<Expr>,
        body: Box<Expr>,
    },
}
