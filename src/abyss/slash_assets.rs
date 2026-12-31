//! 冥歌海墟与无尽湍渊卡片共用的内嵌官方素材与进程内解码缓存，
//! 供战绩卡（`slash_card`）与排期信息卡（`slash_schedule_card`）统一复用，避免重复打包与双份常驻内存。

use std::sync::OnceLock;

use nuono_canvas::Image;

pub(crate) fn art_hero_light(is_endless: bool) -> Option<&'static Image> {
    static SEA: OnceLock<Option<Image>> = OnceLock::new();
    static ENDLESS: OnceLock<Option<Image>> = OnceLock::new();
    if is_endless {
        ENDLESS
            .get_or_init(|| {
                Image::decode(include_bytes!("../../assets/slash/hero_endless_light.png")).ok()
            })
            .as_ref()
    } else {
        SEA.get_or_init(|| {
            Image::decode(include_bytes!("../../assets/slash/hero_sea_light.png")).ok()
        })
        .as_ref()
    }
}

pub(crate) fn art_stage_header(is_endless: bool) -> Option<&'static Image> {
    static SEA: OnceLock<Option<Image>> = OnceLock::new();
    static ENDLESS: OnceLock<Option<Image>> = OnceLock::new();
    if is_endless {
        ENDLESS
            .get_or_init(|| {
                Image::decode(include_bytes!(
                    "../../assets/slash/stage_endless_header.png"
                ))
                .ok()
            })
            .as_ref()
    } else {
        SEA.get_or_init(|| {
            Image::decode(include_bytes!("../../assets/slash/stage_sea_header.png")).ok()
        })
        .as_ref()
    }
}

pub(crate) fn icon_endless_infinity() -> Option<&'static Image> {
    static INF: OnceLock<Option<Image>> = OnceLock::new();
    INF.get_or_init(|| {
        Image::decode(include_bytes!("../../assets/slash/icon_endless_inf.png")).ok()
    })
    .as_ref()
}

pub(crate) fn icon_anchor_stamp(is_endless: bool) -> Option<&'static Image> {
    static SEA: OnceLock<Option<Image>> = OnceLock::new();
    static ENDLESS: OnceLock<Option<Image>> = OnceLock::new();
    if is_endless {
        ENDLESS
            .get_or_init(|| {
                Image::decode(include_bytes!(
                    "../../assets/slash/stamp_endless_anchor.png"
                ))
                .ok()
            })
            .as_ref()
    } else {
        SEA.get_or_init(|| {
            Image::decode(include_bytes!("../../assets/slash/stamp_sea_anchor.png")).ok()
        })
        .as_ref()
    }
}

pub(crate) fn icon_slash_rank(rank: &str) -> Option<&'static Image> {
    static SSS: OnceLock<Option<Image>> = OnceLock::new();
    static SS: OnceLock<Option<Image>> = OnceLock::new();
    static S: OnceLock<Option<Image>> = OnceLock::new();
    static A: OnceLock<Option<Image>> = OnceLock::new();
    static B: OnceLock<Option<Image>> = OnceLock::new();
    match rank {
        "SSS" => SSS
            .get_or_init(|| Image::decode(include_bytes!("../../assets/slash/rank_sss.png")).ok())
            .as_ref(),
        "SS" => SS
            .get_or_init(|| Image::decode(include_bytes!("../../assets/slash/rank_ss.png")).ok())
            .as_ref(),
        "S" => S
            .get_or_init(|| Image::decode(include_bytes!("../../assets/slash/rank_s.png")).ok())
            .as_ref(),
        "A" => A
            .get_or_init(|| Image::decode(include_bytes!("../../assets/slash/rank_a.png")).ok())
            .as_ref(),
        "B" => B
            .get_or_init(|| Image::decode(include_bytes!("../../assets/slash/rank_b.png")).ok())
            .as_ref(),
        _ => None,
    }
}
