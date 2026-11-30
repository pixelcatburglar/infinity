//! skillsvc.py transport and live fitting settlement for unallocated SP.
//! Social owns allocation, history and queue writes; existing World fences and
//! LoadedHolds keep persistent changes ordered with live hull custody.
//! No separate SP allocation or actor-refresh policy is implemented here.
use infinity_social::skills::free_points::{apply_tx, parse_targets, Target};
use infinity_service::call::CallError;
use infinity_core::{time::filetime_now, consts::dogma::MAX_SKILL_LEVEL};
use crate::{client::Client, db::outbox::Outbox, services::effects::online::{self, OnlineChanged}};
use marshal::Value;
use infinity_social::skills::{free_points, trading::refusal};
pub(super) async fn apply_targets(c: &mut Client, char_id: i64, targets: Vec<Target>, caps: Option<Vec<(i32, i64)>>) -> Result<Value, CallError> {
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
        let (sde, targets, caps, fences, settlement) = (sde.clone(), targets.clone(), caps.clone(), fences.clone(), settlement.clone());
        Box::pin(async move {
            super::completion::settle_fitting_tx(tx, outbox, char_id, &settlement).await?;
            apply_tx(tx, outbox, &sde, &fences, char_id, &targets, caps.as_deref(), now).await
        })
    }, |value, outbox| std::future::ready({ crate::scheduler::wake(); online::dispatch_changed(value, outbox, c) })).await;
    holds.finish(&db, &world, result, &[]).await.map(Value::Int)
}

pub(super) async fn preview_queue(c: &mut Client, char_id: i64) -> Result<Value, CallError> {
    let targets = free_points::queue_targets(&c.db, char_id).await?;
    free_points::preview(&c.db, &c.sde, char_id, targets).await
}

pub(super) async fn preview_skills(c: &mut Client, char_id: i64, value: &Value) -> Result<Value, CallError> {
    free_points::preview(&c.db, &c.sde, char_id, parse_targets(value)?).await
}

pub(super) async fn apply_queue(c: &mut Client, char_id: i64) -> Result<Value, CallError> {
    let targets = free_points::queue_targets(&c.db, char_id).await?;
    apply_targets(c, char_id, targets, None).await
}

pub(super) async fn apply_skills(c: &mut Client, char_id: i64, value: &Value) -> Result<Value, CallError> {
    apply_targets(c, char_id, parse_targets(value)?, None).await
}

pub(super) async fn apply(c: &mut Client, char_id: i64, args: &[Value]) -> Result<Value, CallError> {
    let type_id = args.first().and_then(Value::as_int).and_then(|v| i32::try_from(v).ok()).ok_or_else(refusal)?;
    let points = args.get(1).and_then(Value::as_int).ok_or_else(refusal)?;
    apply_targets(c, char_id, vec![(type_id, MAX_SKILL_LEVEL)], Some(vec![(type_id, points)])).await
}

#[cfg(all(test, feature = "tests-skills"))] mod tests;
