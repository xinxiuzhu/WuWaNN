//! `ww帮助`、`ww群管理帮助`、`ww主人帮助`、`ww全部帮助` 与 `ww替换帮助`
//! 4 列游戏图标高定一图流画册绘制器（纯 `nuono-canvas`）。
//!
//! 视觉与排版规范（1200px 宽，兼具游戏图鉴感与实时自动同步）：
//! - 顶栏 Hero（216px）：拉古那飞马圣殿官方实景 + Apple 清透光学微虚化 + 鸣潮官方白标 + 版本/前缀胶囊；
//! - 板块聚合：自动将零散 `group` 合并为饱满大气的 6~7 大功能区，杜绝孤零零的单格留白行；
//! - 4 列游戏图标卡（274×68px）：左侧深海磨砂圆角底座承托 46×46 真实游戏图标，
//!   右侧极简双行（加粗短中文功能名 + 清晰触发指令），零啰嗦说明书文本。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use std::{
    collections::{BTreeMap, HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::{LazyLock, Mutex, OnceLock},
};

use anyhow::Result;
#[cfg(test)]
use image::RgbaImage;
use nuono_canvas::{
    Canvas, Color, FitMode, FontBook, FontWeight, Image, LinearGradient, Point, Radius, Rect,
    ResizeFilter, Stroke, TextAnchor, TextOverflow, TextStyle,
};
use nuono_plugin::{ImageOutputFormat, ImageOutputSettings, prelude::PermissionLevel};

use super::model::{HelpEntry, HelpSection};
use crate::render::theme::{
    ElementPalette, NUM_FONT_FAMILY, draw_apple_glass_sheen, draw_nuono_footer,
    new_atmospheric_canvas, prepare_apple_hero_backdrop, wuwann_font_book,
};

const CANVAS_WIDTH: u32 = 1200;
const MARGIN_X: f32 = 24.0;
const TOP_Y: f32 = 24.0;
const CONTENT_W: f32 = CANVAS_WIDTH as f32 - MARGIN_X * 2.0;
const HERO_H: f32 = 212.0;

const GROUP_PAD_X: f32 = 0.0;
const GROUP_PAD_TOP: f32 = 42.0;
const GROUP_PAD_BOT: f32 = 4.0;
const GROUP_GAP: f32 = 24.0;
const GRID_COLS: usize = 4;
const GRID_GAP_X: f32 = 12.0;
const GRID_GAP_Y: f32 = 12.0;
const TILE_W: f32 =
    (CONTENT_W - GROUP_PAD_X * 2.0 - GRID_GAP_X * (GRID_COLS as f32 - 1.0)) / GRID_COLS as f32;
const TILE_H: f32 = 74.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum HelpIconKind {
    Login,
    Bind,
    Switch,
    Delete,
    TokenGet,
    TokenAdd,
    ProfileCard,
    Energy,
    EnergyPush,
    EnergyBg,
    PanelRefresh,
    RolePanel,
    BuildStat,
    RoleDmg,
    RoleWeight,
    PanelPk,
    EchoList,
    Skin,
    PanelReplace,
    Tower,
    TowerRate,
    Slash,
    EndlessRank,
    Matrix,
    MatrixRank,
    Hologram,
    Explore,
    Astrite,
    Poker,
    DmgRank,
    ScoreRank,
    BuildRank,
    GachaRank,
    GachaLog,
    GachaLogin,
    GachaLink,
    GachaMcgf,
    GachaUpdate,
    GachaExport,
    Develop,
    WikiRole,
    WikiWeapon,
    WikiEcho,
    WikiSonata,
    Calendar,
    Pool,
    Code,
    Announce,
    UpdateLog,
    UploadBg,
    BgList,
    RankOpen,
    RankLogin,
    PushSub,
    ContactOwner,
    EndlessInf,
    RadiantTide,
    ForgingTide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum BadgeTone {
    Private,
    Group,
    Admin,
    Accent,
}

/// 帮助单张 4 列图标功能卡。
#[derive(Clone, Debug)]
pub(crate) struct HelpCardItem {
    pub title: String,
    pub command_text: String,
    pub icon: HelpIconKind,
    pub badge: Option<(String, BadgeTone)>,
}

/// 帮助功能大区。
#[derive(Clone, Debug)]
pub(crate) struct HelpGroupView {
    pub title: String,
    pub subtitle: String,
    pub raw_count: usize,
    pub items: Vec<HelpCardItem>,
    pub accent: Color,
}

/// 帮助整图视图数据。
#[derive(Clone, Debug)]
pub(crate) struct HelpCardData {
    pub title: String,
    pub badge_text: String,
    pub subtitle: String,
    pub notice: Option<String>,
    pub total_commands: usize,
    pub groups: Vec<HelpGroupView>,
    pub footnote: String,
}

// ──────────────────────────── 内置官方游戏素材图标 ────────────────────────────

fn help_hero_bg() -> Option<&'static Image> {
    static CACHE: OnceLock<Option<Image>> = OnceLock::new();
    CACHE
        .get_or_init(|| Image::decode(include_bytes!("../../assets/help/bg_help_hero.jpg")).ok())
        .as_ref()
}

macro_rules! cached_icon {
    ($path:literal) => {{
        static CACHE: OnceLock<Option<Image>> = OnceLock::new();
        CACHE
            .get_or_init(|| {
                let img = Image::decode(include_bytes!($path)).ok()?;
                img.resize_fit(48, 48, FitMode::Contain, ResizeFilter::Lanczos3)
                    .ok()
            })
            .as_ref()
    }};
}

fn resized_shared_icon_48(
    slot: &'static OnceLock<Option<Image>>,
    src: Option<&'static Image>,
) -> Option<&'static Image> {
    slot.get_or_init(|| {
        src?.resize_fit(48, 48, FitMode::Contain, ResizeFilter::Lanczos3)
            .ok()
    })
    .as_ref()
}

