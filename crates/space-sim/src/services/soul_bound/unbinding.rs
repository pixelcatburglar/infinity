//! Atomic paid batch unbinding for `soulBound/client/unbind_controller.py`.
//! Reads startup SDE costs and current game inventory under ordered locks. Offers
//! are upper bounds, not debits; excess stock is conserved. Only docked personal
//! hangar and current-ship hold stock can fund this operation.

use std::collections::{BTreeMap, BTreeSet};
use crate::{client::Client, db::outbox::{dispatch_client, Outbox}, services::combat::loaded::LoadedHolds};
use infinity_core::{consts::IX_QUANTITY, messages};
use infinity_service::{call::{db_err, notify_error, Call, CallError, CallResult}, items::{load_items, custody::lock_items, notify_owner_item_change, notify_owner_item_removed}};
use infinity_storage::dao::{self, items::{loading::ItemQuery, parent_locks::{LockRequest, LockStrength}, quantities::{self, QuantityChange}, soul_bound}};
use marshal::Value;
use super::state::{in_inventory, target_in_station};

#[derive(Clone)]
pub(super) struct Request {
    targets: Vec<i64>,
    offers: BTreeMap<i64, i64>,
}

impl Request {
    pub(super) fn parse(call: &Call<'_>) -> Result<Self, CallError> {
        let invalid = || notify_error(messages::soul_bound::INVALID_REQUEST);
        let Value::Dict(kwargs) = call.kwargs else { return Err(invalid()); };
        if !call.args.is_empty() || kwargs.len() != 2 { return Err(invalid()); }
        let Some(Value::List(targets)) = call.kwargs.get("bound_items") else { return Err(invalid()); };
        let Some(Value::List(offers)) = call.kwargs.get("offer_items") else { return Err(invalid()); };
        if targets.is_empty() || offers.is_empty() { return Err(invalid()); }
        let mut ids = BTreeSet::new();
        for value in targets {
            let Value::Int(id) = value else { return Err(invalid()); };
            if *id <= 0 || !ids.insert(*id) { return Err(invalid()); }
        }
        let mut amounts = BTreeMap::new();
        for value in offers {
            let Value::Tuple(pair) = value else { return Err(invalid()); };
            let [Value::Int(id), Value::Int(quantity)] = pair.as_slice() else { return Err(invalid()); };
            if *id <= 0 || *quantity <= 0 || ids.contains(id) || amounts.insert(*id, *quantity).is_some() { return Err(invalid()); }
        }
        Ok(Self { targets: ids.into_iter().collect(), offers: amounts })
    }
}


