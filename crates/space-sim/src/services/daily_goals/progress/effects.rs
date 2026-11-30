//! Daily progress capabilities on the real transaction outbox.
//! Gateway notice encoding and Lua event representation stay in the server;
//! guarded writes and stale snapshot classification are owned by infinity-social.
use infinity_social::daily_goals::{self as daily, progress as domain};
use infinity_service::facts::{FactOrigin, CompletionReason};
use infinity_storage::dao::daily_goals::instances::GoalRow;
use crate::{db::outbox::Outbox, progress::ApplyError};
use super::super::{facts, wire};

pub(super) fn apply_error(error: domain::ApplyError) -> ApplyError {
    match error {
        domain::ApplyError::Reprepare => ApplyError::Reprepare,
        domain::ApplyError::Domain(daily::Error::Internal(error)) => ApplyError::Call(error),
        domain::ApplyError::Domain(error) => ApplyError::Call(infinity_service::call::CallError::Internal(anyhow::anyhow!("daily progress: {error:?}"))),
    }
}
impl domain::Effects for Outbox {
    fn progressed(&mut self, owner: i64, id: &str, progress: u64) -> Result<(), daily::Error> {
        self.notify_gateway(wire::progressed_notice(owner, id, progress)?); Ok(())
    }
    fn completed(&mut self, goal: &GoalRow, snapshot: &daily::GoalSnapshot, reason: CompletionReason, origin: FactOrigin, at: i64) -> Result<(), daily::Error> {
        facts::completed(self, goal, snapshot, reason, origin, at)
    }
    fn completed_notice(&mut self, owner: i64, id: &str) -> Result<(), daily::Error> {
        self.notify_gateway(wire::completed_notice(owner, id)?); Ok(())
    }
}