fn icon_image(kind: HelpIconKind) -> Option<&'static Image> {
    match kind {
        HelpIconKind::Login => cached_icon!("../../assets/help/icons/login.png"),
        HelpIconKind::Bind => cached_icon!("../../assets/help/icons/bind.png"),
        HelpIconKind::Switch => cached_icon!("../../assets/help/icons/switch.png"),
        HelpIconKind::Delete => cached_icon!("../../assets/help/icons/delete.png"),
        HelpIconKind::TokenGet => cached_icon!("../../assets/help/icons/token_get.png"),
        HelpIconKind::TokenAdd => cached_icon!("../../assets/help/icons/token_add.png"),
        HelpIconKind::ProfileCard => cached_icon!("../../assets/help/icons/profile_card.png"),
        HelpIconKind::Energy => cached_icon!("../../assets/help/icons/energy.png"),
        HelpIconKind::EnergyPush => cached_icon!("../../assets/help/icons/energy_push.png"),
        HelpIconKind::EnergyBg => cached_icon!("../../assets/help/icons/energy_bg.png"),
        HelpIconKind::PanelRefresh => cached_icon!("../../assets/help/icons/panel_refresh.png"),
        HelpIconKind::RolePanel => cached_icon!("../../assets/help/icons/role_panel.png"),
        HelpIconKind::BuildStat => cached_icon!("../../assets/help/icons/build_stat.png"),
        HelpIconKind::RoleDmg => cached_icon!("../../assets/help/icons/role_dmg.png"),
        HelpIconKind::RoleWeight => cached_icon!("../../assets/help/icons/role_weight.png"),
        HelpIconKind::PanelPk => cached_icon!("../../assets/help/icons/panel_pk.png"),
        HelpIconKind::EchoList => cached_icon!("../../assets/help/icons/echo_list.png"),
        HelpIconKind::Skin => cached_icon!("../../assets/help/icons/skin.png"),
        HelpIconKind::PanelReplace => cached_icon!("../../assets/help/icons/panel_replace.png"),
        HelpIconKind::Tower => cached_icon!("../../assets/help/icons/tower.png"),
        HelpIconKind::TowerRate => cached_icon!("../../assets/help/icons/tower_rate.png"),
        HelpIconKind::Slash => cached_icon!("../../assets/help/icons/slash.png"),
        HelpIconKind::EndlessRank => cached_icon!("../../assets/help/icons/endless_rank.png"),
        HelpIconKind::Matrix => cached_icon!("../../assets/matrix/emblem_singularity.png"),
        HelpIconKind::MatrixRank => cached_icon!("../../assets/help/icons/matrix_rank.png"),
        HelpIconKind::Hologram => cached_icon!("../../assets/help/icons/hologram.png"),
        HelpIconKind::Explore => cached_icon!("../../assets/help/icons/explore.png"),
        HelpIconKind::Astrite => cached_icon!("../../assets/help/icons/astrite.png"),
        HelpIconKind::Poker => cached_icon!("../../assets/help/icons/poker.png"),
        HelpIconKind::DmgRank => cached_icon!("../../assets/help/icons/dmg_rank.png"),
        HelpIconKind::ScoreRank => cached_icon!("../../assets/help/icons/score_rank.png"),
        HelpIconKind::BuildRank => cached_icon!("../../assets/help/icons/build_rank.png"),
        HelpIconKind::GachaRank => cached_icon!("../../assets/help/icons/gacha_rank.png"),
        HelpIconKind::GachaLog => cached_icon!("../../assets/help/icons/gacha_log.png"),
        HelpIconKind::GachaLogin => cached_icon!("../../assets/help/icons/gacha_login.png"),
        HelpIconKind::GachaLink => cached_icon!("../../assets/help/icons/gacha_link.png"),
        HelpIconKind::GachaMcgf => cached_icon!("../../assets/help/icons/gacha_mcgf.png"),
        HelpIconKind::GachaUpdate => cached_icon!("../../assets/help/icons/gacha_update.png"),
        HelpIconKind::GachaExport => cached_icon!("../../assets/help/icons/gacha_export.png"),
        HelpIconKind::Develop => cached_icon!("../../assets/help/icons/develop.png"),
        HelpIconKind::WikiRole => cached_icon!("../../assets/help/icons/wiki_role.png"),
        HelpIconKind::WikiWeapon => cached_icon!("../../assets/help/icons/wiki_weapon.png"),
        HelpIconKind::WikiEcho => cached_icon!("../../assets/help/icons/wiki_echo.png"),
        HelpIconKind::WikiSonata => cached_icon!("../../assets/help/icons/wiki_sonata.png"),
        HelpIconKind::Calendar => cached_icon!("../../assets/help/icons/calendar.png"),
        HelpIconKind::Pool => cached_icon!("../../assets/help/icons/pool.png"),
        HelpIconKind::Code => cached_icon!("../../assets/help/icons/code.png"),
        HelpIconKind::Announce => cached_icon!("../../assets/help/icons/announce.png"),
        HelpIconKind::UpdateLog => cached_icon!("../../assets/help/icons/update_log.png"),
        HelpIconKind::UploadBg => cached_icon!("../../assets/help/icons/upload_bg.png"),
        HelpIconKind::BgList => cached_icon!("../../assets/help/icons/bg_list.png"),
        HelpIconKind::RankOpen => cached_icon!("../../assets/help/icons/rank_open.png"),
        HelpIconKind::RankLogin => cached_icon!("../../assets/help/icons/rank_login.png"),
        HelpIconKind::PushSub => cached_icon!("../../assets/help/icons/push_sub.png"),
        HelpIconKind::ContactOwner => cached_icon!("../../assets/help/icons/contact_owner.png"),
        HelpIconKind::EndlessInf => {
            static CACHE: OnceLock<Option<Image>> = OnceLock::new();
            resized_shared_icon_48(&CACHE, crate::abyss::slash_assets::icon_endless_infinity())
        }
        HelpIconKind::RadiantTide => {
            static CACHE: OnceLock<Option<Image>> = OnceLock::new();
            resized_shared_icon_48(&CACHE, crate::render::theme::radiant_tide_icon())
        }
        HelpIconKind::ForgingTide => {
            static CACHE: OnceLock<Option<Image>> = OnceLock::new();
            resized_shared_icon_48(&CACHE, crate::render::theme::forging_tide_icon())
        }
    }
}

