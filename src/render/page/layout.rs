//! 通用分页卡片的内容校验、自动折行、表宽测算与分页布局引擎。

use crate::render::theme::FastFontMeasure;
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
};

use anyhow::{Context, Result, ensure};
use nuono_canvas::{Color, FontBook, FontWeight, TextStyle};

use super::super::{
    document::{ReportBlock, ReportDocument},
    icons::DocumentIconPlan,
};
use super::{
    BOTTOM, CARD_TOP_Y, CELL_PADDING, DrawOp, HEADING_LINE, HEADING_SIZE, MARGIN, MAX_PAGES,
    MAX_TEXT_BYTES, Page, ROW_ICON_INDENT, ROW_ICON_SIZE, SECTION_ICON_INDENT, SECTION_ICON_SIZE,
    SUBTITLE_LINE, SUBTITLE_SIZE, TABLE_LINE, TABLE_SIZE, TEXT_LINE, TEXT_SIZE, TITLE_LINE,
    TITLE_SIZE, WIDTH, WikiLayout, draw::fallback_badge_label, infer_theme,
};
use crate::render::theme::wuwann_font_book;

type CharWidthCache = Mutex<HashMap<(char, u32, u8), f32>>;

const MAX_BLOCKS: usize = 4096;
const MAX_ROWS: usize = 32768;
const MAX_COLUMNS: usize = 16;
const MAX_LAYOUT_LINES: usize = 32768;

pub(super) fn validate(document: &ReportDocument) -> Result<()> {
    ensure!(!document.title.trim().is_empty(), "图鉴标题为空");
    ensure!(document.key.len() <= 1024, "图鉴编号过长");
    ensure!(
        document.title.len() <= 2048 && document.subtitle.len() <= 8192,
        "图鉴标题或副标题过长"
    );
    ensure!(
        !document.blocks.is_empty() && document.blocks.len() <= MAX_BLOCKS,
        "图鉴内容为空或超过块数限制"
    );
    let mut bytes = document.key.len();
    let mut rows = 0usize;
    let mut add = |text: &str| -> Result<()> {
        ensure!(
            !text
                .chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t')),
            "图鉴文本包含不可显示控制字符"
        );
        bytes = bytes.checked_add(text.len()).context("图鉴文本长度溢出")?;
        ensure!(bytes <= MAX_TEXT_BYTES, "文档文本超过 512 KiB 限制");
        Ok(())
    };
    add(&document.title)?;
    add(&document.subtitle)?;
    for block in &document.blocks {
        match block {
            ReportBlock::Heading(text) | ReportBlock::Text(text) => add(text)?,
            ReportBlock::Table {
                headers,
                rows: values,
            } => {
                ensure!(
                    !headers.is_empty() && headers.len() <= MAX_COLUMNS,
                    "图鉴表格需有 1–{MAX_COLUMNS} 列"
                );
                rows = rows.checked_add(values.len()).context("图鉴表格行数溢出")?;
                ensure!(rows <= MAX_ROWS, "图鉴表格超过行数限制");
                for header in headers {
                    add(header)?;
                }
                for row in values {
                    ensure!(row.len() == headers.len(), "图鉴表格列数不一致");
                    for cell in row {
                        add(cell)?;
                    }
                }
            }
        }
    }
    Ok(())
}

struct LayoutBuilder<'a> {
    fonts: &'a FontBook,
    pages: Vec<Page>,
    header_height: u32,
    section: Vec<String>,
    section_icon: Option<String>,
    section_label: Option<String>,
    line_count: usize,
}

