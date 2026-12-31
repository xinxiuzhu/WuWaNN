//! 原创白瓷轻奢 × 曜石鎏金「鸣潮资源简报 · 星声统计 (`ww星声`)」非对称双栏卡片绘制器（纯 `nuono-canvas`）。
//!
//! 设计语言与 `ww卡片` / `ww练度` / `ww探索` 完全一脉相承：
//! - 顶栏：直接复用全插件统一的纯白圆角玩家胶囊（圆形用户头像 + 细金描边 + 昵称 / UID / 联觉与世界等级 + 官方鸣潮标志）
//! - 主体（1080px 非对称画报双栏，清晰主次、一眼直读）：
//!   - 左栏「星声来源画廊」：大画幅平滑抗锯齿矢量环形图（外绕香槟金双轨与星芒菱钻）+ 紧凑双列来源图例
//!   - 右栏「本期账单纵列」：顶部曜石黑金「限定等效抽数 + 当期期次」焦点卡 + 下方 4 张右对齐精算白瓷货币条
//! - 底部：单行融合库洛官方简报引文与极简期次切换提示 + `nuono` 品牌页脚

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::sync::OnceLock;

use anyhow::{Result, ensure};
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use crate::{
    graphics::encode_canvas,
    integrations::kuro::{KuroPeriodDetail, KuroPeriodKind, KuroPeriodNode},
    period::model::PeriodSnapshot,
    render::theme::{
        ElementPalette, NUM_FONT_FAMILY, PlayerCapsuleInfo, draw_atmospheric_background,
        draw_diamond, draw_glass_panel, draw_nuono_footer, draw_player_capsule_header,
        player_capsule_header_height, wuwann_font_book,
    },
};

/// 与 `ww卡片` / `ww练度` 完全一致的 1080px 紧凑画布，原生契合统一玩家圆胶囊顶栏。
const CANVAS_WIDTH: u32 = 1080;
const MARGIN_X: f32 = 30.0;
const TOP_Y: f32 = 24.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

/// 非对称双栏尺寸（`1020 = 576 + 18 + 426`）。
const SPLIT_GAP: f32 = 18.0;
const LEFT_COL_W: f32 = 576.0;
const RIGHT_COL_W: f32 = CONTENT_W - LEFT_COL_W - SPLIT_GAP;

/// 右栏内部纵向配比：`168 + 14 + (88*4 + 12*3) = 570`，与左栏严格等高对齐。
const HERO_CARD_H: f32 = 168.0;
const HERO_TO_ROWS_GAP: f32 = 14.0;
const CURRENCY_ROW_H: f32 = 88.0;
const CURRENCY_ROW_GAP: f32 = 12.0;
const SPLIT_H: f32 = HERO_CARD_H + HERO_TO_ROWS_GAP + CURRENCY_ROW_H * 4.0 + CURRENCY_ROW_GAP * 3.0;

/// 单项星声来源条目。
#[derive(Debug, Clone)]
struct SourceSlice {
    label: String,
    amount: i64,
    color: Color,
}

/// 4 种核心货币汇总。
#[derive(Debug, Clone, Copy, Default)]
struct CurrencyTotals {
    coin: i64,
    star: i64,
    lustrous: i64,
    radiant: i64,
}

impl CurrencyTotals {
    fn from_detail(detail: &KuroPeriodDetail) -> Self {
        let mut totals = Self {
            coin: detail.total_coin.unwrap_or(0),
            star: detail.total_star.unwrap_or(0),
            lustrous: 0,
            radiant: 0,
        };
        if let Some(items) = detail.item_list.as_deref() {
            for item in items {
                let val = item.total.unwrap_or(0);
                match item.resource_type {
                    Some(1) => totals.coin = val,
                    Some(2) => totals.star = val,
                    Some(3) => totals.lustrous = val,
                    Some(4) => totals.radiant = val,
                    _ => {}
                }
            }
        }
        totals
    }

    fn star_pulls(self) -> f64 {
        self.star.max(0) as f64 / 160.0
    }

    fn limited_pulls(self) -> f64 {
        self.star_pulls() + self.radiant.max(0) as f64
    }
}

/// 渲染单张「鸣潮资源简报 (`ww星声`)」画布并返回 `RgbaImage`。
#[cfg(test)]
pub(crate) fn render_period_card_rgba(
    snapshot: &PeriodSnapshot,
    failures: &[(String, String)],
    page_info: Option<(usize, usize)>,
    player_avatar: Option<Image>,
) -> Result<RgbaImage> {
    let canvas = render_period_card_canvas(snapshot, failures, page_info, player_avatar)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("资源简报画布转换失败"))
}

