//! WuWaNN 新版矢量卡片共享视觉主题、白调轻奢三色色板与通用组件。
//!
//! 严格遵循「三色原则 / 60-30-10 配色规范」：
//! - 60% 中性珍珠白与纯白卡片（无青绿/杂色偏染，不与玩家自定义立绘冲突）
//! - 30% 曜石炭黑与中性石墨灰（高对比正文、深色珐琅徽章底托与结构刻度）
//! - 10% 鸣潮鎏金（双暴高亮、核心评级、精致边框与星轨点缀）
//!
//! 全部 UI 装饰与统一 `nuono` 品牌页脚均由 `nuono-canvas` 与内联矢量 SVG 绘制，零旧切图依赖。

use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
};

use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, SvgIcon, TextAnchor, TextContext, TextMetrics, TextOverflow, TextStyle,
};
use nuono_plugin::help::NUONO_BRAND_WORDMARK_SVG;

/// MiSans 三字重主字库（覆盖 GB2312、Big5 常用繁体、JIS 常用日文汉字、全量假名、鸣潮专有名词与基础标点符号，约 11,080 字/字重）。
const MISANS_DEMIBOLD_BYTES: &[u8] = include_bytes!("../../assets/fonts/MiSans-Demibold.ttf");
const MISANS_SEMIBOLD_BYTES: &[u8] = include_bytes!("../../assets/fonts/MiSans-Semibold.ttf");
const MISANS_BOLD_BYTES: &[u8] = include_bytes!("../../assets/fonts/MiSans-Bold.ttf");

/// MiSans GB18030 扩展字库（Semibold 字重，补齐 GB18030-2022 全量汉字、CJK Ext-A/Ext-B 与二三级繁日汉字，约 18,491 字）。
const MISANS_SUPPLEMENT_BYTES: &[u8] = include_bytes!("../../assets/fonts/MiSans-Supplement.ttf");

/// 昵称装饰符号与日文补充字库（SIL OFL Noto 系列裁剪，补齐 `・`/`〜`、半角片假名、爱心/星芒/花草/音符/序号等常见昵称符号，约 197 KB）。
const WUWA_SYMBOLS_BYTES: &[u8] = include_bytes!("../../assets/fonts/WuWa-Symbols.ttf");

/// 裁剪版 Saira 数字与拉丁专用字库（SIL OFL 开源，三档字重合计约 39 KB，用于数值与指标排版）。
const SAIRA_MEDIUM_BYTES: &[u8] = include_bytes!("../../assets/fonts/Saira-Medium.ttf");
const SAIRA_SEMIBOLD_BYTES: &[u8] = include_bytes!("../../assets/fonts/Saira-SemiBold.ttf");
const SAIRA_BOLD_BYTES: &[u8] = include_bytes!("../../assets/fonts/Saira-Bold.ttf");

/// 新版卡片统一数字与拉丁字族名（中文与混排正文继续使用默认 MiSans）。
pub(crate) const NUM_FONT_FAMILY: &str = "Saira";

/// 官方鸣潮标志（纯白透明通道剪影，渲染时按深浅主题实时着染）。
const WUWA_OFFICIAL_LOGO_BYTES: &[u8] = include_bytes!("../../assets/brand/wuwa_logo.png");

/// 角色面板专用无圆角无缝丝绸波纹灰度底纹（仅在硬盘缓存未命中时按需解码着染，零常驻内存）。
const SILK_BACKDROP_BYTES: &[u8] = include_bytes!("../../assets/panel_ui/silk_backdrop.png");

/// 缓存解码后的官方鸣潮标志，避免每次出图重复 PNG 解码。
static WUWA_OFFICIAL_LOGO: LazyLock<Option<Image>> =
    LazyLock::new(|| Image::decode(WUWA_OFFICIAL_LOGO_BYTES).ok());

/// 全插件新版卡片共用字体库：统一加载 MiSans（三字重主字库 + GB18030 扩展字库）、昵称符号补充与 Saira（数字与拉丁标识）。
static WUWANN_FONTS: LazyLock<FontBook> = LazyLock::new(|| {
    let mut fonts = FontBook::new();
    fonts.load_bytes(MISANS_DEMIBOLD_BYTES);
    fonts.load_bytes(MISANS_SEMIBOLD_BYTES);
    fonts.load_bytes(MISANS_BOLD_BYTES);
    fonts.load_bytes(MISANS_SUPPLEMENT_BYTES);
    fonts.load_bytes(WUWA_SYMBOLS_BYTES);
    fonts.load_bytes(SAIRA_MEDIUM_BYTES);
    fonts.load_bytes(SAIRA_SEMIBOLD_BYTES);
    fonts.load_bytes(SAIRA_BOLD_BYTES);
    fonts.set_default_family("MiSans");
    fonts
});

/// 返回缓存解码后的官方鸣潮标志引用。
#[must_use]
pub(crate) fn wuwa_official_logo() -> Option<&'static Image> {
    WUWA_OFFICIAL_LOGO.as_ref()
}

/// 跨卡片共用的内置官方图标（浮金波纹 / 铸潮波纹 / 深塔纹章 / 海墟纹章 / 深塔星标），
/// 进程内仅嵌入并解码一次，供统计、日历、帮助、深塔与体力卡统一复用。
#[must_use]
pub(crate) fn radiant_tide_icon() -> Option<&'static Image> {
    static ICON: LazyLock<Option<Image>> = LazyLock::new(|| {
        Image::decode(include_bytes!("../../assets/period/radiant_tide.png")).ok()
    });
    ICON.as_ref()
}

#[must_use]
pub(crate) fn forging_tide_icon() -> Option<&'static Image> {
    static ICON: LazyLock<Option<Image>> = LazyLock::new(|| {
        Image::decode(include_bytes!("../../assets/period/forging_tide.png")).ok()
    });
    ICON.as_ref()
}

#[must_use]
pub(crate) fn tower_emblem_icon() -> Option<&'static Image> {
    static ICON: LazyLock<Option<Image>> =
        LazyLock::new(|| Image::decode(include_bytes!("../../assets/calendar/tower.png")).ok());
    ICON.as_ref()
}

#[must_use]
pub(crate) fn shenhai_emblem_icon() -> Option<&'static Image> {
    static ICON: LazyLock<Option<Image>> =
        LazyLock::new(|| Image::decode(include_bytes!("../../assets/calendar/shenhai.png")).ok());
    ICON.as_ref()
}

#[must_use]
pub(crate) fn tower_star_icon() -> Option<&'static Image> {
    static ICON: LazyLock<Option<Image>> =
        LazyLock::new(|| Image::decode(include_bytes!("../../assets/daily/tower_star.png")).ok());
    ICON.as_ref()
}

/// 返回新版卡片共用的字体库引用。
#[must_use]
pub(crate) fn wuwann_font_book() -> &'static FontBook {
    &WUWANN_FONTS
}

/// 线程内常驻的 `TextContext` 缓存：避免每张画布或每次测量重复解析内置字体库，
/// 并跨画布复用高频汉字与数字的 `SwashCache` 光栅化字形；每累计一定调用次数清空一次字形缓存以限制常驻内存。
const TEXT_CACHE_RESET_INTERVAL: u32 = 8_192;

thread_local! {
    static WUWANN_TEXT_CTX: RefCell<(TextContext, u32)> = RefCell::new((
        wuwann_font_book().create_context(),
        0,
    ));
}

/// 在当前线程复用的 `TextContext` 中执行排版或绘制闭包。
pub(crate) fn with_text_context<R>(f: impl FnOnce(&mut TextContext) -> R) -> R {
    WUWANN_TEXT_CTX.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            guard.1 = guard.1.wrapping_add(1);
            if guard.1.is_multiple_of(TEXT_CACHE_RESET_INTERVAL) {
                guard.0.clear_glyph_cache();
            }
            f(&mut guard.0)
        } else {
            let mut fallback = wuwann_font_book().create_context();
            f(&mut fallback)
        }
    })
}

/// 使用线程复用的 `TextContext` 测量默认字库文本尺寸（消除 `FontBook::measure` 每次重建 `FontSystem` 的巨大开销）。
#[must_use]
pub(crate) fn measure_text(text: &str, style: &TextStyle) -> TextMetrics {
    with_text_context(|ctx| ctx.measure(text, style))
}

/// 当传入字库为默认字库时走线程复用 `TextContext`，自定义字库回落普通测量。
#[must_use]
pub(crate) fn measure_text_with(fonts: &FontBook, text: &str, style: &TextStyle) -> TextMetrics {
    if std::ptr::eq(fonts, wuwann_font_book()) {
        measure_text(text, style)
    } else {
        fonts.measure(text, style)
    }
}

/// 使用线程复用 `TextContext` 在画布上绘制默认字库文字。
pub(crate) fn draw_text_cached(
    canvas: &mut Canvas,
    text: &str,
    x: f32,
    y: f32,
    style: &TextStyle,
) -> TextMetrics {
    with_text_context(|ctx| canvas.draw_text_with_context(ctx, text, x, y, style))
}

/// 当传入字库为默认字库时走线程复用 `TextContext` 绘制，自定义字库回落普通绘制。
pub(crate) fn draw_text_with(
    canvas: &mut Canvas,
    fonts: &FontBook,
    text: &str,
    x: f32,
    y: f32,
    style: &TextStyle,
) -> TextMetrics {
    if std::ptr::eq(fonts, wuwann_font_book()) {
        draw_text_cached(canvas, text, x, y, style)
    } else {
        canvas.draw_text(fonts, text, x, y, style)
    }
}

/// 为 `Canvas` 扩展自动复用线程 `TextContext` 的快速绘制方法，替代直接调用 `Canvas::draw_text`。
pub(crate) trait FastCanvasText {
    fn draw_text_fast(
        &mut self,
        fonts: &FontBook,
        text: &str,
        x: f32,
        y: f32,
        style: &TextStyle,
    ) -> TextMetrics;
}

impl FastCanvasText for Canvas {
    fn draw_text_fast(
        &mut self,
        fonts: &FontBook,
        text: &str,
        x: f32,
        y: f32,
        style: &TextStyle,
    ) -> TextMetrics {
        draw_text_with(self, fonts, text, x, y, style)
    }
}

/// 为 `FontBook` 扩展自动复用线程 `TextContext` 的快速测宽方法，替代直接调用 `FontBook::measure`。
pub(crate) trait FastFontMeasure {
    fn measure_fast(&self, text: &str, style: &TextStyle) -> TextMetrics;
}

impl FastFontMeasure for FontBook {
    fn measure_fast(&self, text: &str, style: &TextStyle) -> TextMetrics {
        measure_text_with(self, text, style)
    }
}

/// 返回按目标宽高缓存光栅化后的 `nuono` 品牌字标，避免每张图重复解析 SVG。
pub(crate) fn cached_nuono_wordmark(width: u32, height: u32) -> Option<SvgIcon> {
    static CACHE: LazyLock<Mutex<HashMap<(u32, u32), SvgIcon>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    if let Some(hit) = CACHE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&(width, height))
        .cloned()
    {
        return Some(hit);
    }
    let icon = SvgIcon::from_bytes(NUONO_BRAND_WORDMARK_SVG, width, height).ok()?;
    let mut guard = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if guard.len() < 16 {
        guard.insert((width, height), icon.clone());
    }
    Some(icon)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct WuwaLogoKey {
    width: u32,
    height: u32,
    rgba: [u8; 4],
}

/// 返回按 `(宽, 高, 颜色)` 缓存的官方鸣潮标志，省去每张图重复 `Lanczos3` 缩放与着染。
pub(crate) fn cached_wuwa_logo(width: u32, height: u32, color: Color) -> Option<Image> {
    static CACHE: LazyLock<Mutex<HashMap<WuwaLogoKey, Image>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let key = WuwaLogoKey {
        width,
        height,
        rgba: [color.r, color.g, color.b, color.a],
    };
    if let Some(hit) = CACHE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&key)
        .cloned()
    {
        return Some(hit);
    }
    let logo = WUWA_OFFICIAL_LOGO.as_ref()?;
    let resized = logo
        .resize_fit(width, height, FitMode::Contain, ResizeFilter::Lanczos3)
        .ok()?;
    let tinted = tint_alpha_mask(&resized, color)?;
    let mut guard = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if guard.len() < 24 {
        guard.insert(key, tinted.clone());
    }
    Some(tinted)
}

/// 预烘焙的九宫格（9-slice）柔和阴影切片：仅在首次用到某圆角与样式时用 SIMD `libblur` 烘焙一张小图，
/// 后续绘制任意宽高卡片的柔和投影仅做 4 角位图直贴 + 4 边一维快拷贝扩展，彻底消灭每卡片 `<feGaussianBlur>` SVG 与双线性重采样开销。
pub(crate) struct NineSliceShadow {
    pad: u32,
    corner: u32,
    tl: Image,
    tr: Image,
    bl: Image,
    br: Image,
    top_col: Vec<[u8; 4]>,
    bottom_col: Vec<[u8; 4]>,
    left_row: Vec<u8>,
    right_row: Vec<u8>,
    center_color: Color,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ShadowSpec {
    pub radius_px: u32,
    pub pad_px: u32,
    pub umbra_blur: u32,
    pub penumbra_blur: u32,
    pub color: (u8, u8, u8),
    pub umbra_alpha: u8,
    pub penumbra_alpha: u8,
}

fn expand_horizontal_strip(col: &[[u8; 4]], width: u32) -> Option<Image> {
    let h = col.len() as u32;
    let w = width as usize;
    if w == 0 || h == 0 {
        return None;
    }
    let mut buf = vec![0u8; w * col.len() * 4];
    for (y, &px) in col.iter().enumerate() {
        if px[3] == 0 {
            continue;
        }
        let row = &mut buf[y * w * 4..(y + 1) * w * 4];
        row.as_chunks_mut::<4>().0.fill(px);
    }
    Image::from_premultiplied_rgba8(width, h, buf).ok()
}

fn expand_vertical_strip(row: &[u8], corner: u32, height: u32) -> Option<Image> {
    let h = height as usize;
    let stride = corner as usize * 4;
    if h == 0 || stride == 0 || row.len() != stride {
        return None;
    }
    let mut buf = vec![0u8; stride * h];
    for dst in buf.chunks_exact_mut(stride) {
        dst.copy_from_slice(row);
    }
    Image::from_premultiplied_rgba8(corner, height, buf).ok()
}

impl NineSliceShadow {
    fn bake(spec: ShadowSpec) -> Option<Self> {
        let pad = spec.pad_px.max(4);
        let r = spec.radius_px.clamp(2, 96);
        let corner = pad + r;
        let mid = 16_u32;
        let tw = corner * 2 + mid;
        let th = corner * 2 + mid;
        let rect = Rect::new(
            pad as f32,
            pad as f32,
            (tw - pad * 2) as f32,
            (th - pad * 2) as f32,
        );
        let rad = Radius::uniform(r as f32);
        let (cr, cg, cb) = spec.color;

        let mut sheet = Canvas::transparent(tw, th).ok()?;
        sheet.fill_rounded_rect(rect, rad, Color::rgba(cr, cg, cb, spec.umbra_alpha));
        if spec.umbra_blur > 0 {
            let _ = sheet.blur(spec.umbra_blur);
        }

        if spec.penumbra_alpha > 0 {
            let mut pen = Canvas::transparent(tw, th).ok()?;
            pen.fill_rounded_rect(rect, rad, Color::rgba(cr, cg, cb, spec.penumbra_alpha));
            if spec.penumbra_blur > 0 {
                let _ = pen.blur(spec.penumbra_blur);
            }
            sheet.paste(&pen.into_image(), 0, 0);
        }

        let center_color =
            sheet
                .pixel(tw / 2, th / 2)
                .unwrap_or(Color::rgba(cr, cg, cb, spec.umbra_alpha));
        let img = sheet.into_image();
        let bytes = img.as_premultiplied_rgba8();
        let stride = tw as usize * 4;
        let mid_x = (corner + mid / 2) as usize;
        let mid_y = (corner + mid / 2) as usize;

        // 提取水平中轴处的单列垂直衰减与垂直中轴处的单行水平衰减，运行期按一维拷贝瞬间展开。
        let mut top_col = Vec::with_capacity(corner as usize);
        let mut bottom_col = Vec::with_capacity(corner as usize);
        for y in 0..corner as usize {
            let ti = y * stride + mid_x * 4;
            top_col.push([bytes[ti], bytes[ti + 1], bytes[ti + 2], bytes[ti + 3]]);
            let bi = (corner as usize + mid as usize + y) * stride + mid_x * 4;
            bottom_col.push([bytes[bi], bytes[bi + 1], bytes[bi + 2], bytes[bi + 3]]);
        }
        let left_start = mid_y * stride;
        let left_row = bytes[left_start..left_start + corner as usize * 4].to_vec();
        let right_start = mid_y * stride + (corner as usize + mid as usize) * 4;
        let right_row = bytes[right_start..right_start + corner as usize * 4].to_vec();

        Some(Self {
            pad,
            corner,
            tl: img.crop(0, 0, corner, corner).ok()?,
            tr: img.crop(corner + mid, 0, corner, corner).ok()?,
            bl: img.crop(0, corner + mid, corner, corner).ok()?,
            br: img.crop(corner + mid, corner + mid, corner, corner).ok()?,
            top_col,
            bottom_col,
            left_row,
            right_row,
            center_color,
        })
    }

