//! 鸣潮战斗状态机 `DamageState`：由常态面板投影初始化，封装全部乘区公式与 Buff 明细记录。

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};

use crate::charinfo::{
    combat::{Attribute, CombatProjection, CombatStat, ContributionSource, ContributionUnit},
    model::CharacterDetail,
};

use super::types::{BattleBasis, DamageAction, EnemyScenario, TeamMember};

const MAX_NUMBER: f64 = 1_000_000_000_000.0;

/// 单次战斗条目结算期间的可变属性状态机。
#[derive(Clone, Debug)]
pub(crate) struct DamageState {
    pub char_template: String,
    pub char_damage: String,
    pub char_attr: String,
    pub char_atk: f64,
    pub char_life: f64,
    pub char_def: f64,
    pub weapon_atk: f64,
    pub atk_percent: f64,
    pub atk_phantom_percent: f64,
    pub atk_flat: f64,
    pub life_percent: f64,
    pub life_phantom_percent: f64,
    pub life_flat: f64,
    pub def_percent: f64,
    pub def_phantom_percent: f64,
    pub def_flat: f64,
    pub skill_multi: f64,
    pub healing_skill_multi: String,
    pub shield_skill_multi: String,
    pub skill_ratio: f64,
    pub skill_ratio_desc: f64,
    pub dmg_bonus: f64,
    pub dmg_deepen: f64,
    pub easy_damage: f64,
    pub final_damage: f64,
    pub crit_rate: f64,
    pub crit_dmg: f64,
    pub energy_regen: f64,
    pub off_tune_buildup_rate: f64,
    pub tune_break_boost: f64,
    pub tune_strain_stack: f64,
    pub unison_stack: f64,
    pub unison_stack_max: f64,
    pub character_level: u32,
    pub enemy_level: u32,
    pub enemy_defense_level: f64,
    pub defense_reduction: f64,
    pub defense_ignore: f64,
    pub enemy_resistance: f64,
    /// 声骸与常态面板提供的各类型增伤明细（待 `set_phantom_dmg_bonus` 按当前伤害类型合入 `dmg_bonus`）。
    pub phantom_attack_damage: f64,
    pub phantom_hit_damage: f64,
    pub phantom_skill_damage: f64,
    pub phantom_liberation_damage: f64,
    pub phantom_phantom_damage: f64,
    pub phantom_heal_bonus: f64,
    pub phantom_element_bonus: f64,
    /// 首位声骸 ID 与已装备合鸣套装计数列表。
    pub echo_id: u32,
    pub sonatas: Vec<(String, u8)>,
    /// 已生效过的合鸣门槛记录（避免 phase 与 finalize 重复叠加）。
    pub sonata_applied: BTreeSet<(String, String)>,
    /// 环境与状态开关位。
    pub flags: BTreeMap<String, bool>,
    pub group_mode: bool,
    /// 队友角色 ID 列表（供角色/套装判断队友数量与构成）及本次显式队友配置。
    pub teammate_char_ids: Vec<u32>,
    pub teammate_members: Vec<TeamMember>,
    pub has_explicit_team: bool,
    pub teammate_buff_applied: bool,
    /// 记录的动作与 Buff 明细列表。
    pub actions: Vec<DamageAction>,
    pub effects: Vec<(String, String)>,
    pub finalized_sonata: bool,
}

