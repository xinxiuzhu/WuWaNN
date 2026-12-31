use crate::integrations::public_content::rank::PublicRankKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldFilter {
    Four,
    Five,
    Up,
    All,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TowerFilter {
    All,
    Left,
    Center,
    Right,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlashFilter {
    Halves,
    Upper,
    Lower,
    All,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RankQuery {
    Hold(HoldFilter),
    Tower(TowerFilter),
    Slash(SlashFilter),
}
impl RankQuery {
    pub fn kind(self) -> PublicRankKind {
        match self {
            Self::Hold(_) => PublicRankKind::Hold,
            Self::Tower(_) => PublicRankKind::Tower,
            Self::Slash(_) => PublicRankKind::Slash,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RankRequest {
    pub query: RankQuery,
}
pub use crate::utils::error_reply::UserError as RankUserError;