    /// 绘制完整九宫格投影（适用于半透明玻璃容器，包含中心底影）。
    pub(crate) fn draw(&self, canvas: &mut Canvas, rect: Rect, shift_x: f32, shift_y: f32) {
        self.draw_inner(canvas, rect, shift_x, shift_y, true);
    }

    /// 绘制外环九宫格投影（跳过后续会被不透明白底卡片完全遮盖的中心区域，大幅减少无效像素混合）。
    pub(crate) fn draw_opaque_overlay(
        &self,
        canvas: &mut Canvas,
        rect: Rect,
        shift_x: f32,
        shift_y: f32,
    ) {
        self.draw_inner(canvas, rect, shift_x, shift_y, false);
    }

    fn draw_inner(
        &self,
        canvas: &mut Canvas,
        rect: Rect,
        shift_x: f32,
        shift_y: f32,
        fill_center: bool,
    ) {
        let pad = self.pad as i32;
        let corner = self.corner;
        let ox = (rect.x + shift_x).round() as i32 - pad;
        let oy = (rect.y + shift_y).round() as i32 - pad;
        let sw = (rect.width.round().max(1.0) as u32).saturating_add(self.pad * 2);
        let sh = (rect.height.round().max(1.0) as u32).saturating_add(self.pad * 2);

        if sw < corner * 2 || sh < corner * 2 {
            // 极小矩形按四象限分别贴合四个圆角切片，避免单角拉伸产生直角硬切黑边。
            let cw_left = (sw / 2).max(1);
            let cw_right = sw.saturating_sub(cw_left).max(1);
            let ch_top = (sh / 2).max(1);
            let ch_bot = sh.saturating_sub(ch_top).max(1);
            if let Ok(tl) = self
                .tl
                .resize_exact(cw_left, ch_top, ResizeFilter::Bilinear)
            {
                canvas.paste(&tl, ox, oy);
            }
            if let Ok(tr) = self
                .tr
                .resize_exact(cw_right, ch_top, ResizeFilter::Bilinear)
            {
                canvas.paste(&tr, ox + cw_left as i32, oy);
            }
            if let Ok(bl) = self
                .bl
                .resize_exact(cw_left, ch_bot, ResizeFilter::Bilinear)
            {
                canvas.paste(&bl, ox, oy + ch_top as i32);
            }
            if let Ok(br) = self
                .br
                .resize_exact(cw_right, ch_bot, ResizeFilter::Bilinear)
            {
                canvas.paste(&br, ox + cw_left as i32, oy + ch_top as i32);
            }
            return;
        }

        let inner_w = sw - corner * 2;
        let inner_h = sh - corner * 2;
        let c = corner as i32;
        let right_x = ox + c + inner_w as i32;
        let bot_y = oy + c + inner_h as i32;

        // 4 个预烘焙圆角投影切片直接零分配贴图（兼容标准胶囊 inner_w == 0 或 inner_h == 0）
        canvas.paste(&self.tl, ox, oy);
        canvas.paste(&self.tr, right_x, oy);
        canvas.paste(&self.bl, ox, bot_y);
        canvas.paste(&self.br, right_x, bot_y);

        // 4 条直线边缘按一维渐变快拷贝展开，彻底免去 2D 双线性滤波计算
        if inner_w > 0 {
            if let Some(t) = expand_horizontal_strip(&self.top_col, inner_w) {
                canvas.paste(&t, ox + c, oy);
            }
            if let Some(b) = expand_horizontal_strip(&self.bottom_col, inner_w) {
                canvas.paste(&b, ox + c, bot_y);
            }
        }
        if inner_h > 0 {
            if let Some(l) = expand_vertical_strip(&self.left_row, corner, inner_h) {
                canvas.paste(&l, ox, oy + c);
            }
            if let Some(r) = expand_vertical_strip(&self.right_row, corner, inner_h) {
                canvas.paste(&r, right_x, oy + c);
            }
        }
        if fill_center && inner_w > 0 && inner_h > 0 && self.center_color.a > 0 {
            canvas.fill_rect(
                Rect::new(
                    (ox + c) as f32,
                    (oy + c) as f32,
                    inner_w as f32,
                    inner_h as f32,
                ),
                self.center_color,
            );
        }
    }
}

/// 读取或按需烘焙指定参数的九宫格阴影（进程内全局缓存复用）。
pub(crate) fn cached_nine_slice_shadow(spec: ShadowSpec) -> Option<Arc<NineSliceShadow>> {
    static CACHE: LazyLock<Mutex<HashMap<ShadowSpec, Arc<NineSliceShadow>>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    if let Some(hit) = CACHE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&spec)
        .cloned()
    {
        return Some(hit);
    }
    let baked = Arc::new(NineSliceShadow::bake(spec)?);
    let mut guard = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if guard.len() < 48 {
        guard.insert(spec, baked.clone());
    }
    Some(baked)
}

/// 白调轻奢三色配色方案（珍珠白 + 曜石黑灰 + 鸣潮鎏金），统一克制且不抢角色立绘风头。
#[derive(Debug, Clone, Copy)]
pub(crate) struct ElementPalette {
    /// 属性中文名。
    pub name: &'static str,
    /// 画布顶部微暖珍珠白底色。
    pub bg_top: Color,
    /// 画布中部纯中性浅灰白底色。
    pub bg_mid: Color,
    /// 画布底部微暖象牙白底色。
    pub bg_bottom: Color,
    /// 背景极淡香槟金氛围光十六进制颜色（用于 SVG 径向渐变）。
    pub glow_hex: &'static str,
    /// 次级中性银雾氛围光十六进制颜色。
    pub glow_secondary_hex: &'static str,
    /// 技能次级轨道中性银灰十六进制颜色。
    pub accent_hex: &'static str,
    /// 主卡片纯白填充。
    pub card_bg: Color,
    /// 卡片内嵌中性浅灰底色（主词条带、交替行、弱化区块）。
    pub card_inset_bg: Color,
    /// 纯中性深曜石珐琅徽章底色（承托官方白色技能/共鸣链/声骸图标，无青绿偏色）。
    pub medallion_bg: Color,
    /// 深炭灰图标槽位渐变底色（承托武器与声骸全彩立绘，避免浅色主体在白底发虚）。
    pub slot_dark_top: Color,
    pub slot_dark_bottom: Color,
    /// 克制的中性石板灰强调色（用于常规属性小图标、常规伤害条，避免引入第四种杂色）。
    pub accent: Color,
    /// 淡香槟金轻底（用于国际服区服胶囊等轻标签）。
    pub accent_soft: Color,
    /// 温润香槟金（用于结构细线、星标与次级金标）。
    pub gold: Color,
    /// 高对比鎏金色（用于白底暴击行、高分、S/SS 评级，保证清晰可读）。
    pub gold_bright: Color,
    /// 卡片细金边框。
    pub border_gold: Color,
    /// 常规卡片极淡中性灰描边。
    pub border_subtle: Color,
    /// 主正文深曜石黑色。
    pub text_primary: Color,
    /// 次级正文深石墨灰。
    pub text_secondary: Color,
    /// 弱化说明浅岩灰。
    pub text_muted: Color,
}

impl ElementPalette {
    /// 按游戏内 `attribute_id` 返回统一白金黑三色方案与对应属性中文名（供常规浅色卡片使用）。
    #[must_use]
    pub(crate) const fn for_attribute(attribute_id: u32) -> Self {
        let name = match attribute_id {
            1 => "冷凝",
            2 => "热熔",
            3 => "导电",
            4 => "气动",
            5 => "衍射",
            6 => "湮灭",
            _ => "物理",
        };
        Self {
            name,
            bg_top: Color::from_hex(0xF7F7F5),
            bg_mid: Color::from_hex(0xF2F3F5),
            bg_bottom: Color::from_hex(0xF6F6F4),
            glow_hex: "#D6B472",
            glow_secondary_hex: "#C8CDD4",
            accent_hex: "#9DA6B0",
            card_bg: Color::rgba(255, 255, 255, 250),
            card_inset_bg: Color::from_hex(0xF4F5F7),
            medallion_bg: Color::from_hex(0x1D2127),
            slot_dark_top: Color::from_hex(0x282D35),
            slot_dark_bottom: Color::from_hex(0x171B20),
            accent: Color::from_hex(0x4E5763),
            accent_soft: Color::rgba(186, 145, 71, 24),
            gold: Color::from_hex(0xBA9147),
            gold_bright: Color::from_hex(0x9E6F1E),
            border_gold: Color::rgba(186, 145, 71, 122),
            border_subtle: Color::rgba(24, 28, 33, 24),
            text_primary: Color::from_hex(0x181C21),
            text_secondary: Color::from_hex(0x474E57),
            text_muted: Color::from_hex(0x828A94),
        }
    }

    /// 按角色属性图标主色动态派生「属性丝绸暗纹底 + 温润象牙宣纸卡」角色面板色板。
    #[must_use]
    pub(crate) fn for_character_panel(attribute_id: u32) -> Self {
        let mut palette = Self::for_attribute(attribute_id);
        let silk = element_silk_tone(attribute_id);
        // 底色与阴影基准直接取自对应属性图标派生的丝绸暗纹色阶。
        palette.bg_top = silk.highlight;
        palette.bg_mid = silk.mid;
        palette.bg_bottom = silk.trough;
        palette.glow_hex = "#DEC082";
        palette.accent_hex = "#B7AEA4";
        // 温润象牙宣纸卡面，柔化纯白刺眼感并兼容全部六种属性丝绸底色。
        palette.card_bg = Color::rgba(250, 245, 238, 248);
        palette.card_inset_bg = Color::rgba(241, 234, 224, 238);
        // 珐琅圆章与图标深槽轻度融入 14% 对应属性色相，与背景浑然一体同时稳托白色/亮色图标。
        palette.medallion_bg = mix_rgb(Color::from_hex(0x1C1E22), silk.trough, 0.22);
        palette.slot_dark_top = mix_rgb(Color::from_hex(0x2A2D33), silk.mid, 0.22);
        palette.slot_dark_bottom = mix_rgb(Color::from_hex(0x15171B), silk.trough, 0.24);
        palette.accent = mix_rgb(Color::from_hex(0x525760), silk.mid, 0.34);
        palette.gold = Color::from_hex(0xC29242);
        palette.gold_bright = Color::from_hex(0xA46E1B);
        palette.border_gold = Color::rgba(218, 178, 104, 176);
        palette.border_subtle = Color::rgba(218, 178, 104, 92);
        palette.text_primary = Color::from_hex(0x201D1A);
        palette.text_secondary = Color::from_hex(0x544D46);
        palette.text_muted = Color::from_hex(0x847B72);
        palette
    }

    /// 暗透 Apple Liquid Glass 液态玻璃色板：保留属性丝绸暗纹底，把大面积白色块替换为高通透液态玻璃卡，
    /// 彻底消除夜间刺眼感，同时让属性丝绸暗纹、镜面折射边与鎏金徽章自然透光呼应。
    #[must_use]
    pub(crate) fn for_character_panel_liquid_glass(attribute_id: u32) -> Self {
        let mut palette = Self::for_character_panel(attribute_id);
        let silk = element_silk_tone(attribute_id);
        // 厚实高通透液态玻璃底膜（融入 26% 属性暗色，约 61% 不透明度呈现饱满玻璃体积感同时透出丝绸水波）
        let glass_rgb = mix_rgb(Color::rgb(10, 14, 20), silk.trough, 0.26);
        palette.card_bg = Color::rgba(glass_rgb.r, glass_rgb.g, glass_rgb.b, 156);
        palette.card_inset_bg = Color::rgba(255, 255, 255, 18);
        palette.medallion_bg = mix_rgb(Color::from_hex(0x13181F), silk.trough, 0.34);
        palette.slot_dark_top = mix_rgb(Color::from_hex(0x242B35), silk.mid, 0.26);
        palette.slot_dark_bottom = mix_rgb(Color::from_hex(0x10141A), silk.trough, 0.30);
        palette.accent = mix_rgb(Color::from_hex(0x9BAAC0), silk.highlight, 0.36);
        palette.accent_soft = Color::rgba(244, 210, 134, 34);
        palette.gold = Color::from_hex(0xE8C272);
        palette.gold_bright = Color::from_hex(0xFFE296);
        palette.border_gold = Color::rgba(244, 210, 134, 152);
        palette.border_subtle = Color::rgba(255, 255, 255, 62);
        palette.text_primary = Color::from_hex(0xF8FAFF);
        palette.text_secondary = Color::rgba(228, 235, 246, 230);
        palette.text_muted = Color::rgba(186, 198, 214, 192);
        palette
    }

    /// 当前色板是否为暗透液态玻璃/深色卡片模式。
    #[must_use]
    pub(crate) const fn is_dark(&self) -> bool {
        self.card_bg.r < 96 && self.card_bg.g < 96 && self.card_bg.b < 96
    }
}

/// 属性丝绸底纹的三段色彩（波谷深色 / 主丝绸色 / 波峰高光色）。
#[derive(Debug, Clone, Copy)]
pub(crate) struct ElementSilkTone {
    pub trough: Color,
    pub mid: Color,
    pub highlight: Color,
    #[cfg_attr(not(test), allow(dead_code))]
    pub icon_color: Color,
}

fn mix_rgb(base: Color, tint: Color, ratio: f32) -> Color {
    let t = ratio.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    Color::rgb(
        (f32::from(base.r) * inv + f32::from(tint.r) * t).round() as u8,
        (f32::from(base.g) * inv + f32::from(tint.g) * t).round() as u8,
        (f32::from(base.b) * inv + f32::from(tint.b) * t).round() as u8,
    )
}

