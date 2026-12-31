//! `ww查看` 已绑定鸣潮账号总览卡片渲染器（1200px 白瓷轻奢风，支持序号直观对应 `ww切换1`/`ww切换2`）。

use anyhow::Result;
use nuono_canvas::{
    Canvas, Color, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect, Stroke,
    TextAnchor, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use crate::graphics::encode_canvas;
use crate::render::theme::{
    ElementPalette, FastCanvasText, FastFontMeasure, NUM_FONT_FAMILY, PlayerCapsuleInfo,
    draw_glass_panel, draw_nuono_footer, draw_player_capsule_header, draw_section_header,
    new_atmospheric_canvas, player_capsule_header_height, wuwann_font_book,
};

const CARD_WIDTH: u32 = 1200;
const MARGIN_X: f32 = 48.0;
const CONTENT_W: f32 = CARD_WIDTH as f32 - MARGIN_X * 2.0;
const HEADER_TOP: f32 = 36.0;
const SECTION_H: f32 = 78.0;
const ROW_H: f32 = 128.0;
const ROW_GAP: f32 = 16.0;
const TIP_H: f32 = 56.0;
const FOOTER_H: f32 = 58.0;

const GOLD_TOP: Color = Color::rgb(206, 166, 94);
const GOLD_BOTTOM: Color = Color::rgb(162, 121, 52);
const GOLD_INK: Color = Color::rgb(154, 108, 36);
const GOLD_BG: Color = Color::rgba(184, 146, 82, 28);
const GOLD_BORDER: Color = Color::rgba(184, 146, 82, 92);

const EMERALD_INK: Color = Color::rgb(24, 130, 82);
const EMERALD_BG: Color = Color::rgba(24, 130, 82, 22);
const EMERALD_BORDER: Color = Color::rgba(24, 130, 82, 68);

const AMBER_INK: Color = Color::rgb(176, 108, 22);
const AMBER_BG: Color = Color::rgba(208, 132, 34, 24);
const AMBER_BORDER: Color = Color::rgba(208, 132, 34, 74);

const SLATE_INK: Color = Color::rgb(78, 86, 98);
const SLATE_BG: Color = Color::rgba(104, 114, 128, 20);
const SLATE_BORDER: Color = Color::rgba(104, 114, 128, 56);

const OVERSEAS_INK: Color = Color::rgb(46, 104, 178);
const OVERSEAS_BG: Color = Color::rgba(56, 118, 198, 22);
const OVERSEAS_BORDER: Color = Color::rgba(56, 118, 198, 68);

/// 单个已绑定鸣潮账号在卡片中的展示数据（全部来自本地数据库，无额外网络耗时）。
#[derive(Debug, Clone)]
pub struct BindingCardItem {
    /// 与 `ww切换<序号>` 严格一致的 1 起算序号。
    pub index: usize,
    pub game_uid: String,
    /// 可读区服标签（如 `官服` / `B服` / `亚服`）。
    pub server_label: String,
    pub is_default: bool,
    /// 是否已关联登录库街区账号。
    pub verified: bool,
    pub union_level: Option<u32>,
    pub world_level: Option<u32>,
    /// 本地已缓存的角色面板数量。
    pub cached_characters: u64,
}

/// `ww查看` 账号总览卡片完整输入。
#[derive(Debug, Clone)]
pub struct BindingListCardData {
    pub command_prefix: String,
    pub player_nickname: Option<String>,
    pub items: Vec<BindingCardItem>,
}

/// 按宿主/插件输出格式渲染 `ww查看` 已绑定账号总览图。
pub(crate) fn render_binding_list_card_with_output(
    data: &BindingListCardData,
    player_avatar: Option<Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_binding_list_canvas(data, player_avatar)?;
    encode_canvas(canvas, output)
}

fn render_binding_list_canvas(
    data: &BindingListCardData,
    player_avatar: Option<Image>,
) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(5);

    let count = data.items.len();
    let rows_h = if count == 0 {
        0.0
    } else {
        count as f32 * ROW_H + (count.saturating_sub(1)) as f32 * ROW_GAP
    };
    let header_h = player_capsule_header_height(CONTENT_W);
    let total_h =
        (HEADER_TOP + header_h + 8.0 + SECTION_H + rows_h + 22.0 + TIP_H + 14.0 + FOOTER_H + 22.0)
            .ceil() as u32;

    let mut canvas = new_atmospheric_canvas(CARD_WIDTH, total_h, &palette)?;

    let active = data
        .items
        .iter()
        .find(|item| item.is_default)
        .or_else(|| data.items.first());
    let nickname = data
        .player_nickname
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("漂泊者")
        .to_owned();
    let capsule = PlayerCapsuleInfo {
        nickname,
        uid: active
            .map(|item| item.game_uid.clone())
            .unwrap_or_else(|| "未绑定账号".to_owned()),
        region_badge: active
            .map(|item| item.server_label.as_str())
            .filter(|label| !label.is_empty() && *label != "官服")
            .map(str::to_owned),
        union_level: active.and_then(|item| item.union_level),
        world_level: active.and_then(|item| item.world_level),
        avatar: player_avatar,
    };
    let header_bottom = draw_player_capsule_header(
        &mut canvas,
        fonts,
        &palette,
        &capsule,
        MARGIN_X,
        HEADER_TOP,
        CONTENT_W,
    );

    let section_top = header_bottom + 8.0;
    let right_note = format!("共 {} 个账号", count);
    let section_bottom = draw_section_header(
        &mut canvas,
        fonts,
        &palette,
        MARGIN_X,
        section_top,
        CONTENT_W,
        "已绑定鸣潮账号",
        Some(&right_note),
        None,
        false,
    );

    let mut cursor_y = section_bottom;
    let prefix = if data.command_prefix.trim().is_empty() {
        "ww"
    } else {
        data.command_prefix.trim()
    };
    for item in &data.items {
        let rect = Rect::new(MARGIN_X, cursor_y, CONTENT_W, ROW_H);
        draw_binding_row(&mut canvas, fonts, &palette, item, prefix, rect);
        cursor_y += ROW_H + ROW_GAP;
    }
    if count > 0 {
        cursor_y -= ROW_GAP;
    }

    cursor_y += 22.0;
    draw_usage_tip_bar(
        &mut canvas,
        fonts,
        &palette,
        prefix,
        Rect::new(MARGIN_X, cursor_y, CONTENT_W, TIP_H),
    );
    cursor_y += TIP_H + 14.0;

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, cursor_y, CONTENT_W);
    Ok(canvas)
}

