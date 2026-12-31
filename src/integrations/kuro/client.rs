use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use nuono_plugin::{
    PluginContext, PluginHttpClient, PluginServiceError, PluginServiceRegistry, PluginServiceResult,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::baseinfo::RoleDetail;

use super::companion::{
    KuroCompanionAccountInfo, KuroCompanionPhantomBox, KuroCompanionTreasureBox,
};
use super::daily::{KuroDailyAccountInfo, KuroDailyProgress, json_identifier};
use super::response::{KuroEnvelope, KuroRole};

/// 底层库洛支撑插件的稳定标识（通过宿主通用服务总线按需调用，零 Cargo 依赖）。
pub const KUROHEAD_PLUGIN_ID: &str = "kurohead";

const ACTION_LIST_ACCOUNTS: &str = "kuro.list_accounts";
const ACTION_RESOLVE_ACCOUNT: &str = "kuro.resolve_account";
const ACTION_LIST_ROLES: &str = "kuro.list_roles";
const ACTION_CREATE_LOGIN_URL: &str = "kuro.create_login_url";
const ACTION_POST_FORM: &str = "kuro.post_form";
const ACTION_GET: &str = "kuro.get";
const ACTION_OVERSEAS_ROLE_INFO: &str = "kuro.overseas_role_info";
const ACTION_EXPORT_CREDENTIALS: &str = "kuro.export_credentials";
const ACTION_WEB_BASE_URL: &str = "kuro.web_base_url";
const ACTION_API_BASE_URL: &str = "kuro.api_base_url";

/// 库街区公开接口默认基础地址。
pub const DEFAULT_KURO_API_BASE_URL: &str = "https://api.kurobbs.com";

/// 跨插件事件总线主题：库洛网页登录/凭据导入完成后由 `kurohead` 广播。
pub const EVENT_LOGIN_COMPLETED: &str = "kuro.login_completed";

const KURO_USER_AGENT: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_6 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko)  KuroGameBox/4.0.0";
const MAX_KURO_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum WireKuroAuthMode {
    #[serde(rename = "account_token")]
    Account,
    #[serde(rename = "role_access_token")]
    RoleAccess,
    #[serde(rename = "account_and_role_token")]
    AccountAndRole,
}

#[derive(Debug, Clone, Serialize)]
struct ListAccountsReq {
    user_id: i64,
}

/// 库洛账号所属区服。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KuroRegion {
    #[default]
    Cn,
    Overseas,
}

impl KuroRegion {
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Cn => "国服",
            Self::Overseas => "国际服",
        }
    }
}

/// 活跃库洛账号引用（不含任何明文凭据）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KuroAccountRef {
    pub kuro_user_id: String,
    pub region: KuroRegion,
}

#[derive(Debug, Deserialize)]
struct WireKuroAccountSummary {
    kuro_user_id: String,
    #[serde(default)]
    region: KuroRegion,
    status: String,
}

#[derive(Debug, Serialize)]
struct OverseasRoleInfoReq<'a> {
    user_id: i64,
    kuro_user_id: Option<&'a str>,
    role_id: &'a str,
    server_id: &'a str,
}

/// 国际服启动器返回的规范化角色实时快照（统一映射为体力便笺、角色简卡与账号总览）。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OverseasRoleSnapshot {
    pub role_id: String,
    pub server_id: String,
    pub name: String,
    pub create_time_secs: Option<i64>,
    pub active_days: u32,
    pub level: u32,
    pub world_level: u32,
    pub role_num: u32,
    pub sound_box: u32,
    pub energy: i64,
    pub max_energy: i64,
    pub energy_recover_time_secs: Option<i64>,
    pub store_energy: i64,
    pub max_store_energy: i64,
    pub store_energy_recover_time_secs: Option<i64>,
    pub liveness: i64,
    pub max_liveness: i64,
    pub weekly_inst_count: i64,
    pub battle_pass_level: i64,
    #[serde(default)]
    pub basic_boxes: BTreeMap<String, u32>,
    #[serde(default)]
    pub phantom_boxes: BTreeMap<String, u32>,
}

impl OverseasRoleSnapshot {
    /// 转换为每日体力便笺视图（同时供 `ww体力` 与后台体力满溢巡检使用）。
    pub fn to_daily_info(&self) -> KuroDailyInfo {
        KuroDailyInfo {
            role_name: self.name.clone(),
            role_id: Some(self.role_id.clone()),
            server_id: Some(self.server_id.clone()),
            energy_current: Some(self.energy),
            energy_total: Some(self.max_energy),
            energy_full_at: self.energy_recover_time_secs,
            liveness_current: Some(self.liveness),
            liveness_total: Some(self.max_liveness),
            sign_in_text: format!("国际服 · {}", overseas_server_label(&self.server_id)),
            has_signed_in: None,
            battle_pass: vec![KuroDailyProgress {
                name: "先约电台".into(),
                current: Some(self.battle_pass_level),
                total: Some(70),
            }],
            weekly_frame: None,
        }
    }

    /// 转换为每日便笺补充账户指标（结晶单质与战歌重奏）。
    pub fn to_daily_account_info(&self) -> KuroDailyAccountInfo {
        KuroDailyAccountInfo {
            name: self.name.clone(),
            uid: Some(self.role_id.clone()),
            active_days: Some(i64::from(self.active_days)),
            weekly_instance_count: Some(self.weekly_inst_count),
            weekly_instance_limit: Some(3),
            store_energy: Some(self.store_energy),
            store_energy_limit: Some(self.max_store_energy),
            rogue_score: None,
            rogue_score_limit: None,
        }
    }

    /// 转换为角色基础信息简卡（供 `ww查询` 使用）。
    pub fn to_role_detail(&self) -> RoleDetail {
        RoleDetail {
            uid: self.role_id.clone(),
            name: self.name.clone(),
            level: self.level,
            world_level: self.world_level,
            energy_current: Some(self.energy),
            energy_total: Some(self.max_energy),
        }
    }

