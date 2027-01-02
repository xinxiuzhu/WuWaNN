use super::service::{WikiQuery, WikiRequest, WikiServiceHandle, WikiUserError};
use crate::{native_delivery::NativeNotificationTarget, render::RenderedPage};
use anyhow::{Result, anyhow};
use async_trait::async_trait;
use nuono_plugin::{
    Bot, Command, CommandHandler, Event, ImageSource, MatchData, TriggerType,
    domain::MessageSegment,
};
use std::sync::Arc;

pub fn request_from_match(data: &MatchData) -> Result<WikiRequest> {
    let named = |key| data.named(key).unwrap_or("").trim();
    let page_text = match (named("page"), named("cn_page")) {
        ("", other) => other,
        (page, _) => page,
    };
    let page = if page_text.is_empty() {
        1
    } else {
        page_text
            .parse::<usize>()
            .map_err(|_| WikiUserError("图鉴页码无效".into()))?
    };
    if !(1..=128).contains(&page) {
        return Err(WikiUserError("图鉴页码必须在 1–128 之间".into()).into());
    }
    let optional = |key| (!named(key).is_empty()).then(|| named(key).to_owned());
    let query = if data.regex_named_groups.contains_key("resistance_view") {
        WikiQuery::Resistances(super::resistance::minimum_rarity(
            (!named("resistance_filter").is_empty()).then(|| named("resistance_filter")),
        )?)
    } else if data.regex_named_groups.contains_key("guide_name") {
        WikiQuery::Guide(named("guide_name").to_owned())
    } else if !named("view").is_empty() {
        let name = named("name").to_owned();
        match named("view") {
            "技能" | "天赋" => WikiQuery::Skills(name),
            "共鸣链" | "命座" => WikiQuery::Chains(name),
            _ => WikiQuery::Entry(name),
        }
    } else if data.regex_named_groups.contains_key("weapon_type") {
        WikiQuery::Weapons(optional("weapon_type"))
    } else if data.regex_named_groups.contains_key("sonata_name") {
        match optional("sonata_name") {
            Some(name) if crate::character_aliases::normalize_alias(&name) == "声骸" => {
                WikiQuery::Sonatas
            }
            Some(name) => WikiQuery::Sonata(name),
            None => WikiQuery::Sonatas,
        }
    } else {
        WikiQuery::Echoes(optional("sonata"))
    };
    Ok(WikiRequest { query, page })
}

fn continuation(prefix: &str, request: &WikiRequest, result: &RenderedPage) -> String {
    if result.total_pages <= 1 {
        return result.source_notice.clone().unwrap_or_default();
    }
    let title = match &request.query {
        WikiQuery::Skills(name) => format!("{name}技能"),
        WikiQuery::Chains(name) => format!("{name}共鸣链"),
        WikiQuery::Entry(name) => format!("{name}图鉴"),
        WikiQuery::Guide(name) => format!("{name}攻略"),
        WikiQuery::Weapons(name) => format!("{}武器列表", name.as_deref().unwrap_or("")),
        WikiQuery::Sonatas => "套装列表".into(),
        WikiQuery::Sonata(name) => format!("{name}套装列表"),
        WikiQuery::Echoes(name) => format!("{}声骸列表", name.as_deref().unwrap_or("")),
        WikiQuery::Resistances(minimum) => format!("抗性表{}", minimum + 1),
    };
    let mut text = match &result.source_notice {
        Some(notice) => format!("{notice}\n第 {}/{} 页", result.page, result.total_pages),
        None => format!("第 {}/{} 页", result.page, result.total_pages),
    };
    if result.page < result.total_pages {
        if matches!(&request.query, WikiQuery::Resistances(_)) {
            text.push_str(&format!(
                "\n下一页：{prefix}{title} 第{}页",
                result.page + 1
            ));
        } else {
            text.push_str(&format!("\n下一页：{prefix}{title} {}", result.page + 1));
        }
    }
    text
}

struct WikiHandler {
    service: WikiServiceHandle,
}

