//! 角色面板数据投影：将角色快照、战斗属性、声骸评分、伤害结果与图标映射组装为渲染数据模型。

use std::collections::BTreeMap;
use std::sync::OnceLock;

use crate::{
    catalog::Catalog,
    charinfo::{
        card::{CombatView, ScoreView},
        combat::{CombatStat, ContributionSource, ContributionUnit},
        damage::PanelDamageKind,
        scoring::{PropertyGrade, PropertySource, ScoringTemplate},
    },
    render::{
        card_primitives::{SubstatTier, format_thousands, rgba_to_canvas_image, short_stat_label},
        theme::{ElementPalette, PlayerCapsuleInfo, StatGlyph},
    },
};

use super::{
    ChainNodeData, CharacterPanelData, DamageRowData, EchoCardData, EchoSetBadge, EchoStatItem,
    EchoSummaryStat, LivePanelInput, PanelFreshnessBadge, RankingStripData, SkillNodeData, StatRow,
    WeaponPanelInfo,
};

fn canonical_grade_key(name: &str) -> String {
    let stripped = name.replace("百分比", "");
    match stripped.as_str() {
        "暴击率" => "暴击".to_owned(),
        "普攻加成" => "普攻伤害加成".to_owned(),
        "重击加成" => "重击伤害加成".to_owned(),
        "技能伤害" => "共鸣技能伤害加成".to_owned(),
        "解放伤害" => "共鸣解放伤害加成".to_owned(),
        "治疗加成" => "治疗效果加成".to_owned(),
        other => other.to_owned(),
    }
}

fn tier_for_stat(template: Option<&ScoringTemplate>, stat_name: &str) -> SubstatTier {
    let Some(tpl) = template else {
        return SubstatTier::Muted;
    };
    let key = canonical_grade_key(stat_name);
    if tpl.grade.valid_s.iter().any(|k| k == &key) {
        SubstatTier::GradeS
    } else if tpl.grade.valid_a.iter().any(|k| k == &key) {
        SubstatTier::GradeA
    } else if tpl.grade.valid_b.iter().any(|k| k == &key) {
        SubstatTier::GradeB
    } else {
        SubstatTier::Muted
    }
}

fn weapon_type_label(detail: &crate::charinfo::model::CharacterDetail) -> String {
    if let Some(name) = detail
        .role
        .weapon_type_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        return name.to_owned();
    }
    match detail.role.weapon_type_id {
        1 => "长刃",
        2 => "迅刀",
        3 => "佩枪",
        4 => "臂铠",
        5 => "音感仪",
        _ => "武器",
    }
    .to_owned()
}

fn weapon_max_level(level: u32, breach: Option<u32>) -> u32 {
    let cap = match breach {
        Some(0) => 20,
        Some(1) => 40,
        Some(2) => 50,
        Some(3) => 60,
        Some(4) => 70,
        Some(5) => 80,
        _ => 90,
    };
    cap.max(level)
}

fn bundled_character_english_names() -> &'static BTreeMap<u32, String> {
    static EN_NAMES: OnceLock<BTreeMap<u32, String>> = OnceLock::new();
    EN_NAMES.get_or_init(|| {
        #[derive(serde::Deserialize)]
        struct NamePack {
            entries: BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>>,
        }
        let Ok(pack) = serde_json::from_slice::<NamePack>(include_bytes!(
            "../../../assets/card_import/names.json"
        )) else {
            return BTreeMap::new();
        };
        pack.entries
            .get("characters")
            .into_iter()
            .flat_map(|chars| chars.iter())
            .filter_map(|(id, langs)| {
                let role_id = id.parse::<u32>().ok()?;
                let en = langs.get("en")?.trim();
                (!en.is_empty() && en.is_ascii()).then(|| (role_id, en.to_owned()))
            })
            .collect()
    })
}

fn format_subtitle_text(raw: &str) -> String {
    let cleaned = raw.trim().replace(": ", " · ");
    let upper = cleaned.to_ascii_uppercase();
    // 较短英文名加字距呈现高定杂志感；超过 12 字符（如双词名/漂泊者形态）保持紧凑大写避免超出立绘宽。
    if upper.chars().count() <= 12 {
        upper
            .chars()
            .map(|c| c.to_string())
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        upper
    }
}

