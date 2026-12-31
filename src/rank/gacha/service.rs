use super::{
    model::*,
    rank_card::{self, GachaRankCardData},
};
use crate::{
    database::{
        AvatarIdentity, Binding, WwRepository,
        gacha_rank::{GachaRankCandidates, GachaRankDataset},
    },
    gachalog::analysis::analyze_pulls,
    graphics::CardRenderer,
    identity::{NativeOwner, ResolvedOwner},
    integrations::public_content::gacha_rank::{
        GachaRankClient, GachaRankRequest, RemoteGachaRankData, validate_source,
    },
    native_delivery::{NativeNotificationTarget, managed_delivery},
    render::document::RenderedPage,
    user_avatar::AvatarStoreHandle,
};
use anyhow::{Result, anyhow, ensure};
use nuono_plugin::{
    Bot, Event, ImageSource, PluginConfigHandle, PluginHttpClient, PluginTaskScope,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{Semaphore, oneshot},
    task::JoinSet,
};

pub type GachaRankServiceHandle = Arc<Mutex<Option<Arc<GachaRankService>>>>;
pub struct GachaRankPages {
    pub pages: Vec<RenderedPage>,
    proof: RankProof,
}
struct RankProof {
    owner: ResolvedOwner,
    binding: Option<Binding>,
    native_target: NativeNotificationTarget,
    group: Option<NativeNotificationTarget>,
    scope: GachaRankScope,
    candidates: Option<String>,
    requires_login: bool,
    source: Option<String>,
    token_digest: Option<String>,
}
struct CachedStats {
    dataset: GachaRankDataset,
    stats: Arc<DatasetStats>,
}
pub struct GachaRankService {
    repository: WwRepository,
    http: PluginHttpClient,
    renderer: Arc<CardRenderer>,
    tasks: Arc<PluginTaskScope>,
    config: Option<PluginConfigHandle>,
    avatars: Mutex<Option<AvatarStoreHandle>>,
    cache: Mutex<Vec<CachedStats>>,
    permits: Arc<Semaphore>,
}
impl GachaRankService {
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
            cache: Mutex::new(vec![]),
            permits: Arc::new(Semaphore::new(4)),
        })
    }
    pub fn with_avatars(self: Arc<Self>, avatars: AvatarStoreHandle) -> Arc<Self> {
        *self.avatars.lock().unwrap_or_else(|p| p.into_inner()) = Some(avatars);
        self
    }
    fn settings(&self) -> Result<(Option<String>, bool)> {
        let config = self.config.as_ref().map(PluginConfigHandle::snapshot);
        let source = match config
            .as_ref()
            .and_then(|c| c.get("rank_base_url"))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(base) => Some(validate_source(base)?),
            None => None,
        };
        let login = config
            .as_ref()
            .and_then(|c| c.get("rank_requires_login"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        Ok((source, login))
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
                    .filter(|t| !t.is_empty())
                    .map(ToOwned::to_owned)
            }))
    }
    pub async fn query(
        self: &Arc<Self>,
        bot: &Bot,
        event: &Event<'_>,
        query: GachaRankQuery,
    ) -> Result<GachaRankPages> {
        query.validate()?;
        let native = NativeOwner::from_event(event)?;
        let target = NativeNotificationTarget::from_event(event)?;
        let group_id = event.group_id();
        let caller_name = event
            .sender()
            .and_then(|s| s.get("card").and_then(serde_json::Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| Some(event.sender_nick().trim()).filter(|s| !s.is_empty()))
            .map(ToOwned::to_owned);
        let group = if query.scope == GachaRankScope::Group {
            let group = NativeNotificationTarget::from_event(event)?;
            ensure!(
                crate::database::group_conversation(&group).is_ok(),
                GachaRankUserError("群抽卡排行请在群聊或频道中查询".into())
            );
            Some(group)
        } else {
            None
        };
        let service = self.clone();
        let bot = bot.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("gacha-ranking-query", async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(60), service.run(bot, native, target, group, query, group_id, caller_name)) => {
                    result.unwrap_or_else(|_| Err(GachaRankUserError("抽卡排行查询超时，请稍后重试".into()).into()))
                }
            };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("抽卡排行查询已取消"))?
    }
    #[allow(clippy::too_many_arguments)]
    async fn run(
        &self,
        bot: Bot,
        native: NativeOwner,
        native_target: NativeNotificationTarget,
        group: Option<NativeNotificationTarget>,
        query: GachaRankQuery,
        group_id: Option<i64>,
        caller_name: Option<String>,
    ) -> Result<GachaRankPages> {
        let _permit = tokio::time::timeout(Duration::from_secs(5), self.permits.acquire())
            .await
            .map_err(|_| GachaRankUserError("抽卡排行查询繁忙，请稍后重试".into()))?
            .map_err(|_| anyhow!("抽卡排行已关闭"))?;
        let owner = self.repository.resolve_owner(&native).await?;
        native_target.validate_for_owner(&owner)?;
        let binding = self.repository.default_binding_for_owner(&owner).await?;
        let self_uid = binding.as_ref().map(|b| b.game_uid.as_str()).unwrap_or("");
        let (source, requires_login) = self.settings()?;
        let token = self.token().await?;
        let mut proof = RankProof {
            owner,
            binding: binding.clone(),
            native_target,
            group,
            scope: query.scope,
            candidates: None,
            requires_login,
            source,
            token_digest: token.as_deref().map(token_digest),
        };
        let report = if query.scope == GachaRankScope::All {
            let source = proof.source.as_deref().ok_or_else(|| {
                GachaRankUserError("暂未开启全服抽卡排行，可以先查群榜或机器人榜。".into())
            })?;
            let token = token.as_deref().ok_or_else(|| {
                GachaRankUserError("暂未开启全服抽卡排行，可以先查群榜或机器人榜。".into())
            })?;
            let client = GachaRankClient::new(self.http.clone(), source.to_owned())?;
            let data = client
                .rank(&request(&query, query.page, self_uid, vec![]), token)
                .await?;
            let rows: Vec<RankRow> = data.rank_list.into_iter().map(Into::into).collect();
            let self_row = data
                .user_rank
                .map(Into::into)
                .filter(|r: &RankRow| !rows.iter().any(|row| row.uid == r.uid));
            RankReport {
                query: query.clone(),
                rows,
                self_row,
                total_pages: data.total_page,
                candidate_count: None,
                notes: vec![],
            }
        } else {
            let candidates = self
                .repository
                .gacha_rank_candidates(native.route(), proof.group.as_ref(), requires_login)
                .await?;
            proof.candidates = Some(candidates.fingerprint.clone());
            let client = proof
                .source
                .as_deref()
                .map(|src| GachaRankClient::new(self.http.clone(), src.to_owned()))
                .transpose()?;
            self.local_report(
                client.as_ref(),
                token.as_deref(),
                &query,
                self_uid,
                candidates,
            )
            .await?
        };
        drop(token);
        self.ensure_current(&proof).await?;
        let group_nicknames = if query.scope == GachaRankScope::Group {
            fetch_group_nicknames(&bot, group_id).await
        } else {
            BTreeMap::new()
        };
        let self_uid_opt = (!self_uid.is_empty()).then_some(self_uid.to_owned());
        let card_data = self
            .tasks
            .render("gacha-ranking-view", move || {
                Ok(rank_card::build_gacha_rank_card_data(
                    &report,
                    self_uid_opt.as_deref(),
                    &group_nicknames,
                    caller_name.as_deref(),
                ))
            })
            .await?;
        let player_avatars = self.load_rank_avatars(&bot, &proof.owner, &card_data).await;
        let rendered = self
            .renderer
            .gacha_rank_card(card_data, player_avatars)
            .await?;
        self.ensure_current(&proof).await?;
        Ok(GachaRankPages {
            pages: vec![rendered],
            proof,
        })
    }
    async fn local_report(
        &self,
        client: Option<&GachaRankClient>,
        token: Option<&str>,
        query: &GachaRankQuery,
        self_uid: &str,
        candidates: GachaRankCandidates,
    ) -> Result<RankReport> {
        let uids: BTreeSet<String> = candidates
            .candidates
            .iter()
            .map(|c| c.game_uid.clone())
            .collect();
        let mut notes = vec!["仅统计当前范围内的本地抽卡记录。".into()];
        let mut selected = BTreeMap::new();
        for candidate in &candidates.candidates {
            let Some(dataset) = &candidate.dataset else {
                continue;
            };
            let replace = selected.get(&candidate.game_uid).is_none_or(
                |old: &&crate::database::gacha_rank::GachaRankCandidate| {
                    old.dataset.as_ref().is_none_or(|prior| {
                        (dataset.updated_at, &dataset.dataset_key)
                            > (prior.updated_at, &prior.dataset_key)
                    })
                },
            );
            if replace {
                selected.insert(candidate.game_uid.clone(), candidate);
            }
        }
        let mut local = BTreeMap::new();
        let mut scanned_bytes = 0usize;
        let mut scanned_pulls = 0usize;
        for (uid, candidate) in selected {
            let dataset = candidate
                .dataset
                .as_ref()
                .ok_or_else(|| anyhow!("抽卡数据集缺失"))?;
            let cached = self
                .cache
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .iter()
                .find(|c| &c.dataset == dataset)
                .map(|c| c.stats.clone());
            let stats = if let Some(stats) = cached {
                stats
            } else {
                let (pulls, bytes) = self.repository.gacha_rank_pulls(candidate).await?;
                scanned_bytes = scanned_bytes.saturating_add(bytes);
                scanned_pulls = scanned_pulls.saturating_add(pulls.len());
                ensure!(
                    scanned_bytes <= 128 * 1024 * 1024 && scanned_pulls <= 1_000_000,
                    GachaRankUserError("当前抽卡记录过多，建议先查询群榜。".into())
                );
                let stats = Arc::new(
                    self.tasks
                        .render("gacha-ranking-statistics", move || {
                            let analysis = analyze_pulls(&pulls)?;
                            let summary = |id| -> Result<PoolStats> {
                                let pool = analysis
                                    .pools
                                    .iter()
                                    .find(|p| p.pool_id == id)
                                    .ok_or_else(|| anyhow!("抽卡池统计缺失"))?;
                                Ok(PoolStats {
                                    total_pulls: pool.total_pulls,
                                    avg_gold: pool.avg_gold,
                                    avg_up: pool.avg_up,
                                    max_consecutive_up: pool.max_consecutive_up,
                                    max_consecutive_non_up: pool.max_consecutive_non_up,
                                })
                            };
                            Ok(DatasetStats {
                                character: summary(1)?,
                                weapon: summary(2)?,
                            })
                        })
                        .await?,
                );
                let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
                cache.retain(|c| c.dataset.dataset_key != dataset.dataset_key);
                if cache.len() >= 512 {
                    cache.remove(0);
                }
                cache.push(CachedStats {
                    dataset: dataset.clone(),
                    stats: stats.clone(),
                });
                stats
            };
            let mut row = stats.row(&uid, query.metric);
            row.avatar_subject = Some(AvatarIdentity {
                route: candidate.owner.native().route().clone(),
                identity: candidate.owner.native().identity().clone(),
            });
            local.insert(uid.clone(), row);
        }
        if let (Some(client), Some(token)) = (client, token) {
            if !uids.is_empty() {
                match supplement(
                    client,
                    query,
                    self_uid,
                    uids.iter().cloned().collect(),
                    token,
                )
                .await
                {
                    Ok((rows, partial)) => {
                        for row in rows {
                            let Some(uid) = &row.waves_id else { continue };
                            if uids.contains(uid) && !local.contains_key(uid) {
                                local.insert(uid.clone(), row.into());
                            }
                        }
                        if partial {
                            notes.push("已补充部分全服数据，完整统计以本地记录为准。".into());
                        }
                    }
                    Err(_) => {
                        notes.push("全服数据拉取未完成，本次仅展示本地抽卡统计。".into())
                    }
                }
            }
        } else {
            notes.push("当前仅展示本地抽卡统计。".into());
        }
        let mut rows: Vec<RankRow> = local.into_values().collect();
        rows.sort_by(|a, b| {
            let av = query.metric.value(a).or(a.value);
            let bv = query.metric.value(b).or(b.value);
            let order = match (av, bv) {
                (Some(a), Some(b)) => {
                    if query.metric.ascending() {
                        a.total_cmp(&b)
                    } else {
                        b.total_cmp(&a)
                    }
                }
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            };
            order.then_with(|| a.uid.cmp(&b.uid))
        });
        for (i, row) in rows.iter_mut().enumerate() {
            row.rank = Some(i as u64 + 1);
            row.value = query.metric.value(row).or(row.value);
        }
        let total_pages = rows.len().div_ceil(20).max(1) as u64;
        let start = (usize::from(query.page) - 1) * 20;
        let end = (start + 20).min(rows.len());
        let page_rows = if start < rows.len() {
            rows[start..end].to_vec()
        } else {
            vec![]
        };
        let self_row = rows.into_iter().find(|r| {
            r.uid.as_deref() == Some(self_uid) && !page_rows.iter().any(|shown| shown.uid == r.uid)
        });
        let omitted = uids.len().saturating_sub(page_rows.len());
        if total_pages > 10 {
            notes.push(format!(
                "已取得完整候选统计共{total_pages}页；原命令只开放1–10页。"
            ));
        }
        if omitted > 0 {
            notes.push("暂无抽卡记录的账号不会计入排行。".into());
        }
        Ok(RankReport {
            query: query.clone(),
            rows: page_rows,
            self_row,
            total_pages: Some(total_pages),
            candidate_count: Some(uids.len()),
            notes,
        })
    }
    async fn load_rank_avatars(
        &self,
        bot: &Bot,
        caller: &ResolvedOwner,
        data: &GachaRankCardData,
    ) -> BTreeMap<String, nuono_canvas::Image> {
        let Some(store) = self
            .avatars
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .and_then(|h| h.lock().unwrap_or_else(|p| p.into_inner()).clone())
        else {
            return BTreeMap::new();
        };

        let caller_subject = AvatarIdentity {
            route: caller.native().route().clone(),
            identity: caller.native().identity().clone(),
        };
        let mut requests = Vec::new();
        for row in data.rows.iter().chain(data.self_row.iter()) {
            if let Some(subject) = &row.avatar_subject {
                requests.push((row.avatar_key.clone(), subject.clone()));
            } else if row.is_self {
                requests.push((row.avatar_key.clone(), caller_subject.clone()));
            }
        }
        if requests.is_empty() {
            return BTreeMap::new();
        }

        let mut set = JoinSet::new();
        for (avatar_key, subject) in requests {
            let store = store.clone();
            let bot = bot.clone();
            set.spawn(async move {
                let frame = store.read(&bot, subject, None, false).await.ok()?;
                let img = frame.real_image()?;
                let canvas_img = nuono_canvas::Image::from_rgba8(
                    img.width(),
                    img.height(),
                    img.as_raw().to_vec(),
                )
                .ok()?;
                Some((avatar_key, canvas_img))
            });
        }

        let mut avatars = BTreeMap::new();
        let _ = tokio::time::timeout(Duration::from_secs(4), async {
            while let Some(joined) = set.join_next().await {
                if let Ok(Some((key, img))) = joined {
                    avatars.insert(key, img);
                }
            }
        })
        .await;
        avatars
    }
    async fn ensure_current(&self, proof: &RankProof) -> Result<()> {
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        proof.native_target.validate_for_owner(&proof.owner)?;
        self.repository.ensure_owner_current(&proof.owner).await?;
        ensure!(
            self.repository
                .default_binding_for_owner(&proof.owner)
                .await?
                == proof.binding,
            GachaRankUserError("当前绑定UID已变化，请重新查询".into())
        );
        let (source, login) = self.settings()?;
        ensure!(
            source == proof.source && login == proof.requires_login,
            GachaRankUserError("排行来源或登录策略已变化，请重新查询".into())
        );
        ensure!(
            self.token().await?.as_deref().map(token_digest) == proof.token_digest,
            GachaRankUserError("排行授权已变化，请重新查询".into())
        );
        if proof.scope != GachaRankScope::All {
            let current = self
                .repository
                .gacha_rank_candidates(proof.owner.native().route(), proof.group.as_ref(), login)
                .await?;
            ensure!(
                Some(&current.fingerprint) == proof.candidates.as_ref(),
                GachaRankUserError("群成员、绑定或抽卡记录已变化，请重新查询".into())
            );
        }
        self.repository.ensure_owner_current(&proof.owner).await?;
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        Ok(())
    }
    pub async fn deliver(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        mut pages: GachaRankPages,
    ) -> Result<()> {
        ensure!(
            target == pages.proof.native_target,
            "抽卡排行消息目标已变化"
        );
        let service = self.clone();
        managed_delivery(
            &self.tasks,
            "gacha-ranking-delivery",
            async move {
                for (sent, page) in pages.pages.iter_mut().enumerate() {
                    let segment = ImageSource::bytes(std::mem::take(&mut page.bytes))
                        .into_native_segment()
                        .await?;
                    let result = async {
                        service.ensure_current(&pages.proof).await?;
                        bot.send_native_routed_notify(&target.route, &target.target, vec![segment])
                            .await?;
                        Ok::<_, anyhow::Error>(())
                    }
                    .await;
                    if let Err(error) = result {
                        if sent > 0 {
                            tracing::warn!("抽卡排行已发送部分图片，后续图片未确认完成");
                        }
                        return Err(error);
                    }
                }
                Ok(())
            },
            None,
        )
        .await
    }
    pub async fn send<F>(&self, delivery: F) -> Result<()>
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        managed_delivery(&self.tasks, "gacha-ranking-reply", delivery, None).await
    }
}
fn request(
    query: &GachaRankQuery,
    page: u8,
    self_uid: &str,
    uids: Vec<String>,
) -> GachaRankRequest {
    GachaRankRequest {
        page,
        page_num: 20,
        waves_id: self_uid.into(),
        version: crate::rank::SOURCE_RANK_VERSION.into(),
        rank_type: query.metric.wire().into(),
        waves_id_list: uids,
    }
}
fn token_digest(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}