pub(super) async fn unbind(c: &mut Client, owner: i64, request: Request) -> CallResult {
    let refuse = || notify_error(messages::soul_bound::UNAVAILABLE);
    let station = c.session.int("stationid").filter(|id| c.sde.map.station(*id).is_some()).ok_or_else(refuse)?;
    let ship = c.session.int("shipid").filter(|id| *id > 0).ok_or_else(refuse)?;
    // Docked calls ordinarily engage no actor, but retain the standard hold
    // lifecycle if an online membership still exists at this boundary.
    let fences = crate::services::effects::online::capture_online_fences(&c.world, &[owner]).await;
    let armed = LoadedHolds::arm_online(&c.world, &fences).await?;
    let _ship = c.world.lock_ship(ship).await;
    let mut holds = LoadedHolds::lock_online(&c.world, armed).await?;
    let settle = holds.settlement();
    let db = c.db.clone();
    let sde = c.sde.clone();
    let world = c.world.clone();
    holds.may_execute();
    let result = db.transaction(move |tx, outbox: &mut Outbox| {
        let request = request.clone();
        let sde = sde.clone();
        let settle = settle.clone();
        Box::pin(async move {
            settle.lock_roots_in(tx).await?;
            settle.settle_in(tx, outbox).await?;
            settle.refresh_cargo_on_commit(outbox);
            let mut ids = request.targets.clone();
            ids.extend(request.offers.keys().copied());
            ids.sort_unstable();
            let lineage = dao::items::assets::ancestry(tx, &request.targets).await.map_err(db_err)?;
            let mut requests = infinity_service::items::custody::custody_requests(&sde, &ids, &lineage)?;
            requests.push(LockRequest { item_id: ship, strength: LockStrength::Update });
            let locks = lock_items(tx, &sde, &requests, &[]).await?;
            if dao::items::transfers::docked(tx, owner).await.map_err(db_err)? != Some(station)
                || dao::characters::selection::ship_id(tx, owner).await.map_err(db_err)? != Some(ship)
                || !locks.row(ship).is_some_and(|hull| hull.owner_id == owner && hull.location_id == station) {
                return Err(notify_error(messages::soul_bound::UNAVAILABLE));
            }
            let mut custody_ids = ids.clone();
            custody_ids.push(ship);
            custody_ids.extend(lineage.iter().map(|row| row.ancestor.item_id));
            custody_ids.sort_unstable();
            custody_ids.dedup();
            super::state::available(tx, &custody_ids).await?;
            let items = load_items(tx, &sde, ItemQuery::Ids(&ids)).await.map_err(db_err)?;
            if lineage.iter().any(|row| row.office.is_some() || row.ancestor.owner_id != owner
                || !locks.row(row.ancestor.item_id).is_some_and(|locked| locked.jump_clone_id.is_none()
                    && locked.type_id == row.ancestor.type_id && locked.owner_id == row.ancestor.owner_id
                    && locked.location_id == row.ancestor.location_id && locked.flag_id == row.ancestor.flag_id
                    && locked.quantity == row.ancestor.quantity && locked.singleton == row.ancestor.singleton))
                || items.len() != ids.len() || items.iter().any(|item| item.singleton
                    || if request.offers.contains_key(&item.item_id) { !in_inventory(item, owner, station, ship) }
                    else { !target_in_station(&sde, &lineage, item, owner, station, ship) }) {
                return Err(notify_error(messages::soul_bound::UNAVAILABLE));
            }
            let bindings = soul_bound::bindings(tx, &ids).await.map_err(db_err)?;
            let mut costs = BTreeMap::<i32, i64>::new();
            for item in items.iter().filter(|item| request.targets.binary_search(&item.item_id).is_ok()) {
                if bindings.get(&item.item_id) != Some(&owner) { return Err(notify_error(messages::soul_bound::NOT_BOUND)); }
                let rule = sde.soul_bound.rule(item.type_id).ok_or_else(|| notify_error(messages::soul_bound::UNAVAILABLE))?;
                let cost = rule.amount.checked_mul(item.quantity).ok_or_else(|| notify_error(messages::soul_bound::INVALID_REQUEST))?;
                let total = costs.entry(rule.type_id).or_default();
                *total = total.checked_add(cost).ok_or_else(|| notify_error(messages::soul_bound::INVALID_REQUEST))?;
            }
            let mut changes = BTreeMap::new();
            let mut notices = Vec::new();
            // load_items is item-ID ordered, so partial offers are consumed in
            // the same deterministic order as guarded quantity writes.
            for item in items.iter().filter(|item| request.offers.contains_key(&item.item_id)) {
                let offered = request.offers[&item.item_id];
                if offered > item.quantity || bindings.get(&item.item_id).is_some_and(|bound| *bound != owner) || !costs.contains_key(&item.type_id) {
                    return Err(notify_error(messages::soul_bound::MATERIALS));
                }
                let needed = costs.get_mut(&item.type_id).ok_or_else(|| notify_error(messages::soul_bound::MATERIALS))?;
                let take = offered.min(*needed);
                *needed -= take;
                if take == 0 { continue; }
                let left = item.quantity - take;
                changes.insert(item.item_id, QuantityChange::new(item, (left > 0).then_some(left)));
                notices.push((item.clone(), left));
            }
            if costs.values().any(|needed| *needed != 0) { return Err(notify_error(messages::soul_bound::MATERIALS)); }
            if !quantities::apply(tx, &changes).await.map_err(db_err)? { return Err(notify_error(messages::soul_bound::UNAVAILABLE)); }
            for (mut item, left) in notices {
                if left == 0 { notify_owner_item_removed(outbox, item, owner); }
                else {
                    let old = item.quantity;
                    item.quantity = left;
                    notify_owner_item_change(outbox, &item, owner, [(IX_QUANTITY, Value::Int(old))]);
                }
            }
            for id in request.targets { super::state::set_binding(tx, outbox, id, owner, false).await?; }
            Ok(Value::None)
        })
    }, |value, outbox| async move { dispatch_client(value, outbox, c) }).await;
    holds.finish(&db, &world, result, &[]).await
}
