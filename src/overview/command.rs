use super::{
    OverviewKind,
    service::{OverviewRequest, OverviewServiceHandle, OverviewUserError},
};
use crate::{native_delivery::NativeNotificationTarget, render::document::RenderedPage};
use anyhow::{Result, anyhow};
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, TriggerType};
use std::sync::Arc;

fn user_error(message: &str) -> anyhow::Error {
    OverviewUserError(message.into()).into()
}

pub fn request_from_match(data: &MatchData) -> Result<OverviewRequest> {
    let view = data.named("view").unwrap_or("");
    if crate::abyss::command::is_record_view(view) {
        return crate::abyss::command::query_from_match(data);
    }
    let kind = if matches!(view, "探索" | "探索度") || view.eq_ignore_ascii_case("ts") {
        OverviewKind::Explore
    } else if matches!(view, "收藏" | "皮肤" | "皮肤收藏" | "图鉴") {
        OverviewKind::Skins
    } else if matches!(view, "牌局" | "扑克" | "激斗" | "打牌")
        || view.eq_ignore_ascii_case("poker")
    {
        OverviewKind::More
    } else if matches!(view, "积分" | "伴行" | "伴行积分" | "长迹伴行") {
        OverviewKind::Companion
    } else {
        return Err(user_error("账户概览指令无效。"));
    };
    let parameters = data.named("params").unwrap_or("");
    if parameters.len() > 256 {
        return Err(user_error("参数过长；仅支持 [页码] [UID=UID]。"));
    }
    let mut page = None;
    let mut uid = None;
    let mut region_filter = None;
    for parameter in parameters.split_whitespace() {
        if let Some((name, value)) = parameter.split_once('=') {
            if !name.eq_ignore_ascii_case("UID") {
                return Err(user_error("未知参数；仅支持 [页码] [UID=UID]。"));
            }
            if uid.is_some() {
                return Err(user_error("UID 参数不能重复指定。"));
            }
            if !(1..=20).contains(&value.len()) || !value.bytes().all(|byte| byte.is_ascii_digit())
            {
                return Err(user_error("UID 必须是 1–20 位纯数字，请写作 UID=你的UID。"));
            }
            uid = Some(value.to_owned());
        } else if matches!(kind, OverviewKind::Explore) {
            if region_filter.is_some() {
                return Err(user_error(
                    "大区编号或名称不能重复指定，例如：ww探索 1 或 ww探索 瑝珑。",
                ));
            }
            if parameter.len() > 48 {
                return Err(user_error(
                    "大区参数过长，请输入编号（如 1）或大区名（如 瑝珑）。",
                ));
            }
            region_filter = Some(parameter.to_owned());
        } else {
            if !parameter.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(user_error(
                    "参数格式有误，页码请填 1–128 的数字，UID 请写作 UID=你的UID。",
                ));
            }
            if page.is_some() {
                return Err(user_error("页码不能重复指定。"));
            }
            let number = parameter
                .parse::<usize>()
                .map_err(|_| user_error("页码必须在 1–128 之间。"))?;
            if !(1..=128).contains(&number) {
                return Err(user_error("页码必须在 1–128 之间。"));
            }
            page = Some(number);
        }
    }
    Ok(OverviewRequest {
        kind,
        uid,
        page: page.unwrap_or(1),
        region_filter,
    })
}

fn continuation(prefix: &str, request: &OverviewRequest, page: &RenderedPage) -> String {
    if matches!(
        request.kind,
        OverviewKind::Explore
            | OverviewKind::Skins
            | OverviewKind::More
            | OverviewKind::Companion
            | OverviewKind::Challenge(
                crate::abyss::ChallengeQuery::Tower(_)
                    | crate::abyss::ChallengeQuery::Hologram
                    | crate::abyss::ChallengeQuery::Slash(_)
                    | crate::abyss::ChallengeQuery::Matrix
            )
    ) {
        return String::new();
    }
    let mut text = format!("第 {}/{} 页", page.page, page.total_pages);
    if page.page < page.total_pages {
        let command = match &request.kind {
            OverviewKind::Explore => "探索".to_owned(),
            OverviewKind::Skins => "皮肤收藏".to_owned(),
            OverviewKind::More => "牌局".to_owned(),
            OverviewKind::Companion => "伴行积分".to_owned(),
            OverviewKind::Challenge(query) => crate::abyss::command::continuation_command(*query),
        };
        let next = if matches!(request.kind, OverviewKind::Challenge(_)) {
            format!("第{}页", page.page + 1)
        } else {
            (page.page + 1).to_string()
        };
        text.push_str(&format!("\n下一页：{prefix}{command} {next}"));
        if let Some(uid) = &request.uid {
            text.push_str(&format!(" UID={uid}"));
        }
    }
    text
}

