//! 鸣潮每日状态（体力便笺）L 型 Apple Liquid Glass 液态玻璃卡片绘制器（`1600 × 1080`）。
//!
//! 视觉与数据特性：
//! - 全幅 `1600 × 1080` 横图壁纸居中 Cover 满铺，保留右侧大面积壁纸呼吸空间；
//! - 卡片背景基于 `nuono-canvas` 原生 SIMD 高斯模糊对壁纸真实取样，叠加柔暗透光底膜、顶部液态高光折射与方向性镜面玻璃描边；
//! - 顶部采用悬浮胶囊玩家栏与轻透鸣潮字标，不提及任何签到文案；底边正中悬浮 `nuono` 品牌字标；
//! - 底部左右并排逆境深塔（深境区三塔四层 36 星，按第一层至第四层自上而下排布）与冥歌海墟（再生海域 07–12 关圆角玻璃徽记），接入真实接口并遵循未知不推定为零的契约。

use std::sync::LazyLock;

use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, SvgIcon, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use crate::{
    graphics::{CardAssets, DAILY_CARD_HEIGHT, DAILY_CARD_WIDTH, encode_canvas},
    integrations::kuro::{KuroDailyInfo, KuroSlashRecord, KuroTowerRecord},
    render::theme::{
        NUM_FONT_FAMILY, ShadowSpec, cached_nine_slice_shadow, cached_nuono_wordmark,
        draw_text_with, raw_rgba_fast_fingerprint, tint_alpha_mask, wuwann_font_book,
    },
    stamina::presentation::DailyPresentation,
    user_avatar::AvatarFrame,
};

// ── Liquid Glass 色彩体系（高通透白 + 温润香槟金 + 柔光翡翠/星紫） ─────────────

const GLASS_WHITE: Color = Color::from_hex(0xFFFFFF);
const GLASS_WHITE_SOFT: Color = Color::rgba(255, 255, 255, 214);
const GLASS_MUTED: Color = Color::rgba(255, 255, 255, 162);
const GLASS_SUBTLE: Color = Color::rgba(255, 255, 255, 120);
const GLASS_GOLD: Color = Color::from_hex(0xFFE08A);
const GLASS_GOLD_BRIGHT: Color = Color::from_hex(0xFFF3C4);
const GLASS_MINT: Color = Color::from_hex(0x8AF0C8);
const GLASS_MINT_BRIGHT: Color = Color::from_hex(0xDCFFF2);
const GLASS_VIOLET: Color = Color::from_hex(0xE2CCFF);
const GLASS_VIOLET_BRIGHT: Color = Color::from_hex(0xF5ECFF);

// ── 内置每日卡素材（启动后懒加载并缓存解码结果） ───────────────────────────────

struct DailyKitAssets {
    default_bg: Option<Image>,
    energy_crystal: Option<Image>,
    storage_crystal: Option<Image>,
    activity_icon: Option<Image>,
    sea_star: Option<Image>,
}

static DAILY_KIT_ASSETS: LazyLock<DailyKitAssets> = LazyLock::new(|| DailyKitAssets {
    default_bg: Image::decode(include_bytes!("../../assets/daily/default_bg.jpg")).ok(),
    energy_crystal: Image::decode(include_bytes!("../../assets/daily/energy_crystal.png")).ok(),
    storage_crystal: Image::decode(include_bytes!("../../assets/daily/storage_crystal.png")).ok(),
    activity_icon: Image::decode(include_bytes!("../../assets/daily/activity.png")).ok(),
    sea_star: Image::decode(include_bytes!("../../assets/daily/sea_star.png")).ok(),
});

/// 独立调用入口：仅凭基础 `KuroDailyInfo` 渲染新版液态玻璃体力卡。
pub fn render_daily_card(daily: &KuroDailyInfo) -> Result<Vec<u8>> {
    render_with_assets(daily, &CardAssets::bundled()?)
}

pub(crate) fn render_with_assets(daily: &KuroDailyInfo, _assets: &CardAssets) -> Result<Vec<u8>> {
    render_with_assets_with_output(daily, _assets, &ImageOutputSettings::default())
}

pub(crate) fn render_with_assets_with_output(
    daily: &KuroDailyInfo,
    _assets: &CardAssets,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let view = DailyLCardData::from_basic_daily(daily);
    let canvas = render_daily_l_canvas(&view, wuwann_font_book())?;
    encode_canvas(canvas, output)
}

pub(crate) fn render_presentation_with_output(
    view: &DailyPresentation,
    _assets: &CardAssets,
    artwork: Option<&RgbaImage>,
    background_warning: bool,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = presentation_canvas_direct(view, artwork, background_warning, None)?;
    encode_canvas(canvas, output)
}

pub(crate) fn presentation_canvas_direct(
    view: &DailyPresentation,
    artwork: Option<&RgbaImage>,
    background_warning: bool,
    avatar: Option<&AvatarFrame>,
) -> Result<Canvas> {
    let data = DailyLCardData::from_presentation(view, artwork, background_warning, avatar)?;
    render_daily_l_canvas(&data, wuwann_font_book())
}

fn rgba_to_canvas_image(img: &RgbaImage) -> Option<Image> {
    Image::from_rgba8(img.width(), img.height(), img.as_raw().to_vec()).ok()
}

// ── 深塔 / 海墟投影模型（遵循 daily-challenge-api-contract.json） ──────────────

#[derive(Clone, Debug)]
struct TowerAreaSummary {
    name: String,
    stars: u32,
    max_stars: u32,
    /// 按楼层正序（第一层 -> 第四层）记录每层星数（0..=3）。
    floor_stars: Vec<u32>,
}

#[derive(Clone, Debug)]
enum TowerSummary {
    Progress {
        stars: u32,
        max_stars: u32,
        areas: Vec<TowerAreaSummary>,
        remaining_ms: Option<i64>,
    },
    Locked,
    Unavailable,
}

#[derive(Clone, Copy, Debug)]
struct SeaStageSummary {
    floor: u32,
    recorded: bool,
}

#[derive(Clone, Debug)]
enum SeaSummary {
    Progress {
        total_score: u64,
        stages: [SeaStageSummary; 6],
        remaining_ms: Option<i64>,
    },
    Locked,
    Unavailable,
}

impl TowerSummary {
    /// 按契约提取本期逆境深塔·深境区进度：楼层按 1 -> 4 正序排列，未知不推定为零星。
    fn from_record(record: Option<&KuroTowerRecord>) -> Self {
        let Some(record) = record else {
            return Self::Unavailable;
        };
        if record.is_unlock == Some(false) {
            return Self::Locked;
        }
        let Some(difficulties) = record.difficulty_list.as_deref() else {
            return Self::Unavailable;
        };
        let Some(deep) = difficulties
            .iter()
            .find(|d| d.difficulty_name.as_deref() == Some("深境区") || d.difficulty == Some(3))
        else {
            return Self::Unavailable;
        };
        let Some(area_list) = deep.tower_area_list.as_deref() else {
            return Self::Unavailable;
        };
        if area_list.is_empty() {
            return Self::Unavailable;
        }

        let mut areas = Vec::with_capacity(area_list.len().min(3));
        let mut total_stars = 0_u32;
        let mut total_max = 0_u32;

        for area in area_list.iter().take(3) {
            let name = area
                .area_name
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "深境塔区".to_owned());
            let mut floors: Vec<(u32, u32)> = area
                .floor_list
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .map(|f| (f.floor.unwrap_or(0), f.star.unwrap_or(0).min(3)))
                .collect();
            // 严格按第一层 -> 第四层自上而下排布，与游戏内展示顺序一致。
            floors.sort_by_key(|a| a.0);
            let floor_stars: Vec<u32> = floors.into_iter().map(|(_, s)| s).collect();

            let max_stars = area
                .max_star
                .unwrap_or_else(|| (floor_stars.len() as u32) * 3);
            let stars = area
                .star
                .unwrap_or_else(|| floor_stars.iter().copied().sum());
            total_stars += stars;
            total_max += max_stars;
            areas.push(TowerAreaSummary {
                name,
                stars,
                max_stars,
                floor_stars,
            });
        }

        if total_max == 0 {
            return Self::Unavailable;
        }

        let remaining_ms = record
            .season_end_time
            .filter(|&ms| ms > 0 && ms < 365 * 86_400_000);

        Self::Progress {
            stars: total_stars,
            max_stars: total_max,
            areas,
            remaining_ms,
        }
    }
}

impl SeaSummary {
    /// 按契约提取本期冥歌海墟·再生海域（07–11 海隙 + 12 无尽湍渊）记录：仅明确有分数或阵容视作「有记录」。
    fn from_record(record: Option<&KuroSlashRecord>) -> Self {
        let Some(record) = record else {
            return Self::Unavailable;
        };
        if record.is_unlock == Some(false) {
            return Self::Locked;
        }
        let Some(difficulties) = record.difficulty_list.as_deref() else {
            return Self::Unavailable;
        };

        let mut stages = [
            SeaStageSummary {
                floor: 7,
                recorded: false,
            },
            SeaStageSummary {
                floor: 8,
                recorded: false,
            },
            SeaStageSummary {
                floor: 9,
                recorded: false,
            },
            SeaStageSummary {
                floor: 10,
                recorded: false,
            },
            SeaStageSummary {
                floor: 11,
                recorded: false,
            },
            SeaStageSummary {
                floor: 12,
                recorded: false,
            },
        ];

        // 库街区接口将再生海域拆分为多个难度项（海隙 7–11 关与无尽湍渊第 12 关），需合并遍历。
        let mut matched_any_stage = false;
        let mut total_score = 0_u64;
        for diff in difficulties {
            let Some(challenges) = diff.challenge_list.as_deref() else {
                continue;
            };
            let mut diff_matched = false;
            let mut diff_sum_score = 0_u64;
            for ch in challenges {
                let Some(id) = ch.challenge_id else {
                    continue;
                };
                if !(7..=12).contains(&id) {
                    continue;
                }
                diff_matched = true;
                matched_any_stage = true;
                let has_score = ch.score.is_some_and(|s| s > 0);
                let has_lineup = ch.half_list.as_deref().is_some_and(|halves| {
                    halves.iter().flatten().any(|half| {
                        half.score.is_some_and(|s| s > 0)
                            || half.role_list.as_deref().is_some_and(|r| !r.is_empty())
                    })
                });
                let idx = (id - 7) as usize;
                stages[idx].recorded |= has_score || has_lineup;
                diff_sum_score += ch.score.unwrap_or(0);
            }
            if diff_matched {
                total_score += diff.all_score.unwrap_or(diff_sum_score);
            }
        }

        if !matched_any_stage {
            return Self::Unavailable;
        }

        let remaining_ms = record
            .season_end_time
            .filter(|&ms| ms > 0 && ms < 365 * 86_400_000);
        Self::Progress {
            total_score,
            stages,
            remaining_ms,
        }
    }
}

