//! characterskills/client/purchase.py transport and live fitting settlement.
//! Social owns purchase validation and wallet/skill writes; World fences and
//! LoadedHolds bind the existing transaction to real live hull custody.
//! Subscription commerce and alternate purchase pricing are not implemented here.
use infinity_social::skills::purchase::*;
use infinity_service::call::CallError;
use crate::{client::Client, db::outbox::Outbox, services::effects::online::{self, OnlineChanged}};
use infinity_core::time::filetime_now;
use marshal::Value;
pub(super) async fn purchase(c: &mut Client, char_id: i64, args: &[Value], kwargs: &Value) -> Result<Value, CallError> {
    let ids = parse(args, kwargs)?;
    if ids.is_empty() { return Ok(Value::list([])); }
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
        let ids = ids.clone();
        let sde = sde.clone();
        let fences = fences.clone();
        let settlement = settlement.clone();
        Box::pin(async move {
            super::completion::settle_fitting_tx(tx, outbox, char_id, &settlement).await?;
            purchase_tx(tx, outbox, &sde, &fences, char_id, &ids, now).await
        })
    }, |value, outbox| std::future::ready({ crate::scheduler::wake(); online::dispatch_changed(value, outbox, c) })).await;
    holds.finish(&db, &world, result, &[]).await
}

#[cfg(all(test, feature = "tests-skills"))] mod tests;
