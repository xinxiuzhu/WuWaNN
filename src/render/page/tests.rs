use crate::render::theme::FastFontMeasure;
use std::sync::Arc;

use image::RgbaImage;
use nuono_canvas::{FontWeight, TextStyle};
use nuono_plugin::ImageOutputSettings;

use super::super::document::{RenderedPage, ReportBlock, ReportDocument};
use super::super::icons::{DocumentIconPlan, DocumentIcons};
use super::{
    layout::{display_text, wrap},
    *,
};
use crate::render::theme::wuwann_font_book;

#[test]
fn cache_evicts_by_bytes_and_pages_and_updates_lru_hits() {
    let mut cache = PageCache::default();
    let key = |number| CacheKey {
        digest: [number; 32],
        page: 1,
    };
    let page = || RenderedPage {
        bytes: vec![0; CACHE_MAX_BYTES / 3],
        page: 1,
        total_pages: 1,
        source_notice: None,
    };
    for index in 0..3 {
        cache.insert(key(index), page());
    }
    assert_eq!(cache.usage(), (3, CACHE_MAX_BYTES, 0));
    assert!(cache.get(&key(0)).is_some());
    cache.insert(key(3), page());
    assert!(cache.get(&key(1)).is_none());
    assert_eq!(cache.usage(), (3, CACHE_MAX_BYTES, 1));
    let mut cache = PageCache::default();
    for index in 0..8 {
        cache.insert(
            key(index),
            RenderedPage {
                bytes: vec![index; 3],
                page: 1,
                total_pages: 1,
                source_notice: None,
            },
        );
    }
    assert_eq!(cache.usage().0, CACHE_MAX_PAGES);
}

#[test]
fn table_layout_keeps_every_character_and_repeats_headers_on_split_rows() {
    let body = "长单元格内容，汉字标点不会越界！".repeat(600);
    let document = ReportDocument {
        key: "test".into(),
        title: "长表格".into(),
        subtitle: "分页测试".into(),
        portrait_id: None,
        blocks: vec![ReportBlock::Table {
            headers: vec!["列 A".into(), "列 B".into()],
            rows: vec![vec!["左列".into(), body.clone()]],
        }],
    };
    let layout = layout(&document).unwrap();
    assert!(layout.pages.len() >= 2);
    let mut actual = String::new();
    let mut header_pages = 0;
    let page_count = layout.page_count();
    for page in layout.pages {
        let mut has_header = false;
        for op in page.ops {
            if let DrawOp::Table {
                cells,
                y,
                height,
                header,
                ..
            } = op
            {
                assert!(y + height <= BOTTOM);
                if header {
                    has_header = true;
                } else {
                    actual.extend(cells[1].iter().cloned());
                }
            }
        }
        if has_header {
            header_pages += 1;
        }
    }
    assert_eq!(header_pages, page_count);
    assert_eq!(actual, body);
}

#[test]
fn a_short_table_row_moves_whole_to_the_next_page_with_its_identity_and_header() {
    let detail = (0..8)
        .map(|index| format!("关联内容第{index}行"))
        .collect::<Vec<_>>()
        .join("\n");
    let document = ReportDocument {
        key: "whole-row-boundary".into(),
        title: "完整行分页".into(),
        subtitle: "临近页尾的短行不能留下无主内容".into(),
        portrait_id: None,
        blocks: vec![
            ReportBlock::Text("前置说明\n".repeat(75)),
            ReportBlock::Table {
                headers: vec!["真实 ID".into(), "完整内容".into()],
                rows: vec![vec!["340000310".into(), detail.clone()]],
            },
        ],
    };
    let layout = layout(&document).unwrap();
    assert_eq!(layout.page_count(), 2);
    let mut body_fragments = 0;
    for (page_index, page) in layout.pages.iter().enumerate() {
        let mut header_seen = false;
        for op in &page.ops {
            if let DrawOp::Table {
                cells,
                header,
                y,
                height,
                ..
            } = op
            {
                assert!(*y + *height <= BOTTOM);
                if *header {
                    header_seen = true;
                } else {
                    body_fragments += 1;
                    assert_eq!(
                        page_index, 1,
                        "a row fitting a fresh page must leave the insufficient current page"
                    );
                    assert!(
                        header_seen,
                        "the row's new page must repeat its column meanings"
                    );
                    assert_eq!(cells[0].concat(), "340000310");
                    assert_eq!(
                        cells[1],
                        detail.split('\n').map(str::to_owned).collect::<Vec<_>>()
                    );
                }
            }
        }
    }
    assert_eq!(
        body_fragments, 1,
        "a normal row must never split off an anonymous detail-only fragment"
    );
}

