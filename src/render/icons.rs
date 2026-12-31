//! 根据公开游戏目录为分页图鉴规划所需图标键，只解码当前请求页涉及的图标，
//! 并将实际图标字节纳入渲染缓存摘要。
//!
//! 图标键约定：
//! - `ui:element:<0..6>`：内置 7 种官方元素徽章（`PanelUi`）；
//! - `ui:weapon:<1..5>`：内置 5 种官方武器类型徽章（`PanelUi`）；
//! - `ui:sonata:<名称>`：内置全部合鸣套装官方徽章（`PanelUi`）；
//! - `echo_or_elem:<声骸ID>:<元素ID>`：优先加载已安装的声骸头像，未安装时无缝回落内置元素徽章；
//! - `echo_or_sonata:<声骸ID>:<套装名>`：优先加载已安装的声骸头像，未安装时无缝回落内置合鸣套装徽章；
//! - `weapon_or_type:<武器ID>:<类型ID>`：优先加载已安装的武器立绘，未安装时无缝回落内置武器类型徽章；
//! - `resources/...`：受管本地资源库中的角色技能、共鸣链、武器或声骸原图。

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use anyhow::{Result, ensure};
use image::{RgbaImage, imageops};
use nuono_plugin::{PluginAssets, PluginTaskScope};
use sha2::{Digest, Sha256};

use super::document::{ReportBlock, ReportDocument};
use crate::{
    catalog::{Catalog, CatalogKind},
    graphics::panel_icons::PanelUi,
    wiki::monster::RESISTANCE_ATTRIBUTES,
};

#[derive(Default)]
pub(crate) struct DocumentIconPlan {
    pub header: Option<String>,
    pub hero_badges: Vec<String>,
    pub headings: BTreeMap<usize, String>,
    pub rows: BTreeMap<(usize, usize), String>,
    pub inline_sonatas: Vec<(String, String)>,
}

