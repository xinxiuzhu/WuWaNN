//! 探索、外观、荣耀之丘与深塔/全息/海墟/矩阵（含公开排期）卡片渲染调度。

use std::collections::BTreeMap;

use anyhow::Result;

use super::{CardRenderer, media::avatar_to_canvas_image};

impl CardRenderer {
    /// 渲染「索拉里斯探索图鉴 (`ww探索`)」全景实景长卡（支持单大区精查与访客模式）。
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn explore_card(
        &self,
        uid: &str,
        info: &crate::integrations::kuro::KuroExploreInfo,
        profile: Option<crate::overview::OverviewPlayerProfile>,
        is_visitor: bool,
        region_filter: Option<&str>,
        avatar: Option<crate::user_avatar::AvatarFrame>,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let urls = crate::overview::explore_card::collect_explore_asset_urls(info, region_filter);
        let raw_assets =
            crate::overview::explore_card::prepare_explore_images(self.store.as_ref(), urls).await;
        let uid = uid.to_owned();
        let info = info.clone();
        let region_filter = region_filter.map(str::to_owned);
        let bytes = self
            .tasks
            .render("explore-overview-card", move || {
                let decoded = crate::overview::explore_card::decode_explore_images(&raw_assets);
                let player_avatar = avatar_to_canvas_image(avatar);
                let data = crate::overview::explore_card::build_explore_card_data(
                    &uid,
                    &info,
                    profile.as_ref(),
                    is_visitor,
                    region_filter.as_deref(),
                    &decoded,
                    player_avatar,
                )?;
                crate::overview::explore_card::render_explore_card_with_output(&data, &output)
            })
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 渲染「鸣潮外观典藏 (`ww皮肤`)」白瓷轻奢画册卡。
    pub(crate) async fn skin_card(
        &self,
        uid: &str,
        info: &crate::integrations::kuro::KuroSkinInfo,
        profile: Option<crate::overview::OverviewPlayerProfile>,
        is_visitor: bool,
        avatar: Option<crate::user_avatar::AvatarFrame>,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let urls = crate::overview::skin_card::collect_skin_asset_urls(info);
        let raw_assets =
            crate::overview::skin_card::prepare_skin_images(self.store.as_ref(), urls).await;
        let uid = uid.to_owned();
        let info = info.clone();
        let bytes = self
            .tasks
            .render("skin-showcase-card", move || {
                let decoded = crate::overview::skin_card::decode_skin_images(&raw_assets);
                let player_avatar = avatar_to_canvas_image(avatar);
                let data = crate::overview::skin_card::build_skin_card_data(
                    &uid,
                    &info,
                    profile.as_ref(),
                    is_visitor,
                    player_avatar,
                    &decoded,
                );
                crate::overview::skin_card::render_skin_card_with_output(&data, &output)
            })
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 渲染「激斗！向着荣耀之丘 (`ww打牌`)」白瓷轻奢牌局档案卡。
    pub(crate) async fn poker_card(
        &self,
        uid: &str,
        info: &crate::integrations::kuro::KuroMoreActivity,
        profile: Option<crate::overview::OverviewPlayerProfile>,
        is_visitor: bool,
        avatar: Option<crate::user_avatar::AvatarFrame>,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let urls = crate::more::poker_card::collect_poker_asset_urls(info);
        let raw_assets =
            crate::more::poker_card::prepare_poker_images(self.store.as_ref(), urls).await;
        let uid = uid.to_owned();
        let info = info.clone();
        let bytes = self
            .tasks
            .render("poker-activity-card", move || {
                let decoded = crate::more::poker_card::decode_poker_images(&raw_assets);
                let player_avatar = avatar_to_canvas_image(avatar);
                let data = crate::more::poker_card::build_poker_card_data(
                    &uid,
                    &info,
                    profile.as_ref(),
                    is_visitor,
                    player_avatar,
                    &decoded,
                );
                crate::more::poker_card::render_poker_card_with_output(&data, &output)
            })
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 渲染「逆境深塔 (`ww深塔` / `ww超载` / `ww稳定` / `ww实验`)」三塔全景圣殿卡。
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn tower_card(
        &self,
        uid: &str,
        region: crate::abyss::TowerRegion,
        record: &crate::integrations::kuro::KuroTowerRecord,
        roster: &[crate::charinfo::CharacterSummary],
        cached_gear: &BTreeMap<u32, crate::overview::CachedRoleGear>,
        profile: Option<crate::overview::OverviewPlayerProfile>,
        is_visitor: bool,
        avatar: Option<crate::user_avatar::AvatarFrame>,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let urls = crate::abyss::tower_card::collect_tower_asset_urls(record, region);
        let raw_assets =
            crate::abyss::tower_card::prepare_tower_images(self.store.as_ref(), urls).await;
        let uid = uid.to_owned();
        let record = record.clone();
        let roster = roster.to_vec();
        let cached_gear = cached_gear.clone();
        let catalog = self.data.catalog();
        let bytes = self
            .tasks
            .render("tower-sanctuary-card", move || {
                let decoded = crate::abyss::tower_card::decode_tower_images(&raw_assets);
                let player_avatar = avatar_to_canvas_image(avatar);
                let data = crate::abyss::tower_card::build_tower_card_data(
                    &uid,
                    region,
                    &record,
                    &roster,
                    &cached_gear,
                    &catalog,
                    profile.as_ref(),
                    is_visitor,
                    player_avatar,
                    &decoded,
                );
                crate::abyss::tower_card::render_tower_card_with_output(&data, &output)
            })
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 渲染「全息战略 (`ww全息`)」强敌讨伐典藏画册。
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn hologram_card(
        &self,
        uid: &str,
        record: &crate::integrations::kuro::KuroHologramRecord,
        roster: &[crate::charinfo::CharacterSummary],
        cached_gear: &BTreeMap<u32, crate::overview::CachedRoleGear>,
        profile: Option<crate::overview::OverviewPlayerProfile>,
        is_visitor: bool,
        avatar: Option<crate::user_avatar::AvatarFrame>,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let urls = crate::abyss::hologram_card::collect_hologram_asset_urls(record);
        let raw_assets =
            crate::abyss::hologram_card::prepare_hologram_images(self.store.as_ref(), urls).await;
        let uid = uid.to_owned();
        let record = record.clone();
        let roster = roster.to_vec();
        let cached_gear = cached_gear.clone();
        let bytes = self
            .tasks
            .render("hologram-challenge-card", move || {
                let decoded = crate::abyss::hologram_card::decode_hologram_images(&raw_assets);
                let player_avatar = avatar_to_canvas_image(avatar);
                let data = crate::abyss::hologram_card::build_hologram_card_data(
                    &uid,
                    &record,
                    &roster,
                    &cached_gear,
                    profile.as_ref(),
                    is_visitor,
                    player_avatar,
                    &decoded,
                );
                crate::abyss::hologram_card::render_hologram_card_with_output(&data, &output)
            })
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 渲染「冥歌海墟 (`ww海墟` / `ww冥海`)」深海全景画册。
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn slash_card(
        &self,
        uid: &str,
        filter: crate::abyss::SlashFilter,
        record: &crate::integrations::kuro::KuroSlashRecord,
        roster: &[crate::charinfo::CharacterSummary],
        cached_gear: &BTreeMap<u32, crate::overview::CachedRoleGear>,
        profile: Option<crate::overview::OverviewPlayerProfile>,
        is_visitor: bool,
        avatar: Option<crate::user_avatar::AvatarFrame>,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let urls = crate::abyss::slash_card::collect_slash_asset_urls(record, filter);
        let raw_assets =
            crate::abyss::slash_card::prepare_slash_images(self.store.as_ref(), urls).await;
        let uid = uid.to_owned();
        let record = record.clone();
        let roster = roster.to_vec();
        let cached_gear = cached_gear.clone();
        let catalog = self.data.catalog();
        let bytes = self
            .tasks
            .render("slash-abyss-card", move || {
                let decoded = crate::abyss::slash_card::decode_slash_images(&raw_assets);
                let player_avatar = avatar_to_canvas_image(avatar);
                let data = crate::abyss::slash_card::build_slash_card_data(
                    &uid,
                    filter,
                    &record,
                    &roster,
                    &cached_gear,
                    &catalog,
                    profile.as_ref(),
                    is_visitor,
                    player_avatar,
                    &decoded,
                );
                crate::abyss::slash_card::render_slash_card_with_output(&data, &output)
            })
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 渲染「终焉矩阵 (`ww矩阵` / `ww奇点`)」旗舰宽屏多轮战绩画册。
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn matrix_card(
        &self,
        uid: &str,
        record: &crate::integrations::kuro::KuroMatrixRecord,
        roster: &[crate::charinfo::CharacterSummary],
        cached_gear: &BTreeMap<u32, crate::overview::CachedRoleGear>,
        profile: Option<crate::overview::OverviewPlayerProfile>,
        is_visitor: bool,
        avatar: Option<crate::user_avatar::AvatarFrame>,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let urls = crate::abyss::matrix_card::collect_matrix_asset_urls(record, roster);
        let raw_assets =
            crate::abyss::matrix_card::prepare_matrix_images(self.store.as_ref(), urls).await;
        let uid = uid.to_owned();
        let record = record.clone();
        let roster = roster.to_vec();
        let cached_gear = cached_gear.clone();
        let catalog = self.data.catalog();
        let bytes = self
            .tasks
            .render("matrix-abyss-card", move || {
                let decoded = crate::abyss::matrix_card::decode_matrix_images(&raw_assets);
                let player_avatar = avatar_to_canvas_image(avatar);
                let data = crate::abyss::matrix_card::build_matrix_card_data(
                    &uid,
                    &record,
                    &roster,
                    &cached_gear,
                    &catalog,
                    profile.as_ref(),
                    is_visitor,
                    player_avatar,
                    &decoded,
                );
                crate::abyss::matrix_card::render_matrix_card_with_output(&data, &output)
            })
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 渲染「逆境深塔公开情报 (`ww深塔信息` / `ww深塔查询`)」高定一图流画册（纯硬盘成品缓存 + 并发防击穿）。
    pub(crate) async fn tower_schedule_card(
        &self,
        snapshot: &crate::integrations::public_content::schedules::ScheduleSnapshot,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let cst_day = ((now.timestamp() + 8 * 3600) / 86_400) as u64;
        let key = crate::render::disk_cache::FingerprintBuilder::new(
            "tower-schedule",
            self.card_cache.generation(),
            &output,
        )
        .u64(cst_day)
        .debug(&snapshot.season)
        .str(&snapshot.selection_note)
        .json(&snapshot.detail)
        .map(crate::render::disk_cache::FingerprintBuilder::finish);
        let render_uncached = || async {
            let data = crate::abyss::tower_schedule_card::build_tower_schedule_data(snapshot, now)?;
            let urls = crate::abyss::tower_schedule_card::collect_monster_icon_urls(&data);
            let expected = urls.len();
            let raw_images =
                crate::abyss::tower_card::prepare_tower_images(self.store.as_ref(), urls).await;
            let cacheable = expected == 0 || raw_images.len() >= expected;
            let bytes = self
                .tasks
                .render("tower-schedule-card", move || {
                    let icons =
                        crate::abyss::tower_schedule_card::decode_schedule_images(&raw_images);
                    crate::abyss::tower_schedule_card::render_tower_schedule_card_with_output(
                        &data, &icons, &output,
                    )
                })
                .await?;
            Ok((bytes, cacheable))
        };
        let bytes = if let Some(fingerprint) = key {
            self.card_cache
                .get_or_render_single_if(
                    crate::render::disk_cache::CardCacheScope::Public,
                    &fingerprint,
                    render_uncached,
                )
                .await?
        } else {
            render_uncached().await?.0
        };
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 渲染「冥歌海墟 / 无尽湍渊公开情报 (`ww海墟信息` / `ww无尽信息`)」高定一图流画册（纯硬盘成品缓存 + 并发防击穿）。
    pub(crate) async fn slash_schedule_card(
        &self,
        snapshot: &crate::integrations::public_content::schedules::ScheduleSnapshot,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let cst_day = ((now.timestamp() + 8 * 3600) / 86_400) as u64;
        let key = crate::render::disk_cache::FingerprintBuilder::new(
            "slash-schedule",
            self.card_cache.generation(),
            &output,
        )
        .u64(cst_day)
        .debug(&snapshot.season)
        .str(&snapshot.selection_note)
        .json(&snapshot.detail)
        .map(crate::render::disk_cache::FingerprintBuilder::finish);
        let render_uncached = || async {
            let data = crate::abyss::slash_schedule_card::build_slash_schedule_data(snapshot, now)?;
            let urls = crate::abyss::slash_schedule_card::collect_slash_icon_urls(&data);
            let expected = urls.len();
            let raw_images =
                crate::abyss::tower_card::prepare_tower_images(self.store.as_ref(), urls).await;
            let cacheable = expected == 0 || raw_images.len() >= expected;
            let bytes = self
                .tasks
                .render("slash-schedule-card", move || {
                    let icons =
                        crate::abyss::tower_schedule_card::decode_schedule_images(&raw_images);
                    crate::abyss::slash_schedule_card::render_slash_schedule_card_with_output(
                        &data, &icons, &output,
                    )
                })
                .await?;
            Ok((bytes, cacheable))
        };
        let bytes = if let Some(fingerprint) = key {
            self.card_cache
                .get_or_render_single_if(
                    crate::render::disk_cache::CardCacheScope::Public,
                    &fingerprint,
                    render_uncached,
                )
                .await?
        } else {
            render_uncached().await?.0
        };
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 渲染「终焉矩阵公开情报 (`ww矩阵信息` / `ww矩阵查询`)」高定一图流画册（纯硬盘成品缓存 + 并发防击穿）。
    pub(crate) async fn matrix_schedule_card(
        &self,
        snapshot: &crate::integrations::public_content::schedules::ScheduleSnapshot,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let key = crate::render::disk_cache::FingerprintBuilder::new(
            "matrix-schedule",
            self.card_cache.generation(),
            &output,
        )
        .debug(&snapshot.season)
        .str(&snapshot.selection_note)
        .json(&snapshot.detail)
        .map(crate::render::disk_cache::FingerprintBuilder::finish);
        let render_uncached = || async {
            let data = crate::abyss::matrix_schedule_card::build_matrix_schedule_data(snapshot)?;
            let urls = crate::abyss::matrix_schedule_card::collect_matrix_icon_urls(&data);
            let expected = urls.len();
            let mut raw_images =
                crate::abyss::tower_card::prepare_tower_images(self.store.as_ref(), urls).await;
            // 未来版本首领或角色在公开 CDN 尚无立绘时，自动回退读取本地已缓存的同名声骸/角色头像。
            if let Some(store) = &self.store {
                for group in &data.round_groups {
                    for boss in &group.bosses {
                        let Some(url) = boss.icon_url.as_ref() else {
                            continue;
                        };
                        if raw_images.contains_key(url) {
                            continue;
                        }
                        if let Ok(ids) = self
                            .catalog()
                            .resolve_entry(crate::utils::catalog::CatalogKind::Echo, &boss.name)
                        {
                            let mut found = false;
                            for id in ids {
                                for key in [
                                    format!("resources/monster/monster_{id}.png"),
                                    format!("resources/echo/echo_{id}.png"),
                                ] {
                                    if let Ok(bytes) = store.read(&key).await
                                        && bytes.len() <= 2 * 1024 * 1024
                                    {
                                        raw_images.insert(url.clone(), bytes);
                                        found = true;
                                        break;
                                    }
                                }
                                if found {
                                    break;
                                }
                            }
                        }
                    }
                }
                for role_group in &data.role_buff_groups {
                    for role in &role_group.roles {
                        let Some(url) = role.avatar_url.as_ref() else {
                            continue;
                        };
                        if raw_images.contains_key(url) || role.id == 0 {
                            continue;
                        }
                        let key = format!("resources/avatar/avatar_{}.png", role.id);
                        if let Ok(bytes) = store.read(&key).await
                            && bytes.len() <= 2 * 1024 * 1024
                        {
                            raw_images.insert(url.clone(), bytes);
                        }
                    }
                }
            }
            let cacheable = expected == 0 || raw_images.len() >= expected;
            let bytes = self
                .tasks
                .render("matrix-schedule-card", move || {
                    let icons =
                        crate::abyss::tower_schedule_card::decode_schedule_images(&raw_images);
                    crate::abyss::matrix_schedule_card::render_matrix_schedule_card_with_output(
                        &data, &icons, &output,
                    )
                })
                .await?;
            Ok((bytes, cacheable))
        };
        let bytes = if let Some(fingerprint) = key {
            self.card_cache
                .get_or_render_single_if(
                    crate::render::disk_cache::CardCacheScope::Public,
                    &fingerprint,
                    render_uncached,
                )
                .await?
        } else {
            render_uncached().await?.0
        };
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }
}
