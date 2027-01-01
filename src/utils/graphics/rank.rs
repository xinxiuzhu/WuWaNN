//! 角色练度总览、持有率/出场率与各类榜单长卡渲染调度。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use anyhow::Result;

use super::{CardRenderer, panel_icons};

impl CardRenderer {
    /// 预加载角色练度卡所需的头像、武器与核心技能图标（头像与武器支持缺失自动补齐落盘）。
    async fn load_training_media(
        &self,
        roles: &[&crate::rank::training::model::TrainingRole],
        catalog: &crate::catalog::Catalog,
    ) -> crate::rank::training::training_card::TrainingMediaMap {
        let mut role_reqs = Vec::new();
        let mut weapon_reqs = Vec::new();
        let mut skill_keys = BTreeSet::new();
        let mut seen_roles = BTreeSet::new();
        let mut seen_weapons = BTreeSet::new();
        for role in roles {
            if role.role_id > 0 && seen_roles.insert(role.role_id) {
                role_reqs.push((role.role_id, role.name.clone()));
            }
            if let Some(detail) = &role.detail {
                let wid = detail.weapon_data.weapon.weapon_id;
                if wid > 0 && seen_weapons.insert(wid) {
                    weapon_reqs.push((wid, detail.weapon_data.weapon.weapon_name.clone()));
                }
                for skill in &detail.skill_list {
                    if matches!(
                        skill.skill.kind.as_str(),
                        "常态攻击" | "共鸣技能" | "共鸣回路" | "共鸣解放" | "变奏技能"
                    ) && let Some(sid) =
                        panel_icons::skill_tree_id(catalog, role.role_id, &skill.skill)
                    {
                        skill_keys.insert((role.role_id, sid));
                    }
                }
            }
        }
        let mut raw_skills = Vec::new();
        if let Some(store) = &self.store {
            let mut budget = 0usize;
            const SKILL_MEDIA_BUDGET: usize = 32 * 1024 * 1024;
            for (role_id, sid) in skill_keys {
                let key = format!("resources/skill/{role_id}/{sid}.png");
                if let Ok(raw) = store.read(&key).await
                    && raw.len() <= 1024 * 1024
                    && budget.saturating_add(raw.len()) <= SKILL_MEDIA_BUDGET
                {
                    budget += raw.len();
                    raw_skills.push(((role_id, sid), raw));
                }
            }
        }
        let (avatars, weapons, skills) = tokio::join!(
            self.load_character_portraits_by_id(&role_reqs),
            self.load_weapon_icons_by_id(&weapon_reqs),
            self.decode_image_map("decode-training-skills", raw_skills),
        );
        crate::rank::training::training_card::TrainingMediaMap {
            avatars,
            weapons,
            skills,
        }
    }

