//! SaveNewQueue transport and live settlement for characterskills/queue.py.
//! Social owns queue policy, banking and deadlines in the caller's transaction;
//! Event-free queue edits use only the locked character timeline and rates.
//! Due timeline events retain the full World-fence and LoadedHolds boundary.
use infinity_social::skills::training::*;
use infinity_service::{call::CallError, identity::Identity};
use crate::{db::outbox::{Notification, Outbox}, services::effects::online::{self, OnlineChanged}};
use infinity_core::time::filetime_now;
use marshal::Value;
use std::sync::Arc;
use tracing::info;
/// `SaveNewQueue({idx: (typeID, toLevel)}, activate=bool)`: rebuild the queue with timings.
pub(crate) async fn save_queue(identity: &Identity, db: &crate::db::Db, world: &crate::space::World, sde: &Arc<infinity_sde::Sde>, queue: &Value, activate: bool, notify: bool, mut dispatch: impl FnMut(Notification) -> Result<(), CallError> + Send) -> Result<(), CallError> {
    let now = filetime_now();
    let entries = parse_queue(queue)?;
    let char_id = identity.char_id;
    let saved = db.transaction(
        |tx, outbox: &mut Outbox<OnlineChanged>| {
            let entries = entries.clone();
            let sde = sde.clone();
            Box::pin(async move {
                try_save_queue_tx(tx, outbox, &sde, char_id, entries, activate, notify, now).await
            })
        },
        |saved, outbox| {
            if saved { crate::scheduler::wake(); }
            std::future::ready(online::dispatch_entries(saved, outbox, world, &mut dispatch))
        },
    ).await?;
    if saved { return Ok(()); }
    let fences = online::capture_online_fences(world, &[char_id]).await;
    let armed = crate::services::combat::loaded::LoadedHolds::arm_online(world, &fences).await?;
    let _market = infinity_economy::market::lock().await;
    let _ships = world.lock_ships(&fences.ships().iter().map(|&(_, ship)| ship).collect::<Vec<_>>()).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock_online(world, armed).await?;
    let settlement = holds.settlement();
    holds.may_execute();
    let result = db.transaction(
        |tx, outbox: &mut Outbox<OnlineChanged>| {
            let entries = entries.clone();
            let sde = sde.clone();
            let fences = fences.clone();
            let settlement = settlement.clone();
            Box::pin(async move {
                super::completion::settle_fitting_tx(tx, outbox, char_id, &settlement).await?;
                save_queue_tx(tx, outbox, &sde, &fences, char_id, entries, activate, notify, now, Default::default(), &[]).await
            })
        },
        |progress, outbox| {
            for &(type_id, level) in &progress.completed {
                info!(target: "infinity_server::services::skills::training", "character {char_id} finished training skill {type_id} to level {level}");
            }
            crate::scheduler::wake();
            std::future::ready(online::dispatch_entries((), outbox, world, dispatch))
        },
    ).await;
    holds.finish(db, world, result, &[]).await
}

#[cfg(all(test, feature = "tests-skills"))] mod tests;
