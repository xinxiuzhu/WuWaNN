use super::{model::*, rank_card};
use crate::{
    catalog::{Catalog, CatalogKind},
    character_aliases::CharacterNameResolver,
    charinfo::{
        damage::{BattleOutcome, BattleScenario, DamageArchive},
        model::CharacterDetail,
        scoring::ScoringArchive,
    },
    database::{
        AvatarIdentity, Binding, WwRepository,
        character_rank::{CharacterRankProof, CharacterRankReadScope, ScopedCharacterSnapshot},
    },
    graphics::CardRenderer,
    identity::{NativeOwner, ResolvedOwner},
    integrations::public_content::character_rank::{
        CharacterRankClient, CharacterRankRequest, validate_source,
    },
    native_delivery::{NativeNotificationTarget, managed_delivery},
    render::document::RenderedPage,
    scoring_config::{ScoringConfigService, ScoringConfigSnapshot},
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

pub type CharacterRankServiceHandle = Arc<Mutex<Option<Arc<CharacterRankService>>>>;
pub struct CharacterRankPages {
    pub pages: Vec<RenderedPage>,
    proof: RankProof,
}
struct RankProof {
    owner: ResolvedOwner,
    binding: Option<Binding>,
    target: NativeNotificationTarget,
    group: Option<CharacterRankProof>,
    configuration: Option<Arc<ScoringConfigSnapshot>>,
    source: Option<String>,
    token_digest: Option<String>,
    requires_login: bool,
}
pub struct CharacterRankService {
    repository: WwRepository,
    http: PluginHttpClient,
    renderer: Arc<CardRenderer>,
    tasks: Arc<PluginTaskScope>,
    config: Option<PluginConfigHandle>,
    names: Arc<CharacterNameResolver>,
    scoring_configuration: Arc<ScoringConfigService>,
    avatars: AvatarStoreHandle,
    permits: Arc<Semaphore>,
}
impl CharacterRankService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        repository: WwRepository,
        http: PluginHttpClient,
        renderer: Arc<CardRenderer>,
        tasks: Arc<PluginTaskScope>,
        config: Option<PluginConfigHandle>,
        names: Arc<CharacterNameResolver>,
        scoring_configuration: Arc<ScoringConfigService>,
        avatars: AvatarStoreHandle,
    ) -> Arc<Self> {
        Arc::new(Self {
            repository,
            http,
            renderer,
            tasks,
            config,
            names,
            scoring_configuration,
            avatars,
            permits: Arc::new(Semaphore::new(4)),
        })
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
        mut query: CharacterRankQuery,
    ) -> Result<CharacterRankPages> {
        query.validate()?;
        let native = NativeOwner::from_event(event)?;
        let target = NativeNotificationTarget::from_event(event)?;
        let group = if query.scope == CharacterRankScope::Group {
            if crate::database::group_conversation(&target).is_ok() {
                Some(target.clone())
            } else if !query.scope_explicit {
                // 私聊未显式指定「群」时自动切换为本机 Bot 排行，方便私聊直接查榜。
                query.scope = CharacterRankScope::Bot;
                None
            } else {
                return Err(CharacterRankUserError(
                    "角色群排行请在群聊或频道查询，私聊可使用 bot排行".into(),
                )
                .into());
            }
        } else {
            None
        };
        let group_id = event.group_id();
        let caller_name = event
            .sender()
            .and_then(|s| s.get("card").and_then(serde_json::Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                let nick = event.sender_nick().trim();
                (!nick.is_empty()).then_some(nick)
            })
            .map(str::to_owned);
        let service = self.clone();
        let bot = bot.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("character-ranking-query",async move {
            let result=tokio::select! { biased; _=send.closed()=>return, result=tokio::time::timeout(Duration::from_secs(60),service.run(bot,native,target,group,group_id,caller_name,query))=>result.unwrap_or_else(|_|Err(CharacterRankUserError("角色排行查询超时，请稍后重试".into()).into())) };
            let _=send.send(result);
        }),"鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("角色排行查询已取消"))?
    }
    #[allow(clippy::too_many_arguments)]
    async fn run(
        &self,
        bot: Bot,
        native: NativeOwner,
        target: NativeNotificationTarget,
        group: Option<NativeNotificationTarget>,
        group_id: Option<i64>,
        caller_name: Option<String>,
        query: CharacterRankQuery,
    ) -> Result<CharacterRankPages> {
        let _permit = tokio::time::timeout(Duration::from_secs(5), self.permits.acquire())
            .await
            .map_err(|_| CharacterRankUserError("角色排行繁忙，请稍后重试".into()))?
            .map_err(|_| anyhow!("角色排行已关闭"))?;
        let owner = self.repository.resolve_owner(&native).await?;
        target.validate_for_owner(&owner)?;
        let binding = self.repository.default_binding_for_owner(&owner).await?;
        let resolved = self.names.resolve(&query.character).await.map_err(|_| {
            CharacterRankUserError("角色名或别名无法解析，请提供明确角色或ID".into())
        })?;
        let catalog = self.renderer.catalog();
        let role_ids = ranking_ids(&catalog, &resolved, query.scope)?;
        let (source, requires_login) = self.settings()?;
        let token = self.token().await?;
        let mut proof = RankProof {
            owner,
            binding: binding.clone(),
            target,
            group: None,
            configuration: None,
            source,
            token_digest: token.as_deref().map(token_digest),
            requires_login,
        };
        let mut group_nicknames = BTreeMap::new();
        let mut report = if query.scope == CharacterRankScope::All {
            let source = proof.source.as_deref().ok_or_else(|| {
                CharacterRankUserError("暂未开启全服角色排行，可以先查群榜。".into())
            })?;
            let token = token.as_deref().ok_or_else(|| {
                CharacterRankUserError("暂未开启全服角色排行，可以先查群榜。".into())
            })?;
            let client = CharacterRankClient::new(self.http.clone(), source.to_owned())?;
            let data = client
                .rank(
                    &CharacterRankRequest {
                        char_id: role_ids[0],
                        page: query.page,
                        page_num: 20,
                        rank_type: query.metric.wire(),
                        waves_id: binding
                            .as_ref()
                            .map_or_else(String::new, |b| b.game_uid.clone()),
                        version: crate::rank::SOURCE_RANK_VERSION.into(),
                    },
                    token,
                )
                .await?;
            let self_uid = binding.as_ref().map(|b| b.game_uid.as_str());
            let start_rank = i64::from(query.page.saturating_sub(1)) * 20 + 1;
            let end_rank = start_rank + 19;
            let mut rows: Vec<RankRow> = data.details.into_iter().map(Into::into).collect();
            let mut self_row = None;
            // 上游在本人未进入当前页前 20 名时，会将本人附在列表末尾（第 21 条）返回，需拆分到榜尾专属行。
            if rows.len() > 20 {
                self_row = rows.pop();
            } else if let Some(last) = rows.last() {
                let off_page = last.rank.is_some_and(|r| r < start_rank || r > end_rank);
                let is_caller =
                    self_uid.is_some_and(|su| !su.is_empty() && last.uid.as_deref() == Some(su));
                if off_page && is_caller {
                    self_row = rows.pop();
                }
            }
            RankReport {
                query: query.clone(),
                role_ids: role_ids.clone(),
                rows,
                self_row,
                candidate_count: None,
                missing_snapshots: 0,
                skipped_count: 0,
                avg_score: None,
                avg_expected: None,
                self_prev_gap: None,
            }
        } else {
            let read_scope = match query.scope {
                CharacterRankScope::Group => {
                    let group = group.ok_or_else(|| anyhow!("群排行目标缺失"))?;
                    let _ = self
                        .repository
                        .auto_enroll_owner_bindings_in_group(&proof.owner, &group)
                        .await;
                    let directory = crate::rank::fetch_group_member_directory(&bot, group_id).await;
                    let _ = self
                        .repository
                        .sync_group_members_from_platform_ids(
                            &proof.owner,
                            &group,
                            &directory.user_ids,
                        )
                        .await;
                    group_nicknames = directory.nicknames;
                    CharacterRankReadScope::Group(Box::new(group))
                }
                CharacterRankScope::Bot => CharacterRankReadScope::Bot(native.route().clone()),
                CharacterRankScope::All => unreachable!("全服总榜已由上方分支处理"),
            };
            let read = self
                .repository
                .character_rank_read(&proof.owner, &read_scope, Some(&role_ids), requires_login)
                .await?;
            let configuration = self.scoring_configuration.snapshot().await?;
            let report = self
                .local_report(
                    &query,
                    &role_ids,
                    &proof.owner,
                    binding.as_ref(),
                    read.entries,
                    read.coverage.missing_snapshots,
                    &configuration,
                )
                .await?;
            proof.group = Some(read.proof);
            proof.configuration = Some(configuration);
            report
        };
        drop(token);
        self.ensure_current(&proof).await?;
        if query.scope != CharacterRankScope::All {
            Self::apply_group_nicknames(
                &group_nicknames,
                &proof.owner,
                caller_name.as_deref(),
                &mut report,
            );
        }
        let self_uid = binding.as_ref().map(|b| b.game_uid.as_str());
        let data = rank_card::build_character_rank_card_data(&report, &catalog, self_uid);
        let player_avatars = self
            .load_row_avatars(&bot, &proof.owner, &report, &data)
            .await;
        let page = self
            .renderer
            .character_rank_card(data, player_avatars)
            .await?;
        self.ensure_current(&proof).await?;
        Ok(CharacterRankPages {
            pages: vec![page],
            proof,
        })
    }

    /// 用预先拉取的本群名片/昵称表补全群榜显示名称（缺席时回退 UID）。
    fn apply_group_nicknames(
        names: &BTreeMap<String, String>,
        caller: &ResolvedOwner,
        caller_name: Option<&str>,
        report: &mut RankReport,
    ) {
        let caller_key = caller.storage_key();
        for row in report.rows.iter_mut().chain(report.self_row.iter_mut()) {
            if row.username.is_some() {
                continue;
            }
            if let Some(subject) = &row.avatar_subject
                && let Some(name) = names.get(subject.identity.value().as_str())
            {
                row.username = Some(name.clone());
                continue;
            }
            if row.owner_key == Some(caller_key)
                && let Some(name) = caller_name
            {
                row.username = Some(name.to_owned());
            }
        }
    }

    /// 并发加载上榜玩家的原生头像（限时 4 秒，仅接收真实可用头像，缺席时由卡片层优雅回退为首字徽章）。
    async fn load_row_avatars(
        &self,
        bot: &Bot,
        caller: &ResolvedOwner,
        report: &RankReport,
        data: &rank_card::CharacterRankCardData,
    ) -> BTreeMap<String, nuono_canvas::Image> {
        let Some(store) = self
            .avatars
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
        else {
            return BTreeMap::new();
        };

        let caller_subject = AvatarIdentity {
            route: caller.native().route().clone(),
            identity: caller.native().identity().clone(),
        };
        let mut requests = Vec::new();
        for (raw, view) in report.rows.iter().zip(data.rows.iter()) {
            if let Some(subject) = &raw.avatar_subject {
                requests.push((view.avatar_key.clone(), subject.clone()));
            } else if view.is_self {
                requests.push((view.avatar_key.clone(), caller_subject.clone()));
            }
        }
        if let (Some(raw), Some(view)) = (&report.self_row, &data.self_row) {
            let subject = raw
                .avatar_subject
                .clone()
                .unwrap_or_else(|| caller_subject.clone());
            requests.push((view.avatar_key.clone(), subject));
        }
        if requests.is_empty() {
            return BTreeMap::new();
        }

        let mut set = tokio::task::JoinSet::new();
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
    #[allow(clippy::too_many_arguments)]
    async fn local_report(
        &self,
        query: &CharacterRankQuery,
        role_ids: &[u32],
        owner: &ResolvedOwner,
        binding: Option<&Binding>,
        entries: Vec<ScopedCharacterSnapshot>,
        missing_snapshots: usize,
        configuration: &Arc<ScoringConfigSnapshot>,
    ) -> Result<RankReport> {
        // 关系缓存中同一所有者/UID 仅保留一份最新真实角色面板，不叠加男女漂泊者。
        let mut selected =
            BTreeMap::<(i64, String, Option<String>), ScopedCharacterSnapshot>::new();
        for entry in entries {
            let key = (
                entry.owner.storage_key().to_owned(),
                entry.binding.game_uid.clone(),
                entry.binding.server_id.clone(),
            );
            if let Some(prior) = selected.get(&key)
                && (
                    entry.current_roster,
                    entry.snapshot.checked_at,
                    std::cmp::Reverse(entry.snapshot.detail.role.role_id),
                ) <= (
                    prior.current_roster,
                    prior.snapshot.checked_at,
                    std::cmp::Reverse(prior.snapshot.detail.role.role_id),
                )
            {
                continue;
            }
            selected.insert(key, entry);
        }
        let candidate_count = selected.len();
        let mut entries = selected.into_values();
        let mut rows = Vec::new();
        let mut skipped_count = 0usize;
        loop {
            let batch: Vec<_> = entries.by_ref().take(64).collect();
            if batch.is_empty() {
                break;
            }
            let snap = self.renderer.runtime_data().snapshot();
            let scoring = snap.scoring.clone();
            let damage = snap.damage.clone();
            let catalog = snap.catalog.clone();
            let configuration = configuration.clone();
            let metric = query.metric;
            let result = self
                .tasks
                .render("character-ranking-calculation", move || {
                    Ok(calculate_batch(
                        &scoring,
                        &damage,
                        &catalog,
                        &configuration,
                        metric,
                        batch,
                    ))
                })
                .await?;
            rows.extend(result.0);
            skipped_count += result.1;
        }
        rows.sort_by(|a, b| {
            let score = b
                .score
                .zip(a.score)
                .map_or(std::cmp::Ordering::Equal, |(b, a)| b.total_cmp(&a));
            let expected = b
                .expected
                .zip(a.expected)
                .map_or(std::cmp::Ordering::Equal, |(b, a)| b.total_cmp(&a));
            let primary = if query.metric == CharacterRankMetric::Score {
                score.then(expected)
            } else {
                expected.then(score)
            };
            primary
                .then_with(|| b.level.cmp(&a.level))
                .then_with(|| b.chain.cmp(&a.chain))
                .then_with(|| a.uid.cmp(&b.uid))
                .then_with(|| a.owner_key.cmp(&b.owner_key))
        });
        for (index, row) in rows.iter_mut().enumerate() {
            row.rank = Some(index as i64 + 1);
        }
        // 在截断前统计全群有效上榜成员的平均分、平均期望及本人与前一名的真实差值。
        let (score_sum, score_cnt) = rows
            .iter()
            .filter_map(|r| r.score)
            .fold((0.0f64, 0usize), |(s, c), v| (s + v, c + 1));
        let avg_score = (score_cnt > 0).then_some(score_sum / score_cnt as f64);

        let (exp_sum, exp_cnt) = rows
            .iter()
            .filter_map(|r| r.expected)
            .fold((0.0f64, 0usize), |(s, c), v| (s + v, c + 1));
        let avg_expected = (exp_cnt > 0).then_some(exp_sum / exp_cnt as f64);

        let self_idx = binding.and_then(|binding| {
            rows.iter().position(|row| {
                row.uid.as_deref() == Some(binding.game_uid.as_str())
                    && row.owner_key == Some(owner.storage_key())
            })
        });
        let self_prev_gap = self_idx.and_then(|idx| {
            if idx == 0 {
                return None;
            }
            let prev = &rows[idx - 1];
            let curr = &rows[idx];
            match query.metric {
                CharacterRankMetric::Damage => prev
                    .expected
                    .zip(curr.expected)
                    .map(|(p, c)| (p - c).max(0.0)),
                CharacterRankMetric::Score => {
                    prev.score.zip(curr.score).map(|(p, c)| (p - c).max(0.0))
                }
            }
        });
        let self_row = self_idx.and_then(|idx| (idx >= 20).then(|| rows[idx].clone()));
        rows.truncate(20);
        Ok(RankReport {
            query: query.clone(),
            role_ids: role_ids.to_vec(),
            rows,
            self_row,
            candidate_count: Some(candidate_count),
            missing_snapshots,
            skipped_count,
            avg_score,
            avg_expected,
            self_prev_gap,
        })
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
            CharacterRankUserError("当前默认UID或区服已变化，请重新查询".into())
        );
        let (source, login) = self.settings()?;
        ensure!(
            source == proof.source && login == proof.requires_login,
            CharacterRankUserError("排行来源或策略已变化，请重新查询".into())
        );
        ensure!(
            self.token().await?.as_deref().map(token_digest) == proof.token_digest,
            CharacterRankUserError("排行授权已变化，请重新查询".into())
        );
        if let Some(group) = &proof.group {
            self.repository
                .ensure_character_rank_current(&proof.owner, group, login)
                .await?;
        }
        if let Some(configuration) = &proof.configuration {
            self.scoring_configuration
                .ensure_current(configuration)
                .await?;
        }
        self.repository.ensure_owner_current(&proof.owner).await?;
        ensure!(!self.tasks.is_closed(), "鸣潮插件已停用");
        Ok(())
    }
    pub async fn deliver(
        self: &Arc<Self>,
        bot: Bot,
        target: NativeNotificationTarget,
        mut pages: CharacterRankPages,
    ) -> Result<()> {
        ensure!(target == pages.proof.target, "角色排行消息目标已变化");
        let service = self.clone();
        let sent = Arc::new(AtomicUsize::new(0));
        let confirmed = sent.clone();
        let result = managed_delivery(
            &self.tasks,
            "character-ranking-delivery",
            async move {
                for page in &mut pages.pages {
                    let image = ImageSource::bytes(std::mem::take(&mut page.bytes))
                        .into_native_segment()
                        .await?;
                    service.ensure_current(&pages.proof).await?;
                    bot.send_native_routed_notify(&target.route, &target.target, vec![image])
                        .await?;
                    confirmed.fetch_add(1, Ordering::Release);
                }
                Ok(())
            },
            None,
        )
        .await;
        if result.is_err() && sent.load(Ordering::Acquire) > 0 {
            return Err(CharacterRankUserError(format!(
                "角色排行已确认发送{}张图片，剩余页未完成；请重新查询获取完整结果。",
                sent.load(Ordering::Acquire)
            ))
            .into());
        }
        result
    }
    pub async fn send<F>(&self, delivery: F) -> Result<()>
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        managed_delivery(&self.tasks, "character-ranking-reply", delivery, None).await
    }
}
fn token_digest(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}
fn ranking_ids(catalog: &Catalog, resolved: &[u32], scope: CharacterRankScope) -> Result<Vec<u32>> {
    ensure!(
        !resolved.is_empty() && resolved.len() <= 2,
        CharacterRankUserError("名称对应多个元素或角色，请提供明确角色/元素/ID".into())
    );
    let pair = match resolved[0] {
        1501 | 1502 => Some([1501, 1502]),
        1604 | 1605 => Some([1604, 1605]),
        1406 | 1408 => Some([1406, 1408]),
        1309 | 1310 => Some([1309, 1310]),
        _ => None,
    };
    ensure!(
        resolved.len() == 1 || pair.is_some_and(|pair| resolved.iter().all(|id| pair.contains(id))),
        CharacterRankUserError("角色名存在歧义，请提供明确ID".into())
    );
    ensure!(
        resolved
            .iter()
            .all(|id| catalog.entry_for(CatalogKind::Character, *id).is_some()),
        CharacterRankUserError("当前目录尚未收录该角色，不能可靠建立排行".into())
    );
    if scope != CharacterRankScope::All {
        Ok(pair.map_or_else(|| resolved.to_vec(), |p| p.to_vec()))
    } else {
        Ok(vec![resolved[0]])
    }
}
fn source_integer(value: f64) -> Option<f64> {
    if !value.is_finite() || !(0.0..=9_000_000_000_000_000.0).contains(&value) {
        None
    } else {
        format!("{value:.0}").parse().ok()
    }
}
fn calculate_batch(
    scoring: &ScoringArchive,
    damage: &DamageArchive,
    catalog: &Catalog,
    configuration: &ScoringConfigSnapshot,
    metric: CharacterRankMetric,
    entries: Vec<ScopedCharacterSnapshot>,
) -> (Vec<RankRow>, usize) {
    let mut rows = Vec::new();
    let mut skipped = 0usize;
    for entry in entries {
        let detail = &entry.snapshot.detail;
        let id = detail.role.role_id;
        let Some(slots) = detail
            .phantom_data
            .as_ref()
            .and_then(|p| p.equip_phantom_list.as_ref())
        else {
            skipped += 1;
            continue;
        };
        if !slots.iter().any(Option::is_some) {
            skipped += 1;
            continue;
        }
        let score = match scoring.calculate_with_configuration(detail, configuration) {
            Ok(score) => score,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        if score.total_score == 0.0 {
            skipped += 1;
            continue;
        }
        let expected_pair = damage.source_ranking_entry(id).and_then(|number| {
            let projection = damage
                .calculate_outcome(
                    detail,
                    &BattleScenario {
                        entry_number: number,
                        ..Default::default()
                    },
                )
                .ok()?;
            let (value, title) = match projection.outcome {
                BattleOutcome::Damage(v) => (v.expected_damage, v.title),
                BattleOutcome::CombinedDamage(v) => (v.expected_damage, v.title),
                BattleOutcome::Healing(v) => (v.healing_value, v.title),
                BattleOutcome::Shield(v) => (v.shield_value, v.title),
                BattleOutcome::SplitDamage(v) => {
                    let sum: f64 = v.components.iter().map(|c| c.expected_damage).sum();
                    (sum, v.title)
                }
                BattleOutcome::Locked(_) => return None,
            };
            source_integer(value).map(|expected| (expected, title))
        });
        if metric == CharacterRankMetric::Damage && expected_pair.is_none() {
            skipped += 1;
            continue;
        }
        let (expected, expected_name) = match expected_pair {
            Some((value, title)) => (Some(value), Some(title)),
            None => (None, None),
        };
        let total = format!("{:.2}", (score.total_score * 100.0).trunc() / 100.0)
            .parse::<f64>()
            .unwrap_or(score.total_score);
        rows.push(RankRow {
            rank: None,
            uid: Some(entry.binding.game_uid),
            owner_key: Some(entry.owner.storage_key().to_owned()),
            avatar_subject: Some(AvatarIdentity {
                route: entry.owner.native().route().clone(),
                identity: entry.owner.native().identity().clone(),
            }),
            role_id: Some(id),
            level: Some(detail.role.level),
            chain: Some(u32::from(score.chain)),
            weapon_id: Some(detail.weapon_data.weapon.weapon_id),
            weapon_level: Some(detail.weapon_data.level),
            weapon_rank: detail.weapon_data.reson_level,
            sonata: full_sonata(detail, catalog),
            score: Some(total),
            grade: Some(score.total_grade.label().into()),
            expected,
            expected_name,
            ..Default::default()
        });
    }
    (rows, skipped)
}
fn full_sonata(detail: &CharacterDetail, catalog: &Catalog) -> Option<String> {
    let mut counts = BTreeMap::<String, usize>::new();
    let mut order = Vec::new();
    for echo in detail
        .phantom_data
        .as_ref()
        .and_then(|p| p.equip_phantom_list.as_ref())
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = &echo.fetter_detail.name;
        if !counts.contains_key(name) {
            order.push(name.clone());
        }
        *counts.entry(name.clone()).or_default() += 1;
    }
    for name in order {
        let count = counts[&name];
        let maximum = catalog
            .iter_entries(CatalogKind::Sonata)
            .into_iter()
            .find(|(_, entry)| entry.name == name)
            .and_then(|(_, entry)| entry.data["set"].as_object())
            .and_then(|sets| sets.keys().filter_map(|n| n.parse::<usize>().ok()).max());
        if count == 5 || maximum == Some(count) {
            return Some(name);
        }
    }
    Some("散件".into())
}
