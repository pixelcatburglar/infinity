//! Inventory stack merges, splits and trashing for
//! `eve/client/script/environment/invCache.py`. Uses `game.items`, trade
//! reservations, corporate custody and SDE data; staged trade items and
//! corporation vote-locked blueprint originals are not mutable. Persistent merges
//! require exact game.item_soul_bindings identity; StackAll partitions by binding.
//! Pure merge planning lives in `plan`; merged rows notify from the in-memory
//! result, reusing each corporate division's current authority and audience.
//! Captured endpoint ancestry supplies the complete physical hull lock set;
//! economy, ship and loaded-hold gates remain ordered through publication.

use super::access::{Container}; use infinity_service::inventory::{custody_allowed, may_take_corp_hangar};
use super::reachability::{Endpoint, Reachability};
use crate::client::Client;
use infinity_core::consts::{FLAG_CARGO, FLAG_HANGAR, IX_LOCATION_ID, IX_STACK_SIZE, LOCATION_JUNKYARD};
use infinity_storage::dao::items::{inventory as inventory_dao, loading::{Item, ItemQuery}, quantities};
use {infinity_storage::Executor, crate::db::outbox::{dispatch_client, Outbox}};
use infinity_core::messages;
use infinity_sde::Sde;
use infinity_service::call::{db_err, notify_error, CallError}; use infinity_service::items::load_items;
use marshal::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

use super::destination::ParentSnapshot;

pub(in crate::services::inventory) mod plan;
pub(super) async fn capture_parents(ex: &(impl Executor + ?Sized), sde: &Sde, endpoints: &[Endpoint]) -> Result<Vec<ParentSnapshot>, CallError> {
    let mut ids: Vec<_> = endpoints.iter().map(|endpoint| endpoint.location).collect();
    ids.sort_unstable();
    ids.dedup();
    let mut parents = Vec::new();
    for id in ids {
        let Some(item) = load_items(ex, sde, ItemQuery::Id(id)).await.map_err(db_err)?.into_iter().next() else { continue };
        if item.category_id == i64::from(infinity_core::consts::CATEGORY_SHIP) || infinity_service::inventory::office_owner(ex, id).await?.is_some() { continue; }
        let ancestry = infinity_storage::dao::items::deliveries::ancestry(ex, id).await.map_err(db_err)?;
        parents.push(ParentSnapshot { item, ancestry });
    }
    Ok(parents)
}

pub(super) async fn lock_parents<'tx>(
    ex: &'tx (impl Executor + ?Sized), sde: &Sde, parents: &[ParentSnapshot], items: &[Item], write_ids: &[i64],
) -> Result<infinity_storage::dao::items::parent_locks::LockedItems<'tx>, CallError> {
    use infinity_storage::dao::items::parent_locks::{LockRequest, LockStrength};
    let mut lineages = Vec::new();
    let mut requests: Vec<_> = write_ids.iter().map(|id| LockRequest { item_id: *id, strength: LockStrength::Update }).collect();
    for location in items.iter().map(|item| item.location_id).chain(parents.iter().map(|parent| parent.item.item_id)) {
        let ancestry = infinity_storage::dao::items::deliveries::ancestry(ex, location).await.map_err(db_err)?;
        requests.extend(infinity_service::items::custody::parent_requests(sde,
            ancestry.iter().map(|row| (row.item_id, row.type_id)), LockStrength::Update, LockStrength::Share)?);
        lineages.push((location, ancestry));
    }
    for parent in parents {
        if infinity_service::items::custody::is_ordinary_container(sde, parent.item.type_id) {
            requests.push(LockRequest { item_id: parent.item.item_id, strength: LockStrength::Update });
        }
    }
    let locks = infinity_service::items::custody::lock_items(ex, sde, &requests, &[]).await?;
    for (location, ancestry) in lineages {
        if infinity_storage::dao::items::deliveries::ancestry(ex, location).await.map_err(db_err)? != ancestry {
            return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
        }
    }
    super::destination::ParentGuard::revalidate(&locks, parents)?;
    Ok(locks)
}


