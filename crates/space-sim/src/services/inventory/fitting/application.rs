//! Strip/apply core: lock set, guarded rereads, pending-reload refunds, unfit
//! loop, fit loop, hold-capacity proofs and online effects.
//!
//! Both operations are a single retry-safe transaction: everything is
//! validated and locked before the first mutation, and any refusal inside the
//! transaction rolls the whole call back with no partial commit.
//! Whole-row slot moves reuse the known item with its destination and singleton
//! state; split moves reload the newly allocated row and its own metadata.
//! A newly assembled multi-fit hull need not be active. Its already-authorized
//! personal hangar stock shares this application core; missing fitting skills
//! and insufficient bay capacity leave that demand in the hangar and report a
//! valid partial fit. Existing bound FitFitting keeps its atomic refusal rules.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use anyhow::anyhow;
use infinity_core::consts::{CATEGORY_SHIP, FLAG_CARGO, FLAG_DRONE_BAY, FLAG_FIGHTER_BAY, FLAG_HANGAR, GROUP_CAPSULE, GROUP_STRATEGIC_CRUISER};
use infinity_core::consts::dogma::EFFECT_ONLINE;
use infinity_core::messages;
use marshal::Value;

use infinity_storage::dao::items::{charges, dogma, fitting as fitting_dao, inventory as inventory_dao, parent_locks::{self, LockRequest, LockedItems, LockStrength}, pending_reloads};
use infinity_storage::dao::items::loading::{Item, ItemQuery};
use infinity_storage::dao::characters::ship as character_ship;
use infinity_storage::Executor;
use crate::db::outbox::Outbox;
use crate::services::{combat}; use infinity_service::call::{db_err, notify_error, user_error, CallError}; use infinity_service::items::load_items;
use crate::services::effects::fitting as fit_validation;
use crate::services::effects::online::{self, OnlineFences, OnlinePolicy};
use crate::services::fit::Fit;
use infinity_sde::Sde;
use infinity_social::corps::item_locks;
use super::super::destination::{Custody, Destination};
use super::super::hold_storage::{self, HoldCapacity};
use super::super::movement::{move_core, MoveEffect};
use super::super::holds;
use super::parsing::ParsedFit;
use super::planning::{self, SlotRequest};
use super::removal::{unfit_slot, ChargeDeposits};

/// `ue.typeList` element id inside the `itemList` arg of `CannotUnfitItem`
/// (`inventoryrestrictions/common/errors.py`).
const UE_TYPEIDL: i64 = 29;


/// Drift, staleness or a state the real client never produces.
fn refuse() -> CallError { notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION) }

type Seeds = Vec<(infinity_storage::dao::items::charges::LoadedSlotKey, Option<crate::space::combat::loaded::LoadedSeed>)>;

/// Everything a strip/apply needs proven about the hull before any lock:
/// a real assembled noncapsule ship row; session state alone is no grant.

async fn bound_hull(ex: &(impl Executor + ?Sized), sde: &Sde, ship: i64) -> Result<Item, CallError> {
    let parent = parent_locks::capture(ex, &[ship]).await.map_err(db_err)?
        .into_iter().next().ok_or_else(refuse)?;
    if parent.jump_clone_id.is_some() { return Err(refuse()); }
    let hull = load_items(ex, sde, ItemQuery::Id(ship)).await.map_err(db_err)?
        .into_iter().next().ok_or_else(refuse)?;
    if hull.category_id != i64::from(CATEGORY_SHIP) || !hull.singleton
        || hull.group_id == i64::from(GROUP_CAPSULE) || hull.flag_id != FLAG_HANGAR {
        return Err(refuse());
    }
    Ok(hull)
}

/// Every screened row must still exist under the caller's locks with matching
/// metadata; a missing or moved row means the screening lied.
fn guard_rows(locks: &LockedItems<'_>, items: &[&Item]) -> Result<(), CallError> {
    for item in items {
        let Some(row) = locks.row(item.item_id) else { return Err(refuse()); };
        if row.jump_clone_id.is_some() || !row.matches_item_metadata(item) { return Err(refuse()); }
    }
    Ok(())
}

/// No screened or lock-admitted row may already sit in a trade reservation,
/// an active industry job or an enacted corporate lock; `move_core` rechecks
/// the same rules per move, this early pass keeps the whole call honest
/// before the first mutation.
async fn screen_moving(
    ex: &(impl Executor + ?Sized), sde: &Sde, locks: &LockedItems<'_>, roots: &[i64],
) -> Result<(), CallError> {
    let mut screened: BTreeSet<i64> = roots.iter().copied().collect();
    screened.extend(inventory_dao::descendants(ex, roots).await.map_err(db_err)?);
    screened.extend(locks.rows().iter().map(|row| row.item_id));
    let ids: Vec<i64> = screened.into_iter().collect();
    if !infinity_storage::dao::items::reservations::reserved(ex, &ids).await.map_err(db_err)?.is_empty() { return Err(refuse()); }
    if infinity_storage::dao::industry::has_active_blueprint_job(ex, &ids).await.map_err(db_err)? { return Err(refuse()); }
    let blueprints = item_locks::locked_blueprints(sde, locks, &ids)?;
    item_locks::ensure_mutable(ex, &blueprints).await?;
    Ok(())
}