    /// 转换为账号总览基础信息（供 `ww卡片` 使用）。
    pub fn to_companion_account_info(&self) -> KuroCompanionAccountInfo {
        let treasure_boxes = self
            .basic_boxes
            .iter()
            .map(|(kind, count)| {
                let label = match kind.as_str() {
                    "1" => "朴素奇藏箱",
                    "2" => "基准奇藏箱",
                    "3" => "精密奇藏箱",
                    "4" => "辉光奇藏箱",
                    _ => "其他奇藏箱",
                };
                Some(KuroCompanionTreasureBox {
                    name: Some(label.to_owned()),
                    num: Some(*count),
                    additional_fields: BTreeMap::new(),
                })
            })
            .collect();
        let phantom_boxes = self
            .phantom_boxes
            .iter()
            .map(|(kind, count)| {
                let label = match kind.as_str() {
                    "1" => "潮汐之遗（绿）",
                    "2" => "潮汐之遗（紫）",
                    "3" => "潮汐之遗（金）",
                    _ => "潮汐之遗",
                };
                Some(KuroCompanionPhantomBox {
                    id: kind.parse::<u64>().ok(),
                    name: Some(label.to_owned()),
                    num: Some(*count),
                    additional_fields: BTreeMap::new(),
                })
            })
            .collect();

        KuroCompanionAccountInfo {
            name: Some(self.name.clone()),
            id: self.role_id.parse::<u64>().ok(),
            creat_time: self.create_time_secs,
            active_days: Some(self.active_days),
            achievement_count: None,
            level: Some(self.level),
            world_level: Some(self.world_level),
            role_num: Some(self.role_num),
            big_count: None,
            small_count: None,
            achievement_star: None,
            box_list: None,
            treasure_box_list: Some(treasure_boxes),
            phantom_box_list: Some(phantom_boxes),
            weekly_inst_count: u32::try_from(self.weekly_inst_count).ok(),
            weekly_inst_count_limit: Some(3),
            store_energy: u32::try_from(self.store_energy).ok(),
            store_energy_limit: u32::try_from(self.max_store_energy).ok(),
            rouge_score: None,
            rouge_score_limit: None,
            additional_fields: BTreeMap::new(),
        }
    }
}

/// 判断区服标识是否属于国际服规范小写区服。
pub fn is_overseas_server_id(server_id: &str) -> bool {
    matches!(server_id, "asia" | "america" | "europe" | "hmt" | "sea")
}

/// 将用户输入的国际服区服别名规范为小写标识。
pub fn normalize_overseas_server_id(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "asia" | "亚服" => Some("asia"),
        "america" | "美服" => Some("america"),
        "europe" | "欧服" => Some("europe"),
        "hmt" | "港澳台" | "港澳台服" => Some("hmt"),
        "sea" | "东南亚" | "东南亚服" => Some("sea"),
        _ => None,
    }
}

/// 根据国际服 9 位 UID 首数字推断默认大区（5=美服，6=欧服，7=亚服，8=港澳台，9=东南亚）。
pub fn infer_overseas_server_from_uid(uid: &str) -> Option<&'static str> {
    let trimmed = uid.trim();
    if trimmed.len() != 9 || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    match trimmed.as_bytes()[0] {
        b'5' => Some("america"),
        b'6' => Some("europe"),
        b'7' => Some("asia"),
        b'8' => Some("hmt"),
        b'9' => Some("sea"),
        _ => None,
    }
}

pub fn overseas_server_label(server_id: &str) -> &str {
    match server_id.to_ascii_lowercase().as_str() {
        "asia" => "亚服",
        "america" => "美服",
        "europe" => "欧服",
        "hmt" => "港澳台服",
        "sea" => "东南亚服",
        _ => server_id,
    }
}

/// 将内部区服标识映射为面向用户的可读区服名（不暴露 32 位十六进制区服哈希）。
pub fn server_display_label(server_id: &str) -> Option<&str> {
    let trimmed = server_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    match trimmed {
        "76402e5b20be2c39f095a152090afddc" => Some("官服"),
        "919752ae5ea09c1ced910dd668a63ffb" => Some("B服"),
        other if is_overseas_server_id(other) => Some(overseas_server_label(other)),
        // 未知的 32 位十六进制区服哈希直接隐藏，不暴露给普通用户。
        other if other.len() == 32 && other.bytes().all(|b| b.is_ascii_hexdigit()) => None,
        other => Some(other),
    }
}

/// 格式化面向用户的 UID 展示文本：国服官服仅展示纯 UID，B 服或国际服附加友好区服名。
pub fn format_uid_display(uid: &str, server_id: Option<&str>) -> String {
    let (raw_uid, inline_server) = uid
        .split_once('@')
        .map_or((uid.trim(), None), |(u, s)| (u.trim(), Some(s.trim())));
    let server = server_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(inline_server);
    match server.and_then(server_display_label) {
        Some("官服") | None => raw_uid.to_owned(),
        Some(label) => format!("{raw_uid}（{label}）"),
    }
}

#[derive(Debug, Deserialize)]
struct OverseasRoleInfoResp {
    info: OverseasRoleSnapshot,
}

#[derive(Debug, Serialize)]
struct ExportCredentialsReq<'a> {
    user_id: i64,
    kuro_user_id: Option<&'a str>,
}

/// 仅限私聊导出的本人跨机器人迁移凭据。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ExportedKuroCredential {
    pub kuro_user_id: String,
    #[serde(default)]
    pub region: KuroRegion,
    pub display_name: Option<String>,
    pub credential: String,
    pub did: String,
}

#[derive(Debug, Deserialize)]
struct ExportCredentialsResp {
    credentials: Vec<ExportedKuroCredential>,
}

#[derive(Debug, Deserialize)]
struct ListAccountsResp {
    accounts: Vec<WireKuroAccountSummary>,
}

#[derive(Debug, Clone, Serialize)]
struct ResolveAccountReq<'a> {
    user_id: i64,
    kuro_user_id: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
struct ResolveAccountResp {
    kuro_user_id: String,
}

#[derive(Debug, Clone, Serialize)]
struct ListRolesReq<'a> {
    user_id: i64,
    kuro_user_id: Option<&'a str>,
    game: &'static str,
}

#[derive(Debug, Deserialize)]
struct WireKuroRoleSummary {
    role_id: String,
    role_name: String,
    server_id: Option<String>,
    level: u32,
    world_level: u32,
}

#[derive(Debug, Deserialize)]
struct ListRolesResp {
    kuro_user_id: String,
    roles: Vec<WireKuroRoleSummary>,
}

/// 跨插件获取到的库洛 Web 登录短链接及复用状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KuroLoginLink {
    pub url: String,
    pub expires_at_ms: i64,
    pub reused: bool,
}

