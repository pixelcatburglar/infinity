//! Authorized account-level grade grants and their post-commit notifications.
//! Writes `game.account_clone_grades`, `game.account_clone_grade_audit` and
//! `game.jobs` atomically, then notifies the active account sender after commit.
//! Client grade notifications follow `omega/client/clone_grade_svc.py`.
//! These administrative grants do not process payments or subscription commerce.
use crate::{db::{outbox::{dispatch_world, Outbox}, Db}, scheduler, space::World};
use infinity_service::call::CallError;
use infinity_core::time::filetime_now;
use infinity_social::subscriptions::management;

pub(crate) async fn set(db: &Db, world: &std::sync::Arc<World>, actor_user: i64, actor_roles: i64, target_user: i64, grade: i16, duration: Option<i64>, grace_secs: i64) -> Result<(), CallError> {
    // This is an account operation; character selection is neither required nor authority.
    management::authorize(actor_roles)?;
    let now = filetime_now();
    let changed = db.transaction(
        |tx, outbox: &mut Outbox| Box::pin(async move {
            management::grant_tx(tx, outbox, actor_user, target_user, grade, duration, grace_secs, now).await
        }),
        |value, outbox| std::future::ready({ let result = dispatch_world(value, outbox, world); scheduler::wake(); result }),
    ).await?;
    if changed {
        if let Err(error) = crate::services::daily_goals::qualification::changed(world, target_user, now).await {
            tracing::warn!(target: "infinity_server::services::subscriptions::management", user = target_user, ?error, "daily qualification refresh after grade grant failed");
        }
    }
    Ok(())
}
