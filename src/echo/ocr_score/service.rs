//! 声骸截图 OCR 识图评分服务：OCR 自动降级路由、角色模板同源计分与本人面板代入预览。

use std::{
    collections::BTreeMap,
    io::Cursor,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::Result;
use nuono_plugin::{
    Bot, Event, PluginHttpClient, PluginTaskScope, config::PluginConfigHandle,
};
use tokio::sync::Semaphore;

use super::parser::{
    ParsedEchoScreenshot, SubstatRollInfo, parse_echo_document, substat_roll_info,
};
use crate::{
    bind::LoginService,
    card_import::{
        config as ocr_config,
        ocr::{CloudOcr, OcrConfig, OcrDocument, OcrError, OcrProvider},
    },
    catalog::CatalogKind,
    character_aliases::CharacterNameResolver,
    charinfo::scoring::{EchoScore, PropertySource, ScoreGrade, ScoreProjection, ScoringTemplate},
    database::{CharacterSnapshot, WwRepository},
    graphics::CardRenderer,
    identity::NativeOwner,
    scoring_config::ScoringConfigService,
    user_avatar::{AvatarState, AvatarStoreHandle},
    utils::{
        error_reply::{user_ensure, user_error},
        hot_data::{CatalogHandle, ScoringHandle},
    },
};

pub type EchoOcrScoreServiceHandle = Arc<Mutex<Option<Arc<EchoOcrScoreService>>>>;

/// 渲染给 `card.rs` 的单件声骸代入本人面板对比结果。
#[derive(Clone, Debug)]
pub struct PanelSwapPreview {
    /// 被替换槽位（1–5），若为空槽直接装入则为 `None`。
    pub replaced_slot: Option<usize>,
    pub replaced_score: f64,
    pub old_total: f64,
    pub new_total: f64,
    pub delta: f64,
    pub old_grade: ScoreGrade,
    pub new_grade: ScoreGrade,
}

/// 单件声骸评分结果（含副词条档位与代入预览）。
#[derive(Clone, Debug)]
pub struct ScoredEchoItem {
    pub parsed: ParsedEchoScreenshot,
    pub score: EchoScore,
    pub roll_infos: Vec<Option<SubstatRollInfo>>,
    pub effective_count: usize,
    pub avg_purity_pct: f64,
    pub swap_preview: Option<PanelSwapPreview>,
}

/// 整张评分画册数据（支持单件、2 件左右对比与多件纵向合图）。
#[derive(Clone, Debug)]
pub struct EchoOcrCardData {
    pub role_id: u32,
    pub role_name: String,
    pub attribute_id: u32,
    pub chain_label: String,
    pub template_name: String,
    pub player_nickname: String,
    pub player_avatar: Option<crate::user_avatar::AvatarFrame>,
    pub items: Vec<ScoredEchoItem>,
}

pub struct EchoOcrScoreService {
    repository: WwRepository,
    login: Arc<LoginService>,
    catalog: CatalogHandle,
    scoring: ScoringHandle,
    scoring_config: Arc<ScoringConfigService>,
    names: Arc<CharacterNameResolver>,
    renderer: Arc<CardRenderer>,
    avatars: AvatarStoreHandle,
    http: PluginHttpClient,
    config: PluginConfigHandle,
    tasks: Arc<PluginTaskScope>,
    budget: Arc<Semaphore>,
    clients: Mutex<BTreeMap<String, CloudOcr>>,
    paddle_backoff_until: Mutex<Option<Instant>>,
}

impl EchoOcrScoreService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        repository: WwRepository,
        login: Arc<LoginService>,
        catalog: CatalogHandle,
        scoring: ScoringHandle,
        scoring_config: Arc<ScoringConfigService>,
        names: Arc<CharacterNameResolver>,
        renderer: Arc<CardRenderer>,
        avatars: AvatarStoreHandle,
        http: PluginHttpClient,
        config: PluginConfigHandle,
        tasks: Arc<PluginTaskScope>,
    ) -> Arc<Self> {
        Arc::new(Self {
            repository,
            login,
            catalog,
            scoring,
            scoring_config,
            names,
            renderer,
            avatars,
            http,
            config,
            tasks,
            budget: Arc::new(Semaphore::new(3)),
            clients: Mutex::new(BTreeMap::new()),
            paddle_backoff_until: Mutex::new(None),
        })
    }

    /// 端到端执行：解析角色 → 读取截图 → OCR（带自动备用降级）→ 拆分校准 → 同源计分 → 生成 1200px 卡片。
    pub async fn score_from_event(
        &self,
        bot: &Bot,
        event: &Event<'_>,
        char_query: &str,
        chain_hint: Option<u8>,
        cost_hint: Option<u8>,
    ) -> Result<Vec<u8>> {
        let candidate_ids = self.resolve_character_candidates(char_query).await?;
        let catalog = self.catalog.get();
        let fallback_role_id = candidate_ids[0];
        let fallback_role_name = catalog
            .entry_for(CatalogKind::Character, fallback_role_id)
            .map(|e| e.name.clone())
            .unwrap_or_else(|| char_query.trim().to_owned());

        let raw_images = self.collect_event_images(bot, event).await?;
        user_ensure!(
            !raw_images.is_empty(),
            "请在同一条消息附上声骸截图，或回复包含声骸截图的消息（如：ww{fallback_role_name}评分）。"
        );

        let _permit = self
            .budget
            .clone()
            .try_acquire_owned()
            .map_err(|_| user_error("当前识图任务较忙，请稍等几秒再试。"))?;

        // 优先查找本人已缓存的该角色面板（含男女漂泊者多形态），自动匹配本人实际共鸣链与套装权重。
        let cached_snapshot = self.load_cached_character(event, &candidate_ids).await;
        let role_id = cached_snapshot
            .as_ref()
            .map(|snap| snap.detail.role.role_id)
            .unwrap_or(fallback_role_id);
        let role_name = catalog
            .entry_for(CatalogKind::Character, role_id)
            .map(|e| e.name.clone())
            .unwrap_or(fallback_role_name);

        let scoring_snapshot = self.scoring_config.snapshot().await?;
        let scoring = self.scoring.get();

        let (attribute_id, chain_label, template_name, template, cached_projection) =
            if let Some(explicit_chain) = chain_hint {
                // 显式指定链数（如 `ww今汐6链评分`）：若本人面板恰好同链则保留面板代入预览，否则按指定链权重独立评分。
                if let Some(snapshot) = cached_snapshot.as_ref()
                    && let Ok(proj) =
                        scoring.calculate_with_configuration(&snapshot.detail, &scoring_snapshot)
                    && proj.chain == explicit_chain
                {
                    (
                        snapshot.detail.role.attribute_id,
                        format!("{}链", proj.chain),
                        proj.template_name.clone(),
                        proj.template.clone(),
                        Some(proj),
                    )
                } else {
                    let (role, proj) = scoring.default_projection_with_chain(
                        role_id,
                        role_name.clone(),
                        explicit_chain,
                        &scoring_snapshot,
                    )?;
                    (
                        role.attribute_id,
                        format!("{}链", proj.chain),
                        proj.template_name,
                        proj.template,
                        None,
                    )
                }
            } else if let Some(snapshot) = cached_snapshot.as_ref() {
                match scoring.calculate_with_configuration(&snapshot.detail, &scoring_snapshot) {
                    Ok(proj) => (
                        snapshot.detail.role.attribute_id,
                        format!("{}链", proj.chain),
                        proj.template_name.clone(),
                        proj.template.clone(),
                        Some(proj),
                    ),
                    Err(_) => {
                        let (role, proj) = scoring.default_projection_with_configuration(
                            role_id,
                            role_name.clone(),
                            &scoring_snapshot,
                        )?;
                        (
                            role.attribute_id,
                            "默认0链".into(),
                            proj.template_name,
                            proj.template,
                            None,
                        )
                    }
                }
            } else {
                let (role, proj) = scoring.default_projection_with_configuration(
                    role_id,
                    role_name.clone(),
                    &scoring_snapshot,
                )?;
                (
                    role.attribute_id,
                    "默认0链".into(),
                    proj.template_name,
                    proj.template,
                    None,
                )
            };

        let mut parsed_echoes: Vec<ParsedEchoScreenshot> = Vec::new();

        for img_bytes in raw_images.iter().take(4) {
            let (slices, is_wide_split) = self
                .tasks
                .render("echo-ocr-preprocess", {
                    let bytes = img_bytes.clone();
                    move || Ok(preprocess_image(&bytes))
                })
                .await?;
            let mut image_echoes = Vec::new();
            for (idx, slice) in slices.iter().enumerate() {
                // 极宽截图前两段为左右切分，第三段为整图兜底；前两段已识别到声骸则跳过整图兜底。
                if is_wide_split && idx >= 2 && !image_echoes.is_empty() {
                    break;
                }
                let (doc, provider_label) = self.recognize_with_fallback(slice).await?;
                let mut found = parse_echo_document(&doc, cost_hint, Some(&catalog));
                tracing::info!(
                    provider = %provider_label,
                    ocr_lines = doc.lines.len(),
                    parsed_echoes = found.len(),
                    "声骸截图 OCR 解析完成"
                );
                if !found.is_empty() {
                    image_echoes.append(&mut found);
                    if !is_wide_split {
                        break;
                    }
                }
            }
            parsed_echoes.append(&mut image_echoes);
        }

        user_ensure!(
            !parsed_echoes.is_empty(),
            "未能从截图中识别出有效的声骸词条，请发送清晰的声骸详情或调谐结果截图。"
        );

        let mut items = Vec::with_capacity(parsed_echoes.len());
        for parsed in parsed_echoes {
            let echo_id = parsed.echo_id.unwrap_or(0);
            let score = scoring.score_single_echo(
                role_id,
                parsed.cost,
                echo_id,
                &parsed.main_props,
                &parsed.sub_props,
                &template,
            )?;
            let item = build_scored_item(parsed, score, &template, cached_projection.as_ref());
            items.push(item);
        }

        let (player_nickname, player_avatar) = self.resolve_player(bot, event).await;
        let card_data = EchoOcrCardData {
            role_id,
            role_name,
            attribute_id,
            chain_label,
            template_name,
            player_nickname,
            player_avatar,
            items,
        };

        self.renderer.echo_ocr_score_card(card_data).await
    }

    async fn resolve_character_candidates(&self, raw_query: &str) -> Result<Vec<u32>> {
        let query = raw_query.trim();
        user_ensure!(
            !query.is_empty(),
            "请指定角色名，例如：ww今汐评分 或 ww长离3c"
        );
        let catalog = self.catalog.get();
        let ids = match self.names.resolve(query).await {
            Ok(ids) if !ids.is_empty() => ids,
            _ => catalog.resolve_character(query).unwrap_or_default(),
        };
        if !ids.is_empty() {
            return Ok(ids);
        }
        Err(user_error(format!(
            "未找到角色“{query}”，请检查名称或别名后再试。"
        )))
    }

    async fn load_cached_character(
        &self,
        event: &Event<'_>,
        role_ids: &[u32],
    ) -> Option<CharacterSnapshot> {
        let native = NativeOwner::from_event(event).ok()?;
        let owner = self.repository.resolve_owner(&native).await.ok()?;
        let bindings = self.login.bindings_for_event(event).await.ok()?;
        let binding = bindings
            .iter()
            .find(|b| b.is_default)
            .or_else(|| bindings.first())?;
        let entries = self
            .repository
            .cached_characters(&owner, binding, role_ids)
            .await
            .ok()?;
        entries.into_iter().find_map(|entry| entry.snapshot)
    }

    async fn resolve_player(
        &self,
        bot: &Bot,
        event: &Event<'_>,
    ) -> (String, Option<crate::user_avatar::AvatarFrame>) {
        let nickname = event
            .sender_card()
            .or_else(|| {
                let n = event.sender_nick().trim();
                (!n.is_empty()).then_some(n)
            })
            .unwrap_or("漂泊者")
            .to_owned();
        let store = self
            .avatars
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let avatar = match store {
            Some(s) => match s.for_event(bot, event, false).await {
                Ok(frame) => Some(frame),
                Err(_) => Some(s.fallback(AvatarState::Failed)),
            },
            None => None,
        };
        (nickname, avatar)
    }

    async fn collect_event_images(&self, bot: &Bot, event: &Event<'_>) -> Result<Vec<Vec<u8>>> {
        let max_bytes = nuono_plugin::media::MAX_IMAGE_BYTES;
        let mut inbound = event.all_inbound_images();
        let mut images = Vec::new();
        let mut attempted = 0usize;

        // 部分 OneBot 实现未在事件中内嵌被引用消息图片，回退调用 get_message 反查引用消息
        if inbound.is_empty()
            && let (Some(route), Some(reply_id)) = (event.route(), event.reply_id())
            && let Ok(nuono_plugin::MessageLookup::Available(msg)) =
                bot.get_message(&route, &reply_id).await
        {
            for segment in msg.segments {
                if images.len() >= 4 {
                    break;
                }
                if let nuono_plugin::domain::MessageSegment::Image { source, .. } = segment {
                    let raw = source.as_str().trim();
                    if !raw.is_empty() {
                        attempted += 1;
                        match bot
                            .read_inbound_image(&route, raw, Some(&reply_id), &self.http, max_bytes)
                            .await
                        {
                            Ok(upload) => images.push(upload.bytes),
                            Err(error) => {
                                tracing::warn!(%error, "读取引用消息中的声骸截图失败");
                            }
                        }
                    }
                }
            }
            if attempted > 0 && images.is_empty() {
                return Err(user_error(
                    "声骸截图读取失败或图片体积过大，请重新发送截图再试。",
                ));
            }
            return Ok(images);
        }

        for img in inbound.drain(..).take(4) {
            attempted += 1;
            match img.read(bot, &self.http, max_bytes).await {
                Ok(upload) => images.push(upload.bytes),
                Err(error) => {
                    tracing::warn!(%error, "读取声骸截图失败");
                }
            }
        }
        if attempted > 0 && images.is_empty() {
            return Err(user_error(
                "声骸截图读取失败或图片体积过大，请重新发送截图再试。",
            ));
        }
        Ok(images)
    }

    fn ocr_client(&self, cfg: OcrConfig) -> Result<CloudOcr> {
        let key = serde_json::to_string(&cfg)?;
        let mut guard = self.clients.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = guard.get(&key) {
            return Ok(existing.clone());
        }
        let client = CloudOcr::new(&self.http, cfg).map_err(|e| user_error(e.to_string()))?;
        if guard.len() >= 8 {
            guard.clear();
        }
        guard.insert(key, client.clone());
        Ok(client)
    }

    /// 优先调用主 OCR 服务；若配置了 OCR.space 备用且 Paddle 排队/超时/异常，自动切备用并进入冷却窗口。
    async fn recognize_with_fallback(&self, image: &[u8]) -> Result<(OcrDocument, String)> {
        let cfg_snapshot = self.config.snapshot();
        let mut primary_cfg = ocr_config::settings(&cfg_snapshot, Some("zh-CN"))
            .map_err(|e| user_error(e.to_string()))?;
        let primary_token = ocr_config::token_for(&cfg_snapshot, primary_cfg.provider);

        let fallback_policy = ocr_config::fallback_policy(&cfg_snapshot, primary_cfg.provider);
        let fallback_token = if fallback_policy.is_some() {
            ocr_config::token_for(&cfg_snapshot, OcrProvider::OcrSpace)
        } else {
            None
        };
        let can_fallback = fallback_policy.is_some() && fallback_token.is_some();

        let in_cooldown = can_fallback
            && self
                .paddle_backoff_until
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .is_some_and(|until| Instant::now() < until);

        if !in_cooldown {
            if let Some(policy) = fallback_policy.as_ref().filter(|_| can_fallback) {
                primary_cfg.total_timeout_secs =
                    primary_cfg.total_timeout_secs.min(policy.paddle_wait_secs);
                primary_cfg.request_timeout_secs = primary_cfg
                    .request_timeout_secs
                    .min(policy.paddle_wait_secs);
                primary_cfg.queue_abort_secs = Some(policy.queue_abort_secs);
            }
            let primary_label = provider_display_name(primary_cfg.provider);
            let client = self.ocr_client(primary_cfg)?;
            match client
                .recognize_with_scaling(image, primary_token.as_deref())
                .await
            {
                Ok(doc) => return Ok((doc, primary_label.to_owned())),
                Err(err) if can_fallback && should_failover(&err) => {
                    if let Some(policy) = fallback_policy.as_ref()
                        && policy.cooldown_secs > 0
                    {
                        *self
                            .paddle_backoff_until
                            .lock()
                            .unwrap_or_else(|p| p.into_inner()) =
                            Some(Instant::now() + Duration::from_secs(policy.cooldown_secs));
                    }
                    tracing::warn!(
                        error = %err,
                        "主 OCR 服务繁忙或不可用，自动切换至 OCR.space 备用通道"
                    );
                }
                Err(err) => {
                    return Err(user_error(format!("识图未完成：{err}")));
                }
            }
        }

        let policy =
            fallback_policy.ok_or_else(|| user_error("识图服务暂时不可用，请稍后重试。"))?;
        let client = self.ocr_client(policy.space_config)?;
        let doc = client
            .recognize_with_scaling(image, fallback_token.as_deref())
            .await
            .map_err(|err| {
                tracing::warn!(%err, "主备识图服务均暂时不可用");
                user_error("识图服务暂时繁忙，请稍后再试。")
            })?;
        Ok((doc, "OCR.space 备用".to_owned()))
    }
}

