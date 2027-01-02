//! Legacy `换队友` syntax, translated into request-local battle selections.
//! Parsing source declarations does not grant an unimplemented battle usage.
use super::damage::{EquipmentChoice, TeamMember, TeamSelection, TeamStateValue};
use crate::utils::error_reply::{user_anyhow as anyhow, user_bail as bail, user_ensure as ensure};
use crate::{
    catalog::{Catalog, CatalogKind},
    character_aliases::CharacterNameResolver,
    teamconfig::{TeamConfigArchive, model::SourceState},
};
use anyhow::{Context, Result};
use std::collections::BTreeSet;

const MAX_BYTES: usize = 2048;
const MAX_CHARACTERS: usize = 512;
const MAX_NAME_CHARACTERS: usize = 64;

#[derive(Clone, Copy)]
struct Suffix {
    chain: u8,
    rank: u8,
    weapon: bool,
}

impl Default for Suffix {
    fn default() -> Self {
        Self {
            chain: 0,
            rank: 1,
            weapon: true,
        }
    }
}

#[derive(Clone, Copy)]
struct ParsedMember<'a> {
    role_id: u32,
    suffix: Suffix,
    options: Option<&'a str>,
}

/// Parse the body following `换队友`. The public source archive supplies state
/// defaults and bounds; the immutable catalog supplies builtin aliases.
/// Custom database aliases require a separator between members. Actual battle
/// capability and the main-character exclusion remain the executor's checks.
pub async fn parse(
    catalog: &Catalog,
    names: &CharacterNameResolver,
    input: &str,
) -> Result<TeamSelection> {
    let archive = TeamConfigArchive::bundled(catalog)?;
    parse_with_archive(catalog, &archive, names, input).await
}

/// 使用指定队友配置档案解析 `换队友` 语法（运行期传入热重载后的最新档案）。
pub async fn parse_with_archive(
    catalog: &Catalog,
    archive: &TeamConfigArchive,
    names: &CharacterNameResolver,
    input: &str,
) -> Result<TeamSelection> {
    ensure!(
        input.len() <= MAX_BYTES && input.chars().count() <= MAX_CHARACTERS,
        "队友配置最多512个字符、2048字节"
    );
    ensure!(
        !input.chars().any(|c| c.is_control() && !c.is_whitespace()),
        "队友配置不能包含控制字符"
    );
    let input = input.trim();
    match input.to_ascii_lowercase().as_str() {
        "默认" | "default" => return Ok(TeamSelection::EntryDefault),
        "单人" | "无" | "solo" | "none" => return Ok(TeamSelection::Solo),
        _ => {}
    }
    ensure!(!input.is_empty(), "请填写队友，或明确选择默认/单人");
    let tokens = tokenize(input)?;
    ensure!((1..=2).contains(&tokens.len()), "自定义配队最多两名队友");
    let mut parsed = Vec::new();
    for token in tokens {
        if let Some(member) = static_member(catalog, archive, token)? {
            parsed.push(member);
        } else if let Some(members) = packed_static_members(catalog, archive, token)? {
            parsed.extend(members);
        } else {
            parsed.push(dynamic_member(catalog, names, archive, token).await?);
        }
        ensure!(parsed.len() <= 2, "自定义配队最多两名队友");
    }
    let mut seen = BTreeSet::new();
    let mut members = Vec::with_capacity(parsed.len());
    for parsed in parsed {
        ensure!(seen.insert(parsed.role_id), "队伍不能包含重复角色");
        let declared = archive
            .character(parsed.role_id)
            .context("队友角色声明缺失")?;
        ensure!(
            declared.source_supported,
            "该角色的公开队友增益模型尚未声明"
        );
        let mut member = TeamMember::new(parsed.role_id, parsed.suffix.chain, parsed.suffix.rank);
        if !parsed.suffix.weapon {
            member.weapon = EquipmentChoice::Disabled;
        }
        // Equipment remains Default so that source environment-dependent cases
        // can still resolve after character and outro effects have executed.
        for state in &declared.states {
            member
                .states
                .insert(state.key.clone(), default_state(state)?);
        }
        if let Some(options) = parsed.options {
            apply_options(catalog, archive, &mut member, options)?;
        }
        members.push(member);
    }
    Ok(TeamSelection::Override(members))
}

fn tokenize(input: &str) -> Result<Vec<&str>> {
    let mut inside = false;
    let mut start = 0;
    let mut tokens = Vec::new();
    for (index, c) in input.char_indices() {
        match c {
            '[' => {
                ensure!(!inside, "队友状态括号不能嵌套");
                inside = true;
            }
            ']' => {
                ensure!(inside, "队友状态括号不匹配");
                inside = false;
            }
            c if !inside && (c.is_whitespace() || matches!(c, ',' | '，' | '、' | '+')) => {
                if start < index {
                    tokens.push(&input[start..index]);
                }
                start = index + c.len_utf8();
            }
            _ => {}
        }
    }
    ensure!(!inside, "队友状态括号未闭合");
    if start < input.len() {
        tokens.push(&input[start..]);
    }
    Ok(tokens)
}