/// 将库洛接口返回的赛季剩余毫秒数格式化为紧凑中文倒计时（供底栏深塔/海墟右下角对齐展示）。
fn format_challenge_remaining(ms: i64) -> String {
    let total_mins = (ms / 60_000).max(1);
    let days = total_mins / 1_440;
    let hours = (total_mins % 1_440) / 60;
    let mins = total_mins % 60;
    if days > 0 && hours > 0 {
        format!("剩余 {days} 天 {hours} 小时")
    } else if days > 0 {
        format!("剩余 {days} 天")
    } else if hours > 0 {
        format!("剩余 {hours} 小时 {mins} 分")
    } else {
        format!("剩余 {mins} 分钟")
    }
}

// ── 每日 L 型卡片数据入参 ────────────────────────────────────────────────────

struct DailyLCardData {
    nickname: String,
    uid: String,
    avatar: Option<Image>,
    energy_current: Option<i64>,
    energy_total: Option<i64>,
    full_at_label: String,
    push_enabled: Option<bool>,
    store_current: Option<i64>,
    store_total: Option<i64>,
    liveness_current: Option<i64>,
    liveness_total: Option<i64>,
    weekly_remaining: Option<i64>,
    weekly_limit: Option<i64>,
    battle_pass_level: Option<i64>,
    weekly_frame_current: Option<i64>,
    weekly_frame_total: Option<i64>,
    tower: TowerSummary,
    sea: SeaSummary,
    status_note: Option<String>,
    custom_bundle: Option<DailyBackdropBundle>,
}

impl DailyLCardData {
    fn from_basic_daily(daily: &KuroDailyInfo) -> Self {
        let nickname = if daily.role_name.trim().is_empty() {
            "漂泊者".to_owned()
        } else {
            daily.role_name.chars().take(12).collect()
        };
        Self {
            nickname,
            uid: "--".to_owned(),
            avatar: None,
            energy_current: daily.energy_current,
            energy_total: daily.energy_total,
            full_at_label: "未返回".to_owned(),
            push_enabled: None,
            store_current: None,
            store_total: None,
            liveness_current: daily.liveness_current,
            liveness_total: daily.liveness_total,
            weekly_remaining: None,
            weekly_limit: None,
            battle_pass_level: daily.battle_pass.first().and_then(|item| item.current),
            weekly_frame_current: daily.weekly_frame.as_ref().and_then(|item| item.current),
            weekly_frame_total: daily.weekly_frame.as_ref().and_then(|item| item.total),
            tower: TowerSummary::Unavailable,
            sea: SeaSummary::Unavailable,
            status_note: None,
            custom_bundle: None,
        }
    }

    fn from_presentation(
        view: &DailyPresentation,
        artwork: Option<&RgbaImage>,
        background_warning: bool,
        avatar: Option<&AvatarFrame>,
    ) -> Result<Self> {
        let nickname: String = if view.daily.role_name.trim().is_empty() {
            "漂泊者".to_owned()
        } else {
            view.daily.role_name.chars().take(12).collect()
        };
        let full_at_label = compact_recharge_label(
            view.daily.energy_full_at,
            view.checked_at,
            &view.preferences.timezone,
        )?;
        let checked_compact = compact_checked_at(view.checked_at, &view.preferences.timezone)?;
        let status_note = Some(if background_warning {
            format!("自定义壁纸异常已回退 · 核对 {checked_compact}")
        } else {
            format!("数据核对 · {checked_compact}")
        });

        Ok(Self {
            nickname,
            uid: view.game_uid.clone(),
            avatar: avatar
                .and_then(|frame| frame.real_image())
                .and_then(rgba_to_canvas_image),
            energy_current: view.daily.energy_current,
            energy_total: view.daily.energy_total,
            full_at_label,
            push_enabled: Some(view.stamina_push_enabled),
            store_current: view.account.store_energy,
            store_total: view.account.store_energy_limit,
            liveness_current: view.daily.liveness_current,
            liveness_total: view.daily.liveness_total,
            weekly_remaining: view.account.weekly_instance_count,
            weekly_limit: view.account.weekly_instance_limit,
            battle_pass_level: view.daily.battle_pass.first().and_then(|item| item.current),
            weekly_frame_current: view
                .daily
                .weekly_frame
                .as_ref()
                .and_then(|item| item.current),
            weekly_frame_total: view.daily.weekly_frame.as_ref().and_then(|item| item.total),
            tower: TowerSummary::from_record(view.tower.as_ref()),
            sea: SeaSummary::from_record(view.slash.as_ref()),
            status_note,
            custom_bundle: artwork.map(cached_custom_daily_bundle),
        })
    }
}

fn compact_recharge_label(
    full_at: Option<i64>,
    now: DateTime<Utc>,
    timezone: &str,
) -> Result<String> {
    let zone: Tz = timezone
        .parse()
        .map_err(|_| anyhow::anyhow!("已保存的 IANA 时区无效，请重新设置时区"))?;
    let Some(full) = full_at.and_then(|n| DateTime::from_timestamp(n, 0)) else {
        return Ok("未返回".into());
    };
    if full <= now {
        return Ok("已回满".into());
    }
    let local = full.with_timezone(&zone);
    let today = now.with_timezone(&zone).date_naive();
    let day = if local.date_naive() == today {
        "今天".to_owned()
    } else if today.checked_add_signed(Duration::days(1)) == Some(local.date_naive()) {
        "明天".to_owned()
    } else {
        local.format("%m-%d").to_string()
    };
    Ok(format!("{day} {}", local.format("%H:%M")))
}

fn compact_checked_at(instant: DateTime<Utc>, timezone: &str) -> Result<String> {
    let zone: Tz = timezone
        .parse()
        .map_err(|_| anyhow::anyhow!("已保存的 IANA 时区无效，请重新设置时区"))?;
    Ok(instant
        .with_timezone(&zone)
        .format("%Y-%m-%d %H:%M %Z")
        .to_string())
}

// ── 预烘焙液态玻璃模板缓存（首次渲染一次性烘焙，运行期纯内存素材拼贴） ────────

/// 5 块固定主玻璃容器的几何布局（顺序与烘焙逻辑严格一致）。
const FIXED_GLASS_PANELS: [(Rect, f32, GlassTone); 5] = [
    (Rect::new(52.0, 44.0, 438.0, 94.0), 47.0, GlassTone::Capsule),
    (
        Rect::new(52.0, 158.0, 438.0, 444.0),
        30.0,
        GlassTone::Primary,
    ),
    (
        Rect::new(52.0, 622.0, 438.0, 270.0),
        30.0,
        GlassTone::Primary,
    ),
    (
        Rect::new(52.0, 912.0, 736.0, 122.0),
        28.0,
        GlassTone::Primary,
    ),
    (
        Rect::new(812.0, 912.0, 736.0, 122.0),
        28.0,
        GlassTone::Primary,
    ),
];

const SEA_TILE_PAD: i32 = 16;

/// 某一壁纸对应的完整预烘焙底板套件（默认壁纸与自定义壁纸共用同一套零计算拼贴流水线）。
struct DailyBackdropBundle {
    /// 完整预烘焙静态底图（壁纸 + 暗角 + 6 块完整模糊液态玻璃与投影 + 静态图标/标题/页脚）。
    base: Image,
    /// 预模糊壁纸底图（供右下角动态宽度时间胶囊取样）。
    blurred_backdrop: Image,
    /// 6 枚海墟徽记的预烘焙成品切片（含投影与精确背景模糊取样，激活/未激活各 6 枚）。
    sea_tiles_active: Vec<Image>,
    sea_tiles_inactive: Vec<Image>,
}

struct DailyTemplates {
    /// 默认壁纸完整预烘焙底板套件。
    default_bundle: DailyBackdropBundle,
    /// 自定义壁纸共用的 6 块固定投影透明叠层。
    custom_shadow_layer: Image,
    /// 自定义壁纸共用的 6 块玻璃膜/高光描边 + 全部静态图标/标题/页脚透明叠层。
    custom_chrome_overlay: Image,
    /// 自定义壁纸下海墟小徽记（68×68）的共享投影与两态玻璃前景叠层（07–11 紫玻璃，12 无尽绯红玻璃）。
    custom_sea_tile_shadow: Image,
    custom_sea_fx_active: Image,
    custom_sea_fx_inactive: Image,
    custom_sea_fx_endless_active: Image,
    custom_sea_fx_endless_inactive: Image,
    /// 预缩放与预着染的小图标，避免每次请求重复 Lanczos3 缩放与像素着染。
    tower_star_lit: Option<Image>,
    tower_star_dim: Option<Image>,
    sea_star_lit: Option<Image>,
    sea_star_endless_lit: Option<Image>,
}

static DAILY_TEMPLATES: LazyLock<DailyTemplates> = LazyLock::new(bake_daily_templates);

/// 基于壁纸与共享玻璃叠层烘焙一套完整底板（默认壁纸启动首次烘焙一次；自定义壁纸按指纹命中 LRU 复用）。
#[allow(clippy::too_many_arguments)]
fn bake_backdrop_bundle(
    wallpaper: Option<&Image>,
    assets: &DailyKitAssets,
    shadow_layer: &Image,
    chrome_overlay: &Image,
    sea_tile_shadow: &Image,
    sea_fx_active: &Image,
    sea_fx_inactive: &Image,
    sea_fx_endless_active: &Image,
    sea_fx_endless_inactive: &Image,
) -> DailyBackdropBundle {
    let mut bg_canvas = Canvas::new(
        DAILY_CARD_WIDTH,
        DAILY_CARD_HEIGHT,
        Color::from_hex(0x10161D),
    )
    .expect("daily backdrop base");
    draw_wallpaper(&mut bg_canvas, wallpaper, assets);
    let blurred_backdrop = build_blurred_backdrop(&bg_canvas);
    draw_subtle_vignette(&mut bg_canvas);

    bg_canvas.paste(shadow_layer, 0, 0);
    paste_blurred_panel_slices(&mut bg_canvas, &blurred_backdrop);
    bg_canvas.paste(chrome_overlay, 0, 0);
    let base = bg_canvas.into_image();

    let mut sea_tiles_active = Vec::with_capacity(6);
    let mut sea_tiles_inactive = Vec::with_capacity(6);
    for i in 0..6 {
        let bx = 1052.0 + (i as f32) * 79.0;
        let is_endless = i == 5;
        let fx_on = if is_endless {
            sea_fx_endless_active
        } else {
            sea_fx_active
        };
        let fx_off = if is_endless {
            sea_fx_endless_inactive
        } else {
            sea_fx_inactive
        };
        for (is_active, out_vec) in [
            (true, &mut sea_tiles_active),
            (false, &mut sea_tiles_inactive),
        ] {
            let mut c = Canvas::transparent(100, 100).expect("daily sea tile");
            c.paste(sea_tile_shadow, 0, 0);
            if let Ok(slice) = blurred_backdrop.crop(bx as u32, 926, 68, 68) {
                let mut local = Canvas::from_image(slice);
                local.paste(if is_active { fx_on } else { fx_off }, 0, 0);
                c.paste_rounded(
                    &local.into_image(),
                    SEA_TILE_PAD,
                    SEA_TILE_PAD,
                    Radius::uniform(18.0),
                );
            }
            out_vec.push(c.into_image());
        }
    }

    DailyBackdropBundle {
        base,
        blurred_backdrop,
        sea_tiles_active,
        sea_tiles_inactive,
    }
}

