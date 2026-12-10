//! monolithTaskTrackerMgr protocol and authoritative legacy task operations.
//! Mirrors monolith_task_tracker/client/monolithTaskTrackerSvc.py, using independent
//! game.legacy_achievement_states/statistics and the compiled Sde policy. No rewards,
//! resets, UUID bridge or client-authorized server completions are provided.
use super::state;
use std::{collections::BTreeMap, sync::Arc};
use crate::{client::Client, db::{Db, outbox::Outbox}};
use infinity_core::time::filetime_now;
use infinity_service::call::{Call, CallError, CallResult};
use infinity_storage::dao::legacy_achievements as dao;
use infinity_sde::Sde;
use marshal::Value;
fn invalid() -> CallError { CallError::Internal(anyhow::anyhow!("invalid legacy achievement request")) }

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "monolithTaskTrackerMgr" || !matches!(call.method,
        "HasEverWarped" | "GetCompletedAchievementsAndClientEventCount" | "UpdateClientAchievmentsAndCounters") { return None; }
    let character = match c.session.int("charid").filter(|id| *id > 0) {
        Some(id) => id,
        None => return Some(Err(invalid())),
    };
    Some(match call.method {
        "HasEverWarped" if call.args.is_empty() => has_ever_warped(&c.db, character).await.map(Value::Bool).map_err(Into::into),
        "GetCompletedAchievementsAndClientEventCount" if call.args.is_empty() => fetch(&c.db, &c.sde, character).await,
        "UpdateClientAchievmentsAndCounters" => update(&c.db, &c.sde, character, call.args).await,
        _ => Err(invalid()),
    })
}

async fn has_ever_warped(db: &Db, char_id: i64) -> Result<bool, infinity_storage::Error> {
    Ok(dao::state(db, char_id).await?.is_some_and(|row| row.has_ever_warped))
}


async fn fetch(db: &Db, sde: &Arc<Sde>, character: i64) -> CallResult {
    db.transaction(|tx, _: &mut Outbox| {
        let sde = Arc::clone(sde);
        Box::pin(async move {
        let row = dao::lock(tx, character).await?;
        let completed = state::completed(&row)?;
        let events = dao::statistics(tx, character).await?;
        Ok(Value::dict([
            ("completedDict", Value::Dict(completed.into_iter().map(|(id, at)| (Value::Int(id), Value::Int(at))).collect())),
            ("eventDict", Value::Dict(events.into_iter().filter(|r| sde.legacy_achievements.client_event(&r.event))
                .map(|r| (Value::str(&r.event), Value::Int(r.value))).collect())),
        ]))
        })
    }, |result, _: Outbox| async move { Ok::<_, CallError>(result) }).await
}

async fn update(db: &Db, sde: &Arc<Sde>, character: i64, args: &[Value]) -> CallResult {
    let [Value::Dict(completed), Value::Dict(events)] = args else { return Err(invalid()); };
    let now = filetime_now();
    let mut hints = BTreeMap::new();
    for (id, at) in completed {
        let (Some(id), Some(at)) = (id.as_int(), at.as_int()) else { return Err(invalid()); };
        if at > 0 && at <= now && sde.legacy_achievements.get(id).is_some_and(|d| d.client) { hints.insert(id, at); }
    }
    let mut snapshots = BTreeMap::new();
    for (name, count) in events {
        let (Some(name), Some(count)) = (name.as_text(), count.as_int()) else { return Err(invalid()); };
        if count < 0 { return Err(invalid()); }
        // Unknown and server-owned names are ignored, never persisted as evidence.
        if sde.legacy_achievements.client_event(&name) {
            snapshots.entry(name.into_owned()).and_modify(|n: &mut i64| *n = (*n).max(count)).or_insert(count);
        }
    }
    let inputs = Arc::new((snapshots, hints));
    db.transaction(|tx, _: &mut Outbox| {
        let inputs = Arc::clone(&inputs);
        let sde = Arc::clone(sde);
        Box::pin(async move {
            let row = dao::lock(tx, character).await?;
            for (event, count) in &inputs.0 { dao::snapshot(tx, character, event, *count).await?; }
            state::evaluate(tx, &sde, character, row, true, &inputs.1, now).await?;
            Ok(Value::None)
        })
    }, |result, _: Outbox| async move { Ok::<_, CallError>(result) }).await
}