async fn fetch_group_nicknames(bot: &Bot, group_id: Option<i64>) -> BTreeMap<String, String> {
    let mut names = BTreeMap::new();
    let Some(gid) = group_id else {
        return names;
    };
    let Ok(Ok(members)) =
        tokio::time::timeout(Duration::from_secs(2), bot.get_group_member_list(gid)).await
    else {
        return names;
    };
    for member in members {
        let uid = match member.get("user_id") {
            Some(serde_json::Value::Number(n)) => n.to_string(),
            Some(serde_json::Value::String(s)) if !s.trim().is_empty() => s.trim().to_owned(),
            _ => continue,
        };
        let display = member
            .get("card")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                member
                    .get("nickname")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            });
        if let Some(name) = display {
            names.insert(uid, name.to_owned());
        }
    }
    names
}
async fn supplement(
    client: &GachaRankClient,
    query: &GachaRankQuery,
    self_uid: &str,
    uids: Vec<String>,
    token: &str,
) -> Result<(
    Vec<crate::integrations::public_content::gacha_rank::RemoteGachaRankRow>,
    bool,
)> {
    let first = client
        .rank(&request(query, 1, self_uid, uids.clone()), token)
        .await?;
    let limit = first.total_page.unwrap_or(1).clamp(1, 10) as u8;
    let mut partial = first.total_page.is_none_or(|n| n > 10);
    let mut pages: BTreeMap<u8, RemoteGachaRankData> = BTreeMap::from([(1, first)]);
    let mut tasks = JoinSet::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    let mut next = 2;
    while next <= limit || !tasks.is_empty() {
        while next <= limit && tasks.len() < 4 {
            let page = next;
            next += 1;
            let client = client.clone();
            let request = request(query, page, self_uid, uids.clone());
            let token = token.to_owned();
            tasks.spawn(async move { (page, client.rank(&request, &token).await) });
        }
        let result = tokio::time::timeout_at(deadline, tasks.join_next()).await;
        match result {
            Ok(Some(Ok((page, Ok(data))))) => {
                pages.insert(page, data);
            }
            Ok(Some(_)) => partial = true,
            Ok(None) => break,
            Err(_) => {
                partial = true;
                tasks.abort_all();
                while tasks.join_next().await.is_some() {}
                break;
            }
        }
    }
    let mut rows = Vec::new();
    for data in pages.into_values() {
        rows.extend(data.rank_list);
        rows.extend(data.user_rank);
    }
    Ok((rows, partial))
}