fn render_period_card_canvas(
    snapshot: &PeriodSnapshot,
    failures: &[(String, String)],
    page_info: Option<(usize, usize)>,
    player_avatar: Option<Image>,
) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(5);
    let totals = CurrencyTotals::from_detail(&snapshot.detail);
    let star_rows = extract_star_sources(&snapshot.detail);

    let quote_text = snapshot
        .detail
        .copy_writing
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let ribbon_h = if quote_text.is_some() { 64.0 } else { 48.0 };
    let failure_h = if failures.is_empty() { 0.0 } else { 44.0 };

    let header_h = player_capsule_header_height(CONTENT_W);
    let mut body_h = header_h + SPLIT_H + 16.0 + ribbon_h + 14.0;
    if failure_h > 0.0 {
        body_h += failure_h + 12.0;
    }

    let footer_h = 60.0;
    let total_h = (TOP_Y + body_h + footer_h).ceil() as u32;
    ensure!(total_h <= 8_000, "资源简报画布高度超过安全限制");

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_mid)?;
    draw_atmospheric_background(&mut canvas, &palette);

    // 1. 全插件统一的圆形头像玩家胶囊顶栏
    let nickname = snapshot
        .player_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("漂泊者")
        .to_owned();
    let region_badge = page_info
        .filter(|(_, total)| *total > 1)
        .map(|(page, total)| format!("账号 {page}/{total}"));
    let player_info = PlayerCapsuleInfo {
        nickname,
        uid: snapshot.uid.clone(),
        region_badge,
        union_level: snapshot.union_level,
        world_level: snapshot.world_level,
        avatar: player_avatar,
    };
    let mut y = draw_player_capsule_header(
        &mut canvas,
        fonts,
        &palette,
        &player_info,
        MARGIN_X,
        TOP_Y,
        CONTENT_W,
    );

    // 2. 非对称双栏主体：左星声环形图画廊 + 右曜石焦点与货币账单纵列
    draw_donut_gallery_card(
        &mut canvas,
        fonts,
        &palette,
        totals.star,
        &star_rows,
        MARGIN_X,
        y,
        LEFT_COL_W,
        SPLIT_H,
    );
    draw_right_ledger_column(
        &mut canvas,
        fonts,
        &palette,
        snapshot,
        totals,
        MARGIN_X + LEFT_COL_W + SPLIT_GAP,
        y,
        RIGHT_COL_W,
    );
    y += SPLIT_H + 16.0;

    // 3. 底部官方引文与极简期次切换条
    draw_quote_and_hint_ribbon(
        &mut canvas,
        fonts,
        &palette,
        snapshot,
        quote_text,
        y,
        ribbon_h,
    );
    y += ribbon_h + 14.0;

    if !failures.is_empty() {
        draw_failure_notice(&mut canvas, fonts, failures, y, failure_h);
        y += failure_h + 12.0;
    }

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, y + 4.0, CONTENT_W);

    Ok(canvas)
}

/// 渲染资源简报并按宿主输出配置编码。
pub(crate) fn render_period_card_with_output(
    snapshot: &PeriodSnapshot,
    failures: &[(String, String)],
    page_info: Option<(usize, usize)>,
    player_avatar: Option<Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_period_card_canvas(snapshot, failures, page_info, player_avatar)?;
    encode_canvas(canvas, output)
}

