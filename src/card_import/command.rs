//! Chat review is owner-bound and every save names the displayed draft revision.
use super::{
    config, edit,
    icons::IconLibrary,
    model::*,
    names::{NameCatalog, stat_name},
    ocr::{CloudOcr, OcrConfig},
    parse::parse_card,
    service::CardImportService,
    store::{ImportOrigin, ImportScope, StoredDraft},
};
use crate::utils::error_reply::{
    reply_text, reply_text_with_prefix, user_anyhow as anyhow, user_bail as bail,
    user_ensure as ensure,
};
use crate::{
    catalog::{Catalog, CatalogKind},
    database::WwRepository,
    identity::{NativeOwner, ResolvedOwner},
};
use anyhow::Result;
use nuono_plugin::{
    CommandHandler, Locale, PluginHttpClient, PluginTaskScope, config::PluginConfigHandle,
    prelude::*,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::Semaphore;

struct CachedOcrIndexes {
    catalog_version: String,
    names: Arc<NameCatalog>,
    icons: Arc<IconLibrary>,
}

pub type CardImportHandle = Arc<Mutex<Option<Arc<CardImportContext>>>>;
pub struct CardImportContext {
    pub service: CardImportService,
    repository: WwRepository,
    catalog: crate::utils::hot_data::CatalogHandle,
    ocr_indexes: Mutex<CachedOcrIndexes>,
    http: PluginHttpClient,
    config: PluginConfigHandle,
    tasks: Arc<PluginTaskScope>,
    budget: Arc<Semaphore>,
    clients: Mutex<BTreeMap<String, CloudOcr>>,
}
impl CardImportContext {
    pub fn new(
        ctx: &PluginContext,
        catalog: impl Into<crate::utils::hot_data::CatalogHandle>,
        scoring: impl Into<crate::utils::hot_data::ScoringHandle>,
    ) -> Result<Self> {
        let catalog = catalog.into();
        let current = catalog.get();
        let ocr_indexes = CachedOcrIndexes {
            catalog_version: current.version().to_owned(),
            names: Arc::new(NameCatalog::bundled(&current)?),
            icons: Arc::new(IconLibrary::bundled(&current)?),
        };
        Ok(Self {
            service: CardImportService::new(ctx.db().clone(), catalog.clone(), scoring),
            repository: WwRepository::new(ctx.db().clone()),
            catalog,
            ocr_indexes: Mutex::new(ocr_indexes),
            http: ctx.http().clone(),
            config: ctx.config_handle().clone(),
            tasks: ctx.tasks().clone(),
            budget: Arc::new(Semaphore::new(2)),
            clients: Mutex::new(BTreeMap::new()),
        })
    }

    fn current_names(&self) -> Arc<NameCatalog> {
        self.current_ocr_indexes()
            .map(|(_, names, _)| names)
            .unwrap_or_else(|_| {
                self.ocr_indexes
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .names
                    .clone()
            })
    }
    fn current_ocr_indexes(&self) -> Result<(Arc<Catalog>, Arc<NameCatalog>, Arc<IconLibrary>)> {
        let catalog = self.catalog.get();
        let mut guard = self.ocr_indexes.lock().unwrap_or_else(|p| p.into_inner());
        if guard.catalog_version != catalog.version() {
            guard.names = Arc::new(NameCatalog::bundled(&catalog)?);
            guard.icons = Arc::new(IconLibrary::bundled(&catalog)?);
            guard.catalog_version = catalog.version().to_owned();
        }
        Ok((catalog, guard.names.clone(), guard.icons.clone()))
    }
    fn client(&self, config: OcrConfig) -> Result<CloudOcr> {
        let key = serde_json::to_string(&config)?;
        let mut clients = self.clients.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(client) = clients.get(&key) {
            return Ok(client.clone());
        }
        let client = CloudOcr::new(&self.http, config)?;
        if clients.len() >= 8 {
            clients.clear();
        }
        clients.insert(key, client.clone());
        Ok(client)
    }
    async fn import(
        &self,
        bot: &Bot,
        event: &Event<'_>,
        owner: &ResolvedOwner,
        language: Option<&str>,
    ) -> Result<StoredDraft> {
        let _permit = self
            .budget
            .clone()
            .try_acquire_owned()
            .map_err(|_| anyhow!("识图正忙，请稍等几秒再试"))?;
        let image_source = image_source(event)?
            .ok_or_else(|| anyhow!("请附一张配装图再发送"))?;
        let route = event
            .route()
            .ok_or_else(|| anyhow!("当前消息环境异常，请稍后再试"))?;
        let image = bot
            .read_inbound_image(
                &route,
                &image_source,
                event.message_id_str().as_deref(),
                &self.http,
                8 * 1024 * 1024,
            )
            .await?;
        let cfg_snapshot = self.config.snapshot();
        let cfg = config::settings(&cfg_snapshot, language)
            .map_err(|error| crate::utils::error_reply::user_error(error.to_string()))?;
        let key = config::token_for(&cfg_snapshot, cfg.provider);
        let provider = serde_json::to_value(cfg.provider)?
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let document = self
            .client(cfg)?
            .recognize(&image.bytes, key.as_deref())
            .await?;
        let (catalog, names, icons) = self.current_ocr_indexes()?;
        let hash = format!("{:x}", Sha256::digest(&image.bytes));
        let card = self
            .tasks
            .render("card-import-parse", move || {
                let mut card = parse_card(&document, &names)?;
                let pixels = crate::graphics::decode_image(&image.bytes)?.to_rgba8();
                icons.apply_candidates(&pixels, &mut card)?;
                card.validate(&catalog)?;
                Ok(card)
            })
            .await?;
        self.service
            .create_draft(
                owner,
                card,
                ImportOrigin {
                    source: "discord_card".into(),
                    image_sha256: hash,
                    ocr_provider: provider,
                },
            )
            .await
    }
}

pub fn say(locale: Locale, zh: &str, en: &str, ja: &str, ko: &str) -> String {
    match locale {
        Locale::ZhCn => zh,
        Locale::En => en,
        Locale::Ja => ja,
        Locale::Ko => ko,
    }
    .into()
}
fn unknown(locale: Locale) -> String {
    say(locale, "未知", "unknown", "不明", "알 수 없음")
}
fn scalar<T: std::fmt::Display>(field: &Field<T>, locale: Locale) -> String {
    field
        .value
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_else(|| unknown(locale))
}
fn name(field: &Field<u32>, kind: CatalogKind, names: &NameCatalog, locale: Locale) -> String {
    field
        .value
        .map(|id| format!("{} [{id}]", names.display(kind, id, locale.as_str())))
        .unwrap_or_else(|| unknown(locale))
}
fn stat_list(field: &Field<Vec<ImportStat>>, locale: Locale) -> String {
    match &field.value {
        None => unknown(locale),
        Some(stats) if stats.is_empty() => say(locale, "无", "none", "なし", "없음"),
        Some(stats) => stats
            .iter()
            .map(|s| format!("{} {}", stat_name(s.id, locale.as_str()), s.display_value()))
            .collect::<Vec<_>>()
            .join("; "),
    }
}
pub fn render_card(card: &CardDraft, names: &NameCatalog, locale: Locale) -> String {
    let mut out = format!(
        "{} · UID {}\nLv.{} · {} {}\n{} · Lv.{} · {} {}\n",
        name(&card.character_id, CatalogKind::Character, names, locale),
        scalar(&card.uid, locale),
        scalar(&card.character_level, locale),
        say(locale, "共鸣链", "Chain", "共鳴チェーン", "공명 체인"),
        scalar(&card.chain, locale),
        name(&card.weapon.id, CatalogKind::Weapon, names, locale),
        scalar(&card.weapon.level, locale),
        say(locale, "谐振", "Rank", "ランク", "공진"),
        scalar(&card.weapon.rank, locale)
    );
    out.push_str(&format!(
        "{}: {}\n{}: {}\n",
        say(
            locale,
            "角色突破",
            "Character ascension",
            "キャラクター突破",
            "캐릭터 돌파"
        ),
        scalar(&card.character_breach, locale),
        say(
            locale,
            "武器突破",
            "Weapon ascension",
            "武器突破",
            "무기 돌파"
        ),
        scalar(&card.weapon.breach, locale)
    ));
    for skill in &card.skills {
        let label = match skill.kind {
            SkillKind::Basic => say(locale, "普攻", "Basic", "通常攻撃", "일반 공격"),
            SkillKind::Skill => say(locale, "共鸣技能", "Skill", "共鳴スキル", "공명 스킬"),
            SkillKind::Forte => say(locale, "共鸣回路", "Forte", "共鳴回路", "공명 회로"),
            SkillKind::Liberation => say(locale, "共鸣解放", "Liberation", "共鳴解放", "공명 해방"),
            SkillKind::Intro => say(locale, "变奏", "Intro", "変奏スキル", "변주 스킬"),
        };
        out.push_str(&format!("{label}: {}\n", scalar(&skill.level, locale)));
    }
    for echo in &card.echoes {
        out.push_str(&format!(
            "\n#{} {} · COST {} · Lv.{}\n{}\n{}\n{}\n",
            echo.slot,
            name(&echo.id, CatalogKind::Echo, names, locale),
            scalar(&echo.cost, locale),
            scalar(&echo.level, locale),
            name(&echo.sonata_id, CatalogKind::Sonata, names, locale),
            stat_list(&echo.main_stats, locale),
            stat_list(&echo.sub_stats, locale)
        ));
        for (kind, label) in [
            (
                "echo",
                say(
                    locale,
                    "声骸候选",
                    "Echo candidates",
                    "音骸候補",
                    "에코 후보",
                ),
            ),
            (
                "sonata",
                say(
                    locale,
                    "套装候选",
                    "Set candidates",
                    "セット候補",
                    "세트 후보",
                ),
            ),
        ] {
            let candidates = echo
                .candidates
                .iter()
                .filter(|c| c.kind == kind)
                .take(3)
                .map(|c| {
                    format!(
                        "{} [{}] {:.2}",
                        names.display(
                            if kind == "echo" {
                                CatalogKind::Echo
                            } else {
                                CatalogKind::Sonata
                            },
                            c.id,
                            locale.as_str()
                        ),
                        c.id,
                        c.similarity
                    )
                })
                .collect::<Vec<_>>();
            if !candidates.is_empty() {
                out.push_str(&format!("{label}: {}\n", candidates.join(" / ")));
            }
        }
    }
    out
}
pub fn render_draft(draft: &StoredDraft, names: &NameCatalog, locale: Locale) -> String {
    let token = format!("{}@{}", draft.id, draft.revision);
    let mut text = say(
        locale,
        "配装识别草稿（未保存；不验证账号归属）",
        "Build draft (not saved; ownership is unverified)",
        "配装の下書き（未保存・アカウント所有権は未確認）",
        "장비 초안 (저장 전, 계정 소유권 미확인)",
    );
    text.push_str(&format!(
        "\n{token}\n{}",
        render_card(&draft.card, names, locale)
    ));
    if let Some(snapshot) = &draft.confirmed_snapshot_id {
        return format!(
            "{}\n{}\nww revise {snapshot}",
            say(
                locale,
                "此草稿已保存；修正请新建复核草稿。",
                "This draft is saved; revise it in a new draft.",
                "保存済みです。修正は新しい下書きで行います。",
                "저장된 초안입니다. 새 초안에서 수정하세요."
            ),
            render_card(&draft.card, names, locale)
        );
    }
    text.push_str(&format!("\n{}\nww edit {token} echo1.id <ID>\nww edit {token} echo5.sub none\nww confirm {token} <asia|europe|america|hmt|sea>",
        say(locale,"请对照原图核对。未知字段用 ? 保留；无副词条请明确填 none。","Review against the original image. Keep unknowns as ?; confirm empty substats with none.","元画像と照合してください。不明は ?、サブステータスなしは none。","원본 이미지와 대조하세요. 알 수 없는 값은 ?, 부옵션이 없으면 none을 입력하세요.")));
    text
}

fn image_source(event: &Event<'_>) -> Result<Option<String>> {
    let mut sources = Vec::new();
    if let Some(segments) = event.message().and_then(Value::as_array) {
        for segment in segments {
            if matches!(segment["type"].as_str(), Some("image" | "file")) {
                let source = ["url", "file"]
                    .iter()
                    .filter_map(|key| segment["data"][key].as_str())
                    .find(|s| !s.is_empty())
                    .ok_or_else(|| anyhow!("图片段缺少来源"))?;
                sources.push(source.to_owned());
            }
        }
    }
    ensure!(
        sources.len() <= 1,
        "每次请只发送一张配装卡 / Send one build card at a time"
    );
    Ok(sources.pop())
}
fn command_text(event: &Event<'_>) -> Result<String> {
    let text = event
        .message()
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter(|s| s["type"] == "text")
                .filter_map(|s| s["data"]["text"].as_str())
                .collect::<String>()
        })
        .unwrap_or_else(|| event.text().to_owned());
    let text = text.trim();
    let prefix = event.command_prefix();
    let text = if prefix.is_empty() {
        text
    } else {
        ensure!(
            text.get(..prefix.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(prefix)),
            "指令格式有误，请重新发送"
        );
        &text[prefix.len()..]
    };
    Ok(text.trim().to_owned())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Import,
    Review,
    Revise,
    Edit,
    Confirm,
    List,
    View,
    Score,
    Help,
}
pub fn parse_command(text: &str) -> Result<(Action, String)> {
    for (word, action) in [
        ("配装帮助", Action::Help),
        ("配装核对", Action::Review),
        ("配装复核", Action::Revise),
        ("配装修正", Action::Edit),
        ("配装确认", Action::Confirm),
        ("配装列表", Action::List),
        ("配装评分", Action::Score),
        ("导入配装", Action::Import),
        ("分析", Action::Import),
        ("配装", Action::View),
        ("import-help", Action::Help),
        ("analyze", Action::Import),
        ("import", Action::Import),
        ("review", Action::Review),
        ("revise", Action::Revise),
        ("edit", Action::Edit),
        ("confirm", Action::Confirm),
        ("imports", Action::List),
        ("imported", Action::View),
        ("score", Action::Score),
    ] {
        if text
            .get(..word.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(word))
        {
            let rest = &text[word.len()..];
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                return Ok((action, rest.trim().into()));
            }
        }
    }
    bail!("配装命令格式无效 / Invalid build import command")
}
fn token(input: &str) -> Result<(&str, i64)> {
    let (id, revision) = input.rsplit_once('@').ok_or_else(|| {
        anyhow!("请使用核对结果中的 ID@版本 / Use the ID@revision from the review")
    })?;
    uuid::Uuid::parse_str(id).map_err(|_| anyhow!("草稿 ID 无效 / Invalid draft ID"))?;
    let revision = revision
        .parse()
        .map_err(|_| anyhow!("草稿版本无效 / Invalid draft revision"))?;
    ensure!(revision > 0, "草稿版本无效");
    Ok((id, revision))
}
async fn send(bot: &Bot, text: String) -> Result<()> {
    let mut chunk = String::new();
    for line in text.lines() {
        if chunk.chars().count() + line.chars().count() > 1700 && !chunk.is_empty() {
            bot.send(std::mem::take(&mut chunk)).await?;
        }
        chunk.push_str(line);
        chunk.push('\n');
    }
    if !chunk.is_empty() {
        bot.send(chunk).await?;
    }
    Ok(())
}
struct Handler {
    handle: CardImportHandle,
}
#[async_trait::async_trait]
impl CommandHandler for Handler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, _: MatchData) -> Result<()> {
        let locale = event.locale();
        let prefix = event.command_prefix().to_owned();
        let result = async {
            let ctx = self
                .handle
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
                .ok_or_else(|| anyhow!("WuWaNN 尚未加载 / WuWaNN is not loaded"))?;
            let (action, args) = parse_command(&command_text(event)?)?;
            if action == Action::Help {
                return send(bot, help(locale)).await;
            }
            let native = NativeOwner::from_event(event)?;
            let owner = ctx.repository.resolve_owner(&native).await?;
            if action == Action::Import {
                let language = if args.is_empty() {
                    None
                } else {
                    Some(args.strip_prefix("lang=").unwrap_or(&args).to_owned())
                };
                config::settings(&ctx.config.snapshot(), language.as_deref())
                    .map_err(|error| crate::utils::error_reply::user_error(error.to_string()))?;
                let initial = image_source(event)?;
                let bot = bot.clone();
                let raw = event.raw().clone();
                let domain = event.domain_event().cloned();
                let queued = ctx.clone();
                let locale_context = event.locale_context();
                let prefix = prefix.clone();
                // Register before the prompt so an immediate image reply cannot be lost.
                let prepared = if initial.is_none() {
                    Some(bot.prepare_reply_event_wait(
                        Duration::from_secs(60),
                        nuono_plugin::ReplyWaitMode::Single,
                    )?)
                } else {
                    None
                };
                bot.send(say(
                    locale,
                    if initial.is_some() {
                        "正在识别配装卡，完成后会发送核对草稿。"
                    } else {
                        "请在 60 秒内发送一张配装卡。"
                    },
                    if initial.is_some() {
                        "Reading the build card. A review draft will follow."
                    } else {
                        "Send one build card within 60 seconds."
                    },
                    "配装カードを解析します。画像がない場合は60秒以内に送信してください。",
                    "장비 카드를 분석합니다. 이미지가 없으면 60초 이내에 보내 주세요.",
                ))
                .await?;
                ensure!(
                    ctx.tasks.try_spawn("card-import", async move {
                        let outcome = async {
                            let reply;
                            let event = if initial.is_some() {
                                Event::with_domain(&raw, domain.as_ref())
                                    .with_locale_context(locale_context)
                            } else {
                                reply = prepared
                                    .ok_or_else(|| anyhow!("缺少回复等待注册"))?
                                    .receive(Duration::from_secs(60))
                                    .await?;
                                let event = reply.event();
                                ensure!(
                                    NativeOwner::from_event(&event)? == native,
                                    "等待回复的用户身份发生变化 / Reply owner changed"
                                );
                                event
                            };
                            let draft = queued
                                .import(&bot, &event, &owner, language.as_deref())
                                .await?;
                            send(&bot, review_text(&queued, &draft, event.locale())).await
                        }
                        .await;
                        if let Err(error) = outcome {
                            tracing::warn!("鸣潮配装导入未确认完成");
                            let _ = send(
                                &bot,
                                reply_text_with_prefix(
                                    &error,
                                    &prefix,
                                    &say(
                                        locale,
                                        "配装导入未完成",
                                        "Build import was not completed",
                                        "配装のインポートに失敗しました",
                                        "장비 가져오기를 완료하지 못했습니다",
                                    ),
                                ),
                            )
                            .await;
                        }
                    }),
                    "插件已停用 / Plugin is stopped"
                );
                return Ok(());
            }
            let text = operate(&ctx, &owner, action, &args, locale).await?;
            send(bot, text).await
        }
        .await;
        if let Err(error) = result {
            tracing::warn!("鸣潮配装操作未确认完成");
            send(
                bot,
                reply_text_with_prefix(
                    &error,
                    &prefix,
                    &say(
                        locale,
                        "配装操作未完成",
                        "Build operation was not completed",
                        "配装の操作に失敗しました",
                        "장비 작업을 완료하지 못했습니다",
                    ),
                ),
            )
            .await?;
        }
        Ok(())
    }
}

