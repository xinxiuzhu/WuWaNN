//! Cached avatar metadata and refresh leases use framework managed state.
use super::{WwRepository, action_state::collection};
use anyhow::{Result, ensure};
use chrono::{DateTime, Duration, Utc};
use nuono_plugin::{RuntimeBotRoute, domain::IdentityRef};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvatarIdentity {
    pub route: RuntimeBotRoute,
    pub identity: IdentityRef,
}
impl AvatarIdentity {
    pub fn key(&self) -> Result<String> {
        ensure!(
            !self.route.platform.trim().is_empty()
                && !self.route.instance_id.trim().is_empty()
                && !self.route.bot_self_id.trim().is_empty(),
            "头像缺少精确机器人身份"
        );
        // Deserialize to apply the SDK's native identity validation even to manually built values.
        let _: IdentityRef =
            serde_json::from_value(crate::database::storage_scalars::application_json(
                serde_json::to_value(&self.identity)?,
            ))?;
        ensure!(
            *self.identity.kind() == nuono_plugin::domain::IdentityKind::User,
            "头像目标必须是用户"
        );
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&("avatar-v1-256", self))?)
        ))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvatarBlob {
    pub sha256: String,
    pub bytes: i64,
    pub width: i64,
    pub height: i64,
}
impl AvatarBlob {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            digest(&self.sha256)
                && (1..=8 * 1024 * 1024).contains(&self.bytes)
                && (1..=2048).contains(&self.width)
                && (1..=2048).contains(&self.height),
            "头像图片元数据无效"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AvatarCacheRecord {
    pub identity_key: String,
    pub cache_generation: String,
    pub subject: AvatarIdentity,
    pub revision: i64,
    pub lease_until: Option<DateTime<Utc>>,
    pub next_refresh_at: DateTime<Utc>,
    pub status: String,
    pub blob: Option<AvatarBlob>,
    pub version: Option<String>,
    pub source_hint_hash: Option<String>,
    pub updated_at: DateTime<Utc>,
}
#[derive(Clone, Debug)]
pub enum AvatarClaimOutcome {
    Claimed(AvatarCacheRecord),
    Cached(AvatarCacheRecord),
    Busy(AvatarCacheRecord),
}
#[derive(Clone, Debug)]
pub enum AvatarCacheUpdate {
    Available {
        blob: AvatarBlob,
        version: Option<String>,
    },
    Absent,
    Unsupported,
    Failed,
}
fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
impl WwRepository {
    pub async fn avatar_cache(
        &self,
        subject: &AvatarIdentity,
    ) -> Result<Option<AvatarCacheRecord>> {
        let Some(record) = self
            .db
            .state_record(&collection("avatars")?, &subject.key()?)
            .await?
        else {
            return Ok(None);
        };
        let mut cached: AvatarCacheRecord = serde_json::from_value(record.value)?;
        ensure!(cached.subject == *subject, "头像身份缓存不匹配");
        if let Some(blob) = &cached.blob {
            blob.validate()?;
        }
        cached.cache_generation = record.generation;
        Ok(Some(cached))
    }
    pub async fn claim_avatar(
        &self,
        subject: &AvatarIdentity,
        hint_hash: Option<&str>,
        force: bool,
        now: DateTime<Utc>,
    ) -> Result<AvatarClaimOutcome> {
        ensure!(hint_hash.is_none_or(digest), "头像来源摘要无效");
        let key = subject.key()?;
        let collection = collection("avatars")?;
        for _ in 0..4 {
            let existing = self.db.state_record(&collection, &key).await?;
            let mut cached = match &existing {
                Some(record) => {
                    let mut value: AvatarCacheRecord =
                        serde_json::from_value(record.value.clone())?;
                    value.cache_generation = record.generation.clone();
                    value
                }
                None => AvatarCacheRecord {
                    identity_key: key.clone(),
                    cache_generation: String::new(),
                    subject: subject.clone(),
                    revision: 0,
                    lease_until: None,
                    next_refresh_at: now,
                    status: "pending".into(),
                    blob: None,
                    version: None,
                    source_hint_hash: None,
                    updated_at: now,
                },
            };
            ensure!(cached.subject == *subject, "头像身份缓存不匹配");
            if cached.lease_until.is_some_and(|until| until > now) {
                return Ok(AvatarClaimOutcome::Busy(cached));
            }
            if cached.status != "pending"
                && cached.source_hint_hash.as_deref() == hint_hash
                && (cached.next_refresh_at > now && !force
                    || force && now < cached.updated_at + Duration::seconds(30))
            {
                return Ok(AvatarClaimOutcome::Cached(cached));
            }
            cached.revision = cached
                .revision
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("头像修订号溢出"))?;
            cached.lease_until = Some(now + Duration::seconds(30));
            cached.status = "pending".into();
            cached.source_hint_hash = hint_hash.map(str::to_owned);
            cached.updated_at = now;
            let value = serde_json::to_value(&cached)?;
            let changed = match existing {
                Some(record) => {
                    self.db
                        .state_compare_exchange(&collection, &key, &record.stamp(), 1, value, None)
                        .await?
                }
                None => {
                    self.db
                        .state_create(&collection, &key, 1, value, None)
                        .await?
                }
            };
            if let Some(record) = changed {
                cached.cache_generation = record.generation;
                return Ok(AvatarClaimOutcome::Claimed(cached));
            }
        }
        anyhow::bail!("头像缓存正在更新，请重试")
    }
    pub async fn invalidate_avatar_blob(
        &self,
        row: &AvatarCacheRecord,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let collection = collection("avatars")?;
        let Some(record) = self.db.state_record(&collection, &row.identity_key).await? else {
            return Ok(false);
        };
        let mut current: AvatarCacheRecord = serde_json::from_value(record.value.clone())?;
        if current.revision != row.revision
            || record.generation != row.cache_generation
            || current.lease_until.is_some_and(|until| until > now)
        {
            return Ok(false);
        }
        current.revision = current
            .revision
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("头像修订号溢出"))?;
        current.status = "pending".into();
        current.next_refresh_at = now;
        Ok(self
            .db
            .state_compare_exchange(
                &collection,
                &row.identity_key,
                &record.stamp(),
                1,
                serde_json::to_value(current)?,
                None,
            )
            .await?
            .is_some())
    }
    pub async fn finish_avatar(
        &self,
        claim: &AvatarCacheRecord,
        update: AvatarCacheUpdate,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        ensure!(
            claim.identity_key == claim.subject.key()?,
            "头像领取身份不匹配"
        );
        let collection = collection("avatars")?;
        let Some(record) = self
            .db
            .state_record(&collection, &claim.identity_key)
            .await?
        else {
            return Ok(false);
        };
        let mut current: AvatarCacheRecord = serde_json::from_value(record.value.clone())?;
        if current.revision != claim.revision
            || record.generation != claim.cache_generation
            || current.lease_until.is_none_or(|until| until <= now)
        {
            return Ok(false);
        }
        let (status, ttl) = match update {
            AvatarCacheUpdate::Available { blob, version } => {
                blob.validate()?;
                ensure!(
                    version
                        .as_ref()
                        .is_none_or(|v| v.len() <= 512 && !v.contains('\0')),
                    "头像版本无效"
                );
                current.blob = Some(blob);
                current.version = version;
                ("available", 600)
            }
            AvatarCacheUpdate::Absent => {
                current.blob = None;
                current.version = None;
                ("absent", 30)
            }
            AvatarCacheUpdate::Unsupported => {
                current.blob = None;
                current.version = None;
                ("unsupported", 30)
            }
            AvatarCacheUpdate::Failed => ("failed", 30),
        };
        current.revision = current
            .revision
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("头像修订号溢出"))?;
        current.lease_until = None;
        current.next_refresh_at = now + Duration::seconds(ttl);
        current.status = status.into();
        current.updated_at = now;
        Ok(self
            .db
            .state_compare_exchange(
                &collection,
                &claim.identity_key,
                &record.stamp(),
                1,
                serde_json::to_value(current)?,
                None,
            )
            .await?
            .is_some())
    }
}