#[derive(Debug, Serialize)]
struct CreateLoginUrlReq<'a> {
    user_id: i64,
    preferred_game: Option<&'static str>,
    notification_target_json: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
struct CreateLoginUrlResp {
    url: String,
    expires_at_ms: i64,
    #[serde(default)]
    reused: bool,
}

#[derive(Debug, Deserialize)]
struct WebBaseUrlResp {
    base_url: String,
}

#[derive(Debug, Deserialize)]
struct ApiBaseUrlResp {
    base_url: String,
}

/// `kurohead` 网页登录完成事件中的角色摘要（与 `kurohead::protocol::KuroRoleSummary` 对齐）。
#[derive(Debug, Clone, Deserialize)]
pub struct KuroLoginEventRole {
    pub role_id: String,
    pub role_name: String,
    #[serde(default)]
    pub server_id: Option<String>,
    #[serde(default)]
    pub level: u32,
    #[serde(default)]
    pub world_level: u32,
}

/// `kurohead` 通过宿主事件总线发出的登录完成脱敏通知。
#[derive(Debug, Clone, Deserialize)]
pub struct KuroLoginCompletedEvent {
    pub user_id: i64,
    #[serde(default)]
    pub region: KuroRegion,
    pub kuro_user_id: String,
    #[serde(default)]
    pub preferred_game: Option<String>,
    #[serde(default)]
    pub ww_roles: Vec<KuroLoginEventRole>,
    #[serde(default)]
    pub notification_target_json: Option<String>,
}

impl KuroLoginCompletedEvent {
    /// 转换为鸣潮插件内部的角色绑定摘要列表。
    pub fn ww_role_summaries(&self) -> Vec<KuroRoleSummary> {
        self.ww_roles
            .iter()
            .map(|r| KuroRoleSummary {
                uid: r.role_id.clone(),
                name: r.role_name.clone(),
                server_id: r.server_id.clone(),
                level: r.level,
                world_level: r.world_level,
            })
            .collect()
    }
}

#[derive(Debug, Serialize)]
struct AuthorizedPostFormReq<'a> {
    user_id: i64,
    kuro_user_id: Option<&'a str>,
    path: &'a str,
    auth: WireKuroAuthMode,
    role_id: Option<&'a str>,
    server_id: Option<&'a str>,
    extra_headers: &'a [(String, String)],
    body: &'a [(String, String)],
}

#[derive(Debug, Serialize)]
struct AuthorizedGetReq<'a> {
    user_id: i64,
    kuro_user_id: Option<&'a str>,
    path: &'a str,
    auth: WireKuroAuthMode,
    role_id: Option<&'a str>,
    server_id: Option<&'a str>,
    extra_headers: &'a [(String, String)],
}

#[derive(Debug, Deserialize)]
struct AuthorizedResp {
    data: Value,
}

/// 通过宿主通用服务总线按需调用 `kurohead` 的轻量客户端。
///
/// 严格遵守解耦约束：
/// - `wuwann` 不在 `Cargo.toml` 中引入任何库洛协议包依赖；
/// - 仅持有宿主的 `PluginServiceRegistry` 路由句柄，每次请求实时路由到 `kurohead`，
///   当站长停用或未安装 `kurohead` 时即刻返回 `PluginServiceError::ServiceUnavailable`。
#[derive(Clone)]
pub struct KuroheadBusClient {
    registry: PluginServiceRegistry,
}

impl std::fmt::Debug for KuroheadBusClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KuroheadBusClient").finish_non_exhaustive()
    }
}

impl KuroheadBusClient {
    /// 生产环境构造器：直接绑定宿主 `PluginContext::services()`。
    pub fn from_context(ctx: &PluginContext) -> Self {
        Self {
            registry: ctx.services().clone(),
        }
    }

    /// 测试环境构造器：绑定指定服务注册表。
    pub fn from_registry(registry: PluginServiceRegistry) -> Self {
        Self { registry }
    }

    /// 模拟 `kurohead` 未安装或已停用时的空总线客户端。
    pub fn unavailable() -> Self {
        Self {
            registry: PluginServiceRegistry::new(),
        }
    }

    /// 校验 `kurohead` 服务当前在线，未启用时返回清晰的降级错误。
    pub fn ensure_available(&self) -> Result<()> {
        if self.registry.has_service(KUROHEAD_PLUGIN_ID) {
            Ok(())
        } else {
            Err(PluginServiceError::service_unavailable(KUROHEAD_PLUGIN_ID).into())
        }
    }

    /// 列出用户当前在 `kurohead` 绑定的有效国服库街区账号 ID（过滤已失效与国际服账号）。
    pub async fn list_active_accounts(&self, user_id: i64) -> PluginServiceResult<Vec<String>> {
        let refs = self.list_active_account_refs(user_id).await?;
        Ok(refs
            .into_iter()
            .filter(|a| a.region == KuroRegion::Cn)
            .map(|a| a.kuro_user_id)
            .collect())
    }

    /// 列出用户当前在 `kurohead` 绑定的有效库洛账号及区服信息（过滤已失效账号）。
    pub async fn list_active_account_refs(
        &self,
        user_id: i64,
    ) -> PluginServiceResult<Vec<KuroAccountRef>> {
        let resp: ListAccountsResp = self
            .registry
            .call_typed(
                KUROHEAD_PLUGIN_ID,
                ACTION_LIST_ACCOUNTS,
                &ListAccountsReq { user_id },
            )
            .await?;
        Ok(resp
            .accounts
            .into_iter()
            .filter(|a| a.status == "active")
            .map(|a| KuroAccountRef {
                kuro_user_id: a.kuro_user_id,
                region: a.region,
            })
            .collect())
    }

    /// 查询国际服单个角色的实时状态（体力、活跃度、电台与基础数据；自动续期由 `kurohead` 完成）。
    pub async fn overseas_role_info(
        &self,
        user_id: i64,
        kuro_user_id: Option<&str>,
        role_id: &str,
        server_id: &str,
    ) -> PluginServiceResult<OverseasRoleSnapshot> {
        let resp: OverseasRoleInfoResp = self
            .registry
            .call_typed(
                KUROHEAD_PLUGIN_ID,
                ACTION_OVERSEAS_ROLE_INFO,
                &OverseasRoleInfoReq {
                    user_id,
                    kuro_user_id,
                    role_id,
                    server_id,
                },
            )
            .await?;
        Ok(resp.info)
    }

