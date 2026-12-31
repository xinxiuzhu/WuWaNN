//! 新版白瓷轻奢 × 曜石鎏金「鸣潮外观典藏 (`ww皮肤`)」画册绘制器（纯 `nuono-canvas`）。
//!
//! 彻底取代旧版纯文本表格，充分利用库洛 `skinData` 接口自带的高清官方原图并落盘缓存至 `data/wuwann/assets/skin/`：
//! - 顶栏：复用全插件统一的纯白圆角玩家胶囊（真实圆形用户头像 + 昵称 / UID / 联觉与世界等级 + 官方鸣潮标志）
//! - 总览条：曜石黑金「外观典藏馆」概览横幅（限定外观总数、5★ 典藏数与五大分类计数）
//! - 共鸣者服饰（过滤 3★ 初始服饰，仅展示 4★ 高级定制 / 5★ 典藏套装）：
//!   无裁切呈现库洛官方 `1029×720` 左淡出立绘，与左侧白瓷排版自然融合，告别生硬竖切
//! - 武器涂装 / 翱翔与滑翔 / 终端外观 / 角色饰品：
//!   4 列白瓷展台陈列卡，柔光品质舞台 + `256×256` 透明官方原图 + 类别/专属角色胶囊与品质星标

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use anyhow::{Result, ensure};
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::{ImageOutputSettings, PluginAssets};
#[cfg(test)]
use sha2::{Digest, Sha256};

use crate::{
    graphics::encode_canvas,
    integrations::kuro::KuroSkinInfo,
    overview::OverviewPlayerProfile,
    render::theme::{
        ElementPalette, NUM_FONT_FAMILY, PlayerCapsuleInfo, draw_atmospheric_background,
        draw_diamond, draw_nuono_footer, draw_player_capsule_header, player_capsule_header_height,
        wuwann_font_book,
    },
};

/// 与 `ww星声` / `ww卡片` / `ww练度` 统一的 1080px 紧凑画布。
const CANVAS_WIDTH: u32 = 1080;
const MARGIN_X: f32 = 30.0;
const TOP_Y: f32 = 24.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;

/// 曜石总览横幅高度。
const SUMMARY_H: f32 = 86.0;

/// 分区标题高度与间距。
const SECTION_HEADER_H: f32 = 44.0;
const SECTION_GAP: f32 = 22.0;

/// 共鸣者服饰（双列画册卡 `500×238`，单件时升级为 `1020×262` 旗舰横幅）。
const ROLE_GAP: f32 = 20.0;
const ROLE_COL_W: f32 = (CONTENT_W - ROLE_GAP) * 0.5;
const ROLE_CARD_H: f32 = 238.0;
const ROLE_HERO_H: f32 = 262.0;

/// 其余四大类 4 列白瓷展台卡（`1020 = 243 * 4 + 16 * 3` 精确整像素）。
const TILE_COLS: usize = 4;
const TILE_GAP: f32 = 16.0;
const TILE_W: f32 = (CONTENT_W - TILE_GAP * (TILE_COLS as f32 - 1.0)) / TILE_COLS as f32;
const TILE_H: f32 = 196.0;
const TILE_STAGE_H: f32 = 136.0;

/// 单次抓取官图的数量与字节安全上限。
const MAX_SKIN_ASSET_URLS: usize = 160;
const MAX_SINGLE_ASSET_BYTES: usize = 16 * 1024 * 1024;
const MAX_TOTAL_ASSET_BYTES: usize = 64 * 1024 * 1024;

/// 漂泊者各形态角色 ID（用于自动归并饰品的「漂泊者」专属标签）。
const ROVER_ROLE_IDS: &[u32] = &[1501, 1502, 1604, 1605, 1406, 1408, 1309, 1310];

/// 归一化后的外观品质档位（库洛历史 501 视同 4★）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SkinTier {
    Blue = 3,
    Purple = 4,
    Gold = 5,
}

impl SkinTier {
    fn from_raw(quality: Option<u32>) -> Self {
        match quality.unwrap_or(4) {
            5 => Self::Gold,
            3 => Self::Blue,
            _ => Self::Purple,
        }
    }

    fn stars(self) -> &'static str {
        match self {
            Self::Gold => "★★★★★",
            Self::Purple => "★★★★",
            Self::Blue => "★★★",
        }
    }

    fn accent(self) -> Color {
        match self {
            Self::Gold => Color::from_hex(0xC98D1E),
            Self::Purple => Color::from_hex(0x8856C4),
            Self::Blue => Color::from_hex(0x3B7EC4),
        }
    }

    fn stage_gradient(self) -> (Color, Color) {
        match self {
            Self::Gold => (Color::from_hex(0xFFFBF0), Color::from_hex(0xF6E8C6)),
            Self::Purple => (Color::from_hex(0xFAF6FE), Color::from_hex(0xECE1F8)),
            Self::Blue => (Color::from_hex(0xF3F8FE), Color::from_hex(0xE1EEFA)),
        }
    }
}

/// 共鸣者限定服饰展示项（已过滤 3★ 初始服饰）。
#[derive(Debug, Clone)]
pub(crate) struct RoleSkinView {
    pub skin_name: String,
    pub role_name: String,
    pub quality_name: String,
    tier: SkinTier,
    pub artwork: Option<Image>,
}

/// 展台卡片展示项（武器涂装 / 翱翔与滑翔 / 终端外观 / 角色饰品通用）。
#[derive(Debug, Clone)]
pub(crate) struct ExhibitTileView {
    pub name: String,
    pub tag: Option<(String, Color, Color)>,
    tier: SkinTier,
    pub icon: Option<Image>,
}

