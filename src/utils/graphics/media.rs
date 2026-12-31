//! 绘图共享素材加载与隔离池解码器：统一管理两层素材读取（本地 `resources/` + 官方 Wiki/API 按需落盘缓存）。

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant},
};

use tokio::{sync::Semaphore, task::JoinSet};

use crate::{
    database::ArtworkKind,
    resource::cache::{fetter_asset_key, is_trusted_official_image_url},
};

use super::{CardRenderer, panel_icons};

const WIKI_INDEX_TTL: Duration = Duration::from_secs(1800);
const ON_DEMAND_FETCH_CONCURRENCY: usize = 6;

/// 将平台玩家头像帧转换为 `nuono_canvas::Image` 供卡片顶栏绘制；无真实头像时返回 `None`，由顶栏绘制矢量首字圆标。
pub(super) fn avatar_to_canvas_image(
    avatar: Option<crate::user_avatar::AvatarFrame>,
) -> Option<nuono_canvas::Image> {
    let img = avatar.as_ref()?.real_image()?;
    nuono_canvas::Image::from_rgba8(img.width(), img.height(), img.as_raw().to_vec()).ok()
}

impl CardRenderer {
    /// 批量读取角色正方形头像与内置属性图标，供刷新总览与角色面板列表共用；缺失项自动从官方 Wiki 补齐并落盘。
    pub(super) async fn load_roster_media(
        &self,
        entries: &[crate::database::RosterEntry],
    ) -> (
        BTreeMap<u32, nuono_canvas::Image>,
        BTreeMap<u32, nuono_canvas::Image>,
    ) {
        let requests: Vec<(u32, String)> = entries
            .iter()
            .map(|entry| (entry.summary.role_id, entry.summary.role_name.clone()))
            .collect();
        let avatars = self.load_character_portraits_by_id(&requests).await;
        let mut element_icons = BTreeMap::new();
        for attr in 1..=6 {
            if let Some(img) = crate::render::theme::element_badge_image(attr) {
                element_icons.insert(attr, img);
            }
        }
        (avatars, element_icons)
    }

    /// 读取角色高清头像（优先本地已同步/按需缓存头像，缺失时自动裁切外置官方立绘上半身）。
    pub(super) async fn load_charinfo_avatar(
        &self,
        role_id: u32,
        role_name: &str,
    ) -> Option<nuono_canvas::Image> {
        let mut map = self
            .load_character_portraits_by_id(&[(role_id, role_name.to_owned())])
            .await;
        if let Some(img) = map.remove(&role_id) {
            return Some(img);
        }
        let portrait = self
            .artwork
            .prepare_default(ArtworkKind::Panel, role_id)
            .await
            .ok()?;
        let side = portrait.width().min(portrait.height());
        let x0 = (portrait.width() - side) / 2;
        let cropped = image::imageops::crop_imm(portrait.as_ref(), x0, 0, side, side).to_image();
        nuono_canvas::Image::from_rgba8(cropped.width(), cropped.height(), cropped.into_raw()).ok()
    }

    /// 批量读取多角色高清头像（用于配队伤害与双队横评卡片），按角色 ID 去重并发补齐。
    pub(crate) async fn load_team_avatars(
        &self,
        roles: &[(u32, String)],
    ) -> BTreeMap<u32, nuono_canvas::Image> {
        let mut out = self.load_character_portraits_by_id(roles).await;
        let mut seen = BTreeSet::new();
        for (id, _) in roles {
            if *id == 0 || !seen.insert(*id) || out.contains_key(id) {
                continue;
            }
            if let Ok(portrait) = self.artwork.prepare_default(ArtworkKind::Panel, *id).await {
                let side = portrait.width().min(portrait.height());
                let x0 = (portrait.width() - side) / 2;
                let cropped =
                    image::imageops::crop_imm(portrait.as_ref(), x0, 0, side, side).to_image();
                if let Ok(img) = nuono_canvas::Image::from_rgba8(
                    cropped.width(),
                    cropped.height(),
                    cropped.into_raw(),
                ) {
                    out.insert(*id, img);
                }
            }
        }
        out
    }

