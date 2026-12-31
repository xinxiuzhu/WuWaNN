//! 角色培养规划（`ww<角色名>养成 / 培养 / 材料 / 培养成本`，含在线库存缺口与静态估算）
//! 高定一图流画册绘制器（纯 `nuono-canvas`）。
//!
//! 视觉与排版规范（1080px 宽，第一性原理去重合并 + 游戏级物品格）：
//! - 顶栏 Hero（212px）：雪原白日断环官方实景 + Apple 清透光学微虚化；
//!   单角色查询时左侧融入高清角色羽化半身立绘（与 `ww角色排行` 同级高级感），
//!   右侧悬浮核心 KPI（贝币需求 / 待补材料数）；
//! - 角色目标卡：角色头像与等级目标 + 武器卡 + 5 项大号主动技能目标条（`6 → 10`）；
//! - 合并式材料墙（7 列 136×146px）：
//!   - 在线模式彻底消除「缺口/合成/总需」重复刷屏：单张物品格同时呈现 `缺 X`、右上角 `可合 Y` 徽标
//!     以及底部 `总需 Z` 副注；背包已齐材料归入下方轻柔「背包已齐」区，零重复；
//!   - 74×74 超大真实图标填满品质光晕框，底部镶嵌鸣潮游戏级高亮品质棱线（5★金/4★紫/3★蓝/2★绿/1★灰）。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

use anyhow::Result;
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use super::{
    calculator::validate_online_result,
    model::{DevelopMaterialCost, DevelopOnlinePlan, DevelopReport},
};
use crate::{
    catalog::{Catalog, CatalogKind},
    graphics::encode_canvas,
    integrations::kuro::{KuroBatchRoleCost, KuroCultivateCost},
    render::theme::{
        ElementPalette, NUM_FONT_FAMILY, draw_apple_glass_sheen, draw_atmospheric_background,
        draw_nuono_footer, prepare_apple_hero_backdrop, wuwann_font_book,
    },
};

const CANVAS_WIDTH: u32 = 1080;
const MARGIN_X: f32 = 24.0;
const TOP_Y: f32 = 24.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

const HERO_H: f32 = 212.0;
const ROLE_CARD_H: f32 = 214.0;
const ROLE_CARD_GAP: f32 = 14.0;

const MAT_COLS: usize = 7;
const MAT_GAP_X: f32 = 10.0;
const MAT_GAP_Y: f32 = 12.0;
const MAT_TILE_W: f32 = (CONTENT_W - 32.0 - MAT_GAP_X * (MAT_COLS as f32 - 1.0)) / MAT_COLS as f32;
const MAT_TILE_H: f32 = 146.0;

const SKILL_KINDS: [&str; 5] = ["常态攻击", "共鸣技能", "共鸣解放", "变奏技能", "共鸣回路"];

/// 单项材料视图（支持合并展示缺口、合成台可合数与总消耗）。
#[derive(Clone, Debug)]
pub(crate) struct MaterialTileView {
    pub id: u32,
    pub name: String,
    pub quantity: u64,
    pub total_quantity: Option<u64>,
    pub synthetic_quantity: Option<u64>,
    pub quality: u32,
    pub icon_url: Option<String>,
}

/// 材料分组语义。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MaterialSectionTone {
    Missing,
    Ready,
    Total,
}

/// 材料墙板块。
#[derive(Clone, Debug)]
pub(crate) struct MaterialSectionView {
    pub title: String,
    pub subtitle: String,
    pub tone: MaterialSectionTone,
    pub empty_message: Option<String>,
    pub items: Vec<MaterialTileView>,
}

/// 单项主动技能目标。
#[derive(Clone, Debug)]
pub(crate) struct SkillTargetView {
    pub label: String,
    pub start: u32,
    pub target: u32,
}

/// 武器目标信息。
#[derive(Clone, Debug)]
pub(crate) struct WeaponTargetView {
    pub id: u32,
    pub name: String,
    pub star_level: u32,
    pub start: u32,
    pub target: u32,
    pub estimated: bool,
}

/// 单个角色的培养目标卡片视图。
#[derive(Clone, Debug)]
pub(crate) struct RoleTargetView {
    pub role_id: u32,
    pub name: String,
    pub start_level: u32,
    pub target_level: u32,
    pub source_tag: String,
    pub skills: Vec<SkillTargetView>,
    pub pending_branches: usize,
    pub weapon: Option<WeaponTargetView>,
    pub breakdown_summary: Option<String>,
}

/// 整张培养规划画册数据。
#[derive(Clone, Debug)]
pub(crate) struct DevelopCardData {
    pub is_online: bool,
    pub hero_role_id: Option<u32>,
    pub title: String,
    pub badge_text: String,
    pub subtitle: String,
    pub kpi_shell_label: String,
    pub kpi_shell_value: String,
    pub kpi_shell_sub: String,
    pub kpi_count_label: String,
    pub kpi_count_value: String,
    pub kpi_count_sub: String,
    pub roles: Vec<RoleTargetView>,
    pub sections: Vec<MaterialSectionView>,
    pub notice: Option<String>,
    pub footnote: String,
}

/// 画册渲染所需的并发预加载图像集合。
#[derive(Default)]
pub(crate) struct DevelopCardMedia {
    pub hero_artwork: Option<Image>,
    pub characters: BTreeMap<u32, Image>,
    pub weapons: BTreeMap<u32, Image>,
    pub materials: BTreeMap<u32, Image>,
}

/// 待外层并发预加载的图像请求。
pub(crate) struct DevelopMediaRequests {
    pub hero_role_id: Option<u32>,
    pub characters: Vec<(u32, String)>,
    pub weapons: Vec<(u32, String)>,
    pub materials: Vec<(u32, Option<String>)>,
}

impl DevelopCardData {
    pub(crate) fn media_requests(&self) -> DevelopMediaRequests {
        let mut char_seen = BTreeSet::new();
        let mut weap_seen = BTreeSet::new();
        let mut mat_seen = BTreeMap::<u32, Option<String>>::new();
        let mut characters = Vec::new();
        let mut weapons = Vec::new();

        for role in &self.roles {
            if role.role_id > 0 && char_seen.insert(role.role_id) {
                characters.push((role.role_id, role.name.clone()));
            }
            if let Some(w) = &role.weapon
                && w.id > 0
                && weap_seen.insert(w.id)
            {
                weapons.push((w.id, w.name.clone()));
            }
        }
        for section in &self.sections {
            for item in &section.items {
                if item.id > 0 {
                    mat_seen
                        .entry(item.id)
                        .and_modify(|existing| {
                            if existing.is_none() && item.icon_url.is_some() {
                                *existing = item.icon_url.clone();
                            }
                        })
                        .or_insert_with(|| item.icon_url.clone());
                }
            }
        }

        DevelopMediaRequests {
            hero_role_id: self.hero_role_id,
            characters,
            weapons,
            materials: mat_seen.into_iter().collect(),
        }
    }
}

fn develop_hero_bg() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            Image::decode(include_bytes!("../../assets/develop/bg_develop_hero.jpg")).ok()
        })
        .as_ref()
}

// ──────────────────────────── 视图数据构造 ────────────────────────────