/// 完整皮肤典藏画布渲染输入。
#[derive(Debug, Clone)]
pub(crate) struct SkinCardData {
    pub player: PlayerCapsuleInfo,
    pub role_skins: Vec<RoleSkinView>,
    pub weapon_skins: Vec<ExhibitTileView>,
    pub equip_skins: Vec<ExhibitTileView>,
    pub calabash_skins: Vec<ExhibitTileView>,
    pub decorations: Vec<ExhibitTileView>,
}

impl SkinCardData {
    fn total_count(&self) -> usize {
        self.role_skins.len()
            + self.weapon_skins.len()
            + self.equip_skins.len()
            + self.calabash_skins.len()
            + self.decorations.len()
    }

    fn five_star_count(&self) -> usize {
        self.role_skins
            .iter()
            .filter(|s| s.tier == SkinTier::Gold)
            .count()
            + self
                .weapon_skins
                .iter()
                .chain(&self.equip_skins)
                .chain(&self.calabash_skins)
                .chain(&self.decorations)
                .filter(|t| t.tier == SkinTier::Gold)
                .count()
    }
}

/// 从 `KuroSkinInfo` 中收集需要下载缓存的全部官方 CDN 图片地址（去重、限额）。
pub(crate) fn collect_skin_asset_urls(info: &KuroSkinInfo) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut urls = Vec::new();
    let mut push = |url: Option<&str>| {
        if urls.len() >= MAX_SKIN_ASSET_URLS {
            return;
        }
        let Some(url) = url.map(str::trim).filter(|s| !s.is_empty()) else {
            return;
        };
        if url.ends_with("/null") {
            return;
        }
        if seen.insert(url.to_owned()) {
            urls.push(url.to_owned());
        }
    };

    for skin in info.role_skins.as_deref().unwrap_or_default() {
        if skin.quality.unwrap_or(0) >= 4 {
            push(skin.pic_url.as_deref().or(skin.skin_icon.as_deref()));
        }
    }
    for skin in info.weapon_skins.as_deref().unwrap_or_default() {
        push(skin.skin_icon.as_deref());
    }
    for skin in info.equip_skins.as_deref().unwrap_or_default() {
        push(skin.skin_icon.as_deref());
    }
    for skin in info.calabash_skins.as_deref().unwrap_or_default() {
        push(skin.skin_icon.as_deref());
    }
    for deco in info.role_decorations.as_deref().unwrap_or_default() {
        push(deco.icon.as_deref());
    }
    urls
}

/// 并发拉取并落盘缓存外观官方图片至 `data/wuwann/assets/skin/`（单张失败静默跳过，不阻断出图）。
pub(crate) async fn prepare_skin_images(
    store: Option<&PluginAssets>,
    urls: Vec<String>,
) -> BTreeMap<String, Arc<[u8]>> {
    crate::render::assets::fetch_cached_https_images(
        store,
        "skin",
        "png",
        urls,
        MAX_SINGLE_ASSET_BYTES,
        MAX_TOTAL_ASSET_BYTES,
    )
    .await
}

/// 在渲染线程批量解码外观官图字节。
pub(crate) fn decode_skin_images(raw: &BTreeMap<String, Arc<[u8]>>) -> BTreeMap<String, Image> {
    crate::render::assets::decode_image_map(raw)
}

