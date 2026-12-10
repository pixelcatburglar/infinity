//! Release direct contents of persistent space wrecks and cargo containers.
//! Mirrors menuSvcExtras/invItemFunctions.py and menucheckers/itemCheckers.py:
//! assembled hulls and ordinary boxes keep custody; packaged nonmodular hulls
//! assemble one unit only from a wreck or hangar container. Game items remain
//! authoritative, using the existing assembly, CW2 and deployable lifecycles.
//! Secure and audit-log boxes use the shared credential and locked-child authority; boarding is excluded.
use super::*;
use std::{collections::BTreeMap, sync::Arc};
use marshal::Value;
use {crate::{db::{Db, outbox::{Outbox, dispatch_world}}, services::{combat::{loaded::LoadedHolds, reload_recovery::{self, TakePreparation}}, crimewatch::{loot, loot_completion, safety::Consequence}, inventory::{destination::{Custody, Destination}, movement, notifications::Audience, reachability::{Endpoint, Reachability}}}, space::World}, infinity_storage::dao::items::{loading::ItemQuery, parent_locks::{LockRequest, LockStrength}, space_items}}; use infinity_service::call::CallResult; use infinity_service::items::{load_items, custody as destination};

fn parent_valid(root: &Item, system: i64) -> bool {
    root.location_id == system && root.flag_id == 0 && root.singleton && root.quantity == 1
        && (root.group_id == i64::from(GROUP_WRECK) || root.type_id == TYPE_HANGAR_CONTAINER
            || i32::try_from(root.group_id).ok().is_some_and(|group| CARGO_CONTAINER_GROUPS.contains(&group)))
}

fn item_valid(sde: &infinity_sde::Sde, root: &Item, item: &Item) -> Result<(), CallError> {
    if item.location_id != root.item_id || item.quantity <= 0 || item.singleton && item.quantity != 1 { return Err(refused()); }
    if item.category_id == i64::from(CATEGORY_SHIP) {
        if !item.singleton {
            if item.group_id == GROUP_STRATEGIC_CRUISER {
                return Err(infinity_service::call::user_error(infinity_core::messages::MSG_CANT_ASSEMBLE_MODULAR_SHIP_IN_SPACE, vec![]));
            }
            if root.group_id != i64::from(GROUP_WRECK) && root.type_id != TYPE_HANGAR_CONTAINER { return Err(refused()); }
        }
    } else if !physical_type(sde, item.type_id) || item.quantity != 1 { return Err(refused()); }
    Ok(())
}

pub(in crate::services::ship) async fn release(c: &mut Client, call: &Call<'_>) -> CallResult {
    let [Value::Int(parent), Value::Int(item)] = call.args else { return Err(refused()); };
    if call.bound || call.bind_params.is_some() || *parent <= 0 || *item <= 0
        || !matches!(call.kwargs, Value::None) && !matches!(call.kwargs, Value::Dict(v) if v.is_empty()) { return Err(refused()); }
    if c.session.int("stationid").is_some() { return Err(refused()); }
    let system = c.session.int("solarsystemid").filter(|id| *id > 0).ok_or_else(refused)?;
    let current = Current::in_system(c, system).await?;
    let (db, world, sde) = (c.db.clone(), c.world.clone(), c.sde.clone());
    let character = current.identity.char_id;
    world.abort_safe_logoff(character, crate::space::safe_logoff::Reason::Launch);
    let parent = *parent;
    let target = *item;
    let root = load_items(&db, &sde, ItemQuery::Id(parent)).await.map_err(db_err)?.pop().ok_or_else(refused)?;
    let item = load_items(&db, &sde, ItemQuery::Id(target)).await.map_err(db_err)?.pop().ok_or_else(refused)?;
    if !parent_valid(&root, system) { return Err(refused()); }
    item_valid(&sde, &root, &item)?;
    crate::services::crimewatch::safety::prime(&db, character).await?;
    let caller = loot::caller(&sde, &current.identity);
    let stored = infinity_storage::dao::items::loot_rights::get(&db, parent).await.map_err(db_err)?;
    let orgs = if loot::has_rights(&caller, root.owner_id, stored.as_ref().map(|r| &r.rights), false) { None } else {
        Some(world.with(system, move |s| s.loot_orgs(character, parent, infinity_core::time::filetime_now())).await.ok_or_else(refused)??)
    };
    let risky = movement::authority::authorize_root_take(&db, &sde, &root, system, &caller, orgs).await? == Consequence::Suspect;
    let (sender, receiver) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let result = if risky {
            let resources = (db.clone(), world.clone());
            loot_completion::settle(&db, &world, character, target, loot::suspect_deadline(infinity_core::time::filetime_now()),
                move |pending| run(resources.0, resources.1, sde, current, root, item, caller, orgs, Some(pending)), |_| ()).await
        } else { run(db, world, sde, current, root, item, caller, orgs, None).await };
        let _ = sender.send(result);
    });
    receiver.await.map_err(|error| CallError::Internal(error.into()))??;
    Ok(Value::None)
}

