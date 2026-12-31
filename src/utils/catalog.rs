//! Versioned static game metadata. Player state never lives in this asset pack.
use anyhow::{Context, Result, ensure};
use nuono_plugin::PluginContext;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{Arc, OnceLock},
};

use crate::character_aliases::names::{AliasTarget, normalize_alias};

const DATA: &[u8] = include_bytes!("../../assets/catalog/catalog.json");
const MANIFEST: &[u8] = include_bytes!("../../assets/catalog/manifest.json");

#[derive(Clone, Debug, Deserialize)]
pub struct CatalogEntry {
    pub name: String,
    pub data: Value,
}

/// Categories in the immutable game catalog. SQL aliases occupy a separate
/// runtime overlay and never alter the builtin indexes or resource identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CatalogKind {
    Character,
    Weapon,
    Echo,
    Sonata,
    Material,
}

impl CatalogKind {
    pub fn key(self) -> &'static str {
        match self {
            Self::Character => "characters",
            Self::Weapon => "weapons",
            Self::Echo => "echoes",
            Self::Sonata => "sonatas",
            Self::Material => "materials",
        }
    }

    fn aliases_key(self) -> Option<&'static str> {
        match self {
            Self::Character => Some("char"),
            Self::Weapon => Some("weapon"),
            Self::Echo => Some("echo"),
            Self::Sonata => Some("sonata"),
            Self::Material => None,
        }
    }
}

#[derive(Deserialize)]
struct Pack {
    format_version: u32,
    source_revision: String,
    entries: BTreeMap<String, BTreeMap<String, CatalogEntry>>,
    aliases: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    traveler_ids: Vec<u32>,
}

/// 外部静态目录热更新增量覆盖格式（`data/wuwann/catalog/catalog.json` 或 `overlays/*.json`）。
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogOverlay {
    #[serde(default)]
    entries: BTreeMap<String, BTreeMap<String, CatalogEntry>>,
    #[serde(default)]
    aliases: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    #[serde(default)]
    traveler_ids: Vec<u32>,
}

/// 单个外部目录覆盖文件的体积上限（16 MiB），防止误放超大文件拖垮热重载。
const MAX_OVERLAY_BYTES: usize = 16 * 1024 * 1024;
const VALID_ENTRY_KINDS: [&str; 5] = ["characters", "weapons", "echoes", "sonatas", "materials"];
const VALID_ALIAS_KINDS: [&str; 4] = ["char", "weapon", "echo", "sonata"];
#[derive(Debug, PartialEq, Eq, Deserialize)]
pub struct CatalogManifest {
    pub format_version: u32,
    pub sha256: String,
    pub source_revision: String,
    pub counts: BTreeMap<String, usize>,
}

pub struct Catalog {
    pub manifest: CatalogManifest,
    immutable: Arc<ImmutableCatalog>,
}

/// The compiled game pack is shared; SQL alias state belongs to each plugin instance.
struct ImmutableCatalog {
    entries: BTreeMap<String, BTreeMap<String, CatalogEntry>>,
    canonical_character_names: BTreeMap<String, Vec<u32>>,
    canonical_name_index: BTreeMap<String, String>,
    builtin_alias_owners: BTreeMap<String, String>,
    builtin_alias_displays: BTreeMap<String, Vec<String>>,
    traveler_ids: BTreeSet<u32>,
    category_ids: BTreeMap<CatalogKind, BTreeMap<u32, String>>,
    category_names: BTreeMap<CatalogKind, BTreeMap<String, Vec<u32>>>,
    signature_weapons: BTreeMap<u32, u32>,
}

impl Catalog {
    pub async fn load(ctx: &PluginContext) -> Result<Arc<Self>> {
        // 先安装受管只读内置目录包，再在存在外部覆盖文件时叠加 data_dir/catalog/。
        let bundled_manifest: CatalogManifest = serde_json::from_slice(MANIFEST)?;
        let data_path = format!("catalog/{}/catalog.json", bundled_manifest.sha256);
        let manifest_path = format!("catalog/{}/manifest.json", bundled_manifest.sha256);
        ctx.assets().install(&data_path, DATA).await?;
        ctx.assets().install(&manifest_path, MANIFEST).await?;
        let (data, manifest) = tokio::try_join!(
            ctx.assets().read(&data_path),
            ctx.assets().read(&manifest_path)
        )?;
        let data_dir = ctx.data_dir().to_path_buf();
        Ok(Arc::new(
            ctx.render("game-catalog", move || {
                Self::load_from_base_and_dir(&data, &manifest, Some(&data_dir))
                    .map(|(catalog, _)| catalog)
            })
            .await?,
        ))
    }

