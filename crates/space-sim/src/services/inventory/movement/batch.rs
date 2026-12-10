//! Atomic ordinary MultiAdd: one loaded-hold scope, ordered item lock set and
//! business transaction for all selected sources. Fitting retains its original
//! entry point. Persistent and transient sources share move_core, capacity,
//! custody and after-commit publication; no per-item transaction is opened.
//! Only foreign roots lacking loot rights need a pre-lock consequence verdict.
//! Their organization facts are captured in one actor turn and refreshed under
//! the law fence after lock acquisition; all moves retain locked authorization.
//! Own active-ship deposits share the single-move compression rule and retain
//! this batch's single transaction, including transient taken slices.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use crate::services::inventory::{npc_loot, notifications::Audience};
use crate::space::system::npc_wrecks::{NpcWreckLookup, NpcWreckDisposition};
use crate::services::combat::reload_recovery::TakePreparation;
use infinity_storage::dao::items::parent_locks::{LockRequest, LockStrength};

pub(in crate::services::inventory) async fn move_items(
    identity: &Identity, db: &Db, world: &Arc<World>, sde: &Arc<Sde>, system: Option<i64>, sender: NotifyTx,
    container: &Container, mut ids: Vec<i64>, source: Option<i64>, flag: Option<i32>,
) -> Result<(), CallError> {
    if ids.is_empty() { return Ok(()); }
    let mut selected = BTreeSet::new();
    ids.retain(|id| selected.insert(*id));
    let identity = Identity { system_id: system, ..*identity };
    let mut transient = Vec::new();
    let mut persistent_ids = Vec::new();
    if let Some(system) = system {
        let query = ids.clone();
        let destination = match container { Container::Item(id) => Some(*id), _ => None };
        let captured = world.with(system, move |s| {
            if let Some(destination) = destination {
                match s.npc_wreck_view(&identity, destination) {
                    NpcWreckLookup::Ready(_) => return (Some(s.move_npc_loot_many(&identity, &query, source, destination, flag)), Vec::new()),
                    NpcWreckLookup::Refused(error) => return (Some(Err(error)), Vec::new()),
                    NpcWreckLookup::Busy(_) => return (Some(Err(npc_loot::busy())), Vec::new()),
                    NpcWreckLookup::Denied => return (Some(Err(npc_loot::denied())), Vec::new()),
                    NpcWreckLookup::Absent => {}
                }
            }
            (None, query.into_iter().map(|id| (id, s.npc_loot_source(&identity, id, source))).collect::<Vec<_>>())
        }).await;
        let lookups = match captured {
            Some((Some(result), _)) => return result,
            Some((None, lookups)) => lookups,
            None => ids.iter().map(|&id| (id, NpcWreckLookup::Absent)).collect(),
        };
        for (id, lookup) in lookups {
            match lookup {
                NpcWreckLookup::Ready(npc) => transient.push(npc),
                NpcWreckLookup::Absent => persistent_ids.push(id),
                NpcWreckLookup::Refused(error) => return Err(error),
                NpcWreckLookup::Busy(claim) => { npc_loot::reconcile_busy(world, sde, claim).await; return Err(npc_loot::busy()); }
                NpcWreckLookup::Denied => return Err(npc_loot::denied()),
            }
        }
    } else { persistent_ids = ids.clone(); }
    let mut items = load_items(db, sde, ItemQuery::Ids(&persistent_ids)).await.map_err(db_err)?;
    if items.len() != persistent_ids.len() { return Err(npc_loot::denied()); }
    let (location, _, destination_flag, _) = authorized_destination(db, sde, container, flag,
        identity.char_id, identity.station_id, (identity.corp_id != 0).then_some(identity.corp_id)).await?
        .ok_or_else(npc_loot::denied)?;
    let mut lineages = BTreeMap::new();
    for id in items.iter().map(|item| item.location_id).chain(std::iter::once(location)) {
        if !lineages.contains_key(&id) {
            lineages.insert(id, infinity_storage::dao::items::deliveries::ancestry(db, id).await.map_err(db_err)?);
        }
    }
    let mut fitting = items.iter().chain(transient.iter().map(|npc| &npc.item))
        .any(|item| classify_move_flag(item.category_id, destination_flag).1);
    for item in &items {
        let rows = &lineages[&item.location_id];
        let ancestry_ids: Vec<_> = rows.iter().map(|row| row.item_id).collect();
        if is_fitting_flag(item.flag_id) && loss_root(db, &ancestry_ids).await?.is_none()
            && rows.iter().find(|row| row.item_id == item.location_id)
                .and_then(|row| sde.types.get(row.type_id)).is_some_and(|ty| ty.category_id == Some(CATEGORY_SHIP)) {
            fitting = true;
        }
    }
    if fitting {
        for id in ids { move_item(&identity, db, world, sde, system, sender.clone(), container, id, source, flag, None).await?; }
        return Ok(());
    }
    let destination_flag = if destination_flag == FLAG_AUTOFIT { FLAG_CARGO } else { destination_flag };
    let mut endpoints: Vec<_> = items.iter().map(|item| Endpoint { location: item.location_id, flag: item.flag_id }).collect();
    endpoints.push(Endpoint { location, flag: destination_flag });
    let mut preparations = BTreeMap::new();
    for item in &items {
        let rows = &lineages[&item.location_id];
        let shared = shared_bay(sde, Endpoint { location: item.location_id, flag: item.flag_id }, rows.len(), |id| rows.iter().find(|row| row.item_id == id)).is_some();
        if item.singleton || shared || corporate_custody(db, Some(sde), item.item_id).await?.is_some() {
            let preparation = TakePreparation::capture(db, sde, item.item_id).await?;
            endpoints.extend_from_slice(preparation.endpoints());
            preparations.insert(item.item_id, preparation);
        }
    }
    let reach = Reachability::capture(&identity, db, world, system, &endpoints).await?;
    let audience = Audience::capture(&identity, db, world, system, &endpoints).await?;
    let mut roots = BTreeSet::new();
    for rows in lineages.values() { roots.extend(rows.iter().map(|row| row.item_id)); }
    let debris = infinity_storage::dao::items::persistent_debris::by_roots(db, &roots.iter().copied().collect::<Vec<_>>()).await.map_err(db_err)?;
    let mut org_roots = BTreeSet::new();
    let caller = loot::caller(sde, &identity);
    if let Some(system) = system.filter(|_| identity.station_id.is_none()) {
        for item in &items {
            let rows = &lineages[&item.location_id];
            let root = rows.iter().find(|row| debris.contains_key(&row.item_id)).map_or(item.location_id, |row| row.item_id);
            if let Some(parent) = load_items(db, sde, ItemQuery::Id(root)).await.map_err(db_err)?.pop() {
                if loot::is_loot_rights_group(i32::try_from(parent.group_id).unwrap_or(0)) {
                    let rights = infinity_storage::dao::items::loot_rights::get(db, root).await.map_err(db_err)?;
                    if !loot::has_rights(&caller, parent.owner_id, rights.as_ref().map(|row| &row.rights), false) { org_roots.insert(root); }
                }
            }
        }
        // Only potential theft needs an early verdict before claiming a
        // consequence slot. Lock acquisition can change resident law, so the
        // transaction uses the refreshed facts captured under LawCold below.
        let orgs = if org_roots.is_empty() { BTreeMap::new() } else {
            let roots: Vec<_> = org_roots.iter().copied().collect();
            let char_id = identity.char_id;
            world.with(system, move |s| {
                let now = infinity_core::time::filetime_now();
                roots.into_iter().map(|root| s.loot_orgs(char_id, root, now).map(|orgs| (root, orgs))).collect::<Result<BTreeMap<_, _>, _>>()
            }).await.ok_or_else(npc_loot::denied)??
        };
        let mut risky = None;
        for item in &items {
            let rows = &lineages[&item.location_id];
            let root = rows.iter().find(|row| debris.contains_key(&row.item_id)).map_or(item.location_id, |row| row.item_id);
            if !org_roots.contains(&root) { continue; }
            let (_, _, owed) = authorize_move(db, sde, &identity, &reach, item, source, container, Some(destination_flag), true, orgs.get(&root).copied()).await?.ok_or_else(npc_loot::denied)?;
            if owed { risky = Some(item.item_id); break; }
        }
        if let Some(risky) = risky {
            let (db, world, sde, container) = (db.clone(), world.clone(), sde.clone(), container.clone());
            let (done_tx, done_rx) = tokio::sync::oneshot::channel();
            tokio::spawn(async move {
                let result = crate::services::crimewatch::loot_completion::settle(&db, &world, identity.char_id, risky,
                    loot::suspect_deadline(infinity_core::time::filetime_now()),
                    |pending| execute(&identity, &db, &world, &sde, Some(system), sender, &container, source,
                        location, destination_flag, items, transient, lineages, preparations, reach, audience, org_roots, Some(pending)),
                    |_| (),
                ).await;
                let _ = done_tx.send(result);
            });
            return done_rx.await.map_err(|_| npc_loot::busy())?;
        }
    }
    if !transient.is_empty() {
        let (db, world, sde, container) = (db.clone(), world.clone(), sde.clone(), container.clone());
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let result = execute(&identity, &db, &world, &sde, system, sender, &container, source, location, destination_flag,
                items, transient, lineages, preparations, reach, audience, org_roots, None).await;
            let _ = done_tx.send(result);
        });
        return done_rx.await.map_err(|_| npc_loot::busy())?;
    }
    execute(&identity, db, world, sde, system, sender, container, source, location, destination_flag,
        std::mem::take(&mut items), transient, lineages, preparations, reach, audience, org_roots, None).await
}

