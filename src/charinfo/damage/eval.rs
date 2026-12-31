//! 通用声明式伤害与队友组合规则执行器。
//!
//! 统一执行角色伤害条目、队友四层增益（角色增益 / 延奏 / 条件套装备 / 武器合鸣声骸）、
//! 武器动作钩子、合鸣阶段与终局结算、声骸技能与多段分支复制结算。

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, anyhow, bail, ensure};

use crate::{
    catalog::{Catalog, CatalogKind},
    charinfo::model::CharacterDetail,
};

use super::{
    schema::{DamageRulePack, Expr, FormatPart, FuncDef, RoleRule, Stmt, TeammateEquipSpec},
    state::{DamageState, eval_percent_expression, parse_flat_percent_pair},
    types::{
        EquipmentChoice, TeamMember, TeamMemberSummary, TeamOrigin, TeamSelection, TeamStateValue,
        TeamSummary,
    },
};

/// 单次执行最大递归深度与循环步数上限，防止异常外部规则导致死循环。
const MAX_CALL_DEPTH: usize = 24;
const MAX_LOOP_STEPS: usize = 256;

/// 运行期标量与容器值类型。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Val {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    List(Vec<Val>),
    Map(BTreeMap<String, Val>),
}

impl Val {
    pub(crate) fn is_truthy(&self) -> bool {
        match self {
            Self::Null => false,
            Self::Bool(b) => *b,
            Self::Num(n) => *n != 0.0 && !n.is_nan(),
            Self::Str(s) => !s.is_empty(),
            Self::List(l) => !l.is_empty(),
            Self::Map(m) => !m.is_empty(),
        }
    }

    pub(crate) fn as_f64(&self) -> Result<f64> {
        match self {
            Self::Num(n) => Ok(*n),
            Self::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
            Self::Str(s) => {
                let cleaned = s.trim().replace(',', "");
                if let Some(pct) = cleaned.strip_suffix('%') {
                    Ok(pct.parse::<f64>()? / 100.0)
                } else {
                    cleaned
                        .parse::<f64>()
                        .with_context(|| format!("无法将文本转换为数值: {s}"))
                }
            }
            Self::Null => Ok(0.0),
            other => bail!("期望数值类型，实际得到 {other:?}"),
        }
    }

    pub(crate) fn as_i64(&self) -> Result<i64> {
        Ok(self.as_f64()?.trunc() as i64)
    }

    pub(crate) fn as_str(&self) -> String {
        match self {
            Self::Null => String::new(),
            Self::Bool(b) => {
                if *b {
                    "True".to_owned()
                } else {
                    "False".to_owned()
                }
            }
            Self::Num(n) => {
                if n.fract() == 0.0 && n.abs() < 1e15 {
                    format!("{:.0}", n)
                } else {
                    format!("{n}")
                }
            }
            Self::Str(s) => s.clone(),
            Self::List(l) => l.iter().map(Self::as_str).collect::<Vec<_>>().join(", "),
            Self::Map(_) => String::new(),
        }
    }

    fn key_str(&self) -> String {
        self.as_str()
    }

    fn eq_val(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Num(a), Self::Num(b)) => (a - b).abs() < 1e-12,
            (Self::Num(a), Self::Bool(b)) | (Self::Bool(b), Self::Num(a)) => {
                (*a - if *b { 1.0 } else { 0.0 }).abs() < 1e-12
            }
            (Self::Str(a), Self::Str(b)) => a == b,
            (Self::List(a), Self::List(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.eq_val(y))
            }
            _ => false,
        }
    }
}

/// 语句流控制信号。
enum Flow {
    Next,
    Break,
    Continue,
    Return(Val),
}

/// 当前规则方法所属上下文（用于分派 `self.*` 方法与武器谐振参数）。
#[derive(Clone)]
enum SelfContext {
    None,
    Sonata(String),
    Echo(u32),
    Weapon { id: u32, rank: u8 },
    Teammate { id: u32, rank: u8 },
}

/// 规则执行器上下文（承载主状态、多段派生状态、队伍配置与静态目录）。
pub(crate) struct Evaluator<'a> {
    pub pack: &'a DamageRulePack,
    pub catalog: &'a Catalog,
    pub detail: &'a CharacterDetail,
    pub role_rule: &'a RoleRule,
    pub team_selection: &'a TeamSelection,
    pub state: DamageState,
    /// 通过 `copy.deepcopy(attr)` 派生的子段状态表（如 `attr1`, `attr2`）。
    pub forks: BTreeMap<String, DamageState>,
    /// 本次实际生效的队友摘要（由 `apply_teammate_buff` 按实际解析结果填充）。
    pub resolved_members: Vec<TeamMemberSummary>,
    pub team_origin: TeamOrigin,
    pub formal_group: bool,
    /// 记录格式化文本到原始高精度浮点值的映射，供结果投影保留完整双精度。
    pub formatted_floats: BTreeMap<String, f64>,
    self_ctx: SelfContext,
    depth: usize,
}

impl<'a> Evaluator<'a> {
    pub(crate) fn new(
        pack: &'a DamageRulePack,
        catalog: &'a Catalog,
        detail: &'a CharacterDetail,
        role_rule: &'a RoleRule,
        team_selection: &'a TeamSelection,
        mut state: DamageState,
    ) -> Self {
        let team_origin = match team_selection {
            TeamSelection::EntryDefault => TeamOrigin::EntryDefault,
            TeamSelection::Solo => {
                state.has_explicit_team = true;
                state.group_mode = false;
                TeamOrigin::ExplicitSolo
            }
            TeamSelection::Override(members) => {
                state.has_explicit_team = true;
                state.group_mode = !members.is_empty();
                state.teammate_members = members.clone();
                state.teammate_char_ids = members
                    .iter()
                    .map(|m| m.role_id)
                    .filter(|&id| id != detail.role.role_id)
                    .collect();
                TeamOrigin::ExplicitOverride
            }
        };
        Self {
            pack,
            catalog,
            detail,
            role_rule,
            team_selection,
            state,
            forks: BTreeMap::new(),
            resolved_members: Vec::new(),
            team_origin,
            formal_group: false,
            formatted_floats: BTreeMap::new(),
            self_ctx: SelfContext::None,
            depth: 0,
        }
    }

    /// 执行角色某条伤害入口表达式，返回 `(crit_opt, expected_opt)`。
    pub(crate) fn run_entry(
        &mut self,
        call_expr: &Expr,
    ) -> Result<(Option<String>, Option<String>)> {
        let mut scope = BTreeMap::new();
        let val = self.eval_expr(call_expr, &mut scope)?;
        match val {
            Val::List(items) if items.len() == 2 => {
                let first = match &items[0] {
                    Val::Null => None,
                    other => Some(other.as_str()),
                };
                let second = match &items[1] {
                    Val::Null => None,
                    other => Some(other.as_str()),
                };
                Ok((first, second))
            }
            Val::Null => Ok((None, None)),
            other => Ok((None, Some(other.as_str()))),
        }
    }

    /// 构造本次战斗结算后的队伍摘要。
    pub(crate) fn build_team_summary(&self) -> TeamSummary {
        let mut notes = Vec::new();
        if !self.resolved_members.is_empty() {
            notes.push(
                "队友配置仅用于本次理论计算；延奏、领域与装备按规则窗口假设，不读取他人面板".into(),
            );
        } else if self.team_origin == TeamOrigin::ExplicitSolo && self.formal_group {
            notes.push("已指定单人模式，不施加任何队友增益".into());
        }
        TeamSummary {
            origin: self.team_origin,
            members: self.resolved_members.clone(),
            formal_group: self.formal_group,
            effective_group: self.state.group_mode || !self.resolved_members.is_empty(),
            notes,
        }
    }

    fn state_ref(&self, name: Option<&str>) -> Result<&DamageState> {
        match name {
            None | Some("attr") => Ok(&self.state),
            Some(other) => self
                .forks
                .get(other)
                .ok_or_else(|| anyhow!("未找到派生战斗状态: {other}")),
        }
    }

    fn state_mut(&mut self, name: Option<&str>) -> Result<&mut DamageState> {
        match name {
            None | Some("attr") => Ok(&mut self.state),
            Some(other) => self
                .forks
                .get_mut(other)
                .ok_or_else(|| anyhow!("未找到派生战斗状态: {other}")),
        }
    }

