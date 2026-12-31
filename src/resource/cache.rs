//! 官方 CDN 图标 URL 校验、规范缓存键映射与库街区响应按需落盘采集器。
//!
//! 当玩家刷新面板或查询新版本角色时，若静态资源仓尚未同步或本地缺失对应图标，
//! 自动从库街区官方响应自带的 `iconUrl`/`roleIconUrl`/`rolePicUrl`/`weaponIcon` 拉取一次并写入
//! `data/wuwann/resources/...` 对应规范路径，后续全部卡片均直接复用本地磁盘缓存。

use std::{collections::BTreeSet, sync::Arc};

use nuono_plugin::{PluginAssets, PluginTaskScope};
use serde_json::Value;
use tokio::{sync::Semaphore, task::JoinSet};

use crate::{
    catalog::Catalog,
    charinfo::model::{CharacterDetail, CharacterRoster},
    graphics::panel_icons::skill_tree_id,
};

const HARVEST_CONCURRENCY: usize = 6;
const MAX_HARVEST_ITEMS: usize = 96;

/// 校验 URL 是否指向官方受信任 HTTPS 静态图床，拒绝非 HTTPS、超长或未知来源链接。
#[must_use]
pub(crate) fn is_trusted_official_image_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 {
        return false;
    }
    let Ok(parsed) = reqwest::Url::parse(trimmed) else {
        return false;
    };
    if parsed.scheme() != "https" {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    const TRUSTED_DOMAINS: &[&str] = &[
        "kurobbs.com",
        "kurogame.com",
        "kurogames.com",
        "aki-game.net",
        "aki-game.com",
        "encore.moe",
    ];
    TRUSTED_DOMAINS
        .iter()
        .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
}

/// 生成合鸣套装图标的规范受管路径（`resources/fetter/fetter_<套装名>.png`）。
#[must_use]
pub(crate) fn fetter_asset_key(sonata_name: &str) -> Option<String> {
    let trimmed = sonata_name.trim();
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
    Some(format!("resources/fetter/fetter_{trimmed}.png"))
}

/// 从角色列表刷新结果中异步采集缺失的角色头像与立绘，仅落盘本地尚不存在的文件。
pub(crate) fn harvest_roster_assets(
    assets: PluginAssets,
    tasks: Arc<PluginTaskScope>,
    roster: &CharacterRoster,
) {
    let mut pairs = Vec::new();
    for role in &roster.role_list {
        if role.role_id == 0 {
            continue;
        }
        if let Some(url) = extra_url(&role.extra, "roleIconUrl") {
            pairs.push((
                format!("resources/avatar/avatar_{}.png", role.role_id),
                url.to_owned(),
            ));
        }
        if let Some(url) = extra_url(&role.extra, "rolePicUrl") {
            pairs.push((
                format!("resources/role_pile/role_pile_{}.png", role.role_id),
                url.to_owned(),
            ));
        }
    }
    spawn_harvest_batch(assets, tasks, "harvest-roster-assets", pairs);
}