impl DamageState {
    /// 从常态面板投影与角色装备快照构建干净的初始战斗状态。
    pub(crate) fn from_normal(
        detail: &CharacterDetail,
        normal: &CombatProjection,
        enemy: EnemyScenario,
    ) -> Result<Self> {
        let mut atk_percent = 0.0;
        let mut atk_phantom_percent = 0.0;
        let mut atk_flat = 0.0;
        let mut life_percent = 0.0;
        let mut life_phantom_percent = 0.0;
        let mut life_flat = 0.0;
        let mut def_percent = 0.0;
        let mut def_phantom_percent = 0.0;
        let mut def_flat = 0.0;

        for c in &normal.contributions {
            let is_echo = matches!(
                c.source,
                ContributionSource::EchoProperty { .. }
                    | ContributionSource::FirstEcho { .. }
                    | ContributionSource::Sonata { .. }
            );
            match (c.stat, c.unit) {
                (CombatStat::Attack, ContributionUnit::Ratio) => {
                    if is_echo {
                        atk_phantom_percent += c.applied_value;
                    } else {
                        atk_percent += c.applied_value;
                    }
                }
                (CombatStat::Attack, ContributionUnit::Flat) => {
                    if !matches!(
                        c.source,
                        ContributionSource::Character { .. }
                            | ContributionSource::WeaponBase { .. }
                    ) {
                        atk_flat += c.applied_value;
                    }
                }
                (CombatStat::Life, ContributionUnit::Ratio) => {
                    if is_echo {
                        life_phantom_percent += c.applied_value;
                    } else {
                        life_percent += c.applied_value;
                    }
                }
                (CombatStat::Life, ContributionUnit::Flat) => {
                    if !matches!(c.source, ContributionSource::Character { .. }) {
                        life_flat += c.applied_value;
                    }
                }
                (CombatStat::Defense, ContributionUnit::Ratio) => {
                    if is_echo {
                        def_phantom_percent += c.applied_value;
                    } else {
                        def_percent += c.applied_value;
                    }
                }
                (CombatStat::Defense, ContributionUnit::Flat)
                    if !matches!(c.source, ContributionSource::Character { .. }) =>
                {
                    def_flat += c.applied_value;
                }
                _ => {}
            }
        }

        // 统计首位声骸 ID 与各合鸣套装件数（按槽位首次出现顺序）。
        let mut echo_id = 0u32;
        let mut sonata_counts = BTreeMap::<String, u8>::new();
        let mut sonata_order = Vec::<String>::new();
        if let Some(slots) = detail
            .phantom_data
            .as_ref()
            .and_then(|p| p.equip_phantom_list.as_ref())
        {
            if let Some(Some(first)) = slots.first() {
                echo_id = first.phantom_prop.phantom_id;
            }
            for echo in slots.iter().flatten() {
                let name = &echo.fetter_detail.name;
                if !sonata_counts.contains_key(name) {
                    sonata_order.push(name.clone());
                }
                *sonata_counts.entry(name.clone()).or_default() += 1;
            }
        }
        let sonatas = sonata_order
            .into_iter()
            .map(|name| {
                let count = sonata_counts[&name];
                (name, count)
            })
            .collect();

        // 若常态面板已吃满某件套装（如无惧浪涛之勇、失序彼岸之梦等），记录已应用标记避免重复叠加。
        let mut sonata_applied = BTreeSet::new();
        for c in &normal.contributions {
            if let ContributionSource::Sonata { name, pieces } = &c.source
                && *pieces >= 3
            {
                let key = match c.stat {
                    CombatStat::Attack => Some("atk_percent"),
                    CombatStat::CritRate => Some("crit_rate"),
                    CombatStat::Element(_) | CombatStat::AllElements => Some("dmg_bonus"),
                    _ => None,
                };
                if let Some(tag) = key {
                    sonata_applied.insert((name.clone(), tag.to_owned()));
                }
            }
        }

        let totals = &normal.totals;
        let element_bonus = totals
            .element_bonuses
            .get(&normal.attribute)
            .copied()
            .unwrap_or(0.0);

        Ok(Self {
            char_template: "temp_atk".to_owned(),
            char_damage: String::new(),
            char_attr: normal.attribute.name().to_owned(),
            char_atk: normal.base_stats.character_attack,
            char_life: normal.base_stats.character_life,
            char_def: normal.base_stats.character_defense,
            weapon_atk: normal.base_stats.weapon_attack,
            atk_percent,
            atk_phantom_percent,
            atk_flat,
            life_percent,
            life_phantom_percent,
            life_flat,
            def_percent,
            def_phantom_percent,
            def_flat,
            skill_multi: 0.0,
            healing_skill_multi: "0+0%".to_owned(),
            shield_skill_multi: "0+0%".to_owned(),
            skill_ratio: 0.0,
            skill_ratio_desc: 0.0,
            dmg_bonus: 0.0,
            dmg_deepen: 0.0,
            easy_damage: 0.0,
            final_damage: 0.0,
            crit_rate: totals.crit_rate,
            crit_dmg: totals.crit_damage,
            energy_regen: totals.energy_regen,
            off_tune_buildup_rate: totals.off_tune_buildup_rate,
            tune_break_boost: 0.0,
            tune_strain_stack: 0.0,
            unison_stack: 0.0,
            unison_stack_max: 0.0,
            character_level: detail.role.level,
            enemy_level: enemy.level,
            enemy_defense_level: enemy.defense_level.factor(),
            defense_reduction: 0.0,
            defense_ignore: 0.0,
            enemy_resistance: enemy.resistance,
            phantom_attack_damage: totals.normal_attack_bonus,
            phantom_hit_damage: totals.heavy_attack_bonus,
            phantom_skill_damage: totals.skill_bonus,
            phantom_liberation_damage: totals.liberation_bonus,
            phantom_phantom_damage: totals.echo_bonus,
            phantom_heal_bonus: totals.healing_bonus,
            phantom_element_bonus: element_bonus,
            echo_id,
            sonatas,
            sonata_applied,
            flags: BTreeMap::new(),
            group_mode: false,
            teammate_char_ids: Vec::new(),
            teammate_members: Vec::new(),
            has_explicit_team: false,
            teammate_buff_applied: false,
            actions: Vec::new(),
            effects: vec![
                (
                    "敌人抗性".to_owned(),
                    format!("{}%", (enemy.resistance * 100.0).round() as i64),
                ),
                ("敌人等级".to_owned(), format!("{}级", enemy.level)),
                (
                    "敌人防御级别".to_owned(),
                    enemy.defense_level.label().to_owned(),
                ),
            ],
            finalized_sonata: false,
        })
    }

