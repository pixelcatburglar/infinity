//! Atomic GM fitting using the same item move and slot selection as invInventory.
//! The slash command supplies a resolved type and optional item ID; game.items
//! supplies the target's ship and inventory. Modules are not brought online.
//! Unloads destined for space cargo must still fit the final fit's capacity:
//! removing a passive cargo-capacity source can invalidate earlier per-item
//! admission, so a full occupancy check runs after the final reconcile.
//! Resident targets retain their physical ship lock through loaded disposition,
//! inside the existing economy boundary and before the snapshot gate.

use infinity_service::inventory::is_fitting_flag;
use super::destination::{Custody, Destination};
use super::notifications::{route_target}; use infinity_service::items::notify_item_change;
use crate::client::Client;
use infinity_core::consts::{CATEGORY_SHIP, FLAG_CARGO, FLAG_HANGAR, IX_LOCATION_ID};
use infinity_storage::dao::items::loading::{Item, ItemQuery};
use crate::db::outbox::Outbox;
use infinity_core::messages;
use infinity_service::call::{db_err, notify_error, CallError}; use infinity_service::items::load_items;
use marshal::Value;
use super::movement::{dispatch_move, move_core, MoveEffect};
use infinity_service::identity::Identity;

pub(super) fn available(item: &Item, target: i64, type_id: i32, ship: i64, station: Option<i64>) -> bool {
    item.owner_id == target && item.type_id == type_id && item.quantity > 0
        && ((item.location_id == ship && item.flag_id == FLAG_CARGO)
            || (station == Some(item.location_id) && item.flag_id == FLAG_HANGAR))
}

