//! Real-runtime adapter for the shared QA daily planner.
//! Frozen state planning is lower; this adapter only borrows the real retained resources.
use infinity_social::daily_goals::{policy, progress::admin as business, Error};
use super::super::Resources;
pub(crate) async fn prepare(resources: &Resources, user: i64, owner: i64, id: &str, amount: u64, at: i64) -> Result<business::PreparedQa<crate::lua::content::PinnedPolicy>, Error> {
    if !resources.config.enabled { return Err(Error::Forbidden); }
    business::prepare(&policy::Resources { db: &resources.db, policies: &resources.policies }, user, owner, id, amount, at).await
}