    pub(crate) fn base_atk(&self) -> f64 {
        self.char_atk + self.weapon_atk
    }

    pub(crate) fn effect_attack(&self) -> f64 {
        let base = self.base_atk();
        base + (base * self.atk_percent).trunc()
            + (base * self.atk_phantom_percent).trunc()
            + self.atk_flat
    }

    pub(crate) fn effect_life(&self) -> f64 {
        self.char_life
            + (self.char_life * self.life_percent).trunc()
            + (self.char_life * self.life_phantom_percent).trunc()
            + self.life_flat
    }

    pub(crate) fn effect_def(&self) -> f64 {
        self.char_def
            + (self.char_def * self.def_percent).trunc()
            + (self.char_def * self.def_phantom_percent).trunc()
            + self.def_flat
    }

    pub(crate) fn basis(&self) -> BattleBasis {
        BattleBasis::from_str_tag(&self.char_template)
    }

    pub(crate) fn effective_basis_value(&self) -> f64 {
        match self.basis() {
            BattleBasis::Attack => self.effect_attack(),
            BattleBasis::Life => self.effect_life(),
            BattleBasis::Defense => self.effect_def(),
        }
    }

    pub(crate) fn current_element(&self) -> Attribute {
        match self.char_attr.as_str() {
            "冷凝" => Attribute::Glacio,
            "热熔" => Attribute::Fusion,
            "导电" => Attribute::Electro,
            "气动" => Attribute::Aero,
            "衍射" => Attribute::Spectro,
            "湮灭" => Attribute::Havoc,
            _ => Attribute::Physical,
        }
    }

    pub(crate) fn flag(&self, name: &str) -> bool {
        self.flags.get(name).copied().unwrap_or(false)
    }

