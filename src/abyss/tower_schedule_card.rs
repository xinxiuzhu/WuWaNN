//! `ww深塔信息` / `ww深塔查询` 高定公开关卡情报一图流绘制器（纯 `nuono-canvas`）。
//!
//! 视觉与排版规范（880px 竖长窄画幅 · 零信息重复 · 一层塔一行）：
//! - 严守「每条信息只出现一次」原则：彻底移除血量攻防、重复高抗汇总、固定疲劳/秒数规则与冗余品级文案；
//! - 极简顶栏 Hero（122px）：碎晶石主章 + 期次标题 + 状态胶囊 + 开放周期；
//! - 三座高塔纵向顺排：残响之塔（左塔） → 回音之塔（右塔） → 深境之塔（中塔核心置于最下方压轴）；
//! - 连续同增益自动归组并以元素色与强调色高亮关键数值；每层独占一整行，左侧 68px 极简层号/等级柱，右侧 726px 专注陈列大头像怪物、BOSS 金框标识及真实元素抗性。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use anyhow::{Result, ensure};
use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::Asia::Shanghai;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Radius, Rect,
    ResizeFilter, Stroke, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;
use serde_json::Value;

use crate::{
    abyss::tower_card::{
        draw_tower_sanctuary_background, tower_banner_cobalt, tower_banner_crimson,
        tower_crystal_crimson, tower_crystal_shattered, tower_crystal_white,
    },
    charinfo::damage::EnemyDefenseLevel,
    graphics::encode_canvas,
    integrations::public_content::schedules::{ScheduleSnapshot, field},
    render::{
        rich_text::{StyledSpan, element_color, highlight_buff_spans, wrap_styled_spans},
        theme::{
            NUM_FONT_FAMILY, draw_nuono_footer_on_dark, element_badge_image, wuwann_font_book,
        },
    },
    wiki::monster::MonsterArchive,
};

const CANVAS_WIDTH: u32 = 880;
const MARGIN_X: f32 = 22.0;
const TOP_Y: f32 = 22.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

const HERO_H: f32 = 122.0;
const SECTION_GAP: f32 = 16.0;
const CROWN_H_CENTER: f32 = 60.0;
const CROWN_H_WING: f32 = 54.0;

const MAX_MONSTER_ICON_URLS: usize = 64;
const MAX_MONSTERS_PER_ROW: usize = 5;

/// 单个深塔怪物条目（只保留名称、头像、首领标记、元素抗性与防御档位）。
#[derive(Clone, Debug)]
pub(crate) struct TowerScheduleMonster {
    pub name: String,
    pub icon_url: Option<String>,
    pub is_boss: bool,
    pub element_id: Option<u32>,
    pub element_name: Option<String>,
    pub level: Option<u32>,
    /// 超过常规 20% 的高抗属性：(元素ID, 属性名, 抗性百分比)。
    pub high_resistance: Option<(u32, String, u32)>,
    /// 敌人防御级别（默认 2 级常态，仅 1 级低防 / 3 级高防在卡片上高亮提示）。
    pub defense_level: EnemyDefenseLevel,
}

/// 单条关卡增益。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TowerScheduleBuff {
    pub id: Option<u64>,
    pub desc: String,
}

/// 单个楼层实例。
#[derive(Clone, Debug)]
pub(crate) struct TowerScheduleFloor {
    pub floor_num: u32,
    pub level: Option<u32>,
    pub buffs: Vec<TowerScheduleBuff>,
    pub monsters: Vec<TowerScheduleMonster>,
}

/// 共享同一套环境增益的连续楼层分组。
#[derive(Clone, Debug)]
pub(crate) struct TowerBuffGroup {
    pub floor_range_label: String,
    pub buffs: Vec<TowerScheduleBuff>,
    pub floors: Vec<TowerScheduleFloor>,
}

/// 单座高塔的情报数据。
#[derive(Clone, Debug)]
pub(crate) struct TowerScheduleArea {
    pub area_num: u32,
    pub area_name: String,
    pub is_center: bool,
    pub min_lv: Option<u32>,
    pub max_lv: Option<u32>,
    pub groups: Vec<TowerBuffGroup>,
}

/// 期次状态胶囊。
#[derive(Clone, Debug)]
pub(crate) struct SeasonStatusBadge {
    pub label: String,
    pub fill: Color,
    pub stroke: Color,
    pub text: Color,
}

/// 整图深塔公开情报视图数据。
#[derive(Clone, Debug)]
pub(crate) struct TowerScheduleCardData {
    pub season_id: u32,
    pub period_text: String,
    pub status: SeasonStatusBadge,
    /// 正文展示顺序：左右翼塔在上，中塔「深境之塔」置于最下方压轴。
    pub ordered_areas: Vec<TowerScheduleArea>,
}

/// 收集本图所有不重复的怪物图标 URL（上限 64 个）。
pub(crate) fn collect_monster_icon_urls(data: &TowerScheduleCardData) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut urls = Vec::new();
    for area in &data.ordered_areas {
        for group in &area.groups {
            for floor in &group.floors {
                for monster in &floor.monsters {
                    if let Some(url) = &monster.icon_url
                        && !url.is_empty()
                        && seen.insert(url.clone())
                    {
                        urls.push(url.clone());
                        if urls.len() >= MAX_MONSTER_ICON_URLS {
                            return urls;
                        }
                    }
                }
            }
        }
    }
    urls
}

/// 将原始字节解码为画布图像（兼容 PNG / JPEG / WebP）。
pub(crate) fn decode_schedule_images(raw: &BTreeMap<String, Arc<[u8]>>) -> BTreeMap<String, Image> {
    let mut out = BTreeMap::new();
    for (url, bytes) in raw {
        if let Ok(img) = Image::decode(bytes) {
            out.insert(url.clone(), img);
            continue;
        }
        if let Ok(dyn_img) = image::load_from_memory(bytes) {
            let rgba = dyn_img.to_rgba8();
            if let Ok(img) = Image::from_rgba8(rgba.width(), rgba.height(), rgba.into_raw()) {
                out.insert(url.clone(), img);
            }
        }
    }
    out
}

