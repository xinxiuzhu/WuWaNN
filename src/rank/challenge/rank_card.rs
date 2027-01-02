//! 挑战排行（`ww无尽排行` / `ww矩阵排行`，含群/bot/总榜）高定榜单绘制器（纯 `nuono-canvas`）。
//!
//! 视觉与排版规范（1020px 紧凑画幅，与 `ww角色排行` / `ww练度排行` 保持统一工业美学）：
//! - 去框化官方实景头图：海蚀无尽配绯红冥潮沉船漩涡（`bg_endless_rank_hero.jpg`），
//!   奇点矩阵配灰雾红枫巨构方框（`bg_matrix_rank_hero.jpg`）+ Apple 清透光学微虚化 + 右侧三组悬浮大数字；
//! - 榜单明细行：前三名金属勋章 + 真实圆形 QQ 头像与群昵称 + 阵容实景头像（无尽展示上下半场 3+3 阵容与半场分，矩阵展示最高分代表队与出战队数）+ 右侧总分与官方评级徽章；
//! - 榜外本人自动附带底部「我的排名」锚点卡，零冗余说明文本。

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
    model::{ChallengeRankQuery, ChallengeScope},
    remote::{MatrixListedRecord, MatrixSupplement, RemoteChallengeData, RemoteChallengeReport},
};
use crate::{
    abyss::matrix_card::{MatrixRank, art_matrix_rank_seal},
    catalog::{Catalog, CatalogKind},
    database::{
        AvatarIdentity,
        challenge_rank::{ChallengeRankKind, ChallengeRankRead, ChallengeRankSubmission},
    },
    graphics::encode_canvas,
    integrations::public_content::challenge_rank::{RemoteMatrixRankRow, RemoteSlashRankRow},
    rank::card_common::{
        clean_bot_alias, draw_bot_alias_pill, draw_region_pill, format_matrix_countdown,
        valid_remote_qq_id,
    },
    render::{
        card_primitives::format_thousands,
        theme::{
            ElementPalette, NUM_FONT_FAMILY, draw_apple_glass_sheen, draw_atmospheric_background,
            draw_nuono_footer, prepare_apple_hero_backdrop, wuwann_font_book,
        },
    },
};

const CANVAS_WIDTH: u32 = 1200;
const MARGIN_X: f32 = 24.0;
const TOP_Y: f32 = 24.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

const HERO_H: f32 = 206.0;
const ROW_H_ENDLESS: f32 = 100.0;
const ROW_H_MATRIX: f32 = 114.0;
const ROW_GAP: f32 = 10.0;
const EMPTY_BODY_H: f32 = 180.0;

fn row_height_for(kind: ChallengeRankKind) -> f32 {
    match kind {
        ChallengeRankKind::Endless => ROW_H_ENDLESS,
        ChallengeRankKind::Matrix => ROW_H_MATRIX,
    }
}

/// 奇点矩阵高分段阶梯色板（解决活跃群全员过彩冠后整榜清一色紫字的单调问题）。
#[derive(Clone, Copy)]
struct MatrixTierVisual {
    accent: Color,
    score_ink: Color,
    bar_start: Color,
    bar_end: Color,
    badge_rim: Color,
}

fn matrix_tier_visual(score: u64) -> MatrixTierVisual {
    if score >= 200_000 {
        // 20w+ 赤金玫瑰（破限殿堂）
        MatrixTierVisual {
            accent: Color::from_hex(0xE02864),
            score_ink: Color::from_hex(0xC21D52),
            bar_start: Color::from_hex(0xF43F7A),
            bar_end: Color::from_hex(0xF5B038),
            badge_rim: Color::rgba(248, 124, 168, 220),
        }
    } else if score >= 150_000 {
        // 15w+ 绯紫玫红
        MatrixTierVisual {
            accent: Color::from_hex(0xC42BA6),
            score_ink: Color::from_hex(0xA31D8A),
            bar_start: Color::from_hex(0xE046B4),
            bar_end: Color::from_hex(0x9644F5),
            badge_rim: Color::rgba(236, 118, 214, 215),
        }
    } else if score >= 100_000 {
        // 10w+ 幻彩紫罗兰
        MatrixTierVisual {
            accent: Color::from_hex(0x7C3AED),
            score_ink: Color::from_hex(0x6B24D6),
            bar_start: Color::from_hex(0xA855F7),
            bar_end: Color::from_hex(0x4F46E5),
            badge_rim: Color::rgba(188, 138, 255, 210),
        }
    } else if score >= 73_000 {
        // 7.3w+ 星穹电蓝（S3 极渊彩冠线）
        MatrixTierVisual {
            accent: Color::from_hex(0x2574E8),
            score_ink: Color::from_hex(0x1B62CC),
            bar_start: Color::from_hex(0x38BDF8),
            bar_end: Color::from_hex(0x3B82F6),
            badge_rim: Color::rgba(104, 186, 255, 210),
        }
    } else if score >= 56_000 {
        // 5.6w+ 鎏金王冠
        MatrixTierVisual {
            accent: Color::from_hex(0xD98A14),
            score_ink: Color::from_hex(0xB36B06),
            bar_start: Color::from_hex(0xF6C84C),
            bar_end: Color::from_hex(0xD97E10),
            badge_rim: Color::rgba(246, 204, 96, 210),
        }
    } else if score >= 46_000 {
        // 4.6w+ SSS 烈焰橙
        MatrixTierVisual {
            accent: Color::from_hex(0xDC531C),
            score_ink: Color::from_hex(0xC24618),
            bar_start: Color::from_hex(0xFB923C),
            bar_end: Color::from_hex(0xEA580C),
            badge_rim: Color::rgba(246, 154, 94, 190),
        }
    } else if score >= 36_000 {
        // 3.6w+ SS 琥珀
        MatrixTierVisual {
            accent: Color::from_hex(0xD48814),
            score_ink: Color::from_hex(0xB56E0C),
            bar_start: Color::from_hex(0xFBBF24),
            bar_end: Color::from_hex(0xD97706),
            badge_rim: Color::rgba(240, 186, 92, 180),
        }
    } else if score >= 26_000 {
        // 2.6w+ S 翠青
        MatrixTierVisual {
            accent: Color::from_hex(0x169686),
            score_ink: Color::from_hex(0x127E70),
            bar_start: Color::from_hex(0x2DD4BF),
            bar_end: Color::from_hex(0x0D9488),
            badge_rim: Color::rgba(76, 214, 194, 180),
        }
    } else {
        // A/B/未达标 冷静钢蓝
        MatrixTierVisual {
            accent: Color::from_hex(0x7B8EA8),
            score_ink: Color::from_hex(0x3D506C),
            bar_start: Color::from_hex(0x94A3B8),
            bar_end: Color::from_hex(0x64748B),
            badge_rim: Color::rgba(148, 168, 198, 140),
        }
    }
}

/// 挑战榜单角色槽位。
#[derive(Clone, Debug)]
pub(crate) struct ChallengeRoleBadge {
    pub role_id: Option<u32>,
    pub name: String,
    pub chain: Option<u32>,
}

/// 无尽单半场或矩阵代表队快照（含信物/增益图标与品质）。
#[derive(Clone, Debug)]
pub(crate) struct ChallengeSquadView {
    pub label: String,
    pub score: Option<u64>,
    pub roles: Vec<ChallengeRoleBadge>,
    pub buff_icon_url: Option<String>,
    pub buff_quality: Option<u32>,
}

/// 挑战排行单行视图数据。
#[derive(Clone, Debug)]
pub(crate) struct ChallengeRankRowView {
    pub rank: Option<usize>,
    pub avatar_key: String,
    pub avatar_subject: Option<AvatarIdentity>,
    pub remote_user_id: Option<String>,
    pub display_name: String,
    pub uid: String,
    pub uid_label: String,
    pub bot_alias: Option<String>,
    pub score: u64,
    pub grade: Option<String>,
    pub team_count: Option<u32>,
    pub highest_team_score: Option<u64>,
    pub squads: Vec<ChallengeSquadView>,
    pub is_self: bool,
}

/// 挑战排行整图视图数据。
#[derive(Clone, Debug)]
pub(crate) struct ChallengeRankCardData {
    pub kind: ChallengeRankKind,
    pub title: String,
    pub badge_text: String,
    pub subtitle: String,
    pub countdown_text: Option<String>,
    pub top_score: Option<u64>,
    pub avg_score: Option<f64>,
    pub total_label: String,
    pub total_sub: String,
    pub rows: Vec<ChallengeRankRowView>,
    pub self_row: Option<ChallengeRankRowView>,
    pub empty_hint: String,
    pub footnote: String,
}

