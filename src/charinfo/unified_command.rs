//! 统一本人面板查询：国服库街区与国际服导入（抓包/识图）统一落主表后共用同一套图片面板渲染。
use super::{
    lookup::{PanelCandidate, PanelMatches, PanelRegion, PanelSelector},
    service::PanelService,
};
use crate::utils::error_reply::{
    reply_text_with_prefix, user_anyhow as anyhow, user_bail as bail, user_ensure as ensure,
};
use crate::{
    card_import::{command::say, names::NameCatalog},
    catalog::CatalogKind,
    database::PanelDataSource,
    graphics::{CardRendererHandle, PanelPlayerProfile, current_renderer},
    identity::{NativeOwner, ResolvedOwner},
    integrations::kuro::server_display_label,
    native_delivery::NativeNotificationTarget,
    user_avatar::AvatarStoreHandle,
};
use anyhow::Result;
use nuono_plugin::{Bot, Event, Locale};
use std::{sync::Arc, time::Duration};

const CHOICE_LIMIT: usize = 20;
const CHOICE_TIMEOUT: Duration = Duration::from_secs(60);

fn query(input: &str) -> Result<(String, PanelSelector)> {
    ensure!(input.len() <= 2048, "面板查询过长 / Query is too long");
    let mut name = Vec::new();
    let mut selector = PanelSelector::default();
    for part in input.split_whitespace() {
        let Some((key, value)) = part.split_once('=') else {
            name.push(part);
            continue;
        };
        ensure!(!value.is_empty(), "筛选值不能为空 / Empty selector");
        match key.to_ascii_lowercase().as_str() {
            "source" => {
                ensure!(selector.source.is_none(), "来源不能重复 / Duplicate source");
                selector.source = Some(match value.to_ascii_lowercase().as_str() {
                    "cn" => PanelRegion::Cn,
                    "global" => PanelRegion::Global,
                    _ => bail!("来源须为 cn 或 global / Source must be cn or global"),
                });
            }
            "uid" => {
                ensure!(selector.uid.is_none(), "UID 不能重复 / Duplicate UID");
                ensure!(
                    (6..=20).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit()),
                    "UID 无效 / Invalid UID"
                );
                selector.uid = Some(value.into());
            }
            "server" => {
                ensure!(
                    selector.server.is_none(),
                    "服务器不能重复 / Duplicate server"
                );
                ensure!(
                    value.len() <= 64
                        && value
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
                    "服务器无效 / Invalid server"
                );
                selector.server = Some(value.to_ascii_lowercase());
            }
            _ => bail!("未知筛选项 / Unknown selector: {key}"),
        }
    }
    ensure!(!name.is_empty(), "请指定角色 / Specify a character");
    Ok((name.join(" "), selector))
}

fn selection(text: &str, count: usize) -> Result<Option<usize>> {
    let text = text.trim();
    if matches!(
        text.to_lowercase().as_str(),
        "取消" | "cancel" | "キャンセル" | "취소"
    ) {
        return Ok(None);
    }
    let number = text.parse::<usize>().map_err(|_| {
        anyhow!("请回复列表中的编号；重新发送面板指令可再次选择 / Reply with a listed number, or run the panel command again")
    })?;
    ensure!(
        (1..=count).contains(&number),
        "选择编号超出范围 / Selection is out of range"
    );
    Ok(Some(number - 1))
}

fn source_label(candidate: &PanelCandidate, locale: Locale) -> String {
    match (candidate.region, candidate.snapshot.as_deref()) {
        (PanelRegion::Cn, Some(_)) => say(
            locale,
            "国服 · 库街区",
            "CN · Kuro",
            "中国サーバー · Kuro",
            "중국 서버 · Kuro",
        ),
        (PanelRegion::Cn, None) => say(
            locale,
            "国服 · 尚无缓存",
            "CN · no cached panel",
            "中国サーバー · キャッシュなし",
            "중국 서버 · 저장된 패널 없음",
        ),
        (PanelRegion::Global, Some(snap)) => match snap.source {
            PanelDataSource::Pcap => say(
                locale,
                "国际服 · 抓包导入",
                "Global · PCAP",
                "グローバル · PCAP",
                "글로벌 · PCAP",
            ),
            PanelDataSource::CardOcr => say(
                locale,
                "国际服 · 配装识图",
                "Global · OCR",
                "グローバル · OCR",
                "글로벌 · OCR",
            ),
            PanelDataSource::KuroApi => say(locale, "国际服", "Global", "グローバル", "글로벌"),
        },
        (PanelRegion::Global, None) => say(
            locale,
            "国际服 · 尚无面板",
            "Global · no panel",
            "グローバル · パネルなし",
            "글로벌 · 패널 없음",
        ),
    }
}