impl LayoutBuilder<'_> {
    fn page(&mut self) -> &mut Page {
        self.pages.last_mut().expect("layout always has a page")
    }

    fn count_lines(&mut self, count: usize) -> Result<()> {
        self.line_count = self
            .line_count
            .checked_add(count)
            .context("图鉴排版行数溢出")?;
        ensure!(
            self.line_count <= MAX_LAYOUT_LINES,
            "图鉴换行后超过行数限制"
        );
        Ok(())
    }

    fn next_page(&mut self) -> Result<()> {
        ensure!(
            self.pages.len() < MAX_PAGES,
            "文档内容超过 {MAX_PAGES} 页限制"
        );
        self.pages.push(Page {
            ops: Vec::new(),
            y: self.header_height,
        });
        let section = self.section.clone();
        let icon = self.section_icon.clone();
        let label = self.section_label.clone();
        if !section.is_empty() {
            let start_y = self.page().y;
            if let Some(key) = &icon {
                self.page().ops.push(DrawOp::Icon {
                    key: key.clone(),
                    label,
                    x: MARGIN,
                    y: start_y,
                    size: SECTION_ICON_SIZE,
                });
            }
            let indent = if icon.is_some() {
                SECTION_ICON_INDENT
            } else {
                14
            };
            if icon.is_some() && section.len() == 1 {
                self.page().y = start_y + SECTION_ICON_SIZE.saturating_sub(HEADING_LINE) / 2;
            }
            for line in section {
                self.text_line_at(line, HEADING_SIZE, HEADING_LINE, true, MARGIN + indent);
            }
            if icon.is_some() {
                let min_y = start_y + SECTION_ICON_SIZE + 2;
                if self.page().y < min_y {
                    self.page().y = min_y;
                }
            }
            self.page().y += 8;
        }
        Ok(())
    }

    fn text_line_at(&mut self, text: String, size: f32, height: u32, heading: bool, x: u32) {
        let page = self.page();
        page.ops.push(DrawOp::Text {
            text,
            x,
            y: page.y,
            size,
            heading,
        });
        page.y += height;
    }

    fn sonata_chips(&mut self, items: Vec<(String, String)>) -> Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        let chip_h = 34u32;
        let gap = 10u32;
        let style = TextStyle::new(15.0, Color::BLACK).weight(FontWeight::Medium);
        let mut rows = 1u32;
        let mut x = 0u32;
        for (name, _) in &items {
            let cw = (self.fonts.measure_fast(name, &style).width.ceil() as u32 + 44).min(WIDTH);
            if x > 0 && x + gap + cw > WIDTH {
                rows += 1;
                x = cw;
            } else {
                x += if x == 0 { cw } else { gap + cw };
            }
        }
        let total_h = rows * chip_h + rows.saturating_sub(1) * 8;
        if self.page().y + total_h > BOTTOM {
            self.next_page()?;
        }
        let y = self.page().y;
        self.page().ops.push(DrawOp::SonataChips { items, y });
        self.page().y += total_h + 12;
        Ok(())
    }

    fn paragraph(&mut self, text: &str) -> Result<()> {
        let lines = wrap(self.fonts, text, TEXT_SIZE, FontWeight::Regular, WIDTH - 4)?;
        self.count_lines(lines.len())?;
        for line in lines {
            if self.page().y + TEXT_LINE > BOTTOM {
                self.next_page()?;
            }
            self.text_line_at(line, TEXT_SIZE, TEXT_LINE, false, MARGIN);
        }
        self.page().y += 10;
        Ok(())
    }

    fn heading(&mut self, text: &str, icon: Option<&String>) -> Result<()> {
        let indent = if icon.is_some() {
            SECTION_ICON_INDENT
        } else {
            14
        };
        let lines = wrap(
            self.fonts,
            text,
            HEADING_SIZE,
            FontWeight::Bold,
            WIDTH - 4 - indent,
        )?;
        ensure!(lines.len() <= 8, "图鉴章节标题超过 8 行限制");
        self.count_lines(lines.len())?;
        let text_h = u32::try_from(lines.len())? * HEADING_LINE;
        let block_h = text_h.max(if icon.is_some() {
            SECTION_ICON_SIZE
        } else {
            HEADING_LINE
        }) + 22;
        // 带图标的主章节标题额外预留子标题空间，杜绝孤立章节头留在页底
        let min_following = if icon.is_some() {
            HEADING_LINE + TEXT_LINE + 24
        } else {
            TEXT_LINE
        };
        if self.page().y + block_h + min_following > BOTTOM {
            self.section.clear();
            self.section_icon = None;
            self.section_label = None;
            self.next_page()?;
        }
        let fallback_label = fallback_badge_label(text);
        self.section = lines.clone();
        self.section_icon = icon.cloned();
        self.section_label = fallback_label.clone();

        let is_first = self.page().y <= self.header_height + 4;
        if !is_first {
            let ry = self.page().y + 4;
            self.page().ops.push(DrawOp::Rule(ry));
            self.page().y += 18;
        }
        let start_y = self.page().y;
        if let Some(key) = icon {
            self.page().ops.push(DrawOp::Icon {
                key: key.clone(),
                label: fallback_label,
                x: MARGIN,
                y: start_y,
                size: SECTION_ICON_SIZE,
            });
        }
        if icon.is_some() && lines.len() == 1 {
            self.page().y = start_y + SECTION_ICON_SIZE.saturating_sub(HEADING_LINE) / 2;
        }
        for line in lines {
            self.text_line_at(line, HEADING_SIZE, HEADING_LINE, true, MARGIN + indent);
        }
        if icon.is_some() {
            let min_y = start_y + SECTION_ICON_SIZE + 2;
            if self.page().y < min_y {
                self.page().y = min_y;
            }
        }
        self.page().y += 8;
        Ok(())
    }

    fn table_header(&mut self, cells: &[Vec<String>], widths: &[u32]) -> Result<()> {
        let lines = cells.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let height = u32::try_from(lines)? * TABLE_LINE + CELL_PADDING * 2;
        ensure!(
            height
                + TABLE_LINE
                + CELL_PADDING * 2
                + self.header_height
                + self.section.len() as u32 * HEADING_LINE
                + 24
                < BOTTOM,
            "图鉴表头过长，无法分页"
        );
        if self.page().y + height + TABLE_LINE + CELL_PADDING * 2 > BOTTOM {
            self.next_page()?;
        }
        let page = self.page();
        page.ops.push(DrawOp::Table {
            cells: cells.to_vec(),
            widths: widths.to_vec(),
            y: page.y,
            height,
            header: true,
            stripe: false,
            icon: None,
        });
        page.y += height;
        Ok(())
    }

    fn table(
        &mut self,
        headers: &[String],
        rows: &[Vec<String>],
        block: usize,
        icons: &DocumentIconPlan,
    ) -> Result<()> {
        let has_row_icons = (0..rows.len()).any(|r| icons.rows.contains_key(&(block, r)));
        let widths = compute_column_widths(self.fonts, headers, rows, has_row_icons)?;
        let header = headers
            .iter()
            .zip(&widths)
            .map(|(text, width)| {
                wrap(
                    self.fonts,
                    text,
                    TABLE_SIZE,
                    FontWeight::Bold,
                    width.saturating_sub(CELL_PADDING * 2 + 4),
                )
            })
            .collect::<Result<Vec<_>>>()?;
        self.count_lines(header.iter().map(Vec::len).sum())?;
        self.table_header(&header, &widths)?;
        let header_lines = header.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let header_height = u32::try_from(header_lines)? * TABLE_LINE + CELL_PADDING * 2;
        let continuation_height = (u32::try_from(self.section.len())? * HEADING_LINE).max(
            if self.section_icon.is_some() {
                SECTION_ICON_SIZE + 2
            } else {
                0
            },
        ) + if self.section.is_empty() { 0 } else { 8 };
        let fresh_body_start = self.header_height + continuation_height + header_height;
        let fresh_row_capacity = BOTTOM.saturating_sub(fresh_body_start);

        for (row_index, row) in rows.iter().enumerate() {
            let icon = icons.rows.get(&(block, row_index));
            let cells = row
                .iter()
                .zip(&widths)
                .enumerate()
                .map(|(column, (text, width))| {
                    let indent = if column == 0 && icon.is_some() {
                        ROW_ICON_INDENT
                    } else {
                        0
                    };
                    wrap(
                        self.fonts,
                        text,
                        TABLE_SIZE,
                        FontWeight::Regular,
                        width.saturating_sub(CELL_PADDING * 2 + 4 + indent),
                    )
                })
                .collect::<Result<Vec<_>>>()?;
            self.count_lines(cells.iter().map(Vec::len).sum())?;
            let length = cells.iter().map(Vec::len).max().unwrap_or(1).max(1);
            let min_icon_h = if icon.is_some() {
                ROW_ICON_SIZE + CELL_PADDING * 2
            } else {
                0
            };
            let row_height =
                (u32::try_from(length)? * TABLE_LINE + CELL_PADDING * 2).max(min_icon_h);

            // 普通行尽量整行保留在同一页，避免身份列与详情列跨页撕裂
            if row_height <= fresh_row_capacity && row_height > BOTTOM.saturating_sub(self.page().y)
            {
                self.next_page()?;
                self.table_header(&header, &widths)?;
            }
            let mut offset = 0;
            while offset < length {
                let space = BOTTOM.saturating_sub(self.page().y + CELL_PADDING * 2);
                let available = (space / TABLE_LINE) as usize;
                let need_min = if offset == 0 && icon.is_some() {
                    ROW_ICON_SIZE + CELL_PADDING * 2
                } else {
                    TABLE_LINE + CELL_PADDING * 2
                };
                if available == 0 || BOTTOM.saturating_sub(self.page().y) < need_min {
                    self.next_page()?;
                    self.table_header(&header, &widths)?;
                    continue;
                }
                let end = (offset + available).min(length);
                let fragment = cells
                    .iter()
                    .map(|lines| {
                        lines
                            .get(offset..end.min(lines.len()))
                            .unwrap_or(&[])
                            .to_vec()
                    })
                    .collect();
                let mut height = u32::try_from(end - offset)? * TABLE_LINE + CELL_PADDING * 2;
                if offset == 0 && icon.is_some() {
                    height = height.max(ROW_ICON_SIZE + CELL_PADDING * 2);
                }
                let page = self.page();
                page.ops.push(DrawOp::Table {
                    cells: fragment,
                    widths: widths.clone(),
                    y: page.y,
                    height,
                    header: false,
                    stripe: row_index % 2 == 1,
                    icon: if offset == 0 { icon.cloned() } else { None },
                });
                page.y += height;
                offset = end;
                if offset < length {
                    self.next_page()?;
                    self.table_header(&header, &widths)?;
                }
            }
        }
        self.page().y += 14;
        Ok(())
    }
}

