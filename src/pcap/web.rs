//! `wuwann` PCAP 抓包上传网页端点处理器（由 `crate::web` 统一挂载于顶层 `/i/p/*`）。

use nuono_plugin::web::{PluginWebResponse, RawQuery};

use super::service::PcapService;
use crate::web::{brand_wordmark_svg, escape_html, html_response, is_valid_ticket_format};

const UPLOAD_HTML: &str = include_str!("../../assets/pcap_upload.html");
const UPLOAD_CSS: &str = include_str!("../../assets/pcap_upload.css");

pub(crate) async fn render_page_for_ticket(
    service: &PcapService,
    ticket: &str,
) -> PluginWebResponse {
    if !is_valid_ticket_format(ticket) {
        return html_response(
            400,
            render_expired_page("上传链接格式无效，请重新发送 ww上传pcap 获取。"),
        );
    }
    let loaded = match service.load_ticket(ticket).await {
        Ok(loaded) => loaded,
        Err(err) => return html_response(400, render_expired_page(&err.to_string())),
    };
    let preselected = loaded.requested_server.as_deref().unwrap_or("auto");
    html_response(200, render_upload_page(ticket, preselected))
}

pub(crate) async fn handle_upload_for_query(
    service: &PcapService,
    query: &RawQuery,
    body: Vec<u8>,
) -> PluginWebResponse {
    let ticket = query.get("ticket").unwrap_or_default();
    let filename = query.get("filename").unwrap_or("capture.pcap");
    let server = query.get("server");

    match service.process_upload(ticket, filename, body, server).await {
        Ok(outcome) => PluginWebResponse::Json(serde_json::json!({
            "success": true,
            "data": outcome,
        })),
        Err(err) => PluginWebResponse::Json(serde_json::json!({
            "success": false,
            "message": err.to_string(),
        })),
    }
}

fn render_upload_page(ticket: &str, preselected_server: &str) -> String {
    UPLOAD_HTML
        .replace("{{UPLOAD_CSS}}", UPLOAD_CSS)
        .replace("{{NUONO_BRAND_WORDMARK_SVG}}", brand_wordmark_svg())
        .replace("{{TICKET}}", &escape_html(ticket))
        .replace("{{PRESELECTED_SERVER}}", &escape_html(preselected_server))
        .replace("{{UPLOAD_SUBMIT_URL}}", "/i/p/upload")
}

fn render_expired_page(reason: &str) -> String {
    let wordmark = brand_wordmark_svg();
    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>链接已失效 · Nuono 鸣潮</title>
<style>{UPLOAD_CSS}</style>
</head>
<body>
  <main class="shell">
    <section class="card card-compact">
      <div class="brand-row"><div class="brand-logo">{wordmark}</div></div>
      <h1 class="title">上传链接已失效</h1>
      <p class="subtitle">{}</p>
      <div class="note-box">请返回聊天窗口重新发送 <code>ww上传pcap</code> 获取新的一次性链接。</div>
    </section>
  </main>
</body>
</html>"#,
        escape_html(reason)
    )
}
