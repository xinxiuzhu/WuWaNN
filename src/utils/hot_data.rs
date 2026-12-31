//! 运行期热重载数据中心：统一管理静态目录、评分权重、伤害与队友规则的原子快照切换。
//!
//! 优先级顺序始终严格固定为：
//! 1. 数据库中的管理员运行期覆写（`ww评分配置`）
//! 2. 插件数据目录本地覆盖文件（`data/wuwann/{catalog,scoring,damage}/`）
//! 3. 编译内嵌默认数据包（`assets/{catalog,scoring,damage}/`）
//!
//! 重载流程会先在后台阻塞池中完整构建并校验全套新快照；只要任意文件存在语法或结构错误，
//! 本次重载直接报错返回，线上快照保持原样不受影响（原子回滚）。

use std::{
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use nuono_plugin::{PluginContext, PluginTaskScope};

use crate::{
    catalog::{Catalog, CatalogKind},
    charinfo::{combat::CombatArchive, damage::DamageArchive, scoring::ScoringArchive},
    teamconfig::TeamConfigArchive,
};

/// 当前生效的外部覆盖文件相对路径清单（按模块归类）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OverlayFiles {
    pub catalog: Vec<String>,
    pub scoring: Vec<String>,
    pub damage: Vec<String>,
}

impl OverlayFiles {
    /// 返回所有分类下已生效的外部覆盖文件总数。
    #[must_use]
    pub fn total(&self) -> usize {
        self.catalog.len() + self.scoring.len() + self.damage.len()
    }
}

/// 当前已加载数据规模摘要。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataCounts {
    pub characters: usize,
    pub weapons: usize,
    pub echoes: usize,
    pub sonatas: usize,
    pub materials: usize,
    pub scoring_templates: usize,
    pub damage_roles: usize,
    pub teammates: usize,
}

/// 跨档案一致的不可变运行期快照：单次查询读取同一份快照，不会出现目录与规则版本错位。
pub struct RuntimeDataSnapshot {
    pub catalog: Arc<Catalog>,
    pub scoring: Arc<ScoringArchive>,
    pub damage: Arc<DamageArchive>,
    pub combat: Arc<CombatArchive>,
    pub team_config: Arc<TeamConfigArchive>,
    pub overlay_files: OverlayFiles,
    pub loaded_at: DateTime<Utc>,
}

impl RuntimeDataSnapshot {
    /// 统计本份快照中各类元数据与计算规则数量。
    #[must_use]
    pub fn counts(&self) -> DataCounts {
        DataCounts {
            characters: self.catalog.iter_entries(CatalogKind::Character).len(),
            weapons: self.catalog.iter_entries(CatalogKind::Weapon).len(),
            echoes: self.catalog.iter_entries(CatalogKind::Echo).len(),
            sonatas: self.catalog.iter_entries(CatalogKind::Sonata).len(),
            materials: self.catalog.iter_entries(CatalogKind::Material).len(),
            scoring_templates: self.scoring.templates().len(),
            damage_roles: self.damage.supported_role_count(),
            teammates: self.damage.team_configuration_support().characters.len(),
        }
    }
}

/// 运行期数据状态报告（供 `ww数据状态` 展示）。
#[derive(Clone, Debug)]
pub struct DataStatusReport {
    pub data_dir: Option<PathBuf>,
    pub catalog_version: String,
    pub scoring_version: String,
    pub counts: DataCounts,
    pub overlay_files: OverlayFiles,
    pub loaded_at: DateTime<Utc>,
}