/// 左栏「星声来源画廊」：大尺寸抗锯齿矢量环形图 + 星轨金芒 + 紧凑双列来源图例。
#[allow(clippy::too_many_arguments)]
fn draw_donut_gallery_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    total_star: i64,
    rows: &[SourceSlice],
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) {
    let card = Rect::new(x, y, w, h);
    draw_glass_panel(canvas, card, 22.0, palette, true);

    let inner_x = card.x + 26.0;
    let inner_right = card.right() - 26.0;
    let active: Vec<SourceSlice> = rows.iter().filter(|s| s.amount > 0).cloned().collect();
    let total_sum: i64 = active.iter().map(|s| s.amount).sum::<i64>().max(total_star);

    // 卡片顶栏：左侧金条标题 + 右侧最大来源轻胶囊
    let hcy = card.y + 36.0;
    let bar = Rect::new(inner_x, hcy - 11.0, 4.5, 22.0);
    let bar_grad = LinearGradient::vertical(
        bar.y,
        bar.bottom(),
        Color::from_hex(0xDFAD46),
        Color::from_hex(0xB87E16),
    );
    canvas.fill_linear_gradient(bar, Radius::uniform(2.2), &bar_grad);
    canvas.draw_text_fast(
        fonts,
        "星声来源分布",
        inner_x + 15.0,
        hcy,
        &TextStyle::new(23.0, Color::from_hex(0x1A2130))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );

    if let Some(top) = active.first()
        && total_sum > 0
    {
        let pct = top.amount as f64 * 100.0 / total_sum as f64;
        let tag = format!("主力 · {} {:.1}%", top.label, pct);
        let tag_style = TextStyle::new(13.5, top.color)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let tw = fonts.measure_fast(&tag, &tag_style).width + 22.0;
        let trect = Rect::new(inner_right - tw, hcy - 14.0, tw, 28.0);
        canvas.fill_rounded_rect(trect, Radius::uniform(14.0), top.color.with_opacity(0.11));
        canvas.stroke_rounded_rect(
            trect,
            Radius::uniform(14.0),
            Stroke::new(0.9, top.color.with_opacity(0.32)),
        );
        canvas.draw_text_fast(fonts, &tag, trect.x + trect.width * 0.5, hcy, &tag_style);
    }

    // 居中主角：大号平滑抗锯齿矢量环形图 + 细金星轨双环与菱形星点
    let donut_cx = card.x + card.width * 0.5;
    let donut_cy = card.y + 234.0;
    let outer_r = 144.0;
    let inner_r = 80.0;

    canvas.stroke_circle(
        donut_cx,
        donut_cy,
        outer_r + 12.0,
        Stroke::new(1.0, Color::rgba(204, 174, 114, 92)),
    );
    canvas.stroke_circle(
        donut_cx + 3.0,
        donut_cy - 2.0,
        outer_r + 17.0,
        Stroke::new(0.8, Color::rgba(204, 174, 114, 52)),
    );
    // 轨道对角两颗微金星钻点缀
    for deg in [-36.0_f32, 144.0_f32] {
        let rad = deg.to_radians();
        let r = outer_r + 12.0;
        draw_diamond(
            canvas,
            donut_cx + r * rad.cos(),
            donut_cy + r * rad.sin(),
            4.2,
            Color::from_hex(0xCFA034),
        );
    }

    draw_vector_donut(canvas, donut_cx, donut_cy, outer_r, inner_r, &active);

    // 内环白瓷核心读数
    canvas.fill_circle(donut_cx, donut_cy, inner_r - 2.0, Color::from_hex(0xFFFDF9));
    canvas.stroke_circle(
        donut_cx,
        donut_cy,
        inner_r - 2.0,
        Stroke::new(1.2, Color::rgba(214, 198, 164, 150)),
    );
    canvas.draw_text_fast(
        fonts,
        "星声总计",
        donut_cx,
        donut_cy - 30.0,
        &TextStyle::new(14.5, Color::from_hex(0x747E90))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        &format_commas(total_star),
        donut_cx,
        donut_cy + 3.0,
        &TextStyle::new(36.0, Color::from_hex(0x1A2130))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("≈ {:.1} 抽", total_star.max(0) as f64 / 160.0),
        donut_cx,
        donut_cy + 35.0,
        &TextStyle::new(15.5, Color::from_hex(0xB4740A))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );

    // 环形图与图例之间的细分隔线
    let div_y = card.y + 412.0;
    canvas.stroke_line(
        Point::new(inner_x, div_y),
        Point::new(inner_right, div_y),
        Stroke::new(1.0, Color::rgba(212, 198, 168, 125)),
    );

    // 底部 2 列清爽来源图例（最多 8 格，轻松收纳全部 7 大官方渠道）
    let legend_top = div_y + 16.0;
    let col_gap = 26.0;
    let col_w = (inner_right - inner_x - col_gap) * 0.5;
    let row_h = 31.0;

    if rows.is_empty() {
        canvas.draw_text_fast(
            fonts,
            "本期暂无星声来源明细",
            donut_cx,
            legend_top + 54.0,
            &TextStyle::new(16.0, Color::from_hex(0x8892A2))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
        return;
    }

    for (idx, slice) in rows.iter().take(8).enumerate() {
        let col = idx % 2;
        let row = idx / 2;
        let cx = inner_x + col as f32 * (col_w + col_gap);
        let cy = legend_top + row as f32 * row_h + row_h * 0.5;
        let is_zero = slice.amount <= 0;

        let dot_color = if is_zero {
            Color::from_hex(0xC6CDD8)
        } else {
            slice.color
        };
        let name_color = if is_zero {
            Color::from_hex(0x9CA5B4)
        } else {
            Color::from_hex(0x1E2636)
        };
        let val_color = if is_zero {
            Color::from_hex(0xA6AEBC)
        } else {
            slice.color
        };

        canvas.fill_circle(cx + 6.0, cy, 4.8, dot_color);
        canvas.draw_text_fast(
            fonts,
            &slice.label,
            cx + 18.0,
            cy,
            &TextStyle::new(16.0, name_color)
                .weight(if is_zero {
                    FontWeight::Medium
                } else {
                    FontWeight::Bold
                })
                .anchor(TextAnchor::LeftCenter),
        );

        // 零值同样与数值列右对齐，保持纵向数字轴线利落统一
        let val_right = cx + col_w - 50.0;
        canvas.draw_text_fast(
            fonts,
            &format_commas(slice.amount),
            val_right,
            cy + 0.5,
            &TextStyle::new(17.5, val_color)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter),
        );

        if !is_zero && total_sum > 0 {
            let pct = slice.amount as f64 * 100.0 / total_sum as f64;
            canvas.draw_text_fast(
                fonts,
                &format!("{pct:.1}%"),
                cx + col_w,
                cy + 0.5,
                &TextStyle::new(13.0, Color::from_hex(0x848E9F))
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::SemiBold)
                    .anchor(TextAnchor::RightCenter),
            );
        }
    }
}

