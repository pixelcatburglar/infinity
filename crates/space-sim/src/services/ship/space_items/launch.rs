//! Atomic ordinary launch producers; commit precedes scene and item notices.
//! Quantities and custody use the inventory move core, while real roots attach
//! to the shared deployable state/job owner. No protected-container fallback.
//! GM quantity launches use the same guarded movement and capacity checks,
//! with no read or write of the ordinary player's creation cooldown.
use super::*;
use marshal::Value;
use {infinity_storage::dao::items::{creation, loading::ItemQuery, loot_rights::{self, LootRights}, parent_locks::{LockRequest, LockStrength}, space_items}, crate::{db::outbox::Outbox, services::{combat::{loaded::LoadedHolds, reload_recovery::TakePreparation}, inventory::{destination::{Custody, Destination}, movement}}}}; use infinity_service::call::CallResult; use infinity_service::items::{load_items, custody as destination};

#[derive(Clone, Copy)]
enum Entry {
    Player,
    GmCargo { type_id: i32, quantity: i64 },
}

struct Launched {
    can_id: Option<i64>,
    handled: Vec<i64>,
}

pub(in crate::services) async fn gm_jetcan(c: &Client, type_id: i32, quantity: i64) -> Result<i64, CallError> {
    if quantity <= 0 { return Err(refused()); }
    let current = Current::session(c).await?;
    run(c, current, Vec::new(), None, None, Entry::GmCargo { type_id, quantity }).await?
        .can_id.ok_or_else(refused)
}

pub(in crate::services::ship) async fn jettison(c: &mut Client, call: &Call<'_>) -> CallResult {
    let [Value::List(values)] = call.args else { return Err(refused()) };
    if !matches!(call.kwargs, Value::None) && !matches!(call.kwargs, Value::Dict(v) if v.is_empty()) { return Err(refused()); }
    let mut ids = Vec::with_capacity(values.len());
    for value in values {
        let Value::Int(id) = value else { return Err(refused()) };
        if *id <= 0 || ids.contains(id) { return Err(refused()); }
        ids.push(*id);
    }
    let mut current = Current::capture(c, call).await?;
    let mut launched = Vec::new();
    let mut loose = Vec::new();
    for id in ids {
        let Some(item) = load_items(&c.db, &c.sde, ItemQuery::Id(id)).await.map_err(db_err)?.pop() else { continue };
        if !allowed(&c.sde, &item, current.identity.char_id, current.ship) { continue; }
        if physical_type(&c.sde, item.type_id) {
            // Business refusals leave this original input untouched and unhandled.
            match run(c, current.clone(), vec![id], Some(1), None, Entry::Player).await {
                Ok(_) => launched.push(id),
                Err(CallError::User { .. }) => {}
                Err(error) => return Err(error),
            }
        } else if !i32::try_from(item.group_id).ok().is_some_and(|group| CARGO_CONTAINER_GROUPS.contains(&group)) {
            loose.push(id);
        }
    }
    let moved = if loose.is_empty() { Vec::new() } else {
        if !launched.is_empty() { current = Current::capture(c, call).await?; }
        run(c, current, loose, None, None, Entry::Player).await?.handled
    };
    Ok(Value::tuple([Value::list(moved.into_iter().map(Value::Int)), Value::list(launched.into_iter().map(Value::Int))]))
}

pub(in crate::services::ship) async fn drop_box(c: &Client, call: &Call<'_>, id: i64, quantity: i64, behalf: Option<i64>) -> Result<Vec<i64>, CallError> {
    // The shared item_launch parser already validated the native warning argument.
    let current = Current::capture(c, call).await?;
    Ok(run(c, current, vec![id], Some(quantity), behalf, Entry::Player).await?.handled)
}

