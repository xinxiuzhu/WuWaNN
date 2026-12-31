//! 基于真实伤害引擎的全角色分共鸣链词条权重自动标定器。
//!
//! 原理：
//! - 以角色当前已校准的 `0` 链模板（`calc.json`）作为基准，保留其经过验证的共鸣效率权重、
//!   治疗/护盾定位与技能占比结构；纯治疗/辅助模板直接保留 `0` 链定位不走纯输出自动分裂；
//! - 在标准毕业声骸基准（R1 专武、五件中高滚值双暴/主属性词条，并根据各链实测自动挑选最优 4C 主词条）下，
//!   对 `0..=6` 每条共鸣链调用真实 [`DamageArchive`] 引擎：单人输出角色联合去重后的全部单人伤害条目测算，
//!   避免某条高链仅强化单一招式时把整套循环权重拉崩；
//! - 自动探测角色是否存在“超 100% 暴击转爆伤/增益”机制（如奥古斯塔 2/6 链），存在时不误剥离暴击词条；
//! - 仅对实际敏感（`g0 > 0`）的战斗副词条按边际收益比缩放并锚定回其自身 `0` 链分值预算，
//!   不敏感词条与共鸣效率严格锁定原值，防止锚定重算把无关词条无故抬升；
//! - 仅在共鸣链间有效权重相对偏移达到显著阈值（默认 `>= 6%`）时才分裂分链模板，
//!   若高链回弹至与 `0` 链差异小于阈值则直接复用基础模板，避免空壳模板膨胀。

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};

use super::{
    damage::{BattleOutcome, BattleScenario, DamageArchive},
    model::{CharacterDetail, EchoProperty},
    scoring::{ScoringArchive, ScoringTemplate, validate_template},
};

/// 触发分链模板分裂的最小相对权重偏移阈值（6%）。
const SPLIT_THRESHOLD: f64 = 0.06;

/// 参与边际敏感度测算的战斗副词条定义（键名、属性名、单位是否百分比、扰动步长、理论满滚值）。
const COMBAT_SUBSTATS: [(&str, &str, bool, f64, f64); 8] = [
    ("暴击", "暴击", true, 1.0, 10.5),
    ("暴击伤害", "暴击伤害", true, 2.0, 21.0),
    ("攻击%", "攻击", true, 1.0, 11.6),
    ("攻击", "攻击", false, 10.0, 60.0),
    ("生命%", "生命", true, 1.0, 11.6),
    ("生命", "生命", false, 100.0, 580.0),
    ("防御%", "防御", true, 1.0, 14.7),
    ("防御", "防御", false, 10.0, 70.0),
];

const SKILL_PROP_NAMES: [&str; 4] = [
    "普攻伤害加成",
    "重击伤害加成",
    "共鸣技能伤害加成",
    "共鸣解放伤害加成",
];

/// 单条共鸣链的标定权重快照。
#[derive(Clone, Debug)]
pub struct ChainWeightSnapshot {
    pub chain: u8,
    pub base_value: f64,
    pub crit_rate: Option<f64>,
    pub sub_props: BTreeMap<String, f64>,
    pub max_rel_diff_from_c0: f64,
}

struct RawSensitivity {
    chain: u8,
    base_value: f64,
    crit_rate: Option<f64>,
    margins: BTreeMap<String, f64>,
}

/// 合并后的连续共鸣链区间模板（如 `0-1链`、`2-3链`、`6链`）。
#[derive(Clone, Debug)]
pub struct CalibratedBucket {
    pub start_chain: u8,
    pub end_chain: u8,
    pub template_suffix: Option<String>,
    pub template: ScoringTemplate,
}

/// 单个角色的完整 `0..=6` 链自动标定结果。
#[derive(Clone, Debug)]
pub struct RoleCalibration {
    pub role_id: u32,
    pub role_name: String,
    pub entry_number: u8,
    pub snapshots: Vec<ChainWeightSnapshot>,
    pub buckets: Vec<CalibratedBucket>,
}

impl RoleCalibration {
    /// 当角色存在 2 个及以上有效分链区间时返回 `true`。
    #[must_use]
    pub fn has_chain_splits(&self) -> bool {
        self.buckets.len() > 1
    }
}

/// 按与内置 `scoring.json` 完全一致的公式精确重算 `score_max = [C1, C3, C4]`。
pub fn recompute_score_max(template: &mut ScoringTemplate) -> Result<()> {
    let max_skill_w = template
        .skill_weight
        .iter()
        .copied()
        .fold(0.0_f64, f64::max);
    let mut sub_sum = 0.0_f64;
    for key in &template.max_sub_props {
        let (weight, factor, max_roll) =
            if let Some(idx) = SKILL_PROP_NAMES.iter().position(|name| *name == key) {
                (
                    template
                        .sub_props
                        .get("技能伤害加成")
                        .copied()
                        .unwrap_or(0.0),
                    template.skill_weight[idx],
                    11.6,
                )
            } else if key == "技能伤害加成" {
                (
                    template.sub_props.get(key).copied().unwrap_or(0.0),
                    max_skill_w,
                    11.6,
                )
            } else {
                (
                    template.sub_props.get(key).copied().unwrap_or(0.0),
                    1.0,
                    sub_max_roll(key)?,
                )
            };
        sub_sum += weight * factor * max_roll;
    }

    let mut out = Vec::with_capacity(3);
    for (cost, mkey) in [("1", "1.1"), ("3", "3.1"), ("4", "4.1")] {
        let mut main_sum = 0.0_f64;
        for key in &template.max_main_props[mkey] {
            let weight = template.main_props[cost].get(key).copied().unwrap_or(0.0);
            main_sum += weight * main_max_roll(cost, key)?;
        }
        // 与原版模板一致采用三位小数向下截断，避免五位小数权重求和后因四舍五入抬高满分上限，
        // 导致理论满滚声骸经 floor 截断掉成 49.99 分并错失 ACE 评级。
        out.push((((main_sum + sub_sum) + 1e-9) * 1000.0).floor() / 1000.0);
    }
    template.score_max = out;
    validate_template(template)?;
    Ok(())
}

/// 将极限满滚模板面板规整为更贴近实战的「毕业基准面板」（R1 武器 + 中高滚值声骸副词条），
/// 避免极限模板自带 5×10.5% 满暴击导致角色在 0 链就提前暴击溢出。
pub fn build_calibration_baseline(source: &CharacterDetail) -> CharacterDetail {
    let mut detail = source.clone();
    detail.weapon_data.reson_level = Some(1);
    if let Some(phantom_data) = &mut detail.phantom_data
        && let Some(slots) = &mut phantom_data.equip_phantom_list
    {
        for echo in slots.iter_mut().flatten() {
            if let Some(subs) = &mut echo.sub_props {
                for prop in subs.iter_mut() {
                    prop.attribute_value =
                        realistic_sub_roll(&prop.attribute_name, &prop.attribute_value);
                }
            }
        }
    }
    detail
}

