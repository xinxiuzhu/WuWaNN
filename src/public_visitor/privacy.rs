//! 个人 `@他人` 被查隐私开关指令（`ww允许被查` / `ww禁止被查` / `ww重置被查` / `ww被查状态`）。

use std::sync::{Arc, Mutex};

use anyhow::Result;
use async_trait::async_trait;
use nuono_plugin::{Bot, CommandHandler, Event, MatchData};

use crate::database::AtDelegateMode;
use crate::identity::NativeOwner;

use super::VisitorService;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerLookupAction {
    Allow,
    Deny,
    Reset,
    Status,
}

pub struct PeerLookupCommand {
    visitor: Arc<Mutex<Option<Arc<VisitorService>>>>,
    action: PeerLookupAction,
}

impl PeerLookupCommand {
    pub fn new(visitor: Arc<Mutex<Option<Arc<VisitorService>>>>, action: PeerLookupAction) -> Self {
        Self { visitor, action }
    }
}

#[async_trait]
impl CommandHandler for PeerLookupCommand {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, _data: MatchData) -> Result<()> {
        let visitor = self
            .visitor
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let Some(visitor) = visitor else {
            bot.send("鸣潮隐私设置服务暂未就绪，请稍后再试。").await?;
            return Ok(());
        };
        let native = NativeOwner::from_event(event)?;
        let owner = visitor.repository().resolve_owner(&native).await?;
        let mentions_enabled = visitor.mentions_enabled();
        let mode = visitor.delegate_mode();

        let reply = match self.action {
            PeerLookupAction::Allow => {
                visitor
                    .repository()
                    .set_peer_lookup_preference(&owner, Some(true))
                    .await?;
                match (mentions_enabled, mode) {
                    (false, _) => {
                        "已记录你的个人偏好：允许被 @ 查询。\n提示：当前管理员已关闭全局 @他人 查询，开启后将自动生效。"
                            .to_owned()
                    }
                    (true, AtDelegateMode::Off) => {
                        "已记录你的个人偏好：允许被 @ 查询。\n提示：当前管理员仅开启了公开访客模式，未启用完整战绩代查。"
                            .to_owned()
                    }
                    (true, AtDelegateMode::AllowOptOut | AtDelegateMode::DenyOptIn) => {
                        "已开启允许被 @ 查询：群友可通过 @你 查看完整战绩与展柜（矩阵、深塔、海墟、全息、探索、皮肤、打牌、账号卡片、角色面板与排行）。\n体力、抽卡记录、签到等私人数据始终不会开放；随时可发送 ww禁止被查 关闭。"
                            .to_owned()
                    }
                }
            }
            PeerLookupAction::Deny => {
                visitor
                    .repository()
                    .set_peer_lookup_preference(&owner, Some(false))
                    .await?;
                visitor.clear_delegated_cache_for_user(owner.storage_key());
                "已关闭允许被 @ 查询：其他群友将无法通过 @你 查看你的战绩、展柜或角色面板。\n随时可发送 ww允许被查 重新开启。".to_owned()
            }
            PeerLookupAction::Reset => {
                visitor
                    .repository()
                    .set_peer_lookup_preference(&owner, None)
                    .await?;
                visitor.clear_delegated_cache_for_user(owner.storage_key());
                let effective = format_effective_status(mentions_enabled, mode, None);
                format!(
                    "已重置为跟随机器人默认策略。\n当前状态：{effective}\n机器人策略：{}",
                    mode.label()
                )
            }
            PeerLookupAction::Status => {
                let pref = visitor.repository().peer_lookup_preference(&owner).await?;
                let personal = match pref {
                    Some(true) => "允许被查",
                    Some(false) => "禁止被查",
                    None => "跟随默认",
                };
                let effective = format_effective_status(mentions_enabled, mode, pref);
                format!(
                    "当前 @被查 隐私状态：{effective}\n个人设置：{personal}\n机器人策略：{}\n说明：仅涉及战绩与展柜类（体力与抽卡记录始终禁止被查），可发送 ww允许被查 / ww禁止被查 / ww重置被查 调整。",
                    if mentions_enabled {
                        mode.label()
                    } else {
                        "管理员已关闭全局 @他人 查询"
                    }
                )
            }
        };
        bot.send(reply).await?;
        Ok(())
    }
}

fn format_effective_status(
    mentions_enabled: bool,
    mode: AtDelegateMode,
    pref: Option<bool>,
) -> &'static str {
    if !mentions_enabled {
        return "不可被 @ 查询（全局已关闭）";
    }
    if pref == Some(false) {
        return "已禁止被 @ 查询";
    }
    if mode.allows_delegated_lookup(pref) {
        "允许被 @ 代查完整战绩与展柜"
    } else {
        "仅允许库街区公开访客查询"
    }
}