fn should_failover(err: &OcrError) -> bool {
    matches!(
        err,
        OcrError::Busy
            | OcrError::Timeout
            | OcrError::Transport
            | OcrError::RateLimited { .. }
            | OcrError::Http { .. }
            | OcrError::ProviderRejected { .. }
            | OcrError::NoPositionedText
    )
}

fn provider_display_name(provider: OcrProvider) -> &'static str {
    match provider {
        OcrProvider::PaddleJobs => "PaddleOCR Jobs",
        OcrProvider::PaddleSync => "PaddleOCR",
        OcrProvider::PaddleLegacy => "PaddleOCR",
        OcrProvider::OcrSpace => "OCR.space",
    }
}

/// 预处理截图：中低分辨率 (<800px) 执行 2 倍放大，四周补充 5px 黑边防边缘字截断；极宽横屏按左右两段切分并附整图兜底。
fn preprocess_image(image_bytes: &[u8]) -> (Vec<Vec<u8>>, bool) {
    let Ok(mut img) = image::load_from_memory(image_bytes) else {
        return (vec![image_bytes.to_vec()], false);
    };
    let (mut w, mut h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return (vec![image_bytes.to_vec()], false);
    }
    if w < 800 && w * 2 <= 3800 && h * 2 <= 3800 {
        img = img.resize(w * 2, h * 2, image::imageops::FilterType::Lanczos3);
        w = img.width();
        h = img.height();
    }

    let pad_and_encode = |src: &image::DynamicImage| -> Option<Vec<u8>> {
        let pad = 5u32;
        let rgb = src.to_rgb8();
        let mut padded = image::RgbImage::from_pixel(
            rgb.width() + pad * 2,
            rgb.height() + pad * 2,
            image::Rgb([0, 0, 0]),
        );
        image::imageops::overlay(&mut padded, &rgb, i64::from(pad), i64::from(pad));
        let mut out = Cursor::new(Vec::new());
        padded.write_to(&mut out, image::ImageFormat::Png).ok()?;
        Some(out.into_inner())
    };

    if w > h.saturating_mul(3) {
        let strip_w = w / 2;
        let left = img.crop_imm(0, 0, strip_w, h);
        let right = img.crop_imm(strip_w, 0, w - strip_w, h);
        let mut slices = Vec::with_capacity(3);
        if let Some(bytes) = pad_and_encode(&left) {
            slices.push(bytes);
        }
        if let Some(bytes) = pad_and_encode(&right) {
            slices.push(bytes);
        }
        if let Some(bytes) = pad_and_encode(&img) {
            slices.push(bytes);
        }
        if !slices.is_empty() {
            return (slices, true);
        }
    }

    if let Some(bytes) = pad_and_encode(&img) {
        (vec![bytes], false)
    } else {
        (vec![image_bytes.to_vec()], false)
    }
}

