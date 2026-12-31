use super::{HelpEntry, HelpQuery, HelpRequest, HelpSection, HelpUserError, card};
use crate::{
    graphics::CardRenderer,
    native_delivery::{NativeNotificationTarget, managed_delivery},
    render::document::{PageRangeError, RenderedPage},
    update::UpdateHistory,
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

pub type HelpCatalogHandle = Arc<Mutex<Vec<HelpEntry>>>;
pub type HelpServiceHandle = Arc<Mutex<Option<Arc<HelpService>>>>;

pub struct HelpService {
    entries: HelpCatalogHandle,
    renderer: Arc<CardRenderer>,
    tasks: Arc<PluginTaskScope>,
    history: Arc<UpdateHistory>,
}

impl HelpService {
    pub fn new(
        entries: HelpCatalogHandle,
        renderer: Arc<CardRenderer>,
        tasks: Arc<PluginTaskScope>,
        history: Arc<UpdateHistory>,
    ) -> Arc<Self> {
        Arc::new(Self {
            entries,
            renderer,
            tasks,
            history,
        })
    }

    pub async fn query(
        self: &Arc<Self>,
        request: HelpRequest,
        prefix: String,
    ) -> Result<RenderedPage> {
        ensure!(
            (1..=128).contains(&request.page) && prefix.len() <= 256,
            HelpUserError("页码或命令前缀无效".into())
        );
        let service = self.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("help-query", async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(30), service.run(request, prefix)) => {
                    result.unwrap_or_else(|_| Err(HelpUserError("帮助查询超时，请稍后重试".into()).into()))
                }
            };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("帮助查询已取消"))?
    }

    async fn run(&self, request: HelpRequest, prefix: String) -> Result<RenderedPage> {
        match request.query {
            HelpQuery::Commands(section) => {
                ensure!(
                    request.page == 1,
                    HelpUserError("帮助已合并为完整一图流，无需翻页".into())
                );
                let entries = self
                    .entries
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                let data = self
                    .tasks
                    .render("help-card-data", move || {
                        Ok(card::build_help_card_data(
                            &entries, section, &prefix, None, None,
                        ))
                    })
                    .await?;
                self.renderer.help_card(data).await
            }
            HelpQuery::Replacement => {
                ensure!(
                    request.page == 1,
                    HelpUserError("替换帮助已合并为完整一图流，无需翻页".into())
                );
                let entries = self
                    .entries
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                let data = self
                    .tasks
                    .render("replacement-help-card-data", move || {
                        let filtered: Vec<_> = entries
                            .into_iter()
                            .filter(|entry| {
                                entry.permission == nuono_plugin::PermissionLevel::Everyone
                                    && (entry.usage.contains("面板")
                                        || entry.usage.contains("权重")
                                        || entry.usage.contains("伤害")
                                        || entry.usage.contains("PK")
                                        || entry.description.contains("比较")
                                        || entry.description.contains("模拟"))
                            })
                            .collect();
                        Ok(card::build_help_card_data(
                            &filtered,
                            HelpSection::User,
                            &prefix,
                            Some("面板替换与模拟帮助"),
                            Some("替换、模拟与极限模板仅作用于本次计算展示，不会修改本人原面板缓存，也不自动上传。"),
                        ))
                    })
                    .await?;
                self.renderer.help_card(data).await
            }
            HelpQuery::Updates => {
                let history = self.history.clone();
                self.renderer
                    .update_history_card(history, request.page)
                    .await
                    .map_err(|error| {
                        if let Some(page) = error.downcast_ref::<PageRangeError>() {
                            HelpUserError(format!(
                                "当前更新记录共 {} 页，请选择有效页码",
                                page.available
                            ))
                            .into()
                        } else {
                            error
                        }
                    })
            }
        }
    }

    pub async fn deliver(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        page: RenderedPage,
        continuation: Option<String>,
    ) -> Result<()> {
        let confirmed = Arc::new(AtomicBool::new(false));
        let delivered = confirmed.clone();
        managed_delivery(
            &self.tasks,
            "help-delivery",
            async move {
                let segment = ImageSource::bytes(page.bytes).into_native_segment().await?;
                bot.send_native_routed_notify(&target.route, &target.target, vec![segment])
                    .await?;
                delivered.store(true, Ordering::Release);
                if let Some(text) = continuation
                    && bot
                        .send_native_routed_notify(&target.route, &target.target, text)
                        .await
                        .is_err()
                {
                    tracing::warn!("帮助图片已发送，分页提示未确认完成");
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
        managed_delivery(&self.tasks, "help-delivery", delivery, None).await
    }
}