async fn operate(
    ctx: &CardImportContext,
    owner: &ResolvedOwner,
    action: Action,
    args: &str,
    locale: Locale,
) -> Result<String> {
    match action {
        Action::Review => {
            let id = args.split('@').next().unwrap_or(args);
            uuid::Uuid::parse_str(id).map_err(|_| anyhow!("草稿 ID 无效 / Invalid draft ID"))?;
            let draft = ctx
                .service
                .store()
                .draft(owner, id)
                .await?
                .ok_or_else(|| anyhow!("草稿不存在或不属于你 / Draft not found"))?;
            Ok(review_text(ctx, &draft, locale))
        }
        Action::Revise => {
            if uuid::Uuid::parse_str(args).is_ok() {
                let snapshot = ctx
                    .service
                    .store()
                    .snapshot(owner, args)
                    .await?
                    .ok_or_else(|| anyhow!("配装快照不存在 / Build snapshot not found"))?;
                let draft = ctx
                    .service
                    .create_draft(owner, snapshot.card, snapshot.origin)
                    .await?;
                return Ok(review_text(ctx, &draft, locale));
            }
            // 支持按角色名直接从主表加载已导入的国际服面板（含 PCAP 与识图）进入声骸/套装编辑草稿。
            let mut name_parts = Vec::new();
            let mut server_filter: Option<String> = None;
            let mut uid_filter: Option<&str> = None;
            for part in args.split_whitespace() {
                if let Some(v) = part.strip_prefix("server=") {
                    let normalized = crate::integrations::kuro::normalize_overseas_server_id(v)
                        .ok_or_else(|| anyhow!("国际服区服须为 asia/america/europe/hmt/sea"))?;
                    server_filter = Some(normalized.to_owned());
                } else if let Some(v) = part.strip_prefix("uid=") {
                    uid_filter = Some(v);
                } else {
                    name_parts.push(part);
                }
            }
            ensure!(
                !name_parts.is_empty(),
                "用法：ww配装复核 <角色名或快照ID> [server=asia] [uid=...] / Usage: ww revise <character or snapshot ID>"
            );
            let names = ctx.current_names();
            let ids = names.resolve(CatalogKind::Character, &name_parts.join(" "));
            ensure!(
                ids.len() == 1,
                "未匹配到唯一角色，请使用完整角色名或角色 ID / Ambiguous or unknown character"
            );
            let mut matched = Vec::new();
            for binding in ctx.repository.bindings_for_owner(owner).await? {
                if uid_filter.is_some_and(|u| u != binding.game_uid)
                    || server_filter
                        .as_deref()
                        .is_some_and(|s| binding.server_id.as_deref() != Some(s))
                {
                    continue;
                }
                let entries = ctx
                    .repository
                    .cached_characters(owner, &binding, &ids)
                    .await?;
                for entry in entries {
                    if let Some(snapshot) = entry.snapshot {
                        matched.push((binding.clone(), snapshot));
                    }
                }
            }
            let editable: Vec<_> = matched
                .iter()
                .filter(|(_, snap)| snap.source != crate::database::PanelDataSource::KuroApi)
                .collect();
            if editable.is_empty() {
                if !matched.is_empty() {
                    bail!(
                        "国服库街区官方面板不支持手动修改，仅国际服导入面板支持改声骸与套装 / Official CN panels cannot be manually edited"
                    );
                }
                bail!(
                    "未找到该角色的国际服已导入面板，请先使用 ww上传pcap 或 ww分析 导入 / No imported global panel found"
                );
            }
            ensure!(
                editable.len() == 1,
                "匹配到多个国际服账号的该角色，请附带 server=... 或 uid=... 指定 / Multiple global accounts matched; add server= or uid="
            );
            let (binding, snapshot) = editable[0];
            let card = super::convert::draft_from_detail(&binding.game_uid, &snapshot.detail);
            let draft = ctx
                .service
                .create_draft(
                    owner,
                    card,
                    ImportOrigin {
                        source: "panel_edit".into(),
                        image_sha256: "0".repeat(64),
                        ocr_provider: "manual".into(),
                    },
                )
                .await?;
            Ok(review_text(ctx, &draft, locale))
        }
        Action::Edit => {
            let (stamp, rest) = args
                .split_once(char::is_whitespace)
                .ok_or_else(|| anyhow!("ww edit <ID@revision> <field> <value>"))?;
            let (field, value) = rest
                .trim()
                .split_once(char::is_whitespace)
                .ok_or_else(|| anyhow!("ww edit <ID@revision> <field> <value>"))?;
            let (id, revision) = token(stamp)?;
            let draft = ctx
                .service
                .store()
                .draft(owner, id)
                .await?
                .ok_or_else(|| anyhow!("草稿不存在或不属于你 / Draft not found"))?;
            let mut card = draft.card;
            let (catalog, names, _) = ctx.current_ocr_indexes()?;
            edit::apply_edit(&mut card, field, value, &names, &catalog)
                .map_err(|error| crate::utils::error_reply::user_error(error.to_string()))?;
            let draft = ctx.service.patch_draft(owner, id, revision, card).await?;
            Ok(review_text(ctx, &draft, locale))
        }
        Action::Confirm => {
            let mut parts = args.split_whitespace();
            let (id, revision) = token(parts.next().unwrap_or(""))?;
            let raw_server = parts.next().ok_or_else(|| {
                anyhow!("请选择服务器 / Choose server: asia / europe / america / hmt / sea")
            })?;
            let server = crate::integrations::kuro::normalize_overseas_server_id(raw_server)
                .ok_or_else(|| {
                    anyhow!("服务器无效 / Choose server: asia / europe / america / hmt / sea")
                })?;
            ensure!(parts.next().is_none(), "确认参数过多");
            let draft = ctx
                .service
                .store()
                .draft(owner, id)
                .await?
                .ok_or_else(|| anyhow!("草稿不存在或不属于你 / Draft not found"))?;
            let scope = ImportScope {
                region: "global".into(),
                server: server.into(),
                uid: draft
                    .card
                    .uid
                    .value
                    .clone()
                    .ok_or_else(|| anyhow!("请先确认 UID / Confirm UID first"))?,
                character_id: draft
                    .card
                    .character_id
                    .value
                    .ok_or_else(|| anyhow!("请先确认角色 / Confirm character first"))?,
                source: draft.origin.source.clone(),
            };
            let snapshot = ctx
                .service
                .confirm_draft(owner, id, revision, scope)
                .await?;
            Ok(format!(
                "{}\n{} · {} · UID {}\n{}\nww score {}\nww revise {}",
                say(
                    locale,
                    "配装面板已保存，现在可以直接用 ww<角色>面板、ww面板、ww练度 查看。",
                    "Build saved to the unified panel table; view it with ww <char> card, ww面板列表, or ww伤害 (CN panels unchanged).",
                    "配装を統合パネル表に保存しました。ww <キャラ> card 等で確認できます（中国サーバーは変更されません）。",
                    "장비를 통합 패널 테이블에 저장했습니다. ww <캐릭터> card 등으로 확인할 수 있습니다."
                ),
                snapshot.id,
                snapshot.scope.server,
                snapshot.scope.uid,
                score_text(ctx, &snapshot.card, locale),
                snapshot.id,
                snapshot.id
            ))
        }
        Action::List => {
            ensure!(args.is_empty(), "ww imports / ww配装列表");
            let mut text = say(
                locale,
                "你的截图配装与草稿",
                "Your imported builds and drafts",
                "インポート済み配装と下書き",
                "가져온 장비 및 초안",
            );
            let names = ctx.current_names();
            for draft in ctx.service.store().recent_drafts(owner, 10).await? {
                text.push_str(&format!(
                    "\n{}@{} · {} · {}",
                    draft.id,
                    draft.revision,
                    name(
                        &draft.card.character_id,
                        CatalogKind::Character,
                        &names,
                        locale
                    ),
                    if draft.confirmed_snapshot_id.is_some() {
                        "saved"
                    } else {
                        "draft"
                    }
                ));
            }
            for snapshot in ctx
                .service
                .store()
                .snapshots(owner, None, None, None, 10)
                .await?
            {
                text.push_str(&format!(
                    "\n{} · {} · UID {} · {}",
                    snapshot.id,
                    snapshot.scope.server,
                    snapshot.scope.uid,
                    names.display(
                        CatalogKind::Character,
                        snapshot.scope.character_id,
                        locale.as_str()
                    )
                ));
            }
            Ok(text)
        }
        Action::View | Action::Score => {
            let snapshot = if uuid::Uuid::parse_str(args).is_ok() {
                ctx.service
                    .store()
                    .snapshot(owner, args)
                    .await?
                    .ok_or_else(|| anyhow!("配装快照不存在 / Build snapshot not found"))?
            } else {
                let mut name_parts = vec![];
                let mut server = None;
                let mut uid = None;
                for arg in args.split_whitespace() {
                    if let Some(v) = arg.strip_prefix("server=") {
                        server = Some(v);
                    } else if let Some(v) = arg.strip_prefix("uid=") {
                        uid = Some(v);
                    } else {
                        name_parts.push(arg);
                    }
                }
                let names = ctx.current_names();
                let ids = names.resolve(CatalogKind::Character, &name_parts.join(" "));
                ensure!(
                    ids.len() == 1,
                    "请指定角色名或快照编号 / Choose a character or snapshot ID"
                );
                let snapshots = ctx
                    .service
                    .store()
                    .latest_scopes(owner, Some(ids[0]), server, uid, 50)
                    .await?;
                let mut latest = BTreeMap::new();
                for snapshot in snapshots {
                    latest
                        .entry(serde_json::to_string(&snapshot.scope)?)
                        .or_insert(snapshot);
                }
                if latest.len() != 1 {
                    let mut message = say(
                        locale,
                        "请用快照编号选择配装：",
                        "Choose a build by snapshot ID:",
                        "配装のスナップショットIDを選択してください：",
                        "스냅샷 ID로 장비를 선택하세요:",
                    );
                    for s in latest.values() {
                        message.push_str(&format!(
                            "\n{} · {} · UID {}",
                            s.id, s.scope.server, s.scope.uid
                        ));
                    }
                    if latest.is_empty() {
                        message.push_str("\nww分析 + image / ww analyze + image");
                    }
                    return Ok(message);
                }
                latest.into_values().next().unwrap()
            };
            let names = ctx.current_names();
            Ok(format!(
                "{} · {} · UID {} · {}\n{}\n{}\nww revise {}",
                snapshot.id,
                snapshot.scope.server,
                snapshot.scope.uid,
                snapshot.saved_at,
                if action == Action::View {
                    render_card(&snapshot.card, &names, locale)
                } else {
                    names.display(
                        CatalogKind::Character,
                        snapshot.scope.character_id,
                        locale.as_str(),
                    )
                },
                score_text(ctx, &snapshot.card, locale),
                snapshot.id
            ))
        }
        _ => Ok(help(locale)),
    }
}
fn review_text(ctx: &CardImportContext, draft: &StoredDraft, locale: Locale) -> String {
    let names = ctx.current_names();
    format!(
        "{}\n{}",
        render_draft(draft, &names, locale),
        score_text(ctx, &draft.card, locale)
    )
}
fn score_text(ctx: &CardImportContext, card: &CardDraft, locale: Locale) -> String {
    let names = ctx.current_names();
    render_score(ctx.service.score(card), &names, locale)
}
pub(crate) fn render_score(
    report: Result<super::scoring::ImportScoreReport>,
    names: &NameCatalog,
    locale: Locale,
) -> String {
    match report {
        Ok(report) => match report.score {
            Some(score) => {
                let mut text = format!(
                    "{}: {:.2} · {}\n{} ({})",
                    say(locale, "声骸评分", "Echo score", "音骸スコア", "에코 점수"),
                    score.total_score,
                    score.grade,
                    score.template_name,
                    score.template_id
                );
                for echo in score.echoes {
                    text.push_str(&format!(
                        "\n#{} {}: {:.2} · {}",
                        echo.slot,
                        names.display(CatalogKind::Echo, echo.echo_id, locale.as_str()),
                        echo.score,
                        echo.grade
                    ));
                }
                text.push_str(&format!("\n{}",say(locale,"使用内置权重；未应用自定义评分配置。本批不计算伤害。","Uses builtin weights; custom scoring settings are not applied. Damage calculation is not included.","内蔵ウェイトを使用します。カスタム設定とダメージ計算は適用されません。","기본 가중치를 사용합니다. 사용자 지정 설정과 피해 계산은 적용되지 않습니다.")));
                text
            }
            None => format!(
                "{}\n{}",
                say(
                    locale,
                    "评分还需要核对：",
                    "Review these fields before scoring:",
                    "スコア計算前に確認が必要です：",
                    "점수 계산 전에 확인할 항목:"
                ),
                report.missing.join(", ")
            ),
        },
        Err(error) => reply_text(
            &error,
            &say(
                locale,
                "暂不能评分",
                "Cannot score yet",
                "スコアを計算できません",
                "아직 점수를 계산할 수 없습니다",
            ),
        ),
    }
}
fn help(locale: Locale) -> String {
    format!(
        "{}\nww分析 [lang=zh-Hant] + 图片\nww analyze [lang=en] + image\nww review <ID@revision>\nww edit <ID@revision> echo1.id <ID>\nww edit <ID@revision> echo1.sonata <ID>\nww edit <ID@revision> echo1.sub ATK=40;Crit. Rate=8.7%\nww edit <ID@revision> echo5.sub none\nww confirm <ID@revision> asia\nww brant card [source=global] [server=asia] [uid=...]\nww xiangliyao card\nww score <snapshot ID>\nww revise <snapshot ID>\nww imports\n{}\n{}",
        say(
            locale,
            "截图配装：识别 → 核对 → 确认保存 → 评分",
            "Screenshot builds: recognize → review → confirm → score",
            "配装カード：認識 → 確認・修正 → 保存 → 採点",
            "장비 카드: 인식 → 검토 → 확인 및 저장 → 점수"
        ),
        say(
            locale,
            "英文面板：ww <角色键> card。角色键内部不能有空格，兼容大小写；例如 xiangliyao，显示名仍可写成 Xiangli Yao。中文 ww长离面板 保留。",
            "English panel lookup: ww <character key> card. Character keys are case-insensitive and cannot contain spaces; use xiangliyao. Display names may still use spaces, such as Xiangli Yao.",
            "英語の面板検索：ww <キャラキー> card。キー内の空白は不可、大文字・小文字は区別しません（例：xiangliyao）。表示名は Xiangli Yao のままです。",
            "영어 패널 조회: ww <캐릭터 키> card. 키 안에는 공백을 넣을 수 없으며 대소문자는 구분하지 않습니다(예: xiangliyao). 표시 이름은 Xiangli Yao처럼 공백을 유지합니다."
        ),
        say(
            locale,
            "中文：配装复核／配装核对／配装修正／配装确认／配装列表／配装／配装评分。修正字段：uid、角色、等级、链、武器、武器等级、谐振、普攻、共鸣技能、共鸣回路、共鸣解放、变奏、声骸1名称／套装／cost／等级／主词条／副词条；1可换为2–5。未知填 ?，词条用分号分隔。",
            "Fields: uid, character, level, chain, breach, weapon, weapon.level, weapon.breach, weapon.rank, skill.basic/skill/forte/liberation/intro, echo1.id/sonata/cost/level/main/sub (slots 1–5). Use ? for unknown; separate stats with semicolons.",
            "不明な項目は ?、サブステータスなしは none。項目名は英語コマンドと共通です。",
            "알 수 없는 항목은 ?, 부옵션이 없으면 none. 필드 이름은 영어 명령과 같습니다."
        )
    )
}
pub fn commands(handle: CardImportHandle) -> Vec<Command> {
    let handler = Arc::new(Handler { handle });
    [
        "配装帮助",
        "配装核对",
        "配装复核",
        "配装修正",
        "配装确认",
        "配装列表",
        "配装评分",
        "导入配装",
        "分析",
        "配装",
        "import-help",
        "analyze",
        "import",
        "review",
        "revise",
        "edit",
        "confirm",
        "imports",
        "imported",
        "score",
    ]
    .into_iter()
    .map(|name| {
        let command = Command::new(name, handler.clone());
        let command = if matches!(name, "分析" | "导入配装" | "analyze") {
            // Raw platform text can append [图片] without whitespace. The handler
            // validates the text segments before any OCR request is made.
            command.match_type(TriggerType::Prefix)
        } else {
            command
        };
        command
            .description("截图配装导入、核对、保存与评分 / Reviewed build-card imports")
            .usage("ww配装帮助 / ww import-help")
            .hide_from_help()
            .priority(1)
    })
    .collect()
}

#[cfg(test)]
#[path = "command_tests.rs"]
mod tests;
