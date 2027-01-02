use super::{TeamConfigQuery, TeamConfigRequest, TeamConfigUserError, document};
use crate::{
    character_aliases::{CharacterNameResolver, normalize_alias},
    graphics::CardRenderer,
    native_delivery::{NativeNotificationTarget, managed_delivery},
    render::document::{PageRangeError, RenderedPage},
};
use anyhow::{Result, anyhow, ensure};
use nuono_plugin::{Bot, ImageSource, PluginTaskScope};
use std::{
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::oneshot;

pub type TeamConfigServiceHandle = Arc<Mutex<Option<Arc<TeamConfigService>>>>;

pub struct TeamConfigService {
    names: Arc<CharacterNameResolver>,
    renderer: Arc<CardRenderer>,
    tasks: Arc<PluginTaskScope>,
}

impl TeamConfigService {
    pub fn new(
        names: Arc<CharacterNameResolver>,
        renderer: Arc<CardRenderer>,
        tasks: Arc<PluginTaskScope>,
    ) -> Arc<Self> {
        Arc::new(Self {
            names,
            renderer,
            tasks,
        })
    }

    pub async fn query(self: &Arc<Self>, request: TeamConfigRequest) -> Result<RenderedPage> {
        ensure!(
            (1..=128).contains(&request.page),
            TeamConfigUserError("页码必须在1–128之间".into())
        );
        if let TeamConfigQuery::Character(name) = &request.query {
            ensure!(
                !normalize_alias(name).is_empty()
                    && name.len() <= 256
                    && name.chars().count() <= 64
                    && !name.chars().any(char::is_control),
                TeamConfigUserError("请使用有效的角色名或已登记的角色别名".into())
            );
        }
        let service = self.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(
            self.tasks.try_spawn("team-config-query", async move {
                let result = tokio::select! {
                    biased;
                    _ = send.closed() => return,
                    result = tokio::time::timeout(Duration::from_secs(60), service.run(request)) => {
                        result.unwrap_or_else(|_| Err(TeamConfigUserError("队友配置查询超时，请稍后重试".into()).into()))
                    }
                };
                let _ = send.send(result);
            }),
            "鸣潮插件已停用"
        );
        receive.await.map_err(|_| anyhow!("队友配置查询已取消"))?
    }

    async fn run(&self, request: TeamConfigRequest) -> Result<RenderedPage> {
        let ids = match &request.query {
            TeamConfigQuery::Character(name) => {
                Some(self.names.resolve(name).await.map_err(|_| {
                    TeamConfigUserError("未能识别该角色名称或别名，请核对后重试".into())
                })?)
            }
            _ => None,
        };
        // 每次查询读取同一份原子热重载快照，确保新增或覆盖的队友规则即时生效。
        let snap = self.renderer.runtime_data().snapshot();
        let archive = snap.team_config.clone();
        let catalog = snap.catalog.clone();
        let support = snap.damage.team_configuration_support();
        let doc = self
            .tasks
            .render("team-config-document", move || match request.query {
                TeamConfigQuery::Overview => Ok(document::overview(&archive, &catalog, &support)),
                TeamConfigQuery::Equipment => Ok(document::equipment(&archive, &catalog, &support)),
                TeamConfigQuery::Character(_) => document::character(
                    &archive,
                    &catalog,
                    &support,
                    ids.as_deref().unwrap_or_default(),
                ),
            })
            .await?;
        // Capability descriptions belong to this plugin instance. Avoid placing
        // them in the immutable wiki cache shared by public catalog documents.
        self.renderer
            .account_report(doc, request.page)
            .await
            .map_err(|error| {
                if let Some(page) = error.downcast_ref::<PageRangeError>() {
                    TeamConfigUserError(format!("当前资料共 {} 页，请选择有效页码", page.available))
                        .into()
                } else {
                    error
                }
            })
    }

    pub async fn deliver(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        page: RenderedPage,
        continuation: String,
    ) -> Result<()> {
        let confirmed = Arc::new(AtomicBool::new(false));
        let delivered = confirmed.clone();
        managed_delivery(
            &self.tasks,
            "team-config-delivery",
            async move {
                let segment = ImageSource::bytes(page.bytes).into_native_segment().await?;
                bot.send_native_routed_notify(&target.route, &target.target, vec![segment])
                    .await?;
                delivered.store(true, Ordering::Release);
                if !continuation.is_empty()
                    && bot
                        .send_native_routed_notify(&target.route, &target.target, continuation)
                        .await
                        .is_err()
                {
                    tracing::warn!("队友配置图片已发送，分页提示未确认完成");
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
        managed_delivery(&self.tasks, "team-config-delivery", delivery, None).await
    }
}
