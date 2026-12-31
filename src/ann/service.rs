use std::sync::{Arc, Mutex};

use anyhow::{Result, ensure};
use async_trait::async_trait;
use nuono_plugin::{ImageSource, config::PluginConfigHandle, domain::MessageSegment};

use super::source::AnnouncementSource;
use crate::{
    database::WwRepository,
    graphics::CardRenderer,
    integrations::kuro::{AnnouncementDetail, AnnouncementSummary, normalize_announcement_id},
    utils::error_reply::{user_ensure, user_error},
};
use crate::{identity::NativeOwner, native_delivery::NativeNotificationTarget};

pub type AnnouncementServiceHandle = Arc<Mutex<Option<Arc<AnnouncementService>>>>;

#[async_trait]
pub trait AnnouncementRenderer: Send + Sync {
    async fn list(&self, items: &[AnnouncementSummary]) -> Result<Vec<u8>>;
    async fn detail(&self, detail: &AnnouncementDetail) -> Result<Vec<Vec<u8>>>;
}

#[async_trait]
impl AnnouncementRenderer for CardRenderer {
    async fn list(&self, items: &[AnnouncementSummary]) -> Result<Vec<u8>> {
        self.announcements_list(items).await
    }
    async fn detail(&self, detail: &AnnouncementDetail) -> Result<Vec<Vec<u8>>> {
        self.announcement_detail(detail).await
    }
}

pub fn push_enabled(config: Option<&PluginConfigHandle>) -> bool {
    config
        .and_then(|c| {
            c.snapshot()
                .get("announcement_push_enabled")
                .and_then(serde_json::Value::as_bool)
        })
        .unwrap_or(true)
}
pub fn send_link(config: Option<&PluginConfigHandle>) -> bool {
    config
        .and_then(|c| {
            c.snapshot()
                .get("announcement_send_link")
                .and_then(serde_json::Value::as_bool)
        })
        .unwrap_or(false)
}
/// 官方公告后台巡检固定间隔（分钟）。
pub const ANNOUNCEMENT_POLL_MINUTES: i64 = 10;
pub fn parse_query(args: &str) -> Result<Option<String>> {
    let value = args.trim();
    if value.is_empty() {
        return Ok(None);
    }
    Ok(Some(normalize_announcement_id(
        value.strip_prefix('#').unwrap_or(value).trim(),
    )?))
}
pub fn post_link(post_id: &str) -> Result<String> {
    Ok(format!(
        "https://www.kurobbs.com/mc/post/{}?enter_source=2",
        normalize_announcement_id(post_id)?
    ))
}

/// Each page is sent separately because some adapters accept only one image.
/// The caller acknowledges a delivery only after every page has a receipt.
pub async fn page_messages(
    pages: Vec<Vec<u8>>,
    post_id: Option<&str>,
) -> Result<Vec<Vec<MessageSegment>>> {
    ensure!(
        !pages.is_empty() && pages.len() <= 32,
        "公告页数为空或超过上限"
    );
    ensure!(
        pages.iter().map(Vec::len).sum::<usize>() <= 32 * 1024 * 1024,
        "公告图片总大小超过上限"
    );
    let mut messages = Vec::with_capacity(pages.len());
    for page in pages {
        messages.push(vec![ImageSource::bytes(page).into_native_segment().await?]);
    }
    if let Some(id) = post_id {
        messages
            .last_mut()
            .expect("nonempty pages")
            .push(MessageSegment::text(post_link(id)?));
    }
    Ok(messages)
}

pub struct AnnouncementService {
    repository: WwRepository,
    source: Arc<dyn AnnouncementSource>,
    renderer: Arc<dyn AnnouncementRenderer>,
    config: Option<PluginConfigHandle>,
}

impl AnnouncementService {
    pub fn new(
        repository: WwRepository,
        source: Arc<dyn AnnouncementSource>,
        renderer: Arc<dyn AnnouncementRenderer>,
        config: Option<PluginConfigHandle>,
    ) -> Self {
        Self {
            repository,
            source,
            renderer,
            config,
        }
    }

    /// 公开公告查询不要求绑定或登录凭据。
    pub async fn query(&self, args: &str) -> Result<Vec<Vec<MessageSegment>>> {
        let id = parse_query(args)?;
        self.source.refresh_source().await;
        let key = self.source.current_key()?;
        let mut list = self.source.list(&key, false).await?;
        let messages = if let Some(id) = id {
            if !list.iter().any(|item| item.event_id == id) {
                list = self.source.list(&key, true).await?;
            }
            let item = list
                .iter()
                .find(|item| item.event_id == id)
                .ok_or_else(|| {
                    user_error(format!(
                        "当前公告列表没有编号 {id}，请先使用 ww公告 查看列表"
                    ))
                })?;
            let detail = self.source.detail(&key, &item.post_id).await?;
            page_messages(
                self.renderer.detail(&detail).await?,
                send_link(self.config.as_ref()).then_some(detail.post_id.as_str()),
            )
            .await?
        } else {
            page_messages(vec![self.renderer.list(&list).await?], None).await?
        };
        ensure!(self.source.current_key()? == key, "公告来源已改变，请重试");
        Ok(messages)
    }

    pub async fn subscribe(
        &self,
        native: &NativeOwner,
        target: &NativeNotificationTarget,
        is_group_admin: bool,
    ) -> Result<String> {
        user_ensure!(
            push_enabled(self.config.as_ref()),
            "全局公告推送已关闭；仍可使用 ww公告 查询。"
        );
        let owner = self.repository.resolve_owner(native).await?;
        self.source.refresh_source().await;
        let key = self.source.current_key()?;
        self.repository
            .enable_announcement_target(&owner, &key, target, is_group_admin, chrono::Utc::now())
            .await?;
        Ok("已订阅本群公告，新公告将在检查后推送；不补发订阅前的公告。".into())
    }

    pub async fn unsubscribe(
        &self,
        native: &NativeOwner,
        target: &NativeNotificationTarget,
        is_group_admin: bool,
    ) -> Result<String> {
        let owner = self.repository.resolve_owner(native).await?;
        self.repository
            .disable_announcement_target(&owner, target, is_group_admin, chrono::Utc::now())
            .await?;
        Ok("已取消本群公告订阅。".into())
    }

    pub async fn status(&self, target: &NativeNotificationTarget) -> Result<String> {
        let status = self.repository.announcement_target_status(target).await?;
        let enabled = status.is_some_and(|status| status.enabled);
        Ok(format!(
            "本群公告订阅：{}\n全局公告推送：{}\n检查间隔：{} 分钟",
            if enabled { "开启" } else { "关闭" },
            if push_enabled(self.config.as_ref()) {
                "开启"
            } else {
                "暂停"
            },
            ANNOUNCEMENT_POLL_MINUTES
        ))
    }
}
