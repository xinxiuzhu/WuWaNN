//! User avatars are adapter-owned reads; this module only caches verified bytes and native identity.
use crate::database::{
    AvatarBlob, AvatarCacheRecord, AvatarCacheUpdate, AvatarClaimOutcome, AvatarIdentity,
    WwRepository,
};
use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use chrono::Utc;
use image::{ImageFormat, ImageReader, RgbaImage, imageops::FilterType};
use nuono_plugin::{
    Bot, CommandHandler, Event, MatchData, PluginAssets, PluginHttpClient, PluginTaskScope,
    UserAvatar, UserAvatarRequest,
    domain::{IdentityKind, IdentityRef, IdentityScheme, Platform},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::Cursor,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    sync::{Mutex as AsyncMutex, Semaphore, oneshot},
};

const MAX_BYTES: usize = 8 * 1024 * 1024;
const SIZE: u32 = 160;
pub type AvatarStoreHandle = Arc<Mutex<Option<Arc<AvatarStore>>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvatarState {
    Available,
    Stale,
    Refreshing,
    Absent,
    Unsupported,
    Failed,
    Busy,
}
impl AvatarState {
    /// 是否持有平台真实头像（含刷新中/过期保留的旧真实头像）；为 `false` 时由画布统一绘制轻量矢量首字圆标。
    pub fn has_real_image(self) -> bool {
        matches!(self, Self::Available | Self::Stale | Self::Refreshing)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Available => "用户头像",
            Self::Stale => "头像刷新失败，使用缓存",
            Self::Refreshing => "头像刷新中，使用缓存",
            Self::Absent => "用户未提供头像 · 默认首字图标",
            Self::Unsupported => "头像不可用 · 默认首字图标",
            Self::Failed => "头像加载失败 · 默认首字图标",
            Self::Busy => "头像正在刷新 · 默认首字图标",
        }
    }
}
#[derive(Clone, Debug)]
pub struct AvatarFrame {
    pub image: Option<Arc<RgbaImage>>,
    pub state: AvatarState,
}

impl AvatarFrame {
    /// 返回可用于画布贴图的真实平台头像；无真实头像时返回 `None`，由卡片统一绘制矢量首字圆标。
    pub fn real_image(&self) -> Option<&RgbaImage> {
        self.state
            .has_real_image()
            .then_some(self.image.as_deref())
            .flatten()
    }
}