    /// 将批量原始图片字节交由宿主渲染隔离池解码，避免阻塞 Tokio 异步工作线程。
    pub(super) async fn decode_image_map<K, B>(
        &self,
        label: &'static str,
        raw_items: Vec<(K, B)>,
    ) -> BTreeMap<K, nuono_canvas::Image>
    where
        K: Ord + Send + 'static,
        B: AsRef<[u8]> + Send + 'static,
    {
        if raw_items.is_empty() {
            return BTreeMap::new();
        }
        self.tasks
            .render(label, move || {
                let mut decoded = BTreeMap::new();
                for (key, raw) in raw_items {
                    if let Ok(img) = nuono_canvas::Image::decode(raw.as_ref()) {
                        decoded.insert(key, img);
                    }
                }
                Ok(decoded)
            })
            .await
            .unwrap_or_default()
    }

    /// 查询库洛公开 Wiki 图鉴条目名称与图标地址（附 30 分钟内存缓存与响应体积上限）。
    ///
    /// - `1105`：角色头像
    /// - `1106`：武器图标
    /// - `1107`：声骸图标（自动兼容移除 `（声骸）` 后缀）
    pub(super) async fn fetch_kuro_wiki_icon_urls(
        &self,
        catalogue_id: &str,
    ) -> BTreeMap<String, String> {
        {
            let cache = self
                .wiki_icon_index
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some((fetched_at, map)) = cache.get(catalogue_id)
                && fetched_at.elapsed() < WIKI_INDEX_TTL
            {
                return map.clone();
            }
        }
        let mut url_by_name = BTreeMap::new();
        let Some(http) = &self.http else {
            return url_by_name;
        };
        let api_base = self.api_base.resolve().await;
        let wiki_url = format!("{api_base}/wiki/core/catalogue/item/getPage");
        let Ok(mut resp) = http
            .raw()
            .post(&wiki_url)
            .timeout(Duration::from_secs(10))
            .header("User-Agent", "Mozilla/5.0")
            .header("wiki_type", "9")
            .header("source", "h5")
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(format!("catalogueId={catalogue_id}&limit=500"))
            .send()
            .await
        else {
            return url_by_name;
        };
        const MAX_WIKI_BODY_BYTES: usize = 8 * 1024 * 1024;
        if !resp.status().is_success()
            || resp
                .content_length()
                .is_some_and(|n| n > MAX_WIKI_BODY_BYTES as u64)
        {
            return url_by_name;
        }
        let mut raw_body = Vec::new();
        while let Ok(Some(chunk)) = resp.chunk().await {
            if chunk.len() > MAX_WIKI_BODY_BYTES.saturating_sub(raw_body.len()) {
                return url_by_name;
            }
            raw_body.extend_from_slice(&chunk);
        }
        let Ok(val) = serde_json::from_slice::<serde_json::Value>(&raw_body) else {
            return url_by_name;
        };
        let Some(records) = val["data"]["results"]["records"].as_array() else {
            return url_by_name;
        };
        for rec in records {
            if let (Some(name), Some(url)) = (
                rec.get("name").and_then(|v| v.as_str()),
                rec.pointer("/content/contentUrl").and_then(|v| v.as_str()),
            ) {
                let n = name.trim();
                let u = url.trim();
                if n.is_empty() || !is_trusted_official_image_url(u) {
                    continue;
                }
                url_by_name.insert(n.to_owned(), u.to_owned());
                // 声骸目录条目名常带 `（声骸）` 后缀，同时建立去后缀别名方便按游戏内原名直接命中。
                if let Some(stripped) = n
                    .strip_suffix("（声骸）")
                    .or_else(|| n.strip_suffix("(声骸)"))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    url_by_name
                        .entry(stripped.to_owned())
                        .or_insert_with(|| u.to_owned());
                }
            }
        }
        if !url_by_name.is_empty() {
            let mut cache = self
                .wiki_icon_index
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            cache.insert(
                catalogue_id.to_owned(),
                (Instant::now(), url_by_name.clone()),
            );
        }
        url_by_name
    }

    /// 两层统一加载器：优先读取本地 `resources/...` 规范路径，缺失项并发从库洛公开 Wiki 拉取并写回同一规范路径。
    async fn load_catalog_icons_by_id(
        &self,
        items: &[(u32, String)],
        resource_prefix: &str,
        catalogue_id: &str,
        budget_limit: usize,
        decode_label: &'static str,
    ) -> BTreeMap<u32, nuono_canvas::Image> {
        let Some(store) = &self.store else {
            return BTreeMap::new();
        };
        let mut seen = BTreeSet::new();
        let mut raw_icons = Vec::new();
        let mut missing: Vec<(u32, String)> = Vec::new();
        let mut budget = 0usize;

        for (item_id, name) in items {
            if *item_id == 0 || !seen.insert(*item_id) {
                continue;
            }
            let asset_key = format!("{resource_prefix}_{item_id}.png");
            if let Ok(raw) = store.read(&asset_key).await
                && raw.len() <= 2 * 1024 * 1024
                && budget.saturating_add(raw.len()) <= budget_limit
            {
                budget += raw.len();
                raw_icons.push((*item_id, raw));
            } else {
                missing.push((*item_id, name.clone()));
            }
        }

        if !missing.is_empty() && self.http.is_some() {
            let url_by_name = self.fetch_kuro_wiki_icon_urls(catalogue_id).await;
            let permits = Arc::new(Semaphore::new(ON_DEMAND_FETCH_CONCURRENCY));
            let mut join_set = JoinSet::new();
            for (item_id, name) in missing {
                let Some(url) = url_by_name.get(&name).cloned() else {
                    continue;
                };
                let store = store.clone();
                let asset_key = format!("{resource_prefix}_{item_id}.png");
                let permits = permits.clone();
                join_set.spawn(async move {
                    let Ok(_permit) = permits.acquire_owned().await else {
                        return (item_id, None);
                    };
                    if store.fetch(&asset_key, &url).await.is_ok()
                        && let Ok(raw) = store.read(&asset_key).await
                        && raw.len() <= 2 * 1024 * 1024
                    {
                        return (item_id, Some(raw));
                    }
                    (item_id, None)
                });
            }
            while let Some(joined) = join_set.join_next().await {
                let Ok((item_id, Some(raw))) = joined else {
                    continue;
                };
                if budget.saturating_add(raw.len()) > budget_limit {
                    join_set.abort_all();
                    break;
                }
                budget += raw.len();
                raw_icons.push((item_id, raw));
            }
        }
        self.decode_image_map(decode_label, raw_icons).await
    }

    /// 优先从本地资源库按角色 ID 加载头像，缺失项自动从库洛公开 Wiki（1105）补全并写回 `resources/avatar/`。
    pub(super) async fn load_character_portraits_by_id(
        &self,
        items: &[(u32, String)],
    ) -> BTreeMap<u32, nuono_canvas::Image> {
        self.load_catalog_icons_by_id(
            items,
            "resources/avatar/avatar",
            "1105",
            32 * 1024 * 1024,
            "decode-character-portraits",
        )
        .await
    }

    /// 优先从本地资源库按武器 ID 加载图标，缺失项自动从库洛公开 Wiki（1106）补全并写回 `resources/weapon/`。
    pub(super) async fn load_weapon_icons_by_id(
        &self,
        items: &[(u32, String)],
    ) -> BTreeMap<u32, nuono_canvas::Image> {
        self.load_catalog_icons_by_id(
            items,
            "resources/weapon/weapon",
            "1106",
            24 * 1024 * 1024,
            "decode-weapon-icons",
        )
        .await
    }

    /// 优先从本地资源库按声骸 ID 加载图标，缺失项自动从库洛公开 Wiki（1107）补全并写回 `resources/echo/`。
    pub(super) async fn load_echo_icons_by_id(
        &self,
        items: &[(u32, String)],
    ) -> BTreeMap<u32, nuono_canvas::Image> {
        self.load_catalog_icons_by_id(
            items,
            "resources/echo/echo",
            "1107",
            32 * 1024 * 1024,
            "decode-echo-icons",
        )
        .await
    }

    /// 加载合鸣套装图标：优先读取 `resources/fetter/` 动态缓存（支持新版本合鸣），缺失时回落内置 `PanelUi` 徽章。
    pub(super) async fn load_sonata_icons_by_name(
        &self,
        names: &[String],
        panel_ui: &panel_icons::PanelUi,
    ) -> BTreeMap<String, nuono_canvas::Image> {
        let mut out = BTreeMap::new();
        let mut raw_dynamic = Vec::new();
        let mut seen = BTreeSet::new();
        for name in names {
            if name.is_empty() || !seen.insert(name.as_str()) {
                continue;
            }
            if let Some(store) = &self.store
                && let Some(key) = fetter_asset_key(name)
                && let Ok(raw) = store.read(&key).await
                && raw.len() <= 2 * 1024 * 1024
            {
                raw_dynamic.push((name.clone(), raw));
                continue;
            }
            if let Some(rgba) = panel_ui.sonata(name)
                && let Ok(img) = nuono_canvas::Image::from_rgba8(
                    rgba.width(),
                    rgba.height(),
                    rgba.as_raw().to_vec(),
                )
            {
                out.insert(name.clone(), img);
            }
        }
        if !raw_dynamic.is_empty() {
            let decoded = self
                .decode_image_map("decode-dynamic-sonata-icons", raw_dynamic)
                .await;
            out.extend(decoded);
        }
        out
    }

    /// 优先从本地资源库按材料 ID 加载图标，缺失项如有受信任官方 `icon_url` 则并发拉取并落盘到 `resources/material/`。
    pub(super) async fn load_material_icons_by_id(
        &self,
        items: &[(u32, Option<String>)],
    ) -> BTreeMap<u32, nuono_canvas::Image> {
        let Some(store) = &self.store else {
            return BTreeMap::new();
        };
        let mut seen = BTreeSet::new();
        let mut raw_icons = Vec::new();
        let mut missing = Vec::new();
        let mut budget = 0usize;
        const MATERIAL_ICON_BUDGET: usize = 16 * 1024 * 1024;

        for (mat_id, icon_url) in items {
            if *mat_id == 0 || !seen.insert(*mat_id) {
                continue;
            }
            let asset_key = format!("resources/material/material_{mat_id}.png");
            if let Ok(raw) = store.read(&asset_key).await
                && raw.len() <= 2 * 1024 * 1024
                && budget.saturating_add(raw.len()) <= MATERIAL_ICON_BUDGET
            {
                budget += raw.len();
                raw_icons.push((*mat_id, raw));
            } else if let Some(url) = icon_url.as_deref()
                && is_trusted_official_image_url(url)
            {
                missing.push((*mat_id, asset_key, url.to_owned()));
            }
        }

        if !missing.is_empty() {
            let permits = Arc::new(Semaphore::new(ON_DEMAND_FETCH_CONCURRENCY));
            let mut join_set = JoinSet::new();
            for (mat_id, asset_key, url) in missing {
                let store = store.clone();
                let permits = permits.clone();
                join_set.spawn(async move {
                    let Ok(_permit) = permits.acquire_owned().await else {
                        return (mat_id, None);
                    };
                    if store.fetch(&asset_key, &url).await.is_ok()
                        && let Ok(raw) = store.read(&asset_key).await
                        && raw.len() <= 2 * 1024 * 1024
                    {
                        return (mat_id, Some(raw));
                    }
                    (mat_id, None)
                });
            }
            while let Some(joined) = join_set.join_next().await {
                let Ok((mat_id, Some(raw))) = joined else {
                    continue;
                };
                if budget.saturating_add(raw.len()) > MATERIAL_ICON_BUDGET {
                    join_set.abort_all();
                    break;
                }
                budget += raw.len();
                raw_icons.push((mat_id, raw));
            }
        }
        self.decode_image_map("decode-material-icons", raw_icons)
            .await
    }
}