pub(crate) fn build_static_card_data(uid: Option<&str>, report: &DevelopReport) -> DevelopCardData {
    let roles: Vec<RoleTargetView> = report
        .roles
        .iter()
        .map(|role| {
            let mut skills = Vec::new();
            let mut pending_branches = 0usize;
            for skill in &role.skills {
                if skill.target_level == 1 {
                    if skill.start_level == 0 {
                        pending_branches += 1;
                    }
                } else if skills.len() < 5 {
                    skills.push(SkillTargetView {
                        label: short_skill_kind(&skill.kind),
                        start: skill.start_level,
                        target: skill.target_level,
                    });
                }
            }
            let source_tag = if role.live_detail {
                "实时面板".to_owned()
            } else if role.checked_at.is_some() {
                "已存面板".to_owned()
            } else {
                "初始估算".to_owned()
            };
            let weapon = role.weapon.as_ref().map(|w| WeaponTargetView {
                id: w.id,
                name: w.name.clone(),
                star_level: w.star_level,
                start: w.start_level,
                target: w.target_level,
                estimated: w.estimated,
            });
            let mut parts = Vec::new();
            let role_sc = shell_credit_of_static(&role.role_costs);
            let skill_sc = shell_credit_of_static(&role.skill_costs);
            let weap_sc = shell_credit_of_static(&role.weapon_costs);
            if role_sc > 0 {
                parts.push(format!("角色突破 {} 贝币", format_compact_count(role_sc)));
            }
            if skill_sc > 0 {
                parts.push(format!("技能升级 {} 贝币", format_compact_count(skill_sc)));
            }
            if weap_sc > 0 {
                parts.push(format!("武器培养 {} 贝币", format_compact_count(weap_sc)));
            }
            let breakdown_summary = if parts.is_empty() {
                Some("当前角色与技能已达目标等级，无额外消耗".to_owned())
            } else {
                Some(parts.join("  ·  "))
            };
            RoleTargetView {
                role_id: role.role_id,
                name: role.name.clone(),
                start_level: role.start_level,
                target_level: role.target_level,
                source_tag,
                skills,
                pending_branches,
                weapon,
                breakdown_summary,
            }
        })
        .collect();

    let total_tiles = sort_material_tiles(
        report
            .total
            .iter()
            .filter(|c| c.quantity > 0)
            .map(static_cost_to_tile)
            .collect(),
    );
    let shell_total = shell_credit_of_tiles(&total_tiles);
    let hero_role_id = (roles.len() == 1).then(|| roles[0].role_id);

    let title = if roles.len() == 1 {
        format!("{} · 养成规划", roles[0].name)
    } else {
        format!(
            "{} / {} 联合养成",
            roles.first().map_or("角色", |r| r.name.as_str()),
            roles.get(1).map_or("角色", |r| r.name.as_str())
        )
    };
    let uid_text = uid
        .map(|u| format!("UID {u}"))
        .unwrap_or_else(|| "离线目录估算".to_owned());
    let notice = report
        .notes
        .iter()
        .rev()
        .find(|n| !n.trim().is_empty())
        .cloned();

    let section_title = if roles.len() == 2 {
        "双角色培养材料合计".to_owned()
    } else {
        "培养材料总计".to_owned()
    };

    DevelopCardData {
        is_online: false,
        hero_role_id,
        title,
        badge_text: "静态估算".to_owned(),
        subtitle: format!("{uid_text}  ·  目标 Lv.90 满技能  ·  未扣除背包库存"),
        kpi_shell_label: "贝币总消耗".to_owned(),
        kpi_shell_value: if shell_total > 0 {
            format_compact_count(shell_total)
        } else {
            "0".to_owned()
        },
        kpi_shell_sub: "含角色、技能与武器".to_owned(),
        kpi_count_label: "所需材料".to_owned(),
        kpi_count_value: format!("{} 种", total_tiles.len()),
        kpi_count_sub: "静态估算总量".to_owned(),
        roles,
        sections: vec![MaterialSectionView {
            title: section_title,
            subtitle: "按品质降序排列 · 合并角色突破、技能及武器需求".to_owned(),
            tone: MaterialSectionTone::Total,
            empty_message: Some("所有规划目标均已达成，无需额外培养材料".to_owned()),
            items: total_tiles,
        }],
        notice,
        footnote: format!(
            "静态培养成本估算 · 目录 v{} · 登录绑定后可直接查询背包缺口",
            report.catalog_version
        ),
    }
}

pub(crate) fn build_online_card_data(
    uid: &str,
    batch: &KuroBatchRoleCost,
    plan: &DevelopOnlinePlan,
    catalog: &Catalog,
) -> DevelopCardData {
    let valid = validate_online_result(plan, batch).is_ok();
    let roles: Vec<RoleTargetView> = plan
        .requests
        .iter()
        .map(|req| {
            let role_entry = catalog.entry_for(CatalogKind::Character, req.role_id);
            let role_name = role_entry
                .map(|e| e.name.clone())
                .unwrap_or_else(|| format!("角色 {}", req.role_id));
            let skills: Vec<SkillTargetView> = req
                .skill_level_up_list
                .iter()
                .enumerate()
                .take(5)
                .map(|(idx, sk)| SkillTargetView {
                    label: SKILL_KINDS.get(idx).copied().unwrap_or("技能").to_owned(),
                    start: sk.start_level,
                    target: sk.end_level,
                })
                .collect();
            let weapon = req.weapon_id.map(|wid| {
                let w_entry = catalog.entry_for(CatalogKind::Weapon, wid);
                let star = w_entry
                    .and_then(|e| e.data.get("starLevel").or_else(|| e.data.get("rarity")))
                    .and_then(|v| v.as_u64())
                    .and_then(|v| u32::try_from(v).ok())
                    .unwrap_or(5);
                WeaponTargetView {
                    id: wid,
                    name: w_entry
                        .map(|e| e.name.clone())
                        .unwrap_or_else(|| format!("武器 {wid}")),
                    star_level: star,
                    start: req.weapon_start_level,
                    target: req.weapon_end_level,
                    estimated: false,
                }
            });
            RoleTargetView {
                role_id: req.role_id,
                name: role_name,
                start_level: req.role_start_level,
                target_level: req.role_end_level,
                source_tag: "库洛在线".to_owned(),
                skills,
                pending_branches: req.advance_skill_list.len(),
                weapon,
                breakdown_summary: None,
            }
        })
        .collect();

    let hero_role_id = (roles.len() == 1).then(|| roles[0].role_id);
    let title = if roles.len() == 1 {
        format!("{} · 在线养成", roles[0].name)
    } else {
        format!(
            "{} / {} 联合养成",
            roles.first().map_or("角色", |r| r.name.as_str()),
            roles.get(1).map_or("角色", |r| r.name.as_str())
        )
    };

    if !valid {
        return DevelopCardData {
            is_online: true,
            hero_role_id,
            title,
            badge_text: "在线异常".to_owned(),
            subtitle: format!("UID {uid}  ·  服务端返回不完整，可加「本地」查询估算"),
            kpi_shell_label: "仍缺贝币".to_owned(),
            kpi_shell_value: "--".to_owned(),
            kpi_shell_sub: "服务端返回不完整".to_owned(),
            kpi_count_label: "待补材料".to_owned(),
            kpi_count_value: "--".to_owned(),
            kpi_count_sub: "请稍后重试".to_owned(),
            roles,
            sections: Vec::new(),
            notice: Some(
                "在线培养记录不完整或与请求范围不一致，请加「本地」改用静态估算。".to_owned(),
            ),
            footnote: "在线培养报告 · 可发送 ww<角色名>养成 本地 查看静态成本".to_owned(),
        };
    }

    let missing_map = collect_online_cost_map(batch, OnlineCostKind::Missing, catalog);
    let synthetic_map = collect_online_cost_map(batch, OnlineCostKind::Synthetic, catalog);
    let total_map = collect_online_cost_map(batch, OnlineCostKind::All, catalog);

    // 第一性原理合并视图：把「仍缺」「可合成」「总需」合到同一张物品格，彻底消灭 2 倍重复展示
    let mut missing_tiles = Vec::new();
    let mut ready_tiles = Vec::new();
    let mut all_keys: BTreeSet<String> = BTreeSet::new();
    all_keys.extend(missing_map.keys().cloned());
    all_keys.extend(total_map.keys().cloned());

    for key in all_keys {
        if let Some(miss) = missing_map.get(&key) {
            let mut tile = miss.clone();
            tile.total_quantity = total_map.get(&key).map(|t| t.quantity);
            tile.synthetic_quantity = synthetic_map.get(&key).map(|s| s.quantity);
            missing_tiles.push(tile);
        } else if let Some(tot) = total_map.get(&key) {
            let mut tile = tot.clone();
            tile.total_quantity = Some(tot.quantity);
            ready_tiles.push(tile);
        }
    }

    let missing_tiles = sort_material_tiles(missing_tiles);
    let ready_tiles = sort_material_tiles(ready_tiles);
    let missing_shell = shell_credit_of_tiles(&missing_tiles);
    let total_shell: u64 = total_map
        .values()
        .filter(|t| is_shell_credit(t.id, &t.name))
        .map(|t| t.quantity)
        .sum();

    let mut sections = Vec::new();
    sections.push(MaterialSectionView {
        title: if roles.len() == 2 {
            "待补材料合计".to_owned()
        } else {
            "待补材料清单".to_owned()
        },
        subtitle: "单格直显缺口、可合成数与总需求 · 优先补刷以下材料".to_owned(),
        tone: MaterialSectionTone::Missing,
        empty_message: Some("背包材料充足，当前规划无需补刷！".to_owned()),
        items: missing_tiles.clone(),
    });
    if !ready_tiles.is_empty() {
        sections.push(MaterialSectionView {
            title: "背包已备齐".to_owned(),
            subtitle: "以下材料当前库存已满足本次升级需求，无需再刷".to_owned(),
            tone: MaterialSectionTone::Ready,
            empty_message: None,
            items: ready_tiles,
        });
    }

    let notice = plan.notes.iter().find(|n| !n.trim().is_empty()).cloned();

    DevelopCardData {
        is_online: true,
        hero_role_id,
        title,
        badge_text: "库存实时核对".to_owned(),
        subtitle: format!("UID {uid}  ·  已扣除背包现有库存并标出可合成项"),
        kpi_shell_label: "仍缺贝币".to_owned(),
        kpi_shell_value: if missing_shell > 0 {
            format_compact_count(missing_shell)
        } else {
            "充足".to_owned()
        },
        kpi_shell_sub: format!("总消耗 {}", format_compact_count(total_shell)),
        kpi_count_label: "待补种类".to_owned(),
        kpi_count_value: if missing_tiles.is_empty() {
            "已齐".to_owned()
        } else {
            format!("{} 种", missing_tiles.len())
        },
        kpi_count_sub: format!(
            "总计涉及 {} 种材料",
            total_map.len().max(missing_tiles.len())
        ),
        roles,
        sections,
        notice,
        footnote: "在线培养报告 · 数据源自库洛官方养成计算器 · 加「本地」可看离线估算".to_owned(),
    }
}