/// 从 `KuroSkinInfo` 与已解码图片组装渲染模型。
pub(crate) fn build_skin_card_data(
    uid: &str,
    info: &KuroSkinInfo,
    profile: Option<&OverviewPlayerProfile>,
    is_visitor: bool,
    player_avatar: Option<Image>,
    images_by_url: &BTreeMap<String, Image>,
) -> SkinCardData {
    // 利用同一次接口返回的 roleSkinList 构建 skinId / roleId -> 角色名映射，用于自动标注饰品专属归属
    let mut role_name_by_skin: BTreeMap<u64, String> = BTreeMap::new();
    let mut role_name_by_role_id: BTreeMap<u32, String> = BTreeMap::new();
    for skin in info.role_skins.as_deref().unwrap_or_default() {
        if let Some(name) = skin
            .role_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some(sid) = skin.skin_id {
                role_name_by_skin.insert(sid, name.to_owned());
            }
            if let Some(rid) = skin.role_id {
                role_name_by_role_id.insert(rid, name.to_owned());
            }
        }
    }

    // 1. 共鸣者限定服饰（排除 3★ 初始服饰，按品质与排序值降序）
    let mut role_raw: Vec<_> = info
        .role_skins
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter(|s| s.quality.unwrap_or(0) >= 4)
        .collect();
    role_raw.sort_by_key(|s| {
        std::cmp::Reverse((
            SkinTier::from_raw(s.quality),
            s.priority.unwrap_or(0),
            s.skin_id.unwrap_or(0),
        ))
    });
    let role_skins: Vec<RoleSkinView> = role_raw
        .into_iter()
        .map(|s| {
            let tier = SkinTier::from_raw(s.quality);
            let url = s
                .pic_url
                .as_deref()
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .or_else(|| {
                    s.skin_icon
                        .as_deref()
                        .map(str::trim)
                        .filter(|u| !u.is_empty())
                });
            let quality_name = s
                .quality_name
                .as_deref()
                .map(str::trim)
                .filter(|q| !q.is_empty())
                .unwrap_or(match tier {
                    SkinTier::Gold => "典藏套装",
                    SkinTier::Purple => "高级定制",
                    SkinTier::Blue => "限定服饰",
                })
                .to_owned();
            RoleSkinView {
                skin_name: clean_name(s.skin_name.as_deref(), "未命名服饰"),
                role_name: clean_name(s.role_name.as_deref(), "共鸣者"),
                quality_name,
                tier,
                artwork: url.and_then(|u| images_by_url.get(u).cloned()),
            }
        })
        .collect();

    // 2. 武器涂装（按品质降序）
    let mut weapon_raw: Vec<_> = info
        .weapon_skins
        .as_deref()
        .unwrap_or_default()
        .iter()
        .collect();
    weapon_raw.sort_by_key(|s| {
        std::cmp::Reverse((
            SkinTier::from_raw(s.quality),
            s.priority.unwrap_or(0),
            s.skin_id.unwrap_or(0),
        ))
    });
    let weapon_skins: Vec<ExhibitTileView> = weapon_raw
        .into_iter()
        .map(|s| {
            let tag = s
                .weapon_type_name
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(|t| {
                    (
                        t.to_owned(),
                        Color::from_hex(0x4A5568),
                        Color::rgba(255, 255, 255, 224),
                    )
                });
            ExhibitTileView {
                name: clean_name(s.skin_name.as_deref(), "未命名涂装"),
                tag,
                tier: SkinTier::from_raw(s.quality),
                icon: lookup_icon(s.skin_icon.as_deref(), images_by_url),
            }
        })
        .collect();

    // 3. 翱翔与滑翔（按品质降序，同类「翱翔 / 滑翔」徽章清晰区分同名皮肤）
    let mut equip_raw: Vec<_> = info
        .equip_skins
        .as_deref()
        .unwrap_or_default()
        .iter()
        .collect();
    equip_raw.sort_by_key(|s| {
        std::cmp::Reverse((SkinTier::from_raw(s.quality), s.skin_id.unwrap_or(0)))
    });
    let equip_skins: Vec<ExhibitTileView> = equip_raw
        .into_iter()
        .map(|s| {
            let tag = s
                .skin_type
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(|t| {
                    if t.contains("翱翔") {
                        (
                            t.to_owned(),
                            Color::from_hex(0x9A660E),
                            Color::rgba(255, 248, 226, 238),
                        )
                    } else {
                        (
                            t.to_owned(),
                            Color::from_hex(0x137C74),
                            Color::rgba(232, 250, 248, 238),
                        )
                    }
                });
            ExhibitTileView {
                name: clean_name(s.skin_name.as_deref(), "未命名外观"),
                tag,
                tier: SkinTier::from_raw(s.quality),
                icon: lookup_icon(s.skin_icon.as_deref(), images_by_url),
            }
        })
        .collect();

    // 4. 终端外观
    let mut calabash_raw: Vec<_> = info
        .calabash_skins
        .as_deref()
        .unwrap_or_default()
        .iter()
        .collect();
    calabash_raw.sort_by_key(|s| {
        std::cmp::Reverse((SkinTier::from_raw(s.quality), s.skin_id.unwrap_or(0)))
    });
    let calabash_skins: Vec<ExhibitTileView> = calabash_raw
        .into_iter()
        .map(|s| ExhibitTileView {
            name: clean_name(s.skin_name.as_deref(), "未命名终端"),
            tag: None,
            tier: SkinTier::from_raw(s.quality),
            icon: lookup_icon(s.skin_icon.as_deref(), images_by_url),
        })
        .collect();

    // 5. 角色饰品（自动从 skinOwners 推断专属角色 / 漂泊者）
    let mut deco_raw: Vec<_> = info
        .role_decorations
        .as_deref()
        .unwrap_or_default()
        .iter()
        .collect();
    deco_raw.sort_by_key(|d| std::cmp::Reverse((SkinTier::from_raw(d.quality), d.id.unwrap_or(0))));
    let decorations: Vec<ExhibitTileView> = deco_raw
        .into_iter()
        .map(|d| {
            let owner_tag = resolve_decoration_owner(
                d.skin_owners.as_deref().unwrap_or_default(),
                &role_name_by_skin,
                &role_name_by_role_id,
            )
            .map(|owner| {
                (
                    owner,
                    Color::from_hex(0x4A5568),
                    Color::rgba(255, 255, 255, 228),
                )
            });
            ExhibitTileView {
                name: clean_name(d.name.as_deref(), "未命名饰品"),
                tag: owner_tag,
                tier: SkinTier::from_raw(d.quality),
                icon: lookup_icon(d.icon.as_deref(), images_by_url),
            }
        })
        .collect();

    let nickname = profile
        .and_then(|p| p.nickname.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("漂泊者")
        .to_owned();

    SkinCardData {
        player: PlayerCapsuleInfo {
            nickname,
            uid: uid.to_owned(),
            region_badge: is_visitor.then(|| "公开访客".to_owned()),
            union_level: profile.and_then(|p| p.union_level),
            world_level: profile.and_then(|p| p.world_level),
            avatar: player_avatar,
        },
        role_skins,
        weapon_skins,
        equip_skins,
        calabash_skins,
        decorations,
    }
}

/// 渲染「鸣潮外观典藏 (`ww皮肤`)」画布并返回 `RgbaImage`。
#[cfg(test)]
pub(crate) fn render_skin_card_rgba(data: &SkinCardData) -> Result<RgbaImage> {
    let canvas = render_skin_card_canvas(data)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("外观典藏画布转换失败"))
}

