//! 挑战截图识别所需角色头像与海墟信物模板的按需加载与自动采集缓存。
//!
//! 优先复用插件已同步到本地 `PluginAssets` 的官方静态资源：
//! - 海墟方形角色头像：`resources/avatar/avatar_{id}.png`（48×48）；
//! - 深塔/矩阵圆形角色头像：优先读取 `resources/source/waves_circle_avatar/` 下的圆形头像
//!   （含皮肤变体），本地尚未同步圆头像目录时自动对 `avatar_{id}.png` 做圆形黑底遮罩兜底；
//! - 海墟信物图标：读取 `resources/slash_tokens/` 下的本地缓存图标（平时查询库街区海墟或排期时自动静默采集）。

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use nuono_plugin::{PluginAssets, PluginTaskScope};

use super::matcher::SlotTemplate;
use crate::{
    catalog::{Catalog, CatalogKind},
    integrations::kuro::{KuroMatrixRecord, KuroSlashRecord},
    resource::cache::is_trusted_official_image_url,
};

pub(crate) const SLASH_AVATAR_SIZE: (u32, u32) = (48, 48);
pub(crate) const SLASH_TOKEN_SIZE: (u32, u32) = (48, 48);
pub(crate) const TOWER_AVATAR_SIZE: (u32, u32) = (71, 71);
pub(crate) const MATRIX_BUFF_SIZE: (u32, u32) = (64, 64);

/// 海墟、深塔与矩阵识别所需的全量模板集合。
#[derive(Clone, Debug, Default)]
pub struct AbyssTemplateSet {
    pub square_avatars: Vec<SlotTemplate>,
    pub circle_avatars: Vec<SlotTemplate>,
    pub slash_tokens: Vec<SlotTemplate>,
    pub matrix_buffs: Vec<SlotTemplate>,
}

impl AbyssTemplateSet {
    /// 从插件受管资产目录加载当前可用的角色头像、海墟信物与矩阵增益模板。
    pub fn load_from_assets(assets: &PluginAssets, catalog: &Catalog) -> Self {
        let root = assets.root();
        let square_avatars = load_square_avatars(root, catalog);
        let circle_avatars = load_circle_avatars(root, catalog);
        let slash_tokens = load_slash_tokens(root);
        let matrix_buffs = load_matrix_buffs(root);
        Self {
            square_avatars,
            circle_avatars,
            slash_tokens,
            matrix_buffs,
        }
    }
}