fn split_options(token: &str) -> Option<(&str, Option<&str>)> {
    if let Some((name, options)) = token.split_once('[') {
        let options = options.strip_suffix(']')?;
        if name.is_empty() || options.contains(['[', ']']) {
            return None;
        }
        Some((name, Some(options)))
    } else if !token.is_empty() && !token.contains(']') {
        Some((token, None))
    } else {
        None
    }
}

fn source_role(archive: &TeamConfigArchive, ids: &[u32]) -> Result<u32> {
    ensure!(!ids.is_empty(), "队友名称没有明确角色目标");
    if let [id] = ids {
        ensure!(archive.character(*id).is_some(), "该角色尚无公开队友声明");
        return Ok(*id);
    }
    // name_convert.py iterates the pinned id2name.json in source order. These
    // are its only repeated character names; no player identity is inferred.
    let preferred = match ids {
        [1309, 1310] => 1309,
        [1406, 1408] => 1406,
        [1501, 1502] => 1501,
        [1604, 1605] => 1604,
        _ => bail!("队友名称对应多个角色，请使用更明确的角色名"),
    };
    ensure!(archive.character(preferred).is_some(), "漂泊者队友声明缺失");
    Ok(preferred)
}

fn static_role(catalog: &Catalog, archive: &TeamConfigArchive, name: &str) -> Option<u32> {
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARACTERS {
        return None;
    }
    let ids = catalog.resolve_character(name).ok()?;
    source_role(archive, &ids).ok()
}

fn static_member<'a>(
    catalog: &Catalog,
    archive: &TeamConfigArchive,
    token: &'a str,
) -> Result<Option<ParsedMember<'a>>> {
    let Some((name, options)) = split_options(token) else {
        return Ok(None);
    };
    if let Some(role_id) = static_role(catalog, archive, name) {
        return Ok(Some(ParsedMember {
            role_id,
            suffix: Suffix::default(),
            options,
        }));
    }
    // Complete names precede suffixes; then the longest recognized name wins.
    for (index, _) in name.char_indices().rev() {
        if index == 0 {
            continue;
        }
        let Some(role_id) = static_role(catalog, archive, &name[..index]) else {
            continue;
        };
        if let Some(suffix) = parse_suffix(&name[index..])? {
            return Ok(Some(ParsedMember {
                role_id,
                suffix,
                options,
            }));
        }
    }
    Ok(None)
}

fn packed_static_members<'a>(
    catalog: &Catalog,
    archive: &TeamConfigArchive,
    token: &'a str,
) -> Result<Option<Vec<ParsedMember<'a>>>> {
    let mut inside = false;
    let mut boundaries = Vec::new();
    for (index, c) in token.char_indices() {
        match c {
            '[' => inside = true,
            ']' => inside = false,
            _ => {}
        }
        let end = index + c.len_utf8();
        if !inside && end < token.len() {
            boundaries.push(end);
        }
    }
    for boundary in boundaries.into_iter().rev() {
        // An invalid larger prefix is not allowed to hide a smaller complete
        // name; the final unsplit path still reports invalid suffixes.
        let Ok(Some(first)) = static_member(catalog, archive, &token[..boundary]) else {
            continue;
        };
        let Ok(Some(second)) = static_member(catalog, archive, &token[boundary..]) else {
            continue;
        };
        return Ok(Some(vec![first, second]));
    }
    Ok(None)
}

async fn dynamic_member<'a>(
    _catalog: &Catalog,
    names: &CharacterNameResolver,
    archive: &TeamConfigArchive,
    token: &'a str,
) -> Result<ParsedMember<'a>> {
    let (name, options) = split_options(token)
        .ok_or_else(|| anyhow!("未知队友写法；自定义别名之间请用空格或加号分隔"))?;
    if name.chars().count() <= MAX_NAME_CHARACTERS
        && let Ok(ids) = names.resolve(name).await
    {
        let role_id = source_role(archive, &ids)?;
        return Ok(ParsedMember {
            role_id,
            suffix: Suffix::default(),
            options,
        });
    }
    let mut candidates = Vec::new();
    let mut invalid_suffix = None;
    for (index, _) in name.char_indices().rev() {
        if index == 0 {
            continue;
        }
        match parse_suffix(&name[index..]) {
            Ok(Some(suffix)) => candidates.push((&name[..index], suffix)),
            Err(error) => invalid_suffix = Some(error),
            Ok(None) => {}
        }
    }
    // The closed suffix grammar yields at most four candidates, preventing
    // arbitrary substring database searches while allowing names ending digits.
    ensure!(
        candidates.len() <= 3,
        "队友后缀有歧义，请使用更明确的角色名"
    );
    for (candidate, suffix) in candidates {
        if candidate.chars().count() > MAX_NAME_CHARACTERS {
            continue;
        }
        if let Ok(ids) = names.resolve(candidate).await {
            let role_id = source_role(archive, &ids)?;
            return Ok(ParsedMember {
                role_id,
                suffix,
                options,
            });
        }
    }
    if let Some(error) = invalid_suffix {
        return Err(error);
    }
    bail!("未知队友或配置写法；自定义别名之间请用空格或加号分隔")
}