impl ChallengeRankCardData {
    /// 收集榜单全部出战角色的 `(id, name)` 清单，供外层并发预加载真实头像。
    pub(crate) fn portrait_requests(&self) -> Vec<(u32, String)> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for row in self.rows.iter().chain(self.self_row.iter()) {
            for squad in &row.squads {
                for role in &squad.roles {
                    if let Some(id) = role.role_id
                        && id > 0
                        && seen.insert(id)
                    {
                        out.push((id, role.name.clone()));
                    }
                }
            }
        }
        out
    }

    /// 收集榜单全部去重后的增益/信物图标 URL，供外层通过受管磁盘缓存并发加载。
    pub(crate) fn buff_icon_urls(&self) -> Vec<String> {
        let mut seen = BTreeSet::new();
        let mut urls = Vec::new();
        for row in self.rows.iter().chain(self.self_row.iter()) {
            for squad in &row.squads {
                if let Some(url) = squad
                    .buff_icon_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| {
                        s.starts_with("http://")
                            || s.starts_with("https://")
                            || crate::render::assets::is_local_resource_key(s)
                    })
                    && seen.insert(url.to_owned())
                {
                    urls.push(url.to_owned());
                }
            }
        }
        urls
    }

    /// 收集第三方全服总榜中可公开读取 QQ 头像的 `(avatar_key, qq_id)` 清单。
    pub(crate) fn remote_qq_avatar_requests(&self) -> Vec<(String, String)> {
        self.rows
            .iter()
            .chain(self.self_row.iter())
            .filter_map(|row| {
                let qq = row.remote_user_id.as_ref()?;
                Some((row.avatar_key.clone(), qq.clone()))
            })
            .collect()
    }
}

fn endless_hero_bg() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            Image::decode(include_bytes!(
                "../../../assets/rank/bg_endless_rank_hero.jpg"
            ))
            .ok()
        })
        .as_ref()
}

fn matrix_hero_bg() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            Image::decode(include_bytes!(
                "../../../assets/rank/bg_matrix_rank_hero.jpg"
            ))
            .ok()
        })
        .as_ref()
}

fn slash_grade_emblem(grade: &str) -> Option<&'static Image> {
    crate::abyss::slash_assets::icon_slash_rank(&grade.trim().to_ascii_uppercase())
}

// ──────────────────────────── 视图数据构造 ────────────────────────────

pub(crate) fn build_local_challenge_rank_data(
    query: &ChallengeRankQuery,
    read: &ChallengeRankRead,
    catalog: &Catalog,
    actor_key: i64,
    group_nicknames: &BTreeMap<String, String>,
    caller_name: Option<&str>,
) -> ChallengeRankCardData {
    let rows: Vec<ChallengeRankRowView> = read
        .rows
        .iter()
        .map(|sub| {
            let is_self = sub.owner_user_id == actor_key
                && read.self_row.is_none()
                && read
                    .rows
                    .iter()
                    .filter(|r| r.owner_user_id == actor_key)
                    .count()
                    == 1;
            submission_to_row(sub, catalog, is_self, group_nicknames, caller_name)
        })
        .collect();
    let self_row = read
        .self_row
        .as_ref()
        .map(|sub| submission_to_row(sub, catalog, true, group_nicknames, caller_name));

    let (title, badge_text) = match (query.selection.kind, query.scope) {
        (ChallengeRankKind::Endless, ChallengeScope::Group) => ("海蚀无尽群排行", "本群榜"),
        (ChallengeRankKind::Endless, ChallengeScope::Bot) => ("海蚀无尽排行", "本机榜"),
        (ChallengeRankKind::Endless, ChallengeScope::Global) => ("海蚀无尽总排行", "全服榜"),
        (ChallengeRankKind::Matrix, ChallengeScope::Group) => ("奇点矩阵群排行", "本群榜"),
        (ChallengeRankKind::Matrix, ChallengeScope::Bot) => ("奇点矩阵排行", "本机榜"),
        (ChallengeRankKind::Matrix, ChallengeScope::Global) => ("奇点矩阵总排行", "全服榜"),
    };

    let period_tag = read
        .selected_period
        .as_deref()
        .map(|p| match query.selection.kind {
            ChallengeRankKind::Endless => format!("期次 #{p}"),
            ChallengeRankKind::Matrix => format!("版本 v{p}"),
        })
        .unwrap_or_else(|| "暂无期次".to_owned());

    let (top_score, avg_score) = score_stats(&rows);
    let empty_hint = if read.selected_period.is_none() {
        "当前范围暂无已保存成绩，请先查询 ww无尽 或 ww矩阵 后自动入榜".to_owned()
    } else {
        "本期暂无有效正分记录，查询个人战绩后即可入榜角逐".to_owned()
    };

    let countdown_text = (query.selection.kind == ChallengeRankKind::Matrix)
        .then(|| {
            let end_ts = read
                .rows
                .iter()
                .chain(read.self_row.iter())
                .find_map(|s| s.input.source_end_time.zip(s.input.observed_at));
            format_matrix_countdown(end_ts)
        })
        .flatten();

    ChallengeRankCardData {
        kind: query.selection.kind,
        title: title.to_owned(),
        badge_text: badge_text.to_owned(),
        subtitle: format!("{period_tag}  ·  按已保存最高总分排行"),
        countdown_text,
        top_score,
        avg_score,
        total_label: format!("{} 人", read.submission_count),
        total_sub: format!("范围绑定 {} 人", read.candidate_count),
        rows,
        self_row,
        empty_hint,
        footnote: "本地已保存战绩排行 · 发送 ww无尽 或 ww矩阵 即可更新个人成绩".to_owned(),
    }
}

pub(crate) fn build_matrix_supplement_rank_data(
    query: &ChallengeRankQuery,
    local: &ChallengeRankRead,
    supplement: &MatrixSupplement,
    catalog: &Catalog,
    group_nicknames: &BTreeMap<String, String>,
    caller_name: Option<&str>,
) -> ChallengeRankCardData {
    let mut rows = Vec::new();
    let mut self_row = None;

    for listed in &supplement.listed {
        match listed {
            MatrixListedRecord::Local { record, rank, own } => {
                let mut row =
                    submission_to_row(record, catalog, *own, group_nicknames, caller_name);
                row.rank = Some(*rank);
                if *rank > 20 && *own {
                    self_row = Some(row);
                } else {
                    rows.push(row);
                }
            }
            MatrixListedRecord::Remote { record, rank } => {
                let is_self = record.waves_id.is_some()
                    && record.waves_id.as_deref() == supplement.self_uid.as_deref();
                let mut row = remote_matrix_to_row(record, catalog, is_self);
                row.rank = Some(*rank);
                if *rank > 20 && is_self {
                    self_row = Some(row);
                } else {
                    rows.push(row);
                }
            }
        }
    }

    let (title, badge_text) = match query.scope {
        ChallengeScope::Group => ("奇点矩阵群排行", "本群榜"),
        ChallengeScope::Bot => ("奇点矩阵排行", "本机榜"),
        ChallengeScope::Global => ("奇点矩阵总排行", "全服榜"),
    };
    let period_tag = local
        .selected_period
        .as_deref()
        .map(|p| format!("版本 v{p}"))
        .unwrap_or_else(|| "本期".to_owned());
    let (top_score, avg_score) = score_stats(&rows);

    let end_ts = local
        .rows
        .iter()
        .chain(local.self_row.iter())
        .find_map(|s| s.input.source_end_time.zip(s.input.observed_at));
    ChallengeRankCardData {
        kind: ChallengeRankKind::Matrix,
        title: title.to_owned(),
        badge_text: badge_text.to_owned(),
        subtitle: format!("{period_tag}  ·  本地战绩优先，不足部分已补充远端样本"),
        countdown_text: format_matrix_countdown(end_ts),
        top_score,
        avg_score,
        total_label: format!("{} 人", rows.len()),
        total_sub: format!("本地提交 {} 份", local.submission_count),
        rows,
        self_row,
        empty_hint: "本期暂无可排行的矩阵成绩，查询 ww矩阵 后即可入榜".to_owned(),
        footnote: "奇点扩张矩阵 · 展示最高分代表队与出战队数".to_owned(),
    }
}

pub(crate) fn build_remote_challenge_rank_data(
    report: &RemoteChallengeReport,
    catalog: &Catalog,
) -> ChallengeRankCardData {
    let start_rank = usize::from(report.requested_page.saturating_sub(1)) * 20 + 1;
    let end_rank = start_rank + 19;
    match &report.data {
        RemoteChallengeData::Endless(data) => {
            let mut rows: Vec<ChallengeRankRowView> = data
                .rank_list
                .iter()
                .enumerate()
                .map(|(idx, row)| {
                    let is_self = row.waves_id.is_some()
                        && row.waves_id.as_deref() == report.self_uid.as_deref();
                    remote_slash_to_row(row, catalog, is_self, start_rank + idx)
                })
                .collect();
            let self_row = split_remote_self_row(&mut rows, start_rank, end_rank);
            let (top_score, avg_score) = score_stats(&rows);
            let date_str = data
                .start_date
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(|d| format!("起始 {d}  ·  "))
                .unwrap_or_default();
            ChallengeRankCardData {
                kind: ChallengeRankKind::Endless,
                title: "海蚀无尽总排行".to_owned(),
                badge_text: format!("第 {} 页", report.requested_page),
                subtitle: format!("{date_str}全服第三方无尽第 12 层榜单"),
                countdown_text: None,
                top_score,
                avg_score,
                total_label: format!("{} 人", rows.len()),
                total_sub: format!("第 {} 页样本", report.requested_page),
                rows,
                self_row,
                empty_hint: "远端当前页未返回无尽上榜记录".to_owned(),
                footnote: "数据来自第三方挑战榜单 · 展示上下半场阵容与信物增益".to_owned(),
            }
        }
        RemoteChallengeData::Matrix(data) => {
            let mut rows: Vec<ChallengeRankRowView> = data
                .rank_list
                .iter()
                .enumerate()
                .map(|(idx, row)| {
                    let is_self = row.waves_id.is_some()
                        && row.waves_id.as_deref() == report.self_uid.as_deref();
                    let mut view = remote_matrix_to_row(row, catalog, is_self);
                    if view.rank.is_none() {
                        view.rank = Some(start_rank + idx);
                    }
                    view
                })
                .collect();
            let self_row = split_remote_self_row(&mut rows, start_rank, end_rank);
            let (top_score, avg_score) = score_stats(&rows);
            let date_str = data
                .start_date
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(|d| format!("起始 {d}  ·  "))
                .unwrap_or_default();
            ChallengeRankCardData {
                kind: ChallengeRankKind::Matrix,
                title: "奇点矩阵总排行".to_owned(),
                badge_text: format!("第 {} 页", report.requested_page),
                subtitle: format!("{date_str}全服第三方奇点扩张总榜"),
                countdown_text: format_matrix_countdown(None),
                top_score,
                avg_score,
                total_label: format!("{} 人", rows.len()),
                total_sub: format!("第 {} 页样本", report.requested_page),
                rows,
                self_row,
                empty_hint: "远端当前页未返回矩阵上榜记录".to_owned(),
                footnote: "数据来自第三方挑战榜单 · 展示最高分代表队、增益图标与奇点段位"
                    .to_owned(),
            }
        }
    }
}

