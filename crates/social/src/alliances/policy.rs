//! Immutable authored alliance governance values consumed by closed business policy.
//! The upper Lua compiler validates and pins these values before transactions.
use infinity_core::isk::IskAmount;
#[derive(Clone, Copy)]
pub enum Voting { OneMemberStrictMajority }
impl Voting {
    pub fn elects(self, backing: i64, total: i64) -> bool {
        match self { Self::OneMemberStrictMajority => backing > total / 2 }
    }
}
#[derive(Clone, Copy)]
pub enum Succession { RetainOrOldestContinuousMember }
#[derive(Clone, Copy)]
pub struct Policy {
    pub creation_fee: IskAmount,
    pub maintenance_fee: IskAmount,
    pub maintenance_creditor: i64,
    pub period_ticks: i64,
    pub grace_ticks: i64,
    pub ceo_share_percent: i64,
    pub action_window_ticks: i64,
    pub voting: Voting,
    pub succession: Succession,
}