fn character_subtitle_from_catalog(catalog: &Catalog, role_id: u32) -> String {
    if let Some(entry) = catalog.entry("characters", &role_id.to_string()) {
        for key in ["enName", "englishName", "nickName", "codeName"] {
            if let Some(text) = entry.data[key].as_str().map(str::trim)
                && !text.is_empty()
                && text.is_ascii()
            {
                return format_subtitle_text(text);
            }
        }
    }
    bundled_character_english_names()
        .get(&role_id)
        .map(|en| format_subtitle_text(en))
        .unwrap_or_default()
}

impl CharacterPanelData {
    /// 从真实角色快照、战斗面板、声骸评分、伤害结果与官方图标组装新版 `panel_v2` 数据。
    pub(crate) fn from_live(input: &LivePanelInput<'_>) -> Self {
        let detail = &input.snapshot.detail;
        let role_id = detail.role.role_id;
        let attr_id = detail.role.attribute_id;
        let palette = ElementPalette::for_attribute(attr_id);
        let attr_name = detail
            .role
            .attribute_name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(palette.name);

        let combat = match &input.projection.combat {
            CombatView::Available(c) => Some(c.as_ref()),
            CombatView::Unavailable(reason) => {
                tracing::debug!(role_id, %reason, "角色常态属性投影不可用，面板回退占位展示");
                None
            }
        };
        let score = match &input.projection.score {
            ScoreView::Available(s) => Some(s.as_ref()),
            ScoreView::Unavailable(reason) => {
                tracing::debug!(role_id, %reason, "角色声骸评分不可用，面板回退默认评级");
                None
            }
        };
        let template = score.map(|s| &s.template);

        let element_dmg_full = format!("{attr_name}伤害加成");
        let stats = if let Some(c) = combat {
            let t = &c.totals;
            let elem_val = t.element_bonuses.get(&c.attribute).copied().unwrap_or(0.0);
            vec![
                StatRow {
                    label: "生命".to_owned(),
                    value: format_thousands(t.life.max(0.0).round() as u64),
                    glyph: StatGlyph::Hp,
                    tier: tier_for_stat(template, "生命"),
                },
                StatRow {
                    label: "攻击".to_owned(),
                    value: format_thousands(t.attack.max(0.0).round() as u64),
                    glyph: StatGlyph::Atk,
                    tier: tier_for_stat(template, "攻击"),
                },
                StatRow {
                    label: "防御".to_owned(),
                    value: format_thousands(t.defense.max(0.0).round() as u64),
                    glyph: StatGlyph::Def,
                    tier: tier_for_stat(template, "防御"),
                },
                StatRow {
                    label: "共鸣效率".to_owned(),
                    value: format!("{:.1}%", t.energy_regen * 100.0),
                    glyph: StatGlyph::EnergyRegen,
                    tier: tier_for_stat(template, "共鸣效率"),
                },
                StatRow {
                    label: "偏谐值累积效率".to_owned(),
                    value: format!("{:.1}%", t.off_tune_buildup_rate * 100.0),
                    glyph: StatGlyph::TuneEfficiency,
                    tier: SubstatTier::Muted,
                },
                StatRow {
                    label: "暴击率".to_owned(),
                    value: format!("{:.1}%", t.crit_rate * 100.0),
                    glyph: StatGlyph::CritRate,
                    tier: tier_for_stat(template, "暴击"),
                },
                StatRow {
                    label: "暴击伤害".to_owned(),
                    value: format!("{:.1}%", t.crit_damage * 100.0),
                    glyph: StatGlyph::CritDmg,
                    tier: tier_for_stat(template, "暴击伤害"),
                },
                StatRow {
                    label: element_dmg_full.clone(),
                    value: format!("{:.1}%", elem_val * 100.0),
                    glyph: crate::render::theme::glyph_for_stat_name(&element_dmg_full),
                    tier: tier_for_stat(template, &element_dmg_full),
                },
                StatRow {
                    label: "治疗效果加成".to_owned(),
                    value: format!("{:.1}%", t.healing_bonus * 100.0),
                    glyph: StatGlyph::Healing,
                    tier: tier_for_stat(template, "治疗效果加成"),
                },
            ]
        } else {
            vec![
                StatRow {
                    label: "生命".to_owned(),
                    value: "--".to_owned(),
                    glyph: StatGlyph::Hp,
                    tier: SubstatTier::Muted,
                },
                StatRow {
                    label: "攻击".to_owned(),
                    value: "--".to_owned(),
                    glyph: StatGlyph::Atk,
                    tier: SubstatTier::Muted,
                },
                StatRow {
                    label: "防御".to_owned(),
                    value: "--".to_owned(),
                    glyph: StatGlyph::Def,
                    tier: SubstatTier::Muted,
                },
                StatRow {
                    label: "共鸣效率".to_owned(),
                    value: "--".to_owned(),
                    glyph: StatGlyph::EnergyRegen,
                    tier: SubstatTier::Muted,
                },
                StatRow {
                    label: "偏谐值累积效率".to_owned(),
                    value: "--".to_owned(),
                    glyph: StatGlyph::TuneEfficiency,
                    tier: SubstatTier::Muted,
                },
                StatRow {
                    label: "暴击率".to_owned(),
                    value: "--".to_owned(),
                    glyph: StatGlyph::CritRate,
                    tier: SubstatTier::Muted,
                },
                StatRow {
                    label: "暴击伤害".to_owned(),
                    value: "--".to_owned(),
                    glyph: StatGlyph::CritDmg,
                    tier: SubstatTier::Muted,
                },
                StatRow {
                    label: element_dmg_full.clone(),
                    value: "--".to_owned(),
                    glyph: crate::render::theme::glyph_for_stat_name(&element_dmg_full),
                    tier: SubstatTier::Muted,
                },
                StatRow {
                    label: "治疗效果加成".to_owned(),
                    value: "--".to_owned(),
                    glyph: StatGlyph::Healing,
                    tier: SubstatTier::Muted,
                },
            ]
        };

        // 武器信息与副词条
        let wd = &detail.weapon_data;
        let (weapon_main_val, weapon_sub_label, weapon_sub_val) = if let Some(c) = combat {
            let main_atk = format_thousands(c.base_stats.weapon_attack.max(0.0).round() as u64);
            let secondary = c
                .contributions
                .iter()
                .find(|entry| matches!(entry.source, ContributionSource::WeaponSecondary { .. }));
            let (sl, sv) = match secondary {
                Some(entry) => {
                    let label = short_stat_label(&entry.stat.name());
                    let val = match entry.unit {
                        ContributionUnit::Ratio => format!("{:.1}%", entry.value * 100.0),
                        ContributionUnit::Flat => format!("{:.0}", entry.value),
                    };
                    (label, val)
                }
                None => ("副词条".to_owned(), "--".to_owned()),
            };
            (main_atk, sl, sv)
        } else {
            ("--".to_owned(), "副词条".to_owned(), "--".to_owned())
        };
        let weapon = WeaponPanelInfo {
            name: wd.weapon.weapon_name.clone(),
            level: wd.level,
            max_level: weapon_max_level(wd.level, wd.breach),
            stars: wd.weapon.weapon_star_level,
            refinement: wd.reson_level.unwrap_or(1),
            main_stat_label: "攻击".to_owned(),
            main_stat_value: weapon_main_val,
            sub_stat_label: weapon_sub_label,
            sub_stat_value: weapon_sub_val,
            icon: input
                .icons
                .weapon(wd.weapon.weapon_id)
                .as_deref()
                .and_then(rgba_to_canvas_image),
        };

        // 声骸合鸣汇总与声骸属性加成
        let equipped_slots: Vec<(usize, &crate::charinfo::model::EquippedEcho)> = detail
            .phantom_data
            .as_ref()
            .and_then(|p| p.equip_phantom_list.as_ref())
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(slot, maybe)| maybe.as_ref().map(|e| (slot, e)))
            .collect();