fn digit(c: char) -> Option<u8> {
    match c {
        '0'..='9' => Some(c as u8 - b'0'),
        '零' => Some(0),
        '一' => Some(1),
        '二' => Some(2),
        '三' => Some(3),
        '四' => Some(4),
        '五' => Some(5),
        '六' => Some(6),
        '七' => Some(7),
        '八' => Some(8),
        '九' => Some(9),
        _ => None,
    }
}

fn one_digit(value: &str, rank: bool) -> Option<u8> {
    let mut chars = value.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    if rank && c == '满' {
        Some(5)
    } else {
        digit(c)
    }
}

fn parse_suffix(value: &str) -> Result<Option<Suffix>> {
    if value == "0" {
        return Ok(Some(Suffix {
            weapon: false,
            ..Suffix::default()
        }));
    }
    let parsed = if value.len() == 2 && value.bytes().all(|b| b.is_ascii_digit()) {
        let chain = value.as_bytes()[0] - b'0';
        let rank = value.as_bytes()[1] - b'0';
        Some(Suffix {
            chain,
            rank: rank.max(1),
            weapon: rank != 0,
        })
    } else if let Some((chain, rank)) = value
        .split_once("链专武精")
        .or_else(|| value.split_once("链精"))
    {
        one_digit(chain, false)
            .zip(one_digit(rank, true))
            .map(|(chain, rank)| Suffix {
                chain,
                rank,
                weapon: true,
            })
    } else if let Some(chain) = value.strip_suffix('链') {
        one_digit(chain, false).map(|chain| Suffix {
            chain,
            ..Suffix::default()
        })
    } else if let Some(rank) = value
        .strip_prefix("专武精")
        .or_else(|| value.strip_prefix('精'))
    {
        one_digit(rank, true).map(|rank| Suffix {
            rank,
            ..Suffix::default()
        })
    } else {
        None
    };
    if let Some(parsed) = parsed {
        ensure!(parsed.chain <= 6, "共鸣链范围是0至6");
        ensure!((1..=5).contains(&parsed.rank), "武器精炼范围是1至5");
    }
    Ok(parsed)
}

fn boolean(key: &str, value: &str) -> Result<bool> {
    match value.to_ascii_lowercase().as_str() {
        "开" | "是" | "true" | "1" => Ok(true),
        "关" | "否" | "false" | "0" => Ok(false),
        _ => bail!("队友状态【{key}】只能填写开/关"),
    }
}

fn default_state(state: &SourceState) -> Result<TeamStateValue> {
    match state.kind.as_str() {
        "bool" => state.default.as_bool().map(TeamStateValue::Bool),
        "int" => state
            .default
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .map(TeamStateValue::Int),
        "enum" => state
            .default
            .as_str()
            .map(|v| TeamStateValue::Choice(v.to_owned())),
        _ => None,
    }
    .ok_or_else(|| anyhow!("队友状态缺省值声明无效"))
}

fn state_value(state: &SourceState, value: &str) -> Result<TeamStateValue> {
    match state.kind.as_str() {
        "bool" => Ok(TeamStateValue::Bool(boolean(&state.key, value)?)),
        "enum" => {
            ensure!(
                state.choices.iter().any(|v| v == value),
                "队友状态【{}】请从声明的选项中选择",
                state.key
            );
            Ok(TeamStateValue::Choice(value.to_owned()))
        }
        "int" => {
            let value = value.strip_suffix('%').unwrap_or(value);
            ensure!(
                !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit() || b == b'.'),
                "队友状态【{}】需要填写整数",
                state.key
            );
            let number: f64 = value.parse().map_err(|_| anyhow!("队友状态数值无效"))?;
            ensure!(
                number.is_finite() && number.fract() == 0.0,
                "队友状态【{}】需要填写整数",
                state.key
            );
            let (low, high) = state.min.zip(state.max).context("队友状态范围声明缺失")?;
            ensure!(
                number >= low as f64 && number <= high as f64,
                "队友状态【{}】须在{}至{}之间",
                state.key,
                low,
                high
            );
            ensure!(
                number >= i32::MIN as f64 && number <= i32::MAX as f64,
                "队友状态数值超出范围"
            );
            Ok(TeamStateValue::Int(number as i32))
        }
        _ => bail!("队友状态类型声明无效"),
    }
}

