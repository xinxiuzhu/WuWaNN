//! 公共图鉴、官方公告、活动日历、卡池复刻、指令帮助与更新记录渲染调度。

use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};

use crate::{
    database::ArtworkKind,
    render::disk_cache::{CardCacheScope, FingerprintBuilder, fingerprint_serializable},
};

use super::CardRenderer;

impl CardRenderer {
    /// 渲染公共图鉴单页（仅读取本地已安装公开图标，缓存键包含图标内容摘要）。
    pub async fn wiki_page(
        &self,
        document: crate::render::document::ReportDocument,
        page: usize,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let tasks = self.tasks.clone();
        let worker_tasks = tasks.clone();
        let assets = self.card_assets().await?;
        let artwork = self.artwork.clone();
        let catalog = self.data.catalog();
        let store = self.store.clone();
        let cache = self.wiki_cache.clone();
        let (mut sender, receiver) = tokio::sync::oneshot::channel();
        ensure!(
            tasks.try_spawn("wiki-page", async move {
                let work = async {
                    let portrait_id = document.portrait_id;
                    let (key, layout) = worker_tasks
                        .render("wiki-layout", move || {
                            let key = crate::render::page::cache_key_with_output(
                                &document, page, &output,
                            )?;
                            let plan = crate::render::icons::DocumentIconPlan::for_document(
                                &catalog, &document,
                            );
                            let layout = crate::render::page::layout_with_icons(&document, &plan)?;
                            if page > layout.page_count() {
                                return Err(crate::render::document::PageRangeError {
                                    requested: page,
                                    available: layout.page_count(),
                                }
                                .into());
                            }
                            Ok((key, layout))
                        })
                        .await?;
                    ensure!(!worker_tasks.is_closed(), "插件已停用，图鉴绘图已取消");
                    let icons = crate::render::icons::DocumentIcons::prepare(
                        store,
                        worker_tasks.clone(),
                        assets.panel_ui.clone(),
                        layout.icon_keys(page)?,
                    )
                    .await?;
                    let key = crate::render::page::image_cache_key(key, &icons);
                    let cached = cache.lock().unwrap_or_else(|p| p.into_inner()).get(&key);
                    if let Some(cached) = cached {
                        return Ok(cached);
                    }
                    let portrait = match portrait_id {
                        Some(id) => match artwork.prepare_default(ArtworkKind::Stamina, id).await {
                            Ok(image) => Some(image),
                            Err(error) => {
                                ensure!(!worker_tasks.is_closed(), "插件已停用，图鉴绘图已取消");
                                tracing::debug!(
                                    character_id = id,
                                    %error,
                                    "公共图鉴内置立绘不可用，显示文字占位"
                                );
                                None
                            }
                        },
                        None => None,
                    };
                    ensure!(!worker_tasks.is_closed(), "插件已停用，图鉴绘图已取消");
                    let rendered = worker_tasks
                        .render("wiki-png", move || {
                            crate::render::page::render_page_with_icons_with_output(
                                layout, page, portrait, &icons, &output,
                            )
                        })
                        .await?;
                    ensure!(!worker_tasks.is_closed(), "插件已停用，图鉴绘图已取消");
                    cache
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .insert(key, rendered.clone());
                    Ok(rendered)
                };
                tokio::select! {
                    biased;
                    _ = sender.closed() => {},
                    result = work => { let _ = sender.send(result); }
                }
            }),
            "插件已停用，不能生成图鉴"
        );
        receiver.await.context("插件已停用，图鉴绘图已取消")?
    }

    pub async fn announcements_list(
        &self,
        items: &[crate::integrations::kuro::AnnouncementSummary],
    ) -> Result<Vec<u8>> {
        let output = self.image_output_settings().await?;
        let key =
            fingerprint_serializable("ann-list", self.card_cache.generation(), &output, items);
        let render_uncached = || async {
            let urls: Vec<String> = items
                .iter()
                .filter_map(|item| item.cover_url.clone())
                .collect();
            let expected_covers = urls.len();
            let images =
                crate::ann::card::prepare_images(self.store.as_ref(), &self.tasks, urls, false)
                    .await?;
            let cacheable = expected_covers == 0 || images.len() >= expected_covers;
            let items = items.to_vec();
            let bytes = self
                .tasks
                .render("announcement-list", move || {
                    crate::ann::card::render_list_with_output(&items, &images, &output)
                })
                .await?;
            Ok((bytes, cacheable))
        };
        if let Some(fingerprint) = key {
            self.card_cache
                .get_or_render_single_if(CardCacheScope::Public, &fingerprint, render_uncached)
                .await
        } else {
            Ok(render_uncached().await?.0)
        }
    }