#[test]
fn narrow_lines_keep_cjk_punctuation_and_latin_ink_within_the_cell_width() {
    let fonts = wuwann_font_book();
    let style = TextStyle::new(TABLE_SIZE, Color::BLACK).weight(FontWeight::Regular);
    let source = "（完整说明），共鸣技能！「倍率」：123.45% / WuWaNN【阶段】；".repeat(30);
    for width in [38, 126, 466, 864] {
        let lines = wrap(fonts, &source, TABLE_SIZE, FontWeight::Regular, width).unwrap();
        assert_eq!(lines.concat(), source);
        for line in lines {
            assert!(fonts.measure_fast(&line, &style).width <= width as f32 + 0.1);
        }
    }
}

#[test]
fn color_tokens_do_not_occupy_layout_width_or_remove_visible_text() {
    let fonts = wuwann_font_book();
    let plain = "技能说明，伤害倍率123.45%。\n冰元素伤害与普通说明。\n重复正文。重复正文。\n孤立闭标签后的末尾 END";
    let marked = "<color=Title>技能说明</color>，<color=Highlight>伤害倍率123.45%</color>。\n<color=Ice>冰元素伤害</color>与普通说明。\n重复正文。重复正文。\n</color>孤立闭标签后的末尾 END";
    assert_eq!(display_text(marked), plain);
    for width in [38, 126, 466, 864] {
        assert_eq!(
            wrap(fonts, marked, TABLE_SIZE, FontWeight::Regular, width).unwrap(),
            wrap(fonts, plain, TABLE_SIZE, FontWeight::Regular, width).unwrap(),
            "color tokens must not change measured line breaks"
        );
    }
    for color in [
        "Title",
        "Highlight",
        "Wind",
        "Thunder",
        "Fire",
        "Dark",
        "Light",
        "Ice",
        "#FFD700",
        "Custom_Color-1",
    ] {
        assert_eq!(
            display_text(&format!("<color={color}>可见正文</color>尾部")),
            "可见正文尾部"
        );
    }
}

#[test]
fn unknown_or_malformed_markup_remains_visible_and_scanning_is_bounded() {
    for source in [
        "<b>未知格式</b>",
        "<sprite=Skill>正文",
        "<color=>正文</COLOR>",
        "<color=Title",
        "<color=Title 其他正文>尾部",
        "<color=Title\n下一行>尾部",
    ] {
        assert_eq!(display_text(source), source);
    }
    let repeated = format!("{}必须保留的尾部", "<color=".repeat(4096));
    assert_eq!(display_text(&repeated), repeated);
    assert_eq!(display_text("前文</color>\n\n后文"), "前文\n\n后文");
}

