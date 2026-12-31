use crate::charinfo::CharacterSummary;
use crate::integrations::kuro::{
    KuroHologramRecord, KuroMatrixRecord, KuroSlashRecord, KuroTowerRecord,
};
use std::collections::BTreeMap;

/// Current roleData from the same authenticated account/UID as the challenge.
/// This projection never reads panel caches or infers an identity from a name.
pub(crate) struct ChallengeRoleMetadata {
    by_id: BTreeMap<u32, Option<ChallengeRoleIdentity>>,
    by_icon: BTreeMap<String, Option<u32>>,
}

pub(crate) struct ChallengeRoleIdentity {
    pub id: u32,
    pub name: String,
    pub chain: Option<u8>,
}

impl ChallengeRoleMetadata {
    pub(crate) fn from_roster(roster: &[CharacterSummary]) -> Self {
        let mut by_id = BTreeMap::new();
        let mut by_icon = BTreeMap::new();
        for role in roster {
            if role.role_id == 0 {
                continue;
            }
            by_id
                .entry(role.role_id)
                .and_modify(|identity| *identity = None)
                .or_insert_with(|| {
                    Some(ChallengeRoleIdentity {
                        id: role.role_id,
                        name: role.role_name.clone(),
                        chain: role
                            .chain_unlock_num
                            .and_then(|chain| u8::try_from(chain).ok())
                            .filter(|chain| *chain <= 6),
                    })
                });
            if let Some(icon) = role
                .extra
                .get("roleIconUrl")
                .and_then(serde_json::Value::as_str)
                .filter(|icon| !icon.is_empty())
            {
                by_icon
                    .entry(icon.to_owned())
                    .and_modify(|id| {
                        if *id != Some(role.role_id) {
                            *id = None;
                        }
                    })
                    .or_insert(Some(role.role_id));
            }
        }
        Self { by_id, by_icon }
    }

    pub(crate) fn by_id(&self, id: Option<u32>) -> Option<&ChallengeRoleIdentity> {
        self.by_id.get(&id?).and_then(Option::as_ref)
    }

    /// The source matrix wire returns roleIcons. Only an exact, unique match
    /// to this operation's roleData can supply a real name and chain count.
    pub(crate) fn by_icon(&self, icon: &str) -> Option<&ChallengeRoleIdentity> {
        let id = self.by_icon.get(icon).copied().flatten()?;
        self.by_id(Some(id))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TowerRegion {
    Deep,
    Overload,
    Stable,
    Experiment,
}

impl TowerRegion {
    pub fn name(self) -> &'static str {
        match self {
            Self::Deep => "深境区",
            Self::Overload => "超载区",
            Self::Stable => "稳定区",
            Self::Experiment => "实验区",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlashFilter {
    Regeneration,
    Floor(u8),
}

impl SlashFilter {
    pub fn contains(self, id: u32) -> bool {
        match self {
            Self::Regeneration => (7..=12).contains(&id),
            Self::Floor(floor) => id == u32::from(floor),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChallengeQuery {
    Tower(TowerRegion),
    Hologram,
    Slash(SlashFilter),
    Matrix,
}

#[derive(Debug, Clone)]
pub(crate) enum ChallengeSnapshot {
    Tower {
        region: TowerRegion,
        record: KuroTowerRecord,
    },
    Hologram(KuroHologramRecord),
    Slash {
        filter: SlashFilter,
        record: KuroSlashRecord,
    },
    Matrix(KuroMatrixRecord),
}
