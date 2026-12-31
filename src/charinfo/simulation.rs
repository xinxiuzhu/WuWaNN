//! Query-local replacement plans. A derived detail never becomes a saved snapshot.
use super::{
    damage::{EnemyDefenseLevel, EnemyScenario, TeamSelection},
    model::{CharacterDetail, EchoLoadout},
};
use crate::catalog::{Catalog, CatalogKind};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

#[derive(Clone, Debug, Default)]
pub struct RolePatch {
    pub level: Option<u32>,
    pub chain: Option<u32>,
    pub skills: Option<Vec<u32>>,
}
#[derive(Clone, Debug, Default)]
pub struct WeaponPatch {
    pub query: Option<String>,
    pub level: Option<u32>,
    pub rank: Option<u32>,
}
#[derive(Clone, Debug)]
pub struct EchoCopy {
    pub uid: Option<String>,
    pub character: String,
    pub positions: Vec<(usize, usize)>,
}
#[derive(Clone, Debug, Default)]
pub struct SimulationRequest {
    pub team: Option<TeamSelection>,
    pub role: RolePatch,
    pub weapon: WeaponPatch,
    pub sonatas: Vec<(String, usize)>,
    pub copies: Vec<EchoCopy>,
    pub main_stats: BTreeMap<u32, Vec<String>>,
    pub enemy_level: Option<u32>,
    pub enemy_resistance: Option<f64>,
    pub enemy_defense_level: Option<EnemyDefenseLevel>,
}
#[derive(Deserialize)]
struct Source {
    format_version: u32,
    main_values: BTreeMap<String, Vec<String>>,
    first_echo_ids: BTreeMap<String, Vec<u32>>,
}
fn source(_catalog: &Catalog) -> Result<&'static Source> {
    static SOURCE: OnceLock<Source> = OnceLock::new();
    if SOURCE.get().is_none() {
        let s: Source = serde_json::from_slice(include_bytes!(
            "../../assets/simulation/panel-source-v.json"
        ))?;
        ensure!(
            s.format_version == 1
                && s.main_values.len() == 8
                && s.main_values.values().all(|v| v.len() == 3),
            "替换来源常量无效"
        );
        let _ = SOURCE.set(s);
    }
    SOURCE.get().context("替换来源常量未初始化")
}
fn number(text: &str) -> Result<u32> {
    match text {
        "零" => Ok(0),
        "一" => Ok(1),
        "二" => Ok(2),
        "三" => Ok(3),
        "四" => Ok(4),
        "五" => Ok(5),
        "六" => Ok(6),
        _ => text.parse().context("替换数字无效"),
    }
}
fn unit(text: &str, names: &[&str], full: u32) -> Result<Option<u32>> {
    for name in names {
        if let Some(n) = text.strip_prefix(name).or_else(|| text.strip_suffix(name)) {
            return Ok(Some(if n == "满" { full } else { number(n)? }));
        }
    }
    Ok(None)
}
fn assign<T>(slot: &mut Option<T>, value: T, label: &str) -> Result<()> {
    ensure!(slot.is_none(), "{label}不能重复指定");
    *slot = Some(value);
    Ok(())
}
fn split_uid(text: &str) -> (Option<String>, &str) {
    let n = text.bytes().take_while(u8::is_ascii_digit).count();
    if n == 9 || n >= 13 {
        (Some(text[..9].into()), text[9..].trim())
    } else {
        (None, text)
    }
}
pub fn validate_uid(uid: &str) -> Result<()> {
    ensure!(
        uid.len() == 9 && uid.bytes().all(|b| b.is_ascii_digit()) && !uid.starts_with('0'),
        "玩家 UID 须为九位数字"
    );
    Ok(())
}
fn main_stats(text: &str) -> Result<Vec<String>> {
    const ALIASES: [(&str, &str); 28] = [
        ("属性伤害加成", "属性伤害加成"),
        ("治疗效果加成", "治疗效果加成"),
        ("暴击伤害", "暴击伤害"),
        ("共鸣效率", "共鸣效率"),
        ("治疗效果", "治疗效果加成"),
        ("暴伤", "暴击伤害"),
        ("爆伤", "暴击伤害"),
        ("攻击", "攻击"),
        ("生命", "生命"),
        ("防御", "防御"),
        ("暴击", "暴击"),
        ("属性", "属性伤害加成"),
        ("效率", "共鸣效率"),
        ("共鸣", "共鸣效率"),
        ("充能", "共鸣效率"),
        ("治疗", "治疗效果加成"),
        ("攻", "攻击"),
        ("生", "生命"),
        ("防", "防御"),
        ("暴", "暴击"),
        ("爆", "暴击伤害"),
        ("属", "属性伤害加成"),
        ("充", "共鸣效率"),
        ("治", "治疗效果加成"),
        ("疗", "治疗效果加成"),
        ("HP", "生命"),
        ("ATK", "攻击"),
        ("DEF", "防御"),
    ];
    let mut input = text;
    let mut result = Vec::new();
    while !input.is_empty() {
        input = input.trim_start_matches([' ', ',', '，']);
        if input.is_empty() {
            break;
        }
        let count = if input.as_bytes()[0].is_ascii_digit() {
            let n = input.as_bytes()[0] - b'0';
            ensure!((1..=5).contains(&n), "主词条次数须为1至5");
            input = &input[1..];
            n as usize
        } else {
            1
        };
        let (alias, name) = ALIASES
            .iter()
            .find(|(a, _)| input.starts_with(a))
            .context("无法识别声骸主词条")?;
        input = &input[alias.len()..];
        result.extend(std::iter::repeat_n((*name).into(), count));
        ensure!(result.len() <= 5, "主词条数量超过五个");
    }
    ensure!(!result.is_empty(), "声骸主词条不能为空");
    Ok(result)
}
/// Split numeric-unit atoms while leaving names and aliases intact. This accepts
/// original compact forms such as 3链90级 and 武器名5谐振90级.
fn parameter_tokens(body: &str, role: bool) -> Vec<String> {
    const UNITS: [&str; 11] = [
        "共鸣链",
        "精炼",
        "谐振",
        "等级",
        "命座",
        "链",
        "命",
        "级",
        "精",
        "谐",
        "振",
    ];
    fn numeric_len(text: &str) -> usize {
        let digits = text.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 {
            return digits;
        }
        text.chars()
            .next()
            .filter(|c| "零一二三四五六满".contains(*c))
            .map_or(0, char::len_utf8)
    }
    fn flush(buffer: &mut String, out: &mut Vec<String>) {
        out.extend(buffer.split_whitespace().map(str::to_owned));
        buffer.clear();
    }
    let mut out = Vec::new();
    let mut buffer = String::new();
    let mut index = 0;
    while index < body.len() {
        let text = &body[index..];
        if role
            && let Some(keyword) = ["技能等级", "天赋", "技能"]
                .into_iter()
                .find(|k| text.starts_with(k))
        {
            flush(&mut buffer, &mut out);
            out.push("技能".into());
            index += keyword.len();
            continue;
        }
        let mut length = UNITS.iter().find_map(|unit| {
            text.strip_prefix(unit).and_then(|n| {
                let len = numeric_len(n);
                (len > 0 && n[..len].chars().count() <= 3).then_some(unit.len() + len)
            })
        });
        if length.is_none() && (index == 0 || !body.as_bytes()[index - 1].is_ascii_digit()) {
            let n = numeric_len(text);
            if n > 0 && text[..n].chars().count() <= 3 {
                length = UNITS
                    .iter()
                    .find(|unit| text[n..].starts_with(**unit))
                    .map(|unit| n + unit.len());
            }
        }
        if let Some(length) = length {
            flush(&mut buffer, &mut out);
            out.push(text[..length].into());
            index += length;
        } else {
            let c = text.chars().next().expect("nonempty string");
            buffer.push(c);
            index += c.len_utf8();
        }
    }
    flush(&mut buffer, &mut out);
    out
}
/// Counts delimit adjacent named sonatas in the original compact syntax.
fn sonata_request(body: &str) -> Result<Vec<(String, usize)>> {
    if body.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(vec![(body.into(), 5)]);
    }
    let mut input = body.trim();
    let mut items = Vec::new();
    while !input.is_empty() {
        let digit = input
            .char_indices()
            .find(|(_, c)| c.is_ascii_digit())
            .map(|v| v.0);
        let (name, count, rest) = if let Some(index) = digit {
            let name = input[..index].trim_matches([' ', ',', '，']);
            let tail = &input[index..];
            let length = tail.bytes().take_while(u8::is_ascii_digit).count();
            let count = tail[..length].parse::<usize>()?;
            (name, count, &tail[length..])
        } else {
            (input.trim_matches([' ', ',', '，']), 5, "")
        };
        ensure!(
            !name.is_empty() && (1..=5).contains(&count),
            "套装须为名称加1至5件数；单套可省略件数"
        );
        items.push((name.into(), count));
        ensure!(items.len() <= 5, "替换套装最多五项");
        input = rest.trim_start_matches([' ', ',', '，']);
    }
    ensure!(!items.is_empty(), "替换套装不能为空");
    Ok(items)
}
/// A new COST marker ends the preceding primary-stat clause even without spaces.
fn main_stat_request(input: &str) -> Result<Vec<(u32, Vec<String>)>> {
    let markers = input
        .char_indices()
        .filter_map(|(index, c)| {
            if matches!(c, 'c' | 'C') {
                input
                    .as_bytes()
                    .get(index + 1)
                    .filter(|b| matches!(**b, b'1' | b'3' | b'4'))
                    .map(|b| (index, u32::from(*b - b'0')))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    ensure!(
        markers
            .first()
            .is_some_and(|(i, _)| input[..*i].trim().is_empty()),
        "主词条须以 c4、c3 或 c1 开始"
    );
    ensure!(markers.len() <= 3, "主词条COST类别最多三项");
    let mut result = Vec::new();
    for (position, (index, cost)) in markers.iter().enumerate() {
        let end = markers.get(position + 1).map_or(input.len(), |v| v.0);
        result.push((*cost, main_stats(input[index + 2..end].trim())?));
    }
    Ok(result)
}
/// 识别紧凑敌人参数开头的防御级别词元（如 `防御3级`、`3级防御`、`防御提高`、`高防`）。
fn enemy_defense_token_len(input: &str) -> Option<usize> {
    const PREFIX_FORMS: [&str; 9] = [
        "防御级别",
        "防御等级",
        "防御级",
        "防御提高",
        "防御提升",
        "防御降低",
        "防御下降",
        "防御常态",
        "防御默认",
    ];
    for form in PREFIX_FORMS {
        if let Some(tail) = input.strip_prefix(form) {
            if matches!(form, "防御级别" | "防御等级" | "防御级") {
                if let Some(digit) = tail.chars().next().filter(|c| "123一二三".contains(*c)) {
                    let mut len = form.len() + digit.len_utf8();
                    if input[len..].starts_with('级') {
                        len += '级'.len_utf8();
                    }
                    return Some(len);
                }
                return None;
            }
            return Some(form.len());
        }
    }
    if let Some(tail) = input.strip_prefix("防御") {
        if let Some(digit) = tail.chars().next().filter(|c| "123一二三".contains(*c)) {
            let mut len = "防御".len() + digit.len_utf8();
            if input[len..].starts_with('级') {
                len += '级'.len_utf8();
            }
            return Some(len);
        }
        return None;
    }
    for standalone in ["高防", "低防"] {
        if input.starts_with(standalone) {
            return Some(standalone.len());
        }
    }
    if let Some(digit) = input.chars().next().filter(|c| "123一二三".contains(*c)) {
        let rest = &input[digit.len_utf8()..];
        for suffix in ["级防御", "级防"] {
            if rest.starts_with(suffix) {
                return Some(digit.len_utf8() + suffix.len());
            }
        }
    }
    None
}

/// 拆分紧凑敌人参数中的等级、抗性与防御级别词元（例如 `100级抗10防御3级`）。
fn enemy_tokens(body: &str) -> Result<Vec<String>> {
    const UNITS: [&str; 4] = ["抗性", "等级", "抗", "级"];
    fn numeric_len(text: &str) -> usize {
        let mut length = 0;
        if text.starts_with(['+', '-']) {
            length = 1;
        }
        let digits = text[length..]
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        if digits == 0 {
            return 0;
        }
        length += digits;
        if text.as_bytes().get(length) == Some(&b'.') {
            length += 1;
            length += text[length..]
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
        }
        length
    }
    let mut input = body.trim();
    let mut result = Vec::new();
    while !input.is_empty() {
        let length = if let Some(def_len) = enemy_defense_token_len(input) {
            def_len
        } else {
            let mut matched = UNITS.iter().find_map(|unit| {
                input.strip_prefix(unit).and_then(|tail| {
                    let n = numeric_len(tail);
                    (n > 0).then_some(unit.len() + n)
                })
            });
            if matched.is_none() {
                let n = numeric_len(input);
                if n > 0 {
                    matched = UNITS
                        .iter()
                        .find(|unit| input[n..].starts_with(**unit))
                        .map(|unit| n + unit.len());
                }
            }
            let mut matched =
                matched.context("敌人参数须为等级、抗性或防御级别，例如100级抗10防御3级")?;
            if input.as_bytes().get(matched) == Some(&b'%') {
                matched += 1;
            }
            matched
        };
        result.push(input[..length].into());
        ensure!(result.len() <= 3, "敌人等级、抗性和防御级别各只能指定一次");
        input = input[length..].trim_start_matches([' ', ',', '，']);
    }
    Ok(result)
}
fn echo_copy_request(body: &str) -> Result<EchoCopy> {
    let mut name = String::new();
    let mut positions = Vec::new();
    let mut index = 0;
    while index < body.len() {
        let text = &body[index..];
        let mut chars = text.char_indices();
        let first = chars.next().expect("nonempty string");
        let second = chars.next();
        let third = chars.next();
        if first.1.is_ascii_digit()
            && second.is_some_and(|(_, c)| c == '到')
            && third.is_some_and(|(_, c)| c.is_ascii_digit())
        {
            let third = third.context("声骸目标位置缺失")?;
            let from = first.1.to_digit(10).context("声骸来源位置无效")? as usize;
            let to = third.1.to_digit(10).context("声骸目标位置无效")? as usize;
            ensure!(
                (1..=5).contains(&from) && (1..=5).contains(&to),
                "声骸位置须为1至5"
            );
            ensure!(positions.len() < 5, "声骸位置映射最多五项");
            positions.push((from - 1, to - 1));
            index += third.0 + third.1.len_utf8();
        } else {
            name.push(first.1);
            index += first.1.len_utf8();
        }
    }
    let name = name.trim();
    let (uid, character) = split_uid(name);
    ensure!(!character.is_empty(), "声骸来源需要角色名或ID");
    if let Some(uid) = &uid {
        validate_uid(uid)?;
    }
    Ok(EchoCopy {
        uid,
        character: character.into(),
        positions,
    })
}
impl SimulationRequest {
    pub fn parse(text: &str) -> Result<Self> {
        ensure!(
            text.len() <= 2048 && !text.contains('\0'),
            "替换参数过长或无效"
        );
        let mut plan = Self::default();
        let mut categories = BTreeSet::new();
        for part in text.split('换').map(str::trim).filter(|s| !s.is_empty()) {
            let (category, body) = [
                "个人信息",
                "敌人信息",
                "怪物信息",
                "角色",
                "人物",
                "面板",
                "信息",
                "武器",
                "装备",
                "合鸣",
                "套装",
                "声骸",
                "圣遗物",
                "敌人",
                "环境",
                "怪物",
                "怪",
            ]
            .iter()
            .find_map(|p| part.strip_prefix(p).map(|s| (*p, s.trim())))
            .context("未知替换类型；支持角色、武器、套装、声骸和敌人")?;
            ensure!(!body.is_empty(), "替换内容不能为空");
            match category {
                "角色" | "人物" | "面板" | "信息" | "个人信息" => {
                    ensure!(categories.insert("角色"), "角色替换不能重复");
                    let words = parameter_tokens(body, true);
                    let mut tokens = words.iter().map(String::as_str).peekable();
                    while let Some(token) = tokens.next() {
                        if matches!(token, "技能" | "技能等级" | "天赋") {
                            ensure!(plan.role.skills.is_none(), "技能不能重复指定");
                            let mut levels = Vec::new();
                            while let Some(t) = tokens
                                .peek()
                                .filter(|t| t.bytes().all(|b| b.is_ascii_digit()))
                            {
                                let n = number(t)?;
                                ensure!(
                                    (1..=10).contains(&n) && levels.len() < 5,
                                    "技能等级须为1至10，最多五项"
                                );
                                levels.push(n);
                                tokens.next();
                            }
                            ensure!(!levels.is_empty(), "技能等级不能为空");
                            levels.resize(5, 10);
                            plan.role.skills = Some(levels);
                        } else if let Some(n) = unit(token, &["共鸣链", "命座", "命", "链"], 6)?
                        {
                            ensure!(n <= 6, "共鸣链须为0至6");
                            assign(&mut plan.role.chain, n, "共鸣链")?;
                        } else if let Some(n) = unit(token, &["等级", "级"], 90)? {
                            ensure!((1..=90).contains(&n), "角色等级须为1至90");
                            assign(&mut plan.role.level, n, "角色等级")?;
                        } else {
                            bail!("角色替换参数无法识别：{token}");
                        }
                    }
                }
                "武器" | "装备" => {
                    ensure!(categories.insert("武器"), "武器替换不能重复");
                    let mut query = Vec::new();
                    for word in parameter_tokens(body, false) {
                        let token = word.as_str();
                        if let Some(n) = unit(token, &["精炼", "谐振", "精", "谐", "振"], 5)?
                        {
                            ensure!((1..=5).contains(&n), "武器谐振须为1至5");
                            assign(&mut plan.weapon.rank, n, "武器谐振")?;
                        } else if let Some(n) = unit(token, &["等级", "级"], 90)? {
                            ensure!((1..=90).contains(&n), "武器等级须为1至90");
                            assign(&mut plan.weapon.level, n, "武器等级")?;
                        } else {
                            query.push(token.to_owned());
                        }
                    }
                    if !query.is_empty() {
                        plan.weapon.query = Some(query.join(" "));
                    }
                }
                "合鸣" | "套装" => {
                    ensure!(categories.insert("套装"), "套装替换不能重复");
                    plan.sonatas = sonata_request(body)?;
                    ensure!(
                        plan.sonatas.iter().map(|v| v.1).sum::<usize>() <= 5,
                        "替换套装总件数不能超过五件"
                    );
                }
                "声骸" | "圣遗物" => {
                    if body.starts_with(
                        ["主词条", "主词", "主", "main"]
                            .iter()
                            .find(|p| body.starts_with(*p))
                            .copied()
                            .unwrap_or("\0"),
                    ) || body.starts_with(['c', 'C'])
                    {
                        let input = ["主词条", "主词", "main", "主"]
                            .iter()
                            .find_map(|p| body.strip_prefix(p))
                            .unwrap_or(body)
                            .trim();
                        for (cost, attrs) in main_stat_request(input)? {
                            ensure!(
                                plan.main_stats.insert(cost, attrs).is_none(),
                                "同COST主词条不能重复指定"
                            );
                        }
                    } else {
                        ensure!(plan.copies.len() < 5, "声骸来源最多五个");
                        plan.copies.push(echo_copy_request(body)?);
                    }
                }
                _ => {
                    ensure!(categories.insert("敌人"), "敌人替换不能重复");
                    for word in enemy_tokens(body)? {
                        let token = word.as_str();
                        if token.contains('防') {
                            let def = EnemyDefenseLevel::parse(token)?;
                            assign(&mut plan.enemy_defense_level, def, "敌人防御级别")?;
                        } else if let Some(n) = unit(token, &["等级", "级"], 100)? {
                            assign(&mut plan.enemy_level, n, "敌人等级")?;
                        } else {
                            let token = token.trim_end_matches('%');
                            let value = token
                                .strip_prefix("抗性")
                                .or_else(|| token.strip_prefix('抗'))
                                .or_else(|| token.strip_suffix("抗性"))
                                .or_else(|| token.strip_suffix('抗'))
                                .context("敌人参数须为等级、抗性或防御级别")?;
                            let n = value.trim_end_matches('%').parse::<f64>()?;
                            ensure!(n.is_finite(), "抗性无效");
                            assign(&mut plan.enemy_resistance, n * 0.01, "敌人抗性")?;
                        }
                    }
                }
            }
        }
        ensure!(
            !categories.is_empty() || !plan.copies.is_empty() || !plan.main_stats.is_empty(),
            "没有明确的替换操作"
        );
        plan.enemy(&EnemyScenario::default())?;
        Ok(plan)
    }
    pub fn enemy(&self, base: &EnemyScenario) -> Result<EnemyScenario> {
        let mut e = *base;
        if let Some(n) = self.enemy_level {
            e.level = n;
        }
        if let Some(n) = self.enemy_resistance {
            e.resistance = n;
        }
        if let Some(def) = self.enemy_defense_level {
            e.defense_level = def;
        }
        e.validate()?;
        Ok(e)
    }

    /// Mirrors source replacement order, with atomic failure instead of silently
    /// applying only the valid tail of a malformed command.
    pub fn apply(
        &self,
        catalog: &Catalog,
        original: &CharacterDetail,
        donors: &[CharacterDetail],
    ) -> Result<(CharacterDetail, Vec<String>)> {
        ensure!(
            self.role.level.is_none_or(|n| (1..=90).contains(&n))
                && self.role.chain.is_none_or(|n| n <= 6)
                && self
                    .role
                    .skills
                    .as_ref()
                    .is_none_or(|v| v.len() == 5 && v.iter().all(|n| (1..=10).contains(n)))
                && self.weapon.level.is_none_or(|n| (1..=90).contains(&n))
                && self.weapon.rank.is_none_or(|n| (1..=5).contains(&n)),
            "模拟角色、武器或技能参数无效"
        );
        ensure!(
            self.copies.len() <= 5
                && self
                    .copies
                    .iter()
                    .all(|c| c.positions.len() <= 5
                        && c.positions.iter().all(|(a, b)| *a < 5 && *b < 5))
                && self.sonatas.iter().all(|(_, n)| (1..=5).contains(n))
                && self.sonatas.iter().map(|v| v.1).sum::<usize>() <= 5
                && self
                    .main_stats
                    .iter()
                    .all(|(cost, v)| matches!(cost, 1 | 3 | 4) && !v.is_empty() && v.len() <= 5),
            "模拟声骸或套装参数无效"
        );
        ensure!(donors.len() == self.copies.len(), "声骸来源数量不一致");
        let source = source(catalog)?;
        let mut detail = original.clone();
        let mut notes = Vec::new();
        if self.team.is_some() {
            notes.push("本次队友替换仅用于理论计算，保存装备保持原样".into());
        }
        if let Some(level) = self.role.level {
            detail.level = level;
            detail.role.level = level;
            detail.role.breach = Some(breach(level));
            notes.push(format!("角色模拟等级 {level}"));
        }
        if let Some(chain) = self.role.chain {
            detail.role.chain_unlock_num = Some(chain);
            for n in &mut detail.chain_list {
                n.unlocked = n.order <= chain;
            }
            notes.push(format!("角色模拟 {chain} 链"));
        }
        if let Some(levels) = &self.role.skills {
            let kinds = ["常态攻击", "共鸣技能", "共鸣回路", "共鸣解放", "变奏技能"];
            for (kind, level) in kinds.into_iter().zip(levels) {
                let skills = detail
                    .skill_list
                    .iter_mut()
                    .filter(|s| s.skill.kind == kind)
                    .collect::<Vec<_>>();
                ensure!(skills.len() == 1, "技能 {kind} 缺失或重复，不能模拟等级");
                for skill in skills {
                    skill.level = *level;
                }
            }
            notes.push(format!(
                "技能模拟等级 {}",
                levels
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(" / ")
            ));
        }
        if let Some(query) = &self.weapon.query {
            let id = unique(catalog, CatalogKind::Weapon, query)?;
            let entry = catalog
                .entry_for(CatalogKind::Weapon, id)
                .context("模拟武器档案缺失")?;
            let family = entry.data["type"].as_u64().context("模拟武器类型缺失")?;
            ensure!(
                family == u64::from(detail.role.weapon_type_id)
                    && family == u64::from(detail.weapon_data.weapon.weapon_type),
                "替换武器类型与角色不一致"
            );
            detail.weapon_data.weapon.weapon_id = id;
            detail.weapon_data.weapon.weapon_name = entry.name.clone();
            detail.weapon_data.weapon.weapon_star_level =
                u32::try_from(entry.data["starLevel"].as_u64().context("武器星级缺失")?)?;
            detail.weapon_data.weapon.weapon_effect_name =
                entry.data["effectName"].as_str().map(str::to_owned);
            detail.weapon_data.weapon.extra.clear();
            notes.push(format!("模拟武器 {}", entry.name));
        }
        if let Some(level) = self.weapon.level {
            detail.weapon_data.level = level;
            detail.weapon_data.breach = Some(breach(level));
            notes.push(format!("武器模拟等级 {level}"));
        }
        if let Some(rank) = self.weapon.rank {
            detail.weapon_data.reson_level = Some(rank);
            notes.push(format!("武器模拟谐振 {rank}"));
        }
        for (request, donor) in self.copies.iter().zip(donors) {
            let input = donor
                .phantom_data
                .as_ref()
                .context("声骸来源角色没有装备数据")?;
            if request.positions.is_empty() {
                detail.phantom_data = Some(input.clone());
            } else {
                let from = input
                    .equip_phantom_list
                    .as_deref()
                    .context("声骸来源没有槽位")?;
                let target = detail.phantom_data.get_or_insert_with(|| EchoLoadout {
                    cost: 0,
                    equip_phantom_list: Some(vec![None; 5]),
                    extra: BTreeMap::new(),
                });
                let slots = target
                    .equip_phantom_list
                    .get_or_insert_with(|| vec![None; 5]);
                ensure!(slots.len() <= 5, "声骸目标槽位过多");
                slots.resize(5, None);
                for (src, dst) in &request.positions {
                    slots[*dst] = from
                        .get(*src)
                        .context("来源声骸位置超出已保存槽位")?
                        .clone();
                }
                target.cost = total_cost(slots)?;
                ensure!(target.cost <= 12, "声骸替换后COST超过12，本次模拟取消");
            }
            notes.push(format!(
                "声骸模拟来源 {}{}",
                request
                    .uid
                    .as_deref()
                    .map(|u| format!("UID {u} "))
                    .unwrap_or_default(),
                donor.role.role_name
            ));
        }
        if !self.main_stats.is_empty() {
            let slots = detail
                .phantom_data
                .as_mut()
                .and_then(|d| d.equip_phantom_list.as_mut())
                .context("没有可替换主词条的声骸")?;
            for (cost, attrs) in &self.main_stats {
                let echoes = slots
                    .iter_mut()
                    .flatten()
                    .filter(|e| e.cost == *cost)
                    .collect::<Vec<_>>();
                ensure!(echoes.len() >= attrs.len(), "COST {cost} 声骸数量不足");
                let index = match cost {
                    1 => 0,
                    3 => 1,
                    4 => 2,
                    _ => bail!("声骸COST无效"),
                };
                for (echo, attr) in echoes.into_iter().zip(attrs) {
                    let value = source
                        .main_values
                        .get(attr)
                        .and_then(|v| v.get(index))
                        .context("主词条来源常量缺失")?;
                    ensure!(value != "0%", "该COST不支持所选主词条");
                    let props = echo.main_props.as_mut().context("声骸主词条未保存")?;
                    ensure!(props.len() == 2, "主词条数量不明确");
                    props[0].attribute_name = if attr == "属性伤害加成" {
                        format!("{}伤害加成", attribute_name(detail.role.attribute_id)?)
                    } else {
                        attr.clone()
                    };
                    props[0].attribute_value = value.clone();
                }
                notes.push(format!(
                    "COST {cost} 主词条按原满级数值模拟：{}；副词条保留",
                    attrs.join(" / ")
                ));
            }
        }
        if !self.sonatas.is_empty() {
            let mut names = Vec::new();
            for (query, count) in &self.sonatas {
                let id = unique(catalog, CatalogKind::Sonata, query)?;
                let name = catalog
                    .entry_for(CatalogKind::Sonata, id)
                    .context("模拟套装档案缺失")?
                    .name
                    .clone();
                names.extend(std::iter::repeat_n(name, *count));
            }
            let slots = detail
                .phantom_data
                .as_mut()
                .and_then(|d| d.equip_phantom_list.as_mut())
                .context("没有可模拟套装的声骸")?;
            ensure!(slots.len() >= names.len(), "套装件数超过已保存槽位");
            for (slot, name) in names.iter().enumerate() {
                let echo = slots[slot].as_mut().context("指定套装槽位未装备声骸")?;
                let preferred = if slot == 0 {
                    source.first_echo_ids.get(name).cloned().unwrap_or_default()
                } else {
                    vec![]
                };
                let current = echo.phantom_prop.phantom_id;
                let current_entry = catalog
                    .entry_for(CatalogKind::Echo, current)
                    .context("原声骸档案缺失")?;
                let compatible = group_id(&current_entry.data, name);
                let chosen = if compatible.is_some()
                    && (slot != 0 || preferred.is_empty() || preferred.contains(&current))
                {
                    current
                } else {
                    let candidates = catalog
                        .iter_entries(CatalogKind::Echo)
                        .into_iter()
                        .filter(|(_, e)| {
                            echo_cost(&e.data) == Some(echo.cost)
                                && group_id(&e.data, name).is_some()
                        })
                        .collect::<Vec<_>>();

                    preferred
                        .iter()
                        .find(|id| candidates.iter().any(|(key, _)| key == *id))
                        .copied()
                        .or_else(|| candidates.first().map(|(id, _)| *id))
                        .context("该套装没有对应COST的真实声骸，不能模拟")?
                };
                let e = catalog
                    .entry_for(CatalogKind::Echo, chosen)
                    .context("模拟声骸档案缺失")?;
                echo.phantom_prop.phantom_id = chosen;
                echo.phantom_prop.name = e.name.clone();
                echo.fetter_detail.group_id =
                    group_id(&e.data, name).context("模拟套装关系缺失")?;
                echo.fetter_detail.name = name.clone();
                echo.fetter_detail.first_description = None;
                echo.fetter_detail.second_description = None;
                if chosen != current {
                    notes.push(format!("槽位{} 套装模拟使用{}，词条保持", slot + 1, e.name));
                }
            }
            notes.push(format!("模拟套装 {}", names.join(" / ")));
        }
        if let Some(data) = &mut detail.phantom_data
            && let Some(slots) = &mut data.equip_phantom_list
        {
            data.cost = total_cost(slots)?;
            ensure!(data.cost <= 12, "模拟装备COST超过12");
            let mut groups = BTreeMap::<String, u32>::new();
            for e in slots.iter().flatten() {
                *groups.entry(e.fetter_detail.name.clone()).or_default() += 1;
            }
            for e in slots.iter_mut().flatten() {
                e.fetter_detail.num = groups[&e.fetter_detail.name];
            }
        }
        if self.enemy_level.is_some()
            || self.enemy_resistance.is_some()
            || self.enemy_defense_level.is_some()
        {
            let mut parts = Vec::new();
            if let Some(lv) = self.enemy_level {
                parts.push(format!("等级 {lv}"));
            }
            if let Some(res) = self.enemy_resistance {
                parts.push(format!("抗性 {}%", (res * 100.0).round() as i64));
            }
            if let Some(def) = self.enemy_defense_level {
                parts.push(format!("防御 {}", def.label()));
            }
            notes.push(format!(
                "敌人参数（{}）仅应用到本次战斗计算",
                parts.join(" · ")
            ));
        }
        Ok((detail, notes))
    }
}
fn breach(level: u32) -> u32 {
    match level {
        1..=20 => 0,
        21..=40 => 1,
        41..=50 => 2,
        51..=60 => 3,
        61..=70 => 4,
        71..=80 => 5,
        _ => 6,
    }
}
fn unique(catalog: &Catalog, kind: CatalogKind, query: &str) -> Result<u32> {
    let ids = catalog.resolve_entry(kind, query)?;
    ensure!(ids.len() == 1, "替换名称存在歧义，请使用ID或标准名");
    Ok(ids[0])
}
fn total_cost(slots: &[Option<super::model::EquippedEcho>]) -> Result<u32> {
    slots.iter().flatten().try_fold(0u32, |sum, e| {
        sum.checked_add(e.cost).context("声骸COST溢出")
    })
}
fn attribute_name(id: u32) -> Result<&'static str> {
    match id {
        1 => Ok("冷凝"),
        2 => Ok("热熔"),
        3 => Ok("导电"),
        4 => Ok("气动"),
        5 => Ok("衍射"),
        6 => Ok("湮灭"),
        _ => bail!("角色元素未识别"),
    }
}
fn group_id(value: &serde_json::Value, name: &str) -> Option<u32> {
    value["group"].as_object()?.iter().find_map(|(id, g)| {
        (g["name"].as_str() == Some(name))
            .then(|| id.parse().ok())
            .flatten()
    })
}
fn echo_cost(value: &serde_json::Value) -> Option<u32> {
    match value["intensityCode"].as_u64()? {
        0 => Some(1),
        1 => Some(3),
        2 => Some(4),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enemy_simulation_parses_compact_defense_levels_without_colliding_with_enemy_level() {
        let plan = SimulationRequest::parse("换怪100级抗10防御3级").unwrap();
        let enemy = plan.enemy(&EnemyScenario::default()).unwrap();
        assert_eq!(enemy.level, 100);
        assert!((enemy.resistance - 0.1).abs() < 1e-9);
        assert_eq!(enemy.defense_level, EnemyDefenseLevel::Elevated);

        let plan = SimulationRequest::parse("换敌人3级防御 100级 抗-10%").unwrap();
        let enemy = plan.enemy(&EnemyScenario::default()).unwrap();
        assert_eq!(enemy.level, 100);
        assert!((enemy.resistance + 0.1).abs() < 1e-9);
        assert_eq!(enemy.defense_level, EnemyDefenseLevel::Elevated);

        for (raw, expected) in [
            ("换怪防御提高", EnemyDefenseLevel::Elevated),
            ("换怪高防", EnemyDefenseLevel::Elevated),
            ("换怪防御降低", EnemyDefenseLevel::Reduced),
            ("换怪1级防", EnemyDefenseLevel::Reduced),
            ("换怪防御2", EnemyDefenseLevel::Normal),
        ] {
            let plan = SimulationRequest::parse(raw).unwrap();
            assert_eq!(plan.enemy_defense_level, Some(expected), "{raw}");
        }

        // `1级` 不带“防”字时必须解析为 1 级敌人等级，而不是 1 级防御
        let lv1 = SimulationRequest::parse("换怪1级").unwrap();
        assert_eq!(lv1.enemy_level, Some(1));
        assert_eq!(lv1.enemy_defense_level, None);

        assert!(SimulationRequest::parse("换怪防御3级高防").is_err());
        assert!(SimulationRequest::parse("换怪防御4级").is_err());
    }
}