/// Fit onto the target's active ship, taking owned cargo/hangar items before creating stock.
pub(in crate::services) async fn gm_fit(c: &mut Client, target: i64, type_id: i32, item_id: Option<i64>, quantity: i32) -> Result<usize, CallError> {
    let refuse = || notify_error(messages::gm::GM_FIT_REFUSED);
    if quantity <= 0 { return Err(refuse()); }
    let ship = infinity_storage::dao::characters::selection::ship_id(&c.db, target).await.map_err(db_err)?.ok_or_else(refuse)?;
    let station = infinity_storage::dao::items::transfers::docked(&c.db, target).await.map_err(db_err)?;
    let fences = super::super::effects::online::capture_online_fences(&c.world, &[target]).await;
    let engaged = fences.membership(ship).map(|(system, _)| (system, ship)).into_iter().collect::<Vec<_>>();
    let armed = super::super::combat::loaded::LoadedHolds::arm(&c.world, &engaged, notify_error(messages::fitting::CHARGES_SETTLING)).await?;
    let _lock = infinity_economy::market::lock().await;
    let _ship = if engaged.is_empty() { None } else { Some(c.world.lock_ship(ship).await) };
    let mut holds = super::super::combat::loaded::LoadedHolds::lock(&c.world, armed, notify_error(messages::fitting::CHARGES_SETTLING)).await?;
    let settle = holds.settlement();
    let db = c.db.clone();
    let sde = c.sde.clone();
    let world = c.world.clone();
    let notify_tx = c.notify_tx.clone();
    let char_id = c.session.int("charid");
    holds.may_execute();
    let result = db.transaction(
        move |tx, outbox: &mut Outbox<MoveEffect>| {
            let sde = sde.clone();
            let settle = settle.clone();
            let fences = fences.clone();
            Box::pin(async move {
                let refuse = || notify_error(messages::gm::GM_FIT_REFUSED);
                if infinity_storage::dao::characters::selection::ship_id(tx, target).await.map_err(db_err)? != Some(ship)
                    || infinity_storage::dao::items::transfers::docked(tx, target).await.map_err(db_err)? != station {
                    return Err(refuse());
                }
                let hull = load_items(tx, &sde, ItemQuery::Id(ship)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
                if hull.owner_id != target || hull.category_id != CATEGORY_SHIP as i64 { return Err(refuse()); }
                let source_location = station.unwrap_or(ship);
                let source_flag = if station.is_some() { FLAG_HANGAR } else { FLAG_CARGO };
                let mut sources = if let Some(id) = item_id {
                    load_items(tx, &sde, ItemQuery::Id(id)).await.map_err(db_err)?
                } else {
                    load_items(tx, &sde, ItemQuery::OwnerTypeTwoLocations(target, type_id, ship, FLAG_CARGO, source_location, source_flag)).await.map_err(db_err)?
                };
                sources.retain(|item| available(item, target, type_id, ship, station));
                let mut remaining = i64::from(quantity);
                let mut requests = vec![infinity_storage::dao::items::parent_locks::LockRequest {
                    item_id: ship, strength: infinity_storage::dao::items::parent_locks::LockStrength::Update,
                }];
                for source in &sources {
                    if remaining <= 0 { break; }
                    requests.push(infinity_storage::dao::items::parent_locks::LockRequest {
                        item_id: source.item_id, strength: infinity_storage::dao::items::parent_locks::LockStrength::Update,
                    });
                    remaining -= source.quantity.min(remaining);
                }
                let locks = infinity_service::items::custody::lock_items(tx, &sde, &requests, &[]).await?;
                settle.settle_in(tx, outbox).await?;
                settle.refresh_cargo_on_commit(outbox);
                if !locks.row(ship).is_some_and(|row| row.jump_clone_id.is_none() && row.matches_item_metadata(&hull))
                    || sources.iter().filter(|item| locks.is_write_locked(item.item_id)).any(|item|
                        !locks.row(item.item_id).is_some_and(|row| row.jump_clone_id.is_none() && row.matches_item_metadata(item))) {
                    return Err(refuse());
                }
                if item_id.is_some() && sources.iter().map(|item| i128::from(item.quantity)).sum::<i128>() < i128::from(quantity) { return Err(refuse()); }
                let before = super::super::effects::online::fitting::capture(tx, &sde, &fences, target, ship).await?;
                let mut final_fit = None;
                let mut touched = Vec::new();
                for _ in 0..quantity {
                    let item = if let Some(item) = sources.first().cloned() {
                        item
                    } else {
                        let id = infinity_storage::dao::items::transfers::insert(tx, type_id, target, source_location, source_flag, 1).await.map_err(db_err)?;
                        notify_item_change(tx, &sde, outbox, id, vec![(IX_LOCATION_ID, Value::Int(0))]).await?;
                        load_items(tx, &sde, ItemQuery::Id(id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?
                    };
                    let flag = super::super::effects::fitting::free_slot(tx, sde.clone(), target, ship, item.item_id, type_id).await?.ok_or_else(|| notify_error(messages::fitting::SLOTS))?;
                    let take = (!item.singleton && item.quantity > 1).then_some(1);
                    let moved = move_core(tx, &sde, outbox, &item, &Destination::owned(target, ship, flag), take, Custody::Preserve, &locks, None, None, target).await?
                        .ok_or_else(refuse)?;
                    super::super::effects::fitting::validate_fit(tx, sde.clone(), target, ship, moved).await?;
                    touched.push((moved, flag));
                    final_fit = Some(super::super::effects::online::reconcile_core(tx, &sde, outbox, &fences, target, ship).await?);
                    if !sources.is_empty() {
                        if take.is_some() { sources[0].quantity -= 1; } else { sources.remove(0); }
                    }
                }
                if let Some(final_fit) = final_fit { super::super::effects::online::fitting::finish(tx, before, final_fit, outbox).await?; }
                let seeds = super::super::combat::loaded::seed_entries(tx, ship, &touched).await?;
                Ok((quantity as usize, seeds))
            })
        },
        |value, outbox| async move { dispatch_move(value, outbox, &world, |n| super::super::effects::online::dispatch_notification(route_target(n, target, char_id), &world, &notify_tx, char_id)) },
    ).await;
    let seeds = match &result { Ok((_, seeds)) => vec![(ship, seeds.clone())], _ => Vec::new() };
    holds.finish(&db, &c.world, result, &seeds).await.map(|(count, _)| count)
}



/// Unload selected modules and their bank's charges in one transaction.
pub(in crate::services) async fn gm_unload(c: &mut Client, ship: i64, owner: i64, mut ids: Vec<i64>, destination: i64, flag: i32) -> Result<usize, CallError> {
    use super::super::effects::online::{dispatch_changed, set_online_core, OnlineChanged, OnlinePolicy};
    let policy = OnlinePolicy::from_identity(&Identity::from_session(&c.session), c.notify_tx.clone())?;
    if policy.owner != owner { return Err(notify_error(messages::gm::GM_FIT_REFUSED)); }
    ids.sort_unstable();
    ids.dedup();
    let db = c.db.clone();
    let sde = c.sde.clone();
    let fences = super::super::effects::online::capture_online_fences(&c.world, &[owner]).await;
    let armed = super::super::combat::loaded::LoadedHolds::arm(&c.world, &fences.membership(ship).map(|(system, _)| (system, ship)).into_iter().collect::<Vec<_>>(), notify_error(messages::fitting::CHARGES_SETTLING)).await?;
    let _lock = infinity_economy::market::lock().await;
    let _ship = if fences.membership(ship).is_some() { Some(c.world.lock_ship(ship).await) } else { None };
    let mut holds = super::super::combat::loaded::LoadedHolds::lock(&c.world, armed, notify_error(messages::fitting::CHARGES_SETTLING)).await?;
    let settle = holds.settlement();
    let engaged_ship = holds.held(ship);
    let charge_view = holds.view(ship);
    holds.may_execute();
    let result = db.transaction(
        move |tx, outbox: &mut Outbox<OnlineChanged>| {
            let sde = sde.clone();
            let ids = ids.clone();
            let settle = settle.clone();
            let charge_view = charge_view.clone();
            let policy = policy.clone();
            let fences = fences.clone();
            Box::pin(async move {
                let refuse = || notify_error(messages::gm::GM_FIT_REFUSED);
                if infinity_storage::dao::characters::selection::ship_id(tx, owner).await.map_err(db_err)? != Some(ship) {
                    return Err(refuse());
                }
                let station = infinity_storage::dao::items::transfers::docked(tx, owner).await.map_err(db_err)?;
                if (destination, flag) != station.map(|s| (s, FLAG_HANGAR)).unwrap_or((ship, FLAG_CARGO)) {
                    return Err(refuse());
                }
                let hull = load_items(tx, &sde, ItemQuery::Id(ship)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
                if hull.owner_id != owner || hull.category_id != CATEGORY_SHIP as i64 { return Err(refuse()); }
                let modules = load_items(tx, &sde, ItemQuery::Ids(&ids)).await.map_err(db_err)?;
                if modules.len() != ids.len() || modules.iter().any(|m| m.owner_id != owner || m.location_id != ship || !is_fitting_flag(m.flag_id)) {
                    return Err(refuse());
                }
                let mut charges = std::collections::BTreeSet::new();
                for module in &modules {
                    let master = super::super::combat::targeting_charges::master_for_member(tx, ship, module.item_id).await?;
                    charges.extend(super::super::combat::targeting_charges::bank(tx, ship, master).await?);
                }
                let charge_ids: Vec<i64> = charges.into_iter().collect();
                let charge_modules = load_items(tx, &sde, ItemQuery::Ids(&charge_ids)).await.map_err(db_err)?;
                if charge_modules.len() != charge_ids.len() || charge_modules.iter().any(|m| m.owner_id != owner || m.location_id != ship || !is_fitting_flag(m.flag_id)) {
                    return Err(refuse());
                }
                let flags: Vec<i32> = charge_modules.iter().map(|m| m.flag_id).collect();
                if !infinity_storage::dao::items::pending_reloads::for_flags(tx, ship, &flags).await.map_err(db_err)?.is_empty() {
                    return Err(refuse());
                }
                use infinity_storage::dao::items::parent_locks::{LockRequest, LockStrength};
                let mut requests = vec![LockRequest { item_id: ship, strength: LockStrength::Update }];
                requests.extend(modules.iter().chain(&charge_modules).map(|item| LockRequest { item_id: item.item_id, strength: LockStrength::Update }));
                let strict: std::collections::HashSet<_> = requests.iter().map(|request| request.item_id).collect();
                let mut preparations = Vec::new();
                let deposit_destination = Destination::owned(owner, destination, flag);
                for module in &charge_modules {
                    let loaded = if engaged_ship { charge_view.get(&module.flag_id).copied() } else { super::super::combat::targeting_charges::loaded(tx, ship, module.flag_id).await? };
                    let (preparation, canonical) = match loaded {
                        Some((type_id, _, binding_owner)) => {
                            if let Some(index) = preparations.iter().position(|(_, prep, _): &(_, Option<super::super::items::DepositPreparation>, _)| prep.as_ref().is_some_and(|prep| prep.destination == deposit_destination && prep.type_id == type_id && prep.binding_owner == binding_owner)) {
                                (None, Some(index))
                            } else {
                                (Some(super::super::items::DepositPreparation::capture(tx, &sde, &deposit_destination, type_id, binding_owner).await?), Some(preparations.len()))
                            }
                        }
                        None => (None, None),
                    };
                    preparations.push((loaded, preparation, canonical));
                }
                let optional: Vec<_> = preparations.iter().filter_map(|(_, prep, _)| prep.as_ref()?.candidate_id())
                    .filter(|id| !strict.contains(id)).collect();
                requests.extend(preparations.iter().filter_map(|(_, prep, _)| prep.as_ref()?.candidate_request()));
                let locks = infinity_service::items::custody::lock_items(tx, &sde, &requests, &optional).await?;
                settle.settle_in(tx, outbox).await?;
                settle.refresh_cargo_on_commit(outbox);
                for item in std::iter::once(&hull).chain(&modules).chain(&charge_modules) {
                    if !locks.row(item.item_id).is_some_and(|row| row.jump_clone_id.is_none() && row.matches_item_metadata(item)) { return Err(refuse()); }
                }
                if infinity_storage::dao::characters::selection::ship_id(tx, owner).await.map_err(db_err)? != Some(ship)
                    || infinity_storage::dao::items::transfers::docked(tx, owner).await.map_err(db_err)? != station { return Err(refuse()); }
                let mut current_banks = std::collections::BTreeSet::new();
                for module in &modules {
                    let master = super::super::combat::targeting_charges::master_for_member(tx, ship, module.item_id).await?;
                    current_banks.extend(super::super::combat::targeting_charges::bank(tx, ship, master).await?);
                }
                if current_banks.into_iter().collect::<Vec<_>>() != charge_ids { return Err(refuse()); }
                for (module, (loaded, _, _)) in charge_modules.iter().zip(&preparations) {
                    if super::super::combat::targeting_charges::loaded(tx, ship, module.flag_id).await? != *loaded { return Err(refuse()); }
                }
                if !infinity_storage::dao::items::pending_reloads::for_flags(tx, ship, &flags).await.map_err(db_err)?.is_empty() { return Err(refuse()); }
                let before = super::super::effects::online::fitting::capture(tx, &sde, &fences, owner, ship).await?;
                for module in &modules {
                    if super::super::effects::lifecycle::has_effect(sde.types.effects(module.type_id), infinity_core::consts::dogma::EFFECT_ONLINE as i32) {
                        set_online_core(tx, &sde, &policy, outbox, &fences, ship, module.item_id, false).await?;
                    }
                }
                for (index, module) in charge_modules.iter().enumerate() {
                    let (earlier, current) = preparations.split_at_mut(index);
                    let (_, own, canonical) = &mut current[0];
                    if let Some(canonical) = *canonical {
                        let preparation = if canonical == index { own.as_mut().unwrap() } else { earlier[canonical].1.as_mut().unwrap() };
                        super::super::combat::targeting_charges::unload(tx, &sde, outbox, owner, ship, module, destination, flag, preparation, &locks).await?;
                    }
                }
                for module in &modules {
                    move_core(tx, &sde, outbox, module, &Destination::owned(owner, destination, flag), None, Custody::Preserve, &locks, None, None, owner).await?;
                }
                let final_fit = super::super::effects::online::reconcile_core(tx, &sde, outbox, &fences, owner, ship).await?;
                if station.is_none() {
                    let snapshot = super::hold_storage::HoldCapacity::capture(&final_fit, FLAG_CARGO)?;
                    let room = super::hold_storage::room(tx, &sde, owner, &snapshot).await?;
                    if !room.used.is_finite() || room.used < 0.0 {
                        return Err(infinity_service::call::user_error(infinity_core::messages::MSG_CANNOT_STORE_DESTINATION_RESTRICTED, vec![]));
                    }
                    if let super::holds::CapacityLimit::Finite(capacity) = room.capacity {
                        if !capacity.is_finite() || capacity < 0.0 {
                            return Err(infinity_service::call::user_error(infinity_core::messages::MSG_CANNOT_STORE_DESTINATION_RESTRICTED, vec![]));
                        }
                        if room.used > capacity {
                            let Some(module) = modules.last() else {
                                return Err(infinity_service::call::user_error(infinity_core::messages::MSG_CANNOT_STORE_DESTINATION_RESTRICTED, vec![]));
                            };
                            return Err(super::holds::full_error(FLAG_CARGO, module.type_id, 0.0, room.used - capacity));
                        }
                    }
                }
                super::super::effects::online::fitting::finish(tx, before, final_fit, outbox).await?;
                let touched: Vec<_> = charge_modules.iter().map(|module| (module.item_id, module.flag_id)).collect();
                let seeds = super::super::combat::loaded::seed_entries(tx, ship, &touched).await?;
                Ok((modules.len(), seeds))
            })
        },
        |value, outbox| { let c = &*c; async move { dispatch_changed(value, outbox, c) } },
    ).await;
    let seeds = match &result { Ok((_, seeds)) => vec![(ship, seeds.clone())], _ => Vec::new() };
    holds.finish(&db, &c.world, result, &seeds).await.map(|(count, _)| count)
}

/// Inventory GM binding uses the same sparse state and postcommit notification
/// as paid unbinding. The bound inventory must be the item's actual location.
pub(super) async fn soul_binding(c: &mut Client, call: &infinity_service::call::Call<'_>, container: &super::access::Container) -> infinity_service::call::CallResult {
    use infinity_storage::dao::items::parent_locks::{LockRequest, LockStrength};
    if c.login.role & infinity_core::consts::ROLE_GML == 0 {
        return Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION));
    }
    let owner = c.session.int("charid").filter(|id| *id > 0)
        .ok_or_else(|| notify_error(messages::gm::GM_ARGS_NO_CHARACTER))?;
    let invalid = || notify_error(messages::soul_bound::INVALID_REQUEST);
    let [Value::Int(id)] = call.args else { return Err(invalid()); };
    if *id <= 0 || !matches!(call.kwargs, Value::Dict(v) if v.is_empty()) { return Err(invalid()); }
    let id = *id;
    let location = match container {
        super::access::Container::Item(id) => *id,
        super::access::Container::Hangar { station_id, owner_id } if *owner_id == owner => *station_id,
        _ => return Err(invalid()),
    };
    let station = c.session.int("stationid");
    let ship = c.session.int("shipid").filter(|id| *id > 0).ok_or_else(invalid)?;
    let bound = call.method == "QABound";
    let fences = super::super::effects::online::capture_online_fences(&c.world, &[owner]).await;
    let armed = super::super::combat::loaded::LoadedHolds::arm_online(&c.world, &fences).await?;
    let _ship = c.world.lock_ship(ship).await;
    let mut holds = super::super::combat::loaded::LoadedHolds::lock_online(&c.world, armed).await?;
    let settle = holds.settlement();
    let db = c.db.clone();
    let sde = c.sde.clone();
    let world = c.world.clone();
    holds.may_execute();
    let result = db.transaction(move |tx, outbox: &mut Outbox| {
        let settle = settle.clone();
        let sde = sde.clone();
        Box::pin(async move {
            settle.lock_roots_in(tx).await?;
            settle.settle_in(tx, outbox).await?;
            settle.refresh_cargo_on_commit(outbox);
            let lineage = infinity_storage::dao::items::assets::ancestry(tx, &[id]).await.map_err(db_err)?;
            let mut requests = infinity_service::items::custody::custody_requests(&sde, &[id], &lineage)?;
            requests.push(LockRequest { item_id: ship, strength: LockStrength::Update });
            let locks = infinity_service::items::custody::lock_items(tx, &sde, &requests, &[]).await?;
            if infinity_storage::dao::characters::selection::ship_id(tx, owner).await.map_err(db_err)? != Some(ship)
                || infinity_storage::dao::items::transfers::docked(tx, owner).await.map_err(db_err)? != station
                || !locks.row(ship).is_some_and(|hull| hull.owner_id == owner) {
                return Err(notify_error(messages::soul_bound::UNAVAILABLE));
            }
            let mut custody_ids: Vec<_> = lineage.iter().map(|row| row.ancestor.item_id).collect();
            custody_ids.extend([id, ship]);
            custody_ids.sort_unstable();
            custody_ids.dedup();
            super::super::soul_bound::state::available(tx, &custody_ids).await?;
            if lineage.iter().any(|row| row.office.is_some() || row.ancestor.owner_id != owner)
                || infinity_storage::dao::items::assets::ancestry(tx, &[id]).await.map_err(db_err)? != lineage {
                return Err(notify_error(messages::soul_bound::UNAVAILABLE));
            }
            let item = load_items(tx, &sde, ItemQuery::Id(id)).await.map_err(db_err)?.into_iter().next()
                .ok_or_else(|| notify_error(messages::soul_bound::UNAVAILABLE))?;
            if item.owner_id != owner || item.location_id != location || item.quantity <= 0
                || !(station.is_some_and(|station| super::super::soul_bound::state::target_in_station(&sde, &lineage, &item, owner, station, ship))
                    || location == ship && (super::holds::descriptor(item.flag_id).is_some()
                        || infinity_service::inventory::is_fitting_flag(item.flag_id))) {
                return Err(notify_error(messages::soul_bound::UNAVAILABLE));
            }
            super::super::soul_bound::state::set_binding(tx, outbox, id, owner, bound).await?;
            Ok(Value::None)
        })
    }, |value, outbox| async move { crate::db::outbox::dispatch_client(value, outbox, c) }).await;
    holds.finish(&db, &world, result, &[]).await
}

#[cfg(all(test, feature = "tests-inventory"))] mod tests;