    pub async fn announcement_detail(
        &self,
        detail: &crate::integrations::kuro::AnnouncementDetail,
    ) -> Result<Vec<Vec<u8>>> {
        let output = self.image_output_settings().await?;
        let key =
            fingerprint_serializable("ann-detail", self.card_cache.generation(), &output, detail);
        let render_uncached = || async {
            let urls = crate::ann::card::detail_urls(detail)?;
            let expected = urls.len();
            let images =
                crate::ann::card::prepare_images(self.store.as_ref(), &self.tasks, urls, true)
                    .await?;
            let cacheable = expected == 0 || images.len() >= expected;
            let detail = detail.clone();
            let pages = self
                .tasks
                .render("announcement-detail", move || {
                    crate::ann::card::render_detail_with_output(&detail, &images, &output)
                })
                .await?;
            Ok((pages, cacheable))
        };
        if let Some(fingerprint) = key {
            self.card_cache
                .get_or_render_pages_if(CardCacheScope::Public, &fingerprint, render_uncached)
                .await
        } else {
            Ok(render_uncached().await?.0)
        }
    }

    /// 渲染白瓷轻奢「鸣潮活动日历 (`ww日历`)」一图全景海报（按 10 分钟倒计时窗口走硬盘成品缓存）。
    pub(crate) async fn calendar_card(
        &self,
        snapshot: &crate::integrations::public_content::calendar::CalendarSnapshot,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let time_bucket = (now.timestamp() / 600) as u64;
        let key = FingerprintBuilder::new("calendar-v2", self.card_cache.generation(), &output)
            .u64(time_bucket)
            .json(snapshot)
            .map(FingerprintBuilder::finish);
        let render_uncached = || async {
            let urls = crate::calendar::calendar_card::collect_calendar_asset_urls(snapshot);
            let expected = urls.len();
            let raw_assets =
                crate::calendar::calendar_card::prepare_calendar_images(self.store.as_ref(), urls)
                    .await;
            let cacheable = expected == 0 || raw_assets.len() >= expected;
            let snapshot = snapshot.clone();
            let bytes = self
                .tasks
                .render("public-calendar-card", move || {
                    let decoded =
                        crate::calendar::calendar_card::decode_calendar_images(&raw_assets);
                    let data = crate::calendar::calendar_card::build_calendar_card_data(
                        &snapshot, now, &decoded,
                    );
                    crate::calendar::calendar_card::render_calendar_card_with_output(&data, &output)
                })
                .await?;
            Ok((bytes, cacheable))
        };
        let bytes = if let Some(fingerprint) = key {
            self.card_cache
                .get_or_render_single_if(CardCacheScope::Public, &fingerprint, render_uncached)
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

    /// 渲染「鸣潮未复刻角色 / 武器与卡池倒计时 (`ww未复刻角色` / `ww未复刻武器`)」白瓷轻奢长卡（按北京自然日走硬盘成品缓存）。
    pub(crate) async fn pool_card(
        &self,
        records: &[crate::up::PoolRecord],
        query: crate::up::PoolQuery,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let cst_day = ((now.timestamp() + 8 * 3600) / 86_400) as u64;
        let key = FingerprintBuilder::new("pool-rerun", self.card_cache.generation(), &output)
            .u64(cst_day)
            .debug(&query)
            .json(records)
            .map(FingerprintBuilder::finish);
        let render_uncached = || async {
            let catalog = self.data.catalog();
            let summary = crate::up::pool_card::summarize_pools(records, query, now, &catalog)?;
            let icons = self.load_pool_card_icons(&summary).await;
            let bytes = self
                .tasks
                .render("pool-rerun-card", move || {
                    crate::up::pool_card::render_pool_card_with_output(&summary, &icons, &output)
                })
                .await?;
            Ok((bytes, self.store.is_some()))
        };
        let bytes = if let Some(fingerprint) = key {
            self.card_cache
                .get_or_render_single_if(CardCacheScope::Public, &fingerprint, render_uncached)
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

    /// 优先从本地资源库加载卡池角色/武器图标，缺失项自动从库洛公开 Wiki（1105/1106）补全并缓存。
    async fn load_pool_card_icons(
        &self,
        summary: &crate::up::pool_card::PoolCardSummary,
    ) -> BTreeMap<String, nuono_canvas::Image> {
        let Some(store) = &self.store else {
            return BTreeMap::new();
        };
        let is_weapon = summary.query.kind == crate::up::PoolKind::Weapons;
        let mut raw_icons = Vec::new();
        let mut missing: Vec<(String, String)> = Vec::new();
        let mut budget = 0usize;
        const POOL_ICON_BUDGET: usize = 32 * 1024 * 1024;

        for entry in summary.all_entries() {
            let key = crate::up::pool_card::icon_lookup_key(entry);
            let mut loaded = false;
            if let Some(id) = entry.id {
                let asset_key = if is_weapon {
                    format!("resources/weapon/weapon_{id}.png")
                } else {
                    format!("resources/avatar/avatar_{id}.png")
                };
                if let Ok(raw) = store.read(&asset_key).await
                    && raw.len() <= 2 * 1024 * 1024
                    && budget.saturating_add(raw.len()) <= POOL_ICON_BUDGET
                {
                    budget += raw.len();
                    raw_icons.push((key.clone(), raw));
                    loaded = true;
                }
            }
            if !loaded {
                missing.push((key, entry.name.clone()));
            }
        }

        if !missing.is_empty() {
            let catalogue_id = if is_weapon { "1106" } else { "1105" };
            let url_by_name = self.fetch_kuro_wiki_icon_urls(catalogue_id).await;
            for (lookup_key, name) in missing {
                let Some(url) = url_by_name.get(&name) else {
                    continue;
                };
                let cache_stem = lookup_key
                    .strip_prefix("id:")
                    .map(|id| {
                        if is_weapon {
                            format!("resources/weapon/weapon_{id}.png")
                        } else {
                            format!("resources/avatar/avatar_{id}.png")
                        }
                    })
                    .unwrap_or_else(|| {
                        use sha2::{Digest, Sha256};
                        let d = Sha256::digest(url.as_bytes());
                        let mut hex = String::with_capacity(16);
                        for b in &d[..8] {
                            use std::fmt::Write;
                            let _ = write!(&mut hex, "{b:02x}");
                        }
                        format!("resources/up/name_{hex}.png")
                    });
                if store.fetch(&cache_stem, url).await.is_ok()
                    && let Ok(raw) = store.read(&cache_stem).await
                    && raw.len() <= 2 * 1024 * 1024
                    && budget.saturating_add(raw.len()) <= POOL_ICON_BUDGET
                {
                    budget += raw.len();
                    raw_icons.push((lookup_key, raw));
                }
            }
        }
        self.decode_image_map("decode-pool-icons", raw_icons).await
    }

    /// 渲染「指令帮助 (`ww帮助` / `ww群管理帮助` / `ww主人帮助` / `ww替换帮助`)」一图流画册（纯硬盘缓存 + 并发防击穿）。
    pub(crate) async fn help_card(
        &self,
        data: crate::help::card::HelpCardData,
    ) -> Result<crate::render::document::RenderedPage> {
        let output = self.image_output_settings().await?;
        let fingerprint =
            crate::help::card::help_card_fingerprint(&data, self.card_cache.generation(), &output);
        let bytes = self
            .card_cache
            .get_or_render_single(CardCacheScope::Public, &fingerprint, || async move {
                self.tasks
                    .render("help-card", move || {
                        crate::help::card::render_help_card_with_output(&data, &output)
                    })
                    .await
            })
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }

    /// 渲染「仓库更新记录 (`ww更新记录`)」时间轴一图流画册（纯硬盘缓存 + 并发防击穿）。
    pub(crate) async fn update_history_card(
        &self,
        history: Arc<crate::update::UpdateHistory>,
        page: usize,
    ) -> Result<crate::render::document::RenderedPage> {
        if page != 1 {
            return Err(crate::render::document::PageRangeError {
                requested: page,
                available: 1,
            }
            .into());
        }
        let output = self.image_output_settings().await?;
        let fingerprint = crate::update::card::update_history_fingerprint(
            &history,
            page,
            self.card_cache.generation(),
            &output,
        );
        let bytes = self
            .card_cache
            .get_or_render_single(CardCacheScope::Public, &fingerprint, || async move {
                let rendered = self
                    .tasks
                    .render("update-history-card", move || {
                        crate::update::card::render_update_history_card_with_output(
                            &history, page, &output,
                        )
                    })
                    .await?;
                Ok(rendered.bytes)
            })
            .await?;
        Ok(crate::render::document::RenderedPage {
            bytes,
            page: 1,
            total_pages: 1,
            source_notice: None,
        })
    }
}