    /// 导出本人当前有效账号的可迁移凭据（调用方必须确保仅限私聊触发）。
    pub async fn export_credentials(
        &self,
        user_id: i64,
        kuro_user_id: Option<&str>,
    ) -> PluginServiceResult<Vec<ExportedKuroCredential>> {
        let resp: ExportCredentialsResp = self
            .registry
            .call_typed(
                KUROHEAD_PLUGIN_ID,
                ACTION_EXPORT_CREDENTIALS,
                &ExportCredentialsReq {
                    user_id,
                    kuro_user_id,
                },
            )
            .await?;
        Ok(resp.credentials)
    }

    /// 走 `kurohead` 账号级凭据鉴权代发 POST 表单请求（供鸣潮签到、社区任务等直接调用）。
    pub async fn post_account_form(
        &self,
        user_id: i64,
        kuro_user_id: &str,
        path: &str,
        extra_headers: &[(String, String)],
        body: &[(String, String)],
    ) -> PluginServiceResult<Value> {
        self.post_form(&AuthorizedPostFormReq {
            user_id,
            kuro_user_id: Some(kuro_user_id),
            path,
            auth: WireKuroAuthMode::Account,
            role_id: None,
            server_id: None,
            extra_headers,
            body,
        })
        .await
    }

    /// 解析并校验用户的活跃库街区账号（不返回任何明文凭据）。
    pub async fn resolve_account(
        &self,
        user_id: i64,
        kuro_user_id: Option<&str>,
    ) -> PluginServiceResult<String> {
        let resp: ResolveAccountResp = self
            .registry
            .call_typed(
                KUROHEAD_PLUGIN_ID,
                ACTION_RESOLVE_ACCOUNT,
                &ResolveAccountReq {
                    user_id,
                    kuro_user_id,
                },
            )
            .await?;
        Ok(resp.kuro_user_id)
    }

    /// 查询用户在库街区绑定的鸣潮角色列表（命中 220 由 `kurohead` 自动确认回收并返回 `Unauthorized`）。
    pub async fn list_ww_roles(
        &self,
        user_id: i64,
        kuro_user_id: Option<&str>,
    ) -> PluginServiceResult<(String, Vec<KuroRoleSummary>)> {
        let resp: ListRolesResp = self
            .registry
            .call_typed(
                KUROHEAD_PLUGIN_ID,
                ACTION_LIST_ROLES,
                &ListRolesReq {
                    user_id,
                    kuro_user_id,
                    game: "wuthering_waves",
                },
            )
            .await?;
        let roles = resp
            .roles
            .into_iter()
            .map(|r| KuroRoleSummary {
                uid: r.role_id,
                name: r.role_name,
                server_id: r.server_id,
                level: r.level,
                world_level: r.world_level,
            })
            .collect();
        Ok((resp.kuro_user_id, roles))
    }

    /// 透传调用 `kurohead` 获取或复用鸣潮 Web 登录短链接。
    pub async fn create_ww_login_url(
        &self,
        user_id: i64,
        notification_target_json: Option<&str>,
    ) -> PluginServiceResult<KuroLoginLink> {
        let resp: CreateLoginUrlResp = self
            .registry
            .call_typed(
                KUROHEAD_PLUGIN_ID,
                ACTION_CREATE_LOGIN_URL,
                &CreateLoginUrlReq {
                    user_id,
                    preferred_game: Some("wuthering_waves"),
                    notification_target_json,
                },
            )
            .await?;
        Ok(KuroLoginLink {
            url: resp.url,
            expires_at_ms: resp.expires_at_ms,
            reused: resp.reused,
        })
    }

    /// 读取 `kurohead` 统一配置的外部反代域名或局域网基址（未安装 `kurohead` 时返回 `None`）。
    pub async fn web_base_url(&self) -> Option<String> {
        let resp: WebBaseUrlResp = self
            .registry
            .call_typed(
                KUROHEAD_PLUGIN_ID,
                ACTION_WEB_BASE_URL,
                &serde_json::json!({}),
            )
            .await
            .ok()?;
        let trimmed = resp.base_url.trim().trim_end_matches('/');
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }

    /// 读取 `kurohead` 当前生效的库街区 API 基础地址（含代理覆盖；未安装 `kurohead` 时返回 `None`）。
    pub async fn api_base_url(&self) -> Option<String> {
        let resp: ApiBaseUrlResp = self
            .registry
            .call_typed(
                KUROHEAD_PLUGIN_ID,
                ACTION_API_BASE_URL,
                &serde_json::json!({}),
            )
            .await
            .ok()?;
        let trimmed = resp.base_url.trim().trim_end_matches('/');
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }

    async fn post_form(&self, req: &AuthorizedPostFormReq<'_>) -> PluginServiceResult<Value> {
        let resp: AuthorizedResp = self
            .registry
            .call_typed(KUROHEAD_PLUGIN_ID, ACTION_POST_FORM, req)
            .await?;
        Ok(resp.data)
    }

    async fn get_authorized(&self, req: &AuthorizedGetReq<'_>) -> PluginServiceResult<Value> {
        let resp: AuthorizedResp = self
            .registry
            .call_typed(KUROHEAD_PLUGIN_ID, ACTION_GET, req)
            .await?;
        Ok(resp.data)
    }
}

/// 库街区公开接口基础地址解析器：统一继承 `kurohead` 的 `api_base_url`，未启用时回退官方默认地址。
#[derive(Clone, Default)]
pub struct KuroApiBaseResolver {
    kurohead: Option<KuroheadBusClient>,
    inherited: Arc<std::sync::RwLock<Option<String>>>,
}

impl KuroApiBaseResolver {
    pub fn new(kurohead: Option<KuroheadBusClient>) -> Self {
        Self {
            kurohead,
            inherited: Arc::new(std::sync::RwLock::new(None)),
        }
    }

    /// 同步读取当前生效的基础地址（供公告 `current_key` 等同步路径使用）。
    #[must_use]
    pub fn resolve_sync(&self) -> String {
        if let Some(inherited) = self
            .inherited
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            return inherited.clone();
        }
        DEFAULT_KURO_API_BASE_URL.to_owned()
    }

    /// 异步刷新一次从 `kurohead` 继承的基础地址并缓存。
    pub async fn refresh(&self) {
        let Some(kurohead) = &self.kurohead else {
            return;
        };
        let fetched = kurohead.api_base_url().await;
        *self.inherited.write().unwrap_or_else(|p| p.into_inner()) = fetched;
    }

    /// 异步解析当前生效的库街区公开接口基础地址。
    pub async fn resolve(&self) -> String {
        self.refresh().await;
        self.resolve_sync()
    }
}

