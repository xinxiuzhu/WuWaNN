//! 抽卡欧非排行（`ww欧狗榜` / `ww非酋榜` / `ww武器欧狗榜` / `ww武器非酋榜` / `ww连金榜` / `ww连歪榜`）
//! 高定榜单绘制器（纯 `nuono-canvas`）。
//!
//! 视觉与排版规范（1020px 紧凑画幅，与全站榜单体系统一）：
//! - 去框化双主题实景头图：欧气系（欧狗/武器欧狗/连金）配炽金落日海面（`bg_gacha_lucky_hero.jpg`），
//!   非酋系（非酋/武器非酋/连歪）配猩红燃烧荒原（`bg_gacha_unlucky_hero.jpg`）+ Apple 清透光学微虚化；
//! - 右侧三组悬浮大数字：榜首战绩 / 本页均值 / 页码规模，无套娃黑盒；
//! - 榜单行（76px）：前三金属勋章 + 真实圆形头像 + 昵称/UID + 总抽数与均抽辅助指标 + 相对对比水位条 + 右侧大号核心主指标。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::{collections::BTreeMap, sync::OnceLock};

use anyhow::Result;
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use super::model::{GachaRankMetric, GachaRankScope, RankReport, RankRow};
use crate::{
    database::AvatarIdentity,
    graphics::encode_canvas,
    rank::card_common::{
        clean_bot_alias, draw_bot_alias_pill, draw_region_pill, valid_remote_qq_id,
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

const HERO_H: f32 = 212.0;
const ROW_H: f32 = 88.0;
const ROW_GAP: f32 = 8.0;
const EMPTY_BODY_H: f32 = 176.0;

/// 抽卡欧非榜单行视图数据。
#[derive(Clone, Debug)]
pub(crate) struct GachaRankRowView {
    pub rank: Option<u64>,
    pub avatar_key: String,
    pub avatar_subject: Option<AvatarIdentity>,
    pub remote_user_id: Option<String>,
    pub display_name: String,
    pub uid: String,
    pub uid_label: String,
    pub bot_alias: Option<String>,
    pub primary_value: Option<f64>,
    pub total_pulls: Option<u64>,
    pub avg_gold: Option<f64>,
    pub avg_up: Option<f64>,
    pub evaluation: String,
    pub is_self: bool,
}

/// 抽卡欧非榜整图视图数据。
#[derive(Clone, Debug)]
pub(crate) struct GachaRankCardData {
    pub metric: GachaRankMetric,
    pub title: String,
    pub badge_text: String,
    pub subtitle: String,
    pub condition_text: Option<String>,
    pub top_value: Option<f64>,
    pub avg_value: Option<f64>,
    pub page_label: String,
    pub sample_sub: String,
    pub rows: Vec<GachaRankRowView>,
    pub self_row: Option<GachaRankRowView>,
    pub footnote: String,
}

impl GachaRankCardData {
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

fn gacha_lucky_hero_bg() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            Image::decode(include_bytes!(
                "../../../assets/rank/bg_gacha_lucky_hero.jpg"
            ))
            .ok()
        })
        .as_ref()
}

fn gacha_unlucky_hero_bg() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            Image::decode(include_bytes!(
                "../../../assets/rank/bg_gacha_unlucky_hero.jpg"
            ))
            .ok()
        })
        .as_ref()
}

fn is_lucky_metric(metric: GachaRankMetric) -> bool {
    matches!(
        metric,
        GachaRankMetric::CharacterLucky
            | GachaRankMetric::WeaponLucky
            | GachaRankMetric::ConsecutiveUp
    )
}

fn is_streak_metric(metric: GachaRankMetric) -> bool {
    matches!(
        metric,
        GachaRankMetric::ConsecutiveUp | GachaRankMetric::ConsecutiveNonUp
    )
}

fn format_metric_value(metric: GachaRankMetric, val: f64) -> String {
    if is_streak_metric(metric) {
        format!("{}", val.round() as u64)
    } else {
        format!("{val:.1}")
    }
}

fn metric_unit(metric: GachaRankMetric) -> &'static str {
    if is_streak_metric(metric) {
        "连"
    } else {
        "抽"
    }
}

// ──────────────────────────── 视图数据构造 ────────────────────────────

