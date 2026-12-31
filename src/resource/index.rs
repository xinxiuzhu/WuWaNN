use std::collections::BTreeSet;

use anyhow::{Result, ensure};
use serde::Deserialize;

use crate::catalog::{Catalog, CatalogKind};

/// 渲染全套卡片真正依赖的核心 7 类素材（约 23 MiB），插件启动时默认优先高速补齐。
pub(super) const CORE_FAMILIES: [&str; 7] = [
    "waves_avatar",
    "waves_weapon",
    "role_pile",
    "role_detail",
    "phantom",
    "monster",
    "material",
];

/// 公开静态素材仓包含的全部 11 类目录（含体积较大的攻略长图、分享底图与皮肤）。
pub(super) const FAMILIES: [&str; 11] = [
    "waves_avatar",
    "waves_circle_avatar",
    "waves_weapon",
    "role_pile",
    "role_detail",
    "share",
    "phantom",
    "monster",
    "material",
    "guide",
    "skin",
];
pub(super) const MAX_FILES: usize = 32_000;
pub(super) const MAX_FILE_BYTES: usize = 32 * 1024 * 1024;
pub(super) const MAX_TOTAL_BYTES: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Deserialize)]
pub(super) struct TopIndex {
    pub directories: Vec<String>,
    #[serde(default)]
    pub last_updated: Option<String>,
}
impl TopIndex {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.directories.len() <= 256, "资源目录索引超过预算");
        let mut unique = BTreeSet::new();
        for name in &self.directories {
            ensure!(
                safe_component(name) && unique.insert(name),
                "资源目录索引包含无效或重复名称"
            );
        }
        ensure!(
            self.last_updated
                .as_ref()
                .is_none_or(|s| s.len() <= 128 && !s.chars().any(char::is_control)),
            "资源索引时间无效"
        );
        Ok(())
    }
}

#[derive(Deserialize)]
struct DirectoryIndex {
    files: Vec<SourceFile>,
}
#[derive(Deserialize)]
struct SourceFile {
    name: String,
    path: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    sha256: Option<String>,
}
#[derive(Clone)]
pub(super) struct ResourceFile {
    pub source_path: String,
    pub keys: Vec<String>,
    pub size: usize,
    pub publisher_sha256: Option<String>,
}

pub(super) fn parse_directory(
    bytes: &[u8],
    family: &str,
    catalog: &Catalog,
) -> Result<(Vec<ResourceFile>, usize)> {
    ensure!(FAMILIES.contains(&family), "未知资源目录");
    let directory: DirectoryIndex = serde_json::from_slice(bytes)?;
    ensure!(directory.files.len() <= MAX_FILES, "资源文件索引超过预算");
    let mut paths = BTreeSet::new();
    let mut keys = BTreeSet::new();
    let mut files = Vec::new();
    let mut unsupported = 0;
    for file in directory.files {
        ensure!(safe_component(&file.name), "资源文件名称无效");
        ensure!(
            safe_path(&file.path) && paths.insert(file.path.clone()),
            "资源文件路径无效或重复"
        );
        let relative = file
            .path
            .strip_prefix(&format!("{family}/"))
            .ok_or_else(|| anyhow::anyhow!("资源文件不属于声明目录"))?;
        ensure!(
            relative.rsplit('/').next() == Some(file.name.as_str()),
            "资源文件名与路径不一致"
        );
        let extension = file
            .name
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if !["png", "jpg", "jpeg", "webp", "gif"].contains(&extension.as_str()) {
            unsupported += 1;
            continue;
        }
        ensure!(
            (1..=MAX_FILE_BYTES as u64).contains(&file.size),
            "资源图片大小缺失或超过预算"
        );
        let publisher_sha256 = file.sha256.map(|s| s.to_ascii_lowercase());
        ensure!(
            publisher_sha256.as_ref().is_none_or(|s| valid_digest(s)),
            "资源文件摘要无效"
        );
        let target_keys = resource_keys(family, relative, catalog);
        ensure!(
            target_keys.len() <= 20
                && target_keys
                    .iter()
                    .all(|key| safe_path(key) && keys.insert(key.clone())),
            "资源目标路径重复或无效"
        );
        files.push(ResourceFile {
            source_path: file.path,
            keys: target_keys,
            size: file.size as usize,
            publisher_sha256,
        });
    }
    Ok((files, unsupported))
}