fn bake_daily_templates() -> DailyTemplates {
    let assets = &*DAILY_KIT_ASSETS;
    let fonts = wuwann_font_book();

    // 1. 烘焙 6 块固定玻璃容器的共享投影层与共享玻璃前景/静态文案层（默认与自定义壁纸共用）
    let mut shadow_canvas =
        Canvas::transparent(DAILY_CARD_WIDTH, DAILY_CARD_HEIGHT).expect("daily shadow layer");
    let mut chrome_canvas =
        Canvas::transparent(DAILY_CARD_WIDTH, DAILY_CARD_HEIGHT).expect("daily chrome overlay");
    for &(rect, radius, tone) in &FIXED_GLASS_PANELS {
        bake_panel_shadow(&mut shadow_canvas, rect, radius, tone);
        bake_panel_glass_overlay(&mut chrome_canvas, rect, radius, tone);
    }
    draw_static_chrome_on(&mut chrome_canvas, fonts, assets);

    let custom_shadow_layer = shadow_canvas.into_image();
    let custom_chrome_overlay = chrome_canvas.into_image();

    // 2. 预烘焙海墟 6 枚徽记的共享投影与两态前景玻璃膜
    let sample_tile = Rect::new(1052.0, 926.0, 68.0, 68.0);
    let mut tile_shadow_c = Canvas::transparent(100, 100).expect("sea tile shadow");
    bake_panel_shadow_at(
        &mut tile_shadow_c,
        sample_tile,
        18.0,
        GlassTone::VioletActive,
        SEA_TILE_PAD as f32,
        SEA_TILE_PAD as f32,
    );
    let custom_sea_tile_shadow = tile_shadow_c.into_image();

    let mut fx_active_c = Canvas::transparent(68, 68).expect("sea fx active");
    bake_panel_glass_overlay_local(&mut fx_active_c, sample_tile, 18.0, GlassTone::VioletActive);
    let custom_sea_fx_active = fx_active_c.into_image();

    let mut fx_inactive_c = Canvas::transparent(68, 68).expect("sea fx inactive");
    bake_panel_glass_overlay_local(
        &mut fx_inactive_c,
        sample_tile,
        18.0,
        GlassTone::SubtleClear,
    );
    let custom_sea_fx_inactive = fx_inactive_c.into_image();

    let endless_tile = Rect::new(1052.0 + 5.0 * 79.0, 926.0, 68.0, 68.0);
    let mut fx_endless_active_c = Canvas::transparent(68, 68).expect("sea fx endless active");
    bake_panel_glass_overlay_local(
        &mut fx_endless_active_c,
        endless_tile,
        18.0,
        GlassTone::CrimsonActive,
    );
    let custom_sea_fx_endless_active = fx_endless_active_c.into_image();

    let mut fx_endless_inactive_c = Canvas::transparent(68, 68).expect("sea fx endless inactive");
    bake_panel_glass_overlay_local(
        &mut fx_endless_inactive_c,
        endless_tile,
        18.0,
        GlassTone::CrimsonInactive,
    );
    let custom_sea_fx_endless_inactive = fx_endless_inactive_c.into_image();

    // 3. 拼装默认壁纸完整静态底板与 12 枚海墟成品切片
    let default_bundle = bake_backdrop_bundle(
        None,
        assets,
        &custom_shadow_layer,
        &custom_chrome_overlay,
        &custom_sea_tile_shadow,
        &custom_sea_fx_active,
        &custom_sea_fx_inactive,
        &custom_sea_fx_endless_active,
        &custom_sea_fx_endless_inactive,
    );

    let tower_star_lit = crate::render::theme::tower_star_icon()
        .and_then(|img| {
            img.resize_fit(12, 12, FitMode::Contain, ResizeFilter::Lanczos3)
                .ok()
        })
        .and_then(|img| tint_alpha_mask(&img, GLASS_GOLD.with_alpha(250)));
    let tower_star_dim = crate::render::theme::tower_star_icon()
        .and_then(|img| {
            img.resize_fit(12, 12, FitMode::Contain, ResizeFilter::Lanczos3)
                .ok()
        })
        .and_then(|img| tint_alpha_mask(&img, Color::rgba(255, 255, 255, 58)));
    let sea_star_lit = assets
        .sea_star
        .as_ref()
        .and_then(|img| {
            img.resize_fit(18, 18, FitMode::Contain, ResizeFilter::Lanczos3)
                .ok()
        })
        .and_then(|img| tint_alpha_mask(&img, GLASS_VIOLET_BRIGHT));
    let sea_star_endless_lit = assets
        .sea_star
        .as_ref()
        .and_then(|img| {
            img.resize_fit(18, 18, FitMode::Contain, ResizeFilter::Lanczos3)
                .ok()
        })
        .and_then(|img| tint_alpha_mask(&img, Color::rgba(255, 198, 210, 252)));

    DailyTemplates {
        default_bundle,
        custom_shadow_layer,
        custom_chrome_overlay,
        custom_sea_tile_shadow,
        custom_sea_fx_active,
        custom_sea_fx_inactive,
        custom_sea_fx_endless_active,
        custom_sea_fx_endless_inactive,
        tower_star_lit,
        tower_star_dim,
        sea_star_lit,
        sea_star_endless_lit,
    }
}

/// 将 6 块固定容器对应的预模糊壁纸圆角切片贴到画布上。
fn paste_blurred_panel_slices(canvas: &mut Canvas, blurred_backdrop: &Image) {
    for &(rect, radius, _) in &FIXED_GLASS_PANELS {
        let x = rect.x.round() as i32;
        let y = rect.y.round() as i32;
        let w = rect.width.round().max(1.0) as u32;
        let h = rect.height.round().max(1.0) as u32;
        let r = radius.min(rect.width / 2.0).min(rect.height / 2.0);
        let crop_x = x.clamp(0, (blurred_backdrop.width() as i32 - 1).max(0)) as u32;
        let crop_y = y.clamp(0, (blurred_backdrop.height() as i32 - 1).max(0)) as u32;
        let crop_w = w
            .min(blurred_backdrop.width().saturating_sub(crop_x))
            .max(1);
        let crop_h = h
            .min(blurred_backdrop.height().saturating_sub(crop_y))
            .max(1);
        if let Ok(slice) = blurred_backdrop.crop(crop_x, crop_y, crop_w, crop_h) {
            canvas.paste_rounded(&slice, x, y, Radius::uniform(r));
        }
    }
}

/// 自定义壁纸完整预烘焙底板硬盘缓存（`.rawpack` 单文件打包整板 + 模糊层 + 12 枚海墟切片）：
/// 直接对原始 `&RgbaImage` 计算内容指纹，命中硬盘后零 PNG 解码直读拼贴，用完即释放，进程常驻内存为零。
fn cached_custom_daily_bundle(artwork: &RgbaImage) -> DailyBackdropBundle {
    let key = format!(
        "{:016x}:{}x{}",
        raw_rgba_fast_fingerprint(artwork.width(), artwork.height(), artwork.as_raw()),
        artwork.width(),
        artwork.height()
    );
    let mut images =
        crate::render::disk_cache::get_or_bake_template_pack("daily_bg_v3", &key, 14, || {
            let templates = &*DAILY_TEMPLATES;
            let assets = &*DAILY_KIT_ASSETS;
            let wallpaper_img = rgba_to_canvas_image(artwork);
            let baked = bake_backdrop_bundle(
                wallpaper_img.as_ref(),
                assets,
                &templates.custom_shadow_layer,
                &templates.custom_chrome_overlay,
                &templates.custom_sea_tile_shadow,
                &templates.custom_sea_fx_active,
                &templates.custom_sea_fx_inactive,
                &templates.custom_sea_fx_endless_active,
                &templates.custom_sea_fx_endless_inactive,
            );
            let mut pack = Vec::with_capacity(14);
            pack.push(baked.base);
            pack.push(baked.blurred_backdrop);
            pack.extend(baked.sea_tiles_active);
            pack.extend(baked.sea_tiles_inactive);
            pack
        });

    debug_assert_eq!(images.len(), 14);
    let sea_tiles_inactive = images.split_off(8);
    let sea_tiles_active = images.split_off(2);
    let blurred_backdrop = images.pop().expect("blurred_backdrop present");
    let base = images.pop().expect("base present");
    DailyBackdropBundle {
        base,
        blurred_backdrop,
        sea_tiles_active,
        sea_tiles_inactive,
    }
}