/// 按指令名与功能语义精准匹配专属官方图标。
fn pick_icon(title: &str, cmd: &str, group_title: &str) -> HelpIconKind {
    let hay = format!("{title} {cmd}");
    // 1. 高难挑战与探索
    if hay.contains("深塔") {
        if hay.contains("出场") {
            return HelpIconKind::TowerRate;
        }
        return HelpIconKind::Tower;
    }
    if hay.contains("无尽") {
        if hay.contains("排行") {
            return HelpIconKind::EndlessRank;
        }
        return HelpIconKind::EndlessInf;
    }
    if hay.contains("海墟") || hay.contains("冥海") {
        return HelpIconKind::Slash;
    }
    if hay.contains("矩阵") {
        if hay.contains("排行") {
            return HelpIconKind::MatrixRank;
        }
        return HelpIconKind::Matrix;
    }
    if hay.contains("全息") {
        return HelpIconKind::Hologram;
    }
    if hay.contains("探索") {
        return HelpIconKind::Explore;
    }
    if hay.contains("星声") {
        return HelpIconKind::Astrite;
    }
    if hay.contains("牌局") || hay.contains("打牌") || hay.contains("poker") {
        return HelpIconKind::Poker;
    }

    // 2. 抽卡与养成
    if hay.contains("抽卡登录") || hay.contains("云鸣潮") {
        return HelpIconKind::GachaLogin;
    }
    if hay.contains("工坊") {
        return HelpIconKind::GachaMcgf;
    }
    if hay.contains("导入抽卡") {
        return HelpIconKind::GachaLink;
    }
    if hay.contains("刷新抽卡") || hay.contains("更新抽卡") {
        return HelpIconKind::GachaUpdate;
    }
    if hay.contains("导出抽卡") {
        return HelpIconKind::GachaExport;
    }
    if hay.contains("抽卡记录") {
        return HelpIconKind::GachaLog;
    }
    if hay.contains("武器欧") || hay.contains("武器非") {
        return HelpIconKind::ForgingTide;
    }
    if hay.contains("欧狗") || hay.contains("非酋") {
        return HelpIconKind::GachaRank;
    }
    if hay.contains("连金") || hay.contains("连歪") {
        return HelpIconKind::RadiantTide;
    }
    if hay.contains("养成") || hay.contains("培养") || hay.contains("材料") {
        return HelpIconKind::Develop;
    }

    // 3. 排行与统计
    if hay.contains("持有率") || hay.contains("出场率") {
        return HelpIconKind::TowerRate;
    }
    if hay.contains("练度排行") || (hay.contains("练度") && hay.contains("排行")) {
        return HelpIconKind::BuildRank;
    }
    if hay.contains("评分排行") || (hay.contains("评分") && hay.contains("排行")) {
        return HelpIconKind::ScoreRank;
    }
    if hay.contains("排行条件") || hay.contains("设置群排行") {
        if hay.contains("登录") {
            return HelpIconKind::RankLogin;
        }
        return HelpIconKind::RankOpen;
    }
    if hay.contains("排行") {
        return HelpIconKind::DmgRank;
    }

    // 4. 面板、角色与外观
    if hay.contains("删除") || hay.contains("清理") {
        return HelpIconKind::Delete;
    }
    if hay.contains("替换帮助") || hay.contains("模拟") || hay.contains("换装") {
        return HelpIconKind::PanelReplace;
    }
    if hay.contains("上传") && (hay.contains("面板图") || hay.contains("体力图")) {
        return HelpIconKind::UploadBg;
    }
    if hay.contains("面板图列表")
        || hay.contains("面板图")
        || hay.contains("体力图列表")
        || hay.contains("体力图")
    {
        return HelpIconKind::BgList;
    }
    if hay.contains("刷新") && hay.contains("面板") {
        return HelpIconKind::PanelRefresh;
    }
    if hay.contains("PK") || hay.contains("对比") {
        return HelpIconKind::PanelPk;
    }
    if hay.contains("权重") {
        return HelpIconKind::RoleWeight;
    }
    if hay.contains("伤害") {
        return HelpIconKind::RoleDmg;
    }
    if hay.contains("面板") {
        return HelpIconKind::RolePanel;
    }
    if hay.contains("练度") {
        return HelpIconKind::BuildStat;
    }
    if hay.contains("皮肤") {
        return HelpIconKind::Skin;
    }
    if hay.contains("声骸") {
        if hay.contains("介绍") || hay.contains("图鉴") || hay.contains("列表") {
            return HelpIconKind::WikiEcho;
        }
        return HelpIconKind::EchoList;
    }
    if hay.contains("套装") || hay.contains("合鸣") || hay.contains("队友") || hay.contains("配队")
    {
        return HelpIconKind::WikiSonata;
    }

    // 5. 账号、体力与日常
    if hay.contains("体力背景") || hay.contains("阈值") || hay.contains("时区") {
        return HelpIconKind::EnergyBg;
    }
    if hay.contains("体力推送") || hay.contains("体力提醒") || hay.contains("催命") {
        return HelpIconKind::EnergyPush;
    }
    if hay.contains("体力") || hay.contains("波片") || hay.contains("便笺") {
        return HelpIconKind::Energy;
    }
    if hay.contains("获取token") || hay.contains("导出登录") {
        return HelpIconKind::TokenGet;
    }
    if hay.contains("添加token") {
        return HelpIconKind::TokenAdd;
    }
    if hay.contains("登录") {
        return HelpIconKind::Login;
    }
    if hay.contains("切换") {
        return HelpIconKind::Switch;
    }
    if hay.contains("绑定") {
        return HelpIconKind::Bind;
    }
    if hay.contains("头像") {
        return HelpIconKind::UploadBg;
    }
    if hay.contains("主页") || hay.contains("卡片") {
        return HelpIconKind::ProfileCard;
    }
    if hay.contains("删除") || hay.contains("清理") {
        return HelpIconKind::Delete;
    }

    // 6. 百科、公开资料与维护
    if hay.contains("兑换码") || hay.contains("code") {
        return HelpIconKind::Code;
    }
    if hay.contains("日历") {
        return HelpIconKind::Calendar;
    }
    if hay.contains("未复刻") || hay.contains("卡池") || hay.contains("倒计时") {
        return HelpIconKind::Pool;
    }
    if hay.contains("公告") {
        return HelpIconKind::Announce;
    }
    if hay.contains("武器") {
        return HelpIconKind::WikiWeapon;
    }
    if hay.contains("图鉴") || hay.contains("百科") || hay.contains("攻略") {
        return HelpIconKind::WikiRole;
    }
    if hay.contains("更新日志") || hay.contains("更新记录") {
        return HelpIconKind::UpdateLog;
    }
    if hay.contains("订阅") || hay.contains("推送") {
        return HelpIconKind::PushSub;
    }
    if hay.contains("伴行") || hay.contains("积分") {
        return HelpIconKind::Astrite;
    }

    match group_title {
        "账号与日常" => HelpIconKind::ProfileCard,
        "角色与面板" => HelpIconKind::RolePanel,
        "高难与探索" => HelpIconKind::Tower,
        "排行与统计" => HelpIconKind::DmgRank,
        "抽卡与养成" => HelpIconKind::GachaLog,
        "百科与工具" => HelpIconKind::WikiRole,
        "管理与维护" => HelpIconKind::ContactOwner,
        _ => HelpIconKind::WikiRole,
    }
}

