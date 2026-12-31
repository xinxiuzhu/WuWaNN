//! 云·鸣潮抽卡登录网页端点处理器（挂载在顶层 `/i/g/*` 短链接）。

use http::HeaderMap;
use nuono_plugin::web::PluginWebResponse;
use serde::Deserialize;

use super::cloud::{
    CLOUD_GEETEST_CAPTCHA_ID, CloudGachaService, CloudLoginOutcome, GeetestValidate,
};
use crate::web::{brand_wordmark_svg, escape_html, html_response, is_valid_ticket_format};

const LOGIN_HTML: &str = include_str!("../../assets/cloud_gacha_login.html");
const LOGIN_BG_WEBP: &[u8] = include_bytes!("../../assets/gacha/cloud_login_bg.webp");

#[derive(Debug, Deserialize)]
struct CloudSmsForm {
    ticket: String,
    mobile: String,
    lot_number: String,
    captcha_output: String,
    pass_token: String,
    gen_time: String,
}

#[derive(Debug, Deserialize)]
struct CloudLoginForm {
    ticket: String,
    mobile: String,
    code: String,
}

pub(crate) async fn handle_login_page(
    service: &CloudGachaService,
    ticket: &str,
) -> PluginWebResponse {
    if !is_valid_ticket_format(ticket) {
        return html_response(
            400,
            render_expired_page("登录链接格式无效，请返回聊天重新发送 ww抽卡登录 获取。"),
        );
    }
    if let Err(err) = service.load_ticket(ticket).await {
        return html_response(400, render_expired_page(&err.to_string()));
    }
    html_response(200, render_login_page(ticket))
}

pub(crate) fn handle_login_background() -> PluginWebResponse {
    PluginWebResponse::Http {
        status: 200,
        headers: vec![
            ("content-type".into(), "image/webp".into()),
            (
                "cache-control".into(),
                "public, max-age=604800, immutable".into(),
            ),
        ],
        body: LOGIN_BG_WEBP.to_vec(),
    }
}

pub(crate) async fn handle_send_sms(
    service: &CloudGachaService,
    headers: &HeaderMap,
    body: &[u8],
) -> PluginWebResponse {
    let form = match parse_form::<CloudSmsForm>(headers, body) {
        Ok(form) => form,
        Err(msg) => return PluginWebResponse::Status(400, msg),
    };
    let geetest = GeetestValidate {
        lot_number: form.lot_number,
        captcha_output: form.captcha_output,
        pass_token: form.pass_token,
        gen_time: form.gen_time,
    };
    match service
        .send_sms_code(&form.ticket, &form.mobile, &geetest)
        .await
    {
        Ok(()) => PluginWebResponse::Json(serde_json::json!({
            "success": true,
            "message": "短信验证码已发送",
        })),
        Err(err) => PluginWebResponse::Status(400, err.to_string()),
    }
}

pub(crate) async fn handle_sms_login(
    service: &CloudGachaService,
    headers: &HeaderMap,
    body: &[u8],
) -> PluginWebResponse {
    let form = match parse_form::<CloudLoginForm>(headers, body) {
        Ok(form) => form,
        Err(msg) => return PluginWebResponse::Status(400, msg),
    };
    match service
        .complete_sms_login(&form.ticket, &form.mobile, &form.code)
        .await
    {
        Ok(outcome) => html_response(200, render_success_page(&outcome)),
        Err(err) => PluginWebResponse::Status(400, err.to_string()),
    }
}

fn parse_form<T: serde::de::DeserializeOwned>(
    headers: &HeaderMap,
    body: &[u8],
) -> Result<T, String> {
    let is_json = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("application/json"));
    if is_json {
        serde_json::from_slice(body).map_err(|_| "请求 JSON 参数格式无效".to_owned())
    } else {
        serde_urlencoded::from_bytes(body).map_err(|_| "表单参数格式无效".to_owned())
    }
}

fn render_login_page(ticket: &str) -> String {
    LOGIN_HTML
        .replace("./gacha/cloud_login_bg.webp", "/i/g/bg.webp")
        .replace("{{TICKET}}", &escape_html(ticket))
        .replace("{{CAPTCHA_ID}}", CLOUD_GEETEST_CAPTCHA_ID)
        .replace("{{WORDMARK}}", brand_wordmark_svg())
}