pub(crate) fn build_gacha_rank_card_data(
    report: &RankReport,
    self_uid: Option<&str>,
    group_nicknames: &BTreeMap<String, String>,
    caller_name: Option<&str>,
) -> GachaRankCardData {
    let metric = report.query.metric;
    let scope = report.query.scope;

    let map_row = |row: &RankRow, idx: usize| -> GachaRankRowView {
        let is_self = row.uid.as_deref().is_some_and(|u| Some(u) == self_uid);
        let platform_nick = row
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
                row.name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
            })
            .or_else(|| {
                row.alias
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != "LOCAL")
                    .map(ToOwned::to_owned)
            })
            .unwrap_or_else(|| {
                row.uid
                    .as_deref()
                    .map(|u| format!("UID {u}"))
                    .unwrap_or_else(|| "漂泊者".to_owned())
            });
        let uid_str = row.uid.as_deref().unwrap_or("未知");
        let evaluation = evaluate_gacha_row(metric, row);
        GachaRankRowView {
            rank: row.rank,
            avatar_key: format!("gacha:{uid_str}:{idx}"),
            avatar_subject: row.avatar_subject.clone(),
            remote_user_id: valid_remote_qq_id(row.remote_user_id.as_deref()),
            display_name,
            uid: uid_str.to_owned(),
            uid_label: format!("UID {uid_str}"),
            bot_alias: clean_bot_alias(row.alias.as_deref()),
            primary_value: row.value.or_else(|| metric.value(row)),
            total_pulls: row.total_pulls,
            avg_gold: row.avg_gold,
            avg_up: row.avg_up,
            evaluation,
            is_self,
        }
    };

    let rows: Vec<GachaRankRowView> = report
        .rows
        .iter()
        .enumerate()
        .map(|(i, r)| map_row(r, i))
        .collect();
    let self_row = report.self_row.as_ref().map(|r| map_row(r, 999));

    let valid_vals: Vec<f64> = rows.iter().filter_map(|r| r.primary_value).collect();
    let top_value = valid_vals.first().copied();
    let avg_value = (!valid_vals.is_empty())
        .then_some(valid_vals.iter().sum::<f64>() / valid_vals.len() as f64);

    let scope_prefix = match scope {
        GachaRankScope::Group => "群",
        GachaRankScope::Bot => "本机",
        GachaRankScope::All => "全服",
    };
    let title = format!("{scope_prefix} · {}", metric.title());
    let badge_text = match report.total_pages {
        Some(total) => format!("第 {} / {total} 页", report.query.page),
        None => format!("第 {} 页", report.query.page),
    };
    let order_hint = if metric.ascending() {
        "数值越低越欧"
    } else {
        "数值越高越靠前"
    };
    let subtitle = format!("{}  ·  {order_hint}", metric.value_label());

    let page_label = format!("{} 人", rows.len());
    let sample_sub = match report.candidate_count {
        Some(c) => format!("范围绑定 {c} 人"),
        None => format!("第三方第 {} 页", report.query.page),
    };

    let footnote = match metric {
        GachaRankMetric::ConsecutiveNonUp => {
            "仅统计精准调谐池 · 连歪按连续未触发双连 UP 统计 · 仅供娱乐参考"
        }
        _ if scope == GachaRankScope::All => {
            "数据来自第三方抽卡榜单（角色榜 ≥500 抽 / 武器榜 ≥300 抽）· 仅供娱乐参考"
        }
        _ => "仅统计角色/武器精准调谐记录 · 发送 ww刷新抽卡 可同步最新数据",
    };

    let condition_text = Some(
        match metric {
            GachaRankMetric::CharacterLucky | GachaRankMetric::CharacterUnlucky => {
                "上榜条件：角色 UP 池总抽数 ≥ 500，且使用过 ww抽卡记录"
            }
            GachaRankMetric::WeaponLucky | GachaRankMetric::WeaponUnlucky => {
                "上榜条件：武器 UP 池总抽数 ≥ 300，且使用过 ww抽卡记录"
            }
            GachaRankMetric::ConsecutiveUp | GachaRankMetric::ConsecutiveNonUp => {
                "上榜条件：使用过 ww抽卡记录 同步精准调谐数据"
            }
        }
        .to_owned(),
    );

    GachaRankCardData {
        metric,
        title,
        badge_text,
        subtitle,
        condition_text,
        top_value,
        avg_value,
        page_label,
        sample_sub,
        rows,
        self_row,
        footnote: footnote.to_owned(),
    }
}