#[derive(Clone, Copy)]
enum OnlineCostKind {
    Missing,
    Synthetic,
    All,
}

fn collect_online_cost_map(
    batch: &KuroBatchRoleCost,
    kind: OnlineCostKind,
    catalog: &Catalog,
) -> BTreeMap<String, MaterialTileView> {
    let mut merged: BTreeMap<String, MaterialTileView> = BTreeMap::new();
    for detail in batch.cost_list.as_deref().unwrap_or(&[]) {
        let list: &[KuroCultivateCost] = match kind {
            OnlineCostKind::Missing => detail.missing_cost.as_deref().unwrap_or(&[]),
            OnlineCostKind::Synthetic => detail.synthetic.as_deref().unwrap_or(&[]),
            OnlineCostKind::All => detail.all_cost.as_deref().unwrap_or(&[]),
        };
        for item in list {
            let qty = item.num.unwrap_or(0);
            if qty == 0 {
                continue;
            }
            let raw_id = item.id.as_deref().unwrap_or("").trim();
            let numeric_id = raw_id.parse::<u32>().unwrap_or(0);
            let key = if !raw_id.is_empty() {
                raw_id.to_owned()
            } else {
                item.name.clone().unwrap_or_else(|| "unknown".to_owned())
            };
            let cat_entry = (numeric_id > 0)
                .then(|| catalog.entry_for(CatalogKind::Material, numeric_id))
                .flatten();
            let name = item
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .or_else(|| cat_entry.map(|e| e.name.clone()))
                .unwrap_or_else(|| format!("材料 {raw_id}"));
            let quality = item
                .quality
                .or_else(|| {
                    cat_entry
                        .and_then(|e| e.data.get("rarity")?.as_u64())
                        .and_then(|v| u32::try_from(v).ok())
                })
                .unwrap_or(3);
            let icon_url = item
                .icon_url
                .as_deref()
                .map(str::trim)
                .filter(|u| u.starts_with("https://"))
                .map(ToOwned::to_owned);

            merged
                .entry(key)
                .and_modify(|existing| {
                    existing.quantity = existing.quantity.saturating_add(qty);
                    if existing.icon_url.is_none() && icon_url.is_some() {
                        existing.icon_url = icon_url.clone();
                    }
                })
                .or_insert(MaterialTileView {
                    id: numeric_id,
                    name,
                    quantity: qty,
                    total_quantity: None,
                    synthetic_quantity: None,
                    quality,
                    icon_url,
                });
        }
    }
    merged
}

fn static_cost_to_tile(cost: &DevelopMaterialCost) -> MaterialTileView {
    MaterialTileView {
        id: cost.id,
        name: cost.name.clone(),
        quantity: cost.quantity,
        total_quantity: None,
        synthetic_quantity: None,
        quality: cost.quality.unwrap_or(3),
        icon_url: None,
    }
}

fn sort_material_tiles(mut items: Vec<MaterialTileView>) -> Vec<MaterialTileView> {
    items.sort_by(|a, b| {
        let a_shell = is_shell_credit(a.id, &a.name);
        let b_shell = is_shell_credit(b.id, &b.name);
        b_shell
            .cmp(&a_shell)
            .then_with(|| b.quality.cmp(&a.quality))
            .then_with(|| b.quantity.cmp(&a.quantity))
            .then_with(|| a.id.cmp(&b.id))
    });
    items
}

fn is_shell_credit(id: u32, name: &str) -> bool {
    id == 2 || name == "贝币"
}

fn shell_credit_of_static(costs: &[DevelopMaterialCost]) -> u64 {
    costs
        .iter()
        .filter(|c| is_shell_credit(c.id, &c.name))
        .map(|c| c.quantity)
        .sum()
}

fn shell_credit_of_tiles(tiles: &[MaterialTileView]) -> u64 {
    tiles
        .iter()
        .filter(|c| is_shell_credit(c.id, &c.name))
        .map(|c| c.quantity)
        .sum()
}

fn short_skill_kind(kind: &str) -> String {
    if kind.contains("常态") {
        "常态攻击".to_owned()
    } else if kind.contains("技能") && !kind.contains("变奏") {
        "共鸣技能".to_owned()
    } else if kind.contains("解放") {
        "共鸣解放".to_owned()
    } else if kind.contains("变奏") {
        "变奏技能".to_owned()
    } else if kind.contains("回路") {
        "共鸣回路".to_owned()
    } else {
        kind.to_owned()
    }
}

// ──────────────────────────── 主渲染入口 ────────────────────────────

pub(crate) fn render_develop_card_with_output(
    data: &DevelopCardData,
    media: &DevelopCardMedia,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_develop_card_canvas(data, media)?;
    encode_canvas(canvas, output)
}

fn section_height(section: &MaterialSectionView) -> f32 {
    if section.items.is_empty() {
        118.0
    } else {
        let rows = section.items.len().div_ceil(MAT_COLS);
        60.0 + rows as f32 * MAT_TILE_H + rows.saturating_sub(1) as f32 * MAT_GAP_Y + 18.0
    }
}

#[cfg(test)]
pub(crate) fn render_develop_card_rgba(
    data: &DevelopCardData,
    media: &DevelopCardMedia,
) -> Result<RgbaImage> {
    let canvas = render_develop_card_canvas(data, media)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("养成画布转换失败"))
}

