//! 全插件共用的属性主题色、增益/说明富文本彩色高亮与中文避头折行工具。

use crate::render::theme::FastFontMeasure;
use nuono_canvas::{Color, FontBook, FontWeight, TextStyle};

/// 根据属性编号或中文属性名返回高对比可读的主题色。
pub(crate) fn element_color(id: Option<u32>, name: Option<&str>) -> Color {
    match id {
        Some(1) => Color::from_hex(0x288EC6),
        Some(2) => Color::from_hex(0xD85538),
        Some(3) => Color::from_hex(0x824FD6),
        Some(4) => Color::from_hex(0x1B9C78),
        Some(5) => Color::from_hex(0xBE8514),
        Some(6) => Color::from_hex(0xB83872),
        _ => match name {
            Some("冷凝") => Color::from_hex(0x288EC6),
            Some("热熔") => Color::from_hex(0xD85538),
            Some("导电") => Color::from_hex(0x824FD6),
            Some("气动") => Color::from_hex(0x1B9C78),
            Some("衍射") => Color::from_hex(0xBE8514),
            Some("湮灭") => Color::from_hex(0xB83872),
            _ => Color::from_hex(0x63728A),
        },
    }
}

/// 富文本单段样式切片。
#[derive(Clone, Debug)]
pub(crate) struct StyledSpan {
    pub text: String,
    pub color: Color,
    pub bold: bool,
}

/// 自动识别文本中的属性关键词、【】标题标记及带单位数值（% / 秒 / 层 / 倍 / 点 / 积分）并着色高亮。
pub(crate) fn highlight_buff_spans(text: &str, num_accent: Color) -> Vec<StyledSpan> {
    const BASE_COLOR: Color = Color::from_hex(0x282236);
    const ELEMENT_KEYWORDS: &[(&str, u32)] = &[
        ("冷凝抗性", 1),
        ("冷凝伤害", 1),
        ("冷凝", 1),
        ("热熔抗性", 2),
        ("热熔伤害", 2),
        ("热熔", 2),
        ("导电抗性", 3),
        ("导电伤害", 3),
        ("导电", 3),
        ("气动抗性", 4),
        ("气动伤害", 4),
        ("气动", 4),
        ("衍射抗性", 5),
        ("衍射伤害", 5),
        ("衍射", 5),
        ("湮灭抗性", 6),
        ("湮灭伤害", 6),
        ("湮灭", 6),
    ];

    let mut out: Vec<StyledSpan> = Vec::new();
    let mut plain = String::new();
    let mut rest = text;

    let flush_plain = |buf: &mut String, spans: &mut Vec<StyledSpan>| {
        if !buf.is_empty() {
            spans.push(StyledSpan {
                text: std::mem::take(buf),
                color: BASE_COLOR,
                bold: false,
            });
        }
    };

    while !rest.is_empty() {
        if let Some((kw, eid)) = ELEMENT_KEYWORDS.iter().find(|(kw, _)| rest.starts_with(kw)) {
            flush_plain(&mut plain, &mut out);
            out.push(StyledSpan {
                text: (*kw).to_owned(),
                color: element_color(Some(*eid), None),
                bold: true,
            });
            rest = &rest[kw.len()..];
            continue;
        }
        if rest.starts_with('【')
            && let Some(close_rel) = rest.find('】')
        {
            let tag_end = close_rel + '】'.len_utf8();
            if tag_end <= 36 {
                flush_plain(&mut plain, &mut out);
                out.push(StyledSpan {
                    text: rest[..tag_end].to_owned(),
                    color: Color::from_hex(0x18243E),
                    bold: true,
                });
                rest = &rest[tag_end..];
                continue;
            }
        }
        if rest.as_bytes()[0].is_ascii_digit() {
            let mut end = 0usize;
            for (idx, ch) in rest.char_indices() {
                if ch.is_ascii_digit() || ch == '.' {
                    end = idx + ch.len_utf8();
                } else {
                    break;
                }
            }
            let after_num = &rest[end..];
            let unit_len = if after_num.starts_with('%') {
                1
            } else if after_num.starts_with("积分") {
                "积分".len()
            } else if after_num.starts_with("秒")
                || after_num.starts_with("层")
                || after_num.starts_with("倍")
                || after_num.starts_with("点")
            {
                "秒".len()
            } else {
                0
            };
            if unit_len > 0 {
                flush_plain(&mut plain, &mut out);
                let token_end = end + unit_len;
                out.push(StyledSpan {
                    text: rest[..token_end].to_owned(),
                    color: num_accent,
                    bold: true,
                });
                rest = &rest[token_end..];
                continue;
            }
        }
        let Some(ch) = rest.chars().next() else {
            break;
        };
        plain.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    flush_plain(&mut plain, &mut out);
    out
}

/// 将一段文本切分为不可从中间断开的原子换行单元（保持连续数字/英文、高亮数值与行尾标点完整）。
fn split_wrap_atoms(text: &str, keep_whole: bool) -> Vec<String> {
    if keep_whole {
        return vec![text.to_owned()];
    }
    let mut atoms: Vec<String> = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        let mut atom = String::new();
        atom.push(ch);
        if ch.is_ascii_alphanumeric() || ch == '+' || ch == '-' {
            while let Some(&next) = chars.peek() {
                if next.is_ascii_alphanumeric() || matches!(next, '.' | '%' | '/' | '-' | '+') {
                    atom.push(next);
                    chars.next();
                } else {
                    break;
                }
            }
        }
        // 将紧随其后的行尾避头标点（。，；：、）】」）附着在前一单元上，避免孤立标点换行。
        while let Some(&next) = chars.peek() {
            if matches!(
                next,
                '。' | '，'
                    | '；'
                    | '：'
                    | '、'
                    | '）'
                    | '】'
                    | '」'
                    | '!'
                    | '！'
                    | ','
                    | '.'
                    | ';'
            ) {
                atom.push(next);
                chars.next();
            } else {
                break;
            }
        }
        atoms.push(atom);
    }
    atoms
}