/// 按各列表头与数据自然内容宽度智能分配列宽，确保总宽度严格等于 `WIDTH` 且每列留足字符显示空间。
fn compute_column_widths(
    fonts: &FontBook,
    headers: &[String],
    rows: &[Vec<String>],
    has_row_icons: bool,
) -> Result<Vec<u32>> {
    let count = headers.len();
    ensure!(count > 0 && count <= MAX_COLUMNS, "图鉴表格列数无效");
    let header_style = TextStyle::new(TABLE_SIZE, Color::BLACK).weight(FontWeight::Bold);
    let pad = (CELL_PADDING * 2 + 8) as f32;

    let mut min_widths = vec![0.0_f32; count];
    let mut desired = vec![0.0_f32; count];
    let sample_step = (rows.len() / 64).max(1);

    for (col, header) in headers.iter().enumerate() {
        let icon_extra = if col == 0 && has_row_icons {
            ROW_ICON_INDENT as f32
        } else {
            0.0
        };
        let hw = fonts
            .measure_fast(&display_text(header), &header_style)
            .width
            + pad
            + icon_extra;
        // 至少容纳一个汉字加内边距，避免窄列触发字符越界
        let floor = (TABLE_SIZE + pad + 8.0 + icon_extra).max(if count <= 6 { 72.0 } else { 52.0 });
        min_widths[col] = floor;

        let mut samples = Vec::new();
        for row in rows.iter().step_by(sample_step) {
            if let Some(cell) = row.get(col) {
                let clean = display_text(cell);
                let max_line_w = clean
                    .split('\n')
                    .map(|line| approx_text_width(fonts, line, TABLE_SIZE, FontWeight::Regular))
                    .fold(0.0_f32, f32::max);
                samples.push(max_line_w + pad + icon_extra);
            }
        }
        samples.sort_by(|a, b| a.total_cmp(b));
        let p90 = samples
            .get((samples.len().saturating_mul(9)) / 10)
            .copied()
            .unwrap_or(hw);
        desired[col] = hw.max(p90).clamp(floor, WIDTH as f32 * 0.56);
    }

    let min_sum: f32 = min_widths.iter().sum();
    if min_sum >= WIDTH as f32 {
        let count_u32 = u32::try_from(count)?;
        return Ok((0..count_u32)
            .map(|i| WIDTH / count_u32 + u32::from(i < WIDTH % count_u32))
            .collect());
    }

    let extra_budget = WIDTH as f32 - min_sum;
    let extra_needs: Vec<f32> = desired
        .iter()
        .zip(&min_widths)
        .map(|(d, m)| (d - m).max(0.0))
        .collect();
    let total_need: f32 = extra_needs.iter().sum();

    let mut widths: Vec<u32> = if total_need <= 0.01 {
        let each = extra_budget / count as f32;
        min_widths
            .iter()
            .map(|m| (m + each).floor() as u32)
            .collect()
    } else {
        min_widths
            .iter()
            .zip(&extra_needs)
            .map(|(m, need)| (m + extra_budget * (need / total_need)).floor() as u32)
            .collect()
    };

    // 将舍入余数补齐到最宽列，保证总宽度精确等于 WIDTH
    let sum: u32 = widths.iter().sum();
    if sum < WIDTH {
        let widest = widths
            .iter()
            .enumerate()
            .max_by_key(|(_, w)| *w)
            .map(|(idx, _)| idx)
            .unwrap_or(0);
        widths[widest] += WIDTH - sum;
    } else if sum > WIDTH {
        let mut excess = sum - WIDTH;
        while excess > 0 {
            if let Some((idx, _)) = widths
                .iter()
                .enumerate()
                .filter(|(i, w)| **w > min_widths[*i].ceil() as u32)
                .max_by_key(|(_, w)| *w)
            {
                widths[idx] -= 1;
                excess -= 1;
            } else {
                break;
            }
        }
    }
    Ok(widths)
}