/// 右栏「曜石黑金焦点卡 + 4 张右对齐货币精算条」。
#[allow(clippy::too_many_arguments)]
fn draw_right_ledger_column(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    snapshot: &PeriodSnapshot,
    totals: CurrencyTotals,
    x: f32,
    y: f32,
    w: f32,
) {
    // === 1. 顶部曜石黑金焦点卡（与珍珠白形成 60-30-10 高级视觉反差） ===
    let hero = Rect::new(x, y, w, HERO_CARD_H);
    // 轻柔定向阴影
    canvas.fill_rounded_rect(
        Rect::new(hero.x + 2.0, hero.y + 5.0, hero.width, hero.height),
        Radius::uniform(22.0),
        Color::rgba(16, 20, 30, 32),
    );
    let hero_bg = LinearGradient::new(
        Point::new(hero.x, hero.y),
        Point::new(hero.right(), hero.bottom()),
    )
    .stop(0.0, Color::from_hex(0x252C3D))
    .stop(0.55, Color::from_hex(0x1B202E))
    .stop(1.0, Color::from_hex(0x131722));
    canvas.fill_linear_gradient(hero, Radius::uniform(22.0), &hero_bg);
    canvas.stroke_rounded_rect(
        hero,
        Radius::uniform(22.0),
        Stroke::new(1.4, Color::rgba(222, 186, 102, 165)),
    );

    // 右下角克制星声晶体暗纹水印
    if let Some(icon) = icon_astrite()
        && let Ok(big) = icon.resize_fit(132, 132, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        let watermark = scale_image_alpha(&big, 0.14);
        canvas.paste(
            &watermark,
            (hero.right() - 122.0).round() as i32,
            (hero.bottom() - 118.0).round() as i32,
        );
    }

    // 焦点卡顶行：左标签 + 右当期期次流金胶囊
    let top_cy = hero.y + 32.0;
    canvas.draw_text_fast(
        fonts,
        "本期限定等效",
        hero.x + 24.0,
        top_cy,
        &TextStyle::new(16.0, Color::from_hex(0xCFD6E4))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter),
    );

    let period_title = snapshot.selected.title.trim();
    let p_style = TextStyle::new(16.5, Color::from_hex(0x221706))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let pw = (fonts.measure_fast(period_title, &p_style).width + 30.0).clamp(92.0, 224.0);
    let prect = Rect::new(hero.right() - 20.0 - pw, top_cy - 16.0, pw, 32.0);
    let pgrad = LinearGradient::horizontal(
        prect.x,
        prect.right(),
        Color::from_hex(0xF6DA86),
        Color::from_hex(0xD49D30),
    );
    canvas.fill_linear_gradient(prect, Radius::uniform(16.0), &pgrad);
    canvas.draw_text_fast(
        fonts,
        period_title,
        prect.x + prect.width * 0.5,
        top_cy,
        &p_style
            .max_width(pw - 18.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    // 核心大字：流金限定等效抽数
    let limited_str = format!("{:.1}", totals.limited_pulls());
    let num_style = TextStyle::new(62.0, Color::from_hex(0xFCE29A))
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(
        fonts,
        &limited_str,
        hero.x + 24.0,
        hero.y + 92.0,
        &num_style,
    );
    let num_w = fonts.measure_fast(&limited_str, &num_style).width;
    canvas.draw_text_fast(
        fonts,
        "抽",
        hero.x + 24.0 + num_w + 8.0,
        hero.y + 104.0,
        &TextStyle::new(24.0, Color::from_hex(0xDFB862))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );

    // 底部一句透明换算公式
    let formula = format!(
        "星声 {:.1} 抽  +  浮金&铸潮 {} 抽",
        totals.star_pulls(),
        totals.radiant
    );
    canvas.draw_text_fast(
        fonts,
        &formula,
        hero.x + 24.0,
        hero.y + 141.0,
        &TextStyle::new(14.0, Color::from_hex(0x9BA5B8))
            .weight(FontWeight::Medium)
            .max_width(hero.width - 48.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 })
            .anchor(TextAnchor::LeftCenter),
    );

    // === 2. 下方 4 张右对齐精算白瓷货币条 ===
    struct LedgerRow<'a> {
        label: &'a str,
        sub: String,
        sub_color: Color,
        value: String,
        accent: Color,
        halo: Color,
        icon_main: Option<&'a Image>,
        icon_sub: Option<&'a Image>,
    }

    let rows = [
        LedgerRow {
            label: "星声",
            sub: format!("折合 {:.1} 抽", totals.star_pulls()),
            sub_color: Color::from_hex(0xB4740A),
            value: format_commas(totals.star),
            accent: Color::from_hex(0xC99022),
            halo: Color::rgba(222, 184, 96, 36),
            icon_main: icon_astrite(),
            icon_sub: None,
        },
        LedgerRow {
            label: "浮金&铸潮",
            sub: "限定活动唤取".to_owned(),
            sub_color: Color::from_hex(0x8C6B48),
            value: format_commas(totals.radiant),
            accent: Color::from_hex(0xCF741C),
            halo: Color::rgba(232, 162, 74, 34),
            icon_main: icon_radiant_tide(),
            icon_sub: icon_forging_tide(),
        },
        LedgerRow {
            label: "唤声涡纹",
            sub: "常驻角色 / 武器".to_owned(),
            sub_color: Color::from_hex(0x4E7C76),
            value: format_commas(totals.lustrous),
            accent: Color::from_hex(0x188C80),
            halo: Color::rgba(52, 178, 162, 30),
            icon_main: icon_lustrous_tide(),
            icon_sub: None,
        },
        LedgerRow {
            label: "贝币",
            sub: if totals.coin >= 10_000 {
                format!("约 {}", format_wan(totals.coin))
            } else {
                "索拉里斯通用货币".to_owned()
            },
            sub_color: Color::from_hex(0x5E7290),
            value: format_commas(totals.coin),
            accent: Color::from_hex(0x4E6E9A),
            halo: Color::rgba(116, 152, 202, 30),
            icon_main: icon_shell_credit(),
            icon_sub: None,
        },
    ];

    let mut ry = y + HERO_CARD_H + HERO_TO_ROWS_GAP;
    for row in rows {
        let rect = Rect::new(x, ry, w, CURRENCY_ROW_H);
        draw_fast_porcelain_card(canvas, rect, 18.0, palette);
        canvas.stroke_rounded_rect(
            rect,
            Radius::uniform(18.0),
            Stroke::new(1.1, row.accent.with_opacity(0.28)),
        );

        // 左侧微光圆底 + 官方 256×256 透明货币图标
        let icx = rect.x + 46.0;
        let icy = rect.y + rect.height * 0.5;
        canvas.fill_circle(icx, icy, 30.0, row.halo);
        if let (Some(main_ic), Some(sub_ic)) = (row.icon_main, row.icon_sub) {
            if let Ok(r1) = main_ic.resize_fit(46, 46, FitMode::Contain, ResizeFilter::Lanczos3) {
                canvas.paste(
                    &r1,
                    (icx - 29.0).round() as i32,
                    (icy - 28.0).round() as i32,
                );
            }
            if let Ok(r2) = sub_ic.resize_fit(38, 38, FitMode::Contain, ResizeFilter::Lanczos3) {
                canvas.paste(&r2, (icx - 8.0).round() as i32, (icy - 8.0).round() as i32);
            }
        } else if let Some(main_ic) = row.icon_main
            && let Ok(r) = main_ic.resize_fit(58, 58, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            let ix = (icx - r.width() as f32 * 0.5).round() as i32;
            let iy = (icy - r.height() as f32 * 0.5).round() as i32;
            canvas.paste(&r, ix, iy);
        }

        // 货币名称 + 轻量副标
        let tx = rect.x + 88.0;
        canvas.draw_text_fast(
            fonts,
            row.label,
            tx,
            rect.y + 32.0,
            &TextStyle::new(18.5, Color::from_hex(0x1E2636))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );
        canvas.draw_text_fast(
            fonts,
            &row.sub,
            tx,
            rect.y + 59.0,
            &TextStyle::new(13.0, row.sub_color)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );

        // 右对齐大号精算数值
        canvas.draw_text_fast(
            fonts,
            &row.value,
            rect.right() - 22.0,
            icy + 1.0,
            &TextStyle::new(34.0, Color::from_hex(0x1A2130))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .max_width(210.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                .anchor(TextAnchor::RightCenter),
        );

        ry += CURRENCY_ROW_H + CURRENCY_ROW_GAP;
    }
}

