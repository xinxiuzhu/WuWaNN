//! 海墟与深塔游戏内分享图识别导入、本地存储回退与本地榜单写入服务。

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::Result;
use chrono::Utc;
use nuono_plugin::{
    Bot, Event, PluginAssets, PluginHttpClient, PluginTaskScope, config::PluginConfigHandle,
};
use tokio::sync::Semaphore;

use super::{
    matcher::to_rgb_on_black,
    matrix::{
        build_matrix_rank_input, default_matrix_period, detect_matrix_image,
        merge_and_build_matrix_record, parse_matrix_ocr,
    },
    slash::{
        build_endless_rank_input, build_slash_record, estimate_endless_period_hour,
        match_slash_slots, parse_slash_ocr, prepare_slash_ocr_crop,
    },
    templates::{AbyssTemplateSet, harvest_matrix_buff_icons, harvest_slash_token_icons},
    tower::{
        analyze_tower_image, build_tower_record, parse_tower_uid_ocr, prepare_tower_uid_crop,
    },
};
use crate::{
    abyss::{ChallengeQuery, SlashFilter, TowerRegion},
    bind::LoginService,
    card_import::{
        config as ocr_config,
        ocr::{CloudOcr, OcrConfig, OcrDocument, OcrError, OcrProvider},
    },
    charinfo::CharacterSummary,
    database::{
        Binding, LocalChallengeKind, LocalChallengePayload, LocalChallengeRecord, WwRepository,
        challenge_rank::ChallengeRankKind,
    },
    graphics::CardRenderer,
    identity::{NativeOwner, ResolvedOwner},
    integrations::kuro::{
        KuroMatrixRecord, KuroSlashRecord, KuroTowerRecord, is_overseas_server_id,
    },
    native_delivery::NativeNotificationTarget,
    overview::{CachedRoleGear, OverviewPlayerProfile},
    render::document::RenderedPage,
    user_avatar::{AvatarFrame, AvatarState, AvatarStoreHandle},
    utils::{
        error_reply::{user_ensure, user_error},
        hot_data::CatalogHandle,
    },
};

pub type AbyssImportServiceHandle = Arc<Mutex<Option<Arc<AbyssImportService>>>>;

/// 挑战截图导入执行结果。
pub enum AbyssImportOutcome {
    Rendered {
        bytes: Vec<u8>,
        notice: Option<String>,
    },
}

pub struct AbyssImportService {
    repository: WwRepository,
    login: Arc<LoginService>,
    catalog: CatalogHandle,
    renderer: Arc<CardRenderer>,
    assets: PluginAssets,
    avatars: AvatarStoreHandle,
    http: PluginHttpClient,
    config: PluginConfigHandle,
    tasks: Arc<PluginTaskScope>,
    budget: Arc<Semaphore>,
    ocr_clients: Mutex<BTreeMap<String, CloudOcr>>,
    paddle_backoff_until: Mutex<Option<Instant>>,
}