#[test]
fn complete_bundled_archive_and_every_menu_fit_the_page_and_cell_budgets() {
    use crate::{
        catalog::{Catalog, CatalogKind},
        wiki::model::WikiArchive,
    };

    let fonts = wuwann_font_book();
    let catalog = Catalog::bundled().unwrap();
    let archive = WikiArchive::from_catalog(&catalog).unwrap();
    let characters = catalog.iter_entries(CatalogKind::Character);
    let weapons = catalog.iter_entries(CatalogKind::Weapon);
    let echoes = catalog.iter_entries(CatalogKind::Echo);
    let sonatas = catalog.iter_entries(CatalogKind::Sonata);
    assert_eq!(
        (characters.len(), weapons.len(), echoes.len(), sonatas.len()),
        (67, 128, 209, 39),
        "a source-pack update must update this coverage inventory"
    );
    let mut checked = 0usize;
    let mut largest_page_count = 0usize;
    let mut check = |document: ReportDocument| {
        let key = &document.key;
        let layout = layout(&document)
            .unwrap_or_else(|error| panic!("{key} ({}): {error:#}", document.title));
        assert!(
            (1..=MAX_PAGES).contains(&layout.page_count()),
            "{key}: invalid page count"
        );
        largest_page_count = largest_page_count.max(layout.page_count());
        for page in &layout.pages {
            for op in &page.ops {
                match op {
                    DrawOp::Icon { .. } | DrawOp::SonataChips { .. } => {
                        panic!("plain metadata layout has no icon plan")
                    }
                    DrawOp::Text {
                        text,
                        x,
                        y,
                        size,
                        heading,
                    } => {
                        assert!(
                            *x >= MARGIN && *x < PAGE_WIDTH - MARGIN,
                            "{key}: text starts outside the content area"
                        );
                        assert!(
                            *y + size.ceil() as u32 <= BOTTOM,
                            "{key}: text exceeds the footer boundary"
                        );
                        let style = TextStyle::new(*size, Color::BLACK).weight(if *heading {
                            FontWeight::Bold
                        } else {
                            FontWeight::Regular
                        });
                        assert!(
                            fonts.measure_fast(text, &style).width
                                <= (PAGE_WIDTH - MARGIN - *x) as f32 + 0.5,
                            "{key}: text width exceeds content area: {text}"
                        );
                    }
                    DrawOp::Rule(y) => assert!(
                        *y + 2 <= BOTTOM,
                        "{key}: separator exceeds the footer boundary"
                    ),
                    DrawOp::Table {
                        cells,
                        widths,
                        y,
                        height,
                        header,
                        ..
                    } => {
                        assert!(
                            *y >= layout.header_height && *y + *height <= BOTTOM,
                            "{key}: table exceeds the body area"
                        );
                        assert_eq!(
                            widths.iter().sum::<u32>(),
                            WIDTH,
                            "{key}: table columns exceed the content area"
                        );
                        assert_eq!(cells.len(), widths.len(), "{key}: incomplete table columns");
                        let style = TextStyle::new(TABLE_SIZE, Color::BLACK).weight(if *header {
                            FontWeight::Bold
                        } else {
                            FontWeight::Regular
                        });
                        for (lines, width) in cells.iter().zip(widths) {
                            assert!(
                                lines.len() as u32 * TABLE_LINE + CELL_PADDING * 2 <= *height,
                                "{key}: cell exceeds its row fragment"
                            );
                            for line in lines {
                                assert!(
                                    fonts.measure_fast(line, &style).width
                                        <= (width.saturating_sub(CELL_PADDING * 2 + 4)) as f32
                                            + 0.5,
                                    "{key}: cell line overflows column: {line}"
                                );
                            }
                        }
                    }
                }
            }
        }
        checked += 1;
    };
    for (id, _) in characters {
        check(archive.skills(id).unwrap());
        check(archive.chains(id).unwrap());
    }
    for (id, _) in weapons {
        check(archive.weapon(id).unwrap());
    }
    for (id, _) in echoes {
        check(archive.echo(id).unwrap());
    }
    for (id, _) in &sonatas {
        check(archive.sonata(*id).unwrap());
    }
    check(archive.weapons_list(None).unwrap());
    for kind in 1..=5 {
        check(archive.weapons_list(Some(kind)).unwrap());
    }
    check(archive.sonatas_list().unwrap());
    check(archive.echoes_list(None).unwrap());
    for (id, _) in sonatas {
        check(archive.echoes_list(Some(id)).unwrap());
    }
    assert_eq!(
        checked, 557,
        "all source entries and filter menus must participate in layout verification"
    );
    assert!(
        largest_page_count > 1,
        "coverage must include actual paginated source documents"
    );
}

#[test]
fn all_monster_rarity_layouts_preserve_every_source_cell_and_repeat_bounded_headers() {
    use crate::wiki::monster::MonsterArchive;

    let archive = MonsterArchive::bundled().unwrap();
    for minimum in 0..=3 {
        let document = archive.document(minimum).unwrap();
        let mut expected = vec![String::new(); 6];
        let mut expected_rows = 0usize;
        let mut source_headers = None;
        for block in &document.blocks {
            if let ReportBlock::Table { headers, rows } = block {
                assert_eq!(headers.len(), 6);
                if let Some(previous) = &source_headers {
                    assert_eq!(
                        headers, previous,
                        "all resistance groups use the same field meanings"
                    );
                } else {
                    source_headers = Some(headers.clone());
                }
                for row in rows {
                    expected_rows += 1;
                    for (column, cell) in row.iter().enumerate() {
                        expected[column].push_str(&display_text(cell));
                    }
                }
            }
        }
        assert_eq!(expected_rows, [232, 232, 125, 48][minimum as usize]);
        let layout = layout(&document).unwrap();
        assert!((1..=MAX_PAGES).contains(&layout.page_count()));
        let mut actual = vec![String::new(); expected.len()];
        let mut repeated_headers = 0usize;
        let headers = source_headers.unwrap();
        for page in &layout.pages {
            let mut body_started = false;
            let mut page_header_seen = false;
            for op in &page.ops {
                match op {
                    DrawOp::Icon { .. } | DrawOp::SonataChips { .. } => {
                        panic!("plain metadata layout has no icon plan")
                    }
                    DrawOp::Text { x, y, size, .. } => {
                        assert!(*x >= MARGIN && *x < PAGE_WIDTH - MARGIN);
                        assert!(
                            *y + size.ceil() as u32 <= BOTTOM,
                            "minimum {minimum}: text cannot touch the footer"
                        );
                    }
                    DrawOp::Rule(y) => assert!(*y + 2 <= BOTTOM),
                    DrawOp::Table {
                        cells,
                        widths,
                        y,
                        height,
                        header,
                        ..
                    } => {
                        assert!(
                            *y >= layout.header_height && *y + *height <= BOTTOM,
                            "minimum {minimum}: table must remain between the title and footer"
                        );
                        assert_eq!(widths.iter().sum::<u32>(), WIDTH);
                        assert_eq!(cells.len(), expected.len());
                        for lines in cells {
                            assert!(lines.len() as u32 * TABLE_LINE + CELL_PADDING * 2 <= *height);
                        }
                        if *header {
                            repeated_headers += 1;
                            page_header_seen = true;
                            assert_eq!(
                                cells.iter().map(|lines| lines.concat()).collect::<Vec<_>>(),
                                headers
                            );
                        } else {
                            assert!(
                                page_header_seen,
                                "a new page of monster rows must repeat the table header"
                            );
                            let id = cells[0].concat().parse::<u32>().expect(
                                "a complete monster row must retain its real ID on the same page as its details",
                            );
                            assert_eq!(
                                cells[1].concat(),
                                archive.records()[&id].name,
                                "minimum {minimum}: a monster's full name and long echo field must stay in one row fragment"
                            );
                            body_started = true;
                            for (column, lines) in cells.iter().enumerate() {
                                actual[column].extend(lines.iter().cloned());
                            }
                        }
                    }
                }
            }
            assert!(
                body_started,
                "the source table must not create an empty or heading-only page"
            );
        }
        assert_eq!(
            actual, expected,
            "minimum {minimum}: pagination must preserve every field of all grouped source rows, including complete names and double memberships"
        );
        assert!(
            repeated_headers >= layout.page_count(),
            "each continued page must repeat its column meanings"
        );
    }
}