/// 底部融合条：左库洛官方引文 + 右极简期次切换提示。
fn draw_quote_and_hint_ribbon(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    snapshot: &PeriodSnapshot,
    quote_text: Option<&str>,
    y: f32,
    height: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, height);
    draw_fast_porcelain_card(canvas, rect, 16.0, palette);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(16.0),
        Stroke::new(1.0, Color::rgba(208, 192, 156, 140)),
    );

    let cy = rect.y + rect.height * 0.5;
    let hint = build_switch_hint(snapshot);

    if let Some(quote) = quote_text {
        let bar = Rect::new(rect.x + 14.0, cy - 13.0, 4.0, 26.0);
        canvas.fill_rounded_rect(bar, Radius::uniform(2.0), Color::from_hex(0xCFA034));

        let hint_style = TextStyle::new(13.0, Color::from_hex(0x8892A2))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::RightCenter);
        let hint_w = fonts.measure_fast(&hint, &hint_style).width;
        canvas.draw_text_fast(fonts, &hint, rect.right() - 20.0, cy, &hint_style);

        let quote_max_w = (rect.width - 32.0 - hint_w - 36.0).max(260.0);
        let formatted = format!("「{}」", quote.trim_end_matches('。'));
        canvas.draw_text_fast(
            fonts,
            &formatted,
            rect.x + 30.0,
            cy,
            &TextStyle::new(16.5, Color::from_hex(0x4A3D28))
                .weight(FontWeight::SemiBold)
                .max_width(quote_max_w)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                .anchor(TextAnchor::LeftCenter),
        );
    } else {
        canvas.draw_text_fast(
            fonts,
            &hint,
            rect.x + rect.width * 0.5,
            cy,
            &TextStyle::new(13.5, Color::from_hex(0x848E9F))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
    }
}