#[async_trait]
impl CommandHandler for WikiHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let target = NativeNotificationTarget::from_event(event)?;
        let prefix = event
            .text()
            .trim()
            .strip_suffix(&data.full_match)
            .unwrap_or("")
            .to_owned();
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let service = service.ok_or_else(|| anyhow!("鸣潮图鉴尚未初始化或已停用"))?;
        let explicit_page = !data.named("page").unwrap_or("").trim().is_empty()
            || !data.named("cn_page").unwrap_or("").trim().is_empty();
        let parsed = request_from_match(&data);
        if let Ok(WikiRequest {
            query: WikiQuery::Guide(name),
            ..
        }) = &parsed
            && !explicit_page
        {
            match service.query_all_guides(name.clone()).await {
                Ok(pages) => {
                    let route = target.route.clone();
                    let destination = target.target.clone();
                    let bot = bot.clone();
                    let send = async move {
                        let mut prepared = Vec::with_capacity(pages.len());
                        for page in pages {
                            let img = ImageSource::bytes(page.bytes).into_native_segment().await?;
                            prepared.push((page.source_notice, img));
                        }

                        // 将多张攻略图合并为同一条图文消息发送，避免群内刷屏与乱序。
                        let mut combined = Vec::with_capacity(prepared.len() + 1);
                        if prepared.len() == 1 {
                            if let Some(notice) = &prepared[0].0 {
                                combined.push(MessageSegment::text(notice.clone()));
                            }
                            combined.push(prepared[0].1.clone());
                        } else {
                            let summary = prepared
                                .iter()
                                .filter_map(|(notice, _)| notice.as_deref())
                                .collect::<Vec<_>>()
                                .join("\n");
                            if !summary.is_empty() {
                                combined.push(MessageSegment::text(summary));
                            }
                            for (_, img) in &prepared {
                                combined.push(img.clone());
                            }
                        }

                        if bot
                            .send_native_routed_notify(&route, &destination, combined)
                            .await
                            .is_err()
                        {
                            // 若当前平台不支持单条消息携带多图，自动降级为顺序逐条发送。
                            for (notice, img) in prepared {
                                let mut single = Vec::with_capacity(2);
                                if let Some(notice) = notice {
                                    single.push(MessageSegment::text(notice));
                                }
                                single.push(img);
                                bot.send_native_routed_notify(&route, &destination, single)
                                    .await?;
                            }
                        }
                        Ok::<_, anyhow::Error>(())
                    };
                    service.send(send).await?;
                }
                Err(error) => {
                    tracing::warn!(%error, "角色攻略查询未完成");
                    let text = crate::utils::error_reply::reply_text_with_prefix(
                        &error,
                        event.command_prefix(),
                        "攻略查询未完成，请检查角色名称后重试。",
                    );
                    let bot = bot.clone();
                    let delivery = async move {
                        bot.send_native_routed_notify(&target.route, &target.target, text)
                            .await?;
                        Ok(())
                    };
                    service.send(delivery).await?;
                }
            }
            return Ok(());
        }

        let result = match parsed {
            Ok(request) => service
                .query(request.clone())
                .await
                .map(|page| (request, page)),
            Err(error) => Err(error),
        };
        match result {
            Ok((request, page)) => {
                let is_guide = matches!(request.query, WikiQuery::Guide(_));
                let text = continuation(&prefix, &request, &page);
                let segment = ImageSource::bytes(page.bytes).into_native_segment().await?;
                let route = target.route.clone();
                let destination = target.target.clone();
                let bot = bot.clone();
                let send = async move {
                    if is_guide {
                        let mut segments = Vec::with_capacity(2);
                        if let Some(notice) = page.source_notice {
                            segments.push(MessageSegment::text(notice));
                        }
                        segments.push(segment);
                        bot.send_native_routed_notify(&route, &destination, segments)
                            .await?;
                    } else {
                        bot.send_native_routed_notify(&route, &destination, vec![segment])
                            .await?;
                        if !text.is_empty()
                            && let Err(error) = bot
                                .send_native_routed_notify(&route, &destination, text)
                                .await
                        {
                            tracing::warn!(%error, "图鉴图片已发送，分页提示未确认完成");
                        }
                    }
                    Ok::<_, anyhow::Error>(())
                };
                service.send(send).await?;
            }
            Err(error) => {
                tracing::warn!(%error, "公共图鉴查询未完成");
                let text = crate::utils::error_reply::reply_text_with_prefix(
                    &error,
                    event.command_prefix(),
                    "图鉴操作未完成，请检查名称和页码后重试。",
                );
                let bot = bot.clone();
                let delivery = async move {
                    bot.send_native_routed_notify(&target.route, &target.target, text)
                        .await?;
                    Ok(())
                };
                service.send(delivery).await?;
            }
        }
        Ok(())
    }
}

pub fn commands(service: WikiServiceHandle) -> Vec<Command> {
    let handler = Arc::new(WikiHandler { service });
    let paging = "(?:\\s+(?P<page>[0-9]+)|\\s*第(?P<cn_page>[0-9]+)页)?";
    [
        (
            format!("^(?P<guide_name>.+?)攻略{paging}$"),
            "角色攻略",
            "ww今汐攻略",
            "一次发送该角色全部公开作者攻略图，也支持指定序号单查",
            24,
        ),
        (
            "^(?P<resistance_view>(?:鸣潮)?(?:怪物)?抗性(?:表)?)(?:\\s*(?P<resistance_filter>\\p{Nd}+))?(?:\\s*第(?P<cn_page>[0-9]+)页)?$".into(),
            "怪物抗性表",
            "ww抗性表",
            "怪物额外属性抗性表；数字沿用旧稀有度筛选，翻页需写第N页",
            24,
        ),
        (
            format!("^(?P<name>.+?)(?P<view>共鸣链|命座|天赋|技能|图鉴|(?i:wiki)|介绍){paging}$"),
            "角色 / 装备图鉴",
            "ww今汐技能 / ww今汐图鉴",
            "公共角色技能、共鸣链和武器声骸介绍",
            20,
        ),
        (
            format!("^(?P<weapon_type>.*?)武器(?:列表)?{paging}$"),
            "武器列表",
            "ww迅刀武器列表",
            "公共武器列表及类型筛选",
            22,
        ),
        (
            format!("^(?P<sonata_name>.*?)套装(?:列表)?{paging}$"),
            "合鸣套装列表",
            "ww套装列表",
            "公共合鸣套装列表及指定套装",
            22,
        ),
        (
            format!("^(?P<sonata>.*?)声骸列表{paging}$"),
            "声骸列表",
            "ww声骸列表",
            "公共声骸列表及套装筛选",
            22,
        ),
    ]
    .into_iter()
    .map(|(pattern, title, usage, description, priority)| {
        Command::new(pattern, handler.clone())
            .match_type(TriggerType::Regex)
            .display_name(title)
            .usage(usage)
            .description(description)
            .priority(priority)
    })
    .collect()
}
