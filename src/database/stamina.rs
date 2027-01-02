//! 鸣潮体力提醒偏好与调度任务持久化；投递目标统一托管在宿主 `nuono_plugin_subscriptions`（`topic = 'stamina'`）。

use anyhow::{Result, ensure};
use chrono::{DateTime, Duration, Utc};
use nuono_plugin::{
    CursorMatch, DeliveryFailurePolicy, Subscription, SubscriptionQuery, SubscriptionRequest,
};
use nuono_plugin_orm::{
    DatabaseOrmExt, TransactionOrmExt,
    sea_orm::{
        ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
        sea_query::{Expr, ExprTrait},
    },
};

use super::{
    BoundAccount, WwRepository,
    aggregate_bindings::{bindings, bindings as jobs, bindings as prefs},
    subscriptions::{NativeTargetData, TOPIC_STAMINA, role_subject_key},
};
use crate::{
    identity::ResolvedOwner,
    native_delivery::{NativeNotificationTarget, same_subscription_target},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserPreferences {
    pub owner_user_id: i64,
    pub binding_id: i64,
    pub server_id: String,
    pub game_uid: String,
    pub stamina_threshold: i64,
    pub stamina_repeat_minutes: i64,
    pub timezone: String,
    pub stamina_background_id: Option<i64>,
    pub presentation_revision: i64,
}
impl From<prefs::Model> for UserPreferences {
    fn from(row: prefs::Model) -> Self {
        Self {
            owner_user_id: row.owner_user_id,
            binding_id: row.id,
            server_id: row.server_id,
            game_uid: row.game_uid,
            stamina_threshold: row.stamina_threshold,
            stamina_repeat_minutes: row.stamina_repeat_minutes,
            timezone: row.timezone,
            stamina_background_id: row.stamina_background_id,
            presentation_revision: row.presentation_revision,
        }
    }
}

#[derive(Clone, Debug)]
pub struct StaminaJob {
    pub preferences: UserPreferences,
    pub revision: i64,
    pub next_check_at: DateTime<Utc>,
    pub last_energy: Option<i64>,
    pub episode_key: Option<String>,
}

impl StaminaJob {
    fn from_row(row: jobs::Model) -> Result<Self> {
        let next_check_at = row
            .stamina_next_check_at
            .ok_or_else(|| anyhow::anyhow!("体力任务尚未安排"))?;
        Ok(Self {
            revision: row.stamina_revision,
            next_check_at: super::storage_scalars::application_time(next_check_at),
            last_energy: row.stamina_last_energy,
            episode_key: row.stamina_episode_key.clone(),
            preferences: row.into(),
        })
    }
}

#[derive(Clone, Debug)]
pub struct StaminaTarget {
    pub id: i64,
    pub subscription: Subscription,
    pub native_target: Option<NativeNotificationTarget>,
    pub revision: i64,
    pub last_episode_key: Option<String>,
    pub notified_at: Option<DateTime<Utc>>,
}

impl StaminaTarget {
    /// 判断该目标是否为私聊会话。
    pub fn is_private(&self) -> bool {
        self.subscription.target.kind == nuono_plugin::SubscriptionTargetKind::Private
    }
}

fn job_filter(binding_id: i64) -> Condition {
    Condition::all().add(jobs::Column::Id.eq(binding_id))
}

impl WwRepository {
    async fn ensure_job_binding_on(
        db: &impl nuono_plugin_orm::sea_orm::ConnectionTrait,
        owner: &ResolvedOwner,
        job: &StaminaJob,
    ) -> Result<()> {
        ensure!(
            bindings::Entity::find_by_id(job.preferences.binding_id)
                .filter(bindings::Column::OwnerUserId.eq(owner.storage_key()))
                .filter(bindings::Column::IsBound.eq(true))
                .filter(bindings::Column::ServerId.eq(&job.preferences.server_id))
                .filter(bindings::Column::GameUid.eq(&job.preferences.game_uid))
                .one(db)
                .await?
                .is_some(),
            "体力任务的绑定已变化"
        );
        Ok(())
    }

    async fn job_still_current(&self, job: &StaminaJob) -> Result<bool> {
        Ok(jobs::Entity::find()
            .filter(job_filter(job.preferences.binding_id))
            .filter(jobs::Column::StaminaRevision.eq(job.revision))
            .filter(jobs::Column::StaminaEnabled.eq(true))
            .filter(jobs::Column::IsBound.eq(true))
            .one(&self.db.orm())
            .await?
            .is_some())
    }

    /// 检查当前精确会话是否已开启指定 UID 的体力推送。
    pub async fn stamina_target_enabled(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        target: &NativeNotificationTarget,
    ) -> Result<bool> {
        self.ensure_owner_current(owner).await?;
        target.validate_for_owner(owner)?;
        let binding = Self::resolve_binding_on(&self.db.orm(), owner.storage_key(), uid, None)
            .await?
            .ok_or_else(|| anyhow::anyhow!("鸣潮 UID 尚未绑定"))?;
        let subject_key = role_subject_key(&binding.game_uid, &binding.server_id);
        let (sub_target, _) = target.to_subscription_target()?;
        let rows = self
            .subscriptions
            .list_all(
                SubscriptionQuery::for_topic(TOPIC_STAMINA)
                    .owner_user_id(owner.storage_key())
                    .subject_key(&subject_key),
            )
            .await?;
        Ok(rows
            .into_iter()
            .any(|row| row.enabled && same_subscription_target(&row.target, &sub_target)))
    }

    pub async fn user_preferences(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
    ) -> Result<UserPreferences> {
        self.ensure_owner_current(owner).await?;
        Ok(
            Self::resolve_binding_on(&self.db.orm(), owner.storage_key(), uid, None)
                .await?
                .ok_or_else(|| anyhow::anyhow!("鸣潮 UID 尚未绑定"))?
                .into(),
        )
    }

    /// 局部更新时区或背景角色设置，保留现有体力阈值和提醒状态。
    pub async fn set_presentation_preferences(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        timezone: Option<&str>,
        background: Option<Option<i64>>,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let timezone = timezone
            .map(crate::stamina::presentation::validate_timezone)
            .transpose()?;
        ensure!(timezone.is_some() || background.is_some(), "未指定用户设置");
        if let Some(Some(id)) = background {
            ensure!(
                id > 0
                    && crate::catalog::Catalog::bundled()?
                        .entry("characters", &id.to_string())
                        .is_some(),
                "未找到背景角色"
            );
        }
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        let owner = owner.storage_key();
        let binding_id = Self::resolve_binding_on(&tx.orm(), owner, uid, None)
            .await?
            .ok_or_else(|| anyhow::anyhow!("鸣潮 UID 尚未绑定"))?
            .id;
        Self::prepare_stamina_change(&tx.orm(), binding_id, now, false).await?;
        let mut update = prefs::Entity::update_many().col_expr(
            prefs::Column::PresentationRevision,
            Expr::col(prefs::Column::PresentationRevision).add(1),
        );
        if let Some(value) = timezone {
            update = update.col_expr(prefs::Column::Timezone, Expr::value(value));
        }
        if let Some(value) = background {
            update = update.col_expr(prefs::Column::StaminaBackgroundId, Expr::value(value));
        }
        update
            .filter(prefs::Column::Id.eq(binding_id))
            .exec(&tx.orm())
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// 仅在所有者、默认角色、凭据与展示版本号均未变化时发布漂泊者形态背景。
    pub async fn set_traveler_background(
        &self,
        owner: &ResolvedOwner,
        expected: &BoundAccount,
        presentation_revision: i64,
        id: u32,
        now: DateTime<Utc>,
    ) -> Result<()> {
        ensure!(
            expected.verified
                && expected.binding.is_default
                && expected.binding.owner_user_id == owner.storage_key()
                && expected.account.owner_user_id == owner.storage_key(),
            "漂泊者背景查询的账号归属不匹配"
        );
        ensure!(
            crate::catalog::Catalog::bundled()?.is_traveler(id)
                || crate::artwork::traveler_pool_label(id).is_some(),
            "未找到漂泊者形态"
        );
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        let binding_id = Self::require_binding_on(&tx.orm(), &expected.binding)
            .await?
            .id;
        ensure!(
            bindings::Entity::update_many()
                .col_expr(
                    bindings::Column::IsDefault,
                    Expr::col(bindings::Column::IsDefault)
                )
                .filter(bindings::Column::Id.eq(binding_id))
                .filter(bindings::Column::IsDefault.eq(true))
                .filter(bindings::Column::KuroAccountId.eq(&expected.account.kuro_account_id))
                .filter(bindings::Column::Verified.eq(true))
                .exec(&tx.orm())
                .await?
                .rows_affected
                == 1,
            "默认鸣潮 UID、区服或登录账号已改变，原背景保留，请重新设置"
        );
        Self::prepare_stamina_change(&tx.orm(), binding_id, now, false).await?;
        let changed = prefs::Entity::update_many()
            .col_expr(
                prefs::Column::StaminaBackgroundId,
                Expr::value(i64::from(id)),
            )
            .col_expr(
                prefs::Column::PresentationRevision,
                Expr::col(prefs::Column::PresentationRevision).add(1),
            )
            .filter(prefs::Column::Id.eq(binding_id))
            .filter(prefs::Column::PresentationRevision.eq(presentation_revision))
            .exec(&tx.orm())
            .await?;
        ensure!(
            changed.rows_affected == 1,
            "背景设置已改变，保留新的设置，请重新查询漂泊者形态"
        );
        tx.commit().await?;
        Ok(())
    }

    pub(super) async fn prepare_stamina_change(
        tx: &impl nuono_plugin_orm::sea_orm::ConnectionTrait,
        binding_id: i64,
        now: DateTime<Utc>,
        reset: bool,
    ) -> Result<()> {
        let mut update = jobs::Entity::update_many()
            .col_expr(
                jobs::Column::StaminaRevision,
                Expr::col(jobs::Column::StaminaRevision).add(1),
            )
            .col_expr(
                jobs::Column::StaminaNextCheckAt,
                Expr::value(crate::database::storage_scalars::store_time(now)),
            );
        if reset {
            update = update
                .col_expr(
                    jobs::Column::StaminaLastEnergy,
                    Expr::value(Option::<i64>::None),
                )
                .col_expr(
                    jobs::Column::StaminaEpisodeKey,
                    Expr::value(Option::<String>::None),
                );
        }
        ensure!(
            update
                .filter(job_filter(binding_id))
                .exec(tx)
                .await?
                .rows_affected
                == 1,
            "鸣潮绑定已变化"
        );
        Ok(())
    }

    pub async fn set_stamina_preferences(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        threshold: Option<i64>,
        repeat_minutes: Option<i64>,
        now: DateTime<Utc>,
    ) -> Result<()> {
        ensure!(
            threshold.is_none_or(|n| (0..=240).contains(&n)),
            "体力阈值必须在 0–240 之间"
        );
        ensure!(
            repeat_minutes.is_none_or(|n| (0..=1440).contains(&n)),
            "催命间隔必须在 0–1440 分钟之间，0 为关闭"
        );
        ensure!(
            threshold.is_some() || repeat_minutes.is_some(),
            "未指定用户设置"
        );
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        let owner = owner.storage_key();
        let binding_id = Self::resolve_binding_on(&tx.orm(), owner, uid, None)
            .await?
            .ok_or_else(|| anyhow::anyhow!("鸣潮 UID 尚未绑定"))?
            .id;
        Self::prepare_stamina_change(&tx.orm(), binding_id, now, threshold.is_some()).await?;
        let mut update = prefs::Entity::update_many();
        if let Some(n) = threshold {
            update = update.col_expr(prefs::Column::StaminaThreshold, Expr::value(n));
        }
        if let Some(n) = repeat_minutes {
            update = update.col_expr(prefs::Column::StaminaRepeatMinutes, Expr::value(n));
        }
        update
            .filter(prefs::Column::Id.eq(binding_id))
            .exec(&tx.orm())
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn set_stamina_target(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        target: &NativeNotificationTarget,
        enabled: bool,
        now: DateTime<Utc>,
    ) -> Result<()> {
        target.validate_for_owner(owner)?;
        self.ensure_owner_current(owner).await?;

        let binding = Self::resolve_binding_on(&self.db.orm(), owner.storage_key(), uid, None)
            .await?
            .ok_or_else(|| anyhow::anyhow!("鸣潮 UID 尚未绑定"))?;
        let subject_key = role_subject_key(&binding.game_uid, &binding.server_id);
        let (sub_target, conversation) = target.to_subscription_target()?;

        if enabled {
            let mut request =
                SubscriptionRequest::for_user(TOPIC_STAMINA, owner.storage_key(), sub_target)
                    .subject(&subject_key, format!("UID {}", binding.game_uid))
                    .data(NativeTargetData {
                        native_target: Some(target.clone()),
                    })?;
            if let Some(conv) = conversation {
                request = request.conversation(conv);
            }
            self.subscriptions.subscribe(request).await?;
        } else {
            self.subscriptions
                .unsubscribe_user(
                    TOPIC_STAMINA,
                    &subject_key,
                    owner.storage_key(),
                    &sub_target,
                )
                .await?;
        }

        let active = self
            .subscriptions
            .list_all(
                SubscriptionQuery::for_topic(TOPIC_STAMINA)
                    .owner_user_id(owner.storage_key())
                    .subject_key(&subject_key),
            )
            .await?
            .into_iter()
            .any(|row| row.enabled);

        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        Self::prepare_stamina_change(&tx.orm(), binding.id, now, false).await?;
        jobs::Entity::update_many()
            .col_expr(jobs::Column::StaminaEnabled, Expr::value(active))
            .filter(job_filter(binding.id))
            .exec(&tx.orm())
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn stamina_job(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
    ) -> Result<Option<StaminaJob>> {
        self.ensure_owner_current(owner).await?;
        let owner = owner.storage_key();
        let binding_id = Self::resolve_binding_on(&self.db.orm(), owner, uid, None)
            .await?
            .ok_or_else(|| anyhow::anyhow!("鸣潮 UID 尚未绑定"))?
            .id;
        jobs::Entity::find()
            .filter(jobs::Column::StaminaNextCheckAt.is_not_null())
            .filter(job_filter(binding_id))
            .one(&self.db.orm())
            .await?
            .map(StaminaJob::from_row)
            .transpose()
    }

    pub async fn due_stamina_jobs(
        &self,
        now: DateTime<Utc>,
        after: Option<&StaminaJob>,
        limit: u64,
    ) -> Result<Vec<StaminaJob>> {
        let mut query = jobs::Entity::find()
            .filter(
                jobs::Column::StaminaNextCheckAt
                    .lte(crate::database::storage_scalars::store_time(now)),
            )
            .filter(jobs::Column::StaminaEnabled.eq(true))
            .filter(jobs::Column::IsBound.eq(true));
        if let Some(cursor) = after {
            query = query.filter(
                Condition::any()
                    .add(
                        jobs::Column::StaminaNextCheckAt
                            .gt(super::storage_scalars::store_time(cursor.next_check_at)),
                    )
                    .add(
                        Condition::all()
                            .add(
                                jobs::Column::StaminaNextCheckAt
                                    .eq(super::storage_scalars::store_time(cursor.next_check_at)),
                            )
                            .add(jobs::Column::Id.gt(cursor.preferences.binding_id)),
                    ),
            );
        }
        query
            .order_by_asc(jobs::Column::StaminaNextCheckAt)
            .order_by_asc(jobs::Column::Id)
            .limit(limit.clamp(1, 100))
            .all(&self.db.orm())
            .await?
            .into_iter()
            .map(StaminaJob::from_row)
            .collect()
    }

    /// 短租约防进程崩溃卡死；CAS 防止并发巡检同时领取同一角色任务。
    pub async fn claim_stamina_job(
        &self,
        owner: &ResolvedOwner,
        job: &StaminaJob,
        now: DateTime<Utc>,
    ) -> Result<Option<StaminaJob>> {
        ensure!(
            job.preferences.owner_user_id == owner.storage_key(),
            "体力任务所有者不匹配"
        );
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        Self::ensure_job_binding_on(&tx.orm(), owner, job).await?;
        let next = now + Duration::minutes(2);
        let changed = jobs::Entity::update_many()
            .col_expr(
                jobs::Column::StaminaRevision,
                Expr::col(jobs::Column::StaminaRevision).add(1),
            )
            .col_expr(
                jobs::Column::StaminaNextCheckAt,
                Expr::value(crate::database::storage_scalars::store_time(next)),
            )
            .filter(job_filter(job.preferences.binding_id))
            .filter(jobs::Column::StaminaRevision.eq(job.revision))
            .filter(
                jobs::Column::StaminaNextCheckAt
                    .lte(crate::database::storage_scalars::store_time(now)),
            )
            .filter(jobs::Column::StaminaEnabled.eq(true))
            .filter(jobs::Column::IsBound.eq(true))
            .exec(&tx.orm())
            .await?;
        tx.commit().await?;
        Ok((changed.rows_affected == 1).then(|| StaminaJob {
            revision: job.revision + 1,
            next_check_at: next,
            ..job.clone()
        }))
    }

    pub async fn save_stamina_observation(
        &self,
        owner: &ResolvedOwner,
        job: &StaminaJob,
        energy: i64,
        episode: Option<&str>,
        next: DateTime<Utc>,
    ) -> Result<bool> {
        ensure!(
            job.preferences.owner_user_id == owner.storage_key(),
            "体力任务所有者不匹配"
        );
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        Self::ensure_job_binding_on(&tx.orm(), owner, job).await?;
        let changed = jobs::Entity::update_many()
            .col_expr(jobs::Column::StaminaLastEnergy, Expr::value(energy))
            .col_expr(jobs::Column::StaminaEpisodeKey, Expr::value(episode))
            .col_expr(
                jobs::Column::StaminaNextCheckAt,
                Expr::value(crate::database::storage_scalars::store_time(next)),
            )
            .filter(job_filter(job.preferences.binding_id))
            .filter(jobs::Column::StaminaRevision.eq(job.revision))
            .exec(&tx.orm())
            .await?
            .rows_affected
            == 1;
        tx.commit().await?;
        Ok(changed)
    }

    fn to_stamina_target(
        &self,
        owner: &ResolvedOwner,
        row: Subscription,
    ) -> Result<Option<StaminaTarget>> {
        let payload = row.data_as::<NativeTargetData>().unwrap_or_default();
        if let Some(native) = payload.native_target.as_ref()
            && native.validate_for_owner(owner).is_err()
        {
            return Ok(None);
        }
        let notified_at = row
            .last_delivered_at_ms
            .and_then(DateTime::from_timestamp_millis);
        Ok(Some(StaminaTarget {
            id: row.id,
            revision: row.revision,
            last_episode_key: row.delivery_cursor.clone(),
            notified_at,
            subscription: row,
            native_target: payload.native_target,
        }))
    }

    pub async fn stamina_targets(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        after: i64,
        limit: u64,
    ) -> Result<Vec<StaminaTarget>> {
        self.ensure_owner_current(owner).await?;
        let binding = Self::resolve_binding_on(&self.db.orm(), owner.storage_key(), uid, None)
            .await?
            .ok_or_else(|| anyhow::anyhow!("鸣潮 UID 尚未绑定"))?;
        let subject_key = role_subject_key(&binding.game_uid, &binding.server_id);
        let rows = self
            .subscriptions
            .deliverable_where(
                SubscriptionQuery::for_topic(TOPIC_STAMINA)
                    .owner_user_id(owner.storage_key())
                    .subject_key(&subject_key)
                    .after_id(after)
                    .limit(limit.clamp(1, 100)),
            )
            .await?;
        let mut output = Vec::with_capacity(rows.len());
        for row in rows {
            if let Some(target) = self.to_stamina_target(owner, row)? {
                output.push(target);
            }
        }
        Ok(output)
    }

    pub async fn stamina_target_is_current(
        &self,
        owner: &ResolvedOwner,
        job: &StaminaJob,
        target: &StaminaTarget,
    ) -> Result<bool> {
        ensure!(
            job.preferences.owner_user_id == owner.storage_key(),
            "体力任务所有者不匹配"
        );
        self.ensure_owner_current(owner).await?;
        Self::ensure_job_binding_on(&self.db.orm(), owner, job).await?;
        if !self.job_still_current(job).await? {
            return Ok(false);
        }
        if let Some(native) = target.native_target.as_ref() {
            native.validate_for_owner(owner)?;
        }
        let subject_key = role_subject_key(&job.preferences.game_uid, &job.preferences.server_id);
        let rows = self
            .subscriptions
            .deliverable_where(
                SubscriptionQuery::for_topic(TOPIC_STAMINA)
                    .owner_user_id(owner.storage_key())
                    .subject_key(&subject_key),
            )
            .await?;
        Ok(rows
            .into_iter()
            .any(|row| row.id == target.id && row.revision == target.revision))
    }

    /// 仅在当前配置与版本完全一致时确认体力通知送达，推进宿主游标与最近投递时间。
    pub async fn mark_stamina_sent(
        &self,
        owner: &ResolvedOwner,
        job: &StaminaJob,
        target: &StaminaTarget,
        episode: &str,
        _now: DateTime<Utc>,
    ) -> Result<bool> {
        ensure!(
            job.preferences.owner_user_id == owner.storage_key(),
            "体力任务所有者不匹配"
        );
        Self::ensure_job_binding_on(&self.db.orm(), owner, job).await?;
        if !self.job_still_current(job).await? {
            return Ok(false);
        }
        Ok(self
            .subscriptions
            .mark_delivered(target.id, target.revision, CursorMatch::Any, Some(episode))
            .await?)
    }

    /// 记录一次体力通知发送失败并触发宿主失败熔断策略。
    pub async fn mark_stamina_failed(&self, target: &StaminaTarget, error: &str) -> Result<()> {
        let _ = self
            .subscriptions
            .mark_failed(
                target.id,
                target.revision,
                error,
                DeliveryFailurePolicy::default_circuit_breaker(),
            )
            .await?;
        Ok(())
    }

    /// 当 `kurohead` 反馈 `PluginServiceError::Unauthorized`（用户主动退登或 220 确认回收）时，
    /// 自动暂停对应鸣潮角色绑定的体力巡检调度及宿主订阅，避免空转报错。
    pub async fn pause_stamina_for_binding(
        &self,
        binding_id: i64,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let binding = bindings::Entity::find_by_id(binding_id)
            .one(&self.db.orm())
            .await?;
        let changed = jobs::Entity::update_many()
            .col_expr(jobs::Column::StaminaEnabled, Expr::value(false))
            .col_expr(
                jobs::Column::StaminaNextCheckAt,
                Expr::value(Option::<super::storage_scalars::UtcMillis>::None),
            )
            .col_expr(
                jobs::Column::StaminaRevision,
                Expr::col(jobs::Column::StaminaRevision).add(1),
            )
            .col_expr(
                jobs::Column::UpdatedAt,
                Expr::value(super::storage_scalars::store_time(now)),
            )
            .filter(job_filter(binding_id))
            .filter(jobs::Column::StaminaEnabled.eq(true))
            .exec(&self.db.orm())
            .await?;
        if let Some(row) = binding {
            let subject = role_subject_key(&row.game_uid, &row.server_id);
            let _ = self
                .pause_user_subscriptions_for_subjects(
                    TOPIC_STAMINA,
                    row.owner_user_id,
                    &[subject],
                    "库街区登录已过期，请重新发送 ww登录",
                )
                .await;
        }
        Ok(changed.rows_affected > 0)
    }

    /// 按 `(owner_user_id, kuro_account_id)` 批量暂停同一外部库洛账号下全部角色的体力巡检及宿主订阅。
    pub async fn pause_stamina_for_kuro_account(
        &self,
        owner_user_id: i64,
        kuro_account_id: &str,
        now: DateTime<Utc>,
    ) -> Result<u64> {
        let subjects: Vec<String> = bindings::Entity::find()
            .select_only()
            .columns([bindings::Column::GameUid, bindings::Column::ServerId])
            .filter(bindings::Column::OwnerUserId.eq(owner_user_id))
            .filter(bindings::Column::KuroAccountId.eq(kuro_account_id))
            .into_tuple::<(String, String)>()
            .all(&self.db.orm())
            .await?
            .into_iter()
            .map(|(uid, server)| role_subject_key(&uid, &server))
            .collect();
        let changed = jobs::Entity::update_many()
            .col_expr(jobs::Column::StaminaEnabled, Expr::value(false))
            .col_expr(
                jobs::Column::StaminaNextCheckAt,
                Expr::value(Option::<super::storage_scalars::UtcMillis>::None),
            )
            .col_expr(
                jobs::Column::StaminaRevision,
                Expr::col(jobs::Column::StaminaRevision).add(1),
            )
            .col_expr(
                jobs::Column::UpdatedAt,
                Expr::value(super::storage_scalars::store_time(now)),
            )
            .filter(jobs::Column::OwnerUserId.eq(owner_user_id))
            .filter(jobs::Column::KuroAccountId.eq(kuro_account_id))
            .filter(jobs::Column::StaminaEnabled.eq(true))
            .exec(&self.db.orm())
            .await?;
        let _ = self
            .pause_user_subscriptions_for_subjects(
                TOPIC_STAMINA,
                owner_user_id,
                &subjects,
                "库街区登录已过期，请重新发送 ww登录",
            )
            .await;
        Ok(changed.rows_affected)
    }
}