    /// 加载内置默认目录，并可选叠加 `data_dir/catalog/` 下的外部覆盖文件（返回生效覆盖文件列表）。
    pub fn load_with_dir(data_dir: Option<&Path>) -> Result<(Self, Vec<String>)> {
        Self::load_from_base_and_dir(DATA, MANIFEST, data_dir)
    }

    fn load_from_base_and_dir(
        data: &[u8],
        manifest: &[u8],
        data_dir: Option<&Path>,
    ) -> Result<(Self, Vec<String>)> {
        let overlay_files = collect_catalog_overlay_files(data_dir)?;
        if overlay_files.is_empty() {
            return Ok((Self::decode_shared(data, manifest)?, Vec::new()));
        }
        let mut manifest = Self::validate_identity(data, manifest)?;
        let mut pack: Pack = serde_json::from_slice(data).context("解析游戏静态目录失败")?;
        ensure!(
            pack.format_version == 1 && pack.source_revision == manifest.source_revision,
            "游戏目录版本与清单不一致"
        );

        let mut hasher = Sha256::new();
        hasher.update(data);
        let mut applied = Vec::with_capacity(overlay_files.len());
        for (label, path) in overlay_files {
            let bytes = std::fs::read(&path)
                .with_context(|| format!("读取外部目录覆盖文件失败: {}", path.display()))?;
            ensure!(
                bytes.len() <= MAX_OVERLAY_BYTES,
                "外部目录覆盖文件体积超过 16 MiB 上限: {}",
                path.display()
            );
            let overlay: CatalogOverlay = serde_json::from_slice(&bytes)
                .with_context(|| format!("解析外部目录覆盖文件失败: {}", path.display()))?;
            apply_catalog_overlay(&mut pack, overlay)
                .with_context(|| format!("应用外部目录覆盖失败: {}", path.display()))?;
            hasher.update(label.as_bytes());
            hasher.update(&bytes);
            applied.push(label);
        }

        for kind in VALID_ENTRY_KINDS {
            let count = pack.entries.get(kind).map_or(0, BTreeMap::len);
            manifest.counts.insert(kind.to_owned(), count);
        }
        manifest.sha256 = format!("{:x}", hasher.finalize());
        manifest.source_revision =
            format!("{}+overlay({})", manifest.source_revision, applied.len());
        pack.source_revision = manifest.source_revision.clone();

        let immutable = Arc::new(Self::decode_immutable_pack(pack, &manifest)?);
        Ok((Self::with_immutable(manifest, immutable), applied))
    }
    pub fn bundled() -> Result<Arc<Self>> {
        static CATALOG: OnceLock<Arc<Catalog>> = OnceLock::new();
        if let Some(catalog) = CATALOG.get() {
            return Ok(catalog.clone());
        }
        // The large immutable body is initialized once even when load() races this path.
        let catalog = Arc::new(Self::decode_shared(DATA, MANIFEST)?);
        let _ = CATALOG.set(catalog.clone());
        Ok(CATALOG.get().cloned().unwrap_or(catalog))
    }
    #[cfg(test)]
    pub(crate) fn isolated_bundled_for_test() -> Result<Self> {
        Self::decode_shared(DATA, MANIFEST)
    }
    pub fn version(&self) -> &str {
        &self.manifest.sha256
    }
    pub fn entry(&self, kind: &str, id: &str) -> Option<&CatalogEntry> {
        self.immutable.entries.get(kind)?.get(id)
    }
    pub fn entry_for(&self, kind: CatalogKind, id: u32) -> Option<&CatalogEntry> {
        let key = self.immutable.category_ids.get(&kind)?.get(&id)?;
        self.entry(kind.key(), key)
    }

    /// Numeric order is explicit: source JSON keys are lexically sorted and
    /// sonatas retain their original Chinese filenames.
    pub fn iter_entries(&self, kind: CatalogKind) -> Vec<(u32, &CatalogEntry)> {
        self.immutable
            .category_ids
            .get(&kind)
            .into_iter()
            .flat_map(|ids| ids.iter())
            .filter_map(|(id, key)| self.entry(kind.key(), key).map(|entry| (*id, entry)))
            .collect()
    }

    pub fn resolve_entry(&self, kind: CatalogKind, query: &str) -> Result<Vec<u32>> {
        let key = normalize_alias(query);
        ensure!(!key.is_empty(), "目录查询不能为空");
        if let Ok(id) = key.parse::<u32>() {
            ensure!(
                id > 0 && self.entry_for(kind, id).is_some(),
                "该分类没有已知目录 ID"
            );
            return Ok(vec![id]);
        }
        if let Some(ids) = self
            .immutable
            .category_names
            .get(&kind)
            .and_then(|names| names.get(&key))
            .cloned()
        {
            return Ok(ids);
        }
        anyhow::bail!("未找到该分类的标准名或内置别名")
    }