/// 汇总单件声骸的有效词条数、满值率、副词条档位及代入本人面板变化。
pub(crate) fn build_scored_item(
    parsed: ParsedEchoScreenshot,
    score: EchoScore,
    template: &ScoringTemplate,
    cached_projection: Option<&ScoreProjection>,
) -> ScoredEchoItem {
    let mut roll_infos = Vec::new();
    let mut effective_count = 0usize;
    let mut purity_sum = 0.0;

    for entry in score
        .entries
        .iter()
        .filter(|e| e.source == PropertySource::Sub)
    {
        let roll = substat_roll_info(&entry.attribute_name, &entry.original_value);
        // 与角色面板四阶词条着色保持同一口径：凡命中 S/A/B 且有实际得分的副词条均计为有效词条。
        let is_effective = entry.grade_hint.grade.is_some() && entry.normalized_score > 0.0;
        if is_effective {
            effective_count += 1;
            if let Some(info) = roll {
                purity_sum += info.purity_ratio;
            }
        }
        roll_infos.push(roll);
    }

    let avg_purity_pct = if effective_count > 0 {
        (purity_sum / effective_count as f64) * 100.0
    } else {
        0.0
    };

    let swap_preview = cached_projection.and_then(|proj| {
        compute_panel_swap_preview(proj, parsed.cost, score.normalized_score, template)
    });

    ScoredEchoItem {
        parsed,
        score,
        roll_infos,
        effective_count,
        avg_purity_pct,
        swap_preview,
    }
}

