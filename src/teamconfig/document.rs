//! Public, complete descriptions; never executes or promises a battle rule.
use super::{
    TeamCalculationSupport,
    model::{
        EquipmentKind, SourceCharacter, SourceEffect, SourceEquipment, SourceEquipmentCase,
        TeamConfigArchive,
    },
};
use crate::{
    catalog::{Catalog, CatalogKind},
    render::document::{ReportBlock, ReportDocument},
};
use anyhow::{Result, ensure};
use serde_json::Value;

fn base(
    archive: &TeamConfigArchive,
    support: &TeamCalculationSupport,
    key: String,
    title: &str,
) -> ReportDocument {
    // The current command declaration is the syntax authority. Creating these
    // declarations does not initialize a service or invoke a command handler.
    let damage_usage = crate::charinfo::command::commands(
        std::sync::Arc::new(std::sync::Mutex::new(None)),
        std::sync::Arc::new(std::sync::Mutex::new(None)),
        std::sync::Arc::new(std::sync::Mutex::new(None)),
    )
    .into_iter()
    .find(|command| command.name == "伤害")
    .map(|command| command.usage)
    .unwrap_or_else(|| "请查看鸣潮帮助中的伤害命令用法".into());
    ReportDocument {
        key,title:title.into(),subtitle:format!("原版公开资料 · 固定来源 {}",archive.source_revision),portrait_id:None,
        blocks:vec![
            ReportBlock::Text("本页完整收录原版注册声明及其增益条件，是配置资料，不表示 Nuono 已支持任意队友、状态或装备组合。数值和说明直接取自同一公开定义，不用于执行战斗计算。资料中的比例数值以1表示100%，固定数值及层数沿用原值。".into()),
            ReportBlock::Heading("当前计算支持范围".into()),ReportBlock::Text(support.summary.clone()),
            ReportBlock::Text(format!("当前命令：{damage_usage}\n默认与单人选择用于当前支持的条目，自定义队伍受具体主角色、条目和下方用途说明限制。已有散华示例：ww伤害 散华 6 队伍=守岸人(链=0,谐振=1,领域=开)+长离。成员参数可写角色增益=开/关、延奏=开/关；装备可写默认、无或明确ID（套装用名称）。此资料查询本身不保存队伍；原版换队友写法与队伍=共用同一声明解析，只影响本次模拟。")),
            ReportBlock::Text("原版参数说明：最多两名队友，角色增益开关关闭该成员全部来源；延奏、合鸣、声骸和武器可以分别关闭。默认装备先取角色声明，再按顺序采用第一套所有条件满足的条件装备，只覆盖该套写明的项目。角色和延奏先施加状态，随后解析条件装备；本页查询不会改变队伍或保存玩家设置。".into()),
        ],
    }
}

fn state_value(value: &Value) -> String {
    match value {
        Value::Bool(true) => "开".into(),
        Value::Bool(false) => "关".into(),
        Value::String(v) => v.clone(),
        Value::Null => "未提供".into(),
        other => other.to_string(),
    }
}
fn character_support(support: &TeamCalculationSupport, id: u32) -> String {
    support
        .characters
        .get(&id)
        .cloned()
        .unwrap_or_else(|| "仅收录原版资料，当前 Nuono 计算未开放此队友用途".into())
}
fn name(catalog: &Catalog, kind: CatalogKind, id: u32) -> String {
    catalog.entry_for(kind, id).map_or_else(
        || format!("未知名称（ID {id}）"),
        |e| format!("{}（ID {id}）", e.name),
    )
}
fn equipment_text(equip: &SourceEquipment, catalog: &Catalog) -> String {
    format!(
        "合鸣：{}\n声骸：{}\n武器：{}",
        equip.sonata.as_deref().unwrap_or("未声明"),
        equip.echo.as_deref().unwrap_or("未声明"),
        equip.weapon.as_ref().map_or_else(
            || "未声明（不能推断为专武）".into(),
            |v| name(catalog, CatalogKind::Weapon, v.id)
        )
    )
}
fn metadata(catalog: &Catalog, id: u32, key: &str) -> Option<u64> {
    catalog
        .entry_for(CatalogKind::Character, id)?
        .data
        .get(key)?
        .as_u64()
}
fn attribute(id: Option<u64>) -> String {
    match id {
        Some(1) => "冷凝".into(),
        Some(2) => "热熔".into(),
        Some(3) => "导电".into(),
        Some(4) => "气动".into(),
        Some(5) => "衍射".into(),
        Some(6) => "湮灭".into(),
        Some(v) => format!("未知属性 {v}"),
        None => "未提供".into(),
    }
}
fn weapon_type(id: Option<u64>) -> String {
    match id {
        Some(1) => "长刃".into(),
        Some(2) => "迅刀".into(),
        Some(3) => "佩枪".into(),
        Some(4) => "臂铠".into(),
        Some(5) => "音感仪".into(),
        Some(v) => format!("未知武器类型 {v}"),
        None => "未提供".into(),
    }
}

