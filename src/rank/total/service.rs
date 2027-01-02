use super::model::*;
use crate::{
    database::{AvatarIdentity, Binding, WwRepository},
    graphics::CardRenderer,
    identity::{NativeOwner, ResolvedOwner},
    integrations::public_content::total_rank::{
        TotalRankClient, TotalRankRequest, validate_source,
    },
    native_delivery::{NativeNotificationTarget, managed_delivery},
    rank::{SOURCE_RANK_VERSION, training::rank_card as training_rank_card},
    render::document::RenderedPage,
    user_avatar::AvatarStoreHandle,
};
use anyhow::{Result, anyhow, ensure};
use nuono_plugin::{
    Bot, Event, ImageSource, PluginConfigHandle, PluginHttpClient, PluginTaskScope,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Semaphore, oneshot};

pub type TotalRankServiceHandle = Arc<Mutex<Option<Arc<TotalRankService>>>>;

pub struct TotalRankPages {
    pub pages: Vec<RenderedPage>,
    proof: RankProof,
}

struct RankProof {
    owner: ResolvedOwner,
    binding: Option<Binding>,
    target: NativeNotificationTarget,
    source: String,
    token_digest: String,
}

pub struct TotalRankService {
    repository: WwRepository,
    http: PluginHttpClient,
    renderer: Arc<CardRenderer>,
    tasks: Arc<PluginTaskScope>,
    config: Option<PluginConfigHandle>,
    avatars: Mutex<Option<AvatarStoreHandle>>,
    permits: Arc<Semaphore>,
}

