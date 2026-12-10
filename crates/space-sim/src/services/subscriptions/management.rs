//! Authorized account-level grade grants and their post-commit notifications.
//! Writes `game.account_clone_grades`, `game.account_clone_grade_audit` and
//! `game.jobs`, skills and fitting atomically, then publishes character and account changes.
//! Client grade notifications follow `omega/client/clone_grade_svc.py`.
//! These administrative grants do not process payments or subscription commerce.
use crate::{db::Db, space::World};
use infinity_service::call::CallError;
use infinity_core::time::filetime_now;
use infinity_social::subscriptions::management;

pub(crate) async fn set(db: &Db, world: &std::sync::Arc<World>, actor_user: i64, actor_roles: i64, target_user: i64, grade: i16, duration: Option<i64>, grace_secs: i64) -> Result<(), CallError> {
    // This is an account operation; character selection is neither required nor authority.
    management::authorize(actor_roles)?;
    let now = filetime_now();
    let changed = super::training::apply(db, world, target_user, now, super::training::Change::Grant { actor: actor_user, grade, duration, grace_secs }).await?;
    if changed {
        if let Err(error) = crate::services::daily_goals::qualification::changed(world, target_user, now).await {
            tracing::warn!(target: "infinity_server::services::subscriptions::management", user = target_user, ?error, "daily qualification refresh after grade grant failed");
        }
    }
    Ok(())
}