pub struct AvatarStore {
    repository: WwRepository,
    assets: PluginAssets,
    tasks: Arc<PluginTaskScope>,
    http: PluginHttpClient,
    locks: Mutex<HashMap<String, Weak<AsyncMutex<()>>>>,
    concurrent: Semaphore,
}
impl AvatarStore {
    pub async fn new(
        repository: WwRepository,
        assets: PluginAssets,
        http: PluginHttpClient,
        tasks: Arc<PluginTaskScope>,
    ) -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            repository,
            assets,
            tasks,
            http,
            locks: Mutex::new(HashMap::new()),
            concurrent: Semaphore::new(4),
        }))
    }
    pub fn fallback(&self, state: AvatarState) -> AvatarFrame {
        AvatarFrame { image: None, state }
    }

    pub async fn for_event(
        self: &Arc<Self>,
        bot: &Bot,
        event: &Event<'_>,
        force: bool,
    ) -> Result<AvatarFrame> {
        let Some((subject, hint)) = avatar_subject(event)? else {
            return self.managed_fallback().await;
        };
        self.read(bot, subject, hint, force).await
    }

    /// 按已校验的原生用户身份读取头像（用于 `@他人` 代查卡片展示目标用户头像）。
    pub async fn for_native_owner(
        self: &Arc<Self>,
        bot: &Bot,
        owner: &crate::identity::NativeOwner,
        force: bool,
    ) -> Result<AvatarFrame> {
        if *owner.identity().kind() != IdentityKind::User {
            return self.managed_fallback().await;
        }
        let subject = AvatarIdentity {
            route: owner.route().clone(),
            identity: owner.identity().clone(),
        };
        self.read(bot, subject, None, force).await
    }
    async fn managed_fallback(self: &Arc<Self>) -> Result<AvatarFrame> {
        let (send, receive) = oneshot::channel();
        let fallback = self.fallback(AvatarState::Unsupported);
        ensure!(
            self.tasks.try_spawn("avatar-fallback", async move {
                let _ = send.send(fallback);
            }),
            "鸣潮插件已停用"
        );
        receive.await.map_err(|_| anyhow!("头像读取已停止"))
    }
    /// Reads only an explicit native user identity; callers cannot supply a chat URL as the target.
    pub async fn read(
        self: &Arc<Self>,
        bot: &Bot,
        subject: AvatarIdentity,
        hint: Option<String>,
        force: bool,
    ) -> Result<AvatarFrame> {
        let key = subject.key()?;
        let store = self.clone();
        let bot = bot.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(
            self.tasks.try_spawn("user-avatar", async move {
                let operation = async {
                    match tokio::time::timeout(
                        Duration::from_secs(27),
                        store.read_inner(&bot, &subject, hint, &key, force),
                    )
                    .await
                    {
                        Ok(Ok(frame)) => frame,
                        Ok(Err(_)) | Err(_) => {
                            // Errors may contain remote data. Never include the error, URL, or native ID in logs.
                            tracing::warn!("用户头像读取失败，使用默认头像");
                            store.fallback(AvatarState::Failed)
                        }
                    }
                };
                let frame =
                    tokio::select! { _ = send.closed() => return, frame = operation => frame };
                let _ = send.send(frame);
            }),
            "鸣潮插件已停用，头像读取未启动"
        );
        receive.await.map_err(|_| anyhow!("头像读取已停止"))
    }
    fn identity_lock(&self, key: &str) -> Result<Arc<AsyncMutex<()>>> {
        let mut locks = self.locks.lock().unwrap_or_else(|p| p.into_inner());
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(key).and_then(Weak::upgrade) {
            return Ok(lock);
        }
        ensure!(locks.len() < 128, "头像查询繁忙");
        let lock = Arc::new(AsyncMutex::new(()));
        locks.insert(key.into(), Arc::downgrade(&lock));
        Ok(lock)
    }
    async fn read_inner(
        &self,
        bot: &Bot,
        subject: &AvatarIdentity,
        hint: Option<String>,
        key: &str,
        force: bool,
    ) -> Result<AvatarFrame> {
        // Capture before waiting: overlapping forced refreshes also share the completed generation.
        let before = if force {
            self.repository
                .avatar_cache(subject)
                .await?
                .map(|row| row.revision)
        } else {
            None
        };
        let lock = self.identity_lock(key)?;
        let _lock = lock.lock().await;
        let latest = self.repository.avatar_cache(subject).await?;
        let force = force && latest.as_ref().map(|row| row.revision) == before;
        let hint_hash = hint
            .as_ref()
            .map(|hint| format!("{:x}", Sha256::digest(hint.as_bytes())));
        if let Some(row) = &latest {
            let cached = if row.blob.is_some() {
                self.cached_frame(row).await.ok()
            } else {
                None
            };
            if row.blob.is_some() && cached.is_none() {
                self.repository
                    .invalidate_avatar_blob(row, Utc::now())
                    .await?;
            } else if row.status != "pending"
                && row.source_hint_hash == hint_hash
                && ((!force && row.next_refresh_at > Utc::now())
                    || (force && Utc::now() < row.updated_at + chrono::Duration::seconds(30)))
            {
                // Hot cache hits do not acquire a database write transaction.
                return Ok(cached.unwrap_or_else(|| self.default_for_row(row)));
            }
        }
        let outcome = self
            .repository
            .claim_avatar(subject, hint_hash.as_deref(), force, Utc::now())
            .await?;
        let claim = match outcome {
            AvatarClaimOutcome::Cached(row) => return self.frame_or_default(&row).await,
            AvatarClaimOutcome::Busy(row) => {
                return Ok(self
                    .cached_frame(&row)
                    .await
                    .unwrap_or_else(|_| self.fallback(AvatarState::Busy)));
            }
            AvatarClaimOutcome::Claimed(row) => row,
        };
        let operation = async {
            let _permit = self.concurrent.acquire().await?;
            let request = UserAvatarRequest {
                identity: subject.identity.clone(),
                size: 256,
                max_bytes: MAX_BYTES,
                source_hint: hint,
            };
            match bot
                .read_user_avatar(&subject.route, &request, &self.http)
                .await?
            {
                UserAvatar::Available { image, version } => {
                    let bytes = image.bytes;
                    let (frame, png) = self
                        .tasks
                        .render("avatar-decode", move || prepare_avatar(&bytes))
                        .await?;
                    let blob = AvatarBlob {
                        sha256: format!("{:x}", Sha256::digest(&png)),
                        bytes: i64::try_from(png.len())?,
                        width: i64::from(frame.width()),
                        height: i64::from(frame.height()),
                    };
                    self.install(&blob, &png).await?;
                    Ok::<_, anyhow::Error>(AvatarCacheUpdate::Available { blob, version })
                }
                UserAvatar::Absent => Ok(AvatarCacheUpdate::Absent),
                UserAvatar::Unsupported | _ => Ok(AvatarCacheUpdate::Unsupported),
            }
        };
        let update = match tokio::time::timeout(Duration::from_secs(22), operation).await {
            Ok(Ok(update)) => update,
            Ok(Err(_)) | Err(_) => AvatarCacheUpdate::Failed,
        };
        self.repository
            .finish_avatar(&claim, update, Utc::now())
            .await?;
        // Read back after the CAS. A newer worker's generation is authoritative, even if ours lost.
        let current = self
            .repository
            .avatar_cache(subject)
            .await?
            .ok_or_else(|| anyhow!("头像索引不存在"))?;
        self.frame_or_default(&current).await
    }
    async fn frame_or_default(&self, row: &AvatarCacheRecord) -> Result<AvatarFrame> {
        if row.blob.is_some()
            && let Ok(frame) = self.cached_frame(row).await
        {
            return Ok(frame);
        }
        Ok(self.default_for_row(row))
    }
    fn default_for_row(&self, row: &AvatarCacheRecord) -> AvatarFrame {
        self.fallback(match row.status.as_str() {
            "absent" => AvatarState::Absent,
            "unsupported" => AvatarState::Unsupported,
            "pending" => AvatarState::Busy,
            _ => AvatarState::Failed,
        })
    }
    async fn cached_frame(&self, row: &AvatarCacheRecord) -> Result<AvatarFrame> {
        let blob = row.blob.as_ref().ok_or_else(|| anyhow!("没有头像缓存"))?;
        let name = format!("avatars/{}.png", blob.sha256);
        let path = self.assets.path(&name)?;
        let bytes = self.read_file(&path).await?;
        ensure!(
            i64::try_from(bytes.len())? == blob.bytes
                && format!("{:x}", Sha256::digest(&bytes)) == blob.sha256,
            "头像文件校验失败"
        );
        let expected = (u32::try_from(blob.width)?, u32::try_from(blob.height)?);
        let image = self
            .tasks
            .render("avatar-cached-decode", move || {
                let image = decode_avatar(&bytes)?;
                ensure!(image.dimensions() == expected, "头像缓存尺寸不符");
                Ok(Arc::new(image))
            })
            .await?;
        Ok(AvatarFrame {
            image: Some(image),
            state: match row.status.as_str() {
                "available" => AvatarState::Available,
                "pending" => AvatarState::Refreshing,
                _ => AvatarState::Stale,
            },
        })
    }
    async fn regular_path(&self, path: &std::path::Path) -> Result<()> {
        let root = tokio::fs::canonicalize(self.assets.root()).await?;
        ensure!(
            tokio::fs::symlink_metadata(path)
                .await?
                .file_type()
                .is_file()
                && tokio::fs::canonicalize(path).await?.starts_with(root),
            "头像缓存必须位于受管素材目录内"
        );
        Ok(())
    }
    /// Bound the actual read as well as metadata: replacement/growth cannot allocate an unbounded buffer.
    async fn read_file(&self, path: &std::path::Path) -> Result<Vec<u8>> {
        self.regular_path(path).await?;
        ensure!(
            tokio::fs::metadata(path).await?.len() <= MAX_BYTES as u64,
            "头像缓存文件超过大小上限"
        );
        let mut file = tokio::fs::File::open(path).await?;
        let before = file.metadata().await?;
        ensure!(
            before.is_file() && before.len() <= MAX_BYTES as u64,
            "头像缓存文件超过大小上限"
        );
        let mut bytes = Vec::with_capacity(usize::try_from(before.len())?);
        (&mut file)
            .take((MAX_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .await?;
        ensure!(bytes.len() <= MAX_BYTES, "头像缓存读取期间超过大小上限");
        let after = file.metadata().await?;
        ensure!(
            before.len() == bytes.len() as u64
                && after.len() == before.len()
                && after.modified().ok() == before.modified().ok(),
            "头像缓存读取期间发生变化"
        );
        self.regular_path(path).await?;
        Ok(bytes)
    }

    async fn install(&self, blob: &AvatarBlob, bytes: &[u8]) -> Result<()> {
        blob.validate()?;
        let name = format!("avatars/{}.png", blob.sha256);
        let path = self.assets.path(&name)?;
        if let Ok(metadata) = tokio::fs::symlink_metadata(&path).await {
            ensure!(metadata.file_type().is_file(), "头像缓存目标不是普通文件");
            self.regular_path(&path).await?;
            if self
                .read_file(&path)
                .await
                .is_ok_and(|existing| existing == bytes)
            {
                return Ok(());
            }
            self.assets.replace(&name, bytes).await?;
        } else {
            // Refuse an existing symlink parent before any write.
            let parent = path.parent().expect("avatar path has parent");
            if let Ok(metadata) = tokio::fs::symlink_metadata(parent).await {
                ensure!(metadata.file_type().is_dir(), "头像目录不是普通目录");
            }
            self.assets.install(&name, bytes).await?;
        }
        self.regular_path(&path).await?;
        ensure!(self.read_file(&path).await? == bytes, "头像安装内容不一致");
        Ok(())
    }
}

fn decode_avatar(bytes: &[u8]) -> Result<RgbaImage> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_BYTES,
        "头像大小超过限制"
    );
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    ensure!(
        matches!(
            reader.format(),
            Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif)
        ),
        "头像格式不支持"
    );
    let dimensions = reader.into_dimensions()?;
    ensure!(
        (1..=2048).contains(&dimensions.0) && (1..=2048).contains(&dimensions.1),
        "头像尺寸超过限制"
    );
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader.decode()?.to_rgba8())
}
fn prepare_avatar(bytes: &[u8]) -> Result<(RgbaImage, Vec<u8>)> {
    let decoded = decode_avatar(bytes)?;
    let image = image::DynamicImage::ImageRgba8(decoded)
        .resize_to_fill(SIZE, SIZE, FilterType::Lanczos3)
        .to_rgba8();
    let png = crate::graphics::encode_png(image.clone())?;
    Ok((image, png))
}