fn rgb_to_hsl(color: Color) -> (f32, f32, f32) {
    let r = f32::from(color.r) / 255.0;
    let g = f32::from(color.g) / 255.0;
    let b = f32::from(color.b) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    let d = max - min;
    if d < 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if (max - r).abs() < 1e-6 {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() < 1e-6 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h /= 6.0;
    (h.rem_euclid(1.0), s, l)
}

fn hsl_to_rgb_f32(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    if s < 1e-6 {
        return (l, l, l);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue_to_channel = |mut t: f32| -> f32 {
        t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    (
        hue_to_channel(h + 1.0 / 3.0),
        hue_to_channel(h),
        hue_to_channel(h - 1.0 / 3.0),
    )
}

fn hsl_to_color(h: f32, s: f32, l: f32) -> Color {
    let (r, g, b) = hsl_to_rgb_f32(h, s, l);
    Color::rgb(
        (r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (b.clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

/// 从官方彩色属性图标中直接采样平均主色（还原预乘像素，仅保留 24 字节六属性缓存）。
fn sample_icon_dominant_color(img: &Image) -> Color {
    let bytes = img.as_premultiplied_rgba8();
    let mut sum_r = 0.0_f64;
    let mut sum_g = 0.0_f64;
    let mut sum_b = 0.0_f64;
    let mut weight_sum = 0.0_f64;
    for px in bytes.as_chunks::<4>().0 {
        let a = px[3];
        if a < 180 {
            continue;
        }
        let af = f64::from(a) / 255.0;
        let r = (f64::from(px[0]) / af).clamp(0.0, 255.0);
        let g = (f64::from(px[1]) / af).clamp(0.0, 255.0);
        let b = (f64::from(px[2]) / af).clamp(0.0, 255.0);
        sum_r += r * af;
        sum_g += g * af;
        sum_b += b * af;
        weight_sum += af;
    }
    if weight_sum <= 1.0 {
        return Color::from_hex(0x6D737C);
    }
    Color::rgb(
        (sum_r / weight_sum).round().clamp(0.0, 255.0) as u8,
        (sum_g / weight_sum).round().clamp(0.0, 255.0) as u8,
        (sum_b / weight_sum).round().clamp(0.0, 255.0) as u8,
    )
}

/// 读取从 `assets/elements/{1..6}.png` 实时采样的属性图标主色。
#[must_use]
pub(crate) fn element_icon_dominant_color(attribute_id: u32) -> Color {
    static ICON_COLORS: LazyLock<[Color; 6]> = LazyLock::new(|| {
        [
            ELEMENT_BADGES
                .glacio
                .as_ref()
                .map_or(Color::from_hex(0x3498E8), sample_icon_dominant_color),
            ELEMENT_BADGES
                .fusion
                .as_ref()
                .map_or(Color::from_hex(0xEB564A), sample_icon_dominant_color),
            ELEMENT_BADGES
                .electro
                .as_ref()
                .map_or(Color::from_hex(0xB04EE0), sample_icon_dominant_color),
            ELEMENT_BADGES
                .aero
                .as_ref()
                .map_or(Color::from_hex(0x1CBA8A), sample_icon_dominant_color),
            ELEMENT_BADGES
                .spectro
                .as_ref()
                .map_or(Color::from_hex(0xE2A818), sample_icon_dominant_color),
            ELEMENT_BADGES
                .havoc
                .as_ref()
                .map_or(Color::from_hex(0xB82EA8), sample_icon_dominant_color),
        ]
    });
    match attribute_id {
        1..=6 => ICON_COLORS[(attribute_id - 1) as usize],
        _ => Color::from_hex(0x767E8A),
    }
}

/// 按属性图标原色严格锁定色相，并用 BT.709 感知亮度均衡算法派生高雅不刺眼的丝绸底纹三段色阶。
#[must_use]
pub(crate) fn element_silk_tone(attribute_id: u32) -> ElementSilkTone {
    let icon_color = element_icon_dominant_color(attribute_id);
    if !(1..=6).contains(&attribute_id) {
        return ElementSilkTone {
            trough: Color::from_hex(0x363A42),
            mid: Color::from_hex(0x464B55),
            highlight: Color::from_hex(0x575D69),
            icon_color,
        };
    }

    let (h, s, _) = rgb_to_hsl(icon_color);
    let hue_deg = h * 360.0;
    // 金黄/琥珀色相（如衍射）压暗到低亮度时容易发暗发绿，适度提高饱和度与亮度以保持温润鎏金琥珀质感。
    let is_gold_hue = (30.0..=65.0).contains(&hue_deg);
    let s_silk = if is_gold_hue {
        (s * 0.72).clamp(0.48, 0.64)
    } else {
        (s * 0.64).clamp(0.38, 0.52)
    };
    let target_y = if is_gold_hue { 0.42_f32 } else { 0.32_f32 };
    let mut lo = 0.16_f32;
    let mut hi = 0.68_f32;
    for _ in 0..20 {
        let mid_l = (lo + hi) * 0.5;
        let (r, g, b) = hsl_to_rgb_f32(h, s_silk, mid_l);
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        if y < target_y {
            lo = mid_l;
        } else {
            hi = mid_l;
        }
    }
    let l_mid = (lo + hi) * 0.5;
    ElementSilkTone {
        trough: hsl_to_color(h, (s_silk * 1.06).min(0.58), (l_mid * 0.84).max(0.10)),
        mid: hsl_to_color(h, s_silk, l_mid),
        highlight: hsl_to_color(h, (s_silk * 0.94).max(0.30), (l_mid * 1.16).min(0.72)),
        icon_color,
    }
}

/// 生成并硬盘缓存指定属性与尺寸的无外框暗调影棚丝绸波纹底图（零常驻内存）。
fn cached_element_silk_background(width: u32, height: u32, attribute_id: u32) -> Option<Image> {
    if u64::from(width) * u64::from(height) > 6_000_000 {
        return None;
    }
    let tone = element_silk_tone(attribute_id);
    let key = format!(
        "v2dark:{width}x{height}:attr{attribute_id}:{:02x}{:02x}{:02x}-{:02x}{:02x}{:02x}-{:02x}{:02x}{:02x}",
        tone.trough.r,
        tone.trough.g,
        tone.trough.b,
        tone.mid.r,
        tone.mid.g,
        tone.mid.b,
        tone.highlight.r,
        tone.highlight.g,
        tone.highlight.b,
    );
    crate::render::disk_cache::get_or_bake_template_image("panel_silk_bg", &key, || {
        bake_element_silk_background(width, height, tone).ok()
    })
}

fn bake_element_silk_background(
    width: u32,
    height: u32,
    tone: ElementSilkTone,
) -> anyhow::Result<Image> {
    let base_gray = Image::decode(SILK_BACKDROP_BYTES)?;
    let src_w = base_gray.width().max(1);
    let src_h = base_gray.height().max(1);
    let scaled_h = ((u64::from(src_h) * u64::from(width) + u64::from(src_w) / 2) / u64::from(src_w))
        .max(1) as u32;
    let scaled = base_gray.resize_exact(width, scaled_h, ResizeFilter::Lanczos3)?;

    // 按当前属性三段丝绸色阶将灰度波纹直接着染为全不透明预乘 RGBA8 瓦片（彻底杜绝透明圆角与接缝白线）。
    let scaled_bytes = scaled.as_premultiplied_rgba8();
    let mut tinted = vec![0u8; scaled_bytes.len()];
    for (dst, src) in tinted
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(scaled_bytes.as_chunks::<4>().0.iter())
    {
        let g = f32::from(src[0]) * (1.0 / 255.0);
        let (r, gg, b) = if g < 0.5 {
            let t = g * 2.0;
            let inv = 1.0 - t;
            (
                f32::from(tone.trough.r) * inv + f32::from(tone.mid.r) * t,
                f32::from(tone.trough.g) * inv + f32::from(tone.mid.g) * t,
                f32::from(tone.trough.b) * inv + f32::from(tone.mid.b) * t,
            )
        } else {
            let t = (g - 0.5) * 2.0;
            let inv = 1.0 - t;
            (
                f32::from(tone.mid.r) * inv + f32::from(tone.highlight.r) * t,
                f32::from(tone.mid.g) * inv + f32::from(tone.highlight.g) * t,
                f32::from(tone.mid.b) * inv + f32::from(tone.highlight.b) * t,
            )
        };
        dst[0] = r.round().clamp(0.0, 255.0) as u8;
        dst[1] = gg.round().clamp(0.0, 255.0) as u8;
        dst[2] = b.round().clamp(0.0, 255.0) as u8;
        dst[3] = 255;
    }
    let tile_normal = Image::from_premultiplied_rgba8(width, scaled_h, tinted)?;

    // 上下镜像接续，让丝绸细浪自然连续、无任何水平断层。
    let tile_flipped = if height > scaled_h {
        let src = tile_normal.as_premultiplied_rgba8();
        let stride = width as usize * 4;
        let mut rev = Vec::with_capacity(src.len());
        for row in src.chunks_exact(stride).rev() {
            rev.extend_from_slice(row);
        }
        Image::from_premultiplied_rgba8(width, scaled_h, rev).ok()
    } else {
        None
    };

    let mut canvas = Canvas::new(width, height, tone.mid)?;
    let mut y = 0_i32;
    let mut use_flipped = false;
    while (y as u32) < height {
        let tile = if use_flipped {
            tile_flipped.as_ref().unwrap_or(&tile_normal)
        } else {
            &tile_normal
        };
        canvas.paste(tile, 0, y);
        y = y.saturating_add(scaled_h as i32);
        use_flipped = !use_flipped;
    }

    let w = width as f32;
    let h = height as f32;
    let shade = mix_rgb(Color::rgb(5, 7, 11), tone.trough, 0.30);

    // 暗透液态玻璃无边框影棚暗角：压暗四周边缘与底端，突出中央立绘与厚切玻璃悬浮层次。
    let top_vignette =
        LinearGradient::vertical(0.0, 260.0, shade.with_alpha(118), shade.with_alpha(0));
    canvas.fill_linear_gradient(Rect::new(0.0, 0.0, w, 260.0), Radius::ZERO, &top_vignette);

    let bot_h = 460.0_f32.min(h * 0.35);
    let bot_vignette = LinearGradient::vertical(
        (h - bot_h).max(0.0),
        h,
        shade.with_alpha(0),
        shade.with_alpha(148),
    );
    canvas.fill_linear_gradient(
        Rect::new(0.0, (h - bot_h).max(0.0), w, bot_h),
        Radius::ZERO,
        &bot_vignette,
    );

    let side_w = 180.0_f32.min(w * 0.2);
    let left_v = LinearGradient::horizontal(0.0, side_w, shade.with_alpha(96), shade.with_alpha(0));
    canvas.fill_linear_gradient(Rect::new(0.0, 0.0, side_w, h), Radius::ZERO, &left_v);
    let right_v =
        LinearGradient::horizontal(w - side_w, w, shade.with_alpha(0), shade.with_alpha(96));
    canvas.fill_linear_gradient(
        Rect::new(w - side_w, 0.0, side_w, h),
        Radius::ZERO,
        &right_v,
    );

    // 柔和属性中心聚光氛围，让丝绸暗纹在立绘与共鸣星环区呈现轻盈呼吸感。
    let hi_hex = format!(
        "#{:02X}{:02X}{:02X}",
        tone.highlight.r, tone.highlight.g, tone.highlight.b
    );
    let studio_svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="{width}" height="{height}">
  <defs>
    <radialGradient id="s1" cx="32%" cy="16%" r="38%">
      <stop offset="0%" stop-color="{hi_hex}" stop-opacity="0.30"/>
      <stop offset="55%" stop-color="{hi_hex}" stop-opacity="0.08"/>
      <stop offset="100%" stop-color="{hi_hex}" stop-opacity="0"/>
    </radialGradient>
    <radialGradient id="s2" cx="76%" cy="32%" r="34%">
      <stop offset="0%" stop-color="#FFE4A4" stop-opacity="0.10"/>
      <stop offset="60%" stop-color="{hi_hex}" stop-opacity="0.04"/>
      <stop offset="100%" stop-color="{hi_hex}" stop-opacity="0"/>
    </radialGradient>
    <radialGradient id="s3" cx="50%" cy="66%" r="36%">
      <stop offset="0%" stop-color="{hi_hex}" stop-opacity="0.22"/>
      <stop offset="65%" stop-color="{hi_hex}" stop-opacity="0.05"/>
      <stop offset="100%" stop-color="{hi_hex}" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect width="{width}" height="{height}" fill="url(#s1)"/>
  <rect width="{width}" height="{height}" fill="url(#s2)"/>
  <rect width="{width}" height="{height}" fill="url(#s3)"/>
</svg>"##
    );
    if let Ok(glow) = SvgIcon::from_viewbox_padded(studio_svg.as_bytes(), width, height, 0.0) {
        canvas.paste_svg(&glow, 0, 0);
    }

    Ok(canvas.into_image())
}

/// 创建暗透液态玻璃专用无外框影棚光感属性丝绸画布（命中硬盘 `.rawimg` 底板缓存后零解码直出）。
pub(crate) fn new_element_silk_canvas_dark(
    width: u32,
    height: u32,
    attribute_id: u32,
) -> anyhow::Result<Canvas> {
    if let Some(baked) = cached_element_silk_background(width, height, attribute_id) {
        return Ok(Canvas::from_image(baked));
    }
    let tone = element_silk_tone(attribute_id);
    Ok(Canvas::from_image(bake_element_silk_background(
        width, height, tone,
    )?))
}

/// 在厚切液态玻璃卡片内部绘制微内陷暗蚀刻玻璃槽，形成「外凸厚玻璃 + 内凹数据槽」双层触觉层次。
pub(crate) fn draw_recessed_glass_well(canvas: &mut Canvas, rect: Rect, radius: f32) {
    let r = radius.min(rect.width * 0.5).min(rect.height * 0.5);
    let fill = LinearGradient::vertical(
        rect.y,
        rect.y + rect.height,
        Color::rgba(4, 8, 13, 108),
        Color::rgba(8, 14, 21, 76),
    );
    canvas.fill_linear_gradient(rect, Radius::uniform(r), &fill);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(r),
        Stroke::new(1.0, Color::rgba(255, 255, 255, 28)),
    );
    // 顶部极细暗影边增强内凹景深
    let top_inset = LinearGradient::vertical(
        rect.y + 1.0,
        rect.y + 9.0,
        Color::rgba(0, 0, 0, 56),
        Color::rgba(0, 0, 0, 0),
    );
    canvas.fill_linear_gradient(
        Rect::new(rect.x + 1.0, rect.y + 1.0, (rect.width - 2.0).max(1.0), 8.0),
        Radius::new(r.max(1.0) - 1.0, r.max(1.0) - 1.0, 0.0, 0.0),
        &top_inset,
    );
}

/// 顶栏极简胶囊玩家信息。
#[derive(Debug, Clone)]
pub(crate) struct PlayerCapsuleInfo {
    /// 玩家昵称。
    pub nickname: String,
    /// 游戏 UID。
    pub uid: String,
    /// 可选区服标签（例如国际服的 `亚服` / `美服`，国服通常留空）。
    pub region_badge: Option<String>,
    /// 联觉等级（无数据时为 `None`）。
    pub union_level: Option<u32>,
    /// 索拉等级 / 世界等级（无数据时为 `None`）。
    pub world_level: Option<u32>,
    /// 玩家头像原图（可选，缺失时回退为首字圆章）。
    pub avatar: Option<Image>,
}

/// 官方属性与副词条小图标类型（内置 96×96 鸣潮官方原图，渲染时按需着染）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum StatGlyph {
    Hp,
    Atk,
    Def,
    EnergyRegen,
    TuneEfficiency,
    CritRate,
    CritDmg,
    GlacioDmg,
    FusionDmg,
    ElectroDmg,
    AeroDmg,
    SpectroDmg,
    HavocDmg,
    PhysicalDmg,
    ElementDmg,
    Healing,
    BasicDmg,
    HeavyDmg,
    SkillDmg,
    LiberationDmg,
    Star,
}

/// 预烘焙珍珠白底图用的 1/4 分辨率柔和径向光晕层（按配色全局缓存，消除每张图全画布 SVG 光栅化）。
fn cached_atmospheric_glow(glow_hex: &str, secondary_hex: &str) -> Option<Image> {
    static CACHE: LazyLock<Mutex<HashMap<(String, String), Image>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let key = (glow_hex.to_owned(), secondary_hex.to_owned());
    if let Some(hit) = CACHE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&key)
        .cloned()
    {
        return Some(hit);
    }
    let (bw, bh) = (360_u32, 640_u32);
    let glow_svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {bw} {bh}" width="{bw}" height="{bh}">
  <defs>
    <radialGradient id="g1" cx="22%" cy="10%" r="34%">
      <stop offset="0%" stop-color="{glow_hex}" stop-opacity="0.14"/>
      <stop offset="56%" stop-color="{glow_hex}" stop-opacity="0.04"/>
      <stop offset="100%" stop-color="{glow_hex}" stop-opacity="0"/>
    </radialGradient>
    <radialGradient id="g2" cx="88%" cy="13%" r="30%">
      <stop offset="0%" stop-color="#D9B77A" stop-opacity="0.16"/>
      <stop offset="100%" stop-color="#D9B77A" stop-opacity="0"/>
    </radialGradient>
    <radialGradient id="g3" cx="50%" cy="68%" r="38%">
      <stop offset="0%" stop-color="{secondary_hex}" stop-opacity="0.22"/>
      <stop offset="65%" stop-color="{secondary_hex}" stop-opacity="0.05"/>
      <stop offset="100%" stop-color="{secondary_hex}" stop-opacity="0"/>
    </radialGradient>
    <radialGradient id="g4" cx="16%" cy="94%" r="28%">
      <stop offset="0%" stop-color="{glow_hex}" stop-opacity="0.11"/>
      <stop offset="100%" stop-color="{glow_hex}" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect width="{bw}" height="{bh}" fill="url(#g1)"/>
  <rect width="{bw}" height="{bh}" fill="url(#g2)"/>
  <rect width="{bw}" height="{bh}" fill="url(#g3)"/>
  <rect width="{bw}" height="{bh}" fill="url(#g4)"/>
</svg>"##,
    );
    let baked = SvgIcon::from_viewbox_padded(glow_svg.as_bytes(), bw, bh, 0.0)
        .ok()?
        .into_image();
    let mut guard = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if guard.len() < 16 {
        guard.insert(key, baked.clone());
    }
    Some(baked)
}

/// 渲染并落盘缓存整张珍珠白氛围底图（含背景渐变、柔光层、双香槟金星环、外框与四角菱形）。
/// 同尺寸高频画布命中硬盘 `.rawimg` 缓存后直接零解码载入，进程常驻内存为零。
fn cached_atmospheric_background(
    width: u32,
    height: u32,
    palette: &ElementPalette,
) -> Option<Image> {
    if u64::from(width) * u64::from(height) > 6_000_000 {
        return None;
    }
    let key = format!(
        "{width}x{height}:{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}-{}-{}",
        palette.bg_top.r,
        palette.bg_top.g,
        palette.bg_top.b,
        palette.bg_top.a,
        palette.bg_mid.r,
        palette.bg_mid.g,
        palette.bg_mid.b,
        palette.bg_mid.a,
        palette.bg_bottom.r,
        palette.bg_bottom.g,
        palette.bg_bottom.b,
        palette.bg_bottom.a,
        palette.glow_hex,
        palette.glow_secondary_hex,
    );
    crate::render::disk_cache::get_or_bake_template_image("bg-v2", &key, || {
        let mut bg_canvas = Canvas::new(width, height, palette.bg_bottom).ok()?;
        draw_atmospheric_background_uncached(&mut bg_canvas, palette);
        Some(bg_canvas.into_image())
    })
}

/// 直接以预烘焙珍珠白氛围底图创建画布（零空白画布初始化与零全画幅混合）。
pub(crate) fn new_atmospheric_canvas(
    width: u32,
    height: u32,
    palette: &ElementPalette,
) -> anyhow::Result<Canvas> {
    if let Some(baked) = cached_atmospheric_background(width, height, palette) {
        return Ok(Canvas::from_image(baked));
    }
    let mut canvas = Canvas::new(width, height, palette.bg_bottom)?;
    draw_atmospheric_background_uncached(&mut canvas, palette);
    Ok(canvas)
}

/// 绘制整张卡片的珍珠白底图、轻盈属性粉彩光晕与极细香槟金外框（优先复用尺寸级整板缓存）。
pub(crate) fn draw_atmospheric_background(canvas: &mut Canvas, palette: &ElementPalette) {
    if let Some(baked) = cached_atmospheric_background(canvas.width(), canvas.height(), palette) {
        canvas.paste(&baked, 0, 0);
        return;
    }
    draw_atmospheric_background_uncached(canvas, palette);
}

fn draw_atmospheric_background_uncached(canvas: &mut Canvas, palette: &ElementPalette) {
    let w = canvas.width() as f32;
    let h = canvas.height() as f32;

    let bg = LinearGradient::new(Point::new(0.0, 0.0), Point::new(w * 0.25, h))
        .stop(0.0, palette.bg_top)
        .stop(0.42, palette.bg_mid)
        .stop(1.0, palette.bg_bottom);
    canvas.fill_linear_gradient(Rect::new(0.0, 0.0, w, h), Radius::ZERO, &bg);

    // 复用预烘焙的低分辨率柔光叠加层（双线性放大视觉与全分辨率完全一致，计算量降至 1/16）。
    if let Some(glow) = cached_atmospheric_glow(palette.glow_hex, palette.glow_secondary_hex)
        && let Ok(scaled) =
            glow.resize_exact(canvas.width(), canvas.height(), ResizeFilter::Bilinear)
    {
        canvas.paste(&scaled, 0, 0);
    }

    // 两条极细香槟金装饰星环改用原生矢量描边，清晰锐利且零 SVG 开销（去掉最外层圆角框线，让画面通透延伸到边缘）。
    canvas.stroke_circle(
        w * 0.88,
        240.0,
        360.0,
        Stroke::new(1.2, Color::rgba(186, 145, 71, 24)),
    );
    canvas.stroke_circle(
        w * 0.50,
        h * 0.68,
        420.0,
        Stroke::new(1.2, Color::rgba(186, 145, 71, 18)),
    );
}

/// 绘制纯白浮层卡片容器（以画布中心为光源，按对象方位投射九宫格预烘焙柔和羽化阴影，贴合白调档案质感）。
pub(crate) fn draw_glass_panel(
    canvas: &mut Canvas,
    rect: Rect,
    radius: f32,
    palette: &ElementPalette,
    gold_border: bool,
) {
    // 以画布中心为发光源，计算当前 UI 对象相对光源的外扩方向，复用九宫格预烘焙柔和投影。
    let light_x = canvas.width() as f32 / 2.0;
    let light_y = canvas.height() as f32 / 2.0;
    let ocx = rect.x + rect.width / 2.0;
    let ocy = rect.y + rect.height / 2.0;
    let dx = ocx - light_x;
    let dy = ocy - light_y;
    let dist = dx.hypot(dy);
    let (ux, uy) = if dist > 1.0 {
        (dx / dist, dy / dist)
    } else {
        (0.0, 1.0)
    };
    let max_span = light_x.hypot(light_y).max(1.0);
    let factor = (dist / max_span).clamp(0.25, 1.0);
    let sx = ux * 7.5 * factor;
    let sy = uy * 7.5 * factor + 2.0;

    let is_dark_glass = palette.is_dark();
    let is_pure_white_card =
        palette.card_bg.r == 255 && palette.card_bg.g == 255 && palette.card_bg.b == 255;

    let spec = if is_dark_glass {
        let shadow_r = radius
            .min(rect.width * 0.5)
            .min(rect.height * 0.5)
            .round()
            .clamp(4.0, 96.0) as u32;
        ShadowSpec {
            radius_px: shadow_r,
            pad_px: 28,
            umbra_blur: 22,
            penumbra_blur: 7,
            color: (3, 7, 11),
            umbra_alpha: 106,
            penumbra_alpha: 54,
        }
    } else if !is_pure_white_card {
        // 温润象牙卡片在彩色丝绸底上投射同色相极深阴影，避免冷色系底图串出红影。
        let shadow_rgb = mix_rgb(Color::rgb(8, 10, 14), palette.bg_bottom, 0.30);
        ShadowSpec {
            radius_px: radius.round().clamp(4.0, 48.0) as u32,
            pad_px: 22,
            umbra_blur: 15,
            penumbra_blur: 5,
            color: (shadow_rgb.r, shadow_rgb.g, shadow_rgb.b),
            umbra_alpha: 44,
            penumbra_alpha: 24,
        }
    } else {
        ShadowSpec {
            radius_px: radius.round().clamp(4.0, 48.0) as u32,
            pad_px: 22,
            umbra_blur: 14,
            penumbra_blur: 5,
            color: (20, 24, 30),
            umbra_alpha: 22,
            penumbra_alpha: 14,
        }
    };
    // 暗透液态玻璃先采样纯净底图并生成折射玻璃面，再绘制底层投影，避免玻璃误把自身投影当作背景折射进来。
    let dark_glass_cache = if is_dark_glass {
        let r = if radius >= 24.0 {
            radius
        } else {
            (radius + 6.0).min(24.0)
        }
        .min(rect.width * 0.5)
        .min(rect.height * 0.5);
        let top_fill = Color::rgba(
            palette.card_bg.r.saturating_add(18),
            palette.card_bg.g.saturating_add(20),
            palette.card_bg.b.saturating_add(24),
            palette.card_bg.a.saturating_sub(32),
        );
        let bot_fill = Color::rgba(
            palette.card_bg.r.saturating_sub(2),
            palette.card_bg.g.saturating_sub(2),
            palette.card_bg.b.saturating_sub(1),
            palette.card_bg.a.saturating_add(20),
        );
        let refracted = bake_liquid_glass_refraction(canvas, rect, r, top_fill, bot_fill);
        Some((r, top_fill, bot_fill, refracted))
    } else {
        None
    };

    if let Some(shadow) = cached_nine_slice_shadow(spec) {
        // 暗透玻璃统一配合顶部俯角主光源向下投射柔和阴影，避免顶部胶囊阴影反向朝上或侧溢撞到右侧标志
        let (shadow_sx, shadow_sy) = if is_dark_glass { (0.0, 7.0) } else { (sx, sy) };
        shadow.draw_opaque_overlay(canvas, rect, shadow_sx, shadow_sy);
    }

    if let Some((r, top_fill, bot_fill, refracted)) = dark_glass_cache {
        // Apple iOS 26 Liquid Glass 厚实体积感五层光学折射：
        // 1. 圆角矩形精确 SDF 宽倒角透镜折射（边缘 22–32px 曲率弯曲 + RGB 色散 + 边缘聚光）；
        // 2. 饱满厚玻璃体渐变（上通透受光、下沉厚吸光）+ 悬浮深投影营造立体悬浮感；
        // 3. 顶部斜切湿润高光与偏心球面反光斑 + 底部暗色厚壁内阴影；
        // 4. 双层 3.4px 厚玻璃倒角描边（外沿高亮菲涅尔折射环 + 内缩厚壁倒角棱线）。
        if let Some(refracted) = refracted {
            canvas.paste_rounded(
                &refracted,
                rect.x.round() as i32,
                rect.y.round() as i32,
                Radius::uniform(r),
            );
        } else {
            let fill = LinearGradient::vertical(rect.y, rect.y + rect.height, top_fill, bot_fill);
            canvas.fill_linear_gradient(rect, Radius::uniform(r), &fill);
        }

        let w = rect.width.round().max(1.0) as u32;
        let h = rect.height.round().max(1.0) as u32;
        // 结合轻微俯角主光源与画布位置光向，保证每张卡片顶部与向心侧都有柔和折射高光
        let lx = (ux * 0.65 - 0.35).clamp(-1.0, 1.0);
        let ly = (uy * 0.45 - 0.72).clamp(-1.0, 1.0);
        let len = lx.hypot(ly).max(1e-3);
        let dx = lx / len;
        let dy = ly / len;
        let gx1 = (0.5 + dx * 0.5).clamp(0.0, 1.0);
        let gy1 = (0.5 + dy * 0.5).clamp(0.0, 1.0);
        let gx2 = (0.5 - dx * 0.5).clamp(0.0, 1.0);
        let gy2 = (0.5 - dy * 0.5).clamp(0.0, 1.0);
        let spec_cx = (50.0 + dx * 42.0).clamp(8.0, 92.0);
        let spec_cy = (50.0 + dy * 42.0).clamp(8.0, 92.0);
        let rim_color = if gold_border { "#FFF2D2" } else { "#FFFFFF" };
        let rim_hi = if gold_border { 0.92_f32 } else { 0.86_f32 };
        let rim_mid = if gold_border { 0.26_f32 } else { 0.20_f32 };
        let rim_lo = if gold_border { 0.50_f32 } else { 0.42_f32 };
        let caustic_hex = format!(
            "#{:02X}{:02X}{:02X}",
            palette.bg_top.r, palette.bg_top.g, palette.bg_top.b
        );
        let inner_r = (r - 3.6).max(1.0);
        let glass_fx_svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}">
  <defs>
    <linearGradient id="sheen" x1="{gx1:.2}" y1="{gy1:.2}" x2="{gx2:.2}" y2="{gy2:.2}">
      <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.26"/>
      <stop offset="26%" stop-color="#FFFFFF" stop-opacity="0.06"/>
      <stop offset="62%" stop-color="#FFFFFF" stop-opacity="0"/>
      <stop offset="100%" stop-color="{caustic_hex}" stop-opacity="0.16"/>
    </linearGradient>
    <linearGradient id="depth" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.10"/>
      <stop offset="16%" stop-color="#FFFFFF" stop-opacity="0"/>
      <stop offset="78%" stop-color="#000000" stop-opacity="0"/>
      <stop offset="100%" stop-color="#040A10" stop-opacity="0.28"/>
    </linearGradient>
    <radialGradient id="spec" cx="{spec_cx:.1}%" cy="{spec_cy:.1}%" r="58%">
      <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.22"/>
      <stop offset="52%" stop-color="#FFFFFF" stop-opacity="0.04"/>
      <stop offset="100%" stop-color="#FFFFFF" stop-opacity="0"/>
    </radialGradient>
    <linearGradient id="rim" x1="{gx1:.2}" y1="{gy1:.2}" x2="{gx2:.2}" y2="{gy2:.2}">
      <stop offset="0%" stop-color="{rim_color}" stop-opacity="{rim_hi:.2}"/>
      <stop offset="36%" stop-color="{rim_color}" stop-opacity="{rim_mid:.2}"/>
      <stop offset="70%" stop-color="{rim_color}" stop-opacity="0.12"/>
      <stop offset="100%" stop-color="{rim_color}" stop-opacity="{rim_lo:.2}"/>
    </linearGradient>
    <linearGradient id="inrim" x1="{gx1:.2}" y1="{gy1:.2}" x2="{gx2:.2}" y2="{gy2:.2}">
      <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.48"/>
      <stop offset="34%" stop-color="#FFFFFF" stop-opacity="0.06"/>
      <stop offset="74%" stop-color="#000000" stop-opacity="0.14"/>
      <stop offset="100%" stop-color="#FFFFFF" stop-opacity="0.22"/>
    </linearGradient>
  </defs>
  <rect x="0" y="0" width="{w}" height="{h}" rx="{r:.2}" ry="{r:.2}" fill="url(#sheen)"/>
  <rect x="0" y="0" width="{w}" height="{h}" rx="{r:.2}" ry="{r:.2}" fill="url(#depth)"/>
  <rect x="0" y="0" width="{w}" height="{h}" rx="{r:.2}" ry="{r:.2}" fill="url(#spec)"/>
  <rect x="3.6" y="3.6" width="{iw:.2}" height="{ih:.2}" rx="{inner_r:.2}" ry="{inner_r:.2}" fill="none" stroke="url(#inrim)" stroke-width="1.5"/>
  <rect x="1.0" y="1.0" width="{ow:.2}" height="{oh:.2}" rx="{or:.2}" ry="{or:.2}" fill="none" stroke="url(#rim)" stroke-width="2.0"/>
</svg>"##,
            iw = (rect.width - 7.2).max(1.0),
            ih = (rect.height - 7.2).max(1.0),
            ow = (rect.width - 2.0).max(1.0),
            oh = (rect.height - 2.0).max(1.0),
            or = (r - 1.0).max(1.0),
        );
        if let Ok(fx) = SvgIcon::from_viewbox_padded(glass_fx_svg.as_bytes(), w, h, 0.0) {
            canvas.paste_svg(&fx, rect.x.round() as i32, rect.y.round() as i32);
        }
        return;
    }

    let top_fill = if is_pure_white_card {
        Color::WHITE
    } else {
        Color::rgba(
            palette.card_bg.r.saturating_add(4),
            palette.card_bg.g.saturating_add(4),
            palette.card_bg.b.saturating_add(4),
            palette.card_bg.a,
        )
    };
    let fill = LinearGradient::vertical(rect.y, rect.y + rect.height, top_fill, palette.card_bg);
    canvas.fill_linear_gradient(rect, Radius::uniform(radius), &fill);

    let border_color = if gold_border {
        palette.border_gold
    } else {
        palette.border_subtle
    };
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(radius),
        Stroke::new(1.3, border_color),
    );
}