fn same_snapshot(before: &[Item], current: &[Item]) -> bool {
    if before.len() != current.len() { return false; }
    let by_id: std::collections::HashMap<_, _> = before.iter().map(|item| (item.item_id, item)).collect();
    current.iter().all(|item| by_id.get(&item.item_id).is_some_and(|old|
        old.owner_id == item.owner_id && old.location_id == item.location_id && old.flag_id == item.flag_id
            && old.type_id == item.type_id && old.singleton == item.singleton && old.quantity == item.quantity
            && old.binding_owner == item.binding_owner))
}


pub(super) async fn mutation_corporate(ex: &(impl Executor + ?Sized), sde: &Sde, item: &Item, me: i64, station: Option<i64>, shared: bool) -> Result<bool, CallError> {
    super::audit::refuse_locked(ex, sde, item).await?;
    if shared && station.is_none() { return Ok(false); }
    if let Some(allowed) = custody_allowed(ex, sde, item.item_id, me, station, true).await? {
        if !allowed { return Err(notify_error(messages::NO_CORPORATION_HANGAR_TAKE_ROLE)); }
        return Ok(true);
    }
    if item.owner_id != me && !shared {
        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    }
    Ok(false)
}

async fn apply_merges<X: Send>(db: &(impl Executor + ?Sized), sde: &Arc<Sde>, checked: &super::reachability::CheckedEndpoints, audience: &super::notifications::ResolvedAudience, outbox: &mut Outbox<X>, items: Vec<Item>, ops: &[(i64, i64, i64)], me: i64, station: Option<i64>) -> Result<Vec<(i64, i64)>, CallError> {
    let mut corporate = BTreeMap::new();
    let mut viewers = BTreeMap::new();
    for item in &items {
        let partition = (item.location_id, item.flag_id, item.owner_id);
        if corporate.contains_key(&partition) { continue; }
        let endpoint = Endpoint { location: item.location_id, flag: item.flag_id };
        let shared = checked.lineage(endpoint.location).is_some_and(|rows| super::movement::authority::shared_lineage(sde, endpoint, rows.len(), |id| rows.get(&id)));
        let is_corporate = mutation_corporate(db, sde, item, me, station, shared).await?;
        corporate.insert(partition, is_corporate);
        if is_corporate && !viewers.contains_key(&(item.location_id, item.flag_id)) {
            viewers.insert((item.location_id, item.flag_id), infinity_service::inventory::corp_item_viewers(db, item).await?);
        }
    }
    let changes = plan::plan_merges(&items, ops)?;
    for item in items.iter().filter(|item| changes.contains_key(&item.item_id)) { super::audit::refuse_locked(db, sde, item).await?; }
    let fighter_ids: Vec<_> = items.iter().filter(|item| item.category_id == i64::from(infinity_core::consts::CATEGORY_FIGHTER) && changes.contains_key(&item.item_id)).map(|item| item.item_id).collect();
    if !fighter_ids.is_empty() && infinity_storage::dao::items::fighters::has_history(db, &fighter_ids).await.map_err(db_err)? {
        return Err(notify_error(infinity_core::messages::fighters::UNAVAILABLE));
    }
    let mut holds = BTreeMap::<(i64, i32), (Vec<super::hold_storage::Addition>, Vec<i64>)>::new();
    for item in items.iter().filter(|item| changes.contains_key(&item.item_id)) {
        let entry = holds.entry((item.location_id, item.flag_id)).or_default();
        entry.1.push(item.item_id);
        if let Some(quantity) = changes[&item.item_id].quantity {
            entry.0.push(super::hold_storage::Addition { type_id: item.type_id, singleton: item.singleton, quantity: i64::from(quantity) });
        }
    }
    for ((location, flag), (additions, excluded)) in holds {
        let capacity_owner = load_items(db, sde, ItemQuery::Id(location)).await.map_err(db_err)?.into_iter()
            .next().map_or(me, |row| row.owner_id);
        super::hold_storage::check_destination(db, sde, capacity_owner, location, flag, &additions,
            super::hold_storage::Replaced { items: &excluded, reloads: &[] }, super::hold_storage::CapacitySource::Current).await?;
    }
    if !quantities::apply(db, &changes).await.map_err(db_err)? { return Err(notify_error(messages::INSUFFICIENT_ITEM_QUANTITY)); }
    let mut changed = Vec::new();
    for item in items {
        if let Some(change) = changes.get(&item.item_id) {
            changed.push((item.item_id, item.location_id));
            let updated = if let Some(quantity) = change.quantity { Item { quantity, ..item.clone() } } else { Item { location_id: LOCATION_JUNKYARD, ..item.clone() } };
            let key = if change.quantity.is_some() { IX_STACK_SIZE } else { IX_LOCATION_ID };
            let old = if change.quantity.is_some() { item.quantity as i64 } else { item.location_id };
            audience.item_change(outbox, &item, &updated, vec![(key, Value::Int(old))], me);
            if corporate[&(item.location_id, item.flag_id, item.owner_id)] {
                for &character in &viewers[&(item.location_id, item.flag_id)] {
                    infinity_service::items::notify_owner_item_change(outbox, &updated, character, [(key, Value::Int(old))]);
                }
            } else {
                outbox.notify_client("OnItemChange", vec![
                    infinity_service::items::item_row(&updated),
                    infinity_service::items::item_change_dict([(key, Value::Int(old))]),
                    Value::None,
                ]);
            }
        }
    }
    Ok(changed)
}