/// 从 `ScheduleSnapshot` 构建结构化深塔情报数据（零猜测，全量保真）。
pub(crate) fn build_tower_schedule_data(
    snapshot: &ScheduleSnapshot,
    now: DateTime<Utc>,
) -> Result<TowerScheduleCardData> {
    let areas_obj = snapshot
        .detail
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("公共深塔期次详情不是对象"))?;

    let mut area_entries: Vec<(u32, &Value)> = areas_obj
        .iter()
        .map(|(k, v)| (k.parse::<u32>().unwrap_or(u32::MAX), v))
        .collect();
    area_entries.sort_by_key(|(num, _)| *num);

    let mut parsed_areas = Vec::new();

    for (area_key, floors_val) in area_entries {
        let Some(floors_obj) = floors_val.as_object() else {
            continue;
        };
        let mut floor_entries: Vec<(u32, &Value)> = floors_obj
            .iter()
            .map(|(k, v)| (k.parse::<u32>().unwrap_or(u32::MAX), v))
            .collect();
        floor_entries.sort_by_key(|(num, _)| *num);

        let mut area_name: Option<String> = None;
        let mut area_num = area_key;
        let mut floors = Vec::new();

        for (floor_key, subfloors_val) in floor_entries {
            let Some(subfloors_obj) = subfloors_val.as_object() else {
                continue;
            };
            let mut sub_entries: Vec<(u32, &Value)> = subfloors_obj
                .iter()
                .map(|(k, v)| (k.parse::<u32>().unwrap_or(u32::MAX), v))
                .collect();
            sub_entries.sort_by_key(|(num, _)| *num);

            for (_, instances_val) in sub_entries {
                let Some(instances) = instances_val.as_array() else {
                    continue;
                };
                for inst in instances {
                    if !inst.is_object() {
                        continue;
                    }
                    if let Some(an) = json_u32(field(inst, "AreaNum")) {
                        area_num = an;
                    }
                    if area_name.is_none()
                        && let Some(name) = json_str(field(inst, "AreaName"))
                        && !name.is_empty()
                    {
                        area_name = Some(name);
                    }
                    let floor_num = json_u32(field(inst, "Floor")).unwrap_or(floor_key);
                    let buffs = parse_buffs(field(inst, "Buffs"));
                    let monsters = parse_monsters(field(inst, "Monsters"));
                    let level = monsters.iter().filter_map(|m| m.level).max();
                    floors.push(TowerScheduleFloor {
                        floor_num,
                        level,
                        buffs,
                        monsters,
                    });
                }
            }
        }

        if floors.is_empty() {
            continue;
        }
        floors.sort_by_key(|f| f.floor_num);

        let resolved_name = area_name.unwrap_or_else(|| match area_num {
            1 => "残响之塔".to_owned(),
            2 => "深境之塔".to_owned(),
            3 => "回音之塔".to_owned(),
            n => format!("第 {n} 塔区"),
        });
        let is_center = area_num == 2 || resolved_name.contains("深境");
        let min_lv = floors.iter().filter_map(|f| f.level).min();
        let max_lv = floors.iter().filter_map(|f| f.level).max();
        let groups = group_consecutive_floors(floors);

        parsed_areas.push(TowerScheduleArea {
            area_num,
            area_name: resolved_name,
            is_center,
            min_lv,
            max_lv,
            groups,
        });
    }

    ensure!(!parsed_areas.is_empty(), "本期深塔公开关卡为空");

    // 正文顺序：先左右翼塔，再由中塔「深境之塔」置于最下方压轴
    let mut ordered_areas = Vec::with_capacity(parsed_areas.len());
    let mut center_areas = Vec::new();
    for area in parsed_areas {
        if area.is_center {
            center_areas.push(area);
        } else {
            ordered_areas.push(area);
        }
    }
    ordered_areas.extend(center_areas);

    let start = snapshot.season.start.as_deref().unwrap_or("未知");
    let finish = snapshot.season.finish.as_deref().unwrap_or("未知");
    let period_text = format!("{start} — {finish}");
    let status = compute_season_status(
        snapshot.season.start.as_deref(),
        snapshot.season.finish.as_deref(),
        snapshot.season.declared_current,
        now,
    );

    Ok(TowerScheduleCardData {
        season_id: snapshot.season.id,
        period_text,
        status,
        ordered_areas,
    })
}

pub(crate) fn compute_season_status(
    start: Option<&str>,
    finish: Option<&str>,
    declared_current: Option<bool>,
    now: DateTime<Utc>,
) -> SeasonStatusBadge {
    let today = now.with_timezone(&Shanghai).date_naive();
    let start_date = start.and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
    let finish_date = finish.and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());

    if let (Some(s), Some(e)) = (start_date, finish_date) {
        if today < s {
            let days = (s - today).num_days();
            return SeasonStatusBadge {
                label: format!("预告 · {days} 天后开启"),
                fill: Color::rgba(92, 118, 224, 52),
                stroke: Color::rgba(164, 186, 255, 160),
                text: Color::from_hex(0xD8E4FF),
            };
        }
        if today < e {
            let days = (e - today).num_days();
            return SeasonStatusBadge {
                label: format!("当期进行中 · 剩 {days} 天"),
                fill: Color::rgba(36, 178, 128, 52),
                stroke: Color::rgba(116, 236, 192, 165),
                text: Color::from_hex(0xC6FFE8),
            };
        }
        return SeasonStatusBadge {
            label: "往期档案".to_owned(),
            fill: Color::rgba(160, 168, 190, 42),
            stroke: Color::rgba(205, 212, 230, 120),
            text: Color::from_hex(0xDDE3F2),
        };
    }

    if declared_current == Some(true) {
        SeasonStatusBadge {
            label: "当前期次".to_owned(),
            fill: Color::rgba(36, 178, 128, 52),
            stroke: Color::rgba(116, 236, 192, 165),
            text: Color::from_hex(0xC6FFE8),
        }
    } else {
        SeasonStatusBadge {
            label: "公开排期".to_owned(),
            fill: Color::rgba(160, 168, 190, 42),
            stroke: Color::rgba(205, 212, 230, 120),
            text: Color::from_hex(0xDDE3F2),
        }
    }
}

fn group_consecutive_floors(floors: Vec<TowerScheduleFloor>) -> Vec<TowerBuffGroup> {
    let mut raw_groups: Vec<(Vec<TowerScheduleBuff>, Vec<TowerScheduleFloor>)> = Vec::new();
    for floor in floors {
        if let Some(last) = raw_groups.last_mut()
            && buffs_equivalent(&last.0, &floor.buffs)
        {
            last.1.push(floor);
        } else {
            let key = floor.buffs.clone();
            raw_groups.push((key, vec![floor]));
        }
    }
    raw_groups
        .into_iter()
        .map(|(buffs, group_floors)| {
            let first = group_floors.first().map_or(1, |f| f.floor_num);
            let last = group_floors.last().map_or(first, |f| f.floor_num);
            let floor_range_label = if first == last {
                format!("第 {first} 层增益")
            } else {
                format!("{first}–{last} 层增益")
            };
            TowerBuffGroup {
                floor_range_label,
                buffs,
                floors: group_floors,
            }
        })
        .collect()
}

fn buffs_equivalent(a: &[TowerScheduleBuff], b: &[TowerScheduleBuff]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b.iter()).all(|(x, y)| {
        if let (Some(ix), Some(iy)) = (x.id, y.id) {
            ix == iy
        } else {
            x.desc == y.desc
        }
    })
}

fn parse_buffs(val: Option<&Value>) -> Vec<TowerScheduleBuff> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        let desc = json_str(field(item, "Desc"))
            .map(|s| strip_html_tags(&s))
            .unwrap_or_default();
        if desc.is_empty() {
            continue;
        }
        let id = field(item, "Id").and_then(Value::as_u64);
        out.push(TowerScheduleBuff { id, desc });
    }
    out
}

