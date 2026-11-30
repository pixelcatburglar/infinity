//! A single revision-fenced durable job at the end of each finite grace period.
//! Reads and updates `game.account_clone_grades`, records expiry in
//! `game.account_clone_grade_audit`, and uses `game.jobs` for durable delivery.
//! Revision and deadline fences guard replay; only grace expiry changes the
//! effective grade, with no separate transition at `omega_until`. Client grade
//! notifications follow `omega/client/clone_grade_svc.py`.
use std::{future::Future, pin::Pin, sync::Arc};
use crate::{db::{outbox::{dispatch_world, Outbox}, Db}, scheduler, space::World};
use infinity_storage::jobs::Job;
use infinity_service::call::CallError;
use infinity_core::time::filetime_now;
use infinity_social::subscriptions::deadlines;

pub(crate) fn handle(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let Some(payload) = deadlines::payload(&job)? else { return Ok(()); };
        let now = filetime_now();
        let result: Result<bool, CallError> = db.transaction(
            |tx, outbox: &mut Outbox| {
                let payload = payload;
                Box::pin(async move { deadlines::expire_tx(tx, outbox, payload, now).await })
            },
            |value, outbox| std::future::ready({ let result = dispatch_world(value, outbox, &world); scheduler::wake(); result }),
        ).await;
        let changed = result.map_err(|error| anyhow::anyhow!("clone-grade expiry failed: {error:?}"))?;
        if changed {
            if let Err(error) = crate::services::daily_goals::qualification::changed(&world, payload.user, now).await {
                tracing::warn!(target: "infinity_server::services::subscriptions::deadlines", user = payload.user, ?error, "daily qualification refresh after grade expiry failed");
            }
        }
        Ok(())
    })
}

pub async fn recover(db: &Db) -> Result<(), CallError> {
    deadlines::recover(db).await?;
    scheduler::wake();
    Ok(())
}