/// 绘制全部坐标与内容 100% 固定的静态装饰、图标、分隔线与标题文字（烘焙阶段仅执行一次）。
fn draw_static_chrome_on(canvas: &mut Canvas, fonts: &FontBook, assets: &DailyKitAssets) {
    // 顶部玩家胶囊静态元素（头像底圆与微光环 + UID 金标）
    let av_d = 70_u32;
    let av_cx = 64.0 + av_d as f32 / 2.0;
    let av_cy = 56.0 + av_d as f32 / 2.0;
    canvas.fill_circle(
        av_cx,
        av_cy,
        av_d as f32 / 2.0,
        Color::rgba(255, 255, 255, 24),
    );
    canvas.stroke_circle(
        av_cx,
        av_cy,
        av_d as f32 / 2.0 + 0.8,
        Stroke::new(1.8, Color::rgba(255, 255, 255, 165)),
    );
    draw_text_with(
        canvas,
        fonts,
        "UID",
        153.0,
        102.0,
        &TextStyle::new(17.0, GLASS_GOLD)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold),
    );

    // 左上结晶波片主卡静态元素
    canvas.fill_circle(98.0, 204.0, 22.0, Color::rgba(255, 255, 255, 20));
    canvas.stroke_circle(
        98.0,
        204.0,
        22.0,
        Stroke::new(1.0, Color::rgba(255, 255, 255, 58)),
    );
    if let Some(icon) = assets.energy_crystal.as_ref()
        && let Ok(resized) = icon.resize_fit(38, 38, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(&resized, 79, 185);
    }
    draw_text_with(
        canvas,
        fonts,
        "结晶波片",
        132.0,
        190.0,
        &TextStyle::new(27.0, GLASS_WHITE).weight(FontWeight::Bold),
    );
    draw_text_with(
        canvas,
        fonts,
        "预计回满",
        80.0,
        388.0,
        &TextStyle::new(20.0, GLASS_MUTED).weight(FontWeight::Medium),
    );
    canvas.stroke_line(
        Point::new(80.0, 434.0),
        Point::new(462.0, 434.0),
        Stroke::new(1.0, Color::rgba(255, 255, 255, 34)),
    );
    let sub_y = 452.0;
    let sub_w = 184.0;
    let sub_h = 128.0;
    let left_sub = Rect::new(78.0, sub_y, sub_w, sub_h);
    let right_sub = Rect::new(278.0, sub_y, sub_w, sub_h);
    draw_inset_glass_tile(canvas, left_sub, 18.0);
    draw_inset_glass_tile(canvas, right_sub, 18.0);
    if let Some(icon) = assets.storage_crystal.as_ref()
        && let Ok(resized) = icon.resize_fit(28, 28, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(
            &resized,
            (left_sub.x + 14.0) as i32,
            (left_sub.y + 14.0) as i32,
        );
    }
    draw_text_with(
        canvas,
        fonts,
        "结晶单质",
        left_sub.x + 48.0,
        left_sub.y + 17.0,
        &TextStyle::new(19.5, GLASS_WHITE_SOFT).weight(FontWeight::SemiBold),
    );
    if let Some(icon) = assets.activity_icon.as_ref()
        && let Ok(resized) = icon.resize_fit(28, 28, FitMode::Contain, ResizeFilter::Lanczos3)
    {
        canvas.paste(
            &resized,
            (right_sub.x + 14.0) as i32,
            (right_sub.y + 14.0) as i32,
        );
    }
    draw_text_with(
        canvas,
        fonts,
        "活跃度",
        right_sub.x + 48.0,
        right_sub.y + 17.0,
        &TextStyle::new(19.5, GLASS_WHITE_SOFT).weight(FontWeight::SemiBold),
    );

    // 左下周常卡静态元素
    draw_text_with(
        canvas,
        fonts,
        "战歌重奏",
        80.0,
        646.0,
        &TextStyle::new(24.0, GLASS_WHITE).weight(FontWeight::SemiBold),
    );
    draw_text_with(
        canvas,
        fonts,
        "本周剩余",
        80.0,
        680.0,
        &TextStyle::new(16.5, GLASS_MUTED).weight(FontWeight::Medium),
    );
    canvas.stroke_line(
        Point::new(80.0, 718.0),
        Point::new(462.0, 718.0),
        Stroke::new(1.0, Color::rgba(255, 255, 255, 30)),
    );
    draw_text_with(
        canvas,
        fonts,
        "先约电台",
        80.0,
        748.0,
        &TextStyle::new(24.0, GLASS_WHITE).weight(FontWeight::SemiBold),
    );
    canvas.stroke_line(
        Point::new(80.0, 806.0),
        Point::new(462.0, 806.0),
        Stroke::new(1.0, Color::rgba(255, 255, 255, 30)),
    );
    draw_text_with(
        canvas,
        fonts,
        "周度游历",
        80.0,
        836.0,
        &TextStyle::new(24.0, GLASS_WHITE).weight(FontWeight::SemiBold),
    );

    // 底部逆境深塔静态元素
    draw_text_with(
        canvas,
        fonts,
        "逆境深塔",
        78.0,
        926.0,
        &TextStyle::new(25.0, GLASS_WHITE).weight(FontWeight::Bold),
    );
    draw_text_with(
        canvas,
        fonts,
        "深境区",
        79.0,
        1004.0,
        &TextStyle::new(16.0, GLASS_MUTED).weight(FontWeight::Medium),
    );
    canvas.stroke_line(
        Point::new(230.0, 932.0),
        Point::new(230.0, 1014.0),
        Stroke::new(1.0, Color::rgba(255, 255, 255, 34)),
    );

    // 底部冥歌海墟静态元素
    draw_text_with(
        canvas,
        fonts,
        "冥歌海墟",
        838.0,
        926.0,
        &TextStyle::new(25.0, GLASS_WHITE).weight(FontWeight::Bold),
    );
    draw_text_with(
        canvas,
        fonts,
        "再生海域",
        839.0,
        1004.0,
        &TextStyle::new(16.0, GLASS_MUTED).weight(FontWeight::Medium),
    );
    canvas.stroke_line(
        Point::new(1028.0, 932.0),
        Point::new(1028.0, 1014.0),
        Stroke::new(1.0, Color::rgba(255, 255, 255, 34)),
    );

    // 底部居中悬浮 nuono 品牌字标
    draw_floating_nuono_footer(canvas);
}

// ── 核心 1600 × 1080 Apple Liquid Glass 模板拼贴流水线 ────────────────────────

fn render_daily_l_canvas(data: &DailyLCardData, fonts: &FontBook) -> Result<Canvas> {
    let templates = &*DAILY_TEMPLATES;
    let bundle = data
        .custom_bundle
        .as_ref()
        .unwrap_or(&templates.default_bundle);

    // 默认壁纸与自定义壁纸走同一套单次拷贝底板拼贴（6.9 MB 内存拷贝约 0.4 ms）。
    let mut canvas = Canvas::from_image(bundle.base.clone());

    // 仅绘制动态数据：头像/昵称/UID、波片与进度条、周常数值、深塔/海墟进度与状态胶囊。
    draw_top_glass_header_dynamic(&mut canvas, fonts, data);
    draw_energy_glass_card_dynamic(&mut canvas, fonts, data);
    draw_weekly_glass_card_dynamic(&mut canvas, fonts, data);
    draw_tower_glass_card_dynamic(&mut canvas, fonts, &data.tower, templates);
    draw_sea_glass_card_dynamic(&mut canvas, fonts, &data.sea, templates, bundle);

    if let Some(note) = data.status_note.as_deref() {
        draw_status_note_pill(&mut canvas, &bundle.blurred_backdrop, fonts, note);
    }

    Ok(canvas)
}

/// 判断图片是否为带透明底的角色立绘抠图（四个角至少两角全透明即视作抠图）。
fn is_transparent_cutout(img: &Image) -> bool {
    let w = img.width() as usize;
    let h = img.height() as usize;
    if w < 2 || h < 2 {
        return false;
    }
    let bytes = img.as_premultiplied_rgba8();
    let corners = [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)];
    let transparent_corners = corners
        .into_iter()
        .filter(|&(x, y)| bytes[(y * w + x) * 4 + 3] < 16)
        .count();
    transparent_corners >= 2
}

/// 铺设全幅 `1600 × 1080` 壁纸：
/// - 竖图或透明角色立绘：直接铺设深炭黑纯净暗景并右侧装裱角色，绝不叠加默认卡提希娅壁纸避免双角色冲突；
/// - 自定义横图壁纸：居中 Cover 满铺；
/// - 未指定角色且无共享图时：回退内置默认横图壁纸。
fn draw_wallpaper(canvas: &mut Canvas, wallpaper: Option<&Image>, assets: &DailyKitAssets) {
    let w = DAILY_CARD_WIDTH;
    let h = DAILY_CARD_HEIGHT;
    let use_portrait_stage =
        wallpaper.is_some_and(|img| img.height() > img.width() || is_transparent_cutout(img));

    if use_portrait_stage {
        let dark_bg =
            LinearGradient::new(Point::new(0.0, 0.0), Point::new(w as f32 * 0.35, h as f32))
                .stop(0.0, Color::from_hex(0x161B24))
                .stop(0.55, Color::from_hex(0x0E1219))
                .stop(1.0, Color::from_hex(0x090C11));
        canvas.fill_linear_gradient(
            Rect::new(0.0, 0.0, w as f32, h as f32),
            Radius::ZERO,
            &dark_bg,
        );

        if let Some(portrait) = wallpaper
            && let Ok(fitted) =
                portrait.resize_fit(980, 960, FitMode::Contain, ResizeFilter::Lanczos3)
        {
            let px = (520.0 + (1020.0 - fitted.width() as f32) / 2.0).round() as i32;
            let py = ((920.0 - fitted.height() as f32) / 2.0 + 36.0).round() as i32;
            canvas.paste(&fitted, px, py);
        }
    } else if let Some(bg_img) = wallpaper.or(assets.default_bg.as_ref())
        && let Ok(fitted) = bg_img.resize_fit(w, h, FitMode::Cover, ResizeFilter::Lanczos3)
    {
        canvas.paste(&fitted, 0, 0);
    }
}

/// 生成整张壁纸的柔滑高斯模糊版本（半分辨率 SIMD 高斯模糊 + Lanczos3 还原，无边缘漏暗）。
fn build_blurred_backdrop(canvas: &Canvas) -> Image {
    let snapshot = Image::from_premultiplied_rgba8(
        canvas.width(),
        canvas.height(),
        canvas.as_premultiplied_rgba8().to_vec(),
    );
    let Ok(full) = snapshot else {
        return Canvas::new(
            DAILY_CARD_WIDTH,
            DAILY_CARD_HEIGHT,
            Color::from_hex(0x161D24),
        )
        .expect("fallback backdrop")
        .into_image();
    };
    let half_w = DAILY_CARD_WIDTH / 2;
    let half_h = DAILY_CARD_HEIGHT / 2;
    if let Ok(small) = full.resize_exact(half_w, half_h, ResizeFilter::Bilinear) {
        let mut blur_canvas = Canvas::from_image(small);
        if blur_canvas.blur(20).is_ok()
            && let Ok(restored) = blur_canvas.into_image().resize_exact(
                DAILY_CARD_WIDTH,
                DAILY_CARD_HEIGHT,
                ResizeFilter::Bilinear,
            )
        {
            return restored;
        }
    }
    full
}

/// 极克制的上下边缘渐隐，仅保证底部 `nuono` 字标与顶栏呼吸感，不发灰不抢壁纸光彩。
fn draw_subtle_vignette(canvas: &mut Canvas) {
    let w = DAILY_CARD_WIDTH as f32;
    let h = DAILY_CARD_HEIGHT as f32;
    let top = LinearGradient::vertical(
        0.0,
        140.0,
        Color::rgba(8, 12, 18, 78),
        Color::rgba(8, 12, 18, 0),
    );
    canvas.fill_linear_gradient(Rect::new(0.0, 0.0, w, 140.0), Radius::ZERO, &top);
    let bottom = LinearGradient::vertical(
        h - 140.0,
        h,
        Color::rgba(8, 12, 18, 0),
        Color::rgba(8, 12, 18, 108),
    );
    canvas.fill_linear_gradient(Rect::new(0.0, h - 140.0, w, 140.0), Radius::ZERO, &bottom);
}