/// Sender only, never the message's mention or a URL in its text.
pub fn avatar_subject(event: &Event<'_>) -> Result<Option<(AvatarIdentity, Option<String>)>> {
    let Some(route) = event.route() else {
        return Ok(None);
    };
    let identity = if let Some(domain) = event.domain_event() {
        ensure!(
            domain.bot.instance_id.as_str() == route.instance_id
                && domain.bot.account_id.value().as_str() == route.bot_self_id,
            "头像事件与机器人实例不一致"
        );
        let Some(actor) = domain.actor.clone() else {
            return Ok(None);
        };
        // Share the event/actor/instance consistency checks without changing existing avatar keys.
        crate::identity::NativeOwner::from_event(event)?;
        ensure!(
            *actor.kind() == IdentityKind::User,
            "头像事件发送者不是用户"
        );
        if let Some(user_id) = event.user_id_str() {
            ensure!(
                user_id == actor.value().as_str(),
                "头像事件发送者身份不一致"
            );
        }
        actor
    } else {
        let Some(user_id) = event.user_id_str() else {
            return Ok(None);
        };
        let (platform, scheme) = match route.platform.to_ascii_lowercase().as_str() {
            "onebot" | "onebot v11" => (Platform::OneBot, IdentityScheme::Numeric),
            "telegram" => (Platform::Telegram, IdentityScheme::Numeric),
            "discord" => (Platform::Discord, IdentityScheme::Snowflake),
            // The bot's route alone cannot prove the native app namespace of legacy events.
            _ => return Ok(None),
        };
        ensure!(
            user_id.parse::<u64>().is_ok_and(|id| id > 0),
            "头像原生用户编号无效"
        );
        IdentityRef::new(
            platform,
            IdentityKind::User,
            scheme,
            user_id,
            None::<String>,
        )?
    };
    let hint = event
        .sender()
        .and_then(|sender| sender.get("avatar"))
        .and_then(Value::as_str)
        .or_else(|| {
            event
                .domain_event()
                .and_then(|domain| domain.raw.pointer("/author/avatar"))
                .and_then(Value::as_str)
        })
        .filter(|hint| {
            hint.len() <= 4096
                && !hint.chars().any(char::is_control)
                && (hint.starts_with("https://") || hint.starts_with("http://"))
        })
        .map(str::to_owned);
    Ok(Some((AvatarIdentity { route, identity }, hint)))
}