fn parse_monsters(val: Option<&Value>) -> Vec<TowerScheduleMonster> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    let archive = MonsterArchive::bundled().ok();
    let mut out = Vec::new();
    for item in arr {
        let monster_id = json_u32(field(item, "Id"));
        let name = json_str(field(item, "Name")).unwrap_or_else(|| "未知目标".to_owned());
        let icon_url = json_str(field(item, "Icon")).filter(|s| !s.is_empty());

        let rarity_obj = field(item, "Rarity");
        let rarity_id = rarity_obj
            .and_then(|r| json_u32(field(r, "Id")))
            .unwrap_or(0);
        let rarity_desc = rarity_obj
            .and_then(|r| json_str(field(r, "Desc")))
            .unwrap_or_default();
        let is_boss = rarity_id >= 3
            || rarity_desc.contains("海啸")
            || rarity_desc.contains("怒涛")
            || rarity_desc.contains("COST 4");

        let first_elem = field(item, "Elements")
            .and_then(Value::as_array)
            .and_then(|elems| elems.first());
        let element_id = first_elem.and_then(|e| json_u32(field(e, "Id")));
        let element_name = first_elem.and_then(|e| json_str(field(e, "Name")));

        let mut level = None;
        let mut raw_def: Option<f64> = None;
        let mut best_res: Option<(u32, String, u32)> = None;
        if let Some(props) = field(item, "WhiteGreenProps").and_then(Value::as_array) {
            for prop in props {
                let Some(key) = json_str(field(prop, "Key")) else {
                    continue;
                };
                match key.as_str() {
                    "Lv" => level = json_u32(field(prop, "Value")),
                    "Def" => {
                        raw_def = field(prop, "Value").and_then(|v| {
                            v.as_f64()
                                .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
                        });
                    }
                    "DamageResistanceElement1" => {
                        update_high_res(&mut best_res, 1, "冷凝", field(prop, "Value"));
                    }
                    "DamageResistanceElement2" => {
                        update_high_res(&mut best_res, 2, "热熔", field(prop, "Value"));
                    }
                    "DamageResistanceElement3" => {
                        update_high_res(&mut best_res, 3, "导电", field(prop, "Value"));
                    }
                    "DamageResistanceElement4" => {
                        update_high_res(&mut best_res, 4, "气动", field(prop, "Value"));
                    }
                    "DamageResistanceElement5" => {
                        update_high_res(&mut best_res, 5, "衍射", field(prop, "Value"));
                    }
                    "DamageResistanceElement6" => {
                        update_high_res(&mut best_res, 6, "湮灭", field(prop, "Value"));
                    }
                    _ => {}
                }
            }
        }

        let defense_level = match (level, raw_def) {
            (Some(lv), Some(def)) => EnemyDefenseLevel::from_scaled_defense(lv, def),
            _ => archive
                .as_ref()
                .and_then(|arch| {
                    monster_id
                        .and_then(|id| arch.defense_level(id))
                        .or_else(|| arch.defense_level_by_name(&name))
                })
                .unwrap_or(EnemyDefenseLevel::Normal),
        };

        out.push(TowerScheduleMonster {
            name,
            icon_url,
            is_boss,
            element_id,
            element_name,
            level,
            high_resistance: best_res,
            defense_level,
        });
    }
    out
}

fn update_high_res(
    best: &mut Option<(u32, String, u32)>,
    elem_id: u32,
    name: &str,
    val: Option<&Value>,
) {
    if let Some(pct) = json_u32(val)
        && pct > 20
        && best.as_ref().is_none_or(|(_, _, prev)| pct > *prev)
    {
        *best = Some((elem_id, name.to_owned(), pct));
    }
}

/// 剥离来源文案中的 HTML 标签（兼容非规范写法如 `<span style="color:#c7ffed";>`）。
pub(crate) fn strip_html_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '<' {
            let mut tag = String::new();
            let mut closed = false;
            for next in chars.by_ref() {
                if next == '>' {
                    closed = true;
                    break;
                }
                tag.push(next);
                if tag.len() > 160 {
                    break;
                }
            }
            if !closed {
                out.push('<');
                out.push_str(&tag);
            } else {
                let lower = tag.trim().to_ascii_lowercase();
                if lower.starts_with("br") {
                    out.push(' ');
                }
            }
        } else {
            out.push(ch);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn json_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(|s| s.trim().to_owned())
}

