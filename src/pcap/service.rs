//! PCAP 抓包上传服务：签发一次性上传票据、转发至解析服务并统一落入 `wuwa_characters` 主表。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, ensure};
use async_trait::async_trait;
use chrono::Utc;
use nuono_plugin::{Database, PluginConfigHandle, PluginHttpClient, PluginTaskScope};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::parser::{PcapAccountSummary, parse_pcap_response};
use crate::charinfo::model::CharacterDetail;
use crate::charinfo::service::RefreshReport;
use crate::database::{PanelDataSource, WwRepository, action_state};
use crate::identity::{NativeOwner, ResolvedOwner};
use crate::integrations::kuro::{
    KuroheadBusClient, infer_overseas_server_from_uid, is_overseas_server_id,
    normalize_overseas_server_id, overseas_server_label,
};
use crate::web::{
    ShortWebLink, generate_short_ticket, hash_ticket_key, is_valid_ticket_format,
    resolve_web_base_url, upsert_state_record,
};

/// 默认第三方 PCAP 解析接口地址。
pub const DEFAULT_PCAP_API_URL: &str = "https://pcap.wuthery.com/v1/parse";
/// 抓包上传单文件最大体积（20 MiB）。
pub const MAX_PCAP_FILE_BYTES: usize = 20 * 1024 * 1024;
/// 一次性上传链接有效期（10 分钟）。
const TICKET_TTL_SECS: i64 = 600;
const TICKET_COLLECTION: &str = "pcap_upload_tickets";
const ACTIVE_TICKET_COLLECTION: &str = "pcap_upload_active_users";
/// 账号级最新 PCAP 基准快照集合（按 `{server_id}:{uid}` 存放最新一次成功导入的全角色规范面板）。
pub(crate) const PCAP_BASELINE_COLLECTION: &str = "pcap_baselines";

/// 保存在宿主账号 KV 中的最新一次抓包全角色基准快照，用于国际服 `ww刷新面板` 一键复原。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PcapBaseline {
    pub schema_version: u32,
    pub uid: String,
    pub server_id: String,
    pub saved_at_ms: i64,
    pub details: Vec<CharacterDetail>,
}

fn baseline_key(server_id: &str, uid: &str) -> String {
    format!("{}:{}", server_id.trim().to_ascii_lowercase(), uid.trim())
}

pub type PcapServiceHandle = Arc<Mutex<Option<Arc<PcapService>>>>;

/// PCAP 远端解析传输抽象，便于生产 HTTP 转发与单测桩无缝切换。
#[async_trait]
pub trait PcapParserTransport: Send + Sync + 'static {
    async fn parse_file(&self, api_url: &str, filename: &str, bytes: Vec<u8>) -> Result<Value>;
}

/// 基于宿主 `PluginHttpClient` 的默认 multipart HTTP 转发实现。
#[derive(Clone)]
pub struct HttpPcapParserTransport {
    http: PluginHttpClient,
}

impl HttpPcapParserTransport {
    pub fn new(http: PluginHttpClient) -> Self {
        Self { http }
    }
}