impl DocumentIconPlan {
    pub(crate) fn for_document(catalog: &Catalog, document: &ReportDocument) -> Self {
        // 怪物额外属性抗性表：为 7 大元素分区配齐官方元素徽章，并为每行怪物优先挂接对应声骸头像（缺省回落源属性徽章）
        if document.key.contains(":resistance:") {
            return Self::for_resistance(catalog, document);
        }

        let Some(suffix) = document
            .key
            .strip_prefix(&format!("{}:", catalog.version()))
        else {
            return Self::default();
        };
        let Some((view, raw_id)) = suffix.split_once(':') else {
            return Self::default();
        };
        let Ok(id) = raw_id.parse::<u32>() else {
            return Self::default();
        };

        let header = match view {
            "weapon" => catalog.entry("weapons", &id.to_string()).map(|entry| {
                if let Some(wt) = entry.data["type"].as_u64()
                    && (1..=5).contains(&wt)
                {
                    format!("weapon_or_type:{id}:{wt}")
                } else {
                    format!("resources/weapon/weapon_{id}.png")
                }
            }),
            "echo" => catalog.entry("echoes", &id.to_string()).map(|entry| {
                if let Some(first_sonata) = entry.data["group"]
                    .as_object()
                    .and_then(|groups| groups.values().find_map(|g| g["name"].as_str()))
                {
                    format!("echo_or_sonata:{id}:{first_sonata}")
                } else {
                    format!("resources/echo/echo_{id}.png")
                }
            }),
            "sonata" => catalog
                .entry_for(CatalogKind::Sonata, id)
                .map(|entry| format!("ui:sonata:{}", entry.name)),
            "echo-list" if id > 0 => catalog
                .entry_for(CatalogKind::Sonata, id)
                .map(|entry| format!("ui:sonata:{}", entry.name)),
            "weapon-list" if (1..=5).contains(&id) => Some(format!("ui:weapon:{id}")),
            _ => None,
        };

        let mut hero_badges = Vec::new();
        let role = catalog.entry("characters", &id.to_string());
        if matches!(view, "skills" | "chains")
            && let Some(entry) = role
        {
            if let Some(attr) = entry.data["attributeId"].as_u64()
                && attr <= 6
            {
                hero_badges.push(format!("ui:element:{attr}"));
            }
            if let Some(wt) = entry.data["weaponTypeId"].as_u64()
                && (1..=5).contains(&wt)
            {
                hero_badges.push(format!("ui:weapon:{wt}"));
            }
        } else if view == "weapon"
            && let Some(entry) = catalog.entry("weapons", &id.to_string())
            && let Some(wt) = entry.data["type"].as_u64()
            && (1..=5).contains(&wt)
        {
            hero_badges.push(format!("ui:weapon:{wt}"));
        }

        let mut inline_sonatas = Vec::new();
        if view == "echo"
            && let Some(entry) = catalog.entry("echoes", &id.to_string())
            && let Some(groups) = entry.data["group"].as_object()
        {
            for group in groups.values() {
                if let Some(name) = group["name"].as_str() {
                    inline_sonatas.push((name.to_owned(), format!("ui:sonata:{name}")));
                }
            }
        }

        let mut plan = Self {
            header,
            hero_badges,
            inline_sonatas,
            ..Self::default()
        };

        // 严格遵循 model.rs 中的 MAIN_SKILLS 顺序，保证同名属性加成节点一一对应真实图标编号
        let skill_order = [1u32, 12, 13, 2, 10, 14, 7, 4, 5, 3, 11, 15, 6, 9, 16, 17, 8];
        let mut skill_position = 0usize;
        for (block, value) in document.blocks.iter().enumerate() {
            match value {
                ReportBlock::Heading(title) if view == "skills" => {
                    let Some(nodes) = role.and_then(|entry| entry.data["skillTree"].as_object())
                    else {
                        continue;
                    };
                    if let Some(&skill) = skill_order.get(skill_position)
                        && nodes
                            .get(&skill.to_string())
                            .and_then(|node| node["skill"]["name"].as_str())
                            == title.rsplit_once(" · ").map(|(_, value)| value)
                    {
                        plan.headings
                            .insert(block, format!("resources/skill/{id}/{skill}.png"));
                        skill_position += 1;
                    }
                }
                ReportBlock::Heading(title) if view == "chains" => {
                    let Some(nodes) = role.and_then(|entry| entry.data["chains"].as_object())
                    else {
                        continue;
                    };
                    for (order, node) in nodes {
                        if (1..=6).contains(&order.parse::<u32>().unwrap_or(0))
                            && node["name"]
                                .as_str()
                                .is_some_and(|name| *title == format!("第{order}链 · {name}"))
                        {
                            plan.headings
                                .insert(block, format!("resources/chain/{id}/{order}.png"));
                        }
                    }
                }
                ReportBlock::Heading(title) if view == "weapon-list" => {
                    if let Some(kind) = ["长刃", "迅刀", "佩枪", "臂铠", "音感仪"]
                        .iter()
                        .position(|name| *title == *name)
                    {
                        plan.headings
                            .insert(block, format!("ui:weapon:{}", kind + 1));
                    }
                }
                ReportBlock::Heading(title) if view == "sonata-list" => {
                    if let Some((name, raw)) = title.rsplit_once(" · 组 ID ")
                        && raw
                            .parse::<u32>()
                            .ok()
                            .and_then(|id| catalog.entry_for(CatalogKind::Sonata, id))
                            .is_some_and(|entry| entry.name == name)
                    {
                        plan.headings.insert(block, format!("ui:sonata:{name}"));
                    }
                }
                ReportBlock::Table { rows, .. } if matches!(view, "weapon-list" | "echo-list") => {
                    let kind = if view == "weapon-list" {
                        "weapons"
                    } else {
                        "echoes"
                    };
                    for (row, cells) in rows.iter().enumerate() {
                        let Some(raw) = cells.first() else {
                            continue;
                        };
                        if raw.parse::<u32>().is_ok()
                            && let Some(entry) = catalog.entry(kind, raw)
                            && cells.get(1) == Some(&entry.name)
                        {
                            let key = if view == "weapon-list" {
                                if let Some(wt) = entry.data["type"].as_u64()
                                    && (1..=5).contains(&wt)
                                {
                                    format!("weapon_or_type:{raw}:{wt}")
                                } else {
                                    format!("resources/weapon/weapon_{raw}.png")
                                }
                            } else if let Some(first_sonata) = entry.data["group"]
                                .as_object()
                                .and_then(|groups| groups.values().find_map(|g| g["name"].as_str()))
                            {
                                format!("echo_or_sonata:{raw}:{first_sonata}")
                            } else {
                                format!("resources/echo/echo_{raw}.png")
                            };
                            plan.rows.insert((block, row), key);
                        }
                    }
                }
                _ => {}
            }
        }
        plan
    }

