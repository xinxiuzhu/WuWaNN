use anyhow::{Result, ensure};
use nuono_plugin::{Command, MatchData};

use crate::{
    integrations::public_content::schedules::{ScheduleKind, ScheduleQuery, SeasonSelection},
    public_content::{
        ContentQuery, ContentRequest, ContentUserError, PublicContentServiceHandle,
        command::{ReportKind, commands_for},
    },
};

fn user_error(message: &str) -> anyhow::Error {
    ContentUserError(message.into()).into()
}

fn period_number(value: &str) -> Result<u32> {
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        let number = value.parse().map_err(|_| user_error("期次超出范围"))?;
        ensure!(number > 0, ContentUserError("期次必须大于0".into()));
        return Ok(number);
    }
    fn digit(value: char) -> Option<u32> {
        match value {
            '零' => Some(0),
            '一' => Some(1),
            '二' => Some(2),
            '三' => Some(3),
            '四' => Some(4),
            '五' => Some(5),
            '六' => Some(6),
            '七' => Some(7),
            '八' => Some(8),
            '九' => Some(9),
            _ => None,
        }
    }
    let number = if let Some((tens, ones)) = value.split_once('十') {
        let tens = if tens.is_empty() {
            Some(1)
        } else {
            let mut chars = tens.chars();
            chars
                .next()
                .and_then(digit)
                .filter(|_| chars.next().is_none())
        };
        let ones = if ones.is_empty() {
            Some(0)
        } else {
            let mut chars = ones.chars();
            chars
                .next()
                .and_then(digit)
                .filter(|_| chars.next().is_none())
        };
        tens.zip(ones).map(|(tens, ones)| tens * 10 + ones)
    } else {
        let mut chars = value.chars();
        chars
            .next()
            .and_then(digit)
            .filter(|_| chars.next().is_none())
    };
    number
        .filter(|number| *number > 0)
        .ok_or_else(|| user_error("期次请写数字或第N期"))
}

pub fn request_from_match(data: &MatchData) -> Result<ContentRequest> {
    let kind = match data.named("view").unwrap_or("") {
        "深塔信息" | "深塔查询" => ScheduleKind::Tower,
        "海墟信息" | "海墟查询" | "无尽信息" | "无尽查询" => ScheduleKind::Slash,
        "矩阵信息" | "矩阵查询" => ScheduleKind::Matrix,
        _ => return Err(user_error("公共排期指令无效")),
    };
    let mut remaining = data.named("params").unwrap_or("");
    ensure!(
        remaining.len() <= 256,
        ContentUserError("排期参数过长".into())
    );
    let mut season = None;
    let mut page = None;
    while !remaining.trim_start().is_empty() {
        remaining = remaining.trim_start();
        if let Some(value) = remaining.strip_prefix('第') {
            let end = value
                .find(['页', '期'])
                .ok_or_else(|| user_error("请写第N页或第N期"))?;
            let number = &value[..end];
            let suffix = value[end..].chars().next().expect("matched suffix");
            if suffix == '页' {
                ensure!(page.is_none(), ContentUserError("页码不能重复指定".into()));
                ensure!(
                    !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()),
                    ContentUserError("页码请写第N页，N为1–128".into())
                );
                let number = number
                    .parse::<usize>()
                    .map_err(|_| user_error("页码超出范围"))?;
                ensure!(
                    (1..=128).contains(&number),
                    ContentUserError("页码须为1–128".into())
                );
                page = Some(number);
            } else {
                ensure!(
                    season.is_none(),
                    ContentUserError("期次不能重复指定".into())
                );
                season = Some(SeasonSelection::Explicit(period_number(number)?));
            }
            remaining = &value[end + suffix.len_utf8()..];
        } else if let Some((token, selected)) = [
            ("上上期", SeasonSelection::Relative(-2)),
            ("下下期", SeasonSelection::Relative(2)),
            ("当前", SeasonSelection::Current),
            ("当期", SeasonSelection::Current),
            ("本期", SeasonSelection::Current),
            ("上期", SeasonSelection::Relative(-1)),
            ("下期", SeasonSelection::Relative(1)),
            ("current", SeasonSelection::Current),
            ("prev", SeasonSelection::Relative(-1)),
            ("next", SeasonSelection::Relative(1)),
            ("上", SeasonSelection::Relative(-1)),
            ("下", SeasonSelection::Relative(1)),
        ]
        .into_iter()
        .find(|(token, _)| {
            remaining
                .get(..token.len())
                .is_some_and(|text| text.eq_ignore_ascii_case(token))
        }) {
            ensure!(
                season.is_none(),
                ContentUserError("期次不能重复指定".into())
            );
            season = Some(selected);
            remaining = &remaining[token.len()..];
        } else {
            let digits = remaining.bytes().take_while(u8::is_ascii_digit).count();
            ensure!(
                digits > 0,
                ContentUserError("仅支持当前、上期、下期、数字期次及第N页".into())
            );
            ensure!(
                season.is_none(),
                ContentUserError("期次不能重复指定".into())
            );
            season = Some(SeasonSelection::Explicit(period_number(
                &remaining[..digits],
            )?));
            remaining = &remaining[digits..];
            remaining = remaining.strip_prefix('期').unwrap_or(remaining);
        }
    }
    Ok(ContentRequest {
        query: ContentQuery::Schedule(ScheduleQuery {
            kind,
            season: season.unwrap_or(SeasonSelection::Current),
        }),
        page: page.unwrap_or(1),
    })
}

pub fn commands(service: PublicContentServiceHandle) -> Vec<Command> {
    commands_for(ReportKind::Schedules, service)
}
