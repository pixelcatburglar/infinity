//! Transaction-local binding state shared by inventory GM and paid unbinding.
//! Uses sparse game.item_soul_bindings and existing reservation authorities.
//! Callers lock item rows and establish inventory custody before changing state;
//! this mechanism does not grant access or create items.

use infinity_core::messages;
use infinity_service::call::{db_err, notify_error, CallError};
use infinity_storage::{Executor, dao::{self, items::soul_bound}};
use crate::db::outbox::Outbox;
use infinity_storage::dao::items::loading::Item;
use infinity_core::consts::FLAG_HANGAR;

pub(crate) async fn available(ex: &(impl Executor + ?Sized), ids: &[i64]) -> Result<(), CallError> {
    if !infinity_storage::dao::items::reservations::reserved(ex, ids).await.map_err(db_err)?.is_empty()
        || dao::industry::has_active_blueprint_job(ex, ids).await.map_err(db_err)?
        || dao::items::corporation_locks::reserved(ex, ids, None).await.map_err(db_err)?
        || !dao::items::pending_reloads::intersecting(ex, ids).await.map_err(db_err)?.is_empty()
        || dao::skyhooks::custody(ex, ids).await.map_err(db_err)?
        || dao::sov_upgrades::custody(ex, ids).await.map_err(db_err)? {
        return Err(notify_error(messages::soul_bound::UNAVAILABLE));
    }
    Ok(())
}

/// Change a locked, authorized item's binding and queue only its committed notice.
pub(crate) async fn set_binding(ex: &(impl Executor + ?Sized), outbox: &mut Outbox,
    item: i64, owner: i64, bound: bool,
) -> Result<(), CallError> {
    if bound {
        let previous = soul_bound::bindings(ex, &[item]).await.map_err(db_err)?;
        if previous.get(&item).is_some_and(|old| *old != owner) {
            return Err(notify_error(messages::soul_bound::NOT_BOUND));
        }
        soul_bound::bind(ex, item, owner).await.map_err(db_err)?;
    } else if !soul_bound::unbind_if_bound(ex, item, owner).await.map_err(db_err)? {
        return Err(notify_error(messages::soul_bound::NOT_BOUND));
    }
    infinity_service::soul_bound::notify_changed(outbox, item, owner, bound);
    Ok(())
}
pub(crate) fn in_inventory(item: &Item, owner: i64, station: i64, ship: i64) -> bool {
    item.owner_id == owner && item.quantity > 0
        && ((item.location_id == station && item.flag_id == FLAG_HANGAR)
            || (item.location_id == ship && crate::services::inventory::holds::descriptor(item.flag_id).is_some()))
}

pub(crate) fn target_in_station(sde: &infinity_sde::Sde, lineage: &[dao::items::deliveries::LineageRow],
    item: &Item, owner: i64, station: i64, ship: i64,
) -> bool {
    if in_inventory(item, owner, station, ship) { return true; }
    let mut location = item.location_id;
    let mut flag = item.flag_id;
    // Every step must be an actual personal container or ship. A complete
    // chain ends in this station's hangar; cycles never grant custody.
    for _ in 0..lineage.len() {
        let Some(parent) = lineage.iter().find(|row| row.origin == item.item_id && row.ancestor.item_id == location) else { return false; };
        let parent = &parent.ancestor;
        let hull = sde.types.get(parent.type_id).is_some_and(|ty| ty.category_id == Some(infinity_core::consts::CATEGORY_SHIP));
        if parent.owner_id != owner || (!hull && !infinity_service::items::custody::is_ordinary_container(sde, parent.type_id))
            || hull && crate::services::inventory::holds::descriptor(flag).is_none()
            || crate::services::inventory::is_internal_modifier_flag(flag) { return false; }
        if parent.location_id == station { return parent.flag_id == FLAG_HANGAR; }
        location = parent.location_id;
        flag = parent.flag_id;
    }
    false
}
