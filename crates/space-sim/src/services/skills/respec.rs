//! attributes.py remap transport and real live refresh for remaps and /setattr.
//! Social owns character respec entitlements, banking and queue mutations;
//! World fences, LoadedHolds and the real Outbox remain runtime-owned.
//! This adapter defines no separate attribute or training policy.
use infinity_social::skills::respec::*;
use infinity_service::call::CallError;
use crate::{client::Client, db::{Db, outbox::{dispatch_client, Outbox}}, space::World, services::effects::online::{self, OnlineChanged}};
use infinity_core::time::filetime_now;
use infinity_sde::Sde;
use std::sync::Arc;
use marshal::Value;
pub(super) async fn get(c: &mut Client, char_id: i64) -> Result<Value, CallError> {
    let db = c.db.clone();
    infinity_social::skills::respec::get::<_, Outbox>(&db, char_id, |value, outbox| dispatch_client(value, outbox, c)).await
}
pub(super) async fn apply(c: &mut Client, char_id: i64, input: &Value) -> Result<Value, CallError> {
    let bases = parse(input).map_err(invalid_error)?;
    let now = filetime_now();
    let db = c.db.clone();
    let sde = c.sde.clone();
    let fences = online::capture_online_fences(&c.world, &[char_id]).await;
    let armed = crate::services::combat::loaded::LoadedHolds::arm_online(&c.world, &fences).await?;
    let _market = infinity_economy::market::lock().await;
    let world = c.world.clone();
    let _ships = world.lock_ships(&fences.ships().iter().map(|&(_, ship)| ship).collect::<Vec<_>>()).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock_online(&world, armed).await?;
    let settlement = holds.settlement();
    holds.may_execute();
    let result = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
        let sde = sde.clone();
        let fences = fences.clone();
        let settlement = settlement.clone();
        Box::pin(async move {
            super::completion::settle_fitting_tx(tx, outbox, char_id, &settlement).await?;
            apply_tx(tx, outbox, &sde, &fences, char_id, &bases, ChangeKind::Remap, now).await
        })
    }, |value, outbox| std::future::ready({
        crate::scheduler::wake();
        online::dispatch_changed(value, outbox, c)
    })).await;
    holds.finish(&db, &world, result, &[]).await
}

/// `/setattr`: set all five base attributes of any character, returning the
/// integer base that was written. Works on online and offline targets alike.
pub(crate) async fn gm_set_attributes(db: &Db, world: &World, sde: &Arc<Sde>, character: i64, value: f64) -> Result<i32, CallError> {
    let bases = [rounded_gm_base(value)?; 5];
    let fences = online::capture_online_fences(world, &[character]).await;
    let armed = crate::services::combat::loaded::LoadedHolds::arm_online(world, &fences).await?;
    let _market = infinity_economy::market::lock().await;
    let now = filetime_now();
    let _ships = world.lock_ships(&fences.ships().iter().map(|&(_, ship)| ship).collect::<Vec<_>>()).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock_online(world, armed).await?;
    let settlement = holds.settlement();
    holds.may_execute();
    let result = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
        let sde = sde.clone();
        let fences = fences.clone();
        let settlement = settlement.clone();
        Box::pin(async move {
            super::completion::settle_fitting_tx(tx, outbox, character, &settlement).await?;
            apply_tx(tx, outbox, &sde, &fences, character, &bases, ChangeKind::Gm, now).await
        })
    }, |_, outbox| std::future::ready({
        let result = online::dispatch_changed_world((), outbox, world);
        crate::scheduler::wake();
        result
    })).await;
    holds.finish(db, world, result, &[]).await?;
    Ok(bases[0])
}

#[cfg(all(test, feature = "tests-skills"))] mod tests;