fn render_skin_card_canvas(data: &SkinCardData) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(5);

    let header_h = player_capsule_header_height(CONTENT_W);
    let mut body_h = header_h + SUMMARY_H + 22.0;

    if data.total_count() == 0 {
        body_h += 180.0 + 18.0;
    } else {
        if !data.role_skins.is_empty() {
            let role_grid_h = if data.role_skins.len() == 1 {
                ROLE_HERO_H
            } else {
                let rows = data.role_skins.len().div_ceil(2) as f32;
                rows * ROLE_CARD_H + (rows - 1.0) * ROLE_GAP
            };
            body_h += SECTION_HEADER_H + role_grid_h + SECTION_GAP;
        }
        for section in tile_sections(data) {
            if !section.items.is_empty() {
                let rows = section.items.len().div_ceil(TILE_COLS) as f32;
                let grid_h = rows * TILE_H + (rows - 1.0) * TILE_GAP;
                body_h += SECTION_HEADER_H + grid_h + SECTION_GAP;
            }
        }
    }

    let footer_h = 60.0;
    let total_h = (TOP_Y + body_h + footer_h).ceil() as u32;
    ensure!(total_h <= 12_000, "外观典藏画布高度超过安全限制");

    let mut canvas = Canvas::new(CANVAS_WIDTH, total_h, palette.bg_mid)?;
    draw_atmospheric_background(&mut canvas, &palette);

    // 1. 全插件统一圆形头像玩家胶囊顶栏
    let mut y = draw_player_capsule_header(
        &mut canvas,
        fonts,
        &palette,
        &data.player,
        MARGIN_X,
        TOP_Y,
        CONTENT_W,
    );

    // 2. 曜石黑金「外观典藏馆」总览横幅
    draw_summary_strip(&mut canvas, fonts, data, y);
    y += SUMMARY_H + 22.0;

    if data.total_count() == 0 {
        draw_empty_showcase(&mut canvas, fonts, &palette, y);
        y += 180.0 + 18.0;
    } else {
        // 3. 共鸣者限定服饰（无裁切全幅左淡出画册卡）
        if !data.role_skins.is_empty() {
            draw_section_header(
                &mut canvas,
                fonts,
                y,
                "共鸣者服饰",
                data.role_skins.len(),
                Color::from_hex(0xC98D1E),
            );
            y += SECTION_HEADER_H;
            y = draw_role_skins_grid(&mut canvas, fonts, &palette, &data.role_skins, y);
            y += SECTION_GAP;
        }

        // 4. 武器涂装 / 翱翔与滑翔 / 终端外观 / 角色饰品（4 列白瓷展台）
        for section in tile_sections(data) {
            if section.items.is_empty() {
                continue;
            }
            draw_section_header(
                &mut canvas,
                fonts,
                y,
                section.title,
                section.items.len(),
                section.accent,
            );
            y += SECTION_HEADER_H;
            y = draw_exhibit_tiles_grid(&mut canvas, fonts, &palette, section.items, y);
            y += SECTION_GAP;
        }
    }

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, y + 2.0, CONTENT_W);

    Ok(canvas)
}

/// 渲染外观典藏卡并按宿主输出配置编码。
pub(crate) fn render_skin_card_with_output(
    data: &SkinCardData,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_skin_card_canvas(data)?;
    encode_canvas(canvas, output)
}

struct TileSection<'a> {
    title: &'a str,
    accent: Color,
    items: &'a [ExhibitTileView],
}

fn tile_sections(data: &SkinCardData) -> [TileSection<'_>; 4] {
    [
        TileSection {
            title: "翱翔与滑翔",
            accent: Color::from_hex(0x168A82),
            items: &data.equip_skins,
        },
        TileSection {
            title: "武器涂装",
            accent: Color::from_hex(0x7E52BE),
            items: &data.weapon_skins,
        },
        TileSection {
            title: "角色饰品",
            accent: Color::from_hex(0xC98D1E),
            items: &data.decorations,
        },
        TileSection {
            title: "终端外观",
            accent: Color::from_hex(0x3B7EC4),
            items: &data.calabash_skins,
        },
    ]
}

