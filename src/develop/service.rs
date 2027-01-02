use super::{
    DevelopData, DevelopEvidence, DevelopMode, DevelopRequest, DevelopSnapshot, DevelopUserError,
    calculator, card, model::DevelopRoleInput,
};
use crate::{
    bind::LoginService,
    catalog::CatalogKind,
    character_aliases::CharacterNameResolver,
    database::{Binding, CharacterSnapshot, WwRepository},
    graphics::CardRenderer,
    identity::{NativeOwner, ResolvedOwner},
    native_delivery::{NativeNotificationTarget, managed_delivery},
    overview::OverviewProof,
    render::document::RenderedPage,
};
use anyhow::{Result, anyhow, ensure};
use nuono_plugin::{Bot, Event, ImageSource, PluginTaskScope};
use std::{
    collections::BTreeSet,
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::oneshot;

pub type DevelopServiceHandle = Arc<Mutex<Option<Arc<DevelopService>>>>;
pub struct DevelopPage {
    pub rendered: RenderedPage,
    owner: ResolvedOwner,
    requested_uid: Option<String>,
    evidence: DevelopEvidence,
}
pub struct DevelopService {
    repository: WwRepository,
    login: Arc<LoginService>,
    catalog: crate::utils::hot_data::CatalogHandle,
    names: Arc<CharacterNameResolver>,
    renderer: Arc<CardRenderer>,
    tasks: Arc<PluginTaskScope>,
}

/// Read only the active roster rows for the requested one or two roles. Gender
/// alternatives are supplied by the catalog; never search other Rover elements.
pub(crate) async fn cached_inputs(
    repository: &WwRepository,
    owner: &ResolvedOwner,
    binding: Option<&Binding>,
    groups: &[Vec<u32>],
) -> Result<(Vec<DevelopRoleInput>, Vec<CharacterSnapshot>)> {
    ensure!(
        (1..=2).contains(&groups.len()) && groups.iter().all(|ids| (1..=2).contains(&ids.len())),
        "培养角色范围无效"
    );
    let ids: Vec<_> = groups.iter().flatten().copied().collect();
    let mut entries = match binding {
        Some(binding) => repository.cached_characters(owner, binding, &ids).await?,
        None => Vec::new(),
    };
    let mut inputs = Vec::with_capacity(groups.len());
    let mut cached = Vec::with_capacity(groups.len());
    for group in groups {
        let position = entries
            .iter()
            .position(|entry| group.contains(&entry.summary.role_id) && entry.snapshot.is_some())
            .or_else(|| {
                entries
                    .iter()
                    .position(|entry| group.contains(&entry.summary.role_id))
            });
        let entry = position.map(|index| entries.remove(index));
        let role_id = entry
            .as_ref()
            .map_or(group[0], |entry| entry.summary.role_id);
        let snapshot = entry.and_then(|entry| entry.snapshot);
        if let Some(snapshot) = &snapshot {
            ensure!(
                snapshot.detail.role.role_id == role_id,
                "培养缓存角色 ID 不一致"
            );
        }
        inputs.push(DevelopRoleInput {
            role_id,
            detail: snapshot.as_ref().map(|snapshot| snapshot.detail.clone()),
            checked_at: snapshot.as_ref().map(|snapshot| snapshot.checked_at),
            unlocked_nodes: None,
            live_detail: false,
        });
        if let Some(snapshot) = snapshot {
            cached.push(snapshot);
        }
    }
    Ok((inputs, cached))
}

impl DevelopService {
    pub fn new(
        repository: WwRepository,
        login: Arc<LoginService>,
        catalog: impl Into<crate::utils::hot_data::CatalogHandle>,
        names: Arc<CharacterNameResolver>,
        renderer: Arc<CardRenderer>,
        tasks: Arc<PluginTaskScope>,
    ) -> Arc<Self> {
        Arc::new(Self {
            repository,
            login,
            catalog: catalog.into(),
            names,
            renderer,
            tasks,
        })
    }
    pub async fn query(
        self: &Arc<Self>,
        event: &Event<'_>,
        request: DevelopRequest,
    ) -> Result<DevelopPage> {
        ensure!(
            (1..=2).contains(&request.names.len()) && (1..=128).contains(&request.page),
            DevelopUserError("培养角色数量或页码无效".into())
        );
        if let Some(uid) = &request.uid {
            ensure!(
                (1..=20).contains(&uid.len()) && uid.bytes().all(|b| b.is_ascii_digit()),
                DevelopUserError("UID 必须为 1–20 位数字".into())
            );
        }
        let native = NativeOwner::from_event(event)?;
        let target = NativeNotificationTarget::from_event(event)?;
        let service = self.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("develop-query", async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(60), service.run(native, target, request)) => {
                    result.unwrap_or_else(|_| Err(DevelopUserError("培养查询超时，请稍后重试或添加本地参数".into()).into()))
                }
            };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("培养查询已取消"))?
    }

    async fn binding(&self, owner: &ResolvedOwner, uid: Option<&str>) -> Result<Option<Binding>> {
        match uid {
            Some(uid) => self.repository.binding_for_owner(owner, uid).await,
            None => self.repository.default_binding_for_owner(owner).await,
        }
    }
    async fn local_snapshot(
        &self,
        owner: &ResolvedOwner,
        uid: Option<&str>,
        groups: &[Vec<u32>],
        note: &str,
    ) -> Result<DevelopSnapshot> {
        let binding = self.binding(owner, uid).await?;
        ensure!(
            uid.is_none() || binding.is_some(),
            DevelopUserError("该 UID 尚未绑定，请先登录或绑定自己的账号".into())
        );
        let proof = if let Some(binding) = &binding {
            let bound = self
                .repository
                .bound_account(owner, &binding.game_uid)
                .await?;
            if let Some(bound) = bound {
                ensure!(
                    &bound.binding == binding,
                    DevelopUserError("账号绑定已更新，请重新查询".into())
                );
                Some(OverviewProof {
                    account: bound.account,
                    uid: binding.game_uid.clone(),
                    server_id: binding.server_id.clone(),
                })
            } else {
                None
            }
        } else {
            None
        };
        let (inputs, cached) =
            cached_inputs(&self.repository, owner, binding.as_ref(), groups).await?;
        let catalog = self.catalog.get();
        let note = note.to_owned();
        let report = self
            .tasks
            .render("develop-local-materials", move || {
                let mut report = calculator::calculate(&catalog, &inputs)?;
                report.notes.push(note);
                Ok(report)
            })
            .await?;
        Ok(DevelopSnapshot {
            data: DevelopData::Static(report),
            evidence: DevelopEvidence {
                binding,
                proof,
                cached,
            },
        })
    }

    async fn run(
        &self,
        native: NativeOwner,
        target: NativeNotificationTarget,
        request: DevelopRequest,
    ) -> Result<DevelopPage> {
        let owner = self.login.owner_for_native(&native).await?;
        target.validate_for_owner(&owner)?;
        let mut groups = Vec::with_capacity(request.names.len());
        let mut seen = BTreeSet::new();
        let mut seen_forms = BTreeSet::new();
        let pairs = [[1501, 1502], [1604, 1605], [1406, 1408], [1309, 1310]];
        for name in &request.names {
            let ids = self
                .names
                .resolve(name)
                .await
                .map_err(|_| DevelopUserError(format!("未找到角色“{name}”，请检查角色名称")))?;
            ensure!(
                (1..=2).contains(&ids.len()),
                DevelopUserError("请指定漂泊者的具体元素形态（如光主、暗主、风主、雷主）".into())
            );
            let pair = pairs.iter().find(|pair| pair.contains(&ids[0]));
            ensure!(
                ids.len() == 1 || pair.is_some_and(|pair| ids.iter().all(|id| pair.contains(id))),
                DevelopUserError("请指定同元素形态的明确角色".into())
            );
            let form = pair.map_or(ids[0], |pair| pair[0]);
            ensure!(
                seen_forms.insert(form),
                DevelopUserError("男女漂泊者的同元素形态只计算一次".into())
            );
            let catalog = self.catalog.get();
            for id in &ids {
                ensure!(
                    catalog.entry_for(CatalogKind::Character, *id).is_some(),
                    DevelopUserError("该角色没有可用的培养目录".into())
                );
                ensure!(
                    seen.insert(*id),
                    DevelopUserError("培养列表包含重复角色或同形态角色".into())
                );
            }
            groups.push(ids);
        }
        let snapshot = if request.mode == DevelopMode::Local {
            self.local_snapshot(
                &owner,
                request.uid.as_deref(),
                &groups,
                "按本人已存面板估算；没有库存数据，未扣除已持有材料。",
            )
            .await?
        } else {
            match self
                .login
                .develop_for_owner(
                    &owner,
                    request.uid.as_deref(),
                    &groups,
                    self.catalog.get(),
                    self.tasks.clone(),
                )
                .await
            {
                Ok(Some(snapshot)) => snapshot,
                Ok(None) => {
                    self.local_snapshot(
                        &owner,
                        request.uid.as_deref(),
                        &groups,
                        "没有默认绑定账号，按目录起始状态估算；未读取库存。",
                    )
                    .await?
                }
                Err(_) => {
                    self.local_snapshot(
                        &owner,
                        request.uid.as_deref(),
                        &groups,
                        "在线培养读取未完成，改用当前本人缓存或目录估算；未读取库存。",
                    )
                    .await?
                }
            }
        };
        ensure!(
            request.page == 1,
            DevelopUserError("培养规划已合并为完整一图流，无需翻页".into())
        );
        let evidence = snapshot.evidence;
        let uid = evidence
            .binding
            .as_ref()
            .map(|binding| binding.game_uid.clone());
        let catalog = self.catalog.get();
        let card_data = self
            .tasks
            .render("develop-card-data", move || {
                Ok(match snapshot.data {
                    DevelopData::Static(report) => {
                        card::build_static_card_data(uid.as_deref(), &report)
                    }
                    DevelopData::Estimate { inputs, note } => {
                        let mut report = calculator::calculate(&catalog, &inputs)?;
                        report.notes.push(note);
                        card::build_static_card_data(uid.as_deref(), &report)
                    }
                    DevelopData::Online { cost, plan } => card::build_online_card_data(
                        uid.as_deref().unwrap_or(""),
                        &cost,
                        &plan,
                        &catalog,
                    ),
                })
            })
            .await?;
        let rendered = self.renderer.develop_card(card_data).await?;
        self.ensure_current(&owner, request.uid.as_deref(), &evidence)
            .await?;
        Ok(DevelopPage {
            rendered,
            owner,
            requested_uid: request.uid,
            evidence,
        })
    }

    async fn ensure_current(
        &self,
        owner: &ResolvedOwner,
        uid: Option<&str>,
        evidence: &DevelopEvidence,
    ) -> Result<()> {
        self.login.ensure_owner_current(owner).await?;
        let current = self.binding(owner, uid).await?;
        let matches = if uid.is_some() {
            match (current.as_ref(), evidence.binding.as_ref()) {
                (Some(current), Some(expected)) => {
                    current.owner_user_id == expected.owner_user_id
                        && current.game_uid == expected.game_uid
                        && current.server_id == expected.server_id
                }
                (None, None) => true,
                _ => false,
            }
        } else {
            current == evidence.binding
        };
        ensure!(
            matches,
            DevelopUserError("账号绑定已更新，请重新查询培养材料".into())
        );
        if let Some(proof) = &evidence.proof {
            self.login
                .ensure_overview_current(owner, uid, proof)
                .await
                .map_err(|_| DevelopUserError("账号登录状态已更新，请重新查询培养材料".into()))?;
        }
        if let Some(binding) = &evidence.binding {
            for snapshot in &evidence.cached {
                self.repository
                    .ensure_cached_character_for_binding_current(owner, binding, snapshot)
                    .await
                    .map_err(|_| DevelopUserError("角色缓存已更新，请重新查询培养材料".into()))?;
            }
        }
        self.login.ensure_owner_current(owner).await
    }

    pub async fn deliver(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        page: DevelopPage,
        continuation: Option<String>,
    ) -> Result<()> {
        let service = self.clone();
        let confirmed = Arc::new(AtomicBool::new(false));
        let delivered = confirmed.clone();
        managed_delivery(
            &self.tasks,
            "develop-delivery",
            async move {
                let segment = ImageSource::bytes(page.rendered.bytes)
                    .into_native_segment()
                    .await?;
                target.validate_for_owner(&page.owner)?;
                service
                    .ensure_current(&page.owner, page.requested_uid.as_deref(), &page.evidence)
                    .await?;
                bot.send_native_routed_notify(&target.route, &target.target, vec![segment])
                    .await?;
                delivered.store(true, Ordering::Release);
                if let Some(text) = continuation {
                    if service
                        .ensure_current(&page.owner, page.requested_uid.as_deref(), &page.evidence)
                        .await
                        .is_err()
                    {
                        return Ok(());
                    }
                    target.validate_for_owner(&page.owner)?;
                    if bot
                        .send_native_routed_notify(&target.route, &target.target, text)
                        .await
                        .is_err()
                    {
                        tracing::warn!("培养图片已发送，分页提示未确认完成");
                    }
                }
                Ok(())
            },
            Some(confirmed),
        )
        .await
    }

    pub async fn send<F>(&self, delivery: F) -> Result<()>
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        managed_delivery(&self.tasks, "develop-delivery", delivery, None).await
    }
}