fn render_develop_card_canvas(data: &DevelopCardData, media: &DevelopCardMedia) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(1);

    let roles_h = if data.roles.is_empty() {
        0.0
    } else {
        data.roles.len() as f32 * ROLE_CARD_H
            + data.roles.len().saturating_sub(1) as f32 * ROLE_CARD_GAP
            + 18.0
    };
    let notice_h = if data.notice.is_some() {
        46.0 + 14.0
    } else {
        0.0
    };
    let sections_h: f32 = data.sections.iter().map(section_height).sum::<f32>()
        + data.sections.len().saturating_sub(1) as f32 * 16.0;
    let foot_note_h = 26.0;
    let total_h = (TOP_Y
        + HERO_H
        + 18.0
        + notice_h
        + roles_h
        + sections_h
        + 14.0
        + foot_note_h
        + 16.0
        + 62.0)
        .ceil() as u32;

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_top)?;
    draw_atmospheric_background(&mut canvas, &palette);

    let mut y = TOP_Y;
    draw_develop_hero(&mut canvas, fonts, data, media.hero_artwork.as_ref(), y);
    y += HERO_H + 18.0;

    if let Some(notice) = &data.notice {
        let nrect = Rect::new(MARGIN_X, y, CONTENT_W, 46.0);
        let nr = Radius::uniform(14.0);
        canvas.fill_rounded_rect(nrect, nr, Color::rgba(242, 248, 255, 240));
        canvas.stroke_rounded_rect(nrect, nr, Stroke::new(1.0, Color::rgba(64, 124, 198, 72)));
        canvas.fill_rounded_rect(
            Rect::new(nrect.x + 14.0, nrect.y + 12.0, 4.0, 22.0),
            Radius::uniform(2.0),
            Color::from_hex(0x2F78C8),
        );
        canvas.draw_text_fast(
            fonts,
            notice,
            nrect.x + 28.0,
            nrect.y + 23.0,
            &TextStyle::new(13.2, Color::from_hex(0x2C4A70))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter)
                .max_width(CONTENT_W - 44.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
        y += 46.0 + 14.0;
    }

    for (idx, role) in data.roles.iter().enumerate() {
        draw_role_target_card(
            &mut canvas,
            fonts,
            Rect::new(MARGIN_X, y, CONTENT_W, ROLE_CARD_H),
            role,
            media,
        );
        y += ROLE_CARD_H;
        if idx + 1 < data.roles.len() {
            y += ROLE_CARD_GAP;
        }
    }
    if !data.roles.is_empty() {
        y += 18.0;
    }

    for (idx, section) in data.sections.iter().enumerate() {
        let sh = section_height(section);
        draw_material_section(
            &mut canvas,
            fonts,
            Rect::new(MARGIN_X, y, CONTENT_W, sh),
            section,
            media,
        );
        y += sh;
        if idx + 1 < data.sections.len() {
            y += 16.0;
        }
    }

    y += 14.0;
    canvas.draw_text_fast(
        fonts,
        &data.footnote,
        MARGIN_X + CONTENT_W * 0.5,
        y + 10.0,
        &TextStyle::new(12.5, Color::from_hex(0x687A92))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
    y += foot_note_h;

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, y + 16.0, CONTENT_W);

    Ok(canvas)
}

// ──────────────────────────── 主角羽化立绘 + 雪原断环 Hero ────────────────────────────

fn prepare_hero_portrait(art: &Image, box_w: u32, box_h: u32) -> Option<Image> {
    let src_w = art.width();
    let src_h = art.height();
    if src_w < 32 || src_h < 32 {
        return None;
    }
    let (crop_x, crop_y, crop_w, crop_h) = if src_h as f32 > src_w as f32 * 1.15 {
        let target_h = ((src_w as f32) * (box_h as f32 / box_w as f32) * 1.16)
            .round()
            .min(src_h as f32) as u32;
        let top_offset = ((src_h as f32) * 0.04).round() as u32;
        let cy = top_offset.min(src_h.saturating_sub(target_h));
        (0, cy, src_w, target_h.max(32))
    } else {
        let target_ratio = box_w as f32 / box_h as f32;
        let src_ratio = src_w as f32 / src_h as f32;
        if src_ratio > target_ratio {
            let tw = ((src_h as f32) * target_ratio).round().min(src_w as f32) as u32;
            let cx = (src_w.saturating_sub(tw)) / 2;
            (cx, 0, tw.max(32), src_h)
        } else {
            let th = ((src_w as f32) / target_ratio).round().min(src_h as f32) as u32;
            let cy = ((src_h.saturating_sub(th)) as f32 * 0.18).round() as u32;
            (0, cy, src_w, th.max(32))
        }
    };
    let cropped = art.crop(crop_x, crop_y, crop_w, crop_h).ok()?;
    let resized = cropped
        .resize_fit(box_w, box_h, FitMode::Cover, ResizeFilter::Lanczos3)
        .ok()?;
    let w = resized.width();
    let h = resized.height();
    let mut rgba = resized.to_rgba8();
    let fade_start = (w as f32 * 0.62) as usize;
    let fade_span = (w as usize).saturating_sub(fade_start).max(1) as f32;
    for y in 0..h as usize {
        for x in fade_start..w as usize {
            let t = ((x - fade_start) as f32 / fade_span).clamp(0.0, 1.0);
            let keep = (1.0 - t * t * (3.0 - 2.0 * t)).clamp(0.0, 1.0);
            let idx = (y * w as usize + x) * 4 + 3;
            rgba[idx] = ((rgba[idx] as f32) * keep).round() as u8;
        }
    }
    Image::from_rgba8(w, h, rgba).ok()
}

fn draw_develop_hero(
    canvas: &mut Canvas,
    fonts: &FontBook,
    data: &DevelopCardData,
    hero_artwork: Option<&Image>,
    y: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, HERO_H);
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 2.0, rect.y + 7.0, rect.width, rect.height),
        Radius::uniform(22.0),
        Color::rgba(16, 28, 48, 50),
    );

    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    let (badge_bg, badge_fg, top_a, top_b) = if data.is_online {
        (
            Color::from_hex(0xA6F2D4),
            Color::from_hex(0x0D3828),
            Color::from_hex(0x9EF2D2),
            Color::rgba(156, 214, 255, 175),
        )
    } else {
        (
            Color::from_hex(0xD8EBFF),
            Color::from_hex(0x123258),
            Color::from_hex(0xB8DCFF),
            Color::rgba(220, 236, 255, 170),
        )
    };

    if let Ok(mut hero) = Canvas::new(cw, ch, Color::from_hex(0x16243A)) {
        if let Some(bg) = develop_hero_bg()
            && let Some(frosted) = prepare_apple_hero_backdrop(bg, cw, ch, 3.6)
        {
            hero.paste(&frosted, 0, 0);
        }
        let veil = LinearGradient::horizontal(
            0.0,
            cw as f32,
            Color::rgba(14, 26, 46, 108),
            Color::rgba(10, 18, 34, 174),
        );
        hero.fill_linear_gradient(
            Rect::new(0.0, 0.0, cw as f32, ch as f32),
            Radius::ZERO,
            &veil,
        );
        draw_apple_glass_sheen(&mut hero, cw as f32);
        let top_line = LinearGradient::horizontal(0.0, cw as f32, top_a, top_b);
        hero.fill_linear_gradient(Rect::new(0.0, 0.0, cw as f32, 2.5), Radius::ZERO, &top_line);

        // 单角色查询时左侧融入高清羽化角色立绘
        let has_art = hero_artwork
            .and_then(|art| prepare_hero_portrait(art, 232, ch))
            .map(|feathered| {
                hero.fill_circle(110.0, ch as f32 * 0.5, 96.0, Color::rgba(176, 224, 255, 36));
                hero.paste(&feathered, 0, 0);
            })
            .is_some();

        let lx = if has_art { 204.0 } else { 34.0 };
        let title_y = 82.0;
        let title_size = if has_art { 30.0 } else { 34.0 };
        let title_max_w = if has_art { 342.0 } else { 420.0 };
        let title_style = TextStyle::new(title_size, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter)
            .max_width(title_max_w)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 });
        hero.draw_text_fast(fonts, &data.title, lx, title_y, &title_style);
        let tw = fonts
            .measure_fast(&data.title, &title_style)
            .width
            .min(title_max_w);

        let bs = TextStyle::new(12.8, badge_fg)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let bw = fonts.measure_fast(&data.badge_text, &bs).width + 20.0;
        let brect = Rect::new(lx + tw + 12.0, title_y - 13.5, bw, 27.0);
        hero.fill_rounded_rect(brect, Radius::uniform(13.5), badge_bg);
        hero.draw_text_fast(fonts, &data.badge_text, brect.x + bw * 0.5, title_y, &bs);

        hero.draw_text_fast(
            fonts,
            &data.subtitle,
            lx,
            132.0,
            &TextStyle::new(14.5, Color::rgba(226, 238, 252, 226))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter)
                .max_width(if has_art { 410.0 } else { 520.0 })
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );

        // 右侧两组超大核心 KPI（贝币需求 / 待补材料）
        let split_x = cw as f32 - 356.0;
        hero.stroke_line(
            Point::new(split_x, 44.0),
            Point::new(split_x, ch as f32 - 44.0),
            Stroke::new(1.0, Color::rgba(232, 244, 255, 58)),
        );

        let lbl_style = TextStyle::new(12.8, Color::rgba(210, 226, 246, 218))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter);
        let foot_style = TextStyle::new(12.2, Color::rgba(216, 230, 246, 194))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter);

        let c1 = split_x + 30.0;
        hero.draw_text_fast(fonts, &data.kpi_shell_label, c1, 60.0, &lbl_style);
        hero.draw_text_fast(
            fonts,
            &data.kpi_shell_value,
            c1,
            106.0,
            &TextStyle::new(36.0, Color::from_hex(0xFFE394))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        hero.draw_text_fast(fonts, &data.kpi_shell_sub, c1, 148.0, &foot_style);

        let c2 = split_x + 204.0;
        hero.draw_text_fast(fonts, &data.kpi_count_label, c2, 60.0, &lbl_style);
        hero.draw_text_fast(
            fonts,
            &data.kpi_count_value,
            c2,
            106.0,
            &TextStyle::new(36.0, Color::from_hex(0xB8F2DC))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        hero.draw_text_fast(fonts, &data.kpi_count_sub, c2, 148.0, &foot_style);

        hero.round_corners(Radius::uniform(22.0));
        canvas.paste(&hero.into_image(), rect.x as i32, rect.y as i32);
    }

    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(22.0),
        Stroke::new(1.2, Color::rgba(220, 238, 255, 96)),
    );
}

