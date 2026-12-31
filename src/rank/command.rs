use super::{
    HoldFilter, RankQuery, RankRequest, RankServiceHandle, RankUserError, SlashFilter, TowerFilter,
};
use crate::native_delivery::NativeNotificationTarget;
use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, TriggerType};
use std::sync::Arc;

fn error(message: &str) -> anyhow::Error {
    RankUserError(message.into()).into()
}

pub fn request_from_match(data: &MatchData) -> Result<RankRequest> {
    let view = data.named("view").unwrap_or("");
    let hold = matches!(view, "角色持有率" | "角色持有率列表" | "持有率");
    let tower = matches!(
        view,
        "深塔使用率" | "深塔出场率" | "深塔出场率列表" | "出场率"
    );
    let slash = ["无尽", "冥海", "冥歌海墟"].iter().any(|prefix| {
        view.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "总使用率" | "总出场率" | "总出场率列表" | "使用率" | "出场率" | "出场率列表"
            )
        })
    });
    ensure!(hold || tower || slash, RankUserError("统计指令无效".into()));
    let mut text = data.named("params").unwrap_or("");
    ensure!(text.len() <= 1024, RankUserError("统计参数过长".into()));
    let mut hold_filter = None;
    let mut tower_filter = None;
    let mut slash_filter = None;
    while !text.trim_start().is_empty() {
        text = text.trim_start();
        let token = [
            "残响之塔",
            "回音之塔",
            "深境之塔",
            "上下半",
            "全部",
            "所有",
            "4星",
            "5星",
            "四星",
            "五星",
            "残响",
            "回音",
            "深境",
            "左4",
            "右4",
            "中2",
            "中4",
            "上半",
            "下半",
            "all",
            "ALL",
            "UP",
            "up",
            "四",
            "五",
            "4",
            "5",
            "全",
            "左",
            "右",
            "中",
            "总",
            "上",
            "下",
            "一",
            "二",
            "1",
            "2",
        ]
        .into_iter()
        .find(|token| text.starts_with(token))
        .ok_or_else(|| error("统计参数无效，支持星级、深塔分区或无尽半场筛选"))?;
        if hold {
            ensure!(
                hold_filter.is_none(),
                RankUserError("星级范围不能重复指定".into())
            );
            hold_filter = Some(match token {
                "4" | "四" | "4星" | "四星" => HoldFilter::Four,
                "5" | "五" | "5星" | "五星" => HoldFilter::Five,
                "UP" | "up" => HoldFilter::Up,
                "all" | "ALL" | "全" | "全部" | "所有" => HoldFilter::All,
                _ => return Err(error("持有率支持4星、5星、UP或全部")),
            });
        } else if tower {
            ensure!(
                tower_filter.is_none(),
                RankUserError("深塔地区不能重复指定".into())
            );
            tower_filter = Some(match token {
                "左" | "左4" | "残响" | "残响之塔" => TowerFilter::Left,
                "右" | "右4" | "回音" | "回音之塔" => TowerFilter::Right,
                "中" | "中2" | "中4" | "深境" | "深境之塔" => TowerFilter::Center,
                "all" | "ALL" | "全" | "全部" | "所有" => TowerFilter::All,
                _ => return Err(error("深塔出场率支持左、右、中或全部")),
            });
        } else {
            ensure!(
                slash_filter.is_none(),
                RankUserError("无尽出场率视图不能重复指定".into())
            );
            slash_filter = Some(match token {
                "上半" | "上" | "一" | "1" => SlashFilter::Upper,
                "下半" | "下" | "二" | "2" => SlashFilter::Lower,
                "上下半" => SlashFilter::Halves,
                "总" | "全" | "全部" | "所有" | "all" | "ALL" => SlashFilter::All,
                _ => return Err(error("无尽出场率支持上半、下半、总或上下半")),
            });
        }
        text = &text[token.len()..];
    }
    let query = if hold {
        RankQuery::Hold(hold_filter.unwrap_or(HoldFilter::Five))
    } else if tower {
        RankQuery::Tower(tower_filter.unwrap_or(TowerFilter::All))
    } else {
        let command_all = view.contains('总');
        ensure!(
            !command_all || slash_filter.is_none_or(|filter| filter == SlashFilter::All),
            RankUserError("总出场率指令与半场筛选冲突；可使用无尽出场率 上半或下半".into())
        );
        RankQuery::Slash(slash_filter.unwrap_or(if command_all {
            SlashFilter::All
        } else {
            SlashFilter::Halves
        }))
    };
    Ok(RankRequest { query })
}

struct RatesHandler {
    service: RankServiceHandle,
}
#[async_trait]
impl CommandHandler for RatesHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let target = NativeNotificationTarget::from_event(event)?;
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("公开统计尚未初始化或已停用"))?;
        let result = match request_from_match(&data) {
            Ok(request) => service.query(request).await,
            Err(error) => Err(error),
        };
        let failed = match result {
            Ok(page) => service
                .deliver(bot.clone(), target.clone(), page)
                .await
                .err(),
            Err(error) => Some(error),
        };
        if let Some(error) = failed {
            let message = crate::utils::error_reply::public_error_message_with_prefix(
                &error,
                event.command_prefix(),
            )
            .unwrap_or_else(|| {
                tracing::warn!("公开统计查询未完成");
                "公开统计暂不可用，请稍后重试。".into()
            });
            let bot = bot.clone();
            service
                .send(async move {
                    bot.send_native_routed_notify(&target.route, &target.target, message)
                        .await?;
                    Ok(())
                })
                .await?;
        }
        Ok(())
    }
}
pub fn commands(service: RankServiceHandle) -> Vec<Command> {
    vec![Command::new(r"^(?P<view>角色持有率列表|角色持有率|持有率|深塔出场率列表|深塔使用率|深塔出场率|出场率|(?:无尽|冥海|冥歌海墟)(?:总出场率列表|总出场率|总使用率|出场率列表|出场率|使用率))(?P<params>[\s\S]*)$",Arc::new(RatesHandler {service}))
        .match_type(TriggerType::Regex).priority(23).block(true)
        .display_name("持有率 / 出场率")
        .description("公开角色持有率、深塔与无尽出场率一图全览")
        .usage("ww持有率 / ww深塔出场率")]
}
