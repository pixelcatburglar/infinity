//! Durable corporation vote close runtime bridge for the corporation voting UI.
//! Uses stored case classification and retained Lua policy to choose the original
//! economic lock and action window. The real managed transaction calls the complete
//! infinity-social admission/close business; dispatch and scheduler wake stay here.

use infinity_core::time::{filetime_now};
use super::*;
use infinity_storage::dao::corporations::votes as dao;
use crate::scheduler;
use infinity_storage::jobs::Job;
use infinity_social::corps::{vote_close as business, vote_request};
use std::{future::Future, pin::Pin};


/// Seed a close job for every unclosed case at boot; dead jobs are revived and
/// live ones keep their lease.
pub(crate) async fn seed(db: &Db) -> Result<(), CallError> {
    let _market = infinity_economy::market::lock().await;
    let now = filetime_now();
    db.transaction(|tx, _: &mut Outbox| Box::pin(async move {
        business::seed_in(tx, now).await
    }), |value, _: Outbox| std::future::ready({ scheduler::wake(); Ok(value) })).await
}


pub(crate) fn handle(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let id: i64 = serde_json::from_str(&job.payload)?;
        let Some(kind) = dao::case(&db, id).await?.map(|case| case.vote_type) else { return Ok(()) };
        let window = if kind == vote_request::VOTE_GENERAL { 0 } else {
            let policy = crate::services::alliances::policy::prepare().map_err(|error| anyhow::anyhow!("{error:?}"))?;
            crate::services::alliances::policy::rules(&policy).map_err(|error| anyhow::anyhow!("{error:?}"))?.action_window_ticks
        };
        // Read-only classification picks the lock before the transaction; the case
        // itself is locked only after admission inside it.
        let _market = if kind == vote_request::VOTE_GENERAL {
            None
        } else {
            Some(infinity_economy::market::lock().await)
        };
        let sde = Arc::clone(world.sde());
        db.transaction(|tx, outbox: &mut Outbox| {
            let sde = Arc::clone(&sde);
            Box::pin(async move {
                business::close_admitted(tx, &sde, outbox, id, kind, window, filetime_now).await
            })
        }, |value, outbox| std::future::ready({
            let result = dispatch_world(value, outbox, &world);
            scheduler::wake();
            result
        })).await.map_err(|error| match error {
            CallError::Internal(error) => error,
            CallError::User { msg, .. } => anyhow::anyhow!("vote close refused: {msg}"),
        })
    })
}