    /// 返回全部匹配候选，不静默挑选第一条。
    pub fn search_entries(&self, kind: CatalogKind, query: &str) -> Vec<u32> {
        let key = normalize_alias(query);
        if key.is_empty() {
            return Vec::new();
        }
        let matches: BTreeSet<u32> = self
            .immutable
            .category_names
            .get(&kind)
            .into_iter()
            .flat_map(|names| names.iter())
            .filter(|(name, _)| name.contains(&key))
            .flat_map(|(_, ids)| ids.iter().copied())
            .collect();
        matches.into_iter().collect()
    }

    pub fn signature_weapon(&self, character_ids: &[u32]) -> Result<u32> {
        ensure!(!character_ids.is_empty(), "专武查询需要明确角色");
        let mut weapons = BTreeSet::new();
        for id in character_ids {
            let weapon = self
                .immutable
                .signature_weapons
                .get(id)
                .ok_or_else(|| anyhow::anyhow!("候选角色没有明确的静态专武映射"))?;
            weapons.insert(*weapon);
        }
        ensure!(weapons.len() == 1, "候选角色的专武映射存在歧义");
        weapons
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("专武映射为空"))
    }
    pub fn is_traveler(&self, id: u32) -> bool {
        self.immutable.traveler_ids.contains(&id)
    }
    pub fn resolve_character(&self, query: &str) -> Result<Vec<u32>> {
        let query = normalize_alias(query);
        if let Ok(id) = query.parse::<u32>() {
            // New API characters can be refreshed by ID before the next resource pack.
            ensure!(id > 0, "角色 ID 必须大于 0");
            return Ok(vec![id]);
        }
        let target = self
            .builtin_alias_owner(&query)
            .ok_or_else(|| anyhow::anyhow!("未找到角色“{query}”，可使用库街区角色 ID"))?;
        self.resolve_alias_target(&target)
    }

    /// Resolve the immutable catalog target used when creating a custom alias.
    /// Numeric targets must be bundled even though live API queries can use new IDs.
    pub fn alias_target(&self, query: &str) -> Result<AliasTarget> {
        let key = normalize_alias(query);
        if let Ok(id) = key.parse::<u32>() {
            let target = AliasTarget::CharacterId(id);
            self.resolve_alias_target(&target)?;
            return Ok(target);
        }
        self.builtin_alias_owner(&key)
            .ok_or_else(|| anyhow::anyhow!("未找到角色“{query}”"))
    }

    /// Match only a standard name. Legacy import dictionary keys cannot be aliases.
    pub fn canonical_alias_target(&self, query: &str) -> Result<AliasTarget> {
        self.immutable
            .canonical_name_index
            .get(&normalize_alias(query))
            .cloned()
            .map(AliasTarget::CanonicalName)
            .ok_or_else(|| anyhow::anyhow!("未找到标准角色名“{query}”"))
    }

    pub fn resolve_alias_target(&self, target: &AliasTarget) -> Result<Vec<u32>> {
        match target {
            AliasTarget::CanonicalName(name) => self
                .immutable
                .canonical_character_names
                .get(name)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("别名目标不是静态目录的标准角色名")),
            AliasTarget::CharacterId(id) => {
                ensure!(
                    *id > 0 && self.entry("characters", &id.to_string()).is_some(),
                    "别名目标角色 ID 不在静态目录中"
                );
                Ok(vec![*id])
            }
        }
    }

    /// Return stable original display spellings, rather than normalized keys.
    pub fn builtin_aliases(&self, target: &AliasTarget) -> Result<Vec<String>> {
        self.resolve_alias_target(target)?;
        let name = match target {
            AliasTarget::CanonicalName(name) => name,
            AliasTarget::CharacterId(id) => {
                &self
                    .entry("characters", &id.to_string())
                    .ok_or_else(|| anyhow::anyhow!("别名目标角色 ID 不在静态目录中"))?
                    .name
            }
        };
        Ok(self
            .immutable
            .builtin_alias_displays
            .get(name)
            .cloned()
            .unwrap_or_default())
    }

    pub fn builtin_alias_owner(&self, alias: &str) -> Option<AliasTarget> {
        self.immutable
            .builtin_alias_owners
            .get(&normalize_alias(alias))
            .cloned()
            .map(AliasTarget::CanonicalName)
    }
    fn validate_identity(data: &[u8], manifest: &[u8]) -> Result<CatalogManifest> {
        let manifest: CatalogManifest =
            serde_json::from_slice(manifest).context("解析素材清单失败")?;
        ensure!(manifest.format_version == 1, "不支持的素材清单版本");
        ensure!(
            format!("{:x}", Sha256::digest(data)) == manifest.sha256,
            "素材目录与清单校验值不一致"
        );
        Ok(manifest)
    }

    fn with_immutable(manifest: CatalogManifest, immutable: Arc<ImmutableCatalog>) -> Self {
        Self {
            manifest,
            immutable,
        }
    }

    /// Validate every managed read before sharing its immutable body. A warm cache
    /// cannot mask a changed checksum, manifest counts, or source revision.
    fn decode_shared(data: &[u8], manifest: &[u8]) -> Result<Self> {
        let manifest = Self::validate_identity(data, manifest)?;
        let compiled: CatalogManifest = serde_json::from_slice(MANIFEST)?;
        if manifest != compiled || data != DATA {
            // Noncompiled candidates still go through all structural validation;
            // they must not replace or expand the process-wide compiled-pack cache.
            let immutable = Arc::new(Self::decode_immutable(data, &manifest)?);
            return Ok(Self::with_immutable(manifest, immutable));
        }
        static IMMUTABLE: OnceLock<std::result::Result<Arc<ImmutableCatalog>, String>> =
            OnceLock::new();
        let immutable = IMMUTABLE
            .get_or_init(|| {
                Self::decode_immutable(data, &manifest)
                    .map(Arc::new)
                    .map_err(|error| format!("{error:#}"))
            })
            .as_ref()
            .cloned()
            .map_err(|error| anyhow::anyhow!("游戏静态目录不可用：{error}"))?;
        Ok(Self::with_immutable(manifest, immutable))
    }

    #[cfg(test)]
    fn decode(data: &[u8], manifest: &[u8]) -> Result<Self> {
        let manifest = Self::validate_identity(data, manifest)?;
        let immutable = Arc::new(Self::decode_immutable(data, &manifest)?);
        Ok(Self::with_immutable(manifest, immutable))
    }

    fn decode_immutable(data: &[u8], manifest: &CatalogManifest) -> Result<ImmutableCatalog> {
        let pack: Pack = serde_json::from_slice(data).context("解析游戏静态目录失败")?;
        Self::decode_immutable_pack(pack, manifest)
    }

    fn decode_immutable_pack(pack: Pack, manifest: &CatalogManifest) -> Result<ImmutableCatalog> {
        ensure!(
            pack.format_version == 1 && pack.source_revision == manifest.source_revision,
            "游戏目录版本与清单不一致"
        );
        for kind in ["characters", "weapons", "echoes", "sonatas", "materials"] {
            let count = manifest
                .counts
                .get(kind)
                .ok_or_else(|| anyhow::anyhow!("素材清单缺少分类：{kind}"))?;
            ensure!(
                pack.entries
                    .get(kind)
                    .is_some_and(|entries| entries.len() == *count),
                "游戏目录数量与清单不一致：{kind}"
            )
        }
        let mut canonical_character_names: BTreeMap<String, Vec<u32>> = BTreeMap::new();
        let mut canonical_name_index = BTreeMap::new();
        let mut builtin_alias_owners = BTreeMap::new();
        let mut builtin_alias_displays: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let characters = pack
            .entries
            .get("characters")
            .ok_or_else(|| anyhow::anyhow!("游戏目录缺少角色"))?;
        for (key, entry) in characters {
            let id = key.parse::<u32>().context("静态角色 ID 无效")?;
            ensure!(id > 0 && !entry.name.trim().is_empty(), "静态角色信息无效");
            let key = normalize_alias(&entry.name);
            ensure!(!key.is_empty(), "静态角色标准名规范化后为空");
            ensure!(
                canonical_name_index
                    .insert(key.clone(), entry.name.clone())
                    .is_none_or(|previous| previous == entry.name),
                "静态角色标准名规范化后存在歧义"
            );
            canonical_character_names
                .entry(entry.name.clone())
                .or_default()
                .push(id);
            builtin_alias_owners.insert(key, entry.name.clone());
            builtin_alias_displays
                .entry(entry.name.clone())
                .or_default()
                .insert(entry.name.clone());
        }
        if let Some(aliases) = pack.aliases.get("char") {
            for (name, aliases) in aliases {
                let canonical = canonical_name_index
                    .get(&normalize_alias(name))
                    .ok_or_else(|| anyhow::anyhow!("静态角色别名缺少标准名目标"))?;
                for alias in aliases {
                    let key = normalize_alias(alias);
                    ensure!(!key.is_empty(), "静态角色别名规范化后为空");
                    ensure!(
                        builtin_alias_owners
                            .insert(key, canonical.clone())
                            .is_none_or(|previous| previous == *canonical),
                        "静态角色别名指向不同标准名，存在歧义"
                    );
                    builtin_alias_displays
                        .entry(canonical.clone())
                        .or_default()
                        .insert(alias.clone());
                }
            }
        }
        for ids in canonical_character_names.values_mut() {
            ids.sort_unstable();
            ids.dedup();
        }
        let (category_ids, category_names) = category_indexes(&pack)?;
        let mut signature_weapons = BTreeMap::new();
        if let Some(weapon_aliases) = pack.aliases.get("weapon") {
            for (name, aliases) in weapon_aliases {
                let Some(weapon_ids) = category_names
                    .get(&CatalogKind::Weapon)
                    .and_then(|names| names.get(&normalize_alias(name)))
                else {
                    // The source's obsolete 长刃·测壹源能 alias group has no
                    // canonical target. It must not become an inferred redirect.
                    continue;
                };
                ensure!(weapon_ids.len() == 1, "专武目标有多个目录 ID");
                for alias in aliases {
                    let Some(prefix) = normalize_alias(alias)
                        .strip_suffix("专武")
                        .map(str::to_owned)
                    else {
                        continue;
                    };
                    let Some(character_name) = builtin_alias_owners.get(&prefix) else {
                        // Full 主角专武/阿漂专武 are explicit weapon tokens,
                        // never a generic traveler-to-weapon inference.
                        ensure!(
                            matches!(prefix.as_str(), "主角" | "阿漂"),
                            "专武别名前缀缺少明确角色目标"
                        );
                        continue;
                    };
                    for character_id in &canonical_character_names[character_name] {
                        ensure!(
                            signature_weapons
                                .insert(*character_id, weapon_ids[0])
                                .is_none_or(|previous| previous == weapon_ids[0]),
                            "角色静态专武映射存在冲突"
                        );
                    }
                }
            }
        }
        Ok(ImmutableCatalog {
            entries: pack.entries,
            canonical_character_names,
            canonical_name_index,
            builtin_alias_owners,
            builtin_alias_displays: builtin_alias_displays
                .into_iter()
                .map(|(name, aliases)| (name, aliases.into_iter().collect()))
                .collect(),
            traveler_ids: pack.traveler_ids.into_iter().collect(),
            category_ids,
            category_names,
            signature_weapons,
        })
    }
}