/// 若远端总榜将榜外本人附在列表末尾（第 21 条或名次超出当前页区间），拆分至榜尾专属行。
fn split_remote_self_row(
    rows: &mut Vec<ChallengeRankRowView>,
    start_rank: usize,
    end_rank: usize,
) -> Option<ChallengeRankRowView> {
    if rows.len() > 20 {
        let mut extra = rows.pop()?;
        extra.is_self = true;
        return Some(extra);
    }
    if let Some(last) = rows.last() {
        let off_page = last.rank.is_some_and(|r| r < start_rank || r > end_rank);
        if off_page && last.is_self {
            return rows.pop();
        }
    }
    None
}

fn submission_to_row(
    sub: &ChallengeRankSubmission,
    catalog: &Catalog,
    is_self: bool,
    group_nicknames: &BTreeMap<String, String>,
    caller_name: Option<&str>,
) -> ChallengeRankRowView {
    let platform_nick = sub
        .avatar_subject
        .as_ref()
        .and_then(|s| group_nicknames.get(s.identity.value().as_str()))
        .cloned();
    let display_name = platform_nick
        .or_else(|| {
            if is_self {
                caller_name
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
            } else {
                None
            }
        })
        .or_else(|| {
            sub.input
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| format!("UID {}", sub.game_uid));

    let squads = match sub.input.kind {
        ChallengeRankKind::Endless => sub
            .input
            .teams
            .iter()
            .take(2)
            .enumerate()
            .filter_map(|(idx, team)| {
                let team = team.as_ref()?;
                let roles = team
                    .roles
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .take(3)
                    .map(|r| ChallengeRoleBadge {
                        role_id: r.role_id,
                        name: role_name(catalog, r.role_id),
                        chain: r.chain,
                    })
                    .collect();
                let first_buff = team.buffs.as_deref().and_then(|b| b.first());
                Some(ChallengeSquadView {
                    label: if idx == 0 {
                        "上半".to_owned()
                    } else {
                        "下半".to_owned()
                    },
                    score: team.score,
                    roles,
                    buff_icon_url: first_buff.and_then(|b| b.icon_url.clone()),
                    buff_quality: first_buff.and_then(|b| b.quality),
                })
            })
            .collect(),
        ChallengeRankKind::Matrix => {
            let best_idx = sub
                .input
                .highest_team_index
                .filter(|&i| sub.input.teams.get(i).and_then(|t| t.as_ref()).is_some())
                .or_else(|| {
                    sub.input
                        .teams
                        .iter()
                        .enumerate()
                        .filter_map(|(i, t)| t.as_ref().map(|tm| (i, tm.score.unwrap_or(0))))
                        .max_by_key(|&(_, s)| s)
                        .map(|(i, _)| i)
                });
            best_idx
                .and_then(|i| sub.input.teams.get(i))
                .and_then(|t| t.as_ref())
                .map(|team| {
                    let roles = team
                        .roles
                        .as_deref()
                        .unwrap_or(&[])
                        .iter()
                        .take(3)
                        .map(|r| ChallengeRoleBadge {
                            role_id: r.role_id,
                            name: role_name(catalog, r.role_id),
                            chain: r.chain,
                        })
                        .collect();
                    let first_buff = team.buffs.as_deref().and_then(|b| b.first());
                    vec![ChallengeSquadView {
                        label: "最高分队".to_owned(),
                        score: team.score.or(sub.input.highest_team_score),
                        roles,
                        buff_icon_url: first_buff.and_then(|b| b.icon_url.clone()),
                        buff_quality: first_buff.and_then(|b| b.quality),
                    }]
                })
                .unwrap_or_default()
        }
    };

    ChallengeRankRowView {
        rank: sub.rank,
        avatar_key: format!("local:{}:{}", sub.owner_user_id, sub.game_uid),
        avatar_subject: sub.avatar_subject.clone(),
        remote_user_id: None,
        display_name,
        uid: sub.game_uid.clone(),
        uid_label: format!("UID {}", sub.game_uid),
        bot_alias: None,
        score: sub.input.score,
        grade: sub
            .input
            .rank_level
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        team_count: sub
            .input
            .team_count
            .or_else(|| (!sub.input.teams.is_empty()).then_some(sub.input.teams.len() as u32)),
        highest_team_score: sub.input.highest_team_score,
        squads,
        is_self,
    }
}

fn remote_slash_to_row(
    row: &RemoteSlashRankRow,
    catalog: &Catalog,
    is_self: bool,
    fallback_rank: usize,
) -> ChallengeRankRowView {
    let uid = row.waves_id.as_deref().unwrap_or("未知");
    let display_name = row
        .kuro_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            row.alias_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or(uid)
        .to_owned();
    let squads = row
        .half_list
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .take(2)
        .enumerate()
        .filter_map(|(idx, half)| {
            let half = half.as_ref()?;
            let roles = half
                .char_detail
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .take(3)
                .map(|c| ChallengeRoleBadge {
                    role_id: c.char_id,
                    name: role_name(catalog, c.char_id),
                    chain: c.chain.and_then(|v| u32::try_from(v).ok()),
                })
                .collect();
            Some(ChallengeSquadView {
                label: if idx == 0 {
                    "上半".to_owned()
                } else {
                    "下半".to_owned()
                },
                score: half.score.and_then(|v| u64::try_from(v).ok()),
                roles,
                buff_icon_url: half.buff_icon.clone(),
                buff_quality: half.buff_quality,
            })
        })
        .collect();
    let score = row.score.and_then(|v| u64::try_from(v).ok()).unwrap_or(0);
    ChallengeRankRowView {
        rank: row
            .rank
            .and_then(|v| usize::try_from(v).ok())
            .or(Some(fallback_rank)),
        avatar_key: format!("remote:slash:{uid}:{fallback_rank}"),
        avatar_subject: None,
        remote_user_id: valid_remote_qq_id(row.user_id.as_deref()),
        display_name,
        uid: uid.to_owned(),
        uid_label: format!("UID {uid}"),
        bot_alias: clean_bot_alias(row.alias_name.as_deref()),
        score,
        grade: infer_endless_grade(score),
        team_count: None,
        highest_team_score: None,
        squads,
        is_self,
    }
}

fn remote_matrix_to_row(
    row: &RemoteMatrixRankRow,
    catalog: &Catalog,
    is_self: bool,
) -> ChallengeRankRowView {
    let uid = row.waves_id.as_deref().unwrap_or("未知");
    let display_name = row
        .kuro_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            row.alias_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or(uid)
        .to_owned();
    let best_team_score = row
        .team
        .as_ref()
        .and_then(|t| t.score)
        .and_then(|v| u64::try_from(v).ok());
    let squads = row
        .team
        .as_ref()
        .map(|team| {
            let roles = team
                .char_detail
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .take(3)
                .map(|c| ChallengeRoleBadge {
                    role_id: c.char_id,
                    name: role_name(catalog, c.char_id),
                    chain: c.chain.and_then(|v| u32::try_from(v).ok()),
                })
                .collect();
            vec![ChallengeSquadView {
                label: "最高分队".to_owned(),
                score: best_team_score,
                roles,
                buff_icon_url: team.buff_icon.clone(),
                buff_quality: None,
            }]
        })
        .unwrap_or_default();

    ChallengeRankRowView {
        rank: row.rank.and_then(|v| usize::try_from(v).ok()),
        avatar_key: format!("remote:matrix:{uid}"),
        avatar_subject: None,
        remote_user_id: valid_remote_qq_id(row.user_id.as_deref()),
        display_name,
        uid: uid.to_owned(),
        uid_label: format!("UID {uid}"),
        bot_alias: clean_bot_alias(row.alias_name.as_deref()),
        score: row
            .total_score
            .and_then(|v| u64::try_from(v).ok())
            .unwrap_or(0),
        grade: None,
        team_count: row.team_count,
        highest_team_score: best_team_score,
        squads,
        is_self,
    }
}

fn infer_endless_grade(score: u64) -> Option<String> {
    if score >= 5500 {
        Some("SSS".to_owned())
    } else if score >= 4500 {
        Some("SS".to_owned())
    } else if score >= 3500 {
        Some("S".to_owned())
    } else if score >= 2500 {
        Some("A".to_owned())
    } else if score > 0 {
        Some("B".to_owned())
    } else {
        None
    }
}

fn role_name(catalog: &Catalog, id: Option<u32>) -> String {
    id.and_then(|rid| catalog.entry_for(CatalogKind::Character, rid))
        .map(|e| e.name.clone())
        .unwrap_or_else(|| "共鸣者".to_owned())
}

fn score_stats(rows: &[ChallengeRankRowView]) -> (Option<u64>, Option<f64>) {
    let top = rows.iter().map(|r| r.score).max();
    let avg = (!rows.is_empty())
        .then_some(rows.iter().map(|r| r.score as f64).sum::<f64>() / rows.len() as f64);
    (top, avg)
}

// ──────────────────────────── 主渲染入口 ────────────────────────────

pub(crate) fn render_challenge_rank_card_with_output(
    data: &ChallengeRankCardData,
    char_portraits: &BTreeMap<u32, Image>,
    buff_icons: &BTreeMap<String, Image>,
    player_avatars: &BTreeMap<String, Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas =
        render_challenge_rank_card_canvas(data, char_portraits, buff_icons, player_avatars)?;
    encode_canvas(canvas, output)
}

#[cfg(test)]
pub(crate) fn render_challenge_rank_card_rgba(
    data: &ChallengeRankCardData,
    char_portraits: &BTreeMap<u32, Image>,
    player_avatars: &BTreeMap<String, Image>,
) -> Result<RgbaImage> {
    let empty_buffs = BTreeMap::new();
    let canvas =
        render_challenge_rank_card_canvas(data, char_portraits, &empty_buffs, player_avatars)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("挑战排行画布转换失败"))
}

