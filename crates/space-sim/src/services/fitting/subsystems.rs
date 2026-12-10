//! Strategic-cruiser assembly and departure admission.
//! Mirrors assembleModularShip.py Submit and clientDogmaLocation.py subsystem checks.
//! Uses game.items, trade reservations and loaded SDE attributes. Only the four
//! visible subsystem slots are required; hidden modifier items are not selections.
use infinity_core::{consts::{*, dogma::subsystems::*}, messages};
use infinity_service::{call::{db_err, notify_error, Call, CallError, CallResult}, items::{load_items, notify_item_change}};
use infinity_storage::{Executor, dao::items::{loading::{Item, ItemQuery}, inventory}};
use crate::{client::Client, db::outbox::Outbox};
use marshal::Value;
use std::collections::BTreeMap;

pub(in crate::services) fn refused() -> CallError { notify_error(messages::fitting::RACK) }

fn slot(sde: &infinity_sde::Sde, hull: i32, item: &Item) -> Option<i32> {
    if item.category_id != i64::from(CATEGORY_SUBSYSTEM) { return None; }
    let ty = sde.types.get(item.type_id)?;
    if ty.attribute(FITS_TO_SHIP_TYPE) != Some(f64::from(hull)) { return None; }
    (FLAG_SUBSYSTEM_FIRST..=FLAG_SUBSYSTEM_SLOT3)
        .find(|&flag| ty.attribute(SUBSYSTEM_SLOT) == Some(f64::from(flag)))
}

pub(super) async fn plan(ex: &(impl Executor + ?Sized), sde: &infinity_sde::Sde,
    hull: &Item, owner: i64, station: Option<i64>, ids: &[i64]) -> Result<BTreeMap<i64, (Item, i32)>, CallError> {
    let station = station.ok_or_else(refused)?;
    if ids.len() != VISIBLE_SUBSYSTEMS as usize || ids.iter().collect::<std::collections::BTreeSet<_>>().len() != ids.len() {
        return Err(refused());
    }
    let mut reserved = ids.to_vec();
    reserved.push(hull.item_id);
    if !infinity_storage::dao::items::reservations::reserved(ex, &reserved).await.map_err(db_err)?.is_empty() {
        return Err(notify_error(messages::trade::TRADE_ITEM_RESERVED));
    }
    let mut plan = BTreeMap::new();
    let mut slots = std::collections::BTreeSet::new();
    for item in load_items(ex, sde, ItemQuery::Ids(ids)).await.map_err(db_err)? {
        let flag = slot(sde, hull.type_id, &item).ok_or_else(refused)?;
        if item.owner_id != owner || item.location_id != station || item.flag_id != FLAG_HANGAR
            || item.quantity < 1 || item.singleton && item.quantity != 1 || !slots.insert(flag) {
            return Err(refused());
        }
        plan.insert(item.item_id, (item, flag));
    }
    if plan.len() != VISIBLE_SUBSYSTEMS as usize { return Err(refused()); }
    Ok(plan)
}

pub(super) async fn fit(ex: &(impl Executor + ?Sized), sde: &infinity_sde::Sde,
    outbox: &mut Outbox, ship: i64, plan: BTreeMap<i64, (Item, i32)>) -> Result<(), CallError> {
    for (_, (item, flag)) in plan {
        if item.quantity > 1 {
            let fitted = inventory::split(ex, &item, 1, item.owner_id, ship, flag, true).await.map_err(db_err)?.ok_or_else(refused)?;
            notify_item_change(ex, sde, outbox, item.item_id, vec![(IX_STACK_SIZE, Value::Int(item.quantity))]).await?;
            notify_item_change(ex, sde, outbox, fitted, vec![(IX_LOCATION_ID, Value::Int(0))]).await?;
        } else {
            if !inventory::move_item(ex, &item, ship, flag, item.owner_id, true).await.map_err(db_err)? { return Err(refused()); }
            notify_item_change(ex, sde, outbox, item.item_id, vec![(IX_LOCATION_ID, Value::Int(item.location_id)),
                (IX_FLAG, Value::Int(i64::from(item.flag_id))), (IX_SINGLETON, Value::Bool(item.singleton))]).await?;
        }
    }
    Ok(())
}

/// Shared by the informational RPC and the ordinary departure transaction.
pub(in crate::services) async fn complete(ex: &(impl Executor + ?Sized), sde: &infinity_sde::Sde, hull: &Item) -> Result<bool, CallError> {
    if hull.group_id != GROUP_STRATEGIC_CRUISER { return Ok(true); }
    if !hull.singleton { return Ok(false); }
    let mut slots = std::collections::BTreeSet::new();
    for item in load_items(ex, sde, ItemQuery::Location(hull.item_id)).await.map_err(db_err)? {
        if !(FLAG_SUBSYSTEM_FIRST..=FLAG_SUBSYSTEM_SLOT3).contains(&item.flag_id) { continue; }
        if item.owner_id != hull.owner_id || !item.singleton || item.quantity != 1
            || slot(sde, hull.type_id, &item) != Some(item.flag_id) || !slots.insert(item.flag_id) { return Ok(false); }
    }
    Ok(slots.len() == VISIBLE_SUBSYSTEMS as usize)
}

pub(in crate::services) async fn check(c: &Client, call: &Call<'_>) -> CallResult {
    let Some(id) = call.args.first().and_then(Value::as_int).filter(|id| *id > 0) else { return Err(refused()); };
    let hull = load_items(&c.db, &c.sde, ItemQuery::Id(id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refused)?;
    if hull.owner_id != c.session.int("charid").unwrap_or(0) || hull.category_id != i64::from(CATEGORY_SHIP) { return Err(refused()); }
    Ok(Value::Bool(complete(&c.db, &c.sde, &hull).await?))
}