/// 按原版 WWUID 阈值计算每行趣味欧非评价文案。
fn evaluate_gacha_row(metric: GachaRankMetric, row: &RankRow) -> String {
    match metric {
        GachaRankMetric::CharacterLucky | GachaRankMetric::CharacterUnlucky => {
            let avg_up = row.avg_up.unwrap_or(0.0);
            if avg_up <= 0.0 {
                "暂无数据"
            } else if avg_up <= 60.0 {
                "欧皇降临"
            } else if avg_up <= 70.0 {
                "运气不错"
            } else if avg_up <= 80.0 {
                "平稳保底"
            } else if avg_up <= 90.0 {
                "运气一般"
            } else {
                "非酋本酋"
            }
        }
        GachaRankMetric::WeaponLucky | GachaRankMetric::WeaponUnlucky => {
            let avg_gold = row.avg_gold.unwrap_or(0.0);
            if avg_gold <= 0.0 {
                "暂无数据"
            } else if avg_gold <= 45.0 {
                "欧狗在此"
            } else if avg_gold <= 52.0 {
                "小欧一把"
            } else if avg_gold <= 59.0 {
                "平稳保底"
            } else if avg_gold <= 65.0 {
                "运气不好"
            } else {
                "非到极致"
            }
        }
        GachaRankMetric::ConsecutiveUp => {
            let max_up = row.max_consecutive_up.unwrap_or(0);
            if max_up == 0 {
                "暂无数据"
            } else if max_up >= 5 {
                "欧皇降临"
            } else if max_up == 4 {
                "运气爆棚"
            } else if max_up == 3 {
                "小欧一把"
            } else if max_up == 2 {
                "运气不错"
            } else {
                "平平无奇"
            }
        }
        GachaRankMetric::ConsecutiveNonUp => {
            let max_non_up = row.max_consecutive_non_up.unwrap_or(0);
            if max_non_up == 0 {
                "暂无数据"
            } else if max_non_up >= 5 {
                "非酋之王"
            } else if max_non_up == 4 {
                "非到极致"
            } else if max_non_up == 3 {
                "运气太差"
            } else if max_non_up == 2 {
                "略微偏非"
            } else {
                "偶尔小歪"
            }
        }
    }
    .to_owned()
}

// ──────────────────────────── 主渲染入口 ────────────────────────────

pub(crate) fn render_gacha_rank_card_with_output(
    data: &GachaRankCardData,
    player_avatars: &BTreeMap<String, Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_gacha_rank_card_canvas(data, player_avatars)?;
    encode_canvas(canvas, output)
}

#[cfg(test)]
pub(crate) fn render_gacha_rank_card_rgba(
    data: &GachaRankCardData,
    player_avatars: &BTreeMap<String, Image>,
) -> Result<RgbaImage> {
    let canvas = render_gacha_rank_card_canvas(data, player_avatars)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("抽卡欧非榜画布转换失败"))
}