    fn exec_func(
        &mut self,
        func: &FuncDef,
        args: Vec<Val>,
        kwargs: BTreeMap<String, Val>,
        new_self: Option<SelfContext>,
    ) -> Result<Val> {
        ensure!(self.depth < MAX_CALL_DEPTH, "伤害规则调用深度超限");
        self.depth += 1;
        let prev_self = if let Some(ctx) = new_self {
            Some(std::mem::replace(&mut self.self_ctx, ctx))
        } else {
            None
        };

        let mut scope = BTreeMap::new();
        for (idx, param) in func.params.iter().enumerate() {
            if let Some(val) = kwargs.get(param) {
                scope.insert(param.clone(), val.clone());
            } else if let Some(val) = args.get(idx) {
                scope.insert(param.clone(), val.clone());
            } else if let Some(def_expr) = func.defaults.get(param) {
                let def_val = self.eval_expr(def_expr, &mut scope)?;
                scope.insert(param.clone(), def_val);
            } else {
                scope.insert(param.clone(), Val::Null);
            }
        }
        // 记录是否为常规多人群体场景（默认 `isGroup = True`）。
        if let Some(Val::Bool(true)) = scope.get("isGroup") {
            self.formal_group = true;
            if self.team_origin != TeamOrigin::ExplicitSolo {
                self.state.group_mode = true;
            }
        }

        let result = self.exec_block(&func.body, &mut scope);
        self.depth -= 1;
        if let Some(prev) = prev_self {
            self.self_ctx = prev;
        }

        match result? {
            Flow::Return(v) => Ok(v),
            _ => Ok(Val::Null),
        }
    }

    fn exec_block(&mut self, stmts: &[Stmt], scope: &mut BTreeMap<String, Val>) -> Result<Flow> {
        for stmt in stmts {
            match self.exec_stmt(stmt, scope)? {
                Flow::Next => {}
                other => return Ok(other),
            }
        }
        Ok(Flow::Next)
    }

    fn exec_stmt(&mut self, stmt: &Stmt, scope: &mut BTreeMap<String, Val>) -> Result<Flow> {
        match stmt {
            Stmt::Set { name, expr } => {
                let v = self.eval_expr(expr, scope)?;
                scope.insert(name.clone(), v);
                Ok(Flow::Next)
            }
            Stmt::Unpack { names, expr } => {
                let v = self.eval_expr(expr, scope)?;
                match v {
                    Val::List(items) if items.len() == names.len() => {
                        for (name, item) in names.iter().zip(items) {
                            scope.insert(name.clone(), item);
                        }
                    }
                    _ => bail!("解包赋值元素数量不匹配: {names:?}"),
                }
                Ok(Flow::Next)
            }
            Stmt::SetAttr { field, expr } => {
                let v = self.eval_expr(expr, scope)?;
                self.write_attr_field(field, v)?;
                Ok(Flow::Next)
            }
            Stmt::SetBasis(expr) => {
                let v = self.eval_expr(expr, scope)?.as_str();
                self.state.char_template = v;
                Ok(Flow::Next)
            }
            Stmt::SetDamageType(expr) => {
                let v = self.eval_expr(expr, scope)?.as_str();
                self.state.char_damage = v;
                Ok(Flow::Next)
            }
            Stmt::SetCharAttr(expr) => {
                let v = self.eval_expr(expr, scope)?.as_str();
                self.state.char_attr = v;
                Ok(Flow::Next)
            }
            Stmt::SetFlag {
                flag,
                value,
                target_attr,
            } => {
                self.state_mut(target_attr.as_deref())?
                    .set_flag(flag, *value);
                Ok(Flow::Next)
            }
            Stmt::AddStat {
                stat,
                value,
                title,
                msg,
                target_attr,
            } => {
                let num = self.eval_expr(value, scope)?.as_f64()?;
                let title_s = match title {
                    Some(e) => Some(self.eval_expr(e, scope)?.as_str()),
                    None => None,
                };
                let msg_s = match msg {
                    Some(e) => Some(self.eval_expr(e, scope)?.as_str()),
                    None => None,
                };
                let st = self.state_mut(target_attr.as_deref())?;
                st.add_stat(stat, num)?;
                if let (Some(t), Some(m)) = (title_s, msg_s) {
                    st.add_effect(t, m);
                }
                Ok(Flow::Next)
            }
            Stmt::SkillMulti {
                mode,
                value,
                title,
                msg,
            } => {
                let raw = self.eval_expr(value, scope)?;
                let title_s = match title {
                    Some(e) => Some(self.eval_expr(e, scope)?.as_str()),
                    None => None,
                };
                let msg_s = match msg {
                    Some(e) => Some(self.eval_expr(e, scope)?.as_str()),
                    None => None,
                };
                match mode.as_str() {
                    "add_skill_multi" => {
                        let v = eval_skill_multi_val(&raw)?;
                        self.state.skill_multi += v;
                    }
                    "set_skill_multi" => {
                        let v = eval_skill_multi_val(&raw)?;
                        self.state.skill_multi = v;
                    }
                    "add_healing_skill_multi" => {
                        let (v1, p1) = parse_flat_percent_pair(&self.state.healing_skill_multi)?;
                        let (v2, p2) = parse_flat_percent_pair(&raw.as_str())?;
                        self.state.healing_skill_multi = format!("{}+{}%", v1 + v2, p1 + p2);
                    }
                    "add_shield_skill_multi" => {
                        let (v1, p1) = parse_flat_percent_pair(&self.state.shield_skill_multi)?;
                        let (v2, p2) = parse_flat_percent_pair(&raw.as_str())?;
                        self.state.shield_skill_multi = format!("{}+{}%", v1 + v2, p1 + p2);
                    }
                    other => bail!("未知技能倍率操作: {other}"),
                }
                if let (Some(t), Some(m)) = (title_s, msg_s) {
                    self.state.add_effect(t, m);
                }
                Ok(Flow::Next)
            }
            Stmt::AddEffect {
                title,
                msg,
                target_attr,
            } => {
                let t = self.eval_expr(title, scope)?.as_str();
                let m = self.eval_expr(msg, scope)?.as_str();
                self.state_mut(target_attr.as_deref())?.add_effect(t, m);
                Ok(Flow::Next)
            }
            Stmt::PhantomDmgBonus {
                need_phantom,
                need_element,
            } => {
                let np = self.eval_expr(need_phantom, scope)?.is_truthy();
                let ne = self.eval_expr(need_element, scope)?.is_truthy();
                self.state.apply_phantom_dmg_bonus(np, ne);
                Ok(Flow::Next)
            }
            Stmt::SetDefaultTeam(exprs) => {
                // 仅当调用方选择「条目默认」时采纳默认队友；显式单人/自定义换队友时跳过。
                if self.team_origin == TeamOrigin::EntryDefault && !self.state.has_explicit_team {
                    let mut members = Vec::new();
                    for expr in exprs {
                        let v = self.eval_expr(expr, scope)?;
                        if let Some(m) = parse_default_team_tuple(&v)
                            && m.role_id != self.detail.role.role_id
                        {
                            members.push(m);
                        }
                    }
                    self.state.teammate_char_ids = members.iter().map(|m| m.role_id).collect();
                    self.state.teammate_members = members;
                    self.formal_group = true;
                    self.state.group_mode = true;
                }
                Ok(Flow::Next)
            }
            Stmt::AddTeammateId(expr) => {
                let v = self.eval_expr(expr, scope)?;
                match v {
                    Val::Num(n) => {
                        let id = n.trunc() as u32;
                        if id != self.detail.role.role_id
                            && !self.state.teammate_char_ids.contains(&id)
                        {
                            self.state.teammate_char_ids.push(id);
                        }
                    }
                    Val::List(items) => {
                        for item in items {
                            if let Ok(id) = item.as_i64() {
                                let id = id as u32;
                                if id != self.detail.role.role_id
                                    && !self.state.teammate_char_ids.contains(&id)
                                {
                                    self.state.teammate_char_ids.push(id);
                                }
                            }
                        }
                    }
                    _ => {}
                }
                Ok(Flow::Next)
            }
            Stmt::ApplyTeammateBuff(_) => {
                self.apply_teammate_buffs()?;
                Ok(Flow::Next)
            }
            Stmt::PhaseDamage { actions, is_group } => {
                let acts = val_to_string_list(&self.eval_expr(actions, scope)?);
                let ig = self.eval_expr(is_group, scope)?.is_truthy() || self.state.group_mode;
                self.state.record_actions(&acts);
                self.apply_phase_damage(&acts, ig)?;
                Ok(Flow::Next)
            }
            Stmt::EchoDamage { is_group } => {
                let ig = self.eval_expr(is_group, scope)?.is_truthy() || self.state.group_mode;
                self.apply_echo_damage(ig)?;
                Ok(Flow::Next)
            }
            Stmt::WeaponDamage { actions, is_group } => {
                let acts = val_to_string_list(&self.eval_expr(actions, scope)?);
                let ig = self.eval_expr(is_group, scope)?.is_truthy() || self.state.group_mode;
                self.state.record_actions(&acts);
                self.apply_weapon_damage(&acts, ig)?;
                Ok(Flow::Next)
            }
            Stmt::ForkAttr { dst, src } => {
                let cloned = self.state_ref(Some(src.as_str()))?.clone();
                self.forks.insert(dst.clone(), cloned);
                Ok(Flow::Next)
            }
            Stmt::ExtendEffects { dst, src, start } => {
                let start_idx = self.eval_expr(start, scope)?.as_i64()?.max(0) as usize;
                let extra = {
                    let src_state = self.state_ref(Some(src.as_str()))?;
                    if start_idx < src_state.effects.len() {
                        src_state.effects[start_idx..].to_vec()
                    } else {
                        Vec::new()
                    }
                };
                self.state_mut(Some(dst.as_str()))?.effects.extend(extra);
                Ok(Flow::Next)
            }
            Stmt::SonataAppliedAdd { sonata, key } => {
                let s = self.eval_expr(sonata, scope)?.as_str();
                let k = self.eval_expr(key, scope)?.as_str();
                self.state.sonata_applied.insert((s, k));
                Ok(Flow::Next)
            }
            Stmt::ListPush { name, value } => {
                let v = self.eval_expr(value, scope)?;
                match scope
                    .entry(name.clone())
                    .or_insert_with(|| Val::List(vec![]))
                {
                    Val::List(list) => list.push(v),
                    other => *other = Val::List(vec![v]),
                }
                Ok(Flow::Next)
            }
            Stmt::If {
                cond,
                then,
                else_body,
            } => {
                if self.eval_expr(cond, scope)?.is_truthy() {
                    self.exec_block(then, scope)
                } else {
                    self.exec_block(else_body, scope)
                }
            }
            Stmt::While { cond, body } => {
                let mut steps = 0usize;
                while self.eval_expr(cond, scope)?.is_truthy() {
                    steps += 1;
                    ensure!(steps <= MAX_LOOP_STEPS, "伤害规则循环步数超限");
                    match self.exec_block(body, scope)? {
                        Flow::Next | Flow::Continue => {}
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                    }
                }
                Ok(Flow::Next)
            }
            Stmt::ForEach {
                index_var,
                var,
                iter,
                body,
            } => {
                let items = match self.eval_expr(iter, scope)? {
                    Val::List(l) => l,
                    Val::Map(m) => m.into_keys().map(Val::Str).collect(),
                    _ => Vec::new(),
                };
                ensure!(items.len() <= MAX_LOOP_STEPS, "伤害规则遍历长度超限");
                for (idx, item) in items.into_iter().enumerate() {
                    if let Some(iv) = index_var {
                        scope.insert(iv.clone(), Val::Num(idx as f64));
                    }
                    scope.insert(var.clone(), item);
                    match self.exec_block(body, scope)? {
                        Flow::Next | Flow::Continue => {}
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                    }
                }
                Ok(Flow::Next)
            }
            Stmt::Break(_) => Ok(Flow::Break),
            Stmt::Continue(_) => Ok(Flow::Continue),
            Stmt::Return(expr) => {
                let v = self.eval_expr(expr, scope)?;
                Ok(Flow::Return(v))
            }
            Stmt::Eval(expr) => {
                let _ = self.eval_expr(expr, scope)?;
                Ok(Flow::Next)
            }
        }
    }