/// Loaded rows compare by exact quantity and binding identity.
fn charge_tuples(rows: &[charges::Charge]) -> BTreeSet<(i32, i32, i64, Option<i64>)> {
    rows.iter().map(|row| (row.flag_id, row.type_id, row.quantity, row.binding_owner)).collect()
}

/// Record an honestly-unfulfilled demand; overflow is an internal error,
/// never a silently-wrong report.
fn add_missing(missing: &mut BTreeMap<i32, i64>, type_id: i32, qty: i64) -> Result<(), CallError> {
    let entry = missing.entry(type_id).or_insert(0);
    *entry = entry.checked_add(qty)
        .ok_or_else(|| CallError::Internal(anyhow!("missing quantity overflow")))?;
    Ok(())
}

/// First still-usable candidate id for a demanded type: owned, right type,
/// still inside the source hangar and not yet fully consumed by this call.
fn peek_stock(
    by_id: &BTreeMap<i64, Item>, usable: &BTreeSet<i64>, ids: Option<&Vec<i64>>,
) -> Option<i64> {
    ids?.iter().copied().find(|id| usable.contains(id)
        && by_id.get(id).is_some_and(|item| {
            infinity_service::item_volume::stack_size(item.singleton, item.quantity) > 0
        }))
}

/// Take one unit off a candidate stack: split one out of a multi-unit stack or
/// consume the whole row.
fn take_one(by_id: &mut BTreeMap<i64, Item>, id: i64) -> Result<(Item, Option<i64>), CallError> {
    let Some(item) = by_id.get(&id).cloned() else { return Err(refuse()); };
    if !item.singleton && item.quantity > 1 {
        let row = by_id.get_mut(&id).ok_or_else(refuse)?;
        row.quantity -= 1;
        Ok((item, Some(1)))
    } else {
        Ok((by_id.remove(&id).ok_or_else(refuse)?, None))
    }
}

/// Check fitting prerequisites without moving a candidate into the hull.
async fn candidate_skills(
    tx: &(impl Executor + ?Sized), sde: &Sde, fit: &mut Fit, item: &Item,
) -> Result<(), CallError> {
    use infinity_dogma::{Key, Location, Node};
    let overrides = dogma::overrides(tx, item.item_id).await.map_err(db_err)?
        .into_iter().map(|row| (row.attribute_id, row.value)).collect();
    let key = Key::Module(item.item_id);
    let previous = fit.dogma.insert_node(key, Node {
        type_id: item.type_id, data_position: sde.types.position(item.type_id),
        location: Location::Ship, online: false, active: false, overloaded: false,
        projected_effect: None, projection_resistance_attribute: None, receiver: None,
        charge_type: None, level: None, overrides, cargo_unlimited: false, charge_values: Vec::new(),
    });
    let result = fit_validation::required_skills(&fit.dogma, sde, key, item.type_id, false);
    fit.dogma.remove_node(&key);
    if let Some(node) = previous { fit.dogma.insert_node(key, node); }
    result
}

/// Prove every populated ship hold still fits its contents under `final_fit`.
/// Unfitted capacity modules or refund deposits may have shrunk a hold below
/// its usage; any overflow refuses the whole call.
async fn check_holds(
    ex: &(impl Executor + ?Sized), sde: &Sde, owner: i64, ship: i64, final_fit: &Fit,
) -> Result<(), CallError> {
    let children = load_items(ex, sde, ItemQuery::Location(ship)).await.map_err(db_err)?;
    let flags: BTreeSet<i32> = children.iter().map(|item| item.flag_id).collect();
    for flag in flags {
        if holds::descriptor(flag).is_none() { continue; }
        let snapshot = HoldCapacity::capture(final_fit, flag)?;
        let room = hold_storage::room(ex, sde, owner, &snapshot).await?;
        if !room.used.is_finite() || room.used < 0.0 {
            return Err(user_error(messages::MSG_CANNOT_STORE_DESTINATION_RESTRICTED, vec![]));
        }
        if let holds::CapacityLimit::Finite(capacity) = room.capacity {
            if !capacity.is_finite() || capacity < 0.0 {
                return Err(user_error(messages::MSG_CANNOT_STORE_DESTINATION_RESTRICTED, vec![]));
            }
            if room.used > capacity {
                let type_id = children.iter().find(|item| item.flag_id == flag).map(|item| item.type_id).unwrap_or(0);
                return Err(holds::full_error(flag, type_id, 0.0, room.used - capacity));
            }
        }
    }
    Ok(())
}

