//! Daily-goal frozen assignment, views, progress and settlement business.
//! Mirrors dailygoals/client utilities over game daily-goal rows and retained policy inputs.
//! Lua execution, gateway transport, live sessions and durable progress driving remain upper.
pub mod model;
pub mod policy;
pub mod ids;
pub mod frozen;
pub mod assignment;
pub mod queries;
pub mod progress;
pub mod redeem;
pub mod payments;
pub mod admin;
pub mod activation;
pub mod facts;
pub mod rollover;

use serde::{Deserialize, Serialize};
use infinity_storage::dao::daily_goals::{instances::GoalRow, rewards::RewardRow};
use infinity_service::call::CallError;
use model::Template;

/// Server-owned namespace of the daily authored content package.
pub const DAILY_GOALS_NAMESPACE: &str = "daily_goals";

#[derive(Debug)]
pub enum Error { Invalid, Unauthenticated, Missing, Forbidden, Unavailable, Internal(CallError) }
impl From<infinity_storage::Error> for Error {
    fn from(error: infinity_storage::Error) -> Self { Self::Internal(error.into()) }
}
impl From<CallError> for Error {
    fn from(error: CallError) -> Self {
        match error { CallError::User { .. } => Self::Forbidden, other => Self::Internal(other) }
    }
}
impl From<anyhow::Error> for Error {
    fn from(error: anyhow::Error) -> Self { Self::Internal(error.into()) }
}
impl infinity_storage::transaction::TransactionError for Error {
    fn is_retryable_transaction(&self) -> bool {
        match self { Self::Internal(error) => infinity_storage::transaction::TransactionError::is_retryable_transaction(error), _ => false }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageRefs { pub name: u64, pub description: u64, pub help: u64 }
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalSnapshot { pub template: Template, pub messages: MessageRefs, pub assigner: i64 }
pub struct GoalView { pub goal: GoalRow, pub snapshot: GoalSnapshot, pub rewards: Vec<RewardRow>, pub current_omega: bool }
pub struct HistoryPage { pub ids: Vec<String>, pub next_token: String }
