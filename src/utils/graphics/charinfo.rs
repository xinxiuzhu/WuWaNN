//! 角色面板、权重、伤害计算、面板对比、刷新总览与角色列表渲染调度。

use std::collections::BTreeSet;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use image::{RgbaImage, imageops};
use nuono_plugin::ImageOutputSettings;

use crate::database::ArtworkKind;
use crate::user_avatar::AvatarFrame;

use super::{CardRenderer, decode_image, encode_card, panel_icons};

/// 角色面板与总览卡顶栏的玩家展示信息（昵称、平台头像、联觉等级与世界等级）。
#[derive(Clone, Debug, Default)]
pub struct PanelPlayerProfile {
    pub nickname: Option<String>,
    pub avatar: Option<AvatarFrame>,
    pub union_level: Option<u32>,
    pub world_level: Option<u32>,
}

impl PanelPlayerProfile {
    pub(super) fn avatar_fingerprint(&self) -> u64 {
        self.avatar
            .as_ref()
            .and_then(|frame| frame.real_image())
            .map_or(0_u64, |img| {
                crate::render::theme::raw_rgba_fast_fingerprint(
                    img.width(),
                    img.height(),
                    img.as_raw(),
                )
            })
    }

    pub(super) fn avatar_canvas_image(&self) -> Option<nuono_canvas::Image> {
        let img = self.avatar.as_ref()?.real_image()?;
        nuono_canvas::Image::from_rgba8(img.width(), img.height(), img.as_raw().to_vec()).ok()
    }
}

impl CardRenderer {
    pub async fn character(
        &self,
        uid: String,
        snapshot: crate::database::CharacterSnapshot,
    ) -> Result<Vec<u8>> {
        self.character_with_configuration(
            uid,
            snapshot,
            Arc::new(crate::scoring_config::ScoringConfigSnapshot::default()),
        )
        .await
    }

    pub async fn character_with_configuration(
        &self,
        uid: String,
        snapshot: crate::database::CharacterSnapshot,
        configuration: Arc<crate::scoring_config::ScoringConfigSnapshot>,
    ) -> Result<Vec<u8>> {
        self.character_with_personal_rank(uid, snapshot, configuration, None)
            .await
    }

    pub async fn character_with_personal_rank(
        &self,
        uid: String,
        snapshot: crate::database::CharacterSnapshot,
        configuration: Arc<crate::scoring_config::ScoringConfigSnapshot>,
        personal_rank: Option<
            crate::integrations::public_content::personal_rank::PersonalRankDisplay,
        >,
    ) -> Result<Vec<u8>> {
        let mut pages = self
            .character_with_personal_rank_pages(uid, snapshot, configuration, personal_rank)
            .await?;
        ensure!(pages.len() == 1, "角色面板包含多页，请使用完整逐页面板入口");
        Ok(pages.remove(0))
    }

    /// 渲染角色面板分页（渲染阶段仅使用已安装素材，不触发在线下载）。
    pub async fn character_with_personal_rank_pages(
        &self,
        uid: String,
        snapshot: crate::database::CharacterSnapshot,
        configuration: Arc<crate::scoring_config::ScoringConfigSnapshot>,
        personal_rank: Option<
            crate::integrations::public_content::personal_rank::PersonalRankDisplay,
        >,
    ) -> Result<Vec<Vec<u8>>> {
        self.character_with_personal_rank_pages_for_player(
            uid,
            snapshot,
            configuration,
            personal_rank,
            PanelPlayerProfile::default(),
            false,
        )
        .await
    }

