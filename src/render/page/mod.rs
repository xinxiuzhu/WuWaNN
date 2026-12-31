//! 通用分页图鉴与报告排版渲染引擎（纯 `nuono-canvas` 窄竖长画幅）。
//!
//! 视觉与安全约束：
//! - 统一采用 `960px` 移动端友好窄竖长画幅与自适应高度裁切，避免短图鉴底部留出大段空白；
//! - 顶栏采用雪原日光拱门微虚化深墨 Hero，左侧呈现官方标志、分类胶囊与标题，右侧为通透玻璃立绘/图标展台；
//! - 正文自动识别鸣潮元素词与百分比/数值做宝石色高亮，段落与表格保持原子词块不拆断与按内容自适应列宽；
//! - 所有排版行数、页数、像素面积与编码体积均受固定预算约束，缓存键完整包含图标字节摘要与输出格式。

mod cache;
mod draw;
mod layout;
#[cfg(test)]
mod tests;

use anyhow::Result;
use nuono_canvas::Color;

use super::document::ReportDocument;

#[cfg(test)]
use cache::CacheKey;
pub(crate) use cache::{PageCache, cache_key_with_output, image_cache_key};
pub(crate) use draw::{render_page_with_icons_with_output, render_page_with_output};
pub(crate) use layout::{layout, layout_with_icons};

pub const PAGE_WIDTH: u32 = 960;
pub const PAGE_HEIGHT: u32 = 2400;
pub const MAX_PAGES: usize = 128;
pub const MAX_TEXT_BYTES: usize = 512 * 1024;
pub const CACHE_MAX_PAGES: usize = 4;
pub const CACHE_MAX_BYTES: usize = 12 * 1024 * 1024;

pub(super) const OUTER_X: u32 = 22;
pub(super) const CARD_TOP_Y: u32 = 20;
pub(super) const CARD_PAD_X: u32 = 24;
pub(super) const MARGIN: u32 = OUTER_X + CARD_PAD_X;
pub(super) const WIDTH: u32 = PAGE_WIDTH - MARGIN * 2;
pub(super) const FOOTER_H: u32 = 82;
pub(super) const BOTTOM: u32 = PAGE_HEIGHT - FOOTER_H - 18;

pub(super) const TITLE_SIZE: f32 = 29.0;
pub(super) const TITLE_LINE: u32 = 39;
pub(super) const SUBTITLE_SIZE: f32 = 15.0;
pub(super) const SUBTITLE_LINE: u32 = 22;
pub(super) const HEADING_SIZE: f32 = 20.5;
pub(super) const HEADING_LINE: u32 = 30;
pub(super) const TEXT_SIZE: f32 = 17.5;
pub(super) const TEXT_LINE: u32 = 26;
pub(super) const TABLE_SIZE: f32 = 15.0;
pub(super) const TABLE_LINE: u32 = 22;
pub(super) const CELL_PADDING: u32 = 9;
pub(super) const ROW_ICON_SIZE: u32 = 38;
pub(super) const ROW_ICON_INDENT: u32 = 46;
pub(super) const SECTION_ICON_SIZE: u32 = 38;
pub(super) const SECTION_ICON_INDENT: u32 = 50;

pub(super) const INK: Color = Color::from_hex(0x232D40);
pub(super) const HEADING_INK: Color = Color::from_hex(0x141E30);

#[derive(Clone, Copy)]
pub(super) struct CodexTheme {
    badge: &'static str,
    pub(super) accent: Color,
}

pub(super) fn infer_theme(document: &ReportDocument) -> CodexTheme {
    let badge = if document.key.contains(":skills:") {
        "角色技能"
    } else if document.key.contains(":chains:") {
        "角色共鸣链"
    } else if document.key.contains(":weapon:") {
        "武器图鉴"
    } else if document.key.contains(":weapon-list:") {
        "武器列表"
    } else if document.key.contains(":echo:") {
        "声骸图鉴"
    } else if document.key.contains(":echo-list:") {
        "声骸列表"
    } else if document.key.contains(":sonata:") || document.key.contains(":sonata-list:") {
        "合鸣套装"
    } else if document.key.contains("monster") || document.title.contains("抗性") {
        "怪物抗性"
    } else if document.key.contains("team") || document.title.contains("队友") {
        "队伍配置"
    } else if document.key.contains("update") || document.title.contains("更新") {
        "更新记录"
    } else {
        "鸣潮图鉴"
    };

    let sub = document.subtitle.as_str();
    let accent = if sub.contains("冷凝") {
        Color::from_hex(0x1E87B8)
    } else if sub.contains("热熔") {
        Color::from_hex(0xCE433A)
    } else if sub.contains("导电") {
        Color::from_hex(0x7B4BC2)
    } else if sub.contains("气动") {
        Color::from_hex(0x1E8E72)
    } else if sub.contains("衍射") {
        Color::from_hex(0xB8872C)
    } else if sub.contains("湮灭") {
        Color::from_hex(0xA63674)
    } else if badge == "武器图鉴" || badge == "武器列表" {
        Color::from_hex(0xB68332)
    } else if badge == "声骸图鉴" || badge == "声骸列表" || badge == "合鸣套装" {
        Color::from_hex(0x2A7894)
    } else if badge == "怪物抗性" {
        Color::from_hex(0xB43D56)
    } else {
        Color::from_hex(0x2D5DA8)
    };
    CodexTheme { badge, accent }
}

#[derive(Clone)]
pub(super) enum DrawOp {
    Text {
        text: String,
        x: u32,
        y: u32,
        size: f32,
        heading: bool,
    },
    Table {
        cells: Vec<Vec<String>>,
        widths: Vec<u32>,
        y: u32,
        height: u32,
        header: bool,
        stripe: bool,
        icon: Option<String>,
    },
    Icon {
        key: String,
        label: Option<String>,
        x: u32,
        y: u32,
        size: u32,
    },
    SonataChips {
        items: Vec<(String, String)>,
        y: u32,
    },
    Rule(u32),
}

pub(super) struct Page {
    pub(super) ops: Vec<DrawOp>,
    y: u32,
}

pub(crate) struct WikiLayout {
    pub(super) pages: Vec<Page>,
    portrait_id: Option<u32>,
    header_icon: Option<String>,
    hero_badges: Vec<String>,
    header_height: u32,
    hero_height: u32,
    title_lines: Vec<String>,
    subtitle_lines: Vec<String>,
    pub(super) theme: CodexTheme,
}

impl WikiLayout {
    pub(crate) fn page_count(&self) -> usize {
        self.pages.len()
    }

    pub(crate) fn icon_keys(&self, page: usize) -> Result<std::collections::BTreeSet<String>> {
        let Some(selected) = page.checked_sub(1).and_then(|index| self.pages.get(index)) else {
            return Err(super::document::PageRangeError {
                requested: page,
                available: self.pages.len(),
            }
            .into());
        };
        let mut keys = std::collections::BTreeSet::new();
        if let Some(key) = &self.header_icon {
            keys.insert(key.clone());
        }
        for badge in &self.hero_badges {
            keys.insert(badge.clone());
        }
        for op in &selected.ops {
            match op {
                DrawOp::Icon { key, .. } => {
                    keys.insert(key.clone());
                }
                DrawOp::SonataChips { items, .. } => {
                    for (_, key) in items {
                        keys.insert(key.clone());
                    }
                }
                DrawOp::Table {
                    icon: Some(key), ..
                } => {
                    keys.insert(key.clone());
                }
                _ => {}
            }
        }
        Ok(keys)
    }
}