pub fn overview(
    archive: &TeamConfigArchive,
    catalog: &Catalog,
    support: &TeamCalculationSupport,
) -> ReportDocument {
    let mut doc = base(
        archive,
        support,
        "teamconfig:overview".into(),
        "队友配置 · 原版注册总览",
    );
    let mut entries = archive.characters.iter().collect::<Vec<_>>();
    entries.sort_by_key(|c| {
        (
            std::cmp::Reverse(c.star_level.unwrap_or_default()),
            metadata(catalog, c.id, "attributeId").unwrap_or(99),
            metadata(catalog, c.id, "weaponTypeId").unwrap_or(99),
            c.id,
        )
    });
    doc.blocks.push(ReportBlock::Text(format!("完整保留 {} 个原版注册角色ID；同名男女主角分别保留ID和声明，角色名查询会展示其全部候选资料。",entries.len())));
    doc.blocks.push(ReportBlock::Table {
        headers: vec![
            "角色 / ID / 类型".into(),
            "原版增益与缺省".into(),
            "当前 Nuono 用途".into(),
        ],
        rows: entries
            .into_iter()
            .map(|c| {
                let mut sources = Vec::new();
                if c.has_character_buff {
                    sources.push("角色");
                }
                if c.has_outro {
                    sources.push("延奏");
                }
                if c.has_weapon_buff {
                    sources.push("专武");
                }
                let states = c
                    .states
                    .iter()
                    .map(|v| format!("{}={}", v.key, state_value(&v.default)))
                    .collect::<Vec<_>>()
                    .join(" / ");
                vec![
                    format!(
                        "{} · ID {}\n{}星 · {} · {}",
                        c.name,
                        c.id,
                        c.star_level
                            .map_or_else(|| "未提供".into(), |v| v.to_string()),
                        attribute(metadata(catalog, c.id, "attributeId")),
                        weapon_type(metadata(catalog, c.id, "weaponTypeId"))
                    ),
                    format!(
                        "{}\n{}\n{}",
                        if c.source_supported {
                            sources.join(" / ")
                        } else {
                            "原版仅注册，未声明队友增益".into()
                        },
                        equipment_text(&c.default_equipment, catalog),
                        states
                    ),
                    character_support(support, c.id),
                ]
            })
            .collect(),
    });
    doc
}

