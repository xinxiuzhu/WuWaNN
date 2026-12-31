//! 云·鸣潮抽卡登录与自动刷新服务：
//! - 签发 10 分钟一次性网页登录票据（状态键存 SHA-256 哈希，CAS 原子抢占防并发重放，短信接口单票据限频与冷却）；
//! - 后端直连库洛 H5 SDK（极验 v4 短信验证码 -> SDK Token）与云·鸣潮接口（`Login/Login` -> `Message/GameRecordInfo`）；
//! - 敏感 `sdk_token` 与 `game_token` 统一写入宿主加密密钥库 `PluginSecretStore`，状态表仅保存元数据与密钥索引；
//! - 登录完成后自动同步一次抽卡记录并向发起会话回推抽卡记录图，后续用户可直接发送 `ww刷新抽卡` 一键刷新，解绑/清除角色时联动销毁密钥。

use std::{fmt, sync::Arc, time::Duration};

use anyhow::{Context, Result, anyhow, bail, ensure};
use chrono::Utc;
use nuono_plugin::{
    Bot, Database, PluginHttpClient, PluginSecretStore, db::PluginDataStore,
    domain::MessageSegment, media::ImageSource,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    GachaService,
    analysis::analyze_pulls,
    model::{selector_uid, validate_uid},
};
use crate::{
    database::{AvatarIdentity, GachaImportOutcome, GachaOwner, WwRepository, action_state},
    graphics::CardRenderer,
    identity::{NativeOwner, ResolvedOwner},
    integrations::kuro::{GachaLink, KuroheadBusClient},
    native_delivery::NativeNotificationTarget,
    user_avatar::AvatarStore,
    web::{
        ShortWebLink, generate_short_ticket, hash_ticket_key, is_valid_ticket_format,
        resolve_web_base_url, upsert_state_record,
    },
};

const SDK_SEND_SMS_URL: &str = "https://sdkapi.kurogame.com/sdkcom/v2/login/getPhoneCode.lg";
const SDK_PHONE_LOGIN_URL: &str = "https://sdkapi.kurogame.com/sdkcom/v2/login/phoneCode.lg";
const SDK_GET_TOKEN_URL: &str = "https://sdkapi.kurogame.com/sdkcom/v2/auth/getToken.lg";
const CLOUD_LOGIN_URL: &str = "https://cloud-game-sh.aki-game.com/Login/Login";
const CLOUD_RECORD_URL: &str = "https://cloud-game-sh.aki-game.com/Message/GameRecordInfo";

/// 云·鸣潮 H5 SDK 极验 v4 验证配置编号。
pub const CLOUD_GEETEST_CAPTCHA_ID: &str = "1dd87176b1565667de6f8add815425ed";

const SDK_KR_VER: &str = "1.9.0";
const CLOUD_APP_VERSION: &str = "2.8.2";
const CLOUD_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/132.0.0.0 Safari/537.36";

const TICKET_COLLECTION: &str = "cloud_gacha_tickets";
const ACTIVE_TICKET_COLLECTION: &str = "cloud_gacha_active_users";
const CREDENTIAL_COLLECTION: &str = "cloud_gacha_credentials";
const LATEST_UID_KEY: &str = "latest_uid";
const TICKET_TTL_SECS: i64 = 600;
const MAX_SMS_PER_TICKET: u8 = 5;
const SMS_COOLDOWN_MS: i64 = 60_000;
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);

/// 一次性云鸣潮网页登录票据（经 SHA-256 哈希键存入状态表，支持 CAS 防重放与短信限频）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CloudLoginTicket {
    pub native_owner: NativeOwner,
    pub device_num: String,
    pub device_id: String,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
    #[serde(default)]
    pub sms_count: u8,
    #[serde(default)]
    pub last_sms_at_ms: Option<i64>,
    #[serde(default)]
    pub in_flight: bool,
    /// 最近一次登录或发码是否失败；失败后网页仍可重试，回聊天重发 `ww抽卡登录` 时会自动换新并作废旧链接。
    #[serde(default)]
    pub failed: bool,
    /// 发起 `ww抽卡登录` 的聊天投递目标，用于在网页登录完成后自动推送抽卡记录图。
    #[serde(default)]
    pub notification_target: Option<NativeNotificationTarget>,
    /// 发起者展示昵称（优先群名片，用于绘制抽卡记录卡顶栏）。
    #[serde(default)]
    pub display_name: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ActiveCloudTicket {
    ticket_id: String,
    expires_at_ms: i64,
}

/// 持久化在账号状态表中的云鸣潮凭据元数据（绝不存放明文 Token，仅记录加密密钥键名）。
#[derive(Clone, Serialize, Deserialize)]
struct CloudGachaCredentialMeta {
    schema_version: u32,
    uid: String,
    server_id: Option<String>,
    cuid: String,
    username: String,
    masked_phone: String,
    sdk_token_secret_key: String,
    game_token_secret_key: String,
    device_id: String,
    device_num: String,
    updated_at_ms: i64,
}

/// 内存态的已解密云鸣潮凭据（仅在运行时从 `PluginSecretStore` 读出，Debug 隐藏全部敏感值）。
#[derive(Clone)]
struct ResolvedCloudCredential {
    meta: CloudGachaCredentialMeta,
    sdk_token: String,
    game_token: String,
}

impl fmt::Debug for ResolvedCloudCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedCloudCredential")
            .field("uid", &self.meta.uid)
            .field("server_id", &self.meta.server_id)
            .field("username", &self.meta.username)
            .field("masked_phone", &self.meta.masked_phone)
            .field("updated_at_ms", &self.meta.updated_at_ms)
            .finish_non_exhaustive()
    }
}

/// 前端极验 v4 验证回调参数。
#[derive(Clone, Debug, Deserialize)]
pub struct GeetestValidate {
    pub lot_number: String,
    pub captcha_output: String,
    pub pass_token: String,
    pub gen_time: String,
}

/// 网页登录成功后的结果摘要（供成功页面展示）。
#[derive(Clone, Debug)]
pub struct CloudLoginOutcome {
    pub uid: String,
    pub username: String,
    pub masked_phone: String,
    pub synced: bool,
    pub sync_note: String,
    pub added: usize,
    pub matched: usize,
}

/// `ww刷新抽卡` 通过云鸣潮凭证自动刷新后的结果。
#[derive(Clone, Debug)]
pub struct CloudRefreshOutcome {
    pub uid: String,
    pub outcome: GachaImportOutcome,
}

/// 从云·鸣潮 `GameRecordInfo` 解析出的抽卡查询凭据。
#[derive(Clone)]
pub struct CloudRecordInfo {
    pub player_id: String,
    pub record_id: String,
    pub server_id: Option<String>,
}

impl fmt::Debug for CloudRecordInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloudRecordInfo")
            .field("player_id", &self.player_id)
            .field("has_server_id", &self.server_id.is_some())
            .finish_non_exhaustive()
    }
}