/// 绘制平滑抗锯齿矢量环形图（高细分圆弧多边形 + 洁白切缝）。
fn draw_vector_donut(
    canvas: &mut Canvas,
    cx: f32,
    cy: f32,
    outer_r: f32,
    inner_r: f32,
    slices: &[SourceSlice],
) {
    let total: f64 = slices.iter().map(|s| s.amount.max(0) as f64).sum();
    if total <= 0.0 {
        canvas.fill_circle(cx, cy, outer_r, Color::rgba(214, 208, 194, 128));
        return;
    }

    canvas.fill_circle(cx, cy + 4.0, outer_r + 2.0, Color::rgba(20, 24, 34, 16));

    let gap_rad = if slices.len() > 1 { 0.022_f64 } else { 0.0 };
    let mut start = -std::f64::consts::FRAC_PI_2;

    for slice in slices {
        let sweep = (slice.amount.max(0) as f64 / total) * std::f64::consts::TAU;
        let a0 = start + gap_rad * 0.5;
        let a1 = (start + sweep - gap_rad * 0.5).max(a0 + 0.006);
        let steps = ((sweep / 0.045).ceil() as usize).clamp(8, 96);

        let mut pts = Vec::with_capacity((steps + 1) * 2);
        for i in 0..=steps {
            let t = i as f64 / steps as f64;
            let a = a0 + (a1 - a0) * t;
            pts.push(Point::new(
                cx + outer_r * a.cos() as f32,
                cy + outer_r * a.sin() as f32,
            ));
        }
        for i in (0..=steps).rev() {
            let t = i as f64 / steps as f64;
            let a = a0 + (a1 - a0) * t;
            pts.push(Point::new(
                cx + inner_r * a.cos() as f32,
                cy + inner_r * a.sin() as f32,
            ));
        }
        canvas.fill_polygon(&pts, slice.color);
        start += sweep;
    }
}

/// 生成极简期次切换提示（动态带出服务端另一版本名）。
fn build_switch_hint(snapshot: &PeriodSnapshot) -> String {
    let other_version = snapshot
        .available_periods
        .periods(KuroPeriodKind::Version)
        .and_then(|list| {
            let mut sorted: Vec<_> = list.iter().collect();
            sorted.sort_by_key(|p| std::cmp::Reverse(p.index));
            sorted.into_iter().find_map(|p| {
                let title = p.title.as_deref()?.trim();
                if !title.is_empty()
                    && !(snapshot.selected.kind == KuroPeriodKind::Version
                        && p.index == Some(snapshot.selected.index))
                {
                    Some(title.to_owned())
                } else {
                    None
                }
            })
        });

    match other_version {
        Some(ver) => format!("切换：ww星声 {ver} / 本月 / 上周"),
        None => "切换：ww星声 上版本 / 本月 / 上周".to_owned(),
    }
}

