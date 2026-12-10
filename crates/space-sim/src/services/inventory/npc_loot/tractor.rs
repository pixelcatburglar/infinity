//! Offline deployable pickup through the shared NPC taken-slice transaction.
//! Authority is admitted by the owning actor; no pilot or second transient
//! registry is created.
use super::*;
use crate::db::Transaction;
use super::taken::{materialize_taken, move_taken};
use super::super::destination::Destination;

/// One already-claimed take; the same materialization/movement/event chain as
/// player pickup, with a real deployed root instead of session authorization.
pub(in crate::services) async fn take_to_deployable(world: &Arc<World>, system: i64, source: i64,
    deployment: i64, owner: i64, mut guard: NpcWreckGuard) -> Result<(), CallError> {
    let sde = world.sde().clone();
    let claim = guard.claim().clone();
    let done = claim.clone();
    guard.may_execute();
    let result = world.db().transaction(|tx, outbox: &mut Outbox<MoveEffect>| {
        let (sde, claim) = (sde.clone(), claim.clone());
        Box::pin(async move {
            let locks = infinity_service::items::custody::lock_items(tx, &sde, &[
                infinity_storage::dao::items::parent_locks::LockRequest { item_id: source, strength: infinity_storage::dao::items::parent_locks::LockStrength::Update },
            ], &[]).await?;
            validate_destination(tx, &sde, source, deployment, owner, system).await?;
            let Some(slice) = materialize_taken(tx, &sde, &claim, claim.taken().first().ok_or_else(denied)?).await? else { return Ok(()) };
            let mut requests = vec![infinity_storage::dao::items::parent_locks::LockRequest { item_id: slice.item_id, strength: infinity_storage::dao::items::parent_locks::LockStrength::Update }];
            requests.push(infinity_storage::dao::items::parent_locks::LockRequest { item_id: source, strength: infinity_storage::dao::items::parent_locks::LockStrength::Update });
            drop(locks);
            let locks = infinity_service::items::custody::lock_items(tx, &sde, &requests, &[]).await?;
            let destination = Destination { item_owner: slice.owner_id, capacity_owner: owner, location: source, flag: infinity_core::consts::FLAG_CARGO };
            move_taken(tx, &sde, outbox, &slice, &destination, &locks, None, owner, &claim, false).await?.ok_or_else(denied)?;
            Ok(())
        })
    }, |value, outbox| async move {
        guard.committed();
        world.with(system, move |s| { s.finish_npc_wreck(&done, NpcWreckDisposition::Committed); }).await;
        dispatch_move(value, outbox, world, |notification| { let _ = notification.dispatch(world, None); Ok(()) })
    }).await;
    if result.is_err() {
        let frozen = claim.clone();
        world.with(system, move |s| { s.finish_npc_wreck(&frozen, NpcWreckDisposition::Unknown); }).await;
        if matches!(world.reconcile_npc_wreck(claim).await, Ok(NpcWreckDisposition::Committed)) { return Ok(()); }
    }
    result
}

pub(in crate::services) async fn validate_destination(tx: &Transaction<'_>, sde: &infinity_sde::Sde, source: i64, deployment: i64, owner: i64, system: i64) -> Result<Item, CallError> {
    let state = infinity_storage::dao::items::space_items::lock(tx, source).await.map_err(db_err)?.ok_or_else(denied)?;
    let root = load_items(tx, sde, ItemQuery::Id(source)).await.map_err(db_err)?.pop().ok_or_else(denied)?;
    if state.deployment_id != deployment || state.kind != crate::services::ship::deployables::KIND_TRACTOR
        || state.pending_terminal.is_some() || state.expires_at <= infinity_core::time::filetime_now()
        || root.owner_id != owner || root.location_id != system || root.flag_id != 0 || !root.singleton || root.quantity != 1 { return Err(denied()); }
    Ok(root)
}