    fn eval_expr(&mut self, expr: &Expr, scope: &mut BTreeMap<String, Val>) -> Result<Val> {
        match expr {
            Expr::Num(n) => Ok(Val::Num(*n)),
            Expr::Str(s) => Ok(Val::Str(s.clone())),
            Expr::Bool(b) => Ok(Val::Bool(*b)),
            Expr::Null(_) => Ok(Val::Null),
            Expr::Var(name) => Ok(scope.get(name).cloned().unwrap_or(Val::Null)),
            Expr::Field(field) => self.read_builtin_field(field),
            Expr::Attr(field) => self.read_attr_field(None, field),
            Expr::AttrOf(target, field) => self.read_attr_field(Some(target.as_str()), field),
            Expr::List(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(self.eval_expr(item, scope)?);
                }
                Ok(Val::List(out))
            }
            Expr::Map(pairs) => {
                let mut map = BTreeMap::new();
                for (k, v) in pairs {
                    let ks = self.eval_expr(k, scope)?.key_str();
                    let val = self.eval_expr(v, scope)?;
                    map.insert(ks, val);
                }
                Ok(Val::Map(map))
            }
            Expr::Format(parts) => {
                let mut out = String::new();
                for part in parts {
                    match part {
                        FormatPart::Literal { lit } => out.push_str(lit),
                        FormatPart::Value { expr, fmt } => {
                            let val = self.eval_expr(expr, scope)?;
                            let rendered = format_val(&val, fmt);
                            if let Val::Num(n) = val
                                && n.is_finite()
                            {
                                self.formatted_floats.insert(rendered.clone(), n);
                            }
                            out.push_str(&rendered);
                        }
                    }
                }
                Ok(Val::Str(out))
            }
            Expr::Unary(op, inner) => {
                let v = self.eval_expr(inner, scope)?;
                match op.as_str() {
                    "neg" => Ok(Val::Num(-v.as_f64()?)),
                    "not" => Ok(Val::Bool(!v.is_truthy())),
                    other => bail!("未知一元运算符: {other}"),
                }
            }
            Expr::Bin(op, left, right) => {
                // 短路逻辑运算符
                if op == "and" {
                    let lv = self.eval_expr(left, scope)?;
                    return if lv.is_truthy() {
                        self.eval_expr(right, scope)
                    } else {
                        Ok(lv)
                    };
                }
                if op == "or" {
                    let lv = self.eval_expr(left, scope)?;
                    return if lv.is_truthy() {
                        Ok(lv)
                    } else {
                        self.eval_expr(right, scope)
                    };
                }
                let lv = self.eval_expr(left, scope)?;
                let rv = self.eval_expr(right, scope)?;
                eval_bin_op(op, lv, rv)
            }
            Expr::Index(target, idx) => {
                // 动态支持 `echo_id_data[str(id)]...` 访问当前静态目录中的声骸技能参数表。
                if let Expr::Var(var_name) = target.as_ref()
                    && var_name == "echo_id_data"
                {
                    let iv = self.eval_expr(idx, scope)?;
                    let eid = iv.key_str().parse::<u32>().ok();
                    let val = eid
                        .and_then(|id| self.catalog.entry_for(CatalogKind::Echo, id))
                        .map(|e| json_to_val(&e.data))
                        .unwrap_or(Val::Null);
                    return Ok(val);
                }
                let tv = self.eval_expr(target, scope)?;
                let iv = self.eval_expr(idx, scope)?;
                match tv {
                    Val::List(list) => {
                        let i = iv.as_i64()?;
                        let pos = if i < 0 {
                            (list.len() as i64 + i).max(0) as usize
                        } else {
                            i as usize
                        };
                        Ok(list.get(pos).cloned().unwrap_or(Val::Null))
                    }
                    Val::Map(map) => Ok(map.get(&iv.key_str()).cloned().unwrap_or(Val::Null)),
                    Val::Str(s) => {
                        let i = iv.as_i64()? as usize;
                        Ok(s.chars()
                            .nth(i)
                            .map(|c| Val::Str(c.to_string()))
                            .unwrap_or(Val::Null))
                    }
                    _ => Ok(Val::Null),
                }
            }
            Expr::Cond {
                cond,
                then,
                else_val,
            } => {
                if self.eval_expr(cond, scope)?.is_truthy() {
                    self.eval_expr(then, scope)
                } else {
                    self.eval_expr(else_val, scope)
                }
            }
            Expr::Call(name, args) => self.eval_builtin_call(name, args, scope),
            Expr::HelperCall {
                name,
                args,
                kwargs,
                target_attr,
            } => {
                let mut eval_args = Vec::with_capacity(args.len());
                for a in args {
                    eval_args.push(self.eval_expr(a, scope)?);
                }
                let mut eval_kwargs = BTreeMap::new();
                for (k, v) in kwargs {
                    eval_kwargs.insert(k.clone(), self.eval_expr(v, scope)?);
                }

                // 若在队友方法内调用本地辅助函数（如 get_molten_num），从队友方法表查找。
                let func = if let SelfContext::Teammate { id, .. } = self.self_ctx
                    && let Some(tm) = self.pack.teammate(id)
                    && let Some(f) = tm.methods.get(name)
                {
                    f.clone()
                } else {
                    self.role_rule
                        .helpers
                        .get(name)
                        .cloned()
                        .ok_or_else(|| anyhow!("未找到角色辅助函数: {name}"))?
                };

                // 若以派生状态（如 `attr1`）为首参调用，临时切换主状态执行完毕后再写回。
                if let Some(fork_name) = target_attr.as_deref()
                    && let Some(forked) = self.forks.remove(fork_name)
                {
                    let saved = std::mem::replace(&mut self.state, forked);
                    let res = self.exec_func(&func, eval_args, eval_kwargs, None);
                    let updated = std::mem::replace(&mut self.state, saved);
                    self.forks.insert(fork_name.to_owned(), updated);
                    return res;
                }
                self.exec_func(&func, eval_args, eval_kwargs, None)
            }
            Expr::SelfMethod { name, args, kwargs } => {
                let mut eval_args = Vec::with_capacity(args.len());
                for a in args {
                    eval_args.push(self.eval_expr(a, scope)?);
                }
                let mut eval_kwargs = BTreeMap::new();
                for (k, v) in kwargs {
                    eval_kwargs.insert(k.clone(), self.eval_expr(v, scope)?);
                }
                let func = match &self.self_ctx {
                    SelfContext::Sonata(s) => self
                        .pack
                        .sonata(s)
                        .and_then(|r| r.methods.get(name))
                        .cloned(),
                    SelfContext::Echo(id) => self
                        .pack
                        .echo(*id)
                        .and_then(|r| r.methods.get(name))
                        .cloned(),
                    SelfContext::Weapon { id, .. } => self
                        .pack
                        .weapon(*id)
                        .and_then(|r| r.methods.get(name))
                        .cloned(),
                    SelfContext::Teammate { id, .. } => self
                        .pack
                        .teammate(*id)
                        .and_then(|r| r.methods.get(name))
                        .cloned(),
                    SelfContext::None => None,
                }
                .ok_or_else(|| anyhow!("当前对象缺少方法: {name}"))?;
                self.exec_func(&func, eval_args, eval_kwargs, None)
            }
            Expr::ListComp { var, iter, body } => {
                let items = match self.eval_expr(iter, scope)? {
                    Val::List(l) => l,
                    _ => Vec::new(),
                };
                let mut out = Vec::with_capacity(items.len());
                let prev = scope.get(var).cloned();
                for item in items {
                    scope.insert(var.clone(), item);
                    out.push(self.eval_expr(body, scope)?);
                }
                restore_var(scope, var, prev);
                Ok(Val::List(out))
            }
            Expr::Agg {
                kind,
                var,
                iter,
                cond,
                body,
            } => {
                let items = match self.eval_expr(iter, scope)? {
                    Val::List(l) => l,
                    Val::Map(m) => m.into_keys().map(Val::Str).collect(),
                    _ => Vec::new(),
                };
                let prev = scope.get(var).cloned();
                let res = match kind.as_str() {
                    "any" => {
                        let mut found = false;
                        for item in items {
                            scope.insert(var.clone(), item);
                            if self.eval_expr(cond, scope)?.is_truthy()
                                && self.eval_expr(body, scope)?.is_truthy()
                            {
                                found = true;
                                break;
                            }
                        }
                        Val::Bool(found)
                    }
                    "all" => {
                        let mut ok = true;
                        for item in items {
                            scope.insert(var.clone(), item);
                            if self.eval_expr(cond, scope)?.is_truthy()
                                && !self.eval_expr(body, scope)?.is_truthy()
                            {
                                ok = false;
                                break;
                            }
                        }
                        Val::Bool(ok)
                    }
                    "sum" => {
                        let mut acc = 0.0;
                        for item in items {
                            scope.insert(var.clone(), item);
                            if self.eval_expr(cond, scope)?.is_truthy() {
                                acc += self.eval_expr(body, scope)?.as_f64()?;
                            }
                        }
                        Val::Num(acc)
                    }
                    other => bail!("未知聚合操作: {other}"),
                };
                restore_var(scope, var, prev);
                Ok(res)
            }
        }
    }

    fn eval_builtin_call(
        &mut self,
        name: &str,
        args: &[Expr],
        scope: &mut BTreeMap<String, Val>,
    ) -> Result<Val> {
        let mut vals = Vec::with_capacity(args.len());
        for a in args {
            vals.push(self.eval_expr(a, scope)?);
        }
        match name {
            "min" => {
                let nums = flatten_nums(&vals)?;
                let v = nums.into_iter().fold(f64::INFINITY, f64::min);
                Ok(Val::Num(if v.is_finite() { v } else { 0.0 }))
            }
            "max" => {
                let nums = flatten_nums(&vals)?;
                let v = nums.into_iter().fold(f64::NEG_INFINITY, f64::max);
                Ok(Val::Num(if v.is_finite() { v } else { 0.0 }))
            }
            "sum" => {
                let nums = flatten_nums(&vals)?;
                Ok(Val::Num(nums.into_iter().sum()))
            }
            "abs" => Ok(Val::Num(vals[0].as_f64()?.abs())),
            "int" => Ok(Val::Num(vals[0].as_f64()?.trunc())),
            "float" => Ok(Val::Num(vals[0].as_f64()?)),
            "round" => {
                let n = vals[0].as_f64()?;
                let digits = vals.get(1).and_then(|v| v.as_i64().ok()).unwrap_or(0);
                let factor = 10f64.powi(digits as i32);
                Ok(Val::Num((n * factor).round() / factor))
            }
            "math_floor" => Ok(Val::Num(vals[0].as_f64()?.floor())),
            "math_ceil" => Ok(Val::Num(vals[0].as_f64()?.ceil())),
            "bool" => Ok(Val::Bool(vals.first().is_some_and(Val::is_truthy))),
            "str" => Ok(Val::Str(vals.first().map_or_else(String::new, Val::as_str))),
            "len" => match vals.first() {
                Some(Val::List(l)) => Ok(Val::Num(l.len() as f64)),
                Some(Val::Map(m)) => Ok(Val::Num(m.len() as f64)),
                Some(Val::Str(s)) => Ok(Val::Num(s.chars().count() as f64)),
                Some(Val::Num(n)) => Ok(Val::Num(*n)),
                _ => Ok(Val::Num(0.0)),
            },
            "set" | "list" | "tuple" => match vals.into_iter().next() {
                Some(Val::List(l)) => Ok(Val::List(l)),
                Some(Val::Map(m)) => Ok(Val::List(m.into_keys().map(Val::Str).collect())),
                _ => Ok(Val::List(Vec::new())),
            },
            "any" => match vals.first() {
                Some(Val::List(l)) => Ok(Val::Bool(l.iter().any(Val::is_truthy))),
                other => Ok(Val::Bool(other.is_some_and(Val::is_truthy))),
            },
            "all" => match vals.first() {
                Some(Val::List(l)) => Ok(Val::Bool(l.iter().all(Val::is_truthy))),
                other => Ok(Val::Bool(other.is_some_and(Val::is_truthy))),
            },
            "isdisjoint" => {
                let a = to_val_list(vals.first());
                let b = to_val_list(vals.get(1));
                let disjoint = !a.iter().any(|x| b.iter().any(|y| x.eq_val(y)));
                Ok(Val::Bool(disjoint))
            }
            "map_keys" => match vals.first() {
                Some(Val::Map(m)) => Ok(Val::List(
                    m.keys()
                        .map(|k| {
                            if let Ok(n) = k.parse::<f64>() {
                                Val::Num(n)
                            } else {
                                Val::Str(k.clone())
                            }
                        })
                        .collect(),
                )),
                _ => Ok(Val::List(Vec::new())),
            },
            "map_get" => {
                let key = vals.get(1).map_or_else(String::new, Val::key_str);
                let default = vals.get(2).cloned().unwrap_or(Val::Null);
                match vals.first() {
                    Some(Val::Map(m)) => Ok(m.get(&key).cloned().unwrap_or(default)),
                    _ => Ok(default),
                }
            }
            "str_join" => {
                let sep = vals[0].as_str();
                let list = to_val_list(vals.get(1));
                Ok(Val::Str(
                    list.iter().map(Val::as_str).collect::<Vec<_>>().join(&sep),
                ))
            }
            "str_replace" => {
                let s = vals[0].as_str();
                let from = vals[1].as_str();
                let to = vals[2].as_str();
                Ok(Val::Str(s.replace(&from, &to)))
            }
            "str_strip" => Ok(Val::Str(vals[0].as_str().trim().to_owned())),
            "str_rstrip" => {
                let s = vals[0].as_str();
                if let Some(pat) = vals.get(1) {
                    let p = pat.as_str();
                    Ok(Val::Str(s.trim_end_matches(|c| p.contains(c)).to_owned()))
                } else {
                    Ok(Val::Str(s.trim_end().to_owned()))
                }
            }
            "str_lstrip" => Ok(Val::Str(vals[0].as_str().trim_start().to_owned())),
            "str_split" => {
                let s = vals[0].as_str();
                let sep = vals.get(1).map(Val::as_str);
                let parts = match sep.as_deref() {
                    Some(sep) if !sep.is_empty() => {
                        s.split(sep).map(|p| Val::Str(p.to_owned())).collect()
                    }
                    _ => s
                        .split_whitespace()
                        .map(|p| Val::Str(p.to_owned()))
                        .collect(),
                };
                Ok(Val::List(parts))
            }
            "str_count" => {
                let s = vals[0].as_str();
                let pat = vals[1].as_str();
                Ok(Val::Num(s.matches(&pat).count() as f64))
            }
            "str_format" => {
                let mut tmpl = vals[0].as_str();
                for arg in &vals[1..] {
                    if let Some(pos) = tmpl.find("{}") {
                        tmpl.replace_range(pos..pos + 2, &arg.as_str());
                    }
                }
                Ok(Val::Str(tmpl))
            }
            "str_startswith" => Ok(Val::Bool(vals[0].as_str().starts_with(&vals[1].as_str()))),
            "str_endswith" => Ok(Val::Bool(vals[0].as_str().ends_with(&vals[1].as_str()))),
            "str_removesuffix" => {
                let s = vals[0].as_str();
                let suf = vals[1].as_str();
                Ok(Val::Str(s.strip_suffix(&suf).unwrap_or(&s).to_owned()))
            }
            "skill_level" => {
                let skill_type = vals[0].as_str();
                let skill = self
                    .detail
                    .skill_list
                    .iter()
                    .find(|s| s.skill.kind == skill_type)
                    .with_context(|| format!("角色技能列表缺少 {skill_type} 等级信息"))?;
                let idx = skill.level.saturating_sub(1) as usize;
                Ok(Val::Num(idx as f64))
            }
            "skill_multi_raw" => {
                let tree_id = vals[0].as_str();
                let param_id = vals[1].as_str();
                let level_idx = vals[2].as_i64()?.max(0) as usize;
                let text = self
                    .catalog
                    .entry_for(CatalogKind::Character, self.detail.role.role_id)
                    .and_then(|e| e.data["skillTree"].get(&tree_id))
                    .and_then(|t| t["skill"]["level"].get(&param_id))
                    .and_then(|l| l["param"].get(0))
                    .and_then(|row| row.get(level_idx))
                    .and_then(|v| v.as_str())
                    .unwrap_or("0");
                Ok(Val::Str(text.to_owned()))
            }
            "percent_expr" => {
                let s = vals[0].as_str();
                Ok(Val::Num(eval_percent_expression(&s)?))
            }
            "parse_skill_multi" => {
                let (flat, pct) = parse_flat_percent_pair(&vals[0].as_str())?;
                Ok(Val::List(vec![Val::Num(flat), Val::Num(pct)]))
            }
            "sum_percentages" => {
                let mut total = 0.0;
                for v in &vals {
                    total += eval_percent_expression(&v.as_str())?;
                }
                Ok(Val::Str(format!("{:.2}%", total * 100.0)))
            }
            "sum_numbers" => {
                let mut total = 0.0;
                for v in &vals {
                    total += v.as_f64()?;
                }
                Ok(Val::Num(total))
            }
            "add_comma_numbers" => {
                let mut total = 0.0;
                for v in &vals {
                    total += parse_comma_number(&v.as_str())?;
                }
                Ok(Val::Str(format_comma_f64(total)))
            }
            "parse_number" => Ok(Val::Num(parse_comma_number(&vals[0].as_str())?)),
            "check_char_id" => {
                let rid = self.detail.role.role_id as i64;
                let matched = match vals.first() {
                    Some(Val::Num(n)) => n.trunc() as i64 == rid,
                    Some(Val::List(l)) => l.iter().any(|x| x.as_i64().ok() == Some(rid)),
                    _ => false,
                };
                Ok(Val::Bool(matched))
            }
            "weapon_param" => {
                let idx = vals[0].as_i64()?.max(0) as usize;
                let (wid, rank) = self.active_weapon_id_and_rank();
                let val_str = self
                    .catalog
                    .entry_for(CatalogKind::Weapon, wid)
                    .and_then(|e| e.data["param"].get(idx))
                    .and_then(|row| row.get(rank.saturating_sub(1) as usize))
                    .and_then(|v| v.as_str())
                    .unwrap_or("0");
                Ok(Val::Str(val_str.to_owned()))
            }
            "weapon_rank_name" => {
                let (_, rank) = self.active_weapon_id_and_rank();
                Ok(Val::Str(format!("谐振{rank}阶")))
            }
            "weapon_title" => {
                let (wid, rank) = self.active_weapon_id_and_rank();
                let wname = self
                    .pack
                    .weapon(wid)
                    .map(|w| w.name.as_str())
                    .or_else(|| {
                        self.catalog
                            .entry_for(CatalogKind::Weapon, wid)
                            .map(|e| e.name.as_str())
                    })
                    .unwrap_or("武器");
                Ok(Val::Str(format!("{wname}-谐振{rank}阶")))
            }
            "sonata_param" => {
                let sname = vals[0].as_str();
                let idx = vals[1].as_i64()?.max(0) as usize;
                let val = self.lookup_sonata_param(&sname, idx).unwrap_or(0.0);
                Ok(Val::Num(val))
            }
            "sonata_applied_has" => {
                let sname = vals[0].as_str();
                let key = vals[1].as_str();
                Ok(Val::Bool(self.state.sonata_applied.contains(&(sname, key))))
            }
            "teammate_chain" => {
                let tid = vals[0].as_i64()? as u32;
                let found = self
                    .state
                    .teammate_members
                    .iter()
                    .find(|m| m.role_id == tid)
                    .map(|m| Val::Num(f64::from(m.chain)))
                    .unwrap_or(Val::Null);
                Ok(found)
            }
            "effects_len_handle" => {
                let target = vals[0].as_str();
                let len = self.state_ref(Some(&target))?.effects.len();
                Ok(Val::Num(len as f64))
            }
            "is_env_abnormal" => Ok(Val::Bool(self.state.is_env_abnormal())),
            "is_env_abnormal_deepen" => Ok(Val::Bool(self.state.is_env_abnormal_deepen())),
            "is_env_shifting" => Ok(Val::Bool(self.state.is_env_shifting())),
            "has_effect" => {
                let needle = vals[0].as_str();
                Ok(Val::Bool(
                    self.state
                        .effects
                        .iter()
                        .any(|(t, m)| t.contains(&needle) || m.contains(&needle)),
                ))
            }
            "calc_crit" => {
                self.finalize_sonatas()?;
                let ev = vals
                    .first()
                    .filter(|v| !matches!(v, Val::Null))
                    .map(Val::as_f64)
                    .transpose()?;
                Ok(Val::Num(self.state.calculate_crit_damage(ev)?))
            }
            "calc_expected" => {
                self.finalize_sonatas()?;
                let ev = vals
                    .first()
                    .filter(|v| !matches!(v, Val::Null))
                    .map(Val::as_f64)
                    .transpose()?;
                Ok(Val::Num(self.state.calculate_expected_damage(ev)?))
            }
            "calc_healing" => {
                let ev = vals
                    .first()
                    .filter(|v| !matches!(v, Val::Null))
                    .map(Val::as_f64)
                    .transpose()?
                    .unwrap_or_else(|| self.state.effective_basis_value());
                Ok(Val::Num(self.state.calculate_healing(ev)?))
            }
            "calc_shield" => {
                let ev = vals
                    .first()
                    .filter(|v| !matches!(v, Val::Null))
                    .map(Val::as_f64)
                    .transpose()?
                    .unwrap_or_else(|| self.state.effective_basis_value());
                Ok(Val::Num(self.state.calculate_shield(ev)?))
            }
            other => bail!("未知规则内置函数: {other}"),
        }
    }

    fn active_weapon_id_and_rank(&self) -> (u32, u8) {
        match self.self_ctx {
            SelfContext::Weapon { id, rank } => (id, rank),
            SelfContext::Teammate { id, rank } => {
                let wid = self
                    .pack
                    .teammate(id)
                    .and_then(|t| t.equip.weapon.as_ref())
                    .map(|w| w.id)
                    .unwrap_or(self.detail.weapon_data.weapon.weapon_id);
                (wid, rank)
            }
            _ => (
                self.detail.weapon_data.weapon.weapon_id,
                self.detail.weapon_data.reson_level.unwrap_or(1) as u8,
            ),
        }
    }

    fn lookup_sonata_param(&self, sonata_name: &str, index: usize) -> Option<f64> {
        let (_, entry) = self
            .catalog
            .iter_entries(CatalogKind::Sonata)
            .into_iter()
            .find(|(_, e)| e.name == sonata_name)?;
        let set_obj = entry.data["set"].as_object()?;
        let max_key = set_obj
            .keys()
            .filter_map(|k| k.parse::<u8>().ok())
            .max()?
            .to_string();
        let raw = set_obj.get(&max_key)?["param"].get(index)?.as_str()?;
        if let Some(pct) = raw.strip_suffix('%') {
            pct.parse::<f64>().ok().map(|v| v / 100.0)
        } else {
            raw.parse::<f64>().ok()
        }
    }

    fn read_builtin_field(&self, field: &str) -> Result<Val> {
        let d = self.detail;
        Ok(match field {
            "role_id" => Val::Num(f64::from(d.role.role_id)),
            "role_name" => Val::Str(d.role.role_name.clone()),
            "role_level" => Val::Num(f64::from(d.role.level)),
            "role_breach" => Val::Num(f64::from(
                d.role
                    .breach
                    .unwrap_or_else(|| default_breach(d.role.level)),
            )),
            "role_attr" => Val::Str(
                d.role
                    .attribute_name
                    .clone()
                    .unwrap_or_else(|| self.state.char_attr.clone()),
            ),
            "role_attr_id" => Val::Num(f64::from(d.role.attribute_id)),
            "role_weapon_type" => Val::Num(f64::from(d.role.weapon_type_id)),
            "chain_num" => {
                let c = d
                    .role
                    .chain_unlock_num
                    .unwrap_or_else(|| d.chain_list.iter().filter(|c| c.unlocked).count() as u32);
                Val::Num(f64::from(c))
            }
            "weapon_id" => Val::Num(f64::from(self.active_weapon_id_and_rank().0)),
            "weapon_rank" => Val::Num(f64::from(self.active_weapon_id_and_rank().1)),
            "weapon_level" => Val::Num(f64::from(d.weapon_data.level)),
            "weapon_breach" => Val::Num(f64::from(
                d.weapon_data
                    .breach
                    .unwrap_or_else(|| default_breach(d.weapon_data.level)),
            )),
            "weapon_name" => Val::Str(d.weapon_data.weapon.weapon_name.clone()),
            "phantom_attack_damage" => Val::Num(self.state.phantom_attack_damage),
            "phantom_hit_damage" => Val::Num(self.state.phantom_hit_damage),
            "phantom_skill_damage" => Val::Num(self.state.phantom_skill_damage),
            "phantom_liberation_damage" => Val::Num(self.state.phantom_liberation_damage),
            "phantom_phantom_damage" => Val::Num(self.state.phantom_phantom_damage),
            "phantom_heal_bonus" => Val::Num(self.state.phantom_heal_bonus),
            "phantom_element_bonus" => Val::Num(self.state.phantom_element_bonus),
            "sonatas" => Val::List(
                self.state
                    .sonatas
                    .iter()
                    .map(|(n, _)| Val::Str(n.clone()))
                    .collect(),
            ),
            other => bail!("未知内置字段: {other}"),
        })
    }

    fn read_attr_field(&self, target: Option<&str>, field: &str) -> Result<Val> {
        let s = self.state_ref(target)?;
        Ok(match field {
            "effect_attack" => Val::Num(s.effect_attack()),
            "effect_life" => Val::Num(s.effect_life()),
            "effect_def" => Val::Num(s.effect_def()),
            "base_atk" => Val::Num(s.base_atk()),
            "char_atk" => Val::Num(s.char_atk),
            "char_life" => Val::Num(s.char_life),
            "char_def" => Val::Num(s.char_def),
            "weapon_atk" => Val::Num(s.weapon_atk),
            "atk_percent" => Val::Num(s.atk_percent),
            "life_percent" => Val::Num(s.life_percent),
            "def_percent" => Val::Num(s.def_percent),
            "crit_rate" => Val::Num(s.crit_rate),
            "crit_dmg" => Val::Num(s.crit_dmg),
            "energy_regen" => Val::Num(s.energy_regen),
            "off_tune_buildup_rate" => Val::Num(s.off_tune_buildup_rate),
            "dmg_bonus" => Val::Num(s.dmg_bonus),
            "dmg_deepen" => Val::Num(s.dmg_deepen),
            "easy_damage" => Val::Num(s.easy_damage),
            "final_damage" => Val::Num(s.final_damage),
            "defense_ignore" => Val::Num(s.defense_ignore),
            "defense_reduction" => Val::Num(s.defense_reduction),
            "enemy_resistance" => Val::Num(s.enemy_resistance),
            "tune_break_boost" => Val::Num(s.tune_break_boost),
            "tune_strain_stack" => Val::Num(s.tune_strain_stack),
            "unison_stack" => Val::Num(s.unison_stack),
            "unison_stack_max" => Val::Num(s.unison_stack_max),
            "char_damage" => Val::Str(s.char_damage.clone()),
            "char_attr" => Val::Str(s.char_attr.clone()),
            "char_template" => Val::Str(s.char_template.clone()),
            "echo_id" => Val::Num(f64::from(s.echo_id)),
            "character_level" => Val::Num(f64::from(s.character_level)),
            "enemy_level" => Val::Num(f64::from(s.enemy_level)),
            "group_mode" => Val::Bool(s.group_mode),
            "teammate_char_ids" => Val::List(
                s.teammate_char_ids
                    .iter()
                    .map(|&id| Val::Num(f64::from(id)))
                    .collect(),
            ),
            flag => Val::Bool(s.flag(flag)),
        })
    }

    fn write_attr_field(&mut self, field: &str, val: Val) -> Result<()> {
        match field {
            "character_level" => self.state.character_level = val.as_i64()?.max(1) as u32,
            "enemy_defense_level" => self.state.enemy_defense_level = val.as_f64()?,
            "unison_stack_max" => self.state.unison_stack_max = val.as_f64()?,
            "unison_stack" => self.state.unison_stack = val.as_f64()?,
            "tune_strain_stack" => self.state.tune_strain_stack = val.as_f64()?,
            "tune_break_boost" => self.state.tune_break_boost = val.as_f64()?,
            "crit_rate" => self.state.crit_rate = val.as_f64()?,
            "crit_dmg" => self.state.crit_dmg = val.as_f64()?,
            "skill_multi" => self.state.skill_multi = val.as_f64()?,
            "char_damage" => self.state.char_damage = val.as_str(),
            "char_attr" => self.state.char_attr = val.as_str(),
            "char_template" => self.state.char_template = val.as_str(),
            "group_mode" => self.state.group_mode = val.is_truthy(),
            other => self.state.set_flag(other, val.is_truthy()),
        }
        Ok(())
    }

    /// 队友四层增益执行管线：角色自身增益 -> 延奏技能（写异常环境）-> 条件套装备解析 -> 装备增益。
    fn apply_teammate_buffs(&mut self) -> Result<()> {
        if self.state.teammate_buff_applied {
            return Ok(());
        }
        self.state.teammate_buff_applied = true;

        let members = match self.team_selection {
            TeamSelection::Solo => Vec::new(),
            TeamSelection::Override(m) => m.clone(),
            TeamSelection::EntryDefault => self.state.teammate_members.clone(),
        };
        if members.is_empty() {
            return Ok(());
        }

        // 确保 teammate_char_ids 完整包含本次实际队友（排除主角色自身）。
        let main_id = self.detail.role.role_id;
        for m in &members {
            if m.role_id != main_id && !self.state.teammate_char_ids.contains(&m.role_id) {
                self.state.teammate_char_ids.push(m.role_id);
            }
        }
        self.state.group_mode = true;

        for member in members {
            if member.role_id == main_id {
                continue;
            }
            let Some(tm_rule) = self.pack.teammate(member.role_id).cloned() else {
                continue;
            };

            // 合并该队友的可调状态默认值与用户覆盖值。
            let mut states_map = BTreeMap::new();
            for (k, spec) in &tm_rule.states {
                states_map.insert(k.clone(), json_to_val(&spec.default));
            }
            for (k, v) in &member.states {
                states_map.insert(k.clone(), team_state_to_val(v));
            }
            let states_val = Val::Map(states_map);

            if !member.character_buff {
                self.resolved_members.push(TeamMemberSummary {
                    role_id: member.role_id,
                    name: tm_rule.name.clone(),
                    chain: member.chain,
                    rank: member.rank,
                    character_buff: false,
                    outro: false,
                    sonata: "关".into(),
                    echo: "关".into(),
                    weapon: "关".into(),
                    states: member.states.clone(),
                });
                continue;
            }

            let tm_ctx = SelfContext::Teammate {
                id: tm_rule.id,
                rank: member.rank,
            };
            let call_args = vec![
                Val::Null, // attr 占位
                Val::Num(f64::from(member.chain)),
                Val::Num(f64::from(member.rank)),
                Val::Bool(true),
                states_val.clone(),
            ];

            // 1. 角色自身增益
            if let Some(buff_fn) = tm_rule.methods.get("_do_buff") {
                let _ = self.exec_func(
                    buff_fn,
                    call_args.clone(),
                    BTreeMap::new(),
                    Some(tm_ctx.clone()),
                )?;
            }

            // 2. 延奏技能（可写入环境位，供后续条件套判断）
            if member.outro
                && let Some(outro_fn) = tm_rule.methods.get("_do_outro")
            {
                let _ = self.exec_func(
                    outro_fn,
                    call_args.clone(),
                    BTreeMap::new(),
                    Some(tm_ctx.clone()),
                )?;
            }

            // 3. 解析条件套装备（顶层默认 + 首个命中的 case 覆盖）
            let (def_sonata, def_echo, def_weapon) =
                resolve_declared_equip(&self.state, &tm_rule.equip, member.chain);

            let resolved_sonata = match &member.sonata {
                EquipmentChoice::Disabled => None,
                EquipmentChoice::Explicit(s) => Some(s.clone()),
                EquipmentChoice::Default => def_sonata,
            };
            let resolved_echo_name = match &member.echo {
                EquipmentChoice::Disabled => None,
                EquipmentChoice::Explicit(eid) => {
                    self.pack.echo(*eid).map(|e| e.name.clone()).or_else(|| {
                        self.catalog
                            .entry_for(CatalogKind::Echo, *eid)
                            .map(|e| e.name.clone())
                    })
                }
                EquipmentChoice::Default => def_echo,
            };
            let resolved_weapon_id = match &member.weapon {
                EquipmentChoice::Disabled => None,
                EquipmentChoice::Explicit(wid) => Some(*wid),
                EquipmentChoice::Default => def_weapon,
            };

            // 4. 依次施加合鸣、声骸、武器的队友增益
            if let Some(sname) = &resolved_sonata
                && let Some(sonata_rule) = self.pack.sonata(sname).cloned()
                && let Some(tm_fn) = sonata_rule.methods.get("do_teammate")
            {
                let _ = self.exec_func(
                    tm_fn,
                    vec![Val::Null, Val::Str(tm_rule.name.clone()), Val::Bool(true)],
                    BTreeMap::new(),
                    Some(SelfContext::Sonata(sonata_rule.name.clone())),
                )?;
            }

            if let Some(ename) = &resolved_echo_name
                && let Some(echo_rule) = self.pack.echo_by_name(ename).cloned()
                && let Some(tm_fn) = echo_rule.methods.get("do_teammate")
            {
                let _ = self.exec_func(
                    tm_fn,
                    vec![Val::Null, Val::Str(tm_rule.name.clone()), Val::Bool(true)],
                    BTreeMap::new(),
                    Some(SelfContext::Echo(echo_rule.id)),
                )?;
            }

            if let Some(wid) = resolved_weapon_id
                && let Some(weapon_rule) = self.pack.weapon(wid).cloned()
                && let Some(tm_fn) = weapon_rule.methods.get("do_teammate")
            {
                let _ = self.exec_func(
                    tm_fn,
                    vec![Val::Null, Val::Str(tm_rule.name.clone()), Val::Bool(true)],
                    BTreeMap::new(),
                    Some(SelfContext::Weapon {
                        id: wid,
                        rank: member.rank,
                    }),
                )?;
            } else if !matches!(member.weapon, EquipmentChoice::Disabled)
                && let Some(w_fn) = tm_rule.methods.get("_do_weapon")
            {
                let _ = self.exec_func(w_fn, call_args, BTreeMap::new(), Some(tm_ctx))?;
            }

            let weapon_label = match resolved_weapon_id {
                Some(wid) => self
                    .pack
                    .weapon(wid)
                    .map(|w| w.name.clone())
                    .or_else(|| {
                        self.catalog
                            .entry_for(CatalogKind::Weapon, wid)
                            .map(|e| e.name.clone())
                    })
                    .unwrap_or_else(|| format!("武器#{wid}")),
                None => "无".into(),
            };

            self.resolved_members.push(TeamMemberSummary {
                role_id: member.role_id,
                name: tm_rule.name,
                chain: member.chain,
                rank: member.rank,
                character_buff: true,
                outro: member.outro,
                sonata: resolved_sonata.unwrap_or_else(|| "无".into()),
                echo: resolved_echo_name.unwrap_or_else(|| "无".into()),
                weapon: weapon_label,
                states: member.states,
            });
        }
        Ok(())
    }

    fn apply_phase_damage(&mut self, actions: &[String], is_group: bool) -> Result<()> {
        let sonatas = self.state.sonatas.clone();
        let actions_val = Val::List(actions.iter().cloned().map(Val::Str).collect());
        for (name, count) in sonatas {
            let Some(rule) = self.pack.sonata(&name).cloned() else {
                continue;
            };
            if count == rule.pieces
                && let Some(phase_fn) = rule.methods.get("do_phase")
            {
                let _ = self.exec_func(
                    phase_fn,
                    vec![
                        Val::Null,
                        Val::Null,
                        actions_val.clone(),
                        Val::Bool(is_group),
                    ],
                    BTreeMap::new(),
                    Some(SelfContext::Sonata(rule.name)),
                )?;
            }
        }
        Ok(())
    }

    fn finalize_sonatas(&mut self) -> Result<()> {
        if self.state.finalized_sonata {
            return Ok(());
        }
        self.state.finalized_sonata = true;
        let sonatas = self.state.sonatas.clone();
        for (name, count) in sonatas {
            let Some(rule) = self.pack.sonata(&name).cloned() else {
                continue;
            };
            if count == rule.pieces
                && let Some(fin_fn) = rule.methods.get("do_finalize")
            {
                let _ = self.exec_func(
                    fin_fn,
                    vec![Val::Null],
                    BTreeMap::new(),
                    Some(SelfContext::Sonata(rule.name)),
                )?;
            }
        }
        Ok(())
    }

    fn apply_echo_damage(&mut self, is_group: bool) -> Result<()> {
        let eid = self.state.echo_id;
        let Some(rule) = self.pack.echo(eid).cloned() else {
            return Ok(());
        };
        if let Some(fn_def) = rule
            .methods
            .get("do_echo")
            .or_else(|| rule.methods.get("damage"))
        {
            let _ = self.exec_func(
                fn_def,
                vec![Val::Null, Val::Bool(is_group)],
                BTreeMap::new(),
                Some(SelfContext::Echo(eid)),
            )?;
        }
        Ok(())
    }

    fn apply_weapon_damage(&mut self, actions: &[String], is_group: bool) -> Result<()> {
        let wid = self.detail.weapon_data.weapon.weapon_id;
        let rank = self.detail.weapon_data.reson_level.unwrap_or(1) as u8;
        let Some(rule) = self.pack.weapon(wid).cloned() else {
            return Ok(());
        };

        // 若武器直接覆写了 `do_action`（如镭射切变、西升等），优先执行该方法。
        if let Some(do_action_fn) = rule.methods.get("do_action") {
            let actions_val = Val::List(actions.iter().cloned().map(Val::Str).collect());
            let _ = self.exec_func(
                do_action_fn,
                vec![actions_val, Val::Null, Val::Bool(is_group)],
                BTreeMap::new(),
                Some(SelfContext::Weapon { id: wid, rank }),
            )?;
            return Ok(());
        }

        let mut dispatch: Vec<String> = actions.to_vec();
        if is_group {
            dispatch.push("cast_variation".into());
        }
        for flag in [
            "env_spectro",
            "env_aero_erosion",
            "env_havoc_bane",
            "env_fusion_burst",
            "env_glacio_chafe",
            "env_electro_flare",
            "trigger_shield",
        ] {
            if self.state.flag(flag) {
                dispatch.push(flag.into());
            }
        }
        dispatch.push("cast_phantom".into());
        dispatch.push("cast_tune_break".into());

        // 保序去重，命中返回真值的钩子后立即停止（与 WeaponAbstract.do_action 一致）。
        let mut seen = BTreeSet::new();
        for hook_name in dispatch {
            if !seen.insert(hook_name.clone()) {
                continue;
            }
            if let Some(hook_fn) = rule.methods.get(&hook_name) {
                let ret = self.exec_func(
                    hook_fn,
                    vec![Val::Null, Val::Bool(is_group)],
                    BTreeMap::new(),
                    Some(SelfContext::Weapon { id: wid, rank }),
                )?;
                if ret.is_truthy() {
                    break;
                }
            }
        }
        Ok(())
    }
}