/// 对单个角色执行 `0..=6` 共鸣链边际收益标定，并按偏移阈值合并生成分链评分模板。
pub fn calibrate_role(
    damage: &DamageArchive,
    base_template: &ScoringTemplate,
    source_detail: &CharacterDetail,
) -> Result<RoleCalibration> {
    let role_id = source_detail.role.role_id;
    let role_name = source_detail.role.role_name.clone();
    let entry_number = damage
        .source_ranking_entry(role_id)
        .with_context(|| format!("角色 {role_id} ({role_name}) 缺少排行基准条目"))?;
    let mut baseline = build_calibration_baseline(source_detail);

    // 纯治疗/辅助模板（非双暴输出主词条体系）的 0 链权重由治疗、团队增益与共鸣效率共同构成，
    // 不按纯输出招式自动分裂分链，避免高链单招爆发稀释误抬无关输出词条。
    if !is_crit_dps_template(base_template) {
        let mut snapshots = Vec::with_capacity(7);
        for chain in 0..=6u8 {
            let cand = with_chain(&baseline, chain);
            let (base_value, crit_rate) = eval_metric(damage, &cand, entry_number)?;
            snapshots.push(ChainWeightSnapshot {
                chain,
                base_value,
                crit_rate,
                sub_props: base_template.sub_props.clone(),
                max_rel_diff_from_c0: 0.0,
            });
        }
        return Ok(RoleCalibration {
            role_id,
            role_name,
            entry_number,
            snapshots,
            buckets: vec![CalibratedBucket {
                start_chain: 0,
                end_chain: 6,
                template_suffix: None,
                template: base_template.clone(),
            }],
        });
    }

    // 收集去重后的单人输出条目集合：单人排行角色联合全部不重复的单人伤害条目测算，
    // 防止高链只给单一招式叠巨额爆伤/增伤时扭曲整套循环词条权重；含队友排行条目保持原条目。
    let eval_entries = collect_calibration_entries(damage, &baseline, role_id, entry_number)?;

    // 为整条 0..=6 链选定单一稳定的 4C 主词条，避免某链临近阈值突然切换 4C 造成虚假跳变。
    baseline = select_consistent_c4_crit(damage, &eval_entries, &baseline)?;
    let orig_cr_rolls = count_cr_sub_rolls(&baseline);

    // 确定需要参与技能增伤边际测算的全部有效技能类型（凡 skill_weight > 0 的词条均会计入评分，
    // 同步施加 +1% 扰动可准确测算全套有效技能增伤池的真实稀释，避免双技能角色因单类型测算失真）。
    let active_skill_props: Vec<&'static str> = base_template
        .skill_weight
        .iter()
        .enumerate()
        .filter(|(_, w)| **w > 0.0)
        .map(|(idx, _)| SKILL_PROP_NAMES[idx])
        .collect();

    // 以 0 链各单人条目的期望伤害占比作为固定权重（几何均值灵敏度）：
    // 既能平滑吸收单招高链增伤/爆伤的极端偏移，又完全免疫单纯“技能倍率翻倍”造成的虚假占比震荡。
    let c0_baseline = with_chain(&baseline, 0);
    let c0_entry_vals = eval_entry_values(damage, &c0_baseline, &eval_entries)?;
    let c0_total: f64 = c0_entry_vals.iter().map(|(v, _)| *v).sum();
    ensure!(
        c0_total > 0.0,
        "角色 {role_id} ({role_name}) 0链基准结算数值非正"
    );
    let entry_weights: Vec<f64> = c0_entry_vals.iter().map(|(v, _)| *v / c0_total).collect();

    let mut raw_sensitivities: Vec<RawSensitivity> = Vec::with_capacity(7);
    for chain in 0..=6u8 {
        let mut candidate = with_chain(&baseline, chain);
        let mut base_vals = eval_entry_values(damage, &candidate, &eval_entries)?;
        let mut base_val: f64 = base_vals.iter().map(|(v, _)| *v).sum();
        let mut crit_rate = max_entry_crit_rate(&base_vals);
        ensure!(
            base_val > 0.0,
            "角色 {role_id} ({role_name}) {chain}链基准结算数值非正"
        );
        // 若任一主力招式在当前链数触发暴击率 > 96%，先探测溢出招式本身是否存在“超 100% 暴击转化”机制
        // （例如奥古斯塔 2/6 链超暴击转爆伤）：存在转化时保留全部暴击词条不做剥离和折减，
        // 仅对真正受 100% 上限钳制的角色逐件剥离溢出暴击副词条并平滑折减权重。
        let mut kept_cr_rolls = orig_cr_rolls;
        let has_overflow_conv = crit_rate.is_some_and(|cr| cr > 0.96)
            && has_crit_overflow_conversion(damage, &candidate, &eval_entries, &base_vals);
        if !has_overflow_conv {
            while crit_rate.is_some_and(|cr| cr > 0.96) && kept_cr_rolls > 0 {
                if !strip_one_cr_sub(&mut candidate) {
                    break;
                }
                kept_cr_rolls -= 1;
                base_vals = eval_entry_values(damage, &candidate, &eval_entries)?;
                base_val = base_vals.iter().map(|(v, _)| *v).sum();
                crit_rate = max_entry_crit_rate(&base_vals);
            }
        }
        let cr_budget_factor =
            if !has_overflow_conv && orig_cr_rolls > 0 && kept_cr_rolls < orig_cr_rolls {
                ((kept_cr_rolls as f64 + 1.0) / (orig_cr_rolls as f64 + 1.0)).clamp(0.45, 1.0)
            } else {
                1.0
            };

        let mut sens = BTreeMap::new();
        for (tpl_key, prop_name, is_percent, step, _) in COMBAT_SUBSTATS {
            if base_template.sub_props.get(tpl_key).copied().unwrap_or(0.0) <= 0.0 {
                continue;
            }
            let perturbed = add_sub_perturbation(&candidate, prop_name, is_percent, step);
            let new_vals = eval_entry_values(damage, &perturbed, &eval_entries)?;
            let mut marginal =
                weighted_relative_marginal(&base_vals, &new_vals, &entry_weights, step);
            if tpl_key == "暴击" {
                marginal *= cr_budget_factor;
            }
            sens.insert(tpl_key.to_owned(), marginal);
        }
        if base_template
            .sub_props
            .get("技能伤害加成")
            .copied()
            .unwrap_or(0.0)
            > 0.0
            && !active_skill_props.is_empty()
        {
            let mut perturbed = candidate.clone();
            for &skill_prop in &active_skill_props {
                perturbed = add_sub_perturbation(&perturbed, skill_prop, true, 1.0);
            }
            let new_vals = eval_entry_values(damage, &perturbed, &eval_entries)?;
            let marginal = weighted_relative_marginal(&base_vals, &new_vals, &entry_weights, 1.0);
            sens.insert("技能伤害加成".to_owned(), marginal);
        }
        raw_sensitivities.push(RawSensitivity {
            chain,
            base_value: base_val,
            crit_rate,
            margins: sens,
        });
    }

    let c0_sens = &raw_sensitivities[0].margins;
    // 仅将 0 链实测边际收益为正的词条纳入缩放与锚定集合，未测到敏感度（g0 == 0）的词条严格锁死原值。
    let sensitive_keys: BTreeSet<String> = base_template
        .sub_props
        .iter()
        .filter(|(k, w)| {
            **w > 0.0
                && k.as_str() != "共鸣效率"
                && c0_sens.get(k.as_str()).copied().unwrap_or(0.0) > 1e-9
        })
        .map(|(k, _)| k.clone())
        .collect();
    let anchor_sensitive_sum = selected_sub_sum(base_template, &sensitive_keys);
    let mut snapshots = Vec::with_capacity(7);

    for item in &raw_sensitivities {
        let mut scaled = base_template.sub_props.clone();
        if item.chain > 0 && !sensitive_keys.is_empty() {
            for k in &sensitive_keys {
                let base_w = base_template.sub_props[k];
                let g0 = c0_sens[k];
                let gc = item.margins.get(k).copied().unwrap_or(0.0);
                let ratio = (gc / g0).clamp(0.0, 2.5);
                scaled.insert(k.clone(), base_w * ratio);
            }
            // 将缩放后的敏感战斗词条锚定回其在 0 链的原有分值预算，避免不敏感词条被连带抬升。
            let mut probe = base_template.clone();
            probe.sub_props = scaled.clone();
            let raw_sum = selected_sub_sum(&probe, &sensitive_keys);
            if anchor_sensitive_sum > 1e-6 && raw_sum > 1e-6 {
                let factor = anchor_sensitive_sum / raw_sum;
                for k in &sensitive_keys {
                    if let Some(w) = scaled.get_mut(k) {
                        *w = round5(*w * factor);
                    }
                }
            }
        }
        let max_diff = max_relative_sub_diff(&base_template.sub_props, &scaled);
        snapshots.push(ChainWeightSnapshot {
            chain: item.chain,
            base_value: item.base_value,
            crit_rate: item.crit_rate,
            sub_props: scaled,
            max_rel_diff_from_c0: max_diff,
        });
    }

    let buckets = merge_chain_buckets(&role_name, base_template, &snapshots)?;
    Ok(RoleCalibration {
        role_id,
        role_name,
        entry_number,
        snapshots,
        buckets,
    })
}

/// 将连续变化小于阈值的共鸣链合并为整洁的分链区间模板。
fn merge_chain_buckets(
    role_name: &str,
    base_template: &ScoringTemplate,
    snapshots: &[ChainWeightSnapshot],
) -> Result<Vec<CalibratedBucket>> {
    ensure!(snapshots.len() == 7, "分链快照必须完整覆盖 0..=6 链");
    let mut ranges: Vec<(u8, u8)> = vec![(0, 0)];
    for chain in 1..=6u8 {
        let rep_start = ranges.last().expect("至少包含 0 链区间").0;
        let diff = max_relative_sub_diff(
            &snapshots[usize::from(rep_start)].sub_props,
            &snapshots[usize::from(chain)].sub_props,
        );
        if diff >= SPLIT_THRESHOLD {
            ranges.push((chain, chain));
        } else {
            ranges.last_mut().expect("区间非空").1 = chain;
        }
    }

    if ranges.len() == 1 {
        return Ok(vec![CalibratedBucket {
            start_chain: 0,
            end_chain: 6,
            template_suffix: None,
            template: base_template.clone(),
        }]);
    }

    let mut buckets = Vec::with_capacity(ranges.len());
    for (idx, (start, end)) in ranges.into_iter().enumerate() {
        let label = if start == end {
            format!("{start}链")
        } else {
            format!("{start}-{end}链")
        };
        let mut tpl = base_template.clone();
        if idx == 0 {
            // 0 链所属首区间严格沿用原基础权重，保持零链分数与存量测试完全一致。
            tpl.name = format!("{role_name}-{label}");
            buckets.push(CalibratedBucket {
                start_chain: start,
                end_chain: end,
                template_suffix: None,
                template: tpl,
            });
        } else {
            // 合并区间内取各链权重算术均值并重新锚定满分上限，使区间边界过渡更平稳。
            let count = f64::from(end - start + 1);
            let mut avg = BTreeMap::new();
            for key in base_template.sub_props.keys() {
                let sum: f64 = (start..=end)
                    .map(|c| {
                        snapshots[usize::from(c)]
                            .sub_props
                            .get(key)
                            .copied()
                            .unwrap_or(0.0)
                    })
                    .sum();
                avg.insert(key.clone(), round5(sum / count));
            }
            // 若高链机制把前期偏移重新拉回 0 链阈值以内（例如丽贝卡 5 链稀释后 6 链倍增回弹），
            // 直接复用基础模板而非生成近乎重复的空壳分链文件。
            if max_relative_sub_diff(&base_template.sub_props, &avg) < SPLIT_THRESHOLD {
                tpl.name = format!("{role_name}-{label}");
                buckets.push(CalibratedBucket {
                    start_chain: start,
                    end_chain: end,
                    template_suffix: None,
                    template: tpl,
                });
                continue;
            }
            tpl.name = format!("{role_name}-{label}");
            tpl.sub_props = avg;
            // 若高链导致暴击溢出、暴击权重降至极低，同步确保 `max_sub_props` 仍按有效权重排布。
            recompute_score_max(&mut tpl)?;
            buckets.push(CalibratedBucket {
                start_chain: start,
                end_chain: end,
                template_suffix: Some(label),
                template: tpl,
            });
        }
    }
    // 若所有区间最终均未偏离 0 链，收敛为单一基础区间。
    if buckets.iter().all(|b| b.template_suffix.is_none()) {
        return Ok(vec![CalibratedBucket {
            start_chain: 0,
            end_chain: 6,
            template_suffix: None,
            template: base_template.clone(),
        }]);
    }
    Ok(buckets)
}

fn eval_metric(
    damage: &DamageArchive,
    detail: &CharacterDetail,
    entry_number: u8,
) -> Result<(f64, Option<f64>)> {
    let scenario = BattleScenario {
        entry_number,
        ..Default::default()
    };
    let proj = damage.calculate_outcome(detail, &scenario)?;
    match proj.outcome {
        BattleOutcome::Damage(d) => Ok((d.expected_damage, Some(d.crit_rate))),
        BattleOutcome::CombinedDamage(c) => Ok((
            c.expected_damage,
            c.components.first().map(|comp| comp.crit_rate),
        )),
        BattleOutcome::Healing(h) => Ok((h.healing_value, None)),
        BattleOutcome::Shield(s) => Ok((s.shield_value, None)),
        BattleOutcome::SplitDamage(s) => Ok((
            s.components.iter().map(|c| c.expected_damage).sum(),
            s.components.first().map(|c| c.crit_rate),
        )),
        BattleOutcome::Locked(_) => anyhow::bail!("基准条目在目标链数处于未解锁状态"),
    }
}

