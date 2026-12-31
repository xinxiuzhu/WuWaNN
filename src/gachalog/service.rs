//! 抽卡记录业务服务：维护数据集并发锁、导入合并与 JSON 导出。
use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use anyhow::{Result, anyhow, bail, ensure};
use chrono::Utc;
use nuono_plugin::{Event, plugin::PluginTaskScope};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex as AsyncMutex, Semaphore, oneshot};

use super::{
    formats::{export_wwuid, parse_import},
    mcgf::{build_mcgf_import_document, fetch_mcgf_json, parse_mcgf_response},
    model::{ImportDocument, MAX_DOCUMENT_BYTES, selector_uid, validate_selector},
};
use crate::{
    database::{
        GachaEditDelta, GachaImportOutcome, GachaMutationOutcome, GachaOwner, GachaSnapshot,
        WwRepository,
    },
    integrations::kuro::{GachaClient, GachaLink},
};

pub struct GachaService {
    repository: WwRepository,
    client: Arc<GachaClient>,
    tasks: Arc<PluginTaskScope>,
    admission: Arc<Semaphore>,
    workers: Semaphore,
    locks: Mutex<HashMap<String, Weak<AsyncMutex<()>>>>,
}

pub type GachaServiceHandle = Arc<Mutex<Option<Arc<GachaService>>>>;

pub struct GachaFileImport {
    pub game_uid: String,
    pub outcome: GachaImportOutcome,
}

/// 鸣潮工坊导入结果，携带实际合并状态与跳过卡池提示。
pub struct GachaMcgfImport {
    pub game_uid: String,
    pub outcome: Option<GachaImportOutcome>,
    pub source_five_stars: usize,
    pub added_pulls: usize,
    pub skipped_pools: Vec<String>,
    pub rebuilt_without_local: bool,
    pub empty_remote: bool,
}

impl GachaService {
    pub(crate) fn tasks(&self) -> Arc<PluginTaskScope> {
        self.tasks.clone()
    }
    pub fn new(
        repository: WwRepository,
        client: Arc<GachaClient>,
        tasks: Arc<PluginTaskScope>,
    ) -> Arc<Self> {
        Arc::new(Self {
            repository,
            client,
            tasks,
            admission: Arc::new(Semaphore::new(8)),
            workers: Semaphore::new(2),
            locks: Mutex::new(HashMap::new()),
        })
    }

