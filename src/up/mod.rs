pub mod command;
pub(crate) mod pool_card;

pub use crate::integrations::public_content::pools::PoolRecord;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PoolKind {
    Characters,
    Weapons,
}

impl PoolKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Characters => "角色",
            Self::Weapons => "武器",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolQuery {
    pub kind: PoolKind,
    pub star: u8,
}