fn effect_blocks(effects: &[SourceEffect]) -> Vec<ReportBlock> {
    if effects.is_empty() {
        return vec![ReportBlock::Text(
            "此部分没有直接增益分支声明；角色默认装备的队友效果请查看下方对应目录。".into(),
        )];
    }
    vec![ReportBlock::Table {
        headers: vec![
            "增益来源".into(),
            "原说明与数值关系".into(),
            "生效条件".into(),
        ],
        rows: effects
            .iter()
            .map(|e| {
                vec![
                    format!("{} · {}", e.stage, e.title),
                    format!("{}\n{}：{}", e.description, e.operation, e.value),
                    if e.conditions.is_empty() {
                        "该定义中未添加其他条件".into()
                    } else {
                        e.conditions.join("；且\n")
                    },
                ]
            })
            .collect(),
    }]
}
fn damage_label(value: &str) -> &str {
    match value {
        "attack_damage" => "普攻伤害",
        "hit_damage" => "重击伤害",
        "skill_damage" => "共鸣技能伤害",
        "liberation_damage" => "共鸣解放伤害",
        "phantom_damage" => "声骸技能伤害",
        "heal_bonus" => "治疗",
        "temp_atk" => "攻击",
        "temp_def" => "防御",
        "temp_life" => "生命",
        other => other,
    }
}
fn environment_label(value: &str) -> &str {
    match value {
        "env_spectro" => "光噪效应",
        "env_aero_erosion" => "风蚀效应",
        "env_glacio_chafe" => "霜渐效应",
        "env_electro_flare" => "电磁效应",
        "env_fusion_burst" => "聚爆效应",
        "env_havoc_bane" => "虚湮效应",
        "env_tune_strain" => "集谐偏移",
        "env_tune_rupture" => "震谐偏移",
        "env_hack" => "骇破状态",
        _ => "其他已声明环境",
    }
}
fn case_condition(case: &SourceEquipmentCase) -> String {
    let mut terms = Vec::new();
    if let Some(v) = &case.env {
        terms.push(format!("主角色处于{}", environment_label(v)));
    }
    if let Some(v) = &case.damage {
        terms.push(format!("本条目为{}", damage_label(v)));
    }
    if let Some(v) = &case.template {
        terms.push(format!("计算基础为{}", damage_label(v)));
    }
    if let Some(v) = case.chain {
        terms.push(format!("本队友至少{v}链"));
    }
    if terms.is_empty() {
        "无其他条件".into()
    } else {
        terms.join("；且 ")
    }
}
fn entry_id(catalog: &Catalog, kind: CatalogKind, id: Option<u32>, name: &str) -> Option<u32> {
    id.or_else(|| {
        catalog
            .search_entries(kind, name)
            .into_iter()
            .find(|id| catalog.entry_for(kind, *id).is_some_and(|e| e.name == name))
    })
}

