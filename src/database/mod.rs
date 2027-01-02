mod accounts;
pub(crate) mod action_state;
pub(crate) mod aggregate_announcements;
pub(crate) mod aggregate_artworks;
pub(crate) mod aggregate_bindings;
pub(crate) mod aggregate_gacha;
pub(crate) mod aggregate_group_members;
pub(crate) mod aggregate_rankings;
mod announcements;
mod artwork;
mod avatars;
mod binding_accounts;
mod bindings;
pub(crate) mod challenge_rank;
mod character_aliases;
pub(crate) mod character_rank;
pub(crate) mod compact_catalog;
mod current_migrations;
pub(crate) mod echoes;
mod gacha;
pub(crate) mod gacha_rank;
pub(crate) mod group_hold;
mod groups;
pub(crate) mod identity_participant;
pub(crate) mod local_challenge;
pub(crate) mod master_notifications;
mod owners;
pub(crate) mod panels;
mod privacy;
mod scoring_config;
mod stamina;
pub(crate) mod storage_scalars;
mod subscriptions;
pub(crate) mod training;

use nuono_plugin::{Database, Subscriptions};

pub use accounts::Account;
pub use announcements::{
    AnnouncementDelivery, AnnouncementDetailState, AnnouncementFeedClaim, AnnouncementItem,
    AnnouncementTargetStatus,
};
pub use artwork::{ArtworkBlob, ArtworkKind, SharedArtwork};
pub use avatars::{
    AvatarBlob, AvatarCacheRecord, AvatarCacheUpdate, AvatarClaimOutcome, AvatarIdentity,
};
pub use binding_accounts::{BoundAccount, RoleSyncMode};
pub use bindings::Binding;
pub use challenge_rank::{
    ChallengeProvenance, ChallengeRankBuff, ChallengeRankInput, ChallengeRankKind,
    ChallengeRankPeriod, ChallengeRankProof, ChallengeRankRead, ChallengeRankRole,
    ChallengeRankSaveOutcome, ChallengeRankScope, ChallengeRankSelection, ChallengeRankSubmission,
    ChallengeRankTeam, ChallengeStoredInput,
};
pub use character_aliases::{AliasDeleteOutcome, AliasSnapshot, CharacterAlias};
pub use current_migrations::{migrations, migrations_for_backends};
pub use gacha::{
    GachaEditDelta, GachaImportOutcome, GachaImportPlan, GachaMutationOutcome, GachaOwner,
    GachaPage, GachaRecord, GachaSnapshot, GachaSnapshotBudget, GachaSourceAlias,
    prepare_gacha_import,
};
pub(crate) use groups::group_conversation;
pub use groups::{GroupMember, GroupPolicy};

pub use local_challenge::{
    LocalChallengeKind, LocalChallengePayload, LocalChallengeRecord,
};
pub use panels::{
    CharacterSnapshot, ImportedPanelsReport, PanelDataSource, PanelIdentity, PanelRefresh,
    RosterEntry, RosterPage, SaveSnapshotOutcome,
};
pub use privacy::{AtDelegateMode, CONFIG_AT_DELEGATE_MODE, PeerLookupPreference};
pub use stamina::{StaminaJob, StaminaTarget, UserPreferences};
pub use subscriptions::{TOPIC_ANNOUNCEMENT, TOPIC_MASTER, TOPIC_STAMINA};
pub use training::{
    TrainingProvenance, TrainingRankProof, TrainingRankRead, TrainingRankScope, TrainingRoleScore,
    TrainingSaveMode, TrainingSaveOutcome, TrainingStoredRole, TrainingSubmission,
    TrainingSubmissionInput,
};

#[derive(Clone)]
pub struct WwRepository {
    pub(super) db: Database,
    pub(super) subscriptions: Subscriptions,
}

impl WwRepository {
    pub fn new(db: Database) -> Self {
        Self {
            db,
            subscriptions: Subscriptions::default(),
        }
    }

    pub(crate) fn db(&self) -> &Database {
        &self.db
    }

    /// 绑定宿主统一订阅句柄（生产运行期由 `ctx.subscriptions()` 注入，测试可注入真实 SQLite 端口）。
    #[must_use]
    pub fn with_subscriptions(mut self, subscriptions: Subscriptions) -> Self {
        self.subscriptions = subscriptions;
        self
    }

    pub fn subscriptions(&self) -> &Subscriptions {
        &self.subscriptions
    }
}

#[cfg(test)]
mod aggregate_contract_tests;
#[cfg(test)]
mod aggregate_portable_tests;

#[cfg(test)]
pub(crate) async fn register_test_storage(host: &nuono_storage::Database) {
    use nuono_plugin::Plugin;
    let desc = crate::WuWaNNPlugin.describe();
    host.sync_plugin(&desc.id, &desc.version, &serde_json::json!({}))
        .await
        .expect("register the actual installed plugin identity");
    host.register_plugin_storage(
        &desc.id,
        &desc.version,
        &desc.effective_storage_declaration().unwrap(),
    )
    .await
    .expect("register the actual plugin storage declaration");
    nuono_app::account_merge::register_account_merge_participant(
        &desc.id,
        nuono_host_ext::account_merge_from_descriptor(&desc)
            .expect("the actual plugin declares account data merges"),
    )
    .expect("register the actual account merge participant");
}