/// 顶部曜石黑金「外观典藏馆」概览横幅。
fn draw_summary_strip(canvas: &mut Canvas, fonts: &FontBook, data: &SkinCardData, y: f32) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, SUMMARY_H);
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 1.5, rect.y + 4.5, rect.width, rect.height),
        Radius::uniform(20.0),
        Color::rgba(16, 20, 30, 28),
    );
    let bg = LinearGradient::horizontal(
        rect.x,
        rect.right(),
        Color::from_hex(0x252C3D),
        Color::from_hex(0x151A25),
    );
    canvas.fill_linear_gradient(rect, Radius::uniform(20.0), &bg);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(20.0),
        Stroke::new(1.3, Color::rgba(222, 186, 102, 165)),
    );

    // 左侧馆藏标题与总数摘要
    draw_diamond(
        canvas,
        rect.x + 28.0,
        rect.y + 30.0,
        5.5,
        Color::from_hex(0xF5D57E),
    );
    canvas.draw_text_fast(
        fonts,
        "外观典藏馆",
        rect.x + 44.0,
        rect.y + 30.0,
        &TextStyle::new(22.0, Color::from_hex(0xFCE29A))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter),
    );
    let summary_sub = format!(
        "共收录 {} 件限定外观  ·  含 5★ 典藏 {} 件",
        data.total_count(),
        data.five_star_count()
    );
    canvas.draw_text_fast(
        fonts,
        &summary_sub,
        rect.x + 44.0,
        rect.y + 60.0,
        &TextStyle::new(14.0, Color::from_hex(0xA4AEBF))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    // 右侧 5 项精简分类计数器
    let stats = [
        ("服饰", data.role_skins.len(), true),
        ("飞翼", data.equip_skins.len(), false),
        ("武器", data.weapon_skins.len(), false),
        ("饰品", data.decorations.len(), false),
        ("终端", data.calabash_skins.len(), false),
    ];
    let slot_w = 96.0;
    let start_x = rect.right() - 22.0 - slot_w * stats.len() as f32;

    for (idx, (label, count, highlight)) in stats.into_iter().enumerate() {
        let sx = start_x + idx as f32 * slot_w;
        if idx > 0 {
            canvas.stroke_line(
                Point::new(sx, rect.y + 22.0),
                Point::new(sx, rect.bottom() - 22.0),
                Stroke::new(1.0, Color::rgba(214, 186, 120, 56)),
            );
        }
        let cx = sx + slot_w * 0.5;
        let num_color = if count == 0 {
            Color::from_hex(0x636D80)
        } else if highlight {
            Color::from_hex(0xFCE29A)
        } else {
            Color::WHITE
        };
        canvas.draw_text_fast(
            fonts,
            &count.to_string(),
            cx,
            rect.y + 32.0,
            &TextStyle::new(27.0, num_color)
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
        canvas.draw_text_fast(
            fonts,
            label,
            cx,
            rect.y + 62.0,
            &TextStyle::new(13.0, Color::from_hex(0x9BA5B8))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::Center),
        );
    }
}

/// 分区标题行（左侧竖金条 + 标题 + 数量轻胶囊 + 渐隐细金线）。
fn draw_section_header(
    canvas: &mut Canvas,
    fonts: &FontBook,
    y: f32,
    title: &str,
    count: usize,
    accent: Color,
) {
    let cy = y + 18.0;
    let bar = Rect::new(MARGIN_X, cy - 11.0, 4.5, 22.0);
    canvas.fill_rounded_rect(bar, Radius::uniform(2.2), accent);

    let title_style = TextStyle::new(22.0, Color::from_hex(0x1A2130))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(fonts, title, MARGIN_X + 15.0, cy, &title_style);
    let tw = fonts.measure_fast(title, &title_style).width;

    let count_str = format!("{count} 件");
    let count_style = TextStyle::new(13.5, accent)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let cw = fonts.measure_fast(&count_str, &count_style).width + 20.0;
    let crect = Rect::new(MARGIN_X + 28.0 + tw, cy - 13.0, cw, 26.0);
    canvas.fill_rounded_rect(crect, Radius::uniform(13.0), accent.with_opacity(0.12));
    canvas.draw_text_fast(
        fonts,
        &count_str,
        crect.x + crect.width * 0.5,
        cy,
        &count_style,
    );

    let line_x0 = crect.right() + 14.0;
    let line_x1 = MARGIN_X + CONTENT_W;
    if line_x0 + 24.0 < line_x1 {
        let grad = LinearGradient::horizontal(
            line_x0,
            line_x1,
            Color::rgba(206, 186, 146, 132),
            Color::rgba(206, 186, 146, 16),
        );
        canvas.fill_linear_gradient(
            Rect::new(line_x0, cy - 0.6, line_x1 - line_x0, 1.2),
            Radius::ZERO,
            &grad,
        );
    }
}

/// 共鸣者服饰画册区（1 件时使用 1020×262 旗舰横幅，2 件及以上使用 2 列 500×238 奢华画册卡）。
fn draw_role_skins_grid(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    skins: &[RoleSkinView],
    y: f32,
) -> f32 {
    if skins.len() == 1 {
        let rect = Rect::new(MARGIN_X, y, CONTENT_W, ROLE_HERO_H);
        draw_single_role_couture_card(canvas, fonts, palette, &skins[0], rect, true);
        return y + ROLE_HERO_H;
    }

    for (idx, skin) in skins.iter().enumerate() {
        let col = idx % 2;
        let row = idx / 2;
        let x = MARGIN_X + col as f32 * (ROLE_COL_W + ROLE_GAP);
        let cy = y + row as f32 * (ROLE_CARD_H + ROLE_GAP);
        let rect = Rect::new(x, cy, ROLE_COL_W, ROLE_CARD_H);
        draw_single_role_couture_card(canvas, fonts, palette, skin, rect, false);
    }
    let rows = skins.len().div_ceil(2) as f32;
    y + rows * ROLE_CARD_H + (rows - 1.0) * ROLE_GAP
}

