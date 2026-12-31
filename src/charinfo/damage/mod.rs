//! 鸣潮统一数据驱动伤害与队友组合引擎入口。
//!
//! 以内置默认规则包（`assets/damage/rules.json`）为基础，运行时支持从 `data/wuwann/damage/`
//! 热加载覆盖角色伤害、队友配置、武器、合鸣套装与声骸规则，彻底消除硬编码分批与 SHA 死锁。

mod eval;
pub(crate) mod schema;
mod state;
mod types;

use std::{collections::BTreeMap, path::Path, sync::Arc};

use anyhow::{Context, Result, bail, ensure};

use crate::{
    catalog::{Catalog, CatalogKind},
    charinfo::{combat::CombatArchive, model::CharacterDetail},
};

use self::{
    eval::{Evaluator, parse_comma_number},
    schema::DamageRulePack,
    state::DamageState,
};

pub use types::{
    BattleBasis, BattleOutcome, BattleProjection, BattleScenario, CombinedDamageProjection,
    CriticalDisposition, DAMAGE_RULES_VERSION, DamageAction, DamageAggregation, DamageProjection,
    DamageScenario, EnemyDefenseLevel, EnemyScenario, EquipmentChoice, HealingProjection,
    LockedProjection, OutcomeBattleProjection, PanelDamageItem, PanelDamageKind, ShieldProjection,
    SplitDamageProjection, TeamConfigurationSupport, TeamMember, TeamMemberSummary, TeamOrigin,
    TeamSelection, TeamStateValue, TeamSummary,
};

/// 统一伤害与队友规则引擎实例。
pub struct DamageArchive {
    catalog: Arc<Catalog>,
    normal: Arc<CombatArchive>,
    pack: Arc<DamageRulePack>,
}

impl DamageArchive {
    /// 仅使用内置默认规则包初始化引擎（用于离线测试与无数据目录场景）。
    pub fn from_catalog(catalog: &Arc<Catalog>) -> Result<Self> {
        Self::load(catalog, None)
    }

    /// 初始化引擎，并优先从 `data_dir/damage/` 热加载外部规则覆盖（缺失时平滑回退内置默认）。
    pub fn load(catalog: &Arc<Catalog>, data_dir: Option<&Path>) -> Result<Self> {
        Self::load_detailed(catalog, data_dir).map(|(archive, _)| archive)
    }

    /// 初始化引擎并返回实际生效的外部伤害覆盖文件相对路径列表。
    pub fn load_detailed(
        catalog: &Arc<Catalog>,
        data_dir: Option<&Path>,
    ) -> Result<(Self, Vec<String>)> {
        let normal = CombatArchive::from_catalog(catalog)?;
        let (pack, applied) = DamageRulePack::load_detailed(data_dir)?;
        Ok((
            Self {
                catalog: catalog.clone(),
                normal: Arc::new(normal),
                pack: Arc::new(pack),
            },
            applied,
        ))
    }

    /// 返回底层常态属性计算档案，供角色面板与词条汇总复用。
    #[must_use]
    pub fn normal_archive(&self) -> Arc<CombatArchive> {
        self.normal.clone()
    }

    /// 返回角色用于排行（全服/群内）的基准伤害条目序号（从 1 开始）。
    #[must_use]
    pub fn source_ranking_entry(&self, role_id: u32) -> Option<u8> {
        self.pack.role(role_id).and_then(|r| r.rank_entry)
    }

    /// 返回当前规则包内已适配的角色数量。
    #[must_use]
    pub fn supported_role_count(&self) -> usize {
        self.pack.roles.len()
    }

    /// 返回当前规则包底层的共享引用（供 `teamconfig` 说明图直接复用同一份数据源）。
    pub(crate) fn rule_pack(&self) -> &Arc<DamageRulePack> {
        &self.pack
    }

    /// 自动根据当前规则包生成 `ww队友配置` 所需的支持范围说明（零硬编码、与执行引擎强一致）。
    #[must_use]
    pub fn team_configuration_support(&self) -> TeamConfigurationSupport {
        let mut characters = BTreeMap::new();
        for tm in self.pack.teammates.values() {
            let mut caps = Vec::new();
            if tm.methods.contains_key("_do_buff") {
                caps.push("角色增益");
            }
            if tm.methods.contains_key("_do_outro") {
                caps.push("延奏");
            }
            if tm.equip.weapon.is_some() || tm.methods.contains_key("_do_weapon") {
                caps.push("专武");
            }
            if tm.equip.sonata.is_some() {
                caps.push("合鸣");
            }
            if tm.equip.echo.is_some() {
                caps.push("声骸");
            }
            let desc = if caps.is_empty() {
                "已支持入队计数".to_owned()
            } else {
                format!("已支持自定义换队友（{}）", caps.join(" / "))
            };
            characters.insert(tm.id, desc);
        }
        // 同步注册男女漂泊者别名
        for (alias_str, target_id) in &self.pack.teammate_aliases {
            if let Ok(alias_id) = alias_str.parse::<u32>()
                && let Some(desc) = characters.get(target_id).cloned()
            {
                characters.entry(alias_id).or_insert(desc);
            }
        }

        let mut sonatas = BTreeMap::new();
        for s in self.pack.sonatas.values() {
            if s.methods.contains_key("do_teammate") {
                sonatas.insert(s.name.clone(), "已支持队友合鸣增益计算".into());
            }
        }
        let mut echoes = BTreeMap::new();
        for e in self.pack.echoes.values() {
            if e.methods.contains_key("do_teammate") {
                for id in self.catalog.search_entries(CatalogKind::Echo, &e.name) {
                    echoes.insert(id, "已支持队友首位声骸增益计算".into());
                }
            }
        }
        let mut weapons = BTreeMap::new();
        for w in self.pack.weapons.values() {
            if w.methods.contains_key("do_teammate") {
                for id in self.catalog.search_entries(CatalogKind::Weapon, &w.name) {
                    weapons.insert(id, "已支持队友武器增益计算".into());
                }
            }
        }

        TeamConfigurationSupport {
            summary: format!(
                "当前统一规则引擎已支持 {} 名角色伤害与 {} 名自定义队友组合计算（含角色增益、延奏、可调状态、条件套与共享装备表），并支持 data/wuwann/damage/ 目录热更新。",
                self.pack.roles.len(),
                characters.len()
            ),
            characters,
            sonatas,
            echoes,
            weapons,
        }
    }