// ──────────────────────────── 分区归并与短标题提取 ────────────────────────────

fn merge_group_meta(raw_group: Option<&str>) -> (&'static str, &'static str, Color, usize) {
    match raw_group.unwrap_or("") {
        "账号与登录" | "体力与提醒" => (
            "账号与日常",
            "登录绑定账号、查看日常便笺与体力提醒",
            Color::from_hex(0x2B6FE4),
            0,
        ),
        "角色与面板" | "面板导入与编辑" | "声骸与配队" => (
            "角色与面板",
            "刷新面板、查询角色评分伤害与声骸配队",
            Color::from_hex(0xD48A18),
            1,
        ),
        "探索与挑战" => (
            "高难与探索",
            "深塔、海墟无尽、矩阵、全息与探索星声",
            Color::from_hex(0xC83A56),
            2,
        ),
        "排行与持有率" => (
            "排行与统计",
            "本群 / 全服榜单、抽卡欧非榜与持有率统计",
            Color::from_hex(0xD96B27),
            3,
        ),
        "抽卡记录" | "角色养成" => (
            "抽卡与养成",
            "调谐记录分析、抽卡同步与角色养成材料规划",
            Color::from_hex(0x7E52CE),
            4,
        ),
        "百科与资源" | "公告与兑换码" | "图片与外观" | "别名管理" | "帮助" => {
            (
                "百科与工具",
                "百科图鉴、活动日历、兑换码、外观与帮助",
                Color::from_hex(0x1E9C7B),
                5,
            )
        }
        "群组与订阅" | "管理与维护" => (
            "管理与维护",
            "群订阅推送、排行设置与机器人维护管理",
            Color::from_hex(0x4C607E),
            6,
        ),
        _ => (
            "更多功能",
            "插件注册的其他扩展指令",
            Color::from_hex(0x52647C),
            7,
        ),
    }
}

fn replace_prefix(usage: &str, prefix: &str) -> String {
    let mut result = String::with_capacity(usage.len());
    let mut at = 0;
    let mut previous = None;
    while at < usage.len() {
        if usage[at..].starts_with("ww")
            && previous.is_none_or(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
        {
            result.push_str(prefix);
            at += 2;
            previous = Some('w');
        } else {
            let ch = usage[at..].chars().next().expect("valid UTF-8 boundary");
            result.push(ch);
            at += ch.len_utf8();
            previous = Some(ch);
        }
    }
    result
}

fn format_invocation(entry: &HelpEntry, text: &str, prefix: &str) -> String {
    if entry.strip_prefix {
        format!("{prefix}{text}")
    } else {
        text.to_owned()
    }
}

fn primary_command_text(entry: &HelpEntry, prefix: &str) -> String {
    let usage = entry.usage.trim();
    if !usage.is_empty() {
        replace_prefix(usage, prefix)
    } else if let Some(name) = entry
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        format_invocation(entry, name, prefix)
    } else if let Some(dn) = entry
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        dn.to_owned()
    } else {
        format!("{prefix}指令")
    }
}

/// 优先采用显式声明的 `display_name`，否则从指令名或中文说明中提炼短标题。
fn concise_title(entry: &HelpEntry) -> String {
    if let Some(dn) = entry
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return dn.to_owned();
    }
    if let Some(name) = entry
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return match name {
            "登录" => "鸣潮登录".to_owned(),
            "绑定" => "绑定 / 查看 UID".to_owned(),
            "体力" => "实时便笺 / 体力".to_owned(),
            "获取token" => "导出登录凭据".to_owned(),
            other => other.to_owned(),
        };
    }
    let raw = entry.description.trim();
    let first = raw
        .split(['；', ';', '。', '，', ',', '（', '(', '\n'])
        .next()
        .unwrap_or(raw)
        .trim();
    let cleaned = first
        .trim_start_matches("查看当前 WuWaNN 构建的")
        .trim_start_matches("查看全部绑定 UID 的")
        .trim_start_matches("查看当前")
        .trim_start_matches("查看本群或全服")
        .trim_start_matches("查看")
        .trim_start_matches("查询")
        .trim_start_matches("获取当前")
        .trim_start_matches("生成")
        .trim_start_matches("浏览已拥有")
        .trim();
    let candidate = if cleaned.is_empty() { first } else { cleaned };
    if candidate.chars().count() > 13 {
        let mut s: String = candidate.chars().take(12).collect();
        s.push('…');
        s
    } else if candidate.is_empty() {
        "功能指令".to_owned()
    } else {
        candidate.to_owned()
    }
}

fn item_badge(entry: &HelpEntry, section: HelpSection) -> Option<(String, BadgeTone)> {
    if let Some(tag) = &entry.help_tag {
        return Some((tag.clone(), BadgeTone::Accent));
    }
    if entry.private_only {
        return Some(("私聊".to_owned(), BadgeTone::Private));
    }
    if entry.to_me {
        return Some(("@我".to_owned(), BadgeTone::Accent));
    }
    if section == HelpSection::All {
        match entry.permission {
            PermissionLevel::GroupAdmin | PermissionLevel::GroupOwner => {
                return Some(("群管".to_owned(), BadgeTone::Admin));
            }
            PermissionLevel::BotAdmin | PermissionLevel::BotOwner => {
                return Some(("主人".to_owned(), BadgeTone::Admin));
            }
            PermissionLevel::Everyone => {}
        }
    }
    if entry.group_only {
        return Some(("群聊".to_owned(), BadgeTone::Group));
    }
    None
}

