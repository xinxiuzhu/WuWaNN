//! 个人账号档案、抽卡记录、资源简报、伴行积分、角色养成与声骸排行渲染调度。

use std::collections::BTreeSet;

use anyhow::Result;
use nuono_plugin::ImageOutputSettings;

use super::{CardRenderer, media::avatar_to_canvas_image, panel_icons};

impl CardRenderer {
    /// 私有账号报告复用文档排版引擎，不进入公共图鉴缓存。
    pub async fn account_report(
        &self,
        document: crate::render::document::ReportDocument,
        page: usize,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        self.account_report_with_output(document, page, &output)
            .await
    }

    pub async fn account_report_with_output(
        &self,
        document: crate::render::document::ReportDocument,
        page: usize,
        output: &ImageOutputSettings,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = *output;
        self.tasks
            .render("account-report", move || {
                let layout = crate::render::page::layout(&document)?;
                crate::render::page::render_page_with_output(layout, page, None, &output)
            })
            .await
    }

    /// 渲染抽卡记录分析长图（按 UID、抽卡记录与头像指纹走硬盘缓存）。
    pub async fn gacha_cards(
        &self,
        uid: &str,
        nickname: Option<String>,
        analysis: &crate::gachalog::analysis::GachaAnalysis,
        avatar: Option<crate::user_avatar::AvatarFrame>,
    ) -> Result<Vec<Vec<u8>>> {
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
        let key = crate::render::disk_cache::FingerprintBuilder::new(
            "gacha-cards",
            self.card_cache.generation(),
            &output,
        )
        .str(uid)
        .debug(&nickname)
        .u64(avatar_fp)
        .json(analysis)
        .map(crate::render::disk_cache::FingerprintBuilder::finish);

        let uid = uid.to_owned();
        let analysis = analysis.clone();
        let render_uncached = || async move {
            let reqs = crate::gachalog::card::collect_media_requests(&analysis);
            let (characters, weapons) = tokio::join!(
                self.load_character_portraits_by_id(&reqs.characters),
                self.load_weapon_icons_by_id(&reqs.weapons),
            );
            let media = crate::gachalog::card::GachaCardMedia {
                characters,
                weapons,
            };
            self.tasks
                .render("gacha-cards", move || {
                    crate::gachalog::card::render_gacha_cards_with_output(
                        &uid,
                        nickname.as_deref(),
                        &analysis,
                        &media,
                        avatar.as_ref(),
                        &output,
                    )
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

    /// 预加载「账号档案 (`ww卡片` / `ww查询`)」所需的角色头像与武器图标（缺失项自动从官方 Wiki 补齐并落盘）。
    async fn load_account_card_media(
        &self,
        role_ids: impl IntoIterator<Item = u32>,
        weapon_ids: impl IntoIterator<Item = u32>,
    ) -> crate::baseinfo::account_card::AccountCardMedia {
        let catalog = self.data.catalog();
        let role_reqs: Vec<(u32, String)> = role_ids
            .into_iter()
            .filter(|id| *id > 0)
            .map(|id| {
                let name = catalog
                    .entry_for(crate::catalog::CatalogKind::Character, id)
                    .map(|e| e.name.clone())
                    .unwrap_or_default();
                (id, name)
            })
            .collect();
        let weapon_reqs: Vec<(u32, String)> = weapon_ids
            .into_iter()
            .filter(|id| *id > 0)
            .map(|id| {
                let name = catalog
                    .entry_for(crate::catalog::CatalogKind::Weapon, id)
                    .map(|e| e.name.clone())
                    .unwrap_or_default();
                (id, name)
            })
            .collect();
        let (avatars, weapons) = tokio::join!(
            self.load_character_portraits_by_id(&role_reqs),
            self.load_weapon_icons_by_id(&weapon_reqs),
        );
        crate::baseinfo::account_card::AccountCardMedia { avatars, weapons }
    }

    /// 渲染本人完整白瓷轻奢「漂泊者档案 (`ww卡片` / `ww查询`)」单张高清长图。
    pub(crate) async fn account_card(
        &self,
        snapshot: &crate::baseinfo::overview::AccountProfileSnapshot,
        avatar: Option<crate::user_avatar::AvatarFrame>,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let media = self
            .load_account_card_media(
                snapshot.roles.role_list.iter().map(|r| r.role_id),
                snapshot.cached_roles.iter().map(|r| r.weapon_id),
            )
            .await;
        let player_avatar = avatar_to_canvas_image(avatar);
        let data = crate::baseinfo::account_card::build_personal_account_card(
            snapshot,
            &media,
            player_avatar,
        );
        let bytes = self
            .tasks
            .render("account-profile-card", move || {
                crate::baseinfo::account_card::render_account_card_with_output(&data, &output)
            })
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 渲染库街区官方访客白瓷轻奢「公开账号档案」单张高清长图。
    pub(crate) async fn visitor_account_card(
        &self,
        uid: &str,
        info: &crate::public_visitor::VisitorAccount,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let role_ids = if info.roles.show_to_guest {
            info.roles
                .role_list
                .iter()
                .map(|r| r.role_id)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let media = self.load_account_card_media(role_ids, []).await;
        let data = crate::baseinfo::account_card::build_visitor_account_card(uid, info, &media);
        let bytes = self
            .tasks
            .render("visitor-account-card", move || {
                crate::baseinfo::account_card::render_account_card_with_output(&data, &output)
            })
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 预加载「全角色声骸排行 (`ww声骸`)」当前页所需的声骸图、角色头像与合鸣套装标（缺失项自动按需补齐）。
    async fn load_echo_ranking_media(
        &self,
        items: &[crate::echo::model::EchoItem],
        panel_ui: &panel_icons::PanelUi,
    ) -> crate::echo::echo_card::EchoCardMedia {
        let catalog = self.data.catalog();
        let mut echo_reqs = Vec::new();
        let mut role_reqs = Vec::new();
        let mut sonata_names = Vec::new();
        let mut seen_echoes = BTreeSet::new();
        let mut seen_roles = BTreeSet::new();
        let mut seen_sonatas = BTreeSet::new();
        for item in items {
            if item.echo_id > 0 && seen_echoes.insert(item.echo_id) {
                echo_reqs.push((item.echo_id, item.echo_name.clone()));
            }
            if item.role_id > 0 && seen_roles.insert(item.role_id) {
                let role_name = catalog
                    .entry_for(crate::catalog::CatalogKind::Character, item.role_id)
                    .map(|e| e.name.clone())
                    .unwrap_or_else(|| item.role_name.clone());
                role_reqs.push((item.role_id, role_name));
            }
            if !item.sonata.is_empty() && seen_sonatas.insert(item.sonata.clone()) {
                sonata_names.push(item.sonata.clone());
            }
        }
        let (echoes, avatars, sonatas) = tokio::join!(
            self.load_echo_icons_by_id(&echo_reqs),
            self.load_character_portraits_by_id(&role_reqs),
            self.load_sonata_icons_by_name(&sonata_names, panel_ui),
        );
        crate::echo::echo_card::EchoCardMedia {
            echoes,
            avatars,
            sonatas,
        }
    }

    /// 渲染 4 列白瓷轻奢「全角色声骸排行 (`ww声骸`)」单页高清长图（按声骸快照指纹走硬盘缓存）。
    pub(crate) async fn echo_ranking(
        &self,
        uid: &str,
        mode: crate::echo::echo_card::EchoCardMode,
        inventory: &crate::echo::model::EchoInventory,
        logical_page: usize,
        player: super::PanelPlayerProfile,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let logical_pages = inventory
            .ranked
            .len()
            .div_ceil(crate::echo::model::LOGICAL_PAGE_SIZE)
            .max(1);
        let page = logical_page.clamp(1, logical_pages);
        let player_avatar_fp = player.avatar_fingerprint();
        let fingerprint = crate::render::disk_cache::FingerprintBuilder::new(
            "echo-ranking-v2",
            self.card_cache.generation(),
            &output,
        )
        .str(uid)
        .str(player.nickname.as_deref().unwrap_or(""))
        .u64(player_avatar_fp)
        .debug(&mode)
        .u64(page as u64)
        .u64(logical_pages as u64)
        .debug(inventory)
        .finish();
        let bytes = self
            .card_cache
            .get_or_render_single(
                crate::render::disk_cache::CardCacheScope::Personal,
                &fingerprint,
                || async {
                    let assets = self.card_assets().await?;
                    let start = (page - 1) * crate::echo::model::LOGICAL_PAGE_SIZE;
                    let end =
                        (start + crate::echo::model::LOGICAL_PAGE_SIZE).min(inventory.ranked.len());
                    let slice = if start < inventory.ranked.len() {
                        &inventory.ranked[start..end]
                    } else {
                        &[]
                    };
                    let media = self.load_echo_ranking_media(slice, &assets.panel_ui).await;
                    let player_avatar = player.avatar_canvas_image();
                    let data = crate::echo::echo_card::build_echo_ranking_card(
                        uid,
                        mode,
                        inventory,
                        page,
                        &media,
                        player.nickname.as_deref(),
                        player_avatar,
                    );
                    self.tasks
                        .render("echo-ranking-card", move || {
                            crate::echo::echo_card::render_echo_ranking_with_output(&data, &output)
                        })
                        .await
                },
            )
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page,
            total_pages: logical_pages,
            source_notice: None,
        })
    }

    /// 渲染白瓷轻奢「鸣潮资源简报 (`ww星声`)」非对称双栏卡片。
    pub(crate) async fn period_card(
        &self,
        snapshot: crate::period::PeriodSnapshot,
        failures: Vec<(String, String)>,
        page: usize,
        total_pages: usize,
        avatar: Option<crate::user_avatar::AvatarFrame>,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let page_info = (total_pages > 1).then_some((page, total_pages));
        let bytes = self
            .tasks
            .render("private-period-card", move || {
                let player_avatar = avatar_to_canvas_image(avatar);
                crate::period::period_card::render_period_card_with_output(
                    &snapshot,
                    &failures,
                    page_info,
                    player_avatar,
                    &output,
                )
            })
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page,
            total_pages,
            source_notice: None,
        })
    }

    /// 渲染「长迹伴行积分 (`ww伴行` / `ww伴行积分` / `ww积分`)」高定一图流画册。
    pub(crate) async fn companion_card(
        &self,
        uid: &str,
        snapshot: &crate::companion::model::CompanionSnapshot,
        avatar: Option<crate::user_avatar::AvatarFrame>,
    ) -> Result<crate::render::document::RenderedPage> {
        let catalog = self.data.catalog();
        let data = crate::companion::card::build_companion_card_data(
            uid,
            snapshot,
            Some(catalog.as_ref()),
        );
        let media = crate::companion::card::media_requests(&data);
        let (portraits, weapons) = tokio::join!(
            self.load_character_portraits_by_id(&media.roles),
            self.load_weapon_icons_by_id(&media.weapons),
        );
        let output = self.image_output_settings().await?;
        let bytes = self
            .tasks
            .render("companion-card", move || {
                let player_avatar = avatar_to_canvas_image(avatar);
                crate::companion::card::render_companion_card_with_output(
                    &data,
                    &portraits,
                    &weapons,
                    player_avatar.as_ref(),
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

    /// 渲染「角色培养规划 (`ww<角色名>养成 / 培养 / 材料`)」一图流画册。
    pub(crate) async fn develop_card(
        &self,
        data: crate::develop::card::DevelopCardData,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let reqs = data.media_requests();
        let hero_artwork = if let Some(role_id) = reqs.hero_role_id
            && role_id > 0
        {
            // 培养规划顶栏需要透明抠图立绘，固定读取官方默认 `role_pile`，不混用共享体力横图。
            match self
                .artwork
                .prepare_default(crate::database::ArtworkKind::Panel, role_id)
                .await
            {
                Ok(frame) => nuono_canvas::Image::from_rgba8(
                    frame.width(),
                    frame.height(),
                    frame.as_raw().to_vec(),
                )
                .ok(),
                Err(_) => None,
            }
        } else {
            None
        };
        let (characters, weapons, materials) = tokio::join!(
            self.load_character_portraits_by_id(&reqs.characters),
            self.load_weapon_icons_by_id(&reqs.weapons),
            self.load_material_icons_by_id(&reqs.materials),
        );
        let media = crate::develop::card::DevelopCardMedia {
            hero_artwork,
            characters,
            weapons,
            materials,
        };
        let bytes = self
            .tasks
            .render("develop-card", move || {
                crate::develop::card::render_develop_card_with_output(&data, &media, &output)
            })
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 渲染 `ww查看` 已绑定鸣潮账号总览卡片。
    pub(crate) async fn binding_list_card(
        &self,
        data: crate::bind::binding_card::BindingListCardData,
        player: crate::graphics::PanelPlayerProfile,
    ) -> Result<Vec<u8>> {
        let output = self.image_output_settings().await?;
        let player_avatar = player.avatar_canvas_image();
        self.tasks
            .render("binding-list-card", move || {
                crate::bind::binding_card::render_binding_list_card_with_output(
                    &data,
                    player_avatar,
                    &output,
                )
            })
            .await
    }

    /// 渲染 `ww<角色>评分` / `ww<角色>4c` 声骸识图评分卡片（单声骸竖版或双声骸对比）。
    pub(crate) async fn echo_ocr_score_card(
        &self,
        data: crate::echo::ocr_score::service::EchoOcrCardData,
    ) -> Result<Vec<u8>> {
        let output = self.image_output_settings().await?;

        let role_reqs = vec![(data.role_id, data.role_name.clone())];
        let mut echo_reqs = Vec::new();
        let mut seen_echoes = BTreeSet::new();
        for item in &data.items {
            if let Some(eid) = item.parsed.echo_id
                && eid > 0
                && seen_echoes.insert(eid)
            {
                echo_reqs.push((eid, item.parsed.echo_name.clone().unwrap_or_default()));
            }
        }

        let artwork_fut = async {
            if data.role_id > 0 {
                // 声骸评分卡破框人物需要透明底立绘，固定读取官方默认 `role_pile`，不混用共享体力横图。
                match self
                    .artwork
                    .prepare_default(crate::database::ArtworkKind::Panel, data.role_id)
                    .await
                {
                    Ok(frame) => nuono_canvas::Image::from_rgba8(
                        frame.width(),
                        frame.height(),
                        frame.as_raw().to_vec(),
                    )
                    .ok(),
                    Err(_) => None,
                }
            } else {
                None
            }
        };

        let (character_artwork, portraits, echo_icons) = tokio::join!(
            artwork_fut,
            self.load_character_portraits_by_id(&role_reqs),
            self.load_echo_icons_by_id(&echo_reqs),
        );

        let media = crate::echo::ocr_score::card::EchoOcrCardMedia {
            character_artwork,
            character_portrait: portraits.get(&data.role_id).cloned(),
            echo_icons,
        };

        self.tasks
            .render("echo-ocr-score-card", move || {
                crate::echo::ocr_score::card::render_echo_ocr_card_with_output(
                    &data, &media, &output,
                )
            })
            .await
    }
}