/// 液态玻璃材质风格预设。
#[derive(Clone, Copy)]
enum GlassTone {
    /// 主卡标准深熏透光玻璃（任何亮暗壁纸下白字与金字均具备极佳对比度）。
    Primary,
    /// 轻盈胶囊玻璃（用于顶部玩家栏、鸣潮标志与时间戳微胶囊）。
    Capsule,
    /// 星紫透光玻璃（用于海墟 07–11 关已记录徽记）。
    VioletActive,
    /// 绯红透光玻璃（用于海墟第 12 关无尽湍渊已记录徽记）。
    CrimsonActive,
    /// 轻绯红透光玻璃（用于海墟第 12 关无尽湍渊未记录徽记，与常规关形成区分）。
    CrimsonInactive,
    /// 超轻清晰玻璃（用于子卡槽位与海墟未记录关卡）。
    SubtleClear,
}

/// 计算当前玻璃面板相对于画布正中光源的单位外扩向量与距离系数。
fn light_direction_for_rect(rect: Rect) -> (f32, f32, f32) {
    let light_x = DAILY_CARD_WIDTH as f32 / 2.0;
    let light_y = DAILY_CARD_HEIGHT as f32 / 2.0;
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
    let max_dist = light_x.hypot(light_y).max(1.0);
    let dist_factor = (dist / max_dist).clamp(0.32, 1.0);
    (ux, uy, dist_factor)
}

/// 烘焙阶段专用：在目标画布绝对坐标处渲染单个容器的双层方向性柔和投影。
fn bake_panel_shadow(canvas: &mut Canvas, rect: Rect, radius: f32, tone: GlassTone) {
    bake_panel_shadow_at(canvas, rect, radius, tone, rect.x, rect.y);
}

fn bake_panel_shadow_at(
    canvas: &mut Canvas,
    rect: Rect,
    radius: f32,
    tone: GlassTone,
    draw_x: f32,
    draw_y: f32,
) {
    let r = radius.min(rect.width / 2.0).min(rect.height / 2.0);
    let (ux, uy, dist_factor) = light_direction_for_rect(rect);
    let (umbra_shift, penumbra_shift, umbra_blur, penumbra_blur, umbra_op, penumbra_op, pad) =
        match tone {
            GlassTone::Primary | GlassTone::Capsule => (
                18.0 * dist_factor,
                5.5 * dist_factor,
                15.0,
                5.0,
                0.44,
                0.28,
                44.0,
            ),
            GlassTone::VioletActive
            | GlassTone::CrimsonActive
            | GlassTone::CrimsonInactive
            | GlassTone::SubtleClear => (
                5.0 * dist_factor,
                1.8 * dist_factor,
                5.0,
                2.0,
                0.24,
                0.16,
                16.0,
            ),
        };
    let sw = (rect.width + pad * 2.0).ceil() as u32;
    let sh = (rect.height + pad * 2.0).ceil() as u32;
    let shadow_svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {sw} {sh}" width="{sw}" height="{sh}">
  <defs>
    <filter id="lsh1" x="-30%" y="-30%" width="160%" height="160%">
      <feGaussianBlur stdDeviation="{umbra_blur:.1}"/>
    </filter>
    <filter id="lsh2" x="-30%" y="-30%" width="160%" height="160%">
      <feGaussianBlur stdDeviation="{penumbra_blur:.1}"/>
    </filter>
  </defs>
  <rect x="{x1:.2}" y="{y1:.2}" width="{rw:.2}" height="{rh:.2}" rx="{r:.2}" ry="{r:.2}" fill="#04080E" fill-opacity="{umbra_op:.2}" filter="url(#lsh1)"/>
  <rect x="{x2:.2}" y="{y2:.2}" width="{rw:.2}" height="{rh:.2}" rx="{r:.2}" ry="{r:.2}" fill="#04080E" fill-opacity="{penumbra_op:.2}" filter="url(#lsh2)"/>
</svg>"##,
        x1 = pad + ux * umbra_shift,
        y1 = pad + uy * umbra_shift,
        x2 = pad + ux * penumbra_shift,
        y2 = pad + uy * penumbra_shift,
        rw = rect.width,
        rh = rect.height,
    );
    if let Ok(sh_icon) = SvgIcon::from_viewbox_padded(shadow_svg.as_bytes(), sw, sh, 0.0) {
        canvas.paste_svg(
            &sh_icon,
            (draw_x - pad).round() as i32,
            (draw_y - pad).round() as i32,
        );
    }
}

/// 烘焙阶段专用：生成单个容器的熏透膜 + 液态玻璃折射高光与方向性镜面描边，并贴入共享叠层画布。
fn bake_panel_glass_overlay(canvas: &mut Canvas, rect: Rect, radius: f32, tone: GlassTone) {
    let w = rect.width.round().max(1.0) as u32;
    let h = rect.height.round().max(1.0) as u32;
    let r = radius.min(rect.width / 2.0).min(rect.height / 2.0);
    let Ok(mut local) = Canvas::transparent(w, h) else {
        return;
    };
    bake_panel_glass_overlay_local(&mut local, rect, radius, tone);
    canvas.paste_rounded(
        &local.into_image(),
        rect.x.round() as i32,
        rect.y.round() as i32,
        Radius::uniform(r),
    );
}

fn bake_panel_glass_overlay_local(panel: &mut Canvas, rect: Rect, radius: f32, tone: GlassTone) {
    let w = rect.width.round().max(1.0) as u32;
    let h = rect.height.round().max(1.0) as u32;
    let r = radius.min(rect.width / 2.0).min(rect.height / 2.0);
    let (ux, uy, _) = light_direction_for_rect(rect);

    let (veil_top, veil_bot, sheen_top, rim_hi, rim_mid, rim_lo) = match tone {
        GlassTone::Primary => (
            Color::rgba(16, 22, 30, 124),
            Color::rgba(10, 15, 22, 152),
            0.18_f32,
            0.66_f32,
            0.14_f32,
            0.28_f32,
        ),
        GlassTone::Capsule => (
            Color::rgba(18, 24, 32, 114),
            Color::rgba(12, 16, 24, 138),
            0.21_f32,
            0.70_f32,
            0.16_f32,
            0.30_f32,
        ),
        GlassTone::VioletActive => (
            Color::rgba(130, 96, 206, 98),
            Color::rgba(48, 34, 84, 138),
            0.22_f32,
            0.74_f32,
            0.20_f32,
            0.34_f32,
        ),
        GlassTone::CrimsonActive => (
            Color::rgba(214, 54, 82, 118),
            Color::rgba(90, 18, 36, 152),
            0.24_f32,
            0.78_f32,
            0.22_f32,
            0.36_f32,
        ),
        GlassTone::CrimsonInactive => (
            Color::rgba(196, 52, 78, 36),
            Color::rgba(48, 12, 22, 78),
            0.12_f32,
            0.44_f32,
            0.12_f32,
            0.20_f32,
        ),
        GlassTone::SubtleClear => (
            Color::rgba(255, 255, 255, 16),
            Color::rgba(10, 14, 20, 44),
            0.10_f32,
            0.30_f32,
            0.08_f32,
            0.14_f32,
        ),
    };
    let veil = LinearGradient::vertical(0.0, rect.height, veil_top, veil_bot);
    panel.fill_linear_gradient(
        Rect::new(0.0, 0.0, rect.width, rect.height),
        Radius::ZERO,
        &veil,
    );

    let rim_color = match tone {
        GlassTone::VioletActive => "#EDE0FF",
        GlassTone::CrimsonActive | GlassTone::CrimsonInactive => "#FFD4DD",
        _ => "#FFFFFF",
    };
    let stroke_w = if matches!(tone, GlassTone::SubtleClear | GlassTone::CrimsonInactive) {
        1.0
    } else {
        1.4
    };
    let inner_r = (r - 1.6).max(1.0);
    let gx1 = (0.5 - ux * 0.5).clamp(0.0, 1.0);
    let gy1 = (0.5 - uy * 0.5).clamp(0.0, 1.0);
    let gx2 = (0.5 + ux * 0.5).clamp(0.0, 1.0);
    let gy2 = (0.5 + uy * 0.5).clamp(0.0, 1.0);
    let spec_cx = (50.0 - ux * 42.0).clamp(6.0, 94.0);
    let spec_cy = (50.0 - uy * 42.0).clamp(6.0, 94.0);

    let glass_fx_svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}">
  <defs>
    <linearGradient id="sheen" x1="{gx1:.2}" y1="{gy1:.2}" x2="{gx2:.2}" y2="{gy2:.2}">
      <stop offset="0%" stop-color="#FFFFFF" stop-opacity="{sheen_top}"/>
      <stop offset="32%" stop-color="#FFFFFF" stop-opacity="0.03"/>
      <stop offset="100%" stop-color="#FFFFFF" stop-opacity="0"/>
    </linearGradient>
    <radialGradient id="spec" cx="{spec_cx:.1}%" cy="{spec_cy:.1}%" r="62%">
      <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.18"/>
      <stop offset="100%" stop-color="#FFFFFF" stop-opacity="0"/>
    </radialGradient>
    <linearGradient id="rim" x1="{gx1:.2}" y1="{gy1:.2}" x2="{gx2:.2}" y2="{gy2:.2}">
      <stop offset="0%" stop-color="{rim_color}" stop-opacity="{rim_hi}"/>
      <stop offset="48%" stop-color="{rim_color}" stop-opacity="{rim_mid}"/>
      <stop offset="100%" stop-color="{rim_color}" stop-opacity="{rim_lo}"/>
    </linearGradient>
    <linearGradient id="inrim" x1="{gx1:.2}" y1="{gy1:.2}" x2="{gx2:.2}" y2="{gy2:.2}">
      <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.24"/>
      <stop offset="45%" stop-color="#FFFFFF" stop-opacity="0.02"/>
      <stop offset="100%" stop-color="#FFFFFF" stop-opacity="0.05"/>
    </linearGradient>
  </defs>
  <rect x="0" y="0" width="{w}" height="{h}" rx="{r:.2}" ry="{r:.2}" fill="url(#sheen)"/>
  <rect x="0" y="0" width="{w}" height="{h}" rx="{r:.2}" ry="{r:.2}" fill="url(#spec)"/>
  <rect x="1.8" y="1.8" width="{iw:.2}" height="{ih:.2}" rx="{inner_r:.2}" ry="{inner_r:.2}" fill="none" stroke="url(#inrim)" stroke-width="0.9"/>
  <rect x="0.7" y="0.7" width="{ow:.2}" height="{oh:.2}" rx="{or:.2}" ry="{or:.2}" fill="none" stroke="url(#rim)" stroke-width="{stroke_w}"/>