/// 构造 4 列游戏图标版一图流帮助数据。
pub(crate) fn build_help_card_data(
    entries: &[HelpEntry],
    section: HelpSection,
    prefix: &str,
    custom_title: Option<&str>,
    custom_notice: Option<&str>,
) -> HelpCardData {
    let effective_prefix = if prefix.trim().is_empty() {
        "ww"
    } else {
        prefix.trim()
    };

    let filtered: Vec<&HelpEntry> = entries
        .iter()
        .filter(|entry| section.accepts(entry.permission))
        .collect();
    let total_commands = filtered.len();

    let mut buckets: BTreeMap<(usize, &'static str), (&'static str, Color, Vec<&HelpEntry>)> =
        BTreeMap::new();
    for entry in filtered {
        let (g_title, g_sub, accent, order) = merge_group_meta(entry.group.as_deref());
        buckets
            .entry((order, g_title))
            .or_insert_with(|| (g_sub, accent, Vec::new()))
            .2
            .push(entry);
    }

    let mut groups = Vec::with_capacity(buckets.len());
    for ((_, g_title), (g_sub, accent, raw_entries)) in buckets {
        let raw_count = raw_entries.len();
        let items = build_group_items(&raw_entries, g_title, section, effective_prefix);
        groups.push(HelpGroupView {
            title: g_title.to_owned(),
            subtitle: g_sub.to_owned(),
            raw_count,
            items,
            accent,
        });
    }

    let title = custom_title
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("WuWaNN · {}", section.title()));
    let notice = custom_notice.map(ToOwned::to_owned).or_else(|| {
        if section != HelpSection::User {
            Some("管理类指令受群管理员或机器人主人权限约束，执行时会自动校验权限。".to_owned())
        } else {
            None
        }
    });

    HelpCardData {
        title,
        badge_text: format!("前缀 {effective_prefix}"),
        subtitle: "方括号 [ ] 可选参数  ·  尖括号 < > 必填参数  ·  实时同步插件当前指令".to_owned(),
        notice,
        total_commands,
        groups,
        footnote: format!(
            "WuWaNN v{}  ·  发送 {effective_prefix}替换帮助 可查面板模拟与对比用法",
            env!("CARGO_PKG_VERSION")
        ),
    }
}

fn build_group_items(
    entries: &[&HelpEntry],
    group_title: &str,
    section: HelpSection,
    prefix: &str,
) -> Vec<HelpCardItem> {
    let mut simple_desc_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for entry in entries {
        if entry.usage.trim().is_empty()
            && entry.name.is_some()
            && !entry.description.trim().is_empty()
        {
            *simple_desc_counts
                .entry(entry.description.trim())
                .or_default() += 1;
        }
    }

    let mut items = Vec::new();
    let mut grouped_simple: BTreeMap<String, Vec<&HelpEntry>> = BTreeMap::new();
    let mut grouped_order: Vec<String> = Vec::new();

    for &entry in entries {
        let desc = entry.description.trim();
        let is_mergeable = entry.usage.trim().is_empty()
            && entry.name.is_some()
            && simple_desc_counts.get(desc).copied().unwrap_or(0) >= 3;
        if is_mergeable {
            if !grouped_simple.contains_key(desc) {
                grouped_order.push(desc.to_owned());
            }
            grouped_simple
                .entry(desc.to_owned())
                .or_default()
                .push(entry);
            continue;
        }

        let cmd = primary_command_text(entry, prefix);
        let title = concise_title(entry);
        let icon = pick_icon(&title, &cmd, group_title);
        items.push(HelpCardItem {
            title,
            command_text: cmd,
            icon,
            badge: item_badge(entry, section),
        });
    }

    for desc in grouped_order {
        let Some(bucket) = grouped_simple.remove(&desc) else {
            continue;
        };
        for chunk in bucket.chunks(2) {
            let titles: Vec<String> = chunk.iter().map(|e| concise_title(e)).collect();
            let cmds: Vec<String> = chunk
                .iter()
                .map(|e| primary_command_text(e, prefix))
                .collect();
            let title = titles.join(" / ");
            let cmd = cmds.join(" / ");
            let icon = pick_icon(&title, &cmd, group_title);
            let badge = chunk.iter().find_map(|e| item_badge(e, section));
            items.push(HelpCardItem {
                title,
                command_text: cmd,
                icon,
                badge,
            });
        }
    }

    items
}

// ──────────────────────────── 主渲染入口 ────────────────────────────

/// 计算帮助卡片内容与编码格式指纹（供 `CardRenderer` 硬盘成品缓存作键）。
pub(crate) fn help_card_fingerprint(
    data: &HelpCardData,
    generation: u64,
    output: &ImageOutputSettings,
) -> String {
    let mut hasher = DefaultHasher::new();
    env!("CARGO_PKG_VERSION").hash(&mut hasher);
    generation.hash(&mut hasher);
    matches!(output.format, ImageOutputFormat::Jpeg).hash(&mut hasher);
    output.jpeg_quality.hash(&mut hasher);
    data.title.hash(&mut hasher);
    data.badge_text.hash(&mut hasher);
    data.subtitle.hash(&mut hasher);
    data.notice.hash(&mut hasher);
    data.total_commands.hash(&mut hasher);
    data.footnote.hash(&mut hasher);
    data.groups.len().hash(&mut hasher);
    for group in &data.groups {
        group.title.hash(&mut hasher);
        group.subtitle.hash(&mut hasher);
        group.raw_count.hash(&mut hasher);
        [
            group.accent.r,
            group.accent.g,
            group.accent.b,
            group.accent.a,
        ]
        .hash(&mut hasher);
        group.items.len().hash(&mut hasher);
        for item in &group.items {
            item.title.hash(&mut hasher);
            item.command_text.hash(&mut hasher);
            item.icon.hash(&mut hasher);
            item.badge.hash(&mut hasher);
        }
    }
    crate::render::disk_cache::hash_cache_key("help-v2", &format!("{:016x}", hasher.finish()))
}

