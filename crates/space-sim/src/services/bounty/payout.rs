//! Durable player-bounty payouts for killmails, using game.bounties and game.bounty_payouts.
//! Mirrors the client bounty payout event; NPC bounties are handled elsewhere.
use {infinity_storage::{jobs::Job, Executor}, crate::{db::{Db, outbox::{dispatch_world, Outbox}}, scheduler, space::World}};
use infinity_core::time::filetime_now;
use infinity_service::call::{db_err, CallError};
use infinity_economy::market;
use infinity_economy::bounty::{Payload, payout_in};
use std::{future::Future, pin::Pin, sync::Arc};

pub(in crate::services) const KIND: &str = "bounty-payout";

pub(in crate::services) async fn schedule(ex: &(impl Executor + ?Sized), payload: Payload, now: i64) -> Result<(), CallError> {
    let job = Job { id: format!("{KIND}:{}", payload.killmail_id), kind: KIND.into(), due_at: now,
        payload: serde_json::to_string(&payload).map_err(db_err)? };
    scheduler::schedule(ex, &job).await.map_err(db_err)?;
    Ok(())
}

pub(in crate::services) fn handle(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let payload: Payload = serde_json::from_str(&job.payload)?;
        let _lock = market::lock().await;
        let now = filetime_now();
        let result = db.transaction(|tx, outbox: &mut Outbox| {
            let payload = payload.clone();
            Box::pin(async move {
                payout_in(tx, outbox, &payload, now).await
            })
        }, |value, outbox| async move { dispatch_world(value, outbox, &world) }).await;
        result.map_err(|error| match error {
            CallError::Internal(error) => error,
            CallError::User { msg, .. } => anyhow::anyhow!("bounty payout refused: {msg}"),
        })
    })
}