    fn for_resistance(catalog: &Catalog, document: &ReportDocument) -> Self {
        let mut plan = Self::default();
        for (block, value) in document.blocks.iter().enumerate() {
            match value {
                ReportBlock::Heading(title) => {
                    if let Some(idx) = RESISTANCE_ATTRIBUTES
                        .iter()
                        .position(|attr| *title == format!("{attr}额外抗性"))
                    {
                        plan.headings.insert(block, format!("ui:element:{idx}"));
                    }
                }
                ReportBlock::Table { rows, .. } => {
                    for (row, cells) in rows.iter().enumerate() {
                        let src_attr = cells
                            .get(3)
                            .and_then(|name| {
                                RESISTANCE_ATTRIBUTES.iter().position(|attr| attr == name)
                            })
                            .unwrap_or(0);
                        let echo_id = cells
                            .get(4)
                            .and_then(|cell| cell.split_once(" · "))
                            .and_then(|(id_str, _)| id_str.parse::<u32>().ok())
                            .filter(|id| catalog.entry_for(CatalogKind::Echo, *id).is_some());
                        let key = match echo_id {
                            Some(eid) => format!("echo_or_elem:{eid}:{src_attr}"),
                            None => format!("ui:element:{src_attr}"),
                        };
                        plan.rows.insert((block, row), key);
                    }
                }
                _ => {}
            }
        }
        plan
    }
}

#[derive(Default)]
pub(crate) struct DocumentIcons {
    images: BTreeMap<String, Arc<RgbaImage>>,
    pub digest: [u8; 32],
}

impl DocumentIcons {
    pub(crate) fn get(&self, key: &str) -> Option<&Arc<RgbaImage>> {
        self.images.get(key)
    }