        let mut sonata_counts: BTreeMap<String, usize> = BTreeMap::new();
        for (_, echo) in &equipped_slots {
            let name = echo.fetter_detail.name.trim();
            if !name.is_empty() {
                *sonata_counts.entry(name.to_owned()).or_default() += 1;
            }
        }
        let mut sonata_sorted: Vec<(String, usize)> = sonata_counts.into_iter().collect();
        sonata_sorted.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let echo_sets: Vec<EchoSetBadge> = sonata_sorted
            .iter()
            .take(2)
            .map(|(name, count)| EchoSetBadge {
                label: format!("{name} ×{count}"),
                icon: input
                    .icons
                    .sonata(name)
                    .as_deref()
                    .and_then(rgba_to_canvas_image),
            })
            .collect();

        let echo_summary_stats =
            build_echo_summary_stats(combat, template, attr_name, &element_dmg_full);

        // 1 + 4 声骸卡片列表
        let mut echoes = Vec::with_capacity(equipped_slots.len().min(5));
        for (slot, echo) in equipped_slots.into_iter().take(5) {
            let echo_score = score.and_then(|s| s.echoes.iter().find(|e| e.slot == slot));
            let (score_val, grade_label) = match echo_score {
                Some(es) => (es.normalized_score, es.grade.label().to_owned()),
                None => (0.0, "C".to_owned()),
            };
            let main_stats = echo
                .main_props
                .as_deref()
                .unwrap_or_default()
                .iter()
                .take(2)
                .map(|prop| EchoStatItem {
                    label: short_stat_label(&prop.attribute_name),
                    value: prop.attribute_value.clone(),
                    tier: tier_for_stat(template, &prop.attribute_name),
                    max_roll: false,
                })
                .collect();
            let sub_stats = echo
                .sub_props
                .as_deref()
                .unwrap_or_default()
                .iter()
                .take(5)
                .enumerate()
                .map(|(sub_idx, prop)| {
                    let hint = echo_score
                        .and_then(|es| {
                            es.entries
                                .iter()
                                .find(|e| e.source == PropertySource::Sub && e.index == sub_idx)
                        })
                        .map(|e| e.grade_hint);
                    let tier = match hint.and_then(|h| h.grade) {
                        Some(PropertyGrade::S) => SubstatTier::GradeS,
                        Some(PropertyGrade::A) => SubstatTier::GradeA,
                        Some(PropertyGrade::B) => SubstatTier::GradeB,
                        None => SubstatTier::Muted,
                    };
                    let max_roll = hint.is_some_and(|h| h.maximum_roll);
                    EchoStatItem {
                        label: short_stat_label(&prop.attribute_name),
                        value: prop.attribute_value.clone(),
                        tier,
                        max_roll,
                    }
                })
                .collect();

            echoes.push(EchoCardData {
                name: echo.phantom_prop.name.clone(),
                cost: echo.cost,
                level: echo.level,
                stars: echo.quality.clamp(1, 5),
                score: score_val,
                grade: grade_label,
                main_stats,
                sub_stats,
                icon: input
                    .icons
                    .echo(echo.phantom_prop.phantom_id)
                    .as_deref()
                    .and_then(rgba_to_canvas_image),
                sonata_icon: input
                    .icons
                    .sonata(&echo.fetter_detail.name)
                    .as_deref()
                    .and_then(rgba_to_canvas_image),
            });
        }