/// 部分绑定账号查询失败提示条。
fn draw_failure_notice(
    canvas: &mut Canvas,
    fonts: &FontBook,
    failures: &[(String, String)],
    y: f32,
    height: f32,
) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, height);
    canvas.fill_rounded_rect(rect, Radius::uniform(12.0), Color::rgba(235, 92, 72, 22));
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(12.0),
        Stroke::new(1.0, Color::rgba(216, 78, 62, 95)),
    );
    let summary = failures
        .iter()
        .map(|(uid, msg)| format!("UID {uid}：{msg}"))
        .collect::<Vec<_>>()
        .join("；");
    canvas.draw_text_fast(
        fonts,
        &format!("另有 {} 个绑定账号未取得简报：{summary}", failures.len()),
        rect.x + 16.0,
        rect.y + rect.height * 0.5,
        &TextStyle::new(13.5, Color::from_hex(0xB8322A))
            .weight(FontWeight::SemiBold)
            .max_width(rect.width - 32.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 })
            .anchor(TextAnchor::LeftCenter),
    );
}

/// 提取星声来源列表：非零项按数值降序排在上方，零值项柔和垫底保留完整类目。
fn extract_star_sources(detail: &KuroPeriodDetail) -> Vec<SourceSlice> {
    let nodes: Option<&[KuroPeriodNode]> = detail
        .item_list
        .as_deref()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item.resource_type == Some(2))
                .and_then(|item| item.detail.as_deref())
        })
        .or(detail.star_list.as_deref());

    let Some(nodes) = nodes else {
        return Vec::new();
    };

    let mut active = Vec::new();
    let mut zeros = Vec::new();
    for node in nodes {
        let label = node
            .resource_type
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("其他")
            .to_owned();
        let amount = node.num.unwrap_or(0);
        let slice = SourceSlice {
            color: color_for_source(&label),
            label,
            amount,
        };
        if amount > 0 {
            active.push(slice);
        } else {
            zeros.push(slice);
        }
    }
    active.sort_by(|a, b| b.amount.cmp(&a.amount).then_with(|| a.label.cmp(&b.label)));
    active.extend(zeros);
    active
}

/// 按来源语义固定配色，保证同一渠道在不同版本、月报、周报中视觉一致。
fn color_for_source(label: &str) -> Color {
    match label {
        "活动奖励" => Color::from_hex(0xD9931E),
        "玩法奖励" => Color::from_hex(0x2E7FD1),
        "日常挑战" => Color::from_hex(0xDF5B4E),
        "大世界探索" => Color::from_hex(0x27A876),
        "任务获取" => Color::from_hex(0x8860CC),
        "海市兑换" => Color::from_hex(0xD66B95),
        "其他" => Color::from_hex(0x3D9BAE),
        _ => Color::from_hex(0x6D7E98),
    }
}

fn format_commas(value: i64) -> String {
    let neg = value < 0;
    let digits = value.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if neg {
        out.push('-');
    }
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (digits.len() - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn format_wan(value: i64) -> String {
    let abs = value.unsigned_abs();
    let sign = if value < 0 { "-" } else { "" };
    if abs >= 10_000 {
        format!("{sign}{:.1}万", abs as f64 / 10_000.0)
    } else {
        format!("{sign}{}", format_commas(abs as i64))
    }
}

fn scale_image_alpha(image: &Image, factor: f32) -> Image {
    let (w, h) = (image.width(), image.height());
    let mut rgba = image.to_rgba8();
    for px in rgba.as_chunks_mut::<4>().0 {
        px[3] = ((px[3] as f32) * factor).round().clamp(0.0, 255.0) as u8;
    }
    Image::from_rgba8(w, h, rgba).unwrap_or_else(|_| image.clone())
}

fn draw_fast_porcelain_card(
    canvas: &mut Canvas,
    rect: Rect,
    radius: f32,
    palette: &ElementPalette,
) {
    let light_x = canvas.width() as f32 * 0.5;
    let ocx = rect.x + rect.width * 0.5;
    let dx = ((ocx - light_x) / light_x.max(1.0)).clamp(-1.0, 1.0);
    let sx = dx * 4.0;
    for (spread, dy, alpha) in [(5.0_f32, 5.0_f32, 7u8), (2.5, 2.8, 11u8), (1.0, 1.5, 14u8)] {
        canvas.fill_rounded_rect(
            Rect::new(
                rect.x + sx * (spread / 5.0) - spread * 0.35,
                rect.y + dy,
                rect.width + spread * 0.7,
                rect.height,
            ),
            Radius::uniform(radius + spread * 0.4),
            Color::rgba(20, 24, 34, alpha),
        );
    }
    let fill =
        LinearGradient::vertical(rect.y, rect.y + rect.height, Color::WHITE, palette.card_bg);
    canvas.fill_linear_gradient(rect, Radius::uniform(radius), &fill);
}

/// 内置 256×256 官方透明货币原图（星声 / 浮金波纹 / 铸潮波纹 / 唤声涡纹 / 贝币）。
fn icon_astrite() -> Option<&'static Image> {
    static ICON: OnceLock<Option<Image>> = OnceLock::new();
    ICON.get_or_init(|| Image::decode(include_bytes!("../../assets/period/astrite.png")).ok())
        .as_ref()
}

fn icon_radiant_tide() -> Option<&'static Image> {
    crate::render::theme::radiant_tide_icon()
}