pub(super) async fn merge_operations(c: &mut Client, container: &Container, source_container: Option<i64>, ops: Vec<(i64, i64, i64)>) -> Result<(), CallError> {
    if let Container::Item(id) = container {
        let actor_identity = super::npc_loot::client_identity(c);
        if let Some(system) = c.session.int("solarsystemid") {
            match super::npc_loot::view(&c.world, &actor_identity, system, *id).await {
                crate::space::system::npc_wrecks::NpcWreckLookup::Ready(view) => {
                    // Same turn view plus the shared pure plan; ops naming items
                    // outside the root are ignored exactly like missing rows.
                    if let Some(source_container) = source_container {
                        if source_container != *id
                            && ops.iter().any(|&(source, _, _)| view.items.iter().any(|item| item.item_id == source)) {
                            return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                        }
                    }
                    let changes = plan::plan_merges(&view.items, &ops)?;
                    if !changes.is_empty() {
                        let expected = view.identity.clone();
                        c.world.with(system, move |s| s.mutate_npc_loot(&actor_identity, &expected,
                            crate::space::system::npc_wrecks::NpcLootMutation::Quantities(changes))).await
                            .unwrap_or_else(|| Err(super::npc_loot::busy()))?;
                    }
                    return Ok(());
                }
                crate::space::system::npc_wrecks::NpcWreckLookup::Refused(error) =>
                    return Err(error),
                crate::space::system::npc_wrecks::NpcWreckLookup::Denied =>
                    return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)),
                crate::space::system::npc_wrecks::NpcWreckLookup::Busy(claim) => {
                    super::npc_loot::reconcile_busy(&c.world, &c.sde, claim).await;
                    return Err(super::npc_loot::busy());
                }
                crate::space::system::npc_wrecks::NpcWreckLookup::Absent => {}
            }
        }
    }
    let me = c.session.int("charid").unwrap_or(0);
    let station = c.session.int("stationid");
    let ids: Vec<i64> = ops.iter().flat_map(|&(source, dest, _)| [source, dest]).collect();
    let mut snapshots = load_items(&c.db, &c.sde, ItemQuery::Ids(&ids)).await.map_err(db_err)?;
    let endpoints: Vec<_> = snapshots.iter().map(|item| Endpoint { location: item.location_id, flag: item.flag_id }).collect();
    let mut reach = Reachability::capture(&infinity_service::identity::Identity::from_session(&c.session), &c.db, &c.world, c.session.int("solarsystemid"), &endpoints).await?;
    let hulls: Vec<_> = reach.ship_ids(&c.sde).filter(|_| station.is_none()).collect();
    let ships: Vec<_> = c.session.int("solarsystemid").into_iter()
        .flat_map(|system| hulls.iter().map(move |&ship| (system, ship))).collect();
    let armed = crate::services::combat::loaded::LoadedHolds::arm(&c.world, &ships, notify_error(messages::fitting::CHARGES_SETTLING)).await?;
    let _lock = infinity_economy::market::lock().await;
    let _ships = c.world.lock_ships(&hulls).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock(&c.world, armed, notify_error(messages::fitting::CHARGES_SETTLING)).await?;
    holds.project_items(&mut snapshots);
    let settle = holds.settlement();
    let prepared = async {
        let audience = super::notifications::Audience::capture(&infinity_service::identity::Identity::from_session(&c.session), &c.db, &c.world, c.session.int("solarsystemid"), &endpoints).await?;
        let parents = capture_parents(&c.db, &c.sde, &endpoints).await?;
        Ok::<_, CallError>((audience, parents))
    }.await;
    let (audience, parents) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => return holds.finish(&c.db, &c.world, Err(error), &[]).await,
    };
    let container = container.clone();
    let db = c.db.clone();
    let sde = c.sde.clone();
    let world = c.world.clone();
    let space_system = c.session.int("solarsystemid");
    // `reach` moves into the transaction closure; its captured lineage names
    // which root each op touches, while the write authority is the fresh
    // refresh taken below after every prefetch and lock already stands: a
    // foreign-source merge into a depot is an Add, relocating inside the same
    // depot or taking out of it is a Take.
    let root_of = |item_id: i64| snapshots.iter().find(|item| item.item_id == item_id)
        .and_then(|item| reach.depot_root(item.location_id)).map(|observed| observed.item_id);
    let mut depot_writes: Vec<(i64, super::deployable_access::DepotCapability)> = Vec::new();
    for &(source, dest, _) in &ops {
        let (src_root, dst_root) = (root_of(source), root_of(dest));
        if let Some(root) = dst_root {
            depot_writes.push((root, if src_root == Some(root) {
                super::deployable_access::DepotCapability::Take
            } else { super::deployable_access::DepotCapability::Add }));
        }
        if let Some(root) = src_root {
            if Some(root) != dst_root { depot_writes.push((root, super::deployable_access::DepotCapability::Take)); }
        }
    }
    depot_writes.sort_by_key(|&(id, capability)| (id, std::cmp::Reverse(capability as u8)));
    depot_writes.dedup_by_key(|write| write.0);
    if reach.refresh_depots(&world, &depot_writes, false).await.is_none() {
        return holds.finish(&db, &world, Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)), &[]).await;
    }
    let depot_accessed: Vec<_> = depot_writes.iter().filter_map(|&(id, _)| reach.depot(id)).collect();
    holds.may_execute();
    let result = db.transaction(
        move |tx, outbox: &mut Outbox| {
            let ops = ops.clone();
            let sde = sde.clone();
            let container = container.clone();
            let reach = reach.clone();
            let audience = audience.clone();
            let snapshots = snapshots.clone();
            let parents = parents.clone();
            let settle = settle.clone();
            Box::pin(async move {
                settle.lock_roots_in(tx).await?;
                settle.settle_in(tx, outbox).await?;
                if snapshots.iter().any(|item| infinity_service::inventory::is_cycle_cargo_flag(item.flag_id)) {
                    settle.refresh_cargo_on_commit(outbox);
                }
                let write_ids: Vec<_> = plan::plan_merges(&snapshots, &ops)?.into_keys().collect();
                let _locks = lock_parents(tx, &sde, &parents, &snapshots, &write_ids).await?;
                let ids: Vec<i64> = ops.iter().flat_map(|&(source, dest, _)| [source, dest]).collect();
                if !infinity_storage::dao::items::reservations::reserved(tx, &ids).await.map_err(db_err)?.is_empty() {
                    return Err(notify_error(messages::trade::TRADE_ITEM_RESERVED));
                }
                let items = load_items(tx, &sde, ItemQuery::Ids(&ids)).await.map_err(db_err)?;
                if !same_snapshot(&snapshots, &items) { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)); }
                for item in &items {
                    if ops.iter().any(|&(source, _, _)| source == item.item_id)
                        && source_container.is_some_and(|id| id != item.location_id) {
                        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                    }
                    if ops.iter().any(|&(_, dest, _)| dest == item.item_id) {
                        let matches = match &container {
                            Container::Hangar { station_id, owner_id } => item.location_id == *station_id && item.owner_id == *owner_id && item.flag_id == FLAG_HANGAR,
                            Container::Deliveries { station_id, owner_id, flag } => item.location_id == *station_id && item.owner_id == *owner_id && item.flag_id == *flag,
                            Container::Item(id) => item.location_id == *id,
                        };
                        if !matches { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)); }
                    }
                }
                let endpoints: Vec<_> = items.iter().map(|item| Endpoint { location: item.location_id, flag: item.flag_id }).collect();
                let checked = reach.inspect_many(tx, &sde, &endpoints).await?;
                if checked.admitted.iter().any(|allowed| !allowed) {
                    return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                }
                // The depot write authority is the caller's own fresh
                // admission: the re-checked lineage only names which root
                // each op touches. A foreign-source merge into a depot is an
                // Add; same-depot stacking and taking out are Take.
                for &(source, dest, _) in &ops {
                    let (Some(src), Some(dst)) = (items.iter().find(|item| item.item_id == source),
                        items.iter().find(|item| item.item_id == dest)) else { continue };
                    let (src_root, dst_root) = (checked.depot_root(src.location_id), checked.depot_root(dst.location_id));
                    if let Some(observed) = dst_root {
                        let required = if src_root.is_some_and(|s| s.item_id == observed.item_id) {
                            super::deployable_access::DepotCapability::Take
                        } else { super::deployable_access::DepotCapability::Add };
                        if !super::deployable_access::admit(&observed, me, required, checked.depot_clock()) {
                            return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                        }
                    }
                    if let Some(observed) = src_root {
                        if dst_root.is_none_or(|d| d.item_id != observed.item_id)
                            && !super::deployable_access::admit(&observed, me,
                                super::deployable_access::DepotCapability::Take, checked.depot_clock()) {
                            return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                        }
                    }
                }
                let mut can_before = Vec::new();
                for item in &items {
                    if let Some(token) = reach.depot_can(item.location_id) {
                        if can_before.iter().any(|(id, _, _)| *id == item.location_id) { continue; }
                        let empty = infinity_storage::dao::items::loot_rights::root(tx, item.location_id).await.map_err(db_err)?
                            .ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?.empty;
                        can_before.push((item.location_id, empty, token));
                    }
                }
                let audience = audience.resolve(tx, &sde).await?;
                let changed = apply_merges(tx, &sde, &checked, &audience, outbox, items, &ops, me, station).await?;
                // The actually-used depot roots ride the transaction result:
                // a root the plan never touched is never renewed.
                let used = changed.iter().filter_map(|&(_, location)| checked.depot_root(location))
                    .map(|observed| observed.item_id).collect::<std::collections::BTreeSet<i64>>();
                let mut empty_changes = Vec::new();
                for (id, before, token) in can_before {
                    let after = infinity_storage::dao::items::loot_rights::root(tx, id).await.map_err(db_err)?
                        .ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?.empty;
                    if before != after { empty_changes.push((id, after, token)); }
                }
                Ok((used, empty_changes))
            })
        },
        |(used, changes), outbox| async move {
            if let Some(system) = space_system {
                for (id, empty, token) in changes {
                    c.world.with(system, move |actor| super::reachability::publish_can_empty(actor, id, token, empty)).await;
                }
            }
            dispatch_client(used, outbox, c)
        },
    ).await;
    let result = holds.finish(&db, &world, result, &[]).await;
    // Only the roots whose items the plan actually changed renew; a mixed
    // batch never renews a root whose op was a no-op, and a renewal never
    // makes a committed merge look rolled back.
    if let Ok(used) = &result {
        if let Some(system) = space_system {
            for observed in depot_accessed.iter().filter(|o| used.contains(&o.item_id)) {
                let _ = super::deployable_access::renew(&world, system, observed).await;
            }
        }
    }
    result.map(|_| ())
}

