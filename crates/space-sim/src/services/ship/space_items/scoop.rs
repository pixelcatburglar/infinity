//! Whole-box Cargo/Fleet recovery, preserving the physical subtree.
//! The root's shared CW2 Take verdict and owned consequence apply even when
//! a child belongs to the caller. The canonical lifecycle receipt fences cold
//! recovery within the single collection transaction.
//! Secure boxes require the shared owner/EquipmentConfig and general-password
//! gate and retain root and descendant custody when recovered into a pilot hold.
use super::*;
use std::sync::{Arc, Mutex};
use marshal::Value;
use {infinity_storage::dao::items::{loading::ItemQuery, parent_locks::{LockRequest, LockStrength}, positions, space_items::{self, SpaceItem, TerminalReceipt}}, crate::{db::{Db, outbox::Outbox}, services::{combat::{loaded::LoadedHolds, reload_recovery::TakePreparation}, crimewatch::{loot, loot_completion, safety::Consequence}, inventory::{access::Container, destination::Custody, movement, notifications::Audience, reachability::{Endpoint, Reachability}}}, space::World}}; use infinity_service::call::CallResult; use infinity_service::items::{load_items, custody as destination};

fn live(state: &SpaceItem, system: i64, item: &Item) -> bool {
    state.kind == KIND_PHYSICAL && (state.phase == super::super::deployables::PHASE_ACTIVE
        || state.phase == super::super::deployables::PHASE_UNANCHORED
        || state.phase == super::super::deployables::PHASE_UNANCHORING && state.phase_ready_at <= infinity_core::time::filetime_now())
        && state.pending_terminal.is_none() && state.expires_at > infinity_core::time::filetime_now()
        && item.location_id == system && item.flag_id == 0 && item.singleton && item.quantity == 1
}

pub(in crate::services::ship) async fn scoop(c: &mut Client, call: &Call<'_>, target: i64, flag: i32) -> CallResult {
    let current = Current::capture(c, call).await?;
    let (db, world, sde) = (c.db.clone(), c.world.clone(), c.sde.clone());
    let character = current.identity.char_id;
    crate::services::crimewatch::safety::prime(&db, character).await?;
    let risky = {
        let item = load_items(&db, &sde, ItemQuery::Id(target)).await.map_err(db_err)?.pop().ok_or_else(refused)?;
        let caller = loot::caller(&sde, &current.identity);
        let stored = infinity_storage::dao::items::loot_rights::get(&db, target).await.map_err(db_err)?;
        let orgs = if crate::services::inventory::secure::secure_type(&sde, item.type_id)
            || loot::has_rights(&caller, item.owner_id, stored.as_ref().map(|r| &r.rights), false) { None } else {
            Some(world.with(current.system, move |s| s.loot_orgs(character, target, infinity_core::time::filetime_now())).await.ok_or_else(refused)??)
        };
        movement::authority::authorize_root_take(&db, &sde, &item, current.system, &caller, orgs).await? == Consequence::Suspect
    };
    if risky {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let resources = (db.clone(), world.clone(), sde);
            let result = loot_completion::settle(&db, &world, character, target, loot::suspect_deadline(infinity_core::time::filetime_now()),
                move |pending| run(resources.0, resources.1, resources.2, current, target, flag, Some(pending)), |_| ()).await;
            let _ = sender.send(result);
        });
        receiver.await.map_err(|error| CallError::Internal(error.into()))??;
    } else { run(db, world, sde, current, target, flag, None).await?; }
    Ok(Value::None)
}