#[test]
#[ignore = "手工预览：挂载真实内置 PanelUi 徽章与立绘，渲染图文结合版共鸣链、技能、怪物抗性表、套装列表与武器列表"]
fn render_wiki_previews_to_artifacts() {
    use crate::{
        catalog::Catalog,
        graphics::panel_icons::PanelUi,
        wiki::{model::WikiArchive, monster::MonsterArchive},
    };
    let catalog = Catalog::bundled().unwrap();
    let archive = WikiArchive::from_catalog(&catalog).unwrap();
    let monsters = MonsterArchive::bundled().unwrap();
    let panel_ui = PanelUi::bundled().unwrap();
    let tasks = Arc::new(nuono_plugin::PluginTaskScope::new("wiki-preview"));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let out_dir = "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f";

    let render_with_plan =
        |doc: &ReportDocument, portrait: Option<Arc<RgbaImage>>, filename: &str| {
            let plan = DocumentIconPlan::for_document(&catalog, doc);
            let laid = layout_with_icons(doc, &plan).unwrap();
            let keys = laid.icon_keys(1).unwrap();
            let icons = rt
                .block_on(DocumentIcons::prepare(
                    None,
                    tasks.clone(),
                    panel_ui.clone(),
                    keys,
                ))
                .unwrap();
            let page = render_page_with_icons_with_output(
                laid,
                1,
                portrait,
                &icons,
                &ImageOutputSettings::default(),
            )
            .unwrap();
            std::fs::write(format!("{out_dir}/{filename}"), page.bytes).unwrap();
        };

    let jinhsi_portrait = std::fs::read(
        "/Users/nuono/nuonobot/gsuid_core/data/WutheringWavesUID/resource/role_pile/role_pile_1304.png",
    )
    .ok()
    .and_then(|bytes| image::load_from_memory(&bytes).ok())
    .map(|i| Arc::new(i.to_rgba8()));

    render_with_plan(
        &archive.chains(1304).unwrap(),
        jinhsi_portrait.clone(),
        "wuwann_wiki_chains_v4.png",
    );
    render_with_plan(
        &archive.skills(1304).unwrap(),
        jinhsi_portrait,
        "wuwann_wiki_skills_v4.png",
    );
    render_with_plan(
        &monsters.document(3).unwrap(),
        None,
        "wuwann_wiki_resistance_v4.png",
    );
    render_with_plan(
        &archive.sonatas_list().unwrap(),
        None,
        "wuwann_wiki_sonatas_v4.png",
    );
    render_with_plan(
        &archive.weapons_list(Some(1)).unwrap(),
        None,
        "wuwann_wiki_weapons_v4.png",
    );
    // 选取一个带多套合鸣的声骸，验证声骸详情页内联套装徽章芯片
    let echoes = catalog.iter_entries(crate::catalog::CatalogKind::Echo);
    let sample_echo_id = echoes
        .iter()
        .find(|(_, entry)| entry.name.contains("鸣钟之龟") || entry.name.contains("无冠者"))
        .or_else(|| echoes.first())
        .map(|(id, _)| *id)
        .unwrap();
    render_with_plan(
        &archive.echo(sample_echo_id).unwrap(),
        None,
        "wuwann_wiki_echo_v4.png",
    );
    rt.block_on(tasks.shutdown());
}