    pub(crate) fn set_flag(&mut self, name: &str, value: bool) {
        self.flags.insert(name.to_owned(), value);
    }

    pub(crate) fn is_env_abnormal(&self) -> bool {
        [
            "env_spectro",
            "env_aero_erosion",
            "env_havoc_bane",
            "env_fusion_burst",
            "env_glacio_chafe",
            "env_electro_flare",
        ]
        .iter()
        .any(|k| self.flag(k))
    }

    pub(crate) fn is_env_abnormal_deepen(&self) -> bool {
        [
            "env_spectro_deepen",
            "env_aero_erosion_deepen",
            "env_havoc_bane_deepen",
            "env_fusion_burst_deepen",
            "env_glacio_chafe_deepen",
            "env_electro_flare_deepen",
        ]
        .iter()
        .any(|k| self.flag(k))
    }

    pub(crate) fn is_env_shifting(&self) -> bool {
        [
            "env_tune_rupture",
            "env_tune_strain",
            "env_tune_concord",
            "env_hack",
        ]
        .iter()
        .any(|k| self.flag(k))
    }

    pub(crate) fn add_effect(&mut self, title: impl Into<String>, msg: impl Into<String>) {
        let title = title.into();
        let msg = msg.into();
        if !title.is_empty() && !msg.is_empty() {
            self.effects.push((title, msg));
        }
    }

    pub(crate) fn record_actions(&mut self, tags: &[String]) {
        for tag in tags {
            if let Some(action) = DamageAction::from_tag(tag)
                && !self.actions.contains(&action)
            {
                self.actions.push(action);
            }
        }
    }

    pub(crate) fn apply_phantom_dmg_bonus(&mut self, need_phantom: bool, need_element: bool) {
        if need_phantom {
            let bonus = match self.char_damage.as_str() {
                "attack_damage" => self.phantom_attack_damage,
                "hit_damage" => self.phantom_hit_damage,
                "skill_damage" => self.phantom_skill_damage,
                "liberation_damage" => self.phantom_liberation_damage,
                "phantom_damage" => self.phantom_phantom_damage,
                "heal_bonus" => self.phantom_heal_bonus,
                _ => 0.0,
            };
            self.dmg_bonus += bonus;
        }
        if need_element {
            self.dmg_bonus += self.phantom_element_bonus;
        }
    }

    pub(crate) fn add_stat(&mut self, stat: &str, value: f64) -> Result<()> {
        ensure!(value.is_finite(), "伤害增益数值无效");
        match stat {
            "dmg_bonus" => self.dmg_bonus += value,
            "atk_percent" => self.atk_percent += value,
            "atk_flat" => self.atk_flat += value,
            "life_percent" => self.life_percent += value,
            "life_flat" => self.life_flat += value,
            "def_percent" => self.def_percent += value,
            "def_flat" => self.def_flat += value,
            "crit_rate" => self.crit_rate += value,
            "crit_dmg" => self.crit_dmg += value,
            "dmg_deepen" => self.dmg_deepen += value,
            "easy_damage" => self.easy_damage += value,
            "final_damage" => self.final_damage += value,
            "skill_ratio" => self.skill_ratio += value,
            "skill_ratio_desc" => self.skill_ratio_desc += value,
            "defense_ignore" => self.defense_ignore += value,
            "defense_reduction" => self.defense_reduction += value,
            "enemy_resistance" => self.enemy_resistance += value,
            "energy_regen" => self.energy_regen += value,
            "off_tune_buildup_rate" => self.off_tune_buildup_rate += value,
            "tune_break_boost" => self.tune_break_boost += value,
            "tune_strain_stack" => self.tune_strain_stack += value,
            "unison_stack" => self.unison_stack += value,
            other => anyhow::bail!("未知战斗属性增量: {other}"),
        }
        Ok(())
    }