// ──────────────────────────── 角色养成目标卡 ────────────────────────────

fn draw_role_target_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    role: &RoleTargetView,
    media: &DevelopCardMedia,
) {
    let r = Radius::uniform(18.0);
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.0, rect.y + 3.0, rect.width, rect.height),
        r,
        Color::rgba(18, 30, 52, 12),
    );
    canvas.fill_rounded_rect(rect, r, Color::rgba(255, 255, 255, 248));
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.0, Color::rgba(24, 40, 68, 22)));

    let pad = 18.0;
    let avatar_sz = 68.0;
    let av_rect = Rect::new(rect.x + pad, rect.y + pad, avatar_sz, avatar_sz);
    draw_rounded_artwork(
        canvas,
        fonts,
        av_rect,
        Radius::uniform(14.0),
        media.characters.get(&role.role_id),
        &role.name,
        Color::from_hex(0x28436A),
    );

    let nx = av_rect.right() + 16.0;
    let ny = av_rect.y + 22.0;
    let name_style = TextStyle::new(23.0, Color::from_hex(0x162238))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, &role.name, nx, ny, &name_style);
    let nw = fonts.measure_fast(&role.name, &name_style).width;

    let tag_style = TextStyle::new(11.5, Color::from_hex(0x2A5B96))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let tw = fonts.measure_fast(&role.source_tag, &tag_style).width + 16.0;
    let trect = Rect::new(nx + nw + 10.0, ny - 11.0, tw, 22.0);
    canvas.fill_rounded_rect(trect, Radius::uniform(11.0), Color::rgba(47, 111, 228, 22));
    canvas.draw_text_fast(fonts, &role.source_tag, trect.x + tw * 0.5, ny, &tag_style);

    let lvl_txt = if role.start_level >= role.target_level {
        format!("Lv.{} 已满级", role.start_level)
    } else {
        format!("Lv.{}  →  Lv.{}", role.start_level, role.target_level)
    };
    let lvl_col = if role.start_level >= role.target_level {
        Color::from_hex(0x178063)
    } else {
        Color::from_hex(0x1F5AA8)
    };
    let branch_txt = if role.pending_branches == 0 {
        "固有/属性侧枝已全开".to_owned()
    } else {
        format!("待解锁侧枝 {} 项", role.pending_branches)
    };
    canvas.draw_text_fast(
        fonts,
        &lvl_txt,
        nx,
        av_rect.y + 52.0,
        &TextStyle::new(15.5, lvl_col)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    let lw = fonts
        .measure_fast(
            &lvl_txt,
            &TextStyle::new(15.5, lvl_col)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold),
        )
        .width;
    canvas.draw_text_fast(
        fonts,
        &format!("·   {branch_txt}"),
        nx + lw + 12.0,
        av_rect.y + 52.0,
        &TextStyle::new(13.2, Color::from_hex(0x5E6E86))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    // 右侧武器小卡
    let weapon_w = 318.0;
    let weapon_rect = Rect::new(rect.right() - pad - weapon_w, rect.y + 16.0, weapon_w, 70.0);
    canvas.fill_rounded_rect(
        weapon_rect,
        Radius::uniform(13.0),
        Color::from_hex(0xF6F8FC),
    );
    canvas.stroke_rounded_rect(
        weapon_rect,
        Radius::uniform(13.0),
        Stroke::new(1.0, Color::rgba(28, 44, 72, 20)),
    );
    if let Some(w) = &role.weapon {
        let icon_rect = Rect::new(weapon_rect.x + 8.0, weapon_rect.y + 8.0, 54.0, 54.0);
        let (q_top, q_bot, q_edge, _) = quality_palette(w.star_level);
        let qg = LinearGradient::vertical(icon_rect.y, icon_rect.bottom(), q_top, q_bot);
        canvas.fill_linear_gradient(icon_rect, Radius::uniform(10.0), &qg);
        if let Some(img) = media.weapons.get(&w.id)
            && let Ok(resized) = img.resize_fit(50, 50, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            let ox = icon_rect.x + (icon_rect.width - resized.width() as f32) * 0.5;
            let oy = icon_rect.y + (icon_rect.height - resized.height() as f32) * 0.5;
            canvas.paste(&resized, ox.round() as i32, oy.round() as i32);
        } else {
            let ch: String = w.name.chars().take(1).collect();
            canvas.draw_text_fast(
                fonts,
                &ch,
                icon_rect.x + 27.0,
                icon_rect.y + 27.0,
                &TextStyle::new(20.0, Color::WHITE)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }
        canvas.stroke_rounded_rect(icon_rect, Radius::uniform(10.0), Stroke::new(1.1, q_edge));

        let wx = icon_rect.right() + 12.0;
        let w_max = weapon_rect.right() - wx - 10.0;
        canvas.draw_text_fast(
            fonts,
            &w.name,
            wx,
            weapon_rect.y + 23.0,
            &TextStyle::new(15.2, Color::from_hex(0x162238))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter)
                .max_width(w_max)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
        let w_lvl = if w.start >= w.target {
            format!("{}★  Lv.{} 已满", w.star_level, w.start)
        } else if w.estimated {
            format!(
                "{}★  Lv.{} → {}（专武估算）",
                w.star_level, w.start, w.target
            )
        } else {
            format!("{}★  Lv.{} → Lv.{}", w.star_level, w.start, w.target)
        };
        canvas.draw_text_fast(
            fonts,
            &w_lvl,
            wx,
            weapon_rect.y + 47.0,
            &TextStyle::new(12.8, Color::from_hex(0x52647C))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter)
                .max_width(w_max)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
    } else {
        canvas.draw_text_fast(
            fonts,
            "未纳入武器培养成本",
            weapon_rect.x + weapon_rect.width * 0.5,
            weapon_rect.y + weapon_rect.height * 0.5,
            &TextStyle::new(13.0, Color::from_hex(0x7C8CA4))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
    }

    // 中部：5 项大号主动技能目标条
    let sk_y = rect.y + 102.0;
    let sk_h = 70.0;
    let sk_gap = 10.0;
    let sk_w = (rect.width - pad * 2.0 - sk_gap * 4.0) / 5.0;
    for (idx, default_kind) in SKILL_KINDS.iter().enumerate() {
        let sx = rect.x + pad + idx as f32 * (sk_w + sk_gap);
        let srect = Rect::new(sx, sk_y, sk_w, sk_h);
        let skill = role.skills.get(idx);
        let label = skill.map_or(*default_kind, |s| s.label.as_str());
        let (start, target) = skill.map_or((1, 10), |s| (s.start, s.target));
        let maxed = start >= target;

        let (bg, border, val_col) = if maxed {
            (
                Color::rgba(232, 248, 241, 224),
                Color::rgba(30, 156, 123, 56),
                Color::from_hex(0x16785E),
            )
        } else {
            (
                Color::from_hex(0xF6F8FC),
                Color::rgba(28, 44, 72, 20),
                Color::from_hex(0x162238),
            )
        };
        canvas.fill_rounded_rect(srect, Radius::uniform(12.0), bg);
        canvas.stroke_rounded_rect(srect, Radius::uniform(12.0), Stroke::new(1.0, border));

        canvas.draw_text_fast(
            fonts,
            label,
            srect.x + 12.0,
            srect.y + 17.0,
            &TextStyle::new(12.4, Color::from_hex(0x5E6E86))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );
        let val_str = if maxed {
            format!("Lv.{start} 已满")
        } else {
            format!("{start}  →  {target}")
        };
        canvas.draw_text_fast(
            fonts,
            &val_str,
            srect.x + 12.0,
            srect.y + 42.0,
            &TextStyle::new(if maxed { 16.5 } else { 19.0 }, val_col)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );

        let bar_x = srect.x + 12.0;
        let bar_y = srect.bottom() - 9.0;
        let bar_w = srect.width - 24.0;
        canvas.fill_rounded_rect(
            Rect::new(bar_x, bar_y, bar_w, 3.8),
            Radius::uniform(1.9),
            Color::rgba(24, 38, 64, 22),
        );
        let ratio = (start as f32 / target.max(1) as f32).clamp(0.0, 1.0);
        if ratio > 0.0 {
            let fill_col = if maxed {
                Color::from_hex(0x1E9C7B)
            } else {
                Color::from_hex(0x3B7FE0)
            };
            canvas.fill_rounded_rect(
                Rect::new(bar_x, bar_y, (bar_w * ratio).max(4.0), 3.8),
                Radius::uniform(1.9),
                fill_col,
            );
        }
    }

    let summary = role
        .breakdown_summary
        .as_deref()
        .unwrap_or("已按账号当前等级与技能进度同步计算目标差额");
    canvas.draw_text_fast(
        fonts,
        summary,
        rect.x + pad + 2.0,
        rect.bottom() - 18.0,
        &TextStyle::new(12.2, Color::from_hex(0x667890))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter)
            .max_width(rect.width - pad * 2.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );
}

// ──────────────────────────── 合并式材料物品格墙 ────────────────────────────

fn draw_material_section(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    section: &MaterialSectionView,
    media: &DevelopCardMedia,
) {
    let r = Radius::uniform(18.0);
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.0, rect.y + 3.0, rect.width, rect.height),
        r,
        Color::rgba(18, 30, 52, 12),
    );
    canvas.fill_rounded_rect(rect, r, Color::rgba(255, 255, 255, 248));
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.0, Color::rgba(24, 40, 68, 22)));

    let accent = match section.tone {
        MaterialSectionTone::Missing => Color::from_hex(0xC83A56),
        MaterialSectionTone::Ready => Color::from_hex(0x1E9C7B),
        MaterialSectionTone::Total => Color::from_hex(0x2F6FE4),
    };

    let pad_x = 16.0;
    let hy = rect.y + 30.0;
    canvas.fill_rounded_rect(
        Rect::new(rect.x + pad_x, hy - 10.0, 5.0, 20.0),
        Radius::uniform(2.5),
        accent,
    );
    let title_style = TextStyle::new(18.5, Color::from_hex(0x162238))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(
        fonts,
        &section.title,
        rect.x + pad_x + 14.0,
        hy,
        &title_style,
    );
    let tw = fonts.measure_fast(&section.title, &title_style).width;

    canvas.draw_text_fast(
        fonts,
        &section.subtitle,
        rect.x + pad_x + 14.0 + tw + 14.0,
        hy + 0.5,
        &TextStyle::new(12.5, Color::from_hex(0x6E7E96))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    let count_txt = format!("{} 种", section.items.len());
    let cs = TextStyle::new(12.2, accent)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let cw = fonts.measure_fast(&count_txt, &cs).width + 18.0;
    let pill = Rect::new(rect.right() - pad_x - cw, hy - 11.5, cw, 23.0);
    canvas.fill_rounded_rect(pill, Radius::uniform(11.5), accent.with_opacity(0.11));
    canvas.draw_text_fast(fonts, &count_txt, pill.x + cw * 0.5, hy, &cs);

    if section.items.is_empty() {
        let msg = section
            .empty_message
            .as_deref()
            .unwrap_or("此项暂无材料记录");
        let banner = Rect::new(
            rect.x + pad_x,
            rect.y + 56.0,
            rect.width - pad_x * 2.0,
            44.0,
        );
        canvas.fill_rounded_rect(
            banner,
            Radius::uniform(12.0),
            Color::rgba(232, 248, 241, 224),
        );
        canvas.stroke_rounded_rect(
            banner,
            Radius::uniform(12.0),
            Stroke::new(1.0, Color::rgba(30, 156, 123, 56)),
        );
        canvas.draw_text_fast(
            fonts,
            msg,
            banner.x + banner.width * 0.5,
            banner.y + banner.height * 0.5,
            &TextStyle::new(14.5, Color::from_hex(0x16785E))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
        return;
    }

    let grid_y = rect.y + 60.0;
    for (idx, item) in section.items.iter().enumerate() {
        let col = idx % MAT_COLS;
        let row = idx / MAT_COLS;
        let tx = rect.x + pad_x + col as f32 * (MAT_TILE_W + MAT_GAP_X);
        let ty = grid_y + row as f32 * (MAT_TILE_H + MAT_GAP_Y);
        draw_material_tile(
            canvas,
            fonts,
            Rect::new(tx, ty, MAT_TILE_W, MAT_TILE_H),
            item,
            section.tone,
            media.materials.get(&item.id),
        );
    }
}

fn draw_material_tile(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    item: &MaterialTileView,
    tone: MaterialSectionTone,
    icon: Option<&Image>,
) {
    let r = Radius::uniform(12.0);
    let art_h = 88.0;
    let bar_h = 24.0;
    let (q_top, q_bot, q_rim, q_stripe) = quality_palette(item.quality);

    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    if let Ok(mut tile) = Canvas::new(cw, ch, Color::WHITE) {
        // 顶部品质光晕区（已齐材料降低饱和度轻柔显示）
        let (top_c, bot_c) = if tone == MaterialSectionTone::Ready {
            (q_top.with_opacity(0.68), q_bot.with_opacity(0.76))
        } else {
            (q_top, q_bot)
        };
        let grad = LinearGradient::vertical(0.0, art_h, top_c, bot_c);
        tile.fill_linear_gradient(Rect::new(0.0, 0.0, cw as f32, art_h), Radius::ZERO, &grad);

        // 74×74 超大真实图标填满画框
        if let Some(img) = icon
            && let Ok(resized) = img.resize_fit(74, 74, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            let ox = (cw as f32 - resized.width() as f32) * 0.5;
            let oy = (art_h - 3.0 - resized.height() as f32) * 0.5;
            tile.paste(&resized, ox.round() as i32, oy.round() as i32);
        } else {
            let cx = cw as f32 * 0.5;
            let cy = (art_h - 3.0) * 0.5;
            tile.fill_circle(cx, cy, 26.0, Color::rgba(255, 255, 255, 58));
            let short: String = item.name.chars().take(1).collect();
            tile.draw_text_fast(
                fonts,
                &short,
                cx,
                cy,
                &TextStyle::new(23.0, Color::WHITE)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }

        // 游戏级底部高亮品质棱线（取代杂乱圆点）
        tile.fill_rect(Rect::new(0.0, art_h - 3.5, cw as f32, 3.5), q_stripe);

        // 在线模式：若该缺口材料可在合成台直接合成，右上角直贴翡翠「可合 X」徽标
        if tone == MaterialSectionTone::Missing
            && let Some(syn) = item.synthetic_quantity
            && syn > 0
        {
            let syn_txt = format!("可合 {}", format_compact_count(syn));
            let ss = TextStyle::new(10.6, Color::WHITE)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center);
            let sw = (fonts.measure_fast(&syn_txt, &ss).width + 12.0).min(cw as f32 - 10.0);
            let srect = Rect::new(cw as f32 - sw - 5.0, 5.0, sw, 19.0);
            tile.fill_rounded_rect(srect, Radius::uniform(9.5), Color::from_hex(0x168A6C));
            tile.stroke_rounded_rect(
                srect,
                Radius::uniform(9.5),
                Stroke::new(1.0, Color::rgba(255, 255, 255, 190)),
            );
            tile.draw_text_fast(fonts, &syn_txt, srect.x + sw * 0.5, srect.y + 9.5, &ss);
        }

        // 中部语义数量横条
        let (bar_bg, bar_fg, qty_txt) = match tone {
            MaterialSectionTone::Missing => (
                Color::from_hex(0xFCE7EC),
                Color::from_hex(0xB42342),
                format!("缺 {}", format_compact_count(item.quantity)),
            ),
            MaterialSectionTone::Ready => (
                Color::from_hex(0xE4F7F0),
                Color::from_hex(0x14745A),
                format!("已齐 · 需{}", format_compact_count(item.quantity)),
            ),
            MaterialSectionTone::Total => (
                Color::from_hex(0xEEF3FA),
                Color::from_hex(0x1D2E48),
                format!("× {}", format_compact_count(item.quantity)),
            ),
        };
        tile.fill_rect(Rect::new(0.0, art_h, cw as f32, bar_h), bar_bg);
        tile.draw_text_fast(
            fonts,
            &qty_txt,
            cw as f32 * 0.5,
            art_h + bar_h * 0.5,
            &TextStyle::new(13.2, bar_fg)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center)
                .max_width(cw as f32 - 8.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );

        // 底部洁白名牌区（在线缺口同时带总需对比，一目了然）
        let footer_top = art_h + bar_h;
        let footer_h = ch as f32 - footer_top;
        if tone == MaterialSectionTone::Missing
            && let Some(tot) = item.total_quantity
            && tot > item.quantity
        {
            tile.draw_text_fast(
                fonts,
                &item.name,
                cw as f32 * 0.5,
                footer_top + 11.0,
                &TextStyle::new(11.4, Color::from_hex(0x28364C))
                    .weight(FontWeight::SemiBold)
                    .anchor(TextAnchor::Center)
                    .max_width(cw as f32 - 10.0)
                    .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
            );
            tile.draw_text_fast(
                fonts,
                &format!("总需 {}", format_compact_count(tot)),
                cw as f32 * 0.5,
                footer_top + 24.5,
                &TextStyle::new(10.2, Color::from_hex(0x7B8AA2))
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::Center),
            );
        } else {
            tile.draw_text_fast(
                fonts,
                &item.name,
                cw as f32 * 0.5,
                footer_top + footer_h * 0.5,
                &TextStyle::new(12.0, Color::from_hex(0x28364C))
                    .weight(FontWeight::SemiBold)
                    .anchor(TextAnchor::Center)
                    .max_width(cw as f32 - 10.0)
                    .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
            );
        }

        tile.round_corners(r);
        canvas.paste(
            &tile.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.0, q_rim));
}