/// 收集 `data_dir/catalog/` 下存在的外部覆盖文件（按固定顺序：`catalog.json`，其后 `overlays/*.json`）。
fn collect_catalog_overlay_files(
    data_dir: Option<&Path>,
) -> Result<Vec<(String, std::path::PathBuf)>> {
    let Some(root) = data_dir else {
        return Ok(Vec::new());
    };
    let catalog_dir = root.join("catalog");
    if !catalog_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    let main_file = catalog_dir.join("catalog.json");
    if main_file.is_file() {
        files.push(("catalog/catalog.json".to_owned(), main_file));
    }
    let overlays_dir = catalog_dir.join("overlays");
    if overlays_dir.is_dir() {
        let mut entries: Vec<_> = std::fs::read_dir(&overlays_dir)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|ext| ext == "json"))
            .collect();
        entries.sort();
        for path in entries {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("overlay.json");
            files.push((format!("catalog/overlays/{name}"), path));
        }
    }
    Ok(files)
}

/// 将单份外部目录覆盖增量合并到目录包中：条目按 ID 覆盖，别名按目标名追加去重。
fn apply_catalog_overlay(pack: &mut Pack, overlay: CatalogOverlay) -> Result<()> {
    for (kind, entries) in overlay.entries {
        ensure!(
            VALID_ENTRY_KINDS.contains(&kind.as_str()),
            "外部目录覆盖包含未知分类：{kind}"
        );
        pack.entries.entry(kind).or_default().extend(entries);
    }
    for (kind, groups) in overlay.aliases {
        ensure!(
            VALID_ALIAS_KINDS.contains(&kind.as_str()),
            "外部目录覆盖包含未知别名分类：{kind}"
        );
        let target_group = pack.aliases.entry(kind).or_default();
        for (name, aliases) in groups {
            let existing = target_group.entry(name).or_default();
            for alias in aliases {
                if !existing.contains(&alias) {
                    existing.push(alias);
                }
            }
        }
    }
    for id in overlay.traveler_ids {
        ensure!(id > 0, "外部目录覆盖包含无效漂泊者 ID");
        if !pack.traveler_ids.contains(&id) {
            pack.traveler_ids.push(id);
        }
    }
    Ok(())
}

