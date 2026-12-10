//! Multi-fit stock selection and authorized acquisition into a personal hangar.
//! Mirrors multiFitWnd.py's equipment-container choice. Uses the common inventory
//! reachability, take preparation, guarded movement and service-life authorities;
//! no independent assembly, movement SQL or transaction runner lives here.

use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};
use infinity_core::{consts::{CORP_HANGAR_DIVISIONS, FLAG_CARGO, FLAG_CORP_SAG1, FLAG_HANGAR}, messages};
use infinity_service::{call::{db_err, notify_error, CallError}, identity::Identity,
    items::{custody, load_items}, inventory};
use infinity_storage::{Executor, dao::{items::{deliveries, loading::{Item, ItemQuery},
    parent_locks::{LockRequest, LockStrength, LockedItems}, service_life}, repairable_ship::ItemId}};
use infinity_sde::Sde;
use crate::{db::outbox::Outbox, services::{combat::reload_recovery::TakePreparation,
    inventory::{access::Container, destination::{Custody, Destination},
        movement::{self, authority, MoveEffect}, reachability::{Endpoint, Reachability}}}};

fn refuse() -> CallError { notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION) }

pub(super) struct Prepared<'tx> {
    pub hull: Item,
    pub equipment: Equipment<'tx>,
}

pub(super) struct Equipment<'tx> {
    entries: Vec<(Item, i64, Destination, Custody, Option<TakePreparation>)>,
    locks: LockedItems<'tx>,
    order: BTreeMap<i64, usize>,
}

async fn check_source(
    tx: &(impl Executor + ?Sized), sde: &Sde, identity: &Identity, reach: &Reachability, station: i64, source: i64,
) -> Result<Option<Vec<i32>>, CallError> {
    if source == station {
        reach.check(tx, sde, Endpoint { location: station, flag: FLAG_HANGAR }).await?;
        return Ok(None);
    }
    if let Some(corp) = inventory::office_owner(tx, source).await? {
        if inventory::office_at(tx, corp, station).await? != Some(source) {
            return Err(notify_error(messages::NO_CORPORATION_HANGAR_TAKE_ROLE));
        }
        let mut flags = Vec::new();
        for flag in FLAG_CORP_SAG1..FLAG_CORP_SAG1 + CORP_HANGAR_DIVISIONS {
            if inventory::may_take_corp_hangar(tx, identity.char_id, corp, station, flag).await? { flags.push(flag); }
        }
        let flag = flags.first().copied().ok_or_else(|| notify_error(messages::NO_CORPORATION_HANGAR_TAKE_ROLE))?;
        reach.check(tx, sde, Endpoint { location: source, flag }).await?;
        return Ok(Some(flags));
    }
    let parent = load_items(tx, sde, ItemQuery::Id(source)).await.map_err(db_err)?
        .into_iter().next().ok_or_else(refuse)?;
    if !parent.singleton || !custody::is_ordinary_container(sde, parent.type_id) { return Err(refuse()); }
    match inventory::custody_allowed(tx, sde, source, identity.char_id, Some(station), true).await? {
        Some(false) => return Err(notify_error(messages::NO_CORPORATION_HANGAR_TAKE_ROLE)),
        Some(true) => {}
        None if parent.owner_id == identity.char_id => {}
        None => return Err(refuse()),
    }
    reach.check(tx, sde, Endpoint { location: source, flag: FLAG_CARGO }).await?;
    Ok(None)
}