pub(crate) fn render_help_card_with_output(
    data: &HelpCardData,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = render_help_card_canvas(data)?;
    crate::graphics::encode_canvas(canvas, output)
}

fn group_height(group: &HelpGroupView) -> f32 {
    let rows = group.items.len().div_ceil(GRID_COLS).max(1);
    GROUP_PAD_TOP
        + rows as f32 * TILE_H
        + rows.saturating_sub(1) as f32 * GRID_GAP_Y
        + GROUP_PAD_BOT
}

#[cfg(test)]
pub(crate) fn render_help_card_rgba(data: &HelpCardData) -> Result<RgbaImage> {
    let canvas = render_help_card_canvas(data)?;
    let (w, h, rgba) = canvas.into_rgba8();
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("帮助画布转换失败"))
}

pub(crate) fn render_help_card_canvas(data: &HelpCardData) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let palette = ElementPalette::for_attribute(5);

    let notice_h = if data.notice.is_some() {
        46.0 + 14.0
    } else {
        0.0
    };
    let body_h = if data.groups.is_empty() {
        160.0
    } else {
        data.groups.iter().map(group_height).sum::<f32>()
            + data.groups.len().saturating_sub(1) as f32 * GROUP_GAP
    };
    let foot_note_h = 26.0;
    let total_h = (TOP_Y + HERO_H + 18.0 + notice_h + body_h + 14.0 + foot_note_h + 14.0 + 62.0)
        .ceil() as u32;

    let mut canvas = new_atmospheric_canvas(CANVAS_WIDTH, total_h, &palette)?;

    let mut y = TOP_Y;
    draw_help_hero(&mut canvas, fonts, data, y);
    y += HERO_H + 18.0;

    if let Some(notice) = &data.notice {
        let nrect = Rect::new(MARGIN_X, y, CONTENT_W, 46.0);
        let nr = Radius::uniform(14.0);
        canvas.fill_rounded_rect(nrect, nr, Color::rgba(255, 250, 238, 240));
        canvas.stroke_rounded_rect(nrect, nr, Stroke::new(1.1, Color::rgba(206, 158, 62, 110)));
        canvas.fill_rounded_rect(
            Rect::new(nrect.x + 14.0, nrect.y + 12.0, 4.0, 22.0),
            Radius::uniform(2.0),
            Color::from_hex(0xD48A18),
        );
        canvas.draw_text_fast(
            fonts,
            notice,
            nrect.x + 28.0,
            nrect.y + 23.0,
            &TextStyle::new(13.5, Color::from_hex(0x6B4C12))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter)
                .max_width(CONTENT_W - 44.0)
                .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
        );
        y += 46.0 + 14.0;
    }

    if data.groups.is_empty() {
        let empty = Rect::new(MARGIN_X, y, CONTENT_W, 160.0);
        canvas.fill_rounded_rect(empty, Radius::uniform(18.0), Color::WHITE);
        canvas.stroke_rounded_rect(
            empty,
            Radius::uniform(18.0),
            Stroke::new(1.1, Color::rgba(24, 36, 58, 22)),
        );
        canvas.draw_text_fast(
            fonts,
            "当前视图下没有已启用的指令",
            empty.x + empty.width * 0.5,
            empty.y + empty.height * 0.5,
            &TextStyle::new(15.5, Color::from_hex(0x5A6A82))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::Center),
        );
        y += 160.0;
    } else {
        for (idx, group) in data.groups.iter().enumerate() {
            let gh = group_height(group);
            draw_help_group(
                &mut canvas,
                fonts,
                Rect::new(MARGIN_X, y, CONTENT_W, gh),
                group,
            );
            y += gh;
            if idx + 1 < data.groups.len() {
                y += GROUP_GAP;
            }
        }
    }

    y += 14.0;
    canvas.draw_text_fast(
        fonts,
        &data.footnote,
        MARGIN_X + CONTENT_W * 0.5,
        y + 10.0,
        &TextStyle::new(12.5, Color::from_hex(0x6E7D94))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::Center),
    );
    y += foot_note_h;

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, y + 14.0, CONTENT_W);

    Ok(canvas)
}