    /// 计算角色某一条目的完整战斗结果（自动区分普通伤害、多段伤害、治疗、护盾与未解锁）。
    pub fn calculate_outcome(
        &self,
        detail: &CharacterDetail,
        scenario: &BattleScenario,
    ) -> Result<OutcomeBattleProjection> {
        scenario.enemy.validate()?;
        ensure!(scenario.entry_number >= 1, "伤害条目序号须大于等于1");

        let role_id = detail.role.role_id;
        let role_rule = self
            .pack
            .role(role_id)
            .with_context(|| format!("角色 {role_id} 暂未配置伤害计算规则"))?;
        let entry = role_rule
            .entries
            .iter()
            .find(|e| e.number == scenario.entry_number)
            .with_context(|| {
                format!(
                    "角色 {} 没有序号 {} 的伤害条目（共 {} 条）",
                    detail.role.role_name,
                    scenario.entry_number,
                    role_rule.entries.len()
                )
            })?;

        let normal = self.normal.calculate(detail, &scenario.normal_policy)?;
        let initial_state = DamageState::from_normal(detail, &normal, scenario.enemy)?;

        let mut evaluator = Evaluator::new(
            &self.pack,
            &self.catalog,
            detail,
            role_rule,
            &scenario.team,
            initial_state,
        );
        let (crit_str, exp_str) = evaluator.run_entry(&entry.call)?;
        let team = evaluator.build_team_summary();
        let formatted_floats = evaluator.formatted_floats;
        let st = evaluator.state;

        let outcome = classify_outcome(
            role_id,
            entry.number,
            &entry.title,
            detail,
            &st,
            &formatted_floats,
            crit_str.as_deref(),
            exp_str.as_deref(),
        )?;

        Ok(OutcomeBattleProjection { outcome, team })
    }

    /// 兼容调用入口：按 `BattleScenario` 返回单条伤害投影（非伤害类型会返回明确错误）。
    pub fn calculate_battle(
        &self,
        detail: &CharacterDetail,
        scenario: &BattleScenario,
    ) -> Result<BattleProjection> {
        let res = self.calculate_outcome(detail, scenario)?;
        match res.outcome {
            BattleOutcome::Damage(damage) => Ok(BattleProjection {
                damage,
                team: res.team,
            }),
            BattleOutcome::CombinedDamage(comb) => {
                let mut damage =
                    comb.components
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| DamageProjection {
                            role_id: detail.role.role_id,
                            entry_number: scenario.entry_number,
                            title: comb.title.clone(),
                            element: crate::charinfo::combat::Attribute::Physical,
                            basis: BattleBasis::Attack,
                            actions: Vec::new(),
                            effective_basis: 0.0,
                            other_basis_ratio: 0.0,
                            echo_basis_ratio: 0.0,
                            basis_flat: 0.0,
                            skill_multiplier: 0.0,
                            skill_ratio: 0.0,
                            skill_ratio_desc: 0.0,
                            damage_bonus: 0.0,
                            damage_deepen: 0.0,
                            easy_damage: 0.0,
                            final_damage: 0.0,
                            crit_rate: 0.0,
                            crit_damage_multiplier: 0.0,
                            defense_multiplier: 0.0,
                            resistance_multiplier: 0.0,
                            critical_damage: comb.critical_damage,
                            expected_damage: comb.expected_damage,
                            result_multiplicity: 1,
                            critical_disposition: CriticalDisposition::Normal,
                            effects: Vec::new(),
                            notes_list: comb.notes_list.clone(),
                        });
                damage.title = comb.title;
                damage.critical_damage = comb.critical_damage;
                damage.expected_damage = comb.expected_damage;
                Ok(BattleProjection {
                    damage,
                    team: res.team,
                })
            }
            BattleOutcome::Healing(_) => bail!("该条目为治疗量结算，请使用完整结果入口展示"),
            BattleOutcome::Shield(_) => bail!("该条目为护盾量结算，请使用完整结果入口展示"),
            BattleOutcome::Locked(_) => bail!("该条目共鸣链尚未解锁"),
            BattleOutcome::SplitDamage(_) => bail!("该条目包含多段独立伤害，请使用分页入口展示"),
        }
    }

    /// 兼容调用入口：按单人 `DamageScenario` 计算伤害投影。
    pub fn calculate(
        &self,
        detail: &CharacterDetail,
        scenario: &DamageScenario,
    ) -> Result<DamageProjection> {
        scenario.validate()?;
        let battle = self.calculate_battle(
            detail,
            &BattleScenario {
                entry_number: scenario.entry_number,
                enemy: scenario.enemy,
                normal_policy: scenario.normal_policy.clone(),
                team: TeamSelection::EntryDefault,
            },
        )?;
        Ok(battle.damage)
    }

    /// 批量计算某角色全部条目摘要，直接供新版 `panel_v2` 角色面板的「伤害参考」表渲染。
    pub fn calculate_all_outcomes(
        &self,
        detail: &CharacterDetail,
        enemy: EnemyScenario,
    ) -> Vec<PanelDamageItem> {
        let role_id = detail.role.role_id;
        let Some(role_rule) = self.pack.role(role_id) else {
            return Vec::new();
        };
        let rank_entry = role_rule.rank_entry;
        let mut items = Vec::with_capacity(role_rule.entries.len());

        for entry in &role_rule.entries {
            let scenario = BattleScenario {
                entry_number: entry.number,
                enemy,
                ..Default::default()
            };
            let Ok(proj) = self.calculate_outcome(detail, &scenario) else {
                continue;
            };
            let is_rank_entry = rank_entry == Some(entry.number);
            let highlight = entry.highlight.unwrap_or(
                is_rank_entry || proj.team.formal_group || !proj.team.members.is_empty(),
            );
            let kind = match proj.outcome {
                BattleOutcome::Damage(d) => PanelDamageKind::Damage {
                    crit: d.critical_damage.round().max(0.0) as u64,
                    expected: d.expected_damage.round().max(0.0) as u64,
                },
                BattleOutcome::CombinedDamage(c) => PanelDamageKind::Damage {
                    crit: c.critical_damage.round().max(0.0) as u64,
                    expected: c.expected_damage.round().max(0.0) as u64,
                },
                BattleOutcome::Healing(h) => PanelDamageKind::Healing {
                    value: h.healing_value.round().max(0.0) as u64,
                },
                BattleOutcome::Shield(s) => PanelDamageKind::Shield {
                    value: s.shield_value.round().max(0.0) as u64,
                },
                BattleOutcome::Locked(_) | BattleOutcome::SplitDamage(_) => continue,
            };
            items.push(PanelDamageItem {
                entry_number: entry.number,
                title: entry.title.clone(),
                kind,
                highlight,
                is_rank_entry,
            });
        }
        items
    }
}

fn resolve_number(formatted_floats: &BTreeMap<String, f64>, text: &str) -> Result<f64> {
    let trimmed = text.trim();
    if let Some(&exact) = formatted_floats.get(trimmed) {
        return Ok(exact);
    }
    parse_comma_number(trimmed)
}

