//! 各类矢量卡片共用的基础原语：声骸四阶词条着色、词条简称、千分位数字排版与画布编码辅助。

use anyhow::Result;
use image::RgbaImage;
use nuono_canvas::{Canvas, Color, Image};
use nuono_plugin::ImageOutputSettings;

/// 声骸主/副词条四阶权重高亮档位（角色面板与全角色声骸排行严格共用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubstatTier {
    /// S 级核心词条（双暴或角色核心主属性）：鎏金色。
    GradeS,
    /// A 级高价值有效词条（如核心伤害类型加成）：紫罗兰色。
    GradeA,
    /// B 级次级有效词条（如共鸣效率、次要加成或小固定值）：青翠色。
    GradeB,
    /// 权重为 0 的无效词条：柔和浅灰墨色。
    Muted,
}

/// 有效词条最高档满值的朱砂红高亮色（浅底 / 暗底同色相高对比版本）。
pub(crate) const SUBSTAT_MAX_ROLL_COLOR: Color = Color::from_hex(0xC43628);
pub(crate) const SUBSTAT_MAX_ROLL_COLOR_ON_DARK: Color = Color::from_hex(0xFF6B5E);

/// 无效/非核心属性的统一浅灰墨色（图标与文字）。
pub(crate) const MUTED_STAT_ICON: Color = Color::from_hex(0x9BA3AC);
pub(crate) const MUTED_STAT_TEXT: Color = Color::from_hex(0x868E98);

/// 返回 S / A / B 权重等级在浅底卡片上的统一高对比强调色。
#[must_use]
pub(crate) const fn substat_tier_accent(tier: SubstatTier) -> Option<Color> {
    match tier {
        SubstatTier::GradeS => Some(Color::from_hex(0xB47B0A)),
        SubstatTier::GradeA => Some(Color::from_hex(0x8A42B2)),
        SubstatTier::GradeB => Some(Color::from_hex(0x14826B)),
        SubstatTier::Muted => None,
    }
}

/// 返回 S / A / B 权重等级在暗底卡片上的同色相高对比强调色（S 鎏金 / A 紫罗兰 / B 青翠）。
#[must_use]
pub(crate) const fn substat_tier_accent_on_dark(tier: SubstatTier) -> Option<Color> {
    match tier {
        SubstatTier::GradeS => Some(Color::from_hex(0xFFD452)),
        SubstatTier::GradeA => Some(Color::from_hex(0xC996FF)),
        SubstatTier::GradeB => Some(Color::from_hex(0x4CE0B8)),
        SubstatTier::Muted => None,
    }
}

/// 将声骸或面板原始词条名精简为卡片展示用短名称。
#[must_use]
pub(crate) fn short_stat_label(name: &str) -> String {
    match name {
        "暴击" => "暴击率".to_owned(),
        "普攻伤害加成" => "普攻加成".to_owned(),
        "重击伤害加成" => "重击加成".to_owned(),
        "共鸣技能伤害加成" => "技能伤害".to_owned(),
        "共鸣解放伤害加成" => "解放伤害".to_owned(),
        "治疗效果加成" => "治疗加成".to_owned(),
        other => other.replace("伤害加成", "加成"),
    }
}

/// 将非负整数格式化为带英文千分位逗号的字符串（如 `1234567` -> `"1,234,567"`）。
#[must_use]
pub(crate) fn format_thousands(value: u64) -> String {
    let digits = value.to_string();
    let len = digits.len();
    if len <= 3 {
        return digits;
    }
    let mut out = String::with_capacity(len + (len - 1) / 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// 将 `RgbaImage` 拷贝转换为 `nuono_canvas::Image`。
#[must_use]
pub(crate) fn rgba_to_canvas_image(img: &RgbaImage) -> Option<Image> {
    Image::from_rgba8(img.width(), img.height(), img.as_raw().to_vec()).ok()
}

/// 将 `nuono-canvas` 画布按宿主输出策略零拷贝编码为最终图片字节。
pub(crate) fn encode_canvas_with_output(
    canvas: Canvas,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    crate::graphics::encode_canvas(canvas, output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_thousands_inserts_commas_at_three_digit_boundaries() {
        assert_eq!(format_thousands(0), "0");
        assert_eq!(format_thousands(999), "999");
        assert_eq!(format_thousands(1_000), "1,000");
        assert_eq!(format_thousands(58_000), "58,000");
        assert_eq!(format_thousands(1_234_567), "1,234,567");
    }

    #[test]
    fn short_stat_label_normalizes_known_and_generic_damage_bonuses() {
        assert_eq!(short_stat_label("暴击"), "暴击率");
        assert_eq!(short_stat_label("共鸣解放伤害加成"), "解放伤害");
        assert_eq!(short_stat_label("气动伤害加成"), "气动加成");
    }
}
