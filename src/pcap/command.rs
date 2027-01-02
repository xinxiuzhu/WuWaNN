//! `ww上传pcap` 网页上传链接指令与 `.pcap` 文件直传触发器（默认仅私聊触发，可在插件配置中开启群聊直传）。

use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use nuono_plugin::{
    Bot, Command, CommandHandler, Event, MatchData, Trigger, TriggerType, media::InboundFile,
};

use super::service::{MAX_PCAP_FILE_BYTES, PcapServiceHandle, PcapUploadOutcome};
use crate::utils::error_reply::reply_text_with_prefix;

pub struct PcapCommandHandler {
    service: PcapServiceHandle,
}

impl PcapCommandHandler {
    pub fn new(service: PcapServiceHandle) -> Self {
        Self { service }
    }
}

#[async_trait]
impl CommandHandler for PcapCommandHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let Some(service) = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
        else {
            bot.send("鸣潮抓包导入服务尚未初始化").await?;
            return Ok(());
        };

        let owner = match service.resolve_owner_for_event(event).await {
            Ok(owner) => owner,
            Err(err) => {
                bot.send(reply_text_with_prefix(
                    &err,
                    event.command_prefix(),
                    "当前消息身份未能确认，请稍后重试。",
                ))
                .await?;
                return Ok(());
            }
        };

        let server_arg = data.args.trim();
        let requested_server = (!server_arg.is_empty()).then_some(server_arg);
        let link = match service.create_upload_url(&owner, requested_server).await {
            Ok(link) => link,
            Err(err) => {
                bot.send(reply_text_with_prefix(
                    &err,
                    event.command_prefix(),
                    "抓包上传链接暂时无法生成，请稍后重试。",
                ))
                .await?;
                return Ok(());
            }
        };

        let validity = crate::web::format_ticket_validity_hint(link.expires_at_ms, link.reused);
        let text = format!(
            "请复制链接到浏览器上传 .pcap 抓包文件：\n{}\n{validity}\n也可以直接私聊发送 .pcap 文件。",
            link.url
        );
        bot.send(text).await?;
        Ok(())
    }
}

struct PcapFileHandler {
    service: PcapServiceHandle,
}

#[async_trait]
impl CommandHandler for PcapFileHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, _data: MatchData) -> Result<()> {
        let Some(service) = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
        else {
            return Ok(());
        };
        if !service.is_enabled() {
            return Ok(());
        }
        if !event.is_private() {
            bot.send(
                "暂仅支持私聊直接发送 .pcap 抓包文件；群内请发送 ww上传pcap 获取一次性网页上传链接。",
            )
            .await?;
            return Ok(());
        }

        let Some(segments) = event.message().and_then(serde_json::Value::as_array) else {
            return Ok(());
        };
        let files: Vec<_> = segments
            .iter()
            .filter(|segment| segment["type"] == "file")
            .collect();
        if files.len() != 1 {
            bot.send("每次请只发送一个 .pcap 抓包文件。").await?;
            return Ok(());
        }
        let file = &files[0]["data"];
        let filename = file["name"]
            .as_str()
            .or_else(|| file["file_name"].as_str())
            .unwrap_or("capture.pcap");
        let lower_name = filename.trim().to_ascii_lowercase();
        if lower_name.ends_with(".pcapng") {
            bot.send("暂不支持 .pcapng 格式，请在抓包工具中另存为标准 .pcap 格式后再发送。")
                .await?;
            return Ok(());
        }
        if !lower_name.ends_with(".pcap") {
            return Ok(());
        }
        let Some(source) = ["url", "file", "file_id", "file_key"]
            .iter()
            .filter_map(|key| file[*key].as_str())
            .find(|value| !value.trim().is_empty())
        else {
            bot.send("文件消息缺少可读取来源，请重新发送或改用 ww上传pcap 通过网页上传。")
                .await?;
            return Ok(());
        };

        let owner = match service.resolve_owner_for_event(event).await {
            Ok(owner) => owner,
            Err(err) => {
                bot.send(reply_text_with_prefix(
                    &err,
                    event.command_prefix(),
                    "当前消息身份未能确认，请稍后重试。",
                ))
                .await?;
                return Ok(());
            }
        };

        let message_id = event.message_id_str();
        let bytes = match bot
            .read_inbound_file(
                owner.native().route(),
                source,
                message_id.as_deref(),
                service.http(),
                MAX_PCAP_FILE_BYTES,
            )
            .await
        {
            Ok(InboundFile::Available { bytes, .. }) => bytes,
            Ok(_) => {
                bot.send(
                    "当前平台暂不支持直接读取聊天文件，请发送 ww上传pcap 通过一次性网页链接上传。",
                )
                .await?;
                return Ok(());
            }
            Err(err) => {
                tracing::warn!(error = %err, "读取聊天 .pcap 文件失败");
                bot.send(
                    "读取 .pcap 文件失败（可能超过 20 MB 上限或链接已过期），请改用 ww上传pcap 网页上传。",
                )
                .await?;
                return Ok(());
            }
        };

        match service.process_direct_file(&owner, filename, bytes).await {
            Ok(outcome) => {
                bot.send(format_outcome_reply(&outcome)).await?;
            }
            Err(err) => {
                tracing::warn!(error = %err, "聊天直传 .pcap 解析导入失败");
                bot.send(format!("抓包解析导入失败：{err}")).await?;
            }
        }
        Ok(())
    }
}

fn format_outcome_reply(outcome: &PcapUploadOutcome) -> String {
    let mut lines = vec![
        format!(
            "抓包面板导入成功 · {}（{} · UID {}）",
            outcome.account_name, outcome.server_label, outcome.uid
        ),
        format!(
            "识别角色 {} 名（新增/更新 {}，未变化 {}），已配装声骸角色 {} 名，武器 {} 把",
            outcome.total_characters,
            outcome.updated_characters,
            outcome.unchanged_characters,
            outcome.equipped_echo_roles,
            outcome.weapon_count
        ),
    ];
    if outcome.skipped_characters > 0 {
        lines.push(format!(
            "有 {} 个未收录图鉴角色已跳过",
            outcome.skipped_characters
        ));
    }
    lines.push(
        "已导入角色面板，现在可直接查询，后续也可发 ww刷新全部面板 重新恢复这份数据。".into(),
    );
    lines.join("\n")
}

pub fn commands(service: PcapServiceHandle) -> Vec<Command> {
    vec![
        Command::new("上传pcap", Arc::new(PcapCommandHandler::new(service)))
            .aliases(["导入pcap", "pcap上传", "上传抓包", "pcap"])
            .match_type(TriggerType::Prefix)
            .description("生成一次性网页链接上传 .pcap 抓包文件，导入国际服全角色面板")
            .usage("ww上传pcap [asia|america|europe|hmt|sea]")
            .hide_from_help()
            .priority(10)
            .block(true),
    ]
}

/// 监听聊天发送的 `.pcap` 文件附件（默认仅私聊触发，管理员可在插件配置中开启群聊直传）。
pub fn file_triggers(service: PcapServiceHandle) -> Vec<Trigger> {
    vec![
        Trigger::new(
            TriggerType::File,
            "pcap",
            "",
            true,
            false,
            Arc::new(PcapFileHandler { service }),
        )
        .priority(30),
    ]
}
