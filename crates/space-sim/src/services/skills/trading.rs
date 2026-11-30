//! skillsvc.py injector/extractor transport and live fitting custody.
//! Social owns item authority, SP yields, queue writes and closed quotes;
//! World fences and LoadedHolds settle the existing actor state before mutation.
//! There is no second inventory, SP model or dispatch queue here.
use infinity_social::skills::trading::*;
use infinity_service::call::CallError;
use crate::{db::outbox::Outbox, services::effects::online::{self, OnlineChanged}};
use marshal::Value;
pub(super) async fn quote(c: &crate::client::Client, char_id: i64, args: &[Value]) -> Result<Value, CallError> {
    infinity_social::skills::trading::quote::<_, Outbox>(&c.db, &c.sde, char_id, args).await
}

pub(super) async fn inject(c: &mut crate::client::Client, char_id: i64, args: &[Value], check: bool) -> Result<Value, CallError> {
    let id = args.first().and_then(Value::as_int).ok_or_else(refusal)?;
    let quantity = args.get(1).and_then(Value::as_int).ok_or_else(refusal)?;
    let now = infinity_core::time::filetime_now();
    let ship = c.session.int("shipid");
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
        let sde = sde.clone();
        let fences = fences.clone();
        let settlement = settlement.clone();
        Box::pin(async move {
            super::completion::settle_fitting_tx(tx, outbox, char_id, &settlement).await?;
            let cargo_changed = inject_tx(tx, outbox, &sde, &fences, char_id, ship, id, quantity, now, check).await?;
            if cargo_changed { settlement.refresh_cargo_on_commit(outbox); }
            Ok(Value::None)
        })
    }, |value, outbox| std::future::ready({ crate::scheduler::wake(); online::dispatch_changed(value, outbox, c) })).await;
    holds.finish(&db, &world, result, &[]).await
}

pub(super) async fn convert(c: &mut crate::client::Client, char_id: i64, args: &[Value], split: bool) -> Result<Value, CallError> {
    let id = args.first().and_then(Value::as_int).ok_or_else(refusal)?;
    let quantity = args.get(1).and_then(Value::as_int).ok_or_else(refusal)?;
    let ship = c.session.int("shipid");
    let now = infinity_core::time::filetime_now();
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
        let sde = sde.clone();
        let fences = fences.clone();
        let settlement = settlement.clone();
        Box::pin(async move {
            super::completion::settle_fitting_tx(tx, outbox, char_id, &settlement).await?;
            let cargo_changed = convert_tx(tx, outbox, &sde, &fences, char_id, ship, id, quantity, now, split).await?;
            if cargo_changed { settlement.refresh_cargo_on_commit(outbox); }
            Ok(Value::None)
        })
    }, |value, outbox| std::future::ready({ crate::scheduler::wake(); online::dispatch_changed(value, outbox, c) })).await;
    holds.finish(&db, &world, result, &[]).await
}

/// The opaque client token has no local verifier; the session and item authority
/// protect this operation, not token authentication.
pub(super) async fn extract(c: &mut crate::client::Client, char_id: i64, args: &[Value]) -> Result<Value, CallError> {
    let (id, selected) = parse_extraction(args)?;
    let ship = c.session.int("shipid");
    let now = infinity_core::time::filetime_now();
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
        let selected = selected.clone();
        let sde = sde.clone();
        let fences = fences.clone();
        let settlement = settlement.clone();
        Box::pin(async move {
            super::completion::settle_fitting_tx(tx, outbox, char_id, &settlement).await?;
            let cargo_changed = extract_tx(tx, outbox, &sde, &fences, char_id, ship, id, now, &selected).await?;
            if cargo_changed { settlement.refresh_cargo_on_commit(outbox); }
            Ok(Value::None)
        })
    }, |value, outbox| std::future::ready({ crate::scheduler::wake(); online::dispatch_changed(value, outbox, c) })).await;
    holds.finish(&db, &world, result, &[]).await
}

#[cfg(all(test, feature = "tests-skills"))] mod tests;