fn equipment_blocks(
    archive: &TeamConfigArchive,
    catalog: &Catalog,
    support: &TeamCalculationSupport,
    filter: impl Fn(&super::model::SourceEquipmentEntry) -> bool,
) -> Vec<ReportBlock> {
    let mut blocks = Vec::new();
    for e in archive.equipment.iter().filter(|e| filter(e)) {
        blocks.push(ReportBlock::Heading(format!(
            "{} · {}",
            e.kind.title(),
            e.name
        )));
        let id = entry_id(catalog, e.kind.catalog_kind(), e.id, &e.name);
        let capability = match e.kind {
            EquipmentKind::Sonata => support.sonatas.get(&e.name),
            EquipmentKind::Echo => id.and_then(|id| support.echoes.get(&id)),
            EquipmentKind::Weapon => id.and_then(|id| support.weapons.get(&id)),
        };
        blocks.push(ReportBlock::Text(capability.cloned().unwrap_or_else(
            || "本装备来自原版队友目录；当前 Nuono 对其队友用途未开放，不能据此启用计算。".into(),
        )));
        blocks.extend(effect_blocks(&e.effects));
        let Some(data) = id
            .and_then(|id| catalog.entry_for(e.kind.catalog_kind(), id))
            .map(|e| &e.data)
        else {
            continue;
        };
        let mut rows = Vec::new();
        match e.kind {
            EquipmentKind::Weapon => {
                if let Some(v) = data.get("effect").and_then(Value::as_str) {
                    blocks.push(ReportBlock::Text(format!("装备原说明：{v}")));
                }
                if let Some(params) = data.get("param").and_then(Value::as_array) {
                    for (index, row) in params.iter().enumerate() {
                        rows.push(vec![
                            format!("谐振参数{}", index + 1),
                            row.as_array().map_or_else(
                                || "未提供".into(),
                                |vs| {
                                    vs.iter()
                                        .enumerate()
                                        .map(|(rank, v)| {
                                            format!("谐振{}：{}", rank + 1, state_value(v))
                                        })
                                        .collect::<Vec<_>>()
                                        .join(" / ")
                                },
                            ),
                        ]);
                    }
                }
            }
            EquipmentKind::Sonata => {
                if let Some(sets) = data.get("set").and_then(Value::as_object) {
                    for (pieces, item) in sets {
                        rows.push(vec![
                            format!("{pieces}件效果"),
                            item.get("desc")
                                .and_then(Value::as_str)
                                .unwrap_or("未提供")
                                .into(),
                        ]);
                        if let Some(params) = item.get("param").and_then(Value::as_array) {
                            rows.push(vec![
                                format!("{pieces}件公开参数"),
                                params
                                    .iter()
                                    .enumerate()
                                    .map(|(i, v)| format!("参数{}：{}", i + 1, state_value(v)))
                                    .collect::<Vec<_>>()
                                    .join(" / "),
                            ]);
                        }
                    }
                }
            }
            EquipmentKind::Echo => {
                if let Some(skill) = data.get("skill") {
                    if let Some(v) = skill.get("desc").and_then(Value::as_str) {
                        blocks.push(ReportBlock::Text(format!("声骸原说明：{v}")));
                    }
                    if let Some(params) = skill.get("params").and_then(Value::as_array) {
                        for (index, row) in params.iter().enumerate() {
                            rows.push(vec![
                                format!("技能档{}公开参数", index + 1),
                                row.as_array().map_or_else(
                                    || "未提供".into(),
                                    |vs| {
                                        vs.iter()
                                            .enumerate()
                                            .map(|(i, v)| {
                                                format!("参数{}：{}", i + 1, state_value(v))
                                            })
                                            .collect::<Vec<_>>()
                                            .join(" / ")
                                    },
                                ),
                            ]);
                        }
                    }
                }
            }
        }
        if !rows.is_empty() {
            blocks.push(ReportBlock::Table {
                headers: vec!["来源参数".into(), "完整原值".into()],
                rows,
            });
        }
    }
    blocks
}

pub fn equipment(
    archive: &TeamConfigArchive,
    catalog: &Catalog,
    support: &TeamCalculationSupport,
) -> ReportDocument {
    let mut doc = base(
        archive,
        support,
        "teamconfig:equipment".into(),
        "队友配置 · 原版装备目录",
    );
    doc.blocks.push(ReportBlock::Text(format!("原版目录共 {} 项，仅收录注册类明确提供队友方法的合鸣、声骸与武器，完整说明和参数均可分页查看。持有者自身效果与队友分支仍分别保留；装备原文不等于本条目全部生效。",archive.equipment.len())));
    doc.blocks
        .extend(equipment_blocks(archive, catalog, support, |_| true));
    doc
}