pub(crate) fn layout(document: &ReportDocument) -> Result<WikiLayout> {
    layout_with_icons(document, &DocumentIconPlan::default())
}

pub(crate) fn layout_with_icons(
    document: &ReportDocument,
    icons: &DocumentIconPlan,
) -> Result<WikiLayout> {
    validate(document)?;
    let fonts = wuwann_font_book();
    let theme = infer_theme(document);
    let has_header_image = document.portrait_id.is_some() || icons.header.is_some();
    let title_width = if has_header_image {
        WIDTH.saturating_sub(152)
    } else {
        WIDTH
    };
    let title_lines = wrap(
        fonts,
        &document.title,
        TITLE_SIZE,
        FontWeight::Bold,
        title_width - 4,
    )?;
    let subtitle_lines = wrap(
        fonts,
        &document.subtitle,
        SUBTITLE_SIZE,
        FontWeight::Regular,
        title_width - 4,
    )?;
    ensure!(
        title_lines.len() <= 8 && subtitle_lines.len() <= 8,
        "图鉴标题换行后超过限制"
    );
    let hero_height = (56
        + title_lines.len() as u32 * TITLE_LINE
        + subtitle_lines.len() as u32 * SUBTITLE_LINE
        + 20)
        .max(if has_header_image { 160 } else { 136 });
    let header_height = CARD_TOP_Y + hero_height + 22;
    ensure!(header_height < 900, "图鉴标题占用过多页面空间");

    let mut builder = LayoutBuilder {
        fonts,
        pages: vec![Page {
            ops: Vec::new(),
            y: header_height,
        }],
        header_height,
        section: Vec::new(),
        section_icon: None,
        section_label: None,
        line_count: title_lines.len() + subtitle_lines.len(),
    };
    let mut pending_sonatas = icons.inline_sonatas.clone();
    let mut after_sonata_heading = false;
    for (index, block) in document.blocks.iter().enumerate() {
        match block {
            ReportBlock::Heading(text) => {
                after_sonata_heading = text == "合鸣归属";
                builder.heading(text, icons.headings.get(&index))?;
            }
            ReportBlock::Text(text) => {
                if after_sonata_heading && !pending_sonatas.is_empty() {
                    builder.sonata_chips(std::mem::take(&mut pending_sonatas))?;
                    after_sonata_heading = false;
                } else {
                    after_sonata_heading = false;
                    builder.paragraph(text)?;
                }
            }
            ReportBlock::Table { headers, rows } => {
                after_sonata_heading = false;
                builder.table(headers, rows, index, icons)?;
            }
        }
    }
    Ok(WikiLayout {
        pages: builder.pages,
        portrait_id: document.portrait_id,
        header_icon: icons.header.clone(),
        hero_badges: icons.hero_badges.clone(),
        header_height,
        hero_height,
        title_lines,
        subtitle_lines,
        theme,
    })
}

