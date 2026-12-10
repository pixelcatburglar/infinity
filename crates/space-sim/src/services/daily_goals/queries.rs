//! Retained daily query adapters and post-assignment view orchestration.
//! Closed row authorization, projection and pagination live in infinity-social;
//! Lua publication admission and actual assignment commit remain upper.
use std::collections::HashMap;
use infinity_service::identity::Identity;
use infinity_social::daily_goals::{queries as business, policy, Error, GoalView, HistoryPage};
use infinity_storage::dao::daily_goals::periods;
use crate::lua::content::PinnedPolicy;
use super::{assignment, Resources};

fn context(resources: &Resources) -> policy::Resources<'_, crate::db::Db, crate::lua::RetainedPolicies> {
    policy::Resources { db: &resources.db, policies: &resources.policies }
}
pub(crate) async fn read_one(resources: &Resources, user: i64, character: i64, id: &str, at: i64) -> Result<business::ReadGoal<PinnedPolicy>, Error> {
    business::read_one(&context(resources), user, character, id, at).await
}
pub(super) async fn load_current_authorized(resources: &Resources, user: i64, character: i64, at: i64, bounds: &periods::Bounds, pins: HashMap<(String, String), PinnedPolicy>) -> Result<Vec<GoalView>, Error> {
    if !resources.config.enabled
        && (periods::get(&resources.db, character, "day", bounds.day_start).await?.is_none()
            || periods::get(&resources.db, character, "month", bounds.month_start).await?.is_none()) {
        return Ok(Vec::new());
    }
    business::load_current_authorized(&context(resources), user, character, at, bounds, pins).await
}
pub(crate) async fn current(resources: &Resources, identity: &Identity, user: i64, at: i64) -> Result<Vec<GoalView>, Error> {
    let outcome = assignment::ensure_at(resources, user, identity.char_id, at, true).await?;
    if let Some(views) = outcome.current { return Ok(views); }
    if resources.config.enabled && (outcome.day.is_none() || outcome.month.is_none()) { return Err(Error::Unavailable); }
    load_current_authorized(resources, user, identity.char_id, at, &outcome.bounds, outcome.pins).await
}
pub(crate) async fn get(resources: &Resources, identity: &Identity, user: i64, id: &str, at: i64) -> Result<GoalView, Error> {
    business::get(&context(resources), identity, user, id, at).await
}
pub(crate) async fn history(resources: &Resources, identity: &Identity, user: i64, size: u32, token: &str, maximum: u32, at: i64) -> Result<HistoryPage, Error> {
    business::history(&context(resources), identity, user, size, token, maximum, at).await
}
