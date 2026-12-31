//! `ww矩阵信息` / `ww矩阵查询` 高定公开关卡情报一图流绘制器（纯 `nuono-canvas`）。
//!
//! 视觉与排版规范（880px 竖长窄画幅 · 零冗余 · 与 `ww矩阵` 一脉相承的奇点深空星环美学）：
//! - 聚焦高难终局「奇点扩张」（忽略与奇点重复的稳态协议，仅在无奇点数据时兜底展示）；
//! - 自动合并完全同序的首领循环轮次（如 3 轮同序 Lv.100 → 110 → 120），并自动提取全部首领共用的「乘胜追击」至顶部一行，杜绝 15 波重复刷屏；
//! - 极简顶栏 Hero（122px）：官方斜切六棱奇点徽章 + 期次/阶段 + 赛季名与版本截止提示；
//! - 板块一 · 本期协议增益（4 大强化方向色条卡 + 元素与数值彩色高亮）；
//! - 板块二 · 奇点扩张首领阵容（每只首领独占一整行：波次号 + 72×72 大头像 + 名称 + 元素抗性胶囊 + 该首领专属机制说明）。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

use anyhow::{Result, ensure};
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Radius, Rect,
    ResizeFilter, Stroke, SvgIcon, TextAnchor, TextStyle,
};
use nuono_plugin::ImageOutputSettings;
use serde_json::Value;

use crate::{
    abyss::tower_schedule_card::{json_str, json_u32, strip_html_tags},
    charinfo::damage::EnemyDefenseLevel,
    graphics::encode_canvas,
    integrations::public_content::schedules::{ScheduleSnapshot, field},
    render::rich_text::{StyledSpan, element_color, highlight_buff_spans, wrap_styled_spans},
    render::theme::{
        NUM_FONT_FAMILY, draw_nuono_footer_on_dark, element_badge_image, wuwann_font_book,
    },
    wiki::monster::MonsterArchive,
};

const CANVAS_WIDTH: u32 = 880;
const MARGIN_X: f32 = 22.0;
const TOP_Y: f32 = 22.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

const HERO_H: f32 = 122.0;
const SECTION_GAP: f32 = 16.0;
const CROWN_H: f32 = 58.0;

const MAX_MATRIX_ICON_URLS: usize = 96;
const ENCORE_API_DATA_PREFIX: &str = "https://api-v2.encore.moe/resource/Data";
const ENCORE_S3_DATA_PREFIX: &str = "https://s3-storage-api.encore.moe/resource/Data";

fn matrix_horizon_bg() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let dyn_img = image::load_from_memory(include_bytes!(
                "../../assets/matrix/bg_singularity_horizon.jpg"
            ))
            .ok()?;
            let blurred = image::imageops::fast_blur(&dyn_img.to_rgba8(), 6.0);
            Image::from_rgba8(blurred.width(), blurred.height(), blurred.into_raw()).ok()
        })
        .as_ref()
}

fn matrix_emblem_img() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            Image::decode(include_bytes!("../../assets/matrix/emblem_singularity.png")).ok()
        })
        .as_ref()
}

fn matrix_scenic_crown() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            Image::decode(include_bytes!("../../assets/matrix/scenic_singularity.png")).ok()
        })
        .as_ref()
}

/// 矩阵大阵营增益（`NewTowerBuffs`）。
#[derive(Clone, Debug)]
pub(crate) struct MatrixProtocolBuff {
    pub name: String,
    pub desc: String,
}

/// 单只首领专属机制条目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MatrixBossTrait {
    pub title: String,
    pub desc: String,
}

/// 单只矩阵首领波次条目。
#[derive(Clone, Debug)]
pub(crate) struct MatrixBossWave {
    pub index: usize,
    pub name: String,
    pub icon_url: Option<String>,
    pub element_id: Option<u32>,
    pub resistance_tag: Option<String>,
    pub defense_level: EnemyDefenseLevel,
    pub recommend_features: Vec<String>,
    pub kill_score: u32,
    pub traits: Vec<MatrixBossTrait>,
}

/// 单名助力角色条目（来自接口顶层 `Roles`）。
#[derive(Clone, Debug)]
pub(crate) struct MatrixBoostRole {
    pub id: u32,
    pub name: String,
    pub element_id: Option<u32>,
    pub avatar_url: Option<String>,
}

/// 按完全一致的角色增益文案聚合后的助力角色组，避免相同文案重复刷屏。
#[derive(Clone, Debug)]
pub(crate) struct MatrixRoleBuffGroup {
    pub buff_desc: String,
    pub roles: Vec<MatrixBoostRole>,
}

/// 一个不重复的首领轮次组（连续同阵容轮次自动合并）。
#[derive(Clone, Debug)]
pub(crate) struct MatrixRoundGroup {
    pub heading: String,
    pub shared_traits: Vec<MatrixBossTrait>,
    pub bosses: Vec<MatrixBossWave>,
}

/// 整图矩阵公开情报视图数据。
#[derive(Clone, Debug)]
pub(crate) struct MatrixScheduleCardData {
    pub season_id: u32,
    pub cycle_name: String,
    pub season_theme: String,
    pub end_version: Option<String>,
    pub period_text: Option<String>,
    pub mode_name: String,
    pub protocol_buffs: Vec<MatrixProtocolBuff>,
    pub role_buff_groups: Vec<MatrixRoleBuffGroup>,
    pub round_groups: Vec<MatrixRoundGroup>,
}

/// 将 encore.moe 返回的相对资源路径或旧 `api-v2` 静态资源链接统一规整为稳定的 S3 存储直链。
fn normalize_encore_asset_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix(ENCORE_API_DATA_PREFIX) {
        return Some(format!("{ENCORE_S3_DATA_PREFIX}{rest}"));
    }
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        return Some(trimmed.to_owned());
    }
    // 兼容 UE 相对资源路径（如 `/Game/Aki/.../T_LevelModeBoss22.T_LevelModeBoss22`）
    if trimmed.starts_with('/') {
        let base = trimmed.split('.').next().unwrap_or(trimmed);
        return Some(format!("{ENCORE_S3_DATA_PREFIX}{base}.webp"));
    }
    None
}

/// 收集本图所有不重复的首领与助力角色头像 URL。
pub(crate) fn collect_matrix_icon_urls(data: &MatrixScheduleCardData) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut urls = Vec::new();
    for group in &data.round_groups {
        for boss in &group.bosses {
            if let Some(url) = &boss.icon_url
                && !url.is_empty()
                && seen.insert(url.clone())
            {
                urls.push(url.clone());
                if urls.len() >= MAX_MATRIX_ICON_URLS {
                    return urls;
                }
            }
        }
    }
    for rg in &data.role_buff_groups {
        for role in &rg.roles {
            if let Some(url) = &role.avatar_url
                && !url.is_empty()
                && seen.insert(url.clone())
            {
                urls.push(url.clone());
                if urls.len() >= MAX_MATRIX_ICON_URLS {
                    return urls;
                }
            }
        }
    }
    urls
}

/// 过滤空串与未本地化的原始多语言键（如 `WheelTower_Season3_Title`）。
fn clean_localized_label(opt: Option<String>) -> Option<String> {
    let s = opt?.trim().to_owned();
    if s.is_empty() {
        return None;
    }
    if s.is_ascii() && s.contains('_') {
        return None;
    }
    Some(s)
}