impl AbyssImportService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        repository: WwRepository,
        login: Arc<LoginService>,
        catalog: CatalogHandle,
        renderer: Arc<CardRenderer>,
        assets: PluginAssets,
        avatars: AvatarStoreHandle,
        http: PluginHttpClient,
        config: PluginConfigHandle,
        tasks: Arc<PluginTaskScope>,
    ) -> Arc<Self> {
        Arc::new(Self {
            repository,
            login,
            catalog,
            renderer,
            assets,
            avatars,
            http,
            config,
            tasks,
            budget: Arc::new(Semaphore::new(3)),
            ocr_clients: Mutex::new(BTreeMap::new()),
            paddle_backoff_until: Mutex::new(None),
        })
    }

    /// 后台静默采集库街区海墟查询结果中的信物图标，供海墟分享图模板匹配使用。
    pub(crate) fn harvest_slash_tokens(&self, record: &KuroSlashRecord) {
        harvest_slash_token_icons(self.assets.clone(), self.tasks.clone(), record);
    }

    /// 后台静默采集库街区终焉矩阵查询结果中的增益图标，供矩阵截图模板匹配使用。
    pub(crate) fn harvest_matrix_buffs(&self, record: &KuroMatrixRecord) {
        harvest_matrix_buff_icons(self.assets.clone(), self.tasks.clone(), record);
    }

    /// 检查当前消息本身或所回复消息中是否包含图片，供 `overview` 区分截图导入与库街区纯文字上传。
    pub(crate) async fn has_event_images(&self, bot: &Bot, event: &Event<'_>) -> bool {
        if !event.all_inbound_images().is_empty() {
            return true;
        }
        if let (Some(route), Some(reply_id)) = (event.route(), event.reply_id())
            && let Ok(nuono_plugin::MessageLookup::Available(msg)) =
                bot.get_message(&route, &reply_id).await
        {
            return msg.segments.iter().any(|seg| {
                matches!(
                    seg,
                    nuono_plugin::domain::MessageSegment::Image { source, .. }
                        if !source.as_str().trim().is_empty()
                )
            });
        }
        false
    }

    /// 端到端识别海墟（无尽湍渊）游戏内分享图：
    /// 模板匹配角色与信物 → OCR 识别总分/上下半积分/特征码 → 写入本地 KV 与本地群/Bot 排行 → 渲染无尽展柜卡片。
    pub async fn import_slash(
        &self,
        bot: &Bot,
        event: &Event<'_>,
    ) -> Result<AbyssImportOutcome> {
        let (owner, bindings, default_binding) = self.resolve_caller_overseas_bindings(event).await?;
        let images = self.collect_images(bot, event, 1).await?;
        let Some(image_bytes) = images.into_iter().next() else {
            return Err(user_error(
                "请在同一条消息附上游戏内海墟分享图，或回复包含海墟分享图的消息（如：ww上传海墟）。",
            ));
        };

        let _permit = self
            .budget
            .clone()
            .try_acquire_owned()
            .map_err(|_| user_error("当前识图任务较忙，请稍等几秒再试。"))?;

        let assets = self.assets.clone();
        let catalog = self.catalog.get();
        let (slots, ocr_crop) = self
            .tasks
            .render("abyss-import-slash-match", move || {
                let img = image::load_from_memory(&image_bytes)
                    .map_err(|_| user_error("无法解码上传的图片，请重新发送原图。"))?;
                let rgb = to_rgb_on_black(&img);
                let templates = AbyssTemplateSet::load_from_assets(&assets, &catalog);
                let slots = match_slash_slots(&rgb, &templates)?;
                let crop = prepare_slash_ocr_crop(&rgb)?;
                Ok((slots, crop))
            })
            .await?;

        let (ocr_doc, provider_label) = self.recognize_with_fallback(&ocr_crop.png_bytes).await?;
        let numbers = parse_slash_ocr(&ocr_doc, &ocr_crop);
        tracing::info!(
            provider = %provider_label,
            total = ?numbers.total_score,
            halves = ?numbers.half_scores,
            uid = ?numbers.uid,
            "海墟分享图识别完成"
        );

        let (binding, uid_notice) =
            select_binding_for_uid(&bindings, default_binding, numbers.uid.as_deref())?;

        let now = Utc::now();
        let now_ms = now.timestamp_millis();
        let period_hour = self
            .repository
            .latest_challenge_period(ChallengeRankKind::Endless)
            .await
            .ok()
            .flatten()
            .and_then(|p| p.parse::<i64>().ok())
            .filter(|&h| h.saturating_mul(3_600_000) > now_ms)
            .unwrap_or_else(|| estimate_endless_period_hour(now));
        let remaining_ms = period_hour.saturating_mul(3_600_000) - now_ms;

        let record = build_slash_record(&slots, &numbers, Some(remaining_ms))?;

        let role_ids = collect_slash_role_ids(&record);
        let (roster, gear) =
            load_local_roster_and_gear(&self.repository, &owner, &binding, &role_ids).await;

        let (nickname, avatar) = self.resolve_player(bot, event).await;
        let local_record = LocalChallengeRecord::new(
            LocalChallengeKind::Slash,
            binding.game_uid.clone(),
            Some(nickname.clone()),
            LocalChallengePayload::Slash(record.clone()),
        )
        .with_period(Some(period_hour.to_string()));
        self.repository
            .save_local_challenge(&owner, &local_record)
            .await?;

        let rank_input = build_endless_rank_input(
            &record,
            period_hour,
            now,
            &roster,
            Some(nickname.clone()),
        )?;
        let target = NativeNotificationTarget::from_event(event)?;
        let group_target = crate::database::group_conversation(&target)
            .is_ok()
            .then_some(target);
        let rank_saved = self
            .repository
            .save_screenshot_challenge_rank_submission(
                &owner,
                &binding,
                &rank_input,
                binding.is_default,
                group_target.as_ref(),
                now,
            )
            .await;
        if let Err(error) = &rank_saved {
            tracing::warn!(%error, "截图海墟本地榜单落库未完成");
        }

        let profile = OverviewPlayerProfile {
            nickname: Some(nickname),
            union_level: None,
            world_level: None,
        };
        let rendered = self
            .renderer
            .slash_card(
                &binding.game_uid,
                SlashFilter::Floor(12),
                &record,
                &roster,
                &gear,
                Some(profile),
                false,
                avatar,
            )
            .await?;

        let mut notice_parts = Vec::new();
        if let Some(note) = uid_notice {
            notice_parts.push(note);
        }
        if rank_saved.is_err() {
            notice_parts.push("本地战绩已保存，但本地排行记录未能同步更新。".to_owned());
        }
        let notice = (!notice_parts.is_empty()).then(|| notice_parts.join("\n"));

        Ok(AbyssImportOutcome::Rendered {
            bytes: rendered.bytes,
            notice,
        })
    }

    /// 端到端识别逆境深塔（深境区）游戏内分享图：
    /// 6 行星级检测 + 18 槽圆形头像匹配 → 可选 OCR 校验特征码 → 写入本地 KV → 渲染三塔全景圣殿卡。
    pub async fn import_tower(
        &self,
        bot: &Bot,
        event: &Event<'_>,
    ) -> Result<AbyssImportOutcome> {
        let (owner, bindings, default_binding) = self.resolve_caller_overseas_bindings(event).await?;
        let images = self.collect_images(bot, event, 1).await?;
        let Some(image_bytes) = images.into_iter().next() else {
            return Err(user_error(
                "请在同一条消息附上游戏内逆境深塔分享图，或回复包含深塔分享图的消息（如：ww上传深塔）。",
            ));
        };

        let _permit = self
            .budget
            .clone()
            .try_acquire_owned()
            .map_err(|_| user_error("当前识图任务较忙，请稍等几秒再试。"))?;

        let assets = self.assets.clone();
        let catalog = self.catalog.get();
        let (analysis, uid_crop) = self
            .tasks
            .render("abyss-import-tower-match", move || {
                let img = image::load_from_memory(&image_bytes)
                    .map_err(|_| user_error("无法解码上传的图片，请重新发送原图。"))?;
                let rgb = to_rgb_on_black(&img);
                let templates = AbyssTemplateSet::load_from_assets(&assets, &catalog);
                let analysis = analyze_tower_image(&rgb, &templates)?;
                let uid_crop = prepare_tower_uid_crop(&rgb).ok();
                Ok((analysis, uid_crop))
            })
            .await?;

        // 深塔特征码 OCR 为可选增强：若未配置 OCR 或云端繁忙，直接沿用当前绑定 UID，不影响离线导入。
        let ocr_uid = match uid_crop {
            Some(crop) => self
                .recognize_with_fallback(&crop)
                .await
                .ok()
                .and_then(|(doc, _)| parse_tower_uid_ocr(&doc)),
            None => None,
        };

        let (binding, uid_notice) =
            select_binding_for_uid(&bindings, default_binding, ocr_uid.as_deref())?;
        tracing::info!(
            uid = %binding.game_uid,
            total_stars = analysis.total_stars(),
            "深塔分享图识别完成"
        );
        let record = build_tower_record(&analysis);

        let role_ids = collect_tower_role_ids(&record);
        let (roster, gear) =
            load_local_roster_and_gear(&self.repository, &owner, &binding, &role_ids).await;
        let (nickname, avatar) = self.resolve_player(bot, event).await;

        let local_record = LocalChallengeRecord::new(
            LocalChallengeKind::Tower,
            binding.game_uid.clone(),
            Some(nickname.clone()),
            LocalChallengePayload::Tower(record.clone()),
        );
        self.repository
            .save_local_challenge(&owner, &local_record)
            .await?;

        let profile = OverviewPlayerProfile {
            nickname: Some(nickname),
            union_level: None,
            world_level: None,
        };

        let rendered = self
            .renderer
            .tower_card(
                &binding.game_uid,
                TowerRegion::Deep,
                &record,
                &roster,
                &gear,
                Some(profile),
                false,
                avatar,
            )
            .await?;

        Ok(AbyssImportOutcome::Rendered {
            bytes: rendered.bytes,
            notice: uid_notice,
        })
    }

    /// 端到端识别终焉矩阵（奇点扩张）游戏内单张或多张截图：
    /// 逐图检测队伍条并匹配角色与增益 → 每图单次 OCR 解析队号/轮次/进度/得分 → 与本地当期记录增量合并 → 写入本地群/Bot 排行 → 渲染矩阵卡片。
    pub async fn import_matrix(
        &self,
        bot: &Bot,
        event: &Event<'_>,
    ) -> Result<AbyssImportOutcome> {
        let (owner, bindings, default_binding) = self.resolve_caller_overseas_bindings(event).await?;
        let images = self.collect_images(bot, event, 6).await?;
        user_ensure!(
            !images.is_empty(),
            "请在同一条消息附上 1–6 张游戏内终焉矩阵（奇点扩张）界面截图，或回复包含截图的消息（如：ww上传矩阵）。"
        );

        let _permit = self
            .budget
            .clone()
            .try_acquire_owned()
            .map_err(|_| user_error("当前识图任务较忙，请稍等几秒再试。"))?;

        let assets = self.assets.clone();
        let catalog = self.catalog.get();
        let detections = self
            .tasks
            .render("abyss-import-matrix-detect", move || {
                let templates = AbyssTemplateSet::load_from_assets(&assets, &catalog);
                let mut results = Vec::with_capacity(images.len());
                for raw in images {
                    let img = image::load_from_memory(&raw)
                        .map_err(|_| user_error("无法解码上传的矩阵截图，请重新发送原图。"))?;
                    let rgb = to_rgb_on_black(&img);
                    results.push(detect_matrix_image(&rgb, &templates)?);
                }
                Ok(results)
            })
            .await?;

        let mut all_teams = Vec::new();
        let mut ocr_uid: Option<String> = None;
        for detection in &detections {
            let (doc, provider_label) = self
                .recognize_with_fallback(&detection.ocr_crop.png_bytes)
                .await?;
            let parsed = parse_matrix_ocr(detection, &doc);
            tracing::info!(
                provider = %provider_label,
                rows = detection.rows.len(),
                parsed_teams = parsed.teams.len(),
                uid = ?parsed.uid,
                "单张矩阵截图识别完成"
            );
            if ocr_uid.is_none() && parsed.uid.is_some() {
                ocr_uid = parsed.uid;
            }
            all_teams.extend(parsed.teams);
        }

        let (binding, uid_notice) =
            select_binding_for_uid(&bindings, default_binding, ocr_uid.as_deref())?;

        let current_period = self
            .repository
            .latest_challenge_period(ChallengeRankKind::Matrix)
            .await
            .ok()
            .flatten()
            .unwrap_or_else(default_matrix_period);

        // 读取当期已保存的本地矩阵记录执行增量合并；换版本时自动清空旧版本队伍。
        let existing_local = self
            .repository
            .load_local_challenge(&owner, &binding.game_uid, LocalChallengeKind::Matrix)
            .await?;
        let merge_base = existing_local.as_ref().and_then(|saved| {
            if saved.period.as_deref() == Some(current_period.as_str())
                && let LocalChallengePayload::Matrix(rec) = &saved.payload
            {
                Some(rec)
            } else {
                None
            }
        });

        let record = merge_and_build_matrix_record(merge_base, &all_teams)?;
        let role_ids = collect_matrix_role_ids(&record);
        let (roster, gear) =
            load_local_roster_and_gear(&self.repository, &owner, &binding, &role_ids).await;
        let (nickname, avatar) = self.resolve_player(bot, event).await;

        let local_record = LocalChallengeRecord::new(
            LocalChallengeKind::Matrix,
            binding.game_uid.clone(),
            Some(nickname.clone()),
            LocalChallengePayload::Matrix(record.clone()),
        )
        .with_period(Some(current_period.clone()));
        self.repository
            .save_local_challenge(&owner, &local_record)
            .await?;

        let now = Utc::now();
        let target = NativeNotificationTarget::from_event(event)?;
        let group_target = crate::database::group_conversation(&target)
            .is_ok()
            .then_some(target);
        let rank_saved = match build_matrix_rank_input(
            &record,
            current_period,
            now,
            &roster,
            Some(nickname.clone()),
        ) {
            Ok(rank_input) => self
                .repository
                .save_screenshot_challenge_rank_submission(
                    &owner,
                    &binding,
                    &rank_input,
                    binding.is_default,
                    group_target.as_ref(),
                    now,
                )
                .await
                .map(|_| ()),
            Err(err) => Err(err),
        };
        if let Err(error) = &rank_saved {
            tracing::warn!(%error, "截图矩阵本地榜单落库未完成");
        }

        let profile = OverviewPlayerProfile {
            nickname: Some(nickname),
            union_level: None,
            world_level: None,
        };
        let rendered = self
            .renderer
            .matrix_card(
                &binding.game_uid,
                &record,
                &roster,
                &gear,
                Some(profile),
                false,
                avatar,
            )
            .await?;

        let mut notice_parts = Vec::new();
        if let Some(note) = uid_notice {
            notice_parts.push(note);
        }
        if rank_saved.is_err() {
            notice_parts.push("本地矩阵战绩已保存，但本地排行记录未能同步更新。".to_owned());
        }
        let notice = (!notice_parts.is_empty()).then(|| notice_parts.join("\n"));

        Ok(AbyssImportOutcome::Rendered {
            bytes: rendered.bytes,
            notice,
        })
    }

    /// 删除当前绑定 UID 下通过截图录入的本地海墟、深塔或矩阵记录（海墟与矩阵同步清理本地截图榜单行）。
    pub async fn delete_local(
        &self,
        event: &Event<'_>,
        kind: LocalChallengeKind,
    ) -> Result<String> {
        let (owner, _, binding) = self.resolve_caller_bindings(event).await?;
        let removed_local = self
            .repository
            .delete_local_challenge(&owner, &binding.game_uid, kind)
            .await?;
        let rank_kind = match kind {
            LocalChallengeKind::Slash => Some(ChallengeRankKind::Endless),
            LocalChallengeKind::Matrix => Some(ChallengeRankKind::Matrix),
            LocalChallengeKind::Tower => None,
        };
        let removed_rank = if let Some(rk) = rank_kind {
            self.repository
                .delete_screenshot_challenge_rank_submissions(&owner, &binding, rk)
                .await?
        } else {
            0
        };
        let label = kind.label();
        if removed_local || removed_rank > 0 {
            Ok(format!(
                "已删除 UID {} 的本地截图{}记录。",
                binding.game_uid, label
            ))
        } else {
            Ok(format!(
                "UID {} 当前没有通过截图保存的本地{}记录。",
                binding.game_uid, label
            ))
        }
    }

    /// 非库街区登录的国际服用户查询 `ww海墟` / `ww无尽` / `ww深塔` / `ww矩阵` 时的本地截图战绩回退渲染。
    pub(crate) async fn try_render_local_fallback(
        &self,
        owner: &ResolvedOwner,
        requested_uid: Option<&str>,
        query: ChallengeQuery,
        player_nickname: Option<String>,
        avatar: Option<AvatarFrame>,
    ) -> Result<Option<RenderedPage>> {
        let kind = match query {
            ChallengeQuery::Slash(_) => LocalChallengeKind::Slash,
            ChallengeQuery::Tower(TowerRegion::Deep) => LocalChallengeKind::Tower,
            ChallengeQuery::Matrix => LocalChallengeKind::Matrix,
            _ => return Ok(None),
        };
        let bindings = self.repository.bindings_for_owner(owner).await?;
        let binding = match requested_uid {
            Some(uid) => bindings.into_iter().find(|b| b.game_uid == uid),
            None => bindings
                .iter()
                .find(|b| b.is_default)
                .cloned()
                .or_else(|| bindings.into_iter().next()),
        };
        let Some(binding) = binding else {
            return Ok(None);
        };
        if is_cn_binding(&binding) {
            return Ok(None);
        }
        let Some(saved) = self
            .repository
            .load_local_challenge(owner, &binding.game_uid, kind)
            .await?
        else {
            return Ok(None);
        };
        let profile = OverviewPlayerProfile {
            nickname: player_nickname,
            union_level: None,
            world_level: None,
        };
        match (query, saved.payload) {
            (ChallengeQuery::Slash(filter), LocalChallengePayload::Slash(mut record)) => {
                // 动态校准剩余赛季毫秒数，避免展示过期的静态倒计时。
                if let Some(period_hour) = saved.period.as_deref().and_then(|p| p.parse::<i64>().ok()) {
                    let rem = period_hour.saturating_mul(3_600_000) - Utc::now().timestamp_millis();
                    record.season_end_time = (rem > 0).then_some(rem);
                }
                let role_ids = collect_slash_role_ids(&record);
                let (roster, gear) =
                    load_local_roster_and_gear(&self.repository, owner, &binding, &role_ids).await;
                let effective_filter = match filter {
                    SlashFilter::Regeneration | SlashFilter::Floor(12) => SlashFilter::Floor(12),
                    other => other,
                };
                let page = self
                    .renderer
                    .slash_card(
                        &binding.game_uid,
                        effective_filter,
                        &record,
                        &roster,
                        &gear,
                        Some(profile),
                        false,
                        avatar,
                    )
                    .await?;
                Ok(Some(page))
            }
            (
                ChallengeQuery::Tower(TowerRegion::Deep),
                LocalChallengePayload::Tower(record),
            ) => {
                let role_ids = collect_tower_role_ids(&record);
                let (roster, gear) =
                    load_local_roster_and_gear(&self.repository, owner, &binding, &role_ids).await;
                let page = self
                    .renderer
                    .tower_card(
                        &binding.game_uid,
                        TowerRegion::Deep,
                        &record,
                        &roster,
                        &gear,
                        Some(profile),
                        false,
                        avatar,
                    )
                    .await?;
                Ok(Some(page))
            }
            (ChallengeQuery::Matrix, LocalChallengePayload::Matrix(record)) => {
                let role_ids = collect_matrix_role_ids(&record);
                let (roster, gear) =
                    load_local_roster_and_gear(&self.repository, owner, &binding, &role_ids).await;
                let page = self
                    .renderer
                    .matrix_card(
                        &binding.game_uid,
                        &record,
                        &roster,
                        &gear,
                        Some(profile),
                        false,
                        avatar,
                    )
                    .await?;
                Ok(Some(page))
            }
            _ => Ok(None),
        }
    }

    async fn resolve_caller_bindings(
        &self,
        event: &Event<'_>,
    ) -> Result<(ResolvedOwner, Vec<Binding>, Binding)> {
        let native = NativeOwner::from_event(event)?;
        let owner = self.repository.resolve_owner(&native).await?;
        let bindings = self.login.bindings_for_event(event).await?;
        user_ensure!(
            !bindings.is_empty(),
            "请先使用 ww绑定 <UID> 绑定你的国际服鸣潮特征码后再上传挑战截图。"
        );
        let default_binding = bindings
            .iter()
            .find(|b| b.is_default)
            .cloned()
            .unwrap_or_else(|| bindings[0].clone());
        Ok((owner, bindings, default_binding))
    }

    /// 校验当前默认绑定必须为国际服 UID，屏蔽国服账号走截图导入。
    async fn resolve_caller_overseas_bindings(
        &self,
        event: &Event<'_>,
    ) -> Result<(ResolvedOwner, Vec<Binding>, Binding)> {
        let (owner, bindings, default_binding) = self.resolve_caller_bindings(event).await?;
        if is_cn_binding(&default_binding) {
            let has_overseas = bindings.iter().any(|b| !is_cn_binding(b));
            if has_overseas {
                return Err(user_error(format!(
                    "当前默认绑定为国服 UID（{}），请先使用 ww切换 切换到你的国际服 UID 后再上传截图；国服账号请直接使用 ww登录。",
                    default_binding.game_uid
                )));
            }
            return Err(user_error(format!(
                "国服账号（{}）请直接使用 ww登录 获取官方实时战绩（如 ww海墟 / ww深塔 / ww矩阵），截图导入仅面向国际服 UID 开放。",
                default_binding.game_uid
            )));
        }
        Ok((owner, bindings, default_binding))
    }

    async fn resolve_player(
        &self,
        bot: &Bot,
        event: &Event<'_>,
    ) -> (String, Option<AvatarFrame>) {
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

    async fn collect_images(
        &self,
        bot: &Bot,
        event: &Event<'_>,
        max_images: usize,
    ) -> Result<Vec<Vec<u8>>> {
        let max_bytes = nuono_plugin::media::MAX_IMAGE_BYTES;
        let mut inbound = event.all_inbound_images();
        let mut images = Vec::new();
        let mut attempted = 0usize;

        if inbound.is_empty()
            && let (Some(route), Some(reply_id)) = (event.route(), event.reply_id())
            && let Ok(nuono_plugin::MessageLookup::Available(msg)) =
                bot.get_message(&route, &reply_id).await
        {
            for segment in msg.segments {
                if images.len() >= max_images {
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
                                tracing::warn!(%error, "读取引用消息中的挑战截图失败");
                            }
                        }
                    }
                }
            }
            if attempted > 0 && images.is_empty() {
                return Err(user_error(
                    "引用消息中的截图读取失败或图片体积过大，请重新发送分享原图再试。",
                ));
            }
            return Ok(images);
        }

        for img in inbound.drain(..).take(max_images) {
            attempted += 1;
            match img.read(bot, &self.http, max_bytes).await {
                Ok(upload) => images.push(upload.bytes),
                Err(error) => {
                    tracing::warn!(%error, "读取挑战截图失败");
                }
            }
        }
        if attempted > 0 && images.is_empty() {
            return Err(user_error(
                "截图读取失败或图片体积过大，请重新发送分享原图再试。",
            ));
        }
        Ok(images)
    }

    fn ocr_client(&self, cfg: OcrConfig) -> Result<CloudOcr> {
        let key = serde_json::to_string(&cfg)?;
        let mut guard = self
            .ocr_clients
            .lock()
            .unwrap_or_else(|p| p.into_inner());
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
                        "挑战截图主 OCR 服务不可用，自动切换至 OCR.space 备用通道"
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
                tracing::warn!(%err, "挑战截图主备识图服务均暂时不可用");
                user_error("识图服务暂时繁忙，请稍后再试。")
            })?;
        Ok((doc, "OCR.space 备用".to_owned()))
    }
}