/// 基于圆角矩形解析 SDF 为液态玻璃区域生成真实边缘透镜折射扭曲、微弱色散与柔和透光底膜。
fn bake_liquid_glass_refraction(
    canvas: &Canvas,
    rect: Rect,
    radius: f32,
    top_fill: Color,
    bot_fill: Color,
) -> Option<Image> {
    let cw = canvas.width() as i32;
    let ch = canvas.height() as i32;
    let w = rect.width.round().max(1.0) as u32;
    let h = rect.height.round().max(1.0) as u32;
    let x0 = rect.x.round() as i32;
    let y0 = rect.y.round() as i32;
    let src = canvas.as_premultiplied_rgba8();
    if cw <= 0 || ch <= 0 || src.len() < (cw as usize) * (ch as usize) * 4 {
        return None;
    }

    let sample_bilinear = |fx: f32, fy: f32| -> [f32; 3] {
        let sx = fx.clamp(0.0, (cw - 1) as f32);
        let sy = fy.clamp(0.0, (ch - 1) as f32);
        let ix0 = sx.floor() as i32;
        let iy0 = sy.floor() as i32;
        let ix1 = (ix0 + 1).min(cw - 1);
        let iy1 = (iy0 + 1).min(ch - 1);
        let tx = sx - ix0 as f32;
        let ty = sy - iy0 as f32;
        let i00 = ((iy0 * cw + ix0) * 4) as usize;
        let i10 = ((iy0 * cw + ix1) * 4) as usize;
        let i01 = ((iy1 * cw + ix0) * 4) as usize;
        let i11 = ((iy1 * cw + ix1) * 4) as usize;
        let w00 = (1.0 - tx) * (1.0 - ty);
        let w10 = tx * (1.0 - ty);
        let w01 = (1.0 - tx) * ty;
        let w11 = tx * ty;
        [
            f32::from(src[i00]) * w00
                + f32::from(src[i10]) * w10
                + f32::from(src[i01]) * w01
                + f32::from(src[i11]) * w11,
            f32::from(src[i00 + 1]) * w00
                + f32::from(src[i10 + 1]) * w10
                + f32::from(src[i01 + 1]) * w01
                + f32::from(src[i11 + 1]) * w11,
            f32::from(src[i00 + 2]) * w00
                + f32::from(src[i10 + 2]) * w10
                + f32::from(src[i01 + 2]) * w01
                + f32::from(src[i11 + 2]) * w11,
        ]
    };

    let wf = w as f32;
    let hf = h as f32;
    let half_w = wf * 0.5;
    let half_h = hf * 0.5;
    let r = radius.min(half_w).min(half_h);
    let inner_w = (half_w - r).max(0.0);
    let inner_h = (half_h - r).max(0.0);
    // 边缘宽厚弯曲折射带（约 22–32px），呈现厚玻璃弧面透镜感
    let bevel = (r * 1.15).clamp(22.0, 32.0);
    let max_disp = 24.0_f32;
    let denom_h = (hf - 1.0).max(1.0);

    let mut dst = vec![0u8; (w as usize) * (h as usize) * 4];
    for py in 0..h {
        let vt = py as f32 / denom_h;
        let tint_r = f32::from(top_fill.r) * (1.0 - vt) + f32::from(bot_fill.r) * vt;
        let tint_g = f32::from(top_fill.g) * (1.0 - vt) + f32::from(bot_fill.g) * vt;
        let tint_b = f32::from(top_fill.b) * (1.0 - vt) + f32::from(bot_fill.b) * vt;
        let tint_a = (f32::from(top_fill.a) * (1.0 - vt) + f32::from(bot_fill.a) * vt) / 255.0;

        let ly = py as f32 + 0.5 - half_h;
        let ay = ly.abs();
        let qy = ay - inner_h;
        let oy = qy.max(0.0);
        let sy_base = (y0 + py as i32) as f32;
        let row_off = (py as usize) * (w as usize) * 4;

        for px in 0..w {
            let lx = px as f32 + 0.5 - half_w;
            let ax = lx.abs();
            let qx = ax - inner_w;
            let ox = qx.max(0.0);
            let d = ox.hypot(oy) + qx.max(qy).min(0.0) - r;
            let edge_dist = (-d).max(0.0);
            let sx_base = (x0 + px as i32) as f32;

            let (bg_r, bg_g, bg_b, edge_lift) = if edge_dist < bevel {
                // 解析法线指向玻璃外沿，用 C2 三次曲线平滑过渡折射曲率（内沿一二阶导均为 0，绝不产生内矩形接缝）
                let (nx, ny) = if qx > 0.0 && qy > 0.0 {
                    let len = ox.hypot(oy).max(1e-4);
                    (ox.copysign(lx) / len, oy.copysign(ly) / len)
                } else if qx > qy {
                    (if lx >= 0.0 { 1.0 } else { -1.0 }, 0.0)
                } else {
                    (0.0, if ly >= 0.0 { 1.0 } else { -1.0 })
                };
                let u = (1.0 - edge_dist / bevel).clamp(0.0, 1.0);
                let u2 = u * u;
                let bend = u2 * u;
                let disp = max_disp * bend;
                let pr =
                    sample_bilinear(sx_base - nx * (disp * 1.14), sy_base - ny * (disp * 1.14));
                let pg = sample_bilinear(sx_base - nx * disp, sy_base - ny * disp);
                let pb =
                    sample_bilinear(sx_base - nx * (disp * 0.86), sy_base - ny * (disp * 0.86));
                // 仅在紧贴外沿的极窄弧面微弱聚光提亮（u^4），彻底消除内侧宽亮带轮廓
                (pr[0], pg[1], pb[2], 1.0 + 0.18 * u2 * u2)
            } else {
                let c0 = sample_bilinear(sx_base, sy_base);
                (c0[0], c0[1], c0[2], 1.0)
            };

            let inv_a = 1.0 - tint_a;
            let out_r = (bg_r * edge_lift * inv_a + tint_r * tint_a).clamp(0.0, 255.0) as u8;
            let out_g = (bg_g * edge_lift * inv_a + tint_g * tint_a).clamp(0.0, 255.0) as u8;
            let out_b = (bg_b * edge_lift * inv_a + tint_b * tint_a).clamp(0.0, 255.0) as u8;
            let idx = row_off + (px as usize) * 4;
            dst[idx] = out_r;
            dst[idx + 1] = out_g;
            dst[idx + 2] = out_b;
            dst[idx + 3] = 255;
        }
    }

    Image::from_premultiplied_rgba8(w, h, dst).ok()
}