/// 从 `ScheduleSnapshot` 构建零冗余的终焉矩阵公开情报视图数据。
pub(crate) fn build_matrix_schedule_data(
    snapshot: &ScheduleSnapshot,
) -> Result<MatrixScheduleCardData> {
    let detail = &snapshot.detail;
    ensure!(detail.is_object(), "终焉矩阵公开关卡详情不是对象");

    let cycle_name = clean_localized_label(json_str(field(detail, "CycleName")))
        .or_else(|| clean_localized_label(json_str(field(detail, "Name"))))
        .or_else(|| clean_localized_label(snapshot.season.name.clone()))
        .unwrap_or_else(|| format!("第 {} 期", snapshot.season.id));
    let season_theme = clean_localized_label(json_str(field(detail, "SeasonName")))
        .filter(|s| s != &cycle_name)
        .unwrap_or_default();
    let end_version = json_str(field(detail, "EndVersion")).filter(|s| !s.is_empty());
    let period_text = match (
        snapshot.season.start.as_deref(),
        snapshot.season.finish.as_deref(),
    ) {
        (Some(s), Some(e)) => Some(format!("{s} — {e}")),
        _ => None,
    };

    let levels = field(detail, "Levels")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("终焉矩阵未返回关卡列表"))?;
    ensure!(!levels.is_empty(), "终焉矩阵关卡列表为空");

    // 优先选择终局「奇点扩张」（稳态协议与其首领和增益重复，已按需求舍弃）
    let target_level = levels
        .iter()
        .find(|lvl| {
            json_str(field(lvl, "Name")).is_some_and(|n| n.contains("奇点"))
                || json_u32(field(lvl, "Diff")).unwrap_or(0) > 0
                || json_u32(field(lvl, "MaxLoopCount")).unwrap_or(0) > 0
        })
        .unwrap_or(&levels[0]);

    let mode_name = json_str(field(target_level, "Name")).unwrap_or_else(|| "奇点扩张".to_owned());

    // 1. 解析 4 大阵营协议增益
    let mut protocol_buffs = Vec::new();
    if let Some(arr) = field(target_level, "NewTowerBuffs").and_then(Value::as_array) {
        for b in arr {
            let name = json_str(field(b, "Name")).unwrap_or_else(|| "协议增益".to_owned());
            let desc = json_str(field(b, "Desc"))
                .map(|s| strip_html_tags(&s))
                .unwrap_or_default();
            if !desc.is_empty() {
                protocol_buffs.push(MatrixProtocolBuff { name, desc });
            }
        }
    }

    // 2. 按轮次聚合波次，并对完全同序的循环轮次自动合并去重
    let mut rounds_map: BTreeMap<u32, Vec<&Value>> = BTreeMap::new();
    if let Some(waves) = field(target_level, "Waves").and_then(Value::as_array) {
        for wv in waves {
            let round = json_u32(field(wv, "Round")).unwrap_or(1);
            rounds_map.entry(round).or_default().push(wv);
        }
    }

    struct RawRound {
        round_num: u32,
        level_num: Option<u32>,
        sig: Vec<(String, Option<u32>, EnemyDefenseLevel, Vec<String>)>,
        bosses: Vec<MatrixBossWave>,
    }

    let monster_archive = MonsterArchive::bundled().ok();
    let mut raw_rounds = Vec::new();
    for (round_num, mut waves) in rounds_map {
        waves.sort_by_key(|w| json_u32(field(w, "Wave")).unwrap_or(0));
        let mut level_num = None;
        let mut bosses = Vec::with_capacity(waves.len());
        let mut sig = Vec::with_capacity(waves.len());

        for (idx, wv) in waves.iter().enumerate() {
            let monster_id = json_u32(field(wv, "MonsterId")).or_else(|| json_u32(field(wv, "Id")));
            let name = json_str(field(wv, "Name")).unwrap_or_else(|| "未知首领".to_owned());
            let lv = json_u32(field(wv, "MonsterLevel"));
            if level_num.is_none() {
                level_num = lv;
            }
            let mut prop_lv = lv;
            let mut prop_def: Option<f64> = None;
            if let Some(props) = field(wv, "WhiteGreenProps").and_then(Value::as_array) {
                for prop in props {
                    let Some(key) = json_str(field(prop, "Key")) else {
                        continue;
                    };
                    match key.as_str() {
                        "Lv" => {
                            if let Some(v) = json_u32(field(prop, "Value")) {
                                prop_lv = Some(v);
                            }
                        }
                        "Def" => {
                            prop_def = field(prop, "Value").and_then(|v| {
                                v.as_f64()
                                    .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
                            });
                        }
                        _ => {}
                    }
                }
            }
            let defense_level = match (prop_lv, prop_def) {
                (Some(lv), Some(def)) => EnemyDefenseLevel::from_scaled_defense(lv, def),
                _ => monster_archive
                    .as_ref()
                    .and_then(|arch| {
                        monster_id
                            .and_then(|id| arch.defense_level(id))
                            .or_else(|| arch.defense_level_by_name(&name))
                    })
                    .unwrap_or(EnemyDefenseLevel::Normal),
            };
            let element_id = json_u32(field(wv, "ElementId"));
            let kill_score = json_u32(field(wv, "KillScore")).unwrap_or(0);
            // 优先取专供矩阵列表的方形首领图标并规整到 S3 存储域名，避免新版本首领在 api-v2 域名 404
            let icon_url = [
                "SmallIconInModeView",
                "SmallIcon",
                "SmallIconHandBook",
                "Icon",
                "MonsterPortrait",
            ]
            .into_iter()
            .find_map(|key| {
                json_str(field(wv, key)).and_then(|raw| normalize_encore_asset_url(&raw))
            });

            let resistance_tag = field(wv, "Tags")
                .and_then(Value::as_array)
                .and_then(|tags| {
                    tags.iter()
                        .filter_map(|t| json_str(field(t, "Name")))
                        .find(|s| !s.is_empty())
                });

            let recommend_features: Vec<String> = field(wv, "RecommendTeamFeature")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| {
                            json_str(field(item, "Name"))
                                .map(|s| strip_html_tags(&s))
                                .filter(|s| !s.is_empty())
                        })
                        .collect()
                })
                .unwrap_or_default();

            let mut traits = Vec::new();
            let mut trait_titles = Vec::new();
            if let Some(sbs) = field(wv, "ShowBuffIds").and_then(Value::as_array) {
                let self_prefix = format!("【{name}】");
                for sb in sbs {
                    let title = json_str(field(sb, "SkillTitle")).unwrap_or_default();
                    let raw_desc = json_str(field(sb, "SkillDesc"))
                        .map(|s| strip_html_tags(&s))
                        .unwrap_or_default();
                    // 剔除与首领同名且自重复的前缀（如「【矩阵奇藏】矩阵奇藏的…」）
                    let desc = raw_desc
                        .strip_prefix(&self_prefix)
                        .map(|s| s.trim_start().to_owned())
                        .unwrap_or(raw_desc);
                    if !desc.is_empty() {
                        trait_titles.push(title.clone());
                        traits.push(MatrixBossTrait { title, desc });
                    }
                }
            }

            sig.push((name.clone(), element_id, defense_level, trait_titles));
            bosses.push(MatrixBossWave {
                index: idx + 1,
                name,
                icon_url,
                element_id,
                resistance_tag,
                defense_level,
                recommend_features,
                kill_score,
                traits,
            });
        }
        raw_rounds.push(RawRound {
            round_num,
            level_num,
            sig,
            bosses,
        });
    }

    // 合并签名完全一致的连续轮次
    let mut round_groups = Vec::new();
    let mut grouped: Vec<Vec<RawRound>> = Vec::new();
    for rr in raw_rounds {
        if let Some(last) = grouped.last_mut()
            && last[0].sig == rr.sig
        {
            last.push(rr);
        } else {
            grouped.push(vec![rr]);
        }
    }

    for group in grouped {
        let count = group.len();
        let lvs: Vec<String> = group
            .iter()
            .filter_map(|r| r.level_num.map(|lv| format!("Lv.{lv}")))
            .collect();
        let heading = if count == 1 {
            let lv_suffix = lvs.first().map(|s| format!(" · {s}")).unwrap_or_default();
            format!("第 {} 轮首领{lv_suffix}", group[0].round_num)
        } else {
            let lv_chain = if lvs.is_empty() {
                String::new()
            } else {
                format!(" · {}", lvs.join(" → "))
            };
            format!("{count} 轮同序循环{lv_chain}")
        };

        let mut bosses = group.into_iter().next().unwrap().bosses;
        let shared_traits = hoist_shared_boss_traits(&mut bosses);
        round_groups.push(MatrixRoundGroup {
            heading,
            shared_traits,
            bosses,
        });
    }

    // 3. 解析本期助力角色（Roles）并按完全一致的增益文案自动归组，杜绝重复文案刷屏
    let role_buff_groups = parse_role_buff_groups(detail);

    Ok(MatrixScheduleCardData {
        season_id: snapshot.season.id,
        cycle_name,
        season_theme,
        end_version,
        period_text,
        mode_name,
        protocol_buffs,
        role_buff_groups,
        round_groups,
    })
}

fn parse_role_buff_groups(detail: &Value) -> Vec<MatrixRoleBuffGroup> {
    let Some(roles) = field(detail, "Roles").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut groups: Vec<MatrixRoleBuffGroup> = Vec::new();
    let mut seen_role_ids = BTreeSet::new();

    for role in roles {
        let id = json_u32(field(role, "Id")).unwrap_or(0);
        if id > 0 && !seen_role_ids.insert(id) {
            continue;
        }
        let info = field(role, "RoleInfo");
        let name = info
            .and_then(|v| json_str(field(v, "Name")))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("角色 {id}"));
        let element_id = info.and_then(|v| json_u32(field(v, "ElementId")));
        let avatar_url = info.and_then(|v| {
            [
                "RoleHeadIconCircle",
                "RoleHeadIconLarge",
                "RoleHeadIconBig",
                "RoleHeadIcon",
            ]
            .into_iter()
            .find_map(|key| {
                json_str(field(v, key)).and_then(|raw| normalize_encore_asset_url(&raw))
            })
        });

        let mut descs = Vec::new();
        if let Some(arr) = field(role, "EnhanceSkillDesc").and_then(Value::as_array) {
            for item in arr {
                if let Some(raw) = json_str(field(item, "Value")) {
                    let clean = strip_html_tags(&raw);
                    if !clean.is_empty() && !descs.contains(&clean) {
                        descs.push(clean);
                    }
                }
            }
        }
        let buff_desc = if descs.is_empty() {
            "本期试用/助力共鸣者".to_owned()
        } else {
            descs.join(" ")
        };

        let boost_role = MatrixBoostRole {
            id,
            name,
            element_id,
            avatar_url,
        };
        if let Some(existing) = groups.iter_mut().find(|g| g.buff_desc == buff_desc) {
            existing.roles.push(boost_role);
        } else {
            groups.push(MatrixRoleBuffGroup {
                buff_desc,
                roles: vec![boost_role],
            });
        }
    }
    groups
}