async fn stack_items(ex: &(impl Executor + ?Sized), sde: &Sde, container: &Container, flag: Option<i64>) -> Result<Vec<Item>, CallError> {
    let flags = flag.map(|f| vec![f as i32]);
    let items = match container {
        Container::Hangar { station_id, owner_id } => {
            let flags = flags.unwrap_or_else(|| vec![FLAG_HANGAR]);
            load_items(ex, sde, ItemQuery::LocationOwnerFlags(*station_id, *owner_id, &flags)).await
        }
        Container::Deliveries { station_id, owner_id, flag } =>
            load_items(ex, sde, ItemQuery::LocationOwnerFlags(*station_id, *owner_id, &[*flag])).await,
        Container::Item(id) => match flags {
            Some(flags) => load_items(ex, sde, ItemQuery::LocationFlags(*id, &flags)).await,
            None => load_items(ex, sde, ItemQuery::Location(*id)).await,
        },
    };
    items.map_err(db_err)
}

/// `StackAll([flag])`: merge every unassembled stack of the same type in the container.
pub(super) async fn stack_all(c: &mut Client, container: &Container, flag: Option<i64>) -> Result<(), CallError> {
    if let Container::Item(id) = container {
        let actor_identity = super::npc_loot::client_identity(c);
        if let Some(system) = c.session.int("solarsystemid") {
            match super::npc_loot::view(&c.world, &actor_identity, system, *id).await {
                crate::space::system::npc_wrecks::NpcWreckLookup::Ready(view) => {
                    // The flag filter and the shared grouping plan are unchanged;
                    // the resulting quantity plan applies in one actor turn.
                    let items: Vec<Item> = view.items.iter()
                        .filter(|item| flag.is_none_or(|flag| item.flag_id == flag as i32))
                        .cloned().collect();
                    let ops = plan::stack_all_ops(&items);
                    if !ops.is_empty() {
                        let changes = plan::plan_merges(&items, &ops)?;
                        if !changes.is_empty() {
                            let expected = view.identity.clone();
                            c.world.with(system, move |s| s.mutate_npc_loot(&actor_identity, &expected,
                                crate::space::system::npc_wrecks::NpcLootMutation::Quantities(changes))).await
                                .unwrap_or_else(|| Err(super::npc_loot::busy()))?;
                        }
                    }
                    return Ok(());
                }
                crate::space::system::npc_wrecks::NpcWreckLookup::Refused(error) =>
                    return Err(error),
                crate::space::system::npc_wrecks::NpcWreckLookup::Denied =>
                    return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)),
                crate::space::system::npc_wrecks::NpcWreckLookup::Busy(claim) => {
                    super::npc_loot::reconcile_busy(&c.world, &c.sde, claim).await;
                    return Err(super::npc_loot::busy());
                }
                crate::space::system::npc_wrecks::NpcWreckLookup::Absent => {}
            }
        }
    }
    let me = c.session.int("charid").unwrap_or(0);
    let station = c.session.int("stationid");
    if let Container::Item(id) = container {
        if infinity_service::inventory::office_owner(&c.db, *id).await?.is_some_and(|corp| c.session.int("corpid") != Some(corp)) {
            return Ok(());
        }
        // Stacking inside a corporation office requires a currently active lease.
        if let Some(lease) = infinity_storage::dao::offices::get(&c.db, *id).await.map_err(db_err)? {
            if !lease.is_active(infinity_core::time::filetime_now()) { return Ok(()); }
        }
    }
    let endpoint = match container {
        Container::Hangar { station_id, .. } => Endpoint { location: *station_id, flag: flag.map(|f| f as i32).unwrap_or(FLAG_HANGAR) },
        Container::Deliveries { station_id, flag, .. } => Endpoint { location: *station_id, flag: *flag },
        Container::Item(id) => Endpoint { location: *id, flag: flag.map(|f| f as i32).unwrap_or(FLAG_CARGO) },
    };
    let mut snapshots = stack_items(&c.db, &c.sde, container, flag).await?;
    let mut endpoints = vec![endpoint];
    endpoints.extend(snapshots.iter().map(|item| Endpoint { location: item.location_id, flag: item.flag_id }));
    let mut reach = Reachability::capture(&infinity_service::identity::Identity::from_session(&c.session), &c.db, &c.world, c.session.int("solarsystemid"), &endpoints).await?;
    let hulls: Vec<_> = reach.ship_ids(&c.sde).filter(|_| station.is_none()).collect();
    let ships: Vec<_> = c.session.int("solarsystemid").into_iter()
        .flat_map(|system| hulls.iter().map(move |&ship| (system, ship))).collect();
    let armed = crate::services::combat::loaded::LoadedHolds::arm(&c.world, &ships, notify_error(messages::fitting::CHARGES_SETTLING)).await?;
    let _lock = infinity_economy::market::lock().await;
    let _ships = c.world.lock_ships(&hulls).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock(&c.world, armed, notify_error(messages::fitting::CHARGES_SETTLING)).await?;
    holds.project_items(&mut snapshots);
    let settle = holds.settlement();
    let prepared = async {
        let audience = super::notifications::Audience::capture(&infinity_service::identity::Identity::from_session(&c.session), &c.db, &c.world, c.session.int("solarsystemid"), &endpoints).await?;
        let parents = capture_parents(&c.db, &c.sde, &endpoints).await?;
        Ok::<_, CallError>((audience, parents))
    }.await;
    let (audience, parents) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => return holds.finish(&c.db, &c.world, Err(error), &[]).await,
    };
    let container = container.clone();
    let db = c.db.clone();
    let sde = c.sde.clone();
    let world = c.world.clone();
    let space_system = c.session.int("solarsystemid");
    // `reach` moves into the transaction closure; its captured lineage names
    // the depot root while the write authority is the fresh refresh below,
    // taken after every prefetch and the market lock already stand. A stack
    // wholly inside one depot is an in-place Take.
    // `reach` moves into the transaction closure; its captured lineage names
    // the depot root while the write authority is the fresh refresh below,
    // taken after every prefetch and the market lock already stand. A stack
    // wholly inside one depot is an in-place Take.
    let depot_writes: Vec<(i64, super::deployable_access::DepotCapability)> = match &container {
        Container::Item(id) => reach.depot_root(*id)
            .map(|observed| (observed.item_id, super::deployable_access::DepotCapability::Take)).into_iter().collect(),
        _ => Vec::new(),
    };
    if reach.refresh_depots(&world, &depot_writes, false).await.is_none() {
        return holds.finish(&db, &world, Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)), &[]).await;
    }
    let depot_accessed = depot_writes.iter().find_map(|&(id, _)| reach.depot(id));
    holds.may_execute();
    let result = db.transaction(
        move |tx, outbox: &mut Outbox| {
            let container = container.clone();
            let sde = sde.clone();
            let reach = reach.clone();
            let audience = audience.clone();
            let snapshots = snapshots.clone();
            let parents = parents.clone();
            let settle = settle.clone();
            Box::pin(async move {
                settle.lock_roots_in(tx).await?;
                settle.settle_in(tx, outbox).await?;
                if snapshots.iter().any(|item| infinity_service::inventory::is_cycle_cargo_flag(item.flag_id)) {
                    settle.refresh_cargo_on_commit(outbox);
                }
                let write_ids = plan::stack_write_ids(&snapshots);
                let _locks = lock_parents(tx, &sde, &parents, &snapshots, &write_ids).await?;
                if let Container::Deliveries { station_id, owner_id, flag } = &container {
                    if station != Some(*station_id) || !may_take_corp_hangar(tx, me, *owner_id, *station_id, *flag).await? {
                        return Err(notify_error(messages::NO_CORPORATION_HANGAR_TAKE_ROLE));
                    }
                }
                let mut items = stack_items(tx, &sde, &container, flag).await?;
                if !same_snapshot(&snapshots, &items) { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)); }
                let mut selected: Vec<_> = items.iter().map(|item| Endpoint { location: item.location_id, flag: item.flag_id }).collect();
                if flag.is_some() || items.is_empty() { selected.push(endpoint); }
                let mut checked = reach.inspect_many(tx, &sde, &selected).await?;
                if flag.is_some() || items.is_empty() {
                    if !checked.admitted.pop().unwrap_or(false) { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)); }
                }
                if flag.is_some() && checked.admitted.iter().any(|allowed| !allowed) { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)); }
                if !items.is_empty() && checked.admitted.iter().all(|allowed| !allowed) {
                    return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                }
                // The depot write authority is the capture's fresh sampled
                // facts at the refresh clock; the re-checked lineage only
                // names the root it must cover; in-place stacking is a Take.
                if checked.depot_root(endpoint.location).is_some_and(|observed|
                    !super::deployable_access::admit(&observed, me,
                        super::deployable_access::DepotCapability::Take, checked.depot_clock())) {
                    return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                }
                let mut index = 0;
                items.retain(|_| { let keep = checked.admitted[index]; index += 1; keep });
                let ids: Vec<i64> = items.iter().map(|item| item.item_id).collect();
                if !infinity_storage::dao::items::reservations::reserved(tx, &ids).await.map_err(db_err)?.is_empty() {
                    return Err(notify_error(messages::trade::TRADE_ITEM_RESERVED));
                }
                let ops = plan::stack_all_ops(&items);
                let audience = audience.resolve(tx, &sde).await?;
                apply_merges(tx, &sde, &checked, &audience, outbox, items, &ops, me, station).await
            })
        },
        |value, outbox| async move { dispatch_client(value, outbox, c) },
    ).await;
    let result = holds.finish(&db, &world, result, &[]).await;
    // A stack that actually merged renews its depot; a no-op or refusal does
    // not, and a renewal never makes a committed stack look rolled back.
    if let (Ok(changed), Some(system), Some(observed)) = (&result, space_system, depot_accessed) {
        if !changed.is_empty() {
            let _ = super::deployable_access::renew(&world, system, &observed).await;
        }
    }
    result.map(|_| ())
}