fn compute_panel_swap_preview(
    proj: &ScoreProjection,
    cost: u8,
    new_score: f64,
    template: &ScoringTemplate,
) -> Option<PanelSwapPreview> {
    if proj.echoes.is_empty() {
        return None;
    }
    let old_total = proj.total_score;
    let old_grade = proj.total_grade;

    // 优先找当前已装备同 Cost 中得分最低的槽位替换；若未满 5 件且总 Cost 允许则直接补入空位
    let current_cost_sum: u8 = proj.echoes.iter().map(|e| e.cost).sum();
    let weakest_same_cost = proj
        .echoes
        .iter()
        .filter(|e| e.cost == cost)
        .min_by(|a, b| a.normalized_score.total_cmp(&b.normalized_score));

    let (replaced_slot, replaced_score) = if proj.echoes.len() < 5 && current_cost_sum + cost <= 12
    {
        (None, 0.0)
    } else if let Some(weakest) = weakest_same_cost {
        (Some(weakest.slot + 1), weakest.normalized_score)
    } else {
        return None;
    };

    let new_total = ((old_total - replaced_score + new_score) * 100.0).round() / 100.0;
    let delta = ((new_total - old_total) * 100.0).round() / 100.0;
    let new_grade = template.grade_total(new_total).unwrap_or(old_grade);

    Some(PanelSwapPreview {
        replaced_slot,
        replaced_score,
        old_total,
        new_total,
        delta,
        old_grade,
        new_grade,
    })
}