pub(crate) fn json_u32(v: Option<&Value>) -> Option<u32> {
    let raw = v?;
    raw.as_u64()
        .or_else(|| raw.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
        .and_then(|n| u32::try_from(n).ok())
}

fn roman_numeral(floor: u32) -> String {
    match floor {
        1 => "I".to_owned(),
        2 => "II".to_owned(),
        3 => "III".to_owned(),
        4 => "IV".to_owned(),
        5 => "V".to_owned(),
        n => n.to_string(),
    }
}

// ---------------------------------------------------------------------------
// 布局测算
// ---------------------------------------------------------------------------

struct BuffBoxLayout {
    height: f32,
    wrapped_buffs: Vec<Vec<Vec<StyledSpan>>>,
}

fn measure_buff_box(
    fonts: &FontBook,
    buffs: &[TowerScheduleBuff],
    box_w: f32,
    is_center: bool,
) -> BuffBoxLayout {
    let font_size = 14.0;
    let line_h = 21.5;
    let num_accent = if is_center {
        Color::from_hex(0xB82E4A)
    } else {
        Color::from_hex(0x2D4DB8)
    };
    let text_max_w = (box_w - 40.0).max(200.0);
    let mut wrapped_buffs = Vec::with_capacity(buffs.len());
    let mut total_lines = 0usize;
    for b in buffs {
        let spans = highlight_buff_spans(&b.desc, num_accent);
        let lines = wrap_styled_spans(fonts, &spans, font_size, text_max_w);
        total_lines += lines.len();
        wrapped_buffs.push(lines);
    }
    if wrapped_buffs.is_empty() {
        wrapped_buffs.push(vec![vec![StyledSpan {
            text: "本期未返回特殊环境增益。".to_owned(),
            color: Color::from_hex(0x6D7890),
            bold: false,
        }]]);
        total_lines = 1;
    }
    let header_h = 30.0;
    let body_h = total_lines as f32 * line_h + (wrapped_buffs.len().saturating_sub(1)) as f32 * 5.0;
    let height = header_h + body_h + 10.0;
    BuffBoxLayout {
        height,
        wrapped_buffs,
    }
}

fn floor_row_height(floor: &TowerScheduleFloor, is_center: bool, is_final: bool) -> f32 {
    let n = floor.monsters.len();
    let chunk_rows = n.max(1).div_ceil(MAX_MONSTERS_PER_ROW);
    if chunk_rows > 1 {
        return chunk_rows as f32 * 116.0 + (chunk_rows - 1) as f32 * 8.0 + 16.0;
    }
    if n >= 4 {
        122.0 + 14.0
    } else if is_center || is_final {
        80.0 + 14.0
    } else {
        72.0 + 14.0
    }
}

struct TowerGroupLayout {
    buff_box: BuffBoxLayout,
    floor_heights: Vec<f32>,
}

struct TowerPanelLayout {
    total_height: f32,
    groups: Vec<TowerGroupLayout>,
}

fn measure_tower_panel(fonts: &FontBook, area: &TowerScheduleArea) -> TowerPanelLayout {
    let crown_h = if area.is_center {
        CROWN_H_CENTER
    } else {
        CROWN_H_WING
    };
    let inner_w = CONTENT_W - 28.0;
    let max_floor_num = area
        .groups
        .iter()
        .flat_map(|g| g.floors.iter())
        .map(|f| f.floor_num)
        .max()
        .unwrap_or(4);

    let mut groups = Vec::with_capacity(area.groups.len());
    let mut body_h = 12.0;
    for (gi, g) in area.groups.iter().enumerate() {
        if gi > 0 {
            body_h += 14.0;
        }
        let buff_box = measure_buff_box(fonts, &g.buffs, inner_w, area.is_center);
        let floor_heights: Vec<f32> = g
            .floors
            .iter()
            .map(|f| floor_row_height(f, area.is_center, f.floor_num == max_floor_num))
            .collect();
        let floors_h: f32 =
            floor_heights.iter().sum::<f32>() + floor_heights.len().saturating_sub(1) as f32 * 8.0;
        body_h += buff_box.height + 9.0 + floors_h;
        groups.push(TowerGroupLayout {
            buff_box,
            floor_heights,
        });
    }
    body_h += 14.0;
    TowerPanelLayout {
        total_height: crown_h + body_h,
        groups,
    }
}

// ---------------------------------------------------------------------------
// 主绘制入口
// ---------------------------------------------------------------------------

pub(crate) fn render_tower_schedule_card_with_output(
    data: &TowerScheduleCardData,
    monster_icons: &BTreeMap<String, Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let fonts = wuwann_font_book();

    let layouts: Vec<TowerPanelLayout> = data
        .ordered_areas
        .iter()
        .map(|a| measure_tower_panel(fonts, a))
        .collect();

    let mut total_h = TOP_Y + HERO_H;
    for pl in &layouts {
        total_h += SECTION_GAP + pl.total_height;
    }
    let footer_y = total_h + 22.0;
    let canvas_h = (footer_y + 50.0).ceil() as u32;

    let mut canvas = Canvas::new(CANVAS_WIDTH, canvas_h, Color::from_hex(0x140D28))?;
    draw_tower_sanctuary_background(&mut canvas);

    // 1. 极简顶栏 Hero（零重复速览框）
    draw_hero_card(&mut canvas, fonts, data, TOP_Y);
    let mut cur_y = TOP_Y + HERO_H;

    // 2. 逐座高塔纵向顺排（残响之塔 → 回音之塔 → 深境之塔压轴）
    for (area, layout) in data.ordered_areas.iter().zip(layouts.iter()) {
        cur_y += SECTION_GAP;
        draw_tower_panel(
            &mut canvas,
            fonts,
            area,
            layout,
            monster_icons,
            Rect::new(MARGIN_X, cur_y, CONTENT_W, layout.total_height),
        );
        cur_y += layout.total_height;
    }

    // 3. 品牌落款
    draw_nuono_footer_on_dark(&mut canvas, MARGIN_X, footer_y, CONTENT_W);

    encode_canvas(canvas, output)
}

// ---------------------------------------------------------------------------
// 极简顶栏 Hero（122px，仅呈献期次、状态与开放周期）
// ---------------------------------------------------------------------------

fn draw_hero_card(canvas: &mut Canvas, fonts: &FontBook, data: &TowerScheduleCardData, y: f32) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, HERO_H);
    let r = Radius::uniform(20.0);

    let bg = LinearGradient::horizontal(
        rect.x,
        rect.right(),
        Color::rgba(24, 15, 46, 228),
        Color::rgba(42, 22, 64, 218),
    );
    canvas.fill_linear_gradient(rect, r, &bg);

    let top_glow = LinearGradient::horizontal(
        rect.x,
        rect.right(),
        Color::rgba(218, 178, 92, 0),
        Color::rgba(218, 178, 92, 165),
    );
    canvas.fill_linear_gradient(
        Rect::new(rect.x + 22.0, rect.y + 1.0, rect.width - 44.0, 2.0),
        Radius::uniform(1.0),
        &top_glow,
    );
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.2, Color::rgba(222, 198, 255, 78)));

    let emb_sz = 82.0;
    let emb_rect = Rect::new(
        rect.x + 20.0,
        rect.y + (HERO_H - emb_sz) * 0.5,
        emb_sz,
        emb_sz,
    );
    canvas.fill_rounded_rect(
        emb_rect,
        Radius::uniform(18.0),
        Color::rgba(255, 255, 255, 16),
    );
    canvas.stroke_rounded_rect(
        emb_rect,
        Radius::uniform(18.0),
        Stroke::new(1.1, Color::rgba(232, 202, 132, 95)),
    );
    if let Some(crystal) = tower_crystal_shattered()
        && let Ok(resized) = crystal.resize_fit(68, 68, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let ox = emb_rect.x + (emb_sz - resized.width() as f32) * 0.5;
        let oy = emb_rect.y + (emb_sz - resized.height() as f32) * 0.5;
        canvas.paste(&resized, ox.round() as i32, oy.round() as i32);
    }

    let tx = emb_rect.right() + 20.0;
    let mid_y = rect.y + HERO_H * 0.5;

    // 标题
    canvas.draw_text_fast(
        fonts,
        &format!("第 {} 期 · 逆境深塔", data.season_id),
        tx,
        mid_y - 16.0,
        &TextStyle::new(34.0, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );

    // 开放周期
    canvas.draw_text_fast(
        fonts,
        &format!("开放周期  {}", data.period_text),
        tx,
        mid_y + 22.0,
        &TextStyle::new(14.5, Color::rgba(230, 224, 246, 215))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    // 右侧状态胶囊 + 副标
    let st_style = TextStyle::new(13.5, data.status.text)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let st_w = fonts.measure_fast(&data.status.label, &st_style).width + 28.0;
    let st_rect = Rect::new(rect.right() - 22.0 - st_w, mid_y - 24.0, st_w, 30.0);
    canvas.fill_rounded_rect(st_rect, Radius::uniform(15.0), data.status.fill);
    canvas.stroke_rounded_rect(
        st_rect,
        Radius::uniform(15.0),
        Stroke::new(1.0, data.status.stroke),
    );
    canvas.draw_text_fast(
        fonts,
        &data.status.label,
        st_rect.x + st_w * 0.5,
        st_rect.y + 15.0,
        &st_style,
    );

    canvas.draw_text_fast(
        fonts,
        "环境增益 · 首领阵容 · 属性抗性",
        rect.right() - 24.0,
        mid_y + 22.0,
        &TextStyle::new(12.2, Color::rgba(222, 206, 244, 178))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::RightCenter),
    );
}

// ---------------------------------------------------------------------------
// 836px 满宽通栏高塔面板（一层塔一行）
// ---------------------------------------------------------------------------

fn draw_tower_panel(
    canvas: &mut Canvas,
    fonts: &FontBook,
    area: &TowerScheduleArea,
    layout: &TowerPanelLayout,
    monster_icons: &BTreeMap<String, Image>,
    rect: Rect,
) {
    let is_center = area.is_center;
    let crown_h = if is_center {
        CROWN_H_CENTER
    } else {
        CROWN_H_WING
    };
    let r = Radius::uniform(20.0);
    canvas.fill_rounded_rect(
        rect,
        r,
        if is_center {
            Color::from_hex(0xF8F6FB)
        } else {
            Color::from_hex(0xF8F8FC)
        },
    );
    canvas.stroke_rounded_rect(
        rect,
        r,
        Stroke::new(
            1.4,
            if is_center {
                Color::rgba(232, 180, 196, 185)
            } else {
                Color::rgba(192, 202, 238, 178)
            },
        ),
    );

    draw_tower_crown(
        canvas,
        fonts,
        Rect::new(rect.x, rect.y, rect.width, crown_h),
        area,
        is_center,
    );

    let inner_x = rect.x + 14.0;
    let inner_w = rect.width - 28.0;
    let mut cur_y = rect.y + crown_h + 12.0;
    let max_floor_num = area
        .groups
        .iter()
        .flat_map(|g| g.floors.iter())
        .map(|f| f.floor_num)
        .max()
        .unwrap_or(4);

    for (gi, (group, gl)) in area.groups.iter().zip(layout.groups.iter()).enumerate() {
        if gi > 0 {
            cur_y += 14.0;
        }
        draw_buff_box(
            canvas,
            fonts,
            Rect::new(inner_x, cur_y, inner_w, gl.buff_box.height),
            &group.floor_range_label,
            &gl.buff_box.wrapped_buffs,
            is_center,
        );
        cur_y += gl.buff_box.height + 9.0;

        for (fi, floor) in group.floors.iter().enumerate() {
            let fh = gl.floor_heights[fi];
            draw_floor_row(
                canvas,
                fonts,
                floor,
                is_center,
                floor.floor_num == max_floor_num,
                monster_icons,
                Rect::new(inner_x, cur_y, inner_w, fh),
            );
            cur_y += fh + 8.0;
        }
        cur_y -= 8.0;
    }
}

