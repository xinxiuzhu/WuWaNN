//! `wuwann` 统一插件 Web 路由与公共工具（公开短链接挂载于顶层 `/i/*`，不暴露内部插件路径）：
//! - `/i/p/:ticket`、`/i/p/upload`：国际服 PCAP 抓包上传页；
//! - `/i/g/:ticket`、`/i/g/login`、`/i/g/sms`、`/i/g/bg.webp`：国服云·鸣潮抽卡登录页。

use std::{net::IpAddr, sync::Arc};

use nuono_plugin::{
    Database,
    db::PluginStateCollection,
    help::NUONO_BRAND_WORDMARK_SVG,
    web::{
        Path, PluginWebAccessPolicy, PluginWebResponse, PluginWebRouter, RawQuery, State, WebBody,
        WebHeaders, get, post,
    },
};
use sha2::{Digest, Sha256};

use crate::{
    gachalog::{cloud::CloudGachaService, cloud_web},
    integrations::kuro::KuroheadBusClient,
    pcap::{
        service::{MAX_PCAP_FILE_BYTES, PcapService},
        web as pcap_web,
    },
};

const DEFAULT_HTTP_PORT: u16 = 9923;
const SHORT_TICKET_LEN: usize = 12;
const SHORT_TICKET_ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";

#[derive(Clone)]
pub struct WuWaNNWebState {
    pub pcap: Arc<PcapService>,
    pub cloud_gacha: Arc<CloudGachaService>,
}

/// 构造 `wuwann` 插件统一 Web 路由器（公开页面均走 `/i/*` 短路径）。
pub fn router(
    pcap: Arc<PcapService>,
    cloud_gacha: Arc<CloudGachaService>,
) -> PluginWebRouter<WuWaNNWebState> {
    PluginWebRouter::with_state(WuWaNNWebState { pcap, cloud_gacha })
        .route(
            "/i/p/upload",
            post(handle_pcap_upload)
                .access(PluginWebAccessPolicy::Public)
                .max_body_bytes(MAX_PCAP_FILE_BYTES),
        )
        .route(
            "/i/p/:ticket",
            get(handle_pcap_page).access(PluginWebAccessPolicy::Public),
        )
        .route(
            "/i/g/bg.webp",
            get(handle_gacha_login_bg).access(PluginWebAccessPolicy::Public),
        )
        .route(
            "/i/g/login",
            post(handle_gacha_login_submit)
                .access(PluginWebAccessPolicy::Public)
                .max_body_bytes(16 * 1024),
        )
        .route(
            "/i/g/sms",
            post(handle_gacha_login_sms)
                .access(PluginWebAccessPolicy::Public)
                .max_body_bytes(16 * 1024),
        )
        .route(
            "/i/g/:ticket",
            get(handle_gacha_login_page).access(PluginWebAccessPolicy::Public),
        )
}