fn resource_keys(family: &str, relative: &str, catalog: &Catalog) -> Vec<String> {
    let numeric = |prefix: &str| {
        relative
            .strip_prefix(prefix)
            .and_then(|s| s.strip_suffix(".png"))
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|id| *id > 0)
    };
    match family {
        "waves_avatar" => {
            if let Some(id) = numeric("role_head_") {
                return vec![format!("resources/avatar/avatar_{id}.png")];
            }
        }
        "waves_weapon" => {
            if let Some(id) = numeric("weapon_") {
                return vec![format!("resources/weapon/weapon_{id}.png")];
            }
        }
        "role_pile" => {
            if let Some(id) = numeric("role_pile_") {
                return vec![format!("resources/role_pile/role_pile_{id}.png")];
            }
        }
        "phantom" => {
            if let Some(id) = numeric("phantom_") {
                return vec![format!("resources/echo/echo_{id}.png")];
            }
        }
        "material" => {
            if let Some(id) = numeric("material_") {
                return vec![format!("resources/material/material_{id}.png")];
            }
        }
        "monster" => {
            if let Some(id) = numeric("monster_") {
                return vec![format!("resources/monster/monster_{id}.png")];
            }
        }
        "role_detail" => {
            let parts = relative.split('/').collect::<Vec<_>>();
            if let ["chains", role, filename] = parts.as_slice()
                && let (Ok(role), Some(order)) = (
                    role.parse::<u32>(),
                    filename
                        .strip_prefix("chain_")
                        .and_then(|s| s.strip_suffix(".png"))
                        .and_then(|s| s.parse::<u32>().ok()),
                )
                && role > 0
                && (1..=6).contains(&order)
            {
                return vec![format!("resources/chain/{role}/{order}.png")];
            }
            if let ["skill", role, filename] = parts.as_slice()
                && let Ok(role) = role.parse::<u32>()
                && let Some(name) = filename
                    .strip_prefix("skill_")
                    .and_then(|s| s.strip_suffix(".png"))
                && let Some(tree) = catalog
                    .entry_for(CatalogKind::Character, role)
                    .and_then(|entry| entry.data.get("skillTree"))
                    .and_then(serde_json::Value::as_object)
            {
                let mut result = tree
                    .iter()
                    .filter_map(|(key, node)| {
                        let id = key.parse::<u32>().ok()?;
                        (id > 0 && node.get("skill")?.get("name")?.as_str()? == name)
                            .then(|| format!("resources/skill/{role}/{id}.png"))
                    })
                    .collect::<Vec<_>>();
                result.sort();
                if !result.is_empty() {
                    return result;
                }
            }
        }
        _ => (),
    }
    // 其余公开图片（包括攻略、皮肤与分享底图）保留原始子目录层级。
    vec![format!("resources/source/{family}/{relative}")]
}

pub(super) fn valid_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn safe_component(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s != "."
        && s != ".."
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '?' | '#'))
}
pub(super) fn safe_path(s: &str) -> bool {
    s.len() <= 1024 && s.split('/').all(safe_component)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_core_families_to_canonical_resource_keys() {
        let catalog = Catalog::bundled().expect("加载目录失败");
        assert_eq!(
            resource_keys("waves_avatar", "role_head_1311.png", &catalog),
            vec!["resources/avatar/avatar_1311.png"]
        );
        assert_eq!(
            resource_keys("waves_weapon", "weapon_21020015.png", &catalog),
            vec!["resources/weapon/weapon_21020015.png"]
        );
        assert_eq!(
            resource_keys("role_pile", "role_pile_1312.png", &catalog),
            vec!["resources/role_pile/role_pile_1312.png"]
        );
        assert_eq!(
            resource_keys("phantom", "phantom_6000048.png", &catalog),
            vec!["resources/echo/echo_6000048.png"]
        );
        assert_eq!(
            resource_keys("material", "material_41100021.png", &catalog),
            vec!["resources/material/material_41100021.png"]
        );
        assert_eq!(
            resource_keys("monster", "monster_1001.png", &catalog),
            vec!["resources/monster/monster_1001.png"]
        );
        assert_eq!(
            resource_keys("role_detail", "chains/1304/chain_2.png", &catalog),
            vec!["resources/chain/1304/2.png"]
        );
        assert_eq!(
            resource_keys("guide", "XMu/1304.png", &catalog),
            vec!["resources/source/guide/XMu/1304.png"]
        );
    }
}