fn render_challenge_rank_card_canvas(
    data: &ChallengeRankCardData,
    char_portraits: &BTreeMap<u32, Image>,
    buff_icons: &BTreeMap<String, Image>,
    player_avatars: &BTreeMap<String, Image>,
) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = match data.kind {
        ChallengeRankKind::Endless => ElementPalette::for_attribute(2),
        ChallengeRankKind::Matrix => ElementPalette::for_attribute(5),
    };

    let row_h = row_height_for(data.kind);
    let list_h = if data.rows.is_empty() {
        EMPTY_BODY_H
    } else {
        data.rows.len() as f32 * row_h + data.rows.len().saturating_sub(1) as f32 * ROW_GAP
    };
    let self_h = if data.self_row.is_some() {
        16.0 + 28.0 + row_h
    } else {
        0.0
    };
    let foot_note_h = 26.0;
    let total_h =
        (TOP_Y + HERO_H + 20.0 + list_h + self_h + 14.0 + foot_note_h + 16.0 + 62.0).ceil() as u32;

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_top)?;
    draw_atmospheric_background(&mut canvas, &palette);

    let mut y = TOP_Y;
    draw_challenge_hero(&mut canvas, fonts, data, y);
    y += HERO_H + 20.0;

    let top_score = data.top_score.unwrap_or(1).max(1);
    if data.rows.is_empty() {
        draw_empty_panel(
            &mut canvas,
            fonts,
            Rect::new(MARGIN_X, y, CONTENT_W, EMPTY_BODY_H),
            &data.empty_hint,
        );
        y += EMPTY_BODY_H;
    } else {
        for (idx, row) in data.rows.iter().enumerate() {
            draw_challenge_row(
                &mut canvas,
                fonts,
                Rect::new(MARGIN_X, y, CONTENT_W, row_h),
                data.kind,
                row,
                top_score,
                char_portraits,
                buff_icons,
                player_avatars,
            );
            y += row_h;
            if idx + 1 < data.rows.len() {
                y += ROW_GAP;
            }
        }
    }

    if let Some(me) = &data.self_row {
        y += 16.0;
        canvas.draw_text_fast(
            fonts,
            "我的排名",
            MARGIN_X + 6.0,
            y + 12.0,
            &TextStyle::new(14.0, Color::from_hex(0x52627A))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        y += 28.0;
        draw_challenge_row(
            &mut canvas,
            fonts,
            Rect::new(MARGIN_X, y, CONTENT_W, row_h),
            data.kind,
            me,
            top_score,
            char_portraits,
            buff_icons,
            player_avatars,
        );
        y += row_h;
    }

    y += 14.0;
    canvas.draw_text_fast(
        fonts,
        &data.footnote,
        MARGIN_X + CONTENT_W * 0.5,
        y + 10.0,
        &TextStyle::new(12.5, Color::from_hex(0x6E7D94))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
    y += foot_note_h;

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, y + 16.0, CONTENT_W);

    Ok(canvas)
}

// ──────────────────────────── 去框化占星/深海/矩阵 Hero ────────────────────────────

