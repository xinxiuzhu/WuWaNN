//! Explicit operator diagnostic. No endpoint or credential discovery is performed.
//!
//! Live example:
//! cargo run --example card_ocr_probe -- --config /tmp/ocr-config.json \
//!   --token-file /tmp/ocr-token --image /tmp/card.png --output /tmp/card-ocr.json
//!
//! Offline protocol replay replaces --token-file with --raw-response response.jsonl.
//! The output file contains recognized text and is created with mode 0600 on Unix.
//! Optional --capture-response privately saves the live final protocol response;
//! redact personal data and signed URLs before sharing it as a test fixture.

use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::Path,
};

use nuono_plugin::PluginHttpClient;
use serde_json::json;
use wuwann::card_import::ocr::{CloudOcr, OcrConfig, normalize_response, prepare_image};

#[tokio::main]
async fn main() {
    if let Err(message) = run().await {
        // Keep underlying transport URLs, provider bodies and credentials out of
        // diagnostics. Adapter errors are deliberately safe, bounded messages.
        eprintln!("{message}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let args = arguments()?;
    for key in ["--output", "--capture-response"] {
        if let Some(path) = args.get(key)
            && fs::symlink_metadata(path).is_ok()
        {
            return Err("输出路径已存在；请在请求云服务前选择新路径".into());
        }
    }
    required(&args, "--output")?;
    let config_bytes = read_bounded(required(&args, "--config")?, 64 * 1024)?;
    let config: OcrConfig = serde_json::from_slice(&config_bytes)
        .map_err(|_| "无法解析 OCR 配置 JSON，请使用 OcrConfig 字段".to_owned())?;
    let image = read_bounded(required(&args, "--image")?, 20 * 1024 * 1024)?;
    let prepared = prepare_image(&image, config.provider, config.max_input_bytes)
        .map_err(|error| error.to_string())?;
    let offline = args.get("--raw-response");
    if offline.is_some()
        && (args.contains_key("--token-file") || args.contains_key("--capture-response"))
    {
        return Err("离线回放不接受 --token-file 或 --capture-response".into());
    }
    let document = if let Some(path) = offline {
        let response = read_bounded(path, 16 * 1024 * 1024)?;
        normalize_response(config.provider, &response, prepared.width, prepared.height)
            .map_err(|error| error.to_string())?
    } else {
        let token_path = required(&args, "--token-file")?;
        validate_secret_file(token_path)?;
        let token = String::from_utf8(read_bounded(token_path, 8192)?)
            .map_err(|_| "令牌文件必须为 UTF-8 纯字符串".to_owned())?;
        let cloud = CloudOcr::new(&PluginHttpClient::new(), config.clone())
            .map_err(|error| error.to_string())?;
        // Pass exactly the same prepared bytes through the production adapter.
        if let Some(path) = args.get("--capture-response") {
            let response = cloud
                .recognize_for_diagnostics(&prepared.bytes, Some(token.trim()))
                .await
                .map_err(|error| error.to_string())?;
            write_private(path, &response.body)?;
            normalize_response(
                config.provider,
                &response.body,
                response.width,
                response.height,
            )
            .map_err(|error| error.to_string())?
        } else {
            cloud
                .recognize(&prepared.bytes, Some(token.trim()))
                .await
                .map_err(|error| error.to_string())?
        }
    };
    let output = required(&args, "--output")?;
    let bytes =
        serde_json::to_vec_pretty(&document).map_err(|_| "无法序列化归一化 OCR 数据".to_owned())?;
    write_private(output, &bytes)?;
    let missing = document
        .lines
        .iter()
        .filter(|line| line.confidence.is_none())
        .count();
    println!(
        "{}",
        json!({
            "mode": if offline.is_some() { "offline_protocol_replay" } else { "live_cloud_request" },
            "provider": config.provider,
            "width": document.width,
            "height": document.height,
            "upload_bytes": prepared.bytes.len(),
            "image_reencoded": prepared.reencoded,
            "lines": document.lines.len(),
            "positioned_lines": document.lines.len(),
            "missing_confidence": missing,
            "missing_confidence_ratio": missing as f64 / document.lines.len().max(1) as f64,
            "normalized_output_written": true
        })
    );
    Ok(())
}

fn write_private(output: &str, bytes: &[u8]) -> Result<(), String> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(output)
        .map_err(|_| "无法新建输出文件（为防止覆盖，输出路径必须尚不存在）".to_owned())?;
    file.write_all(bytes)
        .map_err(|_| "无法写入输出文件".to_owned())?;
    file.write_all(b"\n")
        .map_err(|_| "无法写入输出文件".to_owned())?;
    Ok(())
}

fn arguments() -> Result<BTreeMap<String, String>, String> {
    let mut values = std::env::args().skip(1);
    let mut args = BTreeMap::new();
    while let Some(key) = values.next() {
        if !matches!(
            key.as_str(),
            "--config"
                | "--token-file"
                | "--image"
                | "--output"
                | "--raw-response"
                | "--capture-response"
        ) {
            return Err("支持参数：--config JSON --image IMAGE --output JSON，以及 --token-file TOKEN 或 --raw-response JSONL".into());
        }
        let value = values
            .next()
            .filter(|value| !value.starts_with("--"))
            .ok_or_else(|| "每个参数都需要一个文件路径".to_owned())?;
        if args.insert(key, value).is_some() {
            return Err("参数不能重复".into());
        }
    }
    Ok(args)
}

fn required<'a>(args: &'a BTreeMap<String, String>, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .map(String::as_str)
        .ok_or_else(|| format!("缺少必要参数 {key}"))
}

fn read_bounded(path: impl AsRef<Path>, limit: usize) -> Result<Vec<u8>, String> {
    let file = fs::File::open(path).map_err(|_| "无法打开指定输入文件".to_owned())?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "无法读取指定输入文件".to_owned())?;
    if bytes.len() > limit {
        return Err("输入文件超过大小限制".into());
    }
    Ok(bytes)
}

fn validate_secret_file(path: &str) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(|_| "无法检查令牌文件".to_owned())?;
    if !metadata.file_type().is_file() {
        return Err("令牌路径必须为普通文件，不能是符号链接".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err("令牌文件权限必须为 0600（仅当前用户读写）".into());
        }
    }
    Ok(())
}