fn draw_binding_row(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    item: &BindingCardItem,
    prefix: &str,
    rect: Rect,
) {
    draw_glass_panel(canvas, rect, 18.0, palette, item.is_default);

    // 默认账号左侧叠加香槟金竖条，让当前生效角色一眼可辨。
    if item.is_default {
        let bar = Rect::new(rect.x + 10.0, rect.y + 22.0, 4.5, rect.height - 44.0);
        let grad = LinearGradient::vertical(bar.y, bar.y + bar.height, GOLD_TOP, GOLD_BOTTOM);
        canvas.fill_linear_gradient(bar, Radius::uniform(2.25), &grad);
    }

    // 左侧序号方章（直接对应 `ww切换1`、`ww切换2`）。
    let badge_size = 68.0;
    let badge_x = rect.x + 28.0;
    let badge_y = rect.y + (rect.height - badge_size) / 2.0;
    let badge_rect = Rect::new(badge_x, badge_y, badge_size, badge_size);
    if item.is_default {
        let grad = LinearGradient::vertical(badge_y, badge_y + badge_size, GOLD_TOP, GOLD_BOTTOM);
        canvas.fill_linear_gradient(badge_rect, Radius::uniform(16.0), &grad);
        canvas.stroke_rounded_rect(
            badge_rect,
            Radius::uniform(16.0),
            Stroke::new(1.4, Color::rgba(255, 246, 224, 150)),
        );
    } else {
        canvas.fill_rounded_rect(badge_rect, Radius::uniform(16.0), Color::rgb(244, 241, 235));
        canvas.stroke_rounded_rect(
            badge_rect,
            Radius::uniform(16.0),
            Stroke::new(1.4, Color::rgba(184, 146, 82, 86)),
        );
    }
    let idx_text = item.index.to_string();
    let idx_color = if item.is_default {
        Color::WHITE
    } else {
        palette.text_primary
    };
    canvas.draw_text_fast(
        fonts,
        &idx_text,
        badge_x + badge_size / 2.0,
        badge_y + badge_size / 2.0,
        &TextStyle::new(34.0, idx_color)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );

    // 中部：UID + 区服/默认/登录状态胶囊 + 等级与缓存角色数。
    let info_x = badge_x + badge_size + 24.0;
    let uid_style = TextStyle::new(33.0, palette.text_primary)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold);
    let uid_y = rect.y + 24.0;
    canvas.draw_text_fast(fonts, &item.game_uid, info_x, uid_y, &uid_style);
    let mut pill_x = info_x + fonts.measure_fast(&item.game_uid, &uid_style).width + 16.0;
    let pill_y = rect.y + 29.0;

    if !item.server_label.is_empty() {
        let is_overseas = item.server_label != "官服";
        let (ink, bg, border) = if is_overseas {
            (OVERSEAS_INK, OVERSEAS_BG, OVERSEAS_BORDER)
        } else {
            (SLATE_INK, SLATE_BG, SLATE_BORDER)
        };
        pill_x += draw_pill(
            canvas,
            fonts,
            &item.server_label,
            pill_x,
            pill_y,
            ink,
            bg,
            border,
        ) + 10.0;
    }

    if item.is_default {
        pill_x += draw_pill(
            canvas,
            fonts,
            "当前默认",
            pill_x,
            pill_y,
            GOLD_INK,
            GOLD_BG,
            GOLD_BORDER,
        ) + 10.0;
    }

    let (auth_label, auth_ink, auth_bg, auth_border) = if item.verified {
        ("库街区已登录", EMERALD_INK, EMERALD_BG, EMERALD_BORDER)
    } else {
        ("仅绑定 UID", AMBER_INK, AMBER_BG, AMBER_BORDER)
    };
    draw_pill(
        canvas,
        fonts,
        auth_label,
        pill_x,
        pill_y,
        auth_ink,
        auth_bg,
        auth_border,
    );

    // 第二行：联觉等级 / 世界等级 / 本地已缓存角色数。
    let mut meta_parts = Vec::with_capacity(3);
    if let Some(lv) = item.union_level {
        meta_parts.push(format!("联觉 Lv.{lv}"));
    }
    if let Some(wl) = item.world_level {
        meta_parts.push(format!("世界 Lv.{wl}"));
    }
    if meta_parts.is_empty() {
        meta_parts.push("等级待刷新".to_owned());
    }
    if item.cached_characters > 0 {
        meta_parts.push(format!("已缓存 {} 位角色", item.cached_characters));
    } else {
        meta_parts.push("尚未刷新面板".to_owned());
    }
    let meta_text = meta_parts.join("  ·  ");
    canvas.draw_text_fast(
        fonts,
        &meta_text,
        info_x,
        rect.y + 76.0,
        &TextStyle::new(20.0, palette.text_muted).weight(FontWeight::Medium),
    );

    // 右侧：当前使用中标识，或直观的快捷切换指令提示胶囊。
    let right_margin = rect.x + rect.width - 26.0;
    if item.is_default {
        let action_h = 44.0;
        let action_y = rect.y + (rect.height - action_h) / 2.0;
        let label = "当前使用中";
        let style = TextStyle::new(19.0, GOLD_INK).weight(FontWeight::SemiBold);
        let text_w = fonts.measure_fast(label, &style).width;
        let pill_w = text_w + 54.0;
        let pill_rect = Rect::new(right_margin - pill_w, action_y, pill_w, action_h);
        canvas.fill_rounded_rect(pill_rect, Radius::uniform(22.0), GOLD_BG);
        canvas.stroke_rounded_rect(
            pill_rect,
            Radius::uniform(22.0),
            Stroke::new(1.3, GOLD_BORDER),
        );
        // 左侧金色对勾矢量图标
        let cx = pill_rect.x + 22.0;
        let cy = pill_rect.y + action_h / 2.0;
        let check_stroke = Stroke::new(2.4, GOLD_INK);
        canvas.stroke_line(
            Point::new(cx - 5.5, cy + 0.5),
            Point::new(cx - 1.0, cy + 5.0),
            check_stroke,
        );
        canvas.stroke_line(
            Point::new(cx - 1.0, cy + 5.0),
            Point::new(cx + 6.5, cy - 4.5),
            check_stroke,
        );
        canvas.draw_text_fast(
            fonts,
            label,
            pill_rect.x + 36.0,
            pill_rect.y + action_h / 2.0,
            &style.anchor(TextAnchor::LeftCenter),
        );
    } else {
        let action_h = 44.0;
        let action_y = rect.y + (rect.height - action_h) / 2.0;
        let hint_prefix = "发送 ";
        let cmd_text = format!("{prefix}切换{}", item.index);
        let prefix_style = TextStyle::new(18.0, palette.text_muted).weight(FontWeight::Medium);
        let cmd_style = TextStyle::new(20.0, palette.text_primary).weight(FontWeight::Bold);
        let prefix_w = fonts.measure_fast(hint_prefix, &prefix_style).width;
        let cmd_w = fonts.measure_fast(&cmd_text, &cmd_style).width;
        let pill_w = prefix_w + cmd_w + 42.0;
        let pill_rect = Rect::new(right_margin - pill_w, action_y, pill_w, action_h);
        canvas.fill_rounded_rect(pill_rect, Radius::uniform(22.0), Color::rgb(248, 245, 239));
        canvas.stroke_rounded_rect(
            pill_rect,
            Radius::uniform(22.0),
            Stroke::new(1.3, Color::rgba(184, 146, 82, 108)),
        );
        let text_start = pill_rect.x + 21.0;
        let center_y = pill_rect.y + action_h / 2.0;
        canvas.draw_text_fast(
            fonts,
            hint_prefix,
            text_start,
            center_y,
            &prefix_style.anchor(TextAnchor::LeftCenter),
        );
        canvas.draw_text_fast(
            fonts,
            &cmd_text,
            text_start + prefix_w,
            center_y,
            &cmd_style.anchor(TextAnchor::LeftCenter),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_pill(
    canvas: &mut Canvas,
    fonts: &FontBook,
    label: &str,
    x: f32,
    y: f32,
    ink: Color,
    bg: Color,
    border: Color,
) -> f32 {
    let style = TextStyle::new(16.0, ink).weight(FontWeight::SemiBold);
    let w = (fonts.measure_fast(label, &style).width + 24.0).max(58.0);
    let h = 28.0;
    let rect = Rect::new(x, y, w, h);
    canvas.fill_rounded_rect(rect, Radius::uniform(14.0), bg);
    canvas.stroke_rounded_rect(rect, Radius::uniform(14.0), Stroke::new(1.1, border));
    canvas.draw_text_fast(
        fonts,
        label,
        rect.x + w / 2.0,
        rect.y + h / 2.0,
        &style.anchor(TextAnchor::Center),
    );
    w
}

fn draw_usage_tip_bar(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    prefix: &str,
    rect: Rect,
) {
    canvas.fill_rounded_rect(rect, Radius::uniform(14.0), Color::rgba(255, 255, 255, 196));
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(14.0),
        Stroke::new(1.2, palette.border_subtle),
    );
    let tip = format!(
        "切换默认：{prefix}切换 / {prefix}切换1 / {prefix}切换 <UID>    ·    绑定新号：{prefix}登录    ·    删除账号：{prefix}删除 <UID>"
    );
    canvas.draw_text_fast(
        fonts,
        &tip,
        rect.x + rect.width / 2.0,
        rect.y + rect.height / 2.0,
        &TextStyle::new(18.0, palette.text_muted)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_binding_list_card_preview() {
        let data = BindingListCardData {
            command_prefix: "ww".to_owned(),
            player_nickname: Some("缘此".to_owned()),
            items: vec![
                BindingCardItem {
                    index: 1,
                    game_uid: "115920443".to_owned(),
                    server_label: "官服".to_owned(),
                    is_default: true,
                    verified: true,
                    union_level: Some(80),
                    world_level: Some(8),
                    cached_characters: 37,
                },
                BindingCardItem {
                    index: 2,
                    game_uid: "137727981".to_owned(),
                    server_label: "B服".to_owned(),
                    is_default: false,
                    verified: true,
                    union_level: Some(64),
                    world_level: Some(7),
                    cached_characters: 18,
                },
                BindingCardItem {
                    index: 3,
                    game_uid: "712345678".to_owned(),
                    server_label: "亚服".to_owned(),
                    is_default: false,
                    verified: false,
                    union_level: None,
                    world_level: None,
                    cached_characters: 0,
                },
            ],
        };
        let output = ImageOutputSettings::default();
        let bytes = render_binding_list_card_with_output(&data, None, &output).unwrap();
        assert!(!bytes.is_empty());
        if let Ok(path) = std::env::var("WUWANN_WRITE_BINDING_PREVIEW") {
            std::fs::write(path, &bytes).unwrap();
        }
    }
}
