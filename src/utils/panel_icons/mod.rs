//! Fixed public decorations and bounded, atomic reads of downloaded panel icons.
//! No renderer fetches URLs or derives a resource path from a player-provided URL.
mod bundled;

use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};

use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use nuono_plugin::{PluginAssets, PluginTaskScope};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::{
    catalog::Catalog,
    charinfo::model::{CharacterDetail, Skill},
};

const REVISION: &str = "ff7ce3dd5f2600865ee35e2a10f1a1088045ac3f";
const CATALOG_SHA: &str = "6f72ba0a7af522782bedf562b0c4e8d1126c42fbebd7ede1a04d88656a423063";
const SOURCE_DIGEST: &str = "ee5af397afa84e4c88b34b372dbb747abaf78508fcc0b858fc6e20bd68c69b35";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format_version: u32,
    source_revision: String,
    catalog_sha256: String,
    file_count: usize,
    counts: BTreeMap<String, usize>,
    bytes: usize,
    files: Vec<File>,
    source_files: Vec<SourceFile>,
    source_digest_sha256: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    path: String,
    kind: String,
    identity: String,
    source_path: String,
    sha256: String,
    bytes: usize,
    width: u32,
    height: u32,
    image_format: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceFile {
    path: String,
    sha256: String,
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn manifest() -> Result<Manifest> {
    ensure!(
        bundled::MANIFEST.len() <= 64 * 1024 && digest(bundled::MANIFEST) == bundled::MANIFEST_SHA,
        "面板美术清单摘要不一致"
    );
    let manifest: Manifest = serde_json::from_slice(bundled::MANIFEST)?;
    ensure!(
        manifest.format_version == 1
            && manifest.source_revision == REVISION
            && manifest.catalog_sha256 == CATALOG_SHA
            && manifest.source_digest_sha256 == SOURCE_DIGEST
            && manifest.file_count == 107
            && manifest.files.len() == 107
            && manifest.source_files.len() == 110
            && bundled::FILES.len() == 107
            && manifest.bytes == 3763257
            && manifest.counts
                == BTreeMap::from([
                    ("texture".into(), 56),
                    ("element".into(), 7),
                    ("weapon_type".into(), 5),
                    ("sonata".into(), 39)
                ]),
        "面板美术来源或数量不一致"
    );
    let mut paths = std::collections::BTreeSet::new();
    for source in &manifest.source_files {
        ensure!(
            paths.insert(&source.path)
                && source.sha256.len() == 64
                && source.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
            "面板美术来源证明无效"
        );
    }
    let mut actual = BTreeMap::<String, usize>::new();
    let mut total = 0usize;
    for (file, (name, bytes)) in manifest.files.iter().zip(bundled::FILES) {
        ensure!(
            file.path == *name
                && bytes.len() == file.bytes
                && file.bytes <= 4 * 1024 * 1024
                && digest(bytes) == file.sha256
                && file.width > 0
                && file.height > 0
                && file.width <= 4096
                && file.height <= 4096
                && matches!(file.image_format.as_str(), "png" | "webp")
                && manifest
                    .source_files
                    .iter()
                    .any(|source| source.path == file.source_path && source.sha256 == file.sha256),
            "面板美术原始字节或资源来源不一致"
        );
        *actual.entry(file.kind.clone()).or_default() += 1;
        total = total.checked_add(file.bytes).context("面板美术预算溢出")?;
    }
    ensure!(
        actual == manifest.counts && total == manifest.bytes,
        "面板美术实际总量不一致"
    );
    Ok(manifest)
}

pub(crate) struct PanelUi {
    images: BTreeMap<String, Arc<RgbaImage>>,
}
impl PanelUi {
    pub(crate) async fn load(assets: &PluginAssets, tasks: &PluginTaskScope) -> Result<Arc<Self>> {
        manifest()?;
        let mut bytes = Vec::with_capacity(107);
        for (name, default) in bundled::FILES {
            ensure!(!tasks.is_closed(), "插件已停用，面板美术初始化已取消");
            let key = format!("panel_ui/{}/{name}", bundled::MANIFEST_SHA);
            assets.install(&key, default).await?;
            bytes.push(assets.read(&key).await?);
        }
        tasks
            .render("panel-ui", move || Self::decode(&bytes))
            .await
            .map(Arc::new)
    }
    pub(crate) fn bundled() -> Result<Arc<Self>> {
        static UI: OnceLock<std::result::Result<Arc<PanelUi>, String>> = OnceLock::new();
        UI.get_or_init(|| {
            Self::decode(
                &bundled::FILES
                    .iter()
                    .map(|(_, b)| Arc::from(*b))
                    .collect::<Vec<_>>(),
            )
            .map(Arc::new)
            .map_err(|e| e.to_string())
        })
        .as_ref()
        .cloned()
        .map_err(|e| anyhow::anyhow!("内置面板美术不可用：{e}"))
    }
    fn decode(bytes: &[Arc<[u8]>]) -> Result<Self> {
        let manifest = manifest()?;
        ensure!(bytes.len() == manifest.file_count, "面板美术读取数量不一致");
        let mut images = BTreeMap::new();
        let mut retained = 0usize;
        for (file, raw) in manifest.files.into_iter().zip(bytes) {
            ensure!(
                raw.len() == file.bytes && digest(raw) == file.sha256,
                "受管面板美术与固定公开来源不一致"
            );
            let image = super::decode_image(raw)?;
            ensure!(
                image.width() == file.width && image.height() == file.height,
                "面板美术尺寸与清单不一致"
            );
            let frame = if file.kind == "texture" {
                image.thumbnail(900, 320).to_rgba8()
            } else {
                image.thumbnail(96, 96).to_rgba8()
            };
            retained = retained
                .checked_add(frame.as_raw().len())
                .context("面板美术解码预算溢出")?;
            ensure!(retained <= 48 * 1024 * 1024, "面板美术解码超过保留预算");
            ensure!(
                images
                    .insert(format!("{}/{}", file.kind, file.identity), Arc::new(frame))
                    .is_none(),
                "面板美术身份重复"
            );
        }
        Ok(Self { images })
    }
    pub(crate) fn element(&self, id: u32) -> Option<Arc<RgbaImage>> {
        self.get("element", &id.to_string())
    }
    pub(crate) fn weapon_type(&self, id: u32) -> Option<Arc<RgbaImage>> {
        self.get("weapon_type", &id.to_string())
    }
    pub(crate) fn sonata(&self, name: &str) -> Option<Arc<RgbaImage>> {
        self.get("sonata", name)
    }
    #[cfg(test)]
    pub(crate) fn first_managed_entry() -> (String, &'static [u8]) {
        let (name, bytes) = bundled::FILES[0];
        (format!("panel_ui/{}/{name}", bundled::MANIFEST_SHA), bytes)
    }
    fn get(&self, kind: &str, identity: &str) -> Option<Arc<RgbaImage>> {
        self.images.get(&format!("{kind}/{identity}")).cloned()
    }
}

/// 通过静态图鉴的 `skillTree` 定位技能图标编号；当关系库仅保存技能类型与等级时，按唯一类型回溯。
pub(crate) fn skill_tree_id(catalog: &Catalog, role: u32, skill: &Skill) -> Option<u32> {
    let trees = catalog.entry("characters", &role.to_string())?.data["skillTree"].as_object()?;
    let match_name = !skill.name.is_empty() && skill.name != skill.kind;
    let mut ids = trees.iter().filter_map(|(id, entry)| {
        let node = &entry["skill"];
        let name_ok = !match_name || node["name"].as_str() == Some(skill.name.as_str());
        (name_ok && node["type"].as_str() == Some(skill.kind.as_str()))
            .then(|| id.parse::<u32>().ok())
            .flatten()
    });
    let id = ids.next()?;
    ids.next().is_none().then_some(id)
}

/// 通过静态图鉴的 `skillTree` 提取角色的 2 个固有技能 `(节点编号, 技能名)`，按节点编号升序排列。
pub(crate) fn inherent_skill_nodes(catalog: &Catalog, role: u32) -> Vec<(u32, String)> {
    let Some(trees) = catalog
        .entry("characters", &role.to_string())
        .and_then(|entry| entry.data["skillTree"].as_object())
    else {
        return Vec::new();
    };
    let mut nodes: Vec<(u32, String)> = trees
        .iter()
        .filter_map(|(id, entry)| {
            let skill = &entry["skill"];
            if skill["type"].as_str() != Some("固有技能") {
                return None;
            }
            let id = id.parse::<u32>().ok()?;
            let name = skill["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("固有技能")
                .to_owned();
            Some((id, name))
        })
        .collect();
    nodes.sort_by_key(|(id, _)| *id);
    nodes.truncate(2);
    nodes
}

pub(crate) struct PanelIcons {
    pub(crate) ui: Arc<PanelUi>,
    images: BTreeMap<String, Arc<RgbaImage>>,
    skill_ids: BTreeMap<(String, String), u32>,
    inherent_skills: Vec<(u32, String)>,
    chain_names: BTreeMap<u32, String>,
}
impl PanelIcons {
    pub(crate) async fn prepare(
        store: Option<PluginAssets>,
        tasks: Arc<PluginTaskScope>,
        ui: Arc<PanelUi>,
        catalog: Arc<Catalog>,
        detail: &CharacterDetail,
    ) -> Result<Arc<Self>> {
        let role = detail.role.role_id;
        let mut keys = std::collections::BTreeSet::new();
        keys.insert(format!(
            "resources/weapon/weapon_{}.png",
            detail.weapon_data.weapon.weapon_id
        ));
        for chain in &detail.chain_list {
            if (1..=6).contains(&chain.order) {
                keys.insert(format!("resources/chain/{role}/{}.png", chain.order));
            }
        }
        for echo in detail
            .phantom_data
            .as_ref()
            .and_then(|e| e.equip_phantom_list.as_ref())
            .into_iter()
            .flatten()
            .flatten()
        {
            keys.insert(format!(
                "resources/echo/echo_{}.png",
                echo.phantom_prop.phantom_id
            ));
            // 同步尝试加载新合鸣套装动态缓存图标，补齐静态内嵌套装表未收录的新版本合鸣。
            if let Some(fetter_key) =
                crate::resource::cache::fetter_asset_key(&echo.fetter_detail.name)
            {
                keys.insert(fetter_key);
            }
        }
        let mut skill_ids = BTreeMap::new();
        let mut chain_names = BTreeMap::new();
        if let Some(entry) = catalog.entry("characters", &role.to_string())
            && let Some(chains) = entry.data["chains"].as_object()
        {
            for (order, node) in chains {
                if let (Ok(order), Some(name)) = (order.parse::<u32>(), node["name"].as_str()) {
                    chain_names.insert(order, name.to_owned());
                }
            }
        }
        let inherent_skills = inherent_skill_nodes(&catalog, role);
        for (id, _) in &inherent_skills {
            keys.insert(format!("resources/skill/{role}/{id}.png"));
        }
        for skill in &detail.skill_list {
            if let Some(id) = skill_tree_id(&catalog, role, &skill.skill) {
                skill_ids.insert((skill.skill.kind.clone(), skill.skill.name.clone()), id);
                keys.insert(format!("resources/skill/{role}/{id}.png"));
            }
        }
        ensure!(
            keys.len() <= 96 && detail.skill_list.len() <= 64 && detail.chain_list.len() <= 6,
            "面板图标请求超过预算"
        );
        let mut sources = Vec::new();
        let mut bytes = 0usize;
        if let Some(store) = store {
            // 原子读取宿主插件资源缓存，及时感知素材更新。
            for key in keys {
                if let Ok(raw) = store.read(&key).await
                    && raw.len() <= 4 * 1024 * 1024
                    && raw.len() <= (32 * 1024 * 1024usize).saturating_sub(bytes)
                {
                    bytes += raw.len();
                    sources.push((key, raw));
                }
            }
        }
        tasks
            .render("panel-icons", move || {
                let mut images = BTreeMap::new();
                for (key, raw) in sources {
                    if let Ok(image) = super::decode_image(&raw)
                        && image.width() <= 2048
                        && image.height() <= 2048
                    {
                        images.insert(key, Arc::new(image.thumbnail(192, 192).to_rgba8()));
                    }
                }
                Ok(Arc::new(Self {
                    ui,
                    images,
                    skill_ids,
                    inherent_skills,
                    chain_names,
                }))
            })
            .await
    }
    pub(crate) fn weapon(&self, id: u32) -> Option<Arc<RgbaImage>> {
        self.image(format!("resources/weapon/weapon_{id}.png"))
    }
    pub(crate) fn echo(&self, id: u32) -> Option<Arc<RgbaImage>> {
        self.image(format!("resources/echo/echo_{id}.png"))
    }
    pub(crate) fn chain(&self, role: u32, order: u32) -> Option<Arc<RgbaImage>> {
        self.image(format!("resources/chain/{role}/{order}.png"))
    }
    pub(crate) fn skill(&self, role: u32, skill: &Skill) -> Option<Arc<RgbaImage>> {
        let id = self
            .skill_ids
            .get(&(skill.kind.clone(), skill.name.clone()))?;
        self.image(format!("resources/skill/{role}/{id}.png"))
    }
    pub(crate) fn inherent_skill_entries(&self) -> &[(u32, String)] {
        &self.inherent_skills
    }
    pub(crate) fn inherent_skill(&self, role: u32, tree_id: u32) -> Option<Arc<RgbaImage>> {
        self.image(format!("resources/skill/{role}/{tree_id}.png"))
    }
    pub(crate) fn sonata(&self, name: &str) -> Option<Arc<RgbaImage>> {
        if let Some(key) = crate::resource::cache::fetter_asset_key(name)
            && let Some(cached) = self.images.get(&key)
        {
            return Some(cached.clone());
        }
        self.ui.sonata(name)
    }
    pub(crate) fn chain_name(&self, order: u32) -> Option<&str> {
        self.chain_names.get(&order).map(String::as_str)
    }
    fn image(&self, key: String) -> Option<Arc<RgbaImage>> {
        self.images.get(&key).cloned()
    }
}