</svg>"##,
        iw = (rect.width - 3.6).max(1.0),
        ih = (rect.height - 3.6).max(1.0),
        ow = (rect.width - 1.4).max(1.0),
        oh = (rect.height - 1.4).max(1.0),
        or = (r - 0.7).max(1.0),
    );
    if let Ok(fx) = SvgIcon::from_viewbox_padded(glass_fx_svg.as_bytes(), w, h, 0.0) {
        panel.paste_svg(&fx, 0, 0);
    }
}

/// 零 SVG 实时绘制动态宽度胶囊液态玻璃（用于右下角数据核对时间微胶囊）。
fn draw_fast_capsule_glass(canvas: &mut Canvas, blurred_backdrop: &Image, rect: Rect, radius: f32) {
    let x = rect.x.round() as i32;
    let y = rect.y.round() as i32;
    let w = rect.width.round().max(1.0) as u32;
    let h = rect.height.round().max(1.0) as u32;
    let r = radius.min(rect.width / 2.0).min(rect.height / 2.0);
    let spec = ShadowSpec {
        radius_px: r.round().clamp(4.0, 32.0) as u32,
        pad_px: 14,
        umbra_blur: 8,
        penumbra_blur: 3,
        color: (4, 8, 14),
        umbra_alpha: 72,
        penumbra_alpha: 36,
    };
    if let Some(shadow) = cached_nine_slice_shadow(spec) {
        shadow.draw(canvas, rect, 0.0, 3.0);
    }

    let crop_x = x.clamp(0, (blurred_backdrop.width() as i32 - 1).max(0)) as u32;
    let crop_y = y.clamp(0, (blurred_backdrop.height() as i32 - 1).max(0)) as u32;
    let crop_w = w
        .min(blurred_backdrop.width().saturating_sub(crop_x))
        .max(1);
    let crop_h = h
        .min(blurred_backdrop.height().saturating_sub(crop_y))
        .max(1);
    if let Ok(slice) = blurred_backdrop.crop(crop_x, crop_y, crop_w, crop_h) {
        canvas.paste_rounded(&slice, x, y, Radius::uniform(r));
    }

    let veil = LinearGradient::vertical(
        rect.y,
        rect.y + rect.height,
        Color::rgba(18, 24, 32, 118),
        Color::rgba(12, 16, 24, 144),
    );
    canvas.fill_linear_gradient(rect, Radius::uniform(r), &veil);
    let sheen = LinearGradient::vertical(
        rect.y,
        rect.y + rect.height * 0.55,
        Color::rgba(255, 255, 255, 44),
        Color::rgba(255, 255, 255, 0),
    );
    canvas.fill_linear_gradient(rect, Radius::uniform(r), &sheen);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(r),
        Stroke::new(1.2, Color::rgba(255, 255, 255, 136)),
    );
}

/// 仅绘制顶部玩家胶囊内的动态元素（头像、昵称、UID 数值）。
fn draw_top_glass_header_dynamic(canvas: &mut Canvas, fonts: &FontBook, data: &DailyLCardData) {
    let av_d = 70_u32;
    let av_x = 64_i32;
    let av_y = 56_i32;
    let av_cx = av_x as f32 + av_d as f32 / 2.0;
    let av_cy = av_y as f32 + av_d as f32 / 2.0;
    if let Some(avatar) = &data.avatar {
        let _ = canvas.paste_circle(avatar, av_x, av_y, av_d);
        canvas.stroke_circle(
            av_cx,
            av_cy,
            av_d as f32 / 2.0 + 0.8,
            Stroke::new(1.8, Color::rgba(255, 255, 255, 165)),
        );
    } else {
        let initial = data
            .nickname
            .chars()
            .next()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "漂".to_owned());
        draw_text_with(
            canvas,
            fonts,
            &initial,
            av_cx,
            av_cy,
            &TextStyle::new(30.0, GLASS_GOLD)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::Center),
        );
    }

    draw_text_with(
        canvas,
        fonts,
        &data.nickname,
        152.0,
        58.0,
        &TextStyle::new(32.0, GLASS_WHITE)
            .weight(FontWeight::Bold)
            .max_width(314.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );
    draw_text_with(
        canvas,
        fonts,
        &data.uid,
        191.0,
        98.0,
        &TextStyle::new(22.0, GLASS_WHITE_SOFT)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::SemiBold),
    );
}

/// 仅绘制左侧上卡的动态元素：推送胶囊、波片数值/进度条、预计回满时间、结晶单质与活跃度数值。
fn draw_energy_glass_card_dynamic(canvas: &mut Canvas, fonts: &FontBook, data: &DailyLCardData) {
    // 推送开关圆润小胶囊
    if let Some(enabled) = data.push_enabled {
        let pill = Rect::new(340.0, 188.0, 124.0, 34.0);
        let (bg, border, dot, fg, label) = if enabled {
            (
                Color::rgba(138, 240, 200, 34),
                Color::rgba(138, 240, 200, 128),
                GLASS_MINT,
                GLASS_MINT_BRIGHT,
                "推送开启",
            )
        } else {
            (
                Color::rgba(255, 255, 255, 18),
                Color::rgba(255, 255, 255, 64),
                GLASS_SUBTLE,
                GLASS_MUTED,
                "推送关闭",
            )
        };
        canvas.fill_rounded_rect(pill, Radius::uniform(17.0), bg);
        canvas.stroke_rounded_rect(pill, Radius::uniform(17.0), Stroke::new(1.0, border));
        canvas.fill_circle(pill.x + 17.0, pill.y + 17.0, 4.0, dot);
        draw_text_with(
            canvas,
            fonts,
            label,
            pill.x + 30.0,
            pill.y + 17.0,
            &TextStyle::new(16.5, fg)
                .weight(FontWeight::SemiBold)
                .anchor(TextAnchor::LeftCenter),
        );
    }

    // 超大号结晶波片数字 + 动态贴合分母 `/ 240`
    let cur_str = data
        .energy_current
        .map_or_else(|| "--".to_owned(), |v| v.to_string());
    let tot_str = data
        .energy_total
        .map_or_else(|| "--".to_owned(), |v| v.to_string());
    let cur_metrics = draw_text_with(
        canvas,
        fonts,
        &cur_str,
        78.0,
        240.0,
        &TextStyle::new(102.0, GLASS_WHITE)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold),
    );
    draw_text_with(
        canvas,
        fonts,
        &format!("/ {tot_str}"),
        (78.0 + cur_metrics.width + 14.0).min(346.0),
        304.0,
        &TextStyle::new(32.0, GLASS_MUTED)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::SemiBold),
    );

    draw_liquid_progress_bar(
        canvas,
        Rect::new(80.0, 360.0, 382.0, 10.0),
        progress_ratio(data.energy_current, data.energy_total).unwrap_or(0.0),
        GLASS_MINT,
        GLASS_MINT_BRIGHT,
    );

    draw_text_with(
        canvas,
        fonts,
        &data.full_at_label,
        462.0,
        382.0,
        &TextStyle::new(27.0, GLASS_GOLD)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightTop)
            .max_width(260.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    let sub_y = 452.0;
    let sub_w = 184.0;
    let sub_h = 128.0;
    let left_sub = Rect::new(78.0, sub_y, sub_w, sub_h);
    let right_sub = Rect::new(278.0, sub_y, sub_w, sub_h);

    // 左子卡数值：结晶单质
    let store_cur = data
        .store_current
        .map_or_else(|| "--".to_owned(), |v| v.to_string());
    let store_tot = data
        .store_total
        .map_or_else(|| "--".to_owned(), |v| v.to_string());
    let sm = draw_text_with(
        canvas,
        fonts,
        &store_cur,
        left_sub.x + 16.0,
        left_sub.y + 50.0,
        &TextStyle::new(43.0, GLASS_WHITE)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold),
    );
    draw_text_with(
        canvas,
        fonts,
        &format!("/ {store_tot}"),
        (left_sub.x + 16.0 + sm.width + 6.0).min(left_sub.x + sub_w - 58.0),
        left_sub.y + 72.0,
        &TextStyle::new(20.0, GLASS_MUTED)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::SemiBold),
    );
    draw_liquid_progress_bar(
        canvas,
        Rect::new(
            left_sub.x + 16.0,
            left_sub.y + sub_h - 18.0,
            sub_w - 32.0,
            6.0,
        ),
        progress_ratio(data.store_current, data.store_total).unwrap_or(0.0),
        GLASS_MINT,
        GLASS_MINT_BRIGHT,
    );

    // 右子卡数值：活跃度
    let act_cur = data
        .liveness_current
        .map_or_else(|| "--".to_owned(), |v| v.to_string());
    let act_tot = data
        .liveness_total
        .map_or_else(|| "--".to_owned(), |v| v.to_string());
    let am = draw_text_with(
        canvas,
        fonts,
        &act_cur,
        right_sub.x + 16.0,
        right_sub.y + 50.0,
        &TextStyle::new(43.0, GLASS_GOLD)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold),
    );
    draw_text_with(
        canvas,
        fonts,
        &format!("/ {act_tot}"),
        (right_sub.x + 16.0 + am.width + 6.0).min(right_sub.x + sub_w - 58.0),
        right_sub.y + 72.0,
        &TextStyle::new(20.0, GLASS_MUTED)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::SemiBold),
    );
    draw_liquid_progress_bar(
        canvas,
        Rect::new(
            right_sub.x + 16.0,
            right_sub.y + sub_h - 18.0,
            sub_w - 32.0,
            6.0,
        ),
        progress_ratio(data.liveness_current, data.liveness_total).unwrap_or(0.0),
        GLASS_GOLD,
        GLASS_GOLD_BRIGHT,
    );
}

