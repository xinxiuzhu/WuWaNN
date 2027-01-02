use crate::integrations::public_content::character_rank::RemoteCharacterRankRow;
use anyhow::{Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharacterRankScope {
    Group,
    Bot,
    All,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharacterRankMetric {
    Damage,
    Score,
}
impl CharacterRankMetric {
    pub fn label(self) -> &'static str {
        match self {
            Self::Damage => "伤害",
            Self::Score => "评分",
        }
    }
    pub fn wire(self) -> u8 {
        match self {
            Self::Damage => 2,
            Self::Score => 1,
        }
    }
}
#[derive(Clone, Debug)]
pub struct CharacterRankQuery {
    pub character: String,
    pub scope: CharacterRankScope,
    pub scope_explicit: bool,
    pub metric: CharacterRankMetric,
    pub page: u8,
}
impl CharacterRankQuery {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.character.trim().is_empty()
                && self.character.len() <= 256
                && !self.character.chars().any(char::is_control),
            CharacterRankUserError("请输入明确角色名、别名或ID".into())
        );
        ensure!(
            (1..=5).contains(&self.page),
            CharacterRankUserError("角色总排行页码支持1–5".into())
        );
        ensure!(
            self.scope == CharacterRankScope::All || self.page == 1,
            CharacterRankUserError("群榜与本机榜展示前20名与本人；只有总排行接收页码".into())
        );
        Ok(())
    }
}
pub use crate::utils::error_reply::UserError as CharacterRankUserError;

#[derive(Clone, Debug, Default)]
pub(crate) struct RankRow {
    pub rank: Option<i64>,
    pub uid: Option<String>,
    pub owner_key: Option<i64>,
    pub avatar_subject: Option<crate::database::AvatarIdentity>,
    pub remote_user_id: Option<String>,
    pub username: Option<String>,
    pub alias_name: Option<String>,
    pub kuro_name: Option<String>,
    pub role_id: Option<u32>,
    pub level: Option<u32>,
    pub chain: Option<u32>,
    pub weapon_id: Option<u32>,
    pub weapon_level: Option<u32>,
    pub weapon_rank: Option<u32>,
    pub sonata: Option<String>,
    pub score: Option<f64>,
    pub grade: Option<String>,
    pub expected: Option<f64>,
    pub expected_name: Option<String>,
}
impl From<RemoteCharacterRankRow> for RankRow {
    fn from(row: RemoteCharacterRankRow) -> Self {
        Self {
            rank: row.rank,
            uid: row.waves_id,
            remote_user_id: row.user_id,
            username: row.username,
            alias_name: row.alias_name,
            kuro_name: row.kuro_name,
            role_id: row.char_id,
            level: row.level,
            chain: row.chain,
            weapon_id: row.weapon_id,
            weapon_level: row.weapon_level,
            weapon_rank: row.weapon_reson_level,
            sonata: row.sonata_name,
            score: row.phantom_score,
            grade: row.phantom_score_bg,
            expected: row.expected_damage,
            expected_name: row.expected_name,
            ..Self::default()
        }
    }
}
pub(crate) struct RankReport {
    pub query: CharacterRankQuery,
    pub role_ids: Vec<u32>,
    pub rows: Vec<RankRow>,
    pub self_row: Option<RankRow>,
    pub candidate_count: Option<usize>,
    pub missing_snapshots: usize,
    pub skipped_count: usize,
    pub avg_score: Option<f64>,
    pub avg_expected: Option<f64>,
    pub self_prev_gap: Option<f64>,
}