fn draw_challenge_hero(
    canvas: &mut Canvas,
    fonts: &FontBook,
    data: &ChallengeRankCardData,
    y: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, HERO_H);
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 2.0, rect.y + 7.0, rect.width, rect.height),
        Radius::uniform(22.0),
        Color::rgba(14, 18, 34, 52),
    );

    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    let (bg_img, accent_hi, accent_rim, veil_l, veil_r) = match data.kind {
        ChallengeRankKind::Endless => (
            endless_hero_bg(),
            Color::from_hex(0xFFB4BC),
            Color::rgba(238, 122, 142, 175),
            Color::rgba(26, 10, 14, 92),
            Color::rgba(16, 6, 12, 160),
        ),
        ChallengeRankKind::Matrix => (
            matrix_hero_bg(),
            Color::from_hex(0xFFE394),
            Color::rgba(236, 196, 118, 165),
            Color::rgba(16, 18, 24, 128),
            Color::rgba(12, 14, 20, 180),
        ),
    };

    if let Ok(mut hero) = Canvas::new(cw, ch, Color::from_hex(0x141A28)) {
        if let Some(bg) = bg_img
            && let Some(frosted) = prepare_apple_hero_backdrop(bg, cw, ch, 3.6)
        {
            hero.paste(&frosted, 0, 0);
        }
        let veil = LinearGradient::horizontal(0.0, cw as f32, veil_l, veil_r);
        hero.fill_linear_gradient(
            Rect::new(0.0, 0.0, cw as f32, ch as f32),
            Radius::ZERO,
            &veil,
        );
        draw_apple_glass_sheen(&mut hero, cw as f32);
        let top_line = LinearGradient::horizontal(0.0, cw as f32, accent_hi, accent_rim);
        hero.fill_linear_gradient(Rect::new(0.0, 0.0, cw as f32, 2.5), Radius::ZERO, &top_line);

        // 左侧标题锁组（无框通透）
        let lx = 34.0;
        let title_y = 76.0;
        let title_style = TextStyle::new(36.0, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        hero.draw_text_fast(fonts, &data.title, lx, title_y, &title_style);
        let tw = fonts.measure_fast(&data.title, &title_style).width;

        // 范围 / 页码轻胶囊
        let bs = TextStyle::new(13.0, Color::from_hex(0x1A2232))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let bw = fonts.measure_fast(&data.badge_text, &bs).width + 20.0;
        let brect = Rect::new(lx + tw + 14.0, title_y - 13.5, bw, 27.0);
        hero.fill_rounded_rect(brect, Radius::uniform(13.5), accent_hi);
        hero.draw_text_fast(fonts, &data.badge_text, brect.x + bw * 0.5, title_y, &bs);

        hero.draw_text_fast(
            fonts,
            &data.subtitle,
            lx,
            122.0,
            &TextStyle::new(14.8, Color::rgba(224, 232, 246, 224))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );

        if let Some(countdown) = data.countdown_text.as_deref() {
            let cs = TextStyle::new(13.2, Color::from_hex(0xFFE394))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter);
            let cw_pill = fonts.measure_fast(countdown, &cs).width + 24.0;
            let crect = Rect::new(lx, 146.0, cw_pill, 28.0);
            hero.fill_rounded_rect(crect, Radius::uniform(14.0), Color::rgba(14, 18, 30, 155));
            hero.stroke_rounded_rect(
                crect,
                Radius::uniform(14.0),
                Stroke::new(1.0, Color::rgba(255, 215, 100, 140)),
            );
            hero.draw_text_fast(fonts, countdown, crect.x + 12.0, crect.y + 14.0, &cs);
        }

        // 竖向极细分隔线
        hero.stroke_line(
            Point::new(606.0, 40.0),
            Point::new(606.0, ch as f32 - 40.0),
            Stroke::new(1.0, Color::rgba(255, 248, 228, 52)),
        );

        // 右侧三组悬浮大数字（榜首总分 / 本页均分 / 上榜人数）
        let lbl_style = TextStyle::new(12.8, Color::rgba(208, 220, 238, 218))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter);
        let foot_style = TextStyle::new(12.2, Color::rgba(216, 226, 242, 192))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter);

        let c1 = 638.0;
        hero.draw_text_fast(fonts, "榜首总分", c1, 58.0, &lbl_style);
        let top_str = data
            .top_score
            .map(format_thousands)
            .unwrap_or_else(|| "--".to_owned());
        hero.draw_text_fast(
            fonts,
            &top_str,
            c1,
            102.0,
            &TextStyle::new(36.0, Color::from_hex(0xFFE394))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        hero.draw_text_fast(fonts, "当前最高分", c1, 142.0, &foot_style);

        let c2 = 822.0;
        hero.draw_text_fast(fonts, "本页均分", c2, 58.0, &lbl_style);
        let avg_str = data
            .avg_score
            .map(|v| format_thousands(v.round() as u64))
            .unwrap_or_else(|| "--".to_owned());
        hero.draw_text_fast(
            fonts,
            &avg_str,
            c2,
            102.0,
            &TextStyle::new(34.0, Color::from_hex(0xF6F9FF))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        hero.draw_text_fast(fonts, "上榜平均战绩", c2, 142.0, &foot_style);

        let c3 = 994.0;
        hero.draw_text_fast(fonts, "上榜规模", c3, 58.0, &lbl_style);
        hero.draw_text_fast(
            fonts,
            &data.total_label,
            c3,
            102.0,
            &TextStyle::new(32.0, accent_hi)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        hero.draw_text_fast(fonts, &data.total_sub, c3, 142.0, &foot_style);

        hero.round_corners(Radius::uniform(22.0));
        canvas.paste(
            &hero.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    canvas.stroke_rounded_rect(rect, Radius::uniform(22.0), Stroke::new(1.3, accent_rim));
}

// ──────────────────────────── 榜单单行（含真实头像与出战阵容） ────────────────────────────

#[allow(clippy::too_many_arguments)]
fn draw_challenge_row(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    kind: ChallengeRankKind,
    row: &ChallengeRankRowView,
    top_score: u64,
    char_portraits: &BTreeMap<u32, Image>,
    buff_icons: &BTreeMap<String, Image>,
    player_avatars: &BTreeMap<String, Image>,
) {
    let radius = Radius::uniform(15.0);
    let rank = row.rank.unwrap_or(99);

    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.0, rect.y + 3.0, rect.width, rect.height),
        radius,
        Color::rgba(16, 24, 42, 15),
    );

    let (bg_top, bg_bot, border_col, border_w) = if row.is_self {
        (
            Color::from_hex(0xFFFBF0),
            Color::from_hex(0xFFF4D9),
            Color::from_hex(0xDCA438),
            1.5,
        )
    } else if rank == 1 {
        (
            Color::from_hex(0xFFFDF6),
            Color::from_hex(0xFFF8E6),
            Color::from_hex(0xE6C472),
            1.3,
        )
    } else if rank == 2 {
        (
            Color::from_hex(0xFFFFFF),
            Color::from_hex(0xF5F8FD),
            Color::from_hex(0xC6D2E4),
            1.2,
        )
    } else if rank == 3 {
        (
            Color::from_hex(0xFFFFFF),
            Color::from_hex(0xFDF6F0),
            Color::from_hex(0xDFC0A4),
            1.2,
        )
    } else {
        (
            Color::from_hex(0xFFFFFF),
            Color::from_hex(0xFAFBFD),
            Color::rgba(24, 36, 58, 22),
            1.0,
        )
    };
    let grad = LinearGradient::vertical(rect.y, rect.bottom(), bg_top, bg_bot);
    canvas.fill_linear_gradient(rect, radius, &grad);
    canvas.stroke_rounded_rect(rect, radius, Stroke::new(border_w, border_col));

    let cy = rect.y + rect.height * 0.5;
    let is_matrix = kind == ChallengeRankKind::Matrix;

    // 矩阵榜左缘加入随高分段阶梯变化的轻色带，一眼区分全榜实力梯队。
    if is_matrix {
        let tier = matrix_tier_visual(row.score);
        canvas.fill_rounded_rect(
            Rect::new(rect.x + 7.0, rect.y + 14.0, 5.0, rect.height - 28.0),
            Radius::uniform(2.5),
            tier.accent,
        );
    }

    // 1. 左侧排名勋章
    draw_rank_medal(
        canvas,
        fonts,
        rect.x + if is_matrix { 40.0 } else { 36.0 },
        cy,
        row.rank,
    );

    // 2. 真实圆形玩家头像（矩阵放大至 68px，无尽保持 56px）
    draw_player_avatar(
        canvas,
        fonts,
        rect.x + if is_matrix { 104.0 } else { 96.0 },
        cy,
        if is_matrix { 68.0 } else { 56.0 },
        &row.display_name,
        player_avatars.get(&row.avatar_key),
        rank,
        row.is_self,
    );

    // 3. 昵称 + 区服/UID + 来源机器人胶囊
    let name_x = rect.x + if is_matrix { 150.0 } else { 136.0 };
    let id_w = if is_matrix { 194.0 } else { 216.0 };
    let has_bot = row.bot_alias.is_some();
    let name_y = if has_bot {
        cy - if is_matrix { 25.0 } else { 23.0 }
    } else {
        cy - if is_matrix { 14.0 } else { 12.0 }
    };
    let uid_y = if has_bot {
        cy + 2.0
    } else {
        cy + if is_matrix { 15.0 } else { 14.0 }
    };
    let name_max_w = if row.is_self { id_w - 46.0 } else { id_w };
    let name_style = TextStyle::new(
        if is_matrix { 18.0 } else { 16.5 },
        Color::from_hex(0x162032),
    )
    .weight(FontWeight::Bold)
    .anchor(TextAnchor::LeftCenter)
    .max_width(name_max_w)
    .overflow(TextOverflow::Ellipsis { max_lines: 1 });
    canvas.draw_text_fast(fonts, &row.display_name, name_x, name_y, &name_style);

    if row.is_self {
        let nw = fonts
            .measure_fast(&row.display_name, &name_style)
            .width
            .min(name_max_w);
        let pill = Rect::new(name_x + nw + 6.0, name_y - 9.5, 38.0, 19.0);
        canvas.fill_rounded_rect(pill, Radius::uniform(9.5), Color::from_hex(0xFBE3A2));
        canvas.draw_text_fast(
            fonts,
            "本人",
            pill.x + 19.0,
            name_y,
            &TextStyle::new(11.0, Color::from_hex(0x7C4A04))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }

    let mut ux = name_x;
    let rw = draw_region_pill(canvas, fonts, &row.uid, ux, uid_y);
    if rw > 0.0 {
        ux += rw + 6.0;
    }
    let uid_col = if row.is_self {
        Color::from_hex(0xC62C52)
    } else {
        Color::from_hex(0x6D7C92)
    };
    canvas.draw_text_fast(
        fonts,
        &row.uid_label,
        ux,
        uid_y,
        &TextStyle::new(if is_matrix { 13.0 } else { 12.5 }, uid_col)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter)
            .max_width((name_x + id_w - ux).max(60.0))
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    if let Some(alias) = row.bot_alias.as_deref() {
        draw_bot_alias_pill(
            canvas,
            fonts,
            alias,
            name_x,
            cy + if is_matrix { 28.0 } else { 25.0 },
            id_w,
        );
    }

    // 4. 中部核心阵容展示（无尽：上下半场 3+3 及信物图标；矩阵：放大 82px 代表队 + 大 Buff 槽 + 出战摘要）
    let team_x = rect.x + if is_matrix { 354.0 } else { 364.0 };
    match kind {
        ChallengeRankKind::Endless => {
            draw_endless_squads(
                canvas,
                fonts,
                team_x,
                rect.y,
                rect.height,
                row,
                char_portraits,
                buff_icons,
            );
        }
        ChallengeRankKind::Matrix => {
            draw_matrix_squad(
                canvas,
                fonts,
                team_x,
                rect.y,
                rect.height,
                row,
                char_portraits,
                buff_icons,
            );
        }
    }

    // 5. 右侧总分与官方评级徽章 / 相对进度条
    draw_score_column(canvas, fonts, rect, kind, row, top_score);
}

#[allow(clippy::too_many_arguments)]
fn draw_endless_squads(
    canvas: &mut Canvas,
    fonts: &FontBook,
    x: f32,
    row_y: f32,
    row_h: f32,
    row: &ChallengeRankRowView,
    char_portraits: &BTreeMap<u32, Image>,
    buff_icons: &BTreeMap<String, Image>,
) {
    if row.squads.is_empty() {
        canvas.draw_text_fast(
            fonts,
            "未返回半场阵容明细",
            x + 12.0,
            row_y + row_h * 0.5,
            &TextStyle::new(13.0, Color::from_hex(0x8896AA))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );
        return;
    }

    let block_w = 250.0;
    let block_gap = 14.0;
    for (idx, squad) in row.squads.iter().take(2).enumerate() {
        let bx = x + idx as f32 * (block_w + block_gap);
        let block_rect = Rect::new(bx, row_y + 9.0, block_w, row_h - 18.0);
        canvas.fill_rounded_rect(block_rect, Radius::uniform(11.0), Color::from_hex(0xF3F6FA));

        // 顶部小标题：上半/下半 + 半场得分
        let top_cy = block_rect.y + 13.0;
        canvas.draw_text_fast(
            fonts,
            &squad.label,
            bx + 10.0,
            top_cy,
            &TextStyle::new(11.5, Color::from_hex(0x526480))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        if let Some(sc) = squad.score {
            canvas.draw_text_fast(
                fonts,
                &format_thousands(sc),
                bx + block_w - 10.0,
                top_cy,
                &TextStyle::new(12.5, Color::from_hex(0x1C314E))
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::RightCenter),
            );
        }

        // 底部 3 个 48×48 角色头像 + 1 个 48×48 信物/Buff 槽位（带品质底边色）
        let icon_sz = 48.0;
        let gap = 7.0;
        let ix0 = bx + 11.0;
        let iy = block_rect.y + 26.0;
        for (r_idx, role) in squad.roles.iter().take(3).enumerate() {
            let rx = ix0 + r_idx as f32 * (icon_sz + gap);
            draw_role_icon(
                canvas,
                fonts,
                Rect::new(rx, iy, icon_sz, icon_sz),
                role,
                char_portraits,
                false,
            );
        }

        let buff_x = ix0 + 3.0 * (icon_sz + gap) + 5.0;
        let buff_img = squad
            .buff_icon_url
            .as_deref()
            .and_then(|u| buff_icons.get(u.trim()));
        draw_buff_socket(
            canvas,
            Rect::new(buff_x, iy, icon_sz, icon_sz),
            buff_img,
            squad.buff_quality,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_matrix_squad(
    canvas: &mut Canvas,
    fonts: &FontBook,
    x: f32,
    row_y: f32,
    row_h: f32,
    row: &ChallengeRankRowView,
    char_portraits: &BTreeMap<u32, Image>,
    buff_icons: &BTreeMap<String, Image>,
) {
    let squad = row.squads.first();
    let icon_sz = 82.0;
    let buff_sz = 76.0;
    let gap = 10.0;
    let iy = row_y + (row_h - icon_sz) * 0.5;
    let buff_y = row_y + (row_h - buff_sz) * 0.5;

    if let Some(squad) = squad
        && !squad.roles.is_empty()
    {
        for (idx, role) in squad.roles.iter().take(3).enumerate() {
            let rx = x + idx as f32 * (icon_sz + gap);
            draw_role_icon(
                canvas,
                fonts,
                Rect::new(rx, iy, icon_sz, icon_sz),
                role,
                char_portraits,
                true,
            );
        }
        let buff_x = x + 3.0 * (icon_sz + gap) + 4.0;
        let buff_img = squad
            .buff_icon_url
            .as_deref()
            .and_then(|u| buff_icons.get(u.trim()));
        draw_buff_socket(
            canvas,
            Rect::new(buff_x, buff_y, buff_sz, buff_sz),
            buff_img,
            None,
        );
    } else {
        canvas.draw_text_fast(
            fonts,
            "暂无最高队阵容",
            x + 8.0,
            row_y + row_h * 0.5,
            &TextStyle::new(14.0, Color::from_hex(0x8896AA))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );
    }

    // 阵容右侧矩阵摘要卡（按出战队数分色胶囊 + 清晰大号最高队分，彻底消除中右大块空白）
    let info_x = x + 3.0 * (icon_sz + gap) + 4.0 + buff_sz + 18.0;
    let cy = row_y + row_h * 0.5;
    if let Some(tc) = row.team_count {
        let (pill_bg, pill_border, pill_fg) = if tc >= 12 {
            (
                Color::from_hex(0xF5E9FF),
                Color::rgba(148, 72, 232, 90),
                Color::from_hex(0x6C22BE),
            )
        } else if tc >= 8 {
            (
                Color::from_hex(0xFEF2D4),
                Color::rgba(218, 152, 32, 95),
                Color::from_hex(0x8A5204),
            )
        } else {
            (
                Color::from_hex(0xE8F3FF),
                Color::rgba(56, 134, 224, 85),
                Color::from_hex(0x1D5BA8),
            )
        };
        let tag = format!("出战 {tc} 队");
        let ts = TextStyle::new(13.8, pill_fg)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let tw = fonts.measure_fast(&tag, &ts).width + 20.0;
        let pill = Rect::new(info_x, cy - 31.0, tw, 27.0);
        canvas.fill_rounded_rect(pill, Radius::uniform(13.5), pill_bg);
        canvas.stroke_rounded_rect(pill, Radius::uniform(13.5), Stroke::new(1.0, pill_border));
        canvas.draw_text_fast(fonts, &tag, pill.x + tw * 0.5, pill.y + 13.5, &ts);
    }
    let best_sc = row
        .highest_team_score
        .or_else(|| squad.and_then(|s| s.score));
    if let Some(sc) = best_sc {
        canvas.draw_text_fast(
            fonts,
            "最高队分",
            info_x + 2.0,
            cy + 9.0,
            &TextStyle::new(12.2, Color::from_hex(0x6A7A92))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );
        canvas.draw_text_fast(
            fonts,
            &format_thousands(sc),
            info_x + 2.0,
            cy + 29.0,
            &TextStyle::new(19.5, Color::from_hex(0x1E2E48))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
    }
}

/// 绘制半场信物/矩阵增益图标槽（与原版一致：暗底圆角槽 + 居中图标 + 可选品质底边色条）。
fn draw_buff_socket(canvas: &mut Canvas, rect: Rect, icon: Option<&Image>, quality: Option<u32>) {
    let r = Radius::uniform(9.5);
    canvas.fill_rounded_rect(rect, r, Color::rgba(20, 26, 40, 218));
    if let Some(img) = icon {
        let inner = (rect.width - 6.0).round().max(16.0) as u32;
        if let Ok(resized) = img.resize_fit(inner, inner, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            let px = (rect.x + (rect.width - resized.width() as f32) * 0.5).round() as i32;
            let py = (rect.y + (rect.height - resized.height() as f32) * 0.5).round() as i32;
            canvas.paste(&resized, px, py);
        }
    } else {
        canvas.fill_circle(
            rect.x + rect.width * 0.5,
            rect.y + rect.height * 0.5,
            5.0,
            Color::rgba(196, 212, 238, 95),
        );
    }
    if let Some(q) = quality {
        let bar_col = match q {
            5 => Color::from_hex(0xF5C242),
            4 => Color::from_hex(0xB472F5),
            3 => Color::from_hex(0x52A8F5),
            _ => Color::from_hex(0x8896AC),
        };
        canvas.fill_rounded_rect(
            Rect::new(rect.x + 3.0, rect.bottom() - 5.5, rect.width - 6.0, 4.0),
            Radius::uniform(2.0),
            bar_col,
        );
    }
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.0, Color::rgba(255, 255, 255, 42)));
}

fn draw_score_column(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    kind: ChallengeRankKind,
    row: &ChallengeRankRowView,
    top_score: u64,
) {
    let is_matrix = kind == ChallengeRankKind::Matrix;
    let rx = rect.right() - if is_matrix { 22.0 } else { 20.0 };
    let cy = rect.y + rect.height * 0.5;
    let rank = row.rank.unwrap_or(99);
    let matrix_tier = matrix_tier_visual(row.score);

    let score_col = if is_matrix {
        matrix_tier.score_ink
    } else if rank == 1 {
        Color::from_hex(0x9E5C04)
    } else if row.is_self {
        Color::from_hex(0x8E5606)
    } else {
        Color::from_hex(0x162236)
    };

    // 右侧固定列宽标尺（进度条、评级章左缘、总分右缘三点上下垂直对齐，消除 5/6 位数导致的图标错位）
    let bar_w = if is_matrix { 222.0 } else { 148.0 };
    let bar_h = if is_matrix { 7.5 } else { 6.0 };
    let bx = rx - bar_w;
    let by = cy + if is_matrix { 24.0 } else { 16.0 };

    // 总分右对齐进度条右缘 + 评级章固定左对齐进度条左缘
    let score_str = format_thousands(row.score);
    let score_y = cy - if is_matrix { 13.0 } else { 11.0 };
    let score_style = TextStyle::new(if is_matrix { 34.0 } else { 28.0 }, score_col)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::RightCenter);
    canvas.draw_text_fast(fonts, &score_str, rx, score_y, &score_style);

    match kind {
        ChallengeRankKind::Endless => {
            if let Some(grade) = row.grade.as_deref()
                && let Some(emblem) = slash_grade_emblem(grade)
                && let Ok(resized) =
                    emblem.resize_fit(46, 46, FitMode::Contain, ResizeFilter::Lanczos3)
            {
                let ex = bx.round() as i32;
                let ey = (score_y - resized.height() as f32 * 0.5).round() as i32;
                canvas.paste(&resized, ex, ey);
            }
        }
        ChallengeRankKind::Matrix => {
            let mrank = MatrixRank::from_score(row.score);
            if let Some(seal) = art_matrix_rank_seal(mrank)
                && let Ok(resized) =
                    seal.resize_fit(48, 48, FitMode::Contain, ResizeFilter::Lanczos3)
            {
                let badge_sz = 56.0;
                let badge_rect = Rect::new(bx, score_y - badge_sz * 0.5, badge_sz, badge_sz);
                canvas.fill_rounded_rect(
                    badge_rect,
                    Radius::uniform(13.0),
                    Color::from_hex(0x161E30),
                );
                canvas.stroke_rounded_rect(
                    badge_rect,
                    Radius::uniform(13.0),
                    Stroke::new(1.5, matrix_tier.badge_rim),
                );
                let ex = (badge_rect.x + (badge_sz - resized.width() as f32) * 0.5).round() as i32;
                let ey = (badge_rect.y + (badge_sz - resized.height() as f32) * 0.5).round() as i32;
                canvas.paste(&resized, ex, ey);
            }
        }
    }

    // 底部相对榜首进度条（与上方评级章左缘、总分右缘严丝合缝对齐）
    let ratio = (row.score as f32 / top_score as f32).clamp(0.0, 1.0);
    canvas.fill_rounded_rect(
        Rect::new(bx, by, bar_w, bar_h),
        Radius::uniform(bar_h * 0.5),
        Color::rgba(22, 34, 56, 20),
    );
    if ratio > 0.0 {
        let fw = (bar_w * ratio).max(bar_h);
        let (c1, c2) = match kind {
            ChallengeRankKind::Endless => (Color::from_hex(0xE86478), Color::from_hex(0xB82A46)),
            ChallengeRankKind::Matrix => (matrix_tier.bar_start, matrix_tier.bar_end),
        };
        let grad = LinearGradient::horizontal(bx, bx + fw, c1, c2);
        canvas.fill_linear_gradient(
            Rect::new(bx, by, fw, bar_h),
            Radius::uniform(bar_h * 0.5),
            &grad,
        );
    }
}

fn draw_role_icon(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    role: &ChallengeRoleBadge,
    char_portraits: &BTreeMap<u32, Image>,
    show_name_footer: bool,
) {
    let r = Radius::uniform(if show_name_footer { 11.5 } else { 9.5 });
    let sz = rect.width.round() as u32;
    if let Some(id) = role.role_id
        && let Some(img) = char_portraits.get(&id)
        && let Ok(mut cv) = Canvas::new(sz, sz, Color::from_hex(0x1D2536))
        && let Ok(resized) = img.resize_fit(sz, sz, FitMode::Cover, ResizeFilter::Lanczos3)
    {
        cv.paste(&resized, 0, 0);
        if show_name_footer {
            let scrim_h = 26.0;
            let scrim = LinearGradient::vertical(
                rect.height - scrim_h,
                rect.height,
                Color::rgba(12, 16, 28, 0),
                Color::rgba(12, 16, 28, 215),
            );
            cv.fill_linear_gradient(
                Rect::new(0.0, rect.height - scrim_h, rect.width, scrim_h),
                Radius::ZERO,
                &scrim,
            );
        }
        cv.round_corners(r);
        canvas.paste(
            &cv.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    } else {
        canvas.fill_rounded_rect(rect, r, Color::from_hex(0x2D3950));
        let short: String = role.name.chars().take(1).collect();
        canvas.draw_text_fast(
            fonts,
            &short,
            rect.x + rect.width * 0.5,
            rect.y + rect.height * 0.48,
            &TextStyle::new(if show_name_footer { 22.0 } else { 15.0 }, Color::WHITE)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }

    if show_name_footer && !role.name.is_empty() {
        canvas.draw_text_fast(
            fonts,
            &role.name,
            rect.x + rect.width * 0.5,
            rect.bottom() - 10.5,
            &TextStyle::new(11.8, Color::WHITE)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center)
                .max_width(rect.width - 8.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
    }

    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.0, Color::rgba(24, 36, 58, 36)));

    // 右上角共鸣链分级徽标（6 链鎏金 / 4-5 链绛红 / 2-3 链星紫 / 1 链清蓝 / 0 链深灰）
    if let Some(chain) = role.chain {
        let (bg, fg) = match chain {
            6.. => (Color::from_hex(0xE8A317), Color::from_hex(0x281502)),
            4..=5 => (Color::from_hex(0xD43862), Color::WHITE),
            2..=3 => (Color::from_hex(0x7C48E8), Color::WHITE),
            1 => (Color::from_hex(0x2B7BE0), Color::WHITE),
            0 => (
                Color::rgba(20, 28, 44, 180),
                Color::rgba(220, 228, 242, 225),
            ),
        };
        let (bw, bh, font_sz, label) = if show_name_footer {
            (28.0, 18.0, 11.0, format!("{chain}链"))
        } else {
            (18.0, 15.0, 10.5, format!("{chain}"))
        };
        let bx = rect.right() - bw - if show_name_footer { 3.0 } else { -1.0 };
        let by = rect.y + if show_name_footer { 3.0 } else { -1.0 };
        canvas.fill_rounded_rect(Rect::new(bx, by, bw, bh), Radius::uniform(5.0), bg);
        canvas.draw_text_fast(
            fonts,
            &label,
            bx + bw * 0.5,
            by + bh * 0.5,
            &TextStyle::new(font_sz, fg)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }
}

fn draw_rank_medal(canvas: &mut Canvas, fonts: &FontBook, cx: f32, cy: f32, rank: Option<usize>) {
    let sz = 36.0;
    let rect = Rect::new(cx - sz * 0.5, cy - sz * 0.5, sz, sz);
    let r = Radius::uniform(11.0);
    let (bg_top, bg_bot, bd, fg) = match rank {
        Some(1) => (
            Color::from_hex(0xFCE082),
            Color::from_hex(0xE2A220),
            Color::from_hex(0xC98810),
            Color::from_hex(0x2B1902),
        ),
        Some(2) => (
            Color::from_hex(0xE8EEF6),
            Color::from_hex(0xB8C6DA),
            Color::from_hex(0x96A8C2),
            Color::from_hex(0x1E2A3C),
        ),
        Some(3) => (
            Color::from_hex(0xF5CFAF),
            Color::from_hex(0xCE8E5E),
            Color::from_hex(0xB47244),
            Color::from_hex(0x361B08),
        ),
        _ => (
            Color::from_hex(0xF1F4F9),
            Color::from_hex(0xE8EDF5),
            Color::from_hex(0xD5DEE9),
            Color::from_hex(0x475569),
        ),
    };
    let grad = LinearGradient::vertical(rect.y, rect.bottom(), bg_top, bg_bot);
    canvas.fill_linear_gradient(rect, r, &grad);
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.1, bd));
    let txt = rank.map_or_else(|| "-".to_owned(), |v| v.to_string());
    canvas.draw_text_fast(
        fonts,
        &txt,
        cx,
        cy,
        &TextStyle::new(if txt.len() >= 3 { 13.5 } else { 17.5 }, fg)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_player_avatar(
    canvas: &mut Canvas,
    fonts: &FontBook,
    cx: f32,
    cy: f32,
    diameter: f32,
    display_name: &str,
    avatar: Option<&Image>,
    rank: usize,
    is_self: bool,
) {
    let r = diameter * 0.5;
    let d_u32 = diameter.round() as u32;
    if let Some(img) = avatar
        && let Ok(mut cv) = Canvas::new(d_u32, d_u32, Color::from_hex(0x1E2638))
        && let Ok(resized) = img.resize_fit(d_u32, d_u32, FitMode::Cover, ResizeFilter::Lanczos3)
    {
        cv.paste(&resized, 0, 0);
        cv.round_corners(Radius::uniform(r));
        canvas.paste(
            &cv.into_image(),
            (cx - r).round() as i32,
            (cy - r).round() as i32,
        );
    } else if let Ok(mut cv) = Canvas::new(d_u32, d_u32, Color::from_hex(0x3B5074)) {
        let (c1, c2) = match rank % 4 {
            1 => (Color::from_hex(0x526B96), Color::from_hex(0x283856)),
            2 => (Color::from_hex(0x3F7286), Color::from_hex(0x1E3D4B)),
            3 => (Color::from_hex(0x7C5E96), Color::from_hex(0x3E2B52)),
            _ => (Color::from_hex(0x7D6A46), Color::from_hex(0x413520)),
        };
        let grad = LinearGradient::vertical(0.0, diameter, c1, c2);
        cv.fill_linear_gradient(Rect::new(0.0, 0.0, diameter, diameter), Radius::ZERO, &grad);
        let ch: String = display_name.chars().take(1).collect();
        cv.draw_text_fast(
            fonts,
            if ch.is_empty() { "潮" } else { &ch },
            r,
            r,
            &TextStyle::new(20.0, Color::WHITE)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
        cv.round_corners(Radius::uniform(r));
        canvas.paste(
            &cv.into_image(),
            (cx - r).round() as i32,
            (cy - r).round() as i32,
        );
    }

    let rim = if is_self || rank == 1 {
        Color::from_hex(0xE2AA34)
    } else if rank == 2 {
        Color::from_hex(0xA4B4C8)
    } else if rank == 3 {
        Color::from_hex(0xCA8C5E)
    } else {
        Color::rgba(28, 42, 68, 34)
    };
    canvas.stroke_circle(
        cx,
        cy,
        r + 0.8,
        Stroke::new(if rank <= 3 || is_self { 2.0 } else { 1.1 }, rim),
    );
}

fn draw_empty_panel(canvas: &mut Canvas, fonts: &FontBook, rect: Rect, hint: &str) {
    let r = Radius::uniform(18.0);
    canvas.fill_rounded_rect(rect, r, Color::WHITE);
    canvas.stroke_rounded_rect(rect, r, Stroke::new(1.1, Color::rgba(24, 36, 58, 22)));
    canvas.draw_text_fast(
        fonts,
        hint,
        rect.x + rect.width * 0.5,
        rect.y + rect.height * 0.5,
        &TextStyle::new(16.0, Color::from_hex(0x5A6A82))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_endless_and_matrix_cards_in_memory() {
        let endless = ChallengeRankCardData {
            kind: ChallengeRankKind::Endless,
            title: "海蚀无尽群排行".to_owned(),
            badge_text: "本群榜".to_owned(),
            subtitle: "期次 #499200  ·  按已保存最高总分排行".to_owned(),
            countdown_text: None,
            top_score: Some(6840),
            avg_score: Some(5920.0),
            total_label: "2 人".to_owned(),
            total_sub: "范围绑定 18 人".to_owned(),
            rows: vec![ChallengeRankRowView {
                rank: Some(1),
                avatar_key: "p1".to_owned(),
                avatar_subject: None,
                remote_user_id: None,
                display_name: "海蚀大帝".to_owned(),
                uid: "104352819".to_owned(),
                uid_label: "UID 104352819".to_owned(),
                bot_alias: Some("诺诺Bot".to_owned()),
                score: 6840,
                grade: Some("SSS".to_owned()),
                team_count: None,
                highest_team_score: None,
                squads: vec![
                    ChallengeSquadView {
                        label: "上半".to_owned(),
                        score: Some(3480),
                        roles: vec![
                            ChallengeRoleBadge {
                                role_id: Some(1409),
                                name: "卡提希娅".to_owned(),
                                chain: Some(6),
                            },
                            ChallengeRoleBadge {
                                role_id: Some(1505),
                                name: "守岸人".to_owned(),
                                chain: Some(2),
                            },
                        ],
                        buff_icon_url: None,
                        buff_quality: Some(5),
                    },
                    ChallengeSquadView {
                        label: "下半".to_owned(),
                        score: Some(3360),
                        roles: vec![ChallengeRoleBadge {
                            role_id: Some(1304),
                            name: "今汐".to_owned(),
                            chain: Some(3),
                        }],
                        buff_icon_url: None,
                        buff_quality: Some(4),
                    },
                ],
                is_self: true,
            }],
            self_row: None,
            empty_hint: String::new(),
            footnote: "测试".to_owned(),
        };
        let img =
            render_challenge_rank_card_rgba(&endless, &BTreeMap::new(), &BTreeMap::new()).unwrap();
        assert_eq!(img.width(), CANVAS_WIDTH);
    }

    #[test]
    #[ignore]
    fn render_challenge_rank_previews_to_artifacts() {
        let out_dir = std::path::Path::new(
            "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f",
        );
        let avatar_root = std::path::Path::new("data/wuwann/resources/waves_avatar");

        let role_ids = [
            1409_u32, 1505, 1506, 1507, 1304, 1205, 1603, 1107, 1503, 1207,
        ];
        let mut portraits = BTreeMap::new();
        for id in role_ids {
            let p = avatar_root.join(format!("role_head_{id}.png"));
            if let Ok(b) = std::fs::read(&p)
                && let Ok(img) = Image::decode(&b)
            {
                portraits.insert(id, img);
            }
        }

        let names = [
            (
                "星海巡礼",
                "104352819",
                "诺诺Bot",
                6980_u64,
                "SSS",
                3580_u64,
                3400_u64,
                true,
            ),
            (
                "汐汐单推人",
                "700881234",
                "星声Bot",
                6420,
                "SSS",
                3290,
                3130,
                false,
            ),
            (
                "卡提希娅的剑",
                "512039481",
                "守岸人助手",
                5890,
                "SSS",
                3010,
                2880,
                false,
            ),
            (
                "守岸人值班员",
                "805521009",
                "黑海岸主机",
                5140,
                "SS",
                2680,
                2460,
                false,
            ),
            (
                "今州摸鱼王",
                "609823411",
                "今州情报站",
                4380,
                "S",
                2290,
                2090,
                false,
            ),
            (
                "声骸强化失败",
                "901239842",
                "漂泊者小窝",
                3410,
                "A",
                1810,
                1600,
                false,
            ),
        ];
        let mut player_avatars = BTreeMap::new();
        let mut endless_rows = Vec::new();
        for (i, &(nick, uid, bot_alias, score, grade, s1, s2, is_self)) in names.iter().enumerate()
        {
            let key = format!("p{i}");
            if let Some(img) = portraits.get(&role_ids[i % role_ids.len()]) {
                player_avatars.insert(key.clone(), img.clone());
            }
            endless_rows.push(ChallengeRankRowView {
                rank: Some(i + 1),
                avatar_key: key,
                avatar_subject: None,
                remote_user_id: None,
                display_name: nick.to_owned(),
                uid: uid.to_owned(),
                uid_label: format!("UID {uid}"),
                bot_alias: Some(bot_alias.to_owned()),
                score,
                grade: Some(grade.to_owned()),
                team_count: None,
                highest_team_score: None,
                squads: vec![
                    ChallengeSquadView {
                        label: "上半".to_owned(),
                        score: Some(s1),
                        roles: vec![
                            ChallengeRoleBadge {
                                role_id: Some(1409),
                                name: "卡提希娅".to_owned(),
                                chain: Some(if i == 0 { 6 } else { 2 }),
                            },
                            ChallengeRoleBadge {
                                role_id: Some(1505),
                                name: "守岸人".to_owned(),
                                chain: Some(2),
                            },
                            ChallengeRoleBadge {
                                role_id: Some(1506),
                                name: "菲比".to_owned(),
                                chain: Some(0),
                            },
                        ],
                        buff_icon_url: None,
                        buff_quality: Some(5),
                    },
                    ChallengeSquadView {
                        label: "下半".to_owned(),
                        score: Some(s2),
                        roles: vec![
                            ChallengeRoleBadge {
                                role_id: Some(1304),
                                name: "今汐".to_owned(),
                                chain: Some(if i < 2 { 6 } else { 1 }),
                            },
                            ChallengeRoleBadge {
                                role_id: Some(1205),
                                name: "长离".to_owned(),
                                chain: Some(1),
                            },
                            ChallengeRoleBadge {
                                role_id: Some(1503),
                                name: "维里奈".to_owned(),
                                chain: Some(4),
                            },
                        ],
                        buff_icon_url: None,
                        buff_quality: Some(4),
                    },
                ],
                is_self,
            });
        }

        let endless_data = ChallengeRankCardData {
            kind: ChallengeRankKind::Endless,
            title: "海蚀无尽总排行".to_owned(),
            badge_text: "第 1 页".to_owned(),
            subtitle: "起始 2026-12-22  ·  全服第三方无尽第 12 层榜单".to_owned(),
            countdown_text: None,
            top_score: Some(6980),
            avg_score: Some(5370.0),
            total_label: "6 人".to_owned(),
            total_sub: "第 1 页样本".to_owned(),
            rows: endless_rows,
            self_row: None,
            empty_hint: String::new(),
            footnote: "数据来自第三方挑战榜单 · 展示上下半场阵容与信物增益".to_owned(),
        };
        let endless_img =
            render_challenge_rank_card_rgba(&endless_data, &portraits, &player_avatars).unwrap();
        endless_img
            .save(out_dir.join("wuwann_endless_rank_v2_1200.png"))
            .unwrap();

        let sample_scores = [225_325u64, 185_595, 116_078, 77_934, 56_460, 33_273];
        let sample_teams = [12u32, 15, 6, 8, 6, 6];
        let sample_bests = [50_652u64, 35_579, 58_577, 34_248, 14_332, 10_327];
        let matrix_rows: Vec<ChallengeRankRowView> = names
            .iter()
            .enumerate()
            .map(|(i, &(nick, uid, _, _, _, _, _, is_self))| {
                let total = sample_scores[i];
                let best = sample_bests[i];
                ChallengeRankRowView {
                    rank: Some(i + 1),
                    avatar_key: format!("p{i}"),
                    avatar_subject: None,
                    remote_user_id: None,
                    display_name: nick.to_owned(),
                    uid: uid.to_owned(),
                    uid_label: format!("UID {uid}"),
                    bot_alias: None,
                    score: total,
                    grade: None,
                    team_count: Some(sample_teams[i]),
                    highest_team_score: Some(best),
                    squads: vec![ChallengeSquadView {
                        label: "最高分队".to_owned(),
                        score: Some(best),
                        roles: vec![
                            ChallengeRoleBadge {
                                role_id: Some(1409),
                                name: "卡提希娅".to_owned(),
                                chain: Some(if i == 0 {
                                    6
                                } else if i == 1 {
                                    4
                                } else {
                                    2
                                }),
                            },
                            ChallengeRoleBadge {
                                role_id: Some(1507),
                                name: "赞妮".to_owned(),
                                chain: Some(if i < 2 { 1 } else { 0 }),
                            },
                            ChallengeRoleBadge {
                                role_id: Some(1505),
                                name: "守岸人".to_owned(),
                                chain: Some(2),
                            },
                        ],
                        buff_icon_url: None,
                        buff_quality: None,
                    }],
                    is_self,
                }
            })
            .collect();
        let matrix_data = ChallengeRankCardData {
            kind: ChallengeRankKind::Matrix,
            title: "奇点矩阵群排行".to_owned(),
            badge_text: "本群榜".to_owned(),
            subtitle: "版本 v4.0  ·  本地战绩优先，不足部分已补充远端样本".to_owned(),
            countdown_text: format_matrix_countdown(Some((2_645_460_000, chrono::Utc::now()))),
            top_score: Some(225_325),
            avg_score: Some(115_777.0),
            total_label: "6 人".to_owned(),
            total_sub: "本地提交 6 份".to_owned(),
            rows: matrix_rows,
            self_row: None,
            empty_hint: String::new(),
            footnote: "奇点扩张矩阵 · 展示最高分代表队与出战队数".to_owned(),
        };
        let matrix_img =
            render_challenge_rank_card_rgba(&matrix_data, &portraits, &player_avatars).unwrap();
        matrix_img
            .save(out_dir.join("wuwann_matrix_rank_v3_1200.png"))
            .unwrap();
    }
}