/// 底层 `kurohead` 服务未安装或已被站长停用时的降级错误类型。
#[derive(Clone, Copy, Debug)]
pub struct KuroServiceUnavailable;

impl std::fmt::Display for KuroServiceUnavailable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(
            "库街区登录服务暂未开启，目前仅可使用公开查询、公告、图鉴和抽卡导入功能，请联系管理员开启。",
        )
    }
}

impl std::error::Error for KuroServiceUnavailable {}

/// 判断错误链中是否包含 `kurohead` 反馈的 `PluginServiceError::Unauthorized`（用户主动退登或 220 确认回收）。
/// 普通限流（`RateLimited`）与网络异常（`Upstream`）均返回 `false`，避免误暂停体力巡检。
pub fn is_kuro_unauthorized(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<PluginServiceError>()
            .is_some_and(PluginServiceError::is_unauthorized)
            || cause.is::<KuroCredentialExpired>()
    })
}

/// 判断错误链中是否包含 `kurohead` 服务未启用错误。
pub fn is_kuro_service_unavailable(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<PluginServiceError>()
            .is_some_and(PluginServiceError::is_unavailable)
            || cause.is::<KuroServiceUnavailable>()
    })
}

/// 共享限流池触发风控退避错误。
#[derive(Clone, Copy, Debug)]
pub struct KuroAccessLimited {
    _shared_budget: (),
}
impl std::fmt::Display for KuroAccessLimited {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("库街区正在限制访问，请稍后再试")
    }
}
impl std::error::Error for KuroAccessLimited {}

/// 库洛角色列表接口确认凭据失效错误。
#[derive(Debug)]
pub struct KuroCredentialExpired {
    _confirmed_role_list: (),
}
impl std::fmt::Display for KuroCredentialExpired {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("库洛登录凭据已过期，请重新登录")
    }
}
impl std::error::Error for KuroCredentialExpired {}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KuroDailyInfo {
    pub role_name: String,
    pub role_id: Option<String>,
    pub server_id: Option<String>,
    pub energy_current: Option<i64>,
    pub energy_total: Option<i64>,
    pub energy_full_at: Option<i64>,
    pub liveness_current: Option<i64>,
    pub liveness_total: Option<i64>,
    pub sign_in_text: String,
    pub has_signed_in: Option<bool>,
    pub battle_pass: Vec<KuroDailyProgress>,
    pub weekly_frame: Option<KuroDailyProgress>,
}

