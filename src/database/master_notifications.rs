//! 管理员私聊异常通知订阅（托管在宿主 `nuono_plugin_subscriptions`，`topic = 'master'`）。

use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use nuono_plugin::{
    CursorMatch, DeliveryFailurePolicy, Subscription, SubscriptionQuery, SubscriptionRequest,
    SubscriptionTargetKind,
};

use super::{
    WwRepository,
    subscriptions::{NativeTargetData, TOPIC_MASTER},
};
use crate::{
    identity::{NativeOwner, ResolvedOwner},
    native_delivery::{NativeNotificationTarget, same_subscription_target},
};

const MASTER_TOPIC_TITLE: &str = "鸣潮管理员异常通知";

pub(crate) fn validate_master_native(native: &NativeOwner) -> Result<()> {
    native.key()?;
    Ok(())
}

#[derive(Clone)]
pub(crate) struct MasterNotificationSubscription {
    pub owner: ResolvedOwner,
    pub subscription: Subscription,
    pub native_target: Option<NativeNotificationTarget>,
    id: i64,
    revision: i64,
}

impl WwRepository {
    pub(crate) async fn set_master_notification_target(
        &self,
        owner: &ResolvedOwner,
        target: &NativeNotificationTarget,
        enabled: bool,
        _now: DateTime<Utc>,
    ) -> Result<()> {
        target.validate_for_owner(owner)?;
        ensure!(target.is_private(), "主人异常通知需要在私聊中设置");
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        tx.require_administrator(&owner.access).await?;
        tx.commit().await?;

        let (sub_target, conversation) = target.to_subscription_target()?;
        if enabled {
            let mut request =
                SubscriptionRequest::for_user(TOPIC_MASTER, owner.storage_key(), sub_target)
                    .subject("", MASTER_TOPIC_TITLE)
                    .data(NativeTargetData {
                        native_target: Some(target.clone()),
                    })?;
            if let Some(conv) = conversation {
                request = request.conversation(conv);
            }
            self.subscriptions.subscribe(request).await?;
        } else {
            self.subscriptions
                .unsubscribe_user(TOPIC_MASTER, "", owner.storage_key(), &sub_target)
                .await?;
        }
        Ok(())
    }

    pub(crate) async fn master_notification_status(
        &self,
        owner: &ResolvedOwner,
        target: &NativeNotificationTarget,
    ) -> Result<bool> {
        self.ensure_owner_current(owner).await?;
        ensure!(
            self.db.is_administrator(&owner.access).await?,
            "抱歉，仅管理员可管理异常通知。"
        );
        let (sub_target, _) = target.to_subscription_target()?;
        let rows = self
            .subscriptions
            .list_all(SubscriptionQuery::for_topic(TOPIC_MASTER).owner_user_id(owner.storage_key()))
            .await?;
        Ok(rows
            .into_iter()
            .any(|row| row.enabled && same_subscription_target(&row.target, &sub_target)))
    }

    pub(crate) async fn master_notification_targets(
        &self,
    ) -> Result<Vec<MasterNotificationSubscription>> {
        let rows = self
            .subscriptions
            .deliverable_where(SubscriptionQuery::for_topic(TOPIC_MASTER).limit(65))
            .await?;
        ensure!(rows.len() <= 64, "主人异常通知目标数量超过预算");
        let mut result = Vec::new();
        for row in rows {
            if row.target.kind != SubscriptionTargetKind::Private {
                continue;
            }
            let Some(owner_user_id) = row.owner_user_id else {
                continue;
            };
            let Some(owner) = self.resolve_stored_owner(owner_user_id).await? else {
                continue;
            };
            if !self.db.is_administrator(&owner.access).await? {
                continue;
            }
            let payload = row.data_as::<NativeTargetData>().unwrap_or_default();
            if let Some(native) = payload.native_target.as_ref()
                && (!native.is_private() || native.validate_for_owner(&owner).is_err())
            {
                continue;
            }
            result.push(MasterNotificationSubscription {
                owner,
                id: row.id,
                revision: row.revision,
                subscription: row,
                native_target: payload.native_target,
            });
        }
        Ok(result)
    }

    pub(crate) async fn master_notification_is_current(
        &self,
        subscription: &MasterNotificationSubscription,
    ) -> Result<bool> {
        self.ensure_owner_current(&subscription.owner).await?;
        if !self.db.is_administrator(&subscription.owner.access).await? {
            return Ok(false);
        }
        if let Some(native) = subscription.native_target.as_ref() {
            native.validate_for_owner(&subscription.owner)?;
            ensure!(native.is_private(), "主人异常通知目标不是私聊");
        }
        let rows = self
            .subscriptions
            .deliverable_where(
                SubscriptionQuery::for_topic(TOPIC_MASTER)
                    .owner_user_id(subscription.owner.storage_key()),
            )
            .await?;
        Ok(rows
            .into_iter()
            .any(|row| row.id == subscription.id && row.revision == subscription.revision))
    }

    pub(crate) async fn mark_master_notification_delivered(
        &self,
        subscription: &MasterNotificationSubscription,
    ) -> Result<()> {
        let _ = self
            .subscriptions
            .mark_delivered(
                subscription.id,
                subscription.revision,
                CursorMatch::Any,
                None,
            )
            .await;
        Ok(())
    }

    pub(crate) async fn mark_master_notification_failed(
        &self,
        subscription: &MasterNotificationSubscription,
        error: &str,
    ) -> Result<()> {
        let _ = self
            .subscriptions
            .mark_failed(
                subscription.id,
                subscription.revision,
                error,
                DeliveryFailurePolicy::default_circuit_breaker(),
            )
            .await;
        Ok(())
    }
}
