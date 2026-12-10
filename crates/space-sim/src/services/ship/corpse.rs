//! Public corpse pickup for the ship service's Cargo and FleetHangar Scoop RPCs.
//! Client menus key this action on groupBiomass. The actual local pilot and
//! sampled actor membership/range admit the pickup; victim ownership is not
//! loot-rights authority. game.items movement, shared fitted hold admission,
//! pending charges and notifications reuse inventory's transaction primitives.
//! Corpse contents, theft and specialized-hold scoop variants are not supported.
use std::sync::Arc;
use infinity_core::consts::{FLAG_CARGO, FLAG_FLEET_HANGAR, GROUP_BIOMASS};
use {infinity_storage::dao::{characters::ship, items::{loading::ItemQuery, persistent_debris::{self, DebrisKind}, parent_locks::{LockRequest, LockStrength}}}, crate::{db::{Db, outbox::Outbox}, space::{World, System}, services::{inventory::{destination::{Destination, Custody}, movement, notifications::dispatch_pilot}, combat::loaded::LoadedHolds}}}; use infinity_service::call::{db_err, notify_error, CallError}; use infinity_service::identity::Identity; use infinity_service::items::{load_items, custody as destination};
use infinity_sde::Sde;

fn refused() -> CallError { notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION) }

/// Capture one real, live pilot and the same physical root incarnation.
fn admission(s: &mut System, pilot: i64, ship: i64, root: i64) -> Option<(u64, crate::space::system::observers::BallToken, crate::space::system::observers::BallToken)> {
    let actor = s.pilot_ball(pilot)?;
    if actor.id != ship || actor.owner_id != pilot || actor.char_id != Some(pilot)
        || !matches!(s.combat_phase(ship), Some(crate::space::combat::CombatPhase::Live)) { return None; }
    let actor = s.sampled_ball(ship)?;
    let corpse = s.sampled_ball(root)?;
    if actor.mode == crate::space::MODE_WARP || actor.cloak != 0 || corpse.cloak != 0 || !s.same_bubble(ship, root) { return None; }
    let gap = crate::space::dist(actor.pos, corpse.pos) - f64::from(actor.radius) - f64::from(corpse.radius);
    if !gap.is_finite() || gap > super::DOCKING_RANGE { return None; }
    s.persistent_generation(root)?;
    Some((s.combat_membership_generation(ship)?, s.capture_ball(ship)?, s.capture_ball(root)?))
}

pub(super) async fn scoop(identity: &Identity, db: &Db, world: &Arc<World>, sde: &Arc<Sde>, root: i64, flag: i32) -> Result<(), CallError> {
    // An RPC cancellation must not strand a committed root in the scene.
    let (identity, db, world, sde) = (*identity, db.clone(), world.clone(), sde.clone());
    let (send, receive) = tokio::sync::oneshot::channel();
    tokio::spawn(async move { let _ = send.send(pick_up(&identity, &db, &world, &sde, root, flag).await); });
    receive.await.map_err(|_| CallError::Internal(anyhow::anyhow!("corpse scoop worker stopped")))?
}

async fn pick_up(identity: &Identity, db: &Db, world: &Arc<World>, sde: &Arc<Sde>, root: i64, flag: i32) -> Result<(), CallError> {
    let (Some(system), Some(ship)) = (identity.system_id, identity.ship_id) else { return Err(refused()); };
    if identity.station_id.is_some() || root == ship || !matches!(flag, FLAG_CARGO | FLAG_FLEET_HANGAR) { return Err(refused()); }
    let pilot = identity.char_id;
    let expected = world.with(system, move |s| admission(s, pilot, ship, root)).await.flatten().ok_or_else(refused)?;
    let source = load_items(db, sde, ItemQuery::Id(root)).await.map_err(db_err)?.pop().ok_or_else(refused)?;
    if source.group_id != i64::from(GROUP_BIOMASS) || source.location_id != system || source.flag_id != 0
        || !source.singleton || source.quantity != 1 { return Err(refused()); }
    let engaged = LoadedHolds::arm(world, &[(system, ship)], refused()).await?;
    let _ship_guard = world.lock_ship(ship).await;
    let mut holds = LoadedHolds::lock(world, engaged, refused()).await?;
    if world.with(system, move |s| admission(s, pilot, ship, root)).await.flatten() != Some(expected) { return Err(refused()); }
    let settle = holds.settlement();
    let corporation = identity.corp_id;
    holds.may_execute();
    let result = db.transaction(|tx, outbox: &mut Outbox| {
        let source = source.clone();
        let settle = settle.clone();
        let sde = sde.clone();
        Box::pin(async move {
            if !ship::lock_location(tx, pilot, None, ship, None, system).await.map_err(db_err)? { return Err(refused()); }
            let current = ship::current(tx, pilot).await.map_err(db_err)?.ok_or_else(refused)?;
            if current.corporation != corporation { return Err(refused()); }
            let locks = destination::lock_items(tx, &sde, &[
                LockRequest { item_id: ship, strength: LockStrength::Update },
                LockRequest { item_id: root, strength: LockStrength::Update },
            ], &[]).await?;
            if !locks.row(root).is_some_and(|row| row.matches_item_metadata(&source))
                || !locks.row(ship).is_some_and(|row| row.owner_id == pilot && row.location_id == system && row.singleton) { return Err(refused()); }
            let meta = persistent_debris::get_for_update(tx, root).await.map_err(db_err)?.ok_or_else(refused)?;
            if meta.kind != DebrisKind::Corpse || meta.expires_at <= infinity_core::time::filetime_now() { return Err(refused()); }
            let physical = infinity_storage::dao::items::loot_rights::root(tx, root).await.map_err(db_err)?.ok_or_else(refused)?;
            if physical.location_id != system || !physical.empty { return Err(refused()); }
            settle.settle_in(tx, outbox).await?;
            settle.refresh_cargo_on_commit(outbox);
            let destination = Destination { item_owner: pilot, capacity_owner: pilot, location: ship, flag };
            if movement::move_core(tx, &sde, outbox, &source, &destination, None, Custody::Preserve,
                &locks, None, None, pilot).await? != Some(root) { return Err(refused()); }
            outbox.event(crate::lua::events::GameEvent::ItemsMoved { char_id: pilot, item_id: root,
                from_location_id: source.location_id, to_location_id: ship, quantity: 1 });
            retire_in(tx, root).await?;
            Ok(())
        })
    }, |value, outbox| async move { dispatch_pilot(value, outbox, world, pilot) }).await;
    let result = holds.finish(db, world, result, &[]).await;
    if result.is_ok() { world.remove_ball(system, root).await; }
    result
}
/// Shared retirement after a real whole-root pickup committed its movement.
pub(super) async fn retire_in(tx: &crate::db::Transaction<'_>, root: i64) -> Result<(), CallError> {
    if !persistent_debris::retire_corpse(tx, root).await.map_err(db_err)? { return Err(refused()); }
    crate::scheduler::cancel(tx, &crate::services::inventory::persistent_debris::job_id(root)).await.map_err(db_err)?;
    Ok(())
}

#[cfg(all(test, feature = "tests-ships"))]
mod tests;