fn draw_help_hero(canvas: &mut Canvas, fonts: &FontBook, data: &HelpCardData, y: f32) {
    let rect = Rect::new(MARGIN_X, y, CONTENT_W, HERO_H);
    canvas.fill_rounded_rect(
        Rect::new(rect.x + 2.0, rect.y + 7.0, rect.width, rect.height),
        Radius::uniform(22.0),
        Color::rgba(14, 22, 42, 54),
    );

    let cw = rect.width.round() as u32;
    let ch = rect.height.round() as u32;
    if let Ok(mut hero) = Canvas::new(cw, ch, Color::from_hex(0x13203A)) {
        if let Some(bg) = help_hero_bg()
            && let Some(frosted) = prepare_apple_hero_backdrop(bg, cw, ch, 3.6)
        {
            hero.paste(&frosted, 0, 0);
        }
        let veil = LinearGradient::horizontal(
            0.0,
            cw as f32,
            Color::rgba(12, 22, 44, 106),
            Color::rgba(10, 16, 32, 170),
        );
        hero.fill_linear_gradient(
            Rect::new(0.0, 0.0, cw as f32, ch as f32),
            Radius::ZERO,
            &veil,
        );
        draw_apple_glass_sheen(&mut hero, cw as f32);
        let top_line = LinearGradient::horizontal(
            0.0,
            cw as f32,
            Color::from_hex(0xFFE49A),
            Color::rgba(164, 210, 255, 175),
        );
        hero.fill_linear_gradient(Rect::new(0.0, 0.0, cw as f32, 2.5), Radius::ZERO, &top_line);

        let lx = 36.0;
        if let Some(resized) = crate::render::theme::cached_wuwa_logo(92, 34, Color::WHITE) {
            hero.paste(&resized, lx as i32, 24);
        }

        let title_y = 98.0;
        let title_style = TextStyle::new(38.0, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter);
        hero.draw_text_fast(fonts, &data.title, lx, title_y, &title_style);
        let tw = fonts.measure_fast(&data.title, &title_style).width;

        // 绯金版本胶囊 + 触发前缀胶囊
        let ver = format!("v{}", env!("CARGO_PKG_VERSION"));
        let vs = TextStyle::new(13.0, Color::WHITE)
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let vw = fonts.measure_fast(&ver, &vs).width + 18.0;
        let vrect = Rect::new(lx + tw + 14.0, title_y - 13.5, vw, 27.0);
        hero.fill_rounded_rect(vrect, Radius::uniform(13.5), Color::from_hex(0xD83A56));
        hero.draw_text_fast(fonts, &ver, vrect.x + vw * 0.5, title_y, &vs);

        let ps = TextStyle::new(13.0, Color::from_hex(0x1C1606))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let pw = fonts.measure_fast(&data.badge_text, &ps).width + 18.0;
        let prect = Rect::new(vrect.right() + 8.0, title_y - 13.5, pw, 27.0);
        hero.fill_rounded_rect(prect, Radius::uniform(13.5), Color::from_hex(0xFFE394));
        hero.draw_text_fast(fonts, &data.badge_text, prect.x + pw * 0.5, title_y, &ps);

        hero.draw_text_fast(
            fonts,
            &data.subtitle,
            lx,
            148.0,
            &TextStyle::new(14.5, Color::rgba(226, 236, 250, 226))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftCenter),
        );

        // 右侧两组极简大号统计
        let split_x = cw as f32 - 332.0;
        hero.stroke_line(
            Point::new(split_x, 46.0),
            Point::new(split_x, ch as f32 - 46.0),
            Stroke::new(1.0, Color::rgba(255, 248, 228, 56)),
        );
        let lbl_style = TextStyle::new(13.0, Color::rgba(210, 224, 244, 218))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter);

        let c1 = split_x + 34.0;
        hero.draw_text_fast(fonts, "功能板块", c1, 68.0, &lbl_style);
        hero.draw_text_fast(
            fonts,
            &format!("{} 大区", data.groups.len()),
            c1,
            114.0,
            &TextStyle::new(34.0, Color::from_hex(0xFFE394))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );

        let c2 = split_x + 180.0;
        hero.draw_text_fast(fonts, "可用指令", c2, 68.0, &lbl_style);
        hero.draw_text_fast(
            fonts,
            &format!("{} 项", data.total_commands),
            c2,
            114.0,
            &TextStyle::new(34.0, Color::from_hex(0xF6FAFF))
                .family(NUM_FONT_FAMILY)
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftCenter),
        );

        hero.round_corners(Radius::uniform(22.0));
        canvas.paste(&hero.into_image(), rect.x as i32, rect.y as i32);
    }

    canvas.stroke_rounded_rect(
        rect,
        Radius::uniform(22.0),
        Stroke::new(1.2, Color::rgba(255, 244, 214, 96)),
    );
}

fn draw_help_group(canvas: &mut Canvas, fonts: &FontBook, rect: Rect, group: &HelpGroupView) {
    // 敞开式板块标题直接落于画布，省去外层大套盒，只保留纯白功能卡这一层立体视觉。
    let hy = rect.y + 18.0;
    canvas.fill_rounded_rect(
        Rect::new(rect.x + GROUP_PAD_X, hy - 10.0, 4.5, 20.0),
        Radius::uniform(2.25),
        group.accent,
    );
    let title_style = TextStyle::new(19.0, Color::from_hex(0x162238))
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::LeftCenter);
    canvas.draw_text_fast(
        fonts,
        &group.title,
        rect.x + GROUP_PAD_X + 13.0,
        hy,
        &title_style,
    );
    let tw = fonts.measure_fast(&group.title, &title_style).width;

    canvas.draw_text_fast(
        fonts,
        &group.subtitle,
        rect.x + GROUP_PAD_X + 13.0 + tw + 14.0,
        hy + 0.5,
        &TextStyle::new(13.0, Color::from_hex(0x6E7F98))
            .weight(FontWeight::Medium)
            .anchor(TextAnchor::LeftCenter),
    );

    let count_txt = format!("{} 项", group.raw_count);
    let cs = TextStyle::new(12.0, group.accent)
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold)
        .anchor(TextAnchor::Center);
    let cw = fonts.measure_fast(&count_txt, &cs).width + 16.0;
    let pill = Rect::new(rect.right() - GROUP_PAD_X - cw, hy - 11.0, cw, 22.0);
    canvas.fill_rounded_rect(pill, Radius::uniform(11.0), group.accent.with_opacity(0.11));
    canvas.draw_text_fast(fonts, &count_txt, pill.x + cw * 0.5, hy, &cs);

    // 4 列纯白悬浮游戏图标卡
    let base_y = rect.y + GROUP_PAD_TOP;
    for (idx, item) in group.items.iter().enumerate() {
        let col = idx % GRID_COLS;
        let row = idx / GRID_COLS;
        let tx = rect.x + GROUP_PAD_X + col as f32 * (TILE_W + GRID_GAP_X);
        let ty = base_y + row as f32 * (TILE_H + GRID_GAP_Y);
        draw_icon_tile(
            canvas,
            fonts,
            Rect::new(tx, ty, TILE_W, TILE_H),
            item,
            group.accent,
        );
    }
}

