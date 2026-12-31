use std::sync::Arc;

use anyhow::Result;
use nuono_plugin::{Command, MatchData, TriggerType};

use super::{ChallengeQuery, SlashFilter, TowerRegion};
use crate::overview::{
    OverviewKind,
    command::OverviewHandler,
    service::{OverviewRequest, OverviewServiceHandle, OverviewUserError},
};

fn user_error(message: &str) -> anyhow::Error {
    OverviewUserError(message.into()).into()
}

fn view_query(view: &str) -> Option<(ChallengeQuery, bool)> {
    match view.to_ascii_lowercase().as_str() {
        "查询深渊" | "sy" | "st" | "深渊" | "逆境深塔" | "深塔" => {
            Some((ChallengeQuery::Tower(TowerRegion::Deep), false))
        }
        "超载" | "超载区" => Some((ChallengeQuery::Tower(TowerRegion::Overload), true)),
        "稳定" | "稳定区" => Some((ChallengeQuery::Tower(TowerRegion::Stable), true)),
        "实验" | "实验区" => Some((ChallengeQuery::Tower(TowerRegion::Experiment), true)),
        "查询全息" | "查询全息战略" | "全息" | "qx" | "全息战略" => {
            Some((ChallengeQuery::Hologram, false))
        }
        "冥海" | "mh" | "海墟" | "冥歌海墟" | "查询冥海" | "查询海墟" | "再生海域" => {
            Some((ChallengeQuery::Slash(SlashFilter::Regeneration), false))
        }
        "查询无尽" | "无尽" | "无尽深渊" | "无尽湍渊" => {
            Some((ChallengeQuery::Slash(SlashFilter::Floor(12)), true))
        }
        "查询矩阵" | "矩阵" | "jz" | "终焉矩阵" => Some((ChallengeQuery::Matrix, false)),
        "奇点" | "奇点扩张" => Some((ChallengeQuery::Matrix, true)),
        _ => None,
    }
}

pub(crate) fn is_record_view(view: &str) -> bool {
    view_query(view).is_some()
}

fn selection(query: ChallengeQuery, parameter: &str) -> Result<ChallengeQuery> {
    match query {
        ChallengeQuery::Tower(_) => {
            let region = match parameter {
                "深境" | "深境区" => TowerRegion::Deep,
                "超载" | "超载区" => TowerRegion::Overload,
                "稳定" | "稳定区" => TowerRegion::Stable,
                "实验" | "实验区" => TowerRegion::Experiment,
                _ => {
                    return Err(user_error(
                        "深塔地区支持深境区、超载区、稳定区或实验区；分页请写第N页。",
                    ));
                }
            };
            Ok(ChallengeQuery::Tower(region))
        }
        ChallengeQuery::Slash(_) => {
            let filter = match parameter {
                "无尽" | "无尽深渊" | "无尽湍渊" => SlashFilter::Floor(12),
                "再生" | "再生海域" => SlashFilter::Regeneration,
                value => {
                    let value = value.strip_suffix('层').unwrap_or(value);
                    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                        return Err(user_error("海墟仅支持再生海域（7–12 层）或无尽。"));
                    }
                    let floor = value
                        .parse::<u8>()
                        .map_err(|_| user_error("海墟层数必须在 7–12 之间。"))?;
                    if !(7..=12).contains(&floor) {
                        return Err(user_error("海墟层数必须在 7–12 之间。"));
                    }
                    SlashFilter::Floor(floor)
                }
            };
            Ok(ChallengeQuery::Slash(filter))
        }
        ChallengeQuery::Matrix => match parameter {
            "奇点" | "奇点扩张" => Ok(ChallengeQuery::Matrix),
            _ => Err(user_error("终焉矩阵当前仅展示奇点扩张，支持 [UID=UID]。")),
        },
        ChallengeQuery::Hologram => Err(user_error("全息记录仅支持 [第N页] [UID=UID]。")),
    }
}