/// 将所有首领都共同拥有的通用条目（如「危机应对·乘胜追击」）上提到顶部展示一次，避免每只首领重复。
fn hoist_shared_boss_traits(bosses: &mut [MatrixBossWave]) -> Vec<MatrixBossTrait> {
    if bosses.len() < 2 {
        return Vec::new();
    }
    let first_titles: Vec<String> = bosses[0]
        .traits
        .iter()
        .map(|t| t.title.clone())
        .filter(|t| !t.is_empty() && t != "基础特性")
        .collect();

    let mut shared = Vec::new();
    let mut shared_titles = BTreeSet::new();
    for title in first_titles {
        if bosses
            .iter()
            .all(|b| b.traits.iter().any(|t| t.title == title))
            && shared_titles.insert(title.clone())
        {
            // 用更通用的措辞汇总共通规则
            let desc = if title.contains("乘胜追击") {
                "击败任意首领后，当前队伍所有共鸣者免疫所有伤害且不会被打断，持续 15秒。".to_owned()
            } else {
                bosses[0]
                    .traits
                    .iter()
                    .find(|t| t.title == title)
                    .map(|t| t.desc.clone())
                    .unwrap_or_default()
            };
            shared.push(MatrixBossTrait { title, desc });
        }
    }

    if !shared_titles.is_empty() {
        for boss in bosses.iter_mut() {
            boss.traits.retain(|t| !shared_titles.contains(&t.title));
        }
    }
    shared
}

// ---------------------------------------------------------------------------
// 布局测算
// ---------------------------------------------------------------------------

struct BuffRowLayout {
    height: f32,
    lines: Vec<Vec<StyledSpan>>,
}

struct SoloRoleCardLayout {
    group_idx: usize,
    lines: Vec<Vec<StyledSpan>>,
    height: f32,
}

struct SharedRoleGroupLayout {
    group_idx: usize,
    lines: Vec<Vec<StyledSpan>>,
    cols: usize,
    rows: usize,
    height: f32,
}

struct RoleBuffsPanelLayout {
    total_roles: usize,
    featured_solo: Option<SoloRoleCardLayout>,
    paired_solos: Vec<(SoloRoleCardLayout, Option<SoloRoleCardLayout>, f32)>,
    shared_groups: Vec<SharedRoleGroupLayout>,
    panel_h: f32,
}

struct BossRowLayout {
    height: f32,
    trait_blocks: Vec<(String, Vec<Vec<StyledSpan>>)>,
}

struct RoundGroupLayout {
    shared_h: f32,
    shared_lines: Vec<Vec<Vec<StyledSpan>>>,
    boss_rows: Vec<BossRowLayout>,
    panel_h: f32,
}

struct MatrixLayout {
    buffs_panel_h: f32,
    buff_rows: Vec<BuffRowLayout>,
    roles_layout: RoleBuffsPanelLayout,
    round_layouts: Vec<RoundGroupLayout>,
}

fn measure_role_buffs_layout(
    fonts: &FontBook,
    groups: &[MatrixRoleBuffGroup],
    inner_w: f32,
) -> RoleBuffsPanelLayout {
    let total_roles: usize = groups.iter().map(|g| g.roles.len()).sum();
    if total_roles == 0 {
        return RoleBuffsPanelLayout {
            total_roles: 0,
            featured_solo: None,
            paired_solos: Vec::new(),
            shared_groups: Vec::new(),
            panel_h: 0.0,
        };
    }

    let mut solo_indices = Vec::new();
    let mut shared_indices = Vec::new();
    for (idx, g) in groups.iter().enumerate() {
        if g.roles.len() == 1 {
            solo_indices.push(idx);
        } else if g.roles.len() >= 2 {
            shared_indices.push(idx);
        }
    }

    let mut body_h = 12.0;

    // 若独立增益角色数量为奇数，将首位（通常为当期额外疲劳值特惠角色）置顶通栏展示，其余恰好成对排成 2 列
    let mut featured_solo = None;
    let pair_start = if solo_indices.len() % 2 == 1 {
        let idx = solo_indices[0];
        let g = &groups[idx];
        let accent = element_color(g.roles[0].element_id, None);
        let spans = highlight_buff_spans(&g.buff_desc, accent);
        let lines = wrap_styled_spans(fonts, &spans, 13.4, inner_w - 110.0);
        let h = (36.0 + lines.len() as f32 * 19.5 + 10.0).max(74.0);
        body_h += h + 9.0;
        featured_solo = Some(SoloRoleCardLayout {
            group_idx: idx,
            lines,
            height: h,
        });
        1
    } else {
        0
    };

    let col_gap = 10.0;
    let col_w = (inner_w - col_gap) * 0.5;
    let solo_text_w = col_w - 92.0;
    let mut paired_solos = Vec::new();
    let remaining = &solo_indices[pair_start..];
    for chunk in remaining.chunks(2) {
        let measure_one = |idx: usize| -> SoloRoleCardLayout {
            let g = &groups[idx];
            let accent = element_color(g.roles[0].element_id, None);
            let spans = highlight_buff_spans(&g.buff_desc, accent);
            let lines = wrap_styled_spans(fonts, &spans, 12.8, solo_text_w);
            let h = (34.0 + lines.len() as f32 * 18.8 + 10.0).max(80.0);
            SoloRoleCardLayout {
                group_idx: idx,
                lines,
                height: h,
            }
        };
        let left = measure_one(chunk[0]);
        let right = chunk.get(1).copied().map(measure_one);
        let row_h = left
            .height
            .max(right.as_ref().map(|r| r.height).unwrap_or(0.0));
        body_h += row_h + 9.0;
        paired_solos.push((left, right, row_h));
    }

    // 多角色共享同一增益的分组：顶部写一次增益说明 + 数量胶囊，下方平铺每行最多 8 个大头像
    let mut shared_groups = Vec::new();
    for idx in shared_indices {
        let g = &groups[idx];
        let spans = highlight_buff_spans(&g.buff_desc, Color::from_hex(0x4E57B8));
        let lines = wrap_styled_spans(fonts, &spans, 13.5, inner_w - 132.0);
        let cols = 8usize.min(g.roles.len().max(1));
        let rows = g.roles.len().div_ceil(cols);
        let header_h = (lines.len() as f32 * 20.0 + 18.0).max(38.0);
        let tile_row_h = 84.0;
        let h = header_h + 6.0 + rows as f32 * tile_row_h + 8.0;
        body_h += h + 9.0;
        shared_groups.push(SharedRoleGroupLayout {
            group_idx: idx,
            lines,
            cols,
            rows,
            height: h,
        });
    }

    RoleBuffsPanelLayout {
        total_roles,
        featured_solo,
        paired_solos,
        shared_groups,
        panel_h: CROWN_H + body_h + 5.0,
    }
}

fn measure_matrix_layout(fonts: &FontBook, data: &MatrixScheduleCardData) -> MatrixLayout {
    let inner_w = CONTENT_W - 28.0;

    // 1. 协议增益板块
    let mut buff_rows = Vec::with_capacity(data.protocol_buffs.len());
    let mut buffs_body = 12.0;
    for (idx, b) in data.protocol_buffs.iter().enumerate() {
        let accent = protocol_accent_color(idx);
        let spans = highlight_buff_spans(&b.desc, accent);
        let lines = wrap_styled_spans(fonts, &spans, 13.5, inner_w - 30.0);
        let h = 32.0 + lines.len() as f32 * 20.5 + 10.0;
        buffs_body += h + 8.0;
        buff_rows.push(BuffRowLayout { height: h, lines });
    }
    let buffs_panel_h = if data.protocol_buffs.is_empty() {
        0.0
    } else {
        CROWN_H + buffs_body + 6.0
    };

    // 2. 助力角色增益板块
    let roles_layout = measure_role_buffs_layout(fonts, &data.role_buff_groups, inner_w);

    // 3. 首领循环板块
    let mut round_layouts = Vec::with_capacity(data.round_groups.len());
    for group in &data.round_groups {
        let mut shared_lines = Vec::new();
        let mut shared_total_lines = 0usize;
        for st in &group.shared_traits {
            let full = format!("{}：{}", short_trait_title(&st.title), st.desc);
            let spans = highlight_buff_spans(&full, Color::from_hex(0xB87310));
            let lines = wrap_styled_spans(fonts, &spans, 13.0, inner_w - 34.0);
            shared_total_lines += lines.len();
            shared_lines.push(lines);
        }
        let shared_h = if shared_lines.is_empty() {
            0.0
        } else {
            16.0 + shared_total_lines as f32 * 19.5
        };

        let mut boss_rows = Vec::with_capacity(group.bosses.len());
        let mut body_h = 12.0;
        if shared_h > 0.0 {
            body_h += shared_h + 10.0;
        }
        for boss in &group.bosses {
            let text_w = inner_w - 116.0;
            let mut trait_blocks = Vec::new();
            let mut trait_h = 0.0_f32;
            for tr in &boss.traits {
                let short = short_trait_title(&tr.title);
                let text = if short.is_empty() || short == "基础特性" {
                    tr.desc.clone()
                } else {
                    format!("【{short}】{}", tr.desc)
                };
                let spans = highlight_buff_spans(&text, Color::from_hex(0xB82E4A));
                let lines = wrap_styled_spans(fonts, &spans, 13.2, text_w);
                trait_h += lines.len() as f32 * 20.0 + 4.0;
                trait_blocks.push((short, lines));
            }
            let h = (38.0 + trait_h + 10.0).max(94.0);
            body_h += h + 9.0;
            boss_rows.push(BossRowLayout {
                height: h,
                trait_blocks,
            });
        }
        let panel_h = CROWN_H + body_h + 5.0;
        round_layouts.push(RoundGroupLayout {
            shared_h,
            shared_lines,
            boss_rows,
            panel_h,
        });
    }

    MatrixLayout {
        buffs_panel_h,
        buff_rows,
        roles_layout,
        round_layouts,
    }
}