/// 读取当前绑定下已缓存的本地角色面板，提取共鸣链与武器精炼供挑战卡片直接渲染。
pub(crate) async fn load_local_roster_and_gear(
    repository: &WwRepository,
    owner: &ResolvedOwner,
    binding: &Binding,
    role_ids: &[u32],
) -> (Vec<CharacterSummary>, BTreeMap<u32, CachedRoleGear>) {
    if role_ids.is_empty() {
        return (Vec::new(), BTreeMap::new());
    }
    let Ok(entries) = repository.cached_characters(owner, binding, role_ids).await else {
        return (Vec::new(), BTreeMap::new());
    };
    let mut roster = Vec::with_capacity(entries.len());
    let mut gear = BTreeMap::new();
    for entry in entries {
        if let Some(snap) = entry.snapshot {
            let detail = snap.detail;
            if detail.role.role_id == entry.summary.role_id {
                let chain = detail
                    .chain_list
                    .iter()
                    .filter(|c| c.unlocked)
                    .count()
                    .min(6) as u8;
                let weapon_resonance = detail
                    .weapon_data
                    .reson_level
                    .and_then(|r| u8::try_from(r).ok())
                    .filter(|&r| (1..=5).contains(&r));
                gear.insert(
                    detail.role.role_id,
                    CachedRoleGear {
                        chain,
                        weapon_resonance,
                    },
                );
            }
        }
        roster.push(entry.summary);
    }
    (roster, gear)
}