async fn run(c: &Client, current: Current, mut ids: Vec<i64>, physical: Option<i64>, behalf: Option<i64>, entry: Entry) -> Result<Launched, CallError> {
    let character = current.identity.char_id;
    c.world.abort_safe_logoff(character, crate::space::safe_logoff::Reason::Launch);
    let owner = behalf.unwrap_or(character);
    if owner != character && (owner != current.identity.corp_id
        || !infinity_service::corporation::is_player_corp(owner) || physical.is_none()) { return Err(refused()); }
    if let Entry::GmCargo { type_id, .. } = entry {
        ids = load_items(&c.db, &c.sde, ItemQuery::LocationOwnerFlags(current.ship, character, &[FLAG_CARGO])).await.map_err(db_err)?
            .into_iter().filter(|item| item.type_id == type_id).map(|item| item.item_id).collect();
        if ids.is_empty() { return Err(refused()); }
    }
    let (db, world, sde) = (c.db.clone(), c.world.clone(), c.sde.clone());
    let pin = crate::lua::content_policy(crate::lua::content::fields_deployables::NAMESPACE)?;
    let admission = crate::lua::admit_content(&pin)?;
    let policy = pin.fields_deployables().and_then(|definitions| definitions.ordinary()).ok_or_else(refused)?;
    let system = current.system;
    let system_admission = world.admission(system).map_err(db_err)?;
    let armed = LoadedHolds::arm(&world, &[(system, current.ship)], refused()).await?;
    let mut preparations = Vec::with_capacity(ids.len());
    for &id in &ids { preparations.push(TakePreparation::capture(&db, &sde, id).await?); }
    let ship_hold = if preparations.iter().flat_map(|preparation| preparation.ships(&sde)).all(|ship| ship == current.ship) {
        crate::space::system::boarding::TransitionShipHold::One(world.lock_ship(current.ship).await)
    } else {
        let ships: Vec<_> = std::iter::once(current.ship)
            .chain(preparations.iter().flat_map(|preparation| preparation.ships(&sde))).collect();
        crate::space::system::boarding::TransitionShipHold::Many(world.lock_ships(&ships).await)
    };
    system_admission.check().map_err(db_err)?;
    let mut holds = LoadedHolds::lock(&world, armed, refused()).await?;
    if physical.is_none() && matches!(entry, Entry::Player) && !world.jetcan_ready(character, current.expected.session_id, infinity_core::time::filetime_now()) {
        return Err(notify_error(infinity_core::messages::ship::JETTISON_NOT_READY));
    }
    let namespace = pin.namespace().to_owned();
    let version = pin.version().to_owned();
    let rows = holds.settlement();
    let position = crate::space::add(current.ball.pos, crate::space::scale(crate::services::rand_dir(), f64::from(current.ball.radius)));
    if !position.iter().all(|v| v.is_finite()) { return Err(refused()); }
    let rights_caller = crate::services::crimewatch::loot::caller(&sde, &current.identity);
    holds.may_execute();
    let worker_world = world.clone();
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let submitted = world.with(system, move |actor| actor.try_defer(async move {
        let _ship_hold = ship_hold;
        let _admission = admission;
        let _pin = pin;
        let expected = current.expected.clone();
        if worker_world.online_session(character).as_ref() != Some(&expected) || system_admission.check().is_err() {
            let _ = sender.send(Err(refused()));
            return;
        }
        let result = db.transaction(|tx, outbox: &mut Outbox| {
            let sde = sde.clone(); let current = current.clone(); let ids = ids.clone();
            let mut preparations: Vec<_> = preparations.iter().map(TakePreparation::fresh_attempt).collect();
            let rows = rows.clone(); let namespace = namespace.clone(); let version = version.clone();
            Box::pin(async move {
                current.guard(tx).await?;
                let mut requests = vec![LockRequest { item_id: current.ship, strength: LockStrength::Update }];
                for preparation in &preparations {
                    requests.extend(preparation.closure().iter().chain(preparation.ancestors()).map(|&item_id| LockRequest { item_id, strength: LockStrength::Update }));
                    requests.extend_from_slice(preparation.refund().requests());
                }
                let optional: Vec<_> = preparations.iter().flat_map(|p| p.refund().candidate_ids()).filter(|id|
                    !preparations.iter().any(|p| p.closure().contains(id) || p.ancestors().contains(id) || p.refund().mandatory_ids().contains(id))).collect();
                let mut locks = destination::lock_items(tx, &sde, &requests, &optional).await?;
                for preparation in &preparations {
                    preparation.revalidate(tx).await?;
                    preparation.refund().revalidate(tx, &sde, &locks).await?;
                }
                rows.settle_in(tx, outbox).await?;
                rows.refresh_cargo_on_commit(outbox);
                locks.refresh(tx).await.map_err(db_err)?;
                let mut remaining = match entry { Entry::GmCargo { quantity, .. } => Some(quantity), Entry::Player => None };
                let mut plan = Vec::with_capacity(ids.len());
                for id in ids {
                    if remaining == Some(0) { break; }
                    let mut item = load_items(tx, &sde, ItemQuery::Id(id)).await.map_err(db_err)?.pop().ok_or_else(refused)?;
                    let secure = crate::services::inventory::secure::secure_type(&sde, item.type_id);
                    if !allowed(&sde, &item, item.owner_id, current.ship)
                        || item.owner_id != character && (!secure || item.owner_id != current.identity.corp_id)
                        || item.owner_id != character && owner != item.owner_id
                        || owner != character && !secure { return Err(refused()); }
                    if secure {
                        crate::services::inventory::secure::administration(tx, &item, character).await?;
                        if item.owner_id != owner {
                            let source_owner = item.owner_id;
                            item.owner_id = owner;
                            crate::services::inventory::secure::administration(tx, &item, character).await?;
                            item.owner_id = source_owner;
                        }
                    }
                    if secure && item.singleton {
                        crate::services::inventory::secure::check_open(tx, &sde, item.item_id, item.owner_id,
                            character, Some(current.expected.session_id)).await?;
                    }
                    if physical.is_some() && !physical_type(&sde, item.type_id) { return Err(refused()); }
                    let take = if let Entry::GmCargo { type_id, .. } = entry {
                        if item.flag_id != FLAG_CARGO || item.type_id != type_id
                            || i32::try_from(item.group_id).ok().is_some_and(|group| CARGO_CONTAINER_GROUPS.contains(&group)) {
                            return Err(refused());
                        }
                        let needed = remaining.as_mut().ok_or_else(refused)?;
                        let quantity = (*needed).min(item.quantity);
                        *needed -= quantity;
                        (quantity < item.quantity).then_some(quantity)
                    } else { None };
                    plan.push((item, take));
                }
                if remaining.is_some_and(|quantity| quantity != 0) { return Err(refused()); }
                let born = infinity_core::time::filetime_now();
                let mut roots = Vec::new();
                let mut handled = Vec::new();
                let (can, cooldown) = if physical.is_none() {
                    let id = creation::positioned(tx, TYPE_CARGO_CONTAINER, character, system, position).await.map_err(db_err)?;
                    let expires = born.checked_add(policy.jetcan_lifetime_seconds.checked_mul(FILETIME_SECOND).ok_or_else(refused)?).ok_or_else(refused)?;
                    let deployment = space_items::next_deployment_id(tx).await.map_err(db_err)?;
                    let state = super::super::deployables::cargo::create_root(tx, id, deployment, KIND_JETCAN, system,
                        born, expires, policy.jetcan_lifetime_seconds, &namespace, &version, 0).await?;
                    let cooldown = if matches!(entry, Entry::Player) {
                        Some(born.checked_add(policy.create_cooldown_seconds.checked_mul(FILETIME_SECOND).ok_or_else(refused)?).ok_or_else(refused)?)
                    } else { None };
                    roots.push((state, id));
                    (Some(id), cooldown)
                } else { (None, None) };
                for (item, take) in plan {
                    let source_id = item.item_id;
                    if let Some(quantity) = physical {
                        if quantity <= 0 || quantity > item.quantity || item.singleton && quantity != 1 { return Err(refused()); }
                        let mut remaining = item;
                        for _ in 0..quantity {
                            let take = (remaining.quantity > 1).then_some(1);
                            let destination = Destination { item_owner: owner, capacity_owner: character, location: system, flag: 0 };
                            let id = movement::move_core(tx, &sde, outbox, &remaining, &destination,
                                take, Custody::Preserve, &locks, None, None, character).await?.ok_or_else(refused)?;
                            let unit = load_items(tx, &sde, ItemQuery::Id(id)).await.map_err(db_err)?.pop().ok_or_else(refused)?;
                            if !infinity_storage::dao::items::sovereignty::place(tx, &unit, system, owner, position).await.map_err(db_err)? { return Err(refused()); }
                            let deployment = space_items::next_deployment_id(tx).await.map_err(db_err)?;
                            let delay = crate::services::inventory::secure::anchor_delay(&sde, unit.type_id)?;
                            if delay > 0 && !remaining.singleton {
                                crate::services::inventory::secure::prepare_deployment(tx, id, owner,
                                    true, character, current.expected.session_id).await?;
                                crate::services::inventory::audit::record(tx, &sde, &unit, character,
                                    infinity_core::consts::containers::ASSEMBLE, true, owner, i64::from(unit.type_id)).await?;
                            }
                            let expires = if delay > 0 {
                                infinity_core::time::filetime_deadline_from_seconds_saturating(born, policy.secure.ok_or_else(refused)?.lifetime_seconds)
                            } else { policy.physical_deadline(born).ok_or_else(refused)? };
                            let seconds = expires.checked_sub(born).and_then(|ticks| ticks.checked_add(FILETIME_SECOND - 1)).map(|ticks| ticks / FILETIME_SECOND).ok_or_else(refused)?;
                            let state = super::super::deployables::cargo::create_root(tx, id, deployment, KIND_PHYSICAL, system,
                                born, expires, seconds, &namespace, &version, delay).await?;
                            roots.push((state, id));
                            handled.push(id);
                            if take.is_some() { remaining.quantity -= 1; }
                        }
                    } else {
                        let destination = Destination::owned(character, can.ok_or_else(refused)?, FLAG_CARGO);
                        let preparation = preparations.iter_mut().find(|p| p.closure().contains(&source_id)).ok_or_else(refused)?;
                        movement::move_core(tx, &sde, outbox, &item, &destination, take, Custody::Preserve, &locks,
                            Some(preparation), None, character).await?.ok_or_else(refused)?;
                        handled.push(source_id);
                    }
                }
                let mut published = Vec::with_capacity(roots.len());
                for (state, id) in roots {
                    loot_rights::insert(tx, id, &LootRights { owner,
                        corporation: (rights_caller.corporation != 0).then_some(rights_caller.corporation), fleet: rights_caller.fleet, abandoned: false }).await.map_err(db_err)?;
                    let item = load_items(tx, &sde, ItemQuery::Id(id)).await.map_err(db_err)?.pop().ok_or_else(refused)?;
                    outbox.notify_pilot(character, "OnItemChange", vec![infinity_service::items::item_row(&item), Value::Dict(vec![]), Value::None]);
                    published.push((state, item));
                }
                Ok((Launched { can_id: can, handled }, published, cooldown))
            })
        }, |(launched, published, cooldown), outbox| {
            let world = worker_world.clone(); let sde = sde.clone();
            let db = &db;
            let expected = expected.clone();
            async move {
                if let Some(deadline) = cooldown {
                    if world.online_session(expected.character_id).as_ref() == Some(&expected) {
                        world.commit_jetcan(expected.character_id, expected.session_id, deadline);
                    }
                }
                for (state, item) in published {
                    // Failed publication leaves the committed canonical root for cold loading.
                    super::super::deployables::cargo::install_root(db, &world, &sde, state, item, position).await?;
                }
                crate::scheduler::wake();
                crate::services::inventory::notifications::dispatch_pilot(launched, outbox, &world, character)
            }
        }).await;
        let result = holds.finish(&db, &worker_world, result, &[]).await;
        let _ = sender.send(result);
    })).await.unwrap_or(false);
    if !submitted { return Err(refused()); }
    receiver.await.map_err(|error| CallError::Internal(error.into()))?
}