fn short_trait_title(title: &str) -> String {
    title
        .trim()
        .strip_prefix("危机演进·")
        .or_else(|| title.trim().strip_prefix("危机应对·"))
        .unwrap_or(title.trim())
        .to_owned()
}

fn protocol_accent_color(idx: usize) -> Color {
    match idx % 4 {
        0 => Color::from_hex(0xB87310),
        1 => Color::from_hex(0xC23856),
        2 => Color::from_hex(0x3664C2),
        _ => Color::from_hex(0x7B48C4),
    }
}

// ---------------------------------------------------------------------------
// 主绘制入口
// ---------------------------------------------------------------------------

pub(crate) fn render_matrix_schedule_card_with_output(
    data: &MatrixScheduleCardData,
    icons: &BTreeMap<String, Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let fonts = wuwann_font_book();
    let layout = measure_matrix_layout(fonts, data);

    let mut total_h = TOP_Y + HERO_H;
    if layout.buffs_panel_h > 0.0 {
        total_h += SECTION_GAP + layout.buffs_panel_h;
    }
    if layout.roles_layout.panel_h > 0.0 {
        total_h += SECTION_GAP + layout.roles_layout.panel_h;
    }
    for rl in &layout.round_layouts {
        total_h += SECTION_GAP + rl.panel_h;
    }
    let footer_y = total_h + 22.0;
    let canvas_h = (footer_y + 50.0).ceil() as u32;

    let mut canvas = Canvas::new(CANVAS_WIDTH, canvas_h, Color::from_hex(0x0D111E))?;
    draw_matrix_backdrop(&mut canvas);

    draw_matrix_hero(&mut canvas, fonts, data, TOP_Y);
    let mut cur_y = TOP_Y + HERO_H;

    if layout.buffs_panel_h > 0.0 {
        cur_y += SECTION_GAP;
        draw_protocol_buffs_panel(
            &mut canvas,
            fonts,
            &data.protocol_buffs,
            &layout.buff_rows,
            Rect::new(MARGIN_X, cur_y, CONTENT_W, layout.buffs_panel_h),
        );
        cur_y += layout.buffs_panel_h;
    }

    if layout.roles_layout.panel_h > 0.0 {
        cur_y += SECTION_GAP;
        draw_role_buffs_panel(
            &mut canvas,
            fonts,
            &data.role_buff_groups,
            &layout.roles_layout,
            icons,
            Rect::new(MARGIN_X, cur_y, CONTENT_W, layout.roles_layout.panel_h),
        );
        cur_y += layout.roles_layout.panel_h;
    }

    for (group, rl) in data.round_groups.iter().zip(layout.round_layouts.iter()) {
        cur_y += SECTION_GAP;
        draw_boss_round_panel(
            &mut canvas,
            fonts,
            &data.mode_name,
            group,
            rl,
            icons,
            Rect::new(MARGIN_X, cur_y, CONTENT_W, rl.panel_h),
        );
        cur_y += rl.panel_h;
    }

    draw_nuono_footer_on_dark(&mut canvas, MARGIN_X, footer_y, CONTENT_W);

    encode_canvas(canvas, output)
}

fn draw_matrix_backdrop(canvas: &mut Canvas) {
    let w = canvas.width();
    let h = canvas.height();
    let full = Rect::new(0.0, 0.0, w as f32, h as f32);
    let base = LinearGradient::vertical(
        0.0,
        h as f32,
        Color::from_hex(0x0C101E),
        Color::from_hex(0x181326),
    );
    canvas.fill_linear_gradient(full, Radius::ZERO, &base);
    if let Some(bg) = matrix_horizon_bg()
        && let Ok(resized) = bg.resize_fit(w, h, FitMode::Cover, ResizeFilter::Lanczos3)
    {
        canvas.paste(&resized, 0, 0);
    }
    canvas.fill_rect(full, Color::rgba(10, 13, 24, 98));

    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}">
  <rect x="12" y="12" width="{iw}" height="{ih}" rx="24" fill="none" stroke="#EED8A2" stroke-opacity="0.28" stroke-width="1.2"/>
</svg>"##,
        iw = w.saturating_sub(24),
        ih = h.saturating_sub(24),
    );
    if let Ok(icon) = SvgIcon::from_viewbox_padded(svg.as_bytes(), w, h, 0.0) {
        canvas.paste_svg(&icon, 0, 0);
    }
}

fn draw_matrix_hero(canvas: &mut Canvas, fonts: &FontBook, data: &MatrixScheduleCardData, y: f32) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, HERO_H);
    let r = Radius::uniform(20.0);

    let bg = LinearGradient::horizontal(
        rect.x,
        rect.right(),
        Color::rgba(16, 20, 36, 232),
        Color::rgba(38, 28, 44, 224),
    );
    canvas.fill_linear_gradient(rect, r, &bg);
    let top_glow = LinearGradient::horizontal(
        rect.x,
        rect.right(),
        Color::rgba(232, 188, 92, 0),
        Color::rgba(232, 188, 92, 175),
    );
    canvas.fill_linear_gradient(
        Rect::new(rect.x + 22.0, rect.y + 1.0, rect.width - 44.0, 2.0),
        Radius::uniform(1.0),
        &top_glow,
    );
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.2, Color::rgba(232, 204, 138, 95)));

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
        Stroke::new(1.1, Color::rgba(232, 198, 122, 115)),
    );
    if let Some(emb) = matrix_emblem_img()
        && let Ok(resized) = emb.resize_fit(68, 68, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let ox = emb_rect.x + (emb_sz - resized.width() as f32) * 0.5;
        let oy = emb_rect.y + (emb_sz - resized.height() as f32) * 0.5;
        canvas.paste(&resized, ox.round() as i32, oy.round() as i32);
    }

    let tx = emb_rect.right() + 20.0;
    let mid_y = rect.y + HERO_H * 0.5;

    let title = format!("第 {} 期 · 终焉矩阵", data.season_id);
    canvas.draw_text_fast(
        fonts,
        &title,
        tx,
        mid_y - 16.0,
        &TextStyle::new(34.0, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );

    let mut sub_parts = vec![data.cycle_name.clone()];
    if !data.season_theme.is_empty() {
        sub_parts.push(data.season_theme.clone());
    }
    if let Some(p) = &data.period_text {
        sub_parts.push(p.clone());
    }
    canvas.draw_text_fast(
        fonts,
        &sub_parts.join("  ·  "),
        tx,
        mid_y + 22.0,
        &TextStyle::new(14.5, Color::rgba(232, 224, 206, 220))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    // 右侧版本/模式徽章（垂直居中，去除目录式废话副标题）
    let pill_txt = data
        .end_version
        .as_deref()
        .map(|v| format!("持续至 {v} 版本"))
        .unwrap_or_else(|| data.mode_name.clone());
    let ps = TextStyle::new(13.8, Color::from_hex(0xFFE3A0))
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let pw = fonts.measure_fast(&pill_txt, &ps).width + 28.0;
    let pr = Rect::new(rect.right() - 22.0 - pw, mid_y - 16.0, pw, 32.0);
    canvas.fill_rounded_rect(pr, Radius::uniform(16.0), Color::rgba(232, 178, 62, 42));
    canvas.stroke_rounded_rect(
        pr,
        Radius::uniform(16.0),
        Stroke::new(1.0, Color::rgba(242, 198, 98, 160)),
    );
    canvas.draw_text_fast(fonts, &pill_txt, pr.x + pw * 0.5, pr.y + 16.0, &ps);
}

fn draw_matrix_crown(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    title: &str,
    right_note: &str,
    is_boss_section: bool,
) {
    let top_r = Radius::new(20.0, 20.0, 0.0, 0.0);
    if let Some(img) = matrix_scenic_crown()
        && let Ok(resized) = img.resize_fit(
            rect.width.round() as u32,
            rect.height.round() as u32,
            FitMode::Cover,
            ResizeFilter::Lanczos3,
        )
        && let Ok(mut cc) = Canvas::new(
            rect.width.round() as u32,
            rect.height.round() as u32,
            Color::TRANSPARENT,
        )
    {
        cc.paste(&resized, 0, 0);
        cc.round_corners(top_r);
        canvas.paste(&cc.into_image(), rect.x as i32, rect.y as i32);
    }

    let veil = if is_boss_section {
        LinearGradient::horizontal(
            rect.x,
            rect.right(),
            Color::rgba(46, 20, 32, 222),
            Color::rgba(26, 22, 44, 186),
        )
    } else {
        LinearGradient::horizontal(
            rect.x,
            rect.right(),
            Color::rgba(20, 26, 48, 224),
            Color::rgba(34, 28, 46, 188),
        )
    };
    canvas.fill_linear_gradient(rect, top_r, &veil);
    canvas.fill_rect(
        Rect::new(rect.x, rect.bottom() - 2.0, rect.width, 2.0),
        if is_boss_section {
            Color::from_hex(0xD89B38)
        } else {
            Color::from_hex(0x748CE0)
        },
    );

    let mid_y = rect.y + rect.height * 0.5;
    let mut tx = rect.x + 18.0;
    if let Some(emb) = matrix_emblem_img()
        && let Ok(resized) = emb.resize_fit(30, 30, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(&resized, tx as i32, (mid_y - 15.0) as i32);
        tx += 38.0;
    }

    canvas.draw_text_fast(
        fonts,
        title,
        tx,
        mid_y,
        &TextStyle::new(20.5, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    if !right_note.is_empty() {
        canvas.draw_text_fast(
            fonts,
            right_note,
            rect.right() - 16.0,
            mid_y,
            &TextStyle::new(13.0, Color::from_hex(0xFFE3A0))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::RightCenter),
        );
    }
}

fn draw_protocol_buffs_panel(
    canvas: &mut Canvas,
    fonts: &FontBook,
    buffs: &[MatrixProtocolBuff],
    layouts: &[BuffRowLayout],
    rect: Rect,
) {
    let r = Radius::uniform(20.0);
    canvas.fill_rounded_rect(rect, r, Color::from_hex(0xF8F8FB));
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.3, Color::rgba(202, 206, 232, 180)));

    draw_matrix_crown(
        canvas,
        fonts,
        Rect::new(rect.x, rect.y, rect.width, CROWN_H),
        "本期协议增益",
        "",
        false,
    );

    let ix = rect.x + 14.0;
    let iw = rect.width - 28.0;
    let mut y = rect.y + CROWN_H + 12.0;

    for (idx, (buff, bl)) in buffs.iter().zip(layouts.iter()).enumerate() {
        let accent = protocol_accent_color(idx);
        let br = Rect::new(ix, y, iw, bl.height);
        canvas.fill_rounded_rect(br, Radius::uniform(12.0), Color::WHITE);
        canvas.stroke_rounded_rect(
            br,
            Radius::uniform(12.0),
            Stroke::new(1.0, Color::rgba(accent.r, accent.g, accent.b, 75)),
        );
        canvas.fill_rounded_rect(
            Rect::new(br.x, br.y + 8.0, 4.0, br.height - 16.0),
            Radius::uniform(2.0),
            accent,
        );

        let ts = TextStyle::new(12.2, accent)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let tw = fonts.measure_fast(&buff.name, &ts).width + 16.0;
        let tr = Rect::new(br.x + 14.0, br.y + 7.0, tw, 20.0);
        canvas.fill_rounded_rect(
            tr,
            Radius::uniform(6.0),
            Color::rgba(accent.r, accent.g, accent.b, 24),
        );
        canvas.draw_text_fast(fonts, &buff.name, tr.x + tw * 0.5, tr.y + 10.0, &ts);

        let mut ly = br.y + 32.0;
        for line in &bl.lines {
            let mut x = br.x + 16.0;
            for span in line {
                let st = TextStyle::new(13.5, span.color)
                    .weight(if span.bold {
                        FontWeight::Bold
                    } else {
                        FontWeight::Medium
                    })
                    .anchor(TextAnchor::LeftTop);
                canvas.draw_text_fast(fonts, &span.text, x, ly, &st);
                x += fonts.measure_fast(&span.text, &st).width;
            }
            ly += 20.5;
        }
        y += bl.height + 8.0;
    }
}