/// 绘制顶栏：左侧纯白极简圆角胶囊玩家信息（纯净圆头像，无齿轮框）+ 右侧深墨鎏金「鸣潮」标题。
/// 返回 `draw_player_capsule_header` 占用的总纵向高度（胶囊 + 对称分割线留白），
/// 便于各卡片精确排布下方状态条，确保分割线菱形与上下卡片等距居中。
pub(crate) fn player_capsule_header_height(content_width: f32) -> f32 {
    if content_width < 1140.0 {
        // 紧凑画布：104px 胶囊 + 上 24px / 下 24px 对称分割线间距
        104.0 + 48.0
    } else {
        // 标准 1320px 画布：132px 胶囊 + 上 26px / 下 26px 对称分割线间距
        132.0 + 52.0
    }
}

/// 顶栏玩家胶囊绘制完成后的关键布局锚点，供调用方紧邻放置状态徽章而不重叠。
#[derive(Debug, Clone, Copy)]
pub(crate) struct PlayerCapsuleHeaderLayout {
    pub bottom_y: f32,
    pub uid_right: f32,
    pub uid_center_y: f32,
    pub levels_div_x: Option<f32>,
}

/// 绘制顶栏（含下方香槟金居中菱形分割线）。
pub(crate) fn draw_player_capsule_header(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    info: &PlayerCapsuleInfo,
    margin_x: f32,
    top_y: f32,
    content_width: f32,
) -> f32 {
    draw_player_capsule_header_impl(
        canvas,
        fonts,
        palette,
        info,
        margin_x,
        top_y,
        content_width,
        true,
        BackdropChrome::Light,
    )
    .bottom_y
}

/// 绘制深空暗底上的顶栏（左侧仍为纯白圆角胶囊，右侧「鸣潮」标志与分割线改用亮白星辉配色）。
pub(crate) fn draw_player_capsule_header_on_dark(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    info: &PlayerCapsuleInfo,
    margin_x: f32,
    top_y: f32,
    content_width: f32,
) -> f32 {
    draw_player_capsule_header_impl(
        canvas,
        fonts,
        palette,
        info,
        margin_x,
        top_y,
        content_width,
        true,
        BackdropChrome::StarlightDark,
    )
    .bottom_y
}

/// 绘制顶栏（不附带底部裸分割线，供紧接自带分节标题线的卡片使用，避免双线重叠）。
pub(crate) fn draw_player_capsule_header_without_divider(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    info: &PlayerCapsuleInfo,
    margin_x: f32,
    top_y: f32,
    content_width: f32,
) -> f32 {
    draw_player_capsule_header_impl(
        canvas,
        fonts,
        palette,
        info,
        margin_x,
        top_y,
        content_width,
        false,
        BackdropChrome::Light,
    )
    .bottom_y
}

/// 绘制暖金彩色/深色纹样底图上的顶栏（胶囊跟随色板底面，右侧「鸣潮」标志与分割线采用象牙暖白与香槟金）。
pub(crate) fn draw_player_capsule_header_on_warm_backdrop(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    info: &PlayerCapsuleInfo,
    margin_x: f32,
    top_y: f32,
    content_width: f32,
) -> PlayerCapsuleHeaderLayout {
    draw_player_capsule_header_impl(
        canvas,
        fonts,
        palette,
        info,
        margin_x,
        top_y,
        content_width,
        !palette.is_dark(),
        BackdropChrome::WarmDark,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BackdropChrome {
    Light,
    StarlightDark,
    WarmDark,
}

#[allow(clippy::too_many_arguments)]
fn draw_player_capsule_header_impl(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    info: &PlayerCapsuleInfo,
    margin_x: f32,
    top_y: f32,
    content_width: f32,
    draw_divider: bool,
    chrome: BackdropChrome,
) -> PlayerCapsuleHeaderLayout {
    let has_levels = info.union_level.is_some() || info.world_level.is_some();
    let compact = content_width < 1140.0;
    let is_dark_narrow_panel = palette.is_dark() && content_width <= 1160.0;
    let capsule_h = if compact { 104.0 } else { 132.0 };
    let capsule_w = if has_levels {
        if compact {
            (content_width - 184.0).clamp(720.0, 848.0)
        } else if is_dark_narrow_panel {
            // 1200px 宽暗透玻璃面板兼顾左侧 UID+状态胶囊空间与右侧「鸣潮」标志呼吸间距
            908.0
        } else {
            928.0
        }
    } else if compact {
        (content_width - 184.0).min(520.0)
    } else {
        580.0
    };
    let capsule_rect = Rect::new(margin_x, top_y, capsule_w, capsule_h);
    let levels_layout = has_levels.then(|| {
        let col_span = if compact {
            154.0
        } else if is_dark_narrow_panel {
            148.0
        } else if capsule_w < 900.0 {
            174.0
        } else {
            190.0
        };
        let div_x = if compact {
            capsule_rect.x + capsule_w - 308.0
        } else if is_dark_narrow_panel {
            capsule_rect.x + capsule_w - col_span * 2.0 - 22.0
        } else if capsule_w < 900.0 {
            capsule_rect.x + capsule_w - col_span * 2.0 - 16.0
        } else {
            capsule_rect.x + 544.0
        };
        (col_span, div_x)
    });

    let capsule_shadow = match chrome {
        BackdropChrome::Light => Color::rgba(20, 24, 30, 14),
        BackdropChrome::StarlightDark => Color::rgba(10, 12, 24, 36),
        BackdropChrome::WarmDark => {
            mix_rgb(Color::rgb(8, 10, 14), palette.bg_bottom, 0.30).with_alpha(44)
        }
    };
    let capsule_fill = if chrome == BackdropChrome::WarmDark
        && (palette.card_bg.r != 255 || palette.card_bg.g != 255 || palette.card_bg.b != 255)
    {
        palette.card_bg
    } else {
        Color::WHITE
    };

    // 轻柔投影 + 圆角胶囊底框（暗透液态玻璃模式下复用统一光学折射玻璃层）。
    if palette.is_dark() {
        draw_glass_panel(canvas, capsule_rect, capsule_h / 2.0, palette, true);
    } else {
        canvas.fill_rounded_rect(
            Rect::new(
                capsule_rect.x + 1.0,
                capsule_rect.y + 4.0,
                capsule_rect.width,
                capsule_rect.height,
            ),
            Radius::uniform(capsule_h / 2.0),
            capsule_shadow,
        );
        canvas.fill_rounded_rect(capsule_rect, Radius::uniform(capsule_h / 2.0), capsule_fill);
        canvas.stroke_rounded_rect(
            capsule_rect,
            Radius::uniform(capsule_h / 2.0),
            Stroke::new(1.4, palette.border_gold),
        );
    }

    // 纯净圆形头像（细金描边，彻底去除齿轮外框）。
    let avatar_d = if compact { 76u32 } else { 98u32 };
    let avatar_x = capsule_rect.x + if compact { 14.0 } else { 17.0 };
    let avatar_y = capsule_rect.y + (capsule_h - avatar_d as f32) / 2.0;
    let avatar_cx = avatar_x + avatar_d as f32 / 2.0;
    let avatar_cy = avatar_y + avatar_d as f32 / 2.0;
    canvas.fill_circle(
        avatar_cx,
        avatar_cy,
        avatar_d as f32 / 2.0,
        palette.card_inset_bg,
    );
    if let Some(avatar) = &info.avatar {
        let _ = canvas.paste_circle(
            avatar,
            avatar_x.round() as i32,
            avatar_y.round() as i32,
            avatar_d,
        );
    } else {
        let initial = info
            .nickname
            .chars()
            .next()
            .map(|ch| ch.to_string())
            .unwrap_or_else(|| "漂".to_owned());
        draw_text_with(
            canvas,
            fonts,
            &initial,
            avatar_cx,
            avatar_cy,
            &TextStyle::new(if compact { 30.0 } else { 38.0 }, palette.gold_bright)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }
    canvas.stroke_circle(
        avatar_cx,
        avatar_cy,
        avatar_d as f32 / 2.0 + 1.5,
        Stroke::new(
            if compact { 1.8 } else { 2.0 },
            palette.gold.with_alpha(190),
        ),
    );

    // 昵称、可选国际服区服/公开访客标签与 UID。
    let text_x = avatar_x + avatar_d as f32 + if compact { 20.0 } else { 26.0 };
    let region_badge = info.region_badge.as_deref().filter(|s| !s.is_empty());
    let badge_style = TextStyle::new(if compact { 15.0 } else { 17.0 }, palette.gold_bright)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let badge_w = region_badge.map(|region| {
        let min_w = if compact { 60.0 } else { 68.0 };
        let measured = fonts.measure_fast(region, &badge_style).width;
        (measured + if compact { 20.0 } else { 24.0 }).max(min_w)
    });
    let region_extra = badge_w.map_or(0.0, |w| w + 12.0);
    let name_max_w = if let Some((_, div_x)) = levels_layout {
        if compact {
            (capsule_w - 436.0 - region_extra).max(150.0)
        } else {
            (div_x - text_x - 24.0 - region_extra).max(220.0)
        }
    } else {
        (capsule_rect.right() - text_x - 28.0 - region_extra).max(180.0)
    };
    let name_metrics = draw_text_with(
        canvas,
        fonts,
        &info.nickname,
        text_x,
        capsule_rect.y + if compact { 17.0 } else { 24.0 },
        &TextStyle::new(if compact { 34.0 } else { 42.0 }, palette.text_primary)
            .weight(FontWeight::Bold)
            .max_width(name_max_w)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    if let (Some(region), Some(badge_w)) = (region_badge, badge_w) {
        let badge_x = text_x + name_metrics.width.min(name_max_w) + 12.0;
        let badge_h = if compact { 25.0 } else { 30.0 };
        let badge_rect = Rect::new(
            badge_x,
            capsule_rect.y + if compact { 23.0 } else { 34.0 },
            badge_w,
            badge_h,
        );
        canvas.fill_rounded_rect(
            badge_rect,
            Radius::uniform(badge_h / 2.0),
            palette.accent_soft,
        );
        canvas.stroke_rounded_rect(
            badge_rect,
            Radius::uniform(badge_h / 2.0),
            Stroke::new(1.1, palette.gold.with_alpha(130)),
        );
        draw_text_with(
            canvas,
            fonts,
            region,
            badge_rect.x + badge_w / 2.0,
            badge_rect.y + badge_h / 2.0,
            &badge_style,
        );
    }

    let uid_top = capsule_rect.y + if compact { 63.0 } else { 82.0 };
    let uid_metrics = draw_text_with(
        canvas,
        fonts,
        &format!("UID  {}", info.uid),
        text_x,
        uid_top,
        &TextStyle::new(if compact { 21.0 } else { 26.0 }, palette.text_muted)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Medium),
    );
    let uid_right = text_x + uid_metrics.width;
    let uid_center_y = uid_top + uid_metrics.height * 0.5;

    // 胶囊右侧并排显示联觉等级与世界等级。
    if let Some((col_span, div_x)) = levels_layout {
        let label_size = if compact { 17.5 } else { 21.0 };
        let lv_font_size = if compact { 34.0 } else { 42.0 };
        let label_y = capsule_rect.y + if compact { 18.0 } else { 24.0 };
        let lv_y = capsule_rect.y + if compact { 46.5 } else { 60.0 };
        let div_pad = if compact { 22.0 } else { 28.0 };
        let capsule_div = if palette.is_dark() {
            Color::rgba(255, 255, 255, 42)
        } else {
            Color::rgba(24, 28, 33, 24)
        };
        let capsule_div_soft = if palette.is_dark() {
            Color::rgba(255, 255, 255, 30)
        } else {
            Color::rgba(24, 28, 33, 18)
        };
        canvas.stroke_line(
            Point::new(div_x, capsule_rect.y + div_pad),
            Point::new(div_x, capsule_rect.y + capsule_h - div_pad),
            Stroke::new(1.2, capsule_div),
        );

        let col1_cx = div_x + col_span / 2.0;
        let col2_cx = div_x + col_span + col_span / 2.0;
        if let Some(lv) = info.union_level {
            draw_text_with(
                canvas,
                fonts,
                "联觉等级",
                col1_cx,
                label_y,
                &TextStyle::new(label_size, palette.text_muted).anchor(TextAnchor::CenterTop),
            );
            draw_text_with(
                canvas,
                fonts,
                &format!("Lv.{lv}"),
                col1_cx,
                lv_y,
                &TextStyle::new(lv_font_size, palette.text_primary)
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::CenterTop),
            );
        }
        canvas.stroke_line(
            Point::new(div_x + col_span, capsule_rect.y + div_pad + 4.0),
            Point::new(div_x + col_span, capsule_rect.y + capsule_h - div_pad - 4.0),
            Stroke::new(1.0, capsule_div_soft),
        );
        if let Some(world) = info.world_level {
            draw_text_with(
                canvas,
                fonts,
                "世界等级",
                col2_cx,
                label_y,
                &TextStyle::new(label_size, palette.text_muted).anchor(TextAnchor::CenterTop),
            );
            draw_text_with(
                canvas,
                fonts,
                &format!("Lv.{world}"),
                col2_cx,
                lv_y,
                &TextStyle::new(lv_font_size, palette.text_primary)
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::CenterTop),
            );
        }
    }

    // 顶栏右侧：官方「鸣潮 / WUTHERING WAVES」标志（浅底用深墨，深底按风格切换星辉或象牙暖白）。
    let right_edge = margin_x + content_width;
    let (logo_w, logo_h) = if compact {
        (156, 86)
    } else if is_dark_narrow_panel || capsule_w < 900.0 {
        (186, 102)
    } else {
        (196, 108)
    };
    let logo_tint = match chrome {
        BackdropChrome::Light => palette.text_primary,
        BackdropChrome::StarlightDark => Color::rgba(246, 248, 255, 242),
        BackdropChrome::WarmDark => Color::rgba(252, 244, 232, 244),
    };
    if let Some(tinted) = cached_wuwa_logo(logo_w, logo_h, logo_tint) {
        let lx = (right_edge - tinted.width() as f32).round() as i32;
        let ly = (top_y + (capsule_h - tinted.height() as f32) / 2.0).round() as i32;
        canvas.paste(&tinted, lx, ly);
    }

    let bottom_y = if !draw_divider {
        top_y + capsule_h
    } else {
        // 顶栏下方细金/星辉分割线 + 中心菱形（上下等距，确保菱形居中悬浮在胶囊与状态条正中）。
        let half_gap = if compact { 24.0 } else { 26.0 };
        let line_y = top_y + capsule_h + half_gap;
        let mid_x = margin_x + content_width / 2.0;
        let (line_col, diamond_col) = match chrome {
            BackdropChrome::Light => (Color::rgba(184, 146, 82, 82), palette.gold),
            BackdropChrome::StarlightDark => {
                (Color::rgba(218, 204, 255, 118), Color::from_hex(0xE8D6FF))
            }
            BackdropChrome::WarmDark => {
                (Color::rgba(242, 206, 134, 142), Color::from_hex(0xF5D48A))
            }
        };
        canvas.stroke_line(
            Point::new(margin_x, line_y),
            Point::new(mid_x - 20.0, line_y),
            Stroke::new(1.2, line_col),
        );
        canvas.stroke_line(
            Point::new(mid_x + 20.0, line_y),
            Point::new(right_edge, line_y),
            Stroke::new(1.2, line_col),
        );
        draw_diamond(canvas, mid_x, line_y, 5.0, diamond_col);

        line_y + half_gap
    };

    PlayerCapsuleHeaderLayout {
        bottom_y,
        uid_right,
        uid_center_y,
        levels_div_x: levels_layout.map(|(_, div_x)| div_x),
    }
}

/// 绘制统一分区标题栏（左侧墨色大标题 + 鎏金竖条 + 右侧辅助标注与图标 + 渐变底线）。
///
/// `right_icon_needs_backing` 为 `true` 时给纯白剪影图标（如属性标）垫深底圆章；
/// 自带圆形边框的图标（如合鸣套装标）传 `false` 直接原样绘制。
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_section_header(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    x: f32,
    y: f32,
    width: f32,
    title: &str,
    right_note: Option<&str>,
    right_icon: Option<&Image>,
    right_icon_needs_backing: bool,
) -> f32 {
    draw_section_header_impl(
        canvas,
        fonts,
        palette,
        x,
        y,
        width,
        title,
        right_note,
        right_icon,
        right_icon_needs_backing,
        false,
    )
}

/// 绘制深色/暖红纹样底图上的分区标题栏（象牙暖白标题 + 香槟金竖条与渐隐底线）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_section_header_on_warm_backdrop(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    x: f32,
    y: f32,
    width: f32,
    title: &str,
    right_note: Option<&str>,
    right_icon: Option<&Image>,
    right_icon_needs_backing: bool,
) -> f32 {
    draw_section_header_impl(
        canvas,
        fonts,
        palette,
        x,
        y,
        width,
        title,
        right_note,
        right_icon,
        right_icon_needs_backing,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_section_header_impl(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    x: f32,
    y: f32,
    width: f32,
    title: &str,
    right_note: Option<&str>,
    right_icon: Option<&Image>,
    right_icon_needs_backing: bool,
    on_warm_dark_backdrop: bool,
) -> f32 {
    if palette.is_dark() && on_warm_dark_backdrop {
        // 暗透液态玻璃版采用极简无横线编排：柔和鎏金渐变竖标 + 亮白标题 + 右侧暗透毛玻璃胶囊标签。
        let bar_grad = LinearGradient::vertical(
            y + 5.0,
            y + 40.0,
            Color::from_hex(0xFFF0BE),
            Color::from_hex(0xD69F42),
        );
        canvas.fill_linear_gradient(
            Rect::new(x, y + 5.0, 5.5, 35.0),
            Radius::uniform(2.75),
            &bar_grad,
        );
        draw_text_with(
            canvas,
            fonts,
            title,
            x + 19.0,
            y,
            &TextStyle::new(38.0, Color::from_hex(0xFAFBFD)).weight(FontWeight::Bold),
        );

        if let Some(note) = right_note.filter(|s| !s.is_empty()) {
            let note_style = TextStyle::new(22.0, Color::from_hex(0xF3E9D8))
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::RightCenter);
            let text_w = measure_text_with(fonts, note, &note_style).width;
            let icon_slot = if right_icon.is_some() { 38.0 } else { 0.0 };
            let pill_h = 40.0;
            let pill_w = text_w + icon_slot + 34.0;
            let pill_rect = Rect::new(x + width - pill_w, y + 3.0, pill_w, pill_h);
            let pill_cy = pill_rect.y + pill_h / 2.0;

            let pill_fill = LinearGradient::vertical(
                pill_rect.y,
                pill_rect.y + pill_h,
                Color::rgba(14, 22, 28, 142),
                Color::rgba(8, 14, 19, 174),
            );
            canvas.fill_linear_gradient(pill_rect, Radius::uniform(pill_h / 2.0), &pill_fill);
            canvas.stroke_rounded_rect(
                pill_rect,
                Radius::uniform(pill_h / 2.0),
                Stroke::new(1.1, Color::rgba(255, 255, 255, 72)),
            );

            draw_text_with(
                canvas,
                fonts,
                note,
                pill_rect.x + pill_w - 17.0,
                pill_cy,
                &note_style,
            );

            if let Some(icon) = right_icon {
                let badge_cx = pill_rect.x + 22.0;
                if right_icon_needs_backing {
                    canvas.fill_circle(badge_cx, pill_cy, 14.0, palette.medallion_bg);
                    canvas.stroke_circle(
                        badge_cx,
                        pill_cy,
                        14.0,
                        Stroke::new(1.0, palette.gold.with_alpha(150)),
                    );
                    if let Ok(resized) =
                        icon.resize_fit(20, 20, FitMode::Contain, ResizeFilter::Lanczos3)
                    {
                        canvas.paste(
                            &resized,
                            (badge_cx - resized.width() as f32 / 2.0).round() as i32,
                            (pill_cy - resized.height() as f32 / 2.0).round() as i32,
                        );
                    }
                } else if let Ok(resized) =
                    icon.resize_fit(26, 26, FitMode::Contain, ResizeFilter::Lanczos3)
                {
                    canvas.paste(
                        &resized,
                        (badge_cx - resized.width() as f32 / 2.0).round() as i32,
                        (pill_cy - resized.height() as f32 / 2.0).round() as i32,
                    );
                }
            }
        }

        return y + 60.0;
    }

    let bar_color = if on_warm_dark_backdrop {
        Color::from_hex(0xF3CE82)
    } else {
        palette.gold_bright
    };
    let title_color = if on_warm_dark_backdrop {
        Color::from_hex(0xFBF3E8)
    } else {
        palette.text_primary
    };
    let note_color = if on_warm_dark_backdrop {
        Color::from_hex(0xF3DEC8)
    } else {
        palette.text_secondary
    };

    canvas.fill_rounded_rect(
        Rect::new(x, y + 6.0, 5.0, 34.0),
        Radius::uniform(2.5),
        bar_color,
    );
    draw_text_with(
        canvas,
        fonts,
        title,
        x + 18.0,
        y,
        &TextStyle::new(38.0, title_color).weight(FontWeight::Bold),
    );

    if let Some(note) = right_note.filter(|s| !s.is_empty()) {
        let metrics = draw_text_with(
            canvas,
            fonts,
            note,
            x + width,
            y + 11.0,
            &TextStyle::new(24.0, note_color)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::RightTop),
        );
        if let Some(icon) = right_icon {
            let badge_cx = x + width - metrics.width - 24.0;
            let badge_cy = y + 25.0;
            if right_icon_needs_backing {
                canvas.fill_circle(badge_cx, badge_cy, 17.0, palette.medallion_bg);
                canvas.stroke_circle(
                    badge_cx,
                    badge_cy,
                    17.0,
                    Stroke::new(1.1, palette.gold.with_alpha(150)),
                );
                if let Ok(resized) =
                    icon.resize_fit(24, 24, FitMode::Contain, ResizeFilter::Lanczos3)
                {
                    canvas.paste(
                        &resized,
                        (badge_cx - resized.width() as f32 / 2.0).round() as i32,
                        (badge_cy - resized.height() as f32 / 2.0).round() as i32,
                    );
                }
            } else if let Ok(resized) =
                icon.resize_fit(30, 30, FitMode::Contain, ResizeFilter::Lanczos3)
            {
                canvas.paste(
                    &resized,
                    (badge_cx - resized.width() as f32 / 2.0).round() as i32,
                    (badge_cy - resized.height() as f32 / 2.0).round() as i32,
                );
            }
        }
    }

    let line_y = y + 54.0;
    let (line_start, line_end, diamond_color) = if on_warm_dark_backdrop {
        (
            Color::rgba(244, 208, 136, 175),
            Color::rgba(244, 208, 136, 32),
            Color::from_hex(0xF5D48A),
        )
    } else {
        (
            Color::rgba(184, 146, 82, 130),
            Color::rgba(184, 146, 82, 26),
            palette.gold.with_alpha(190),
        )
    };
    let grad = LinearGradient::horizontal(x, x + width, line_start, line_end);
    canvas.fill_linear_gradient(Rect::new(x, line_y, width, 1.5), Radius::ZERO, &grad);
    draw_diamond(canvas, x + width - 4.0, line_y + 0.75, 3.8, diamond_color);

    line_y + 24.0
}