/// 绘制单张共鸣者服饰奢华画册卡（完整保留官方 1029×720 左淡出立绘，绝不暴力裁剪）。
fn draw_single_role_couture_card(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    skin: &RoleSkinView,
    rect: Rect,
    is_hero: bool,
) {
    let radius = 20.0;
    let accent = skin.tier.accent();

    // 柔和中心光源投影
    draw_card_shadow(canvas, rect, radius);

    // 离屏合成单张圆角画册，确保右侧全幅原画精准贴合圆角边界不溢出
    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    if let Ok(mut card) = Canvas::new(cw, ch, Color::WHITE) {
        let local = Rect::new(0.0, 0.0, cw as f32, ch as f32);
        let (bg_l, bg_r) = match skin.tier {
            SkinTier::Gold => (Color::from_hex(0xFFFFFF), Color::from_hex(0xFAF3E1)),
            SkinTier::Purple => (Color::from_hex(0xFFFFFF), Color::from_hex(0xF6F1FC)),
            SkinTier::Blue => (Color::from_hex(0xFFFFFF), Color::from_hex(0xF2F7FC)),
        };
        let fill = LinearGradient::horizontal(0.0, cw as f32, bg_l, bg_r);
        card.fill_linear_gradient(local, Radius::ZERO, &fill);

        // 右侧无裁切贴合官方 1029×720 透明左淡出立绘（按卡片高度等比缩放，完整保留人物构图）
        if let Some(art) = &skin.artwork {
            let target_h = ch;
            let aspect = art.width() as f32 / art.height().max(1) as f32;
            let target_w = (target_h as f32 * aspect).round().max(1.0) as u32;
            if let Ok(resized) =
                art.resize_fit(target_w, target_h, FitMode::Contain, ResizeFilter::Lanczos3)
            {
                let ax = cw as i32 - resized.width() as i32;
                let ay = (ch as i32 - resized.height() as i32) / 2;
                card.paste(&resized, ax, ay);
            }
        }

        // 左侧柔和白瓷保护羽化，确保无论未来哪件新皮肤立绘偏左，文字区都清晰锐利
        let feather_w = if is_hero { 360.0 } else { 228.0 };
        let feather = LinearGradient::new(Point::new(0.0, 0.0), Point::new(feather_w, 0.0))
            .stop(0.0, Color::rgba(255, 255, 255, 248))
            .stop(0.62, Color::rgba(255, 255, 255, 215))
            .stop(1.0, Color::rgba(255, 255, 255, 0));
        card.fill_linear_gradient(
            Rect::new(0.0, 0.0, feather_w, ch as f32),
            Radius::ZERO,
            &feather,
        );

        // 左侧高定排版信息区
        let tx = if is_hero { 36.0 } else { 24.0 };
        let badge_text = format!("{}  {}", skin.tier.stars(), skin.quality_name);
        let (badge_fg, badge_bg, badge_border) = match skin.tier {
            SkinTier::Gold => (
                Color::from_hex(0xFCE29A),
                Color::from_hex(0x201B14),
                Color::from_hex(0xD6A43C),
            ),
            SkinTier::Purple => (
                Color::from_hex(0x743EB5),
                Color::rgba(136, 86, 196, 26),
                Color::rgba(136, 86, 196, 95),
            ),
            SkinTier::Blue => (
                Color::from_hex(0x2B6CB0),
                Color::rgba(59, 126, 196, 24),
                Color::rgba(59, 126, 196, 90),
            ),
        };
        let bstyle = TextStyle::new(13.0, badge_fg)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let bw = fonts.measure_fast(&badge_text, &bstyle).width + 22.0;
        let brect = Rect::new(tx, 26.0, bw, 28.0);
        card.fill_rounded_rect(brect, Radius::uniform(14.0), badge_bg);
        card.stroke_rounded_rect(brect, Radius::uniform(14.0), Stroke::new(0.9, badge_border));
        card.draw_text_fast(
            fonts,
            &badge_text,
            brect.x + brect.width * 0.5,
            brect.y + brect.height * 0.5,
            &bstyle,
        );

        let name_size = if is_hero { 36.0 } else { 30.0 };
        card.draw_text_fast(
            fonts,
            &skin.skin_name,
            tx,
            if is_hero { 104.0 } else { 96.0 },
            &TextStyle::new(name_size, Color::from_hex(0x181F2D))
                .weight(FontWeight::Bold)
                .max_width(if is_hero { 360.0 } else { 215.0 })
                .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                .anchor(TextAnchor::LeftCenter),
        );

        let role_line = format!("{}  ·  共鸣者限定服饰", skin.role_name);
        card.draw_text_fast(
            fonts,
            &role_line,
            tx,
            if is_hero { 146.0 } else { 134.0 },
            &TextStyle::new(16.0, Color::from_hex(0x5B6578))
                .weight(FontWeight::SemiBold)
                .max_width(if is_hero { 360.0 } else { 215.0 })
                .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                .anchor(TextAnchor::LeftCenter),
        );

        // 底部轻奢细金装饰条 + 已典藏标记
        let foot_y = ch as f32 - 34.0;
        card.fill_rounded_rect(
            Rect::new(tx, foot_y - 1.5, 30.0, 3.0),
            Radius::uniform(1.5),
            accent,
        );
        card.draw_text_fast(
            fonts,
            "已典藏",
            tx + 40.0,
            foot_y,
            &TextStyle::new(13.5, accent)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );

        card.round_corners(Radius::uniform(radius));
        let card_img = card.into_image();
        canvas.paste(&card_img, rect.x.round() as i32, rect.y.round() as i32);
    } else {
        let fill = LinearGradient::vertical(rect.y, rect.bottom(), Color::WHITE, palette.card_bg);
        canvas.fill_linear_gradient(rect, Radius::uniform(radius), &fill);
    }

    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(radius),
        Stroke::new(1.3, accent.with_opacity(0.45)),
    );
}

/// 4 列白瓷展台网格（武器涂装 / 翱翔与滑翔 / 终端外观 / 角色饰品）。
fn draw_exhibit_tiles_grid(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    items: &[ExhibitTileView],
    y: f32,
) -> f32 {
    for (idx, item) in items.iter().enumerate() {
        let col = idx % TILE_COLS;
        let row = idx / TILE_COLS;
        let x = MARGIN_X + col as f32 * (TILE_W + TILE_GAP);
        let cy = y + row as f32 * (TILE_H + TILE_GAP);
        let rect = Rect::new(x, cy, TILE_W, TILE_H);
        draw_single_exhibit_tile(canvas, fonts, palette, item, rect);
    }
    let rows = items.len().div_ceil(TILE_COLS) as f32;
    y + rows * TILE_H + (rows - 1.0) * TILE_GAP
}