pub(crate) struct OverviewHandler {
    pub(crate) service: OverviewServiceHandle,
}

enum QueryPage {
    Own(OverviewRequest, Box<super::service::OverviewPage>),
    Public(
        crate::public_visitor::VisitorKind,
        Arc<crate::public_visitor::VisitorService>,
        Box<crate::public_visitor::VisitorPage>,
    ),
    ScreenshotImport(crate::abyss_import::AbyssImportOutcome),
}

fn visitor_kind(
    request: &OverviewRequest,
    _data: &MatchData,
) -> Option<crate::public_visitor::VisitorKind> {
    use crate::public_visitor::VisitorKind;
    Some(match request.kind {
        OverviewKind::Explore => VisitorKind::Explore,
        OverviewKind::Skins => VisitorKind::Skins,
        OverviewKind::More => VisitorKind::More,
        OverviewKind::Companion => return None,
        OverviewKind::Challenge(query) => VisitorKind::Challenge(query),
    })
}

#[async_trait]
impl CommandHandler for OverviewHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let target = NativeNotificationTarget::from_event(event)?;
        // Regex MatchData contains the full command after stripping the active
        // plugin prefix. Preserve the invocation prefix, including its spacing.
        let prefix = event
            .text()
            .trim()
            .strip_suffix(data.full_match.trim())
            .unwrap_or("")
            .to_owned();
        let service = self
            .service
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
            .ok_or_else(|| anyhow!("账户概览尚未初始化或已停用"))?;
        let result = async {
            let data = crate::public_visitor::service::clean_match(event, data)?;
            let upload = data.named("upload").is_some();
            let raw_view = data.named("view").unwrap_or("");
            // 发送 `ww上传无尽` / `ww上传深塔` / `ww上传矩阵` 且附带截图/引用消息时，在解析纯文本参数前直接走本地截图识别导入，
            // 避免同条消息中的图片占位符（如 `[CQ:image,...]`）触发参数校验失败；纯文字无图时保持原库街区上传。
            if upload
                && matches!(raw_view, "无尽" | "深塔" | "矩阵")
                && let Some(importer) = service.abyss_import()
                && importer.has_event_images(bot, event).await
            {
                if raw_view == "无尽" {
                    let outcome = importer.import_slash(bot, event).await?;
                    return Ok(QueryPage::ScreenshotImport(outcome));
                }
                if raw_view == "深塔" {
                    let outcome = importer.import_tower(bot, event).await?;
                    return Ok(QueryPage::ScreenshotImport(outcome));
                }
                if raw_view == "矩阵" {
                    let outcome = importer.import_matrix(bot, event).await?;
                    return Ok(QueryPage::ScreenshotImport(outcome));
                }
            }
            let request = request_from_match(&data)?;
            if let Some(visitor) = service.visitor() {
                if upload || matches!(request.kind, OverviewKind::Companion) {
                    if visitor.other_mention(event)?.is_some() {
                        return Err(user_error(if upload {
                            "成绩上传只支持本人登录账号，不能指定其他用户"
                        } else {
                            "伴行积分暂只支持本人已有证据，不读取他人私有面板"
                        }));
                    }
                } else if let Some(kind) = visitor_kind(&request, &data)
                    && let Some(page) = visitor
                        .query_if_public(
                            bot,
                            event,
                            kind,
                            request.uid.as_deref(),
                            request.page,
                            request.region_filter.as_deref(),
                        )
                        .await?
                {
                    return Ok(QueryPage::Public(kind, visitor, Box::new(page)));
                }
            } else if !event.native_user_mentions()?.is_empty() {
                return Err(user_error("公开提及查询尚未初始化"));
            }
            let page = if upload {
                service
                    .query_for_upload(bot, event, request.clone())
                    .await?
            } else {
                service.query(bot, event, request.clone()).await?
            };
            Ok::<_, anyhow::Error>(QueryPage::Own(request, Box::new(page)))
        }
        .await;
        let failure = match result {
            Ok(QueryPage::Public(kind, visitor, page)) => {
                let text = crate::public_visitor::service::continuation(&prefix, kind, &page);
                visitor
                    .deliver(bot.clone(), target.clone(), *page, text)
                    .await
                    .err()
            }
            Ok(QueryPage::Own(request, page)) => {
                let text = continuation(&prefix, &request, &page.rendered);
                service
                    .deliver(bot.clone(), target.clone(), *page, text)
                    .await
                    .err()
            }
            Ok(QueryPage::ScreenshotImport(
                crate::abyss_import::AbyssImportOutcome::Rendered { bytes, notice },
            )) => {
                let bot_clone = bot.clone();
                let target_clone = target.clone();
                service
                    .send(async move {
                        let seg = nuono_plugin::ImageSource::bytes(bytes)
                            .into_native_segment()
                            .await?;
                        bot_clone
                            .send_native_routed_notify(
                                &target_clone.route,
                                &target_clone.target,
                                vec![seg],
                            )
                            .await?;
                        if let Some(text) = notice {
                            let _ = bot_clone
                                .send_native_routed_notify(
                                    &target_clone.route,
                                    &target_clone.target,
                                    text,
                                )
                                .await;
                        }
                        Ok(())
                    })
                    .await
                    .err()
            }
            Err(error) => Some(error),
        };
        if let Some(error) = failure {
            let text = crate::utils::error_reply::public_error_message_with_prefix(
                &error,
                event.command_prefix(),
            )
            .unwrap_or_else(|| {
                // Upstream errors can carry response data or credentials. Only a
                // static diagnostic reaches logs or user messages here.
                tracing::warn!("账户概览操作未完成");
                "账户概览操作未完成，请稍后重试。".into()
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

pub fn commands(service: OverviewServiceHandle) -> Vec<Command> {
    let handler = Arc::new(OverviewHandler { service });
    [
        (
            r"^(?P<upload>上传)(?P<view>无尽|矩阵|深塔)(?P<params>[\s\S]*)$",
            "上传挑战战绩",
            "ww上传无尽／上传矩阵／上传深塔 [第N页] [UID=本人已绑定UID]",
            "主动提交本人真实海墟、奇点扩张最高队伍或深境区满星末层；需要管理员允许上传",
            true,
        ),
        (
            r"^(?P<view>探索度|探索|(?i:ts))(?P<params>[\s\S]*)$",
            "索拉里斯探索度",
            "ww探索 [大区]",
            "一图展示索拉里斯全境风景邮票图鉴，发送 ww探索 1~N 或大区名展开单区明细",
            false,
        ),
        (
            r"^(?P<view>皮肤收藏|收藏|皮肤)(?P<params>[\s\S]*)$",
            "皮肤收藏图鉴",
            "ww皮肤收藏",
            "查询服务返回的五类皮肤收藏；支持公开UID或原生@，未返回类别不推定为零",
            false,
        ),
        (
            r"^(?P<view>图鉴)(?P<params>[\s\S]*)$",
            "皮肤收藏图鉴",
            "ww图鉴",
            "皮肤收藏查询的原插件图鉴别名；支持公开UID或原生@",
            true,
        ),
    ]
    .into_iter()
    .map(|(pattern, title, usage, description, hidden)| {
        let mut cmd = Command::new(pattern, handler.clone())
            .match_type(TriggerType::Regex)
            .display_name(title)
            .usage(usage)
            .description(description)
            .priority(24);
        if hidden {
            cmd = cmd.hide_from_help();
        }
        cmd
    })
    .collect()
}