/// 仅绘制左侧下卡的动态数值：战歌重奏剩余、先约电台等级、周度游历进度。
fn draw_weekly_glass_card_dynamic(canvas: &mut Canvas, fonts: &FontBook, data: &DailyLCardData) {
    let weekly_text = format!(
        "{} / {}",
        data.weekly_remaining
            .map_or_else(|| "--".to_owned(), |v| v.to_string()),
        data.weekly_limit
            .map_or_else(|| "--".to_owned(), |v| v.to_string()),
    );
    draw_text_with(
        canvas,
        fonts,
        &weekly_text,
        462.0,
        640.0,
        &TextStyle::new(42.0, GLASS_GOLD)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightTop),
    );
    let pip_total = data.weekly_limit.unwrap_or(3).clamp(1, 5) as usize;
    let pip_lit = data.weekly_remaining.unwrap_or(0).max(0) as usize;
    let pip_w = 18.0_f32;
    let pip_gap = 7.0_f32;
    let right_end = 462.0_f32;
    for i in 0..pip_total {
        let px =
            right_end - ((pip_total - i) as f32) * pip_w - ((pip_total - 1 - i) as f32) * pip_gap;
        let color = if i < pip_lit {
            GLASS_GOLD
        } else {
            Color::rgba(255, 255, 255, 42)
        };
        canvas.fill_rounded_rect(
            Rect::new(px, 694.0, pip_w, 5.0),
            Radius::uniform(2.5),
            color,
        );
    }

    let bp_text = data
        .battle_pass_level
        .map_or_else(|| "Lv.--".to_owned(), |lv| format!("Lv.{lv}"));
    draw_text_with(
        canvas,
        fonts,
        &bp_text,
        462.0,
        738.0,
        &TextStyle::new(42.0, GLASS_WHITE)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightTop),
    );

    let wf_text = format!(
        "{} / {}",
        data.weekly_frame_current
            .map_or_else(|| "--".to_owned(), format_i64_commas),
        data.weekly_frame_total
            .map_or_else(|| "--".to_owned(), format_i64_commas),
    );
    draw_text_with(
        canvas,
        fonts,
        &wf_text,
        462.0,
        828.0,
        &TextStyle::new(36.0, GLASS_WHITE)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::RightTop),
    );
}

/// 仅绘制底部逆境深塔动态进度与预烘焙星标矩阵。
fn draw_tower_glass_card_dynamic(
    canvas: &mut Canvas,
    fonts: &FontBook,
    tower: &TowerSummary,
    templates: &DailyTemplates,
) {
    let card = Rect::new(52.0, 912.0, 736.0, 122.0);
    match tower {
        TowerSummary::Progress {
            stars,
            max_stars,
            areas,
            remaining_ms,
        } => {
            let star_metrics = draw_text_with(
                canvas,
                fonts,
                &stars.to_string(),
                78.0,
                954.0,
                &TextStyle::new(42.0, GLASS_GOLD)
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold),
            );
            draw_text_with(
                canvas,
                fonts,
                &format!("/ {max_stars}"),
                (78.0 + star_metrics.width + 8.0).min(164.0),
                970.0,
                &TextStyle::new(23.0, GLASS_MUTED)
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::SemiBold),
            );

            let has_countdown = remaining_ms.is_some();
            let col_xs = [252.0_f32, 428.0, 604.0];
            for (idx, area) in areas.iter().take(3).enumerate() {
                let col_x = col_xs[idx];
                draw_text_with(
                    canvas,
                    fonts,
                    &area.name,
                    col_x,
                    if has_countdown { 928.0 } else { 936.0 },
                    &TextStyle::new(21.0, GLASS_WHITE_SOFT)
                        .weight(FontWeight::SemiBold)
                        .max_width(102.0)
                        .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
                );
                draw_text_with(
                    canvas,
                    fonts,
                    &format!("{} / {}", area.stars, area.max_stars),
                    col_x,
                    if has_countdown { 962.0 } else { 974.0 },
                    &TextStyle::new(29.0, GLASS_GOLD)
                        .family(NUM_FONT_FAMILY)
                        .weight(FontWeight::Bold),
                );

                // 按第一层 -> 第四层自上而下排列（与游戏实际顺序完全一致）。
                let floor_count = area.floor_stars.len().min(4);
                let total_h = (floor_count.saturating_sub(1) as f32) * 15.0 + 12.0;
                let area_h = if has_countdown { 92.0 } else { card.height };
                let start_y = card.y + (area_h - total_h) / 2.0;
                for (row_idx, &earned) in area.floor_stars.iter().take(4).enumerate() {
                    let sy = (start_y + (row_idx as f32) * 15.0).round() as i32;
                    for col_star in 0..3_u32 {
                        let sx = (col_x + 104.0 + (col_star as f32) * 15.0).round() as i32;
                        let sprite = if col_star < earned {
                            templates.tower_star_lit.as_ref()
                        } else {
                            templates.tower_star_dim.as_ref()
                        };
                        if let Some(icon) = sprite {
                            canvas.paste(icon, sx, sy);
                        }
                    }
                }
            }

            if let Some(ms) = remaining_ms {
                draw_text_with(
                    canvas,
                    fonts,
                    &format_challenge_remaining(*ms),
                    764.0,
                    1004.0,
                    &TextStyle::new(15.5, GLASS_WHITE_SOFT)
                        .weight(FontWeight::Medium)
                        .anchor(TextAnchor::RightTop),
                );
            }
        }
        TowerSummary::Locked => {
            draw_text_with(
                canvas,
                fonts,
                "--",
                78.0,
                958.0,
                &TextStyle::new(36.0, GLASS_SUBTLE).weight(FontWeight::Bold),
            );
            draw_text_with(
                canvas,
                fonts,
                "未解锁",
                508.0,
                973.0,
                &TextStyle::new(22.0, GLASS_MUTED)
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::Center),
            );
        }
        TowerSummary::Unavailable => {
            draw_text_with(
                canvas,
                fonts,
                "--",
                78.0,
                958.0,
                &TextStyle::new(36.0, GLASS_SUBTLE).weight(FontWeight::Bold),
            );
            draw_text_with(
                canvas,
                fonts,
                "状态暂不可用",
                508.0,
                973.0,
                &TextStyle::new(22.0, GLASS_MUTED)
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::Center),
            );
        }
    }
}

/// 仅绘制底部冥歌海墟动态总分与 6 枚预烘焙玻璃徽记。
fn draw_sea_glass_card_dynamic(
    canvas: &mut Canvas,
    fonts: &FontBook,
    sea: &SeaSummary,
    templates: &DailyTemplates,
    bundle: &DailyBackdropBundle,
) {
    match sea {
        SeaSummary::Progress {
            total_score,
            stages,
            remaining_ms,
        } => {
            draw_text_with(
                canvas,
                fonts,
                &format_u64_commas(*total_score),
                838.0,
                954.0,
                &TextStyle::new(39.0, GLASS_VIOLET)
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold),
            );

            for (i, stage) in stages.iter().enumerate() {
                let bx = 1052.0 + (i as f32) * 79.0;
                let tile = Rect::new(bx, 926.0, 68.0, 68.0);
                let is_endless = stage.floor == 12;
                let sprite = if stage.recorded {
                    &bundle.sea_tiles_active[i]
                } else {
                    &bundle.sea_tiles_inactive[i]
                };
                canvas.paste(sprite, bx as i32 - SEA_TILE_PAD, 926 - SEA_TILE_PAD);
                let cx = tile.x + tile.width / 2.0;
                draw_text_with(
                    canvas,
                    fonts,
                    &format!("{:02}", stage.floor),
                    cx,
                    tile.y + 7.0,
                    &TextStyle::new(
                        28.0,
                        if stage.recorded {
                            GLASS_WHITE
                        } else if is_endless {
                            Color::rgba(255, 198, 210, 175)
                        } else {
                            GLASS_SUBTLE
                        },
                    )
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::CenterTop),
                );
                if stage.recorded {
                    let star = if is_endless {
                        templates.sea_star_endless_lit.as_ref()
                    } else {
                        templates.sea_star_lit.as_ref()
                    };
                    if let Some(star) = star {
                        canvas.paste(
                            star,
                            (cx - 9.0).round() as i32,
                            (tile.y + 42.0).round() as i32,
                        );
                    }
                } else {
                    canvas.stroke_circle(
                        cx,
                        tile.y + 51.0,
                        4.2,
                        Stroke::new(
                            1.2,
                            if is_endless {
                                Color::rgba(255, 182, 198, 128)
                            } else {
                                Color::rgba(255, 255, 255, 92)
                            },
                        ),
                    );
                }
            }

            if let Some(ms) = remaining_ms {
                draw_text_with(
                    canvas,
                    fonts,
                    &format_challenge_remaining(*ms),
                    1524.0,
                    1004.0,
                    &TextStyle::new(15.5, GLASS_WHITE_SOFT)
                        .weight(FontWeight::Medium)
                        .anchor(TextAnchor::RightTop),
                );
            }
        }
        SeaSummary::Locked => {
            draw_text_with(
                canvas,
                fonts,
                "--",
                838.0,
                958.0,
                &TextStyle::new(36.0, GLASS_SUBTLE).weight(FontWeight::Bold),
            );
            draw_text_with(
                canvas,
                fonts,
                "未解锁",
                1288.0,
                973.0,
                &TextStyle::new(22.0, GLASS_MUTED)
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::Center),
            );
        }
        SeaSummary::Unavailable => {
            draw_text_with(
                canvas,
                fonts,
                "--",
                838.0,
                958.0,
                &TextStyle::new(36.0, GLASS_SUBTLE).weight(FontWeight::Bold),
            );
            draw_text_with(
                canvas,
                fonts,
                "状态暂不可用",
                1288.0,
                973.0,
                &TextStyle::new(22.0, GLASS_MUTED)
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::Center),
            );
        }
    }
}

/// 绘制右下角数据核对时间微胶囊（亮暗壁纸下均保持清晰易读，零 SVG 开销）。
fn draw_status_note_pill(
    canvas: &mut Canvas,
    blurred_backdrop: &Image,
    fonts: &FontBook,
    note: &str,
) {
    let est_w = (note.chars().count() as f32 * 11.2 + 34.0).clamp(220.0, 440.0);
    let pill = Rect::new(1548.0 - est_w, 868.0, est_w, 30.0);
    draw_fast_capsule_glass(canvas, blurred_backdrop, pill, 15.0);
    draw_text_with(
        canvas,
        fonts,
        note,
        pill.x + pill.width / 2.0,
        pill.y + pill.height / 2.0,
        &TextStyle::new(15.0, GLASS_WHITE_SOFT)
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
}

/// 绘制底部正中悬浮 `nuono` 品牌字标（配极轻投影，无多余外框线）。
fn draw_floating_nuono_footer(canvas: &mut Canvas) {
    if let Some(wordmark) = cached_nuono_wordmark(108, 21) {
        let wx = (DAILY_CARD_WIDTH as f32 / 2.0 - wordmark.width() as f32 / 2.0).round() as i32;
        let wy = 1048_i32;
        canvas.paste_svg_tinted(&wordmark, wx, wy + 1, Color::rgba(0, 0, 0, 115));
        canvas.paste_svg_tinted(&wordmark, wx, wy, Color::rgba(255, 255, 255, 200));
    }
}

// ── 通用液态玻璃组件辅助 ──────────────────────────────────────────────────────

/// 绘制主玻璃卡内部轻嵌子玻璃槽位。
fn draw_inset_glass_tile(canvas: &mut Canvas, rect: Rect, radius: f32) {
    let bg = LinearGradient::vertical(
        rect.y,
        rect.y + rect.height,
        Color::rgba(255, 255, 255, 24),
        Color::rgba(255, 255, 255, 8),
    );
    canvas.fill_linear_gradient(rect, Radius::uniform(radius), &bg);
    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(radius),
        Stroke::new(1.0, Color::rgba(255, 255, 255, 42)),
    );
}