/// 单张白瓷展台卡（柔光品质舞台 + 居中透明原图 + 左上类别/归属胶囊 + 右上星标 + 纯白铭牌）。
fn draw_single_exhibit_tile(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    item: &ExhibitTileView,
    rect: Rect,
) {
    let radius = 18.0;
    let accent = item.tier.accent();
    let (stage_top, stage_bot) = item.tier.stage_gradient();

    draw_card_shadow(canvas, rect, radius);

    let tw = rect.width.round() as u32;
    let th = rect.height.round() as u32;
    if let Ok(mut tile) = Canvas::new(tw, th, Color::WHITE) {
        // 上部柔光展台区
        let stage = Rect::new(0.0, 0.0, tw as f32, TILE_STAGE_H);
        let stage_grad = LinearGradient::vertical(0.0, TILE_STAGE_H, stage_top, stage_bot);
        tile.fill_linear_gradient(stage, Radius::ZERO, &stage_grad);

        // 展台中央柔色调光盘（提升浅白/水晶质感武器与饰品的轮廓对比度）+ 避让顶栏标签与星标的安全区
        let disc_color = match item.tier {
            SkinTier::Gold => Color::rgba(201, 141, 30, 22),
            SkinTier::Purple => Color::rgba(136, 86, 196, 22),
            SkinTier::Blue => Color::rgba(59, 126, 196, 32),
        };
        let icon_zone_top = 32.0_f32;
        let icon_zone_h = TILE_STAGE_H - icon_zone_top - 6.0;
        let icon_cy = icon_zone_top + icon_zone_h * 0.5;
        tile.fill_circle(tw as f32 * 0.5, icon_cy, 44.0, disc_color);
        if let Some(ic) = &item.icon
            && let Ok(resized) = ic.resize_fit(94, 94, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            let ix = ((tw as f32 - resized.width() as f32) * 0.5).round() as i32;
            let iy = (icon_cy - resized.height() as f32 * 0.5).round() as i32;
            tile.paste(&resized, ix, iy);
        }

        // 左上角轻量类别 / 专属角色胶囊
        if let Some((tag_text, tag_fg, tag_bg)) = &item.tag {
            let tstyle = TextStyle::new(12.0, *tag_fg)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center);
            let pw = (fonts.measure_fast(tag_text, &tstyle).width + 16.0).min(108.0);
            let prect = Rect::new(10.0, 10.0, pw, 22.0);
            tile.fill_rounded_rect(prect, Radius::uniform(11.0), *tag_bg);
            tile.stroke_rounded_rect(
                prect,
                Radius::uniform(11.0),
                Stroke::new(0.8, tag_fg.with_opacity(0.24)),
            );
            tile.draw_text_fast(
                fonts,
                tag_text,
                prect.x + prect.width * 0.5,
                prect.y + prect.height * 0.5,
                &tstyle
                    .max_width(pw - 10.0)
                    .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
            );
        }

        // 右上角克制品质星标
        tile.draw_text_fast(
            fonts,
            item.tier.stars(),
            tw as f32 - 11.0,
            21.0,
            &TextStyle::new(11.5, accent)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightCenter),
        );

        // 展台与白瓷铭牌之间的品质鎏金细线
        let line_grad = LinearGradient::horizontal(
            0.0,
            tw as f32,
            accent.with_opacity(0.25),
            accent.with_opacity(0.85),
        );
        tile.fill_linear_gradient(
            Rect::new(0.0, TILE_STAGE_H, tw as f32, 2.5),
            Radius::ZERO,
            &line_grad,
        );

        // 下部纯白铭牌区
        let plate_cy = TILE_STAGE_H + (th as f32 - TILE_STAGE_H) * 0.5 + 1.0;
        let name_size = if item.name.chars().count() >= 10 {
            15.0
        } else {
            16.5
        };
        tile.draw_text_fast(
            fonts,
            &item.name,
            tw as f32 * 0.5,
            plate_cy,
            &TextStyle::new(name_size, Color::from_hex(0x1B2230))
                .weight(FontWeight::Bold)
                .max_width(tw as f32 - 22.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                .anchor(TextAnchor::Center),
        );

        tile.round_corners(Radius::uniform(radius));
        let tile_img = tile.into_image();
        canvas.paste(&tile_img, rect.x.round() as i32, rect.y.round() as i32);
    } else {
        let fill = LinearGradient::vertical(rect.y, rect.bottom(), Color::WHITE, palette.card_bg);
        canvas.fill_linear_gradient(rect, Radius::uniform(radius), &fill);
    }

    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(radius),
        Stroke::new(1.1, accent.with_opacity(0.32)),
    );
}