fn draw_rounded_artwork(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    radius: Radius,
    image: Option<&Image>,
    fallback_name: &str,
    fallback_bg: Color,
) {
    let w = rect.width.round() as u32;
    let h = rect.height.round() as u32;
    if let Some(img) = image
        && let Ok(mut cv) = Canvas::new(w, h, fallback_bg)
        && let Ok(resized) = img.resize_fit(w, h, FitMode::Cover, ResizeFilter::Lanczos3)
    {
        cv.paste(&resized, 0, 0);
        cv.round_corners(radius);
        canvas.paste(
            &cv.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    } else {
        canvas.fill_rounded_rect(rect, radius, fallback_bg);
        let short: String = fallback_name.chars().take(1).collect();
        canvas.draw_text_fast(
            fonts,
            &short,
            rect.x + rect.width * 0.5,
            rect.y + rect.height * 0.5,
            &TextStyle::new(24.0, Color::WHITE)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }
    canvas.stroke_rounded_rect(rect, radius, Stroke::new(1.1, Color::rgba(24, 38, 64, 38)));
}

/// 鸣潮游戏 5★~1★ 物品品质梯度底色、外框色与高亮底部品质棱线色。
fn quality_palette(quality: u32) -> (Color, Color, Color, Color) {
    match quality {
        5 => (
            Color::from_hex(0xD4922A),
            Color::from_hex(0xF6D686),
            Color::rgba(206, 150, 44, 122),
            Color::from_hex(0xF5B82E),
        ),
        4 => (
            Color::from_hex(0x7B4EB8),
            Color::from_hex(0xC6A6F2),
            Color::rgba(130, 88, 194, 112),
            Color::from_hex(0xA66BF0),
        ),
        3 => (
            Color::from_hex(0x3679C0),
            Color::from_hex(0x90C8F6),
            Color::rgba(62, 128, 198, 102),
            Color::from_hex(0x4EA2F2),
        ),
        2 => (
            Color::from_hex(0x2B8B6A),
            Color::from_hex(0x86D8B8),
            Color::rgba(46, 146, 110, 98),
            Color::from_hex(0x3AC292),
        ),
        _ => (
            Color::from_hex(0x6C7A8E),
            Color::from_hex(0xB8C4D4),
            Color::rgba(110, 126, 148, 88),
            Color::from_hex(0x94A4BA),
        ),
    }
}

fn format_compact_count(n: u64) -> String {
    if n >= 100_000 {
        let wan = n as f64 / 10_000.0;
        if (wan - wan.round()).abs() < 0.05 {
            format!("{}万", wan.round() as u64)
        } else {
            format!("{wan:.1}万")
        }
    } else if n >= 10_000 {
        let wan = n as f64 / 10_000.0;
        format!("{wan:.2}万")
    } else {
        let s = n.to_string();
        let bytes = s.as_bytes();
        let mut out = String::with_capacity(s.len() + s.len() / 3);
        for (idx, &b) in bytes.iter().enumerate() {
            if idx > 0 && (bytes.len() - idx).is_multiple_of(3) {
                out.push(',');
            }
            out.push(b as char);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_online_data() -> DevelopCardData {
        let missing = sort_material_tiles(vec![
            MaterialTileView {
                id: 2,
                name: "贝币".into(),
                quantity: 1_284_000,
                total_quantity: Some(3_054_000),
                synthetic_quantity: None,
                quality: 3,
                icon_url: None,
            },
            MaterialTileView {
                id: 43020014,
                name: "海蚀嵌合体239".into(),
                quantity: 28,
                total_quantity: Some(67),
                synthetic_quantity: Some(12),
                quality: 5,
                icon_url: None,
            },
            MaterialTileView {
                id: 41300015,
                name: "特级共鸣促剂".into(),
                quantity: 42,
                total_quantity: Some(122),
                synthetic_quantity: None,
                quality: 5,
                icon_url: None,
            },
            MaterialTileView {
                id: 41100024,
                name: "全频聚核".into(),
                quantity: 16,
                total_quantity: Some(40),
                synthetic_quantity: Some(9),
                quality: 5,
                icon_url: None,
            },
            MaterialTileView {
                id: 43010004,
                name: "特级能源核心".into(),
                quantity: 18,
                total_quantity: Some(36),
                synthetic_quantity: None,
                quality: 5,
                icon_url: None,
            },
            MaterialTileView {
                id: 41400144,
                name: "冥扉的欢觑".into(),
                quantity: 14,
                total_quantity: Some(26),
                synthetic_quantity: None,
                quality: 4,
                icon_url: None,
            },
            MaterialTileView {
                id: 43020013,
                name: "海蚀嵌合体235".into(),
                quantity: 19,
                total_quantity: Some(55),
                synthetic_quantity: None,
                quality: 4,
                icon_url: None,
            },
            MaterialTileView {
                id: 41100023,
                name: "高频聚核".into(),
                quantity: 22,
                total_quantity: Some(52),
                synthetic_quantity: None,
                quality: 4,
                icon_url: None,
            },
            MaterialTileView {
                id: 42601010,
                name: "剑菖蒲".into(),
                quantity: 31,
                total_quantity: Some(60),
                synthetic_quantity: None,
                quality: 1,
                icon_url: None,
            },
        ]);
        let ready = sort_material_tiles(vec![
            MaterialTileView {
                id: 43020012,
                name: "海蚀嵌合体226".into(),
                quantity: 28,
                total_quantity: Some(28),
                synthetic_quantity: None,
                quality: 3,
                icon_url: None,
            },
            MaterialTileView {
                id: 41100022,
                name: "中频聚核".into(),
                quantity: 29,
                total_quantity: Some(29),
                synthetic_quantity: None,
                quality: 3,
                icon_url: None,
            },
            MaterialTileView {
                id: 43020011,
                name: "海蚀嵌合体210".into(),
                quantity: 25,
                total_quantity: Some(25),
                synthetic_quantity: None,
                quality: 2,
                icon_url: None,
            },
            MaterialTileView {
                id: 41100021,
                name: "低频聚核".into(),
                quantity: 25,
                total_quantity: Some(25),
                synthetic_quantity: None,
                quality: 2,
                icon_url: None,
            },
        ]);

        DevelopCardData {
            is_online: true,
            hero_role_id: Some(1409),
            title: "卡提希娅 · 在线养成".to_owned(),
            badge_text: "库存实时核对".to_owned(),
            subtitle: "UID 104352819  ·  已扣除背包现有库存并标出可合成项".to_owned(),
            kpi_shell_label: "仍缺贝币".to_owned(),
            kpi_shell_value: "128.4万".to_owned(),
            kpi_shell_sub: "总消耗 305.4万".to_owned(),
            kpi_count_label: "待补种类".to_owned(),
            kpi_count_value: "9 种".to_owned(),
            kpi_count_sub: "总计涉及 13 种材料".to_owned(),
            roles: vec![RoleTargetView {
                role_id: 1409,
                name: "卡提希娅".to_owned(),
                start_level: 70,
                target_level: 90,
                source_tag: "库洛在线".to_owned(),
                skills: vec![
                    SkillTargetView {
                        label: "常态攻击".into(),
                        start: 6,
                        target: 10,
                    },
                    SkillTargetView {
                        label: "共鸣技能".into(),
                        start: 8,
                        target: 10,
                    },
                    SkillTargetView {
                        label: "共鸣解放".into(),
                        start: 10,
                        target: 10,
                    },
                    SkillTargetView {
                        label: "变奏技能".into(),
                        start: 6,
                        target: 10,
                    },
                    SkillTargetView {
                        label: "共鸣回路".into(),
                        start: 9,
                        target: 10,
                    },
                ],
                pending_branches: 3,
                weapon: Some(WeaponTargetView {
                    id: 21020056,
                    name: "不屈命定之冠".to_owned(),
                    star_level: 5,
                    start: 80,
                    target: 90,
                    estimated: false,
                }),
                breakdown_summary: Some(
                    "角色突破 17万贝币  ·  技能升级 203万贝币  ·  武器培养 33万贝币".to_owned(),
                ),
            }],
            sections: vec![
                MaterialSectionView {
                    title: "待补材料清单".to_owned(),
                    subtitle: "单格直显缺口、可合成数与总需求 · 优先补刷以下材料".to_owned(),
                    tone: MaterialSectionTone::Missing,
                    empty_message: None,
                    items: missing,
                },
                MaterialSectionView {
                    title: "背包已备齐".to_owned(),
                    subtitle: "以下材料当前库存已满足本次升级需求，无需再刷".to_owned(),
                    tone: MaterialSectionTone::Ready,
                    empty_message: None,
                    items: ready,
                },
            ],
            notice: None,
            footnote: "在线培养报告 · 数据源自库洛官方养成计算器 · 加「本地」可看离线估算"
                .to_owned(),
        }
    }

    #[test]
    fn renders_develop_card_in_memory() {
        let data = sample_online_data();
        let img = render_develop_card_rgba(&data, &DevelopCardMedia::default()).unwrap();
        assert_eq!(img.width(), CANVAS_WIDTH);
    }

    #[test]
    #[ignore]
    fn render_develop_preview_to_artifacts() {
        let out_dir = std::path::Path::new(
            "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f",
        );
        let res_root = std::path::Path::new(
            "/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource",
        );
        let data = sample_online_data();
        let reqs = data.media_requests();
        let mut media = DevelopCardMedia::default();

        if let Some(hero_id) = reqs.hero_role_id {
            let art_path = res_root.join(format!("role_pile/role_pile_{hero_id}.png"));
            if let Ok(b) = std::fs::read(&art_path)
                && let Ok(img) = Image::decode(&b)
            {
                media.hero_artwork = Some(img);
            }
        }
        for (id, _) in &reqs.characters {
            let p = res_root.join(format!("waves_avatar/role_head_{id}.png"));
            if let Ok(b) = std::fs::read(&p)
                && let Ok(img) = Image::decode(&b)
            {
                media.characters.insert(*id, img);
            }
        }
        for (id, _) in &reqs.weapons {
            let p = res_root.join(format!("waves_weapon/weapon_{id}.png"));
            if let Ok(b) = std::fs::read(&p)
                && let Ok(img) = Image::decode(&b)
            {
                media.weapons.insert(*id, img);
            }
        }
        let fallback_mats = [
            2_u32, 41, 41100024, 41100023, 41100022, 41100021, 43020014, 43020013, 43020012,
            43020011, 43010004,
        ];
        for (idx, (id, _)) in reqs.materials.iter().enumerate() {
            let direct = res_root.join(format!("material/material_{id}.png"));
            let path = if direct.exists() {
                direct
            } else {
                let fb = fallback_mats[idx % fallback_mats.len()];
                res_root.join(format!("material/material_{fb}.png"))
            };
            if let Ok(b) = std::fs::read(&path)
                && let Ok(img) = Image::decode(&b)
            {
                media.materials.insert(*id, img);
            }
        }
        if media.weapons.is_empty()
            && let Ok(entries) = std::fs::read_dir(res_root.join("waves_weapon"))
            && let Some(first) = entries.flatten().find(|e| {
                e.path()
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
            })
            && let Ok(b) = std::fs::read(first.path())
            && let Ok(img) = Image::decode(&b)
        {
            media.weapons.insert(21020056, img);
        }

        render_develop_card_rgba(&data, &media)
            .unwrap()
            .save(out_dir.join("wuwann_develop_preview.png"))
            .unwrap();
    }
}