fn render_success_page(outcome: &CloudLoginOutcome) -> String {
    let wordmark = brand_wordmark_svg();
    let uid = escape_html(&outcome.uid);
    let user = escape_html(&format!("{} ({})", outcome.username, outcome.masked_phone));
    let sync_note = escape_html(&outcome.sync_note);
    let badge_text = if outcome.synced {
        "凭据已保存 · 抽卡记录已同步"
    } else {
        "凭据已保存 · 可回聊天更新"
    };
    format!(
        r#"<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
  <title>抽卡登录成功 - Nuono</title>
  <style>
    :root {{ color-scheme: light dark; --bg: #f8f3f7; --card: rgba(255,252,254,0.90); --ink: #24192b; --sub: #5f4e68; --muted: #86768f; --border: rgba(44,24,54,0.10); --ok-bg: rgba(22,163,74,0.12); --ok-ink: #15803d; --chip-bg: rgba(201,84,132,0.12); --chip-ink: #9d3763; }}
    @media (prefers-color-scheme: dark) {{ :root {{ --bg: #12101a; --card: rgba(24,18,32,0.84); --ink: #faf4f8; --sub: #cdb9d3; --muted: #9885a2; --border: rgba(245,204,226,0.16); --ok-bg: rgba(52,211,153,0.14); --ok-ink: #6ee7b7; --chip-bg: rgba(232,126,168,0.16); --chip-ink: #f7b3ce; }} }}
    * {{ box-sizing: border-box; }}
    body {{ margin: 0; min-height: 100vh; display: grid; place-items: center; padding: 24px; font-family: -apple-system, BlinkMacSystemFont, "PingFang SC", "Microsoft YaHei", sans-serif; color: var(--ink); background: var(--bg) url('/i/g/bg.webp') center 38%/cover no-repeat; }}
    .card {{ width: min(100%, 520px); background: var(--card); backdrop-filter: blur(22px); border: 1px solid var(--border); border-radius: 26px; padding: 34px 36px 28px; box-shadow: 0 24px 60px rgba(0,0,0,0.24); }}
    .pill {{ display: inline-flex; padding: 4px 12px; border-radius: 999px; background: var(--ok-bg); color: var(--ok-ink); font-size: 12.5px; font-weight: 600; }}
    h1 {{ margin: 16px 0 8px; font-size: 24px; }}
    p {{ margin: 0; font-size: 14px; line-height: 1.65; color: var(--sub); }}
    .stats {{ display: grid; grid-template-columns: 1fr 1fr; gap: 10px; margin: 20px 0 16px; }}
    .stat {{ padding: 12px 14px; border-radius: 14px; border: 1px solid var(--border); }}
    .stat.full {{ grid-column: 1 / -1; }}
    .lbl {{ font-size: 12px; color: var(--muted); }}
    .val {{ margin-top: 4px; font-size: 17px; font-weight: 700; font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }}
    .chips {{ display: flex; flex-wrap: wrap; gap: 8px; margin-top: 14px; }}
    .chip {{ padding: 5px 11px; border-radius: 8px; background: var(--chip-bg); color: var(--chip-ink); font-size: 13px; font-weight: 600; font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }}
    .footer {{ margin-top: 22px; padding-top: 14px; border-top: 1px solid var(--border); display: flex; justify-content: space-between; align-items: center; font-size: 12px; color: var(--muted); }}
    .wordmark svg {{ height: 14px; width: auto; display: block; }}
  </style>
</head>
<body>
  <main class="card">
    <span class="pill">{badge_text}</span>
    <h1>云·鸣潮抽卡登录成功</h1>
    <p>{sync_note}</p>
    <div class="stats">
      <div class="stat"><div class="lbl">玩家 UID</div><div class="val">{uid}</div></div>
      <div class="stat"><div class="lbl">本次新增 / 匹配</div><div class="val">{} / {}</div></div>
      <div class="stat full"><div class="lbl">已绑定账号</div><div class="val" style="font-size:14px">{user}</div></div>
    </div>
    <p>现在可以关闭此页面，回到聊天直接发送以下指令：</p>
    <div class="chips">
      <span class="chip">ww抽卡记录</span>
      <span class="chip">ww刷新抽卡</span>
    </div>
    <footer class="footer">
      <span>可安全关闭当前窗口</span>
      <span class="wordmark">{wordmark}</span>
    </footer>
  </main>
</body>
</html>"#,
        outcome.added, outcome.matched
    )
}

fn render_expired_page(reason: &str) -> String {
    let wordmark = brand_wordmark_svg();
    let msg = escape_html(reason);
    format!(
        r#"<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
  <title>登录链接已失效 - Nuono</title>
  <style>
    :root {{ color-scheme: light dark; --bg: #f4f2ee; --card: rgba(255,253,250,0.92); --ink: #162432; --sub: #536675; --muted: #788a98; --border: rgba(22,36,50,0.10); }}
    @media (prefers-color-scheme: dark) {{ :root {{ --bg: #0d121c; --card: rgba(16,22,34,0.88); --ink: #f3f6fa; --sub: #aebecd; --muted: #8297a9; --border: rgba(255,228,180,0.14); }} }}
    * {{ box-sizing: border-box; }}
    body {{ margin: 0; min-height: 100vh; display: grid; place-items: center; padding: 24px; font-family: -apple-system, BlinkMacSystemFont, "PingFang SC", "Microsoft YaHei", sans-serif; color: var(--ink); background: var(--bg); }}
    .card {{ width: min(100%, 480px); background: var(--card); border: 1px solid var(--border); border-radius: 24px; padding: 32px; box-shadow: 0 20px 52px rgba(0,0,0,0.16); }}
    h1 {{ margin: 0 0 10px; font-size: 22px; }}
    p {{ margin: 0; font-size: 14px; line-height: 1.65; color: var(--sub); }}
    .footer {{ margin-top: 22px; padding-top: 14px; border-top: 1px solid var(--border); display: flex; justify-content: space-between; align-items: center; font-size: 12px; color: var(--muted); }}
    .wordmark svg {{ height: 14px; width: auto; display: block; }}
  </style>
</head>
<body>
  <main class="card">
    <h1>抽卡登录链接已失效</h1>
    <p>{msg}</p>
    <footer class="footer">
      <span>返回聊天发送 ww抽卡登录 重新获取</span>
      <span class="wordmark">{wordmark}</span>
    </footer>
  </main>
</body>
</html>"#
    )
}