fn resolve_declared_equip(
    state: &DamageState,
    declared: &TeammateEquipSpec,
    chain: u8,
) -> (Option<String>, Option<String>, Option<u32>) {
    let mut sonata = declared.sonata.clone();
    let mut echo = declared.echo.clone();
    let mut weapon = declared.weapon.as_ref().map(|w| w.id);

    for case in &declared.cases {
        let env_ok = case.env.as_deref().is_none_or(|e| state.flag(e));
        let dmg_ok = case
            .damage
            .as_deref()
            .is_none_or(|d| state.char_damage == d);
        let tpl_ok = case
            .template
            .as_deref()
            .is_none_or(|t| state.char_template == t);
        let chain_ok = case.chain.is_none_or(|c| chain >= c);
        if env_ok && dmg_ok && tpl_ok && chain_ok {
            if case.sonata.is_some() {
                sonata = case.sonata.clone();
            }
            if case.echo.is_some() {
                echo = case.echo.clone();
            }
            if let Some(w) = &case.weapon {
                weapon = Some(w.id);
            }
            break;
        }
    }
    (sonata, echo, weapon)
}

fn parse_default_team_tuple(val: &Val) -> Option<TeamMember> {
    match val {
        Val::Num(n) => Some(TeamMember::new(n.trunc() as u32, 0, 1)),
        Val::List(items) if !items.is_empty() => {
            let role_id = items[0].as_i64().ok()? as u32;
            let chain = items
                .get(1)
                .and_then(|v| v.as_i64().ok())
                .unwrap_or(0)
                .clamp(0, 6) as u8;
            let rank = items
                .get(2)
                .and_then(|v| v.as_i64().ok())
                .unwrap_or(1)
                .clamp(1, 5) as u8;
            Some(TeamMember::new(role_id, chain, rank))
        }
        _ => None,
    }
}

