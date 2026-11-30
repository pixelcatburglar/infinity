//! Live fitting and dispatch adapter for GM skill changes consumed by skillsvc.py.
//! Social owns skills, history, queue and free-point mutations; the real World,
//! LoadedHolds and Outbox preserve transaction/actor custody and publication.
//! This module maintains no second GM rule or trained-skill model.
use infinity_social::skills::gm::*;
use infinity_service::call::CallError;
use crate::{client::Client, db::outbox::Outbox, services::effects::online::{self, OnlineChanged}};
use infinity_core::time::filetime_now;
use super::completion;
pub(crate) async fn apply(c: &mut Client, char_id: i64, change: Change) -> Result<(), CallError> {
    let fences = online::capture_online_fences(&c.world, &[char_id]).await;
    let armed = crate::services::combat::loaded::LoadedHolds::arm_online(&c.world, &fences).await?;
    let _lock = infinity_economy::market::lock().await;
    let db = c.db.clone();
    let sde = c.sde.clone();
    let now = filetime_now();
    let world = c.world.clone();
    let _ships = world.lock_ships(&fences.ships().iter().map(|&(_, ship)| ship).collect::<Vec<_>>()).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock_online(&world, armed).await?;
    let settlement = holds.settlement();
    holds.may_execute();
    let result = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
        let sde = sde.clone();
        let fences = fences.clone();
        let settlement = settlement.clone();
        let change = match &change {
            Change::Set(v) => Change::Set(v.clone()), Change::Remove(v) => Change::Remove(v.clone()),
            Change::RemoveAll => Change::RemoveAll, Change::Starters => Change::Starters,
            Change::ResetToStarters => Change::ResetToStarters,
        };
        Box::pin(async move {
            completion::settle_fitting_tx(tx, outbox, char_id, &settlement).await?;
            apply_tx(tx, outbox, &sde, &fences, char_id, change, now).await
        })
    }, |(), outbox| std::future::ready({ let result = online::dispatch_changed((), outbox, c); crate::scheduler::wake(); result })).await;
    holds.finish(&db, &world, result, &[]).await
}

#[cfg(all(test, feature = "tests-skills"))] mod tests;