fn menu(matches: &PanelMatches, names: &NameCatalog, locale: Locale) -> String {
    let mut text = say(
        locale,
        "找到多个面板，请选择本次查看的账号和来源：",
        "Choose an account and source for this query:",
        "今回表示するアカウントとデータ元を選択してください：",
        "이번에 볼 계정과 출처를 선택하세요:",
    );
    for (i, candidate) in matches.candidates.iter().take(CHOICE_LIMIT).enumerate() {
        let source = source_label(candidate, locale);
        let server_part = server_display_label(candidate.server())
            .map(|label| format!(" · {label}"))
            .unwrap_or_default();
        text.push_str(&format!(
            "\n{}. {} [{}] · {source}{server_part} · UID {}",
            i + 1,
            names.display(
                CatalogKind::Character,
                candidate.character_id(),
                locale.as_str()
            ),
            candidate.character_id(),
            candidate.uid()
        ));
    }
    if matches.truncated || matches.candidates.len() > CHOICE_LIMIT {
        text.push_str(&say(
            locale,
            "\n候选较多，请加 source=cn/global、uid=… 或 server=… 缩小查询后再选择。",
            "\nToo many matches. Add source=cn/global, uid=… or server=… and query again.",
            "\n候補が多いため、source=cn/global、uid=…、server=…で絞り込んで再検索してください。",
            "\n후보가 많습니다. source=cn/global, uid=…, server=…으로 좁혀 다시 조회하세요.",
        ));
    } else {
        text.push_str(&say(
            locale,
            "\n60 秒内回复编号，或回复“取消”。本次选择不改变默认账号。",
            "\nReply with a number within 60 seconds, or cancel. This does not change your default account.",
            "\n60秒以内に番号、または「キャンセル」を返信してください。既定のアカウントは変更しません。",
            "\n60초 안에 번호 또는 ‘취소’를 보내세요. 기본 계정은 변경되지 않습니다.",
        ));
    }
    text
}

fn chunks(text: &str) -> Vec<String> {
    let mut chunks = vec![];
    let mut chunk = String::new();
    for ch in text.chars() {
        chunk.push(ch);
        if chunk.chars().count() >= 1700 {
            chunks.push(std::mem::take(&mut chunk));
        }
    }
    if !chunk.is_empty() {
        chunks.push(chunk);
    }
    chunks
}

pub(super) async fn handle(
    service: &Arc<PanelService>,
    renderer: &CardRendererHandle,
    avatars: &AvatarStoreHandle,
    bot: &Bot,
    event: &Event<'_>,
    args: &str,
) -> Result<()> {
    service.ensure_active()?;
    let (name, selector) = query(args)?;
    let owner = service.owner_for_event(event).await?;
    service.auto_enroll_group_for_event(&owner, event).await;
    let ids = service.resolve_character_name(&name).await?;
    let lookup = service.panel_lookup();
    let matches = lookup.find(&owner, &ids, &selector).await?;
    let locale = event.locale();
    let target = NativeNotificationTarget::from_event(event)?;
    let player = super::command::resolve_panel_player(avatars, bot, event).await;
    let uncached_query = super::lookup::is_single_rover_gender_pair(&ids).then_some(name);
    if let Some(candidate) = matches.single() {
        return deliver(
            service.clone(),
            renderer.clone(),
            bot.clone(),
            target,
            owner,
            candidate.clone(),
            uncached_query,
            player,
        )
        .await;
    }
    if matches.candidates.is_empty() {
        bot.send(say(
            locale,
            "未找到匹配面板。国服请使用 ww登录 / ww刷新全部面板；国际服请使用 ww上传pcap 上传 .pcap 抓包（或私聊直传 .pcap 文件 / ww分析 附图导入）。",
            "No matching panel. Use ww登录 for CN, or ww上传pcap / ww analyze for Global.",
            "該当パネルがありません。中国サーバーは ww登录、グローバルは ww上传pcap または ww analyze をご利用ください。",
            "일치하는 패널이 없습니다. 중국 서버는 ww登录, 글로벌은 ww上传pcap 또는 ww analyze를 사용하세요.",
        ))
        .await?;
        return Ok(());
    }
    let names = NameCatalog::bundled(&service.lookup_catalog())?;
    let text = menu(&matches, &names, locale);
    let interactive = !matches.truncated && matches.candidates.len() <= CHOICE_LIMIT;
    let pending = interactive
        .then(|| bot.prepare_reply_event_wait(CHOICE_TIMEOUT, nuono_plugin::ReplyWaitMode::Single))
        .transpose()?;
    for chunk in chunks(&text) {
        service.ensure_owner_current(&owner).await?;
        service.ensure_active()?;
        bot.send(chunk).await?;
    }
    let Some(pending) = pending else {
        return Ok(());
    };
    let service = service.clone();
    let scope = service.lookup_tasks();
    let renderer = renderer.clone();
    let bot = bot.clone();
    let prefix = event.command_prefix().to_owned();
    ensure!(
        scope.try_spawn("panel-source-choice", async move {
            let result = async {
                let reply = pending.receive(CHOICE_TIMEOUT).await.map_err(|_| {
                    anyhow!("选择已过期或被新查询替代，请重新查询 / Selection expired or was replaced; query again")
                })?;
                let event = reply.event();
                ensure!(
                    NativeOwner::from_event(&event)? == *owner.native()
                        && NativeNotificationTarget::from_event(&event)? == target,
                    "选择会话已变化 / Selection session changed"
                );
                let selected = selection(event.text(), matches.candidates.len())?;
                if let Some(index) = selected {
                    deliver(
                        service.clone(),
                        renderer,
                        bot.clone(),
                        target,
                        owner.clone(),
                        matches.candidates[index].clone(),
                        uncached_query.clone(),
                        player,
                    )
                    .await?;
                } else {
                    service.ensure_owner_current(&owner).await?;
                    bot.send(say(
                        event.locale(),
                        "已取消本次选择。",
                        "Selection cancelled.",
                        "選択をキャンセルしました。",
                        "선택을 취소했습니다.",
                    ))
                    .await?;
                }
                Ok::<_, anyhow::Error>(())
            }
            .await;
            if let Err(error) = result
                && service.ensure_active().is_ok()
                && service.ensure_owner_current(&owner).await.is_ok()
            {
                tracing::warn!("鸣潮面板选择查询未确认完成");
                let _ = bot
                    .send(reply_text_with_prefix(
                        &error,
                        &prefix,
                        &say(
                            locale,
                            "面板查询未完成",
                            "Panel query was not completed",
                            "パネルを表示できませんでした",
                            "패널 조회를 완료하지 못했습니다",
                        ),
                    ))
                    .await;
            }
        }),
        "插件已停用 / Plugin is stopped"
    );
    Ok(())
}