/// 当账号暂无任何限定外观时的优雅空态卡片。
fn draw_empty_showcase(canvas: &mut Canvas, fonts: &FontBook, palette: &ElementPalette, y: f32) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, 180.0);
    draw_card_shadow(canvas, rect, 20.0);
    let fill = LinearGradient::vertical(rect.y, rect.bottom(), Color::WHITE, palette.card_bg);
    canvas.fill_linear_gradient(rect, Radius::uniform(20.0), &fill);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(20.0),
        Stroke::new(1.2, palette.border_gold),
    );
    let cx = rect.x + rect.width * 0.5;
    canvas.draw_text_fast(
        fonts,
        "当前尚未收录限定服饰、涂装、飞翼、终端或角色饰品",
        cx,
        rect.y + 76.0,
        &TextStyle::new(20.0, Color::from_hex(0x475062))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
    canvas.draw_text_fast(
        fonts,
        "（共鸣者默认初始服饰已自动折叠，获得活动或商城限定外观后将在此自动呈现）",
        cx,
        rect.y + 114.0,
        &TextStyle::new(14.5, Color::from_hex(0x848E9F))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
}

fn draw_card_shadow(canvas: &mut Canvas, rect: Rect, radius: f32) {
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
}

fn clean_name(raw: Option<&str>, fallback: &str) -> String {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .to_owned()
}

fn lookup_icon(url: Option<&str>, images: &BTreeMap<String, Image>) -> Option<Image> {
    url.map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|u| images.get(u).cloned())
}

/// 从 `skinOwners` 推断饰品的归属角色标签（如「漂泊者」「爱弥斯」「绯雪」）。
fn resolve_decoration_owner(
    owners: &[u32],
    by_skin: &BTreeMap<u64, String>,
    by_role: &BTreeMap<u32, String>,
) -> Option<String> {
    if owners.is_empty() {
        return None;
    }
    let mut names = Vec::new();
    let mut has_rover = false;
    for &owner_id in owners {
        let role_id = owner_id % 10_000;
        if ROVER_ROLE_IDS.contains(&role_id) {
            has_rover = true;
            continue;
        }
        if let Some(name) = by_skin
            .get(&(owner_id as u64))
            .or_else(|| by_role.get(&role_id))
            && !names.contains(name)
        {
            names.push(name.clone());
        }
    }
    if has_rover && names.is_empty() {
        Some("漂泊者".to_owned())
    } else if names.len() == 1 && !has_rover {
        Some(names.remove(0))
    } else if !names.is_empty() {
        Some(format!("{} 等", names[0]))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn renders_empty_skin_card_without_panic() {
        let info = KuroSkinInfo {
            role_skins: Some(Vec::new()),
            weapon_skins: Some(Vec::new()),
            calabash_skins: Some(Vec::new()),
            equip_skins: Some(Vec::new()),
            role_decorations: Some(Vec::new()),
            show_to_guest: Some(true),
            additional_fields: BTreeMap::new(),
        };
        let profile = OverviewPlayerProfile {
            nickname: Some("千秋".into()),
            union_level: Some(80),
            world_level: Some(8),
        };
        let data = build_skin_card_data(
            "102308639",
            &info,
            Some(&profile),
            false,
            None,
            &BTreeMap::new(),
        );
        let rgba = render_skin_card_rgba(&data).expect("渲染空外观卡失败");
        assert_eq!(rgba.width(), CANVAS_WIDTH);
        assert!(rgba.height() > 400);
    }

    #[tokio::test]
    #[ignore = "手工预览：拉取真机皮肤官图并渲染新版白瓷外观典藏卡至制品目录"]
    async fn preview_live_skin_card() {
        let artifact_dir = Path::new(
            "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f",
        );
        let raw_json = std::fs::read_to_string(artifact_dir.join("scratch/skin_live_sample.json"))
            .expect("读取 skin_live_sample.json 失败");
        let val: serde_json::Value = serde_json::from_str(&raw_json).expect("解析 JSON 失败");
        let info = KuroSkinInfo::from_value(val).expect("构造 KuroSkinInfo 失败");

        let cache_dir = artifact_dir.join("scratch/skin_cache");
        let _ = std::fs::create_dir_all(&cache_dir);
        let urls = collect_skin_asset_urls(&info);
        let client = reqwest::Client::builder()
            .user_agent("Mozilla/5.0")
            .build()
            .expect("构造 HTTP 客户端失败");

        let mut images = BTreeMap::new();
        for url in &urls {
            let digest = Sha256::digest(url.as_bytes());
            let mut hex = String::with_capacity(32);
            for b in &digest[..16] {
                use std::fmt::Write;
                let _ = write!(&mut hex, "{b:02x}");
            }
            let path = cache_dir.join(format!("{hex}.png"));
            let bytes = if path.exists() {
                std::fs::read(&path).ok()
            } else {
                match client.get(url).send().await {
                    Ok(resp) => resp.bytes().await.ok().map(|b| {
                        let _ = std::fs::write(&path, &b);
                        b.to_vec()
                    }),
                    Err(_) => None,
                }
            };
            if let Some(bytes) = bytes
                && let Ok(img) = Image::decode(&bytes)
            {
                images.insert(url.clone(), img);
            }
        }

        let avatar =
            std::fs::read(artifact_dir.join(".user_uploaded/media_1798306993572_f6524114.jpg"))
                .ok()
                .and_then(|bytes| Image::decode(&bytes).ok());

        let profile = OverviewPlayerProfile {
            nickname: Some("千秋".into()),
            union_level: Some(80),
            world_level: Some(8),
        };
        let data = build_skin_card_data("102308639", &info, Some(&profile), false, avatar, &images);
        let rgba = render_skin_card_rgba(&data).expect("渲染外观典藏卡失败");
        eprintln!("外观典藏卡尺寸: {}x{}", rgba.width(), rgba.height());
        rgba.save(artifact_dir.join("wuwann_skin_preview.png"))
            .expect("保存外观预览失败");
    }
}