/// 绘制 Apple 风格圆润液态渐变进度条。
fn draw_liquid_progress_bar(canvas: &mut Canvas, rect: Rect, ratio: f32, start: Color, end: Color) {
    let r = rect.height / 2.0;
    canvas.fill_rounded_rect(rect, Radius::uniform(r), Color::rgba(255, 255, 255, 34));
    let clamped = ratio.clamp(0.0, 1.0);
    if clamped > 0.005 {
        let fill_w = (rect.width * clamped).max(rect.height).min(rect.width);
        let fill_rect = Rect::new(rect.x, rect.y, fill_w, rect.height);
        let grad =
            LinearGradient::horizontal(fill_rect.x, fill_rect.x + fill_rect.width, start, end);
        canvas.fill_linear_gradient(fill_rect, Radius::uniform(r), &grad);
    }
}

fn progress_ratio(current: Option<i64>, total: Option<i64>) -> Option<f32> {
    let cur = current?;
    let tot = total?;
    if tot <= 0 {
        return None;
    }
    Some((cur as f32 / tot as f32).clamp(0.0, 1.0))
}

fn format_i64_commas(value: i64) -> String {
    if value < 0 {
        format!("-{}", format_u64_commas(value.unsigned_abs()))
    } else {
        format_u64_commas(value as u64)
    }
}

fn format_u64_commas(value: u64) -> String {
    let s = value.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().enumerate() {
        if idx > 0 && (s.len() - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integrations::kuro::{
        KuroSlashChallenge, KuroSlashDifficulty, KuroSlashHalf, KuroTowerArea, KuroTowerDifficulty,
        KuroTowerFloor,
    };

    #[test]
    fn tower_and_sea_projections_respect_locked_and_unknown_contracts() {
        assert!(matches!(
            TowerSummary::from_record(None),
            TowerSummary::Unavailable
        ));
        assert!(matches!(
            SeaSummary::from_record(None),
            SeaSummary::Unavailable
        ));

        let locked_tower = KuroTowerRecord {
            is_unlock: Some(false),
            ..Default::default()
        };
        assert!(matches!(
            TowerSummary::from_record(Some(&locked_tower)),
            TowerSummary::Locked
        ));

        let locked_sea = KuroSlashRecord {
            is_unlock: Some(false),
            ..Default::default()
        };
        assert!(matches!(
            SeaSummary::from_record(Some(&locked_sea)),
            SeaSummary::Locked
        ));

        let deep_tower = KuroTowerRecord {
            is_unlock: Some(true),
            difficulty_list: Some(vec![KuroTowerDifficulty {
                difficulty: Some(3),
                difficulty_name: Some("深境区".into()),
                tower_area_list: Some(vec![
                    KuroTowerArea {
                        area_name: Some("残响之塔".into()),
                        star: Some(12),
                        max_star: Some(12),
                        floor_list: Some(vec![
                            KuroTowerFloor {
                                floor: Some(4),
                                star: Some(3),
                                ..Default::default()
                            },
                            KuroTowerFloor {
                                floor: Some(1),
                                star: Some(3),
                                ..Default::default()
                            },
                            KuroTowerFloor {
                                floor: Some(3),
                                star: Some(3),
                                ..Default::default()
                            },
                            KuroTowerFloor {
                                floor: Some(2),
                                star: Some(3),
                                ..Default::default()
                            },
                        ]),
                        ..Default::default()
                    },
                    KuroTowerArea {
                        area_name: Some("回音之塔".into()),
                        star: Some(9),
                        max_star: Some(12),
                        floor_list: Some(vec![
                            KuroTowerFloor {
                                floor: Some(1),
                                star: Some(3),
                                ..Default::default()
                            },
                            KuroTowerFloor {
                                floor: Some(2),
                                star: Some(3),
                                ..Default::default()
                            },
                            KuroTowerFloor {
                                floor: Some(3),
                                star: Some(3),
                                ..Default::default()
                            },
                            KuroTowerFloor {
                                floor: Some(4),
                                star: Some(0),
                                ..Default::default()
                            },
                        ]),
                        ..Default::default()
                    },
                ]),
                ..Default::default()
            }]),
            ..Default::default()
        };
        match TowerSummary::from_record(Some(&deep_tower)) {
            TowerSummary::Progress {
                stars,
                max_stars,
                areas,
                ..
            } => {
                assert_eq!((stars, max_stars), (21, 24));
                // 确认按第一层 -> 第四层正序排列（前三层满星、第四层未满星）。
                assert_eq!(areas[1].floor_stars, vec![3, 3, 3, 0]);
            }
            other => panic!("unexpected tower projection: {other:?}"),
        }

        let slash = KuroSlashRecord {
            is_unlock: Some(true),
            difficulty_list: Some(vec![
                KuroSlashDifficulty {
                    difficulty: Some(1),
                    difficulty_name: Some("再生海域-海隙".into()),
                    all_score: Some(128_400),
                    challenge_list: Some(vec![
                        KuroSlashChallenge {
                            challenge_id: Some(7),
                            score: Some(32_000),
                            ..Default::default()
                        },
                        KuroSlashChallenge {
                            challenge_id: Some(8),
                            score: Some(0),
                            half_list: Some(vec![Some(KuroSlashHalf {
                                score: Some(1000),
                                ..Default::default()
                            })]),
                            ..Default::default()
                        },
                        KuroSlashChallenge {
                            challenge_id: Some(11),
                            score: Some(0),
                            ..Default::default()
                        },
                    ]),
                    ..Default::default()
                },
                KuroSlashDifficulty {
                    difficulty: Some(2),
                    difficulty_name: Some("再生海域-湍渊".into()),
                    all_score: Some(5_600),
                    challenge_list: Some(vec![KuroSlashChallenge {
                        challenge_id: Some(12),
                        score: Some(5_600),
                        ..Default::default()
                    }]),
                    ..Default::default()
                },
            ]),
            ..Default::default()
        };
        match SeaSummary::from_record(Some(&slash)) {
            SeaSummary::Progress {
                total_score,
                stages,
                ..
            } => {
                assert_eq!(total_score, 134_000);
                assert_eq!(stages.iter().filter(|s| s.recorded).count(), 3);
                assert!(stages[0].recorded);
                assert!(stages[1].recorded);
                assert!(!stages[4].recorded);
                assert!(stages[5].recorded);
            }
            other => panic!("unexpected sea projection: {other:?}"),
        }
    }

    #[test]
    fn render_daily_l_card_preview() -> Result<()> {
        let custom_bundle = std::env::var("WUWANN_STAMINA_PREVIEW_ART")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .and_then(|p| image::open(p).ok())
            .map(|img| img.thumbnail(1920, 1200).to_rgba8())
            .map(|rgba| cached_custom_daily_bundle(&rgba));
        let avatar = std::env::var("WUWANN_STAMINA_PREVIEW_AVATAR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .and_then(|p| image::open(p).ok())
            .map(|img| img.thumbnail(256, 256).to_rgba8())
            .and_then(|rgba| rgba_to_canvas_image(&rgba));
        let unavailable_challenges =
            std::env::var("WUWANN_STAMINA_PREVIEW_UNAVAILABLE").is_ok_and(|v| v == "1");

        let (tower, sea) = if unavailable_challenges {
            (TowerSummary::Unavailable, SeaSummary::Unavailable)
        } else {
            (
                TowerSummary::Progress {
                    stars: 36,
                    max_stars: 36,
                    areas: vec![
                        TowerAreaSummary {
                            name: "残响之塔".into(),
                            stars: 12,
                            max_stars: 12,
                            floor_stars: vec![3, 3, 3, 3],
                        },
                        TowerAreaSummary {
                            name: "深境之塔".into(),
                            stars: 12,
                            max_stars: 12,
                            floor_stars: vec![3, 3, 3, 3],
                        },
                        TowerAreaSummary {
                            name: "回音之塔".into(),
                            stars: 12,
                            max_stars: 12,
                            floor_stars: vec![3, 3, 3, 3],
                        },
                    ],
                    remaining_ms: Some((11 * 86_400 + 14 * 3_600) * 1_000),
                },
                SeaSummary::Progress {
                    total_score: 29_310,
                    stages: [
                        SeaStageSummary {
                            floor: 7,
                            recorded: true,
                        },
                        SeaStageSummary {
                            floor: 8,
                            recorded: true,
                        },
                        SeaStageSummary {
                            floor: 9,
                            recorded: true,
                        },
                        SeaStageSummary {
                            floor: 10,
                            recorded: true,
                        },
                        SeaStageSummary {
                            floor: 11,
                            recorded: true,
                        },
                        SeaStageSummary {
                            floor: 12,
                            recorded: true,
                        },
                    ],
                    remaining_ms: Some((18 * 86_400 + 14 * 3_600) * 1_000),
                },
            )
        };

        let sample = DailyLCardData {
            nickname: "千秋".to_owned(),
            uid: "102308639".to_owned(),
            avatar,
            energy_current: Some(100),
            energy_total: Some(240),
            full_at_label: "明天 02:38".to_owned(),
            push_enabled: Some(true),
            store_current: Some(178),
            store_total: Some(480),
            liveness_current: Some(80),
            liveness_total: Some(100),
            weekly_remaining: Some(3),
            weekly_limit: Some(3),
            battle_pass_level: Some(54),
            weekly_frame_current: Some(4200),
            weekly_frame_total: Some(6000),
            tower,
            sea,
            status_note: Some("数据核对 · 2026-12-26 11:40 CST".to_owned()),
            custom_bundle,
        };

        let canvas = render_daily_l_canvas(&sample, wuwann_font_book())?;
        assert_eq!(canvas.width(), DAILY_CARD_WIDTH);
        assert_eq!(canvas.height(), DAILY_CARD_HEIGHT);
        let png = canvas.encode_png()?;
        assert!(!png.is_empty());

        if let Ok(out) = std::env::var("WUWANN_STAMINA_PREVIEW_OUT")
            && !out.trim().is_empty()
        {
            std::fs::write(out, &png)?;
        }
        Ok(())
    }
}