impl TotalRankService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        repository: WwRepository,
        http: PluginHttpClient,
        renderer: Arc<CardRenderer>,
        tasks: Arc<PluginTaskScope>,
        config: Option<PluginConfigHandle>,
    ) -> Arc<Self> {
        Arc::new(Self {
            repository,
            http,
            renderer,
            tasks,
            config,
            avatars: Mutex::new(None),
            permits: Arc::new(Semaphore::new(4)),
        })
    }

    pub fn with_avatars(self: Arc<Self>, avatars: AvatarStoreHandle) -> Arc<Self> {
        *self.avatars.lock().unwrap_or_else(|p| p.into_inner()) = Some(avatars);
        self
    }

    fn source(&self) -> Result<String> {
        let config = self.config.as_ref().map(PluginConfigHandle::snapshot);
        let base = config
            .as_ref()
            .and_then(|config| config.get("rank_base_url"))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| TotalRankUserError("暂未开启全服练度排行，请联系管理员开启。".into()))?;
        validate_source(base)
    }

    async fn token(&self) -> Result<Option<String>> {
        Ok(self
            .config
            .as_ref()
            .map(PluginConfigHandle::snapshot)
            .and_then(|c| {
                c.get("rank_service_token")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|token| !token.is_empty())
                    .map(ToOwned::to_owned)
            }))
    }

    pub async fn query(
        self: &Arc<Self>,
        bot: &Bot,
        event: &Event<'_>,
        query: TotalRankQuery,
    ) -> Result<TotalRankPages> {
        query.validate()?;
        let native = NativeOwner::from_event(event)?;
        let target = NativeNotificationTarget::from_event(event)?;
        let service = self.clone();
        let bot = bot.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("total-ranking-query", async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(60), service.run(bot, native, target, query)) => result.unwrap_or_else(|_| Err(TotalRankUserError("练度总排行查询超时，请稍后重试".into()).into())),
            };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("练度总排行查询已取消"))?
    }

    async fn run(
        &self,
        bot: Bot,
        native: NativeOwner,
        target: NativeNotificationTarget,
        query: TotalRankQuery,
    ) -> Result<TotalRankPages> {
        let _permit = tokio::time::timeout(Duration::from_secs(5), self.permits.acquire())
            .await
            .map_err(|_| TotalRankUserError("练度总排行查询繁忙，请稍后重试".into()))?
            .map_err(|_| anyhow!("练度总排行已关闭"))?;
        let owner = self.repository.resolve_owner(&native).await?;
        target.validate_for_owner(&owner)?;
        let binding = self.repository.default_binding_for_owner(&owner).await?;
        let source = self.source()?;
        let token = self
            .token()
            .await?
            .ok_or_else(|| TotalRankUserError("暂未开启全服练度排行，请联系管理员开启。".into()))?;
        let client = TotalRankClient::new(self.http.clone(), source.clone())?;
        let request = TotalRankRequest {
            page: query.page,
            page_num: 20,
            version: SOURCE_RANK_VERSION.into(),
            waves_id: binding
                .as_ref()
                .map(|binding| binding.game_uid.clone())
                .unwrap_or_default(),
        };
        let data = client.rank(&request, &token).await?;
        let proof = RankProof {
            owner,
            binding,
            target,
            source,
            token_digest: token_digest(&token),
        };
        drop(token);
        self.ensure_current(&proof).await?;
        let report = TotalRankReport {
            query,
            data,
            self_uid: proof
                .binding
                .as_ref()
                .map(|binding| binding.game_uid.clone()),
        };
        let catalog = self.renderer.catalog();
        let card_data = training_rank_card::build_global_training_rank_data(&report, &catalog);
        let player_avatars = self.load_self_avatar(&bot, &proof.owner, &card_data).await;
        let rendered = self
            .renderer
            .training_rank_card(card_data, player_avatars)
            .await?;
        self.ensure_current(&proof).await?;
        Ok(TotalRankPages {
            pages: vec![rendered],
            proof,
        })
    }

    /// 若查询者本人出现在本页全服总榜中，为其加载真实平台头像（限时 3 秒，其他玩家回退首字徽章）。
    async fn load_self_avatar(
        &self,
        bot: &Bot,
        caller: &ResolvedOwner,
        data: &training_rank_card::TrainingRankCardData,
    ) -> BTreeMap<String, nuono_canvas::Image> {
        let mut avatars = BTreeMap::new();
        let Some(self_key) = data
            .rows
            .iter()
            .chain(data.self_row.iter())
            .find(|r| r.is_self)
            .map(|r| r.avatar_key.clone())
        else {
            return avatars;
        };
        let Some(store) = self
            .avatars
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .and_then(|h| h.lock().unwrap_or_else(|p| p.into_inner()).clone())
        else {
            return avatars;
        };
        let subject = AvatarIdentity {
            route: caller.native().route().clone(),
            identity: caller.native().identity().clone(),
        };
        if let Ok(Ok(frame)) = tokio::time::timeout(
            Duration::from_secs(3),
            store.read(bot, subject, None, false),
        )
        .await
            && let Some(img) = frame.real_image()
            && let Ok(img) =
                nuono_canvas::Image::from_rgba8(img.width(), img.height(), img.as_raw().to_vec())
        {
            avatars.insert(self_key, img);
        }
        avatars
    }

    async fn ensure_current(&self, proof: &RankProof) -> Result<()> {
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        proof.target.validate_for_owner(&proof.owner)?;
        self.repository.ensure_owner_current(&proof.owner).await?;
        ensure!(
            self.repository
                .default_binding_for_owner(&proof.owner)
                .await?
                == proof.binding,
            TotalRankUserError("当前默认绑定UID已变化，请重新查询".into())
        );
        ensure!(
            self.source()? == proof.source,
            TotalRankUserError("练度总排行来源已变化，请重新查询".into())
        );
        ensure!(
            self.token().await?.as_deref().map(token_digest).as_deref()
                == Some(proof.token_digest.as_str()),
            TotalRankUserError("练度总排行授权已变化，请重新查询".into())
        );
        self.repository.ensure_owner_current(&proof.owner).await?;
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        Ok(())
    }

    pub async fn deliver(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        mut pages: TotalRankPages,
    ) -> Result<()> {
        ensure!(target == pages.proof.target, "练度总排行消息目标已变化");
        let service = self.clone();
        let confirmed = Arc::new(AtomicUsize::new(0));
        let sent = confirmed.clone();
        let count = pages.pages.len();
        let result = managed_delivery(
            &self.tasks,
            "total-ranking-delivery",
            async move {
                for page in &mut pages.pages {
                    let segment = ImageSource::bytes(std::mem::take(&mut page.bytes))
                        .into_native_segment()
                        .await?;
                    service.ensure_current(&pages.proof).await?;
                    bot.send_native_routed_notify(&target.route, &target.target, vec![segment])
                        .await?;
                    sent.fetch_add(1, Ordering::Release);
                }
                Ok(())
            },
            None,
        )
        .await;
        let count_sent = confirmed.load(Ordering::Acquire);
        if count > 0 && count_sent == count {
            return Ok(());
        }
        if result.is_err() && count_sent > 0 {
            return Err(TotalRankUserError(format!(
                "练度总排行仅确认发送{count_sent}/{count}张图片，完整明细尚未全部送达，请重新查询"
            ))
            .into());
        }
        result
    }

    pub async fn send<F>(&self, delivery: F) -> Result<()>
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        managed_delivery(&self.tasks, "total-ranking-reply", delivery, None).await
    }
}

fn token_digest(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}