impl DataStatusReport {
    /// 生成面向管理员的简洁中文状态文本。
    #[must_use]
    pub fn format_reply(&self) -> String {
        let mut lines = vec![
            "【鸣潮运行期数据状态】".to_owned(),
            format!(
                "静态目录：角色 {} · 武器 {} · 声骸 {} · 合鸣 {} · 材料 {}",
                self.counts.characters,
                self.counts.weapons,
                self.counts.echoes,
                self.counts.sonatas,
                self.counts.materials,
            ),
            format!(
                "计算规则：评分模板 {} 套 · 伤害角色 {} 名 · 队友模型 {} 名",
                self.counts.scoring_templates, self.counts.damage_roles, self.counts.teammates,
            ),
            format!(
                "版本摘要：目录 {} · 评分 {}",
                short_hash(&self.catalog_version),
                short_hash(&self.scoring_version),
            ),
            format!(
                "加载时间：{}（UTC）",
                self.loaded_at.format("%Y-%m-%d %H:%M:%S")
            ),
        ];

        if let Some(dir) = &self.data_dir {
            lines.push(format!(
                "本地覆盖目录：{}/{{catalog,scoring,damage}}/",
                dir.display()
            ));
        }

        if self.overlay_files.total() == 0 {
            lines.push("外部覆盖文件：无（当前全部使用内置默认数据包）".to_owned());
        } else {
            lines.push(format!(
                "外部覆盖文件：共 {} 份（目录 {} · 评分 {} · 伤害 {}）",
                self.overlay_files.total(),
                self.overlay_files.catalog.len(),
                self.overlay_files.scoring.len(),
                self.overlay_files.damage.len(),
            ));
            let preview: Vec<&str> = self
                .overlay_files
                .catalog
                .iter()
                .chain(&self.overlay_files.scoring)
                .chain(&self.overlay_files.damage)
                .map(String::as_str)
                .take(12)
                .collect();
            lines.push(format!("已生效清单：{}", preview.join("、")));
            if self.overlay_files.total() > preview.len() {
                lines.push(format!(
                    "……以及其余 {} 份覆盖文件",
                    self.overlay_files.total() - preview.len()
                ));
            }
        }
        lines.push("生效优先级：ww评分配置（库内） > 本地覆盖目录 > 内置默认包".to_owned());
        lines.join("\n")
    }
}

/// 热重载完成报告（供 `ww重载数据` 返回）。
#[derive(Clone, Debug)]
pub struct ReloadReport {
    pub previous_catalog_version: String,
    pub previous_scoring_version: String,
    pub status: DataStatusReport,
}

impl ReloadReport {
    /// 生成面向管理员的热重载结果反馈文本。
    #[must_use]
    pub fn format_reply(&self) -> String {
        let catalog_changed = self.previous_catalog_version != self.status.catalog_version;
        let scoring_changed = self.previous_scoring_version != self.status.scoring_version;
        let mut header = String::from("鸣潮运行期数据热重载完成（已原子切换并清理图鉴缓存）");
        if catalog_changed || scoring_changed {
            header.push_str("，检测到内容变更");
        } else if self.status.overlay_files.total() > 0 {
            header.push_str("，外部覆盖已重新校验生效");
        } else {
            header.push_str("，当前无外部覆盖文件");
        }
        format!("{header}\n\n{}", self.status.format_reply())
    }
}

struct RuntimeDataInner {
    snapshot: RwLock<Arc<RuntimeDataSnapshot>>,
    data_dir: Option<PathBuf>,
    reload_lock: tokio::sync::Mutex<()>,
}

/// 可廉价克隆的运行期数据句柄，内部持有受读写锁保护的原子快照指针。
#[derive(Clone)]
pub struct RuntimeData {
    inner: Arc<RuntimeDataInner>,
}

impl RuntimeData {
    /// 在插件挂载阶段初始化完整运行期数据（先校验安装内置目录包，再叠加本地目录覆盖）。
    pub async fn load(ctx: &PluginContext) -> Result<Self> {
        // 先复用 Catalog::load 安装内置只读目录包到宿主受管素材库，确保旧有受管读取契约不变。
        let _ = Catalog::load(ctx).await?;
        let data_dir = ctx.data_dir().to_path_buf();
        let dir_for_build = data_dir.clone();
        let snapshot = ctx
            .render("runtime-data-init", move || {
                build_snapshot(Some(&dir_for_build))
            })
            .await?;
        Ok(Self::from_parts(snapshot, Some(data_dir)))
    }