fn draw_role_avatar_circle(
    canvas: &mut Canvas,
    fonts: &FontBook,
    role: &MatrixBoostRole,
    icons: &BTreeMap<String, Image>,
    rect: Rect,
) {
    let sz = rect.width.round().max(1.0) as u32;
    let r = Radius::uniform(rect.width * 0.5);
    let ec = element_color(role.element_id, None);

    let bg = LinearGradient::vertical(
        rect.y,
        rect.bottom(),
        Color::rgba(ec.r, ec.g, ec.b, 55),
        Color::from_hex(0x181E30),
    );
    canvas.fill_linear_gradient(rect, r, &bg);

    if let Some(url) = &role.avatar_url
        && let Some(img) = icons.get(url)
        && let Ok(resized) = img.resize_fit(sz, sz, FitMode::Cover, ResizeFilter::Lanczos3)
        && let Ok(mut ic) = Canvas::new(sz, sz, Color::TRANSPARENT)
    {
        ic.paste(&resized, 0, 0);
        ic.round_corners(r);
        canvas.paste(
            &ic.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    } else {
        let initial: String = role.name.chars().take(1).collect();
        canvas.draw_text_fast(
            fonts,
            &initial,
            rect.x + rect.width * 0.5,
            rect.y + rect.height * 0.5 + 1.0,
            &TextStyle::new(20.0, Color::WHITE)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }
    canvas.stroke_rounded_rect(
        rect,
        r,
        Stroke::new(1.5, Color::rgba(ec.r, ec.g, ec.b, 185)),
    );

    // 右下角内置元素微标
    if let Some(eid) = role.element_id
        && let Some(eimg) = element_badge_image(eid)
        && let Ok(resized) = eimg.resize_fit(13, 13, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let dot = Rect::new(rect.right() - 16.0, rect.bottom() - 16.0, 17.0, 17.0);
        canvas.fill_rounded_rect(dot, Radius::uniform(8.5), Color::rgba(16, 20, 34, 232));
        canvas.stroke_rounded_rect(
            dot,
            Radius::uniform(8.5),
            Stroke::new(0.85, Color::rgba(ec.r, ec.g, ec.b, 150)),
        );
        canvas.paste(&resized, (dot.x + 2.0) as i32, (dot.y + 2.0) as i32);
    }
}

fn draw_solo_role_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    group: &MatrixRoleBuffGroup,
    lines: &[Vec<StyledSpan>],
    icons: &BTreeMap<String, Image>,
    rect: Rect,
    featured: bool,
) {
    let role = &group.roles[0];
    let ec = element_color(role.element_id, None);
    let accent = if featured {
        Color::from_hex(0xC28212)
    } else {
        ec
    };
    let (bg, border) = if featured {
        (Color::from_hex(0xFFFDF5), Color::rgba(222, 170, 56, 150))
    } else {
        (Color::WHITE, Color::rgba(ec.r, ec.g, ec.b, 72))
    };

    canvas.fill_rounded_rect(rect, Radius::uniform(13.0), bg);
    canvas.stroke_rounded_rect(rect, Radius::uniform(13.0), Stroke::new(1.0, border));
    canvas.fill_rounded_rect(
        Rect::new(rect.x, rect.y + 10.0, 3.8, rect.height - 20.0),
        Radius::uniform(1.9),
        accent,
    );

    let av_sz = 56.0;
    let ar = Rect::new(
        rect.x + 14.0,
        rect.y + (rect.height - av_sz) * 0.5,
        av_sz,
        av_sz,
    );
    draw_role_avatar_circle(canvas, fonts, role, icons, ar);

    let tx = ar.right() + 12.0;
    let name_y = rect.y + 20.0;
    let name_style = TextStyle::new(15.5, Color::from_hex(0x182136))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    let name_w = fonts.measure_fast(&role.name, &name_style).width;
    canvas.draw_text_fast(fonts, &role.name, tx, name_y, &name_style);

    if featured {
        let tag = "当期特惠助力";
        let ts = TextStyle::new(11.0, Color::from_hex(0x9E6408))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let tw = fonts.measure_fast(tag, &ts).width + 14.0;
        let tr = Rect::new(tx + name_w + 8.0, name_y - 9.5, tw, 19.0);
        canvas.fill_rounded_rect(tr, Radius::uniform(6.0), Color::rgba(232, 178, 62, 34));
        canvas.draw_text_fast(fonts, tag, tr.x + tw * 0.5, name_y, &ts);
    }

    let font_sz = if featured { 13.4 } else { 12.8 };
    let line_h = if featured { 19.5 } else { 18.8 };
    let mut ly = rect.y + 34.0;
    for line in lines {
        let mut x = tx;
        for span in line {
            let st = TextStyle::new(font_sz, span.color)
                .weight(if span.bold {
                    FontWeight::Bold
                } else {
                    FontWeight::Medium
                })
                .anchor(TextAnchor::LeftTop);
            canvas.draw_text_fast(fonts, &span.text, x, ly, &st);
            x += fonts.measure_fast(&span.text, &st).width;
        }
        ly += line_h;
    }
}

fn draw_role_buffs_panel(
    canvas: &mut Canvas,
    fonts: &FontBook,
    groups: &[MatrixRoleBuffGroup],
    layout: &RoleBuffsPanelLayout,
    icons: &BTreeMap<String, Image>,
    rect: Rect,
) {
    let r = Radius::uniform(20.0);
    canvas.fill_rounded_rect(rect, r, Color::from_hex(0xF8F8FC));
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.3, Color::rgba(198, 200, 234, 185)));

    draw_matrix_crown(
        canvas,
        fonts,
        Rect::new(rect.x, rect.y, rect.width, CROWN_H),
        "本期助力角色",
        &format!("共 {} 位共鸣者", layout.total_roles),
        false,
    );

    let ix = rect.x + 14.0;
    let iw = rect.width - 28.0;
    let mut y = rect.y + CROWN_H + 12.0;

    if let Some(featured) = &layout.featured_solo {
        draw_solo_role_card(
            canvas,
            fonts,
            &groups[featured.group_idx],
            &featured.lines,
            icons,
            Rect::new(ix, y, iw, featured.height),
            true,
        );
        y += featured.height + 9.0;
    }

    let col_gap = 10.0;
    let col_w = (iw - col_gap) * 0.5;
    for (left, right, row_h) in &layout.paired_solos {
        draw_solo_role_card(
            canvas,
            fonts,
            &groups[left.group_idx],
            &left.lines,
            icons,
            Rect::new(ix, y, col_w, *row_h),
            false,
        );
        if let Some(right) = right {
            draw_solo_role_card(
                canvas,
                fonts,
                &groups[right.group_idx],
                &right.lines,
                icons,
                Rect::new(ix + col_w + col_gap, y, col_w, *row_h),
                false,
            );
        }
        y += *row_h + 9.0;
    }

    for sg in &layout.shared_groups {
        let group = &groups[sg.group_idx];
        let sr = Rect::new(ix, y, iw, sg.height);
        canvas.fill_rounded_rect(sr, Radius::uniform(13.0), Color::WHITE);
        canvas.stroke_rounded_rect(
            sr,
            Radius::uniform(13.0),
            Stroke::new(1.0, Color::rgba(116, 134, 212, 95)),
        );
        canvas.fill_rounded_rect(
            Rect::new(sr.x, sr.y + 10.0, 4.0, sr.height - 20.0),
            Radius::uniform(2.0),
            Color::from_hex(0x5264C4),
        );

        let header_h = (sg.lines.len() as f32 * 20.0 + 18.0).max(38.0);
        // 顶部左侧：共享增益描述；右侧：共 N 位共鸣者胶囊
        let mut ly = sr.y + 10.0;
        for line in &sg.lines {
            let mut x = sr.x + 16.0;
            for span in line {
                let st = TextStyle::new(13.5, span.color)
                    .weight(if span.bold {
                        FontWeight::Bold
                    } else {
                        FontWeight::Medium
                    })
                    .anchor(TextAnchor::LeftTop);
                canvas.draw_text_fast(fonts, &span.text, x, ly, &st);
                x += fonts.measure_fast(&span.text, &st).width;
            }
            ly += 20.0;
        }
        let cnt_txt = format!("{} 位共鸣者", group.roles.len());
        let cs = TextStyle::new(11.6, Color::from_hex(0x4554B0))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let cw = fonts.measure_fast(&cnt_txt, &cs).width + 16.0;
        let cr = Rect::new(sr.right() - 12.0 - cw, sr.y + 9.0, cw, 21.0);
        canvas.fill_rounded_rect(cr, Radius::uniform(7.0), Color::rgba(82, 100, 196, 22));
        canvas.draw_text_fast(fonts, &cnt_txt, cr.x + cw * 0.5, cr.y + 10.5, &cs);

        canvas.fill_rect(
            Rect::new(sr.x + 16.0, sr.y + header_h, sr.width - 28.0, 1.0),
            Color::from_hex(0xECEFF8),
        );

        // 下方水平平铺角色圆形头像 + 居中角色名
        let grid_x = sr.x + 16.0;
        let grid_w = sr.width - 32.0;
        let slot_w = grid_w / sg.cols.max(1) as f32;
        let av_sz = 54.0;
        let mut gy = sr.y + header_h + 10.0;
        for row_idx in 0..sg.rows {
            let start = row_idx * sg.cols;
            let end = (start + sg.cols).min(group.roles.len());
            for (col_idx, role) in group.roles[start..end].iter().enumerate() {
                let cx = grid_x + col_idx as f32 * slot_w + slot_w * 0.5;
                let ar = Rect::new(cx - av_sz * 0.5, gy, av_sz, av_sz);
                draw_role_avatar_circle(canvas, fonts, role, icons, ar);
                canvas.draw_text_fast(
                    fonts,
                    &role.name,
                    cx,
                    ar.bottom() + 13.0,
                    &TextStyle::new(12.2, Color::from_hex(0x28324B))
                        .weight(FontWeight::Medium)
                        .anchor(TextAnchor::Center),
                );
            }
            gy += 84.0;
        }
        y += sg.height + 9.0;
    }
}