    /// 敌人防御减伤比。
    pub(crate) fn defense_ratio(&self) -> f64 {
        let enemy_defense = (f64::from(self.enemy_level) * 8.0 + 792.0) * self.enemy_defense_level;
        let char_defense = f64::from(self.character_level) * 8.0 + 800.0;
        char_defense
            / (char_defense
                + enemy_defense * (1.0 - self.defense_reduction) * (1.0 - self.defense_ignore))
    }

    /// 敌人抗性乘区。
    pub(crate) fn valid_enemy_resistance(&self) -> f64 {
        if self.enemy_resistance < 0.0 {
            1.0 - self.enemy_resistance / 2.0
        } else if self.enemy_resistance >= 0.8 {
            0.2 / (0.2 + self.enemy_resistance)
        } else {
            1.0 - self.enemy_resistance
        }
    }

    /// 暴击伤害结算。
    pub(crate) fn calculate_crit_damage(&self, effect_value: Option<f64>) -> Result<f64> {
        let base = effect_value.unwrap_or_else(|| self.effect_attack());
        let dmg = base
            * self.skill_multi
            * (1.0 + self.skill_ratio)
            * (1.0 + self.skill_ratio_desc)
            * (1.0 + self.dmg_bonus)
            * (1.0 + self.dmg_deepen)
            * (1.0 + self.easy_damage)
            * (1.0 + self.final_damage)
            * self.valid_enemy_resistance()
            * self.defense_ratio()
            * self.crit_dmg;
        ensure!(
            dmg.is_finite() && (0.0..=MAX_NUMBER).contains(&dmg),
            "暴击伤害计算结果超出有效范围"
        );
        Ok(dmg)
    }

    /// 期望伤害结算（暴击率大于 100% 时按必暴结算）。
    pub(crate) fn calculate_expected_damage(&self, effect_value: Option<f64>) -> Result<f64> {
        if self.crit_rate > 1.0 {
            return self.calculate_crit_damage(effect_value);
        }
        let base = effect_value.unwrap_or_else(|| self.effect_attack());
        let dmg = base
            * self.skill_multi
            * (1.0 + self.skill_ratio)
            * (1.0 + self.skill_ratio_desc)
            * (1.0 + self.dmg_bonus)
            * (1.0 + self.dmg_deepen)
            * (1.0 + self.easy_damage)
            * (1.0 + self.final_damage)
            * self.valid_enemy_resistance()
            * self.defense_ratio()
            * (self.crit_rate * (self.crit_dmg - 1.0) + 1.0);
        ensure!(
            dmg.is_finite() && (0.0..=MAX_NUMBER).contains(&dmg),
            "期望伤害计算结果超出有效范围"
        );
        Ok(dmg)
    }

    /// 治疗量结算。
    pub(crate) fn calculate_healing(&self, effect_value: f64) -> Result<f64> {
        let (flat, percent) = parse_flat_percent_pair(&self.healing_skill_multi)?;
        let val = (effect_value * (percent * 0.01) * (1.0 + self.skill_ratio_desc) + flat)
            * (1.0 + self.dmg_bonus);
        ensure!(
            val.is_finite() && (0.0..=MAX_NUMBER).contains(&val),
            "治疗量计算结果超出有效范围"
        );
        Ok(val)
    }

    /// 护盾量结算。
    pub(crate) fn calculate_shield(&self, effect_value: f64) -> Result<f64> {
        let (flat, percent) = parse_flat_percent_pair(&self.shield_skill_multi)?;
        let val = (effect_value * (percent * 0.01) * (1.0 + self.skill_ratio_desc) + flat)
            * (1.0 + self.dmg_bonus);
        ensure!(
            val.is_finite() && (0.0..=MAX_NUMBER).contains(&val),
            "护盾量计算结果超出有效范围"
        );
        Ok(val)
    }
}