fn render_gacha_rank_card_canvas(
    data: &GachaRankCardData,
    player_avatars: &BTreeMap<String, Image>,
) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = if is_lucky_metric(data.metric) {
        ElementPalette::for_attribute(5)
    } else {
        ElementPalette::for_attribute(6)
    };

    let list_h = if data.rows.is_empty() {
        EMPTY_BODY_H
    } else {
        data.rows.len() as f32 * ROW_H + data.rows.len().saturating_sub(1) as f32 * ROW_GAP
    };
    let self_h = if data.self_row.is_some() {
        16.0 + 28.0 + ROW_H
    } else {
        0.0
    };
    let foot_note_h = 26.0;
    let total_h =
        (TOP_Y + HERO_H + 20.0 + list_h + self_h + 14.0 + foot_note_h + 16.0 + 62.0).ceil() as u32;

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_top)?;
    draw_atmospheric_background(&mut canvas, &palette);

    let mut y = TOP_Y;
    draw_gacha_rank_hero(&mut canvas, fonts, data, y);
    y += HERO_H + 20.0;

    let max_val = data
        .rows
        .iter()
        .chain(data.self_row.iter())
        .filter_map(|r| r.primary_value)
        .fold(0.0_f64, f64::max)
        .max(1.0);

    if data.rows.is_empty() {
        let rect = Rect::new(MARGIN_X, y, CONTENT_W, EMPTY_BODY_H);
        let r = Radius::uniform(18.0);
        canvas.fill_rounded_rect(rect, r, Color::WHITE);
        canvas.stroke_rounded_rect(rect, r, Stroke::new(1.1, Color::rgba(24, 36, 58, 22)));
        canvas.draw_text_fast(
            fonts,
            "当前范围暂无可上榜的抽卡记录，私聊导入抽卡链接后即可参与排行",
            rect.x + rect.width * 0.5,
            rect.y + rect.height * 0.5,
            &TextStyle::new(15.5, Color::from_hex(0x5A6A82))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
        y += EMPTY_BODY_H;
    } else {
        for (idx, row) in data.rows.iter().enumerate() {
            draw_gacha_rank_row(
                &mut canvas,
                fonts,
                Rect::new(MARGIN_X, y, CONTENT_W, ROW_H),
                data.metric,
                row,
                max_val,
                player_avatars,
            );
            y += ROW_H;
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
        draw_gacha_rank_row(
            &mut canvas,
            fonts,
            Rect::new(MARGIN_X, y, CONTENT_W, ROW_H),
            data.metric,
            me,
            max_val,
            player_avatars,
        );
        y += ROW_H;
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

// ──────────────────────────── 去框化星海欧非 Hero ────────────────────────────

fn draw_gacha_rank_hero(canvas: &mut Canvas, fonts: &FontBook, data: &GachaRankCardData, y: f32) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, HERO_H);
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 2.0, rect.y + 7.0, rect.width, rect.height),
        Radius::uniform(22.0),
        Color::rgba(14, 16, 34, 52),
    );

    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    let lucky = is_lucky_metric(data.metric);
    let (bg_img, accent_hi, accent_rim, veil_l, veil_r) = if lucky {
        (
            gacha_lucky_hero_bg(),
            Color::from_hex(0xFFE394),
            Color::rgba(246, 206, 122, 175),
            Color::rgba(28, 16, 12, 118),
            Color::rgba(20, 10, 8, 180),
        )
    } else {
        (
            gacha_unlucky_hero_bg(),
            Color::from_hex(0xFFA6BA),
            Color::rgba(236, 124, 148, 175),
            Color::rgba(24, 10, 14, 92),
            Color::rgba(16, 8, 12, 160),
        )
    };

    if let Ok(mut hero) = Canvas::new(cw, ch, Color::from_hex(0x14182A)) {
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

        // 左侧标题锁组
        let lx = 34.0;
        let title_y = 76.0;
        let title_style = TextStyle::new(36.0, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        hero.draw_text_fast(fonts, &data.title, lx, title_y, &title_style);
        let tw = fonts.measure_fast(&data.title, &title_style).width;

        let bs = TextStyle::new(13.0, Color::from_hex(0x1E1824))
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
            120.0,
            &TextStyle::new(15.0, Color::rgba(226, 234, 248, 228))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );

        if let Some(cond) = data.condition_text.as_deref() {
            hero.draw_text_fast(
                fonts,
                cond,
                lx,
                154.0,
                &TextStyle::new(13.2, Color::from_hex(0xFFE394))
                    .weight(FontWeight::SemiBold)
                    .anchor(TextAnchor::LeftCenter),
            );
        }

        hero.stroke_line(
            Point::new(606.0, 40.0),
            Point::new(606.0, ch as f32 - 40.0),
            Stroke::new(1.0, Color::rgba(255, 244, 224, 52)),
        );

        // 右侧三组悬浮大数字
        let lbl_style = TextStyle::new(12.8, Color::rgba(210, 220, 240, 218))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter);
        let foot_style = TextStyle::new(12.2, Color::rgba(218, 226, 244, 192))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter);
        let unit = metric_unit(data.metric);

        let c1 = 638.0;
        hero.draw_text_fast(fonts, "榜首战绩", c1, 58.0, &lbl_style);
        let top_str = data
            .top_value
            .map(|v| format_metric_value(data.metric, v))
            .unwrap_or_else(|| "--".to_owned());
        draw_num_then_unit(
            &mut hero,
            fonts,
            &top_str,
            if top_str == "--" { "" } else { unit },
            c1,
            104.0,
            36.0,
            14.5,
            accent_hi,
            Color::rgba(226, 232, 246, 212),
        );
        hero.draw_text_fast(fonts, data.metric.value_label(), c1, 144.0, &foot_style);

        let c2 = 822.0;
        hero.draw_text_fast(fonts, "本页均值", c2, 58.0, &lbl_style);
        let avg_str = data
            .avg_value
            .map(|v| format!("{v:.1}"))
            .unwrap_or_else(|| "--".to_owned());
        draw_num_then_unit(
            &mut hero,
            fonts,
            &avg_str,
            if avg_str == "--" { "" } else { unit },
            c2,
            104.0,
            34.0,
            14.0,
            Color::from_hex(0xF6F9FF),
            Color::rgba(218, 226, 242, 210),
        );
        hero.draw_text_fast(fonts, "本页平均水平", c2, 144.0, &foot_style);

        let c3 = 994.0;
        hero.draw_text_fast(fonts, "上榜规模", c3, 58.0, &lbl_style);
        hero.draw_text_fast(
            fonts,
            &data.page_label,
            c3,
            104.0,
            &TextStyle::new(
                32.0,
                if lucky {
                    Color::from_hex(0xFFF3D4)
                } else {
                    Color::from_hex(0xFFD699)
                },
            )
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
        );
        hero.draw_text_fast(fonts, &data.sample_sub, c3, 144.0, &foot_style);

        hero.round_corners(Radius::uniform(22.0));
        canvas.paste(
            &hero.into_image(),
            rect.x.round() as i32,
            rect.y.round() as i32,
        );
    }

    canvas.stroke_rounded_rect(rect, Radius::uniform(22.0), Stroke::new(1.3, accent_rim));
}