fn draw_boss_round_panel(
    canvas: &mut Canvas,
    fonts: &FontBook,
    mode_name: &str,
    group: &MatrixRoundGroup,
    layout: &RoundGroupLayout,
    icons: &BTreeMap<String, Image>,
    rect: Rect,
) {
    let r = Radius::uniform(20.0);
    canvas.fill_rounded_rect(rect, r, Color::from_hex(0xFAF8FA));
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.4, Color::rgba(228, 194, 146, 185)));

    draw_matrix_crown(
        canvas,
        fonts,
        Rect::new(rect.x, rect.y, rect.width, CROWN_H),
        &format!("{mode_name} · 首领阵容"),
        &group.heading,
        true,
    );

    let ix = rect.x + 14.0;
    let iw = rect.width - 28.0;
    let mut y = rect.y + CROWN_H + 12.0;

    // 共通机制（上提展示一次）
    if layout.shared_h > 0.0 {
        let sr = Rect::new(ix, y, iw, layout.shared_h);
        canvas.fill_rounded_rect(sr, Radius::uniform(11.0), Color::from_hex(0xFDF8EC));
        canvas.stroke_rounded_rect(
            sr,
            Radius::uniform(11.0),
            Stroke::new(1.0, Color::rgba(218, 168, 62, 130)),
        );
        canvas.fill_rounded_rect(
            Rect::new(sr.x, sr.y + 7.0, 4.0, sr.height - 14.0),
            Radius::uniform(2.0),
            Color::from_hex(0xC68416),
        );
        let mut ly = sr.y + 8.0;
        for lines in &layout.shared_lines {
            for line in lines {
                let mut x = sr.x + 16.0;
                for span in line {
                    let st = TextStyle::new(13.0, span.color)
                        .weight(if span.bold {
                            FontWeight::Bold
                        } else {
                            FontWeight::Medium
                        })
                        .anchor(TextAnchor::LeftTop);
                    canvas.draw_text_fast(fonts, &span.text, x, ly, &st);
                    x += fonts.measure_fast(&span.text, &st).width;
                }
                ly += 19.5;
            }
        }
        y += layout.shared_h + 10.0;
    }

    // 每只首领独占一整行
    for (boss, bl) in group.bosses.iter().zip(layout.boss_rows.iter()) {
        let is_bonus = boss.kill_score > 0 || boss.name.contains("奇藏");
        let br = Rect::new(ix, y, iw, bl.height);
        let (bg, border) = if is_bonus {
            (Color::from_hex(0xFFFDF5), Color::rgba(222, 170, 56, 175))
        } else {
            (Color::WHITE, Color::from_hex(0xE6DEE8))
        };
        canvas.fill_rounded_rect(br, Radius::uniform(13.0), bg);
        canvas.stroke_rounded_rect(
            br,
            Radius::uniform(13.0),
            Stroke::new(if is_bonus { 1.35 } else { 1.0 }, border),
        );

        // 72×72 首领高清头像 + 左上序号微标
        let icon_sz = 72.0;
        let ir = Rect::new(
            br.x + 12.0,
            br.y + (br.height - icon_sz) * 0.5,
            icon_sz,
            icon_sz,
        );
        let ibg = LinearGradient::vertical(
            ir.y,
            ir.bottom(),
            if is_bonus {
                Color::from_hex(0x46351A)
            } else {
                Color::from_hex(0x2A2338)
            },
            Color::from_hex(0x141622),
        );
        canvas.fill_linear_gradient(ir, Radius::uniform(12.0), &ibg);
        if let Some(url) = &boss.icon_url
            && let Some(img) = icons.get(url)
            && let Ok(resized) = img.resize_fit(72, 72, FitMode::Cover, ResizeFilter::Lanczos3)
            && let Ok(mut ic) = Canvas::new(72, 72, Color::TRANSPARENT)
        {
            ic.paste(&resized, 0, 0);
            ic.round_corners(Radius::uniform(12.0));
            canvas.paste(&ic.into_image(), ir.x as i32, ir.y as i32);
        } else {
            // 未来版本新首领在公开 CDN 尚无立绘时，渲染带属性光晕与星环纹的精致占位纹章
            let ec = element_color(boss.element_id, boss.resistance_tag.as_deref());
            let glow = LinearGradient::vertical(
                ir.y,
                ir.bottom(),
                Color::rgba(ec.r, ec.g, ec.b, 64),
                Color::rgba(18, 20, 34, 235),
            );
            canvas.fill_linear_gradient(ir, Radius::uniform(12.0), &glow);
            let ring = Rect::new(ir.x + 11.0, ir.y + 11.0, icon_sz - 22.0, icon_sz - 22.0);
            canvas.stroke_rounded_rect(
                ring,
                Radius::uniform((icon_sz - 22.0) * 0.5),
                Stroke::new(1.1, Color::rgba(ec.r, ec.g, ec.b, 120)),
            );
            let initial: String = boss.name.chars().take(1).collect();
            canvas.draw_text_fast(
                fonts,
                &initial,
                ir.x + icon_sz * 0.5,
                ir.y + icon_sz * 0.5 + 1.0,
                &TextStyle::new(24.0, Color::WHITE)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
            if let Some(eid) = boss.element_id
                && let Some(eimg) = element_badge_image(eid)
                && let Ok(resized) =
                    eimg.resize_fit(16, 16, FitMode::Contain, ResizeFilter::Lanczos3)
            {
                let bg_dot = Rect::new(ir.right() - 21.0, ir.bottom() - 21.0, 19.0, 19.0);
                canvas.fill_rounded_rect(
                    bg_dot,
                    Radius::uniform(9.5),
                    Color::rgba(14, 16, 28, 220),
                );
                canvas.paste(&resized, (bg_dot.x + 1.5) as i32, (bg_dot.y + 1.5) as i32);
            }
        }
        canvas.stroke_rounded_rect(
            ir,
            Radius::uniform(12.0),
            Stroke::new(
                1.4,
                if is_bonus {
                    Color::rgba(232, 180, 62, 200)
                } else {
                    Color::rgba(198, 152, 92, 165)
                },
            ),
        );

        // 头像左上角波次序号（01..05）
        let num_txt = format!("{:02}", boss.index);
        let nb = Rect::new(ir.x + 2.0, ir.y + 2.0, 24.0, 17.0);
        canvas.fill_rounded_rect(
            nb,
            Radius::uniform(5.0),
            if is_bonus {
                Color::from_hex(0xC68314)
            } else {
                Color::rgba(24, 20, 38, 220)
            },
        );
        canvas.draw_text_fast(
            fonts,
            &num_txt,
            nb.x + 12.0,
            nb.y + 8.5,
            &TextStyle::new(10.5, Color::from_hex(0xFFE5A4))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );

        // 右侧首领名 + 元素抗性胶囊 + 专属机制
        let tx = ir.right() + 14.0;
        let top_y = br.y + 22.0;
        let name_style = TextStyle::new(17.5, Color::from_hex(0x182136))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        let name_w = fonts.measure_fast(&boss.name, &name_style).width;
        canvas.draw_text_fast(fonts, &boss.name, tx, top_y, &name_style);

        let mut pill_x = tx + name_w + 10.0;
        if let Some(res_tag) = &boss.resistance_tag {
            let ec = element_color(boss.element_id, Some(res_tag));
            let ps = TextStyle::new(11.8, ec)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter);
            let has_icon = boss.element_id.and_then(element_badge_image).is_some();
            let pw = fonts.measure_fast(res_tag, &ps).width + if has_icon { 30.0 } else { 16.0 };
            let pr = Rect::new(pill_x, top_y - 11.0, pw, 22.0);
            canvas.fill_rounded_rect(pr, Radius::uniform(7.0), Color::rgba(ec.r, ec.g, ec.b, 26));
            canvas.stroke_rounded_rect(
                pr,
                Radius::uniform(7.0),
                Stroke::new(0.85, Color::rgba(ec.r, ec.g, ec.b, 105)),
            );
            let mut px = pr.x + 6.0;
            if let Some(eid) = boss.element_id
                && let Some(eimg) = element_badge_image(eid)
                && let Ok(resized) =
                    eimg.resize_fit(14, 14, FitMode::Contain, ResizeFilter::Lanczos3)
            {
                canvas.paste(&resized, px as i32, (top_y - 7.0) as i32);
                px += 17.0;
            }
            canvas.draw_text_fast(fonts, res_tag, px, top_y, &ps);
            pill_x = pr.right() + 7.0;
        } else if is_bonus {
            let tag = if boss.kill_score > 0 {
                format!("全抗相同 · 击败 +{}分", boss.kill_score)
            } else {
                "全抗相同 · 奖励首领".to_owned()
            };
            let ps = TextStyle::new(11.8, Color::from_hex(0x9E6408))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center);
            let pw = fonts.measure_fast(&tag, &ps).width + 18.0;
            let pr = Rect::new(pill_x, top_y - 11.0, pw, 22.0);
            canvas.fill_rounded_rect(pr, Radius::uniform(7.0), Color::rgba(228, 174, 52, 36));
            canvas.stroke_rounded_rect(
                pr,
                Radius::uniform(7.0),
                Stroke::new(0.9, Color::rgba(198, 138, 22, 140)),
            );
            canvas.draw_text_fast(fonts, &tag, pr.x + pw * 0.5, top_y, &ps);
            pill_x = pr.right() + 7.0;
        }
        // 非常态防御档位徽章（仅 3 级高防 / 1 级低防显示）
        if boss.defense_level != EnemyDefenseLevel::Normal {
            let (label, bg, bd, fg) = match boss.defense_level {
                EnemyDefenseLevel::Elevated => (
                    "3级高防",
                    Color::rgba(208, 56, 44, 28),
                    Color::rgba(208, 56, 44, 130),
                    Color::from_hex(0xB82E24),
                ),
                EnemyDefenseLevel::Reduced => (
                    "1级低防",
                    Color::rgba(20, 130, 107, 26),
                    Color::rgba(20, 130, 107, 120),
                    Color::from_hex(0x0E735E),
                ),
                EnemyDefenseLevel::Normal => unreachable!(),
            };
            let ds = TextStyle::new(11.6, fg)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center);
            let dw = fonts.measure_fast(label, &ds).width + 16.0;
            if pill_x + dw <= br.right() - 12.0 {
                let dr = Rect::new(pill_x, top_y - 11.0, dw, 22.0);
                canvas.fill_rounded_rect(dr, Radius::uniform(7.0), bg);
                canvas.stroke_rounded_rect(dr, Radius::uniform(7.0), Stroke::new(0.85, bd));
                canvas.draw_text_fast(fonts, label, dr.x + dw * 0.5, top_y, &ds);
                pill_x = dr.right() + 7.0;
            }
        }
        // 推荐体系徽章（如 谐度破坏体系 / 同奏体系）
        for feat in boss.recommend_features.iter().take(2) {
            if feat.contains("通用") {
                continue;
            }
            let fs = TextStyle::new(11.4, Color::from_hex(0x4656A6))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center);
            let fw = fonts.measure_fast(feat, &fs).width + 14.0;
            if pill_x + fw <= br.right() - 12.0 {
                let fr = Rect::new(pill_x, top_y - 10.5, fw, 21.0);
                canvas.fill_rounded_rect(fr, Radius::uniform(7.0), Color::rgba(78, 96, 186, 20));
                canvas.stroke_rounded_rect(
                    fr,
                    Radius::uniform(7.0),
                    Stroke::new(0.8, Color::rgba(78, 96, 186, 85)),
                );
                canvas.draw_text_fast(fonts, feat, fr.x + fw * 0.5, top_y, &fs);
                pill_x = fr.right() + 6.0;
            }
        }

        let mut ly = br.y + 39.0;
        for (_, lines) in &bl.trait_blocks {
            for line in lines {
                let mut x = tx;
                for span in line {
                    let st = TextStyle::new(13.2, span.color)
                        .weight(if span.bold {
                            FontWeight::Bold
                        } else {
                            FontWeight::Medium
                        })
                        .anchor(TextAnchor::LeftTop);
                    canvas.draw_text_fast(fonts, &span.text, x, ly, &st);
                    x += fonts.measure_fast(&span.text, &st).width;
                }
                ly += 20.0;
            }
            ly += 4.0;
        }
        y += bl.height + 9.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        abyss::tower_schedule_card::decode_schedule_images,
        integrations::public_content::schedules::{PublicSeason, ScheduleItems, ScheduleKind},
    };
    use std::sync::Arc;

    #[test]
    fn deduplicates_identical_matrix_rounds_and_hoists_shared_buff() {
        let sample_path = "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f/scratch/matrix_sample.json";
        if let Ok(raw) = std::fs::read_to_string(sample_path) {
            let parsed: Value = serde_json::from_str(&raw).unwrap();
            let s = &parsed["season"];
            let snapshot = ScheduleSnapshot {
                kind: ScheduleKind::Matrix,
                season: PublicSeason {
                    id: s["Season"].as_u64().unwrap() as u32,
                    name: s["Name"].as_str().map(ToOwned::to_owned),
                    start: None,
                    finish: None,
                    declared_current: None,
                },
                selection_note: "当前期次".to_owned(),
                detail: parsed["detail"].clone(),
                items: ScheduleItems::default(),
            };
            let data = build_matrix_schedule_data(&snapshot).unwrap();
            assert_eq!(data.cycle_name, "S3第一阶段");
            assert!(!data.season_theme.contains("WheelTower"));
            assert_eq!(data.round_groups.len(), 1);
            assert_eq!(data.round_groups[0].bosses.len(), 5);
            assert_eq!(data.round_groups[0].shared_traits.len(), 1);
        }
    }

    #[test]
    fn normalizes_encore_s3_urls_and_groups_boost_roles() {
        assert_eq!(
            normalize_encore_asset_url(
                "https://api-v2.encore.moe/resource/Data/Game/Aki/UI/T_Boss.webp"
            )
            .as_deref(),
            Some("https://s3-storage-api.encore.moe/resource/Data/Game/Aki/UI/T_Boss.webp")
        );
        assert_eq!(
            normalize_encore_asset_url(
                "/Game/Aki/UI/UIResources/UiActivity/Image/Activity32/MowingTower/BossTex/T_LevelModeBoss22.T_LevelModeBoss22"
            )
            .as_deref(),
            Some(
                "https://s3-storage-api.encore.moe/resource/Data/Game/Aki/UI/UIResources/UiActivity/Image/Activity32/MowingTower/BossTex/T_LevelModeBoss22.webp"
            )
        );

        let detail = serde_json::json!({
            "Season": 10,
            "CycleName": "S3第一阶段",
            "SeasonName": "心明魇灭",
            "Roles": [
                {
                    "Id": 1308,
                    "EnhanceSkillDesc": [{ "Key": 6, "Value": "角色拥有额外疲劳值<span style=\"color:#ffd12f;\">（限S3第1阶段）</span>。" }],
                    "RoleInfo": { "Name": "丽贝卡", "ElementId": 3, "RoleHeadIconCircle": "https://api-v2.encore.moe/resource/Data/a.webp" }
                },
                {
                    "Id": 1304,
                    "EnhanceSkillDesc": [{ "Key": 6, "Value": "角色最终伤害提升25%。" }],
                    "RoleInfo": { "Name": "今汐", "ElementId": 5, "RoleHeadIconCircle": "https://api-v2.encore.moe/resource/Data/b.webp" }
                },
                {
                    "Id": 1205,
                    "EnhanceSkillDesc": [{ "Key": 6, "Value": "角色最终伤害提升25%。" }],
                    "RoleInfo": { "Name": "长离", "ElementId": 2, "RoleHeadIconCircle": "https://api-v2.encore.moe/resource/Data/c.webp" }
                }
            ],
            "Levels": [{
                "Name": "奇点扩张",
                "Diff": 1,
                "NewTowerBuffs": [],
                "Waves": [{
                    "Round": 1,
                    "Wave": 1,
                    "Name": "海维夏",
                    "MonsterLevel": 100,
                    "ElementId": 5,
                    "SmallIcon": "",
                    "SmallIconInModeView": "https://api-v2.encore.moe/resource/Data/Game/T_22.webp",
                    "Tags": [{ "Name": "衍射抗性" }],
                    "RecommendTeamFeature": [{ "Name": "谐度破坏体系" }],
                    "ShowBuffIds": []
                }]
            }]
        });
        let snapshot = ScheduleSnapshot {
            kind: ScheduleKind::Matrix,
            season: PublicSeason {
                id: 10,
                name: Some("S3第一阶段".into()),
                start: None,
                finish: None,
                declared_current: None,
            },
            selection_note: "当前期次".into(),
            detail,
            items: ScheduleItems::default(),
        };
        let data = build_matrix_schedule_data(&snapshot).unwrap();
        assert_eq!(data.season_theme, "心明魇灭");
        assert_eq!(data.role_buff_groups.len(), 2);
        assert_eq!(data.role_buff_groups[0].roles.len(), 1);
        assert_eq!(data.role_buff_groups[1].roles.len(), 2);
        assert_eq!(
            data.round_groups[0].bosses[0].icon_url.as_deref(),
            Some("https://s3-storage-api.encore.moe/resource/Data/Game/T_22.webp")
        );
        assert_eq!(
            data.round_groups[0].bosses[0].recommend_features,
            vec!["谐度破坏体系"]
        );
        assert_eq!(
            data.round_groups[0].bosses[0].defense_level,
            EnemyDefenseLevel::Normal
        );
    }

    #[test]
    fn classifies_matrix_boss_defense_tiers_and_renders_elevated_badge() {
        let detail = serde_json::json!({
            "Season": 11,
            "CycleName": "S4第一阶段",
            "SeasonName": "测试赛季",
            "Levels": [{
                "Name": "奇点扩张",
                "Diff": 1,
                "NewTowerBuffs": [],
                "Waves": [
                    {
                        "Round": 1,
                        "Wave": 1,
                        "Name": "波莱莫斯",
                        "MonsterLevel": 100,
                        "ElementId": 6,
                        "Tags": [{ "Name": "湮灭抗性" }],
                        "whiteGreenProps": [
                            { "key": "Lv", "value": 100 },
                            { "key": "Def", "value": 3184 }
                        ],
                        "ShowBuffIds": []
                    },
                    {
                        "Round": 1,
                        "Wave": 2,
                        "Name": "无常凶鹭",
                        "MonsterLevel": 120,
                        "ElementId": 6,
                        "Tags": [{ "Name": "湮灭抗性" }],
                        "whiteGreenProps": [
                            { "key": "Lv", "value": 120 },
                            { "key": "Def", "value": 1592 }
                        ],
                        "ShowBuffIds": []
                    }
                ]
            }]
        });
        let snapshot = ScheduleSnapshot {
            kind: ScheduleKind::Matrix,
            season: PublicSeason {
                id: 11,
                name: Some("S4第一阶段".into()),
                start: None,
                finish: None,
                declared_current: None,
            },
            selection_note: "当前期次".into(),
            detail,
            items: ScheduleItems::default(),
        };
        let data = build_matrix_schedule_data(&snapshot).unwrap();
        assert_eq!(
            data.round_groups[0].bosses[0].defense_level,
            EnemyDefenseLevel::Elevated
        );
        assert_eq!(
            data.round_groups[0].bosses[1].defense_level,
            EnemyDefenseLevel::Normal,
            "Lv.120 封顶 Def=1592 仍应判定为 2 级常态"
        );
        let png = render_matrix_schedule_card_with_output(
            &data,
            &BTreeMap::new(),
            &ImageOutputSettings::default(),
        )
        .unwrap();
        assert!(!png.is_empty());
    }

    #[test]
    #[ignore = "手工预览：直连 encore.moe 正式接口抓取第10期完整矩阵数据（含13位助力角色与全部S3首领头像）并渲染预览图"]
    fn render_matrix_schedule_preview_to_artifacts() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (detail, raw_map) = rt.block_on(async {
            let client = reqwest::Client::builder()
                .user_agent("Mozilla/5.0")
                .timeout(std::time::Duration::from_secs(20))
                .build()
                .unwrap();
            let detail: Value = client
                .get("https://api-v2.encore.moe/api/zh-Hans/dpmatrix/10")
                .send()
                .await
                .expect("fetch live dpmatrix/10")
                .json()
                .await
                .expect("parse live dpmatrix/10");
            let snapshot = ScheduleSnapshot {
                kind: ScheduleKind::Matrix,
                season: PublicSeason {
                    id: 10,
                    name: detail["Name"].as_str().map(ToOwned::to_owned),
                    start: None,
                    finish: None,
                    declared_current: None,
                },
                selection_note: "当前期次".to_owned(),
                detail: detail.clone(),
                items: ScheduleItems::default(),
            };
            let data = build_matrix_schedule_data(&snapshot).expect("build data");
            let urls = collect_matrix_icon_urls(&data);
            let mut map: BTreeMap<String, Arc<[u8]>> = BTreeMap::new();
            for url in &urls {
                if let Ok(resp) = client.get(url).send().await
                    && resp.status().is_success()
                    && let Ok(bytes) = resp.bytes().await
                {
                    map.insert(url.clone(), Arc::from(bytes.as_ref()));
                }
            }
            (detail, map)
        });

        let snapshot = ScheduleSnapshot {
            kind: ScheduleKind::Matrix,
            season: PublicSeason {
                id: 10,
                name: detail["Name"].as_str().map(ToOwned::to_owned),
                start: None,
                finish: None,
                declared_current: None,
            },
            selection_note: "当前期次".to_owned(),
            detail,
            items: ScheduleItems::default(),
        };
        let data = build_matrix_schedule_data(&snapshot).expect("build data");
        assert_eq!(data.season_theme, "心明魇灭");
        assert!(
            data.role_buff_groups
                .iter()
                .map(|g| g.roles.len())
                .sum::<usize>()
                >= 10,
            "应解析出本期全部助力角色"
        );
        let icons = decode_schedule_images(&raw_map);
        assert!(
            icons.len() >= 18,
            "应成功解码全部 5 只 S3 首领头像与 13 位助力角色头像，实际: {}",
            icons.len()
        );

        let png =
            render_matrix_schedule_card_with_output(&data, &icons, &ImageOutputSettings::default())
                .expect("render matrix schedule card");
        let out_path = "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f/wuwann_matrix_schedule_v2.png";
        std::fs::write(out_path, png).expect("write preview");
    }
}