/// Rebuild selection on every transaction attempt. Only the current hull's
/// demand is checked; a later hull's shortage cannot undo earlier commits.
pub(super) async fn prepare<'tx>(
    tx: &'tx (impl Executor + ?Sized), sde: &Arc<Sde>, identity: &Identity, reach: &Reachability,
    station: i64, source: i64, hull_type: i32, demand: &BTreeMap<i32, i64>, low_life: bool,
) -> Result<Result<Prepared<'tx>, Vec<(i32, i64)>>, CallError> {
    let office_flags = check_source(tx, sde, identity, reach, station, source).await?;
    let hangar = load_items(tx, sde, ItemQuery::OwnerLocationFlag(identity.char_id, station, FLAG_HANGAR)).await.map_err(db_err)?;
    let mut rows: BTreeMap<i64, Item> = hangar.iter().filter(|item| item.type_id == hull_type && !item.singleton
        && Some(item.item_id) != identity.ship_id).map(|item| (item.item_id, item.clone())).collect();
    let equipment = if source == station { hangar } else {
        let query = match &office_flags {
            Some(flags) => ItemQuery::LocationFlags(source, flags),
            None => ItemQuery::Location(source),
        };
        load_items(tx, sde, query).await.map_err(db_err)?
    };
    let equipment_ids: BTreeSet<_> = equipment.iter().filter(|item| demand.contains_key(&item.type_id)
        && Some(item.item_id) != identity.ship_id).map(|item| item.item_id).collect();
    rows.extend(equipment.into_iter().filter(|item| equipment_ids.contains(&item.item_id)).map(|item| (item.item_id, item)));
    let physical: Vec<_> = rows.keys().filter_map(|&id| ItemId::new(id)).collect();
    let life = service_life::get_many(tx, &physical).await.map_err(db_err)?;
    let damage = |item: &Item| ItemId::new(item.item_id).and_then(|id| life.get(&id)).copied().unwrap_or(0.0);
    rows.retain(|_, item| infinity_service::item_volume::stack_size(item.singleton, item.quantity) > 0
        && (!sde.repairable_ship.has_service_life(item.group_id as i32, item.category_id as i32)
            || damage(item) < sde.repairable_ship.max_life()));
    let mut ordered: Vec<_> = rows.values().collect();
    ordered.sort_by(|a, b| {
        let life_order = if low_life { damage(b).total_cmp(&damage(a)) } else { std::cmp::Ordering::Equal };
        life_order.then_with(|| a.item_id.cmp(&b.item_id))
    });
    let hull = ordered.iter().copied().find(|item| item.type_id == hull_type && !item.singleton
        && item.owner_id == identity.char_id && item.location_id == station && item.flag_id == FLAG_HANGAR
        && Some(item.item_id) != identity.ship_id).cloned();
    let mut missing = BTreeMap::new();
    if hull.is_none() { missing.insert(hull_type, 1_i64); }
    let mut selected = BTreeMap::new();
    for (&ty, &wanted) in demand {
        let mut left = wanted;
        for item in ordered.iter().copied().filter(|item| item.type_id == ty && equipment_ids.contains(&item.item_id)) {
            let reserved = i64::from(hull.as_ref().is_some_and(|hull| hull.item_id == item.item_id));
            let available = infinity_service::item_volume::stack_size(item.singleton, item.quantity) - reserved;
            let amount = available.min(left);
            if amount > 0 { selected.insert(item.item_id, (item.clone(), amount)); left -= amount; }
            if left == 0 { break; }
        }
        if left > 0 { super::add(&mut missing, ty, left)?; }
    }
    if !missing.is_empty() { return Ok(Err(missing.into_iter().collect())); }
    let hull = hull.ok_or_else(refuse)?;
    // Discover the entire take closure and ancestors before locking any row.
    // The shared lock planner sorts and deduplicates all roots and parents.
    let mut ids: Vec<_> = selected.keys().copied().collect();
    ids.push(hull.item_id);
    if source != station { ids.push(source); }
    ids.sort_unstable();
    ids.dedup();
    let lineages = deliveries::ancestry_many(tx, &ids).await.map_err(db_err)?;
    let mut requests = custody::custody_requests(sde, &ids, &lineages)?;
    let mut preparations = BTreeMap::new();
    let mut optional = BTreeSet::new();
    for (&id, (item, _)) in &selected {
        if item.owner_id == identity.char_id && item.location_id == station && item.flag_id == FLAG_HANGAR { continue; }
        let preparation = TakePreparation::capture(tx, sde, id).await?;
        requests.extend(preparation.closure().iter().map(|&item_id| LockRequest { item_id, strength: LockStrength::Update }));
        requests.extend(preparation.ancestors().iter().map(|&item_id| LockRequest { item_id, strength: LockStrength::Share }));
        requests.extend_from_slice(preparation.refund().requests());
        optional.extend(preparation.refund().candidate_ids());
        preparations.insert(id, preparation);
    }
    let strict: BTreeSet<_> = requests.iter().map(|request| request.item_id).collect();
    let optional: Vec<_> = optional.into_iter().filter(|id| !strict.contains(id)).collect();
    requests.extend(optional.iter().map(|&item_id| LockRequest { item_id, strength: LockStrength::Update }));
    let locks = custody::lock_items(tx, sde, &requests, &optional).await?;
    for item in std::iter::once(&hull).chain(selected.values().map(|(item, _)| item)) {
        if !locks.row(item.item_id).is_some_and(|row| row.matches_item_metadata(item)) { return Err(refuse()); }
    }
    // Recheck selected source ACLs under the custody/office parent locks.
    check_source(tx, sde, identity, reach, station, source).await?;
    let items: Vec<_> = selected.values().map(|(item, _)| item.clone()).collect();
    let destination = Container::Hangar { station_id: station, owner_id: identity.char_id };
    let authorized = authority::authorize_moves(tx, sde, identity, reach, &items, Some(source), &destination, Some(FLAG_HANGAR))
        .await?.ok_or_else(refuse)?;
    let _ = movement::validation::validate(tx, sde, &hull, &Destination::owned(identity.char_id, station, FLAG_HANGAR),
        None, Custody::Preserve, &locks).await?;
    let mut entries = Vec::new();
    for ((item, (destination, custody)), (_, (_, quantity))) in items.into_iter().zip(authorized).zip(selected) {
        let preparation = preparations.remove(&item.item_id);
        if let Some(preparation) = &preparation {
            preparation.revalidate(tx).await?;
            preparation.refund().revalidate(tx, sde, &locks).await?;
        }
        entries.push((item, quantity, destination, custody, preparation));
    }
    let order = ordered.iter().enumerate().map(|(rank, item)| (item.item_id, rank)).collect();
    Ok(Ok(Prepared { hull, equipment: Equipment { entries, locks, order } }))
}

