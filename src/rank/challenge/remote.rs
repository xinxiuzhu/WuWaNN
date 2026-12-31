//! Selection and merge of an authorized response page, without resolving its
//! third-party user identifiers to local owners.
use std::collections::BTreeSet;

use crate::{
    database::challenge_rank::{
        ChallengeAuthorizedCandidates, ChallengeRankRead, ChallengeRankSubmission,
    },
    integrations::public_content::challenge_rank::{
        RemoteMatrixRankData, RemoteMatrixRankRow, RemoteSlashRankData,
    },
};

pub(crate) enum RemoteChallengeData {
    Matrix(RemoteMatrixRankData),
    Endless(RemoteSlashRankData),
}

pub(crate) struct RemoteChallengeReport {
    pub data: RemoteChallengeData,
    pub requested_page: u8,
    pub self_uid: Option<String>,
}

pub(crate) enum MatrixListedRecord {
    Local {
        record: Box<ChallengeRankSubmission>,
        rank: usize,
        own: bool,
    },
    Remote {
        record: RemoteMatrixRankRow,
        rank: usize,
    },
}

pub(crate) struct MatrixSupplement {
    pub listed: Vec<MatrixListedRecord>,
    pub self_uid: Option<String>,
}

enum CandidateRow {
    Local {
        uid: String,
        server: String,
        owner: i64,
        score: u64,
        own: bool,
    },
    Remote {
        row: RemoteMatrixRankRow,
        score: i64,
        own: bool,
    },
}
impl CandidateRow {
    fn score(&self) -> i128 {
        match self {
            Self::Local { score, .. } => i128::from(*score),
            Self::Remote { score, .. } => i128::from(*score),
        }
    }
    fn own(&self) -> bool {
        match self {
            Self::Local { own, .. } | Self::Remote { own, .. } => *own,
        }
    }
}

/// Only local headers are read for the whole scope. The selected local records
/// are necessarily a subset of the DAO's top twenty plus its actor row.
pub(crate) fn merge_matrix(
    local: &ChallengeRankRead,
    candidates: &ChallengeAuthorizedCandidates,
    data: Option<RemoteMatrixRankData>,
    actor_key: i64,
) -> anyhow::Result<MatrixSupplement> {
    let self_uid = candidates
        .actor_default_binding
        .as_ref()
        .map(|b| b.game_uid.clone());
    let allowed = candidates
        .request_uids
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let mut local_uids = BTreeSet::new();
    let mut all = Vec::new();
    for entry in &candidates.entries {
        if let Some(stamp) = &entry.latest_submission {
            // Old default zeroes are stored history, not proof of a current
            // measured zero. Positive history still follows source local wins.
            if stamp.metadata_known || stamp.score > 0 {
                local_uids.insert(entry.game_uid.as_str());
            }
            if stamp.score > 0 {
                all.push(CandidateRow::Local {
                    uid: entry.game_uid.clone(),
                    server: entry.server_id.clone().unwrap_or_default(),
                    owner: stamp.owner_key,
                    score: stamp.score,
                    own: stamp.owner_key == actor_key && stamp.is_default,
                });
            }
        }
    }
    // Match the local DAO's score/UID/owner ordering. Stable sorting below
    // preserves local-first and source response order for equal remote scores.
    all.sort_by(|a, b| match (a, b) {
        (
            CandidateRow::Local {
                uid: au,
                owner: ao,
                score: av,
                ..
            },
            CandidateRow::Local {
                uid: bu,
                owner: bo,
                score: bv,
                ..
            },
        ) => bv.cmp(av).then_with(|| au.cmp(bu)).then_with(|| ao.cmp(bo)),
        _ => std::cmp::Ordering::Equal,
    });
    let mut remote_uids = BTreeSet::new();
    if let Some(data) = &data {
        for row in &data.rank_list {
            let Some(uid) = row.waves_id.as_deref().filter(|id| allowed.contains(id)) else {
                continue;
            };
            if local_uids.contains(uid) || !remote_uids.insert(uid.to_owned()) {
                continue;
            }
            if let Some(score) = row.total_score {
                all.push(CandidateRow::Remote {
                    row: row.clone(),
                    score,
                    own: self_uid.as_deref() == Some(uid),
                });
            }
        }
    }
    all.sort_by_key(|r| std::cmp::Reverse(r.score()));
    let own = all.iter().position(CandidateRow::own);
    let mut selected = (0..all.len().min(20)).collect::<BTreeSet<_>>();
    if let Some(index) = own {
        selected.insert(index);
    }
    let mut listed = Vec::new();
    let records = local
        .rows
        .iter()
        .chain(local.self_row.iter())
        .collect::<Vec<_>>();
    for (index, row) in all.into_iter().enumerate() {
        if !selected.contains(&index) {
            continue;
        }
        match row {
            CandidateRow::Local {
                uid,
                server,
                owner,
                own,
                ..
            } => {
                let record = records
                    .iter()
                    .find(|r| {
                        r.game_uid == uid
                            && r.server_id.as_deref().unwrap_or("") == server
                            && r.owner_key == owner
                    })
                    .ok_or_else(|| anyhow::anyhow!("本地矩阵明细与完整范围索引不一致"))?;
                listed.push(MatrixListedRecord::Local {
                    record: Box::new((**record).clone()),
                    rank: index + 1,
                    own,
                });
            }
            CandidateRow::Remote { row, .. } => listed.push(MatrixListedRecord::Remote {
                record: row,
                rank: index + 1,
            }),
        }
    }
    Ok(MatrixSupplement { listed, self_uid })
}