fn load_square_avatars(root: &Path, catalog: &Catalog) -> Vec<SlotTemplate> {
    let mut templates = Vec::new();
    let mut seen_paths = BTreeSet::new();
    let candidate_dirs = [
        root.join("resources/avatar"),
        root.join("resources/source/waves_avatar"),
    ];
    for dir in candidate_dirs {
        for path in list_png_files(&dir) {
            if !seen_paths.insert(path.clone()) {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(role_id) = parse_avatar_role_id(stem) else {
                continue;
            };
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            let Ok(img) = image::load_from_memory(&bytes) else {
                continue;
            };
            let name = catalog
                .entry_for(CatalogKind::Character, role_id)
                .map(|e| e.name.clone())
                .unwrap_or_else(|| role_id.to_string());
            templates.push(SlotTemplate::from_image(
                role_id,
                name,
                None,
                &img,
                SLASH_AVATAR_SIZE.0,
                SLASH_AVATAR_SIZE.1,
                false,
            ));
        }
    }
    templates
}

fn load_circle_avatars(root: &Path, catalog: &Catalog) -> Vec<SlotTemplate> {
    let mut templates = Vec::new();
    let mut covered_role_ids = BTreeSet::new();

    // 1. 优先加载专用圆形角色头像（含皮肤圆头像变体，所有皮肤统一映射回本体 role_id）。
    let circle_dirs = [
        root.join("resources/source/waves_circle_avatar"),
        root.join("resources/circle_avatar"),
    ];
    for dir in circle_dirs {
        for path in list_png_files(&dir) {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(role_id) = parse_circle_role_id(stem) else {
                continue;
            };
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            let Ok(img) = image::load_from_memory(&bytes) else {
                continue;
            };
            let name = catalog
                .entry_for(CatalogKind::Character, role_id)
                .map(|e| e.name.clone())
                .unwrap_or_else(|| role_id.to_string());
            covered_role_ids.insert(role_id);
            templates.push(SlotTemplate::from_image(
                role_id,
                name,
                None,
                &img,
                TOWER_AVATAR_SIZE.0,
                TOWER_AVATAR_SIZE.1,
                false,
            ));
        }
    }

    // 2. 对于尚未同步专用圆头像的角色，自动以方头像叠加圆形黑底遮罩兜底，保证开箱即用。
    let square_dirs = [
        root.join("resources/avatar"),
        root.join("resources/source/waves_avatar"),
    ];
    for dir in square_dirs {
        for path in list_png_files(&dir) {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(role_id) = parse_avatar_role_id(stem) else {
                continue;
            };
            if covered_role_ids.contains(&role_id) {
                continue;
            }
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            let Ok(img) = image::load_from_memory(&bytes) else {
                continue;
            };
            let name = catalog
                .entry_for(CatalogKind::Character, role_id)
                .map(|e| e.name.clone())
                .unwrap_or_else(|| role_id.to_string());
            covered_role_ids.insert(role_id);
            templates.push(SlotTemplate::from_image(
                role_id,
                name,
                None,
                &img,
                TOWER_AVATAR_SIZE.0,
                TOWER_AVATAR_SIZE.1,
                true,
            ));
        }
    }

    templates
}

fn load_slash_tokens(root: &Path) -> Vec<SlotTemplate> {
    let mut templates = Vec::new();
    let token_dirs = [
        root.join("resources/slash_tokens"),
        root.join("resources/source/slash"),
    ];
    for (idx_dir, dir) in token_dirs.iter().enumerate() {
        for path in list_png_files(dir) {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            let Ok(img) = image::load_from_memory(&bytes) else {
                continue;
            };
            let rel_key = path
                .strip_prefix(root)
                .ok()
                .map(|p| p.to_string_lossy().replace('\\', "/"));
            let display_name = stem.split("__").next().unwrap_or(stem).trim().to_owned();
            templates.push(SlotTemplate::from_image(
                idx_dir as u32,
                display_name,
                rel_key,
                &img,
                SLASH_TOKEN_SIZE.0,
                SLASH_TOKEN_SIZE.1,
                false,
            ));
        }
    }
    templates
}

/// 从库街区海墟查询结果中静默采集信物图标至 `resources/slash_tokens/<信物名>.png`，
/// 为国际服海墟截图识别持续积累最新信物模板，不阻塞主查询链路。
pub(crate) fn harvest_slash_token_icons(
    assets: PluginAssets,
    tasks: Arc<PluginTaskScope>,
    record: &KuroSlashRecord,
) {
    let mut pairs = Vec::new();
    let mut seen = BTreeSet::new();
    for diff in record.difficulty_list.iter().flatten() {
        for challenge in diff.challenge_list.iter().flatten() {
            for half in challenge.half_list.iter().flatten().flatten() {
                let Some(name) = half
                    .buff_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let Some(url) = half
                    .buff_icon
                    .as_deref()
                    .map(str::trim)
                    .filter(|u| is_trusted_official_image_url(u))
                else {
                    continue;
                };
                let Some(key) = slash_token_asset_key(name) else {
                    continue;
                };
                if seen.insert(key.clone()) {
                    pairs.push((key, url.to_owned()));
                }
            }
        }
    }
    if pairs.is_empty() {
        return;
    }
    let _ = tasks.try_spawn("harvest-slash-token-icons", async move {
        for (key, url) in pairs.into_iter().take(24) {
            if assets.read(&key).await.is_ok() {
                continue;
            }
            let _ = assets.fetch(&key, &url).await;
        }
    });
}

/// 生成安全的海墟信物缓存路径（`resources/slash_tokens/<信物名>.png`）。
pub(crate) fn slash_token_asset_key(buff_name: &str) -> Option<String> {
    safe_named_asset_key("resources/slash_tokens", buff_name)
}

fn load_matrix_buffs(root: &Path) -> Vec<SlotTemplate> {
    let mut templates = Vec::new();
    let buff_dirs = [
        root.join("resources/matrix_buffs"),
        root.join("resources/source/matrix"),
    ];
    for dir in &buff_dirs {
        for path in list_png_files(dir) {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            let Ok(img) = image::load_from_memory(&bytes) else {
                continue;
            };
            let rel_key = path
                .strip_prefix(root)
                .ok()
                .map(|p| p.to_string_lossy().replace('\\', "/"));
            let (buff_id, display_name) = parse_matrix_buff_stem(stem);
            templates.push(SlotTemplate::from_image(
                buff_id,
                display_name,
                rel_key,
                &img,
                MATRIX_BUFF_SIZE.0,
                MATRIX_BUFF_SIZE.1,
                false,
            ));
        }
    }
    templates
}

/// 从库街区终焉矩阵查询结果中静默采集增益图标至 `resources/matrix_buffs/<id>__<名称>.png`，
/// 为国际服矩阵截图识别持续积累最新增益模板。
pub(crate) fn harvest_matrix_buff_icons(
    assets: PluginAssets,
    tasks: Arc<PluginTaskScope>,
    record: &KuroMatrixRecord,
) {
    let mut pairs = Vec::new();
    let mut seen = BTreeSet::new();
    for mode in record.mode_details.iter().flatten() {
        for team in mode.teams.iter().flatten() {
            for buff in team.buffs.iter().flatten() {
                let Some(url) = buff
                    .buff_icon
                    .as_deref()
                    .map(str::trim)
                    .filter(|u| is_trusted_official_image_url(u))
                else {
                    continue;
                };
                let stem = match (
                    buff.buff_id.filter(|&id| id > 0),
                    buff.buff_name.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                ) {
                    (Some(id), Some(name)) => format!("{id}__{name}"),
                    (Some(id), None) => id.to_string(),
                    (None, Some(name)) => name.to_owned(),
                    (None, None) => continue,
                };
                let Some(key) = matrix_buff_asset_key(&stem) else {
                    continue;
                };
                if seen.insert(key.clone()) {
                    pairs.push((key, url.to_owned()));
                }
            }
        }
    }
    if pairs.is_empty() {
        return;
    }
    let _ = tasks.try_spawn("harvest-matrix-buff-icons", async move {
        for (key, url) in pairs.into_iter().take(32) {
            if assets.read(&key).await.is_ok() {
                continue;
            }
            let _ = assets.fetch(&key, &url).await;
        }
    });
}

/// 生成安全的矩阵增益缓存路径（`resources/matrix_buffs/<标识>.png`）。
pub(crate) fn matrix_buff_asset_key(stem: &str) -> Option<String> {
    safe_named_asset_key("resources/matrix_buffs", stem)
}

fn safe_named_asset_key(prefix: &str, name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.len() > 96
        || trimmed == "."
        || trimmed == ".."
        || trimmed
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '?' | '#' | '*'))
    {
        return None;
    }
    Some(format!("{prefix}/{trimmed}.png"))
}