/// 按分区强调色预烘焙 4 列纯白悬浮指令卡底框与深海磨砂图标底座，省去重复绘制。
fn cached_tile_backdrop(group_accent: Color) -> Option<Image> {
    static CACHE: LazyLock<Mutex<HashMap<[u8; 4], Image>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let key = [
        group_accent.r,
        group_accent.g,
        group_accent.b,
        group_accent.a,
    ];
    if let Some(hit) = CACHE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&key)
        .cloned()
    {
        return Some(hit);
    }
    let tw = TILE_W.ceil() as u32;
    let th = TILE_H.ceil() as u32;
    let mut tile = Canvas::transparent(tw, th).ok()?;
    let rect = Rect::new(0.0, 0.0, TILE_W, TILE_H);
    let r = Radius::uniform(14.0);
    tile.fill_rounded_rect(rect, r, Color::rgba(255, 255, 255, 248));
    tile.stroke_rounded_rect(rect, r, Stroke::new(1.0, Color::rgba(24, 38, 64, 18)));

    let icon_sz = 54.0;
    let ir = Rect::new(10.0, (TILE_H - icon_sz) * 0.5, icon_sz, icon_sz);
    let icon_grad = LinearGradient::vertical(
        ir.y,
        ir.bottom(),
        Color::from_hex(0x23314D),
        Color::from_hex(0x162036),
    );
    tile.fill_linear_gradient(ir, Radius::uniform(12.0), &icon_grad);
    tile.fill_circle(
        ir.x + icon_sz * 0.5,
        ir.y + icon_sz * 0.5,
        21.0,
        group_accent.with_opacity(0.22),
    );
    tile.stroke_rounded_rect(
        ir,
        Radius::uniform(12.0),
        Stroke::new(1.0, group_accent.with_opacity(0.42)),
    );
    let baked = tile.into_image();
    let mut guard = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if guard.len() < 16 {
        guard.insert(key, baked.clone());
    }
    Some(baked)
}

fn draw_icon_tile(
    canvas: &mut Canvas,
    fonts: &FontBook,
    rect: Rect,
    item: &HelpCardItem,
    group_accent: Color,
) {
    let icon_sz = 54.0;
    let ir = Rect::new(
        rect.x + 10.0,
        rect.y + (rect.height - icon_sz) * 0.5,
        icon_sz,
        icon_sz,
    );
    canvas.fill_rounded_rect(
        Rect::new(rect.x, rect.y + 2.5, rect.width, rect.height),
        Radius::uniform(14.0),
        Color::rgba(18, 28, 48, 12),
    );
    if let Some(bg) = cached_tile_backdrop(group_accent) {
        canvas.paste(&bg, rect.x.round() as i32, rect.y.round() as i32);
    } else {
        let r = Radius::uniform(14.0);
        canvas.fill_rounded_rect(rect, r, Color::WHITE);
        canvas.stroke_rounded_rect(rect, r, Stroke::new(1.0, Color::rgba(24, 38, 64, 18)));
    }
    if let Some(img) = icon_image(item.icon) {
        let ox = ir.x + (icon_sz - img.width() as f32) * 0.5;
        let oy = ir.y + (icon_sz - img.height() as f32) * 0.5;
        canvas.paste(img, ox.round() as i32, oy.round() as i32);
    }

    // 右侧极简双行：短中文功能名 + 触发指令
    let tx = ir.right() + 10.0;
    let mut title_max = rect.right() - tx - 10.0;

    if let Some((label, tone)) = &item.badge {
        let (bg, fg) = match tone {
            BadgeTone::Private => (Color::rgba(76, 98, 186, 26), Color::from_hex(0x3B52B0)),
            BadgeTone::Group => (Color::rgba(30, 156, 123, 24), Color::from_hex(0x16785E)),
            BadgeTone::Admin => (Color::rgba(200, 58, 86, 24), Color::from_hex(0xA62842)),
            BadgeTone::Accent => (Color::rgba(212, 138, 24, 28), Color::from_hex(0x9A6008)),
        };
        let bs = TextStyle::new(10.5, fg)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let bw = (fonts.measure_fast(label, &bs).width + 12.0).min(46.0);
        let brect = Rect::new(rect.right() - bw - 8.0, rect.y + 13.0, bw, 18.0);
        canvas.fill_rounded_rect(brect, Radius::uniform(9.0), bg);
        canvas.draw_text_fast(fonts, label, brect.x + bw * 0.5, brect.y + 9.0, &bs);
        title_max -= bw + 6.0;
    }

    canvas.draw_text_fast(
        fonts,
        &item.title,
        tx,
        rect.y + 24.0,
        &TextStyle::new(15.2, Color::from_hex(0x162238))
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftCenter)
            .max_width(title_max.max(80.0))
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );

    canvas.draw_text_fast(
        fonts,
        &item.command_text,
        tx,
        rect.y + 49.0,
        &TextStyle::new(12.6, Color::from_hex(0x4E6380))
            .weight(FontWeight::SemiBold)
            .anchor(TextAnchor::LeftCenter)
            .max_width(rect.right() - tx - 10.0)
            .overflow(TextOverflow::Ellipsis { max_lines: 1 }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entry(group: &str, title: &str, usage: &str, private_only: bool) -> HelpEntry {
        HelpEntry {
            name: None,
            display_name: Some(title.to_owned()),
            group: Some(group.to_owned()),
            help_tag: None,
            aliases: Vec::new(),
            description: title.to_owned(),
            usage: usage.to_owned(),
            permission: PermissionLevel::Everyone,
            strip_prefix: true,
            to_me: false,
            private_only,
            group_only: false,
        }
    }

    #[test]
    fn renders_help_card_in_memory() {
        let entries = vec![
            sample_entry("账号与登录", "库街区登录", "ww登录", false),
            sample_entry("账号与登录", "导出登录凭据", "ww获取token", true),
            sample_entry("探索与挑战", "逆境深塔", "ww深塔", false),
        ];
        let data = build_help_card_data(&entries, HelpSection::User, "ww", None, None);
        let img = render_help_card_rgba(&data).unwrap();
        assert_eq!(img.width(), CANVAS_WIDTH);
    }

    #[test]
    #[ignore]
    fn render_help_preview_to_artifacts() {
        let out_dir = std::path::Path::new(
            "/Users/nuono/.gemini/antigravity/brain/3cf98482-0b77-440f-8dc9-f628455f598f",
        );
        let entries = crate::plugin::preview_help_entries();
        let data = build_help_card_data(&entries, HelpSection::User, "ww", None, None);
        println!(
            "help preview: {} groups, {} items",
            data.groups.len(),
            data.total_commands
        );
        for g in &data.groups {
            println!("  [{}] {} 项", g.title, g.items.len());
            for item in &g.items {
                println!("    - {} | {}", item.title, item.command_text);
            }
        }
        render_help_card_rgba(&data)
            .unwrap()
            .save(out_dir.join("wuwann_help_v2_preview.png"))
            .unwrap();
    }
}