    /// 在阻塞线程或测试中同步加载完整运行期数据。
    pub fn load_sync(data_dir: Option<PathBuf>) -> Result<Self> {
        let snapshot = build_snapshot(data_dir.as_deref())?;
        Ok(Self::from_parts(snapshot, data_dir))
    }

    /// 仅使用编译内嵌默认数据包构造运行期句柄（用于离线测试与无数据目录场景）。
    pub fn bundled() -> Result<Self> {
        let catalog = Catalog::bundled()?;
        Self::from_catalog_static(catalog)
    }

    /// 使用给定静态目录构造内置计算快照（离线测试便捷入口）。
    pub fn from_catalog_static(catalog: Arc<Catalog>) -> Result<Self> {
        let scoring = ScoringArchive::bundled(&catalog)?;
        let damage = Arc::new(DamageArchive::from_catalog(&catalog)?);
        let combat = damage.normal_archive();
        let team_config = TeamConfigArchive::with_rule_pack(&catalog, damage.rule_pack())?;
        let snapshot = RuntimeDataSnapshot {
            catalog,
            scoring,
            damage,
            combat,
            team_config,
            overlay_files: OverlayFiles::default(),
            loaded_at: Utc::now(),
        };
        Ok(Self::from_parts(snapshot, None))
    }

    fn from_parts(snapshot: RuntimeDataSnapshot, data_dir: Option<PathBuf>) -> Self {
        Self {
            inner: Arc::new(RuntimeDataInner {
                snapshot: RwLock::new(Arc::new(snapshot)),
                data_dir,
                reload_lock: tokio::sync::Mutex::new(()),
            }),
        }
    }

    /// 获取当前一致快照（仅短暂持有读锁克隆 `Arc`）。
    #[must_use]
    pub fn snapshot(&self) -> Arc<RuntimeDataSnapshot> {
        self.inner
            .snapshot
            .read()
            .expect("运行期数据读写锁意外中毒")
            .clone()
    }

    #[must_use]
    pub fn catalog(&self) -> Arc<Catalog> {
        self.snapshot().catalog.clone()
    }

    #[must_use]
    pub fn scoring(&self) -> Arc<ScoringArchive> {
        self.snapshot().scoring.clone()
    }

    #[must_use]
    pub fn damage(&self) -> Arc<DamageArchive> {
        self.snapshot().damage.clone()
    }

    #[must_use]
    pub fn combat(&self) -> Arc<CombatArchive> {
        self.snapshot().combat.clone()
    }

    #[must_use]
    pub fn data_dir(&self) -> Option<&Path> {
        self.inner.data_dir.as_deref()
    }

    /// 返回当前已生效运行期数据的状态摘要。
    #[must_use]
    pub fn status(&self) -> DataStatusReport {
        let snap = self.snapshot();
        DataStatusReport {
            data_dir: self.inner.data_dir.clone(),
            catalog_version: snap.catalog.version().to_owned(),
            scoring_version: snap.scoring.version().to_owned(),
            counts: snap.counts(),
            overlay_files: snap.overlay_files.clone(),
            loaded_at: snap.loaded_at,
        }
    }