type CategoryIds = BTreeMap<CatalogKind, BTreeMap<u32, String>>;
type CategoryNames = BTreeMap<CatalogKind, BTreeMap<String, Vec<u32>>>;

fn category_indexes(pack: &Pack) -> Result<(CategoryIds, CategoryNames)> {
    let mut sonata_ids: BTreeMap<String, u32> = BTreeMap::new();
    let mut sonata_names = BTreeMap::new();
    for echo in pack.entries["echoes"].values() {
        let groups = echo.data["group"]
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("声骸合鸣关系无效"))?;
        for (id, group) in groups {
            let id = id.parse::<u32>().context("声骸合鸣 ID 无效")?;
            let name = group["name"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("声骸合鸣名称无效"))?;
            ensure!(
                id > 0 && pack.entries["sonatas"].contains_key(name),
                "声骸引用未知合鸣套装"
            );
            ensure!(
                sonata_ids
                    .insert(name.to_owned(), id)
                    .is_none_or(|previous| previous == id),
                "合鸣套装对应不同组 ID"
            );
            ensure!(
                sonata_names
                    .insert(id, name.to_owned())
                    .is_none_or(|previous| previous == name),
                "合鸣组 ID 对应不同套装"
            );
        }
    }
    let mut category_ids = BTreeMap::new();
    let mut category_names = BTreeMap::new();
    for kind in [
        CatalogKind::Character,
        CatalogKind::Weapon,
        CatalogKind::Echo,
        CatalogKind::Sonata,
        CatalogKind::Material,
    ] {
        let mut ids = BTreeMap::new();
        let mut names: BTreeMap<String, Vec<u32>> = BTreeMap::new();
        for (key, entry) in &pack.entries[kind.key()] {
            let id = if kind == CatalogKind::Sonata {
                *sonata_ids
                    .get(key)
                    .ok_or_else(|| anyhow::anyhow!("套装缺少明确的声骸合鸣组 ID"))?
            } else {
                key.parse::<u32>().context("静态目录 ID 无效")?
            };
            ensure!(
                id > 0 && !normalize_alias(&entry.name).is_empty(),
                "静态目录信息无效"
            );
            ensure!(ids.insert(id, key.clone()).is_none(), "静态目录 ID 重复");
            names
                .entry(normalize_alias(&entry.name))
                .or_default()
                .push(id);
        }
        for values in names.values_mut() {
            values.sort_unstable();
            values.dedup();
        }
        if let Some(aliases_key) = kind.aliases_key()
            && let Some(groups) = pack.aliases.get(aliases_key)
        {
            for (name, aliases) in groups {
                let target = if kind == CatalogKind::Echo && name == "天演溯心" {
                    // Versioned compatibility: original id2name maps 6000225 to
                    // 天演溯心, while this pack's detail uses 共鸣回响·天演溯心.
                    ensure!(
                        pack.entries["echoes"]
                            .get("6000225")
                            .is_some_and(|entry| entry.name == "共鸣回响·天演溯心"),
                        "旧声骸名称兼容目标不一致"
                    );
                    vec![6000225]
                } else if let Some(target) = names.get(&normalize_alias(name)) {
                    target.clone()
                } else {
                    ensure!(
                        kind == CatalogKind::Weapon && name == "长刃·测壹源能",
                        "静态分类别名缺少标准名目标"
                    );
                    continue;
                };
                for alias in std::iter::once(name).chain(aliases.iter()) {
                    let key = normalize_alias(alias);
                    ensure!(!key.is_empty(), "静态分类别名为空");
                    ensure!(
                        names
                            .insert(key, target.clone())
                            .is_none_or(|previous| previous == target),
                        "静态分类别名指向不同目标"
                    );
                }
            }
        }
        category_ids.insert(kind, ids);
        category_names.insert(kind, names);
    }
    Ok((category_ids, category_names))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_pack_reuses_immutable_catalog_across_instances() {
        let first = Catalog::decode_shared(DATA, MANIFEST).unwrap();
        let second = Catalog::isolated_bundled_for_test().unwrap();
        let bundled = Catalog::bundled().unwrap();
        assert!(Arc::ptr_eq(&first.immutable, &second.immutable));
        assert!(Arc::ptr_eq(&first.immutable, &bundled.immutable));
    }

    #[test]
    fn concurrent_catalog_instances_reuse_the_compiled_pack() {
        let barrier = Arc::new(std::sync::Barrier::new(4));
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    Catalog::decode_shared(DATA, MANIFEST).unwrap()
                })
            })
            .collect();
        let catalogs: Vec<_> = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect();
        for catalog in &catalogs[1..] {
            assert!(Arc::ptr_eq(&catalogs[0].immutable, &catalog.immutable));
            assert!(std::ptr::eq(
                catalogs[0].entry("characters", "1102").unwrap(),
                catalog.entry("characters", "1102").unwrap(),
            ));
        }
    }

    #[test]
    fn shared_pack_cache_does_not_skip_managed_content_validation() {
        let cached = Catalog::decode_shared(DATA, MANIFEST).unwrap();
        let mut damaged_data = DATA.to_vec();
        damaged_data[0] ^= 1;
        assert!(Catalog::decode_shared(&damaged_data, MANIFEST).is_err());
        let mut manifest: Value = serde_json::from_slice(MANIFEST).unwrap();
        manifest["counts"]["characters"] = 0.into();
        assert!(Catalog::decode_shared(DATA, &serde_json::to_vec(&manifest).unwrap()).is_err());
        let mut manifest: Value = serde_json::from_slice(MANIFEST).unwrap();
        manifest["source_revision"] = "changed".into();
        assert!(Catalog::decode_shared(DATA, &serde_json::to_vec(&manifest).unwrap()).is_err());
        let unchanged = Catalog::decode_shared(DATA, MANIFEST).unwrap();
        assert!(Arc::ptr_eq(&cached.immutable, &unchanged.immutable));
    }

    fn decode_modified_pack(mutator: impl FnOnce(&mut Value)) -> Result<Catalog> {
        let mut pack: Value = serde_json::from_slice(DATA).unwrap();
        mutator(&mut pack);
        let data = serde_json::to_vec(&pack).unwrap();
        let mut manifest: Value = serde_json::from_slice(MANIFEST).unwrap();
        manifest["sha256"] = format!("{:x}", Sha256::digest(&data)).into();
        Catalog::decode(&data, &serde_json::to_vec(&manifest).unwrap())
    }

    #[test]
    fn category_alias_collisions_and_missing_targets_are_rejected_before_publication() {
        assert!(
            decode_modified_pack(|pack| {
                pack["aliases"]["weapon"]["万物持存的注释"] = serde_json::json!(["血誓盟约"]);
            })
            .is_err()
        );
        assert!(
            decode_modified_pack(|pack| {
                pack["aliases"]["echo"]["不熄猎手"] = serde_json::json!(["天演溯心"]);
            })
            .is_err()
        );
        assert!(
            decode_modified_pack(|pack| {
                pack["aliases"]["sonata"]["不存在的套装"] = serde_json::json!(["测试"]);
            })
            .is_err()
        );
        assert!(
            decode_modified_pack(|pack| {
                pack["aliases"]["weapon"]["没有来源证明的旧名"] = serde_json::json!(["测试"]);
            })
            .is_err()
        );
    }

    #[test]
    fn sonata_group_and_legacy_echo_identity_mismatches_are_rejected() {
        assert!(
            decode_modified_pack(|pack| {
                pack["entries"]["echoes"]["390070051"]["data"]["group"]["3"]["name"] =
                    "凝夜白霜".into();
            })
            .is_err()
        );
        assert!(
            decode_modified_pack(|pack| {
                pack["entries"]["echoes"]["6000225"]["name"] = "另一个声骸".into();
            })
            .is_err()
        );
    }
    #[test]
    fn invalid_manifest_and_content_are_rejected_before_catalog_publication() {
        let mut manifest: Value = serde_json::from_slice(MANIFEST).unwrap();
        manifest["counts"]["characters"] = 0.into();
        assert!(Catalog::decode(DATA, &serde_json::to_vec(&manifest).unwrap()).is_err());
        let mut manifest: Value = serde_json::from_slice(MANIFEST).unwrap();
        manifest["sha256"] = "wrong".into();
        assert!(Catalog::decode(DATA, &serde_json::to_vec(&manifest).unwrap()).is_err());
        assert!(Catalog::decode(b"{}", MANIFEST).is_err());
    }

    #[test]
    fn alias_targets_distinguish_standard_name_candidates_from_explicit_ids() {
        let catalog = Catalog::bundled().unwrap();
        let canonical = catalog.alias_target(" 光 · 主 ").unwrap();
        assert_eq!(canonical, AliasTarget::CanonicalName("漂泊者·衍射".into()));
        assert_eq!(
            catalog.resolve_alias_target(&canonical).unwrap(),
            vec![1501, 1502]
        );
        let explicit = catalog.alias_target("1501").unwrap();
        assert_eq!(explicit, AliasTarget::CharacterId(1501));
        assert_eq!(catalog.resolve_alias_target(&explicit).unwrap(), vec![1501]);
        assert_eq!(
            catalog.builtin_aliases(&canonical).unwrap(),
            catalog.builtin_aliases(&explicit).unwrap()
        );
        assert!(catalog.alias_target("999999").is_err());
        assert!(catalog.alias_target("0").is_err());
        assert_eq!(catalog.resolve_character("999999").unwrap(), vec![999999]);
    }

    #[test]
    fn canonical_targets_and_builtin_display_names_are_stable_and_validated() {
        let catalog = Catalog::bundled().unwrap();
        assert_eq!(
            catalog.canonical_alias_target("陆 赫斯").unwrap(),
            AliasTarget::CanonicalName("陆·赫斯".into())
        );
        assert!(catalog.canonical_alias_target("陆医生").is_err());
        assert!(catalog.canonical_alias_target("1510").is_err());
        assert!(
            catalog
                .resolve_alias_target(&AliasTarget::CanonicalName("陆赫斯".into()))
                .is_err()
        );
        assert!(
            catalog
                .resolve_alias_target(&AliasTarget::CanonicalName("校医".into()))
                .is_err()
        );
        let target = catalog.alias_target("AM S").unwrap();
        assert_eq!(target, AliasTarget::CanonicalName("爱弥斯".into()));
        assert_eq!(
            catalog.resolve_character("\u{1c} A M S ·").unwrap(),
            vec![1210]
        );
        let aliases = catalog.builtin_aliases(&target).unwrap();
        assert!(aliases.contains(&"爱弥斯".to_owned()));
        assert!(aliases.contains(&"ams".to_owned()));
        assert!(aliases.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(catalog.builtin_alias_owner(" A M S · "), Some(target));
        assert!(catalog.builtin_alias_owner("不存在的别名").is_none());
    }

    fn decode_test_pack(pack: Value) -> Result<Catalog> {
        let data = serde_json::to_vec(&pack).unwrap();
        let mut manifest: Value = serde_json::from_slice(MANIFEST).unwrap();
        manifest["sha256"] = format!("{:x}", Sha256::digest(&data)).into();
        Catalog::decode(&data, &serde_json::to_vec(&manifest).unwrap())
    }

    #[test]
    fn immutable_catalog_applies_full_casefold_to_aliases() {
        let mut pack: Value = serde_json::from_slice(DATA).unwrap();
        pack["aliases"]["char"]["今汐"]
            .as_array_mut()
            .unwrap()
            .push("Straße".into());
        let catalog = decode_test_pack(pack).unwrap();
        assert_eq!(
            catalog.resolve_character(" STRA SSE · ").unwrap(),
            vec![1304]
        );
        assert_eq!(
            catalog.alias_target("STRAẞE").unwrap(),
            AliasTarget::CanonicalName("今汐".into())
        );
    }

    #[test]
    fn ambiguous_builtin_keys_are_rejected_before_catalog_publication() {
        let mut pack: Value = serde_json::from_slice(DATA).unwrap();
        pack["entries"]["characters"]["1102"]["name"] = "Straße".into();
        pack["entries"]["characters"]["1103"]["name"] = "STRASSE".into();
        assert!(decode_test_pack(pack).is_err());
        let mut pack: Value = serde_json::from_slice(DATA).unwrap();
        pack["aliases"]["char"]["今汐"]
            .as_array_mut()
            .unwrap()
            .push("维 神 ·".into());
        assert!(decode_test_pack(pack).is_err());
        let mut pack: Value = serde_json::from_slice(DATA).unwrap();
        pack["aliases"]["char"]["今汐"]
            .as_array_mut()
            .unwrap()
            .push(" · ".into());
        assert!(decode_test_pack(pack).is_err());
    }

    #[test]
    fn catalog_overlay_adds_new_character_and_appends_aliases_with_validation() {
        let root = std::env::temp_dir().join(format!("wuwann-cat-ov-{}", uuid::Uuid::new_v4()));
        let overlays = root.join("catalog").join("overlays");
        std::fs::create_dir_all(&overlays).unwrap();

        let base = Catalog::bundled().unwrap();
        let template_char = base
            .entry_for(CatalogKind::Character, 1102)
            .unwrap()
            .clone();
        let mut new_data = template_char.data.clone();
        new_data["name"] = serde_json::json!("测试新共鸣者");

        std::fs::write(
            overlays.join("9999.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "entries": {
                    "characters": {
                        "9999": {
                            "name": "测试新共鸣者",
                            "data": new_data
                        }
                    }
                },
                "aliases": {
                    "char": {
                        "测试新共鸣者": ["新测角色"],
                        "散华": ["散华热更别名"]
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let (loaded, applied) = Catalog::load_with_dir(Some(&root)).unwrap();
        assert_eq!(applied, vec!["catalog/overlays/9999.json"]);
        assert_eq!(
            loaded.manifest.counts["characters"],
            base.manifest.counts["characters"] + 1
        );
        assert_ne!(loaded.version(), base.version());
        assert_eq!(loaded.resolve_character("新测角色").unwrap(), vec![9999]);
        assert_eq!(
            loaded.resolve_character("散华热更别名").unwrap(),
            vec![1102]
        );
        assert_eq!(loaded.resolve_character("散华").unwrap(), vec![1102]);

        // 未知分类或冲突别名应被严格拦截
        std::fs::write(
            overlays.join("bad.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "entries": { "unknown_kind": {} }
            }))
            .unwrap(),
        )
        .unwrap();
        assert!(Catalog::load_with_dir(Some(&root)).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }
}