impl KuroDailyInfo {
    pub fn summary(&self) -> String {
        let energy = match (self.energy_current, self.energy_total) {
            (Some(current), Some(total)) => format!("体力 {current}/{total}"),
            _ => "体力数据未返回".to_string(),
        };
        let liveness = match (self.liveness_current, self.liveness_total) {
            (Some(current), Some(total)) => format!("活跃度 {current}/{total}"),
            _ => "活跃度数据未返回".to_string(),
        };
        let signin = if self.has_signed_in == Some(true) {
            "今日已签到"
        } else {
            self.sign_in_text.as_str()
        };
        format!(
            "鸣潮每日 · {}\n{}\n{}\n{}",
            self.role_name, energy, liveness, signin
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KuroRoleSummary {
    pub uid: String,
    pub name: String,
    pub server_id: Option<String>,
    pub level: u32,
    pub world_level: u32,
}

impl From<KuroRole> for KuroRoleSummary {
    fn from(role: KuroRole) -> Self {
        Self {
            uid: role.role_id,
            name: role.role_name,
            server_id: role.server_id,
            level: role.level.unwrap_or_default(),
            world_level: role.world_level.unwrap_or_default(),
        }
    }
}

#[async_trait]
pub trait KuroTransport: Send + Sync + 'static {
    async fn post_json(&self, path: &str, body: Value) -> Result<Value>;

    async fn get_with_headers(
        &self,
        _path: &str,
        _headers: Vec<(String, String)>,
    ) -> Result<Value> {
        Err(anyhow!("当前库洛传输不支持 GET 查询"))
    }

    async fn post_form(
        &self,
        path: &str,
        headers: Vec<(String, String)>,
        body: Vec<(String, String)>,
    ) -> Result<Value>;
}

/// 经由宿主通用服务总线调用 `kurohead` 执行的受权传输适配器。
///
/// `wuwann` 不接触、不持有任何明文 `token`、`did` 或 `b-at`，所有鉴权头注入、
/// 共享限流池退避及 220 失效回收均由 `kurohead` 内部完成。
#[derive(Clone)]
pub struct ManagedKuroTransport {
    bus: KuroheadBusClient,
    user_id: i64,
    kuro_user_id: String,
    role_id: Option<String>,
    server_id: Option<String>,
}

impl ManagedKuroTransport {
    pub fn new(
        bus: KuroheadBusClient,
        user_id: i64,
        kuro_user_id: impl Into<String>,
        role_id: Option<String>,
        server_id: Option<String>,
    ) -> Self {
        Self {
            bus,
            user_id,
            kuro_user_id: kuro_user_id.into(),
            role_id,
            server_id,
        }
    }

    pub fn with_role(&self, role_id: impl Into<String>, server_id: Option<String>) -> Self {
        Self {
            bus: self.bus.clone(),
            user_id: self.user_id,
            kuro_user_id: self.kuro_user_id.clone(),
            role_id: Some(role_id.into()),
            server_id,
        }
    }

    fn classify_auth_and_strip(
        headers: Vec<(String, String)>,
    ) -> (WireKuroAuthMode, Vec<(String, String)>) {
        let mut has_token = false;
        let mut has_bat = false;
        let mut extra = Vec::with_capacity(headers.len());
        for (k, v) in headers {
            match k.to_ascii_lowercase().as_str() {
                "token" => has_token = true,
                "b-at" => has_bat = true,
                "did" | "devcode" => {}
                _ => extra.push((k, v)),
            }
        }
        let mode = match (has_token, has_bat) {
            (true, true) => WireKuroAuthMode::AccountAndRole,
            (false, true) => WireKuroAuthMode::RoleAccess,
            _ => WireKuroAuthMode::Account,
        };
        (mode, extra)
    }
}

#[async_trait]
impl KuroTransport for ManagedKuroTransport {
    async fn post_json(&self, path: &str, body: Value) -> Result<Value> {
        let pairs: Vec<(String, String)> = body
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .map(|(k, v)| {
                        let val = match v {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        (k.clone(), val)
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.bus
            .post_form(&AuthorizedPostFormReq {
                user_id: self.user_id,
                kuro_user_id: Some(&self.kuro_user_id),
                path,
                auth: WireKuroAuthMode::Account,
                role_id: self.role_id.as_deref(),
                server_id: self.server_id.as_deref(),
                extra_headers: &[],
                body: &pairs,
            })
            .await
            .map_err(anyhow::Error::new)
    }

    async fn get_with_headers(&self, path: &str, headers: Vec<(String, String)>) -> Result<Value> {
        let (mode, extra) = Self::classify_auth_and_strip(headers);
        self.bus
            .get_authorized(&AuthorizedGetReq {
                user_id: self.user_id,
                kuro_user_id: Some(&self.kuro_user_id),
                path,
                auth: mode,
                role_id: self.role_id.as_deref(),
                server_id: self.server_id.as_deref(),
                extra_headers: &extra,
            })
            .await
            .map_err(anyhow::Error::new)
    }

    async fn post_form(
        &self,
        path: &str,
        headers: Vec<(String, String)>,
        body: Vec<(String, String)>,
    ) -> Result<Value> {
        let (mode, extra) = Self::classify_auth_and_strip(headers);
        self.bus
            .post_form(&AuthorizedPostFormReq {
                user_id: self.user_id,
                kuro_user_id: Some(&self.kuro_user_id),
                path,
                auth: mode,
                role_id: self.role_id.as_deref(),
                server_id: self.server_id.as_deref(),
                extra_headers: &extra,
                body: &body,
            })
            .await
            .map_err(anyhow::Error::new)
    }
}

/// 面向游客公开接口（如官方公告列表与帖子详情）的轻量无鉴权 HTTP 传输层。
///
/// 不依赖 `kurohead` 服务，确保在 `kurohead` 未安装或停用时公告等游客功能保持可用。
#[derive(Clone)]
pub struct PublicKuroTransport {
    client: reqwest::Client,
    base_url: String,
}

impl PublicKuroTransport {
    pub fn from_host(http: &PluginHttpClient, base_url: impl Into<String>) -> Result<Self> {
        let raw = http.without_redirects_and_retries()?.raw().clone();
        Ok(Self {
            client: raw,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
        })
    }

    pub fn with_client(client: reqwest::Client, base_url: impl Into<String>) -> Self {
        Self {
            client,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
        }
    }

    async fn send_public_post(
        &self,
        path: &str,
        headers: Vec<(String, String)>,
        body: Vec<(String, String)>,
    ) -> Result<Value> {
        let encoded = serde_urlencoded::to_string(&body)
            .map_err(|_| anyhow!("库街区公共请求参数编码失败"))?;
        let mut req = self
            .client
            .post(format!("{}{}", self.base_url, path))
            .timeout(Duration::from_secs(15))
            .body(encoded);
        for (key, value) in [
            ("user-agent", KURO_USER_AGENT),
            (
                "content-type",
                "application/x-www-form-urlencoded; charset=utf-8",
            ),
        ] {
            if !headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(key))
            {
                req = req.header(key, value);
            }
        }
        for (key, value) in headers {
            let lower = key.to_ascii_lowercase();
            // 公共通道严禁透传鉴权凭据；库街区公开详情接口仅要求携带空值 devcode 请求头。
            if matches!(lower.as_str(), "token" | "did" | "b-at") {
                continue;
            }
            if lower == "devcode" {
                req = req.header(key, "");
                continue;
            }
            req = req.header(key, value);
        }
        let resp = req
            .send()
            .await
            .map_err(|_| anyhow!("库街区公共接口暂不可用"))?;
        read_kuro_response(resp).await
    }
}

#[async_trait]
impl KuroTransport for PublicKuroTransport {
    async fn post_json(&self, path: &str, body: Value) -> Result<Value> {
        let pairs: Vec<(String, String)> = body
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .map(|(k, v)| (k.clone(), v.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        self.send_public_post(path, vec![("source".into(), "ios".into())], pairs)
            .await
    }

    async fn post_form(
        &self,
        path: &str,
        headers: Vec<(String, String)>,
        body: Vec<(String, String)>,
    ) -> Result<Value> {
        self.send_public_post(path, headers, body).await
    }
}

async fn read_kuro_response(response: reqwest::Response) -> Result<Value> {
    if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(KuroAccessLimited { _shared_budget: () }.into());
    }
    let mut response = response
        .error_for_status()
        .map_err(|_| anyhow!("库街区公共接口返回失败"))?;
    ensure!(
        response
            .content_length()
            .is_none_or(|size| size <= MAX_KURO_RESPONSE_BYTES as u64),
        "库洛响应超过字节限制"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow!("库洛响应读取失败"))?
    {
        ensure!(
            chunk.len() <= MAX_KURO_RESPONSE_BYTES.saturating_sub(bytes.len()),
            "库洛响应超过字节限制"
        );
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| anyhow!("库洛响应格式无效"))
}

#[derive(Clone)]
pub struct KuroClient<T> {
    pub(super) transport: T,
}

impl KuroClient<ManagedKuroTransport> {
    /// 直接通过 `kurohead` 托管服务获取鸣潮角色列表（命中 220 由 `kurohead` 自动确认并回收密钥）。
    pub async fn managed_ww_roles(&self) -> Result<Vec<KuroRoleSummary>> {
        let (_, roles) = self
            .transport
            .bus
            .list_ww_roles(self.transport.user_id, Some(&self.transport.kuro_user_id))
            .await
            .map_err(anyhow::Error::new)?;
        Ok(roles)
    }
}

impl<T> KuroClient<T>
where
    T: KuroTransport,
{
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    pub async fn roles(&self) -> Result<Vec<KuroRoleSummary>> {
        let value = self
            .transport
            .post_json("/gamer/role/list", serde_json::json!({"gameId": 3}))
            .await?;
        if value.get("code").and_then(Value::as_i64) == Some(220) {
            return Err(KuroCredentialExpired {
                _confirmed_role_list: (),
            }
            .into());
        }
        let envelope: KuroEnvelope<Vec<KuroRole>> = serde_json::from_value(value)?;
        if !matches!(envelope.code, 0 | 200) {
            return Err(anyhow!(envelope.message));
        }
        Ok(envelope
            .data
            .unwrap_or_default()
            .into_iter()
            .map(KuroRoleSummary::from)
            .collect())
    }

    pub async fn role_detail(&self, uid: &str) -> Result<RoleDetail> {
        let role = self
            .roles()
            .await?
            .into_iter()
            .find(|role| role.uid == uid)
            .ok_or_else(|| crate::utils::error_reply::ErrorCode::RoleUnavailable.error())?;
        Ok(RoleDetail {
            uid: role.uid,
            name: role.name,
            level: role.level,
            world_level: role.world_level,
            energy_current: None,
            energy_total: None,
        })
    }

    pub(crate) async fn role_base_info_payload(
        &self,
        uid: &str,
        server_id: Option<&str>,
    ) -> Result<Value> {
        let value = self
            .transport
            .post_form(
                "/aki/roleBox/akiBox/baseData",
                role_access_headers(),
                vec![
                    ("gameId".to_string(), "3".to_string()),
                    (
                        "serverId".to_string(),
                        server_id.unwrap_or_default().to_string(),
                    ),
                    ("roleId".to_string(), uid.to_string()),
                ],
            )
            .await?;
        let envelope: KuroEnvelope<Value> = serde_json::from_value(value)?;
        if !matches!(envelope.code, 0 | 200) {
            return Err(anyhow!(envelope.message));
        }
        decode_json_data(envelope.data).ok_or_else(|| anyhow!("库洛角色响应为空"))
    }

    pub async fn role_base_info(&self, uid: &str, server_id: Option<&str>) -> Result<RoleDetail> {
        let data = self.role_base_info_payload(uid, server_id).await?;
        let energy = data.get("energyData");
        Ok(RoleDetail {
            uid: data
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or(uid)
                .to_string(),
            name: data
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("漂泊者")
                .to_string(),
            level: data
                .get("level")
                .and_then(Value::as_u64)
                .unwrap_or_default() as u32,
            world_level: data
                .get("worldLevel")
                .and_then(Value::as_u64)
                .unwrap_or_default() as u32,
            energy_current: energy
                .and_then(|value| value.get("cur"))
                .and_then(Value::as_i64),
            energy_total: energy
                .and_then(|value| value.get("total"))
                .and_then(Value::as_i64),
        })
    }

    pub async fn daily_info(&self, uid: &str, server_id: Option<&str>) -> Result<KuroDailyInfo> {
        let value = self
            .transport
            .post_form(
                "/gamer/widget/game3/refresh",
                account_and_role_headers(),
                vec![
                    ("type".to_string(), "1".to_string()),
                    ("sizeType".to_string(), "2".to_string()),
                    ("gameId".to_string(), "3".to_string()),
                    (
                        "serverId".to_string(),
                        server_id.unwrap_or_default().to_string(),
                    ),
                    ("roleId".to_string(), uid.to_string()),
                ],
            )
            .await?;
        let envelope: KuroEnvelope<Value> = serde_json::from_value(value)?;
        if !matches!(envelope.code, 0 | 200) {
            return Err(anyhow!(envelope.message));
        }
        let data = decode_json_data(envelope.data).ok_or_else(|| anyhow!("库洛每日数据为空"))?;
        if !data.is_object() {
            return Err(anyhow!("库洛每日数据格式错误"));
        }
        let energy = data.get("energyData");
        let liveness = data.get("livenessData");
        Ok(KuroDailyInfo {
            role_name: data
                .get("roleName")
                .and_then(Value::as_str)
                .unwrap_or("鸣潮角色")
                .to_string(),
            role_id: data.get("roleId").and_then(json_identifier),
            server_id: data.get("serverId").and_then(json_identifier),
            energy_current: energy
                .and_then(|value| value.get("cur"))
                .and_then(json_integer),
            energy_total: energy
                .and_then(|value| value.get("total"))
                .and_then(json_integer),
            energy_full_at: energy
                .and_then(|value| value.get("refreshTimeStamp"))
                .and_then(json_integer),
            liveness_current: liveness
                .and_then(|value| value.get("cur"))
                .and_then(json_integer),
            liveness_total: liveness
                .and_then(|value| value.get("total"))
                .and_then(json_integer),
            sign_in_text: data
                .get("signInTxt")
                .and_then(Value::as_str)
                .unwrap_or("签到状态未知")
                .to_string(),
            has_signed_in: data.get("hasSignIn").and_then(Value::as_bool),
            battle_pass: data
                .get("battlePassData")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|value| KuroDailyProgress::from_value(value).unwrap_or_default())
                .collect(),
            weekly_frame: data
                .get("weeklyFrameData")
                .and_then(KuroDailyProgress::from_value),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KuroRequest {
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<(String, String)>,
}

impl KuroRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn field(&self, name: &str) -> Option<&str> {
        self.body
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// 标记请求需要账号级凭据（真实凭据由 `kurohead` 注入，此处仅传递鉴权模式标记）。
pub(super) fn account_headers() -> Vec<(String, String)> {
    vec![
        ("source".into(), "ios".into()),
        ("token".into(), String::new()),
    ]
}

/// 标记请求需要角色级 `b-at` 凭据（真实凭据由 `kurohead` 注入，此处仅传递鉴权模式标记）。
pub(super) fn role_access_headers() -> Vec<(String, String)> {
    vec![
        ("source".into(), "ios".into()),
        ("b-at".into(), String::new()),
    ]
}

/// 标记请求同时需要账号级 `token` 与角色级 `b-at` 凭据（真实凭据由 `kurohead` 注入）。
pub(super) fn account_and_role_headers() -> Vec<(String, String)> {
    vec![
        ("source".into(), "ios".into()),
        ("token".into(), String::new()),
        ("b-at".into(), String::new()),
    ]
}

pub(super) fn json_integer(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.parse().ok())
}

pub(super) fn decode_json_data(data: Option<Value>) -> Option<Value> {
    match data? {
        Value::String(value) => serde_json::from_str(&value).ok(),
        value => Some(value),
    }
}

#[derive(Clone)]
pub struct FixtureTransport {
    response: String,
    requests: Arc<Mutex<Vec<KuroRequest>>>,
}

impl FixtureTransport {
    pub fn new(response: impl Into<String>) -> Self {
        Self {
            response: response.into(),
            requests: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn requests(&self) -> Vec<KuroRequest> {
        self.requests
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    fn record(&self, request: KuroRequest) {
        self.requests
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push(request);
    }
}

#[async_trait]
impl KuroTransport for FixtureTransport {
    async fn get_with_headers(&self, path: &str, headers: Vec<(String, String)>) -> Result<Value> {
        self.record(KuroRequest {
            path: path.to_owned(),
            headers,
            body: Vec::new(),
        });
        Ok(serde_json::from_str(&self.response)?)
    }

    async fn post_json(&self, path: &str, body: Value) -> Result<Value> {
        let body = serde_json::from_str::<Value>(&serde_json::to_string(&body)?)?;
        let body = body
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .map(|(key, value)| (key.clone(), value.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        self.record(KuroRequest {
            path: path.to_string(),
            headers: Vec::new(),
            body,
        });
        Ok(serde_json::from_str(&self.response)?)
    }

    async fn post_form(
        &self,
        path: &str,
        headers: Vec<(String, String)>,
        body: Vec<(String, String)>,
    ) -> Result<Value> {
        self.record(KuroRequest {
            path: path.to_string(),
            headers,
            body,
        });
        Ok(serde_json::from_str(&self.response)?)
    }
}

#[cfg(test)]
mod overseas_tests {
    use super::*;

    #[test]
    fn overseas_snapshot_maps_to_daily_role_and_profile_views() {
        let mut basic_boxes = BTreeMap::new();
        basic_boxes.insert("1".into(), 12);
        basic_boxes.insert("4".into(), 3);
        let mut phantom_boxes = BTreeMap::new();
        phantom_boxes.insert("3".into(), 7);

        let snap = OverseasRoleSnapshot {
            role_id: "900112233".into(),
            server_id: "asia".into(),
            name: "OverseasRover".into(),
            create_time_secs: Some(1_716_422_400),
            active_days: 99,
            level: 75,
            world_level: 8,
            role_num: 22,
            sound_box: 105,
            energy: 192,
            max_energy: 240,
            energy_recover_time_secs: Some(1_800_000_000),
            store_energy: 320,
            max_store_energy: 480,
            store_energy_recover_time_secs: Some(1_800_010_000),
            liveness: 100,
            max_liveness: 100,
            weekly_inst_count: 1,
            battle_pass_level: 48,
            basic_boxes,
            phantom_boxes,
        };

        let daily = snap.to_daily_info();
        assert_eq!(daily.role_name, "OverseasRover");
        assert_eq!(daily.energy_current, Some(192));
        assert_eq!(daily.energy_total, Some(240));
        assert_eq!(daily.energy_full_at, Some(1_800_000_000));
        assert_eq!(daily.liveness_current, Some(100));
        assert_eq!(daily.has_signed_in, None);
        assert_eq!(daily.sign_in_text, "国际服 · 亚服");
        assert_eq!(daily.battle_pass[0].current, Some(48));

        let acct = snap.to_daily_account_info();
        assert_eq!(acct.store_energy, Some(320));
        assert_eq!(acct.store_energy_limit, Some(480));
        assert_eq!(acct.weekly_instance_count, Some(1));
        assert_eq!(acct.weekly_instance_limit, Some(3));

        let detail = snap.to_role_detail();
        assert_eq!(detail.uid, "900112233");
        assert_eq!(detail.level, 75);
        assert_eq!(detail.world_level, 8);
        assert_eq!(detail.energy_current, Some(192));

        let profile = snap.to_companion_account_info();
        assert_eq!(profile.level, Some(75));
        assert_eq!(profile.role_num, Some(22));
        assert_eq!(profile.treasure_box_list.as_ref().unwrap().len(), 2);
        assert_eq!(profile.phantom_box_list.as_ref().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn kuro_client_submodules_dispatch_without_plaintext_credentials_and_preserve_auth_modes()
    {
        // 验证托管凭据下各类接口无需明文空参校验，且鉴权标记头能正确映射为对应模式。
        assert_eq!(
            ManagedKuroTransport::classify_auth_and_strip(account_headers()).0,
            WireKuroAuthMode::Account
        );
        assert_eq!(
            ManagedKuroTransport::classify_auth_and_strip(role_access_headers()).0,
            WireKuroAuthMode::RoleAccess
        );
        assert_eq!(
            ManagedKuroTransport::classify_auth_and_strip(account_and_role_headers()).0,
            WireKuroAuthMode::AccountAndRole
        );

        let transport =
            FixtureTransport::new(r#"{"code":200,"data":{"name":"漂泊者","id":100000001}}"#);
        let client = KuroClient::new(transport.clone());
        client
            .companion_account("100000001", Some("76402e5b20be2c39f095a152090afddc"))
            .await
            .unwrap();
        client
            .calabash_info("100000001", Some("76402e5b20be2c39f095a152090afddc"))
            .await
            .unwrap();
        client
            .explore("100000001", Some("76402e5b20be2c39f095a152090afddc"))
            .await
            .unwrap();
        client
            .skins("100000001", Some("76402e5b20be2c39f095a152090afddc"))
            .await
            .unwrap();
        client
            .more_activity("100000001", Some("76402e5b20be2c39f095a152090afddc"))
            .await
            .unwrap();
        client
            .tower_record("100000001", Some("76402e5b20be2c39f095a152090afddc"))
            .await
            .unwrap();
        client
            .slash_record("100000001", Some("76402e5b20be2c39f095a152090afddc"))
            .await
            .unwrap();
        client
            .matrix_record("100000001", Some("76402e5b20be2c39f095a152090afddc"))
            .await
            .unwrap();
        client
            .hologram_record("100000001", Some("76402e5b20be2c39f095a152090afddc"))
            .await
            .unwrap();
        client.period_list().await.unwrap();
        client
            .calculator_refresh_data("100000001", Some("76402e5b20be2c39f095a152090afddc"))
            .await
            .unwrap();

        let requests = transport.requests();
        assert_eq!(requests.len(), 11);
        for req in &requests[..9] {
            let (mode, _) = ManagedKuroTransport::classify_auth_and_strip(req.headers.clone());
            assert_eq!(mode, WireKuroAuthMode::RoleAccess, "path={}", req.path);
        }
        for req in &requests[9..] {
            let (mode, _) = ManagedKuroTransport::classify_auth_and_strip(req.headers.clone());
            assert_eq!(mode, WireKuroAuthMode::AccountAndRole, "path={}", req.path);
        }
    }
}