fn eval_skill_multi_val(val: &Val) -> Result<f64> {
    match val {
        Val::Num(n) => Ok(*n),
        Val::Str(s) => eval_percent_expression(s),
        other => other.as_f64(),
    }
}

fn eval_bin_op(op: &str, lv: Val, rv: Val) -> Result<Val> {
    Ok(match op {
        "+" => match (&lv, &rv) {
            (Val::Str(a), Val::Str(b)) => Val::Str(format!("{a}{b}")),
            (Val::List(a), Val::List(b)) => {
                let mut out = a.clone();
                out.extend(b.clone());
                Val::List(out)
            }
            _ => Val::Num(lv.as_f64()? + rv.as_f64()?),
        },
        "-" => Val::Num(lv.as_f64()? - rv.as_f64()?),
        "*" => Val::Num(lv.as_f64()? * rv.as_f64()?),
        "/" => {
            let r = rv.as_f64()?;
            ensure!(r != 0.0, "伤害规则除零");
            Val::Num(lv.as_f64()? / r)
        }
        "//" => {
            let r = rv.as_f64()?;
            ensure!(r != 0.0, "伤害规则整除零");
            Val::Num((lv.as_f64()? / r).floor())
        }
        "%" => {
            let r = rv.as_f64()?;
            ensure!(r != 0.0, "伤害规则取模零");
            Val::Num(lv.as_f64()? % r)
        }
        "==" => Val::Bool(lv.eq_val(&rv)),
        "!=" => Val::Bool(!lv.eq_val(&rv)),
        "<" => Val::Bool(lv.as_f64()? < rv.as_f64()?),
        "<=" => Val::Bool(lv.as_f64()? <= rv.as_f64()?),
        ">" => Val::Bool(lv.as_f64()? > rv.as_f64()?),
        ">=" => Val::Bool(lv.as_f64()? >= rv.as_f64()?),
        "in" => Val::Bool(val_contains(&rv, &lv)),
        "not_in" => Val::Bool(!val_contains(&rv, &lv)),
        other => bail!("未知二元运算符: {other}"),
    })
}