/// 云·鸣潮抽卡登录与自动刷新业务服务。
#[derive(Clone)]
pub struct CloudGachaService {
    db: Database,
    secrets: PluginSecretStore,
    repository: WwRepository,
    gacha: Arc<GachaService>,
    http: PluginHttpClient,
    kurohead: Option<KuroheadBusClient>,
    bot: Option<Arc<Bot>>,
    renderer: Option<Arc<CardRenderer>>,
    avatars: Option<Arc<AvatarStore>>,
}

impl CloudGachaService {
    pub fn new(
        db: Database,
        secrets: PluginSecretStore,
        repository: WwRepository,
        gacha: Arc<GachaService>,
        http: PluginHttpClient,
    ) -> Arc<Self> {
        Arc::new(Self::new_inner(db, secrets, repository, gacha, http))
    }

    pub(crate) fn new_inner(
        db: Database,
        secrets: PluginSecretStore,
        repository: WwRepository,
        gacha: Arc<GachaService>,
        http: PluginHttpClient,
    ) -> Self {
        Self {
            db,
            secrets,
            repository,
            gacha,
            http,
            kurohead: None,
            bot: None,
            renderer: None,
            avatars: None,
        }
    }

    pub fn with_kurohead(mut self, kurohead: KuroheadBusClient) -> Self {
        self.kurohead = Some(kurohead);
        self
    }

    /// 注入机器人与卡片渲染器，用于网页抽卡登录完成后自动向原会话推送提示与抽卡记录图。
    pub fn with_delivery(mut self, bot: Option<Arc<Bot>>, renderer: Arc<CardRenderer>) -> Self {
        self.bot = bot;
        self.renderer = Some(renderer);
        self
    }

    /// 注入用户头像缓存服务，让登录完成后自动回推的抽卡记录图展示真实平台头像。
    pub fn with_avatars(mut self, avatars: Arc<AvatarStore>) -> Self {
        self.avatars = Some(avatars);
        self
    }

    pub async fn web_base_url(&self) -> String {
        resolve_web_base_url(self.kurohead.as_ref()).await
    }

    fn active_user_key(user_id: i64) -> String {
        format!("u:{user_id}")
    }