async fn deliver(
    service: Arc<PanelService>,
    renderer: CardRendererHandle,
    bot: Bot,
    target: NativeNotificationTarget,
    owner: ResolvedOwner,
    candidate: PanelCandidate,
    uncached_rover_query: Option<String>,
    mut player: PanelPlayerProfile,
) -> Result<()> {
    service.ensure_active()?;
    target.validate_for_owner(&owner)?;
    service
        .panel_lookup()
        .ensure_current(&owner, &candidate)
        .await?;
    // 未缓存的男女双形态漂泊者使用原始角色名（如“雷主”），让实时刷新按库街区实际角色列表自动命中玩家真实性别。
    let view_query = match (candidate.snapshot.is_some(), uncached_rover_query) {
        (false, Some(rover_query)) => rover_query,
        _ => candidate.character_id.to_string(),
    };
    let view = service
        .character_for_view(&owner, &candidate.binding, &view_query)
        .await?;
    let configuration = service.scoring_configuration().await?;
    let prepared = service
        .prepare_selected_personal_rank(&owner, &candidate.binding, &view.snapshot)
        .await?;
    service
        .enrich_player_levels(&owner, &candidate.binding, &mut player)
        .await;
    let pages = current_renderer(&renderer)?
        .character_with_personal_rank_pages_for_player(
            candidate.binding.game_uid.clone(),
            view.snapshot,
            configuration.clone(),
            prepared.display().cloned(),
            player,
            view.freshly_refreshed,
        )
        .await?;
    service
        .deliver_ranked_panel_pages_with_notice(
            bot,
            target,
            prepared,
            configuration,
            pages,
            None,
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn query_keeps_multiword_names_and_requires_unambiguous_filters() {
        let (name, filters) = query("Xiangli Yao source=global uid=712345678 server=Asia").unwrap();
        assert_eq!(name, "Xiangli Yao");
        assert_eq!(filters.source, Some(PanelRegion::Global));
        assert_eq!(filters.uid.as_deref(), Some("712345678"));
        assert_eq!(filters.server.as_deref(), Some("asia"));
        for invalid in [
            "",
            "source=global",
            "Brant source=bad",
            "Brant uid=x",
            "Brant uid=123456789 uid=123456788",
            "Brant random=x",
        ] {
            assert!(query(invalid).is_err(), "{invalid}");
        }
    }
    #[test]
    fn choices_are_exact_bounded_and_cancellable() {
        assert_eq!(selection(" 2 ", 3).unwrap(), Some(1));
        for text in ["取消", "CANCEL", "キャンセル", "취소"] {
            assert_eq!(selection(text, 3).unwrap(), None);
        }
        for text in ["0", "4", "-1", "1 2", "ww分析"] {
            assert!(selection(text, 3).is_err());
        }
    }
    #[test]
    fn invalid_selectors_remain_actionable_through_shared_error_replies() {
        for (input, expected) in [
            ("Brant source=bad", "来源须为 cn 或 global"),
            ("Brant random=x", "未知筛选项 / Unknown selector: random"),
        ] {
            let error = query(input)
                .unwrap_err()
                .context("private lookup diagnostics");
            let message = reply_text_with_prefix(&error, "鸣潮", "fallback");
            assert!(message.contains(expected), "{message}");
            assert!(!message.contains("private"));
        }
        assert!(
            reply_text_with_prefix(&selection("0", 3).unwrap_err(), "ww", "fallback")
                .contains("选择编号超出范围")
        );
    }
}