    async fn managed<T: Send + 'static>(
        self: &Arc<Self>,
        name: &'static str,
        operation: impl Future<Output = Result<T>> + Send + 'static,
    ) -> Result<T> {
        let admitted = self
            .admission
            .clone()
            .try_acquire_owned()
            .map_err(|_| anyhow!("抽卡操作繁忙，请稍后重试"))?;
        let service = self.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(
            self.tasks.try_spawn(name, async move {
                let _admitted = admitted;
                let job = async {
                    let _worker = service
                        .workers
                        .acquire()
                        .await
                        .map_err(|_| anyhow!("抽卡操作已停止"))?;
                    ensure!(!service.tasks.is_closed(), "鸣潮插件已停用");
                    operation.await
                };
                let result = tokio::select! {
                    biased;
                    _ = send.closed() => return,
                    result = tokio::time::timeout(Duration::from_secs(120),job) =>
                        result.unwrap_or_else(|_| Err(anyhow!("抽卡操作超时，请查询结果后重试"))),
                };
                let _ = send.send(result);
            }),
            "鸣潮插件已停用"
        );
        receive
            .await
            .map_err(|_| anyhow!("抽卡操作已取消或插件已停用"))?
    }

    fn dataset_lock(&self, owner: &GachaOwner, uid: &str) -> Result<Arc<AsyncMutex<()>>> {
        validate_selector(uid)?;
        let key = format!("{}:{uid}", owner.key()?);
        let mut locks = self
            .locks
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
            return Ok(lock);
        }
        ensure!(locks.len() < 128, "抽卡操作繁忙，请稍后重试");
        let lock = Arc::new(AsyncMutex::new(()));
        locks.insert(key, Arc::downgrade(&lock));
        Ok(lock)
    }

    pub async fn import_bytes(
        self: &Arc<Self>,
        owner: GachaOwner,
        uid: String,
        bytes: Vec<u8>,
    ) -> Result<GachaImportOutcome> {
        Ok(self
            .import_owned_bytes(owner, Some(uid), bytes)
            .await?
            .outcome)
    }

    /// An unbound owner may import their own JSON using the UID declared in the validated file.
    pub async fn import_owned_bytes(
        self: &Arc<Self>,
        owner: GachaOwner,
        expected_uid: Option<String>,
        bytes: Vec<u8>,
    ) -> Result<GachaFileImport> {
        ensure!(
            bytes.len() <= MAX_DOCUMENT_BYTES,
            "抽卡文件超过 16 MiB 限制"
        );
        let service = self.clone();
        self.managed("gacha-import", async move {
            let digest = hash(&bytes);
            let document = service
                .tasks
                .render("gacha-normalize", move || parse_import(&bytes))
                .await?;
            ensure!(
                expected_uid
                    .as_deref()
                    .is_none_or(|uid| selector_uid(uid) == document.uid),
                "抽卡文件 UID 与目标 UID 不一致"
            );
            let uid = expected_uid.unwrap_or_else(|| document.uid.clone());
            let lock = service.dataset_lock(&owner, &uid)?;
            let _guard = lock.lock().await;
            let outcome = service
                .import_document(&owner, &uid, document, Some(digest))
                .await?;
            Ok(GachaFileImport {
                game_uid: uid,
                outcome,
            })
        })
        .await
    }

    pub async fn import_link(
        self: &Arc<Self>,
        owner: GachaOwner,
        uid: String,
        input: String,
    ) -> Result<GachaImportOutcome> {
        let link = GachaLink::parse(&input)?;
        // Drop the supplied URL promptly. Only the validated secret remains while querying.
        drop(input);
        self.import_parsed_link(owner, uid, link).await
    }

    /// 使用已解析校验过的 `GachaLink` 拉取官方抽卡记录并合并落库（供链接导入与云鸣潮刷新复用）。
    pub async fn import_parsed_link(
        self: &Arc<Self>,
        owner: GachaOwner,
        uid: String,
        link: GachaLink,
    ) -> Result<GachaImportOutcome> {
        let service = self.clone();
        self.managed("gacha-refresh", async move {
            let lock = service.dataset_lock(&owner, &uid)?;
            let _guard = lock.lock().await;
            let document = service.client.fetch(&link, selector_uid(&uid)).await?;
            drop(link);
            service.import_document(&owner, &uid, document, None).await
        })
        .await
    }

    /// 从微信小程序「鸣潮工坊」拉取历史五星记录，与本地快照做安全锚点合并后落库。
    pub async fn import_mcgf(
        self: &Arc<Self>,
        owner: GachaOwner,
        uid: String,
    ) -> Result<GachaMcgfImport> {
        let service = self.clone();
        self.managed("gacha-import-mcgf", async move {
            let lock = service.dataset_lock(&owner, &uid)?;
            let _guard = lock.lock().await;
            let raw_uid = selector_uid(&uid).to_owned();
            let Some(payload) = fetch_mcgf_json(&raw_uid).await? else {
                return Ok(GachaMcgfImport {
                    game_uid: uid,
                    outcome: None,
                    source_five_stars: 0,
                    added_pulls: 0,
                    skipped_pools: Vec::new(),
                    rebuilt_without_local: false,
                    empty_remote: true,
                });
            };
            let parsed = Arc::new(
                service
                    .tasks
                    .render("gacha-mcgf-parse", move || parse_mcgf_response(&payload))
                    .await?,
            );
            for _ in 0..3 {
                ensure!(!service.tasks.is_closed(), "鸣潮插件已停用");
                let snapshot = service
                    .repository
                    .gacha_snapshot(&owner, &uid, true)
                    .await?;
                let parsed_for_build = parsed.clone();
                let snapshot_for_build = snapshot.clone();
                let merged = service
                    .tasks
                    .render("gacha-mcgf-align", move || {
                        build_mcgf_import_document(&snapshot_for_build, &parsed_for_build)
                    })
                    .await?;
                if merged.added_pulls == 0 {
                    return Ok(GachaMcgfImport {
                        game_uid: uid,
                        outcome: None,
                        source_five_stars: merged.source_five_stars,
                        added_pulls: 0,
                        skipped_pools: merged.skipped_pools,
                        rebuilt_without_local: merged.rebuilt_without_local,
                        empty_remote: false,
                    });
                }
                let repository = service.repository.clone();
                let doc = merged.document;
                let plan = service
                    .tasks
                    .render("gacha-mcgf-plan", move || {
                        repository.prepare_gacha_import(&snapshot, &doc)
                    })
                    .await?;
                ensure!(!service.tasks.is_closed(), "鸣潮插件已停用");
                let outcome = service
                    .repository
                    .apply_gacha_import(&plan, plan.base_revision, Utc::now())
                    .await?;
                if !matches!(outcome, GachaImportOutcome::Conflict { .. }) {
                    return Ok(GachaMcgfImport {
                        game_uid: uid,
                        outcome: Some(outcome),
                        source_five_stars: merged.source_five_stars,
                        added_pulls: merged.added_pulls,
                        skipped_pools: merged.skipped_pools,
                        rebuilt_without_local: merged.rebuilt_without_local,
                        empty_remote: false,
                    });
                }
            }
            bail!("抽卡记录持续更新，本次工坊导入未完成，请重试")
        })
        .await
    }

    async fn import_document(
        &self,
        owner: &GachaOwner,
        uid: &str,
        document: ImportDocument,
        source_hash: Option<String>,
    ) -> Result<GachaImportOutcome> {
        let document = Arc::new(document);
        for _ in 0..3 {
            ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
            let snapshot = self.repository.gacha_snapshot(owner, uid, true).await?;
            let repository = self.repository.clone();
            let document = document.clone();
            let source_hash = source_hash.clone();
            let plan = self
                .tasks
                .render("gacha-merge", move || {
                    let plan = repository.prepare_gacha_import(&snapshot, &document)?;
                    match source_hash {
                        Some(hash) => plan.with_source_hash(&hash),
                        None => Ok(plan),
                    }
                })
                .await?;
            ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
            let outcome = self
                .repository
                .apply_gacha_import(&plan, plan.base_revision, Utc::now())
                .await?;
            if !matches!(outcome, GachaImportOutcome::Conflict { .. }) {
                return Ok(outcome);
            }
            // 版本冲突后仅基于本地最新快照重算合并，不重复发起外部请求。
        }
        bail!("抽卡记录持续更新，本次未完成导入，请重试")
    }

    pub async fn snapshot(
        self: &Arc<Self>,
        owner: GachaOwner,
        uid: String,
    ) -> Result<GachaSnapshot> {
        let service = self.clone();
        self.managed("gacha-read", async move {
            service.repository.gacha_snapshot(&owner, &uid, false).await
        })
        .await
    }

    pub async fn export(self: &Arc<Self>, owner: GachaOwner, uid: String) -> Result<Vec<u8>> {
        let service = self.clone();
        self.managed("gacha-export", async move {
            let snapshot = service
                .repository
                .gacha_snapshot(&owner, &uid, false)
                .await?;
            service
                .tasks
                .render("gacha-export-json", move || {
                    let pulls = snapshot
                        .records
                        .iter()
                        .map(|record| record.export_pull_with_ref(snapshot.binding_id))
                        .collect::<Result<Vec<_>>>()?;
                    export_wwuid(&snapshot.game_uid, &pulls, Utc::now())
                })
                .await
        })
        .await
    }

    pub async fn mutate(
        self: &Arc<Self>,
        owner: GachaOwner,
        uid: String,
        revision: i64,
        changes: Vec<GachaEditDelta>,
    ) -> Result<GachaMutationOutcome> {
        let service = self.clone();
        self.managed("gacha-edit", async move {
            let lock = service.dataset_lock(&owner, &uid)?;
            let _guard = lock.lock().await;
            service
                .repository
                .mutate_gacha_records(&owner, &uid, revision, &changes, Utc::now())
                .await
        })
        .await
    }
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Use the event's native actor, including its scheme and app namespace. Never use a mention.
pub fn owner_from_event(event: &Event<'_>) -> Result<GachaOwner> {
    let native = crate::identity::NativeOwner::from_event(event)?;
    Ok(GachaOwner {
        route: native.route().clone(),
        identity: native.identity().clone(),
    })
}