fn character_blocks(
    c: &SourceCharacter,
    archive: &TeamConfigArchive,
    catalog: &Catalog,
    support: &TeamCalculationSupport,
) -> Vec<ReportBlock> {
    let mut blocks = vec![
        ReportBlock::Heading(format!("{} · ID {}", c.name, c.id)),
        ReportBlock::Text(character_support(support, c.id)),
        ReportBlock::Heading("角色与延奏的源增益分支".into()),
    ];
    blocks.extend(effect_blocks(&c.effects));
    if !c.targets.is_empty() {
        blocks.push(ReportBlock::Text(format!(
            "原定义限定的主角色候选：{}",
            c.targets
                .iter()
                .map(|id| name(catalog, CatalogKind::Character, *id))
                .collect::<Vec<_>>()
                .join(" / ")
        )));
    }
    blocks.push(ReportBlock::Heading("默认装备".into()));
    blocks.push(ReportBlock::Text(equipment_text(
        &c.default_equipment,
        catalog,
    )));
    if !c.default_equipment.cases.is_empty() {
        blocks.push(ReportBlock::Heading("按源顺序匹配的条件装备".into()));
        blocks.push(ReportBlock::Table {
            headers: vec!["条件（全部满足）".into(), "仅替换以下项目".into()],
            rows: c
                .default_equipment
                .cases
                .iter()
                .map(|case| {
                    let mut parts = Vec::new();
                    if let Some(v) = &case.sonata {
                        parts.push(format!("合鸣：{v}"));
                    }
                    if let Some(v) = &case.echo {
                        parts.push(format!("声骸：{v}"));
                    }
                    if let Some(v) = &case.weapon {
                        parts.push(format!(
                            "武器：{}",
                            name(catalog, CatalogKind::Weapon, v.id)
                        ));
                    }
                    vec![case_condition(case), parts.join("\n")]
                })
                .collect(),
        });
    }
    blocks.push(ReportBlock::Heading("可调状态的完整声明".into()));
    if c.states.is_empty() {
        blocks.push(ReportBlock::Text(
            "该角色没有声明可调状态。未声明的状态不应自动补造或当作当前实战证据。".into(),
        ));
    } else {
        blocks.push(ReportBlock::Table {
            headers: vec!["状态".into(), "范围与缺省值".into(), "原说明".into()],
            rows: c
                .states
                .iter()
                .map(|s| {
                    vec![
                        s.key.clone(),
                        format!(
                            "{}；默认{}",
                            match s.kind.as_str() {
                                "bool" => "开 / 关".into(),
                                "enum" => s.choices.join(" / "),
                                _ => format!(
                                    "{}–{}",
                                    s.min.map_or_else(|| "未提供".into(), |v| v.to_string()),
                                    s.max.map_or_else(|| "未提供".into(), |v| v.to_string())
                                ),
                            },
                            state_value(&s.default)
                        ),
                        s.desc.clone(),
                    ]
                })
                .collect(),
        });
    }
    blocks.push(ReportBlock::Heading("默认与条件装备的队友效果".into()));
    blocks.extend(equipment_blocks(archive, catalog, support, |e| {
        match e.kind {
            EquipmentKind::Sonata => {
                c.default_equipment.sonata.as_deref() == Some(e.name.as_str())
                    || c.default_equipment
                        .cases
                        .iter()
                        .any(|v| v.sonata.as_deref() == Some(e.name.as_str()))
            }
            EquipmentKind::Echo => {
                c.default_equipment.echo.as_deref() == Some(e.name.as_str())
                    || c.default_equipment
                        .cases
                        .iter()
                        .any(|v| v.echo.as_deref() == Some(e.name.as_str()))
            }
            EquipmentKind::Weapon => {
                c.default_equipment
                    .weapon
                    .as_ref()
                    .is_some_and(|v| Some(v.id) == e.id)
                    || c.default_equipment
                        .cases
                        .iter()
                        .any(|case| case.weapon.as_ref().is_some_and(|v| Some(v.id) == e.id))
            }
        }
    }));
    blocks
}

pub fn character(
    archive: &TeamConfigArchive,
    catalog: &Catalog,
    support: &TeamCalculationSupport,
    ids: &[u32],
) -> Result<ReportDocument> {
    ensure!(!ids.is_empty() && ids.len() <= 16, "队友配置角色候选无效");
    let mut doc = base(
        archive,
        support,
        format!("teamconfig:characters:{ids:?}"),
        "角色队友配置资料",
    );
    if ids.len() > 1 {
        doc.blocks.push(ReportBlock::Text("该名称对应多个原角色ID，以下分别展示每个ID的公开资料，不自动选定性别或形态。计算时如支持范围不同，请使用明确角色ID。".into()));
    }
    for id in ids {
        let c = archive
            .character(*id)
            .ok_or_else(|| super::TeamConfigUserError("此角色ID尚无原版注册队友配置资料".into()))?;
        doc.blocks
            .extend(character_blocks(c, archive, catalog, support));
    }
    if ids.len() == 1 {
        doc.portrait_id = ids.first().copied();
    }
    Ok(doc)
}