    pub(crate) async fn prepare(
        store: Option<PluginAssets>,
        tasks: Arc<PluginTaskScope>,
        ui: Arc<PanelUi>,
        keys: BTreeSet<String>,
    ) -> Result<Arc<Self>> {
        ensure!(keys.len() <= 128, "单页图鉴图标超过预算");
        let mut sources = Vec::new();
        let mut images = BTreeMap::new();
        let mut total = 0usize;
        let mut digest = Sha256::new();
        for key in keys {
            digest.update(key.as_bytes());
            digest.update([0]);
            if let Some(id) = key
                .strip_prefix("ui:element:")
                .and_then(|value| value.parse().ok())
            {
                if let Some(image) = ui.element(id) {
                    digest.update(image.as_raw());
                    images.insert(key, image);
                } else {
                    digest.update(b"missing");
                }
                continue;
            }
            if let Some(name) = key.strip_prefix("ui:sonata:") {
                if let Some(image) = ui.sonata(name) {
                    digest.update(image.as_raw());
                    images.insert(key, image);
                } else if let Some(fetter_key) = crate::resource::cache::fetter_asset_key(name)
                    && let Some(raw) = match store.as_ref() {
                        Some(store) => store.read(&fetter_key).await.ok(),
                        None => None,
                    }
                    && raw.len() <= 4 * 1024 * 1024
                    && raw.len() <= (32 * 1024 * 1024usize).saturating_sub(total)
                {
                    total += raw.len();
                    digest.update(Sha256::digest(&raw));
                    sources.push((key, raw));
                } else {
                    digest.update(b"missing");
                }
                continue;
            }
            if let Some(id) = key
                .strip_prefix("ui:weapon:")
                .and_then(|value| value.parse().ok())
            {
                if let Some(image) = ui.weapon_type(id) {
                    digest.update(image.as_raw());
                    images.insert(key, image);
                } else {
                    digest.update(b"missing");
                }
                continue;
            }
            if let Some(rest) = key.strip_prefix("echo_or_elem:")
                && let Some((eid, attr)) = rest.split_once(':')
            {
                let res_key = format!("resources/echo/echo_{eid}.png");
                let raw = match store.as_ref() {
                    Some(store) => store.read(&res_key).await.ok(),
                    None => None,
                };
                if let Some(raw) = raw
                    && raw.len() <= 4 * 1024 * 1024
                    && raw.len() <= (32 * 1024 * 1024usize).saturating_sub(total)
                {
                    total += raw.len();
                    digest.update(Sha256::digest(&raw));
                    sources.push((key, raw));
                    continue;
                }
                if let Some(attr_id) = attr.parse().ok()
                    && let Some(image) = ui.element(attr_id)
                {
                    digest.update(image.as_raw());
                    images.insert(key, image);
                    continue;
                }
                digest.update(b"missing");
                continue;
            }
            if let Some(rest) = key.strip_prefix("echo_or_sonata:")
                && let Some((eid, sonata_name)) = rest.split_once(':')
            {
                let res_key = format!("resources/echo/echo_{eid}.png");
                let raw = match store.as_ref() {
                    Some(store) => store.read(&res_key).await.ok(),
                    None => None,
                };
                if let Some(raw) = raw
                    && raw.len() <= 4 * 1024 * 1024
                    && raw.len() <= (32 * 1024 * 1024usize).saturating_sub(total)
                {
                    total += raw.len();
                    digest.update(Sha256::digest(&raw));
                    sources.push((key, raw));
                    continue;
                }
                if let Some(image) = ui.sonata(sonata_name) {
                    digest.update(image.as_raw());
                    images.insert(key, image);
                    continue;
                }
                if let Some(fetter_key) = crate::resource::cache::fetter_asset_key(sonata_name)
                    && let Some(raw) = match store.as_ref() {
                        Some(store) => store.read(&fetter_key).await.ok(),
                        None => None,
                    }
                    && raw.len() <= 4 * 1024 * 1024
                    && raw.len() <= (32 * 1024 * 1024usize).saturating_sub(total)
                {
                    total += raw.len();
                    digest.update(Sha256::digest(&raw));
                    sources.push((key, raw));
                    continue;
                }
                digest.update(b"missing");
                continue;
            }
            if let Some(rest) = key.strip_prefix("weapon_or_type:")
                && let Some((wid, wt)) = rest.split_once(':')
            {
                let res_key = format!("resources/weapon/weapon_{wid}.png");
                let raw = match store.as_ref() {
                    Some(store) => store.read(&res_key).await.ok(),
                    None => None,
                };
                if let Some(raw) = raw
                    && raw.len() <= 4 * 1024 * 1024
                    && raw.len() <= (32 * 1024 * 1024usize).saturating_sub(total)
                {
                    total += raw.len();
                    digest.update(Sha256::digest(&raw));
                    sources.push((key, raw));
                    continue;
                }
                if let Some(wt_id) = wt.parse().ok()
                    && let Some(image) = ui.weapon_type(wt_id)
                {
                    digest.update(image.as_raw());
                    images.insert(key, image);
                    continue;
                }
                digest.update(b"missing");
                continue;
            }
            let raw = match store.as_ref() {
                Some(store) => store.read(&key).await.ok(),
                None => None,
            };
            match raw {
                Some(raw)
                    if raw.len() <= 4 * 1024 * 1024
                        && raw.len() <= (32 * 1024 * 1024usize).saturating_sub(total) =>
                {
                    total += raw.len();
                    digest.update(Sha256::digest(&raw));
                    sources.push((key, raw));
                }
                _ => {
                    digest.update(b"missing");
                }
            }
        }
        let digest = digest.finalize().into();
        tasks
            .render("wiki-public-icons", move || {
                for (key, raw) in sources {
                    if let Ok(image) = crate::graphics::decode_image(&raw)
                        && image.width() <= 2048
                        && image.height() <= 2048
                    {
                        images.insert(
                            key,
                            Arc::new(
                                image
                                    .resize(96, 96, imageops::FilterType::Lanczos3)
                                    .to_rgba8(),
                            ),
                        );
                    }
                }
                Ok(Arc::new(Self { images, digest }))
            })
            .await
    }
}