        // 共鸣链 1..=6
        let mut chains = Vec::with_capacity(6);
        for order in 1..=6u32 {
            let found = detail.chain_list.iter().find(|c| c.order == order);
            let unlocked = found.map_or_else(
                || detail.role.chain_unlock_num.is_some_and(|n| order <= n),
                |c| c.unlocked,
            );
            let name = found
                .and_then(|c| c.name.as_deref())
                .filter(|s| !s.trim().is_empty())
                .or_else(|| input.icons.chain_name(order))
                .unwrap_or("未解锁")
                .to_owned();
            chains.push(ChainNodeData {
                order,
                name,
                unlocked,
                icon: input
                    .icons
                    .chain(role_id, order)
                    .as_deref()
                    .and_then(rgba_to_canvas_image),
            });
        }

        // 五项核心技能 + 两项固有技能
        const CORE_CATEGORIES: [&str; 5] =
            ["常态攻击", "共鸣技能", "共鸣回路", "共鸣解放", "变奏技能"];
        let core_skills = CORE_CATEGORIES
            .iter()
            .map(|&cat| {
                let found = detail.skill_list.iter().find(|s| s.skill.kind == cat);
                SkillNodeData {
                    category: cat.to_owned(),
                    level: found.map(|s| s.level),
                    unlocked: found.is_some(),
                    icon: found
                        .and_then(|s| input.icons.skill(role_id, &s.skill))
                        .as_deref()
                        .and_then(rgba_to_canvas_image),
                }
            })
            .collect();