async fn run(db: Db, world: Arc<World>, sde: Arc<infinity_sde::Sde>, current: Current, target: i64, flag: i32,
    pending: Option<Arc<loot_completion::PendingLootConsequence>>) -> Result<(), CallError> {
    if !matches!(flag, FLAG_CARGO | FLAG_FLEET_HANGAR) || current.ship == target { return Err(refused()); }
    let (system, character, ship) = (current.system, current.identity.char_id, current.ship);
    let armed = LoadedHolds::arm(&world, &[(system, ship), (system, target)], refused()).await?;
    let preparation = TakePreparation::capture(&db, &sde, target).await?;
    let ship_hold = if preparation.ships(&sde).all(|id| id == ship) {
        crate::space::system::boarding::TransitionShipHold::One(world.lock_ship(ship).await)
    } else {
        let ships: Vec<_> = std::iter::once(ship).chain(preparation.ships(&sde)).collect();
        crate::space::system::boarding::TransitionShipHold::Many(world.lock_ships(&ships).await)
    };
    let mut holds = LoadedHolds::lock(&world, armed, refused()).await?;
    let cold = crate::services::crimewatch::law::LawCold::acquire(&world).await;
    let item = load_items(&db, &sde, ItemQuery::Id(target)).await.map_err(db_err)?.pop().ok_or_else(refused)?;
    let state = space_items::get(&db, target).await.map_err(db_err)?.ok_or_else(refused)?;
    if !live(&state, system, &item) || !physical_type(&sde, item.type_id) { return Err(refused()); }
    let source = Endpoint { location: target, flag: FLAG_CARGO };
    let destination = Endpoint { location: ship, flag };
    let mut endpoints = vec![source, destination];
    endpoints.extend_from_slice(preparation.endpoints());
    let reach = Reachability::capture(&current.identity, &db, &world, Some(system), &endpoints).await?;
    let audience = Audience::capture(&current.identity, &db, &world, Some(system), &endpoints).await?;
    let position_version = positions::versions(&db, &[target], system).await.map_err(db_err)?.remove(&target).ok_or_else(refused)?;
    let caller = loot::caller(&sde, &current.identity);
    let rights = infinity_storage::dao::items::loot_rights::get(&db, target).await.map_err(db_err)?;
    let fast_rights = crate::services::inventory::secure::secure_type(&sde, item.type_id)
        || loot::has_rights(&caller, item.owner_id, rights.as_ref().map(|r| &r.rights), false);
    let orgs = if fast_rights { None } else {
        Some(world.with(system, move |s| s.loot_orgs(character, target, infinity_core::time::filetime_now())).await.ok_or_else(refused)??)
    };
    movement::authority::authorize_root_take(&db, &sde, &item, system, &caller, orgs).await?;
    let expected = current.expected.clone();
    let (deployment, epoch, expires) = (state.deployment_id, state.terminal_epoch, state.expires_at);
    let (persistent, transition) = world.with(system, move |s| {
        if !s.combat_session_current(character, Some(&expected)) { return Err(refused()); }
        let (host, _) = s.authorize_own_hull(character, ship).map_err(|_| refused())?;
        let ball = s.sampled_ball(target).ok_or_else(refused)?;
        let root = s.deployable(target).ok_or_else(refused)?;
        if root.deployment_id != deployment || root.epoch != epoch || root.current.expires_at != expires
            || root.lifecycle_owned() || !s.visible_to(character, target)
            || host.mode == crate::space::MODE_WARP || host.cloak != 0
            || !ball.pos.iter().all(|v| v.is_finite())
            || crate::space::dist(host.pos, ball.pos) - f64::from(host.radius) - f64::from(ball.radius) > MAX_CARGO_CONTAINER_TRANSFER_DISTANCE { return Err(refused()); }
        let persistent = s.persistent_generation(target).ok_or_else(refused)?;
        Ok((persistent, s.begin_condition_transitions(&[target]).ok_or_else(refused)?))
    }).await.ok_or_else(refused)??;
    let receipt = TerminalReceipt {
        deployment_id: deployment, item_id: target, operation_revision: state.revision.checked_add(1).ok_or_else(refused)?,
        format_version: space_items::TERMINAL_FORMAT_VERSION, terminal_kind: "Scoop".into(),
        type_id: i64::from(item.type_id), source_owner_id: item.owner_id, source_location_id: system, source_flag_id: 0,
        policy_namespace: state.policy_namespace.clone(), policy_version: state.policy_version.clone(),
        occurred_at: infinity_core::time::filetime_now(), actor_character_id: Some(character),
        destination_owner_id: Some(if crate::services::inventory::secure::secure_type(&sde, item.type_id) { item.owner_id } else { character }),
        destination_location_id: Some(ship), destination_flag_id: Some(i64::from(flag)), expected_expires_at: None, cargo_evidence: None,
    };
    let writes = holds.settlement();
    holds.may_execute();
    let worker_world = world.clone();
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let submitted = world.with(system, move |s| s.defer_condition_transition(transition, move |transition| async move {
        let _ship_hold = ship_hold;
        let _cold = cold;
        let states: Vec<_> = transition.entries.iter().map(|(_, snapshot)| snapshot.clone()).collect();
        let facts = transition.facts.clone();
        let written = Arc::new(Mutex::new(crate::space::combat::squadron::CommittedCheckpoint::default()));
        let result = if worker_world.online_session(character).as_ref() != Some(&current.expected) {
            Err(refused())
        } else {
            db.transaction(|tx, outbox: &mut Outbox| {
                let sde = sde.clone(); let current = current.clone(); let mut preparation = preparation.fresh_attempt();
                let reach = reach.clone(); let audience = audience.clone(); let state = state.clone(); let item = item.clone();
                let receipt = receipt.clone(); let writes = writes.clone(); let states = states.clone(); let facts = facts.clone();
                let pending = pending.clone(); let position_version = position_version.clone(); let written = written.clone();
                Box::pin(async move {
                    let corporations = crate::services::projects::progress::frame_corporations(facts.as_deref());
                    let actors = crate::services::projects::progress::frame_actors(facts.as_deref());
                    infinity_storage::dao::projects::admission::source(tx, &corporations, &actors).await.map_err(db_err)?;
                    current.guard(tx).await?;
                    let mut requests: Vec<_> = preparation.closure().iter().chain(preparation.ancestors())
                        .map(|&item_id| LockRequest { item_id, strength: LockStrength::Update }).collect();
                    requests.push(LockRequest { item_id: ship, strength: LockStrength::Update });
                    requests.extend_from_slice(preparation.refund().requests());
                    let optional: Vec<_> = preparation.refund().candidate_ids().into_iter().filter(|id|
                        !preparation.closure().contains(id) && !preparation.ancestors().contains(id) && !preparation.refund().mandatory_ids().contains(id)).collect();
                    let mut locks = destination::lock_items(tx, &sde, &requests, &optional).await?;
                    preparation.revalidate(tx).await?;
                    preparation.refund().revalidate(tx, &sde, &locks).await?;
                    writes.settle_in(tx, outbox).await?;
                    writes.refresh_cargo_on_commit(outbox);
                    let actual = load_items(tx, &sde, ItemQuery::Id(target)).await.map_err(db_err)?.pop().ok_or_else(refused)?;
                    let actual_state = space_items::lock(tx, target).await.map_err(db_err)?.ok_or_else(refused)?;
                    if !live(&actual_state, system, &actual) || actual.type_id != item.type_id || actual.owner_id != item.owner_id
                        || actual_state.deployment_id != state.deployment_id || actual_state.revision != state.revision
                        || actual_state.terminal_epoch != state.terminal_epoch || actual_state.expires_at != state.expires_at
                        || positions::versions(tx, &[target], system).await.map_err(db_err)?.get(&target) != Some(&position_version) { return Err(refused()); }
                    let secure = crate::services::inventory::secure::secure_type(&sde, actual.type_id);
                    if secure {
                        crate::services::inventory::secure::administration(tx, &actual, character).await?;
                        crate::services::inventory::secure::check_open(tx, &sde, actual.item_id, actual.owner_id,
                            character, Some(current.expected.session_id)).await?;
                    }
                    let checked = reach.inspect_mixed(tx, &sde, &[source, destination], &[true, false]).await?;
                    if checked.admitted.iter().any(|allowed| !allowed) { return Err(refused()); }
                    let owed = movement::authority::authorize_root_take(tx, &sde, &actual, system, &caller, orgs).await? == Consequence::Suspect;
                    if owed && pending.is_none() { return Err(refused()); }
                    let mut destination = movement::authority::authorize_destination(tx, &sde, &current.identity, &reach,
                        &Container::Item(ship), Some(flag)).await?.ok_or_else(refused)?;
                    if secure { destination.item_owner = actual.owner_id; }
                    let resolved = audience.resolve(tx, &sde).await?;
                    let saved = crate::space::system::boarding::transitions::checkpoint(tx, outbox, system, &states, facts.as_deref()).await?;
                    if secure {
                        let refunds = crate::services::combat::reload_recovery::settle_subtree(tx, &sde, outbox, target,
                            destination.location, character, Some(&resolved), &locks, &mut preparation).await?;
                        let created: Vec<_> = refunds.iter().filter_map(|receipt| receipt.created.as_ref().map(|row| row.item.item_id)).collect();
                        if !created.is_empty() {
                            requests.extend(created.into_iter().map(|item_id| LockRequest { item_id, strength: LockStrength::Update }));
                            locks = destination::lock_items(tx, &sde, &requests, &optional).await?;
                        }
                    }
                    movement::move_core(tx, &sde, outbox, &actual, &destination, None,
                        if secure { Custody::Preserve } else { Custody::TakeSubtree },
                        &locks, Some(&mut preparation), Some(&resolved), character).await?.ok_or_else(refused)?;
                    if !space_items::collect(tx, &actual_state, &receipt).await.map_err(db_err)? { return Err(refused()); }
                    infinity_storage::dao::jobs::cancel(tx, &super::super::deployables::jobs::expiry_id(deployment, expires)).await.map_err(db_err)?;
                    let event = crate::lua::events::GameEvent::ItemsMoved { char_id: character, item_id: target,
                        from_location_id: system, to_location_id: ship, quantity: 1 };
                    if let Some(pending) = pending.filter(|_| owed) {
                        pending.expect(event.clone()); outbox.event_from(pending.source_key(), event);
                    } else { outbox.event(event); }
                    *infinity_core::poison::lock_or_exit(written.lock()) = saved;
                    Ok(())
                })
            }, |(), outbox| {
                let world = &worker_world;
                let pending = pending.clone();
                async move {
                    if let Some(pending) = pending { loot_completion::committed(world, &pending, Some(target)).await; }
                    crate::services::inventory::notifications::dispatch_pilot((), outbox, world, character)
                }
            }).await
        };
        let mut result = holds.finish(&db, &worker_world, result, &[]).await;
        let saved = infinity_core::poison::lock_or_exit(written.lock()).clone();
        if let Some((token, snapshot)) = transition.entries.first() {
            let (token, membership) = (*token, snapshot.generation);
            if result.is_ok() {
                if !retire(&worker_world, system, target, deployment, epoch, persistent, token, membership, transition.facts.clone(), saved).await {
                    worker_world.with(system, move |s| { s.release_pending_combat(target, token, membership); }).await;
                    result = Err(CallError::Internal(anyhow::anyhow!("collected container scene retirement failed")));
                }
            } else {
                worker_world.with(system, move |s| {
                    if s.persistent_generation(target) == Some(persistent) {
                        s.cancel_combat_transition(target, token, membership);
                    }
                }).await;
            }
        }
        let _ = sender.send(result);
    })).await.unwrap_or(false);
    if !submitted { return Err(refused()); }
    receiver.await.map_err(|error| CallError::Internal(error.into()))??;
    Ok(())
}

async fn retire(world: &World, system: i64, target: i64, deployment: i64, epoch: i64, persistent: u64,
    token: u64, membership: u64, facts: Option<Arc<crate::space::snapshot::FactCheckpoint>>,
    saved: crate::space::combat::squadron::CommittedCheckpoint) -> bool {
    world.with(system, move |s| {
        if !s.collect_deployable(target, deployment, epoch, persistent, membership, token) { return false; }
        if let Some(facts) = facts { facts.acknowledge(s, &saved); }
        true
    }).await.unwrap_or(false)
}