/// 缓存单字符渲染宽度，避免全量图鉴测算时重复触发高开销文本整形。
fn cached_char_width(fonts: &FontBook, ch: char, size: f32, weight: FontWeight) -> f32 {
    static CACHE: OnceLock<CharWidthCache> = OnceLock::new();
    let w_key = match weight {
        FontWeight::Light => 0,
        FontWeight::Regular => 1,
        FontWeight::Medium => 2,
        FontWeight::SemiBold => 3,
        FontWeight::Bold => 4,
        _ => 5,
    };
    let key = (ch, size.to_bits(), w_key);
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::with_capacity(2048)));
    if let Some(&w) = cache.lock().unwrap_or_else(|p| p.into_inner()).get(&key) {
        return w;
    }
    let style = TextStyle::new(size, Color::BLACK).weight(weight);
    let mut buf = [0u8; 4];
    let w = fonts.measure_fast(ch.encode_utf8(&mut buf), &style).width;
    let mut guard = cache.lock().unwrap_or_else(|p| p.into_inner());
    if guard.len() < 16384 {
        guard.insert(key, w);
    }
    w
}

pub(super) fn approx_text_width(
    fonts: &FontBook,
    text: &str,
    size: f32,
    weight: FontWeight,
) -> f32 {
    text.chars()
        .map(|ch| cached_char_width(fonts, ch, size, weight))
        .sum()
}