fn choice_mode(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "默认" | "default" | "开" | "1" | "是" | "true" => Some(true),
        "关" | "无" | "不带" | "none" | "off" | "0" | "否" | "false" => Some(false),
        _ => None,
    }
}

fn equipment_id(
    catalog: &Catalog,
    archive: &TeamConfigArchive,
    kind: CatalogKind,
    value: &str,
) -> Result<u32> {
    let ids = catalog
        .resolve_entry(kind, value)
        .context("未找到队友装备名称或ID")?;
    let [id] = ids.as_slice() else {
        bail!("队友装备名称有多个目标，请使用明确装备ID");
    };
    let entry = catalog.entry_for(kind, *id).context("队友装备目录缺失")?;
    ensure!(
        archive
            .equipment
            .iter()
            .any(|e| e.kind.catalog_kind() == kind
                && (e.id == Some(*id)
                    || e.name.trim_start_matches("共鸣回响·")
                        == entry.name.trim_start_matches("共鸣回响·"))),
        "该装备没有公开队友增益入口，请使用默认或关"
    );
    Ok(*id)
}

fn apply_options(
    catalog: &Catalog,
    archive: &TeamConfigArchive,
    member: &mut TeamMember,
    options: &str,
) -> Result<()> {
    ensure!(
        !options.trim().is_empty(),
        "队友状态不能为空，请删除空的方括号"
    );
    let declared = archive.character(member.role_id).context("队友声明缺失")?;
    let mut seen = BTreeSet::new();
    for raw in options.split([',', '，']) {
        let mut pair = raw.split(['=', '＝']);
        let key = pair.next().unwrap_or_default().trim();
        let value = pair.next().unwrap_or_default().trim();
        ensure!(
            !key.is_empty() && !value.is_empty() && pair.next().is_none(),
            "队友状态须写成名称=值"
        );
        let target = match key {
            "链" | "链数" => "链",
            "谐振" | "精炼" => "谐振",
            "角色增益" | "队友增益" | "增益" => "角色增益",
            "延奏" | "延奏技能" => "延奏",
            "武器" | "专武" => "武器",
            "合鸣" | "合鸣效果" | "套装" => "合鸣",
            "声骸" | "声骸技能" => "声骸",
            "层数" => "祝福层数",
            other => other,
        };
        ensure!(seen.insert(target), "队友状态【{key}】重复");
        ensure!(seen.len() <= 32, "队友状态参数过多");
        match target {
            "链" => {
                member.chain = value.parse().map_err(|_| anyhow!("队友链数须为整数0至6"))?;
                ensure!(member.chain <= 6, "队友链数须为整数0至6");
            }
            "谐振" => {
                member.rank = value.parse().map_err(|_| anyhow!("队友谐振须为整数1至5"))?;
                ensure!((1..=5).contains(&member.rank), "队友谐振须为整数1至5");
            }
            "角色增益" => member.character_buff = boolean(key, value)?,
            "延奏" => member.outro = boolean(key, value)?,
            "武器" => {
                member.weapon = match choice_mode(value) {
                    Some(true) => EquipmentChoice::Default,
                    Some(false) => EquipmentChoice::Disabled,
                    None => EquipmentChoice::Explicit(equipment_id(
                        catalog,
                        archive,
                        CatalogKind::Weapon,
                        value,
                    )?),
                };
            }
            "声骸" => {
                member.echo = match choice_mode(value) {
                    Some(true) => EquipmentChoice::Default,
                    Some(false) => EquipmentChoice::Disabled,
                    None => EquipmentChoice::Explicit(equipment_id(
                        catalog,
                        archive,
                        CatalogKind::Echo,
                        value,
                    )?),
                };
            }
            "合鸣" => {
                member.sonata = match choice_mode(value) {
                    Some(true) => EquipmentChoice::Default,
                    Some(false) => EquipmentChoice::Disabled,
                    None => {
                        let id = equipment_id(catalog, archive, CatalogKind::Sonata, value)?;
                        EquipmentChoice::Explicit(
                            catalog
                                .entry_for(CatalogKind::Sonata, id)
                                .context("队友合鸣目录缺失")?
                                .name
                                .clone(),
                        )
                    }
                };
            }
            target => {
                let state = declared
                    .states
                    .iter()
                    .find(|state| state.key == target)
                    .ok_or_else(|| anyhow!("该队友不支持状态【{key}】"))?;
                member
                    .states
                    .insert(target.to_owned(), state_value(state, value)?);
            }
        }
    }
    Ok(())
}