async fn run(db: Db, world: Arc<World>, sde: Arc<infinity_sde::Sde>, current: Current,
    root: Item, item: Item, caller: loot::LootCaller, orgs: Option<loot::LootOrgs>,
    pending: Option<Arc<loot_completion::PendingLootConsequence>>) -> Result<(), CallError> {
    let (system, character, ship, parent, target) = (current.system, current.identity.char_id, current.ship, root.item_id, item.item_id);
    let admission = world.admission(system).map_err(db_err)?;
    let armed = LoadedHolds::arm(&world, &[(system, ship)], refused()).await?;
    let preparation = TakePreparation::capture(&db, &sde, target).await?;
    let _ship_hold = if item.category_id != i64::from(CATEGORY_SHIP) && preparation.ships(&sde).all(|id| id == ship) {
        crate::space::system::boarding::TransitionShipHold::One(world.lock_ship(ship).await)
    } else {
        let ships: Vec<_> = std::iter::once(ship).chain(
            (item.category_id == i64::from(CATEGORY_SHIP)).then_some(target))
            .chain(preparation.ships(&sde)).collect();
        crate::space::system::boarding::TransitionShipHold::Many(world.lock_ships(&ships).await)
    };
    let mut holds = LoadedHolds::lock(&world, armed, refused()).await?;
    let source = Endpoint { location: parent, flag: item.flag_id };
    let mut endpoints = vec![source];
    endpoints.extend_from_slice(preparation.endpoints());
    let reach = Reachability::capture(&current.identity, &db, &world, Some(system), &endpoints).await?;
    let audience = Audience::capture(&current.identity, &db, &world, Some(system), &endpoints).await?;
    let parent_can = reach.depot_can(parent);
    let radius = if item.category_id == i64::from(CATEGORY_SHIP) { super::super::balls::radius(&sde, item.type_id)? }
        else { sde.types.get(item.type_id).and_then(|ty| ty.attribute(dogma::ATTR_RADIUS).or(ty.radius))
            .filter(|radius| radius.is_finite() && *radius > 0.0).ok_or_else(refused)? as f32 };
    let expected = current.expected.clone();
    let position = world.with(system, move |s| {
        if !s.combat_session_current(character, Some(&expected)) { return Err(refused()); }
        let (host, _) = s.authorize_own_hull(character, ship).map_err(|_| refused())?;
        let parent_ball = s.sampled_ball(parent).ok_or_else(refused)?;
        if !s.visible_to(character, parent) || host.mode == crate::space::MODE_WARP || host.cloak != 0
            || !parent_ball.pos.iter().all(|v| v.is_finite())
            || crate::space::dist(host.pos, parent_ball.pos) - f64::from(host.radius) - f64::from(parent_ball.radius) > MAX_CARGO_CONTAINER_TRANSFER_DISTANCE { return Err(refused()); }
        Ok(crate::space::add(parent_ball.pos, crate::space::scale(crate::services::rand_dir(), f64::from(parent_ball.radius) + f64::from(radius))))
    }).await.ok_or_else(refused)??;
    let pin = crate::lua::content_policy(crate::lua::content::fields_deployables::NAMESPACE)?;
    let _content = crate::lua::admit_content(&pin)?;
    let policy = pin.fields_deployables().and_then(|definitions| definitions.ordinary()).ok_or_else(refused)?;
    let writes = holds.settlement();
    holds.may_execute();
    let result = if world.online_session(character).as_ref() != Some(&current.expected) || admission.check().is_err() {
        Err(refused())
    } else {
        db.transaction(|tx, outbox: &mut Outbox| {
            let sde = sde.clone(); let current = current.clone(); let root = root.clone(); let item = item.clone();
            let mut preparation = preparation.fresh_attempt(); let reach = reach.clone(); let audience = audience.clone();
            let writes = writes.clone(); let pending = pending.clone(); let namespace = pin.namespace().to_owned(); let version = pin.version().to_owned();
            Box::pin(async move {
                current.guard(tx).await?;
                let mut requests: Vec<_> = preparation.closure().iter().chain(preparation.ancestors())
                    .map(|&item_id| LockRequest { item_id, strength: LockStrength::Update }).collect();
                requests.push(LockRequest { item_id: ship, strength: LockStrength::Update });
                requests.extend_from_slice(preparation.refund().requests());
                let optional: Vec<_> = preparation.refund().candidate_ids().into_iter().filter(|id|
                    !preparation.closure().contains(id) && !preparation.ancestors().contains(id) && !preparation.refund().mandatory_ids().contains(id)).collect();
                let locks = destination::lock_items(tx, &sde, &requests, &optional).await?;
                preparation.revalidate(tx).await?;
                preparation.refund().revalidate(tx, &sde, &locks).await?;
                writes.settle_in(tx, outbox).await?;
                writes.refresh_cargo_on_commit(outbox);
                let actual_root = load_items(tx, &sde, ItemQuery::Id(parent)).await.map_err(db_err)?.pop().ok_or_else(refused)?;
                let actual = load_items(tx, &sde, ItemQuery::Id(target)).await.map_err(db_err)?.pop().ok_or_else(refused)?;
                if !parent_valid(&actual_root, system) || actual_root.owner_id != root.owner_id || actual_root.type_id != root.type_id
                    || actual.owner_id != item.owner_id || actual.type_id != item.type_id || actual.singleton != item.singleton
                    || actual.quantity != item.quantity || actual.flag_id != item.flag_id { return Err(refused()); }
                item_valid(&sde, &actual_root, &actual)?;
                reach.check(tx, &sde, source).await?;
                let owed = movement::authority::authorize_root_take(tx, &sde, &actual_root, system, &caller, orgs).await? == Consequence::Suspect;
                if owed && pending.is_none() { return Err(refused()); }
                let resolved = audience.resolve(tx, &sde).await?;
                let refunds = reload_recovery::settle_subtree(tx, &sde, outbox, target, system, character, Some(&resolved), &locks, &mut preparation).await?;
                let created: Vec<_> = refunds.iter().filter_map(|receipt| receipt.created.as_ref().map(|row| row.item.item_id)).collect();
                // Refunds can create new charge rows inside the preserved hull.
                // Only that case rebuilds the complete token for move_core.
                let extended;
                let locks = if created.is_empty() { &locks } else {
                    requests.extend(created.into_iter().map(|item_id| LockRequest { item_id, strength: LockStrength::Update }));
                    extended = destination::lock_items(tx, &sde, &requests, &optional).await?;
                    &extended
                };
                // Move/split the original locked source first. A new split row
                // is assembled in place, never passed off as an old locked row.
                let packaged = actual.category_id == i64::from(CATEGORY_SHIP) && !actual.singleton;
                let take = (packaged && actual.quantity > 1).then_some(1);
                let id = movement::move_core(tx, &sde, outbox, &actual, &Destination::owned(actual.owner_id, system, 0),
                    take, Custody::Preserve, locks, None, Some(&resolved), character).await?.ok_or_else(refused)?;
                let mut moved = load_items(tx, &sde, ItemQuery::Id(id)).await.map_err(db_err)?.pop().ok_or_else(refused)?;
                if packaged {
                    let sources = BTreeMap::from([(id, (moved.clone(), Some(0)))]);
                    crate::services::fitting::ship::assemble_prepared(tx, &sde, outbox, moved.owner_id,
                        &sources, vec![(id, false)], &None).await?;
                    moved.singleton = true;
                }
                if !infinity_storage::dao::items::sovereignty::place(tx, &moved, system, moved.owner_id, position).await.map_err(db_err)? { return Err(refused()); }
                if !moved.singleton {
                    moved.singleton = true;
                    outbox.notify_pilot(character, "OnItemChange", vec![infinity_service::items::item_row(&moved),
                        Value::Dict(vec![(Value::Int(IX_SINGLETON), Value::Bool(false))]), Value::None]);
                }
                if take.is_some() {
                    let remainder = Item { quantity: actual.quantity - 1, ..actual.clone() };
                    resolved.item_change(outbox, &actual, &remainder, vec![(IX_STACK_SIZE, Value::Int(actual.quantity))], character);
                } else {
                    resolved.item_change(outbox, &actual, &moved, vec![(IX_LOCATION_ID, Value::Int(parent)), (IX_FLAG, Value::Int(i64::from(actual.flag_id)))], character);
                }
                if moved.owner_id != character {
                    infinity_service::items::notify_owner_item_change(outbox, &moved, moved.owner_id,
                        [(IX_LOCATION_ID, Value::Int(parent)), (IX_FLAG, Value::Int(i64::from(actual.flag_id)))]);
                }
                let (prepared, state) = if moved.category_id == i64::from(CATEGORY_SHIP) {
                    crate::services::ship_stance::state::ensure_initialized_tx(tx, &sde, outbox, &moved).await?;
                    let org = infinity_storage::dao::characters::members::organization(tx, moved.owner_id).await.map_err(db_err)?;
                    let (corporation_id, alliance_id) = org.map(|org| (org.corporation_id, org.alliance_id.unwrap_or(-1))).unwrap_or((0, -1));
                    let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: id, type_id: moved.type_id,
                        owner_id: moved.owner_id, corporation_id, alliance_id, pos: position };
                    (Some(super::super::balls::unpiloted(tx, sde.clone(), &row).await?), None)
                } else {
                    let born = infinity_core::time::filetime_now();
                    let delay = crate::services::inventory::secure::anchor_delay(&sde, moved.type_id)?;
                    if delay > 0 {
                        if actual.singleton {
                            crate::services::inventory::secure::check_open(tx, &sde, id, moved.owner_id,
                                character, Some(current.expected.session_id)).await?;
                        } else {
                            crate::services::inventory::secure::prepare_deployment(tx, id, moved.owner_id,
                                true, character, current.expected.session_id).await?;
                            crate::services::inventory::audit::record(tx, &sde, &moved, character,
                                infinity_core::consts::containers::ASSEMBLE, true, moved.owner_id, i64::from(moved.type_id)).await?;
                        }
                    }
                    let expires = if delay > 0 {
                        infinity_core::time::filetime_deadline_from_seconds_saturating(born, policy.secure.ok_or_else(refused)?.lifetime_seconds)
                    } else { policy.physical_deadline(born).ok_or_else(refused)? };
                    let seconds = (expires - born + FILETIME_SECOND - 1) / FILETIME_SECOND;
                    let deployment = space_items::next_deployment_id(tx).await.map_err(db_err)?;
                    let state = super::super::deployables::cargo::create_root(tx, id, deployment, KIND_PHYSICAL, system,
                        born, expires, seconds, &namespace, &version, delay).await?;
                    // A formerly collected box can retain its own sharing tuple.
                    // Never replace it with the unrelated parent's rights.
                    if infinity_storage::dao::items::loot_rights::get(tx, id).await.map_err(db_err)?.is_none() {
                        infinity_storage::dao::items::loot_rights::insert(tx, id, &infinity_storage::dao::items::loot_rights::LootRights {
                            owner: moved.owner_id, corporation: None, fleet: None, abandoned: false,
                        }).await.map_err(db_err)?;
                    }
                    (None, Some(state))
                };
                let event = crate::lua::events::GameEvent::ItemsMoved { char_id: character, item_id: id,
                    from_location_id: parent, to_location_id: system, quantity: 1 };
                if let Some(pending) = pending.filter(|_| owed) { pending.expect(event.clone()); outbox.event_from(pending.source_key(), event); }
                else { outbox.event(event); }
                let empty = infinity_storage::dao::items::loot_rights::root(tx, parent).await.map_err(db_err)?.ok_or_else(refused)?.empty;
                Ok((prepared, state, moved, owed, empty))
            })
        }, |(prepared, state, moved, owed, empty), outbox| {
            let world = &world; let db = &db; let sde = &sde; let pending = pending.clone();
            async move {
                if let Some(pending) = pending { loot_completion::committed(world, &pending, owed.then_some(moved.item_id)).await; }
                if let Some(prepared) = prepared { world.add_loaded_persistent_ship(system, prepared).await.map_err(CallError::Internal)?; }
                if let Some(state) = state {
                    if !super::super::deployables::cargo::install_root(db, world, sde, state, moved, position).await? {
                        return Err(CallError::Internal(anyhow::anyhow!("released container publication failed")));
                    }
                    crate::scheduler::wake();
                }
                world.with(system, move |actor| {
                    if let Some(observed) = parent_can {
                        crate::services::inventory::reachability::publish_can_empty(actor, parent, observed, empty);
                    } else if actor.contains(parent) {
                        actor.publish_is_empty(parent, empty);
                    }
                }).await;
                let mut routed = Outbox::default();
                routed.append_routed(outbox, |notification|
                    crate::services::inventory::notifications::route_target(notification, character, None));
                dispatch_world((), routed, world)
            }
        }).await
    };
    holds.finish(&db, &world, result, &[]).await
}

#[cfg(all(test, feature = "tests-ships"))]
mod tests;