    /// 重新读取并校验全部外部覆盖文件；全部通过后原子切换线上快照，失败则保持原快照不变。
    pub async fn reload(&self, tasks: &PluginTaskScope) -> Result<ReloadReport> {
        let _guard = self.inner.reload_lock.lock().await;
        let previous = self.snapshot();
        let data_dir = self.inner.data_dir.clone();
        let next = tasks
            .render("hot-reload-runtime-data", move || {
                build_snapshot(data_dir.as_deref())
            })
            .await?;
        let next = Arc::new(next);
        {
            let mut slot = self
                .inner
                .snapshot
                .write()
                .expect("运行期数据读写锁意外中毒");
            *slot = next.clone();
        }
        Ok(ReloadReport {
            previous_catalog_version: previous.catalog.version().to_owned(),
            previous_scoring_version: previous.scoring.version().to_owned(),
            status: DataStatusReport {
                data_dir: self.inner.data_dir.clone(),
                catalog_version: next.catalog.version().to_owned(),
                scoring_version: next.scoring.version().to_owned(),
                counts: next.counts(),
                overlay_files: next.overlay_files.clone(),
                loaded_at: next.loaded_at,
            },
        })
    }
}

/// 静态目录读取句柄：生产环境连接 `RuntimeData` 实时快照，离线测试可直接封装单份 `Arc<Catalog>`。
#[derive(Clone)]
pub enum CatalogHandle {
    Static(Arc<Catalog>),
    Live(RuntimeData),
}

impl CatalogHandle {
    #[must_use]
    pub fn get(&self) -> Arc<Catalog> {
        match self {
            Self::Static(catalog) => catalog.clone(),
            Self::Live(data) => data.catalog(),
        }
    }

    /// 当句柄连接实时数据中心时返回底层 `RuntimeData`，便于读取最新队友与伤害规则。
    #[must_use]
    pub fn runtime_data(&self) -> Option<&RuntimeData> {
        match self {
            Self::Static(_) => None,
            Self::Live(data) => Some(data),
        }
    }
}

impl From<Arc<Catalog>> for CatalogHandle {
    fn from(catalog: Arc<Catalog>) -> Self {
        Self::Static(catalog)
    }
}

impl From<RuntimeData> for CatalogHandle {
    fn from(data: RuntimeData) -> Self {
        Self::Live(data)
    }
}

/// 评分档案读取句柄：生产环境随热重载实时更新，离线测试可直接封装固定 `Arc<ScoringArchive>`。
#[derive(Clone)]
pub enum ScoringHandle {
    Static(Arc<ScoringArchive>),
    Live(RuntimeData),
}

impl ScoringHandle {
    #[must_use]
    pub fn get(&self) -> Arc<ScoringArchive> {
        match self {
            Self::Static(archive) => archive.clone(),
            Self::Live(data) => data.scoring(),
        }
    }
}

impl From<Arc<ScoringArchive>> for ScoringHandle {
    fn from(archive: Arc<ScoringArchive>) -> Self {
        Self::Static(archive)
    }
}

impl From<RuntimeData> for ScoringHandle {
    fn from(data: RuntimeData) -> Self {
        Self::Live(data)
    }
}

/// 顺序构建并全量校验目录、评分、伤害、常态属性与队友配置档案。
fn build_snapshot(data_dir: Option<&Path>) -> Result<RuntimeDataSnapshot> {
    let (catalog, catalog_overlays) =
        Catalog::load_with_dir(data_dir).context("加载静态目录（含本地覆盖）失败")?;
    let catalog = Arc::new(catalog);

    let (scoring, scoring_overlays) = ScoringArchive::load_with_dir_detailed(&catalog, data_dir)
        .context("加载评分权重档案（含本地覆盖）失败")?;
    let scoring = Arc::new(scoring);

    let (damage, damage_overlays) = DamageArchive::load_detailed(&catalog, data_dir)
        .context("加载伤害与队友规则档案（含本地覆盖）失败")?;
    let damage = Arc::new(damage);

    let combat = damage.normal_archive();
    let team_config = TeamConfigArchive::with_rule_pack(&catalog, damage.rule_pack())
        .context("同步构建队友配置档案失败")?;

    Ok(RuntimeDataSnapshot {
        catalog,
        scoring,
        damage,
        combat,
        team_config,
        overlay_files: OverlayFiles {
            catalog: catalog_overlays,
            scoring: scoring_overlays,
            damage: damage_overlays,
        },
        loaded_at: Utc::now(),
    })
}