/// 绘制卡片底部极简统一 `nuono` 品牌文字 Logo 页脚（两侧渐隐鎏金细线，无多余文字）。
pub(crate) fn draw_nuono_footer(
    canvas: &mut Canvas,
    palette: &ElementPalette,
    margin_x: f32,
    y: f32,
    content_width: f32,
) {
    let center_y = y + 28.0;
    let mid_x = margin_x + content_width / 2.0;

    let left_line = LinearGradient::horizontal(
        margin_x + 40.0,
        mid_x - 104.0,
        Color::rgba(184, 146, 82, 0),
        Color::rgba(184, 146, 82, 115),
    );
    canvas.fill_linear_gradient(
        Rect::new(
            margin_x + 40.0,
            center_y,
            (mid_x - 104.0 - (margin_x + 40.0)).max(20.0),
            1.2,
        ),
        Radius::ZERO,
        &left_line,
    );

    let right_end = margin_x + content_width - 40.0;
    let right_line = LinearGradient::horizontal(
        mid_x + 104.0,
        right_end,
        Color::rgba(184, 146, 82, 115),
        Color::rgba(184, 146, 82, 0),
    );
    canvas.fill_linear_gradient(
        Rect::new(
            mid_x + 104.0,
            center_y,
            (right_end - (mid_x + 104.0)).max(20.0),
            1.2,
        ),
        Radius::ZERO,
        &right_line,
    );

    if let Some(wordmark) = cached_nuono_wordmark(152, 30) {
        let wx = (mid_x - wordmark.width() as f32 / 2.0).round() as i32;
        let wy = (center_y - wordmark.height() as f32 / 2.0).round() as i32;
        canvas.paste_svg_tinted(&wordmark, wx, wy, palette.text_secondary.with_alpha(195));
    }
}

/// 深空暗底专用页脚（亮银星辉细线 + 洁白半透 `nuono` 标识）。
pub(crate) fn draw_nuono_footer_on_dark(
    canvas: &mut Canvas,
    margin_x: f32,
    y: f32,
    content_width: f32,
) {
    let center_y = y + 28.0;
    let mid_x = margin_x + content_width / 2.0;

    let left_line = LinearGradient::horizontal(
        margin_x + 40.0,
        mid_x - 104.0,
        Color::rgba(218, 206, 255, 0),
        Color::rgba(218, 206, 255, 130),
    );
    canvas.fill_linear_gradient(
        Rect::new(
            margin_x + 40.0,
            center_y,
            (mid_x - 104.0 - (margin_x + 40.0)).max(20.0),
            1.2,
        ),
        Radius::ZERO,
        &left_line,
    );

    let right_end = margin_x + content_width - 40.0;
    let right_line = LinearGradient::horizontal(
        mid_x + 104.0,
        right_end,
        Color::rgba(218, 206, 255, 130),
        Color::rgba(218, 206, 255, 0),
    );
    canvas.fill_linear_gradient(
        Rect::new(
            mid_x + 104.0,
            center_y,
            (right_end - (mid_x + 104.0)).max(20.0),
            1.2,
        ),
        Radius::ZERO,
        &right_line,
    );

    if let Some(wordmark) = cached_nuono_wordmark(152, 30) {
        let wx = (mid_x - wordmark.width() as f32 / 2.0).round() as i32;
        let wy = (center_y - wordmark.height() as f32 / 2.0).round() as i32;
        canvas.paste_svg_tinted(&wordmark, wx, wy, Color::rgba(240, 244, 255, 224));
    }
}

/// 暖金彩色/深色纹样底图专用页脚（香槟金渐隐细线 + 象牙暖白 `nuono` 标识）。
pub(crate) fn draw_nuono_footer_on_warm_backdrop(
    canvas: &mut Canvas,
    margin_x: f32,
    y: f32,
    content_width: f32,
) {
    let center_y = y + 28.0;
    let mid_x = margin_x + content_width / 2.0;

    let left_line = LinearGradient::horizontal(
        margin_x + 40.0,
        mid_x - 104.0,
        Color::rgba(244, 208, 136, 0),
        Color::rgba(244, 208, 136, 150),
    );
    canvas.fill_linear_gradient(
        Rect::new(
            margin_x + 40.0,
            center_y,
            (mid_x - 104.0 - (margin_x + 40.0)).max(20.0),
            1.2,
        ),
        Radius::ZERO,
        &left_line,
    );

    let right_end = margin_x + content_width - 40.0;
    let right_line = LinearGradient::horizontal(
        mid_x + 104.0,
        right_end,
        Color::rgba(244, 208, 136, 150),
        Color::rgba(244, 208, 136, 0),
    );
    canvas.fill_linear_gradient(
        Rect::new(
            mid_x + 104.0,
            center_y,
            (right_end - (mid_x + 104.0)).max(20.0),
            1.2,
        ),
        Radius::ZERO,
        &right_line,
    );

    if let Some(wordmark) = cached_nuono_wordmark(152, 30) {
        let wx = (mid_x - wordmark.width() as f32 / 2.0).round() as i32;
        let wy = (center_y - wordmark.height() as f32 / 2.0).round() as i32;
        canvas.paste_svg_tinted(&wordmark, wx, wy, Color::rgba(250, 242, 232, 232));
    }
}

/// 声波棱镜评级透明图标组（C / B / A / S / SS / SSS / ACE），解码后全局缓存复用。
struct GradeEmblems {
    c: Option<Image>,
    b: Option<Image>,
    a: Option<Image>,
    s: Option<Image>,
    ss: Option<Image>,
    sss: Option<Image>,
    ace: Option<Image>,
}

impl GradeEmblems {
    fn for_grade(&self, grade: &str) -> Option<&Image> {
        match grade {
            "ACE" => self.ace.as_ref(),
            "SSS" => self.sss.as_ref(),
            "SS" => self.ss.as_ref(),
            "S" => self.s.as_ref(),
            "A" => self.a.as_ref(),
            "B" => self.b.as_ref(),
            "C" => self.c.as_ref(),
            _ => None,
        }
    }
}

static GRADE_EMBLEMS: LazyLock<GradeEmblems> = LazyLock::new(|| GradeEmblems {
    c: Image::decode(include_bytes!("../../assets/grades/grade_c.png")).ok(),
    b: Image::decode(include_bytes!("../../assets/grades/grade_b.png")).ok(),
    a: Image::decode(include_bytes!("../../assets/grades/grade_a.png")).ok(),
    s: Image::decode(include_bytes!("../../assets/grades/grade_s.png")).ok(),
    ss: Image::decode(include_bytes!("../../assets/grades/grade_ss.png")).ok(),
    sss: Image::decode(include_bytes!("../../assets/grades/grade_sss.png")).ok(),
    ace: Image::decode(include_bytes!("../../assets/grades/grade_ace.png")).ok(),
});

/// 面向浅色画布校准的高清彩色透明属性图标组（冷凝 / 热熔 / 导电 / 气动 / 衍射 / 湮灭），
/// 无需垫黑灰圆底即可直接清晰贴图。
struct ElementBadges {
    glacio: Option<Image>,
    fusion: Option<Image>,
    electro: Option<Image>,
    aero: Option<Image>,
    spectro: Option<Image>,
    havoc: Option<Image>,
}

static ELEMENT_BADGES: LazyLock<ElementBadges> = LazyLock::new(|| ElementBadges {
    glacio: Image::decode(include_bytes!("../../assets/elements/1.png")).ok(),
    fusion: Image::decode(include_bytes!("../../assets/elements/2.png")).ok(),
    electro: Image::decode(include_bytes!("../../assets/elements/3.png")).ok(),
    aero: Image::decode(include_bytes!("../../assets/elements/4.png")).ok(),
    spectro: Image::decode(include_bytes!("../../assets/elements/5.png")).ok(),
    havoc: Image::decode(include_bytes!("../../assets/elements/6.png")).ok(),
});

/// 按属性 ID（1~6）返回浅色画布专用的高清彩色透明属性图标。
pub(crate) fn element_badge_image(attribute_id: u32) -> Option<Image> {
    let img = match attribute_id {
        1 => ELEMENT_BADGES.glacio.as_ref(),
        2 => ELEMENT_BADGES.fusion.as_ref(),
        3 => ELEMENT_BADGES.electro.as_ref(),
        4 => ELEMENT_BADGES.aero.as_ref(),
        5 => ELEMENT_BADGES.spectro.as_ref(),
        6 => ELEMENT_BADGES.havoc.as_ref(),
        _ => None,
    };
    img.cloned()
}