pub(in crate::services) async fn split_stack(db: &(impl Executor + ?Sized), sde: &Sde, held: Option<&infinity_storage::dao::items::parent_locks::LockedItems<'_>>, item: &Item, quantity: i64, owner: i64, location: i64, flag: i32, singleton: bool) -> Result<i64, CallError> {
    super::audit::refuse_locked(db, sde, item).await?;
    if !infinity_service::soul_bound::transfer_allowed(db, &[item.item_id], owner).await? {
        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    }
    if item.category_id == i64::from(infinity_core::consts::CATEGORY_FIGHTER) {
        let acquired = if held.is_none() {
            let endpoint = Endpoint { location: item.location_id, flag: item.flag_id };
            let parents = capture_parents(db, sde, &[endpoint]).await?;
            Some(lock_parents(db, sde, &parents, std::slice::from_ref(item), &[item.item_id]).await?)
        } else { None };
        let locks = held.or(acquired.as_ref()).ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
        if !locks.is_write_locked(item.item_id) || !locks.row(item.item_id).is_some_and(|row| row.matches_item_metadata(item) && row.jump_clone_id.is_none()) {
            return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
        }
        let ancestry = infinity_storage::dao::items::deliveries::ancestry(db, item.item_id).await.map_err(db_err)?;
        for ancestor in ancestry {
            let row = locks.row(ancestor.item_id).ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
            if row.jump_clone_id.is_some() || row.type_id != ancestor.type_id || row.owner_id != ancestor.owner_id
                || row.location_id != ancestor.location_id || row.flag_id != ancestor.flag_id
                || row.quantity != ancestor.quantity || row.singleton != ancestor.singleton { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)); }
            let kind = sde.types.get(row.type_id).ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
            if kind.category_id == Some(infinity_core::consts::CATEGORY_SHIP) && !locks.is_write_locked(row.item_id) {
                return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
            }
        }
        if infinity_storage::dao::items::fighters::has_history(db, &[item.item_id]).await.map_err(db_err)? {
            return Err(notify_error(infinity_core::messages::fighters::UNAVAILABLE));
        }
    }
    if !infinity_storage::dao::items::reservations::reserved(db, &[item.item_id]).await.map_err(db_err)?.is_empty() {
        return Err(notify_error(messages::trade::TRADE_ITEM_RESERVED));
    }
    // Locks and case reservations exist only on singleton blueprint originals,
    // and the split DAO already refuses singletons outright; the guard sharpens
    // that refusal for lockable inputs while stackable copies keep the old path
    // with no added query.
    if item.singleton && item.category_id == i64::from(infinity_core::consts::CATEGORY_BLUEPRINT) {
        infinity_social::corps::item_locks::ensure_mutable(db, &[item.item_id]).await?;
    }
    inventory_dao::split(db, item, quantity, owner, location, flag, singleton).await.map_err(db_err)?
        .ok_or_else(|| notify_error(messages::STACK_CANNOT_BE_SPLIT))
}