    /// 渲染带玩家昵称、平台头像与实时刷新标识的角色面板分页。
    pub async fn character_with_personal_rank_pages_for_player(
        &self,
        uid: String,
        snapshot: crate::database::CharacterSnapshot,
        configuration: Arc<crate::scoring_config::ScoringConfigSnapshot>,
        personal_rank: Option<
            crate::integrations::public_content::personal_rank::PersonalRankDisplay,
        >,
        player: PanelPlayerProfile,
        freshly_refreshed: bool,
    ) -> Result<Vec<Vec<u8>>> {
        let output = self.image_output_settings().await?;
        self.character_with_personal_rank_pages_with_output(
            uid,
            snapshot,
            configuration,
            personal_rank,
            player,
            freshly_refreshed,
            crate::charinfo::damage::EnemyScenario::default(),
            &output,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn character_with_personal_rank_pages_with_output(
        &self,
        uid: String,
        snapshot: crate::database::CharacterSnapshot,
        configuration: Arc<crate::scoring_config::ScoringConfigSnapshot>,
        personal_rank: Option<
            crate::integrations::public_content::personal_rank::PersonalRankDisplay,
        >,
        player: PanelPlayerProfile,
        freshly_refreshed: bool,
        enemy: crate::charinfo::damage::EnemyScenario,
        output: &ImageOutputSettings,
    ) -> Result<Vec<Vec<u8>>> {
        let output = *output;
        let id = snapshot.detail.role.role_id;
        // 优先加载玩家通过 `ww上传<角色>面板图` 上传的全出血竖图，无自定义时回退官方透明立绘。
        let (portrait, portrait_is_full_bleed) = match self.artwork.prepare_panel(id).await {
            Ok(Some(custom)) => (Some(custom), true),
            Ok(None) => (
                self.artwork
                    .prepare_default(ArtworkKind::Panel, id)
                    .await
                    .ok(),
                false,
            ),
            Err(error) => {
                tracing::warn!(character_id = id, %error, "角色自定义面板图加载失败，回退官方立绘");
                (
                    self.artwork
                        .prepare_default(ArtworkKind::Panel, id)
                        .await
                        .ok(),
                    false,
                )
            }
        };

        let portrait_fp = portrait.as_deref().map_or(0_u64, |img| {
            crate::render::theme::raw_rgba_fast_fingerprint(img.width(), img.height(), img.as_raw())
        });
        let player_avatar_fp = player.avatar_fingerprint();
        let key = crate::render::disk_cache::FingerprintBuilder::new(
            "character-panel-v5",
            self.card_cache.generation(),
            &output,
        )
        .str(&uid)
        .str(player.nickname.as_deref().unwrap_or(""))
        .u64(player_avatar_fp)
        .u64(u64::from(player.union_level.unwrap_or(0)))
        .u64(u64::from(player.world_level.unwrap_or(0)))
        .bool(freshly_refreshed)
        .debug(&snapshot)
        .debug(&personal_rank)
        .debug(&enemy)
        .bool(portrait_is_full_bleed)
        .u64(portrait_fp)
        .json(configuration.as_ref())
        .map(crate::render::disk_cache::FingerprintBuilder::finish);

        let render_uncached = || async move {
            let assets = self.card_assets().await?;
            let runtime_snap = self.data.snapshot();
            let icons = panel_icons::PanelIcons::prepare(
                self.store.clone(),
                self.tasks.clone(),
                assets.panel_ui.clone(),
                runtime_snap.catalog.clone(),
                &snapshot.detail,
            )
            .await?;

            let snapshot = Arc::new(snapshot);
            let combat_archive = runtime_snap.combat.clone();
            let scoring_archive = runtime_snap.scoring.clone();
            let damage_archive = runtime_snap.damage.clone();
            let catalog = runtime_snap.catalog.clone();
            let page = self
                .tasks
                .render("character-panel-v2", move || {
                    let projection =
                        crate::charinfo::card::PanelProjection::calculate_with_configuration(
                            &combat_archive,
                            &scoring_archive,
                            &snapshot.detail,
                            &configuration,
                        );
                    let damage_items =
                        damage_archive.calculate_all_outcomes(&snapshot.detail, enemy);
                    let input = crate::charinfo::panel_v2::LivePanelInput {
                        uid: &uid,
                        player_nickname: player.nickname.as_deref(),
                        player_avatar: player.avatar.as_ref(),
                        player_union_level: player.union_level,
                        player_world_level: player.world_level,
                        snapshot: &snapshot,
                        projection: &projection,
                        damage_items: &damage_items,
                        icons: &icons,
                        catalog: &catalog,
                        portrait: portrait.as_deref(),
                        portrait_is_full_bleed,
                        freshly_refreshed,
                        personal_rank: personal_rank.as_ref(),
                    };
                    crate::charinfo::panel_v2::render_live_character_panel_with_output(
                        &input, &output,
                    )
                })
                .await?;
            ensure!(
                page.len() <= 32 * 1024 * 1024,
                "角色面板超过32MiB完整图片预算"
            );
            Ok(vec![page])
        };

        if let Some(fingerprint) = key {
            self.card_cache
                .get_or_render_pages(
                    crate::render::disk_cache::CardCacheScope::Personal,
                    &fingerprint,
                    render_uncached,
                )
                .await
        } else {
            render_uncached().await
        }
    }

    pub async fn weights(
        &self,
        uid: String,
        snapshot: crate::database::CharacterSnapshot,
    ) -> Result<Vec<u8>> {
        self.weights_with_configuration(
            uid,
            snapshot,
            Arc::new(crate::scoring_config::ScoringConfigSnapshot::default()),
        )
        .await
    }

    pub async fn weights_with_configuration(
        &self,
        uid: String,
        snapshot: crate::database::CharacterSnapshot,
        configuration: Arc<crate::scoring_config::ScoringConfigSnapshot>,
    ) -> Result<Vec<u8>> {
        let output = self.image_output_settings().await?;
        self.weights_with_configuration_with_output(uid, snapshot, configuration, &output)
            .await
    }

    pub async fn weights_with_configuration_with_output(
        &self,
        uid: String,
        snapshot: crate::database::CharacterSnapshot,
        configuration: Arc<crate::scoring_config::ScoringConfigSnapshot>,
        output: &ImageOutputSettings,
    ) -> Result<Vec<u8>> {
        let output = *output;
        let scoring = self.data.scoring();
        let avatar = self
            .load_charinfo_avatar(
                snapshot.detail.role.role_id,
                &snapshot.detail.role.role_name,
            )
            .await;
        self.tasks
            .render("character-weights", move || {
                let score = crate::charinfo::card::ScoreView::calculate_with_configuration(
                    &scoring,
                    &snapshot.detail,
                    &configuration,
                );
                crate::charinfo::card::render_weights_with_output(
                    &uid,
                    &snapshot,
                    &score,
                    avatar.as_ref(),
                    &output,
                )
            })
            .await
    }

    /// 渲染角色默认通用评分权重卡（当用户尚未缓存或未拥有该角色时自动回退展示）。
    pub async fn default_weights_with_configuration(
        &self,
        role_id: u32,
        configuration: Arc<crate::scoring_config::ScoringConfigSnapshot>,
    ) -> Result<Vec<u8>> {
        let output = self.image_output_settings().await?;
        let runtime = self.data.snapshot();
        let role_name = runtime
            .catalog
            .entry_for(crate::catalog::CatalogKind::Character, role_id)
            .map(|entry| entry.name.clone())
            .ok_or_else(|| {
                crate::utils::error_reply::user_error("未找到该角色的静态资料")
            })?;
        let avatar = self.load_charinfo_avatar(role_id, &role_name).await;
        let scoring = runtime.scoring.clone();
        self.tasks
            .render("character-default-weights", move || {
                let (role, projection) = scoring.default_projection_with_configuration(
                    role_id,
                    role_name,
                    &configuration,
                )?;
                let view = crate::charinfo::card::ScoreView::Available(Box::new(projection));
                crate::charinfo::card::render_default_weights_with_output(
                    &role,
                    &view,
                    avatar.as_ref(),
                    &output,
                )
            })
            .await
    }

    /// 按当前装备快照实时计算单人期望伤害卡片，不落库也不访问远端计算服务。
    pub async fn damage(
        &self,
        uid: String,
        snapshot: crate::database::CharacterSnapshot,
        scenario: crate::charinfo::damage::DamageScenario,
    ) -> Result<Vec<u8>> {
        let output = self.image_output_settings().await?;
        let archive = self.data.damage();
        let avatar = self
            .load_charinfo_avatar(
                snapshot.detail.role.role_id,
                &snapshot.detail.role.role_name,
            )
            .await;
        self.tasks
            .render("character-damage", move || {
                let view = crate::charinfo::card::DamageView::calculate(
                    &archive,
                    &snapshot.detail,
                    &scenario,
                );
                crate::charinfo::card::render_damage_with_output(
                    &uid,
                    &snapshot,
                    &scenario,
                    &view,
                    avatar.as_ref(),
                    &output,
                )
            })
            .await
    }

    /// 渲染带配队增益的实战伤害卡片。
    pub async fn battle_damage(
        &self,
        uid: String,
        snapshot: crate::database::CharacterSnapshot,
        scenario: crate::charinfo::damage::BattleScenario,
    ) -> Result<Vec<u8>> {
        let output = self.image_output_settings().await?;
        let archive = self.data.damage();
        let avatar = self
            .load_charinfo_avatar(
                snapshot.detail.role.role_id,
                &snapshot.detail.role.role_name,
            )
            .await;
        self.tasks
            .render("character-damage", move || {
                let view = crate::charinfo::card::BattleView::calculate(
                    &archive,
                    &snapshot.detail,
                    &scenario,
                );
                crate::charinfo::card::render_battle_damage_with_output(
                    &uid,
                    &snapshot,
                    &scenario,
                    &view,
                    avatar.as_ref(),
                    &output,
                )
            })
            .await
    }

    /// 渲染单条技能/连招的伤害或治疗结果卡。
    pub async fn outcome(
        &self,
        uid: String,
        snapshot: crate::database::CharacterSnapshot,
        scenario: crate::charinfo::damage::BattleScenario,
    ) -> Result<Vec<u8>> {
        let output = self.image_output_settings().await?;
        let archive = self.data.damage();
        let avatar = self
            .load_charinfo_avatar(
                snapshot.detail.role.role_id,
                &snapshot.detail.role.role_name,
            )
            .await;
        self.tasks
            .render("character-damage", move || {
                let view = crate::charinfo::card::OutcomeView::calculate(
                    &archive,
                    &snapshot.detail,
                    &scenario,
                );
                crate::charinfo::card::render_outcome_with_output(
                    &uid,
                    &snapshot,
                    &scenario,
                    &view,
                    avatar.as_ref(),
                    &output,
                )
            })
            .await
    }

    /// 渲染完整伤害结果分页（包含复合技能的各个独立分量）。
    pub async fn outcome_pages(
        &self,
        uid: String,
        snapshot: crate::database::CharacterSnapshot,
        scenario: crate::charinfo::damage::BattleScenario,
    ) -> Result<Vec<Vec<u8>>> {
        let output = self.image_output_settings().await?;
        self.outcome_pages_with_output(uid, snapshot, scenario, &output)
            .await
    }

    pub async fn outcome_pages_with_output(
        &self,
        uid: String,
        snapshot: crate::database::CharacterSnapshot,
        scenario: crate::charinfo::damage::BattleScenario,
        output: &ImageOutputSettings,
    ) -> Result<Vec<Vec<u8>>> {
        let output = *output;
        let archive = self.data.damage();
        let avatar = self
            .load_charinfo_avatar(
                snapshot.detail.role.role_id,
                &snapshot.detail.role.role_name,
            )
            .await;
        self.tasks
            .render("character-damage", move || {
                let view = crate::charinfo::card::OutcomeView::calculate(
                    &archive,
                    &snapshot.detail,
                    &scenario,
                );
                crate::charinfo::card::render_outcome_pages_with_output(
                    &uid,
                    &snapshot,
                    &scenario,
                    &view,
                    avatar.as_ref(),
                    &output,
                )
            })
            .await
    }

    /// 渲染面板单人模拟或左右并排对比报告页。
    pub async fn panel_report_pages(
        &self,
        report: &crate::charinfo::service::PreparedPanelReport,
        kind: crate::charinfo::service::PanelReportKind,
        configuration: Arc<crate::scoring_config::ScoringConfigSnapshot>,
    ) -> Result<Vec<Vec<u8>>> {
        let output = self.image_output_settings().await?;
        let subject_pages = |subject: crate::charinfo::service::ReportSubject,
                             scenario: crate::charinfo::damage::BattleScenario,
                             personal_rank: Option<
            crate::integrations::public_content::personal_rank::PersonalRankDisplay,
        >| {
            let configuration = configuration.clone();
            async move {
                use crate::charinfo::service::PanelReportKind;
                match kind {
                    PanelReportKind::Damage => {
                        self.outcome_pages_with_output(
                            subject.uid,
                            subject.snapshot,
                            scenario,
                            &ImageOutputSettings::default(),
                        )
                        .await
                    }
                    PanelReportKind::Panel => {
                        self.character_with_personal_rank_pages_with_output(
                            subject.uid,
                            subject.snapshot,
                            configuration,
                            personal_rank,
                            PanelPlayerProfile::default(),
                            false,
                            scenario.enemy,
                            &ImageOutputSettings::default(),
                        )
                        .await
                    }
                    PanelReportKind::Weights => Ok(vec![
                        self.weights_with_configuration_with_output(
                            subject.uid,
                            subject.snapshot,
                            configuration,
                            &ImageOutputSettings::default(),
                        )
                        .await?,
                    ]),
                }
            }
        };
        let left = subject_pages(
            report.left.clone(),
            report.scenario.clone(),
            report.personal_rank.clone(),
        )
        .await?;
        let right = if let Some(subject) = &report.right {
            Some(subject_pages(subject.clone(), report.right_scenario.clone(), None).await?)
        } else {
            None
        };
        let notes = report.notes.clone();
        let simulated = report.simulated;
        self.tasks
            .render("panel-report-layout", move || {
                let total = left.len().max(right.as_ref().map_or(0, Vec::len));
                ensure!((1..=16).contains(&total), "面板比较页数超出预算");
                // 单张非模拟/非对比面板（例如极限理论面板）顶部胶囊已标明身份，直接出原图不再额外加页眉条。
                if right.is_none() && !simulated && total == 1 {
                    let image = decode_image(&left[0])?.to_rgba8();
                    return Ok(vec![encode_card(image, &output)?]);
                }
                let mut pages = Vec::new();
                for index in 0..total {
                    let left = left
                        .get(index)
                        .map(|v| decode_image(v).map(|v| v.to_rgba8()))
                        .transpose()?;
                    let right_image = right
                        .as_ref()
                        .and_then(|v| v.get(index))
                        .map(|v| decode_image(v).map(|v| v.to_rgba8()))
                        .transpose()?;
                    let lw = left.as_ref().map_or(1200, RgbaImage::width);
                    let rw = if right.is_some() {
                        right_image.as_ref().map_or(1200, RgbaImage::width)
                    } else {
                        0
                    };
                    let content_width = lw.checked_add(rw).context("面板比较尺寸溢出")?;
                    let banner = crate::charinfo::card::render_report_banner(
                        content_width,
                        &notes,
                        right.is_some(),
                        simulated,
                        index + 1,
                        total,
                    )?;
                    let header = decode_image(&banner)?.to_rgba8();
                    let width = content_width.max(header.width());
                    let height = header
                        .height()
                        .checked_add(
                            left.as_ref()
                                .map_or(0, RgbaImage::height)
                                .max(right_image.as_ref().map_or(0, RgbaImage::height)),
                        )
                        .context("面板比较尺寸溢出")?;
                    ensure!(
                        width <= 4096
                            && height <= 8192
                            && u64::from(width) * u64::from(height) <= 24_000_000,
                        "面板比较图超出尺寸预算"
                    );
                    let mut canvas =
                        RgbaImage::from_pixel(width, height, image::Rgba([22, 27, 40, 255]));
                    imageops::overlay(&mut canvas, &header, 0, 0);
                    if let Some(image) = left {
                        imageops::overlay(&mut canvas, &image, 0, i64::from(header.height()));
                    }
                    if let Some(image) = right_image {
                        imageops::overlay(
                            &mut canvas,
                            &image,
                            i64::from(lw),
                            i64::from(header.height()),
                        );
                    }
                    pages.push(encode_card(canvas, &output)?);
                }
                ensure!(
                    pages.iter().map(Vec::len).sum::<usize>() <= 32 * 1024 * 1024,
                    "面板比较图超出总图片预算"
                );
                Ok(pages)
            })
            .await
    }

    /// 渲染六列白瓷轻奢「刷新面板」总览图（48 角色以内合并为单张长图，按面板指纹走硬盘缓存）。
    #[allow(clippy::too_many_arguments)]
    pub async fn refresh_overview(
        &self,
        uid: String,
        entries: Vec<crate::database::RosterEntry>,
        updated_ids: BTreeSet<u32>,
        failed_ids: BTreeSet<u32>,
        auth_status: crate::charinfo::refresh_card::RefreshAuthStatus,
        is_overseas_restore: bool,
        scoring_config: Arc<crate::scoring_config::ScoringConfigSnapshot>,
        player: PanelPlayerProfile,
    ) -> Result<Vec<Vec<u8>>> {
        let output = self.image_output_settings().await?;
        let player_avatar_fp = player.avatar_fingerprint();
        let key = crate::render::disk_cache::FingerprintBuilder::new(
            "refresh-overview-v3",
            self.card_cache.generation(),
            &output,
        )
        .str(&uid)
        .str(player.nickname.as_deref().unwrap_or(""))
        .u64(player_avatar_fp)
        .u64(u64::from(player.union_level.unwrap_or(0)))
        .u64(u64::from(player.world_level.unwrap_or(0)))
        .debug(&entries)
        .debug(&updated_ids)
        .debug(&failed_ids)
        .debug(&auth_status)
        .bool(is_overseas_restore)
        .json(scoring_config.as_ref())
        .map(crate::render::disk_cache::FingerprintBuilder::finish);

        let render_uncached = || async move {
            let (avatars, element_icons) = self.load_roster_media(&entries).await;
            let scoring = self.data.scoring();
            self.tasks
                .render("character-refresh-overview", move || {
                    let player_avatar = player.avatar_canvas_image();
                    let input = crate::charinfo::refresh_card::RefreshEntriesInput {
                        uid: &uid,
                        nickname: player.nickname.as_deref(),
                        union_level: player.union_level,
                        world_level: player.world_level,
                        player_avatar,
                        auth_status,
                        entries: &entries,
                        updated_ids: &updated_ids,
                        failed_ids: &failed_ids,
                        scoring: &scoring,
                        scoring_config: &scoring_config,
                        avatars: &avatars,
                        element_icons: &element_icons,
                        is_overseas_restore,
                    };
                    let pages =
                        crate::charinfo::refresh_card::RefreshOverviewData::pages_from_refresh(
                            &input,
                        );
                    pages
                        .iter()
                        .map(|page| {
                            crate::charinfo::refresh_card::render_refresh_overview_with_output(
                                page, &output,
                            )
                        })
                        .collect()
                })
                .await
        };

        if let Some(fingerprint) = key {
            self.card_cache
                .get_or_render_pages(
                    crate::render::disk_cache::CardCacheScope::Personal,
                    &fingerprint,
                    render_uncached,
                )
                .await
        } else {
            render_uncached().await
        }
    }

    /// 渲染六列白瓷轻奢「角色面板列表」单页总览图（按面板列表指纹走硬盘缓存）。
    pub async fn roster(
        &self,
        page: crate::database::RosterPage,
        auth_status: crate::charinfo::refresh_card::RefreshAuthStatus,
        scoring_config: Arc<crate::scoring_config::ScoringConfigSnapshot>,
        player: PanelPlayerProfile,
    ) -> Result<Vec<u8>> {
        let output = self.image_output_settings().await?;
        let player_avatar_fp = player.avatar_fingerprint();
        let key = crate::render::disk_cache::FingerprintBuilder::new(
            "roster-overview-v3",
            self.card_cache.generation(),
            &output,
        )
        .str(player.nickname.as_deref().unwrap_or(""))
        .u64(player_avatar_fp)
        .u64(u64::from(player.union_level.unwrap_or(0)))
        .u64(u64::from(player.world_level.unwrap_or(0)))
        .debug(&page)
        .debug(&auth_status)
        .json(scoring_config.as_ref())
        .map(crate::render::disk_cache::FingerprintBuilder::finish);

        let render_uncached = || async move {
            let (avatars, element_icons) = self.load_roster_media(&page.entries).await;
            let scoring = self.data.scoring();
            self.tasks
                .render("character-roster", move || {
                    let player_avatar = player.avatar_canvas_image();
                    let data = crate::charinfo::refresh_card::RefreshOverviewData::from_roster_page(
                        &page,
                        player.nickname.as_deref(),
                        player.union_level,
                        player.world_level,
                        player_avatar,
                        crate::charinfo::refresh_card::REFRESH_ROLES_PER_PAGE as u64,
                        auth_status,
                        &scoring,
                        &scoring_config,
                        &avatars,
                        &element_icons,
                    );
                    crate::charinfo::refresh_card::render_refresh_overview_with_output(
                        &data, &output,
                    )
                })
                .await
        };

        if let Some(fingerprint) = key {
            self.card_cache
                .get_or_render_single(
                    crate::render::disk_cache::CardCacheScope::Personal,
                    &fingerprint,
                    render_uncached,
                )
                .await
        } else {
            render_uncached().await
        }
    }
}