fn val_contains(container: &Val, needle: &Val) -> bool {
    match container {
        Val::List(l) => l.iter().any(|x| x.eq_val(needle)),
        Val::Map(m) => m.contains_key(&needle.key_str()),
        Val::Str(s) => s.contains(&needle.as_str()),
        _ => false,
    }
}

fn val_to_string_list(v: &Val) -> Vec<String> {
    match v {
        Val::List(l) => l.iter().map(Val::as_str).collect(),
        Val::Str(s) if !s.is_empty() => vec![s.clone()],
        _ => Vec::new(),
    }
}

fn to_val_list(v: Option<&Val>) -> Vec<Val> {
    match v {
        Some(Val::List(l)) => l.clone(),
        Some(Val::Map(m)) => m.keys().cloned().map(Val::Str).collect(),
        _ => Vec::new(),
    }
}

fn flatten_nums(vals: &[Val]) -> Result<Vec<f64>> {
    let mut out = Vec::new();
    for v in vals {
        match v {
            Val::List(l) => {
                for item in l {
                    out.push(item.as_f64()?);
                }
            }
            other => out.push(other.as_f64()?),
        }
    }
    Ok(out)
}

fn restore_var(scope: &mut BTreeMap<String, Val>, name: &str, prev: Option<Val>) {
    if let Some(v) = prev {
        scope.insert(name.to_owned(), v);
    } else {
        scope.remove(name);
    }
}