/// Take exactly the selected demand. The caller owns the single ship transaction.
pub(super) async fn take(
    tx: &(impl Executor + ?Sized), sde: &Arc<Sde>, outbox: &mut Outbox<MoveEffect>,
    character: i64, station: i64, equipment: Equipment<'_>,
) -> Result<BTreeMap<i32, Vec<i64>>, CallError> {
    let mut candidates: BTreeMap<i32, Vec<(usize, i64)>> = BTreeMap::new();
    // Writes remain in primary-key order, while allocation order retains the
    // original physical item's lifetime rank even when a split mints a new id.
    for (item, quantity, destination, custody, mut preparation) in equipment.entries {
        let id = if item.owner_id == character && item.location_id == station && item.flag_id == FLAG_HANGAR {
            item.item_id
        } else {
            let available = infinity_service::item_volume::stack_size(item.singleton, item.quantity);
            let amount = (!item.singleton && quantity < available).then_some(quantity);
            let moved = movement::move_core(tx, sde, outbox, &item, &destination, amount, custody, &equipment.locks,
                preparation.as_mut(), None, character).await?.ok_or_else(refuse)?;
            outbox.event(crate::lua::events::GameEvent::ItemsMoved {
                char_id: character, item_id: moved, from_location_id: item.location_id,
                to_location_id: station, quantity,
            });
            moved
        };
        candidates.entry(item.type_id).or_default().push((equipment.order[&item.item_id], id));
    }
    Ok(candidates.into_iter().map(|(ty, mut ids)| {
        ids.sort_unstable();
        (ty, ids.into_iter().map(|(_, id)| id).collect())
    }).collect())
}