/// 判断特征码是否属于国服（官服 / B 服，9 位 UID 小于 2 亿，常见以 10–19 开头）。
pub(crate) fn is_cn_uid(uid: &str) -> bool {
    uid.trim().parse::<u64>().is_ok_and(|id| id < 200_000_000)
}

/// 判断绑定是否属于国服账号（国服区服标识或国服号段 UID）。
pub(crate) fn is_cn_binding(binding: &Binding) -> bool {
    if binding
        .server_id
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty() && !is_overseas_server_id(s))
    {
        return true;
    }
    is_cn_uid(&binding.game_uid)
}

fn select_binding_for_uid(
    bindings: &[Binding],
    default_binding: Binding,
    ocr_uid: Option<&str>,
) -> Result<(Binding, Option<String>)> {
    let Some(uid) = ocr_uid else {
        return Ok((default_binding, None));
    };
    if is_cn_uid(uid) {
        return Err(user_error(format!(
            "截图中识别到的特征码 {uid} 属于国服账号，国服请使用 ww登录 直接同步官方战绩，不支持截图导入。"
        )));
    }
    if let Some(matched) = bindings
        .iter()
        .find(|b| b.game_uid == uid && !is_cn_binding(b))
    {
        return Ok((matched.clone(), None));
    }
    let note = format!(
        "提示：图中识别到的特征码 {uid} 与当前默认绑定 {} 不一致，已写入当前默认绑定。",
        default_binding.game_uid
    );
    Ok((default_binding, Some(note)))
}