fn json_to_val(v: &serde_json::Value) -> Val {
    match v {
        serde_json::Value::Null => Val::Null,
        serde_json::Value::Bool(b) => Val::Bool(*b),
        serde_json::Value::Number(n) => Val::Num(n.as_f64().unwrap_or(0.0)),
        serde_json::Value::String(s) => Val::Str(s.clone()),
        serde_json::Value::Array(arr) => Val::List(arr.iter().map(json_to_val).collect()),
        serde_json::Value::Object(obj) => Val::Map(
            obj.iter()
                .map(|(k, val)| (k.clone(), json_to_val(val)))
                .collect(),
        ),
    }
}

fn team_state_to_val(v: &TeamStateValue) -> Val {
    match v {
        TeamStateValue::Bool(b) => Val::Bool(*b),
        TeamStateValue::Int(i) => Val::Num(f64::from(*i)),
        TeamStateValue::Choice(s) => Val::Str(s.clone()),
    }
}

fn default_breach(level: u32) -> u32 {
    match level {
        0..=20 => 0,
        21..=40 => 1,
        41..=50 => 2,
        51..=60 => 3,
        61..=70 => 4,
        71..=80 => 5,
        _ => 6,
    }
}

/// 格式化千分位整数字符串（如 `824,887`）。
pub(crate) fn format_comma_f64(value: f64) -> String {
    let rounded = value.round() as i64;
    let negative = rounded < 0;
    let digits = rounded.unsigned_abs().to_string();
    let len = digits.len();
    let mut out = String::with_capacity(len + len / 3 + usize::from(negative));
    if negative {
        out.push('-');
    }
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// 解析千分位数字文本（如 `"824,887"`）。
pub(crate) fn parse_comma_number(text: &str) -> Result<f64> {
    let cleaned = text.trim().replace(',', "");
    cleaned
        .parse::<f64>()
        .with_context(|| format!("无效伤害数字文本: {text}"))
}

/// 兼容 Python 常见 f-string 格式说明符（例如 `,.0f` / `.2f` / `.0f` / `g`）。
fn format_val(val: &Val, fmt: &str) -> String {
    if fmt.is_empty() {
        return val.as_str();
    }
    let Ok(n) = val.as_f64() else {
        return val.as_str();
    };
    if fmt == ",.0f" {
        return format_comma_f64(n);
    }
    if fmt == ".0f" {
        return format!("{n:.0}");
    }
    if fmt == ".1f" {
        return format!("{n:.1}");
    }
    if fmt == ".2f" {
        return format!("{n:.2}");
    }
    if fmt == "g" {
        let s = format!("{n:.4}");
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        return trimmed.to_owned();
    }
    val.as_str()
}
