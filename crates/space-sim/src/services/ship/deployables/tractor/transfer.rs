//! Persistent wreck/container and real corpse pickup into an admitted tractor.
//! Uses shared parent locks, capacity, quantity/custody movement and corpse
//! retirement. Whole container subtrees retain their hierarchy and owners.
use super::*;
use {infinity_storage::dao::items::{inventory, loading::{Item, ItemQuery}, parent_locks::{LockRequest, LockStrength}, space_items, persistent_debris::{self, DebrisKind}}, crate::{db::outbox::Outbox, services::{inventory::{destination::{Destination, Custody}, movement::{self, MoveEffect}}}}}; use infinity_service::call::db_err; use infinity_service::items::{load_items, custody as destination};
use crate::lua::content::fields_deployables::tractor::TargetFamily;
use infinity_core::consts::{GROUP_BIOMASS, GROUP_WRECK, CARGO_CONTAINER_GROUPS};

#[allow(clippy::too_many_arguments)]
pub(super) async fn persistent(world: &Arc<World>, system: i64, source: i64, deployment: i64,
    owner: i64, target: i64, token: BallToken, family: TargetFamily) -> Result<bool, CallError> {
    let refused = || infinity_service::call::notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION);
    let sde = world.sde().clone();
    let (source_owner, source_type) = world.with(system, move |s| {
        if !s.ball_token_current(token) || !s.automatic_tractor_entitled(source, target) { return None; }
        let ball = s.ball(target)?;
        Some((ball.owner_id, ball.type_id))
    }).await.flatten().ok_or_else(refused)?;
    let corpse = family == TargetFamily::Corpse;
    let result = world.db().transaction(|tx, outbox: &mut Outbox<MoveEffect>| {
        let sde = sde.clone();
        Box::pin(async move {
            let mut ids = inventory::descendants(tx, &[target]).await.map_err(db_err)?;
            if !ids.contains(&target) { return Err(refused()); }
            ids.push(source);
            let requests: Vec<_> = ids.iter().map(|&item_id| LockRequest { item_id, strength: LockStrength::Update }).collect();
            let locks = destination::lock_items(tx, &sde, &requests, &[]).await?;
            let destination_root = npc_loot::tractor::validate_destination(tx, &sde, source, deployment, owner, system).await?;
            let physical = infinity_storage::dao::items::loot_rights::root(tx, target).await.map_err(db_err)?.ok_or_else(refused)?;
            if physical.location_id != system || physical.owner_id != source_owner || physical.type_id != source_type { return Err(refused()); }
            let root = load_items(tx, &sde, ItemQuery::Id(target)).await.map_err(db_err)?.pop().ok_or_else(refused)?;
            if root.flag_id != 0 || !root.singleton || root.quantity != 1 { return Err(refused()); }
            let group = sde.types.get(root.type_id).and_then(|ty| ty.group_id).ok_or_else(refused)?;
            if corpse {
                if group != GROUP_BIOMASS || !physical.empty { return Err(refused()); }
                let meta = persistent_debris::get_for_update(tx, target).await.map_err(db_err)?.ok_or_else(refused)?;
                if meta.kind != DebrisKind::Corpse || meta.expires_at <= infinity_core::time::filetime_now() { return Err(refused()); }
                let room = hold_storage::deployable_room(tx, &sde, source, destination_root.type_id).await?;
                if room.units(&sde, FLAG_CARGO, root.type_id, root.singleton, 1)? == 0 {
                    return Ok((true, true));
                }
                move_one(tx, &sde, outbox, &locks, &root, source, owner, None).await?;
                super::super::super::corpse::retire_in(tx, target).await?;
                return Ok((true, false));
            }
            if group != GROUP_WRECK && !CARGO_CONTAINER_GROUPS.contains(&group) { return Err(refused()); }
            if let Some(state) = space_items::lock(tx, target).await.map_err(db_err)? {
                if !crate::services::ship::space_items::container_kind(&state.kind) || state.pending_terminal.is_some()
                    || state.expires_at <= infinity_core::time::filetime_now() { return Err(refused()); }
            }
            let children = load_items(tx, &sde, ItemQuery::Location(target)).await.map_err(db_err)?;
            let child_ids: Vec<_> = ids.iter().copied().filter(|id| *id != target && *id != source).collect();
            if inventory::has_clone_child(tx, &child_ids).await.map_err(db_err)?
                || (!child_ids.is_empty() && space_items::any_state(tx, &child_ids).await.map_err(db_err)?) { return Err(refused()); }
            let mut blocked = false;
            for item in children {
                let room = hold_storage::deployable_room(tx, &sde, source, destination_root.type_id).await?;
                let quantity = room.units(&sde, FLAG_CARGO, item.type_id, item.singleton, item.quantity)?;
                if quantity < item.quantity { blocked = true; }
                if quantity == 0 { continue; }
                let take = (quantity < item.quantity).then_some(quantity);
                move_one(tx, &sde, outbox, &locks, &item, source, owner, take).await?;
            }
            let empty = infinity_storage::dao::items::loot_rights::root(tx, target).await.map_err(db_err)?.ok_or_else(refused)?.empty;
            Ok((empty, blocked))
        })
    }, |outcome, outbox| async move {
        movement::dispatch_move(outcome, outbox, world, |notification| {
            let notification = crate::services::inventory::notifications::route_target(notification, owner, None);
            let _ = notification.dispatch(world, None);
            Ok(())
        })
    }).await?;
    world.with(system, move |s| {
        if !s.ball_token_current(token) { return; }
        if corpse && !result.1 { s.remove_ball(target); }
        else if !corpse && s.ball(target).is_some_and(|ball|
            ball.slim.iter().find(|(key, _)| *key == "isEmpty").is_none_or(|(_, value)| *value != marshal::Value::Bool(result.0))) {
            s.publish_is_empty(target, result.0);
        }
    }).await;
    Ok(result.1)
}

#[allow(clippy::too_many_arguments)]
async fn move_one(tx: &crate::db::Transaction<'_>, sde: &Arc<infinity_sde::Sde>, outbox: &mut Outbox<MoveEffect>,
    locks: &infinity_storage::dao::items::parent_locks::LockedItems<'_>, item: &Item, source: i64, owner: i64, take: Option<i64>) -> Result<(), CallError> {
    let destination = Destination { item_owner: item.owner_id, capacity_owner: owner, location: source, flag: FLAG_CARGO };
    let moved = movement::move_core(tx, sde, outbox, item, &destination, take, Custody::Preserve, locks, None, None, owner).await?
        .ok_or_else(|| infinity_service::call::notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
    outbox.event(crate::lua::events::GameEvent::ItemsMoved { char_id: owner, item_id: moved,
        from_location_id: item.location_id, to_location_id: source, quantity: take.unwrap_or(item.quantity) });
    Ok(())
}