#[allow(clippy::too_many_arguments)]
async fn execute(
    identity: &Identity, db: &Db, world: &Arc<World>, sde: &Arc<Sde>, system: Option<i64>, sender: NotifyTx,
    container: &Container, source: Option<i64>, location: i64, flag: i32, mut items: Vec<Item>,
    transient: Vec<crate::space::system::npc_wrecks::NpcLootSource>,
    lineages: BTreeMap<i64, Vec<infinity_storage::dao::items::deliveries::Ancestor>>,
    preparations: BTreeMap<i64, TakePreparation>, mut reach: Reachability, audience: Audience, org_roots: BTreeSet<i64>,
    pending: Option<Arc<crate::services::crimewatch::loot_completion::PendingLootConsequence>>,
) -> Result<(), CallError> {
    let char_id = identity.char_id;
    let secure_session = world.online_session(char_id).map(|session| session.session_id);
    let hulls: Vec<_> = lineages.values().flatten()
        .filter(|row| sde.types.get(row.type_id).is_some_and(|ty| ty.category_id == Some(CATEGORY_SHIP)))
        .map(|row| row.item_id)
        .chain(preparations.values().flat_map(|preparation| preparation.ships(sde)))
        .chain(items.iter().filter(|item| item.category_id == i64::from(CATEGORY_SHIP)).map(|item| item.item_id))
        .filter(|_| identity.station_id.is_none()).collect();
    let ships: Vec<_> = system.into_iter().flat_map(|system| hulls.iter().map(move |&ship| (system, ship))).collect();
    let armed = crate::services::combat::loaded::LoadedHolds::arm(world, &ships, npc_loot::busy()).await?;
    let _market = infinity_economy::market::lock().await;
    let ship_guards = world.lock_ships(&hulls).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock(world, armed, npc_loot::busy()).await?;
    holds.project_items(&mut items);
    let settle = holds.settlement();
    let _law = crate::services::crimewatch::law::LawCold::acquire(world).await;
    let prepared = async {
        let orgs = if let Some(system) = system.filter(|_| !org_roots.is_empty()) {
            world.with(system, move |s| {
                let now = infinity_core::time::filetime_now();
                org_roots.into_iter().map(|root| s.loot_orgs(char_id, root, now).map(|orgs| (root, orgs))).collect::<Result<BTreeMap<_, _>, _>>()
            }).await.ok_or_else(npc_loot::denied)??
        } else { BTreeMap::new() };
        let guards = if transient.is_empty() { Vec::new() } else {
            npc_loot::batch::claim(world, *identity, system.ok_or_else(npc_loot::denied)?, &transient, location).await?
        };
        Ok::<_, CallError>((orgs, guards))
    }.await;
    let (orgs, mut guards) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => return holds.finish(db, world, Err(error), &[]).await,
    };
    let claims: Vec<_> = guards.iter().map(|guard| guard.claim().clone()).collect();
    let mut depot_writes = BTreeMap::new();
    for item in &items {
        if let Some(root) = reach.depot_root(item.location_id) { depot_writes.insert(root.item_id, super::super::deployable_access::DepotCapability::Take); }
    }
    if let Some(root) = reach.depot_root(location) { depot_writes.entry(root.item_id).or_insert(super::super::deployable_access::DepotCapability::Add); }
    let depot_writes: Vec<_> = depot_writes.into_iter().collect();
    if reach.refresh_depots(world, &depot_writes, false).await.is_none() {
        return holds.finish(db, world, Err(npc_loot::denied()), &[]).await;
    }
    let accessed: Vec<_> = depot_writes.iter().filter_map(|&(id, _)| reach.depot(id)).collect();
    let auto_compression = auto_compression::AutoCompression::capture(identity, world, sde, system, location, flag,
        items.iter().chain(transient.iter().map(|npc| &npc.item)).map(|item| item.type_id)).await;
    let claims_op = claims.clone();
    let (sde_op, container_op, identity_op) = (sde.clone(), container.clone(), *identity);
    let (world_dispatch, sender_dispatch, pending_dispatch) = (world.clone(), sender.clone(), pending.clone());
    let inputs = Arc::new((items, lineages, reach, audience, claims_op, orgs, settle, preparations));
    for guard in &mut guards { guard.may_execute(); }
    holds.may_execute();
    let result = db.transaction(move |tx, outbox: &mut Outbox<MoveEffect>| {
        let (sde, container, pending) = (sde_op.clone(), container_op.clone(), pending.clone());
        let inputs = inputs.clone();
        let auto_compression = auto_compression.clone();
        Box::pin(async move {
            let (items, lineages, reach, audience, claims, orgs, settle, preparations) = &*inputs;
            let mut preparations: BTreeMap<_, _> = preparations.iter().map(|(&id, value)| (id, value.fresh_attempt())).collect();
            if let Some(pending) = &pending {
                crate::dao::progress::fence_source(tx, &pending.key()).await.map_err(db_err)?;
                if let Some(stored) = crate::dao::progress::source(tx, "business", &pending.key()).await.map_err(db_err)? {
                    let expected = pending.expected_event().ok_or_else(npc_loot::busy)?;
                    if !crate::progress::receipt_matches(&stored, &pending.source_key(), &expected)? { return Err(npc_loot::busy()); }
                    return Ok(Vec::new());
                }
                pending.begin_attempt();
            }
            let mut slices = Vec::new();
            for claim in claims {
                for taken in claim.taken() {
                    let slice = npc_loot::taken::materialize_taken(tx, &sde, claim, taken).await?.ok_or_else(npc_loot::busy)?;
                    slices.push((slice, claim.clone()));
                }
            }
            let mut requests: Vec<_> = items.iter().chain(slices.iter().map(|(slice, _)| slice))
                .map(|item| LockRequest { item_id: item.item_id, strength: LockStrength::Update }).collect();
            requests.extend(infinity_service::items::custody::parent_requests(&sde, lineages.values().flatten().map(|row| (row.item_id, row.type_id)), LockStrength::Update, LockStrength::Share)?);
            let mut optional = BTreeSet::new();
            for preparation in preparations.values() {
                requests.extend(preparation.closure().iter().chain(preparation.ancestors()).map(|&item_id| LockRequest { item_id, strength: LockStrength::Update }));
                requests.extend_from_slice(preparation.refund().requests());
                optional.extend(preparation.refund().candidate_ids());
            }
            for row in lineages.values().flatten() {
                if infinity_service::items::custody::is_ordinary_container(&sde, row.type_id) || sde.space_components.cargo_capacity(row.type_id).is_some() {
                    requests.push(LockRequest { item_id: row.item_id, strength: LockStrength::Update });
                }
            }
            let ancestor_ids: Vec<_> = lineages.values().flatten().map(|row| row.item_id).collect();
            let debris = infinity_storage::dao::items::persistent_debris::by_roots(tx, &ancestor_ids).await.map_err(db_err)?;
            requests.extend(debris.keys().map(|&item_id| LockRequest { item_id, strength: LockStrength::Update }));
            let strict: BTreeSet<_> = items.iter().map(|item| item.item_id).chain(lineages.values().flatten().map(|row| row.item_id))
                .chain(preparations.values().flat_map(|p| p.closure().iter().chain(p.ancestors()).copied()))
                .chain(preparations.values().flat_map(|p| p.refund().mandatory_ids())).collect();
            optional.retain(|id| !strict.contains(id));
            let locks = infinity_service::items::custody::lock_items(tx, &sde, &requests, &optional.into_iter().collect::<Vec<_>>()).await?;
            settle.settle_in(tx, outbox).await?;
            for (&id, before) in lineages {
                if infinity_storage::dao::items::deliveries::ancestry(tx, id).await.map_err(db_err)? != *before { return Err(npc_loot::denied()); }
            }
            for preparation in preparations.values() {
                preparation.revalidate(tx).await?;
                preparation.refund().revalidate(tx, &sde, &locks).await?;
            }
            let audience = audience.resolve(tx, &sde).await?;
            let mut moves = Vec::with_capacity(items.len());
            for item in items {
                if Some(item.item_id) == identity_op.ship_id && matches!(container, Container::Item(_)) {
                    return Err(CallError::User { msg: messages::MSG_CAN_NOT_PLACE_ACTIVE_SHIP_IN_ANOTHER_HANGAR.into(), dict: vec![] });
                }
                if item.singleton && super::super::secure::secure_type(&sde, item.type_id) {
                    super::super::secure::check_open(tx, &sde, item.item_id, item.owner_id, char_id, secure_session).await?;
                }
                let rows = &lineages[&item.location_id];
                let root = rows.iter().find(|row| debris.contains_key(&row.item_id)).map_or(item.location_id, |row| row.item_id);
                let movement = authorize_move(tx, &sde, &identity_op, &reach, item, source, &container, Some(flag), true, orgs.get(&root).copied()).await?.ok_or_else(npc_loot::denied)?;
                if movement.0.location != location || movement.0.flag != flag { return Err(npc_loot::denied()); }
                moves.push(movement);
            }
            let destination = if slices.is_empty() { None } else {
                Some(authority::authorize_destination(tx, &sde, &identity_op, &reach, &container, Some(flag)).await?.ok_or_else(npc_loot::denied)?)
            };
            let mut empty_before = Vec::new();
            for root in debris.keys().copied().chain(lineages.keys().copied().filter(|&id| reach.depot_can(id).is_some())) {
                if empty_before.iter().any(|(id, _, _)| *id == root) { continue; }
                if let Some(row) = infinity_storage::dao::items::loot_rights::root(tx, root).await.map_err(db_err)? { empty_before.push((root, row.location_id, row.empty)); }
            }
            if debris.values().any(|meta| meta.expires_at <= infinity_core::time::filetime_now()) { return Err(npc_loot::denied()); }
            let mut consequence = false;
            let mut cargo_changed = !slices.is_empty() && infinity_service::inventory::is_cycle_cargo_flag(flag);
            for (item, (destination, custody, owed)) in items.iter().zip(moves) {
                let compressed = auto_compression.applies(item);
                cargo_changed |= compressed && infinity_service::inventory::is_cycle_cargo_flag(flag);
                let moved = if compressed {
                    auto_compression::move_compressed(tx, &sde, outbox, item, &destination, None, custody, &locks, Some(&audience), char_id).await?
                } else {
                    move_core(tx, &sde, outbox, item, &destination, None, custody, &locks, preparations.get_mut(&item.item_id), Some(&audience), char_id).await?.ok_or_else(npc_loot::denied)?
                };
                if !compressed {
                    let updated = Item { location_id: destination.location, flag_id: destination.flag, owner_id: destination.item_owner, ..item.clone() };
                    let mut changes = vec![(IX_LOCATION_ID, Value::Int(item.location_id)), (IX_FLAG, Value::Int(i64::from(item.flag_id)))];
                    if item.owner_id != updated.owner_id { changes.push((IX_OWNER_ID, Value::Int(item.owner_id))); }
                    audience.item_change(outbox, item, &updated, changes, char_id);
                }
                if item.location_id != destination.location || item.flag_id != destination.flag || item.owner_id != destination.item_owner {
                    cargo_changed |= (!item.singleton && (infinity_service::inventory::is_cycle_cargo_flag(item.flag_id)
                        || infinity_service::inventory::is_cycle_cargo_flag(flag))) || custody == Custody::TakeSubtree;
                    let event = crate::lua::events::GameEvent::ItemsMoved { char_id, item_id: moved, from_location_id: item.location_id, to_location_id: destination.location, quantity: infinity_service::item_volume::stack_size(item.singleton, item.quantity) };
                    if owed && !consequence {
                        let pending = pending.as_ref().ok_or_else(npc_loot::busy)?;
                        pending.expect(event.clone());
                        outbox.event_from(pending.source_key(), event);
                        consequence = true;
                    } else { outbox.event(event); }
                }
            }
            for (slice, claim) in slices {
                let destination = destination.as_ref().ok_or_else(npc_loot::denied)?;
                let compressed = auto_compression.applies(&slice);
                npc_loot::taken::move_taken(tx, &sde, outbox, &slice, destination, &locks, Some(&audience), char_id, &claim, compressed).await?.ok_or_else(npc_loot::denied)?;
                if !compressed {
                    let updated = Item { location_id: destination.location, flag_id: destination.flag, owner_id: destination.item_owner, ..slice.clone() };
                    let mut changes = vec![(IX_LOCATION_ID, Value::Int(slice.location_id)), (IX_FLAG, Value::Int(i64::from(slice.flag_id)))];
                    if slice.owner_id != updated.owner_id { changes.push((IX_OWNER_ID, Value::Int(slice.owner_id))); }
                    audience.item_change(outbox, &slice, &updated, changes, char_id);
                }
            }
            if cargo_changed { settle.refresh_cargo_on_commit(outbox); }
            let mut empty_changes = Vec::new();
            for (root, system, before) in empty_before {
                if let Some(row) = infinity_storage::dao::items::loot_rights::root(tx, root).await.map_err(db_err)? {
                    if row.empty != before { outbox.operation(MoveEffect::DebrisEmpty { system, root, empty: row.empty }); }
                    if let Some(token) = reach.depot_can(root) { if row.empty != before { empty_changes.push((root, row.empty, token)); } }
                }
            }
            Ok(empty_changes)
        })
    }, move |empty_changes, outbox| {
        let (world, sender, pending) = (world_dispatch.clone(), sender_dispatch.clone(), pending_dispatch.clone());
        async move {
            for mut guard in guards {
                guard.committed();
                let claim = guard.claim().clone();
                if let Some(system) = system { world.with(system, move |s| s.finish_npc_wreck(&claim, NpcWreckDisposition::Committed)).await; }
            }
            if let Some(pending) = &pending { crate::services::crimewatch::loot_completion::committed(&world, pending, None).await; }
            if let Some(system) = system { for &(root, empty, token) in &empty_changes { world.with(system, move |s| super::super::reachability::publish_can_empty(s, root, token, empty)).await; } }
            dispatch_move(empty_changes, outbox, &world, |notification| super::super::super::effects::online::dispatch_notification(notification, &world, &sender, Some(char_id)))
        }
    }).await;
    let result = holds.finish(db, world, result, &[]).await;
    drop(ship_guards);
    drop(_market);
    if result.is_err() {
        for claim in claims {
            let seal = claim.clone();
            if let Some(system) = system { world.with(system, move |s| s.finish_npc_wreck(&seal, NpcWreckDisposition::Unknown)).await; }
            let _ = world.reconcile_npc_wreck(claim).await;
        }
    }
    if result.is_ok() { if let Some(system) = system { for observed in accessed { let _ = super::super::deployable_access::renew(world, system, &observed).await; } } }
    result.map(|_| ())
}
