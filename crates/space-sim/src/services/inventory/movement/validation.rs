//! Persistent move admission for invCache item movement, shared by whole and split moves.
//! Uses item bindings, reservations, industry jobs and corporation locks under the
//! caller's item-lock token. Physical reachability and endpoint authority stay with
//! the caller; no ownership or quantity is changed here. Returns the selected
//! root's binding so a converting move preserves the same identity.

use super::*;

pub(in crate::services) async fn validate(
    tx: &(impl Executor + ?Sized), sde: &Sde, item: &Item, destination: &Destination,
    take: Option<i64>, custody: Custody,
    locks: &infinity_storage::dao::items::parent_locks::LockedItems<'_>,
) -> Result<Option<i64>, CallError> {
    super::super::audit::refuse_locked(tx, sde, item).await?;
    let Destination { item_owner: owner, location, flag, .. } = *destination;
    let binding = infinity_storage::dao::items::soul_bound::bindings(tx, &[item.item_id]).await.map_err(db_err)?
        .get(&item.item_id).copied();
    let binding_allowed = if custody == Custody::TakeSubtree {
        infinity_service::soul_bound::transfer_allowed(tx, &[item.item_id], owner).await?
    } else {
        binding.is_none_or(|bound| bound == owner)
    };
    if !binding_allowed { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)); }
    // Internal modifiers travel only with their hull, never as selected roots.
    if is_internal_modifier_flag(item.flag_id) || is_internal_modifier_flag(flag) {
        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    }
    let mut guarded = if take.is_none() && (item.singleton || custody == Custody::TakeSubtree) {
        inventory_dao::descendants(tx, &[item.item_id]).await.map_err(db_err)?
    } else { vec![item.item_id] };
    // Running/cooling modules cannot leave their fitted location. A live ship
    // mode also refuses a same-ship slot or owner change.
    if is_fitting_flag(item.flag_id) && (item.location_id != location || !is_fitting_flag(flag)
        || (crate::services::effects::active_cycle::mode_subject(item.item_id)
            && (item.flag_id != flag || item.owner_id != owner))) {
        crate::services::effects::active_cycle::removal_refusal(item.item_id)?;
    }
    if !guarded.contains(&item.item_id) { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)); }
    guarded.push(location);
    if !infinity_storage::dao::items::reservations::reserved(tx, &guarded).await.map_err(db_err)?.is_empty() {
        return Err(notify_error(messages::trade::TRADE_ITEM_RESERVED));
    }
    guarded.pop();
    if infinity_storage::dao::industry::has_active_blueprint_job(tx, &guarded).await.map_err(db_err)? {
        return Err(notify_error(messages::industry::BLUEPRINT_ACTIVE));
    }
    let blueprints = infinity_social::corps::item_locks::locked_blueprints(sde, locks, &guarded)?;
    infinity_social::corps::item_locks::ensure_mutable(tx, &blueprints).await?;
    if item.item_id == location || infinity_storage::dao::items::deliveries::ancestry(tx, location).await.map_err(db_err)?.iter().any(|row| row.item_id == item.item_id) {
        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    }
    Ok(binding)
}