fn icon_forging_tide() -> Option<&'static Image> {
    crate::render::theme::forging_tide_icon()
}

fn icon_lustrous_tide() -> Option<&'static Image> {
    static ICON: OnceLock<Option<Image>> = OnceLock::new();
    ICON.get_or_init(|| Image::decode(include_bytes!("../../assets/period/lustrous_tide.png")).ok())
        .as_ref()
}

fn icon_shell_credit() -> Option<&'static Image> {
    static ICON: OnceLock<Option<Image>> = OnceLock::new();
    ICON.get_or_init(|| Image::decode(include_bytes!("../../assets/period/shell_credit.png")).ok())
        .as_ref()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{integrations::kuro::KuroPeriodList, period::model::SelectedPeriod};
    use std::path::Path;

    #[test]
    fn renders_empty_period_card_without_panic() {
        let snapshot = PeriodSnapshot {
            uid: "102308639".into(),
            selected: SelectedPeriod {
                kind: KuroPeriodKind::Version,
                index: 40000,
                title: "4.0版本".into(),
            },
            detail: KuroPeriodDetail::default(),
            available_periods: KuroPeriodList::default(),
            player_name: Some("千秋".into()),
            union_level: Some(80),
            world_level: Some(8),
        };
        let rgba = render_period_card_rgba(&snapshot, &[], None, None).expect("渲染空资源简报失败");
        assert_eq!(rgba.width(), CANVAS_WIDTH);
        assert!(rgba.height() > 700);
    }

    #[test]
    #[ignore = "手工预览：渲染真实库洛资源简报（3.8版本 & 4.0版本，含真实用户圆形头像）并输出到制品目录"]
    fn preview_live_period_cards() {
        let artifact_dir = Path::new(
            "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f",
        );
        let raw: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(artifact_dir.join("scratch/period_live_sample.json"))
                .expect("读取样本失败"),
        )
        .expect("解析样本失败");
        let period_list: KuroPeriodList =
            serde_json::from_value(raw["period_list"].clone()).expect("解析期次列表失败");
        let d38: KuroPeriodDetail =
            serde_json::from_value(raw["samples"]["version:30800:3.8版本"].clone())
                .expect("解析 3.8 详情失败");
        let d40: KuroPeriodDetail =
            serde_json::from_value(raw["samples"]["version:40000:4.0版本"].clone())
                .expect("解析 4.0 详情失败");

        let avatar =
            std::fs::read(artifact_dir.join(".user_uploaded/media_1798306993572_f6524114.jpg"))
                .ok()
                .and_then(|bytes| Image::decode(&bytes).ok());

        let snap_38 = PeriodSnapshot {
            uid: "102308639".into(),
            selected: SelectedPeriod {
                kind: KuroPeriodKind::Version,
                index: 30800,
                title: "3.8版本".into(),
            },
            detail: d38,
            available_periods: period_list.clone(),
            player_name: Some("千秋".into()),
            union_level: Some(80),
            world_level: Some(8),
        };
        let img_38 =
            render_period_card_rgba(&snap_38, &[], None, avatar.clone()).expect("渲染 3.8 失败");
        eprintln!("3.8版本简报尺寸: {}x{}", img_38.width(), img_38.height());
        img_38
            .save(artifact_dir.join("wuwann_period_38_preview.png"))
            .expect("保存 3.8 预览失败");

        let snap_40 = PeriodSnapshot {
            uid: "102308639".into(),
            selected: SelectedPeriod {
                kind: KuroPeriodKind::Version,
                index: 40000,
                title: "4.0版本".into(),
            },
            detail: d40,
            available_periods: period_list,
            player_name: Some("千秋".into()),
            union_level: Some(80),
            world_level: Some(8),
        };
        let img_40 = render_period_card_rgba(&snap_40, &[], None, avatar).expect("渲染 4.0 失败");
        eprintln!("4.0版本简报尺寸: {}x{}", img_40.width(), img_40.height());
        img_40
            .save(artifact_dir.join("wuwann_period_40_preview.png"))
            .expect("保存 4.0 预览失败");
    }
}