pub struct RefreshAvatarCommand {
    store: AvatarStoreHandle,
}
impl RefreshAvatarCommand {
    pub fn new(store: AvatarStoreHandle) -> Self {
        Self { store }
    }
}
#[async_trait]
impl CommandHandler for RefreshAvatarCommand {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        if !data.args.trim().is_empty() {
            bot.send("用法：ww刷新头像（仅刷新本人头像，无需参数）")
                .await?;
            return Ok(());
        }
        let store = self.store.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let Some(store) = store else {
            bot.send("鸣潮头像服务尚未初始化").await?;
            return Ok(());
        };
        match store.for_event(bot, event, true).await {
            Ok(frame) => {
                bot.send(match frame.state {
                    AvatarState::Available => "本人头像已就绪；30 秒内重复刷新复用刚取得的头像",
                    AvatarState::Stale => "刷新未成功，已保留本人上次头像",
                    _ => frame.state.label(),
                })
                .await?
            }
            Err(_) => bot.send("头像读取已停止，请稍后重试").await?,
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuono_plugin::domain::{BotIdentity, DomainEvent, DomainEventKind};
    use serde_json::json;
    #[test]
    fn full_decode_rejects_large_or_invalid_files_and_normalizes_first_gif_frame() {
        assert!(prepare_avatar(b"\x89PNG\r\n\x1a\nnot-an-image").is_err());
        assert!(prepare_avatar(&vec![0; MAX_BYTES + 1]).is_err());
        let large = crate::graphics::encode_png(RgbaImage::from_pixel(
            2049,
            1,
            image::Rgba([1, 2, 3, 255]),
        ))
        .unwrap();
        assert!(prepare_avatar(&large).is_err());
        let color = image::Rgba([220, 15, 35, 255]);
        let mut gif = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
            encoder
                .encode_frames([
                    image::Frame::new(RgbaImage::from_pixel(12, 9, color)),
                    image::Frame::new(RgbaImage::from_pixel(12, 9, image::Rgba([1, 200, 4, 255]))),
                ])
                .unwrap();
        }
        let (first, png) = prepare_avatar(&gif).unwrap();
        assert_eq!(first.dimensions(), (160, 160));
        assert_eq!(*first.get_pixel(80, 80), color);
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    }
    #[test]
    fn sender_identity_ignores_mentions_and_message_urls_without_inventing_app_namespace() {
        let raw = json!({"route":{"platform":"discord","instance_id":"one","bot_self_id":"456"},"user_id":"18446744073709551615","at":"42","message":[{"type":"at","data":{"qq":"42"}}],"raw_message":"https://untrusted.invalid/avatar.png"});
        let (subject, hint) = avatar_subject(&Event::new(&raw)).unwrap().unwrap();
        assert_eq!(subject.identity.value().as_str(), "18446744073709551615");
        assert!(hint.is_none());
        for platform in ["qq", "qq_official", "feishu"] {
            let mut raw = raw.clone();
            raw["route"]["platform"] = json!(platform);
            assert!(avatar_subject(&Event::new(&raw)).unwrap().is_none());
        }
        let raw = json!({"route":{"platform":"qq","instance_id":"one","bot_self_id":"appid"},"user_id":"native-member","sender":{"avatar":"https://event.invalid/avatar.png"},"at":"different-user"});
        let actor = IdentityRef::new(
            Platform::QqOfficial,
            IdentityKind::User,
            IdentityScheme::OpenId,
            "native-member",
            Some("appid/groups/exact-group"),
        )
        .unwrap();
        let bot = BotIdentity::new(
            "one",
            IdentityRef::new(
                Platform::QqOfficial,
                IdentityKind::Bot,
                IdentityScheme::AppId,
                "appid",
                None::<String>,
            )
            .unwrap(),
            None,
        )
        .unwrap();
        let domain = DomainEvent::new(
            "event",
            Utc::now(),
            Utc::now(),
            bot,
            Some(actor.clone()),
            None,
            DomainEventKind::Meta {
                event_type: "fixture".into(),
                sub_type: None,
            },
            Value::Null,
        )
        .unwrap();
        let (subject, hint) = avatar_subject(&Event::with_domain(&raw, Some(&domain)))
            .unwrap()
            .unwrap();
        assert_eq!(subject.identity, actor);
        assert_eq!(hint.as_deref(), Some("https://event.invalid/avatar.png"));
        let mut other = raw;
        other["route"]["instance_id"] = json!("another");
        assert!(avatar_subject(&Event::with_domain(&other, Some(&domain))).is_err());
    }
}