/// 按原子词块（数字表达式项、英文词及紧随避头标点）精确折行，保留每一个可见字符并严格保证测量宽度不超过 `max_width`。
pub(super) fn wrap(
    fonts: &FontBook,
    value: &str,
    size: f32,
    weight: FontWeight,
    max_width: u32,
) -> Result<Vec<String>> {
    let style = TextStyle::new(size, Color::BLACK).weight(weight);
    let limit = max_width as f32;
    let text = display_text(value)
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ");
    let mut lines = Vec::new();

    for paragraph in text.split('\n') {
        if paragraph.is_empty() {
            lines.push(String::new());
            ensure!(
                lines.len() <= MAX_LAYOUT_LINES,
                "图鉴文本换行后超过行数限制"
            );
            continue;
        }
        // 快路径：估算总宽远低于列宽上限时直接整行通过，无需重复整形
        let fast_w = approx_text_width(fonts, paragraph, size, weight);
        if fast_w <= limit * 0.92 {
            lines.push(paragraph.to_owned());
            ensure!(
                lines.len() <= MAX_LAYOUT_LINES,
                "图鉴文本换行后超过行数限制"
            );
            continue;
        }
        // 将段落拆分为原子块：如 `14.27%*3` / `63.16%` 独立成块，在 `+` / `/` 后允许换行，且附带避头标点
        let mut atoms: Vec<String> = Vec::new();
        let mut chars = paragraph.chars().peekable();
        while let Some(ch) = chars.next() {
            let mut atom = String::new();
            atom.push(ch);
            if ch.is_ascii_alphanumeric() {
                while let Some(&next) = chars.peek() {
                    if next.is_ascii_alphanumeric() || matches!(next, '.' | '%' | '*') {
                        atom.push(next);
                        chars.next();
                    } else {
                        break;
                    }
                }
                if let Some(&op) = chars.peek()
                    && matches!(op, '+' | '-')
                {
                    atom.push(op);
                    chars.next();
                }
            }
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
                        | '》'
                        | '！'
                        | '？'
                        | '%'
                ) {
                    atom.push(next);
                    chars.next();
                } else {
                    break;
                }
            }
            atoms.push(atom);
        }

        let mut current = String::new();
        let mut cur_approx = 0.0_f32;
        for atom in atoms {
            let atom_approx = approx_text_width(fonts, &atom, size, weight);
            if !current.is_empty() && cur_approx + atom_approx > limit * 0.94 {
                let mut candidate = current.clone();
                candidate.push_str(&atom);
                if fonts.measure_fast(&candidate, &style).width > limit {
                    lines.push(std::mem::take(&mut current));
                    cur_approx = 0.0;
                    ensure!(lines.len() < MAX_LAYOUT_LINES, "图鉴文本换行后超过行数限制");
                }
            }
            if current.is_empty()
                && atom_approx > limit * 0.94
                && fonts.measure_fast(&atom, &style).width > limit
            {
                // 单个超长词块退回逐字折行，并确保单字符不越界
                for ch in atom.chars() {
                    let ch_w = cached_char_width(fonts, ch, size, weight);
                    ensure!(ch_w <= limit, "图鉴列宽不足以显示字符");
                    if !current.is_empty() && cur_approx + ch_w > limit * 0.94 {
                        let mut c = current.clone();
                        c.push(ch);
                        if fonts.measure_fast(&c, &style).width > limit {
                            lines.push(std::mem::take(&mut current));
                            cur_approx = 0.0;
                            ensure!(lines.len() < MAX_LAYOUT_LINES, "图鉴文本换行后超过行数限制");
                        }
                    }
                    current.push(ch);
                    cur_approx += ch_w;
                }
            } else {
                if current.is_empty() && atom_approx > limit * 0.94 {
                    ensure!(
                        fonts.measure_fast(&atom, &style).width <= limit,
                        "图鉴列宽不足以显示字符"
                    );
                }
                current.push_str(&atom);
                cur_approx += atom_approx;
            }
        }
        // 末行再核对一次实际整形宽度，防止字符近似误差导致微小越界
        if !current.is_empty()
            && cur_approx > limit * 0.94
            && fonts.measure_fast(&current, &style).width > limit
        {
            let spill = std::mem::take(&mut current);
            for ch in spill.chars() {
                let mut c = current.clone();
                c.push(ch);
                if !current.is_empty() && fonts.measure_fast(&c, &style).width > limit {
                    lines.push(std::mem::take(&mut current));
                    ensure!(lines.len() < MAX_LAYOUT_LINES, "图鉴文本换行后超过行数限制");
                }
                current.push(ch);
            }
        }
        lines.push(current);
        ensure!(
            lines.len() <= MAX_LAYOUT_LINES,
            "图鉴文本换行后超过行数限制"
        );
    }
    Ok(lines)
}

/// 清除游戏静态目录内嵌的 `<color=...>` / `</color>` 颜色标记，完整保留所有可见正文与其它字符。
pub(super) fn display_text(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut remaining = value;
    while let Some(start) = remaining.find('<') {
        output.push_str(&remaining[..start]);
        remaining = &remaining[start..];
        if let Some(rest) = remaining.strip_prefix("</color>") {
            remaining = rest;
            continue;
        }
        if let Some(color) = remaining.strip_prefix("<color=")
            && let Some(end) = color.bytes().take(65).position(|byte| byte == b'>')
            && end > 0
            && color[..end].bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'#')
            })
        {
            remaining = &color[end + 1..];
            continue;
        }
        output.push('<');
        remaining = &remaining[1..];
    }
    output.push_str(remaining);
    output
}
