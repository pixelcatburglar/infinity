//! Implant/booster transport and real live custody for invItemFunctions.py.
//! Social owns game.items/brain mutations and timing; this adapter captures
//! World fences, random draws and loaded-hold settlement before the transaction.
//! No alternate Fit, booster policy or delivery queue is maintained here.
use infinity_social::skills::brain_items::*;
use infinity_social::skills::trading::refusal;
use infinity_service::{call::{db_err, CallResult}, items::load_items};
use infinity_storage::dao::items::loading::ItemQuery;
use crate::{client::Client, db::outbox::Outbox, services::effects::online::{self, OnlineChanged}};
use infinity_core::time::filetime_now;
use marshal::Value;
use super::completion;
async fn activate(c: &mut Client, args: &[Value], booster: bool) -> CallResult {
    if args.len() != if booster { 2 } else { 1 } { return Err(refusal()); }
    let item_id = args[0].as_int().filter(|id| *id > 0).ok_or_else(refusal)?;
    let location = if booster { Some(args[1].as_int().filter(|id| *id > 0).ok_or_else(refusal)?) } else { None };
    let char_id = c.session.int("charid").filter(|id| *id > 0).ok_or_else(refusal)?;
    let ship = c.session.int("shipid");
    let now = filetime_now();
    let fences = online::capture_online_fences(&c.world, &[char_id]).await;
    let armed = crate::services::combat::loaded::LoadedHolds::arm_online(&c.world, &fences).await?;
    let _lock = infinity_economy::market::lock().await;
    let db = c.db.clone();
    let sde = c.sde.clone();
    let draws = if booster {
        let item = load_items(&db, &sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refusal)?;
        candidates(&sde, item.type_id).into_iter().map(|(effect, _)| (effect, crate::services::rand01())).collect::<Vec<_>>()
    } else { Vec::new() };
    let world = c.world.clone();
    let _ships = world.lock_ships(&fences.ships().iter().map(|&(_, ship)| ship).collect::<Vec<_>>()).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock_online(&world, armed).await?;
    let settlement = holds.settlement();
    holds.may_execute();
    let result = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
        let (sde, draws, fences, settlement) = (sde.clone(), draws.clone(), fences.clone(), settlement.clone());
        Box::pin(async move {
            completion::settle_fitting_tx(tx, outbox, char_id, &settlement).await?;
            let cargo_changed = activate_tx(tx, outbox, &sde, &fences, char_id, ship, item_id, location, now, &draws, booster).await?;
            if cargo_changed { settlement.refresh_cargo_on_commit(outbox); }
            Ok(Value::None)
        })
    }, |value, outbox| std::future::ready({ let result = online::dispatch_changed(value, outbox, c); crate::scheduler::wake(); result })).await;
    holds.finish(&db, &world, result, &[]).await
}
pub(crate) async fn inject_implant(c: &mut Client, args: &[Value]) -> CallResult { activate(c, args, false).await }
pub(crate) async fn use_booster(c: &mut Client, args: &[Value]) -> CallResult { activate(c, args, true).await }
pub(crate) async fn destroy_implant(c: &mut Client, args: &[Value]) -> CallResult {
    if args.len() != 1 { return Err(refusal()); }
    let item_id = args[0].as_int().filter(|id| *id > 0).ok_or_else(refusal)?;
    let char_id = c.session.int("charid").filter(|id| *id > 0).ok_or_else(refusal)?;
    let now = filetime_now();
    let fences = online::capture_online_fences(&c.world, &[char_id]).await;
    let armed = crate::services::combat::loaded::LoadedHolds::arm_online(&c.world, &fences).await?;
    let _lock = infinity_economy::market::lock().await;
    let db = c.db.clone(); let sde = c.sde.clone();
    let world = c.world.clone();
    let _ships = world.lock_ships(&fences.ships().iter().map(|&(_, ship)| ship).collect::<Vec<_>>()).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock_online(&world, armed).await?;
    let settlement = holds.settlement();
    holds.may_execute();
    let result = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
        let (sde, fences, settlement) = (sde.clone(), fences.clone(), settlement.clone());
        Box::pin(async move {
            completion::settle_fitting_tx(tx, outbox, char_id, &settlement).await?;
            destroy_tx(tx, outbox, &sde, &fences, char_id, item_id, now).await
        })
    }, |value, outbox| std::future::ready({ let result = online::dispatch_changed(value, outbox, c); crate::scheduler::wake(); result })).await;
    holds.finish(&db, &world, result, &[]).await
}

#[cfg(all(test, feature = "tests-skills"))] mod tests;
