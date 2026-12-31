//! 简易角色基础信息卡片（`ww 查询 <UID>` · 纯 `nuono-canvas`）。

use crate::render::theme::FastCanvasText;
use anyhow::{Result, anyhow};
use nuono_canvas::{
    Canvas, Color, FitMode, FontWeight, LinearGradient, Radius, Rect, ResizeFilter, Stroke,
    TextAnchor, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use super::RoleDetail;
use crate::{
    graphics::encode_canvas,
    render::theme::{
        NUM_FONT_FAMILY, draw_nuono_footer_on_dark, wuwa_official_logo, wuwann_font_book,
    },
};

pub fn render_role_card(role: &RoleDetail) -> Result<Vec<u8>> {
    render_with_output(role, &ImageOutputSettings::default())
}

pub(crate) fn render_with_output(
    role: &RoleDetail,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    const W: u32 = 760;
    const H: u32 = 300;
    let fonts = wuwann_font_book();
    let mut canvas = Canvas::new(W, H, Color::from_hex(0x161D2E))
        .map_err(|e| anyhow!("创建角色卡画布失败: {e}"))?;
    let bg = LinearGradient::vertical(
        0.0,
        H as f32,
        Color::from_hex(0x1C253A),
        Color::from_hex(0x111726),
    );
    canvas.fill_linear_gradient(Rect::new(0.0, 0.0, W as f32, H as f32), Radius::ZERO, &bg);

    let card = Rect::new(20.0, 20.0, (W - 40) as f32, (H - 84) as f32);
    canvas.fill_rounded_rect(card, Radius::uniform(18.0), Color::rgba(255, 255, 255, 14));
    canvas.stroke_rounded_rect(
        card,
        Radius::uniform(18.0),
        Stroke::new(1.1, Color::rgba(232, 196, 118, 95)),
    );

    if let Some(logo) = wuwa_official_logo()
        && let Ok(resized) = logo.resize_fit(92, 26, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(
            &resized,
            (card.right() - 24.0 - resized.width() as f32) as i32,
            42,
        );
    }

    let lx = card.x + 28.0;
    canvas.draw_text_fast(
        fonts,
        &role.name,
        lx,
        52.0,
        &TextStyle::new(32.0, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftTop),
    );
    canvas.draw_text_fast(
        fonts,
        &format!("UID {}", role.uid),
        lx,
        96.0,
        &TextStyle::new(17.0, Color::rgba(210, 222, 242, 215))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftTop),
    );

    let energy = match (role.energy_current, role.energy_total) {
        (Some(current), Some(total)) => format!("{current}/{total}"),
        _ => "--/--".to_owned(),
    };
    let pills = [
        ("联觉等级", format!("Lv.{}", role.level)),
        ("索拉等级", format!("Lv.{}", role.world_level)),
        ("结晶波片", energy),
    ];
    let pill_w = (card.width - 56.0 - 24.0) / 3.0;
    for (idx, (label, value)) in pills.iter().enumerate() {
        let px = lx + idx as f32 * (pill_w + 12.0);
        let pr = Rect::new(px, 138.0, pill_w, 72.0);
        canvas.fill_rounded_rect(pr, Radius::uniform(12.0), Color::rgba(10, 15, 28, 145));
        canvas.stroke_rounded_rect(
            pr,
            Radius::uniform(12.0),
            Stroke::new(0.9, Color::rgba(255, 255, 255, 34)),
        );
        canvas.draw_text_fast(
            fonts,
            label,
            px + 16.0,
            152.0,
            &TextStyle::new(13.0, Color::rgba(196, 208, 232, 195))
                .weight(FontWeight::Regular)
                .anchor(TextAnchor::LeftTop),
        );
        canvas.draw_text_fast(
            fonts,
            value,
            px + 16.0,
            174.0,
            &TextStyle::new(22.0, Color::from_hex(0xF6D98B))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftTop),
        );
    }

    draw_nuono_footer_on_dark(&mut canvas, 20.0, (H - 58) as f32, (W - 40) as f32);
    encode_canvas(canvas, output)
}