fn with_chain(detail: &CharacterDetail, chain: u8) -> CharacterDetail {
    let mut cloned = detail.clone();
    cloned.role.chain_unlock_num = Some(u32::from(chain));
    for node in &mut cloned.chain_list {
        node.unlocked = node.order <= u32::from(chain);
    }
    cloned
}

fn is_crit_dps_template(tpl: &ScoringTemplate) -> bool {
    let cr = tpl.sub_props.get("暴击").copied().unwrap_or(0.0);
    let cd = tpl.sub_props.get("暴击伤害").copied().unwrap_or(0.0);
    let m4_cr = tpl
        .main_props
        .get("4")
        .and_then(|m| m.get("暴击"))
        .copied()
        .unwrap_or(0.0);
    let m4_cd = tpl
        .main_props
        .get("4")
        .and_then(|m| m.get("暴击伤害"))
        .copied()
        .unwrap_or(0.0);
    cr > 0.5 && cd > 0.3 && m4_cr > 0.0 && m4_cd > 0.0
}

/// 提取招式标题的主干名（剥离括号变体与尾刀/总伤等修饰后缀），用于合并同一技能的不同展示形态。
fn canonical_entry_stem(title: &str) -> String {
    let before_paren = title.split(['(', '（']).next().unwrap_or(title).trim();
    let trimmed = before_paren
        .trim_start_matches("响应集谐·")
        .trim_start_matches("响应·")
        .trim_end_matches("-总伤")
        .trim_end_matches("总伤")
        .trim_end_matches("尾刀")
        .trim_end_matches("单段")
        .trim_end_matches("伤害")
        .trim();
    if trimmed.is_empty() {
        before_paren.to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// 收集角色用于分链标定的条目集合：
/// - 若排行基准条目依赖队友配队（`team.members` 非空，例如赞妮需要菲比挂光噪），保持原排行条目；
/// - 若排行基准条目为单人输出条目，则合并该角色全部去重后的单人伤害条目联合求导，
///   消除某条高链仅强化单一招式时产生的单条目极端偏移。
fn collect_calibration_entries(
    damage: &DamageArchive,
    baseline: &CharacterDetail,
    role_id: u32,
    rank_entry: u8,
) -> Result<Vec<u8>> {
    let c0 = with_chain(baseline, 0);
    let rk_proj = damage.calculate_outcome(
        &c0,
        &BattleScenario {
            entry_number: rank_entry,
            ..Default::default()
        },
    )?;
    let rk_is_solo_dmg = rk_proj.team.members.is_empty()
        && matches!(
            rk_proj.outcome,
            BattleOutcome::Damage(_)
                | BattleOutcome::CombinedDamage(_)
                | BattleOutcome::SplitDamage(_)
        );
    if !rk_is_solo_dmg {
        return Ok(vec![rank_entry]);
    }

    let Some(role_rule) = damage.rule_pack().role(role_id) else {
        return Ok(vec![rank_entry]);
    };

    let rk_title = role_rule
        .entries
        .iter()
        .find(|e| e.number == rank_entry)
        .map(|e| e.title.as_str())
        .unwrap_or("");
    let rk_stem = canonical_entry_stem(rk_title);

    // 按主干名去重：同一招式存在多个变体（如霜渐/声骸、一锻雪/三锻雪、单段/总伤）时，
    // 优先保留排行条目本身，其余主干取 0 链期望伤害更高的一条作为代表。
    let mut best_by_stem: BTreeMap<String, (u8, f64)> = BTreeMap::new();
    let (rk_val, _) = eval_metric(damage, &c0, rank_entry)?;
    best_by_stem.insert(rk_stem.clone(), (rank_entry, rk_val));

    for entry in &role_rule.entries {
        if entry.number == rank_entry {
            continue;
        }
        let stem = canonical_entry_stem(&entry.title);
        if stem == rk_stem {
            continue;
        }
        let Ok(proj) = damage.calculate_outcome(
            &c0,
            &BattleScenario {
                entry_number: entry.number,
                ..Default::default()
            },
        ) else {
            continue;
        };
        if !proj.team.members.is_empty() {
            continue;
        }
        let val = match proj.outcome {
            BattleOutcome::Damage(d) => d.expected_damage,
            BattleOutcome::CombinedDamage(c) => c.expected_damage,
            BattleOutcome::SplitDamage(s) => s.components.iter().map(|c| c.expected_damage).sum(),
            BattleOutcome::Healing(_) | BattleOutcome::Shield(_) | BattleOutcome::Locked(_) => {
                continue;
            }
        };
        if val <= 0.0 {
            continue;
        }
        match best_by_stem.get_mut(&stem) {
            Some(existing) if val > existing.1 => *existing = (entry.number, val),
            None => {
                best_by_stem.insert(stem, (entry.number, val));
            }
            _ => {}
        }
    }

    let mut entries: Vec<u8> = best_by_stem.into_values().map(|(n, _)| n).collect();
    entries.sort_unstable();
    Ok(entries)
}

/// 逐条评估条目集合的期望伤害与暴击率。
fn eval_entry_values(
    damage: &DamageArchive,
    detail: &CharacterDetail,
    entries: &[u8],
) -> Result<Vec<(f64, Option<f64>)>> {
    let mut out = Vec::with_capacity(entries.len());
    for &entry_number in entries {
        out.push(eval_metric(damage, detail, entry_number)?);
    }
    Ok(out)
}

/// 取条目集合中的最高暴击率：避免次要低暴击招式拉低平均值而掩盖主力招式的 100% 暴击钳制（如布兰特 2 链）。
fn max_entry_crit_rate(vals: &[(f64, Option<f64>)]) -> Option<f64> {
    vals.iter().filter_map(|(_, cr)| *cr).reduce(f64::max)
}

/// 按 0 链固定伤害占比加权汇总各条目的相对边际收益率（几何均值一阶导），
/// 免疫高链纯技能倍率变化带来的虚假占比漂移。
fn weighted_relative_marginal(
    base_vals: &[(f64, Option<f64>)],
    new_vals: &[(f64, Option<f64>)],
    weights: &[f64],
    step: f64,
) -> f64 {
    let mut sum = 0.0;
    for (((v0, _), (v1, _)), &w) in base_vals.iter().zip(new_vals).zip(weights) {
        if *v0 > 0.0 {
            let rel = ((*v1 - *v0) / (*v0 * step)).max(0.0);
            sum += w * rel;
        }
    }
    sum
}

/// 联合评估一组条目的总期望数值与最高暴击率。
fn eval_entries_metric(
    damage: &DamageArchive,
    detail: &CharacterDetail,
    entries: &[u8],
) -> Result<(f64, Option<f64>)> {
    let vals = eval_entry_values(damage, detail, entries)?;
    let total: f64 = vals.iter().map(|(v, _)| *v).sum();
    Ok((total, max_entry_crit_rate(&vals)))
}

/// 探测角色在当前共鸣链下，已触发暴击率 > 96% 的招式本身是否具备“超过 100% 暴击率仍转化为伤害”的机制
/// （例如奥古斯塔 2/6 链超暴击转爆伤）。只检测溢出招式自身，避免被同角色其它未满暴招式（如布兰特解放）误触发。
fn has_crit_overflow_conversion(
    damage: &DamageArchive,
    candidate: &CharacterDetail,
    entries: &[u8],
    base_vals: &[(f64, Option<f64>)],
) -> bool {
    let mut found_overflow = false;
    for (&entry_number, &(_, cr_opt)) in entries.iter().zip(base_vals) {
        let Some(cr) = cr_opt else {
            continue;
        };
        if cr <= 0.96 {
            continue;
        }
        found_overflow = true;
        let push_over_cap = (101.0 - cr * 100.0).max(0.0);
        let base_over = if push_over_cap > 0.0 {
            add_sub_perturbation(candidate, "暴击", true, push_over_cap)
        } else {
            candidate.clone()
        };
        let plus_one = add_sub_perturbation(&base_over, "暴击", true, 1.0);
        let Ok((v0, _)) = eval_metric(damage, &base_over, entry_number) else {
            return false;
        };
        let Ok((v1, _)) = eval_metric(damage, &plus_one, entry_number) else {
            return false;
        };
        if !(v0 > 0.0 && (v1 - v0) / v0 > 1e-4) {
            return false;
        }
    }
    found_overflow
}

fn select_consistent_c4_crit(
    damage: &DamageArchive,
    entries: &[u8],
    detail: &CharacterDetail,
) -> Result<CharacterDetail> {
    let as_cr = with_c4_main(detail, "暴击", "22%");
    let as_cd = with_c4_main(detail, "暴击伤害", "44%");
    let (v_cr_c0, _) = eval_entries_metric(damage, &with_chain(&as_cr, 0), entries)?;
    let (v_cd_c0, _) = eval_entries_metric(damage, &with_chain(&as_cd, 0), entries)?;
    let cr_c6_detail = with_chain(&as_cr, 6);
    let cr_c6_vals = eval_entry_values(damage, &cr_c6_detail, entries)?;
    let cr_c6 = max_entry_crit_rate(&cr_c6_vals);
    let cr_safe_at_c6 = cr_c6.is_none_or(|cr| {
        cr <= 0.96 || has_crit_overflow_conversion(damage, &cr_c6_detail, entries, &cr_c6_vals)
    });
    if v_cr_c0 > v_cd_c0 && cr_safe_at_c6 {
        Ok(as_cr)
    } else {
        Ok(as_cd)
    }
}

fn with_c4_main(detail: &CharacterDetail, name: &str, value: &str) -> CharacterDetail {
    let mut cloned = detail.clone();
    if let Some(phantom_data) = &mut cloned.phantom_data
        && let Some(slots) = &mut phantom_data.equip_phantom_list
        && let Some(echo4) = slots.iter_mut().flatten().find(|echo| echo.cost == 4)
        && let Some(mains) = &mut echo4.main_props
        && let Some(first) = mains.first_mut()
        && matches!(first.attribute_name.as_str(), "暴击" | "暴击伤害" | "攻击")
    {
        first.attribute_name = name.to_owned();
        first.attribute_value = value.to_owned();
    }
    cloned
}

fn count_cr_sub_rolls(detail: &CharacterDetail) -> usize {
    detail
        .phantom_data
        .as_ref()
        .and_then(|p| p.equip_phantom_list.as_ref())
        .map(|slots| {
            slots
                .iter()
                .flatten()
                .filter_map(|e| e.sub_props.as_ref())
                .flatten()
                .filter(|p| p.attribute_name == "暴击")
                .count()
        })
        .unwrap_or(0)
}

fn strip_one_cr_sub(detail: &mut CharacterDetail) -> bool {
    if let Some(phantom_data) = &mut detail.phantom_data
        && let Some(slots) = &mut phantom_data.equip_phantom_list
    {
        for echo in slots.iter_mut().flatten().rev() {
            if let Some(subs) = &mut echo.sub_props
                && let Some(pos) = subs.iter().position(|p| p.attribute_name == "暴击")
            {
                subs.remove(pos);
                return true;
            }
        }
    }
    false
}

fn add_sub_perturbation(
    detail: &CharacterDetail,
    prop_name: &str,
    is_percent: bool,
    step: f64,
) -> CharacterDetail {
    let mut cloned = detail.clone();
    let formatted = if is_percent {
        format!("{step:.1}%")
    } else {
        format!("{step:.0}")
    };
    if let Some(phantom_data) = &mut cloned.phantom_data
        && let Some(slots) = &mut phantom_data.equip_phantom_list
        && let Some(Some(echo0)) = slots.first_mut()
    {
        echo0
            .sub_props
            .get_or_insert_with(Vec::new)
            .push(EchoProperty {
                attribute_name: prop_name.to_owned(),
                attribute_value: formatted,
                extra: BTreeMap::new(),
            });
    }
    cloned
}

fn realistic_sub_roll(name: &str, raw_value: &str) -> String {
    let is_pct = raw_value.ends_with('%');
    match (name, is_pct) {
        ("暴击", true) => "7.5%".into(),
        ("暴击伤害", true) => "15.0%".into(),
        ("攻击", true) | ("生命", true) => "8.6%".into(),
        ("防御", true) => "10.9%".into(),
        ("攻击", false) => "40".into(),
        ("生命", false) => "430".into(),
        ("防御", false) => "50".into(),
        ("共鸣效率", true) => "9.2%".into(),
        (n, true) if SKILL_PROP_NAMES.contains(&n) => "8.6%".into(),
        _ => raw_value.to_owned(),
    }
}

fn selected_sub_sum(tpl: &ScoringTemplate, keys: &BTreeSet<String>) -> f64 {
    let max_skill_w = tpl.skill_weight.iter().copied().fold(0.0_f64, f64::max);
    let mut sum = 0.0;
    for key in &tpl.max_sub_props {
        if key == "共鸣效率" {
            continue;
        }
        if let Some(idx) = SKILL_PROP_NAMES.iter().position(|n| *n == key) {
            if keys.contains("技能伤害加成") {
                sum += tpl.sub_props.get("技能伤害加成").copied().unwrap_or(0.0)
                    * tpl.skill_weight[idx]
                    * 11.6;
            }
        } else if key == "技能伤害加成" {
            if keys.contains("技能伤害加成") {
                sum += tpl.sub_props.get(key).copied().unwrap_or(0.0) * max_skill_w * 11.6;
            }
        } else if keys.contains(key)
            && let Ok(roll) = sub_max_roll(key)
        {
            sum += tpl.sub_props.get(key).copied().unwrap_or(0.0) * roll;
        }
    }
    sum
}

fn max_relative_sub_diff(a: &BTreeMap<String, f64>, b: &BTreeMap<String, f64>) -> f64 {
    let mut max_diff = 0.0_f64;
    for (k, &va) in a {
        if k == "共鸣效率" || va <= 0.0 {
            continue;
        }
        let vb = b.get(k).copied().unwrap_or(0.0);
        let denom = va.max(vb).max(1e-6);
        let rel = (va - vb).abs() / denom;
        if rel > max_diff {
            max_diff = rel;
        }
    }
    max_diff
}

fn round5(v: f64) -> f64 {
    (v * 100_000.0).round() / 100_000.0
}

fn main_max_roll(cost: &str, key: &str) -> Result<f64> {
    let val = match (cost, key) {
        ("1", "生命%") => 22.8,
        ("1", "攻击%") | ("1", "防御%") => 18.0,
        ("1", "生命") => 2280.0,
        ("3", "生命%") | ("3", "攻击%") | ("3", "属性伤害加成") => 30.0,
        ("3", "防御%") => 38.0,
        ("3", "共鸣效率") => 32.0,
        ("3", "攻击") => 100.0,
        ("4", "生命%") | ("4", "攻击%") => 33.0,
        ("4", "防御%") => 41.8,
        ("4", "暴击") => 22.0,
        ("4", "暴击伤害") => 44.0,
        ("4", "治疗效果加成") => 26.4,
        ("4", "攻击") => 150.0,
        _ => anyhow::bail!("未知的 COST{cost} 主词条满值键：{key}"),
    };
    Ok(val)
}

fn sub_max_roll(key: &str) -> Result<f64> {
    let val = match key {
        "攻击" => 60.0,
        "生命" => 580.0,
        "防御" => 70.0,
        "攻击%" | "生命%" | "技能伤害加成" => 11.6,
        "防御%" => 14.7,
        "暴击" => 10.5,
        "暴击伤害" => 21.0,
        "共鸣效率" => 12.4,
        _ => anyhow::bail!("未知的副词条满值键：{key}"),
    };
    Ok(val)
}

/// 辅助函数：加载角色 0 链基础评分模板（供离线标定与单元测试调用）。
pub fn base_template_for_role(
    scoring: &ScoringArchive,
    role_name: &str,
) -> Option<ScoringTemplate> {
    scoring
        .templates()
        .get(&format!("{role_name}/calc.json"))
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;

    #[test]
    fn score_max_formula_matches_all_bundled_templates() {
        let catalog = Catalog::bundled().unwrap();
        let scoring = ScoringArchive::bundled(&catalog).unwrap();
        for (key, tpl) in scoring.templates() {
            let mut recomputed = tpl.clone();
            recompute_score_max(&mut recomputed).unwrap();
            for (got, want) in recomputed.score_max.iter().zip(&tpl.score_max) {
                assert!(
                    (got - want).abs() < 0.02,
                    "模板 {key} score_max 不一致: got={:?}, want={:?}",
                    recomputed.score_max,
                    tpl.score_max
                );
            }
        }
    }

    #[test]
    fn all_bundled_templates_theoretical_max_hit_50_and_ace() {
        let catalog = Catalog::bundled().unwrap();
        let scoring = ScoringArchive::bundled(&catalog).unwrap();

        let format_roll = |key: &str, roll: f64| -> (String, String) {
            if let Some(stem) = key.strip_suffix('%') {
                (stem.to_owned(), format!("{roll}%"))
            } else if matches!(key, "生命" | "攻击" | "防御") {
                (key.to_owned(), format!("{roll:.0}"))
            } else if key == "属性伤害加成" {
                ("热熔伤害加成".to_owned(), format!("{roll}%"))
            } else {
                (key.to_owned(), format!("{roll}%"))
            }
        };

        for (key, tpl) in scoring.templates() {
            let best_skill_idx = tpl
                .skill_weight
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a.total_cmp(b))
                .map(|(idx, _)| idx)
                .unwrap_or(0);
            let sub_props: Vec<EchoProperty> = tpl
                .max_sub_props
                .iter()
                .map(|sk| {
                    let (name, value) = if sk == "技能伤害加成" {
                        (SKILL_PROP_NAMES[best_skill_idx].to_owned(), "11.6%".into())
                    } else if SKILL_PROP_NAMES.contains(&sk.as_str()) {
                        (sk.clone(), "11.6%".into())
                    } else {
                        format_roll(sk, sub_max_roll(sk).unwrap())
                    };
                    EchoProperty {
                        attribute_name: name,
                        attribute_value: value,
                        extra: BTreeMap::new(),
                    }
                })
                .collect();

            for (cost, cost_str, mkey) in [(1u8, "1", "1.1"), (3u8, "3", "3.1"), (4u8, "4", "4.1")]
            {
                let main_props: Vec<EchoProperty> = tpl.max_main_props[mkey]
                    .iter()
                    .map(|mk| {
                        let (name, value) = format_roll(mk, main_max_roll(cost_str, mk).unwrap());
                        EchoProperty {
                            attribute_name: name,
                            attribute_value: value,
                            extra: BTreeMap::new(),
                        }
                    })
                    .collect();
                let scored = scoring
                    .score_single_echo(1205, cost, 0, &main_props, &sub_props, tpl)
                    .unwrap();
                assert_eq!(
                    scored.normalized_score, 50.0,
                    "模板 {key} COST{cost} 理论满滚应精确得 50.00 分（raw={}, score_max={:?}）",
                    scored.raw_score, tpl.score_max
                );
                assert_eq!(
                    scored.grade,
                    crate::charinfo::scoring::ScoreGrade::ACE,
                    "模板 {key} COST{cost} 理论满滚应达到 ACE 评级"
                );
            }
        }

        // 校验长离 6 链极限理论模板整体得分为 250.00（ACE）
        let changli = crate::charinfo::theory::character(&catalog, &[1205]).unwrap();
        let proj = scoring.calculate(&changli).unwrap();
        assert_eq!(proj.total_score, 250.0);
        assert_eq!(proj.total_grade, crate::charinfo::scoring::ScoreGrade::ACE);
    }

    #[test]
    fn calibrator_detects_real_chain_stat_shifts() {
        let catalog = Catalog::bundled().unwrap();
        let scoring = ScoringArchive::bundled(&catalog).unwrap();
        let damage = DamageArchive::from_catalog(&catalog).unwrap();

        // 弗洛洛高链余响层数暴增带来巨量暴击伤害，2 链与 6 链的暴击/爆伤相对权重应显著分裂。
        let phrolova = crate::charinfo::theory::character(&catalog, &[1608]).unwrap();
        let base_tpl = base_template_for_role(&scoring, "弗洛洛").unwrap();
        let cal = calibrate_role(&damage, &base_tpl, &phrolova).unwrap();
        assert!(
            cal.has_chain_splits(),
            "弗洛洛高链余响爆伤变化应触发分链权重分裂"
        );
        let c0_cr = cal.snapshots[0].sub_props["暴击"];
        let c6_cr = cal.snapshots[6].sub_props["暴击"];
        let c0_cd = cal.snapshots[0].sub_props["暴击伤害"];
        let c6_cd = cal.snapshots[6].sub_props["暴击伤害"];
        assert!(
            c6_cr > c0_cr && c6_cd < c0_cd,
            "弗洛洛 6 链高爆伤稀释后暴击权重应上升、爆伤权重应下降: c0=({c0_cr},{c0_cd}), c6=({c6_cr},{c6_cd})"
        );
        // 达妮娅 1 链仅提供 +30% 爆伤：应保持 4C 一致、暴击权重上升且爆伤权重下降，不因阈值翻转误归零。
        let daniya = crate::charinfo::theory::character(&catalog, &[1211]).unwrap();
        let daniya_tpl = base_template_for_role(&scoring, "达妮娅").unwrap();
        let daniya_cal = calibrate_role(&damage, &daniya_tpl, &daniya).unwrap();
        assert!(
            daniya_cal.snapshots[1].sub_props["暴击"] > daniya_cal.snapshots[0].sub_props["暴击"]
                && daniya_cal.snapshots[1].sub_props["暴击伤害"]
                    < daniya_cal.snapshots[0].sub_props["暴击伤害"],
            "达妮娅 1 链 +30% 爆伤应提升暴击权重并稀释爆伤权重"
        );

        // 洛瑟菈 1 链提供 +20% 暴击：暴击权重应平滑下调但仍保持正值，不因合成面板溢出归零；
        // 且多招式联合测算下 6 链断舍离单招增伤不会把整套技能伤害加成权重打穿至极低值。
        let rosella = crate::charinfo::theory::character(&catalog, &[1109]).unwrap();
        let rosella_tpl = base_template_for_role(&scoring, "洛瑟菈").unwrap();
        let rosella_cal = calibrate_role(&damage, &rosella_tpl, &rosella).unwrap();
        let r_c0_cr = rosella_cal.snapshots[0].sub_props["暴击"];
        let r_c1_cr = rosella_cal.snapshots[1].sub_props["暴击"];
        let r_c6_skill = rosella_cal.snapshots[6].sub_props["技能伤害加成"];
        assert!(
            r_c1_cr > 0.5 && r_c1_cr < r_c0_cr,
            "洛瑟菈 1 链暴击权重应平滑下调并保持有效正值: c0={r_c0_cr}, c1={r_c1_cr}"
        );
        assert!(
            r_c6_skill > 0.55,
            "洛瑟菈 6 链多招式联合测算下技能伤害加成不应被单招打穿: c6={r_c6_skill}"
        );

        // 奥古斯塔 2/6 链拥有“暴击超过 100% 后按 1:2 转为爆伤”机制：不应被误判为暴击溢出而暴砍暴击权重。
        let augusta = crate::charinfo::theory::character(&catalog, &[1306]).unwrap();
        let augusta_tpl = base_template_for_role(&scoring, "奥古斯塔").unwrap();
        let augusta_cal = calibrate_role(&damage, &augusta_tpl, &augusta).unwrap();
        let a_c2_cr = augusta_cal.snapshots[2].sub_props["暴击"];
        let a_c6_cr = augusta_cal.snapshots[6].sub_props["暴击"];
        assert!(
            a_c2_cr > 1.5 && a_c6_cr > 1.4,
            "奥古斯塔 2/6 链超暴击转爆伤机制下暴击权重不应塌陷: c2={a_c2_cr}, c6={a_c6_cr}"
        );

        // 纯治疗/辅助模板（穗穗、莫宁、守岸人、莉莉、露希尔）保持 0 链功能性权重，不按单一输出招式分裂。
        for (rid, name) in [
            (1110_u32, "穗穗"),
            (1209, "莫宁"),
            (1505, "守岸人"),
            (1512, "莉莉"),
            (1513, "露希尔"),
        ] {
            let detail = crate::charinfo::theory::character(&catalog, &[rid]).unwrap();
            let tpl = base_template_for_role(&scoring, name).unwrap();
            let cal = calibrate_role(&damage, &tpl, &detail).unwrap();
            assert!(
                !cal.has_chain_splits(),
                "纯奶辅角色 {name} ({rid}) 不应按纯输出公式分裂高链权重"
            );
        }

        // 布兰特 2 链仅主力招式火焰归亡曲 +30% 暴击：必须按最高暴击率探测溢出，
        // 避免被无暴击加成的解放招式拉低均值而使暴击权重误塌陷。
        let brant = crate::charinfo::theory::character(&catalog, &[1206]).unwrap();
        let brant_tpl = base_template_for_role(&scoring, "布兰特").unwrap();
        let brant_cal = calibrate_role(&damage, &brant_tpl, &brant).unwrap();
        let b_c2_cr = brant_cal.snapshots[2].sub_props["暴击"];
        assert!(
            b_c2_cr > 1.2 && b_c2_cr < brant_cal.snapshots[0].sub_props["暴击"],
            "布兰特 2 链暴击权重应平滑下调而不应塌陷: c2={b_c2_cr}"
        );

        // 丽贝卡 5 链稀释后 6 链普攻增伤倍增回弹：6 链应直接复用 0 链基础模板，不产生空壳分链文件。
        let rebecca = crate::charinfo::theory::character(&catalog, &[1308]).unwrap();
        let rebecca_tpl = base_template_for_role(&scoring, "丽贝卡").unwrap();
        let rebecca_cal = calibrate_role(&damage, &rebecca_tpl, &rebecca).unwrap();
        let c6_bucket = rebecca_cal
            .buckets
            .iter()
            .find(|b| (b.start_chain..=b.end_chain).contains(&6))
            .expect("必须覆盖 6 链");
        assert!(
            c6_bucket.template_suffix.is_none(),
            "丽贝卡 6 链回弹至 0 链阈值内，不应生成冗余分链模板: {:?}",
            c6_bucket.template_suffix
        );
    }

    #[test]
    #[ignore = "全角色分链权重自动标定器：默认仅打印报表；设置 WUWANN_APPLY_CALIBRATION=1 时回写 assets/scoring/scoring.json"]
    fn calibrate_all_characters_and_optionally_write_scoring_json() {
        let catalog = Catalog::bundled().unwrap();
        let scoring = ScoringArchive::bundled(&catalog).unwrap();
        let damage = DamageArchive::from_catalog(&catalog).unwrap();

        let raw_tp: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../assets/panels/theoretical-source-w.json"
        ))
        .unwrap();
        let mut details: Vec<CharacterDetail> =
            serde_json::from_str(raw_tp["source_data"].as_str().unwrap()).unwrap();
        for d in &mut details {
            let summary = d.role.clone();
            d.normalize(&summary).unwrap();
        }
        // 补齐未收录在 theoretical-source-w.json 中的衍射漂泊者（1502/1501），确保全 64 角色无遗漏。
        if !details.iter().any(|d| d.role.role_id == 1502)
            && let Some(havoc_rover) = details.iter().find(|d| d.role.role_id == 1604)
        {
            let mut spectro = havoc_rover.clone();
            spectro.role.role_id = 1502;
            spectro.role.role_name = "漂泊者·衍射".into();
            spectro.role.attribute_id = 5;
            spectro.role.attribute_name = Some("衍射".into());
            if let Some(pd) = &mut spectro.phantom_data
                && let Some(slots) = &mut pd.equip_phantom_list
            {
                let spectro_echoes = [
                    (6000045_u32, "哀声鸷"),
                    (390077005, "青羽鹭"),
                    (390077024, "磐石守卫"),
                    (390070065, "审判战士"),
                    (390070067, "阿嗞嗞"),
                ];
                for (slot_idx, echo) in slots.iter_mut().flatten().enumerate() {
                    let (eid, ename) = spectro_echoes[slot_idx % spectro_echoes.len()];
                    echo.phantom_prop.phantom_prop_id = eid;
                    echo.phantom_prop.phantom_id = eid;
                    echo.phantom_prop.name = ename.into();
                    echo.fetter_detail.group_id = 5;
                    echo.fetter_detail.name = "浮星祛暗".into();
                    if let Some(mains) = &mut echo.main_props {
                        for p in mains.iter_mut() {
                            if p.attribute_name == "湮灭伤害加成" {
                                p.attribute_name = "衍射伤害加成".into();
                            }
                        }
                    }
                    if let Some(subs) = &mut echo.sub_props {
                        for p in subs.iter_mut() {
                            if p.attribute_name == "普攻伤害加成" {
                                p.attribute_name = "共鸣技能伤害加成".into();
                            }
                        }
                    }
                }
            }
            let summary = spectro.role.clone();
            spectro.normalize(&summary).unwrap();
            details.push(spectro);
        }

        // 保留已手工精调分链/套装条件的角色不被覆盖（安娜、心、菲比）；锁暝已随 0 链纯数学校准一并纳入自动分链标定
        let skip_ids = [1213_u32, 1311_u32, 1506_u32];
        let mut raw_pack: serde_json::Value =
            serde_json::from_slice(include_bytes!("../../assets/scoring/scoring.json")).unwrap();

        let mut split_count = 0usize;
        let mut added_templates = 0usize;
        for detail in &details {
            let rid = detail.role.role_id;
            if skip_ids.contains(&rid) {
                continue;
            }
            let Some(base_tpl) = base_template_for_role(&scoring, &detail.role.role_name) else {
                continue;
            };
            let cal = match calibrate_role(&damage, &base_tpl, detail) {
                Ok(c) => c,
                Err(err) => {
                    eprintln!("SKIP {rid} {}: {err:#}", detail.role.role_name);
                    continue;
                }
            };
            let max_shift = cal
                .snapshots
                .iter()
                .map(|s| s.max_rel_diff_from_c0)
                .fold(0.0_f64, f64::max);
            let base_key = format!("{}/calc.json", cal.role_name);
            let sibling = match rid {
                1310 => Some(1309),
                1406 => Some(1408),
                1502 => Some(1501),
                1604 => Some(1605),
                _ => None,
            };
            if !cal.has_chain_splits() {
                println!(
                    "KEEP  {rid} {:<10} (max_shift={:.1}%)",
                    cal.role_name,
                    max_shift * 100.0
                );
                // 同步清空此前曾错误生成过的自动分链条件，使不再需要分链的角色干净回到基础模板。
                for target_id in std::iter::once(rid).chain(sibling) {
                    if let Some(obj) = raw_pack["characters"][target_id.to_string()].as_object_mut()
                    {
                        obj.insert("base".into(), serde_json::Value::String(base_key.clone()));
                        obj.insert("conditions".into(), serde_json::Value::Array(Vec::new()));
                    }
                }
                continue;
            }
            split_count += 1;
            println!(
                "SPLIT {rid} {:<10} -> {} buckets (max_shift={:.1}%):",
                cal.role_name,
                cal.buckets.len(),
                max_shift * 100.0
            );
            let mut conditions = Vec::new();
            for bucket in &cal.buckets {
                let tpl_key = match &bucket.template_suffix {
                    None => base_key.clone(),
                    Some(suffix) => format!("{}/calc-{suffix}.json", cal.role_name),
                };
                println!(
                    "    [{}-{}链] {} | CR={:.3} CD={:.3} ATK%={:.3} HP%={:.3} DEF%={:.3} SKILL={:.3} score_max={:?}",
                    bucket.start_chain,
                    bucket.end_chain,
                    tpl_key,
                    bucket
                        .template
                        .sub_props
                        .get("暴击")
                        .copied()
                        .unwrap_or(0.0),
                    bucket
                        .template
                        .sub_props
                        .get("暴击伤害")
                        .copied()
                        .unwrap_or(0.0),
                    bucket
                        .template
                        .sub_props
                        .get("攻击%")
                        .copied()
                        .unwrap_or(0.0),
                    bucket
                        .template
                        .sub_props
                        .get("生命%")
                        .copied()
                        .unwrap_or(0.0),
                    bucket
                        .template
                        .sub_props
                        .get("防御%")
                        .copied()
                        .unwrap_or(0.0),
                    bucket
                        .template
                        .sub_props
                        .get("技能伤害加成")
                        .copied()
                        .unwrap_or(0.0),
                    bucket.template.score_max,
                );
                if bucket.template_suffix.is_some() {
                    added_templates += 1;
                    raw_pack["templates"][&tpl_key] =
                        serde_json::to_value(&bucket.template).unwrap();
                }
                for c in (bucket.start_chain..=bucket.end_chain).rev() {
                    conditions.push(serde_json::json!({
                        "equals": c,
                        "field": "chain",
                        "template": tpl_key,
                    }));
                }
            }
            conditions.sort_by(|a, b| b["equals"].as_u64().cmp(&a["equals"].as_u64()));
            for target_id in std::iter::once(rid).chain(sibling) {
                if let Some(obj) = raw_pack["characters"][target_id.to_string()].as_object_mut() {
                    obj.insert("base".into(), serde_json::Value::String(base_key.clone()));
                    obj.insert(
                        "conditions".into(),
                        serde_json::Value::Array(conditions.clone()),
                    );
                }
            }
        }
        // 清理已不再被任何角色基础/分链条件引用的废弃模板，避免 scoring.json 残留孤儿文件（保留通用模板 default/calc.json）。
        let mut referenced: BTreeSet<String> = BTreeSet::new();
        referenced.insert("default/calc.json".to_owned());
        if let Some(chars) = raw_pack["characters"].as_object() {
            for cfg in chars.values() {
                if let Some(base) = cfg["base"].as_str() {
                    referenced.insert(base.to_owned());
                }
                if let Some(conds) = cfg["conditions"].as_array() {
                    for cond in conds {
                        if let Some(t) = cond["template"].as_str() {
                            referenced.insert(t.to_owned());
                        }
                    }
                }
            }
        }
        let removed_orphans = if let Some(templates) = raw_pack["templates"].as_object_mut() {
            let before = templates.len();
            templates.retain(|k, _| referenced.contains(k));
            before - templates.len()
        } else {
            0
        };
        println!(
            "\nSummary: {split_count} roles split, +{added_templates} split templates, -{removed_orphans} orphan templates (total templates = {})",
            raw_pack["templates"].as_object().unwrap().len()
        );

        if std::env::var("WUWANN_APPLY_CALIBRATION").as_deref() == Ok("1") {
            let out_path = std::path::Path::new("assets/scoring/scoring.json");
            let bytes = serde_json::to_vec_pretty(&raw_pack).unwrap();
            std::fs::write(out_path, bytes).unwrap();
            println!("Wrote updated scoring pack to {}", out_path.display());
        }
    }

    #[test]
    #[ignore = "全量体检：输出全 63 角色乘区极值/异常、排行条目实测对比与 0 链纯数学权重复核报表"]
    fn audit_all_roles_damage_ranks_and_c0_weights() {
        let catalog = Catalog::bundled().unwrap();
        let scoring = ScoringArchive::bundled(&catalog).unwrap();
        let damage = DamageArchive::from_catalog(&catalog).unwrap();

        let raw_tp: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../assets/panels/theoretical-source-w.json"
        ))
        .unwrap();
        let mut details: Vec<CharacterDetail> =
            serde_json::from_str(raw_tp["source_data"].as_str().unwrap()).unwrap();
        for d in &mut details {
            let summary = d.role.clone();
            d.normalize(&summary).unwrap();
        }
        if !details.iter().any(|d| d.role.role_id == 1502)
            && let Some(havoc_rover) = details.iter().find(|d| d.role.role_id == 1604)
        {
            let mut spectro = havoc_rover.clone();
            spectro.role.role_id = 1502;
            spectro.role.role_name = "漂泊者·衍射".into();
            spectro.role.attribute_id = 5;
            spectro.role.attribute_name = Some("衍射".into());
            let summary = spectro.role.clone();
            spectro.normalize(&summary).unwrap();
            details.push(spectro);
        }
        details.sort_by_key(|d| d.role.role_id);

        // 第一部分：全 63 角色 × 全条目（0+1 与 6+5）乘区极值与异常排查
        println!("================ PART A: MULTIPLIER SANITY AUDIT (63 roles) ================");
        let mut max_bonus = (0.0_f64, String::new());
        let mut max_deepen = (0.0_f64, String::new());
        let mut max_cr = (0.0_f64, String::new());
        let mut max_cd = (0.0_f64, String::new());
        let mut anomalies = Vec::new();
        let mut total_checked = 0usize;

        for detail in &details {
            let rid = detail.role.role_id;
            let rname = &detail.role.role_name;
            let Some(rule) = damage.rule_pack().role(rid) else {
                anomalies.push(format!("MISSING RULE: {rid} {rname}"));
                continue;
            };
            for (chain, rank) in [(0u8, 1u32), (6u8, 5u32)] {
                let mut d = with_chain(&build_calibration_baseline(detail), chain);
                d.weapon_data.reson_level = Some(rank);
                for entry in &rule.entries {
                    total_checked += 1;
                    let res = damage.calculate_outcome(
                        &d,
                        &BattleScenario {
                            entry_number: entry.number,
                            ..Default::default()
                        },
                    );
                    let tag = format!(
                        "{rid} {rname} C{chain}R{rank} #{}({})",
                        entry.number, entry.title
                    );
                    match res {
                        Err(err) => anomalies.push(format!("ERR {tag}: {err:#}")),
                        Ok(proj) => {
                            let mut check_dmg = |p: &crate::charinfo::damage::DamageProjection| {
                                if p.damage_bonus > max_bonus.0 {
                                    max_bonus = (p.damage_bonus, tag.clone());
                                }
                                if p.damage_deepen > max_deepen.0 {
                                    max_deepen = (p.damage_deepen, tag.clone());
                                }
                                if p.crit_rate > max_cr.0 {
                                    max_cr = (p.crit_rate, tag.clone());
                                }
                                if p.crit_damage_multiplier > max_cd.0 {
                                    max_cd = (p.crit_damage_multiplier, tag.clone());
                                }
                                if p.damage_bonus > 4.0
                                    || p.damage_bonus < -0.5
                                    || p.damage_deepen > 2.5
                                    || p.crit_rate < 0.05
                                    || p.crit_damage_multiplier > 5.5
                                    || p.defense_multiplier < 0.35
                                    || p.defense_multiplier > 1.01
                                    || p.expected_damage <= 0.0
                                    || !p.expected_damage.is_finite()
                                {
                                    anomalies.push(format!(
                                        "OUTLIER {tag}: exp={:.0} bonus={:.2} deepen={:.2} cr={:.2} cd={:.2} def={:.3} res={:.3} multi={:.2}",
                                        p.expected_damage,
                                        p.damage_bonus,
                                        p.damage_deepen,
                                        p.crit_rate,
                                        p.crit_damage_multiplier,
                                        p.defense_multiplier,
                                        p.resistance_multiplier,
                                        p.skill_multiplier
                                    ));
                                }
                            };
                            match &proj.outcome {
                                BattleOutcome::Damage(p) => check_dmg(p),
                                BattleOutcome::CombinedDamage(c) => {
                                    for p in &c.components {
                                        check_dmg(p);
                                    }
                                }
                                BattleOutcome::SplitDamage(s) => {
                                    for p in &s.components {
                                        check_dmg(p);
                                    }
                                }
                                BattleOutcome::Healing(h) if h.healing_value <= 0.0 => {
                                    anomalies.push(format!("ZERO_HEAL {tag}"));
                                }
                                BattleOutcome::Shield(s) if s.shield_value <= 0.0 => {
                                    anomalies.push(format!("ZERO_SHIELD {tag}"));
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
        println!("Total checked (roles × entries × C0/C6): {total_checked}");
        println!("Max damage_bonus: {:.3} ({})", max_bonus.0, max_bonus.1);
        println!("Max damage_deepen: {:.3} ({})", max_deepen.0, max_deepen.1);
        println!("Max crit_rate: {:.3} ({})", max_cr.0, max_cr.1);
        println!("Max crit_dmg: {:.3} ({})", max_cd.0, max_cd.1);
        println!("Anomalies found: {}", anomalies.len());
        for a in &anomalies {
            println!("  ! {a}");
        }

        // 第二部分：全 63 角色排行条目与全部条目实测期望伤害对比
        println!("\n================ PART B: RANK ENTRY NUMERICAL AUDIT ================");
        for detail in &details {
            let rid = detail.role.role_id;
            let rname = &detail.role.role_name;
            let Some(rule) = damage.rule_pack().role(rid) else {
                continue;
            };
            let rank_num = rule.rank_entry.unwrap_or(0);
            let d0 = with_chain(&build_calibration_baseline(detail), 0);
            let mut rows = Vec::new();
            for entry in &rule.entries {
                let Ok(proj) = damage.calculate_outcome(
                    &d0,
                    &BattleScenario {
                        entry_number: entry.number,
                        ..Default::default()
                    },
                ) else {
                    continue;
                };
                let is_team = !proj.team.members.is_empty();
                let (kind, val) = match &proj.outcome {
                    BattleOutcome::Damage(p) => ("DMG", p.expected_damage),
                    BattleOutcome::CombinedDamage(c) => ("CMB", c.expected_damage),
                    BattleOutcome::SplitDamage(s) => {
                        ("SPL", s.components.iter().map(|c| c.expected_damage).sum())
                    }
                    BattleOutcome::Healing(h) => ("HEAL", h.healing_value),
                    BattleOutcome::Shield(s) => ("SHLD", s.shield_value),
                    BattleOutcome::Locked(_) => ("LOCK", 0.0),
                };
                rows.push((entry.number, entry.title.clone(), kind, is_team, val));
            }
            let cur = rows.iter().find(|r| r.0 == rank_num);
            let max_solo_dmg = rows
                .iter()
                .filter(|r| !r.3 && matches!(r.2, "DMG" | "CMB" | "SPL"))
                .max_by(|a, b| a.4.total_cmp(&b.4));
            let flagged = cur.is_some_and(|c| {
                c.3 || c.1.contains("尾刀")
                    || max_solo_dmg.is_some_and(|m| {
                        m.0 != c.0 && m.4 > c.4 * 1.15 && matches!(c.2, "DMG" | "CMB" | "SPL")
                    })
            });
            if flagged {
                println!("FLAG {rid} {rname} (current rank=#{rank_num}):");
                for (num, title, kind, is_team, val) in &rows {
                    let mark = if *num == rank_num { " <-- CUR" } else { "" };
                    let t_tag = if *is_team { "TEAM" } else { "SOLO" };
                    println!("    #{num:2} [{kind:4}|{t_tag}] {val:>9.0}  {title}{mark}");
                }
            }
        }

        // 第三部分：全 63 角色 0 链纯数学边际收益与当前基础模板对照（含暴击溢出剥离）
        println!(
            "\n================ PART C: C0 PURE-MATH WEIGHT AUDIT (CR-STRIPPED) ================"
        );
        for detail in &details {
            let rid = detail.role.role_id;
            let rname = &detail.role.role_name;
            let Some(base_tpl) = base_template_for_role(&scoring, rname) else {
                continue;
            };
            let Some(rank_num) = damage.source_ranking_entry(rid) else {
                continue;
            };
            let base0 = with_chain(&build_calibration_baseline(detail), 0);
            let entries = collect_calibration_entries(&damage, &base0, rid, rank_num).unwrap();
            let mut cand = select_consistent_c4_crit(&damage, &entries, &base0).unwrap();
            let orig_cr_rolls = count_cr_sub_rolls(&cand);
            let mut base_vals = eval_entry_values(&damage, &cand, &entries).unwrap();
            let mut crit_rate = max_entry_crit_rate(&base_vals);
            let mut kept_cr_rolls = orig_cr_rolls;
            let has_overflow_conv = crit_rate.is_some_and(|cr| cr > 0.96)
                && has_crit_overflow_conversion(&damage, &cand, &entries, &base_vals);
            if !has_overflow_conv {
                while crit_rate.is_some_and(|cr| cr > 0.96) && kept_cr_rolls > 0 {
                    if !strip_one_cr_sub(&mut cand) {
                        break;
                    }
                    kept_cr_rolls -= 1;
                    base_vals = eval_entry_values(&damage, &cand, &entries).unwrap();
                    crit_rate = max_entry_crit_rate(&base_vals);
                }
            }
            let cr_budget_factor =
                if !has_overflow_conv && orig_cr_rolls > 0 && kept_cr_rolls < orig_cr_rolls {
                    ((kept_cr_rolls as f64 + 1.0) / (orig_cr_rolls as f64 + 1.0)).clamp(0.45, 1.0)
                } else {
                    1.0
                };
            let total: f64 = base_vals.iter().map(|(v, _)| *v).sum();
            let weights: Vec<f64> = base_vals.iter().map(|(v, _)| *v / total).collect();

            // 测算全部战斗副词条的纯数学相对边际收益（归一化至当前模板暴伤权重）
            let mut raw = BTreeMap::new();
            for (tpl_key, prop_name, is_pct, step, _) in COMBAT_SUBSTATS {
                let p = add_sub_perturbation(&cand, prop_name, is_pct, step);
                let nv = eval_entry_values(&damage, &p, &entries).unwrap();
                let mut m = weighted_relative_marginal(&base_vals, &nv, &weights, step);
                if tpl_key == "暴击" {
                    m *= cr_budget_factor;
                }
                raw.insert(tpl_key, m);
            }
            let mut sk_raw = [0.0_f64; 4];
            for (idx, &sp) in SKILL_PROP_NAMES.iter().enumerate() {
                let p = add_sub_perturbation(&cand, sp, true, 1.0);
                let nv = eval_entry_values(&damage, &p, &entries).unwrap();
                sk_raw[idx] = weighted_relative_marginal(&base_vals, &nv, &weights, 1.0);
            }

            let cd_m = raw["暴击伤害"];
            let is_dps = is_crit_dps_template(&base_tpl);
            if !is_dps || cd_m <= 1e-9 {
                println!(
                    "SUPP {rid} {:<8} (CR={:.2} CD={:.2} HP%={:.2} ATK%={:.2} DEF%={:.2} ER={:.2} sk_w={:?})",
                    rname,
                    base_tpl.sub_props.get("暴击").copied().unwrap_or(0.0),
                    base_tpl.sub_props.get("暴击伤害").copied().unwrap_or(0.0),
                    base_tpl.sub_props.get("生命%").copied().unwrap_or(0.0),
                    base_tpl.sub_props.get("攻击%").copied().unwrap_or(0.0),
                    base_tpl.sub_props.get("防御%").copied().unwrap_or(0.0),
                    base_tpl.sub_props.get("共鸣效率").copied().unwrap_or(0.0),
                    base_tpl.skill_weight
                );
                continue;
            }
            let cur_cd = base_tpl
                .sub_props
                .get("暴击伤害")
                .copied()
                .unwrap_or(1.0)
                .max(1e-6);
            let scale = cur_cd / cd_m;
            let math_cr = raw["暴击"] * scale;
            let math_atk = raw["攻击%"] * scale;
            let math_hp = raw["生命%"] * scale;
            let math_def = raw["防御%"] * scale;
            let math_sk_max = sk_raw.iter().copied().fold(0.0_f64, f64::max) * scale;

            let cur_cr = base_tpl.sub_props.get("暴击").copied().unwrap_or(0.0);
            let cur_atk = base_tpl.sub_props.get("攻击%").copied().unwrap_or(0.0);
            let cur_hp = base_tpl.sub_props.get("生命%").copied().unwrap_or(0.0);
            let cur_def = base_tpl.sub_props.get("防御%").copied().unwrap_or(0.0);
            let cur_sk = base_tpl
                .sub_props
                .get("技能伤害加成")
                .copied()
                .unwrap_or(0.0);

            let rel = |a: f64, b: f64| {
                let d = a.max(b);
                if d < 0.05 { 0.0 } else { (a - b).abs() / d }
            };
            let max_gap = [
                rel(cur_cr, math_cr),
                rel(cur_atk, math_atk),
                rel(cur_hp, math_hp),
                rel(cur_def, math_def),
            ]
            .into_iter()
            .fold(0.0_f64, f64::max);

            let tag = if max_gap >= 0.25 { "WARN" } else { "OK  " };
            println!(
                "{tag} {rid} {:<8} gap={:4.0}% cr={:.2}(k{kept_cr_rolls}/{orig_cr_rolls}) | CR:{:.2}->{:.2} CD:{:.2} ATK%:{:.2}->{:.2} HP%:{:.2}->{:.2} DEF%:{:.2}->{:.2} SK:{:.2}->{:.2} sw={:?}",
                rname,
                max_gap * 100.0,
                crit_rate.unwrap_or(0.0),
                cur_cr,
                math_cr,
                cur_cd,
                cur_atk,
                math_atk,
                cur_hp,
                math_hp,
                cur_def,
                math_def,
                cur_sk,
                math_sk_max,
                base_tpl.skill_weight,
            );
        }
    }

    #[test]
    #[ignore = "0链纯数学精确校准：针对指定5名0链失衡角色在最优0链配装下重算calc.json；设置 WUWANN_APPLY_C0_CALIBRATION=1 回写 assets/scoring/scoring.json"]
    fn calibrate_five_imbalanced_c0_roles() {
        let catalog = Catalog::bundled().unwrap();
        let scoring = ScoringArchive::bundled(&catalog).unwrap();
        let damage = DamageArchive::from_catalog(&catalog).unwrap();

        let raw_tp: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../assets/panels/theoretical-source-w.json"
        ))
        .unwrap();
        let mut details: Vec<CharacterDetail> =
            serde_json::from_str(raw_tp["source_data"].as_str().unwrap()).unwrap();
        for d in &mut details {
            let summary = d.role.clone();
            d.normalize(&summary).unwrap();
        }

        // 将角色 4C / 3C 主词条替换为指定组合（仅用于寻找 0 链最优实战配装）
        let apply_echo_mains = |src: &CharacterDetail,
                                c4_choices: &[(&str, &str)],
                                c3_choices: &[(&str, &str)]|
         -> CharacterDetail {
            let mut d = src.clone();
            if let Some(pd) = &mut d.phantom_data
                && let Some(slots) = &mut pd.equip_phantom_list
            {
                let mut i4 = 0usize;
                let mut i3 = 0usize;
                for echo in slots.iter_mut().flatten() {
                    if echo.cost == 4
                        && i4 < c4_choices.len()
                        && let Some(mains) = &mut echo.main_props
                        && let Some(first) = mains.first_mut()
                    {
                        first.attribute_name = c4_choices[i4].0.to_owned();
                        first.attribute_value = c4_choices[i4].1.to_owned();
                        i4 += 1;
                    } else if echo.cost == 3
                        && i3 < c3_choices.len()
                        && let Some(mains) = &mut echo.main_props
                        && let Some(first) = mains.first_mut()
                    {
                        first.attribute_name = c3_choices[i3].0.to_owned();
                        first.attribute_value = c3_choices[i3].1.to_owned();
                        i3 += 1;
                    }
                }
            }
            d
        };

        let target_ids = [1610_u32, 1312, 1212, 1303, 1310];
        let mut raw_pack: serde_json::Value =
            serde_json::from_slice(include_bytes!("../../assets/scoring/scoring.json")).unwrap();

        for rid in target_ids {
            let detail = details
                .iter()
                .find(|d| d.role.role_id == rid)
                .unwrap_or_else(|| panic!("缺少角色 {rid}"));
            let rname = &detail.role.role_name;
            let base_tpl = base_template_for_role(&scoring, rname).unwrap();
            let rank_num = damage.source_ranking_entry(rid).unwrap();
            let base0 = with_chain(&build_calibration_baseline(detail), 0);
            let entries = collect_calibration_entries(&damage, &base0, rid, rank_num).unwrap();

            // 统计 4C / 3C 数量以及角色对应的属性伤/主属性名
            let (c4_count, c3_count) = base0
                .phantom_data
                .as_ref()
                .and_then(|p| p.equip_phantom_list.as_ref())
                .map(|slots| {
                    let c4 = slots.iter().flatten().filter(|e| e.cost == 4).count();
                    let c3 = slots.iter().flatten().filter(|e| e.cost == 3).count();
                    (c4, c3)
                })
                .unwrap_or((1, 2));
            let elem_prop = match detail.role.attribute_id {
                1 => "冷凝伤害加成",
                2 => "热熔伤害加成",
                3 => "导电伤害加成",
                4 => "气动伤害加成",
                5 => "衍射伤害加成",
                6 => "湮灭伤害加成",
                _ => "导电伤害加成",
            };
            let main_stat_c3: (&str, &str) =
                if base_tpl.sub_props.get("防御%").copied().unwrap_or(0.0) > 0.0 {
                    ("防御", "38%")
                } else if base_tpl.sub_props.get("生命%").copied().unwrap_or(0.0) > 0.0
                    && base_tpl.sub_props.get("攻击%").copied().unwrap_or(0.0) == 0.0
                {
                    ("生命", "30%")
                } else {
                    ("攻击", "30%")
                };

            let c4_opts: Vec<Vec<(&str, &str)>> = if c4_count == 2 {
                vec![
                    vec![("暴击", "22%"), ("暴击", "22%")],
                    vec![("暴击", "22%"), ("暴击伤害", "44%")],
                    vec![("暴击伤害", "44%"), ("暴击伤害", "44%")],
                ]
            } else {
                vec![vec![("暴击", "22%")], vec![("暴击伤害", "44%")]]
            };
            let c3_opts: Vec<Vec<(&str, &str)>> = if c3_count == 2 {
                vec![
                    vec![(elem_prop, "30%"), (elem_prop, "30%")],
                    vec![(elem_prop, "30%"), main_stat_c3],
                    vec![main_stat_c3, main_stat_c3],
                ]
            } else {
                vec![vec![]]
            };

            println!("\n==================== {rid} {rname} ====================");
            let mut best_cand = base0.clone();
            let mut best_label = String::new();
            let mut best_dmg = -1.0_f64;
            for c4 in &c4_opts {
                for c3 in &c3_opts {
                    let cand = apply_echo_mains(&base0, c4, c3);
                    let (tot, cr) = eval_entries_metric(&damage, &cand, &entries).unwrap();
                    let lbl = format!(
                        "4C={:?} 3C={:?}",
                        c4.iter().map(|x| x.0).collect::<Vec<_>>(),
                        c3.iter().map(|x| x.0).collect::<Vec<_>>()
                    );
                    println!(
                        "  配装候选 {lbl:<42} -> total={tot:>9.0}, max_cr={:.3}",
                        cr.unwrap_or(0.0)
                    );
                    if tot > best_dmg {
                        best_dmg = tot;
                        best_cand = cand;
                        best_label = lbl;
                    }
                }
            }
            println!("  >>> 选用 0 链最优配装: {best_label}");

            // 若 0 链在最优配装下仍触发暴击溢出（>96%），按与分链标定完全一致的规则剥离溢出暴击副词条
            let orig_cr_rolls = count_cr_sub_rolls(&best_cand);
            let mut base_vals = eval_entry_values(&damage, &best_cand, &entries).unwrap();
            let mut crit_rate = max_entry_crit_rate(&base_vals);
            let mut kept_cr_rolls = orig_cr_rolls;
            let has_overflow_conv = crit_rate.is_some_and(|cr| cr > 0.96)
                && has_crit_overflow_conversion(&damage, &best_cand, &entries, &base_vals);
            if !has_overflow_conv {
                while crit_rate.is_some_and(|cr| cr > 0.96) && kept_cr_rolls > 0 {
                    if !strip_one_cr_sub(&mut best_cand) {
                        break;
                    }
                    kept_cr_rolls -= 1;
                    base_vals = eval_entry_values(&damage, &best_cand, &entries).unwrap();
                    crit_rate = max_entry_crit_rate(&base_vals);
                }
            }
            let cr_budget_factor =
                if !has_overflow_conv && orig_cr_rolls > 0 && kept_cr_rolls < orig_cr_rolls {
                    ((kept_cr_rolls as f64 + 1.0) / (orig_cr_rolls as f64 + 1.0)).clamp(0.45, 1.0)
                } else {
                    1.0
                };

            let total: f64 = base_vals.iter().map(|(v, _)| *v).sum();
            let weights: Vec<f64> = base_vals.iter().map(|(v, _)| *v / total).collect();
            for (&enum_id, (&(val, _), &w)) in entries.iter().zip(base_vals.iter().zip(&weights)) {
                let proj = damage
                    .calculate_outcome(
                        &best_cand,
                        &BattleScenario {
                            entry_number: enum_id,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                if let BattleOutcome::Damage(p) = proj.outcome {
                    println!(
                        "    条目 #{enum_id:2} ({:<22}) w={:5.1}% exp={:>9.0} cr={:.2} cd={:.2} bonus={:.2} eff_basis={:.0}",
                        p.title,
                        w * 100.0,
                        val,
                        p.crit_rate,
                        p.crit_damage_multiplier,
                        p.damage_bonus,
                        p.effective_basis
                    );
                }
            }

            // 测算全部有效战斗副词条的纯数学边际收益率
            let mut margins = BTreeMap::new();
            for (tpl_key, prop_name, is_pct, step, _) in COMBAT_SUBSTATS {
                if base_tpl.sub_props.get(tpl_key).copied().unwrap_or(0.0) <= 0.0 {
                    continue;
                }
                let p = add_sub_perturbation(&best_cand, prop_name, is_pct, step);
                let nv = eval_entry_values(&damage, &p, &entries).unwrap();
                let mut m = weighted_relative_marginal(&base_vals, &nv, &weights, step);
                if tpl_key == "暴击" {
                    m *= cr_budget_factor;
                }
                if m > 1e-9 {
                    margins.insert(tpl_key.to_owned(), m);
                }
            }

            // 通用「技能伤害加成」边际收益：同时给四类技能加 1%，仅在受四类技能影响的条目上按占比归一化
            // （避免 1312 锁暝的变奏条目因不受四类技能词条影响而人为压低通用增伤权重）
            if base_tpl
                .sub_props
                .get("技能伤害加成")
                .copied()
                .unwrap_or(0.0)
                > 0.0
            {
                let mut p = best_cand.clone();
                for &sp in &SKILL_PROP_NAMES {
                    p = add_sub_perturbation(&p, sp, true, 1.0);
                }
                let nv = eval_entry_values(&damage, &p, &entries).unwrap();
                let mut active_w = 0.0;
                let mut active_m = 0.0;
                for (((v0, _), (v1, _)), &w) in base_vals.iter().zip(&nv).zip(&weights) {
                    if *v0 > 0.0 && (*v1 - *v0) > 1e-6 {
                        active_w += w;
                        active_m += w * ((*v1 - *v0) / *v0);
                    }
                }
                if active_w > 1e-6 {
                    margins.insert("技能伤害加成".to_owned(), active_m / active_w);
                }
            }

            // 按纯数学边际收益直接重算，并严格锚定回原模板的战斗副词条分值预算（保持 score_max 不漂移）
            let sensitive_keys: BTreeSet<String> = margins.keys().cloned().collect();
            let target_budget = selected_sub_sum(&base_tpl, &sensitive_keys);

            let mut new_tpl = base_tpl.clone();
            for (k, &m) in &margins {
                new_tpl.sub_props.insert(k.clone(), m);
            }
            // 检查单条最高分前 5 副词条（确保 max_sub_props 不会遗漏更高分属性导致单件超 50 分）
            let max_sw = new_tpl.skill_weight.iter().copied().fold(0.0_f64, f64::max);
            let mut ranked_subs: Vec<(String, f64)> = new_tpl
                .sub_props
                .iter()
                .filter(|(k, v)| k.as_str() != "共鸣效率" && **v > 0.0)
                .map(|(k, v)| {
                    let factor = if k == "技能伤害加成" {
                        max_sw
                    } else {
                        1.0
                    };
                    let roll = sub_max_roll(k).unwrap_or(0.0);
                    (k.clone(), *v * factor * roll)
                })
                .collect();
            ranked_subs.sort_by(|a, b| b.1.total_cmp(&a.1));
            let top5: Vec<String> = ranked_subs.iter().take(5).map(|(k, _)| k.clone()).collect();
            new_tpl.max_sub_props = top5.clone();

            let raw_budget = selected_sub_sum(&new_tpl, &sensitive_keys);
            let factor = target_budget / raw_budget;
            for k in &sensitive_keys {
                if let Some(w) = new_tpl.sub_props.get_mut(k) {
                    *w = round5(*w * factor);
                }
            }
            recompute_score_max(&mut new_tpl).unwrap();

            println!("  旧 sub_props: {:?}", base_tpl.sub_props);
            println!("  新 sub_props: {:?}", new_tpl.sub_props);
            println!(
                "  max_sub_props: {:?} -> {:?} | score_max: {:?} -> {:?}",
                base_tpl.max_sub_props,
                new_tpl.max_sub_props,
                base_tpl.score_max,
                new_tpl.score_max
            );

            if std::env::var("WUWANN_APPLY_C0_CALIBRATION").as_deref() == Ok("1") {
                let tpl_key = format!("{rname}/calc.json");
                raw_pack["templates"][&tpl_key] = serde_json::to_value(&new_tpl).unwrap();
            }
        }

        if std::env::var("WUWANN_APPLY_C0_CALIBRATION").as_deref() == Ok("1") {
            let out_path = std::path::Path::new("assets/scoring/scoring.json");
            let bytes = serde_json::to_vec_pretty(&raw_pack).unwrap();
            std::fs::write(out_path, bytes).unwrap();
            println!("\nWrote calibrated C0 templates to {}", out_path.display());
        }
    }
}
