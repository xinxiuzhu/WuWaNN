use super::{
    CharacterScoringConfig, MAX_CONFIGURATION_BYTES, SCORING_CONFIGURATION_VERSION,
    ScoringConfigSnapshot, ScoringConfigUserError, ScoringImportBundle, ScoringImportOutcome,
    ScoringImportStamp, payload_digest, valid_digest,
};
use crate::{
    catalog::{Catalog, CatalogKind},
    character_aliases::CharacterNameResolver,
    charinfo::scoring::ScoringArchive,
    database::{Binding, CharacterSnapshot, WwRepository},
    identity::{NativeOwner, ResolvedOwner},
    native_delivery::{NativeNotificationTarget, managed_delivery},
};
use anyhow::{Result, anyhow, ensure};
use chrono::Utc;
use nuono_plugin::{Bot, PluginTaskScope, media::FileDelivery};
use sha2::{Digest, Sha256};
use std::{
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{Mutex as AsyncMutex, RwLock, oneshot};

pub type ScoringConfigServiceHandle = Arc<Mutex<Option<Arc<ScoringConfigService>>>>;

#[derive(Clone, Debug)]
pub enum ScoringConfigRequest {
    Overview,
    Revision,
    Show(String),
    Templates,
    Template(String),
    Preview {
        character: String,
        candidate: Option<String>,
    },
    Save {
        expected_revision: i64,
        json: String,
    },
    SetEnabled {
        character: String,
        enabled: bool,
        expected_revision: i64,
    },
    Reset {
        character: String,
        expected_revision: i64,
    },
    ImportPrecheck(String),
    ImportApply {
        reviewed_hash: String,
        json: String,
    },
    Export(Option<String>),
}
impl ScoringConfigRequest {
    pub fn requires_private(&self) -> bool {
        matches!(
            self,
            Self::Preview { .. }
                | Self::Save { .. }
                | Self::ImportPrecheck(_)
                | Self::ImportApply { .. }
                | Self::Export(_)
        )
    }
}

pub struct ScoringConfigReply {
    pub text: String,
    pub revision: i64,
    owner: Option<ResolvedOwner>,
    preview: Option<(Binding, CharacterSnapshot)>,
    file: Option<(String, Vec<u8>)>,
}

pub struct ScoringConfigService {
    repository: WwRepository,
    catalog: crate::utils::hot_data::CatalogHandle,
    names: Arc<CharacterNameResolver>,
    archive: crate::utils::hot_data::ScoringHandle,
    tasks: Arc<PluginTaskScope>,
    cached: RwLock<Option<Arc<ScoringConfigSnapshot>>>,
    loading: AsyncMutex<()>,
}
impl ScoringConfigService {
    pub fn new(
        repository: WwRepository,
        catalog: impl Into<crate::utils::hot_data::CatalogHandle>,
        names: Arc<CharacterNameResolver>,
        archive: impl Into<crate::utils::hot_data::ScoringHandle>,
        tasks: Arc<PluginTaskScope>,
    ) -> Arc<Self> {
        Arc::new(Self {
            repository,
            catalog: catalog.into(),
            names,
            archive: archive.into(),
            tasks,
            cached: RwLock::new(None),
            loading: AsyncMutex::new(()),
        })
    }
    fn current_catalog(&self) -> Arc<Catalog> {
        self.catalog.get()
    }
    fn current_archive(&self) -> Arc<ScoringArchive> {
        self.archive.get()
    }
    fn active(&self) -> Result<()> {
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        Ok(())
    }
    async fn managed<T, F>(&self, name: &'static str, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn(name, async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(60), work) => result.unwrap_or_else(|_| Err(ScoringConfigUserError("评分配置操作超时，请先查看当前修订，勿直接重复提交".into()).into())),
            };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("评分配置操作已取消"))?
    }
    pub async fn snapshot(self: &Arc<Self>) -> Result<Arc<ScoringConfigSnapshot>> {
        let service = self.clone();
        self.managed("scoring-config-read", async move {
            service.snapshot_inner().await
        })
        .await
    }
    async fn snapshot_inner(&self) -> Result<Arc<ScoringConfigSnapshot>> {
        self.active()?;
        let revision = self.repository.scoring_config_revision().await?;
        if let Some(cached) = self
            .cached
            .read()
            .await
            .as_ref()
            .filter(|s| s.revision == revision)
            .cloned()
        {
            self.active()?;
            return Ok(cached);
        }
        let _loading = self.loading.lock().await;
        for _ in 0..3 {
            self.active()?;
            let revision = self.repository.scoring_config_revision().await?;
            if let Some(cached) = self
                .cached
                .read()
                .await
                .as_ref()
                .filter(|s| s.revision == revision)
                .cloned()
            {
                self.active()?;
                return Ok(cached);
            }
            // The repository holds the singleton version lock while reading all
            // three metadata tables. Validate once per revision, under CPU quota.
            let snapshot = self.repository.scoring_config_snapshot().await?;
            let catalog = self.current_catalog();
            let archive = self.current_archive();
            let snapshot = self
                .tasks
                .render("scoring-config-validate", move || {
                    snapshot.validate(&catalog, &archive)?;
                    Ok(Arc::new(snapshot))
                })
                .await?;
            if self.repository.scoring_config_revision().await? != snapshot.revision {
                continue;
            }
            self.active()?;
            *self.cached.write().await = Some(snapshot.clone());
            return Ok(snapshot);
        }
        Err(ScoringConfigUserError("全局评分正在变化，请稍后重新查询".into()).into())
    }
    pub async fn ensure_current(self: &Arc<Self>, snapshot: &ScoringConfigSnapshot) -> Result<()> {
        let service = self.clone();
        let revision = snapshot.revision;
        self.managed("scoring-config-current", async move {
            service.active()?;
            service
                .repository
                .ensure_scoring_config_current(revision)
                .await?;
            service.active()
        })
        .await
    }
    async fn character(&self, text: &str) -> Result<u32> {
        ensure!(
            !text.is_empty() && text.len() <= 256,
            ScoringConfigUserError("请提供角色名、别名或明确角色ID".into())
        );
        let ids =
            self.names.resolve(text).await.map_err(|_| {
                ScoringConfigUserError("角色名或别名无法解析，请使用明确角色ID".into())
            })?;
        ensure!(
            ids.len() == 1,
            ScoringConfigUserError("名称对应多个形态，请提供明确角色ID".into())
        );
        ensure!(
            self.current_archive().has_character(ids[0]),
            ScoringConfigUserError("该角色尚无已核对的评分档案".into())
        );
        Ok(ids[0])
    }
    fn label(&self, id: u32) -> String {
        self.current_catalog()
            .entry_for(CatalogKind::Character, id)
            .map_or_else(|| id.to_string(), |e| format!("{} ({id})", e.name))
    }
    fn config(&self, json: &str) -> Result<CharacterScoringConfig> {
        ensure!(
            !json.is_empty() && json.len() <= 128 * 1024,
            ScoringConfigUserError("单角色评分JSON须在128KiB以内".into())
        );
        let config: CharacterScoringConfig = serde_json::from_str(json)
            .map_err(|_| ScoringConfigUserError("评分配置JSON格式无效，请使用导出结构".into()))?;
        let catalog = self.current_catalog();
        let archive = self.current_archive();
        config
            .validate(&catalog, &archive)
            .map_err(|e| ScoringConfigUserError(e.to_string()))?;
        Ok(config)
    }
    fn bundle(&self, json: &str) -> Result<ScoringImportBundle> {
        ensure!(
            !json.is_empty() && json.len() <= MAX_CONFIGURATION_BYTES,
            ScoringConfigUserError("导入JSON须在1MiB以内".into())
        );
        let bundle: ScoringImportBundle = serde_json::from_str(json)
            .map_err(|_| ScoringConfigUserError("评分导入JSON格式无效，请使用导出包结构".into()))?;
        let catalog = self.current_catalog();
        let archive = self.current_archive();
        bundle
            .validate(&catalog, &archive)
            .map_err(|e| ScoringConfigUserError(e.to_string()))?;
        Ok(bundle)
    }
    fn stamp(
        &self,
        owner: &ResolvedOwner,
        json: &str,
        bundle: &ScoringImportBundle,
        revision: i64,
    ) -> Result<ScoringImportStamp> {
        let catalog = self.current_catalog();
        let archive = self.current_archive();
        let mut stamp = ScoringImportStamp {
            reviewed_hash: String::new(),
            package_sha256: format!("{:x}", Sha256::digest(json.as_bytes())),
            payload_sha256: payload_digest(bundle)?,
            source_revision: bundle.source_revision.clone(),
            source_sha256: bundle.source_sha256.clone(),
            operator_key: owner.key()?,
            expected_revision: revision,
            catalog_sha256: catalog.version().into(),
            scoring_sha256: archive.version().into(),
            configuration_version: SCORING_CONFIGURATION_VERSION.into(),
        };
        stamp.reviewed_hash = stamp.seal()?;
        stamp.validate()?;
        Ok(stamp)
    }
    pub async fn execute(
        self: &Arc<Self>,
        native: NativeOwner,
        request: ScoringConfigRequest,
    ) -> Result<ScoringConfigReply> {
        let service = self.clone();
        self.managed("scoring-config-command", async move {
            service.run(native, request).await
        })
        .await
    }
    async fn run(
        &self,
        native: NativeOwner,
        request: ScoringConfigRequest,
    ) -> Result<ScoringConfigReply> {
        self.active()?;
        let snapshot = if matches!(
            &request,
            ScoringConfigRequest::Revision
                | ScoringConfigRequest::Save { .. }
                | ScoringConfigRequest::Reset { .. }
                | ScoringConfigRequest::ImportApply { .. }
        ) {
            // Recovery and receipt replay cannot depend on deserializing an
            // unrelated disabled or incompatible character configuration.
            Arc::new(ScoringConfigSnapshot {
                revision: self.repository.scoring_config_revision().await?,
                ..Default::default()
            })
        } else {
            self.snapshot_inner().await?
        };
        let mut reply = ScoringConfigReply {
            text: String::new(),
            revision: snapshot.revision,
            owner: None,
            preview: None,
            file: None,
        };
        match request {
            ScoringConfigRequest::Revision => {
                let archive = self.current_archive();
                reply.text = format!(
                    "全局评分配置修订{}。内置评分包：{}。全局覆盖影响所有用户；管理员重置须使用当前修订，缺字段仍保留Unknown。",
                    snapshot.revision,
                    archive.version()
                );
            }
            ScoringConfigRequest::Overview => {
                reply.text = format!(
                    "全局评分配置 · 修订{}\n作用于所有用户；内置评分包保持只读。无覆盖时使用内置角色条件。\n共有{}个角色配置。",
                    snapshot.revision,
                    snapshot.characters.len()
                );
                for (id, config) in &snapshot.characters {
                    reply.text.push_str(&format!(
                        "\n{}：{}，{}个模板，{}条有序条件",
                        self.label(*id),
                        if config.enabled {
                            "已启用"
                        } else {
                            "已停用"
                        },
                        config.profiles.len(),
                        config.conditions.len()
                    ));
                }
                reply.text.push_str("\n查看：ww评分配置查看 <角色或ID>\n模板目录：ww评分配置模板\n本人离线预览：ww评分配置预览 <角色或ID>\n管理员保存：ww评分配置保存 <当前修订> <完整角色JSON>\n管理员启用/停用/重置：ww评分配置启用 <角色或ID> <当前修订>\n管理员导入：先预检完整包，确认同一JSON与完整摘要；不自动读取任何文件。");
                reply.text.push_str("\n条件支持 = != < <= > >= in !in 与 && || !，按列表顺序选择首个命中；所需字段未知时暂停选择。\nlife_percent/atk_percent/def_percent 为比例（0.5或50%）；生命%/攻击%/防御%及暴击、效率、技能/元素加成为百分点（50或50%）。生命/攻击/防御为声骸附加量，不是最终面板，固定值不接收百分比单位。\n候选预览：ww评分配置候选预览 <角色或ID> <完整角色JSON>；未保存。完整配置含 character_id/enabled/profiles/conditions/fallback/source，内置模板可复制后修改；无命中且fallback=null才使用内置角色条件。");
            }
            ScoringConfigRequest::Show(character) => {
                let id = self.character(&character).await?;
                reply.text = match snapshot.characters.get(&id) {
                    Some(config) => format!(
                        "{} · 全局修订{}\n{}",
                        self.label(id),
                        snapshot.revision,
                        serde_json::to_string_pretty(config)?
                    ),
                    None => format!(
                        "{} 当前没有全局覆盖，使用内置评分。全局修订{}。",
                        self.label(id),
                        snapshot.revision
                    ),
                };
            }
            ScoringConfigRequest::Templates => {
                let archive = self.current_archive();
                reply.text = "只读内置评分模板（可查看并复制为全局profile）：".into();
                for (key, template) in archive.templates() {
                    reply.text.push_str(&format!("\n{key}：{}", template.name));
                }
                reply
                    .text
                    .push_str("\n查看完整模板：ww评分配置模板 <模板键>");
            }
            ScoringConfigRequest::Template(key) => {
                let archive = self.current_archive();
                let template = archive.templates().get(&key).ok_or_else(|| {
                    ScoringConfigUserError("内置模板键不存在，请查看模板目录".into())
                })?;
                reply.text = format!(
                    "只读内置模板 {key}\n{}",
                    serde_json::to_string_pretty(template)?
                );
            }
            ScoringConfigRequest::Preview {
                character,
                candidate,
            } => {
                let id = self.character(&character).await?;
                let owner = self.repository.resolve_owner(&native).await?;
                let binding = self
                    .repository
                    .default_binding(&owner)
                    .await?
                    .ok_or_else(|| {
                        ScoringConfigUserError(
                            "请先绑定UID并刷新角色面板；预览只使用已保存面板".into(),
                        )
                    })?;
                let rows = self
                    .repository
                    .cached_characters(&owner, &binding, &[id])
                    .await?;
                let saved = rows
                    .into_iter()
                    .find(|row| row.summary.role_id == id)
                    .and_then(|row| row.snapshot)
                    .ok_or_else(|| {
                        ScoringConfigUserError(
                            "没有该角色已保存的面板；请先刷新，预览不会请求上游".into(),
                        )
                    })?;
                let mut preview = (*snapshot).clone();
                let proposed = candidate.is_some();
                if let Some(json) = candidate {
                    let config = self.config(&json)?;
                    ensure!(
                        config.character_id == id,
                        ScoringConfigUserError("预览配置角色ID与选择角色不一致".into())
                    );
                    preview.characters.insert(id, config);
                }
                let archive = self.current_archive();
                let detail = saved.detail.clone();
                let score = self
                    .tasks
                    .render("scoring-config-preview", move || {
                        archive.calculate_with_configuration(&detail, &preview)
                    })
                    .await
                    .map_err(|_| {
                        ScoringConfigUserError(
                            "评分预览不可用：请核对配置条件、字段与已保存装备；缺字段不会按零处理"
                                .into(),
                        )
                    })?;
                reply.text = format!(
                    "{} · UID{} · 全局修订{}{}\n模板：{} ({})\n声骸总评分：{:.2}\n这是本地权重评分，不代表实际伤害；不写入面板或配置。",
                    self.label(id),
                    binding.game_uid,
                    snapshot.revision,
                    if proposed {
                        " · 候选预览（未保存）"
                    } else {
                        ""
                    },
                    score.template_name,
                    score.template_id,
                    score.total_score
                );
                for echo in &score.echoes {
                    reply.text.push_str(&format!(
                        "\n第{}槽，声骸{}，COST{}：{:.2}",
                        echo.slot + 1,
                        echo.echo_id,
                        echo.cost,
                        echo.normalized_score
                    ));
                }
                for note in score.notes() {
                    reply.text.push_str(&format!("\n{note}"));
                }
                reply.owner = Some(owner);
                reply.preview = Some((binding, saved));
            }
            ScoringConfigRequest::Save {
                expected_revision,
                json,
            } => {
                let config = self.config(&json)?;
                let owner = self.repository.resolve_owner(&native).await?;
                let catalog = self.current_catalog();
                let archive = self.current_archive();
                reply.revision = self.repository.save_scoring_character_config(&owner, &catalog, &archive, &config, expected_revision, Utc::now()).await.map_err(|_| ScoringConfigUserError("保存未确认完成。请查看全局修订与角色配置，若修订已改变请重新审阅后再提交".into()))?;
                reply.text = format!(
                    "已保存{}的全局评分配置，修订{}，{}。影响所有用户；面板快照未修改。",
                    self.label(config.character_id),
                    reply.revision,
                    if config.enabled {
                        "已启用"
                    } else {
                        "已停用"
                    }
                );
                reply.owner = Some(owner);
            }
            ScoringConfigRequest::SetEnabled {
                character,
                enabled,
                expected_revision,
            } => {
                ensure!(
                    snapshot.revision == expected_revision,
                    ScoringConfigUserError("全局评分已改变，请重新查看当前修订".into())
                );
                let id = self.character(&character).await?;
                let mut config = snapshot.characters.get(&id).cloned().ok_or_else(|| {
                    ScoringConfigUserError("该角色没有全局配置，无法启用或停用".into())
                })?;
                config.enabled = enabled;
                let owner = self.repository.resolve_owner(&native).await?;
                let catalog = self.current_catalog();
                let archive = self.current_archive();
                reply.revision = self
                    .repository
                    .save_scoring_character_config(
                        &owner,
                        &catalog,
                        &archive,
                        &config,
                        expected_revision,
                        Utc::now(),
                    )
                    .await?;
                reply.text = format!(
                    "{}全局评分配置已{}，修订{}。停用保留模板和条件，恢复内置选择。",
                    self.label(id),
                    if enabled { "启用" } else { "停用" },
                    reply.revision
                );
                reply.owner = Some(owner);
            }
            ScoringConfigRequest::Reset {
                character,
                expected_revision,
            } => {
                let id = self.character(&character).await?;
                let owner = self.repository.resolve_owner(&native).await?;
                reply.revision = self
                    .repository
                    .reset_scoring_character_config(&owner, id, expected_revision, Utc::now())
                    .await?;
                reply.text = format!(
                    "{}全局覆盖已重置，使用只读内置评分；修订{}。已有导入回执保留，旧确认重放不会恢复已重置配置。",
                    self.label(id),
                    reply.revision
                );
                reply.owner = Some(owner);
            }
            ScoringConfigRequest::ImportPrecheck(json) => {
                let bundle = self.bundle(&json)?;
                let owner = self.repository.resolve_owner(&native).await?;
                let stamp = self.stamp(&owner, &json, &bundle, snapshot.revision)?;
                let existing = bundle
                    .characters
                    .iter()
                    .filter(|config| snapshot.characters.contains_key(&config.character_id))
                    .count();
                ensure!(
                    snapshot.characters.len() + bundle.characters.len() - existing
                        <= super::MAX_CHARACTERS,
                    ScoringConfigUserError("导入后全局评分角色数超过128，预检不可提交".into())
                );
                let mut candidate = (*snapshot).clone();
                candidate.revision = candidate
                    .revision
                    .checked_add(1)
                    .ok_or_else(|| anyhow!("评分配置版本已耗尽"))?;
                for config in &bundle.characters {
                    candidate
                        .characters
                        .insert(config.character_id, config.clone());
                }
                let catalog = self.current_catalog();
                let archive = self.current_archive();
                candidate
                    .validate(&catalog, &archive)
                    .map_err(|e| ScoringConfigUserError(e.to_string()))?;
                reply.text = format!(
                    "全局评分导入预检（尚未写入）\n修订{}；共{}个角色：新增{}、覆盖{}。保留包外角色；停用标记按包原值。\n来源：{}\n来源摘要：{}\n包字节摘要：{}\n配置规则：{}\n确认摘要：{}\n使用同一JSON原文：ww评分配置导入确认 {} <完整包JSON>\n任一模板/条件非法或修订变化时整包拒绝，不进行部分写入。",
                    snapshot.revision,
                    bundle.characters.len(),
                    bundle.characters.len() - existing,
                    existing,
                    stamp.source_revision,
                    stamp.source_sha256,
                    stamp.package_sha256,
                    SCORING_CONFIGURATION_VERSION,
                    stamp.reviewed_hash,
                    stamp.reviewed_hash
                );
                reply.owner = Some(owner);
            }
            ScoringConfigRequest::ImportApply {
                reviewed_hash,
                json,
            } => {
                ensure!(
                    valid_digest(&reviewed_hash),
                    ScoringConfigUserError("请提供64位小写确认摘要".into())
                );
                let bundle = self.bundle(&json)?;
                let owner = self.repository.resolve_owner(&native).await?;
                // Exact receipt replay precedes current-version precheck. A replay
                // is read-only even after an administrator resets the imported role.
                let saved = self
                    .repository
                    .scoring_config_import_receipt(&reviewed_hash)
                    .await?;
                let revision = saved
                    .as_ref()
                    .map_or(snapshot.revision, |receipt| receipt.stamp.expected_revision);
                let stamp = self.stamp(&owner, &json, &bundle, revision)?;
                ensure!(
                    stamp.reviewed_hash == reviewed_hash
                        && saved.as_ref().is_none_or(|receipt| receipt.stamp == stamp),
                    ScoringConfigUserError(
                        "确认摘要与包、操作者、来源或当前修订不一致，请重新预检".into()
                    )
                );
                let catalog = self.current_catalog();
                let archive = self.current_archive();
                let outcome = self
                    .repository
                    .apply_scoring_config_import(
                        &owner,
                        &catalog,
                        &archive,
                        &bundle,
                        &stamp,
                        Utc::now(),
                    )
                    .await?;
                reply.text = match outcome {
                    ScoringImportOutcome::Imported(receipt) => {
                        reply.revision = receipt.applied_revision;
                        format!(
                            "已原子导入{}个角色全局评分配置，修订{}。确认摘要{}。",
                            receipt.affected_characters,
                            receipt.applied_revision,
                            receipt.stamp.reviewed_hash
                        )
                    }
                    ScoringImportOutcome::AlreadyImported(receipt) => format!(
                        "该确认已在修订{}导入{}个角色；本次只读回放回执，不恢复之后重置或修改的配置。确认摘要{}。当前全局修订{}。",
                        receipt.applied_revision,
                        receipt.affected_characters,
                        receipt.stamp.reviewed_hash,
                        snapshot.revision
                    ),
                };
                reply.owner = Some(owner);
            }
            ScoringConfigRequest::Export(character) => {
                let characters = if let Some(name) = character {
                    let id = self.character(&name).await?;
                    vec![snapshot.characters.get(&id).cloned().ok_or_else(|| {
                        ScoringConfigUserError("该角色没有可导出的全局配置".into())
                    })?]
                } else {
                    snapshot.characters.values().cloned().collect()
                };
                ensure!(
                    !characters.is_empty(),
                    ScoringConfigUserError("当前没有可导出的全局评分覆盖".into())
                );
                let source_sha256 =
                    format!("{:x}", Sha256::digest(serde_json::to_vec(&characters)?));
                let bundle = ScoringImportBundle {
                    format_version: 1,
                    source_revision: format!("nuono-global-scoring-r{}", snapshot.revision),
                    source_sha256,
                    characters,
                };
                let bytes = serde_json::to_vec_pretty(&bundle)?;
                ensure!(
                    bytes.len() <= MAX_CONFIGURATION_BYTES,
                    ScoringConfigUserError("导出包超过1MiB，请按角色导出".into())
                );
                reply.text = format!(
                    "全局评分配置导出 · 修订{} · {}个角色。只含公开模板、条件和来源元数据，不含账号、UID、凭据或操作者身份。",
                    snapshot.revision,
                    bundle.characters.len()
                );
                reply.file = Some((
                    format!("ww-global-scoring-r{}.json", snapshot.revision),
                    bytes,
                ));
            }
        }
        self.active()?;
        if let Some(owner) = &reply.owner {
            self.repository.ensure_owner_current(owner).await?;
        }
        Ok(reply)
    }
    pub async fn deliver(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        reply: ScoringConfigReply,
    ) -> Result<()> {
        let service = self.clone();
        managed_delivery(
            &self.tasks,
            "scoring-config-delivery",
            async move {
                if let Some(owner) = &reply.owner {
                    target.validate_for_owner(owner)?;
                }
                service.verify_reply(&reply).await?;
                let mut text = reply.text.clone();
                if let Some((name, bytes)) = &reply.file {
                    match bot
                        .send_native_file_routed(
                            &target.route,
                            &target.target,
                            bytes.clone(),
                            name,
                            Some("application/json"),
                        )
                        .await?
                    {
                        FileDelivery::Sent { .. } => {}
                        FileDelivery::Unsupported | _ => {
                            text.push_str(
                                "\n当前平台不支持文件；以下分块提供完整JSON，请按顺序拼接：\n",
                            );
                            text.push_str(std::str::from_utf8(bytes)?);
                        }
                    }
                }
                for part in text_chunks(&text) {
                    service.verify_reply(&reply).await?;
                    bot.send_native_routed_notify(&target.route, &target.target, part.to_owned())
                        .await?;
                }
                Ok(())
            },
            None,
        )
        .await
    }
    async fn verify_reply(&self, reply: &ScoringConfigReply) -> Result<()> {
        self.active()?;
        self.repository
            .ensure_scoring_config_current(reply.revision)
            .await?;
        if let Some(owner) = &reply.owner {
            self.repository.ensure_owner_current(owner).await?;
            if let Some((binding, snapshot)) = &reply.preview {
                self.repository
                    .ensure_cached_character_current(owner, binding, snapshot)
                    .await?;
            }
        }
        self.active()
    }
    pub async fn send(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        text: String,
    ) -> Result<()> {
        let service = self.clone();
        managed_delivery(
            &self.tasks,
            "scoring-config-message",
            async move {
                for part in text_chunks(&text) {
                    service.active()?;
                    bot.send_native_routed_notify(&target.route, &target.target, part.to_owned())
                        .await?;
                }
                Ok(())
            },
            None,
        )
        .await
    }
}

fn text_chunks(mut text: &str) -> Vec<&str> {
    let mut chunks = Vec::new();
    while !text.is_empty() {
        let mut end = text.len().min(1800);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        if end < text.len()
            && let Some(newline) = text[..end].rfind('\n')
            && newline > 0
        {
            end = newline + 1;
        }
        chunks.push(&text[..end]);
        text = &text[end..];
    }
    chunks
}
