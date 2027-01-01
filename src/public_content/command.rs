use super::{ContentQuery, ContentRequest, ContentUserError, PublicContentServiceHandle};
use crate::{
    native_delivery::NativeNotificationTarget,
    up::{PoolKind, PoolQuery},
};
use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, TriggerType};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub enum ReportKind {
    Codes,
    Pools,
    Calendar,
    Schedules,
}

fn user_error(message: &str) -> anyhow::Error {
    ContentUserError(message.into()).into()
}

fn option_tokens(mut text: &str) -> Result<Vec<&str>> {
    ensure!(
        text.len() <= 1024,
        ContentUserError("公开查询参数过长".into())
    );
    let mut tokens = Vec::new();
    loop {
        text = text.trim_start();
        if text.is_empty() {
            return Ok(tokens);
        }
        if text.starts_with('第') {
            let end = text
                .find('页')
                .ok_or_else(|| user_error("页码请写作第N页"))?
                + '页'.len_utf8();
            tokens.push(&text[..end]);
            text = &text[end..];
            continue;
        }
        let token = [
            "角色", "武器", "四星", "五星", "4星", "5星", "四", "五", "4", "5",
        ]
        .into_iter()
        .find(|token| text.starts_with(token))
        .ok_or_else(|| user_error("参数无效；支持角色 / 武器、4星 / 5星和第N页"))?;
        tokens.push(&text[..token.len()]);
        text = &text[token.len()..];
    }
}

pub fn request_from_match(kind: ReportKind, data: &MatchData) -> Result<ContentRequest> {
    if matches!(kind, ReportKind::Schedules) {
        return crate::abyss::schedule_command::request_from_match(data);
    }
    let view = data.named("view").unwrap_or("");
    let fixed_kind = match kind {
        ReportKind::Codes => {
            ensure!(
                view == "兑换码" || view.eq_ignore_ascii_case("code"),
                ContentUserError("兑换码指令无效".into())
            );
            None
        }
        ReportKind::Calendar => {
            ensure!(
                matches!(view, "日历" | "个人日历"),
                ContentUserError("日历指令无效".into())
            );
            None
        }
        ReportKind::Pools => match view {
            "未复刻角色" | "未复刻角色统计" => Some(PoolKind::Characters),
            "未复刻武器" | "未复刻武器统计" => Some(PoolKind::Weapons),
            "未复刻统计" | "卡池倒计时" => None,
            _ => return Err(user_error("卡池指令无效")),
        },
        ReportKind::Schedules => unreachable!("handled above"),
    };
    let mut page = None;
    let mut star = None;
    let mut pool_kind = None;
    for token in option_tokens(data.named("params").unwrap_or(""))? {
        if let Some(number) = token
            .strip_prefix('第')
            .and_then(|value| value.strip_suffix('页'))
        {
            ensure!(page.is_none(), ContentUserError("页码不能重复指定".into()));
            ensure!(
                !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()),
                ContentUserError("页码请写作第N页，N为1–256".into())
            );
            let value = number
                .parse::<usize>()
                .map_err(|_| user_error("页码必须在 1–256 之间"))?;
            ensure!(
                (1..=256).contains(&value),
                ContentUserError("页码必须在 1–256 之间".into())
            );
            page = Some(value);
        } else {
            ensure!(
                matches!(kind, ReportKind::Pools),
                ContentUserError("此查询只接受第N页参数".into())
            );
            if matches!(token, "角色" | "武器") {
                ensure!(
                    pool_kind.is_none(),
                    ContentUserError("角色 / 武器不能重复指定".into())
                );
                pool_kind = Some(if token == "角色" {
                    PoolKind::Characters
                } else {
                    PoolKind::Weapons
                });
            } else {
                ensure!(star.is_none(), ContentUserError("星级不能重复指定".into()));
                star = Some(if matches!(token, "四星" | "4星" | "四" | "4") {
                    4
                } else {
                    5
                });
            }
        }
    }
    if let (Some(fixed), Some(selected)) = (&fixed_kind, &pool_kind) {
        ensure!(
            fixed == selected,
            ContentUserError("指令与角色 / 武器参数冲突".into())
        );
    }
    let query = match kind {
        ReportKind::Codes => ContentQuery::Codes,
        ReportKind::Calendar => ContentQuery::Calendar,
        ReportKind::Schedules => unreachable!("handled above"),
        ReportKind::Pools => ContentQuery::Pools(PoolQuery {
            kind: pool_kind.or(fixed_kind).unwrap_or(PoolKind::Characters),
            star: star.unwrap_or(5),
        }),
    };
    Ok(ContentRequest {
        query,
        page: page.unwrap_or(1),
    })
}

