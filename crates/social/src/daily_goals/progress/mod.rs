//! Daily progress domain inputs and stale-snapshot outcomes.
//! Committed source envelopes are projected by the upper progress driver; virtual
//! state, guarded persistence and completion decisions stay in this crate.
pub mod state;
pub mod apply;
pub mod prepare;
pub mod admin;
pub mod payment;
use infinity_core::binary_amount::BinaryAmount;
use infinity_service::facts::{FactOrigin, CompletionReason};
use super::{policy::FactInput, Error, GoalSnapshot};
use infinity_storage::dao::daily_goals::instances::GoalRow;

#[derive(Debug, PartialEq, Eq)]
pub enum Increment { Units(u64), Hp(BinaryAmount) }
#[derive(Debug, PartialEq, Eq)]
pub struct Slice { pub occurred_at: i64, pub amount: Increment }
#[derive(Debug)]
pub struct Fact { pub character: i64, pub input: FactInput, pub slices: Vec<Slice> }

#[derive(Debug)]
pub enum ApplyError { Reprepare, Domain(Error) }
impl From<infinity_storage::Error> for ApplyError { fn from(error: infinity_storage::Error) -> Self { Self::Domain(error.into()) } }
impl From<Error> for ApplyError { fn from(error: Error) -> Self { Self::Domain(error) } }

/// Queue into the real caller-owned outbox; implementations never dispatch here.
pub trait Effects {
    fn progressed(&mut self, owner: i64, id: &str, progress: u64) -> Result<(), Error>;
    fn completed(&mut self, goal: &GoalRow, snapshot: &GoalSnapshot, reason: CompletionReason, origin: FactOrigin, at: i64) -> Result<(), Error>;
    fn completed_notice(&mut self, owner: i64, id: &str) -> Result<(), Error>;
}
