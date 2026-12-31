//! 鸣潮插件在宿主统一订阅系统（`nuono_plugin_subscriptions`）上的主题常量与载荷定义。

use anyhow::Result;
use nuono_plugin::SubscriptionQuery;
use serde::{Deserialize, Serialize};

use super::WwRepository;
use crate::native_delivery::NativeNotificationTarget;

/// 鸣潮官方群公告推送主题（群级开关型）。
pub const TOPIC_ANNOUNCEMENT: &str = "announcement";
/// 鸣潮体力满溢提醒主题（个人按角色对象订阅）。
pub const TOPIC_STAMINA: &str = "stamina";
/// 鸣潮管理员私聊异常通知主题（个人私聊开关型）。
pub const TOPIC_MASTER: &str = "master";

/// 供角色级个人订阅（体力 / 自动签到）和管理员私聊通知复用的轻量扩展载荷。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct NativeTargetData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) native_target: Option<NativeNotificationTarget>,
}

/// 群公告订阅保存在宿主 `data_json` 中的来源对齐元数据。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct AnnouncementSubscriptionData {
    #[serde(default)]
    pub(super) source_key: String,
    #[serde(default)]
    pub(super) start_seq: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) native_target: Option<NativeNotificationTarget>,
}

/// 构造按角色隔离的稳定对象键（`{game_uid}@{server_id}`）。
pub(super) fn role_subject_key(game_uid: &str, server_id: &str) -> String {
    format!("{game_uid}@{server_id}")
}

impl WwRepository {
    /// 辅助：批量暂停指定用户某个角色（或全部角色）下某一主题的订阅。
    pub(super) async fn pause_user_subscriptions_for_subjects(
        &self,
        topic: &str,
        owner_user_id: i64,
        subjects: &[String],
        reason: &str,
    ) -> Result<()> {
        if !self.subscriptions.is_configured() || subjects.is_empty() {
            return Ok(());
        }
        let rows = self
            .subscriptions
            .list_all(SubscriptionQuery::for_topic(topic).owner_user_id(owner_user_id))
            .await?;
        for row in rows {
            if row.enabled && subjects.iter().any(|key| key == &row.subject_key) {
                let _ = self.subscriptions.pause(row.id, Some(reason)).await?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::NativeOwner;
    use chrono::Utc;
    use nuono_plugin::{
        RuntimeBotRoute,
        domain::{
            BotIdentity, ConversationRef, DeliveryTarget, IdentityKind, IdentityRef,
            IdentityScheme, Platform,
        },
    };
    use sha2::{Digest, Sha256};

    #[tokio::test]
    async fn announcement_enable_status_and_disable_persist_in_framework_subscriptions() {
        let host = nuono_storage::test_support::test_db(4).await;
        crate::database::register_test_storage(&host).await;
        let db = crate::database::compact_catalog::test_database(host.clone());
        let repo = WwRepository::new(db).with_subscriptions(
            nuono_plugin_test::sqlite_subscriptions(host.clone(), "wuwann"),
        );

        let route = RuntimeBotRoute::new("onebot", "ann-unit", "10086");
        let native = NativeOwner::new(
            route.clone(),
            IdentityRef::new(
                Platform::OneBot,
                IdentityKind::User,
                IdentityScheme::Native,
                "90001",
                None::<String>,
            )
            .unwrap(),
        )
        .unwrap();

        // 绑定为框架管理员以满足群公告配置权限检查。
        let user = host
            .create_user(nuono_storage::db::NewUser {
                username: "ann_unit_admin".into(),
                email: None,
                password: "ann-unit-password-123".into(),
                role: "admin".into(),
                status: "active".into(),
                email_verified: false,
            })
            .await
            .unwrap();
        let bot = BotIdentity::new(
            &route.instance_id,
            IdentityRef::new(
                Platform::OneBot,
                IdentityKind::Bot,
                IdentityScheme::Native,
                &route.bot_self_id,
                None::<String>,
            )
            .unwrap(),
            None,
        )
        .unwrap();
        let session = "ann-unit-session";
        let key = format!("auth_session_{:x}", Sha256::digest(session.as_bytes()));
        host.create_session_for_verified_user(&user, &key, Utc::now() + chrono::Duration::hours(1))
            .await
            .unwrap();
        let issued = host
            .begin_platform_binding(user.id, Some(bot.clone()), session, None)
            .await
            .unwrap();
        assert!(
            host.observe_platform_binding(
                issued.command.strip_prefix("nuono 绑定 ").unwrap(),
                &bot,
                native.identity(),
            )
            .await
            .unwrap()
        );
        let candidate = host
            .platform_binding(user.id, &issued.request.id, session)
            .await
            .unwrap();
        host.confirm_platform_binding_with_claim(
            user.id,
            &candidate.id,
            session,
            candidate.candidate.unwrap().revision.parse().unwrap(),
            candidate.data_claim_digest.as_deref(),
        )
        .await
        .unwrap();

        let (policy, _, _, _, _) = host
            .plugin_configuration_snapshot("wuwann", None)
            .await
            .unwrap();
        host.save_plugin_policy(
            user.id,
            "wuwann",
            nuono_storage::plugin_global_settings::PluginPolicyPatch {
                expected_revision: policy.revision,
                allow_group_overrides: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let owner = repo.resolve_owner(&native).await.unwrap();
        let group_target = NativeNotificationTarget {
            route,
            target: DeliveryTarget::conversation(
                ConversationRef::group(
                    IdentityRef::new(
                        Platform::OneBot,
                        IdentityKind::Group,
                        IdentityScheme::Native,
                        "88801",
                        None::<String>,
                    )
                    .unwrap(),
                )
                .unwrap(),
            )
            .unwrap(),
        };

        let now = Utc::now();
        let enabled = repo
            .enable_announcement_target(&owner, "official-test", &group_target, false, now)
            .await
            .unwrap();
        assert!(enabled.enabled);
        let queried = repo
            .announcement_target_status(&group_target)
            .await
            .unwrap()
            .unwrap();
        assert!(queried.enabled);

        assert!(
            repo.disable_announcement_target(&owner, &group_target, false, now)
                .await
                .unwrap()
        );
        assert!(
            repo.announcement_target_status(&group_target)
                .await
                .unwrap()
                .is_none()
        );

        host.shutdown().await.unwrap();
    }
}