/// 在圆形图标右侧绘制可配置段数的圆角弧形刻度（如角色 6 段共鸣链、武器 5 段谐振精炼）。
///
/// 已点亮段以鎏金色（满阶带柔光强调）绘制，未点亮段以浅灰槽底托出完整刻度轮廓。
pub(crate) fn draw_arc_gauge(
    canvas: &mut Canvas,
    cx: f32,
    cy: f32,
    arc_r: f32,
    stroke_w: f32,
    total_segments: u32,
    active_count: u32,
) {
    let total = total_segments.max(1);
    let unlocked = active_count.min(total);
    let pad = stroke_w * 2.5 + 4.0;
    let size = ((arc_r + pad) * 2.0).ceil() as u32;
    let mid = size as f32 / 2.0;

    // 右侧对称弧度范围（6 段 -54°~+54°，5 段 -50°~+50°）
    let half_arc = if total <= 5 { 50.0_f32 } else { 54.0_f32 };
    let total_arc = half_arc * 2.0;
    let seg_gap = if total <= 5 { 9.5_f32 } else { 8.16_f32 };
    let seg_span = (total_arc - seg_gap * (total.saturating_sub(1)) as f32) / total as f32;
    let start_all = -half_arc;
    let is_max = unlocked == total;
    let lit_color = if is_max { "#D69414" } else { "#D4A338" };
    let glow_w = stroke_w * 1.68;
    let dim_w = (stroke_w * 0.88).max(2.4);

    let mut segs_svg = String::with_capacity(1024);
    for idx in 0..total {
        let a0 = (start_all + idx as f32 * (seg_span + seg_gap)).to_radians();
        let a1 = (start_all + idx as f32 * (seg_span + seg_gap) + seg_span).to_radians();
        let x0 = mid + arc_r * a0.cos();
        let y0 = mid + arc_r * a0.sin();
        let x1 = mid + arc_r * a1.cos();
        let y1 = mid + arc_r * a1.sin();
        let is_lit = idx < unlocked;
        use std::fmt::Write;
        if is_lit {
            if is_max {
                let _ = write!(
                    segs_svg,
                    r##"<path d="M {x0:.2} {y0:.2} A {arc_r:.2} {arc_r:.2} 0 0 1 {x1:.2} {y1:.2}" fill="none" stroke="#F0C65A" stroke-opacity="0.45" stroke-width="{glow_w:.2}" stroke-linecap="round"/>"##
                );
            }
            let _ = write!(
                segs_svg,
                r##"<path d="M {x0:.2} {y0:.2} A {arc_r:.2} {arc_r:.2} 0 0 1 {x1:.2} {y1:.2}" fill="none" stroke="{lit_color}" stroke-width="{stroke_w:.2}" stroke-linecap="round"/>"##
            );
        } else {
            let _ = write!(
                segs_svg,
                r##"<path d="M {x0:.2} {y0:.2} A {arc_r:.2} {arc_r:.2} 0 0 1 {x1:.2} {y1:.2}" fill="none" stroke="#8E8A80" stroke-opacity="0.24" stroke-width="{dim_w:.2}" stroke-linecap="round"/>"##
            );
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    struct ArcGaugeKey {
        arc_r_x10: u32,
        stroke_w_x10: u32,
        total: u32,
        unlocked: u32,
    }
    let cache_key = ArcGaugeKey {
        arc_r_x10: (arc_r * 10.0).round() as u32,
        stroke_w_x10: (stroke_w * 10.0).round() as u32,
        total,
        unlocked,
    };
    static ARC_CACHE: LazyLock<Mutex<HashMap<ArcGaugeKey, SvgIcon>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    if let Some(icon) = ARC_CACHE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&cache_key)
        .cloned()
    {
        canvas.paste_svg(&icon, (cx - mid).round() as i32, (cy - mid).round() as i32);
        return;
    }

    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}" width="{size}" height="{size}">
  {segs_svg}
</svg>"##
    );
    if let Ok(icon) = SvgIcon::from_viewbox_padded(svg.as_bytes(), size, size, 0.0) {
        {
            let mut guard = ARC_CACHE.lock().unwrap_or_else(|p| p.into_inner());
            if guard.len() < 64 {
                guard.insert(cache_key, icon.clone());
            }
        }
        canvas.paste_svg(&icon, (cx - mid).round() as i32, (cy - mid).round() as i32);
    }
}

/// 在圆形头像右侧绘制 6 段圆角弧形共鸣链刻度（自上而下依次对应 1~6 链）。
pub(crate) fn draw_chain_arc_gauge(
    canvas: &mut Canvas,
    cx: f32,
    cy: f32,
    arc_r: f32,
    stroke_w: f32,
    chain_count: u32,
) {
    draw_arc_gauge(canvas, cx, cy, arc_r, stroke_w, 6, chain_count);
}

/// 在正方圆角武器框右侧绘制 5 段竖向圆角精炼刻度（原生圆角胶囊绘制，避免非正方 SVG 缩放变形）。
pub(crate) fn draw_vertical_refinement_gauge(
    canvas: &mut Canvas,
    x: f32,
    top_y: f32,
    total_h: f32,
    reson_level: u32,
) {
    let total = 5u32;
    let lit = reson_level.min(total);
    let is_max = lit == total;
    let lit_color = if is_max {
        Color::from_hex(0xD69414)
    } else {
        Color::from_hex(0xD4A338)
    };
    let glow_color = Color::rgba(243, 184, 52, 92);
    let dim_color = Color::rgba(142, 138, 128, 72);

    let bar_w = if total_h >= 46.0 { 3.8_f32 } else { 3.2_f32 };
    let dim_w = if total_h >= 46.0 { 3.0_f32 } else { 2.5_f32 };
    let gap = if total_h >= 46.0 { 3.2_f32 } else { 2.4_f32 };
    let seg_h = ((total_h - gap * (total - 1) as f32) / total as f32).max(3.5);

    for idx in 0..total {
        let y0 = top_y + idx as f32 * (seg_h + gap);
        if idx < lit {
            if is_max {
                let glow_rect = Rect::new(x - 1.4, y0 - 1.0, bar_w + 2.8, seg_h + 2.0);
                canvas.fill_rounded_rect(
                    glow_rect,
                    Radius::uniform((bar_w + 2.8) / 2.0),
                    glow_color,
                );
            }
            canvas.fill_rounded_rect(
                Rect::new(x, y0, bar_w, seg_h),
                Radius::uniform(bar_w / 2.0),
                lit_color,
            );
        } else {
            let dx = x + (bar_w - dim_w) / 2.0;
            canvas.fill_rounded_rect(
                Rect::new(dx, y0, dim_w, seg_h),
                Radius::uniform(dim_w / 2.0),
                dim_color,
            );
        }
    }
}

/// 绘制鸣潮「声波涟漪 × 晶棱裂隙 × 虹彩箔面」总评评级图标。
///
/// 内置七档（`C / B / A / S / SS / SSS / ACE`）无白边透明高精素材，
/// 居中贴合于声骸总评区并可自然破框悬浮；未知评级自动退化为粗体 Saira 字母兜底。
pub(crate) fn draw_grade_medallion(
    canvas: &mut Canvas,
    fonts: &FontBook,
    palette: &ElementPalette,
    cx: f32,
    cy: f32,
    radius: f32,
    grade: &str,
) {
    let size = (radius * 2.54).round() as u32;
    if let Some(resized) = cached_grade_emblem(grade, size, palette.is_dark()) {
        let px = (cx - resized.width() as f32 / 2.0).round() as i32;
        let py = (cy - resized.height() as f32 / 2.0).round() as i32;
        canvas.paste(&resized, px, py);
        return;
    }

    let (_, _, fg_color) = grade_palette(grade, palette);
    draw_text_with(
        canvas,
        fonts,
        grade,
        cx,
        cy + 2.0,
        &TextStyle::new(radius * 1.15, fg_color)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center),
    );
}

/// 在暗透液态玻璃上柔和压暗评级徽章最外圈的浅色波纹，保留中心金属环、棱镜与破框字母的饱满光泽。
fn soften_grade_ripples_on_dark(image: &Image) -> Option<Image> {
    let w = image.width();
    let h = image.height();
    let half = (w.max(h) as f32 * 0.5).max(1.0);
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let src = image.as_premultiplied_rgba8();
    let mut dst = Vec::with_capacity(src.len());
    for (idx, &[r_p, g_p, b_p, a]) in src.as_chunks::<4>().0.iter().enumerate() {
        if a == 0 {
            dst.extend_from_slice(&[0, 0, 0, 0]);
            continue;
        }
        let x = (idx as u32 % w) as f32 + 0.5;
        let y = (idx as u32 / w) as f32 + 0.5;
        let dx = x - cx;
        let dy = y - cy;
        let r_norm = dx.hypot(dy) / half;
        if r_norm <= 0.56 {
            dst.extend_from_slice(&[r_p, g_p, b_p, a]);
            continue;
        }
        // 纯色度平滑过渡：保护高饱和金属字母（SSS / ACE 等），柔和压淡外圈浅白波纹且不产生硬切毛边
        let af = f32::from(a);
        let ur = (f32::from(r_p) * 255.0 / af).min(255.0);
        let ug = (f32::from(g_p) * 255.0 / af).min(255.0);
        let ub = (f32::from(b_p) * 255.0 / af).min(255.0);
        let chroma = ur.max(ug).max(ub) - ur.min(ug).min(ub);
        let keep = ((chroma - 38.0) / 36.0).clamp(0.0, 1.0);
        let t = ((r_norm - 0.56) / 0.34).clamp(0.0, 1.0);
        let ripple_alpha = 0.32 * (1.0 - t) + 0.05 * t;
        let factor = ripple_alpha + (1.0 - ripple_alpha) * keep;
        dst.push((f32::from(r_p) * factor).round() as u8);
        dst.push((f32::from(g_p) * factor).round() as u8);
        dst.push((f32::from(b_p) * factor).round() as u8);
        dst.push((af * factor).round() as u8);
    }
    Image::from_premultiplied_rgba8(w, h, dst).ok()
}

fn cached_grade_emblem(grade: &str, size: u32, dark: bool) -> Option<Image> {
    static CACHE: LazyLock<Mutex<HashMap<(String, u32, bool), Image>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let key = (grade.to_owned(), size, dark);
    if let Some(hit) = CACHE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&key)
        .cloned()
    {
        return Some(hit);
    }
    let emblem = GRADE_EMBLEMS.for_grade(grade)?;
    let resized = emblem
        .resize_fit(size, size, FitMode::Contain, ResizeFilter::Lanczos3)
        .ok()?;
    let final_img = if dark {
        soften_grade_ripples_on_dark(&resized).unwrap_or(resized)
    } else {
        resized
    };
    let mut guard = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if guard.len() < 128 {
        guard.insert(key, final_img.clone());
    }
    Some(final_img)
}

/// 按评级返回（外环色、辉光色、白底胶囊与分数前景色）。
///
/// 沿用鸣潮声骸评级直觉色阶（`SSS` 绯红、`SS/S` 鎏金、`A` 曜紫、`B` 青蓝、`C` 翠绿），
/// 同时保持在纯白底卡上的高对比可读性。
#[must_use]
pub(crate) fn grade_palette(
    grade: &str,
    palette: &ElementPalette,
) -> (&'static str, &'static str, Color) {
    if palette.is_dark() {
        return match grade {
            "SSS" | "ACE" => ("#FF7A6E", "#FF6B5E", Color::from_hex(0xFF8378)),
            "SS" => ("#FFD872", "#F4C252", Color::from_hex(0xFFE082)),
            "S" => ("#F0C868", "#E6B84C", Color::from_hex(0xF5D278)),
            "A" => ("#C996FF", "#B67DF5", Color::from_hex(0xD2A0FF)),
            "B" => ("#6CE4F0", "#4CC8D8", Color::from_hex(0x76E8F4)),
            "C" => ("#6AE4A8", "#4CD090", Color::from_hex(0x76E8B0)),
            _ => ("#A8B4C4", "#8C98A8", palette.text_muted),
        };
    }
    match grade {
        "SSS" | "ACE" => ("#C94A3E", "#DF6B5E", Color::from_hex(0xB8392E)),
        "SS" => ("#C4902C", "#D6A649", Color::from_hex(0xA67212)),
        "S" => ("#BA8C3A", "#CCA050", Color::from_hex(0xAD7B1C)),
        "A" => ("#8D54BA", "#A975D1", Color::from_hex(0x7E42AA)),
        "B" => ("#2B8A9C", "#4BA8B8", Color::from_hex(0x1E7B8C)),
        "C" => ("#338C5C", "#54AB7A", Color::from_hex(0x287A4E)),
        _ => ("#98A1AB", "#BAC2CA", palette.text_muted),
    }
}

/// 按声骸评分等级返回声骸图标框的深色金属渐变底色、描边色与辉光色，
/// 既衬托亮色声骸立绘，又让不同评级的声骸框一眼区分。
#[must_use]
pub(crate) fn echo_frame_palette(grade: &str) -> (Color, Color, Color, &'static str) {
    match grade {
        "SSS" | "ACE" => (
            Color::from_hex(0x4D252A),
            Color::from_hex(0x221013),
            Color::from_hex(0xD4685C),
            "#D9685C",
        ),
        "SS" | "S" => (
            Color::from_hex(0x4A3D21),
            Color::from_hex(0x201A0E),
            Color::from_hex(0xCFA046),
            "#D4A44A",
        ),
        "A" => (
            Color::from_hex(0x36284C),
            Color::from_hex(0x181224),
            Color::from_hex(0x9E6EC8),
            "#9E6EC8",
        ),
        "B" => (
            Color::from_hex(0x213E47),
            Color::from_hex(0x101F24),
            Color::from_hex(0x4BA2B0),
            "#4BA2B0",
        ),
        "C" => (
            Color::from_hex(0x224130),
            Color::from_hex(0x102118),
            Color::from_hex(0x52A476),
            "#52A476",
        ),
        _ => (
            Color::from_hex(0x2A2F37),
            Color::from_hex(0x171B20),
            Color::from_hex(0x9EA6B0),
            "#9EA6B0",
        ),
    }
}

/// 绘制小型实心菱形装饰点。
pub(crate) fn draw_diamond(canvas: &mut Canvas, cx: f32, cy: f32, half: f32, color: Color) {
    canvas.fill_polygon(
        &[
            Point::new(cx, cy - half),
            Point::new(cx + half, cy),
            Point::new(cx, cy + half),
            Point::new(cx - half, cy),
        ],
        color,
    );
}

/// 绘制一行鸣潮原版斜向微弧四芒星（带柔光晕与立体明暗倒角，用于角色/武器/声骸星级）。
pub(crate) fn draw_star_row(
    canvas: &mut Canvas,
    left_x: f32,
    cy: f32,
    count: u32,
    size: u32,
    gap: f32,
    _color: Color,
) {
    let Some(icon) = render_wuwa_luminous_star_svg(size) else {
        return;
    };
    let step = size as f32 + gap;
    for idx in 0..count.min(5) {
        let x = (left_x + idx as f32 * step).round() as i32;
        let y = (cy - size as f32 / 2.0).round() as i32;
        canvas.paste_svg(&icon, x, y);
    }
}

/// 缓存鸣潮风格斜向微弧四芒星（逆时针微倾 -18°，锐利弧腰 + 奶金立体高光与暗部倒角 + 柔和星芒外晕）。
fn render_wuwa_luminous_star_svg(size: u32) -> Option<SvgIcon> {
    static CACHE: LazyLock<Mutex<HashMap<u32, SvgIcon>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    if let Some(hit) = CACHE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&size)
        .cloned()
    {
        return Some(hit);
    }
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 36 36">
  <defs>
    <radialGradient id="sg" cx="50%" cy="50%" r="48%">
      <stop offset="0%" stop-color="#FFF7D0" stop-opacity="0.58"/>
      <stop offset="48%" stop-color="#F6D886" stop-opacity="0.18"/>
      <stop offset="100%" stop-color="#F6D886" stop-opacity="0"/>
    </radialGradient>
    <linearGradient id="sf" x1="0.18" y1="0.10" x2="0.82" y2="0.92">
      <stop offset="0%" stop-color="#FFFDF2"/>
      <stop offset="46%" stop-color="#FCEBB2"/>
      <stop offset="100%" stop-color="#DFB85E"/>
    </linearGradient>
    <linearGradient id="sb" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#D2AE5C" stop-opacity="0.52"/>
      <stop offset="100%" stop-color="#8F6E2A" stop-opacity="0.62"/>
    </linearGradient>
  </defs>
  <circle cx="18" cy="18" r="16.5" fill="url(#sg)"/>
  <g transform="rotate(-19 18 18)">
    <path d="M18.6 3.2 Q20.4 15.8 32.8 18.6 Q20.4 21.4 18.6 34.0 Q16.8 21.4 4.4 18.6 Q16.8 15.8 18.6 3.2 Z" fill="url(#sb)"/>
    <path d="M18.0 2.0 Q19.9 15.2 32.6 18.0 Q19.9 20.8 18.0 34.0 Q16.1 20.8 3.4 18.0 Q16.1 15.2 18.0 2.0 Z" fill="url(#sf)"/>
    <path d="M18.0 5.4 Q19.1 15.8 29.2 18.0 Q19.1 20.2 18.0 30.6 Q16.9 20.2 6.8 18.0 Q16.9 15.8 18.0 5.4 Z" fill="#FFFFFF" fill-opacity="0.46"/>
  </g>