    /// 渲染白瓷轻奢「角色练度统计 (`ww练度` / `ww练度双列`)」全量高清长图（按练度快照与头像指纹走硬盘缓存）。
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn training_overview(
        &self,
        uid: String,
        account: Option<&crate::rank::training::TrainingAccount>,
        inventory: &crate::rank::training::model::TrainingInventory,
        catalog: Arc<crate::catalog::Catalog>,
        mode: crate::rank::training::training_card::TrainingCardMode,
        layout: crate::rank::training::TrainingLayout,
        avatar: Option<crate::user_avatar::AvatarFrame>,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let avatar_fp = avatar
            .as_ref()
            .and_then(|frame| frame.real_image())
            .map_or(0_u64, |img| {
                crate::render::theme::raw_rgba_fast_fingerprint(
                    img.width(),
                    img.height(),
                    img.as_raw(),
                )
            });
        let mut fp = crate::render::disk_cache::FingerprintBuilder::new(
            "training-overview-v2",
            self.card_cache.generation(),
            &output,
        )
        .str(&uid)
        .debug(&mode)
        .debug(&layout)
        .u64(avatar_fp)
        .u64(inventory.uncached_count as u64)
        .u64(inventory.cached_count as u64)
        .u64(inventory.failed_count as u64)
        .debug(&inventory.notes);
        if let Some(acc) = account {
            fp = fp
                .debug(&acc.name)
                .debug(&acc.level)
                .debug(&acc.world_level);
        }
        for role in &inventory.roles {
            fp = fp
                .u64(u64::from(role.role_id))
                .str(&role.name)
                .bool(role.current_roster)
                .debug(&role.checked_at)
                .debug(&role.score)
                .debug(&role.grade)
                .debug(&role.template)
                .debug(&role.echo_scores)
                .debug(&role.notes)
                .debug(&role.issue)
                .debug(&role.detail);
        }
        let fingerprint = fp.finish();
        let bytes = self
            .card_cache
            .get_or_render_single(
                crate::render::disk_cache::CardCacheScope::Personal,
                &fingerprint,
                || async {
                    let roles: Vec<&crate::rank::training::model::TrainingRole> = inventory
                        .roles
                        .iter()
                        .filter(|r| r.checked_at.is_some())
                        .collect();
                    let media = self.load_training_media(&roles, &catalog).await;
                    let player_avatar = super::media::avatar_to_canvas_image(avatar);
                    let data = crate::rank::training::training_card::build_training_overview(
                        &uid,
                        account,
                        inventory,
                        &catalog,
                        mode,
                        layout,
                        &media,
                        player_avatar,
                    )?;
                    self.tasks
                        .render("training-overview-card", move || {
                            crate::rank::training::training_card::render_training_overview_with_output(
                                &data, &output,
                            )
                        })
                        .await
                },
            )
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 渲染「角色持有率 / 群持有率 (`ww持有率` / `ww群持有率`)」完整统计长卡（纯硬盘成品缓存 + 并发防击穿）。
    pub(crate) async fn hold_rate_card(
        &self,
        data: crate::rank::rates_card::HoldRateCardData,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let fingerprint = crate::render::disk_cache::FingerprintBuilder::new(
            "hold-rate-v2",
            self.card_cache.generation(),
            &output,
        )
        .debug(&data)
        .finish();
        let bytes = self
            .card_cache
            .get_or_render_single_if(
                crate::render::disk_cache::CardCacheScope::Public,
                &fingerprint,
                || async move {
                    let reqs = data.portrait_requests();
                    let portraits = self.load_character_portraits_by_id(&reqs).await;
                    let cacheable = self.store.is_some() && portraits.len() >= reqs.len();
                    let bytes = self
                        .tasks
                        .render("hold-rate-card", move || {
                            crate::rank::rates_card::render_hold_rate_card_with_output(
                                &data, &portraits, &output,
                            )
                        })
                        .await?;
                    Ok((bytes, cacheable))
                },
            )
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 渲染「深塔出场率 / 无尽出场率 (`ww深塔出场率` / `ww无尽出场率`)」完整统计长卡（纯硬盘成品缓存 + 并发防击穿）。
    pub(crate) async fn appear_rate_card(
        &self,
        data: crate::rank::rates_card::AppearRateCardData,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let fingerprint = crate::render::disk_cache::FingerprintBuilder::new(
            "appear-rate-v2",
            self.card_cache.generation(),
            &output,
        )
        .debug(&data)
        .finish();
        let bytes = self
            .card_cache
            .get_or_render_single_if(
                crate::render::disk_cache::CardCacheScope::Public,
                &fingerprint,
                || async move {
                    let reqs = data.portrait_requests();
                    let portraits = self.load_character_portraits_by_id(&reqs).await;
                    let cacheable = self.store.is_some() && portraits.len() >= reqs.len();
                    let bytes = self
                        .tasks
                        .render("appear-rate-card", move || {
                            crate::rank::rates_card::render_appear_rate_card_with_output(
                                &data, &portraits, &output,
                            )
                        })
                        .await?;
                    Ok((bytes, cacheable))
                },
            )
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 渲染「角色排行 (`ww<角色>排行` / `ww<角色>总排行`)」高定榜单长卡。
    pub(crate) async fn character_rank_card(
        &self,
        data: crate::rank::character::rank_card::CharacterRankCardData,
        mut player_avatars: BTreeMap<String, nuono_canvas::Image>,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let artwork_frame = if data.role_id > 0 {
            // 角色榜顶栏破框人物需要透明底立绘，固定读取官方默认 `role_pile`，不混用共享体力横图。
            self.artwork
                .prepare_default(crate::database::ArtworkKind::Panel, data.role_id)
                .await
                .ok()
        } else {
            None
        };
        let weapon_icons = self
            .load_weapon_icons_by_id(&data.weapon_icon_requests())
            .await;
        let sonata_icons = if let Ok(assets) = self.card_assets().await {
            self.load_sonata_icons_by_name(&data.sonata_names(), &assets.panel_ui)
                .await
        } else {
            BTreeMap::new()
        };
        self.fill_remote_qq_avatars(&data.remote_qq_avatar_requests(), &mut player_avatars)
            .await;
        let bytes = self
            .tasks
            .render("character-rank-card", move || {
                let artwork = artwork_frame.and_then(|frame| {
                    nuono_canvas::Image::from_rgba8(
                        frame.width(),
                        frame.height(),
                        frame.as_raw().to_vec(),
                    )
                    .ok()
                });
                crate::rank::character::rank_card::render_character_rank_card_with_output(
                    &data,
                    artwork.as_ref(),
                    &weapon_icons,
                    &sonata_icons,
                    &player_avatars,
                    &output,
                )
            })
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 渲染「练度排行 (`ww练度排行` / `ww练度总排行`)」高定榜单长卡。
    pub(crate) async fn training_rank_card(
        &self,
        data: crate::rank::training::rank_card::TrainingRankCardData,
        mut player_avatars: BTreeMap<String, nuono_canvas::Image>,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let char_portraits = self
            .load_character_portraits_by_id(&data.portrait_requests())
            .await;
        self.fill_remote_qq_avatars(&data.remote_qq_avatar_requests(), &mut player_avatars)
            .await;
        let bytes = self
            .tasks
            .render("training-rank-card", move || {
                crate::rank::training::rank_card::render_training_rank_card_with_output(
                    &data,
                    &char_portraits,
                    &player_avatars,
                    &output,
                )
            })
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 渲染「挑战排行 (`ww无尽排行` / `ww矩阵排行`)」高定榜单长卡。
    pub(crate) async fn challenge_rank_card(
        &self,
        data: crate::rank::challenge::rank_card::ChallengeRankCardData,
        mut player_avatars: BTreeMap<String, nuono_canvas::Image>,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let char_portraits = self
            .load_character_portraits_by_id(&data.portrait_requests())
            .await;
        let raw_buff_icons = crate::abyss::matrix_card::prepare_matrix_images(
            self.store.as_ref(),
            data.buff_icon_urls(),
        )
        .await;
        self.fill_remote_qq_avatars(&data.remote_qq_avatar_requests(), &mut player_avatars)
            .await;
        let bytes = self
            .tasks
            .render("challenge-rank-card", move || {
                let buff_icons = crate::abyss::matrix_card::decode_matrix_images(&raw_buff_icons);
                crate::rank::challenge::rank_card::render_challenge_rank_card_with_output(
                    &data,
                    &char_portraits,
                    &buff_icons,
                    &player_avatars,
                    &output,
                )
            })
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 渲染「抽卡欧非排行 (`ww欧狗榜` / `ww非酋榜` / `ww连金榜` / `ww连歪榜`)」高定榜单长卡。
    pub(crate) async fn gacha_rank_card(
        &self,
        data: crate::rank::gacha::rank_card::GachaRankCardData,
        mut player_avatars: BTreeMap<String, nuono_canvas::Image>,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        self.fill_remote_qq_avatars(&data.remote_qq_avatar_requests(), &mut player_avatars)
            .await;
        let bytes = self
            .tasks
            .render("gacha-rank-card", move || {
                crate::rank::gacha::rank_card::render_gacha_rank_card_with_output(
                    &data,
                    &player_avatars,
                    &output,
                )
            })
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 为第三方全服总榜中具备纯数字 QQ 号的条目并发补全公开头像（复用受管磁盘缓存、限时 3 秒，缺失回退首字徽章）。
    async fn fill_remote_qq_avatars(
        &self,
        requests: &[(String, String)],
        avatars: &mut BTreeMap<String, nuono_canvas::Image>,
    ) {
        let mut key_by_url: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (key, qq) in requests {
            if avatars.contains_key(key) {
                continue;
            }
            let url = format!("https://q1.qlogo.cn/g?b=qq&nk={qq}&s=100");
            key_by_url.entry(url).or_default().push(key.clone());
        }
        if key_by_url.is_empty() {
            return;
        }
        let urls: Vec<String> = key_by_url.keys().cloned().collect();
        let Ok(raw) = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            crate::render::assets::fetch_cached_https_images(
                self.store.as_ref(),
                "rank_avatars",
                "png",
                urls,
                2 * 1024 * 1024,
                24 * 1024 * 1024,
            ),
        )
        .await
        else {
            return;
        };
        let decoded = crate::render::assets::decode_image_map(&raw);
        for (url, img) in decoded {
            if let Some(keys) = key_by_url.get(&url) {
                for key in keys {
                    avatars.insert(key.clone(), img.clone());
                }
            }
        }
    }
}
