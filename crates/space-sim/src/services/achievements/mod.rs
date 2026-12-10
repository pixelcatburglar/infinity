//! Durable achievement state, scoring and earned reward claims.
//! Mirrors achievement request_messenger.py; definitions remain in Sde and
//! dynamic state uses game.achievement_* with the shared progress receipts.
//! Unsupported gameplay producers do not synthesize contributions.
pub(crate) mod admin;
pub mod progress;
pub(crate) mod queries;
pub(crate) mod rewards;
pub(crate) mod state;
pub(crate) mod source;

use std::collections::{BTreeMap, BTreeSet};
use infinity_storage::transaction::TransactionError;
pub(crate) type Uuid = infinity_content::achievements::Id;
pub(crate) type Checklist = BTreeMap<String, BTreeSet<String>>;
#[derive(Clone, Debug)]
pub(crate) enum Progress { Cumulative(u64), Checklist(Checklist) }
#[derive(Clone, Debug)]
pub(crate) struct ReachedMilestone { pub milestone: Uuid, pub reached_at: i64, pub category_points_awarded: u32 }
#[derive(Clone, Debug)]
pub(crate) struct CategoryReachedMilestone { pub milestone: Uuid, pub reached_at: i64 }
pub(crate) struct AchievementState { pub completed_at: Option<i64>, pub progress: Progress, pub reached_milestones: Vec<ReachedMilestone> }
pub(crate) struct CategoryState { pub score: u32, pub reached_milestones: Vec<CategoryReachedMilestone> }
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub(crate) enum RewardSource { Achievement { achievement: Uuid, milestone: Uuid }, Category { category: Uuid, milestone: Uuid } }
impl RewardSource {
    pub(crate) fn parts(&self) -> (i16, &Uuid, &Uuid) {
        match self { Self::Achievement { achievement, milestone } => (0, achievement, milestone), Self::Category { category, milestone } => (1, category, milestone) }
    }
}
pub(crate) struct UnclaimedReward { pub source: RewardSource, pub rewards: Vec<Uuid> }
#[derive(Clone)]
pub(crate) enum AdminProgress { Cumulative(u64), Checklist(Checklist), Set(u64) }
#[derive(Clone)]
pub(crate) enum AdminCommand { ResetAll, Reset(Uuid), Complete(Uuid), AddProgress { achievement: Uuid, progress: AdminProgress } }
#[derive(Debug)]
pub(crate) enum Error { BadRequest, Forbidden, NotFound, Conflict, AlreadyClaimed, Database(infinity_storage::Error), Internal(anyhow::Error) }
impl From<infinity_storage::Error> for Error { fn from(error: infinity_storage::Error) -> Self { Self::Database(error) } }
impl From<anyhow::Error> for Error { fn from(error: anyhow::Error) -> Self { Self::Internal(error) } }
impl TransactionError for Error {
    fn is_retryable_transaction(&self) -> bool {
        match self {
            Self::Database(error) => error.is_retryable_transaction(),
            Self::Internal(error) => error.chain().any(|cause|
                cause.downcast_ref::<infinity_storage::Error>().is_some_and(TransactionError::is_retryable_transaction)
                    || cause.downcast_ref::<tokio_postgres::Error>().is_some_and(infinity_storage::transaction::retryable_postgres)),
            _ => false,
        }
    }
}
impl From<infinity_service::call::CallError> for Error {
    fn from(error: infinity_service::call::CallError) -> Self {
        match error { infinity_service::call::CallError::Internal(error) => Self::Internal(error), infinity_service::call::CallError::User { .. } => Self::Conflict }
    }
}