/// 安全解析游戏内的百分比算术表达式（例如 `"22.38%+13.06%*4"`、`"(12.5%+8%)*2"`）。
pub(crate) fn eval_percent_expression(input: &str) -> Result<f64> {
    let trimmed = input.trim();
    ensure!(
        !trimmed.is_empty() && trimmed.len() <= 256,
        "技能倍率表达式长度无效"
    );

    struct Parser<'a> {
        bytes: &'a [u8],
        pos: usize,
    }
    impl Parser<'_> {
        fn skip_ws(&mut self) {
            while matches!(self.bytes.get(self.pos), Some(b' ' | b'\t' | b'\r' | b'\n')) {
                self.pos += 1;
            }
        }
        fn take(&mut self, b: u8) -> bool {
            self.skip_ws();
            if self.bytes.get(self.pos) == Some(&b) {
                self.pos += 1;
                true
            } else {
                false
            }
        }
        fn atom(&mut self, depth: u8) -> Result<f64> {
            self.skip_ws();
            if self.take(b'-') {
                return Ok(-self.atom(depth)?);
            }
            if self.take(b'+') {
                return self.atom(depth);
            }
            if self.take(b'(') {
                ensure!(depth < 12, "倍率表达式括号嵌套过深");
                let v = self.sum(depth + 1)?;
                ensure!(self.take(b')'), "倍率表达式缺少右括号");
                return if self.take(b'%') {
                    Ok(v / 100.0)
                } else {
                    Ok(v)
                };
            }
            let start = self.pos;
            while let Some(b) = self.bytes.get(self.pos) {
                if b.is_ascii_digit() || *b == b'.' {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            ensure!(self.pos > start, "倍率表达式缺少数字: {start}");
            let s = std::str::from_utf8(&self.bytes[start..self.pos])?;
            let mut v = s
                .parse::<f64>()
                .with_context(|| format!("倍率数字解析失败: {s}"))?;
            if self.take(b'%') {
                v /= 100.0;
            }
            Ok(v)
        }
        fn term(&mut self, depth: u8) -> Result<f64> {
            let mut acc = self.atom(depth)?;
            loop {
                if self.take(b'*') {
                    acc *= self.atom(depth)?;
                } else if self.take(b'/') {
                    let rhs = self.atom(depth)?;
                    ensure!(rhs != 0.0, "倍率表达式除零");
                    acc /= rhs;
                } else {
                    break;
                }
            }
            Ok(acc)
        }
        fn sum(&mut self, depth: u8) -> Result<f64> {
            let mut acc = self.term(depth)?;
            loop {
                if self.take(b'+') {
                    acc += self.term(depth)?;
                } else if self.take(b'-') {
                    acc -= self.term(depth)?;
                } else {
                    break;
                }
            }
            Ok(acc)
        }
    }

    let mut parser = Parser {
        bytes: trimmed.as_bytes(),
        pos: 0,
    };
    let val = parser.sum(0)?;
    parser.skip_ws();
    ensure!(
        parser.pos == parser.bytes.len() && val.is_finite(),
        "倍率表达式语法无效: {trimmed}"
    );
    Ok(val)
}

/// 解析治疗/护盾技能倍率 `"固定值+百分比%"`（例如 `"1313+5.97%"` 或 `"12.5%+500"`）。
pub(crate) fn parse_flat_percent_pair(input: &str) -> Result<(f64, f64)> {
    let trimmed = input.trim();
    if let Some((left, right)) = trimmed.split_once('+') {
        let l = left.trim();
        let r = right.trim();
        if let Some(pct) = r.strip_suffix('%') {
            return Ok((l.parse::<f64>()?, pct.parse::<f64>()?));
        }
        if let Some(pct) = l.strip_suffix('%') {
            return Ok((r.parse::<f64>()?, pct.parse::<f64>()?));
        }
        return Ok((l.parse::<f64>()?, r.parse::<f64>()?));
    }
    if let Some(pct) = trimmed.strip_suffix('%') {
        return Ok((0.0, pct.parse::<f64>()?));
    }
    Ok((trimmed.parse::<f64>().unwrap_or(0.0), 0.0))
}