fn parse_matrix_buff_stem(stem: &str) -> (u32, String) {
    if let Some((left, right)) = stem.split_once("__")
        && let Ok(id) = left.trim().parse::<u32>()
    {
        let name = right.trim();
        let display = if name.is_empty() {
            format!("矩阵协议#{id}")
        } else {
            name.to_owned()
        };
        return (id, display);
    }
    if let Ok(id) = stem.trim().parse::<u32>() {
        return (id, format!("矩阵协议#{id}"));
    }
    (0, stem.trim().to_owned())
}

fn list_png_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        })
        .collect();
    files.sort();
    files
}

fn parse_avatar_role_id(stem: &str) -> Option<u32> {
    let lower = stem.to_ascii_lowercase();
    let num = lower
        .strip_prefix("avatar_")
        .or_else(|| lower.strip_prefix("role_head_"))
        .unwrap_or(&lower);
    num.parse::<u32>().ok().filter(|&id| id > 0)
}

fn parse_circle_role_id(stem: &str) -> Option<u32> {
    let lower = stem.to_ascii_lowercase();
    let tail = lower
        .strip_prefix("role_skin_circle_head_")
        .or_else(|| lower.strip_prefix("circle_head_"))
        .or_else(|| lower.strip_prefix("avatar_"))?;
    let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u32>().ok().filter(|&id| id > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_square_and_circle_avatar_filenames() {
        assert_eq!(parse_avatar_role_id("avatar_1409"), Some(1409));
        assert_eq!(parse_avatar_role_id("role_head_1304"), Some(1304));
        assert_eq!(parse_avatar_role_id("1205"), Some(1205));
        assert_eq!(parse_avatar_role_id("misc_bg"), None);

        assert_eq!(parse_circle_role_id("circle_head_1409"), Some(1409));
        assert_eq!(
            parse_circle_role_id("role_skin_circle_head_1304_summer"),
            Some(1304)
        );
        assert_eq!(parse_circle_role_id("unknown"), None);
    }

    #[test]
    fn validates_slash_token_asset_keys() {
        assert_eq!(
            slash_token_asset_key("那迭浪浮").as_deref(),
            Some("resources/slash_tokens/那迭浪浮.png")
        );
        assert!(slash_token_asset_key("../evil").is_none());
        assert!(slash_token_asset_key("  ").is_none());
    }
}
