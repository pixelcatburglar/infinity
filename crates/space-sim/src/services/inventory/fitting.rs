//! Saved-fit apply and strip on a bound ship inventory (`invInventory`
//! `StripFitting`/`FitFitting`), mirroring `invCache.py:782-791` and
//! `fittingSvc.py:554-643`. Both operations are NPC-station only, bound to the
//! caller's own assembled ship in the same station hangar.
//!
//! `StripFitting` unloads every ordinary fitting slot with its charges into
//! the station hangar; rigs, subsystems, hidden modifiers, cargo and other
//! bays stay. The hull's insurance, assembly and damage state are untouched.
//! `FitFitting` computes a deterministic delta against the current fit,
//! displaces mismatched ordinary-slot occupants under the same unfit rules,
//! consumes candidate hangar items once each and returns aggregated
//! `(typeID, missing)` pairs. Every write happens inside one transaction under
//! the economy lock; refusals roll the whole request back without changes.

pub(in crate::services) mod application;
pub(in crate::services) mod parsing;
pub(in crate::services) mod planning;
pub(super) mod removal;

use std::sync::Arc;

use infinity_core::messages;
use marshal::Value;
use crate::client::Client;
use crate::db::outbox::Outbox;
use crate::services::{combat}; use infinity_service::call::{notify_error, Call, CallError, CallResult};
use crate::services::effects::online::{self, OnlinePolicy};
use crate::services::inventory::access::Container;
use crate::services::inventory::movement::{dispatch_move, MoveEffect};

fn refuse() -> CallError { notify_error(messages::inventory::FIT_REQUEST_INVALID) }

/// `StripFitting()` takes no args and returns None after the commit.
pub(super) async fn strip(c: &mut Client, container: &Container, call: &Call<'_>) -> CallResult {
    if !call.args.is_empty() || !parsing::kwargs_empty(call.kwargs) { return Err(refuse()); }
    let Container::Item(ship) = container else { return Err(refuse()) };
    let char_id = c.session.int("charid").unwrap_or(0);
    let Some(station) = c.session.int("stationid") else { return Err(refuse()) };
    let sde = Arc::clone(&c.sde);
    if sde.map.station(station).is_none() { return Err(refuse()); }
    let policy = OnlinePolicy::from_identity(&infinity_service::identity::Identity::from_session(&c.session), c.notify_tx.clone())?;
    let fences = online::capture_online_fences(&c.world, &[char_id]).await;
    let engaged = fences.membership(*ship).map(|(system, _)| (system, *ship)).into_iter().collect::<Vec<_>>();
    let armed = combat::loaded::LoadedHolds::arm(&c.world, &engaged, notify_error(messages::fitting::CHARGES_SETTLING)).await?;
    let _lock = infinity_economy::market::lock().await;
    let _ship = if engaged.is_empty() { None } else { Some(c.world.lock_ship(*ship).await) };
    let mut holds = combat::loaded::LoadedHolds::lock(&c.world, armed, notify_error(messages::fitting::CHARGES_SETTLING)).await?;
    let settle = holds.settlement();
    let held = holds.held(*ship);
    holds.may_execute();
    let db = c.db.clone();
    let world = c.world.clone();
    let ship = *ship;
    let result = db.transaction(
        move |tx, outbox: &mut Outbox<MoveEffect>| {
            let sde = sde.clone();
            let settle = settle.clone();
            let policy = policy.clone();
            let fences = fences.clone();
            Box::pin(async move {
                let seeds = application::strip(tx, &sde, outbox, ship, char_id, station, &policy, &fences, held, &settle).await?;
                Ok(seeds)
            })
        },
        |value, outbox| { let c = &*c; async move {
            dispatch_move(value, outbox, &world, |n| online::dispatch_notification(n, &world, &c.notify_tx, c.session.int("charid")))
        } },
    ).await;
    let seeds = match &result { Ok(seeds) => vec![(ship, seeds.clone())], _ => Vec::new() };
    holds.finish(&db, &c.world, result, &seeds).await.map(|_| Value::None)
}

/// `FitFitting(shipID, shipTypeID, itemsByType, locationID, KeyVal,
/// cargoItemsByType, fitRigs)` returns a list of `(typeID, quantity)` tuples
/// for the demand the current stock could not satisfy.
pub(super) async fn fit(c: &mut Client, container: &Container, call: &Call<'_>) -> CallResult {
    let parsed = parsing::parse(call)?;
    let Container::Item(bound) = container else { return Err(refuse()) };
    if *bound != parsed.ship_id { return Err(refuse()); }
    let char_id = c.session.int("charid").unwrap_or(0);
    if char_id == 0 || c.session.int("shipid") != Some(parsed.ship_id) { return Err(refuse()); }
    let Some(station) = c.session.int("stationid") else { return Err(refuse()) };
    let sde = Arc::clone(&c.sde);
    if sde.map.station(station).is_none() || parsed.source_location != station { return Err(refuse()); }
    let policy = OnlinePolicy::from_identity(&infinity_service::identity::Identity::from_session(&c.session), c.notify_tx.clone())?;
    let fences = online::capture_online_fences(&c.world, &[char_id]).await;
    let ship = parsed.ship_id;
    let engaged = fences.membership(ship).map(|(system, _)| (system, ship)).into_iter().collect::<Vec<_>>();
    let armed = combat::loaded::LoadedHolds::arm(&c.world, &engaged, notify_error(messages::fitting::CHARGES_SETTLING)).await?;
    let _lock = infinity_economy::market::lock().await;
    let _ship = if engaged.is_empty() { None } else { Some(c.world.lock_ship(ship).await) };
    let mut holds = combat::loaded::LoadedHolds::lock(&c.world, armed, notify_error(messages::fitting::CHARGES_SETTLING)).await?;
    let settle = holds.settlement();
    let held = holds.held(ship);
    holds.may_execute();
    let db = c.db.clone();
    let world = c.world.clone();
    let parsed = Arc::new(parsed);
    let result = db.transaction(
        move |tx, outbox: &mut Outbox<MoveEffect>| {
            let sde = sde.clone();
            let settle = settle.clone();
            let policy = policy.clone();
            let fences = fences.clone();
            let parsed = parsed.clone();
            Box::pin(async move {
                let (missing, seeds) = application::fit(tx, &sde, outbox, parsed.as_ref(), char_id, station, &policy, &fences, held, &settle, false).await?;
                Ok((missing, seeds))
            })
        },
        |value, outbox| { let c = &*c; async move {
            dispatch_move(value, outbox, &world, |n| online::dispatch_notification(n, &world, &c.notify_tx, c.session.int("charid")))
        } },
    ).await;
    let seeds = match &result { Ok((_, seeds)) => vec![(ship, seeds.clone())], _ => Vec::new() };
    let (missing, _) = holds.finish(&db, &c.world, result, &seeds).await?;
    Ok(Value::List(missing.iter().map(|&(type_id, qty)| Value::tuple([Value::Int(i64::from(type_id)), Value::Int(qty)])).collect()))
}

#[cfg(all(test, feature = "tests-inventory"))]
pub(in crate::services) mod tests;
