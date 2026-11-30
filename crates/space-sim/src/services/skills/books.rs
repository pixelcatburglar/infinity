//! Live fitting settlement and transport for skillsvc.py book injection/training.
//! Canonical social business writes skills, books and queue state through Db;
//! World fences and LoadedHolds preserve the existing actor custody boundary.
//! This adapter supplies no independent learning rules or notification queue.
use infinity_social::skills::books::*;
use infinity_social::skills::trading::refusal;
use infinity_service::call::CallError;
use crate::{client::Client, db::outbox::Outbox, services::effects::online::{self, OnlineChanged}};
use infinity_core::time::filetime_now;
use marshal::Value;
pub(crate) async fn inject(c: &mut Client, args: &[Value]) -> Result<Value, CallError> {
    let values = args.first().and_then(Value::items).ok_or_else(refusal)?;
    let mut ids: Vec<_> = values.iter().map(|v| v.as_int().ok_or_else(refusal)).collect::<Result<_, _>>()?;
    if ids.is_empty() { return Err(refusal()); }
    ids.sort_unstable();
    if ids.windows(2).any(|pair| pair[0] == pair[1]) { return Err(refusal()); }
    let char_id = c.session.int("charid").unwrap_or(0);
    let ship = c.session.int("shipid");
    let now = filetime_now();
    let fences = online::capture_online_fences(&c.world, &[char_id]).await;
    let armed = crate::services::combat::loaded::LoadedHolds::arm_online(&c.world, &fences).await?;
    let _lock = infinity_economy::market::lock().await;
    let db = c.db.clone();
    let sde = c.sde.clone();
    let world = c.world.clone();
    let _ships = world.lock_ships(&fences.ships().iter().map(|&(_, ship)| ship).collect::<Vec<_>>()).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock_online(&world, armed).await?;
    let settlement = holds.settlement();
    holds.may_execute();
    let result = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
        let (sde, ids, fences, settlement) = (sde.clone(), ids.clone(), fences.clone(), settlement.clone());
        Box::pin(async move {
            super::completion::settle_fitting_tx(tx, outbox, char_id, &settlement).await?;
            let cargo_changed = inject_tx(tx, outbox, &sde, &fences, char_id, ship, &ids, now, None).await?;
            if cargo_changed { settlement.refresh_cargo_on_commit(outbox); }
            Ok(Value::None)
        })
    }, |value, outbox| std::future::ready({ crate::scheduler::wake(); online::dispatch_changed(value, outbox, c) })).await;
    holds.finish(&db, &world, result, &[]).await
}

/// skillsvc.py Train: inject the accessible book and replace the active queue.
pub(super) async fn start_training(c: &mut Client, char_id: i64, args: &[Value]) -> Result<Value, CallError> {
    let id = args.first().and_then(Value::as_int).ok_or_else(refusal)?;
    let location = args.get(1).and_then(Value::as_int).ok_or_else(refusal)?;
    let ship = c.session.int("shipid");
    let now = filetime_now();
    let fences = online::capture_online_fences(&c.world, &[char_id]).await;
    let armed = crate::services::combat::loaded::LoadedHolds::arm_online(&c.world, &fences).await?;
    let _lock = infinity_economy::market::lock().await;
    let db = c.db.clone();
    let sde = c.sde.clone();
    let world = c.world.clone();
    let _ships = world.lock_ships(&fences.ships().iter().map(|&(_, ship)| ship).collect::<Vec<_>>()).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock_online(&world, armed).await?;
    let settlement = holds.settlement();
    holds.may_execute();
    let result = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
        let (sde, fences, settlement) = (sde.clone(), fences.clone(), settlement.clone());
        Box::pin(async move {
            super::completion::settle_fitting_tx(tx, outbox, char_id, &settlement).await?;
            let cargo_changed = inject_tx(tx, outbox, &sde, &fences, char_id, ship, &[id], now, Some(location)).await?;
            if cargo_changed { settlement.refresh_cargo_on_commit(outbox); }
            Ok(Value::None)
        })
    }, |value, outbox| std::future::ready({ crate::scheduler::wake(); online::dispatch_changed(value, outbox, c) })).await;
    holds.finish(&db, &world, result, &[]).await
}

#[cfg(all(test, feature = "tests-skills"))] mod tests;