/// 从单角色详情刷新结果中异步采集缺失的头像、立绘、武器、声骸、合鸣、共鸣链与技能图标。
pub(crate) fn harvest_character_detail_assets(
    assets: PluginAssets,
    tasks: Arc<PluginTaskScope>,
    catalog: Arc<Catalog>,
    detail: &CharacterDetail,
) {
    let role_id = detail.role.role_id;
    if role_id == 0 {
        return;
    }
    let mut pairs = Vec::new();
    if let Some(url) = extra_url(&detail.role.extra, "roleIconUrl") {
        pairs.push((
            format!("resources/avatar/avatar_{role_id}.png"),
            url.to_owned(),
        ));
    }
    if let Some(url) = extra_url(&detail.role.extra, "rolePicUrl") {
        pairs.push((
            format!("resources/role_pile/role_pile_{role_id}.png"),
            url.to_owned(),
        ));
    }
    let weapon_id = detail.weapon_data.weapon.weapon_id;
    if weapon_id > 0
        && let Some(url) = extra_url(&detail.weapon_data.weapon.extra, "weaponIcon")
            .or_else(|| extra_url(&detail.weapon_data.weapon.extra, "iconUrl"))
    {
        pairs.push((
            format!("resources/weapon/weapon_{weapon_id}.png"),
            url.to_owned(),
        ));
    }
    for chain in &detail.chain_list {
        if (1..=6).contains(&chain.order)
            && let Some(url) = extra_url(&chain.extra, "iconUrl")
        {
            pairs.push((
                format!("resources/chain/{role_id}/{}.png", chain.order),
                url.to_owned(),
            ));
        }
    }
    for skill in &detail.skill_list {
        if let Some(url) = extra_url(&skill.skill.extra, "iconUrl")
            && let Some(sid) = skill_tree_id(&catalog, role_id, &skill.skill)
        {
            pairs.push((
                format!("resources/skill/{role_id}/{sid}.png"),
                url.to_owned(),
            ));
        }
    }
    if let Some(echoes) = detail
        .phantom_data
        .as_ref()
        .and_then(|p| p.equip_phantom_list.as_ref())
    {
        for echo in echoes.iter().flatten() {
            let pid = echo.phantom_prop.phantom_id;
            if pid > 0
                && let Some(url) = extra_url(&echo.phantom_prop.extra, "iconUrl")
            {
                pairs.push((format!("resources/echo/echo_{pid}.png"), url.to_owned()));
            }
            if let Some(url) = extra_url(&echo.fetter_detail.extra, "iconUrl")
                && let Some(key) = fetter_asset_key(&echo.fetter_detail.name)
            {
                pairs.push((key, url.to_owned()));
            }
        }
    }
    spawn_harvest_batch(assets, tasks, "harvest-detail-assets", pairs);
}

fn extra_url<'a>(
    extra: &'a std::collections::BTreeMap<String, Value>,
    key: &str,
) -> Option<&'a str> {
    let url = extra.get(key)?.as_str()?.trim();
    is_trusted_official_image_url(url).then_some(url)
}

fn spawn_harvest_batch(
    assets: PluginAssets,
    tasks: Arc<PluginTaskScope>,
    task_name: &'static str,
    pairs: Vec<(String, String)>,
) {
    if pairs.is_empty() || tasks.is_closed() {
        return;
    }
    let mut seen = BTreeSet::new();
    let deduped: Vec<(String, String)> = pairs
        .into_iter()
        .filter(|(key, url)| is_trusted_official_image_url(url) && seen.insert(key.clone()))
        .take(MAX_HARVEST_ITEMS)
        .collect();
    if deduped.is_empty() {
        return;
    }
    let _ = tasks.try_spawn(task_name, async move {
        let permits = Arc::new(Semaphore::new(HARVEST_CONCURRENCY));
        let mut join_set = JoinSet::new();
        for (key, url) in deduped {
            // 已存在磁盘文件时直接跳过，零网络开销。
            if let Ok(path) = assets.path(&key)
                && tokio::fs::metadata(&path)
                    .await
                    .is_ok_and(|meta| meta.is_file() && meta.len() > 0)
            {
                continue;
            }
            let assets = assets.clone();
            let permits = permits.clone();
            join_set.spawn(async move {
                let Ok(_permit) = permits.acquire_owned().await else {
                    return;
                };
                if let Err(err) = assets.fetch(&key, &url).await {
                    tracing::debug!(key, error = %err, "后台采集官方图标未完成，后续渲染可继续重试");
                }
            });
        }
        while join_set.join_next().await.is_some() {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusted_url_and_fetter_key_validation_rejects_untrusted_inputs() {
        assert!(is_trusted_official_image_url(
            "https://web-static.kurobbs.com/adminConfig/98/role_icon/1753068445260.png"
        ));
        assert!(is_trusted_official_image_url(
            "https://prod-alicdn-community.kurobbs.com/forum/abc.png"
        ));
        assert!(is_trusted_official_image_url(
            "https://api-v2.encore.moe/resource/Data/Game/Aki/UI/a.webp"
        ));
        assert!(!is_trusted_official_image_url(
            "http://web-static.kurobbs.com/a.png"
        ));
        assert!(!is_trusted_official_image_url(
            "https://evil.example.com/kurobbs.com/a.png"
        ));
        assert!(!is_trusted_official_image_url(
            "https://notkurobbs.com/a.png"
        ));

        assert_eq!(
            fetter_asset_key("衔梦照世之心").as_deref(),
            Some("resources/fetter/fetter_衔梦照世之心.png")
        );
        assert!(fetter_asset_key("../evil").is_none());
        assert!(fetter_asset_key("").is_none());
    }
}