    /// 为当前聊天用户获取或签发 10 分钟有效的云鸣潮抽卡登录短链接：
    /// 有效期内未失败时复用原链接，登录或发码失败后重发指令立即作废旧链接并换新。
    pub async fn create_login_url(
        &self,
        native_owner: &NativeOwner,
        notification_target: Option<NativeNotificationTarget>,
        display_name: Option<String>,
    ) -> Result<ShortWebLink> {
        let resolved = self.repository.resolve_owner(native_owner).await?;
        let now = Utc::now();
        let now_ms = now.timestamp_millis();
        let tickets = action_state::collection(TICKET_COLLECTION)?;
        let actives = action_state::collection(ACTIVE_TICKET_COLLECTION)?;
        let user_key = Self::active_user_key(resolved.storage_key());
        let base = self.web_base_url().await;

        if let Some(active_record) = self.db.state_record(&actives, &user_key).await? {
            let active_stamp = active_record.stamp();
            if let Ok(active) = serde_json::from_value::<ActiveCloudTicket>(active_record.value) {
                let old_key = hash_ticket_key(&active.ticket_id);
                if let Some(ticket_record) = self.db.state_record(&tickets, &old_key).await? {
                    let stamp = ticket_record.stamp();
                    if let Ok(mut ticket) =
                        serde_json::from_value::<CloudLoginTicket>(ticket_record.value)
                    {
                        if ticket.expires_at_ms > now_ms
                            && !ticket.failed
                            && ticket.sms_count < MAX_SMS_PER_TICKET
                        {
                            // 复用期间同步刷新回推会话与昵称，保证登录成功后回到最新发起窗口。
                            if notification_target.is_some() || display_name.is_some() {
                                if notification_target.is_some() {
                                    ticket.notification_target = notification_target;
                                }
                                if display_name.is_some() {
                                    ticket.display_name = display_name;
                                }
                                if let Ok(value) = serde_json::to_value(&ticket) {
                                    let _ = self
                                        .db
                                        .state_compare_exchange(
                                            &tickets,
                                            &old_key,
                                            &stamp,
                                            1,
                                            value,
                                            Some(ticket.expires_at_ms),
                                        )
                                        .await;
                                }
                            }
                            return Ok(ShortWebLink {
                                url: format!("{base}/i/g/{}", active.ticket_id),
                                expires_at_ms: ticket.expires_at_ms,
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
        let ticket = CloudLoginTicket {
            native_owner: native_owner.clone(),
            device_num: generate_device_num(),
            device_id: Uuid::new_v4().to_string(),
            created_at_ms: now_ms,
            expires_at_ms,
            sms_count: 0,
            last_sms_at_ms: None,
            in_flight: false,
            failed: false,
            notification_target,
            display_name,
        };
        self.db
            .state_create(
                &tickets,
                &hash_ticket_key(&ticket_id),
                1,
                serde_json::to_value(&ticket)?,
                Some(expires_at_ms),
            )
            .await?;
        let active_value = serde_json::to_value(ActiveCloudTicket {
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
            url: format!("{base}/i/g/{ticket_id}"),
            expires_at_ms,
            reused: false,
        })
    }

    pub async fn load_ticket(&self, ticket_id: &str) -> Result<CloudLoginTicket> {
        ensure!(is_valid_ticket_format(ticket_id), "登录链接格式无效");
        let collection = action_state::collection(TICKET_COLLECTION)?;
        let key = hash_ticket_key(ticket_id);
        let Some(record) = self.db.state_record(&collection, &key).await? else {
            bail!("登录链接已失效或已使用，请回到聊天重新发送 ww抽卡登录");
        };
        let stamp = record.stamp();
        let ticket: CloudLoginTicket = serde_json::from_value(record.value)?;
        if Utc::now().timestamp_millis() > ticket.expires_at_ms {
            let _ = self.db.state_delete_if(&collection, &key, &stamp).await;
            bail!("登录链接已过期（超过 10 分钟），请回到聊天重新发送 ww抽卡登录");
        }
        Ok(ticket)
    }

    /// 原子登记一次短信发送配额（单票据最多 5 次、间隔 60 秒），先占位再调用上游，防止并发刷短信。
    async fn reserve_sms_quota(&self, ticket_id: &str) -> Result<CloudLoginTicket> {
        ensure!(is_valid_ticket_format(ticket_id), "登录链接格式无效");
        let collection = action_state::collection(TICKET_COLLECTION)?;
        let key = hash_ticket_key(ticket_id);
        let Some(record) = self.db.state_record(&collection, &key).await? else {
            bail!("登录链接已失效或已使用，请回到聊天重新发送 ww抽卡登录");
        };
        let mut ticket: CloudLoginTicket = serde_json::from_value(record.value.clone())?;
        let now_ms = Utc::now().timestamp_millis();
        if now_ms > ticket.expires_at_ms {
            let _ = self
                .db
                .state_delete_if(&collection, &key, &record.stamp())
                .await;
            bail!("登录链接已过期（超过 10 分钟），请回到聊天重新发送 ww抽卡登录");
        }
        ensure!(!ticket.in_flight, "当前登录请求正在处理中，请勿重复操作");
        if ticket.sms_count >= MAX_SMS_PER_TICKET {
            bail!("当前登录链接发送验证码次数已达上限，请回聊天重新发送 ww抽卡登录");
        }
        if let Some(last_ms) = ticket.last_sms_at_ms {
            let elapsed = now_ms.saturating_sub(last_ms);
            if elapsed < SMS_COOLDOWN_MS {
                let remain = ((SMS_COOLDOWN_MS - elapsed) as u64).div_ceil(1000);
                bail!("短信发送过于频繁，请在 {remain} 秒后重试");
            }
        }
        ticket.sms_count += 1;
        ticket.last_sms_at_ms = Some(now_ms);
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
        ensure!(updated.is_some(), "请求并发冲突，请稍后重试");
        Ok(ticket)
    }

    /// 原子抢占登录票据进入 `in_flight` 状态，防止同一张票据被并发提交重放。
    async fn claim_ticket_in_flight(&self, ticket_id: &str) -> Result<CloudLoginTicket> {
        ensure!(is_valid_ticket_format(ticket_id), "登录链接格式无效");
        let collection = action_state::collection(TICKET_COLLECTION)?;
        let key = hash_ticket_key(ticket_id);
        let Some(record) = self.db.state_record(&collection, &key).await? else {
            bail!("登录链接已失效或已使用，请回到聊天重新发送 ww抽卡登录");
        };
        let mut ticket: CloudLoginTicket = serde_json::from_value(record.value.clone())?;
        let now_ms = Utc::now().timestamp_millis();
        if now_ms > ticket.expires_at_ms {
            let _ = self
                .db
                .state_delete_if(&collection, &key, &record.stamp())
                .await;
            bail!("登录链接已过期（超过 10 分钟），请回到聊天重新发送 ww抽卡登录");
        }
        ensure!(!ticket.in_flight, "登录正在提交处理中，请勿重复点击");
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
        ensure!(updated.is_some(), "登录请求已被处理，请勿重复提交");
        Ok(ticket)
    }

    /// 仅在登录校验失败（如验证码输错）时将未过期票据释放回可重试态，并记为失败以便回聊天重发指令换新。
    async fn release_ticket_in_flight(&self, ticket_id: &str, mark_failed: bool) {
        let Ok(collection) = action_state::collection(TICKET_COLLECTION) else {
            return;
        };
        let key = hash_ticket_key(ticket_id);
        let Ok(Some(record)) = self.db.state_record(&collection, &key).await else {
            return;
        };
        let Ok(mut ticket) = serde_json::from_value::<CloudLoginTicket>(record.value.clone())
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
                && let Ok(active) =
                    serde_json::from_value::<ActiveCloudTicket>(record.value.clone())
                && active.ticket_id == ticket_id
            {
                let _ = self
                    .db
                    .state_delete_if(&actives, &user_key, &record.stamp())
                    .await;
            }
        }
    }

    /// 第一步：携带极验 v4 校验参数请求库洛 H5 SDK 下发短信验证码（受单票据限频与冷却保护）。
    pub async fn send_sms_code(
        &self,
        ticket_id: &str,
        phone: &str,
        geetest: &GeetestValidate,
    ) -> Result<()> {
        let phone = validate_cn_phone(phone)?;
        ensure!(
            !geetest.lot_number.trim().is_empty()
                && !geetest.captcha_output.trim().is_empty()
                && !geetest.pass_token.trim().is_empty()
                && !geetest.gen_time.trim().is_empty(),
            "人机验证参数不完整，请重新完成验证"
        );
        let ticket = self.reserve_sms_quota(ticket_id).await?;

        let mut form = sdk_base_form(&ticket.device_num);
        form.push(("phone", phone.to_owned()));
        form.push(("geetestLotNumber", geetest.lot_number.trim().to_owned()));
        form.push((
            "geetestCaptchaOutput",
            geetest.captcha_output.trim().to_owned(),
        ));
        form.push(("geetestPassToken", geetest.pass_token.trim().to_owned()));
        form.push(("geetestGenTime", geetest.gen_time.trim().to_owned()));

        let body = match self.post_sdk_form(SDK_SEND_SMS_URL, &form).await {
            Ok(body) => body,
            Err(err) => {
                self.release_ticket_in_flight(ticket_id, true).await;
                return Err(err);
            }
        };
        if let Err(err) = ensure_api_ok(&body, "短信验证码发送失败") {
            self.release_ticket_in_flight(ticket_id, true).await;
            return Err(err);
        }
        Ok(())
    }

    /// 第二至五步：原子抢占票据 -> 验证码登录 -> 加密落库 -> 销毁票据 -> 自动同步一次抽卡记录。
    pub async fn complete_sms_login(
        &self,
        ticket_id: &str,
        phone: &str,
        code: &str,
    ) -> Result<CloudLoginOutcome> {
        let phone = validate_cn_phone(phone)?;
        let code = code.trim();
        ensure!(
            (4..=8).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_digit()),
            "请输入有效的数字短信验证码"
        );
        let ticket = self.claim_ticket_in_flight(ticket_id).await?;

        let flow_result = self
            .execute_sms_login_flow(&ticket, ticket_id, phone, code)
            .await;
        if flow_result.is_err() {
            self.release_ticket_in_flight(ticket_id, true).await;
        }
        flow_result
    }

    async fn execute_sms_login_flow(
        &self,
        ticket: &CloudLoginTicket,
        ticket_id: &str,
        phone: &str,
        code: &str,
    ) -> Result<CloudLoginOutcome> {
        // 1. 手机号 + 验证码换取授权码
        let mut login_form = sdk_base_form(&ticket.device_num);
        login_form.push(("phone", phone.to_owned()));
        login_form.push(("code", code.to_owned()));
        let login_res = self.post_sdk_form(SDK_PHONE_LOGIN_URL, &login_form).await?;
        ensure_api_ok(&login_res, "验证码登录失败，请检查验证码是否正确")?;
        let login_data = login_res
            .get("data")
            .and_then(Value::as_object)
            .ok_or_else(|| anyhow!("库洛登录响应缺少用户数据"))?;
        let sdk_code = value_to_string(login_data.get("code"))
            .ok_or_else(|| anyhow!("库洛登录响应缺少授权码"))?;
        let cuid = value_to_string(login_data.get("cuid"))
            .ok_or_else(|| anyhow!("库洛登录响应缺少账号标识"))?;
        let username =
            value_to_string(login_data.get("username")).unwrap_or_else(|| mask_phone(phone));
        let masked = mask_phone(
            value_to_string(login_data.get("phone"))
                .as_deref()
                .unwrap_or(phone),
        );

        // 2. 授权码换取 SDK access_token
        let mut token_form = sdk_base_form(&ticket.device_num);
        token_form.push(("grant_type", "authorization_code".to_owned()));
        token_form.push(("code", sdk_code));
        let token_res = self.post_sdk_form(SDK_GET_TOKEN_URL, &token_form).await?;
        ensure_api_ok(&token_res, "换取登录凭据失败，请重试")?;
        let sdk_token = token_res
            .get("data")
            .and_then(|d| value_to_string(d.get("access_token")))
            .ok_or_else(|| anyhow!("未能获取到有效的登录凭据"))?;

        // 3. 登录云·鸣潮业务服务获取 game_token
        let game_token = self
            .cloud_game_login(&cuid, &username, &sdk_token, &ticket.device_id)
            .await?;

        // 4. 拉取云·鸣潮抽卡记录凭据（playerId / recordId）
        let record_info = self
            .fetch_game_record_info(&game_token, &ticket.device_id)
            .await?;

        // 5. 敏感 Token 写入宿主加密密钥库，普通状态表仅保存元数据与密钥键名
        let owner = self.repository.resolve_owner(&ticket.native_owner).await?;
        self.save_credential(
            &owner,
            &record_info.player_id,
            record_info.server_id.clone(),
            cuid,
            username.clone(),
            masked.clone(),
            &sdk_token,
            &game_token,
            &ticket.device_id,
            &ticket.device_num,
        )
        .await?;
        self.consume_ticket(ticket_id, Some(owner.storage_key()))
            .await;

        // 6. 立即同步一次最新抽卡记录（凭证已安全保存，即使首次拉取波动也不影响已存凭证）
        let gacha_owner = GachaOwner {
            route: ticket.native_owner.route().clone(),
            identity: ticket.native_owner.identity().clone(),
        };
        let selector = self
            .dataset_selector_for_uid(&owner, &record_info.player_id)
            .await;
        let link = GachaLink::from_parts(
            record_info.record_id,
            Some(record_info.player_id.clone()),
            record_info.server_id,
        )?;
        let outcome = match self
            .gacha
            .import_parsed_link(gacha_owner.clone(), selector.clone(), link)
            .await
        {
            Ok(outcome) => {
                let (added, matched, sync_note) = match outcome {
                    GachaImportOutcome::Applied { added, matched, .. } => (
                        added,
                        matched,
                        format!("已自动同步抽卡记录：新增 {added} 条，匹配 {matched} 条。"),
                    ),
                    GachaImportOutcome::AlreadyApplied { matched, .. } => (
                        0,
                        matched,
                        "本地抽卡记录已是最新，无需重复写入。".to_owned(),
                    ),
                    GachaImportOutcome::Conflict { .. } => (
                        0,
                        0,
                        "登录凭证已保存；抽卡记录同时有更新，回聊天发 ww刷新抽卡 即可重试。"
                            .to_owned(),
                    ),
                };
                CloudLoginOutcome {
                    uid: record_info.player_id,
                    username,
                    masked_phone: masked,
                    synced: true,
                    sync_note,
                    added,
                    matched,
                }
            }
            Err(err) => {
                tracing::warn!(uid = %record_info.player_id, error = %err, "云鸣潮登录成功但首次自动拉取抽卡记录未完成");
                CloudLoginOutcome {
                    uid: record_info.player_id,
                    username,
                    masked_phone: masked,
                    synced: false,
                    sync_note: "云鸣潮凭据已保存，但本次自动拉取抽卡记录超时或波动，可回聊天直接发送 ww刷新抽卡 重试。".to_owned(),
                    added: 0,
                    matched: 0,
                }
            }
        };

        // 7. 后台向发起 `ww抽卡登录` 的原会话推送登录完成提示、抽卡记录图与 `ww刷新抽卡` 引导，不阻塞网页响应。
        if let Some(target) = ticket.notification_target.clone() {
            let service = self.clone();
            let display_name = ticket.display_name.clone();
            let outcome_copy = outcome.clone();
            let _ = self
                .gacha
                .tasks()
                .try_spawn("cloud-gacha-post-login", async move {
                    service
                        .notify_login_completed(
                            owner,
                            target,
                            display_name,
                            gacha_owner,
                            selector,
                            outcome_copy,
                        )
                        .await;
                });
        }

        Ok(outcome)
    }

    /// 网页抽卡登录完成后，向发起会话推送完成提示、抽卡记录图与后续刷新指令提醒。
    async fn notify_login_completed(
        &self,
        owner: ResolvedOwner,
        target: NativeNotificationTarget,
        display_name: Option<String>,
        gacha_owner: GachaOwner,
        selector: String,
        outcome: CloudLoginOutcome,
    ) {
        let Some(bot) = self.bot.as_ref() else {
            return;
        };
        if target.validate_for_owner(&owner).is_err() {
            return;
        }
        if !target.is_private() && self.repository.ensure_group(&target).await.is_err() {
            return;
        }

        let mut prefix = Vec::new();
        if !target.is_private() {
            prefix.push(MessageSegment::At {
                user_id: owner.native().identity().value().to_string(),
            });
            prefix.push(MessageSegment::text(" "));
        }

        if !outcome.synced {
            let mut segments = prefix;
            segments.push(MessageSegment::text(format!(
                "鸣潮抽卡登录成功（UID {}），登录凭据已保存，但本次自动同步抽卡记录未完成。稍后发送 ww刷新抽卡 即可一键同步。",
                outcome.uid
            )));
            if let Err(err) = bot
                .send_native_routed_notify(&target.route, &target.target, segments)
                .await
            {
                tracing::warn!(uid = %outcome.uid, error = %err, "抽卡登录完成文字回执发送失败");
            }
            return;
        }

        let sync_detail = if outcome.added > 0 {
            format!("已自动同步抽卡记录（新增 {} 条）", outcome.added)
        } else {
            "抽卡记录已是最新".to_owned()
        };
        let header_text = format!(
            "鸣潮抽卡登录成功（UID {}），{sync_detail}。后续发送 ww刷新抽卡 即可一键更新：",
            outcome.uid
        );

        let rendered_pages = if let Some(renderer) = self.renderer.as_ref() {
            match self.gacha.snapshot(gacha_owner, selector).await {
                Ok(snapshot) => {
                    let pulls = snapshot
                        .records
                        .iter()
                        .map(|record| record.export_pull())
                        .collect::<Vec<_>>();
                    let avatar = if let Some(store) = self.avatars.as_ref() {
                        let subject = AvatarIdentity {
                            route: owner.native().route().clone(),
                            identity: owner.native().identity().clone(),
                        };
                        store.read(bot, subject, None, false).await.ok()
                    } else {
                        None
                    };
                    match self
                        .gacha
                        .tasks()
                        .render("cloud-gacha-post-login-analysis", move || {
                            analyze_pulls(&pulls)
                        })
                        .await
                    {
                        Ok(analysis) => renderer
                            .gacha_cards(&outcome.uid, display_name, &analysis, avatar)
                            .await
                            .ok(),
                        Err(err) => {
                            tracing::warn!(uid = %outcome.uid, error = %err, "抽卡登录后分析抽卡记录失败");
                            None
                        }
                    }
                }
                Err(err) => {
                    tracing::warn!(uid = %outcome.uid, error = %err, "抽卡登录后读取抽卡快照失败");
                    None
                }
            }
        } else {
            None
        };

        if let Some(pages) = rendered_pages
            && !pages.is_empty()
        {
            for (idx, png) in pages.into_iter().enumerate() {
                let Ok(image) = ImageSource::bytes(png).into_native_segment().await else {
                    continue;
                };
                let mut segments = if idx == 0 {
                    let mut head = prefix.clone();
                    head.push(MessageSegment::text(header_text.clone()));
                    head
                } else {
                    Vec::new()
                };
                segments.push(image);
                if let Err(err) = bot
                    .send_native_routed_notify(&target.route, &target.target, segments)
                    .await
                {
                    tracing::warn!(uid = %outcome.uid, page = idx + 1, error = %err, "抽卡登录完成卡片发送失败");
                    break;
                }
            }
        } else {
            let mut segments = prefix;
            segments.push(MessageSegment::text(format!(
                "鸣潮抽卡登录成功（UID {}），{sync_detail}。可发送 ww抽卡记录 查看统计，后续发送 ww刷新抽卡 即可一键更新。",
                outcome.uid
            )));
            if let Err(err) = bot
                .send_native_routed_notify(&target.route, &target.target, segments)
                .await
            {
                tracing::warn!(uid = %outcome.uid, error = %err, "抽卡登录完成兜底回执发送失败");
            }
        }
    }

    /// 使用宿主密钥库已保存的云·鸣潮凭证一键刷新抽卡记录（供 `ww刷新抽卡` 无链接调用）。
    pub async fn refresh_for_owner(
        &self,
        native_owner: &NativeOwner,
        requested_selector: Option<&str>,
    ) -> Result<CloudRefreshOutcome> {
        let owner = self.repository.resolve_owner(native_owner).await?;
        let cred = self
            .resolve_saved_credential(&owner, requested_selector)
            .await?
            .ok_or_else(|| {
                anyhow!("尚未保存云鸣潮抽卡凭证，请先发送 ww抽卡登录 登录一次；或在私聊使用 ww刷新抽卡 <抽卡链接>。")
            })?;

        // 先尝试复用已有 game_token，若失效则自动用 sdk_token 重登云鸣潮换取新 token 并轮换密文
        let record_info = match self
            .fetch_game_record_info(&cred.game_token, &cred.meta.device_id)
            .await
        {
            Ok(info) => info,
            Err(first_err) if is_record_expired_317(&first_err) => return Err(first_err),
            Err(_) => {
                let fresh_game_token = self
                    .cloud_game_login(
                        &cred.meta.cuid,
                        &cred.meta.username,
                        &cred.sdk_token,
                        &cred.meta.device_id,
                    )
                    .await
                    .map_err(|_| anyhow!("云鸣潮登录凭证已过期，请重新发送 ww抽卡登录 登录。"))?;
                self.rotate_game_token(&owner, &cred.meta, &fresh_game_token)
                    .await?;
                self.fetch_game_record_info(&fresh_game_token, &cred.meta.device_id)
                    .await?
            }
        };

        let selector = requested_selector
            .map(str::to_owned)
            .unwrap_or_else(|| record_info.player_id.clone());
        let selector = if selector.contains('@') {
            selector
        } else {
            self.dataset_selector_for_uid(&owner, &record_info.player_id)
                .await
        };
        let gacha_owner = GachaOwner {
            route: native_owner.route().clone(),
            identity: native_owner.identity().clone(),
        };
        let link = GachaLink::from_parts(
            record_info.record_id,
            Some(record_info.player_id.clone()),
            record_info.server_id,
        )?;
        let outcome = self
            .gacha
            .import_parsed_link(gacha_owner, selector, link)
            .await?;
        Ok(CloudRefreshOutcome {
            uid: record_info.player_id,
            outcome,
        })
    }

    async fn dataset_selector_for_uid(&self, owner: &ResolvedOwner, uid: &str) -> String {
        if let Ok(Some(bound)) = self.repository.bound_account(owner, uid).await
            && let Some(server) = bound.binding.server_id
        {
            return format!("{uid}@{server}");
        }
        uid.to_owned()
    }

    #[expect(clippy::too_many_arguments, reason = "封装凭据元数据与密钥原子落库")]
    async fn save_credential(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        server_id: Option<String>,
        cuid: String,
        username: String,
        masked_phone: String,
        sdk_token: &str,
        game_token: &str,
        device_id: &str,
        device_num: &str,
    ) -> Result<()> {
        let collection =
            action_state::account_collection(CREDENTIAL_COLLECTION, owner.storage_key())?;
        let key = credential_key(uid);
        let old_meta = self
            .db
            .state_record(&collection, &key)
            .await?
            .and_then(|rec| serde_json::from_value::<CloudGachaCredentialMeta>(rec.value).ok());

        let sdk_secret_key = new_secret_key("cloud_gacha_sdk");
        let game_secret_key = new_secret_key("cloud_gacha_game");
        self.secrets
            .set_private(&sdk_secret_key, sdk_token)
            .await
            .context("写入云鸣潮 SDK 加密凭据失败")?;
        if let Err(err) = self.secrets.set_private(&game_secret_key, game_token).await {
            let _ = self.secrets.delete_private(&sdk_secret_key).await;
            return Err(err).context("写入云鸣潮游戏加密凭据失败");
        }

        let meta = CloudGachaCredentialMeta {
            schema_version: 2,
            uid: uid.to_owned(),
            server_id,
            cuid,
            username,
            masked_phone,
            sdk_token_secret_key: sdk_secret_key.clone(),
            game_token_secret_key: game_secret_key.clone(),
            device_id: device_id.to_owned(),
            device_num: device_num.to_owned(),
            updated_at_ms: Utc::now().timestamp_millis(),
        };
        if let Err(err) =
            upsert_state(&self.db, &collection, &key, serde_json::to_value(&meta)?).await
        {
            let _ = self.secrets.delete_private(&sdk_secret_key).await;
            let _ = self.secrets.delete_private(&game_secret_key).await;
            return Err(err);
        }
        let _ = upsert_state(
            &self.db,
            &collection,
            LATEST_UID_KEY,
            json!({ "uid": meta.uid }),
        )
        .await;

        if let Some(old) = old_meta {
            let _ = self.secrets.delete_private(&old.sdk_token_secret_key).await;
            let _ = self
                .secrets
                .delete_private(&old.game_token_secret_key)
                .await;
        }
        Ok(())
    }

    async fn rotate_game_token(
        &self,
        owner: &ResolvedOwner,
        meta: &CloudGachaCredentialMeta,
        fresh_game_token: &str,
    ) -> Result<()> {
        let collection =
            action_state::account_collection(CREDENTIAL_COLLECTION, owner.storage_key())?;
        let key = credential_key(&meta.uid);
        let new_game_key = new_secret_key("cloud_gacha_game");
        self.secrets
            .set_private(&new_game_key, fresh_game_token)
            .await
            .context("轮换云鸣潮游戏加密凭据失败")?;
        let mut updated = meta.clone();
        let old_game_key = std::mem::replace(&mut updated.game_token_secret_key, new_game_key);
        updated.updated_at_ms = Utc::now().timestamp_millis();
        if let Err(err) =
            upsert_state(&self.db, &collection, &key, serde_json::to_value(&updated)?).await
        {
            let _ = self
                .secrets
                .delete_private(&updated.game_token_secret_key)
                .await;
            return Err(err);
        }
        let _ = self.secrets.delete_private(&old_game_key).await;
        Ok(())
    }

    async fn load_credential(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
    ) -> Result<Option<ResolvedCloudCredential>> {
        let collection =
            action_state::account_collection(CREDENTIAL_COLLECTION, owner.storage_key())?;
        let Some(record) = self
            .db
            .state_record(&collection, &credential_key(uid))
            .await?
        else {
            return Ok(None);
        };
        let Ok(meta) = serde_json::from_value::<CloudGachaCredentialMeta>(record.value) else {
            return Ok(None);
        };
        let Some(sdk_token) = self
            .secrets
            .get_private(&meta.sdk_token_secret_key)
            .await?
            .filter(|s| !s.is_empty())
        else {
            return Ok(None);
        };
        let Some(game_token) = self
            .secrets
            .get_private(&meta.game_token_secret_key)
            .await?
            .filter(|s| !s.is_empty())
        else {
            return Ok(None);
        };
        Ok(Some(ResolvedCloudCredential {
            meta,
            sdk_token,
            game_token,
        }))
    }

    async fn resolve_saved_credential(
        &self,
        owner: &ResolvedOwner,
        requested_selector: Option<&str>,
    ) -> Result<Option<ResolvedCloudCredential>> {
        if let Some(sel) = requested_selector {
            let uid = selector_uid(sel);
            return self.load_credential(owner, uid).await;
        }
        if let Ok(Some(binding)) = self.repository.default_binding(owner).await
            && let Some(cred) = self.load_credential(owner, &binding.game_uid).await?
        {
            return Ok(Some(cred));
        }
        let collection =
            action_state::account_collection(CREDENTIAL_COLLECTION, owner.storage_key())?;
        let Some(latest) = self.db.state_record(&collection, LATEST_UID_KEY).await? else {
            return Ok(None);
        };
        let Some(uid) = latest.value.get("uid").and_then(Value::as_str) else {
            return Ok(None);
        };
        self.load_credential(owner, uid).await
    }

    async fn post_sdk_form(&self, url: &str, form: &[(&str, String)]) -> Result<Value> {
        let encoded = serde_urlencoded::to_string(form).context("编码库洛登录表单失败")?;
        let resp = self
            .http
            .raw()
            .post(url)
            .timeout(HTTP_TIMEOUT)
            .header("Kr-Ver", SDK_KR_VER)
            .header(
                "Content-Type",
                "application/x-www-form-urlencoded;charset=UTF-8",
            )
            .header("User-Agent", CLOUD_UA)
            .header("Accept", "application/json, text/plain, */*")
            .body(encoded)
            .send()
            .await
            .context("连接库洛 SDK 登录服务失败，请稍后重试")?;
        let status = resp.status();
        let text = resp.text().await.context("读取库洛 SDK 响应失败")?;
        ensure!(
            status.is_success(),
            "库洛登录服务返回异常状态码 {}",
            status.as_u16()
        );
        serde_json::from_str(&text).context("库洛登录服务响应不是合法 JSON")
    }

    async fn cloud_game_login(
        &self,
        cuid: &str,
        username: &str,
        sdk_token: &str,
        device_id: &str,
    ) -> Result<String> {
        let payload = json!({
            "loginType": 1,
            "userId": cuid,
            "userName": username,
            "token": sdk_token,
            "deviceId": device_id,
            "platform": "web-pc",
            "appVersion": CLOUD_APP_VERSION,
        });
        let resp = self
            .http
            .raw()
            .post(CLOUD_LOGIN_URL)
            .timeout(HTTP_TIMEOUT)
            .header("accept", "application/json, text/plain, */*")
            .header("accept-language", "zh-CN,zh;q=0.9")
            .header("origin", "https://mc.kurogames.com")
            .header("referer", "https://mc.kurogames.com/")
            .header("user-agent", CLOUD_UA)
            .header("x-os", "web")
            .header("x-b3-traceid", device_id)
            .json(&payload)
            .send()
            .await
            .context("连接云·鸣潮登录服务失败，请稍后重试")?;
        let status = resp.status();
        let text = resp.text().await.context("读取云·鸣潮登录响应失败")?;
        ensure!(
            status.is_success(),
            "云·鸣潮登录服务返回异常状态码 {}",
            status.as_u16()
        );
        let body: Value = serde_json::from_str(&text).context("云·鸣潮登录响应格式无效")?;
        ensure_api_ok(&body, "云·鸣潮登录失败")?;
        body.get("data")
            .and_then(|d| value_to_string(d.get("token")))
            .ok_or_else(|| anyhow!("云·鸣潮登录响应缺少游戏凭据"))
    }

    async fn fetch_game_record_info(
        &self,
        game_token: &str,
        device_id: &str,
    ) -> Result<CloudRecordInfo> {
        let resp = self
            .http
            .raw()
            .get(CLOUD_RECORD_URL)
            .timeout(HTTP_TIMEOUT)
            .header("accept", "application/json, text/plain, */*")
            .header("accept-language", "zh-CN,zh;q=0.9")
            .header("origin", "https://mc.kurogames.com")
            .header("referer", "https://mc.kurogames.com/")
            .header("user-agent", CLOUD_UA)
            .header("x-os", "web")
            .header("x-b3-traceid", device_id)
            .header("x-token", game_token)
            .send()
            .await
            .context("连接云·鸣潮抽卡凭据服务失败，请稍后重试")?;
        let status = resp.status();
        let text = resp.text().await.context("读取云·鸣潮抽卡凭据响应失败")?;
        ensure!(
            status.is_success(),
            "云·鸣潮抽卡凭据服务返回异常状态码 {}",
            status.as_u16()
        );
        let body: Value = serde_json::from_str(&text).context("云·鸣潮抽卡凭据响应格式无效")?;
        parse_cloud_record_response(&body)
    }
}

/// 在用户解绑角色或清除历史时，联动删除指定 UID 的云鸣潮元数据与加密密钥。
pub(crate) async fn delete_credential_for_uid(
    db: &Database,
    secrets: &PluginSecretStore,
    owner: &ResolvedOwner,
    selector_or_uid: &str,
) -> Result<()> {
    let uid = selector_uid(selector_or_uid);
    let collection = action_state::account_collection(CREDENTIAL_COLLECTION, owner.storage_key())?;
    let key = credential_key(uid);
    if let Some(record) = db.state_record(&collection, &key).await? {
        if let Ok(meta) = serde_json::from_value::<CloudGachaCredentialMeta>(record.value) {
            let _ = secrets.delete_private(&meta.sdk_token_secret_key).await;
            let _ = secrets.delete_private(&meta.game_token_secret_key).await;
        }
        let _ = db.state_delete(&collection, &key).await;
    }
    if let Some(latest) = db.state_record(&collection, LATEST_UID_KEY).await?
        && latest.value.get("uid").and_then(Value::as_str) == Some(uid)
    {
        let _ = db.state_delete(&collection, LATEST_UID_KEY).await;
    }
    Ok(())
}

/// 在用户清空全部绑定时，联动删除该账号名下所有云鸣潮元数据与加密密钥。
pub(crate) async fn delete_all_credentials_for_owner(
    db: &Database,
    secrets: &PluginSecretStore,
    owner: &ResolvedOwner,
) -> Result<()> {
    let collection = action_state::account_collection(CREDENTIAL_COLLECTION, owner.storage_key())?;
    let mut after: Option<String> = None;
    loop {
        let batch = db.state_list(&collection, after.as_deref(), 100).await?;
        if batch.is_empty() {
            break;
        }
        after = batch.last().map(|(k, _)| k.clone());
        for (key, value) in batch {
            if let Ok(meta) = serde_json::from_value::<CloudGachaCredentialMeta>(value.value) {
                let _ = secrets.delete_private(&meta.sdk_token_secret_key).await;
                let _ = secrets.delete_private(&meta.game_token_secret_key).await;
            }
            let _ = db.state_delete(&collection, &key).await;
        }
    }
    Ok(())
}

/// 解析云·鸣潮 `Message/GameRecordInfo` 响应 JSON。
pub fn parse_cloud_record_response(body: &Value) -> Result<CloudRecordInfo> {
    let code = body.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code == 317 {
        bail!(
            "云鸣潮抽卡记录已过期或暂未生成（code 317），请先打开一次云·鸣潮游戏内的「唤取记录」后再重试。"
        );
    }
    ensure_api_ok(body, "获取云鸣潮抽卡凭据失败")?;
    let data = body
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow!("云鸣潮未返回抽卡凭据数据"))?;
    let player_id = value_to_string(data.get("playerId").or_else(|| data.get("player_id")))
        .ok_or_else(|| anyhow!("云鸣潮返回数据缺少玩家 UID"))?;
    validate_uid(&player_id)?;
    let record_id = value_to_string(data.get("recordId").or_else(|| data.get("record_id")))
        .ok_or_else(|| anyhow!("云鸣潮返回数据缺少抽卡 recordId"))?;
    let server_id = value_to_string(
        data.get("serverId")
            .or_else(|| data.get("server_id"))
            .or_else(|| data.get("svrId")),
    )
    .filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_alphanumeric()));

    // 顺带校验 recordId 合法性
    let _ = GachaLink::from_parts(
        record_id.clone(),
        Some(player_id.clone()),
        server_id.clone(),
    )?;

    Ok(CloudRecordInfo {
        player_id,
        record_id,
        server_id,
    })
}

fn is_record_expired_317(err: &anyhow::Error) -> bool {
    err.to_string().contains("code 317")
}

fn ensure_api_ok(body: &Value, default_msg: &str) -> Result<()> {
    let code = body.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code == 0 {
        return Ok(());
    }
    let msg = body
        .get("msg")
        .or_else(|| body.get("message"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_msg);
    bail!("{msg}")
}

fn sdk_base_form(device_num: &str) -> Vec<(&'static str, String)> {
    vec![
        ("redirect_uri", "1".to_owned()),
        ("t", "1".to_owned()),
        ("pack_mark", "1".to_owned()),
        ("projectId", "G152".to_owned()),
        ("productId", "A1493".to_owned()),
        ("platform", "h5".to_owned()),
        ("channelId", "211".to_owned()),
        ("deviceNum", device_num.to_owned()),
        ("version", "2.1.2".to_owned()),
        ("sdkVersion", "2.1.2".to_owned()),
        ("response_type", "code".to_owned()),
        ("client_id", "vvkewnskrxxwfo0yi61cy24l".to_owned()),
        ("deviceModel", "Chrome".to_owned()),
        ("os", "Windows".to_owned()),
        ("pkg", "com.kurogame.mingchao".to_owned()),
        ("client_secret", "g9ej0i1jf3y68wchb0ncm266".to_owned()),
    ]
}

fn value_to_string(value: Option<&Value>) -> Option<String> {
    let v = value?;
    match v {
        Value::String(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn credential_key(uid: &str) -> String {
    format!("cred:{}", uid.trim())
}

fn new_secret_key(prefix: &str) -> String {
    format!("{prefix}_{}", Uuid::new_v4().simple())
}

async fn upsert_state(
    db: &Database,
    collection: &nuono_plugin::db::PluginStateCollection,
    key: &str,
    value: Value,
) -> Result<()> {
    if let Some(existing) = db.state_record(collection, key).await? {
        let _ = db
            .state_compare_exchange(collection, key, &existing.stamp(), 1, value, None)
            .await?;
    } else {
        let _ = db.state_create(collection, key, 1, value, None).await?;
    }
    Ok(())
}

fn validate_cn_phone(raw: &str) -> Result<&str> {
    let trimmed = raw.trim();
    ensure!(
        trimmed.len() == 11
            && trimmed.starts_with('1')
            && trimmed.bytes().all(|b| b.is_ascii_digit()),
        "请输入 11 位中国大陆手机号"
    );
    Ok(trimmed)
}

fn mask_phone(phone: &str) -> String {
    let trimmed = phone.trim();
    if trimmed.len() == 11 && trimmed.is_ascii() {
        format!("{}****{}", &trimmed[..3], &trimmed[7..])
    } else {
        trimmed.to_owned()
    }
}

fn generate_device_num() -> String {
    let now_hex = format!("{:x}", Utc::now().timestamp_millis());
    let rand_a = Uuid::new_v4().simple().to_string();
    format!("{now_hex}-{}-7e9000-1fa400-{now_hex}", &rand_a[..14])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cloud_record_info_and_handles_code_317() {
        let ok = json!({
            "code": 0,
            "data": {
                "playerId": "100123456",
                "recordId": "0123456789abcdef0123456789abcdef"
            }
        });
        let info = parse_cloud_record_response(&ok).unwrap();
        assert_eq!(info.player_id, "100123456");
        assert_eq!(info.record_id, "0123456789abcdef0123456789abcdef");
        assert_eq!(info.server_id, None);

        let expired = json!({ "code": 317, "msg": "expired" });
        let err = parse_cloud_record_response(&expired).unwrap_err();
        assert!(is_record_expired_317(&err));
    }

    #[test]
    fn masks_phone_and_validates_ticket() {
        assert_eq!(mask_phone("13800138000"), "138****8000");
        assert!(validate_cn_phone("13800138000").is_ok());
        assert!(validate_cn_phone("12345").is_err());
        assert!(is_valid_ticket_format("f9b4k6a1m2x8"));
        assert!(!is_valid_ticket_format("short"));
        assert!(!is_valid_ticket_format("0123456789abcdef0123456789abcdef"));
    }

    #[test]
    fn secret_keys_satisfy_host_validation_rules() {
        let sdk = new_secret_key("cloud_gacha_sdk");
        let game = new_secret_key("cloud_gacha_game");
        assert_ne!(sdk, game);
        assert!(
            sdk.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        );
        assert!(
            game.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        );
    }

    #[tokio::test]
    async fn cloud_credentials_use_secret_store_and_tickets_enforce_cas_and_sms_cooldown() {
        let (host, repo, owner) =
            crate::database::compact_catalog::test_fixture("cloud-gacha-sec").await;
        let db = repo.db().clone();
        let secrets = PluginSecretStore::new(host.clone(), "wuwann", Vec::new());
        let http = PluginHttpClient::new();
        let tasks = Arc::new(nuono_plugin::PluginTaskScope::new("cloud-gacha-sec-test"));
        let gacha_client = Arc::new(crate::integrations::kuro::GachaClient::new(Arc::new(
            crate::integrations::kuro::HttpGachaTransport::with_http(&http).unwrap(),
        )));
        let gacha = GachaService::new(repo.clone(), gacha_client, tasks.clone());
        let service =
            CloudGachaService::new(db.clone(), secrets.clone(), repo.clone(), gacha, http);

        // 1. 凭据加密写入 PluginSecretStore，业务状态表仅存密钥引用、不含明文令牌。
        let sdk_secret = "sdk-plaintext-secret-xyz";
        let game_secret = "game-plaintext-secret-abc";
        service
            .save_credential(
                &owner,
                "100234567",
                Some("76402e5b20be2c39f095a152090afddc".into()),
                "cuid-1".into(),
                "漂泊者".into(),
                "138****8000".into(),
                sdk_secret,
                game_secret,
                "dev-1",
                "num-1",
            )
            .await
            .unwrap();

        let cred_col =
            action_state::account_collection(CREDENTIAL_COLLECTION, owner.storage_key()).unwrap();
        let raw_record = db
            .state_record(&cred_col, &credential_key("100234567"))
            .await
            .unwrap()
            .expect("应存在云鸣潮凭据元数据");
        let raw_json = raw_record.value.to_string();
        assert!(
            !raw_json.contains(sdk_secret),
            "业务状态表绝不能保存明文 sdk_token"
        );
        assert!(
            !raw_json.contains(game_secret),
            "业务状态表绝不能保存明文 game_token"
        );

        let loaded = service
            .load_credential(&owner, "100234567")
            .await
            .unwrap()
            .expect("应能从受管密钥库读回凭据");
        assert_eq!(loaded.sdk_token, sdk_secret);
        assert_eq!(loaded.game_token, game_secret);
        let old_game_key = loaded.meta.game_token_secret_key.clone();

        // 2. 轮换游戏凭据后旧密钥立即删除，新密钥可读回。
        service
            .rotate_game_token(&owner, &loaded.meta, "game-rotated-token-999")
            .await
            .unwrap();
        assert!(secrets.get_private(&old_game_key).await.unwrap().is_none());
        let rotated = service
            .load_credential(&owner, "100234567")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rotated.game_token, "game-rotated-token-999");

        // 3. 解绑单个 UID 时同步清理元数据与加密密钥。
        let rotated_sdk_key = rotated.meta.sdk_token_secret_key.clone();
        let rotated_game_key = rotated.meta.game_token_secret_key.clone();
        delete_credential_for_uid(&db, &secrets, &owner, "100234567")
            .await
            .unwrap();
        assert!(
            service
                .load_credential(&owner, "100234567")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            secrets
                .get_private(&rotated_sdk_key)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            secrets
                .get_private(&rotated_game_key)
                .await
                .unwrap()
                .is_none()
        );

        // 4. 全量清理应清空所有 UID 凭据与密钥。
        service
            .save_credential(
                &owner,
                "100234568",
                None,
                "cuid-2".into(),
                "漂泊者2".into(),
                "139****9000".into(),
                "sdk-2",
                "game-2",
                "dev-2",
                "num-2",
            )
            .await
            .unwrap();
        let before_all = service
            .load_credential(&owner, "100234568")
            .await
            .unwrap()
            .unwrap();
        delete_all_credentials_for_owner(&db, &secrets, &owner)
            .await
            .unwrap();
        assert!(
            service
                .load_credential(&owner, "100234568")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            secrets
                .get_private(&before_all.meta.sdk_token_secret_key)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            secrets
                .get_private(&before_all.meta.game_token_secret_key)
                .await
                .unwrap()
                .is_none()
        );

        // 5. 登录短票据采用 SHA-256 哈希键保存，支持 10 分钟复用、失败换新、短信冷却与 CAS 原子防重放。
        let first_link = service
            .create_login_url(owner.native(), None, None)
            .await
            .unwrap();
        assert!(!first_link.reused);
        assert!(first_link.url.contains("/i/g/"));
        assert!(!first_link.url.contains("?ticket="));
        let ticket_id = first_link.url.rsplit('/').next().unwrap();
        assert!(is_valid_ticket_format(ticket_id));

        // 10 分钟内未失败时再次请求必须复用同一短链接。
        let reused_link = service
            .create_login_url(owner.native(), None, None)
            .await
            .unwrap();
        assert!(reused_link.reused);
        assert_eq!(reused_link.url, first_link.url);

        let ticket_col = action_state::collection(TICKET_COLLECTION).unwrap();
        assert!(
            db.state_record(&ticket_col, ticket_id)
                .await
                .unwrap()
                .is_none(),
            "原始票据不得直接作为数据库主键"
        );
        assert!(
            db.state_record(&ticket_col, &hash_ticket_key(ticket_id))
                .await
                .unwrap()
                .is_some()
        );

        let first_sms = service.reserve_sms_quota(ticket_id).await.unwrap();
        assert_eq!(first_sms.sms_count, 1);
        assert!(
            service.reserve_sms_quota(ticket_id).await.is_err(),
            "60 秒冷却期内应拦截重复发送短信"
        );

        let claimed = service.claim_ticket_in_flight(ticket_id).await.unwrap();
        assert!(claimed.in_flight);
        assert!(
            service.claim_ticket_in_flight(ticket_id).await.is_err(),
            "同一票据进入处理态后应拒绝并发重复提交"
        );
        // 模拟登录失败释放票据：网页仍可原位重试，但回聊天重发指令会自动销毁旧票据并换新。
        service.release_ticket_in_flight(ticket_id, true).await;
        assert!(service.claim_ticket_in_flight(ticket_id).await.is_ok());

        let rotated_link = service
            .create_login_url(owner.native(), None, None)
            .await
            .unwrap();
        assert!(!rotated_link.reused);
        assert_ne!(rotated_link.url, first_link.url);
        assert!(service.load_ticket(ticket_id).await.is_err());

        let new_ticket_id = rotated_link.url.rsplit('/').next().unwrap();
        service
            .consume_ticket(new_ticket_id, Some(owner.storage_key()))
            .await;
        assert!(service.load_ticket(new_ticket_id).await.is_err());

        tasks.shutdown().await;
        host.shutdown().await.unwrap();
    }
}