// ──────────────────────────── 榜单单行 ────────────────────────────

fn draw_gacha_rank_row(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    metric: GachaRankMetric,
    row: &GachaRankRowView,
    max_val: f64,
    player_avatars: &BTreeMap<String, Image>,
) {
    let radius = Radius::uniform(14.0);
    let rank = row.rank.unwrap_or(99);
    let lucky = is_lucky_metric(metric);

    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.0, rect.y + 2.5, rect.width, rect.height),
        radius,
        Color::rgba(16, 24, 42, 14),
    );

    let (bg_top, bg_bot, border_col, border_w) = if row.is_self {
        (
            Color::from_hex(0xFFFBF0),
            Color::from_hex(0xFFF3D8),
            Color::from_hex(0xDCA438),
            1.5,
        )
    } else if rank == 1 {
        if lucky {
            (
                Color::from_hex(0xFFFDF6),
                Color::from_hex(0xFFF7E4),
                Color::from_hex(0xE6C472),
                1.3,
            )
        } else {
            (
                Color::from_hex(0xFFF9FA),
                Color::from_hex(0xFCEFF2),
                Color::from_hex(0xE29AAE),
                1.3,
            )
        }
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

    // 1. 排名勋章
    draw_rank_medal(canvas, fonts, rect.x + 36.0, cy, row.rank);

    // 2. 圆形玩家头像（52px）
    draw_player_avatar(
        canvas,
        fonts,
        rect.x + 92.0,
        cy,
        52.0,
        &row.display_name,
        player_avatars.get(&row.avatar_key),
        rank,
        row.is_self,
    );

    // 3. 昵称 + 区服/UID + 来源机器人胶囊
    let name_x = rect.x + 130.0;
    let id_w = 226.0;
    let has_bot = row.bot_alias.is_some();
    let name_y = if has_bot { cy - 22.0 } else { cy - 11.0 };
    let uid_y = if has_bot { cy + 1.5 } else { cy + 13.0 };
    let name_max_w = if row.is_self { id_w - 46.0 } else { id_w };
    let name_style = TextStyle::new(16.5, Color::from_hex(0x162032))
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
        &TextStyle::new(12.4, uid_col)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter)
            .max_width((name_x + id_w - ux).max(60.0))
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    if let Some(alias) = row.bot_alias.as_deref() {
        draw_bot_alias_pill(canvas, fonts, alias, name_x, cy + 23.0, id_w);
    }

    // 4. 中部辅助指标（总抽数 / 均金 / UP均抽）+ 柔和对比条
    let mid_x = rect.x + 374.0;
    let mid_w = 422.0;
    let pulls_txt = row
        .total_pulls
        .map(|v| format!("{} 抽", format_thousands(v)))
        .unwrap_or_else(|| "--".to_owned());
    let gold_txt = row
        .avg_gold
        .map(|v| format!("{v:.1}"))
        .unwrap_or_else(|| "--".to_owned());
    let up_txt = row
        .avg_up
        .map(|v| format!("{v:.1}"))
        .unwrap_or_else(|| "--".to_owned());
    let detail_line = if metric.weapon() {
        format!("总抽数 {pulls_txt}   ·   平均出金 {gold_txt} 抽")
    } else {
        format!("总抽数 {pulls_txt}   ·   均金 {gold_txt}   ·   UP均抽 {up_txt}")
    };
    canvas.draw_text_fast(
        fonts,
        &detail_line,
        mid_x,
        cy - 10.0,
        &TextStyle::new(13.0, Color::from_hex(0x52637C))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );

    let bar_h = 7.0;
    let bar_y = cy + 10.0;
    canvas.fill_rounded_rect(
        Rect::new(mid_x, bar_y, mid_w, bar_h),
        Radius::uniform(3.5),
        Color::rgba(22, 34, 56, 18),
    );
    if let Some(val) = row.primary_value {
        let ratio = if metric.ascending() {
            // 越低越欧：按 80 抽上限映射，越低条越短越轻盈
            (val / 80.0).clamp(0.08, 1.0) as f32
        } else {
            (val / max_val).clamp(0.08, 1.0) as f32
        };
        let fw = (mid_w * ratio).max(bar_h);
        let (c1, c2) = if metric.ascending() {
            // 越低越欧：按抽数区间语义染色（≤50 翡翠绿 / 50~65 沉稳灰蓝 / >65 暖琥珀）
            if val <= 50.0 {
                (Color::from_hex(0x4CC89C), Color::from_hex(0x1D8A68))
            } else if val <= 65.0 {
                (Color::from_hex(0x889EBC), Color::from_hex(0x526C90))
            } else {
                (Color::from_hex(0xE8AD4E), Color::from_hex(0xC67B16))
            }
        } else if lucky {
            (Color::from_hex(0x4CC89C), Color::from_hex(0x1D8A68))
        } else {
            (Color::from_hex(0xEC9C48), Color::from_hex(0xD4385A))
        };
        let bgrad = LinearGradient::horizontal(mid_x, mid_x + fw, c1, c2);
        canvas.fill_linear_gradient(
            Rect::new(mid_x, bar_y, fw, bar_h),
            Radius::uniform(3.5),
            &bgrad,
        );
    }

    // 5. 欧非趣味评价胶囊（与原版评价文案一致）
    if !row.evaluation.is_empty() {
        let (ev_fg, ev_bg, ev_bd) = if row.evaluation.contains('欧')
            || row.evaluation.contains("爆棚")
            || row.evaluation.contains("不错")
        {
            (
                Color::from_hex(0x8C5204),
                Color::from_hex(0xFEF3D6),
                Color::from_hex(0xE2BA5C),
            )
        } else if row.evaluation.contains('非')
            || row.evaluation.contains("太差")
            || row.evaluation.contains("不好")
        {
            (
                Color::from_hex(0xB42246),
                Color::from_hex(0xFDECEF),
                Color::from_hex(0xECA4B4),
            )
        } else {
            (
                Color::from_hex(0x475569),
                Color::from_hex(0xF1F5FA),
                Color::from_hex(0xCBD5E1),
            )
        };
        let ev_w = 104.0;
        let ev_h = 30.0;
        let ev_rect = Rect::new(rect.x + 832.0, cy - ev_h * 0.5, ev_w, ev_h);
        canvas.fill_rounded_rect(ev_rect, Radius::uniform(15.0), ev_bg);
        canvas.stroke_rounded_rect(ev_rect, Radius::uniform(15.0), Stroke::new(1.0, ev_bd));
        canvas.draw_text_fast(
            fonts,
            &row.evaluation,
            ev_rect.x + ev_w * 0.5,
            cy,
            &TextStyle::new(13.8, ev_fg)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }

    // 6. 右侧大号核心主指标
    let rx = rect.right() - 22.0;
    let val_col = if lucky {
        if rank == 1 {
            Color::from_hex(0x9A5804)
        } else {
            Color::from_hex(0x116A4C)
        }
    } else if rank == 1 {
        Color::from_hex(0xB82046)
    } else {
        Color::from_hex(0x9A5208)
    };
    let val_str = row
        .primary_value
        .map(|v| format_metric_value(metric, v))
        .unwrap_or_else(|| "--".to_owned());
    let unit = if val_str == "--" {
        ""
    } else {
        metric_unit(metric)
    };
    draw_num_then_unit_right(
        canvas,
        fonts,
        &val_str,
        unit,
        rx,
        cy - 9.0,
        27.0,
        13.0,
        val_col,
        Color::from_hex(0x64748B),
    );
    canvas.draw_text_fast(
        fonts,
        metric.value_label(),
        rx,
        cy + 15.0,
        &TextStyle::new(11.5, Color::from_hex(0x76869C))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::RightCenter),
    );
}