#[async_trait]
impl PcapParserTransport for HttpPcapParserTransport {
    async fn parse_file(&self, api_url: &str, filename: &str, bytes: Vec<u8>) -> Result<Value> {
        let part = reqwest::multipart::Part::bytes(bytes)
            .file_name(filename.to_owned())
            .mime_str("application/vnd.tcpdump.pcap")
            .context("构造 PCAP 上传表单失败")?;
        let form = reqwest::multipart::Form::new().part("file", part);
        let resp = self
            .http
            .raw()
            .post(api_url)
            .timeout(Duration::from_secs(60))
            .multipart(form)
            .send()
            .await
            .context("连接 PCAP 解析服务失败，请稍后重试")?;
        let status = resp.status();
        let text = resp.text().await.context("读取 PCAP 解析服务响应失败")?;
        if !status.is_success() {
            anyhow::bail!("PCAP 解析服务返回异常状态码 {}", status.as_u16());
        }
        serde_json::from_str(&text).context("PCAP 解析服务返回内容不是有效 JSON")
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PcapUploadTicket {
    pub native_owner: NativeOwner,
    pub requested_server: Option<String>,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
    #[serde(default)]
    pub in_flight: bool,
    #[serde(default)]
    pub failed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ActivePcapTicket {
    ticket_id: String,
    expires_at_ms: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct PcapUploadOutcome {
    pub uid: String,
    pub server_id: String,
    pub server_label: String,
    pub account_name: String,
    pub account_level: u32,
    pub world_level: u32,
    pub achievement_count: u32,
    pub achievement_star: u32,
    pub total_characters: usize,
    pub updated_characters: usize,
    pub unchanged_characters: usize,
    pub skipped_characters: usize,
    pub weapon_count: usize,
    pub equipped_echo_roles: usize,
    pub sample_characters: Vec<String>,
}

#[derive(Clone)]
pub struct PcapService {
    db: Database,
    repository: WwRepository,
    catalog: crate::utils::hot_data::CatalogHandle,
    http: PluginHttpClient,
    transport: Arc<dyn PcapParserTransport>,
    tasks: Arc<PluginTaskScope>,
    config: Option<PluginConfigHandle>,
    kurohead: Option<KuroheadBusClient>,
}

impl PcapService {
    pub fn new(
        db: Database,
        repository: WwRepository,
        catalog: impl Into<crate::utils::hot_data::CatalogHandle>,
        http: PluginHttpClient,
        tasks: Arc<PluginTaskScope>,
        config: Option<PluginConfigHandle>,
    ) -> Arc<Self> {
        Arc::new(Self::new_inner(
            db, repository, catalog, http, tasks, config,
        ))
    }

    pub(crate) fn new_inner(
        db: Database,
        repository: WwRepository,
        catalog: impl Into<crate::utils::hot_data::CatalogHandle>,
        http: PluginHttpClient,
        tasks: Arc<PluginTaskScope>,
        config: Option<PluginConfigHandle>,
    ) -> Self {
        let transport = Arc::new(HttpPcapParserTransport::new(http.clone()));
        Self {
            db,
            repository,
            catalog: catalog.into(),
            http,
            transport,
            tasks,
            config,
            kurohead: None,
        }
    }

    pub fn with_kurohead(mut self, kurohead: KuroheadBusClient) -> Self {
        self.kurohead = Some(kurohead);
        self
    }

    pub fn with_transport(
        db: Database,
        repository: WwRepository,
        catalog: impl Into<crate::utils::hot_data::CatalogHandle>,
        http: PluginHttpClient,
        transport: Arc<dyn PcapParserTransport>,
        tasks: Arc<PluginTaskScope>,
        config: Option<PluginConfigHandle>,
    ) -> Arc<Self> {
        Arc::new(Self {
            db,
            repository,
            catalog: catalog.into(),
            http,
            transport,
            tasks,
            config,
            kurohead: None,
        })
    }

    pub fn http(&self) -> &PluginHttpClient {
        &self.http
    }

    pub fn tasks(&self) -> &Arc<PluginTaskScope> {
        &self.tasks
    }

    pub fn is_enabled(&self) -> bool {
        self.config
            .as_ref()
            .and_then(|c| c.snapshot().get("pcap_enabled").and_then(Value::as_bool))
            .unwrap_or(true)
    }

    pub fn api_url(&self) -> &'static str {
        DEFAULT_PCAP_API_URL
    }

    pub async fn web_base_url(&self) -> String {
        resolve_web_base_url(self.kurohead.as_ref()).await
    }

    pub async fn resolve_owner_for_event(
        &self,
        event: &nuono_plugin::Event<'_>,
    ) -> Result<ResolvedOwner> {
        let native = crate::identity::NativeOwner::from_event(event)?;
        self.repository.resolve_owner(&native).await
    }

    fn active_user_key(user_id: i64) -> String {
        format!("u:{user_id}")
    }

    /// 为指定用户获取或签发 10 分钟有效的抓包上传短链接：有效期内未失败时复用，失败后重发指令换新。
    pub async fn create_upload_url(
        &self,
        owner: &ResolvedOwner,
        requested_server: Option<&str>,
    ) -> Result<ShortWebLink> {
        ensure!(
            self.is_enabled(),
            crate::utils::error_reply::UserError(
                "管理员已关闭 PCAP 抓包上传功能，请使用 ww分析 附配装图导入。".into()
            )
        );
        let server = match requested_server {
            Some(raw) => {
                let normalized = normalize_overseas_server_id(raw).ok_or_else(|| {
                    crate::utils::error_reply::user_error(
                        "区服无效，国际服支持：asia / america / europe / hmt / sea",
                    )
                })?;
                Some(normalized.to_owned())
            }
            None => None,
        };
        let now = Utc::now();
        let now_ms = now.timestamp_millis();
        let tickets = action_state::collection(TICKET_COLLECTION)?;
        let actives = action_state::collection(ACTIVE_TICKET_COLLECTION)?;
        let user_key = Self::active_user_key(owner.storage_key());
        let base = self.web_base_url().await;

        if let Some(active_record) = self.db.state_record(&actives, &user_key).await? {
            let active_stamp = active_record.stamp();
            if let Ok(active) = serde_json::from_value::<ActivePcapTicket>(active_record.value) {
                let old_key = hash_ticket_key(&active.ticket_id);
                if let Some(ticket_record) = self.db.state_record(&tickets, &old_key).await? {
                    let stamp = ticket_record.stamp();
                    if let Ok(mut existing) =
                        serde_json::from_value::<PcapUploadTicket>(ticket_record.value)
                    {
                        if existing.expires_at_ms > now_ms && !existing.failed {
                            if existing.requested_server != server {
                                existing.requested_server = server;
                                let _ = self
                                    .db
                                    .state_compare_exchange(
                                        &tickets,
                                        &old_key,
                                        &stamp,
                                        1,
                                        serde_json::to_value(&existing)?,
                                        Some(existing.expires_at_ms),
                                    )
                                    .await;
                            }
                            return Ok(ShortWebLink {
                                url: format!("{base}/i/p/{}", active.ticket_id),
                                expires_at_ms: existing.expires_at_ms,
                                reused: true,
                            });
                        }
                        let _ = self.db.state_delete_if(&tickets, &old_key, &stamp).await;
                    }
                }
            }
            let _ = self
                .db
                .state_delete_if(&actives, &user_key, &active_stamp)
                .await;
        }

        let ticket_id = generate_short_ticket();
        let expires_at_ms = (now + chrono::Duration::seconds(TICKET_TTL_SECS)).timestamp_millis();
        let payload = PcapUploadTicket {
            native_owner: owner.native().clone(),
            requested_server: server,
            created_at_ms: now_ms,
            expires_at_ms,
            in_flight: false,
            failed: false,
        };
        self.db
            .state_create(
                &tickets,
                &hash_ticket_key(&ticket_id),
                1,
                serde_json::to_value(&payload)?,
                Some(expires_at_ms),
            )
            .await?;
        let active_value = serde_json::to_value(ActivePcapTicket {
            ticket_id: ticket_id.clone(),
            expires_at_ms,
        })?;
        upsert_state_record(
            &self.db,
            &actives,
            &user_key,
            active_value,
            Some(expires_at_ms),
        )
        .await;
        Ok(ShortWebLink {
            url: format!("{base}/i/p/{ticket_id}"),
            expires_at_ms,
            reused: false,
        })
    }

    pub async fn load_ticket(&self, ticket_id: &str) -> Result<PcapUploadTicket> {
        ensure!(is_valid_ticket_format(ticket_id), "上传链接无效");
        let collection = action_state::collection(TICKET_COLLECTION)?;
        let key = hash_ticket_key(ticket_id);
        let Some(record) = self.db.state_record(&collection, &key).await? else {
            anyhow::bail!("上传链接已失效或已使用，请回到聊天重新发送 ww上传pcap");
        };
        let stamp = record.stamp();
        let ticket: PcapUploadTicket = serde_json::from_value(record.value)?;
        if Utc::now().timestamp_millis() > ticket.expires_at_ms {
            let _ = self.db.state_delete_if(&collection, &key, &stamp).await;
            anyhow::bail!("上传链接已过期（超过 10 分钟），请重新发送 ww上传pcap");
        }
        Ok(ticket)
    }

    async fn claim_ticket_in_flight(&self, ticket_id: &str) -> Result<PcapUploadTicket> {
        ensure!(is_valid_ticket_format(ticket_id), "上传链接无效");
        let collection = action_state::collection(TICKET_COLLECTION)?;
        let key = hash_ticket_key(ticket_id);
        let Some(record) = self.db.state_record(&collection, &key).await? else {
            anyhow::bail!("上传链接已失效或已使用，请回到聊天重新发送 ww上传pcap");
        };
        let mut ticket: PcapUploadTicket = serde_json::from_value(record.value.clone())?;
        if Utc::now().timestamp_millis() > ticket.expires_at_ms {
            let _ = self
                .db
                .state_delete_if(&collection, &key, &record.stamp())
                .await;
            anyhow::bail!("上传链接已过期（超过 10 分钟），请重新发送 ww上传pcap");
        }
        ensure!(!ticket.in_flight, "抓包文件正在解析上传中，请勿重复提交");
        ticket.in_flight = true;
        let updated = self
            .db
            .state_compare_exchange(
                &collection,
                &key,
                &record.stamp(),
                1,
                serde_json::to_value(&ticket)?,
                Some(ticket.expires_at_ms),
            )
            .await?;
        ensure!(updated.is_some(), "该上传请求正在处理中，请勿重复提交");
        Ok(ticket)
    }

    async fn release_ticket_in_flight(&self, ticket_id: &str, mark_failed: bool) {
        let Ok(collection) = action_state::collection(TICKET_COLLECTION) else {
            return;
        };
        let key = hash_ticket_key(ticket_id);
        let Ok(Some(record)) = self.db.state_record(&collection, &key).await else {
            return;
        };
        let Ok(mut ticket) = serde_json::from_value::<PcapUploadTicket>(record.value.clone())
        else {
            return;
        };
        if !ticket.in_flight && !(mark_failed && !ticket.failed) {
            return;
        }
        if Utc::now().timestamp_millis() > ticket.expires_at_ms {
            let _ = self
                .db
                .state_delete_if(&collection, &key, &record.stamp())
                .await;
            return;
        }
        ticket.in_flight = false;
        if mark_failed {
            ticket.failed = true;
        }
        if let Ok(val) = serde_json::to_value(&ticket) {
            let _ = self
                .db
                .state_compare_exchange(
                    &collection,
                    &key,
                    &record.stamp(),
                    1,
                    val,
                    Some(ticket.expires_at_ms),
                )
                .await;
        }
    }

    async fn consume_ticket(&self, ticket_id: &str, user_id: Option<i64>) {
        if let Ok(collection) = action_state::collection(TICKET_COLLECTION) {
            let key = hash_ticket_key(ticket_id);
            if let Ok(Some(record)) = self.db.state_record(&collection, &key).await {
                let _ = self
                    .db
                    .state_delete_if(&collection, &key, &record.stamp())
                    .await;
            }
        }
        if let Some(uid) = user_id
            && let Ok(actives) = action_state::collection(ACTIVE_TICKET_COLLECTION)
        {
            let user_key = Self::active_user_key(uid);
            if let Ok(Some(record)) = self.db.state_record(&actives, &user_key).await
                && let Ok(active) = serde_json::from_value::<ActivePcapTicket>(record.value.clone())
                && active.ticket_id == ticket_id
            {
                let _ = self
                    .db
                    .state_delete_if(&actives, &user_key, &record.stamp())
                    .await;
            }
        }
    }

    /// 处理网页端上传的 `.pcap` 文件：先原子抢占票据防并发重放，再调用解析服务并将全角色面板统一落入主表。
    pub async fn process_upload(
        &self,
        ticket_id: &str,
        filename: &str,
        bytes: Vec<u8>,
        selected_server: Option<&str>,
    ) -> Result<PcapUploadOutcome> {
        ensure!(self.is_enabled(), "管理员已关闭 PCAP 抓包上传功能");
        let ticket = self.claim_ticket_in_flight(ticket_id).await?;
        let owner_res = self.repository.resolve_owner(&ticket.native_owner).await;
        let outcome = match owner_res {
            Ok(owner) => {
                let uid = owner.storage_key();
                self.import_pcap_bytes(
                    &owner,
                    filename,
                    bytes,
                    ticket.requested_server.as_deref(),
                    selected_server,
                )
                .await
                .map(|o| (uid, o))
            }
            Err(err) => Err(err),
        };
        match outcome {
            Ok((uid, outcome)) => {
                self.consume_ticket(ticket_id, Some(uid)).await;
                Ok(outcome)
            }
            Err(err) => {
                self.release_ticket_in_flight(ticket_id, true).await;
                Err(err)
            }
        }
    }

    /// 处理聊天窗口直接发送的 `.pcap` 文件附件（默认私聊触发，可由管理员在配置中开启群聊直传）。
    pub async fn process_direct_file(
        &self,
        owner: &ResolvedOwner,
        filename: &str,
        bytes: Vec<u8>,
    ) -> Result<PcapUploadOutcome> {
        ensure!(self.is_enabled(), "管理员已关闭 PCAP 抓包上传功能");
        self.import_pcap_bytes(owner, filename, bytes, None, None)
            .await
    }

    async fn import_pcap_bytes(
        &self,
        owner: &ResolvedOwner,
        filename: &str,
        bytes: Vec<u8>,
        requested_server: Option<&str>,
        selected_server: Option<&str>,
    ) -> Result<PcapUploadOutcome> {
        ensure!(!bytes.is_empty(), "上传文件为空，请选择有效的 .pcap 文件");
        ensure!(
            bytes.len() <= MAX_PCAP_FILE_BYTES,
            "文件体积超出上限（最大 20 MB）"
        );
        let lower_name = filename.trim().to_ascii_lowercase();
        if lower_name.ends_with(".pcapng") {
            anyhow::bail!("暂不支持 .pcapng 格式，请在抓包工具中另存为标准 .pcap 格式后再上传");
        }
        ensure!(
            lower_name.ends_with(".pcap"),
            "文件格式不支持，请上传标准 .pcap 抓包文件"
        );

        let response = self
            .transport
            .parse_file(self.api_url(), "capture.pcap", bytes)
            .await?;

        let catalog = self.catalog.get();
        let catalog_version = catalog.version().to_owned();
        let parsed = self
            .tasks
            .render("pcap-parse-panels", move || {
                parse_pcap_response(&response, &catalog)
            })
            .await?;

        let server_id = self
            .resolve_target_server(owner, requested_server, &parsed.account, selected_server)
            .await?;

        let now = Utc::now();
        let report = self
            .repository
            .save_imported_panels(
                owner,
                &parsed.account.uid,
                &server_id,
                &parsed.details,
                PanelDataSource::Pcap,
                true,
                &catalog_version,
                now,
            )
            .await?;

        self.save_baseline(
            owner,
            &parsed.account.uid,
            &server_id,
            &parsed.details,
            now.timestamp_millis(),
        )
        .await?;

        let sample_characters = parsed
            .details
            .iter()
            .take(12)
            .map(|d| format!("{} Lv.{}", d.role.role_name, d.level))
            .collect();

        Ok(PcapUploadOutcome {
            uid: parsed.account.uid,
            server_label: overseas_server_label(&server_id).to_owned(),
            server_id,
            account_name: parsed.account.name,
            account_level: parsed.account.level,
            world_level: parsed.account.world_level,
            achievement_count: parsed.account.achievement_count,
            achievement_star: parsed.account.achievement_star,
            total_characters: parsed.details.len(),
            updated_characters: report.updated.len(),
            unchanged_characters: report.unchanged.len(),
            skipped_characters: parsed.skipped_characters.len(),
            weapon_count: parsed.weapon_count,
            equipped_echo_roles: parsed.equipped_echo_roles,
            sample_characters,
        })
    }

    async fn resolve_target_server(
        &self,
        owner: &ResolvedOwner,
        requested_server: Option<&str>,
        account: &PcapAccountSummary,
        selected_server: Option<&str>,
    ) -> Result<String> {
        // 1. 网页下拉框明确指定的国际服区服优先级最高。
        if let Some(raw) = selected_server
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
        {
            let normalized = normalize_overseas_server_id(raw)
                .ok_or_else(|| anyhow!("所选区服无效，请选择亚服/美服/欧服/港澳台服/东南亚服"))?;
            return Ok(normalized.to_owned());
        }

        // 2. 聊天指令中携带的区服参数。
        if let Some(server) = requested_server.filter(|s| is_overseas_server_id(s)) {
            return Ok(server.to_owned());
        }

        // 3. 若当前用户已绑定该 UID 的唯一国际服记录，则直接复用对应区服。
        let matching: Vec<String> = self
            .repository
            .bindings_for_owner(owner)
            .await?
            .into_iter()
            .filter(|b| b.game_uid == account.uid)
            .filter_map(|b| b.server_id)
            .filter(|s| is_overseas_server_id(s))
            .collect();
        if matching.len() == 1 {
            return Ok(matching[0].clone());
        }

        // 4. 根据国际服 9 位 UID 首数字自动推断大区。
        if let Some(inferred) = infer_overseas_server_from_uid(&account.uid) {
            return Ok(inferred.to_owned());
        }

        anyhow::bail!(
            "无法根据 UID {} 自动识别所属国际服大区，请在页面上手动选择区服后重新上传",
            account.uid
        )
    }

    async fn save_baseline(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        server_id: &str,
        details: &[CharacterDetail],
        saved_at_ms: i64,
    ) -> Result<()> {
        let collection =
            action_state::account_collection(PCAP_BASELINE_COLLECTION, owner.storage_key())?;
        let key = baseline_key(server_id, uid);
        let value = serde_json::to_value(PcapBaseline {
            schema_version: 1,
            uid: uid.to_owned(),
            server_id: server_id.to_owned(),
            saved_at_ms,
            details: details.to_vec(),
        })?;
        if let Some(existing) = self.db.state_record(&collection, &key).await? {
            let _ = self
                .db
                .state_compare_exchange(&collection, &key, &existing.stamp(), 1, value, None)
                .await?;
        } else {
            let _ = self
                .db
                .state_create(&collection, &key, 1, value, None)
                .await?;
        }
        Ok(())
    }

    /// 读取当前账号某个国际服 `(server_id, uid)` 最近一次保存的 PCAP 全角色基准快照。
    pub async fn load_baseline(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        server_id: &str,
    ) -> Result<Option<PcapBaseline>> {
        let collection =
            action_state::account_collection(PCAP_BASELINE_COLLECTION, owner.storage_key())?;
        let key = baseline_key(server_id, uid);
        let Some(record) = self.db.state_record(&collection, &key).await? else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_value(record.value)?))
    }

    /// 从最新保存的 PCAP 基准快照恢复国际服全角色或指定角色至 `wuwa_characters` 主表。
    ///
    /// 若该国际服 UID 尚未上传过抓包，返回 `Ok(None)`，由上层引导先上传 `.pcap`。
    pub async fn restore_from_baseline(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        server_id: &str,
        role_ids: Option<&[u32]>,
    ) -> Result<Option<RefreshReport>> {
        let Some(baseline) = self.load_baseline(owner, uid, server_id).await? else {
            return Ok(None);
        };
        let selected: Vec<CharacterDetail> = match role_ids {
            Some(ids) => baseline
                .details
                .into_iter()
                .filter(|d| ids.contains(&d.role.role_id))
                .collect(),
            None => baseline.details,
        };
        if selected.is_empty() {
            return Err(crate::utils::error_reply::user_error(
                "最近一次保存的 PCAP 抓包中不包含所选角色，请使用 ww上传pcap 上传新的抓包文件。",
            ));
        }
        let catalog = self.catalog.get();
        let report = self
            .repository
            .save_imported_panels(
                owner,
                uid,
                server_id,
                &selected,
                PanelDataSource::Pcap,
                role_ids.is_none(),
                catalog.version(),
                Utc::now(),
            )
            .await?;
        Ok(Some(RefreshReport {
            game_uid: uid.to_owned(),
            updated: report.updated,
            unchanged: report.unchanged,
            failed: Vec::new(),
            superseded: false,
        }))
    }
}
