//! Complete challenge submissions and relationship-scoped public ranks.
use super::{
    Account, Binding, WwRepository,
    aggregate_bindings::bindings,
    aggregate_group_members::entity as memberships,
    aggregate_rankings::{self as rankings, entity as headers},
    groups::require_group_owner,
    storage_scalars::{store_json, store_time},
};
use crate::{identity::ResolvedOwner, native_delivery::NativeNotificationTarget};
use anyhow::{Result, anyhow, ensure};
use chrono::{DateTime, Utc};
use nuono_plugin::RuntimeBotRoute;
use nuono_plugin_orm::{
    DatabaseOrmExt, TransactionOrmExt,
    sea_orm::{
        ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QuerySelect,
    },
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
const MAX_HEADERS: usize = 16_384;
const MAX_TEAMS: usize = 512;
const MAX_ROLES: usize = 2048;
const MAX_BUFFS: usize = 2048;
const MAX_CONTENT_BYTES: usize = 4 * 1024 * 1024;
const MAX_BOARD_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChallengeRankKind {
    Endless,
    Matrix,
}
impl ChallengeRankKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Endless => "endless",
            Self::Matrix => "matrix",
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ChallengeRankPeriod {
    Current,
    Previous,
    Explicit(String),
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChallengeRankSelection {
    pub kind: ChallengeRankKind,
    pub period: ChallengeRankPeriod,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChallengeRankBuff {
    pub id: Option<u32>,
    pub quality: Option<u32>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub icon_url: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChallengeRankRole {
    pub role_id: Option<u32>,
    pub level: Option<u32>,
    pub chain: Option<u32>,
    pub icon_url: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChallengeRankTeam {
    #[serde(with = "rankings::optional_u64_string")]
    pub score: Option<u64>,
    pub buffs: Option<Vec<ChallengeRankBuff>>,
    pub roles: Option<Vec<ChallengeRankRole>>,
    /// Independent source icon slots, even when a typed role list also exists.
    pub role_icons: Option<Vec<String>>,
    pub boss_count: Option<u32>,
    pub pass_boss: Option<u32>,
    pub round: Option<u32>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChallengeRankInput {
    pub kind: ChallengeRankKind,
    pub period: String,
    pub region: u32,
    pub difficulty: Option<u32>,
    pub name: Option<String>,
    #[serde(with = "rankings::u64_string")]
    pub score: u64,
    pub rank_level: Option<String>,
    pub source_end_time: Option<i64>,
    pub observed_at: DateTime<Utc>,
    pub team_count: Option<u32>,
    pub highest_team_index: Option<usize>,
    #[serde(with = "rankings::optional_u64_string")]
    pub highest_team_score: Option<u64>,
    pub teams: Vec<Option<ChallengeRankTeam>>,
    /// None proves absence; it never bypasses the compare-and-swap check.
    pub expected_revision: Option<i64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChallengeProvenance {
    CurrentKuro,
    /// 游戏内截图识别录入的本地成绩（仅参与本群与本机 Bot 排行，不上报全服总榜）。
    ScreenshotImport,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ChallengeStoredInput {
    pub kind: ChallengeRankKind,
    pub period: String,
    pub region: u32,
    pub difficulty: Option<u32>,
    pub name: Option<String>,
    #[serde(with = "rankings::u64_string")]
    pub score: u64,
    pub rank_level: Option<String>,
    pub source_end_time: Option<i64>,
    pub observed_at: Option<DateTime<Utc>>,
    pub team_count: Option<u32>,
    pub highest_team_index: Option<usize>,
    #[serde(with = "rankings::optional_u64_string")]
    pub highest_team_score: Option<u64>,
    pub teams: Vec<Option<ChallengeRankTeam>>,
    pub expected_revision: Option<i64>,
}
impl From<ChallengeRankInput> for ChallengeStoredInput {
    fn from(v: ChallengeRankInput) -> Self {
        Self {
            kind: v.kind,
            period: v.period,
            region: v.region,
            difficulty: v.difficulty,
            name: v.name,
            score: v.score,
            rank_level: v.rank_level,
            source_end_time: v.source_end_time,
            observed_at: Some(v.observed_at),
            team_count: v.team_count,
            highest_team_index: v.highest_team_index,
            highest_team_score: v.highest_team_score,
            teams: v.teams,
            expected_revision: v.expected_revision,
        }
    }
}
impl ChallengeStoredInput {
    fn current_input(&self) -> Result<ChallengeRankInput> {
        Ok(ChallengeRankInput {
            kind: self.kind,
            period: self.period.clone(),
            region: self.region,
            difficulty: self.difficulty,
            name: self.name.clone(),
            score: self.score,
            rank_level: self.rank_level.clone(),
            source_end_time: self.source_end_time,
            observed_at: self
                .observed_at
                .ok_or_else(|| anyhow!("当前挑战观察时间缺失"))?,
            team_count: self.team_count,
            highest_team_index: self.highest_team_index,
            highest_team_score: self.highest_team_score,
            teams: self.teams.clone(),
            expected_revision: self.expected_revision,
        })
    }
}
#[derive(Clone, Debug)]
pub struct ChallengeRankSubmission {
    pub owner_key: i64,
    pub owner_user_id: i64,
    pub game_uid: String,
    pub server_id: Option<String>,
    pub revision: i64,
    pub submitted_at: Option<DateTime<Utc>>,
    pub input: ChallengeStoredInput,
    pub metadata_known: bool,
    pub provenance: ChallengeProvenance,
    pub rank: Option<usize>,
    pub avatar_subject: Option<super::AvatarIdentity>,
}
#[derive(Clone, Debug)]
pub enum ChallengeRankSaveOutcome {
    Saved(ChallengeRankSubmission),
    KeptExisting(Option<ChallengeRankSubmission>),
}
#[derive(Clone, Debug, Serialize)]
pub enum ChallengeRankScope {
    Group(Box<NativeNotificationTarget>),
    Bot(RuntimeBotRoute),
}
impl ChallengeRankScope {
    fn route(&self) -> &RuntimeBotRoute {
        match self {
            Self::Group(t) => &t.route,
            Self::Bot(r) => r,
        }
    }
}
#[derive(Clone, Debug)]
pub struct ChallengeRankProof {
    scope: ChallengeRankScope,
    selection: ChallengeRankSelection,
    requires_login: bool,
    digest: String,
}
pub struct ChallengeRankRead {
    pub rows: Vec<ChallengeRankSubmission>,
    pub self_row: Option<ChallengeRankSubmission>,
    pub selected_period: Option<String>,
    pub periods: Vec<String>,
    pub candidate_count: usize,
    pub submission_count: usize,
    pub duplicate_uid_count: usize,
    pub proof: ChallengeRankProof,
}
/// Scalar authority for a local record. No team payload or credential is read.
#[derive(Clone, Debug)]
pub struct ChallengeSubmissionStamp {
    pub owner_key: i64,
    pub revision: i64,
    pub submitted_at: Option<DateTime<Utc>>,
    pub score: u64,
    pub is_default: bool,
    pub metadata_known: bool,
}
#[derive(Clone, Debug)]
pub struct ChallengeAuthorizedCandidate {
    pub game_uid: String,
    pub server_id: Option<String>,
    /// Latest explicit submission among authorized native owners of this UID/server.
    pub latest_submission: Option<ChallengeSubmissionStamp>,
}
#[derive(Clone, Debug)]
pub struct ChallengeAuthorizedCandidateProof {
    scope: ChallengeRankScope,
    selection: ChallengeRankSelection,
    requires_login: bool,
    digest: String,
}
#[derive(Clone, Debug)]
pub struct ChallengeAuthorizedCandidates {
    /// Includes bindings without any submission, and explicitly submitted zeroes.
    pub entries: Vec<ChallengeAuthorizedCandidate>,
    /// The old remote protocol has no server field; ambiguous UIDs are excluded.
    pub request_uids: Vec<String>,
    pub ambiguous_uids: Vec<String>,
    /// A current local zero must not be replaced with an older remote positive.
    pub local_zero_uids: Vec<String>,
    pub selected_period: Option<String>,
    pub duplicate_uid_count: usize,
    pub actor_default_binding: Option<Binding>,
    pub proof: ChallengeAuthorizedCandidateProof,
}
pub(super) fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}
pub(super) fn validate_period(kind: ChallengeRankKind, period: &str) -> Result<()> {
    ensure!(period.len() <= 64, "挑战期次过长");
    match kind {
        ChallengeRankKind::Endless => ensure!(
            period
                .parse::<i64>()
                .is_ok_and(|v| v > 0 && v.to_string() == period),
            "海墟期次必须是已确认的结束小时"
        ),
        ChallengeRankKind::Matrix => {
            let parts: Vec<_> = period.split('.').collect();
            ensure!(
                parts.len() == 2
                    && parts.iter().all(|p| p
                        .parse::<u32>()
                        .is_ok_and(|v| v <= 999 && v.to_string() == *p)),
                "矩阵期次必须是已确认的游戏版本"
            );
        }
    }
    Ok(())
}
fn bounded_text(value: &Option<String>, limit: usize) -> bool {
    value.as_ref().is_none_or(|v| {
        v.len() <= limit
            && !v
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    })
}
fn validate_input(input: &ChallengeRankInput) -> Result<()> {
    validate_period(input.kind, &input.period)?;
    ensure!(
        input.region
            == match input.kind {
                ChallengeRankKind::Endless => 12,
                ChallengeRankKind::Matrix => 1,
            },
        "本地挑战榜仅保存原无尽第12层与奇点扩张模式"
    );
    ensure!(
        bounded_text(&input.name, 1024)
            && bounded_text(&input.rank_level, 128)
            && input.teams.len() <= MAX_TEAMS,
        "挑战总分、名称或队伍数量超出完整范围"
    );
    ensure!(
        input.expected_revision.is_none_or(|v| v > 0),
        "挑战提交版本无效"
    );
    if input.kind == ChallengeRankKind::Endless {
        let remaining = input
            .source_end_time
            .ok_or_else(|| anyhow!("海墟期次剩余时间未返回"))?;
        let end = input
            .observed_at
            .timestamp_millis()
            .checked_add(remaining)
            .ok_or_else(|| anyhow!("海墟期次结束时间超出可靠范围"))?;
        ensure!(
            input.period == end.div_euclid(3_600_000).to_string(),
            "海墟期次与实际观察时间、剩余毫秒不一致"
        );
    }
    let mut role_count = 0usize;
    let mut buff_count = 0usize;
    let mut icon_count = 0usize;
    for team in input.teams.iter().flatten() {
        if let Some(buffs) = &team.buffs {
            buff_count = buff_count.saturating_add(buffs.len());
            ensure!(buff_count <= MAX_BUFFS, "挑战增益超过完整预算，不截断");
            for buff in buffs {
                ensure!(
                    bounded_text(&buff.name, 1024)
                        && bounded_text(&buff.description, 16 * 1024)
                        && bounded_text(&buff.icon_url, 8192),
                    "挑战增益文本无效"
                );
            }
        }
        if let Some(children) = &team.roles {
            role_count = role_count.saturating_add(children.len());
            ensure!(role_count <= MAX_ROLES, "挑战角色超过完整预算，不截断");
            for role in children {
                ensure!(bounded_text(&role.icon_url, 8192), "挑战角色图标字段无效");
            }
        }
        if let Some(icons) = &team.role_icons {
            icon_count = icon_count.saturating_add(icons.len());
            ensure!(
                icon_count <= MAX_ROLES
                    && icons
                        .iter()
                        .all(|v| v.len() <= 8192 && !v.chars().any(char::is_control)),
                "挑战原图标槽位超过完整预算或无效"
            );
        }
    }
    if let Some(index) = input.highest_team_index {
        let team = input
            .teams
            .get(index)
            .and_then(Option::as_ref)
            .ok_or_else(|| anyhow!("挑战最高队伍来源缺失"))?;
        ensure!(
            team.score == input.highest_team_score,
            "挑战最高队伍分数不一致"
        );
    }
    if input.kind == ChallengeRankKind::Matrix {
        ensure!(
            input
                .teams
                .iter()
                .all(|team| team.as_ref().is_some_and(|t| t.score.is_some())),
            "矩阵队伍分数未完整返回，不能猜测最高分"
        );
        ensure!(
            input.team_count == Some(u32::try_from(input.teams.len())?)
                && input.team_count.is_some_and(|v| v > 0),
            "矩阵队伍数量未确认"
        );
        let index = input
            .highest_team_index
            .ok_or_else(|| anyhow!("矩阵最高队伍未确认"))?;
        let selected = input
            .teams
            .get(index)
            .and_then(Option::as_ref)
            .ok_or_else(|| anyhow!("矩阵最高队伍缺失"))?;
        let score = selected
            .score
            .ok_or_else(|| anyhow!("矩阵最高队伍分数未返回"))?;
        ensure!(
            input.highest_team_score == Some(score),
            "矩阵最高队伍分数未确认"
        );
        let best = input
            .teams
            .iter()
            .enumerate()
            .filter_map(|(i, t)| t.as_ref().and_then(|t| t.score).map(|v| (i, v)))
            .fold(None, |best: Option<(usize, u64)>, value| match best {
                Some(old) if old.1 >= value.1 => Some(old),
                _ => Some(value),
            });
        ensure!(
            best == Some((index, score)),
            "矩阵最高队伍选择与原先后顺序不一致"
        );
        ensure!(
            selected.roles.as_ref().is_some_and(|r| r.iter().any(|r| {
                r.role_id.is_some_and(|id| id > 0)
                    || r.icon_url
                        .as_deref()
                        .is_some_and(|url| !url.trim().is_empty())
            })),
            "矩阵最高队伍没有可确认的角色，未伪造归属"
        );
    }
    ensure!(
        serde_json::to_vec(input)?.len() <= MAX_CONTENT_BYTES,
        "完整挑战资料超过4MiB，不截断"
    );
    Ok(())
}
pub(super) fn record_key(kind: ChallengeRankKind, period: &str, region: u32) -> Result<String> {
    validate_period(kind, period)?;
    digest(&("ww-challenge-submission-v1", kind, period, region))
}

fn payload_digest(input: &ChallengeRankInput) -> Result<String> {
    let mut data = input.clone();
    data.expected_revision = None;
    digest(&data)
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChallengeDocument {
    schema_version: i64,
    input: ChallengeStoredInput,
    provenance: ChallengeProvenance,
}
pub(super) async fn find_on(
    db: &impl ConnectionTrait,
    binding: &Binding,
    kind: ChallengeRankKind,
    record: &str,
) -> Result<Option<headers::Model>> {
    rankings::find_on(db, binding, kind.as_str(), record).await
}
pub(super) async fn read_submission_on(
    db: &impl ConnectionTrait,
    row: headers::Model,
) -> Result<ChallengeRankSubmission> {
    let binding = WwRepository::require_binding_by_id_on(db, row.binding_id).await?;
    let data: ChallengeDocument = serde_json::from_value(row.detail_json.into())?;
    ensure!(
        data.schema_version == 1 && serde_json::to_vec(&data)?.len() <= MAX_CONTENT_BYTES,
        "挑战资料版本或容量无效"
    );
    let input = data.input;
    let provenance = data.provenance;
    ensure!(
        input.expected_revision.is_none()
            && row.revision > 0
            && row.kind == input.kind.as_str()
            && row.period == input.period
            && row.region == i64::from(input.region)
            && row.record_key == record_key(input.kind, &input.period, input.region)?
            && row.score.is_none()
            && row
                .score_text
                .as_deref()
                .map(rankings::parse_score)
                .transpose()?
                == Some(input.score),
        "挑战提交索引无效"
    );
    let source_ok = match &provenance {
        ChallengeProvenance::CurrentKuro => row.source_kind == "current",
        ChallengeProvenance::ScreenshotImport => row.source_kind == "screenshot",
    };
    ensure!(
        source_ok
            && row.observed_at.is_some()
            && row.submitted_at.is_some()
            && row.observed_at.map(|t| t.timestamp_millis())
                == input.observed_at.map(|t| t.timestamp_millis()),
        "挑战历史时间与来源不一致"
    );
    validate_input(&input.current_input()?)?;
    ensure!(
        stored_payload_digest(&input, &provenance)? == row.content_digest,
        "挑战完整资料校验失败"
    );
    Ok(ChallengeRankSubmission {
        owner_key: binding.owner_user_id,
        owner_user_id: binding.owner_user_id,
        game_uid: binding.game_uid,
        server_id: Some(binding.server_id),
        revision: row.revision,
        submitted_at: row.submitted_at.map(Into::into),
        input,
        metadata_known: true,
        provenance,
        rank: None,
        avatar_subject: None,
    })
}
pub(super) async fn lock_binding_on(
    db: &impl ConnectionTrait,
    owner: &ResolvedOwner,
    binding: &Binding,
    default_selected: bool,
) -> Result<()> {
    super::training::lock_binding_on(db, owner, binding, default_selected).await
}
async fn lock_account_on(
    db: &impl ConnectionTrait,
    owner: &ResolvedOwner,
    binding: &Binding,
    account: &Account,
) -> Result<()> {
    ensure!(
        account.owner_user_id == owner.storage_key(),
        "挑战凭据所有者不一致"
    );
    let row = WwRepository::require_binding_on(db, binding).await?;
    ensure!(
        row.verified && row.kuro_account_id.as_deref() == Some(account.kuro_account_id.as_str()),
        "挑战本人登录关联已变化"
    );
    Ok(())
}
#[allow(clippy::too_many_arguments)]
async fn write_document_on(
    db: &impl ConnectionTrait,
    binding: &Binding,
    input: &ChallengeStoredInput,
    provenance: &ChallengeProvenance,
    revision: i64,
    submitted_at: Option<DateTime<Utc>>,
) -> Result<()> {
    let binding = WwRepository::require_binding_on(db, binding).await?;
    let mut input = input.clone();
    input.expected_revision = None;
    let data = ChallengeDocument {
        schema_version: 1,
        input,
        provenance: provenance.clone(),
    };
    ensure!(
        serde_json::to_vec(&data)?.len() <= MAX_CONTENT_BYTES,
        "完整挑战资料超过4MiB，不截断"
    );
    rankings::save_on(
        db,
        headers::ActiveModel {
            binding_id: Set(binding.id),
            kind: Set(data.input.kind.as_str().into()),
            period: Set(data.input.period.clone()),
            region: Set(i64::from(data.input.region)),
            record_key: Set(record_key(
                data.input.kind,
                &data.input.period,
                data.input.region,
            )?),
            revision: Set(revision),
            score: Set(None),
            score_text: Set(Some(rankings::score_text(data.input.score))),
            observed_at: Set(store_time(data.input.observed_at)),
            submitted_at: Set(store_time(submitted_at)),
            source_kind: Set(match provenance {
                ChallengeProvenance::CurrentKuro => "current".into(),
                ChallengeProvenance::ScreenshotImport => "screenshot".into(),
            }),
            content_digest: Set(stored_payload_digest(&data.input, provenance)?),
            detail_json: Set(store_json(serde_json::to_value(data)?)),
            ..Default::default()
        },
    )
    .await
}
impl WwRepository {
    pub(crate) async fn require_binding_by_id_on(
        db: &impl ConnectionTrait,
        id: i64,
    ) -> Result<bindings::Model> {
        bindings::Entity::find_by_id(id)
            .filter(bindings::Column::IsBound.eq(true))
            .one(db)
            .await?
            .ok_or_else(|| anyhow!("鸣潮绑定已删除"))
    }
    pub async fn challenge_rank_submission(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        kind: ChallengeRankKind,
        period: &str,
        region: u32,
    ) -> Result<Option<ChallengeRankSubmission>> {
        self.ensure_owner_current(owner).await?;
        ensure!(
            binding.owner_user_id == owner.storage_key(),
            "挑战所有者不匹配"
        );
        let result = match find_on(
            &self.db.orm(),
            binding,
            kind,
            &record_key(kind, period, region)?,
        )
        .await?
        {
            Some(row) => Some(read_submission_on(&self.db.orm(), row).await?),
            None => None,
        };
        self.ensure_owner_current(owner).await?;
        Ok(result)
    }
    #[allow(clippy::too_many_arguments)]
    pub async fn save_challenge_rank_submission(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        account: &Account,
        input: &ChallengeRankInput,
        default_selected: bool,
        group_target: Option<&NativeNotificationTarget>,
        now: DateTime<Utc>,
    ) -> Result<ChallengeRankSaveOutcome> {
        let mut input = input.clone();
        input.observed_at = DateTime::from_timestamp_millis(input.observed_at.timestamp_millis())
            .ok_or_else(|| anyhow!("挑战观察时间无效"))?;
        validate_input(&input)?;
        let group = match group_target {
            Some(target) => {
                require_group_owner(owner, target)?;
                Some(self.ensure_group(target).await?)
            }
            None => None,
        };
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        lock_binding_on(&tx.orm(), owner, binding, default_selected).await?;
        lock_account_on(&tx.orm(), owner, binding, account).await?;
        let record = record_key(input.kind, &input.period, input.region)?;
        let old = find_on(&tx.orm(), binding, input.kind, &record).await?;
        ensure!(
            old.as_ref().map(|r| r.revision) == input.expected_revision,
            "挑战成绩已变化，请重新读取后提交"
        );
        if input.kind == ChallengeRankKind::Endless && input.score == 0 {
            let previous = match old {
                Some(row) => Some(read_submission_on(&tx.orm(), row).await?),
                None => None,
            };
            tx.commit().await?;
            return Ok(ChallengeRankSaveOutcome::KeptExisting(previous));
        }
        if let Some(group) = group {
            tx.require_group(&group).await?;
            let row = Self::require_binding_on(&tx.orm(), binding).await?;
            Self::save_group_binding_on(&tx.orm(), group.id, row.id, false).await?;
        }
        let revision = old.map_or(Ok(1), |r| {
            r.revision
                .checked_add(1)
                .ok_or_else(|| anyhow!("挑战版本已耗尽"))
        })?;
        write_document_on(
            &tx.orm(),
            binding,
            &input.clone().into(),
            &ChallengeProvenance::CurrentKuro,
            revision,
            Some(now),
        )
        .await?;
        let row = find_on(&tx.orm(), binding, input.kind, &record)
            .await?
            .ok_or_else(|| anyhow!("挑战提交未确认"))?;
        let result = read_submission_on(&tx.orm(), row).await?;
        Self::ensure_owner_on(&tx, owner).await?;
        tx.commit().await?;
        Ok(ChallengeRankSaveOutcome::Saved(result))
    }

    /// 保存截图识别录入的本地挑战排行成绩（不要求库街区登录态，仅参与本群与本机 Bot 排行）。
    #[allow(clippy::too_many_arguments)]
    pub async fn save_screenshot_challenge_rank_submission(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        input: &ChallengeRankInput,
        default_selected: bool,
        group_target: Option<&NativeNotificationTarget>,
        now: DateTime<Utc>,
    ) -> Result<ChallengeRankSaveOutcome> {
        let mut input = input.clone();
        input.observed_at = DateTime::from_timestamp_millis(input.observed_at.timestamp_millis())
            .ok_or_else(|| anyhow!("挑战观察时间无效"))?;
        validate_input(&input)?;
        let group = match group_target {
            Some(target) => {
                require_group_owner(owner, target)?;
                Some(self.ensure_group(target).await?)
            }
            None => None,
        };
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        lock_binding_on(&tx.orm(), owner, binding, default_selected).await?;
        let record = record_key(input.kind, &input.period, input.region)?;
        let old = find_on(&tx.orm(), binding, input.kind, &record).await?;
        if input.kind == ChallengeRankKind::Endless && input.score == 0 {
            let previous = match old {
                Some(row) => Some(read_submission_on(&tx.orm(), row).await?),
                None => None,
            };
            tx.commit().await?;
            return Ok(ChallengeRankSaveOutcome::KeptExisting(previous));
        }
        if let Some(group) = group {
            tx.require_group(&group).await?;
            let row = Self::require_binding_on(&tx.orm(), binding).await?;
            Self::save_group_binding_on(&tx.orm(), group.id, row.id, false).await?;
        }
        let revision = old.map_or(Ok(1), |r| {
            r.revision
                .checked_add(1)
                .ok_or_else(|| anyhow!("挑战版本已耗尽"))
        })?;
        write_document_on(
            &tx.orm(),
            binding,
            &input.clone().into(),
            &ChallengeProvenance::ScreenshotImport,
            revision,
            Some(now),
        )
        .await?;
        let row = find_on(&tx.orm(), binding, input.kind, &record)
            .await?
            .ok_or_else(|| anyhow!("截图挑战提交未确认"))?;
        let result = read_submission_on(&tx.orm(), row).await?;
        Self::ensure_owner_on(&tx, owner).await?;
        tx.commit().await?;
        Ok(ChallengeRankSaveOutcome::Saved(result))
    }

    /// 删除指定绑定下通过截图录入的挑战排行记录（保留库街区直连记录不受影响）。
    pub async fn delete_screenshot_challenge_rank_submissions(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        kind: ChallengeRankKind,
    ) -> Result<usize> {
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        let row = Self::require_binding_on(&tx.orm(), binding).await?;
        ensure!(row.owner_user_id == owner.storage_key(), "绑定归属不一致");
        let deleted = headers::Entity::delete_many()
            .filter(headers::Column::BindingId.eq(row.id))
            .filter(headers::Column::Kind.eq(kind.as_str()))
            .filter(headers::Column::SourceKind.eq("screenshot"))
            .exec(&tx.orm())
            .await?
            .rows_affected;
        Self::ensure_owner_on(&tx, owner).await?;
        tx.commit().await?;
        Ok(deleted as usize)
    }

    /// 查询本地排行榜中指定挑战类型最新一期的期次标识，便于截图导入与库街区同步期次对齐。
    pub async fn latest_challenge_period(&self, kind: ChallengeRankKind) -> Result<Option<String>> {
        let rows = rankings::headers()
            .filter(headers::Column::Kind.eq(kind.as_str()))
            .limit(MAX_HEADERS as u64)
            .into_model::<rankings::Header>()
            .all(&self.db.orm())
            .await?;
        let mut periods = BTreeSet::new();
        for row in rows {
            if validate_period(kind, &row.period).is_ok() {
                periods.insert(row.period);
            }
        }
        let mut sorted: Vec<String> = periods.into_iter().collect();
        match kind {
            ChallengeRankKind::Endless => {
                sorted.sort_by_key(|v| std::cmp::Reverse(v.parse::<i64>().ok()));
            }
            ChallengeRankKind::Matrix => sorted.reverse(),
        }
        Ok(sorted.into_iter().next())
    }
    #[allow(clippy::too_many_arguments)]
    pub async fn ensure_challenge_submission_current(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        kind: ChallengeRankKind,
        period: &str,
        region: u32,
        revision: i64,
    ) -> Result<()> {
        self.ensure_owner_current(owner).await?;
        ensure!(
            binding.owner_user_id == owner.storage_key(),
            "挑战所有者不匹配"
        );
        ensure!(
            find_on(
                &self.db.orm(),
                binding,
                kind,
                &record_key(kind, period, region)?
            )
            .await?
            .is_some_and(|r| r.revision == revision),
            "挑战提交已修改或删除"
        );
        self.ensure_owner_current(owner).await
    }
}
#[derive(Clone, Debug, Serialize)]
struct Candidate {
    owner_key: i64,
    game_uid: String,
    server_id: Option<String>,
    is_default: bool,
    header_owner_key: Option<i64>,
    header_id: Option<i64>,
    record_key: Option<String>,
    period: Option<String>,
    header_revision: Option<i64>,
    score: Option<u64>,
    submitted_at: Option<super::storage_scalars::UtcMillis>,
    content_digest: Option<String>,
    metadata_known: Option<bool>,
}
struct RankMetadata {
    candidates: Vec<Candidate>,
    digest: String,
    candidate_count: usize,
    periods: Vec<String>,
}
async fn rank_metadata_on(
    repo: &WwRepository,
    actor: &ResolvedOwner,
    scope: &ChallengeRankScope,
    kind: ChallengeRankKind,
    requires_login: bool,
) -> Result<RankMetadata> {
    let target = match scope {
        ChallengeRankScope::Group(t) => Some(t.as_ref()),
        ChallengeRankScope::Bot(_) => None,
    };
    let authority =
        rankings::scope_bindings(repo, actor, scope.route(), target, requires_login).await?;
    let candidate_count = authority.rows.len();
    let mut candidates = Vec::new();
    let mut periods = BTreeSet::new();
    let mut fingerprint = Vec::new();
    for row in authority.rows {
        let records = rankings::headers()
            .filter(headers::Column::BindingId.eq(row.binding.id))
            .filter(headers::Column::Kind.eq(kind.as_str()))
            .limit(MAX_HEADERS as u64 + 1)
            .into_model::<rankings::Header>()
            .all(&repo.db.orm())
            .await?;
        ensure!(
            candidates.len() + records.len().max(1) <= MAX_HEADERS,
            "完整挑战轻量索引超过16384行，未截断"
        );
        let mut add = |header: Option<&rankings::Header>| -> Result<()> {
            if let Some(h) = header {
                validate_period(kind, &h.period)?;
                periods.insert(h.period.clone());
            }
            candidates.push(Candidate {
                owner_key: row.binding.owner_user_id,
                game_uid: row.binding.game_uid.clone(),
                server_id: Some(row.binding.server_id.clone()),
                is_default: row.binding.is_default,
                header_owner_key: header.map(|_| row.binding.owner_user_id),
                header_id: header.map(|h| h.id),
                record_key: header.map(|h| h.record_key.clone()),
                period: header.map(|h| h.period.clone()),
                header_revision: header.map(|h| h.revision),
                score: header
                    .map(|h| {
                        h.score_text
                            .as_deref()
                            .ok_or_else(|| anyhow!("挑战分数缺失"))
                            .and_then(rankings::parse_score)
                    })
                    .transpose()?,
                submitted_at: header.and_then(|h| h.submitted_at),
                content_digest: header.map(|h| h.content_digest.clone()),
                metadata_known: header
                    .map(|h| matches!(h.source_kind.as_str(), "current" | "screenshot")),
            });
            Ok(())
        };
        if records.is_empty() {
            add(None)?
        } else {
            for header in &records {
                add(Some(header))?
            }
        }
        fingerprint.push((row.binding.id, records));
    }
    let mut periods = periods.into_iter().collect::<Vec<_>>();
    match kind {
        ChallengeRankKind::Endless => {
            periods.sort_by_key(|v| std::cmp::Reverse(v.parse::<i64>().ok()))
        }
        ChallengeRankKind::Matrix => periods.reverse(),
    };
    Ok(RankMetadata {
        digest: digest(&(scope, kind, &authority.digest, fingerprint))?,
        candidates,
        candidate_count,
        periods,
    })
}
fn endless_same_season(left: &str, right: &str) -> bool {
    if left == right {
        return true;
    }
    match (left.parse::<i64>(), right.parse::<i64>()) {
        (Ok(a), Ok(b)) => a.abs_diff(b) <= 2,
        _ => false,
    }
}

fn period_matches(
    selection: &ChallengeRankSelection,
    candidate_period: Option<&str>,
    selected_period: Option<&str>,
) -> bool {
    match (candidate_period, selected_period) {
        (Some(candidate), Some(selected)) => {
            if candidate == selected {
                return true;
            }
            selection.kind == ChallengeRankKind::Endless
                && !matches!(selection.period, ChallengeRankPeriod::Explicit(_))
                && endless_same_season(candidate, selected)
        }
        _ => false,
    }
}

fn choose_period(selection: &ChallengeRankSelection, periods: &[String]) -> Result<Option<String>> {
    Ok(match &selection.period {
        ChallengeRankPeriod::Explicit(period) => {
            validate_period(selection.kind, period)?;
            Some(period.clone())
        }
        ChallengeRankPeriod::Current => match selection.kind {
            ChallengeRankKind::Endless => periods.first().cloned(),
            ChallengeRankKind::Matrix => Some(
                crate::rank::SOURCE_RANK_VERSION
                    .split('.')
                    .take(2)
                    .collect::<Vec<_>>()
                    .join("."),
            ),
        },
        ChallengeRankPeriod::Previous => match selection.kind {
            ChallengeRankKind::Endless => {
                let Some(latest) = periods.first() else {
                    return Ok(None);
                };
                periods
                    .iter()
                    .skip(1)
                    .find(|period| !endless_same_season(period, latest))
                    .cloned()
            }
            ChallengeRankKind::Matrix => {
                let current = crate::rank::SOURCE_RANK_VERSION
                    .split('.')
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(".");
                periods.iter().find(|v| **v < current).cloned()
            }
        },
    })
}
async fn challenge_actor_default_on(
    db: &impl ConnectionTrait,
    actor: &ResolvedOwner,
) -> Result<Option<Binding>> {
    let rows = bindings::Entity::find()
        .filter(bindings::Column::OwnerUserId.eq(actor.storage_key()))
        .filter(bindings::Column::IsDefault.eq(true))
        .filter(bindings::Column::IsBound.eq(true))
        .limit(2)
        .all(db)
        .await?;
    ensure!(rows.len() <= 1, "挑战默认绑定存在冲突");
    Ok(rows.into_iter().next().map(Into::into))
}
fn authorized_candidates_digest(
    actor: &ResolvedOwner,
    selection: &ChallengeRankSelection,
    metadata: &RankMetadata,
    actor_default: &Option<Binding>,
) -> Result<String> {
    digest(&(
        "challenge-authorized-candidates-v1",
        actor.key()?,
        actor.revision(),
        selection,
        &metadata.digest,
        actor_default,
    ))
}
impl WwRepository {
    /// All permitted bindings, not just positive local submissions. This is the
    /// authority for the UID-only third-party matrix request and its supplement.
    pub async fn authorized_challenge_candidates(
        &self,
        actor: &ResolvedOwner,
        scope: &ChallengeRankScope,
        selection: &ChallengeRankSelection,
        requires_login: bool,
    ) -> Result<ChallengeAuthorizedCandidates> {
        let metadata = rank_metadata_on(self, actor, scope, selection.kind, requires_login).await?;
        let selected_period = choose_period(selection, &metadata.periods)?;
        let actor_default_binding = challenge_actor_default_on(&self.db.orm(), actor).await?;
        let mut entries = BTreeMap::<(String, String), ChallengeAuthorizedCandidate>::new();
        let mut local_count = 0usize;
        for candidate in &metadata.candidates {
            let key = (
                candidate.game_uid.clone(),
                candidate.server_id.clone().unwrap_or_default(),
            );
            let entry = entries
                .entry(key)
                .or_insert_with(|| ChallengeAuthorizedCandidate {
                    game_uid: candidate.game_uid.clone(),
                    server_id: candidate.server_id.clone(),
                    latest_submission: None,
                });
            if candidate.header_owner_key != Some(candidate.owner_key)
                || !period_matches(
                    selection,
                    candidate.period.as_deref(),
                    selected_period.as_deref(),
                )
                || candidate.record_key.is_none()
            {
                continue;
            }
            let score = candidate.score.ok_or_else(|| anyhow!("挑战成绩缺少分数"))?;
            let revision = candidate
                .header_revision
                .filter(|revision| *revision > 0)
                .ok_or_else(|| anyhow!("挑战成绩版本无效"))?;
            let submitted_at = candidate.submitted_at.map(Into::into);
            let metadata_known = candidate
                .metadata_known
                .ok_or_else(|| anyhow!("挑战成绩来源类型缺失"))?;
            ensure!(
                metadata_known == submitted_at.is_some(),
                "挑战成绩时间与来源类型不一致"
            );
            local_count += 1;
            let replace = entry.latest_submission.as_ref().is_none_or(|old| {
                metadata_known & !old.metadata_known
                    || metadata_known == old.metadata_known
                        && (submitted_at > old.submitted_at
                            || submitted_at == old.submitted_at
                                && candidate.owner_key < old.owner_key)
            });
            if replace {
                entry.latest_submission = Some(ChallengeSubmissionStamp {
                    owner_key: candidate.owner_key,
                    revision,
                    submitted_at,
                    score,
                    is_default: candidate.is_default,
                    metadata_known,
                });
            }
        }
        let entries = entries.into_values().collect::<Vec<_>>();
        let mut server_count = BTreeMap::<&str, usize>::new();
        for entry in &entries {
            *server_count.entry(&entry.game_uid).or_default() += 1;
        }
        let request_uids = server_count
            .iter()
            .filter(|(_, count)| **count == 1)
            .map(|(uid, _)| (*uid).to_owned())
            .collect::<Vec<_>>();
        let ambiguous_uids = server_count
            .into_iter()
            .filter(|(_, count)| *count > 1)
            .map(|(uid, _)| uid.to_owned())
            .collect::<Vec<_>>();
        let local_zero_uids = entries
            .iter()
            .filter(|entry| {
                entry
                    .latest_submission
                    .as_ref()
                    .is_some_and(|row| row.metadata_known && row.score == 0)
                    && request_uids.binary_search(&entry.game_uid).is_ok()
            })
            .map(|entry| entry.game_uid.clone())
            .collect::<Vec<_>>();
        let selected_count = entries
            .iter()
            .filter(|entry| entry.latest_submission.is_some())
            .count();
        let proof = ChallengeAuthorizedCandidateProof {
            scope: scope.clone(),
            selection: selection.clone(),
            requires_login,
            digest: authorized_candidates_digest(
                actor,
                selection,
                &metadata,
                &actor_default_binding,
            )?,
        };
        self.ensure_authorized_challenge_candidates_current(actor, &proof, requires_login)
            .await?;
        Ok(ChallengeAuthorizedCandidates {
            entries,
            request_uids,
            ambiguous_uids,
            local_zero_uids,
            selected_period,
            duplicate_uid_count: local_count - selected_count,
            actor_default_binding,
            proof,
        })
    }
    /// Rechecks every lightweight binding/header, scope policy and actor default.
    /// It deliberately does not reopen any team/role JSON or player credential.
    pub async fn ensure_authorized_challenge_candidates_current(
        &self,
        actor: &ResolvedOwner,
        proof: &ChallengeAuthorizedCandidateProof,
        requires_login: bool,
    ) -> Result<()> {
        ensure!(requires_login == proof.requires_login, "挑战登录策略已变化");
        let metadata = rank_metadata_on(
            self,
            actor,
            &proof.scope,
            proof.selection.kind,
            requires_login,
        )
        .await?;
        let actor_default = challenge_actor_default_on(&self.db.orm(), actor).await?;
        ensure!(
            authorized_candidates_digest(actor, &proof.selection, &metadata, &actor_default)?
                == proof.digest,
            "挑战成员、区服、策略、绑定或提交记录已变化，请重新查询"
        );
        self.ensure_owner_current(actor).await
    }

    /// Auto-enrollment can add only the current actor's default binding; explicit leave persists.
    pub async fn auto_register_actor_challenge_group(
        &self,
        actor: &ResolvedOwner,
        scope: &ChallengeRankScope,
        requires_login: bool,
    ) -> Result<Option<Binding>> {
        ensure!(
            actor.native().route() == scope.route(),
            "挑战排行机器人路由不一致"
        );
        let group = if let ChallengeRankScope::Group(target) = scope {
            require_group_owner(actor, target)?;
            let group = self.ensure_group(target).await?;
            let config = self.db.group_configuration_for_task(&group).await?;
            ensure!(config.enabled, "本群已停用鸣潮插件");
            Some((
                group,
                config
                    .values
                    .get("rank_requires_login")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(requires_login),
            ))
        } else {
            None
        };
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, actor).await?;
        let Some(binding) = challenge_actor_default_on(&tx.orm(), actor).await? else {
            tx.commit().await?;
            return Ok(None);
        };
        lock_binding_on(&tx.orm(), actor, &binding, true).await?;
        let row = Self::require_binding_on(&tx.orm(), &binding).await?;
        if let Some((group, login)) = group {
            tx.require_group(&group).await?;
            if login && !row.verified {
                tx.commit().await?;
                return Ok(None);
            }
            Self::save_group_binding_on(&tx.orm(), group.id, row.id, false).await?;
            let enabled = memberships::Entity::find()
                .filter(memberships::Column::GroupId.eq(group.id))
                .filter(memberships::Column::BindingId.eq(row.id))
                .one(&tx.orm())
                .await?
                .is_some_and(|r| r.enabled);
            if !enabled {
                tx.commit().await?;
                return Ok(None);
            }
        }
        Self::ensure_owner_on(&tx, actor).await?;
        tx.commit().await?;
        Ok(Some(binding))
    }
    pub async fn challenge_rank_read(
        &self,
        actor: &ResolvedOwner,
        scope: &ChallengeRankScope,
        selection: &ChallengeRankSelection,
        requires_login: bool,
    ) -> Result<ChallengeRankRead> {
        let metadata = rank_metadata_on(self, actor, scope, selection.kind, requires_login).await?;
        let selected_period = choose_period(selection, &metadata.periods)?;
        let submitted = metadata
            .candidates
            .iter()
            .filter(|r| {
                r.header_owner_key == Some(r.owner_key)
                    && period_matches(selection, r.period.as_deref(), selected_period.as_deref())
                    && r.score.is_some()
            })
            .collect::<Vec<_>>();
        // The original record was unique per game UID. Keep one authorized
        // submission per UID/server, using the last explicit submission rather
        // than merging native identities or scores.
        let before_dedup = submitted.len();
        let mut by_uid = BTreeMap::new();
        for candidate in submitted {
            let key = (
                &candidate.game_uid,
                candidate.server_id.as_deref().unwrap_or(""),
            );
            let keep = by_uid.get(&key).is_none_or(|old: &&Candidate| {
                candidate.metadata_known > old.metadata_known
                    || candidate.metadata_known == old.metadata_known
                        && (candidate.submitted_at > old.submitted_at
                            || candidate.submitted_at == old.submitted_at
                                && candidate.owner_key < old.owner_key)
            });
            if keep {
                by_uid.insert(key, candidate);
            }
        }
        let duplicate_uid_count = before_dedup - by_uid.len();
        // A latest, explicitly known matrix zero removes this UID from the
        // positive board; it must not reveal an older positive duplicate.
        let mut positive = by_uid
            .into_values()
            .filter(|r| r.score.is_some_and(|s| s > 0))
            .collect::<Vec<_>>();
        positive.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.game_uid.cmp(&b.game_uid))
                .then_with(|| a.owner_key.cmp(&b.owner_key))
        });
        let submission_count = positive.len();
        let actor_key = actor.key()?;
        let self_index = positive
            .iter()
            .position(|r| r.owner_key == actor_key && r.is_default);
        let mut selected = (0..positive.len().min(20)).collect::<Vec<_>>();
        if let Some(index) = self_index.filter(|v| *v >= 20) {
            selected.push(index)
        }
        let mut result = Vec::new();
        let mut self_row = None;
        let mut bytes = 0usize;
        for index in selected {
            let candidate = positive[index];
            let row = headers::Entity::find_by_id(
                candidate
                    .header_id
                    .ok_or_else(|| anyhow!("挑战榜索引缺失"))?,
            )
            .one(&self.db.orm())
            .await?
            .ok_or_else(|| anyhow!("挑战成绩已删除"))?;
            ensure!(
                Some(row.revision) == candidate.header_revision
                    && Some(&row.content_digest) == candidate.content_digest.as_ref(),
                "挑战成绩读取时已变化"
            );
            let mut entry = read_submission_on(&self.db.orm(), row).await?;
            bytes = bytes.saturating_add(serde_json::to_vec(&entry.input)?.len());
            ensure!(
                bytes <= MAX_BOARD_BYTES,
                "挑战榜全部展示明细超过32MiB，不截断"
            );
            entry.rank = Some(index + 1);
            entry.avatar_subject = self
                .owner_for_key(entry.owner_user_id)
                .await
                .ok()
                .flatten()
                .map(|owner| super::AvatarIdentity {
                    route: owner.native().route().clone(),
                    identity: owner.native().identity().clone(),
                });
            if index >= 20 {
                self_row = Some(entry)
            } else {
                result.push(entry)
            }
        }
        let proof = ChallengeRankProof {
            scope: scope.clone(),
            selection: selection.clone(),
            requires_login,
            digest: metadata.digest,
        };
        self.ensure_challenge_rank_current(actor, &proof, requires_login)
            .await?;
        Ok(ChallengeRankRead {
            rows: result,
            self_row,
            selected_period,
            periods: metadata.periods,
            candidate_count: metadata.candidate_count,
            submission_count,
            duplicate_uid_count,
            proof,
        })
    }
    pub async fn ensure_challenge_rank_current(
        &self,
        actor: &ResolvedOwner,
        proof: &ChallengeRankProof,
        requires_login: bool,
    ) -> Result<()> {
        ensure!(requires_login == proof.requires_login, "挑战登录策略已变化");
        let current = rank_metadata_on(
            self,
            actor,
            &proof.scope,
            proof.selection.kind,
            requires_login,
        )
        .await?;
        ensure!(
            current.digest == proof.digest,
            "挑战成员、策略、绑定或提交记录已变化，请重新查询"
        );
        self.ensure_owner_current(actor).await
    }
}

pub(super) fn stored_payload_digest(
    input: &ChallengeStoredInput,
    provenance: &ChallengeProvenance,
) -> Result<String> {
    if matches!(provenance, ChallengeProvenance::CurrentKuro) {
        payload_digest(&input.current_input()?)
    } else {
        let mut data = input.clone();
        data.expected_revision = None;
        digest(&("ww-historical-challenge-payload-v1", data, provenance))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(kind: ChallengeRankKind, score: u64) -> ChallengeRankInput {
        let observed_at = DateTime::from_timestamp_millis(1_710_000_000_000).unwrap();
        let roles = vec![
            ChallengeRankRole {
                role_id: Some(1501),
                level: Some(90),
                chain: Some(2),
                icon_url: Some("role-first".into()),
            },
            ChallengeRankRole {
                role_id: None,
                level: None,
                chain: None,
                icon_url: Some("unknown-original-slot".into()),
            },
        ];
        let team = ChallengeRankTeam {
            score: Some(score),
            buffs: Some(vec![ChallengeRankBuff {
                id: Some(4),
                quality: None,
                name: Some("source buff".into()),
                description: None,
                icon_url: None,
            }]),
            roles: Some(roles),
            role_icons: Some(vec![
                "independent-second".into(),
                "independent-first".into(),
            ]),
            boss_count: Some(3),
            pass_boss: Some(2),
            round: Some(8),
        };
        let endless = kind == ChallengeRankKind::Endless;
        ChallengeRankInput {
            kind,
            period: if endless {
                observed_at
                    .timestamp_millis()
                    .div_euclid(3_600_000)
                    .to_string()
            } else {
                "3.0".into()
            },
            region: if endless { 12 } else { 1 },
            difficulty: None,
            name: Some("测试".into()),
            score,
            rank_level: None,
            source_end_time: endless.then_some(0),
            observed_at,
            team_count: Some(if endless { 3 } else { 1 }),
            highest_team_index: Some(if endless { 1 } else { 0 }),
            highest_team_score: Some(score),
            teams: if endless {
                vec![None, Some(team), None]
            } else {
                vec![Some(team)]
            },
            expected_revision: None,
        }
    }
    async fn credential(
        repo: &WwRepository,
        owner: &ResolvedOwner,
        server: &str,
        is_default: bool,
    ) -> (Binding, Account) {
        let account = Account {
            owner_user_id: owner.storage_key(),
            kuro_account_id: format!("rank-{server}"),
            display_name: None,
        };
        let binding = Binding {
            owner_user_id: owner.storage_key(),
            game_uid: "100000001".into(),
            server_id: Some(server.into()),
            is_default,
        };
        repo.bind_account_role(owner, &account, &binding)
            .await
            .unwrap();
        (binding, account)
    }
    #[tokio::test]
    async fn full_unsigned_scores_and_null_team_slots_survive_database_roundtrip() {
        let (_host, repo, owner) =
            super::super::compact_catalog::test_fixture("rank-unsigned").await;
        let (binding, account) = credential(&repo, &owner, "asia", true).await;
        let source = input(ChallengeRankKind::Endless, u64::MAX);
        let ChallengeRankSaveOutcome::Saved(saved) = repo
            .save_challenge_rank_submission(
                &owner,
                &binding,
                &account,
                &source,
                true,
                None,
                source.observed_at,
            )
            .await
            .unwrap()
        else {
            panic!("positive result must save")
        };
        assert_eq!(saved.input.score, u64::MAX);
        assert_eq!(saved.input.teams, source.teams);
        assert_eq!(saved.input.highest_team_index, Some(1));
        let raw = find_on(
            &repo.db.orm(),
            &binding,
            source.kind,
            &record_key(source.kind, &source.period, source.region).unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(raw.score_text.as_deref(), Some("18446744073709551615"));
        assert_eq!(
            raw.detail_json["input"]["score"],
            serde_json::json!(u64::MAX.to_string())
        );
        assert!(
            repo.save_challenge_rank_submission(
                &owner,
                &binding,
                &account,
                &source,
                true,
                None,
                source.observed_at
            )
            .await
            .is_err(),
            "a stale absent-row proof must not overwrite"
        );
        let mut refreshed = source.clone();
        refreshed.expected_revision = Some(saved.revision);
        refreshed.score -= 1;
        let ChallengeRankSaveOutcome::Saved(updated) = repo
            .save_challenge_rank_submission(
                &owner,
                &binding,
                &account,
                &refreshed,
                true,
                None,
                source.observed_at,
            )
            .await
            .unwrap()
        else {
            panic!("update must save")
        };
        assert_eq!(updated.revision, 2);
        assert_eq!(updated.input.score, u64::MAX - 1);
    }
    #[tokio::test]
    async fn same_uid_servers_are_separate_and_archiving_hides_without_destroying_results() {
        let (_host, repo, owner) = super::super::compact_catalog::test_fixture("rank-server").await;
        let (asia, asia_account) = credential(&repo, &owner, "asia", true).await;
        let (europe, europe_account) = credential(&repo, &owner, "europe", false).await;
        for (binding, account, score) in [
            (&asia, &asia_account, u64::MAX),
            (&europe, &europe_account, u64::MAX - 1),
        ] {
            let input = input(ChallengeRankKind::Matrix, score);
            repo.save_challenge_rank_submission(
                &owner,
                binding,
                account,
                &input,
                binding.is_default,
                None,
                input.observed_at,
            )
            .await
            .unwrap();
        }
        let scope = ChallengeRankScope::Bot(owner.native().route().clone());
        let selection = ChallengeRankSelection {
            kind: ChallengeRankKind::Matrix,
            period: ChallengeRankPeriod::Explicit("3.0".into()),
        };
        let candidates = repo
            .authorized_challenge_candidates(&owner, &scope, &selection, true)
            .await
            .unwrap();
        assert_eq!(candidates.entries.len(), 2);
        assert!(candidates.request_uids.is_empty());
        assert_eq!(candidates.ambiguous_uids, vec!["100000001"]);
        let board = repo
            .challenge_rank_read(&owner, &scope, &selection, true)
            .await
            .unwrap();
        assert_eq!(
            board.rows.iter().map(|r| r.input.score).collect::<Vec<_>>(),
            vec![u64::MAX, u64::MAX - 1]
        );
        repo.delete_binding_on_server(&owner, &asia.game_uid, asia.server_id.as_deref())
            .await
            .unwrap();
        let board = repo
            .challenge_rank_read(&owner, &scope, &selection, true)
            .await
            .unwrap();
        assert_eq!(board.rows.len(), 1);
        assert_eq!(board.rows[0].server_id.as_deref(), Some("europe"));
        assert_eq!(
            headers::Entity::find()
                .all(&repo.db.orm())
                .await
                .unwrap()
                .len(),
            1,
            "删除绑定后应同步清理该账号已提交的挑战排行记录"
        );
    }
}
