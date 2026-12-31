use crate::integrations::public_content::total_rank::{MAX_TOTAL_RANK_PAGE, RemoteTotalRankData};
use anyhow::{Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TotalRankQuery {
    pub page: u32,
}

impl Default for TotalRankQuery {
    fn default() -> Self {
        Self { page: 1 }
    }
}

impl TotalRankQuery {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=MAX_TOTAL_RANK_PAGE).contains(&self.page),
            TotalRankUserError(format!(
                "排行页码须为1–{MAX_TOTAL_RANK_PAGE}；接口未提供总页数"
            ))
        );
        Ok(())
    }
}

pub use crate::utils::error_reply::UserError as TotalRankUserError;

pub struct TotalRankReport {
    pub query: TotalRankQuery,
    pub data: RemoteTotalRankData,
    pub self_uid: Option<String>,
}