        let mut inherent_skills: Vec<SkillNodeData> = detail
            .skill_list
            .iter()
            .filter(|s| s.skill.kind == "固有技能")
            .take(2)
            .map(|s| {
                let label = if !s.skill.name.trim().is_empty() {
                    s.skill.name.clone()
                } else {
                    "固有技能".to_owned()
                };
                SkillNodeData {
                    category: label,
                    level: None,
                    unlocked: s.level > 0,
                    icon: input
                        .icons
                        .skill(role_id, &s.skill)
                        .as_deref()
                        .and_then(rgba_to_canvas_image),
                }
            })
            .collect();
        // 关系库仅保存 5 项核心技能等级，固有技能在入库重建时不会出现在 skill_list；
        // 从静态图鉴 skillTree 补全双固有技能名称与本地图标，并按突破阶段（2 破 / 4 破）推算解锁状态。
        if inherent_skills.is_empty() {
            let breach = detail.role.breach.unwrap_or(0);
            inherent_skills = input
                .icons
                .inherent_skill_entries()
                .iter()
                .take(2)
                .enumerate()
                .map(|(idx, (tree_id, name))| {
                    let unlocked = match idx {
                        0 => breach >= 2 || detail.level > 40,
                        _ => breach >= 4 || detail.level > 60,
                    };
                    SkillNodeData {
                        category: name.clone(),
                        level: None,
                        unlocked,
                        icon: input
                            .icons
                            .inherent_skill(role_id, *tree_id)
                            .as_deref()
                            .and_then(rgba_to_canvas_image),
                    }
                })
                .collect();
        }

        // 伤害参考表
        let damage_rows = input
            .damage_items
            .iter()
            .map(|item| match item.kind {
                PanelDamageKind::Damage { crit, expected } => DamageRowData {
                    label: item.title.clone(),
                    crit_value: crit,
                    expected_value: expected,
                    highlight: item.highlight || item.is_rank_entry,
                },
                PanelDamageKind::Healing { value } => DamageRowData {
                    label: if item.title.contains("治疗") {
                        item.title.clone()
                    } else {
                        format!("{}（治疗）", item.title)
                    },
                    crit_value: value,
                    expected_value: value,
                    highlight: item.highlight || item.is_rank_entry,
                },
                PanelDamageKind::Shield { value } => DamageRowData {
                    label: if item.title.contains("护盾") {
                        item.title.clone()
                    } else {
                        format!("{}（护盾）", item.title)
                    },
                    crit_value: value,
                    expected_value: value,
                    highlight: item.highlight || item.is_rank_entry,
                },
            })
            .collect();

        let ranking = input
            .personal_rank
            .filter(|r| !r.is_empty())
            .map(|r| RankingStripData {
                score_rank: r.score.map_or_else(|| "--".to_owned(), format_thousands),
                damage_rank: r.damage.map_or_else(|| "--".to_owned(), format_thousands),
            });

        let (echo_total_score, echo_total_grade) = match score {
            Some(s) => (s.total_score, s.total_grade.label().to_owned()),
            None => (0.0, "C".to_owned()),
        };

        let nickname = input
            .player_nickname
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or("漂泊者")
            .to_owned();
        let avatar = input
            .player_avatar
            .and_then(|frame| frame.real_image())
            .and_then(rgba_to_canvas_image);

        let checked_cst = input.snapshot.checked_at + chrono::Duration::hours(8);
        let freshness_badge = Some(if input.freshly_refreshed {
            PanelFreshnessBadge {
                freshly_refreshed: true,
                label: format!("实时刷新 · {}", checked_cst.format("%H:%M")),
            }
        } else {
            PanelFreshnessBadge {
                freshly_refreshed: false,
                label: format!("缓存 · {}", checked_cst.format("%m-%d %H:%M")),
            }
        });

        Self {
            player: PlayerCapsuleInfo {
                nickname,
                uid: input.uid.to_owned(),
                region_badge: None,
                union_level: input.player_union_level,
                world_level: input.player_world_level,
                avatar,
            },
            freshness_badge,
            character_name: detail.role.role_name.clone(),
            character_subtitle: character_subtitle_from_catalog(input.catalog, role_id),
            level: detail.level,
            stars: detail.role.star_level.clamp(1, 5),
            attribute_id: attr_id,
            weapon_type_name: weapon_type_label(detail),
            portrait: input.portrait.and_then(rgba_to_canvas_image),
            portrait_is_full_bleed: input.portrait_is_full_bleed,
            element_icon: crate::render::theme::element_badge_image(attr_id),
            stats,
            weapon,
            echo_total_score,
            echo_total_grade,
            echo_sets,
            echo_summary_stats,
            echoes,
            chains,
            core_skills,
            inherent_skills,
            damage_rows,
            damage_note: "当前按默认配队与常规手法估算，实际伤害受配队、手法及敌人抗性影响。"
                .to_owned(),
            ranking,
        }
    }
}