struct PublicReportHandler {
    kind: ReportKind,
    service: PublicContentServiceHandle,
}

#[async_trait]
impl CommandHandler for PublicReportHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let target = NativeNotificationTarget::from_event(event)?;
        let prefix = event
            .text()
            .trim()
            .strip_suffix(data.full_match.trim())
            .unwrap_or("")
            .to_owned();
        let view = data.named("view").unwrap_or_default().to_owned();
        let service = self
            .service
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("公开内容查询尚未初始化或已停用"))?;
        let result = match request_from_match(self.kind, &data) {
            Ok(request) => service
                .query(request.clone())
                .await
                .map(|page| (request, page)),
            Err(error) => Err(error),
        };
        let error = match result {
            Ok((request, page)) => {
                let continuation = if matches!(
                    request.query,
                    ContentQuery::Codes | ContentQuery::Calendar | ContentQuery::Pools(_)
                ) || page.rendered.total_pages <= 1
                {
                    String::new()
                } else {
                    let view = page.continuation_command.as_deref().unwrap_or(&view);
                    let mut text =
                        format!("第 {}/{} 页", page.rendered.page, page.rendered.total_pages);
                    if page.rendered.page < page.rendered.total_pages {
                        text.push_str(&format!("\n下一页：{prefix}{view}"));
                        if let ContentQuery::Pools(query) = &request.query {
                            let category = if query.kind == PoolKind::Characters {
                                "角色"
                            } else {
                                "武器"
                            };
                            text.push_str(&format!(" {category} {}星", query.star));
                        }
                        text.push_str(&format!(" 第{}页", page.rendered.page + 1));
                    }
                    text
                };
                service
                    .deliver(bot.clone(), target.clone(), page, continuation)
                    .await
                    .err()
            }
            Err(error) => Some(error),
        };
        if let Some(error) = error {
            let text = crate::utils::error_reply::public_error_message_with_prefix(
                &error,
                event.command_prefix(),
            )
            .unwrap_or_else(|| {
                tracing::warn!(%error, "公开内容查询未完成");
                "公开内容暂不可用，请稍后重试。".into()
            });
            let bot = bot.clone();
            service
                .send(async move {
                    bot.send_native_routed_notify(&target.route, &target.target, text)
                        .await?;
                    Ok(())
                })
                .await?;
        }
        Ok(())
    }
}

pub fn commands_for(kind: ReportKind, service: PublicContentServiceHandle) -> Vec<Command> {
    let (pattern, title, usage, description) = match kind {
        ReportKind::Codes => (
            r"^(?P<view>兑换码|(?i:code))(?P<params>[\s\S]*)$",
            "可用兑换码",
            "ww兑换码",
            "查询当前可用公开兑换码（纯文本方便复制）",
        ),
        ReportKind::Pools => (
            r"^(?P<view>未复刻角色统计|未复刻武器统计|未复刻统计|未复刻角色|未复刻武器|卡池倒计时)(?P<params>[\s\S]*)$",
            "卡池 / 未复刻",
            "ww卡池倒计时 / ww未复刻",
            "查询公开卡池历史、当前UP与未复刻时长",
        ),
        ReportKind::Calendar => (
            r"^(?P<view>个人日历|日历)(?P<params>[\s\S]*)$",
            "版本活动日历",
            "ww日历",
            "一图展示鸣潮当期卡池、周期挑战倒计时与版本活动日程",
        ),
        ReportKind::Schedules => (
            r"^(?P<view>深塔信息|深塔查询|海墟信息|海墟查询|无尽信息|无尽查询|矩阵信息|矩阵查询)(?P<params>[\s\S]*)$",
            "深塔 / 海墟排期",
            "ww深塔信息 / ww海墟信息",
            "无需登录查询深塔、海墟或矩阵的公共排期和关卡",
        ),
    };
    vec![
        Command::new(pattern, Arc::new(PublicReportHandler { kind, service }))
            .match_type(TriggerType::Regex)
            .display_name(title)
            .usage(usage)
            .description(description)
            .priority(if matches!(kind, ReportKind::Schedules) {
                23
            } else {
                24
            }),
    ]
}