fn collect_matrix_role_ids(record: &KuroMatrixRecord) -> Vec<u32> {
    let mut ids = BTreeSet::new();
    for mode in record.mode_details.iter().flatten() {
        for team in mode.teams.iter().flatten() {
            for role in team.role_list.iter().flatten() {
                if let Some(id) = role.role_id.filter(|&id| id > 0) {
                    ids.insert(id);
                }
            }
        }
    }
    ids.into_iter().collect()
}

fn collect_slash_role_ids(record: &KuroSlashRecord) -> Vec<u32> {
    let mut ids = BTreeSet::new();
    for diff in record.difficulty_list.iter().flatten() {
        for ch in diff.challenge_list.iter().flatten() {
            for half in ch.half_list.iter().flatten().flatten() {
                for role in half.role_list.iter().flatten() {
                    if let Some(id) = role.role_id.filter(|&id| id > 0) {
                        ids.insert(id);
                    }
                }
            }
        }
    }
    ids.into_iter().collect()
}

fn collect_tower_role_ids(record: &KuroTowerRecord) -> Vec<u32> {
    let mut ids = BTreeSet::new();
    for diff in record.difficulty_list.iter().flatten() {
        for area in diff.tower_area_list.iter().flatten() {
            for floor in area.floor_list.iter().flatten() {
                for role in floor.role_list.iter().flatten() {
                    if let Some(id) = role.role_id.filter(|&id| id > 0) {
                        ids.insert(id);
                    }
                }
            }
        }
    }
    ids.into_iter().collect()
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