pub fn query_from_match(data: &MatchData) -> Result<OverviewRequest> {
    let view = data.named("view").unwrap_or("");
    let (mut query, mut selected) =
        view_query(view).ok_or_else(|| user_error("挑战记录指令无效。"))?;
    let parameters = data.named("params").unwrap_or("");
    if parameters.len() > 512 {
        return Err(user_error(
            "参数过长；支持 [地区／层数／模式] [第N页] [UID=UID]。",
        ));
    }
    let mut page = None;
    let mut uid = None;
    for parameter in parameters.split_whitespace() {
        if let Some((name, value)) = parameter.split_once('=') {
            if !name.eq_ignore_ascii_case("UID") {
                return Err(user_error("未知参数；UID 请写作 UID=UID。"));
            }
            if uid.is_some() {
                return Err(user_error("UID 参数不能重复指定。"));
            }
            if !(1..=20).contains(&value.len()) || !value.bytes().all(|byte| byte.is_ascii_digit())
            {
                return Err(user_error("UID 必须是 1–20 位纯数字。"));
            }
            uid = Some(value.into());
        } else if let Some(value) = parameter
            .strip_prefix('第')
            .and_then(|value| value.strip_suffix('页'))
        {
            if page.is_some() {
                return Err(user_error("页码不能重复指定。"));
            }
            if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(user_error("分页请写「第N页」，N 为 1–128 的数字。"));
            }
            let number = value
                .parse::<usize>()
                .map_err(|_| user_error("页码必须在 1–128 之间。"))?;
            if !(1..=128).contains(&number) {
                return Err(user_error("页码必须在 1–128 之间。"));
            }
            page = Some(number);
        } else {
            let next = selection(query, parameter)?;
            if selected {
                return Err(user_error(
                    "地区、层数或模式不能重复指定；别名已选择对应记录。",
                ));
            }
            query = next;
            selected = true;
        }
    }
    Ok(OverviewRequest {
        kind: OverviewKind::Challenge(query),
        uid,
        page: page.unwrap_or(1),
        region_filter: None,
    })
}

pub fn continuation_command(query: ChallengeQuery) -> String {
    match query {
        ChallengeQuery::Tower(TowerRegion::Deep) => "深塔".into(),
        ChallengeQuery::Tower(region) => format!("深塔 {}", region.name()),
        ChallengeQuery::Hologram => "全息".into(),
        ChallengeQuery::Slash(SlashFilter::Regeneration) => "海墟".into(),
        ChallengeQuery::Slash(SlashFilter::Floor(12)) => "无尽".into(),
        ChallengeQuery::Slash(SlashFilter::Floor(floor)) => format!("海墟 {floor}"),
        ChallengeQuery::Matrix => "矩阵".into(),
    }
}

pub fn commands(service: OverviewServiceHandle) -> Vec<Command> {
    let handler = Arc::new(OverviewHandler { service });
    [
        (
            r"^(?P<view>查询深渊|逆境深塔|超载区|稳定区|实验区|深渊|深塔|超载|稳定|实验|(?i:sy|st))(?P<params>(?:\s+[\s\S]*|(?:深境|超载|稳定|实验|第|(?i:UID=)|[0-9]|@|\[CQ:at,|<at\b|<@)[\s\S]*)?)$",
            "逆境深塔",
            "ww深塔 [深境/超载]",
            "本人或公开访客逆境深塔记录；默认深境区",
        ),
        (
            r"^(?P<view>查询全息战略|查询全息|全息战略|全息|(?i:qx))(?P<params>(?:\s+[\s\S]*|(?:第|(?i:UID=)|[0-9]|@|\[CQ:at,|<at\b|<@)[\s\S]*)?)$",
            "全息战略",
            "ww全息",
            "本人全息难度记录；访客须开启对外展示",
        ),
        (
            r"^(?P<view>查询冥海|查询无尽|查询海墟|冥歌海墟|无尽深渊|无尽湍渊|再生海域|冥海|海墟|无尽|(?i:mh))(?P<params>(?:\s+[\s\S]*|(?:无尽|再生|第|(?i:UID=)|[0-9]|@|\[CQ:at,|<at\b|<@)[\s\S]*)?)$",
            "冥歌海墟 / 无尽",
            "ww海墟 / ww无尽",
            "本人海墟（7–12层）与无尽湍渊（第12层）战绩",
        ),
        (
            r"^(?P<view>查询矩阵|终焉矩阵|奇点扩张|矩阵|奇点|(?i:jz))(?P<params>(?:\s+[\s\S]*|(?:奇点|第|(?i:UID=)|[0-9]|@|\[CQ:at,|<at\b|<@)[\s\S]*)?)$",
            "终焉矩阵",
            "ww矩阵",
            "本人或公开访客终焉矩阵（奇点扩张）多轮战绩画册",
        ),
    ]
    .into_iter()
    .map(|(pattern, title, usage, description)| {
        Command::new(pattern, handler.clone())
            .match_type(TriggerType::Regex)
            .display_name(title)
            .usage(usage)
            .description(description)
            .priority(24)
    })
    .collect()
}