</svg>"##;
    let icon = SvgIcon::from_viewbox_padded(svg, size, size, 0.0).ok()?;
    let mut guard = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if guard.len() < 32 {
        guard.insert(size, icon.clone());
    }
    Some(icon)
}

/// 按官方属性图标类型绘制单色高精小图标（统一服务角色面板、权重与声骸评分卡）。
pub(crate) fn draw_stat_glyph(
    canvas: &mut Canvas,
    glyph: StatGlyph,
    x: f32,
    y: f32,
    size: u32,
    color: Color,
) {
    if glyph == StatGlyph::Star {
        if let Some(icon) = render_star_svg(size) {
            canvas.paste_svg_tinted(&icon, x.round() as i32, y.round() as i32, color);
        }
        return;
    }
    if let Some(mask) = resized_official_stat_mask(glyph, size)
        && let Some(tinted) = tint_alpha_mask(&mask, color)
    {
        canvas.paste(&tinted, x.round() as i32, y.round() as i32);
    }
}

/// 将单色透明剪影图按目标颜色着染（保留原始抗锯齿 Alpha 通道，输出预乘 RGBA8 图像）。
pub(crate) fn tint_alpha_mask(image: &Image, color: Color) -> Option<Image> {
    let src = image.as_premultiplied_rgba8();
    let mut dst = Vec::with_capacity(src.len());
    let cr = u32::from(color.r);
    let cg = u32::from(color.g);
    let cb = u32::from(color.b);
    let ca = u32::from(color.a);
    for &[_, _, _, a] in src.as_chunks::<4>().0 {
        let alpha = (u32::from(a) * ca + 127) / 255;
        dst.push(((cr * alpha + 127) / 255) as u8);
        dst.push(((cg * alpha + 127) / 255) as u8);
        dst.push(((cb * alpha + 127) / 255) as u8);
        dst.push(alpha as u8);
    }
    Image::from_premultiplied_rgba8(image.width(), image.height(), dst).ok()
}

/// 根据属性中文名自动匹配鸣潮官方属性图标。
#[must_use]
pub(crate) fn glyph_for_stat_name(name: &str) -> StatGlyph {
    if name.contains("生命") {
        StatGlyph::Hp
    } else if name.contains("防御") {
        StatGlyph::Def
    } else if name.contains("暴击伤害") {
        StatGlyph::CritDmg
    } else if name.contains("暴击") {
        StatGlyph::CritRate
    } else if name.contains("共鸣效率") {
        StatGlyph::EnergyRegen
    } else if name.contains("偏谐") || name.contains("谐度") {
        StatGlyph::TuneEfficiency
    } else if name.contains("治疗") {
        StatGlyph::Healing
    } else if name.contains("普攻") {
        StatGlyph::BasicDmg
    } else if name.contains("重击") {
        StatGlyph::HeavyDmg
    } else if name.contains("共鸣技能") || name.contains("技能伤害") {
        StatGlyph::SkillDmg
    } else if name.contains("解放") {
        StatGlyph::LiberationDmg
    } else if name.contains("冷凝") {
        StatGlyph::GlacioDmg
    } else if name.contains("热熔") {
        StatGlyph::FusionDmg
    } else if name.contains("导电") {
        StatGlyph::ElectroDmg
    } else if name.contains("气动") {
        StatGlyph::AeroDmg
    } else if name.contains("衍射") {
        StatGlyph::SpectroDmg
    } else if name.contains("湮灭") {
        StatGlyph::HavocDmg
    } else if name.contains("物理") {
        StatGlyph::PhysicalDmg
    } else if name.contains("属性") {
        StatGlyph::ElementDmg
    } else {
        StatGlyph::Atk
    }
}

fn official_stat_png_bytes(glyph: StatGlyph) -> Option<&'static [u8]> {
    Some(match glyph {
        StatGlyph::Hp => include_bytes!("../../assets/stats/hp.png"),
        StatGlyph::Atk => include_bytes!("../../assets/stats/atk.png"),
        StatGlyph::Def => include_bytes!("../../assets/stats/def.png"),
        StatGlyph::EnergyRegen => include_bytes!("../../assets/stats/energy_regen.png"),
        StatGlyph::TuneEfficiency => include_bytes!("../../assets/stats/tune_efficiency.png"),
        StatGlyph::CritRate => include_bytes!("../../assets/stats/crit_rate.png"),
        StatGlyph::CritDmg => include_bytes!("../../assets/stats/crit_dmg.png"),
        StatGlyph::GlacioDmg => include_bytes!("../../assets/stats/glacio_dmg.png"),
        StatGlyph::FusionDmg => include_bytes!("../../assets/stats/fusion_dmg.png"),
        StatGlyph::ElectroDmg => include_bytes!("../../assets/stats/electro_dmg.png"),
        StatGlyph::AeroDmg => include_bytes!("../../assets/stats/aero_dmg.png"),
        StatGlyph::SpectroDmg | StatGlyph::ElementDmg => {
            include_bytes!("../../assets/stats/spectro_dmg.png")
        }
        StatGlyph::HavocDmg => include_bytes!("../../assets/stats/havoc_dmg.png"),
        StatGlyph::PhysicalDmg => include_bytes!("../../assets/stats/physical_dmg.png"),
        StatGlyph::Healing => include_bytes!("../../assets/stats/healing.png"),
        StatGlyph::BasicDmg => include_bytes!("../../assets/stats/basic_dmg.png"),
        StatGlyph::HeavyDmg => include_bytes!("../../assets/stats/heavy_dmg.png"),
        StatGlyph::SkillDmg => include_bytes!("../../assets/stats/skill_dmg.png"),
        StatGlyph::LiberationDmg => include_bytes!("../../assets/stats/liberation_dmg.png"),
        StatGlyph::Star => return None,
    })
}

fn resized_official_stat_mask(glyph: StatGlyph, size: u32) -> Option<Image> {
    let size = size.max(8);
    static MASK_CACHE: LazyLock<Mutex<HashMap<(StatGlyph, u32), Image>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    if let Some(hit) = MASK_CACHE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&(glyph, size))
        .cloned()
    {
        return Some(hit);
    }
    let bytes = official_stat_png_bytes(glyph)?;
    let decoded = Image::decode(bytes).ok()?;
    let resized = decoded
        .resize_fit(size, size, FitMode::Contain, ResizeFilter::Lanczos3)
        .ok()?;
    let mut guard = MASK_CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if guard.len() < 160 {
        guard.insert((glyph, size), resized.clone());
    }
    Some(resized)
}

fn render_star_svg(size: u32) -> Option<SvgIcon> {
    static STAR_CACHE: LazyLock<Mutex<HashMap<u32, SvgIcon>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    if let Some(hit) = STAR_CACHE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&size)
        .cloned()
    {
        return Some(hit);
    }
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#000" d="M12 1.5l2.5 8 8 2.5-8 2.5-2.5 8-2.5-8-8-2.5 8-2.5 2.5-8z"/></svg>"##;
    let icon = SvgIcon::from_viewbox_padded(svg, size, size, 1.0).ok()?;
    let mut guard = STAR_CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if guard.len() < 32 {
        guard.insert(size, icon.clone());
    }
    Some(icon)
}

/// 快速计算任意 RGBA 像素缓冲区的内容指纹（尺寸 + 等步长采样 64 处像素），供头图与自定义壁纸整板缓存作键。
pub(crate) fn raw_rgba_fast_fingerprint(width: u32, height: u32, data: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mix = |h: &mut u64, v: u64| {
        *h ^= v;
        *h = h.wrapping_mul(0x0000_0100_0000_01b3);
    };
    mix(&mut hash, (u64::from(width) << 32) | u64::from(height));
    mix(&mut hash, data.len() as u64);
    if !data.is_empty() {
        let step = (data.len() / 64).max(8);
        let mut idx = 0usize;
        while idx + 8 <= data.len() {
            let chunk = u64::from_le_bytes(data[idx..idx + 8].try_into().unwrap_or([0; 8]));
            mix(&mut hash, chunk);
            idx += step;
        }
        let tail = &data[data.len().saturating_sub(8)..];
        for &b in tail {
            mix(&mut hash, u64::from(b));
        }
    }
    hash
}

/// 快速计算 `nuono-canvas::Image` 内容指纹（尺寸 + 等步长采样 64 处像素），供头图与壁纸模糊缓存作键。
pub(crate) fn image_fast_fingerprint(src: &Image) -> u64 {
    raw_rgba_fast_fingerprint(src.width(), src.height(), src.as_premultiplied_rgba8())
}

/// 为顶部实景头图施加 Apple 风格清透光学微虚化（Clarity Frosted Bokeh）：
/// 使用 SIMD `libblur` 高斯模糊并落盘缓存 `.rawimg`，命中硬盘后直接贴图且不占进程堆内存。
pub(crate) fn prepare_apple_hero_backdrop(
    src: &Image,
    width: u32,
    height: u32,
    sigma: f32,
) -> Option<Image> {
    if width < 8 || height < 8 {
        return None;
    }
    let key = format!(
        "{:016x}:{width}x{height}:{}",
        image_fast_fingerprint(src),
        (sigma * 10.0).round().max(0.0) as u32,
    );
    crate::render::disk_cache::get_or_bake_template_image("hero", &key, || {
        // 1. 极轻光学柔焦层（SIMD 高斯模糊 r=2，保留建筑轮廓同时平滑锯齿与噪点）
        let full = src
            .resize_fit(width, height, FitMode::Cover, ResizeFilter::Lanczos3)
            .ok()?;
        let mut soft_canvas = Canvas::from_image(full);
        let _ = soft_canvas.blur(2);
        let soft_img = soft_canvas.into_image();

        // 2. 半分辨率活力散景辉光层（SIMD 高斯模糊 + 双线性还原，消除标量 imageops::blur）
        let half_w = (width / 2).max(16);
        let half_h = (height / 2).max(16);
        let small = soft_img
            .resize_exact(half_w, half_h, ResizeFilter::Bilinear)
            .ok()?;
        let mut glow_canvas = Canvas::from_image(small);
        let glow_radius = (sigma * 1.1).round().clamp(3.0, 6.0) as u32;
        let _ = glow_canvas.blur(glow_radius);
        let glow_full = glow_canvas
            .into_image()
            .resize_exact(width, height, ResizeFilter::Bilinear)
            .ok()?;

        // 3. 在预乘不透明缓冲区直接混合（64% 清透柔焦主景 + 36% 散景光晕 + 1.16 活力提亮）
        let soft_bytes = soft_img.as_premultiplied_rgba8();
        let glow_bytes = glow_full.as_premultiplied_rgba8();
        let mut out = soft_bytes.to_vec();
        for (dst, src_glow) in out
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(glow_bytes.as_chunks::<4>().0.iter())
        {
            let r = (f32::from(dst[0]) * 0.64 + f32::from(src_glow[0]) * 0.36) * (1.0 / 255.0);
            let g = (f32::from(dst[1]) * 0.64 + f32::from(src_glow[1]) * 0.36) * (1.0 / 255.0);
            let b = (f32::from(dst[2]) * 0.64 + f32::from(src_glow[2]) * 0.36) * (1.0 / 255.0);
            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let sat = 1.16_f32;
            let a = dst[3];
            let max_c = f32::from(a);
            dst[0] = (((luma + (r - luma) * sat) * 262.65).clamp(0.0, max_c)).round() as u8;
            dst[1] = (((luma + (g - luma) * sat) * 262.65).clamp(0.0, max_c)).round() as u8;
            dst[2] = (((luma + (b - luma) * sat) * 262.65).clamp(0.0, max_c)).round() as u8;
        }

        Image::from_premultiplied_rgba8(width, height, out).ok()
    })
}

/// 在 Apple 磨砂头图顶部叠一层极薄的液态玻璃高光渐隐，强化通透质感。
pub(crate) fn draw_apple_glass_sheen(hero: &mut Canvas, cw: f32) {
    let sheen = LinearGradient::vertical(
        0.0,
        38.0,
        Color::rgba(255, 255, 255, 36),
        Color::rgba(255, 255, 255, 0),
    );
    hero.fill_linear_gradient(Rect::new(0.0, 0.0, cw, 38.0), Radius::ZERO, &sheen);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_grade_medallion_showcase() -> anyhow::Result<()> {
        let palette = ElementPalette::for_attribute(4);
        let fonts = wuwann_font_book();
        let grades = [
            ("C", "翠绿"),
            ("B", "青蓝"),
            ("A", "曜紫"),
            ("S", "鎏金"),
            ("SS", "炽金"),
            ("SSS", "绯红"),
            ("ACE", "星曜"),
        ];
        let mut canvas = Canvas::new(1960, 360, palette.bg_top)?;
        draw_glass_panel(
            &mut canvas,
            Rect::new(40.0, 48.0, 1880.0, 264.0),
            18.0,
            &palette,
            true,
        );
        for (idx, (grade, label)) in grades.iter().enumerate() {
            let cx = 166.0 + idx as f32 * 270.0;
            draw_grade_medallion(&mut canvas, fonts, &palette, cx, 162.0, 98.0, grade);
            let (_, _, fg) = grade_palette(grade, &palette);
            canvas.draw_text(
                fonts,
                &format!("{grade} · {label}"),
                cx,
                286.0,
                &TextStyle::new(18.0, fg)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
        }
        let png = canvas.encode_png()?;
        assert!(!png.is_empty());
        if let Ok(out) = std::env::var("WUWANN_GRADES_PREVIEW_OUT")
            && !out.trim().is_empty()
        {
            std::fs::write(out, &png)?;
        }
        Ok(())
    }

    #[test]
    fn bundled_misans_renders_liu_glyph() {
        let fonts = wuwann_font_book();
        for weight in [FontWeight::Medium, FontWeight::SemiBold, FontWeight::Bold] {
            let style = TextStyle::new(36.0, Color::WHITE).weight(weight);
            let w_ai = fonts.measure_fast("爱", &style).width;
            let w_ai_liu = fonts.measure_fast("爱瑠", &style).width;
            assert!(
                w_ai_liu > w_ai + 20.0,
                "字重 {weight:?} 缺少「瑠」字形：w_ai={w_ai}, w_ai_liu={w_ai_liu}"
            );
        }
    }

    #[test]
    fn bundled_fonts_cover_gb18030_traditional_kana_and_symbols() -> anyhow::Result<()> {
        let fonts = wuwann_font_book();
        let samples = [
            ("简体与人名", "爱瑠 · 守岸人 · 喆淼垚焱犇朤曦瑾璇"),
            ("常用繁体", "愛瑠夢龍風雲華國語書體臺灣繁體聲骸共鳴鏈"),
            ("GB18030扩展", "㐀㐁㕥䶵龥 𠂇𠂉𠃌𠅤𠙶𠳐"),
            (
                "日文假名汉字",
                "シロコ・テラー あいうえお アイウエオ 桜〜駅 ｱｲｳｴｵ ﾉﾍ ゕゖ",
            ),
            ("常见昵称符号", "★☆♡♥❤♪♫♬✿❀✦✧❄☀☾☽♛♚♠♣♦✞✔✘⑪⑳㉑㊿↔⇒◡◠⋆"),
        ];

        let ink = Color::from_hex(0x1C1E26);
        for weight in [FontWeight::Regular, FontWeight::SemiBold, FontWeight::Bold] {
            let style = TextStyle::new(30.0, ink).weight(weight);
            for (label, text) in samples {
                let metrics = fonts.measure_fast(text, &style);
                assert!(
                    metrics.width > 120.0,
                    "字重 {weight:?} 下「{label}」渲染宽度异常：{}",
                    metrics.width
                );
            }
        }

        if let Ok(out) = std::env::var("WUWANN_FONT_COVERAGE_PREVIEW_OUT")
            && !out.trim().is_empty()
        {
            let mut canvas = Canvas::new(1320, 760, Color::from_hex(0xF8F7F4))?;
            let weights = [
                ("Regular/Demibold (450)", FontWeight::Regular),
                ("SemiBold (520)", FontWeight::SemiBold),
                ("Bold (630)", FontWeight::Bold),
            ];
            let mut y = 36.0;
            for (w_label, weight) in weights {
                canvas.draw_text(
                    fonts,
                    w_label,
                    40.0,
                    y,
                    &TextStyle::new(18.0, Color::from_hex(0x8C7346)).weight(FontWeight::Bold),
                );
                y += 30.0;
                for (label, text) in samples {
                    canvas.draw_text(
                        fonts,
                        &format!("{label}：{text}"),
                        40.0,
                        y,
                        &TextStyle::new(26.0, ink).weight(weight),
                    );
                    y += 38.0;
                }
                y += 24.0;
            }
            std::fs::write(out, canvas.encode_png()?)?;
        }

        Ok(())
    }
}