/// StripFitting: every fitted module with its charge goes to the same-station
/// hangar as one atomic, retry-safe operation. Rigs, subsystems, drones,
/// fighters, cargo, insurance, assembly contents and hull damage stay.
pub(super) async fn strip(
    tx: &(impl Executor + ?Sized), sde: &Arc<Sde>, outbox: &mut Outbox<MoveEffect>,
    ship: i64, char_id: i64, station: i64, policy: &OnlinePolicy, fences: &OnlineFences,
    held: bool, settle: &crate::services::combat::loaded::Settlement,
) -> Result<Seeds, CallError> {
    let hull = bound_hull(tx, sde, ship).await?;
    if hull.owner_id != char_id || hull.location_id != station { return Err(refuse()); }
    // Check the persisted dock location; session claims alone grant nothing.
    let location = character_ship::current(tx, char_id).await.map_err(db_err)?.ok_or_else(refuse)?;
    if location.station != Some(station) { return Err(refuse()); }
    let children = load_items(tx, sde, ItemQuery::Location(ship)).await.map_err(db_err)?;
    if children.iter().any(|item| item.owner_id != char_id) { return Err(refuse()); }
    let child_ids: Vec<i64> = fitting_dao::children(tx, ship).await.map_err(db_err)?;
    // Every ordinary fitting slot only: rigs stay fitted (they can only be
    // destroyed, never unfitted) and subsystems keep the hull's layout;
    // a legal subsystem change lives only in the saved-fit apply path.
    let targets: Vec<Item> = children.iter()
        .filter(|item| planning::is_ordinary_slot(item.flag_id))
        .cloned().collect();
    // The unstrippable list gates the whole operation before any mutation.
    let forbidden: Vec<i64> = targets.iter()
        .filter(|item| sde.typelists.is_unstrippable(item.type_id, item.group_id as i32, item.category_id as i32))
        .map(|item| i64::from(item.type_id)).collect();
    if !forbidden.is_empty() {
        return Err(user_error(messages::MSG_CANNOT_UNFIT_ITEM, vec![
            ("itemList".into(), Value::tuple([Value::Int(UE_TYPEIDL), Value::List(forbidden.iter().map(|t| Value::Int(*t)).collect())])),
        ]));
    }
    let pending = pending_reloads::for_ship(tx, ship).await.map_err(db_err)?;
    if pending.iter().any(|row| row.owner_id != char_id) { return Err(refuse()); }
    let mut refund = combat::reload_recovery::RefundPreparation::capture_pending(tx, sde, &pending).await?;
    let hangar = Destination::owned(char_id, hull.location_id, FLAG_HANGAR);
    let charge_rows = charges::all(tx, ship).await.map_err(db_err)?;
    // A loaded row at a flag carrying no fitted module, or a negative
    // quantity, is a drifted state the client cannot produce.
    for row in &charge_rows {
        if row.quantity < 0 { return Err(refuse()); }
        if row.quantity > 0 && !targets.iter().any(|item| item.flag_id == row.flag_id) {
            return Err(refuse());
        }
    }
    let loaded_types: BTreeSet<_> = charge_rows.iter().filter(|row| row.quantity > 0).map(|row| (row.type_id, row.binding_owner)).collect();
    let mut deposits = ChargeDeposits::capture(tx, sde, &hangar, &loaded_types).await?;

    let mut requests = vec![LockRequest { item_id: ship, strength: LockStrength::Update }];
    requests.extend(child_ids.iter().map(|&id| LockRequest { item_id: id, strength: LockStrength::Update }));
    // Everything inside the hull travels with it conceptually; nested cargo
    // and clone/blueprint rows share-lock so the subtree equality below is a
    // real guard, not a wish.
    let subtree = inventory_dao::descendants(tx, &[ship]).await.map_err(db_err)?;
    requests.extend(subtree.iter().map(|&id| LockRequest { item_id: id, strength: LockStrength::Share }));
    requests.extend_from_slice(refund.requests());
    requests.extend(deposits.requests());
    let mut strict: BTreeSet<i64> = requests.iter().map(|request| request.item_id).collect();
    strict.extend(refund.mandatory_ids());
    let mut optional: Vec<i64> = refund.candidate_ids().into_iter()
        .chain(deposits.optional_ids(&strict))
        .filter(|id| !strict.contains(id)).collect();
    optional.sort_unstable();
    optional.dedup();
    let locks = infinity_service::items::custody::lock_items(tx, sde, &requests, &optional).await?;
    settle.settle_in(tx, outbox).await?;
    settle.refresh_cargo_on_commit(outbox);

    // Guarded rereads under the locks.
    guard_rows(&locks, &std::iter::once(&hull).chain(children.iter()).collect::<Vec<_>>())?;
    if fitting_dao::children(tx, ship).await.map_err(db_err)? != child_ids
        || inventory_dao::descendants(tx, &[ship]).await.map_err(db_err)? != subtree { return Err(refuse()); }
    if charge_tuples(&charges::all(tx, ship).await.map_err(db_err)?) != charge_tuples(&charge_rows) { return Err(refuse()); }
    if pending_reloads::for_ship(tx, ship).await.map_err(db_err)? != pending { return Err(refuse()); }
    refund.revalidate(tx, sde, &locks).await?;
    screen_moving(tx, sde, &locks, &[ship]).await?;

    // Captured before the first mutation anywhere in the call.
    let before = online::fitting::capture(tx, sde, fences, char_id, ship).await?;

    let reload_ids: Vec<i64> = pending.iter().map(|row| row.reload_id).collect();
    combat::reload_recovery::return_pending(tx, sde, outbox, &reload_ids, true, &locks, &mut refund).await?;

    let fitted_ids: Vec<i64> = targets.iter().map(|item| item.item_id).collect();
    let bank_before = combat::banks::snapshot(tx, ship, &fitted_ids).await?;
    let online_ids: BTreeSet<i64> = dogma::online(tx, ship).await.map_err(db_err)?.iter().map(|entry| entry.item_id).collect();

    let mut touched: Vec<(i64, i32)> = Vec::new();
    let mut bank_changed = false;
    for item in &targets {
        let loaded = charge_rows.iter().find(|row| row.flag_id == item.flag_id && row.quantity > 0).map(|row| (row.type_id, row.binding_owner));
        bank_changed |= unfit_slot(tx, sde, outbox, ship, item, &hangar, policy, fences, &mut deposits, loaded, &online_ids, &locks).await?;
        outbox.event(crate::lua::events::GameEvent::ItemsMoved {
            char_id, item_id: item.item_id, from_location_id: ship,
            to_location_id: hull.location_id, quantity: infinity_service::item_volume::stack_size(item.singleton, item.quantity) });
        touched.push((item.item_id, item.flag_id));
    }

    let final_fit = online::reconcile_core(tx, sde, outbox, fences, char_id, ship).await?;
    // Every populated hold, not just cargo, must still fit its contents
    // after the fitted capacity modules came off.
    check_holds(tx, sde, char_id, ship, &final_fit).await?;
    online::fitting::finish(tx, before, final_fit, outbox).await?;
    for stop in combat::banks::changes(tx, ship, bank_before).await? { outbox.operation(MoveEffect::Bank(stop)); }
    if bank_changed {
        outbox.notify_client("OnWeaponBanksChanged", vec![Value::Int(ship), combat::banks(tx, ship).await?]);
    }
    let seeds = if held { combat::loaded::seed_entries(tx, ship, &touched).await? } else { Vec::new() };
    Ok(seeds)
}

