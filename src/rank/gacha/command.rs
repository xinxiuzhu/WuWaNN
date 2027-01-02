use super::{
    GachaRankMetric, GachaRankQuery, GachaRankScope, GachaRankServiceHandle, GachaRankUserError,
};
use crate::native_delivery::NativeNotificationTarget;
use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, TriggerType};
use std::sync::Arc;

pub fn request_from_match(data: &MatchData) -> Result<GachaRankQuery> {
    let raw_scope = data
        .named("scope")
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let mut scope = match raw_scope.as_str() {
        "" | "群" | "group" => GachaRankScope::Group,
        "机器人" | "本bot" | "bot" => GachaRankScope::Bot,
        "全服" | "总" | "all" => GachaRankScope::All,
        _ => return Err(GachaRankUserError("抽卡排行范围支持群、机器人或全服".into()).into()),
    };
    let metric = data
        .named("metric")
        .and_then(|s| GachaRankMetric::from_name(s.trim()))
        .ok_or_else(|| {
            GachaRankUserError(
                "请选择欧狗榜、武器欧狗榜、非酋榜、武器非酋榜、连金榜或连歪榜".into(),
            )
        })?;
    let raw = data.named("params").unwrap_or("").trim();
    ensure!(
        raw.len() <= 64,
        GachaRankUserError("抽卡排行参数过长".into())
    );
    let mut params = raw.to_ascii_lowercase();
    let mut suffix_scope = None;
    for (label, value) in [
        ("机器人", GachaRankScope::Bot),
        ("本bot", GachaRankScope::Bot),
        ("group", GachaRankScope::Group),
        ("bot", GachaRankScope::Bot),
        ("全服", GachaRankScope::All),
        ("all", GachaRankScope::All),
        ("群", GachaRankScope::Group),
        ("总", GachaRankScope::All),
    ] {
        if let Some(rest) = params
            .strip_prefix(label)
            .or_else(|| params.strip_suffix(label))
        {
            suffix_scope = Some(value);
            params = rest.trim().into();
            break;
        }
    }
    if let Some(value) = suffix_scope {
        ensure!(
            raw_scope.is_empty(),
            GachaRankUserError("排行范围不能重复指定".into())
        );
        scope = value;
    }
    let raw = params.as_str();
    let number = raw
        .strip_prefix('第')
        .and_then(|s| s.strip_suffix('页'))
        .unwrap_or(raw)
        .trim();
    let page = if raw.is_empty() {
        1
    } else {
        ensure!(
            !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()),
            GachaRankUserError("页码请写作1–10或第N页".into())
        );
        number
            .parse::<u8>()
            .map_err(|_| GachaRankUserError("排行页码必须为1–10".into()))?
    };
    let scope_explicit = !raw_scope.is_empty() || suffix_scope.is_some();
    let query = GachaRankQuery {
        scope,
        scope_explicit,
        metric,
        page,
    };
    query.validate()?;
    Ok(query)
}
struct GachaRankHandler {
    service: GachaRankServiceHandle,
}
#[async_trait]
impl CommandHandler for GachaRankHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("抽卡排行尚未初始化或已停用"))?;
        let target = NativeNotificationTarget::from_event(event)?;
        let result = match request_from_match(&data) {
            Ok(query) => match service.query(bot, event, query).await {
                Ok(pages) => service.deliver(bot.clone(), target.clone(), pages).await,
                Err(error) => Err(error),
            },
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            let message = crate::utils::error_reply::public_error_message_with_prefix(
                &error,
                event.command_prefix(),
            )
            .unwrap_or_else(|| {
                tracing::warn!("抽卡排行未能完整查询或发送");
                "抽卡排行未能完整查询或发送，请稍后重试；未上传本人抽卡历史。".into()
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
pub fn commands(service: GachaRankServiceHandle) -> Vec<Command> {
    vec![Command::new(r"^(?i:(?P<scope>群|机器人|本bot|bot|group|全服|总|all)?)\s*(?P<metric>武器欧狗榜|武器非酋榜|欧狗榜|非酋榜|连金榜|连歪榜)(?P<params>[\s\S]*)$", Arc::new(GachaRankHandler { service }))
        .match_type(TriggerType::Regex).priority(22).block(true)
        .display_name("抽卡欧非榜")
        .description("群、本机器人及全服抽卡排行（欧狗/非酋/武器/连金/连歪）")
        .usage("ww欧狗榜 / ww非酋榜")]
}