fn short_hash(hash: &str) -> &str {
    hash.get(..10).unwrap_or(hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn hot_reload_updates_all_archives_atomically_and_rolls_back_on_broken_json() {
        let root = std::env::temp_dir().join(format!("wuwann-hot-data-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let _guard = TempDirGuard(root.clone());
        let tasks = Arc::new(PluginTaskScope::new("hot-data-test"));

        let data = RuntimeData::load_sync(Some(root.clone())).unwrap();
        let initial_catalog_version = data.catalog().version().to_owned();
        let initial_scoring_version = data.scoring().version().to_owned();
        assert!(data.catalog().resolve_character("热重载测试别名").is_err());

        // 1. 同时写入目录别名覆盖、评分权重覆盖与伤害规则覆盖
        let catalog_overlays = root.join("catalog").join("overlays");
        let scoring_roles = root.join("scoring").join("roles");
        let damage_roles = root.join("damage").join("roles");
        std::fs::create_dir_all(&catalog_overlays).unwrap();
        std::fs::create_dir_all(&scoring_roles).unwrap();
        std::fs::create_dir_all(&damage_roles).unwrap();

        std::fs::write(
            catalog_overlays.join("alias_test.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "aliases": {
                    "char": {
                        "散华": ["热重载测试别名"]
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let mut custom_tpl = data.scoring().templates()["default/calc.json"].clone();
        custom_tpl.name = "散华-热重载测试权重".into();
        std::fs::write(
            scoring_roles.join("1102.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "name": "散华",
                "template": custom_tpl,
            }))
            .unwrap(),
        )
        .unwrap();

        std::fs::write(
            damage_roles.join("1102.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "role_id": 1102,
                "rank_entry": 1,
                "helpers": {
                    "custom_hit": {
                        "params": ["isGroup"],
                        "defaults": {"isGroup": {"bool": false}},
                        "body": [
                            {"set_basis": {"str": "temp_atk"}},
                            {"set_damage_type": {"str": "skill_damage"}},
                            {"skill_multi": {"mode": "add_skill_multi", "value": {"str": "100%"}}},
                            {"return": {"list": [
                                {"format": [{"expr": {"call": ["calc_crit", []]}, "fmt": ",.0f"}]},
                                {"format": [{"expr": {"call": ["calc_expected", []]}, "fmt": ",.0f"}]}
                            ]}}
                        ]
                    }
                },
                "entries": [
                    {
                        "number": 1,
                        "title": "热重载自定义技能",
                        "call": {"helper_call": {"name": "custom_hit", "args": [], "kwargs": {}}}
                    }
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        let report = data.reload(&tasks).await.unwrap();
        assert_ne!(report.status.catalog_version, initial_catalog_version);
        assert_ne!(report.status.scoring_version, initial_scoring_version);
        assert_eq!(report.status.overlay_files.total(), 3);
        assert_eq!(
            data.catalog().resolve_character("热重载测试别名").unwrap(),
            vec![1102]
        );
        assert_eq!(
            data.scoring().templates()["散华/calc.json"].name,
            "散华-热重载测试权重"
        );
        assert!(report.format_reply().contains("热重载完成"));

        // 2. 写入损坏的 JSON 覆盖文件，验证重载报错且线上快照保持上一版有效状态（原子回滚）
        let good_catalog_version = data.catalog().version().to_owned();
        let good_scoring_version = data.scoring().version().to_owned();
        std::fs::write(catalog_overlays.join("broken.json"), b"{invalid json").unwrap();
        assert!(data.reload(&tasks).await.is_err());
        assert_eq!(data.catalog().version(), good_catalog_version);
        assert_eq!(data.scoring().version(), good_scoring_version);
        assert_eq!(
            data.catalog().resolve_character("热重载测试别名").unwrap(),
            vec![1102]
        );

        tasks.shutdown().await;
    }
}