fn draw_rank_medal(canvas: &mut Canvas, fonts: &FontBook, cx: f32, cy: f32, rank: Option<u64>) {
    let sz = 34.0;
    let rect = Rect::new(cx - sz * 0.5, cy - sz * 0.5, sz, sz);
    let r = Radius::uniform(10.5);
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
        &TextStyle::new(if txt.len() >= 3 { 13.0 } else { 17.0 }, fg)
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
    rank: u64,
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
            &TextStyle::new(19.0, Color::WHITE)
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

#[allow(clippy::too_many_arguments)]
fn draw_num_then_unit(
    canvas: &mut Canvas,
    fonts: &FontBook,
    num: &str,
    unit: &str,
    x: f32,
    cy: f32,
    num_size: f32,
    unit_size: f32,
    num_col: Color,
    unit_col: Color,
) {
    let ns = TextStyle::new(num_size, num_col)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(canvas_fonts(fonts), num, x, cy, &ns);
    if !unit.is_empty() {
        let nw = fonts.measure_fast(num, &ns).width;
        canvas.draw_text_fast(
            fonts,
            unit,
            x + nw + 4.0,
            cy + (num_size - unit_size) * 0.22,
            &TextStyle::new(unit_size, unit_col)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_num_then_unit_right(
    canvas: &mut Canvas,
    fonts: &FontBook,
    num: &str,
    unit: &str,
    right_x: f32,
    cy: f32,
    num_size: f32,
    unit_size: f32,
    num_col: Color,
    unit_col: Color,
) {
    let mut num_right = right_x;
    if !unit.is_empty() {
        let us = TextStyle::new(unit_size, unit_col)
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::RightCenter);
        canvas.draw_text_fast(
            fonts,
            unit,
            right_x,
            cy + (num_size - unit_size) * 0.22,
            &us,
        );
        num_right -= fonts.measure_fast(unit, &us).width + 4.0;
    }
    canvas.draw_text_fast(
        fonts,
        num,
        num_right,
        cy,
        &TextStyle::new(num_size, num_col)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightCenter),
    );
}

fn canvas_fonts(fonts: &FontBook) -> &FontBook {
    fonts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_gacha_rank_card_in_memory() {
        let data = GachaRankCardData {
            metric: GachaRankMetric::CharacterLucky,
            title: "群 · 欧狗榜".to_owned(),
            badge_text: "第 1 / 2 页".to_owned(),
            subtitle: "平均UP抽数  ·  数值越低越欧".to_owned(),
            condition_text: Some(
                "上榜条件：角色 UP 池总抽数 ≥ 500，且使用过 ww抽卡记录".to_owned(),
            ),
            top_value: Some(41.8),
            avg_value: Some(58.4),
            page_label: "1 人".to_owned(),
            sample_sub: "范围绑定 24 人".to_owned(),
            rows: vec![GachaRankRowView {
                rank: Some(1),
                avatar_key: "p0".to_owned(),
                avatar_subject: None,
                remote_user_id: None,
                display_name: "天选欧皇".to_owned(),
                uid: "104352819".to_owned(),
                uid_label: "UID 104352819".to_owned(),
                bot_alias: Some("诺诺Bot".to_owned()),
                primary_value: Some(41.8),
                total_pulls: Some(1280),
                avg_gold: Some(36.2),
                avg_up: Some(41.8),
                evaluation: "欧皇降临".to_owned(),
                is_self: true,
            }],
            self_row: None,
            footnote: "测试".to_owned(),
        };
        let img = render_gacha_rank_card_rgba(&data, &BTreeMap::new()).unwrap();
        assert_eq!(img.width(), CANVAS_WIDTH);
    }

    #[test]
    #[ignore]
    fn render_gacha_rank_previews_to_artifacts() {
        let out_dir = std::path::Path::new(
            "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f",
        );
        let avatar_root = std::path::Path::new(
            "/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource/waves_avatar",
        );
        let role_ids = [1409_u32, 1505, 1506, 1304, 1205, 1603, 1107, 1503];
        let mut player_avatars = BTreeMap::new();
        for (i, id) in role_ids.iter().enumerate() {
            let p = avatar_root.join(format!("role_head_{id}.png"));
            if let Ok(b) = std::fs::read(&p)
                && let Ok(img) = Image::decode(&b)
            {
                player_avatars.insert(format!("p{i}"), img);
            }
        }

        let lucky_samples = [
            (
                "十连双黄怪",
                "104352819",
                "诺诺Bot",
                41.2_f64,
                34.8_f64,
                1460_u64,
                "欧皇降临",
                true,
            ),
            (
                "今汐护体",
                "700881234",
                "早柚Bot",
                46.5,
                39.2,
                1120,
                "欧皇降临",
                false,
            ),
            (
                "守岸人眷顾",
                "512039481",
                "守岸人助手",
                51.8,
                42.1,
                980,
                "欧皇降临",
                false,
            ),
            (
                "卡提希娅真爱",
                "805521009",
                "黑海岸主机",
                62.4,
                48.0,
                1890,
                "运气不错",
                false,
            ),
            (
                "微氪月卡党",
                "609823411",
                "今州情报站",
                68.7,
                51.9,
                640,
                "运气不错",
                false,
            ),
            (
                "稳定发挥选手",
                "901239842",
                "漂泊者小窝",
                75.1,
                55.5,
                820,
                "平稳保底",
                false,
            ),
            (
                "小保底常客",
                "107721330",
                "星声管家",
                84.4,
                60.3,
                1310,
                "运气一般",
                false,
            ),
            (
                "吃满保底人",
                "103318921",
                "共鸣终端",
                94.2,
                65.1,
                1540,
                "非酋本酋",
                false,
            ),
        ];
        let lucky_rows: Vec<GachaRankRowView> = lucky_samples
            .iter()
            .enumerate()
            .map(
                |(i, &(nick, uid, bot_alias, avg_up, avg_gold, pulls, eval, is_self))| {
                    GachaRankRowView {
                        rank: Some(i as u64 + 1),
                        avatar_key: format!("p{i}"),
                        avatar_subject: None,
                        remote_user_id: None,
                        display_name: nick.to_owned(),
                        uid: uid.to_owned(),
                        uid_label: format!("UID {uid}"),
                        bot_alias: Some(bot_alias.to_owned()),
                        primary_value: Some(avg_up),
                        total_pulls: Some(pulls),
                        avg_gold: Some(avg_gold),
                        avg_up: Some(avg_up),
                        evaluation: eval.to_owned(),
                        is_self,
                    }
                },
            )
            .collect();
        let lucky_data = GachaRankCardData {
            metric: GachaRankMetric::CharacterLucky,
            title: "全服 · 欧狗榜".to_owned(),
            badge_text: "第 1 / 50 页".to_owned(),
            subtitle: "平均UP抽数  ·  数值越低越欧".to_owned(),
            condition_text: Some(
                "上榜条件：角色 UP 池总抽数 ≥ 500，且使用过 ww抽卡记录".to_owned(),
            ),
            top_value: Some(41.2),
            avg_value: Some(65.5),
            page_label: "8 人".to_owned(),
            sample_sub: "第三方第 1 页".to_owned(),
            rows: lucky_rows,
            self_row: None,
            footnote: "数据来自第三方抽卡榜单（角色榜 ≥500 抽 / 武器榜 ≥300 抽）· 仅供娱乐参考"
                .to_owned(),
        };
        render_gacha_rank_card_rgba(&lucky_data, &player_avatars)
            .unwrap()
            .save(out_dir.join("wuwann_gacha_lucky_rank_v2_1200.png"))
            .unwrap();
    }
}