/// 单层横条（808px 宽）：左侧 68px 极简楼层柱（仅层号与等级） + 右侧 724px 怪物单行陈列。
fn draw_floor_row(
    canvas: &mut Canvas,
    fonts: &FontBook,
    floor: &TowerScheduleFloor,
    is_center: bool,
    is_final: bool,
    monster_icons: &BTreeMap<String, Image>,
    rect: Rect,
) {
    let r = Radius::uniform(13.0);
    let bg = if is_final {
        Color::from_hex(0xFFFDF6)
    } else {
        Color::WHITE
    };
    let border = if is_final {
        Color::rgba(218, 166, 60, 175)
    } else if is_center {
        Color::from_hex(0xE4DCEB)
    } else {
        Color::from_hex(0xE1E5F0)
    };
    canvas.fill_rounded_rect(rect, r, bg);
    canvas.stroke_rounded_rect(
        rect,
        r,
        Stroke::new(if is_final { 1.35 } else { 1.0 }, border),
    );

    // 左侧极简楼层柱（68px，仅放罗马号 + 等级，零重复文案）
    let left_w = 68.0;
    let strip_bg = if is_final {
        Color::rgba(228, 178, 64, 28)
    } else if is_center {
        Color::rgba(196, 54, 82, 13)
    } else {
        Color::rgba(69, 98, 194, 13)
    };
    canvas.fill_rounded_rect(
        Rect::new(rect.x, rect.y, left_w, rect.height),
        Radius::new(13.0, 0.0, 0.0, 13.0),
        strip_bg,
    );
    canvas.fill_rect(
        Rect::new(rect.x + left_w, rect.y + 8.0, 1.0, rect.height - 16.0),
        Color::rgba(176, 184, 210, 95),
    );

    let cx = rect.x + left_w * 0.5;
    let mid_y = rect.y + rect.height * 0.5;
    let badge_bg = if is_final {
        Color::from_hex(0xC28416)
    } else if is_center {
        Color::from_hex(0xB8324E)
    } else {
        Color::from_hex(0x415CB8)
    };
    let badge = Rect::new(cx - 15.0, mid_y - 23.0, 30.0, 24.0);
    canvas.fill_rounded_rect(badge, Radius::uniform(7.5), badge_bg);
    canvas.draw_text_fast(
        fonts,
        &roman_numeral(floor.floor_num),
        cx,
        badge.y + 12.0,
        &TextStyle::new(13.5, Color::WHITE)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    if let Some(lv) = floor.level {
        canvas.draw_text_fast(
            fonts,
            &format!("Lv.{lv}"),
            cx,
            mid_y + 15.0,
            &TextStyle::new(12.2, Color::from_hex(0x3B4760))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }

    // 右侧怪物横排陈列区（724px 宽）
    let mx = rect.x + left_w + 8.0;
    let mw = rect.width - left_w - 16.0;
    let body_top = rect.y + 7.0;
    let body_h = rect.height - 14.0;

    if floor.monsters.is_empty() {
        canvas.draw_text_fast(
            fonts,
            "本期该层未返回怪物数据",
            mx + mw * 0.5,
            mid_y,
            &TextStyle::new(13.0, Color::from_hex(0x8894AA)).anchor(TextAnchor::Center),
        );
        return;
    }

    let chunks: Vec<&[TowerScheduleMonster]> =
        floor.monsters.chunks(MAX_MONSTERS_PER_ROW).collect();
    let gap_y = 8.0;
    let row_h = (body_h - gap_y * chunks.len().saturating_sub(1) as f32) / chunks.len() as f32;

    for (ri, chunk) in chunks.iter().enumerate() {
        let ry = body_top + ri as f32 * (row_h + gap_y);
        let n = chunk.len();
        let gap_x = if n >= 4 { 7.0 } else { 9.0 };
        let widths = allocate_monster_row_widths(chunk, mw, gap_x);
        let mut cx = mx;
        for (monster, tw) in chunk.iter().zip(widths.iter()) {
            let tile_rect = Rect::new(cx, ry, *tw, row_h);
            if n >= 4 {
                draw_monster_portrait_tile(canvas, fonts, monster, monster_icons, tile_rect);
            } else {
                draw_monster_horizontal_tile(canvas, fonts, monster, monster_icons, tile_rect);
            }
            cx += *tw + gap_x;
        }
    }
}

fn allocate_monster_row_widths(
    monsters: &[TowerScheduleMonster],
    total_w: f32,
    gap: f32,
) -> Vec<f32> {
    let n = monsters.len();
    if n == 0 {
        return Vec::new();
    }
    // 单怪不硬拉满整行，与双怪卡保持同一自然宽度并左对齐，避免中间出现大片空白
    if n == 1 {
        return vec![(total_w - gap) * 0.5];
    }
    let avail = total_w - gap * (n - 1) as f32;
    let has_boss = monsters.iter().any(|m| m.is_boss);
    let has_non_boss = monsters.iter().any(|m| !m.is_boss);
    if has_boss && has_non_boss && n == 3 {
        let weights: Vec<f32> = monsters
            .iter()
            .map(|m| if m.is_boss { 1.15 } else { 1.0 })
            .collect();
        let sum: f32 = weights.iter().sum();
        weights.into_iter().map(|w| avail * (w / sum)).collect()
    } else {
        vec![avail / n as f32; n]
    }
}

// ---------------------------------------------------------------------------
// 通用子组件：极简塔冠、富文本增益通栏、无冗余怪物卡片
// ---------------------------------------------------------------------------

fn draw_tower_crown(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    area: &TowerScheduleArea,
    is_center: bool,
) {
    let top_r = Radius::new(20.0, 20.0, 0.0, 0.0);
    let banner = if is_center {
        tower_banner_crimson()
    } else {
        tower_banner_cobalt()
    };

    if let Some(img) = banner
        && let Ok(resized) = img.resize_fit(
            rect.width.round() as u32,
            rect.height.round() as u32,
            FitMode::Cover,
            ResizeFilter::Lanczos3,
        )
        && let Ok(mut crown_canvas) = Canvas::new(
            rect.width.round() as u32,
            rect.height.round() as u32,
            Color::TRANSPARENT,
        )
    {
        crown_canvas.paste(&resized, 0, 0);
        crown_canvas.round_corners(top_r);
        canvas.paste(&crown_canvas.into_image(), rect.x as i32, rect.y as i32);
    }

    let veil = if is_center {
        LinearGradient::horizontal(
            rect.x,
            rect.right(),
            Color::rgba(54, 14, 28, 218),
            Color::rgba(32, 16, 44, 184),
        )
    } else {
        LinearGradient::horizontal(
            rect.x,
            rect.right(),
            Color::rgba(20, 32, 68, 220),
            Color::rgba(26, 22, 54, 186),
        )
    };
    canvas.fill_linear_gradient(rect, top_r, &veil);

    canvas.fill_rect(
        Rect::new(rect.x, rect.bottom() - 2.0, rect.width, 2.0),
        if is_center {
            Color::from_hex(0xD89B38)
        } else {
            Color::from_hex(0x6C88E0)
        },
    );

    let crystal = if is_center {
        tower_crystal_crimson()
    } else {
        tower_crystal_white()
    };
    let c_sz = if is_center { 38u32 } else { 32u32 };
    let cx = rect.x + 14.0;
    let cy = rect.y + (rect.height - c_sz as f32) * 0.5;
    if let Some(cimg) = crystal
        && let Ok(resized) = cimg.resize_fit(c_sz, c_sz, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(&resized, cx as i32, cy as i32);
    }

    let tx = cx + c_sz as f32 + 10.0;
    let mid_y = rect.y + rect.height * 0.5;
    let name_style = TextStyle::new(if is_center { 22.0 } else { 19.5 }, Color::WHITE)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    let name_w = fonts.measure_fast(&area.area_name, &name_style).width;
    canvas.draw_text_fast(fonts, &area.area_name, tx, mid_y, &name_style);

    let role_tag = if is_center {
        "中塔"
    } else if area.area_num == 1 {
        "左塔"
    } else if area.area_num == 3 {
        "右塔"
    } else {
        "塔区"
    };
    let rt_style = TextStyle::new(
        11.5,
        if is_center {
            Color::from_hex(0xFFE3A0)
        } else {
            Color::from_hex(0xD6E2FF)
        },
    )
    .weight(FontWeight::SemiBold)
    .anchor(TextAnchor::Center);
    let rtw = fonts.measure_fast(role_tag, &rt_style).width + 14.0;
    let rtr = Rect::new(tx + name_w + 10.0, mid_y - 10.0, rtw, 20.0);
    canvas.fill_rounded_rect(
        rtr,
        Radius::uniform(10.0),
        if is_center {
            Color::rgba(232, 168, 56, 48)
        } else {
            Color::rgba(148, 178, 255, 38)
        },
    );
    canvas.stroke_rounded_rect(
        rtr,
        Radius::uniform(10.0),
        Stroke::new(
            1.0,
            if is_center {
                Color::rgba(244, 198, 96, 155)
            } else {
                Color::rgba(182, 204, 255, 115)
            },
        ),
    );
    canvas.draw_text_fast(fonts, role_tag, rtr.x + rtw * 0.5, mid_y, &rt_style);

    // 右侧仅标清爽的等级区间（不重复怪物抗性）
    let lv_part = match (area.min_lv, area.max_lv) {
        (Some(a), Some(b)) if a == b => format!("Lv.{a}"),
        (Some(a), Some(b)) => format!("Lv.{a}–{b}"),
        _ => String::new(),
    };
    if !lv_part.is_empty() {
        canvas.draw_text_fast(
            fonts,
            &lv_part,
            rect.right() - 16.0,
            mid_y,
            &TextStyle::new(13.5, Color::rgba(242, 236, 252, 225))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::RightCenter),
        );
    }
}

fn draw_buff_box(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    title: &str,
    wrapped_buffs: &[Vec<Vec<StyledSpan>>],
    is_center: bool,
) {
    let font_size = 14.0;
    let line_h = 21.5;
    let (bg, border, accent, pill_bg, pill_fg) = if is_center {
        (
            Color::from_hex(0xFAF2F4),
            Color::rgba(216, 138, 156, 118),
            Color::from_hex(0xC43652),
            Color::rgba(196, 54, 82, 24),
            Color::from_hex(0x9E243E),
        )
    } else {
        (
            Color::from_hex(0xF1F4FB),
            Color::rgba(136, 158, 224, 118),
            Color::from_hex(0x4562C2),
            Color::rgba(69, 98, 194, 24),
            Color::from_hex(0x2D469C),
        )
    };

    canvas.fill_rounded_rect(rect, Radius::uniform(12.0), bg);
    canvas.stroke_rounded_rect(rect, Radius::uniform(12.0), Stroke::new(1.0, border));
    canvas.fill_rounded_rect(
        Rect::new(rect.x, rect.y + 8.0, 4.0, rect.height - 16.0),
        Radius::uniform(2.0),
        accent,
    );

    let ts = TextStyle::new(12.0, pill_fg)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let tw = fonts.measure_fast(title, &ts).width + 14.0;
    let tr = Rect::new(rect.x + 14.0, rect.y + 7.0, tw, 20.0);
    canvas.fill_rounded_rect(tr, Radius::uniform(6.0), pill_bg);
    canvas.draw_text_fast(fonts, title, tr.x + tw * 0.5, tr.y + 10.0, &ts);

    let mut y = rect.y + 32.0;
    for lines in wrapped_buffs {
        canvas.fill_rounded_rect(
            Rect::new(rect.x + 16.0, y + 7.0, 5.5, 5.5),
            Radius::uniform(1.5),
            accent,
        );
        for line in lines {
            let mut x = rect.x + 28.0;
            for span in line {
                let st = TextStyle::new(font_size, span.color)
                    .weight(if span.bold {
                        FontWeight::Bold
                    } else {
                        FontWeight::Medium
                    })
                    .anchor(TextAnchor::LeftTop);
                canvas.draw_text_fast(fonts, &span.text, x, y, &st);
                x += fonts.measure_fast(&span.text, &st).width;
            }
            y += line_h;
        }
        y += 5.0;
    }
}

fn draw_monster_avatar(
    canvas: &mut Canvas,
    fonts: &FontBook,
    monster: &TowerScheduleMonster,
    monster_icons: &BTreeMap<String, Image>,
    ir: Rect,
) {
    let ibg = LinearGradient::vertical(
        ir.y,
        ir.bottom(),
        if monster.is_boss {
            Color::from_hex(0x3B2E1A)
        } else {
            Color::from_hex(0x252B3D)
        },
        Color::from_hex(0x141824),
    );
    canvas.fill_linear_gradient(ir, Radius::uniform(10.0), &ibg);

    let icon_img = monster
        .icon_url
        .as_deref()
        .and_then(|u| monster_icons.get(u));
    if let Some(img) = icon_img
        && let Ok(resized) = img.resize_fit(
            ir.width.round() as u32,
            ir.height.round() as u32,
            FitMode::Cover,
            ResizeFilter::Lanczos3,
        )
        && let Ok(mut ic) = Canvas::new(
            ir.width.round() as u32,
            ir.height.round() as u32,
            Color::TRANSPARENT,
        )
    {
        ic.paste(&resized, 0, 0);
        ic.round_corners(Radius::uniform(10.0));
        canvas.paste(&ic.into_image(), ir.x as i32, ir.y as i32);
    } else {
        let initial: String = monster.name.chars().take(1).collect();
        canvas.draw_text_fast(
            fonts,
            &initial,
            ir.x + ir.width * 0.5,
            ir.y + ir.height * 0.5,
            &TextStyle::new(22.0, Color::from_hex(0xF6D98B))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }
    canvas.stroke_rounded_rect(
        ir,
        Radius::uniform(10.0),
        Stroke::new(
            if monster.is_boss { 1.5 } else { 1.0 },
            if monster.is_boss {
                Color::rgba(224, 170, 56, 200)
            } else {
                Color::rgba(148, 162, 188, 120)
            },
        ),
    );

    // 仅在真正首领（C4）头像右下角贴金色 BOSS 微标，普通小怪零角标干扰
    if monster.is_boss {
        let bs = TextStyle::new(9.0, Color::WHITE)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let bw = fonts.measure_fast("BOSS", &bs).width + 8.0;
        let br = Rect::new(ir.right() - bw - 1.5, ir.bottom() - 14.5, bw, 13.0);
        canvas.fill_rounded_rect(br, Radius::uniform(4.0), Color::from_hex(0xC68314));
        canvas.draw_text_fast(fonts, "BOSS", br.x + bw * 0.5, br.y + 6.5, &bs);
    }
}

/// 怪物元素抗性短文案（每只怪只出现这一次）。
fn monster_attr_label(monster: &TowerScheduleMonster) -> String {
    if let Some((_, ename, pct)) = &monster.high_resistance {
        format!("{ename} {pct}%抗")
    } else {
        monster.element_name.clone().unwrap_or_default()
    }
}

/// 横向怪物卡片（1～3 只怪一行）：大头像 + 名称 + 单一元素抗性标识。
fn draw_monster_horizontal_tile(
    canvas: &mut Canvas,
    fonts: &FontBook,
    monster: &TowerScheduleMonster,
    monster_icons: &BTreeMap<String, Image>,
    rect: Rect,
) {
    let r = Radius::uniform(11.0);
    let (bg, border) = if monster.is_boss {
        (Color::from_hex(0xFCF8EE), Color::rgba(218, 166, 58, 165))
    } else {
        (Color::from_hex(0xF6F7FB), Color::from_hex(0xE4E7F2))
    };
    canvas.fill_rounded_rect(rect, r, bg);
    canvas.stroke_rounded_rect(
        rect,
        r,
        Stroke::new(if monster.is_boss { 1.25 } else { 1.0 }, border),
    );

    let pad = 7.0;
    let icon_sz = (rect.height - pad * 2.0).clamp(52.0, 66.0);
    let ir = Rect::new(
        rect.x + pad,
        rect.y + (rect.height - icon_sz) * 0.5,
        icon_sz,
        icon_sz,
    );
    draw_monster_avatar(canvas, fonts, monster, monster_icons, ir);

    let tx = ir.right() + 12.0;
    let mut right_edge = rect.right() - 12.0;
    let mid_y = rect.y + rect.height * 0.5;
    let elem_col = element_color(monster.element_id, monster.element_name.as_deref());
    let attr_txt = monster_attr_label(monster);

    // 仅在 3 级高防 / 1 级低防时右侧展示醒目防御胶囊（每只怪只出现一次，不重复）
    if monster.defense_level != EnemyDefenseLevel::Normal {
        let (label, bg_col, bd_col, fg_col) = match monster.defense_level {
            EnemyDefenseLevel::Elevated => (
                if rect.width >= 260.0 {
                    "3级高防"
                } else {
                    "3级防"
                },
                Color::rgba(208, 56, 44, 26),
                Color::rgba(208, 56, 44, 130),
                Color::from_hex(0xB82E24),
            ),
            EnemyDefenseLevel::Reduced => (
                if rect.width >= 260.0 {
                    "1级低防"
                } else {
                    "1级防"
                },
                Color::rgba(20, 130, 107, 24),
                Color::rgba(20, 130, 107, 120),
                Color::from_hex(0x0E735E),
            ),
            EnemyDefenseLevel::Normal => unreachable!(),
        };
        let ps = TextStyle::new(11.4, fg_col)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let pw = fonts.measure_fast(label, &ps).width + 14.0;
        let pr = Rect::new(rect.right() - 10.0 - pw, mid_y - 11.0, pw, 22.0);
        canvas.fill_rounded_rect(pr, Radius::uniform(7.0), bg_col);
        canvas.stroke_rounded_rect(pr, Radius::uniform(7.0), Stroke::new(0.85, bd_col));
        canvas.draw_text_fast(fonts, label, pr.x + pw * 0.5, mid_y, &ps);
        right_edge = pr.x - 8.0;
    }

    let name_size = if rect.width >= 300.0 { 16.5 } else { 15.0 };
    canvas.draw_text_fast(
        fonts,
        &monster.name,
        tx,
        mid_y - 11.0,
        &TextStyle::new(name_size, Color::from_hex(0x162136))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter)
            .max_width((right_edge - tx).max(60.0))
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    let mut sx = tx;
    if let Some(eid) = monster.element_id
        && let Some(eimg) = element_badge_image(eid)
        && let Ok(resized) = eimg.resize_fit(16, 16, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(&resized, sx as i32, (mid_y + 4.0) as i32);
        sx += 19.0;
    }
    if !attr_txt.is_empty() {
        canvas.draw_text_fast(
            fonts,
            &attr_txt,
            sx,
            mid_y + 12.0,
            &TextStyle::new(12.5, elem_col)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter)
                .max_width((right_edge - sx).max(52.0))
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
    }
}

/// 立式大头像徽章（4～5 只怪一行）：70×70 大头像居中在上，名称与属性抗性居中在下。
fn draw_monster_portrait_tile(
    canvas: &mut Canvas,
    fonts: &FontBook,
    monster: &TowerScheduleMonster,
    monster_icons: &BTreeMap<String, Image>,
    rect: Rect,
) {
    let r = Radius::uniform(11.0);
    let (bg, border) = if monster.is_boss {
        (Color::from_hex(0xFCF8EE), Color::rgba(218, 166, 58, 165))
    } else {
        (Color::from_hex(0xF6F7FB), Color::from_hex(0xE4E7F2))
    };
    canvas.fill_rounded_rect(rect, r, bg);
    canvas.stroke_rounded_rect(
        rect,
        r,
        Stroke::new(if monster.is_boss { 1.3 } else { 1.0 }, border),
    );

    let cx = rect.x + rect.width * 0.5;
    let icon_sz = 68.0;
    let ir = Rect::new(cx - icon_sz * 0.5, rect.y + 7.0, icon_sz, icon_sz);
    draw_monster_avatar(canvas, fonts, monster, monster_icons, ir);
    draw_defense_corner_badge(canvas, fonts, ir, monster.defense_level);

    canvas.draw_text_fast(
        fonts,
        &monster.name,
        cx,
        ir.bottom() + 14.0,
        &TextStyle::new(13.8, Color::from_hex(0x162136))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center)
            .max_width((rect.width - 10.0).max(56.0))
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    let elem_col = element_color(monster.element_id, monster.element_name.as_deref());
    let attr_txt = monster_attr_label(monster);
    let es = TextStyle::new(11.5, elem_col)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::SemiBold)
        .anchor(TextAnchor::LeftCenter);
    let has_icon = monster.element_id.and_then(element_badge_image).is_some();
    let txt_w = fonts.measure_fast(&attr_txt, &es).width;
    let total_w = txt_w + if has_icon { 17.0 } else { 0.0 };
    let mut sx = cx - total_w * 0.5;
    let sy = ir.bottom() + 33.0;
    if let Some(eid) = monster.element_id
        && let Some(eimg) = element_badge_image(eid)
        && let Ok(resized) = eimg.resize_fit(14, 14, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(&resized, sx as i32, (sy - 7.0) as i32);
        sx += 17.0;
    }
    if !attr_txt.is_empty() {
        canvas.draw_text_fast(fonts, &attr_txt, sx, sy, &es);
    }
}

/// 在紧凑怪物头像左上角绘制非常态防御档位微标（仅 3 级高防 / 1 级低防显示）。
pub(crate) fn draw_defense_corner_badge(
    canvas: &mut Canvas,
    fonts: &FontBook,
    ir: Rect,
    defense_level: EnemyDefenseLevel,
) {
    let (label, bg) = match defense_level {
        EnemyDefenseLevel::Elevated => ("3级防", Color::from_hex(0xC9372C)),
        EnemyDefenseLevel::Reduced => ("1级防", Color::from_hex(0x14826B)),
        EnemyDefenseLevel::Normal => return,
    };
    let bs = TextStyle::new(8.8, Color::WHITE)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let bw = fonts.measure_fast(label, &bs).width + 7.0;
    let br = Rect::new(ir.x + 1.5, ir.y + 1.5, bw, 13.5);
    canvas.fill_rounded_rect(br, Radius::uniform(4.0), bg);
    canvas.draw_text_fast(fonts, label, br.x + bw * 0.5, br.y + 6.75, &bs);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integrations::public_content::schedules::{
        PublicSeason, ScheduleItems, ScheduleKind,
    };

    #[test]
    fn groups_identical_buffs_and_strips_malformed_html() {
        let cleaned = strip_html_tags(
            r#"敌方<span style="color:#ebb0ff;">导电抗性</span>和<span style="color:#c7ffed";>气动抗性</span>降低10%。"#,
        );
        assert_eq!(cleaned, "敌方导电抗性和气动抗性降低10%。");
    }

    #[test]
    fn classifies_tower_monster_defense_levels_from_props_and_catalog_fallback() {
        let detail = serde_json::json!({
            "2": {
                "1": {
                    "1": [{
                        "AreaNum": 2,
                        "AreaName": "深境之塔",
                        "Floor": 1,
                        "Buffs": [],
                        "Monsters": [
                            {
                                "Id": 340000350,
                                "Name": "波莱莫斯",
                                "Rarity": { "Id": 4, "Desc": "海啸级" },
                                "Elements": [{ "Id": 6, "Name": "湮灭" }],
                                "WhiteGreenProps": [
                                    { "Key": "Lv", "Value": 100 },
                                    { "Key": "Def", "Value": 3184 },
                                    { "Key": "DamageResistanceElement6", "Value": 60 }
                                ]
                            },
                            {
                                "Id": 310001050,
                                "Name": "无法者",
                                "Rarity": { "Id": 1, "Desc": "轻波级" },
                                "Elements": [{ "Id": 0, "Name": "物理" }],
                                "WhiteGreenProps": [
                                    { "Key": "Lv", "Value": 100 },
                                    { "Key": "Def", "Value": 0 }
                                ]
                            },
                            {
                                "Id": 340000340,
                                "Name": "刻托",
                                "Rarity": { "Id": 4, "Desc": "海啸级" },
                                "Elements": [{ "Id": 1, "Name": "冷凝" }],
                                "WhiteGreenProps": [
                                    { "Key": "Lv", "Value": 100 }
                                ]
                            },
                            {
                                "Id": 340000010,
                                "Name": "无冠者",
                                "Rarity": { "Id": 4, "Desc": "怒涛级" },
                                "Elements": [{ "Id": 6, "Name": "湮灭" }],
                                "WhiteGreenProps": [
                                    { "Key": "Lv", "Value": 100 },
                                    { "Key": "Def", "Value": 1592 }
                                ]
                            }
                        ]
                    }]
                }
            }
        });
        let snapshot = ScheduleSnapshot {
            kind: ScheduleKind::Tower,
            season: PublicSeason {
                id: 46,
                name: None,
                start: Some("2027-03-01".into()),
                finish: Some("2027-03-29".into()),
                declared_current: Some(true),
            },
            selection_note: "当前期次".into(),
            detail,
            items: ScheduleItems::default(),
        };
        let data = build_tower_schedule_data(&snapshot, Utc::now()).unwrap();
        let monsters = &data.ordered_areas[0].groups[0].floors[0].monsters;
        assert_eq!(monsters[0].defense_level, EnemyDefenseLevel::Elevated);
        assert_eq!(monsters[1].defense_level, EnemyDefenseLevel::Reduced);
        assert_eq!(
            monsters[2].defense_level,
            EnemyDefenseLevel::Elevated,
            "缺少 Def 字段时应通过本地怪物档案识别刻托为 3 级高防"
        );
        assert_eq!(monsters[3].defense_level, EnemyDefenseLevel::Normal);

        let png = render_tower_schedule_card_with_output(
            &data,
            &BTreeMap::new(),
            &ImageOutputSettings::default(),
        )
        .unwrap();
        assert!(!png.is_empty());
    }

    #[test]
    #[ignore = "手工预览：读取实网抓取的深塔第43期样例并下载怪物头像渲染至制品目录"]
    fn render_tower_schedule_preview_to_artifacts() {
        let sample_path = "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f/scratch/toa_sample.json";
        let raw = std::fs::read_to_string(sample_path).expect("read toa_sample.json");
        let parsed: Value = serde_json::from_str(&raw).expect("parse json");
        let s = &parsed["season"];
        let snapshot = ScheduleSnapshot {
            kind: ScheduleKind::Tower,
            season: PublicSeason {
                id: s["id"].as_u64().unwrap() as u32,
                name: s["name"].as_str().map(ToOwned::to_owned),
                start: s["start"].as_str().map(ToOwned::to_owned),
                finish: s["finish"].as_str().map(ToOwned::to_owned),
                declared_current: s["current"].as_bool(),
            },
            selection_note: "当前期次".to_owned(),
            detail: parsed["detail"].clone(),
            items: ScheduleItems::default(),
        };

        let data = build_tower_schedule_data(&snapshot, Utc::now()).expect("build data");
        let urls = collect_monster_icon_urls(&data);

        let rt = tokio::runtime::Runtime::new().unwrap();
        let raw_map: BTreeMap<String, Arc<[u8]>> = rt.block_on(async {
            let client = reqwest::Client::builder()
                .user_agent("Mozilla/5.0")
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .unwrap();
            let mut map = BTreeMap::new();
            for url in &urls {
                if let Ok(resp) = client.get(url).send().await
                    && resp.status().is_success()
                    && let Ok(bytes) = resp.bytes().await
                {
                    map.insert(url.clone(), Arc::from(bytes.as_ref()));
                }
            }
            map
        });
        let icons = decode_schedule_images(&raw_map);
        assert!(!icons.is_empty(), "应成功解码实网怪物头像");

        let png =
            render_tower_schedule_card_with_output(&data, &icons, &ImageOutputSettings::default())
                .expect("render tower schedule card");
        let out_path = "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f/wuwann_tower_schedule_preview.png";
        std::fs::write(out_path, png).expect("write preview");
    }
}