/// 按像素宽度将彩色富文本切片折行为多行，同时保证高亮数值词与行尾标点不被拆断。
pub(crate) fn wrap_styled_spans(
    fonts: &FontBook,
    spans: &[StyledSpan],
    font_size: f32,
    max_width: f32,
) -> Vec<Vec<StyledSpan>> {
    let mut lines: Vec<Vec<StyledSpan>> = Vec::new();
    let mut cur_line: Vec<StyledSpan> = Vec::new();
    let mut cur_w = 0.0_f32;

    for span in spans {
        let style = TextStyle::new(font_size, span.color).weight(if span.bold {
            FontWeight::Bold
        } else {
            FontWeight::Medium
        });
        let mut run = String::new();
        let mut run_w = 0.0_f32;

        // 仅当整段高亮词自身不超过单行上限时作为原子块保护（杜绝 30秒 / 15% / 1000积分 被拆断）
        let keep_whole = span.bold && fonts.measure_fast(&span.text, &style).width <= max_width;
        let atoms = split_wrap_atoms(&span.text, keep_whole);

        for atom in atoms {
            let mut candidate = run.clone();
            candidate.push_str(&atom);
            let cand_w = fonts.measure_fast(&candidate, &style).width;
            if cur_w + cand_w > max_width && (cur_w > 0.0 || !run.is_empty()) {
                if !run.is_empty() {
                    cur_line.push(StyledSpan {
                        text: std::mem::take(&mut run),
                        color: span.color,
                        bold: span.bold,
                    });
                }
                lines.push(std::mem::take(&mut cur_line));
                cur_w = 0.0;
                run = atom;
                run_w = fonts.measure_fast(&run, &style).width;
            } else {
                run = candidate;
                run_w = cand_w;
            }
        }
        if !run.is_empty() {
            cur_line.push(StyledSpan {
                text: run,
                color: span.color,
                bold: span.bold,
            });
            cur_w += run_w;
        }
    }
    if !cur_line.is_empty() {
        lines.push(cur_line);
    }
    if lines.is_empty() {
        lines.push(Vec::new());
    }
    lines
}