#[allow(clippy::too_many_arguments)]
fn classify_outcome(
    role_id: u32,
    entry_number: u8,
    title: &str,
    detail: &CharacterDetail,
    st: &DamageState,
    formatted_floats: &BTreeMap<String, f64>,
    crit_str: Option<&str>,
    exp_str: Option<&str>,
) -> Result<BattleOutcome> {
    let basis = st.basis();
    let effective_basis = st.effective_basis_value();
    let (other_basis_ratio, echo_basis_ratio, basis_flat) = match basis {
        BattleBasis::Attack => (st.atk_percent, st.atk_phantom_percent, st.atk_flat),
        BattleBasis::Life => (st.life_percent, st.life_phantom_percent, st.life_flat),
        BattleBasis::Defense => (st.def_percent, st.def_phantom_percent, st.def_flat),
    };

    // 1. 仅返回单列数值（治疗 / 护盾 / 未解锁 / 源单列暴击）
    if crit_str.is_none()
        && let Some(exp) = exp_str
    {
        let val = resolve_number(formatted_floats, exp).unwrap_or(0.0);
        if val == 0.0
            && (st.char_damage == "heal_bonus" || title.contains("治疗") || st.skill_multi == 0.0)
        {
            let confirmed_chain =
                detail.role.chain_unlock_num.unwrap_or_else(|| {
                    detail.chain_list.iter().filter(|c| c.unlocked).count() as u32
                }) as u8;
            return Ok(BattleOutcome::Locked(LockedProjection {
                role_id,
                entry_number,
                title: title.to_owned(),
                confirmed_chain,
                required_chain: confirmed_chain.saturating_add(1).min(6),
                known_value: 0.0,
            }));
        }
        if st.char_damage == "shield_bonus"
            || st.shield_skill_multi != "0+0%"
            || title.contains("护盾")
            || title.contains("盾量")
        {
            return Ok(BattleOutcome::Shield(ShieldProjection {
                role_id,
                entry_number,
                title: title.to_owned(),
                basis,
                actions: st.actions.clone(),
                effective_basis,
                skill_expression: st.shield_skill_multi.clone(),
                shield_bonus: st.dmg_bonus,
                shield_value: val,
                effects: st.effects.clone(),
                notes_list: Vec::new(),
            }));
        }
        if st.char_damage == "heal_bonus"
            || st.healing_skill_multi != "0+0%"
            || title.contains("治疗")
        {
            return Ok(BattleOutcome::Healing(HealingProjection {
                role_id,
                entry_number,
                title: title.to_owned(),
                basis,
                actions: st.actions.clone(),
                effective_basis,
                skill_expression: st.healing_skill_multi.clone(),
                healing_bonus: st.dmg_bonus,
                healing_value: val,
                effects: st.effects.clone(),
                notes_list: Vec::new(),
            }));
        }
    }

    // 2. 分段表达式（例如 `"12,345 + 6,789"`）
    if let (Some(c), Some(e)) = (crit_str, exp_str)
        && (c.contains('+') || e.contains('+'))
    {
        let c_parts = c
            .split('+')
            .map(|p| resolve_number(formatted_floats, p))
            .collect::<Result<Vec<_>>>()?;
        let e_parts = e
            .split('+')
            .map(|p| resolve_number(formatted_floats, p))
            .collect::<Result<Vec<_>>>()?;
        let components = c_parts
            .into_iter()
            .zip(e_parts)
            .enumerate()
            .map(|(idx, (cv, ev))| DamageProjection {
                role_id,
                entry_number,
                title: format!("{title} · 第{}段", idx + 1),
                element: st.current_element(),
                basis,
                actions: st.actions.clone(),
                effective_basis,
                other_basis_ratio,
                echo_basis_ratio,
                basis_flat,
                skill_multiplier: st.skill_multi,
                skill_ratio: st.skill_ratio,
                skill_ratio_desc: st.skill_ratio_desc,
                damage_bonus: st.dmg_bonus,
                damage_deepen: st.dmg_deepen,
                easy_damage: st.easy_damage,
                final_damage: st.final_damage,
                crit_rate: st.crit_rate,
                crit_damage_multiplier: st.crit_dmg,
                defense_multiplier: st.defense_ratio(),
                resistance_multiplier: st.valid_enemy_resistance(),
                critical_damage: cv,
                expected_damage: ev,
                result_multiplicity: 1,
                critical_disposition: CriticalDisposition::Normal,
                effects: if idx == 0 {
                    st.effects.clone()
                } else {
                    Vec::new()
                },
                notes_list: Vec::new(),
            })
            .collect();
        return Ok(BattleOutcome::SplitDamage(SplitDamageProjection {
            role_id,
            entry_number,
            title: title.to_owned(),
            components,
            notes_list: Vec::new(),
        }));
    }

    // 3. 常规伤害（含单列必暴/仅暴击，例如守岸人洞悉伤害返回 [None, crit_damage]）
    let crit_parsed = crit_str
        .map(|s| resolve_number(formatted_floats, s))
        .transpose()?;
    let exp_parsed = exp_str
        .map(|s| resolve_number(formatted_floats, s))
        .transpose()?;
    let (crit_val, exp_val, disposition) = match (crit_parsed, exp_parsed) {
        (Some(c), Some(e)) => {
            let disp = if (c - e).abs() < 0.5 && st.crit_rate < 1.0 && c > 0.0 {
                CriticalDisposition::Guaranteed
            } else {
                CriticalDisposition::Normal
            };
            (c, e, disp)
        }
        (Some(c), None) => (c, c, CriticalDisposition::SourceCriticalOnly),
        (None, Some(e)) => (e, e, CriticalDisposition::Guaranteed),
        (None, None) => (0.0, 0.0, CriticalDisposition::Normal),
    };

    Ok(BattleOutcome::Damage(DamageProjection {
        role_id,
        entry_number,
        title: title.to_owned(),
        element: st.current_element(),
        basis,
        actions: st.actions.clone(),
        effective_basis,
        other_basis_ratio,
        echo_basis_ratio,
        basis_flat,
        skill_multiplier: st.skill_multi,
        skill_ratio: st.skill_ratio,
        skill_ratio_desc: st.skill_ratio_desc,
        damage_bonus: st.dmg_bonus,
        damage_deepen: st.dmg_deepen,
        easy_damage: st.easy_damage,
        final_damage: st.final_damage,
        crit_rate: st.crit_rate,
        crit_damage_multiplier: st.crit_dmg,
        defense_multiplier: st.defense_ratio(),
        resistance_multiplier: st.valid_enemy_resistance(),
        critical_damage: crit_val,
        expected_damage: exp_val,
        result_multiplicity: 1,
        critical_disposition: disposition,
        effects: st.effects.clone(),
        notes_list: Vec::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::charinfo::combat::{CalculationPolicy, WeaponPassivePolicy};

    #[test]
    fn golden_rover_fixture_matches_all_1347_cases() {
        let catalog = Catalog::bundled().unwrap();
        let archive = DamageArchive::from_catalog(&catalog).unwrap();
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/damage_rover.json"))
                .unwrap();
        let cases = fixture["cases"].as_array().unwrap();
        assert_eq!(cases.len(), 1347);

        let mut mismatches = Vec::new();
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let detail: CharacterDetail = serde_json::from_value(case["input"].clone()).unwrap();
            let scen = &case["scenario"];
            let entry_number = scen["entry_number"].as_u64().unwrap() as u8;
            let enemy_level = scen["enemy"]["level"].as_u64().unwrap() as u32;
            let enemy_res = scen["enemy"]["resistance"].as_f64().unwrap();
            let mut policy = CalculationPolicy::default();
            if matches!(
                scen["weapon_passives"].as_str(),
                Some("legacy" | "source_literal")
            ) {
                policy.weapon_passives = WeaponPassivePolicy::Legacy;
            }
            let scenario = DamageScenario {
                entry_number,
                enemy: EnemyScenario {
                    level: enemy_level,
                    resistance: enemy_res,
                    defense_level: EnemyDefenseLevel::Normal,
                },
                normal_policy: policy,
            };
            let proj = match archive.calculate(&detail, &scenario) {
                Ok(p) => p,
                Err(err) => {
                    mismatches.push(format!("{name}: 执行错误: {err:#}"));
                    continue;
                }
            };
            let g = &case["golden"];
            let exp_crit = g["critical_damage"].as_f64().unwrap();
            let exp_avg = g["expected_damage"].as_f64().unwrap();
            if (proj.critical_damage - exp_crit).abs() > 0.05
                || (proj.expected_damage - exp_avg).abs() > 0.05
            {
                mismatches.push(format!(
                    "{name}: crit got={:.4} want={:.4}, exp got={:.4} want={:.4} (eff_atk got={:.2} want={:.2}, bonus got={:.4} want={:.4}, cr got={:.4} want={:.4}, cd got={:.4} want={:.4})",
                    proj.critical_damage,
                    exp_crit,
                    proj.expected_damage,
                    exp_avg,
                    proj.effective_basis,
                    g["effective_attack"].as_f64().unwrap_or(0.0),
                    1.0 + proj.damage_bonus,
                    g["multipliers"]["bonus"].as_f64().unwrap_or(0.0),
                    proj.crit_rate,
                    g["crit_rate"].as_f64().unwrap_or(0.0),
                    proj.crit_damage_multiplier,
                    g["crit_damage"].as_f64().unwrap_or(0.0),
                ));
            }
        }
        assert!(
            mismatches.is_empty(),
            "共有 {} / {} 个黄金用例存在偏差，前 10 条:\n{}",
            mismatches.len(),
            cases.len(),
            mismatches
                .iter()
                .take(10)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    #[test]
    fn all_theoretical_characters_execute_every_entry_and_rank_entry() {
        let catalog = Catalog::bundled().unwrap();
        let archive = DamageArchive::from_catalog(&catalog).unwrap();
        let raw_pack: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../assets/panels/theoretical-source-w.json"
        ))
        .unwrap();
        let details: Vec<CharacterDetail> =
            serde_json::from_str(raw_pack["source_data"].as_str().unwrap()).unwrap();
        assert!(details.len() >= 59);

        let mut failures = Vec::new();
        let mut total_entries = 0usize;
        for detail in &details {
            let role_id = detail.role.role_id;
            let Some(rank_entry) = archive.source_ranking_entry(role_id) else {
                failures.push(format!(
                    "角色 {role_id} ({}) 缺少排行条目",
                    detail.role.role_name
                ));
                continue;
            };
            let role_rule = archive.pack.role(role_id).unwrap();
            for entry in &role_rule.entries {
                total_entries += 1;
                let scenario = BattleScenario {
                    entry_number: entry.number,
                    ..Default::default()
                };
                match archive.calculate_outcome(detail, &scenario) {
                    Ok(res) => {
                        if entry.number == rank_entry {
                            match &res.outcome {
                                BattleOutcome::Damage(d) if d.expected_damage > 0.0 => {}
                                BattleOutcome::CombinedDamage(c) if c.expected_damage > 0.0 => {}
                                BattleOutcome::Healing(h) if h.healing_value > 0.0 => {}
                                BattleOutcome::Shield(s) if s.shield_value > 0.0 => {}
                                other => failures.push(format!(
                                    "角色 {role_id} ({}) 排行条目 #{} ({}) 结算异常: {other:?}",
                                    detail.role.role_name, entry.number, entry.title
                                )),
                            }
                        }
                    }
                    Err(err) => failures.push(format!(
                        "角色 {role_id} ({}) 条目 #{} ({}) 失败: {err:#}",
                        detail.role.role_name, entry.number, entry.title
                    )),
                }
            }
            let panel_items = archive.calculate_all_outcomes(detail, EnemyScenario::default());
            if panel_items.is_empty() {
                failures.push(format!(
                    "角色 {role_id} ({}) 面板伤害参考列表为空",
                    detail.role.role_name
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "全角色 59 人 / {total_entries} 条目中存在 {} 处失败，前 15 条:\n{}",
            failures.len(),
            failures
                .iter()
                .take(15)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    #[test]
    fn custom_teammates_and_hot_reload_work_end_to_end() {
        let catalog = Catalog::bundled().unwrap();
        let archive = DamageArchive::from_catalog(&catalog).unwrap();
        let raw_pack: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../assets/panels/theoretical-source-w.json"
        ))
        .unwrap();
        let details: Vec<CharacterDetail> =
            serde_json::from_str(raw_pack["source_data"].as_str().unwrap()).unwrap();

        // 1. 散华 (1102)：单人 vs 自定义换队友（守岸人01 + 领域=开）
        let sanhua = details.iter().find(|d| d.role.role_id == 1102).unwrap();
        let solo = archive
            .calculate_outcome(
                sanhua,
                &BattleScenario {
                    entry_number: 1,
                    team: TeamSelection::Solo,
                    ..Default::default()
                },
            )
            .unwrap();
        let mut sk = TeamMember::new(1505, 0, 1);
        sk.states
            .insert("领域".to_owned(), TeamStateValue::Bool(true));
        let with_sk = archive
            .calculate_outcome(
                sanhua,
                &BattleScenario {
                    entry_number: 1,
                    team: TeamSelection::Override(vec![sk]),
                    ..Default::default()
                },
            )
            .unwrap();
        let (BattleOutcome::Damage(solo_d), BattleOutcome::Damage(sk_d)) =
            (&solo.outcome, &with_sk.outcome)
        else {
            panic!("散华条目 1 应返回常规伤害");
        };
        assert!(
            sk_d.expected_damage > solo_d.expected_damage * 1.15,
            "带守岸人领域应显著提升伤害: solo={:.0}, sk={:.0}",
            solo_d.expected_damage,
            sk_d.expected_damage
        );
        assert_eq!(with_sk.team.members.len(), 1);
        assert_eq!(with_sk.team.members[0].name, "守岸人");

        // 2. 卡提希娅 (1409)：核验默认配队条目 #8（风主01/r2）与单人模式差异
        let cart = details.iter().find(|d| d.role.role_id == 1409).unwrap();
        let cart_items = archive.calculate_all_outcomes(cart, EnemyScenario::default());
        assert!(cart_items.len() >= 8, "卡提希娅应包含完整 8 条伤害参考表");
        let cart_default = archive
            .calculate_outcome(
                cart,
                &BattleScenario {
                    entry_number: 8,
                    ..Default::default()
                },
            )
            .unwrap();
        let cart_solo = archive
            .calculate_outcome(
                cart,
                &BattleScenario {
                    entry_number: 8,
                    team: TeamSelection::Solo,
                    ..Default::default()
                },
            )
            .unwrap();
        let (BattleOutcome::Damage(cd), BattleOutcome::Damage(cs)) =
            (&cart_default.outcome, &cart_solo.outcome)
        else {
            panic!("卡提希娅排行条目应返回伤害");
        };
        assert!(
            cd.expected_damage > cs.expected_damage,
            "卡提希娅默认配队应高于单人: default={:.0}, solo={:.0}",
            cd.expected_damage,
            cs.expected_damage
        );

        // 3. 热更新目录覆盖测试：写入 data_dir/damage/roles/1102.json 覆盖标题
        let tmp = std::env::temp_dir().join(format!("wuwann_dmg_hot_{}", std::process::id()));
        let roles_dir = tmp.join("damage").join("roles");
        std::fs::create_dir_all(&roles_dir).unwrap();
        let custom_rule = serde_json::json!({
            "role_id": 1102,
            "rank_entry": 1,
            "helpers": {
                "custom_hit": {
                    "params": ["isGroup"],
                    "defaults": {"isGroup": {"bool": false}},
                    "body": [
                        {"set_basis": {"str": "temp_atk"}},
                        {"set_damage_type": {"str": "skill_damage"}},
                        {"skill_multi": {"mode": "add_skill_multi", "value": {"str": "100%"}}},
                        {"return": {"list": [
                            {"format": [{"expr": {"call": ["calc_crit", []]}, "fmt": ",.0f"}]},
                            {"format": [{"expr": {"call": ["calc_expected", []]}, "fmt": ",.0f"}]}
                        ]}}
                    ]
                }
            },
            "entries": [
                {
                    "number": 1,
                    "title": "热更新测试技能",
                    "call": {"helper_call": {"name": "custom_hit", "args": [], "kwargs": {}}}
                }
            ]
        });
        std::fs::write(
            roles_dir.join("1102.json"),
            serde_json::to_vec_pretty(&custom_rule).unwrap(),
        )
        .unwrap();
        let reloaded = DamageArchive::load(&catalog, Some(&tmp)).unwrap();
        let hot_out = reloaded
            .calculate_outcome(
                sanhua,
                &BattleScenario {
                    entry_number: 1,
                    ..Default::default()
                },
            )
            .unwrap();
        let BattleOutcome::Damage(hot_d) = hot_out.outcome else {
            panic!("热更新规则应正常执行");
        };
        assert_eq!(hot_d.title, "热更新测试技能");
        assert!(hot_d.expected_damage > 0.0);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn weapon_21020107_chenming_applies_self_and_teammate_buffs_accurately() {
        let catalog = Catalog::bundled().unwrap();
        let archive = DamageArchive::from_catalog(&catalog).unwrap();
        let raw_pack: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../assets/panels/theoretical-source-w.json"
        ))
        .unwrap();
        let mut details: Vec<CharacterDetail> =
            serde_json::from_str(raw_pack["source_data"].as_str().unwrap()).unwrap();
        for detail in &mut details {
            let summary = detail.role.clone();
            detail.normalize(&summary).unwrap();
        }

        // 1. 锁暝 (1312) 自持 R1 沉冥：怅念应读取 param[4]=40%、持续 param[5]=14秒，增伤区处于正常区间
        let mut suoming = details
            .iter()
            .find(|d| d.role.role_id == 1312)
            .unwrap()
            .clone();
        suoming.weapon_data.reson_level = Some(1);
        let self_out = archive
            .calculate_outcome(
                &suoming,
                &BattleScenario {
                    entry_number: 5,
                    team: TeamSelection::Solo,
                    ..Default::default()
                },
            )
            .unwrap();
        let BattleOutcome::Damage(self_dmg) = self_out.outcome else {
            panic!("锁暝排行条目应返回伤害");
        };
        assert!(
            self_dmg
                .effects
                .iter()
                .any(|(t, m)| t.contains("沉冥") && m.contains("40%") && m.contains("14秒")),
            "沉冥怅念文案应正确显示 40% 与 14秒: {:?}",
            self_dmg.effects
        );
        assert!(
            (1.0..=3.5).contains(&self_dmg.damage_bonus),
            "沉冥修正后锁暝单人增伤区应处于正常区间，实际为 {:.3}",
            self_dmg.damage_bonus
        );

        // 2. 心 (1311) 携带锁暝队友（#11）：沉冥羁念应正常触发全队 24% 导电增伤
        let xin = details.iter().find(|d| d.role.role_id == 1311).unwrap();
        let team_out = archive
            .calculate_outcome(
                xin,
                &BattleScenario {
                    entry_number: 11,
                    ..Default::default()
                },
            )
            .unwrap();
        let BattleOutcome::Damage(team_dmg) = team_out.outcome else {
            panic!("心含锁暝配队条目应返回伤害");
        };
        assert!(
            team_dmg
                .effects
                .iter()
                .any(|(t, m)| t.contains("沉冥") && m.contains("羁念") && m.contains("24%")),
            "锁暝作为队友时沉冥羁念 24% 全队导电增伤应正常生效: {:?}",
            team_dmg.effects
        );
    }

    #[test]
    fn all_cataloged_weapon_param_indices_and_percent_calls_are_valid() {
        use schema::{Expr, FormatPart, Stmt};
        use std::collections::HashMap;

        fn check_expr(
            expr: &Expr,
            in_percent: bool,
            var_idx: &HashMap<String, usize>,
            wid: u32,
            wname: &str,
            params: &[Vec<String>],
            errors: &mut Vec<String>,
        ) {
            match expr {
                Expr::Call(name, args) if name == "weapon_param" => {
                    if let Some(Expr::Num(n)) = args.first() {
                        let idx = n.trunc() as usize;
                        match params.get(idx).and_then(|row| row.first()) {
                            None => errors.push(format!(
                                "武器 {wid} ({wname}) weapon_param({idx}) 越界（共 {} 项）",
                                params.len()
                            )),
                            Some(val) if in_percent && !val.contains('%') => errors.push(format!(
                                "武器 {wid} ({wname}) percent_expr(weapon_param({idx})) 指向非百分比参数 `{val}`"
                            )),
                            _ => {}
                        }
                    }
                }
                Expr::Call(name, args) if name == "percent_expr" => {
                    for arg in args {
                        if let Expr::Var(v) = arg
                            && let Some(&idx) = var_idx.get(v)
                            && let Some(val) = params.get(idx).and_then(|row| row.first())
                            && !val.contains('%')
                        {
                            errors.push(format!(
                                "武器 {wid} ({wname}) percent_expr({v}=weapon_param({idx})) 指向非百分比参数 `{val}`"
                            ));
                        }
                        check_expr(arg, true, var_idx, wid, wname, params, errors);
                    }
                }
                Expr::Call(_, args)
                | Expr::List(args)
                | Expr::HelperCall { args, .. }
                | Expr::SelfMethod { args, .. } => {
                    for arg in args {
                        check_expr(arg, false, var_idx, wid, wname, params, errors);
                    }
                }
                Expr::Unary(_, inner) => {
                    check_expr(inner, false, var_idx, wid, wname, params, errors);
                }
                Expr::Bin(_, l, r) | Expr::Index(l, r) => {
                    check_expr(l, false, var_idx, wid, wname, params, errors);
                    check_expr(r, false, var_idx, wid, wname, params, errors);
                }
                Expr::Cond {
                    cond,
                    then,
                    else_val,
                } => {
                    check_expr(cond, false, var_idx, wid, wname, params, errors);
                    check_expr(then, in_percent, var_idx, wid, wname, params, errors);
                    check_expr(else_val, in_percent, var_idx, wid, wname, params, errors);
                }
                Expr::Format(parts) => {
                    for p in parts {
                        if let FormatPart::Value { expr: inner, .. } = p {
                            check_expr(inner, false, var_idx, wid, wname, params, errors);
                        }
                    }
                }
                Expr::Map(entries) => {
                    for (k, v) in entries {
                        check_expr(k, false, var_idx, wid, wname, params, errors);
                        check_expr(v, false, var_idx, wid, wname, params, errors);
                    }
                }
                Expr::ListComp { iter, body, .. } => {
                    check_expr(iter, false, var_idx, wid, wname, params, errors);
                    check_expr(body, false, var_idx, wid, wname, params, errors);
                }
                Expr::Agg {
                    iter, cond, body, ..
                } => {
                    check_expr(iter, false, var_idx, wid, wname, params, errors);
                    check_expr(cond, false, var_idx, wid, wname, params, errors);
                    check_expr(body, false, var_idx, wid, wname, params, errors);
                }
                _ => {}
            }
        }

        fn check_stmts(
            stmts: &[Stmt],
            var_idx: &mut HashMap<String, usize>,
            wid: u32,
            wname: &str,
            params: &[Vec<String>],
            errors: &mut Vec<String>,
        ) {
            for stmt in stmts {
                match stmt {
                    Stmt::Set { name, expr } => {
                        check_expr(expr, false, var_idx, wid, wname, params, errors);
                        if let Expr::Call(fn_name, args) = expr
                            && fn_name == "weapon_param"
                            && let Some(Expr::Num(n)) = args.first()
                        {
                            var_idx.insert(name.clone(), n.trunc() as usize);
                        } else {
                            var_idx.remove(name);
                        }
                    }
                    Stmt::AddStat {
                        value, title, msg, ..
                    }
                    | Stmt::SkillMulti {
                        value, title, msg, ..
                    } => {
                        check_expr(value, false, var_idx, wid, wname, params, errors);
                        if let Some(t) = title {
                            check_expr(t, false, var_idx, wid, wname, params, errors);
                        }
                        if let Some(m) = msg {
                            check_expr(m, false, var_idx, wid, wname, params, errors);
                        }
                    }
                    Stmt::If {
                        cond,
                        then,
                        else_body,
                    } => {
                        check_expr(cond, false, var_idx, wid, wname, params, errors);
                        let mut then_vars = var_idx.clone();
                        check_stmts(then, &mut then_vars, wid, wname, params, errors);
                        let mut else_vars = var_idx.clone();
                        check_stmts(else_body, &mut else_vars, wid, wname, params, errors);
                    }
                    Stmt::While { cond, body } => {
                        check_expr(cond, false, var_idx, wid, wname, params, errors);
                        let mut body_vars = var_idx.clone();
                        check_stmts(body, &mut body_vars, wid, wname, params, errors);
                    }
                    Stmt::ForEach { iter, body, .. } => {
                        check_expr(iter, false, var_idx, wid, wname, params, errors);
                        let mut body_vars = var_idx.clone();
                        check_stmts(body, &mut body_vars, wid, wname, params, errors);
                    }
                    Stmt::Eval(expr) | Stmt::Return(expr) | Stmt::SetAttr { expr, .. } => {
                        check_expr(expr, false, var_idx, wid, wname, params, errors);
                    }
                    Stmt::AddEffect { title, msg, .. } => {
                        check_expr(title, false, var_idx, wid, wname, params, errors);
                        check_expr(msg, false, var_idx, wid, wname, params, errors);
                    }
                    _ => {}
                }
            }
        }

        let catalog = Catalog::bundled().unwrap();
        let archive = DamageArchive::from_catalog(&catalog).unwrap();
        let mut errors = Vec::new();
        for (wid_str, rule) in &archive.pack.weapons {
            let Ok(wid) = wid_str.parse::<u32>() else {
                continue;
            };
            let Some(entry) = catalog.entry_for(CatalogKind::Weapon, wid) else {
                continue;
            };
            let params: Vec<Vec<String>> = entry
                .data
                .get("param")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            if params.is_empty() {
                continue;
            }
            for func in rule.methods.values() {
                let mut var_idx = HashMap::new();
                check_stmts(
                    &func.body,
                    &mut var_idx,
                    wid,
                    &rule.name,
                    &params,
                    &mut errors,
                );
            }
        }
        assert!(
            errors.is_empty(),
            "武器规则存在 weapon_param 下标越界或百分比参数串位:\n{}",
            errors.join("\n")
        );
    }

    #[test]
    fn enemy_defense_level_scales_defense_multiplier_and_favors_defense_ignore() {
        let catalog = Catalog::bundled().unwrap();
        let archive = DamageArchive::from_catalog(&catalog).unwrap();
        let raw_pack: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../assets/panels/theoretical-source-w.json"
        ))
        .unwrap();
        let details: Vec<CharacterDetail> =
            serde_json::from_str(raw_pack["source_data"].as_str().unwrap()).unwrap();

        let sanhua = details.iter().find(|d| d.role.role_id == 1102).unwrap();
        let calc = |detail: &CharacterDetail, entry_number: u8, def: EnemyDefenseLevel| {
            let res = archive
                .calculate_outcome(
                    detail,
                    &BattleScenario {
                        entry_number,
                        enemy: EnemyScenario {
                            level: 100,
                            resistance: 0.1,
                            defense_level: def,
                        },
                        team: TeamSelection::Solo,
                        ..Default::default()
                    },
                )
                .unwrap();
            let BattleOutcome::Damage(dmg) = res.outcome else {
                panic!("预期返回常规伤害投影");
            };
            dmg
        };

        let reduced = calc(sanhua, 1, EnemyDefenseLevel::Reduced);
        let normal = calc(sanhua, 1, EnemyDefenseLevel::Normal);
        let elevated = calc(sanhua, 1, EnemyDefenseLevel::Elevated);

        let char_def = f64::from(sanhua.role.level) * 8.0 + 800.0;
        let base_enemy_def = 100.0 * 8.0 + 792.0;
        assert!((reduced.defense_multiplier - 1.0).abs() < 1e-9);
        assert!(
            (normal.defense_multiplier - char_def / (char_def + base_enemy_def)).abs() < 1e-9,
            "2级常态防御乘区偏差: got={}",
            normal.defense_multiplier
        );
        assert!(
            (elevated.defense_multiplier - char_def / (char_def + base_enemy_def * 2.0)).abs()
                < 1e-9,
            "3级高防防御乘区偏差: got={}",
            elevated.defense_multiplier
        );
        let no_ignore_retention = elevated.expected_damage / normal.expected_damage;
        let expected_retention = (char_def + base_enemy_def) / (char_def + base_enemy_def * 2.0);
        assert!(
            (no_ignore_retention - expected_retention).abs() < 1e-3,
            "无无视防御时 3 级高防保留率应与理论一致: got={no_ignore_retention:.5}, want={expected_retention:.5}"
        );
        assert!(
            elevated
                .effects
                .iter()
                .any(|(k, v)| k == "敌人防御级别" && v == "3级(提高)"),
            "增益明细应记录敌人防御级别: {:?}",
            elevated.effects
        );

        // 长离 6 链带 40% 无视防御，在 3 级高防下的伤害保留率应严格高于 0% 无视防御角色
        let mut changli_c6 = details
            .iter()
            .find(|d| d.role.role_id == 1205)
            .unwrap()
            .clone();
        changli_c6.role.chain_unlock_num = Some(6);
        for node in &mut changli_c6.chain_list {
            node.unlocked = true;
        }
        let cl_normal = calc(&changli_c6, 1, EnemyDefenseLevel::Normal);
        let cl_elevated = calc(&changli_c6, 1, EnemyDefenseLevel::Elevated);
        let def_ignore_retention = cl_elevated.expected_damage / cl_normal.expected_damage;
        assert!(
            def_ignore_retention > no_ignore_retention + 0.04,
            "高无视防御角色在 3 级防御下衰减应明显更轻: changli_c6={def_ignore_retention:.4}, sanhua={no_ignore_retention:.4}"
        );
    }

    #[test]
    fn all_role_skill_multi_raw_lookups_and_rank_entries_are_valid() {
        use crate::charinfo::damage::schema::{Expr, RoleRule, Stmt};
        use std::collections::HashMap;

        fn resolve_str<'a>(expr: &'a Expr, vars: &'a HashMap<String, String>) -> Option<String> {
            match expr {
                Expr::Str(s) => Some(s.clone()),
                Expr::Num(n) => Some((n.trunc() as i64).to_string()),
                Expr::Var(v) => vars.get(v).cloned(),
                Expr::Index(container, key_expr) => {
                    let key = resolve_str(key_expr, vars)?;
                    if let Expr::Map(pairs) = container.as_ref() {
                        for (k, v) in pairs {
                            if resolve_str(k, vars).as_deref() == Some(key.as_str()) {
                                return resolve_str(v, vars);
                            }
                        }
                    }
                    None
                }
                _ => None,
            }
        }

        #[allow(clippy::too_many_arguments)]
        fn check_expr(
            expr: &Expr,
            vars: &HashMap<String, String>,
            role_id: u32,
            role_name: &str,
            helper_name: &str,
            skill_tree: &serde_json::Map<String, serde_json::Value>,
            errors: &mut Vec<String>,
        ) {
            if let Expr::Call(fn_name, args) = expr
                && fn_name == "skill_multi_raw"
                && args.len() >= 2
                && let (Some(tree_id), Some(key)) =
                    (resolve_str(&args[0], vars), resolve_str(&args[1], vars))
            {
                let row = skill_tree
                    .get(&tree_id)
                    .and_then(|n| n.get("skill"))
                    .and_then(|s| s.get("level"))
                    .and_then(|l| l.get(&key));
                match row {
                    None => errors.push(format!(
                        "{role_id} ({role_name}) {helper_name}: skill_multi_raw(tree={tree_id}, key={key}) 在图鉴中不存在"
                    )),
                    Some(row_val) => {
                        let row_name = row_val.get("name").and_then(|v| v.as_str()).unwrap_or("");
                        let param_lv10 = row_val
                            .get("param")
                            .and_then(|p| p.as_array())
                            .and_then(|arr| arr.first())
                            .and_then(|row_arr| row_arr.as_array())
                            .and_then(|vals| vals.get(9).or_else(|| vals.last()))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let forbidden_kw = [
                            "冷却",
                            "耐力消耗",
                            "回复协奏能量",
                            "消耗共鸣能量",
                            "持续时间",
                        ]
                        .iter()
                        .any(|kw| row_name.contains(kw));
                        if forbidden_kw || !param_lv10.contains('%') {
                            errors.push(format!(
                                "{role_id} ({role_name}) {helper_name}: skill_multi_raw(tree={tree_id}, key={key}) 命中非倍率行 '{row_name}' => '{param_lv10}'"
                            ));
                        }
                    }
                }
            }

            match expr {
                Expr::Call(_, args)
                | Expr::List(args)
                | Expr::HelperCall { args, .. }
                | Expr::SelfMethod { args, .. } => {
                    for arg in args {
                        check_expr(
                            arg,
                            vars,
                            role_id,
                            role_name,
                            helper_name,
                            skill_tree,
                            errors,
                        );
                    }
                }
                Expr::Unary(_, inner) => {
                    check_expr(
                        inner,
                        vars,
                        role_id,
                        role_name,
                        helper_name,
                        skill_tree,
                        errors,
                    );
                }
                Expr::Bin(_, l, r) | Expr::Index(l, r) => {
                    check_expr(l, vars, role_id, role_name, helper_name, skill_tree, errors);
                    check_expr(r, vars, role_id, role_name, helper_name, skill_tree, errors);
                }
                Expr::Cond {
                    cond,
                    then,
                    else_val,
                } => {
                    check_expr(
                        cond,
                        vars,
                        role_id,
                        role_name,
                        helper_name,
                        skill_tree,
                        errors,
                    );
                    check_expr(
                        then,
                        vars,
                        role_id,
                        role_name,
                        helper_name,
                        skill_tree,
                        errors,
                    );
                    check_expr(
                        else_val,
                        vars,
                        role_id,
                        role_name,
                        helper_name,
                        skill_tree,
                        errors,
                    );
                }
                Expr::Map(entries) => {
                    for (k, v) in entries {
                        check_expr(k, vars, role_id, role_name, helper_name, skill_tree, errors);
                        check_expr(v, vars, role_id, role_name, helper_name, skill_tree, errors);
                    }
                }
                _ => {}
            }
        }

        fn check_stmts(
            stmts: &[Stmt],
            vars: &mut HashMap<String, String>,
            role_id: u32,
            role_name: &str,
            helper_name: &str,
            skill_tree: &serde_json::Map<String, serde_json::Value>,
            errors: &mut Vec<String>,
        ) {
            for stmt in stmts {
                match stmt {
                    Stmt::Set { name, expr } => {
                        check_expr(
                            expr,
                            vars,
                            role_id,
                            role_name,
                            helper_name,
                            skill_tree,
                            errors,
                        );
                        if let Some(val) = resolve_str(expr, vars) {
                            vars.insert(name.clone(), val);
                        } else {
                            vars.remove(name);
                        }
                    }
                    Stmt::If {
                        cond,
                        then,
                        else_body,
                    } => {
                        check_expr(
                            cond,
                            vars,
                            role_id,
                            role_name,
                            helper_name,
                            skill_tree,
                            errors,
                        );
                        let mut then_vars = vars.clone();
                        check_stmts(
                            then,
                            &mut then_vars,
                            role_id,
                            role_name,
                            helper_name,
                            skill_tree,
                            errors,
                        );
                        let mut else_vars = vars.clone();
                        check_stmts(
                            else_body,
                            &mut else_vars,
                            role_id,
                            role_name,
                            helper_name,
                            skill_tree,
                            errors,
                        );
                    }
                    Stmt::While { cond, body } => {
                        check_expr(
                            cond,
                            vars,
                            role_id,
                            role_name,
                            helper_name,
                            skill_tree,
                            errors,
                        );
                        let mut body_vars = vars.clone();
                        check_stmts(
                            body,
                            &mut body_vars,
                            role_id,
                            role_name,
                            helper_name,
                            skill_tree,
                            errors,
                        );
                    }
                    Stmt::ForEach { iter, body, .. } => {
                        check_expr(
                            iter,
                            vars,
                            role_id,
                            role_name,
                            helper_name,
                            skill_tree,
                            errors,
                        );
                        let mut body_vars = vars.clone();
                        check_stmts(
                            body,
                            &mut body_vars,
                            role_id,
                            role_name,
                            helper_name,
                            skill_tree,
                            errors,
                        );
                    }
                    Stmt::Eval(expr) | Stmt::Return(expr) | Stmt::SetAttr { expr, .. } => {
                        check_expr(
                            expr,
                            vars,
                            role_id,
                            role_name,
                            helper_name,
                            skill_tree,
                            errors,
                        );
                    }
                    Stmt::AddStat { value, .. } | Stmt::SkillMulti { value, .. } => {
                        check_expr(
                            value,
                            vars,
                            role_id,
                            role_name,
                            helper_name,
                            skill_tree,
                            errors,
                        );
                    }
                    _ => {}
                }
            }
        }

        fn helper_uses_default_team(role: &RoleRule, helper_name: &str, depth: usize) -> bool {
            if depth > 6 {
                return false;
            }
            let Some(func) = role.helpers.get(helper_name) else {
                return false;
            };
            fn scan(stmts: &[Stmt], role: &RoleRule, depth: usize) -> bool {
                stmts.iter().any(|stmt| match stmt {
                    Stmt::SetDefaultTeam(_) => true,
                    Stmt::Return(Expr::HelperCall { name, .. })
                    | Stmt::Eval(Expr::HelperCall { name, .. }) => {
                        helper_uses_default_team(role, name, depth + 1)
                    }
                    Stmt::If {
                        then, else_body, ..
                    } => scan(then, role, depth) || scan(else_body, role, depth),
                    _ => false,
                })
            }
            scan(&func.body, role, depth)
        }

        let catalog = Catalog::bundled().unwrap();
        let archive = DamageArchive::from_catalog(&catalog).unwrap();
        let mut errors = Vec::new();

        for (rid_str, role_rule) in &archive.pack.roles {
            let Ok(role_id) = rid_str.parse::<u32>() else {
                continue;
            };
            let Some(char_entry) = catalog.entry_for(CatalogKind::Character, role_id) else {
                errors.push(format!("角色 {role_id} 在 catalog.json 中缺失"));
                continue;
            };
            let role_name = char_entry.name.as_str();
            let Some(skill_tree) = char_entry.data.get("skillTree").and_then(|v| v.as_object())
            else {
                errors.push(format!("角色 {role_id} ({role_name}) 缺少 skillTree"));
                continue;
            };

            // 1. 静态扫描所有字面量 skill_multi_raw 调用，拦截冷却/能量/错位行
            for (hname, func) in &role_rule.helpers {
                let mut vars = HashMap::new();
                check_stmts(
                    &func.body,
                    &mut vars,
                    role_id,
                    role_name,
                    hname,
                    skill_tree,
                    &mut errors,
                );
            }

            // 2. 校验 rank_entry 存在且必须是纯单人条目（禁止绑定预设队友）
            let Some(rank_num) = role_rule.rank_entry else {
                errors.push(format!("角色 {role_id} ({role_name}) 未配置 rank_entry"));
                continue;
            };
            let Some(rank_entry) = role_rule.entries.iter().find(|e| e.number == rank_num) else {
                errors.push(format!(
                    "角色 {role_id} ({role_name}) rank_entry=#{rank_num} 在 entries 中不存在"
                ));
                continue;
            };
            if let Expr::HelperCall { name, .. } = &rank_entry.call
                && helper_uses_default_team(role_rule, name, 0)
            {
                errors.push(format!(
                    "角色 {role_id} ({role_name}) rank_entry=#{rank_num} ({}) 绑定了预设队友，请改为纯单人条目",
                    rank_entry.title
                ));
            }
        }

        assert!(
            errors.is_empty(),
            "角色伤害规则存在倍率串位或排行条目不规范:\n{}",
            errors.join("\n")
        );

        // 3. 回归锁定：1311 心 5 个核心技能倍率已从 +1 错位修复，1413 清宵 0 链 #7/#8 应返回 Locked
        let raw_pack: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../assets/panels/theoretical-source-w.json"
        ))
        .unwrap();
        let details: Vec<CharacterDetail> =
            serde_json::from_str(raw_pack["source_data"].as_str().unwrap()).unwrap();
        let make_chain = |role_id: u32, chain: u32| -> CharacterDetail {
            let mut d = details
                .iter()
                .find(|x| x.role.role_id == role_id)
                .unwrap_or_else(|| panic!("theoretical-source-w.json 缺少角色 {role_id}"))
                .clone();
            d.role.chain_unlock_num = Some(chain);
            for (idx, node) in d.chain_list.iter_mut().enumerate() {
                node.unlocked = (idx as u32) < chain;
            }
            d
        };

        let xin_c0 = make_chain(1311, 0);
        let xin_r = archive
            .calculate_outcome(
                &xin_c0,
                &BattleScenario {
                    entry_number: 7,
                    ..Default::default()
                },
            )
            .unwrap();
        let BattleOutcome::Damage(xin_r_dmg) = xin_r.outcome else {
            panic!("1311 心 #7 应返回常规伤害投影");
        };
        assert!(
            xin_r_dmg.skill_multiplier > 19.0 && xin_r_dmg.expected_damage > 150_000.0,
            "1311 心 #7 共鸣解放·万阙垂天应命中 2012.67% 倍率而非 11.37% 飞阙伤害: multi={:.4}, exp={:.0}",
            xin_r_dmg.skill_multiplier,
            xin_r_dmg.expected_damage
        );
        // 同时锁定 1311 心 #3/#4 不再读到冷却 12 / 协奏 10
        let xin_e = archive
            .calculate_outcome(
                &xin_c0,
                &BattleScenario {
                    entry_number: 3,
                    ..Default::default()
                },
            )
            .unwrap();
        let BattleOutcome::Damage(xin_e_dmg) = xin_e.outcome else {
            panic!("1311 心 #3 应返回常规伤害投影");
        };
        assert!(
            (xin_e_dmg.skill_multiplier - 8.9717).abs() < 0.05,
            "1311 心 #3 共鸣技能·照世相·万阙连衡倍率应约 897.17% 而非冷却 1200%: got={:.4}",
            xin_e_dmg.skill_multiplier
        );

        let qingxiao_c0 = make_chain(1413, 0);
        for entry_num in [7u8, 8u8] {
            let res = archive
                .calculate_outcome(
                    &qingxiao_c0,
                    &BattleScenario {
                        entry_number: entry_num,
                        ..Default::default()
                    },
                )
                .unwrap();
            assert!(
                matches!(res.outcome, BattleOutcome::Locked(_)),
                "1413 清宵 0 链 #{entry_num} 应归类为 Locked 而非 0 伤害: {:?}",
                res.outcome
            );
        }
        let qingxiao_c1 = make_chain(1413, 1);
        let qx_c1_7 = archive
            .calculate_outcome(
                &qingxiao_c1,
                &BattleScenario {
                    entry_number: 7,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            matches!(&qx_c1_7.outcome, BattleOutcome::Damage(d) if d.expected_damage > 10_000.0),
            "1413 清宵 1 链 #7 应正常解锁并产生伤害: {:?}",
            qx_c1_7.outcome
        );
    }
}