fn is_virtual_interface(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    const VIRTUAL_PREFIXES: &[&str] = &[
        "utun",
        "tun",
        "tap",
        "ppp",
        "ipsec",
        "wg",
        "tailscale",
        "zt",
        "feth",
        "awdl",
        "llw",
        "anpi",
        "bridge",
        "docker",
        "veth",
        "br-",
        "virbr",
        "vmnet",
        "vboxnet",
        "cni",
        "flannel",
        "cilium",
        "podman",
        "lo",
    ];
    VIRTUAL_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

fn is_fake_ip_benchmark_range(ip: std::net::Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 198 && (b == 18 || b == 19)
}

fn is_cgnat_range(ip: std::net::Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 100 && (64..=127).contains(&b)
}

fn ipv4_lan_rank(iface_name: &str, ip: std::net::Ipv4Addr) -> (u8, u8, std::net::Ipv4Addr) {
    let virtual_tier = u8::from(is_virtual_interface(iface_name));
    let [a, b, _, _] = ip.octets();
    let range_tier = if a == 192 && b == 168 {
        0
    } else if a == 172 && (16..=31).contains(&b) {
        1
    } else if a == 10 {
        2
    } else if !is_cgnat_range(ip) {
        3
    } else {
        4
    };
    (virtual_tier, range_tier, ip)
}

/// 从活跃网卡中挑选最适合浏览器访问的局域网 IPv4 基址，优先真实物理网卡并避开代理 TUN/容器虚拟网卡。
pub(crate) fn select_lan_base_url<'a>(
    interfaces: impl IntoIterator<Item = (&'a str, IpAddr)>,
    port: u16,
) -> String {
    let mut candidates: Vec<((u8, u8, std::net::Ipv4Addr), std::net::Ipv4Addr)> = interfaces
        .into_iter()
        .filter_map(|(name, ip)| match ip {
            IpAddr::V4(v4)
                if !v4.is_loopback()
                    && !v4.is_unspecified()
                    && !v4.is_multicast()
                    && !v4.is_broadcast()
                    && !v4.is_link_local()
                    && !is_fake_ip_benchmark_range(v4) =>
            {
                Some((ipv4_lan_rank(name, v4), v4))
            }
            _ => None,
        })
        .collect();
    candidates.sort_by_key(|(rank, _)| *rank);
    match candidates.first() {
        Some((_, ip)) => format!("http://{ip}:{port}"),
        None => format!("http://127.0.0.1:{port}"),
    }
}

/// 读取对外网页基础地址：优先复用 `kurohead` 统一配置的反代域名，未安装或未启用时自动挑选本机物理局域网 IP。
pub(crate) async fn resolve_web_base_url(kurohead: Option<&KuroheadBusClient>) -> String {
    if let Some(client) = kurohead
        && let Some(base) = client.web_base_url().await
    {
        return base;
    }
    let interfaces = if_addrs::get_if_addrs().unwrap_or_default();
    select_lan_base_url(
        interfaces
            .iter()
            .filter(|iface| iface.is_oper_up())
            .map(|iface| (iface.name.as_str(), iface.ip())),
        DEFAULT_HTTP_PORT,
    )
}

/// 基于密码学随机 UUID 字节生成 12 位小写 Base36 短票据（约 62 bit 熵）。
pub(crate) fn generate_short_ticket() -> String {
    let mut val = u128::from_le_bytes(*uuid::Uuid::new_v4().as_bytes());
    let mut out = String::with_capacity(SHORT_TICKET_LEN);
    for _ in 0..SHORT_TICKET_LEN {
        let idx = (val % 36) as usize;
        val /= 36;
        out.push(SHORT_TICKET_ALPHABET[idx] as char);
    }
    out
}

/// 校验一次性网页短票据格式（12 位小写字母与数字）。
pub(crate) fn is_valid_ticket_format(ticket: &str) -> bool {
    ticket.len() == SHORT_TICKET_LEN
        && ticket
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// 计算一次性票据在状态存储中的 SHA-256 键名，避免裸票据明文落库。
pub(crate) fn hash_ticket_key(ticket: &str) -> String {
    format!("{:x}", Sha256::digest(ticket.trim().as_bytes()))
}

/// 写入或更新一条带 TTL 的状态记录（以 CAS 乐观锁适配 `PluginDataStore` 公共接口）。
pub(crate) async fn upsert_state_record(
    db: &Database,
    collection: &PluginStateCollection,
    key: &str,
    value: serde_json::Value,
    expires_at_ms: Option<i64>,
) {
    if let Ok(Some(existing)) = db.state_record(collection, key).await {
        let _ = db
            .state_compare_exchange(collection, key, &existing.stamp(), 1, value, expires_at_ms)
            .await;
        return;
    }
    if let Ok(None) = db
        .state_create(collection, key, 1, value.clone(), expires_at_ms)
        .await
        && let Ok(Some(existing)) = db.state_record(collection, key).await
    {
        let _ = db
            .state_compare_exchange(collection, key, &existing.stamp(), 1, value, expires_at_ms)
            .await;
    }
}

/// 统一返回给聊天命令层的 10 分钟网页短链接。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortWebLink {
    pub url: String,
    pub expires_at_ms: i64,
    pub reused: bool,
}

/// 统一生成面向用户的短链接有效时长提示。
pub(crate) fn format_ticket_validity_hint(expires_at_ms: i64, reused: bool) -> String {
    if reused {
        let remain_ms = (expires_at_ms - chrono::Utc::now().timestamp_millis()).max(60_000);
        let mins = (remain_ms + 59_999) / 60_000;
        format!("链接约 {mins} 分钟内有效（复用当前有效链接）")
    } else {
        "链接 10 分钟内有效".to_owned()
    }
}

pub(crate) fn brand_wordmark_svg() -> &'static str {
    std::str::from_utf8(NUONO_BRAND_WORDMARK_SVG).unwrap_or_default()
}

pub(crate) fn html_response(status: u16, html: String) -> PluginWebResponse {
    PluginWebResponse::Http {
        status,
        headers: vec![
            ("content-type".into(), "text/html; charset=utf-8".into()),
            ("cache-control".into(), "no-store".into()),
        ],
        body: html.into_bytes(),
    }
}

pub(crate) fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

async fn handle_pcap_page(
    State(state): State<WuWaNNWebState>,
    Path(ticket): Path<String>,
) -> PluginWebResponse {
    pcap_web::render_page_for_ticket(&state.pcap, &ticket).await
}

async fn handle_pcap_upload(
    State(state): State<WuWaNNWebState>,
    query: RawQuery,
    WebBody(body): WebBody,
) -> PluginWebResponse {
    pcap_web::handle_upload_for_query(&state.pcap, &query, body).await
}

async fn handle_gacha_login_page(
    State(state): State<WuWaNNWebState>,
    Path(ticket): Path<String>,
) -> PluginWebResponse {
    cloud_web::handle_login_page(&state.cloud_gacha, &ticket).await
}

async fn handle_gacha_login_bg() -> PluginWebResponse {
    cloud_web::handle_login_background()
}

async fn handle_gacha_login_sms(
    State(state): State<WuWaNNWebState>,
    WebHeaders(headers): WebHeaders,
    WebBody(body): WebBody,
) -> PluginWebResponse {
    cloud_web::handle_send_sms(&state.cloud_gacha, &headers, &body).await
}

async fn handle_gacha_login_submit(
    State(state): State<WuWaNNWebState>,
    WebHeaders(headers): WebHeaders,
    WebBody(body): WebBody,
) -> PluginWebResponse {
    cloud_web::handle_sms_login(&state.cloud_gacha, &headers, &body).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_lan_base_url_avoids_virtual_tun_and_prefers_physical_192() {
        let chosen = select_lan_base_url(
            [
                ("lo0", "127.0.0.1".parse().unwrap()),
                ("utun4", "10.222.222.1".parse().unwrap()),
                ("en1", "192.168.1.230".parse().unwrap()),
                ("utun9", "198.18.0.1".parse().unwrap()),
            ],
            9923,
        );
        assert_eq!(chosen, "http://192.168.1.230:9923");
    }

    #[test]
    fn short_ticket_generator_matches_validator() {
        let code = generate_short_ticket();
        assert_eq!(code.len(), SHORT_TICKET_LEN);
        assert!(is_valid_ticket_format(&code));
        assert!(!is_valid_ticket_format("INVALID_CODE"));
        assert!(!is_valid_ticket_format("short"));
    }
}