/// FitFitting: apply one saved fitting to a docked ship. Slot entries are
/// satisfied-or-replaced, bay entries are satisfied-or-topped-up, subsystem
/// combinations replace only as a complete legal set, and every unfulfilled
/// unit is reported as missing, but only a real quantity shortage may be
/// missing; any structural refusal rolls the whole call back.
pub(in crate::services) async fn fit(
    tx: &(impl Executor + ?Sized), sde: &Arc<Sde>, outbox: &mut Outbox<MoveEffect>,
    parsed: &ParsedFit, char_id: i64, station: i64, policy: &OnlinePolicy, fences: &OnlineFences,
    held: bool, settle: &crate::services::combat::loaded::Settlement, new_hull: bool,
) -> Result<(Vec<(i32, i64)>, Seeds), CallError> {
    let hull = bound_hull(tx, sde, parsed.ship_id).await?;
    if hull.owner_id != char_id
        || hull.type_id != parsed.ship_type_id
        || hull.location_id != station
        || parsed.source_location != station
        || hull.flag_id != FLAG_HANGAR { return Err(refuse()); }
    // Bound FitFitting must target the persisted active hull. Multi-fit checks
    // the persisted NPC dock once in its per-hull transaction before assembly.
    if !new_hull {
        let location = character_ship::current(tx, char_id).await.map_err(db_err)?.ok_or_else(refuse)?;
        if location.station != Some(station) || location.ship != Some(parsed.ship_id) { return Err(refuse()); }
    }

    // Candidate ids are hints only. An existing supplied row must be a real
    // item of the demanded type owned by the caller, and live either at the
    // source hangar (usable stock) or already inside the target ship (a
    // replayed call crediting an earlier apply); an existing row anywhere
    // else, or with a wrong owner or type, is a real violation and refuses.
    // A vanished supplied row is not by itself a violation; a replayed call
    // never has to re-satisfy an id whose units were consumed last time; the
    // demand's satisfaction is judged by the real target state, and any
    // remaining shortage allocates only still-existing legal sources.
    let candidate_list: Vec<i64> = parsed.candidates.values().flatten().copied().collect();
    let mut by_id: BTreeMap<i64, Item> = load_items(tx, sde, ItemQuery::Ids(&candidate_list)).await.map_err(db_err)?
        .into_iter().map(|item| (item.item_id, item)).collect();
    let mut usable_ids: BTreeSet<i64> = BTreeSet::new();
    for (&type_id, ids) in &parsed.candidates {
        for &id in ids {
            let Some(item) = by_id.get(&id) else { continue };
            if item.owner_id != char_id || item.type_id != type_id { return Err(refuse()); }
            if item.location_id == parsed.source_location && item.flag_id == FLAG_HANGAR {
                usable_ids.insert(id);
            } else if item.location_id != parsed.ship_id {
                return Err(refuse());
            }
        }
    }

    let children = load_items(tx, sde, ItemQuery::Location(parsed.ship_id)).await.map_err(db_err)?;
    if children.iter().any(|item| item.owner_id != char_id) { return Err(refuse()); }
    let child_ids: Vec<i64> = fitting_dao::children(tx, parsed.ship_id).await.map_err(db_err)?;
    let fitted = planning::partition(&children);
    let pending = pending_reloads::for_ship(tx, parsed.ship_id).await.map_err(db_err)?;
    if pending.iter().any(|row| row.owner_id != char_id) { return Err(refuse()); }
    let mut refund = combat::reload_recovery::RefundPreparation::capture_pending(tx, sde, &pending).await?;
    let hangar = Destination::owned(char_id, hull.location_id, FLAG_HANGAR);
    let charge_rows = charges::all(tx, parsed.ship_id).await.map_err(db_err)?;
    if charge_rows.iter().any(|row| row.quantity < 0) { return Err(refuse()); }
    let loaded_types: BTreeSet<_> = charge_rows.iter().filter(|row| row.quantity > 0).map(|row| (row.type_id, row.binding_owner)).collect();
    let mut deposits = ChargeDeposits::capture(tx, sde, &hangar, &loaded_types).await?;

    // Lock and screen only still-existing candidates: a vanished supplied id
    // was never a strict lock request; it is a hint row, nothing more.
    let existing_candidates: Vec<i64> = by_id.keys().copied().collect();
    let mut roots = vec![parsed.ship_id];
    roots.extend_from_slice(&existing_candidates);
    let ship_tree = inventory_dao::descendants(tx, &[parsed.ship_id]).await.map_err(db_err)?;
    let cand_tree = inventory_dao::descendants(tx, &existing_candidates).await.map_err(db_err)?;
    let mut requests = vec![LockRequest { item_id: parsed.ship_id, strength: LockStrength::Update }];
    requests.extend(child_ids.iter().map(|&id| LockRequest { item_id: id, strength: LockStrength::Update }));
    requests.extend(existing_candidates.iter().map(|&id| LockRequest { item_id: id, strength: LockStrength::Update }));
    requests.extend(ship_tree.iter().chain(&cand_tree).map(|&id| LockRequest { item_id: id, strength: LockStrength::Share }));
    requests.extend_from_slice(refund.requests());
    requests.extend(deposits.requests());
    let mut strict: BTreeSet<i64> = requests.iter().map(|request| request.item_id).collect();
    strict.extend(refund.mandatory_ids());
    let mut optional: Vec<i64> = refund.candidate_ids().into_iter()
        .chain(deposits.optional_ids(&strict))
        .filter(|id| !strict.contains(id)).collect();
    optional.sort_unstable();
    optional.dedup();
    let locks = infinity_service::items::custody::lock_items(tx, sde, &requests, &optional).await?;
    settle.settle_in(tx, outbox).await?;
    settle.refresh_cargo_on_commit(outbox);

    guard_rows(&locks, &std::iter::once(&hull).chain(children.iter()).collect::<Vec<_>>())?;
    guard_rows(&locks, &by_id.values().collect::<Vec<_>>())?;
    if fitting_dao::children(tx, parsed.ship_id).await.map_err(db_err)? != child_ids
        || inventory_dao::descendants(tx, &[parsed.ship_id]).await.map_err(db_err)? != ship_tree
        || inventory_dao::descendants(tx, &existing_candidates).await.map_err(db_err)? != cand_tree { return Err(refuse()); }
    if charge_tuples(&charges::all(tx, parsed.ship_id).await.map_err(db_err)?) != charge_tuples(&charge_rows) { return Err(refuse()); }
    if pending_reloads::for_ship(tx, parsed.ship_id).await.map_err(db_err)? != pending { return Err(refuse()); }
    refund.revalidate(tx, sde, &locks).await?;
    screen_moving(tx, sde, &locks, &roots).await?;

    // Captured before the first mutation anywhere in the call.
    let before = online::fitting::capture(tx, sde, fences, char_id, parsed.ship_id).await?;

    let reload_ids: Vec<i64> = pending.iter().map(|row| row.reload_id).collect();
    combat::reload_recovery::return_pending(tx, sde, outbox, &reload_ids, true, &locks, &mut refund).await?;

    // Refunds may have deposited back into the ship's bays; demands judge
    // against the real post-refund rows, not the stale snapshot.
    let post_children = load_items(tx, sde, ItemQuery::Location(parsed.ship_id)).await.map_err(db_err)?;
    let post_partition = planning::partition(&post_children);

    let fitted_ids: Vec<i64> = fitted.fitted.iter().map(|item| item.item_id).collect();
    let bank_before = combat::banks::snapshot(tx, parsed.ship_id, &fitted_ids).await?;
    let online_ids: BTreeSet<i64> = dogma::online(tx, parsed.ship_id).await.map_err(db_err)?.iter().map(|entry| entry.item_id).collect();

    // Live working copies: the fitted-slot map and the still-usable quantity
    // of every candidate stack (`by_id` tracks the row after each partial
    // take), each source quantity consumed at most once.
    let mut slots: Vec<Item> = fitted.fitted.iter().map(|item| (*item).clone()).collect();
    let mut missing: BTreeMap<i32, i64> = BTreeMap::new();
    let mut fitted_now: Vec<i64> = Vec::new();
    let mut touched: Vec<(i64, i32)> = Vec::new();
    let mut bank_changed = false;


    // ---------- complete subsystem combination ----------
    // A demanded subsystem map replaces the installed combination only as one
    // complete legal set: every demanded member must itself be a legal
    // (flag, type) pair, the map must cover every visible subsystem slot, and
    // every member must be in stock. Otherwise the installed combination
    // stays and only the genuinely-unsupplied entries are the missing delta;
    // a partial, invalid combination never commits. Members are swapped in
    // whole and the final combination is proven by the single `validate_fit`
    // pass on the real state at the end; no intermediate state is judged.
    let mut queue: VecDeque<SlotRequest> = VecDeque::new();
    let mut boundary_fit = Fit::load(tx, sde.clone(), char_id, parsed.ship_id).await?;
    {
        let sub_entries: Vec<&SlotRequest> = parsed.modules.iter().filter(|s| planning::is_subsystem_flag(s.flag)).collect();
        if !sub_entries.is_empty() {
            let count = fit_validation::visible_subsystem_slots(&boundary_fit.dogma);
            // Every demanded member must itself be a legal (flag, type) pair
            // on this hull; a malformed member refuses, never reports missing.
            for slot in &sub_entries {
                if !fit_validation::demand_legal(&boundary_fit.dogma, sde, hull.type_id, slot.type_id, slot.flag) { return Err(refuse()); }
            }
            let mut needed: Vec<(SlotRequest, Option<Item>)> = Vec::new();
            for slot in &sub_entries {
                let occupant = slots.iter().find(|item| item.flag_id == slot.flag).cloned();
                match &occupant {
                    Some(item) if item.type_id == slot.type_id => {
                        // Satisfied member; the single final-combination pass
                        // proves the whole kept set, never a type match alone.
                    }
                    _ => needed.push((**slot, occupant)),
                }
            }
            if !needed.is_empty() {
                // A demanded map that does not cover every visible subsystem
                // slot is malformed; the client refuses it before calling.
                if !(count > 0 && sub_entries.len() == count as usize) { return Err(refuse()); }
                // Allocate stock per member first: only a member that cannot
                // be supplied is a real shortage; the stocked members of an
                // uncommitted combination keep their incumbents and are not
                // reported.
                let mut chosen: Vec<(SlotRequest, Option<Item>, i64)> = Vec::new();
                let mut all_stocked = true;
                for (slot, occupant) in &needed {
                    match peek_stock(&by_id, &usable_ids, parsed.candidates.get(&slot.type_id)) {
                        Some(id) => chosen.push((*slot, occupant.clone(), id)),
                        None => { add_missing(&mut missing, slot.type_id, 1)?; all_stocked = false; }
                    }
                }
                if all_stocked {
                    // Swap each member of the combination in one transaction;
                    // the final `validate_fit` pass below proves the finished
                    // set against the real final state; no intermediate
                    // layout is ever judged or committed.
                    for (slot, occupant, id) in &chosen {
                        if let Some(item) = occupant {
                            let loaded = charge_rows.iter().find(|row| row.flag_id == item.flag_id && row.quantity > 0).map(|row| (row.type_id, row.binding_owner));
                            bank_changed |= unfit_slot(tx, sde, outbox, parsed.ship_id, item, &hangar, policy, fences, &mut deposits, loaded, &online_ids, &locks).await?;
                            outbox.event(crate::lua::events::GameEvent::ItemsMoved {
                                char_id, item_id: item.item_id, from_location_id: parsed.ship_id,
                                to_location_id: hull.location_id, quantity: infinity_service::item_volume::stack_size(item.singleton, item.quantity) });
                            touched.push((item.item_id, item.flag_id));
                            slots.retain(|existing| existing.item_id != item.item_id);
                        }
                        let (item, take) = take_one(&mut by_id, *id)?;
                        let moved = move_core(tx, sde, outbox, &item, &Destination::owned(char_id, parsed.ship_id, slot.flag),
                            take, Custody::Preserve, &locks, None, None, char_id).await?.ok_or_else(refuse)?;
                        let row = if take.is_none() {
                            Item { location_id: parsed.ship_id, flag_id: slot.flag, owner_id: char_id, singleton: true, ..item }
                        } else {
                            load_items(tx, sde, ItemQuery::Id(moved)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?
                        };
                        slots.retain(|existing| existing.flag_id != slot.flag);
                        slots.push(row);
                        fitted_now.push(moved);
                        touched.push((moved, slot.flag));
                        outbox.event(crate::lua::events::GameEvent::ItemsMoved {
                            char_id, item_id: moved, from_location_id: parsed.source_location,
                            to_location_id: parsed.ship_id, quantity: 1 });
                    }
                    // The demanded combination changed the hull's effective
                    // attributes; ordinary-slot legality is judged on the
                    // resulting state.
                    boundary_fit = Fit::load(tx, sde.clone(), char_id, parsed.ship_id).await?;
                }
            }
        }
        for slot in &parsed.modules {
            if !planning::is_subsystem_flag(slot.flag) { queue.push_back(*slot); }
        }
    }

    // ---------- ordinary module and rig slots ----------
    while let Some(slot) = queue.pop_front() {
        let rig = planning::is_rig_flag(slot.flag);
        if rig && !parsed.fit_rigs { continue; }
        // The demanded (flag, type) pair itself must be legal on this hull;
        // an illegal slot refuses, never reports missing.
        if !fit_validation::demand_legal(&boundary_fit.dogma, sde, hull.type_id, slot.type_id, slot.flag) { return Err(refuse()); }
        let occupant = slots.iter().find(|item| item.flag_id == slot.flag).cloned();
        match &occupant {
            Some(item) if item.type_id == slot.type_id => {
                // Satisfied occupant; the single final-combination pass below
                // proves the whole kept set, not just a type match.
                continue;
            }
            Some(_) if rig => {
                // A mismatched rig in the bay is not a stock shortage: an
                // ordinary hull structurally refuses the demand without
                // destroying anything; on a modular hull the client permits
                // the replacement and the displaced rig returns to the
                // hangar like any other unfitted member.
                if hull.group_id != i64::from(GROUP_STRATEGIC_CRUISER) { return Err(refuse()); }
            }
            _ => {}
        }
        // Allocate stock before any unfit: only a real shortage is missing,
        // and a shortage leaves the working occupant in place.
        let Some(id) = peek_stock(&by_id, &usable_ids, parsed.candidates.get(&slot.type_id)) else {
            add_missing(&mut missing, slot.type_id, 1)?;
            continue;
        };
        if new_hull {
            match candidate_skills(tx, sde, &mut boundary_fit, &by_id[&id]).await {
                Ok(()) => {}
                Err(CallError::User { msg, .. }) if msg == messages::MSG_FITTING_HAS_SKILL_PREREQUISITES => {
                    add_missing(&mut missing, slot.type_id, 1)?;
                    continue;
                }
                Err(error) => return Err(error),
            }
        }
        if let Some(item) = &occupant {
            let loaded = charge_rows.iter().find(|row| row.flag_id == item.flag_id && row.quantity > 0).map(|row| (row.type_id, row.binding_owner));
            bank_changed |= unfit_slot(tx, sde, outbox, parsed.ship_id, item, &hangar, policy, fences, &mut deposits, loaded, &online_ids, &locks).await?;
            outbox.event(crate::lua::events::GameEvent::ItemsMoved {
                char_id, item_id: item.item_id, from_location_id: parsed.ship_id,
                to_location_id: hull.location_id, quantity: infinity_service::item_volume::stack_size(item.singleton, item.quantity) });
            touched.push((item.item_id, item.flag_id));
            slots.retain(|existing| existing.item_id != item.item_id);
        }
        let (item, take) = take_one(&mut by_id, id)?;
        let moved = move_core(tx, sde, outbox, &item, &Destination::owned(char_id, parsed.ship_id, slot.flag),
            take, Custody::Preserve, &locks, None, None, char_id).await?.ok_or_else(refuse)?;
        let row = if take.is_none() {
            Item { location_id: parsed.ship_id, flag_id: slot.flag, owner_id: char_id, singleton: true, ..item }
        } else {
            load_items(tx, sde, ItemQuery::Id(moved)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?
        };
        slots.retain(|existing| existing.flag_id != slot.flag);
        slots.push(row);
        fitted_now.push(moved);
        touched.push((moved, slot.flag));
        outbox.event(crate::lua::events::GameEvent::ItemsMoved {
            char_id, item_id: moved, from_location_id: parsed.source_location,
            to_location_id: parsed.ship_id, quantity: 1 });
    }

    // ---------- holds: cargo (merged), drones, fighters ----------
    // An existing bay quantity is a target, not an amount to re-add; the
    // post-refund rows are the truth, and arithmetic is checked, never
    // masked by saturating or an overflowing sum.
    for (flag, demands) in [(FLAG_CARGO, &parsed.cargo), (FLAG_DRONE_BAY, &parsed.drones), (FLAG_FIGHTER_BAY, &parsed.fighters)] {
        for (&type_id, &wanted) in demands {
            let mut existing: i64 = 0;
            for item in post_partition.retained.iter().filter(|i| i.flag_id == flag && i.type_id == type_id) {
                existing = existing.checked_add(infinity_service::item_volume::stack_size(item.singleton, item.quantity))
                    .ok_or_else(|| CallError::Internal(anyhow!("bay quantity overflow")))?;
            }
            let mut left = wanted.checked_sub(existing)
                .ok_or_else(|| CallError::Internal(anyhow!("bay quantity underflow")))?.max(0);
            if left <= 0 { continue; }
            if let Some(ids) = parsed.candidates.get(&type_id) {
                for &id in ids {
                    if left <= 0 { break; }
                    let Some(item) = by_id.get(&id).cloned() else { continue };
                    if !usable_ids.contains(&id) { continue; }
                    let usable = infinity_service::item_volume::stack_size(item.singleton, item.quantity);
                    if usable <= 0 { continue; }
                    let take_amount = usable.min(left);
                    let take = (!item.singleton && take_amount < usable).then_some(take_amount);
                    if new_hull {
                        let additions = [hold_storage::Addition { type_id, singleton: item.singleton, quantity: take_amount }];
                        match hold_storage::check_destination(tx, sde, char_id, parsed.ship_id, flag,
                            &additions, hold_storage::Replaced::default(), hold_storage::CapacitySource::Current).await {
                            Ok(_) => {}
                            Err(CallError::User { msg, .. }) if holds::descriptor(flag).is_some_and(|hold| hold.full == msg) => {
                                break;
                            }
                            Err(error) => return Err(error),
                        }
                    }
                    let moved = move_core(tx, sde, outbox, &item, &Destination::owned(char_id, parsed.ship_id, flag),
                        take, Custody::Preserve, &locks, None, None, char_id).await?.ok_or_else(refuse)?;
                    if take.is_some() {
                        by_id.get_mut(&id).ok_or_else(refuse)?.quantity -= take_amount;
                    } else {
                        by_id.remove(&id);
                    }
                    outbox.event(crate::lua::events::GameEvent::ItemsMoved {
                        char_id, item_id: moved, from_location_id: parsed.source_location,
                        to_location_id: parsed.ship_id, quantity: take_amount });
                    left -= take_amount;
                }
            }
            if left > 0 { add_missing(&mut missing, type_id, left)?; }
        }
    }

    // ---------- online the modules this call fitted ----------
    // An online-capable module lands online only when the finished fit can
    // power it and skills are met; a client-visible refusal (CPU, grid,
    // skills) leaves it offline, which is legal. An internal failure is a
    // rollback, never a silently-offline module.
    crate::services::ship_stance::state::ensure_initialized_tx(tx, sde, outbox, &hull).await?;
    let mut final_fit = Fit::load(tx, sde.clone(), char_id, parsed.ship_id).await?;
    let final_modules = infinity_storage::dao::items::fit::modules(tx, parsed.ship_id).await.map_err(db_err)?;
    let mut accepted = Vec::new();
    for &moved in &fitted_now {
        let type_id = slots.iter().find(|item| item.item_id == moved).map(|item| item.type_id).unwrap_or(0);
        if !sde.types.effects(type_id).iter().any(|effect| i64::from(effect.effect_id) == EFFECT_ONLINE) { continue; }
        match fit_validation::validate_online_loaded(&mut final_fit, sde, &final_modules, moved) {
            Ok(()) => {
                let module = slots.iter().find(|item| item.item_id == moved).ok_or_else(refuse)?;
                online::validate_online_subject(sde, policy, &hull, module, &final_fit)?;
                if !final_modules.iter().any(|row| row.item_id == moved && row.online) { accepted.push(module); }
            }
            Err(CallError::User { .. }) => {}
            Err(e) => return Err(e),
        }
    }
    // The finished fit is proven as one complete real combination: every
    // final module (kept, swapped or newly fitted) passes the single
    // structural rule, so a subsystem swap that shrinks another rack or a
    // hardpoint is caught; transient states never commit.
    for module in &final_modules {
        fit_validation::validate_fit_loaded(&final_fit, sde, &final_modules, module.item_id)?;
    }

    online::online_loaded_many(tx, policy, outbox, fences, &hull, &accepted).await?;
    let final_fit = online::reconcile_from_fit(tx, sde, outbox, fences, char_id, parsed.ship_id, final_fit).await?;
    // Every populated ship hold, not just cargo, must still fit its
    // contents under the finished fit.
    check_holds(tx, sde, char_id, parsed.ship_id, &final_fit).await?;
    online::fitting::finish(tx, before, final_fit, outbox).await?;
    for stop in combat::banks::changes(tx, parsed.ship_id, bank_before).await? { outbox.operation(MoveEffect::Bank(stop)); }
    if bank_changed {
        outbox.notify_client("OnWeaponBanksChanged", vec![Value::Int(parsed.ship_id), combat::banks(tx, parsed.ship_id).await?]);
    }
    let seeds = if held { combat::loaded::seed_entries(tx, parsed.ship_id, &touched).await? } else { Vec::new() };
    let missing: Vec<(i32, i64)> = missing.into_iter().filter(|&(_, qty)| qty > 0).collect();
    Ok((missing, seeds))
}