/// 汇总声骸（主副词条 + 首位声骸 + 合鸣套装）提供的 12 项核心属性加成。
fn build_echo_summary_stats(
    combat: Option<&crate::charinfo::combat::CombatProjection>,
    template: Option<&ScoringTemplate>,
    attr_name: &str,
    element_dmg_full: &str,
) -> Vec<EchoSummaryStat> {
    let mut life = 0.0f64;
    let mut atk = 0.0f64;
    let mut def = 0.0f64;
    let mut er = 0.0f64;
    let mut cr = 0.0f64;
    let mut cd = 0.0f64;
    let mut elem = 0.0f64;
    let mut heal = 0.0f64;
    let mut normal = 0.0f64;
    let mut heavy = 0.0f64;
    let mut skill = 0.0f64;
    let mut lib = 0.0f64;

    if let Some(c) = combat {
        let base_life = c.base_stats.character_life;
        let base_atk = c.base_stats.character_attack + c.base_stats.weapon_attack;
        let base_def = c.base_stats.character_defense;
        for entry in &c.contributions {
            if !matches!(
                entry.source,
                ContributionSource::EchoProperty { .. }
                    | ContributionSource::FirstEcho { .. }
                    | ContributionSource::Sonata { .. }
            ) {
                continue;
            }
            match entry.stat {
                CombatStat::Life => match entry.unit {
                    ContributionUnit::Flat => life += entry.value,
                    ContributionUnit::Ratio => life += entry.value * base_life,
                },
                CombatStat::Attack => match entry.unit {
                    ContributionUnit::Flat => atk += entry.value,
                    ContributionUnit::Ratio => atk += entry.value * base_atk,
                },
                CombatStat::Defense => match entry.unit {
                    ContributionUnit::Flat => def += entry.value,
                    ContributionUnit::Ratio => def += entry.value * base_def,
                },
                CombatStat::EnergyRegen => er += entry.value * 100.0,
                CombatStat::CritRate => cr += entry.value * 100.0,
                CombatStat::CritDamage => cd += entry.value * 100.0,
                CombatStat::Element(a) if a == c.attribute => elem += entry.value * 100.0,
                CombatStat::Healing => heal += entry.value * 100.0,
                CombatStat::NormalAttack => normal += entry.value * 100.0,
                CombatStat::HeavyAttack => heavy += entry.value * 100.0,
                CombatStat::Skill => skill += entry.value * 100.0,
                CombatStat::Liberation => lib += entry.value * 100.0,
                _ => {}
            }
        }
    }

    let pct = |label: &str, key: &str, v: f64| EchoSummaryStat {
        label: label.to_owned(),
        value: format!("{v:.1}%"),
        tier: if v.abs() > 0.05 {
            tier_for_stat(template, key)
        } else {
            SubstatTier::Muted
        },
    };
    let flat = |label: &str, v: f64| EchoSummaryStat {
        label: label.to_owned(),
        value: format_thousands(v.max(0.0).round() as u64),
        tier: if v >= 0.5 {
            tier_for_stat(template, label)
        } else {
            SubstatTier::Muted
        },
    };

    vec![
        flat("生命", life),
        flat("攻击", atk),
        flat("防御", def),
        pct("共鸣效率", "共鸣效率", er),
        pct("暴击率", "暴击", cr),
        pct("暴击伤害", "暴击伤害", cd),
        pct(&format!("{attr_name}加成"), element_dmg_full, elem),
        pct("治疗加成", "治疗效果加成", heal),
        pct("普攻加成", "普攻伤害加成", normal),
        pct("重击加成", "重击伤害加成", heavy),
        pct("技能伤害", "共鸣技能伤害加成", skill),
        pct("解放伤害", "共鸣解放伤害加成", lib),
    ]
}
