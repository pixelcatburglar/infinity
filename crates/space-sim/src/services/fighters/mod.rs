//! Carrier fighter service core: authenticated tube inventory operations and
//! the physical Landing start. The core takes the caller's existing Identity
//! with db/world/Sde resources; no transport Client is constructed here. The
//! load stage binds a real fighter-bay stack to a real tube and creates the
//! durable squadron, member and tube rows in one transaction; the landing stage
//! turns a claimed in-space contact into the authored one-second LANDING task.
//! Content namespace and version are the pinned package's own fields.
use std::collections::HashMap;
use std::sync::Arc;

use infinity_core::consts::{CATEGORY_FIGHTER, FLAG_FIGHTER_BAY};

use infinity_storage::dao::fighters::{self, tubes::Tube};
use infinity_storage::dao::items::inventory as inventory_dao;
use infinity_storage::dao::items::loading::ItemQuery;
use crate::db::outbox::Outbox;
use crate::db::Db;
use infinity_sde::Sde;
use infinity_service::call::{db_err, notify_error, CallError};
use crate::services::fit::fighters::{class_of, squadron_size};
use infinity_service::identity::Identity;
use infinity_service::items::load_items;
use crate::space::fighters::tubes::{phase_is_loaded, tube_slot, INSPACE, LAUNCHING, LOADING, READY, UNLOADING};
use crate::space::World;

pub(crate) mod admission;
mod inventory;
pub(crate) mod custody;
pub(crate) mod prepare;
pub(crate) mod lifecycle;
pub(crate) mod owned;
mod queries;
mod returning;
mod wire;
pub(crate) mod abilities;
mod damage;
mod ewar;
mod mobility;
mod bomb;
mod kamikaze;

/// Durable task status replayed after the snapshot RPC response.
pub(crate) struct Busy { pub tube: i64, pub phase: String, pub started: Option<i64>, pub deadline: Option<i64> }

/// Read-only client snapshot: `(fightersInTubes, fightersInSpace, abilityStates)`.
pub(crate) async fn snapshot(identity: &Identity, db: &Db, sde: &Arc<Sde>, world: &World) -> Result<marshal::Value, CallError> {
    queries::snapshot(identity, db, sde, world).await
}

/// Busy tube tasks that the client must receive after the snapshot response.
pub(crate) async fn busy(identity: &Identity, db: &Db, sde: &Arc<Sde>) -> Result<Vec<Busy>, CallError> {
    queries::busy(identity, db, sde).await
}

/// Quote the retained slot-two service time for the selected hull.
pub(crate) async fn rearm_quote(identity: &Identity, db: &Db, sde: &Arc<Sde>, ship_type: i64, fighter_type: i64, pin: &crate::lua::content::PinnedPolicy) -> Result<marshal::Value, CallError> {
    queries::rearm_quote(identity, db, sde, ship_type, fighter_type, pin).await
}

/// Outcome of a committed tube inventory operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Bound {
    pub squadron: i64,
    pub tube_flag: i32,
    pub quantity: i64,
}

/// One tube in a batch launch. Every supplied id is present exactly once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LaunchResult { pub tube: i64, pub bound: Option<Bound> }

fn refuse() -> CallError { notify_error(infinity_core::messages::fighters::UNAVAILABLE) }

/// Load a fighter-bay stack into an empty carrier tube.
pub(crate) async fn load(identity: &Identity, db: &Db, world: &World, sde: &Arc<Sde>, fighter: i64, tube_flag: i64,
    policy: crate::lua::content::PinnedPolicy,
) -> Result<Bound, CallError> {
    let carrier = admission::carrier(db, sde, identity).await?;
    let owner = world.shared().ok_or_else(refuse)?;
    let answer = owner.fighters().submit(owner.clone(), carrier.ship, owned::Request::Load { identity: *identity, fighter, flag: tube_flag, policy })?.await.map_err(|_| refuse())??;
    match answer { owned::Answer::Inventory(Some(bound)) => Ok(bound), _ => Err(refuse()) }
}

async fn load_work(identity: &Identity, db: &Db, sde: &Arc<Sde>, fighter: i64, tube_flag: i64,
    policy: &crate::lua::content::PinnedPolicy, live: &Arc<owned::Live>,
) -> Result<Bound, CallError> {
    let carrier = admission::carrier(db, sde, identity).await?;
    let flag = i32::try_from(tube_flag).map_err(|_| refuse())?;
    let slot = tube_slot(flag).ok_or_else(refuse)?;
    if slot >= carrier.tubes.tubes { return Err(refuse()); }

    let item = load_items(db, sde, ItemQuery::Id(fighter)).await.map_err(db_err)?
        .into_iter().next().ok_or_else(refuse)?;
    if item.owner_id != carrier.owner || item.location_id != carrier.ship || item.flag_id != FLAG_FIGHTER_BAY
        || item.category_id != i64::from(CATEGORY_FIGHTER) || item.quantity < 1 { return Err(refuse()); }

    let current_definitions = policy.fighters().ok_or_else(refuse)?.clone();
    let namespace = policy.namespace().to_owned();
    let version = policy.version().to_owned();
    let mut fit = Some(carrier.fit);
    let bound = db.transaction(
        |tx, _runner: &mut ()| {
            let sde = sde.clone();
            let item = item.clone();
            let namespace = namespace.clone();
            let version = version.clone();
            let current_definitions = current_definitions.clone();
            let (identity, live) = (*identity, Arc::clone(live));
            let mut fit = fit.take();
            Box::pin(async move {
                let live = live.as_ref();
                let result: Result<_, CallError> = async {
                owned::capture(tx, live).await?;
                if !infinity_storage::dao::characters::ship::lock_location(tx, carrier.owner, None, carrier.ship, identity.station_id, carrier.system).await.map_err(db_err)? { return Err(refuse()); }
                let root = infinity_storage::dao::items::fighters::lock_item(tx, carrier.ship).await.map_err(db_err)?.ok_or_else(refuse)?;
                let rows = fighters::tubes::list(tx, carrier.ship).await.map_err(db_err)?;
                let target_row = rows.iter().find(|row| row.tube_flag == flag);
                let target_id = match target_row {
                    Some(row) if row.phase == READY => Some(row.squadron_id.ok_or_else(refuse)?),
                    Some(row) if row.phase == crate::space::fighters::tubes::EMPTY && row.squadron_id.is_none()
                        && row.task.is_none() && row.started_at.is_none() && row.deadline.is_none() => None,
                    Some(_) => return Err(refuse()),
                    None => None,
                };
                if target_id == Some(item.item_id) { return Err(refuse()); }
                let mut ids = vec![item.item_id];
                ids.extend(target_id);
                ids.sort_unstable();
                let mut locked = None;
                let mut target_locked = None;
                for id in &ids {
                    let current = infinity_storage::dao::items::fighters::lock_item(tx, *id).await.map_err(db_err)?.ok_or_else(refuse)?;
                    if *id == item.item_id { locked = Some(current); } else { target_locked = Some(current); }
                }
                let locked = locked.ok_or_else(refuse)?;
                let bindings = infinity_storage::dao::items::fighters::lock_bindings(tx, &ids, Some((carrier.ship, flag))).await.map_err(db_err)?;
                let current_rows = fighters::tubes::list(tx, carrier.ship).await.map_err(db_err)?;
                if current_rows.iter().find(|row| row.tube_flag == flag) != target_row { return Err(refuse()); }
                if locked.quantity != item.quantity || locked.owner_id != item.owner_id || locked.location_id != item.location_id
                    || locked.flag_id != item.flag_id || locked.type_id != item.type_id || locked.singleton != item.singleton { return Err(refuse()); }
                let place = identity.station_id.unwrap_or(carrier.system);
                if root.location_id != place || root.quantity != 1 || !root.singleton { return Err(refuse()); }
                let permissions = crate::services::inventory::bay_access::permissions_from(identity.char_id, root.owner_id, None, Default::default());
                if !permissions.allows(locked.flag_id) { return Err(refuse()); }
                if infinity_service::inventory::custody_allowed(tx, &sde, fighter, carrier.owner, identity.station_id, true).await? == Some(false) { return Err(refuse()); }
                let overrides = infinity_storage::dao::items::dogma::overrides_for(tx, &[fighter]).await.map_err(db_err)?
                    .into_iter().map(|row| (row.attribute_id, row.value)).collect();
                {
                    let fit = fit.as_mut().ok_or_else(refuse)?;
                    if fit.dogma.source_type(infinity_dogma::Key::Ship) != Some(root.type_id) { return Err(refuse()); }
                    fit.dogma.include_drone(fighter, locked.type_id, overrides);
                    crate::services::effects::fitting::required_skills(&fit.dogma, &sde, infinity_dogma::Key::Drone(fighter), locked.type_id, false)?;
                }
                let class = class_of(sde.as_ref(), locked.type_id).ok_or_else(refuse)?;
                let max_size = i64::try_from(squadron_size(sde.as_ref(), locked.type_id).ok_or_else(refuse)?).map_err(|_| refuse())?;
                if target_id.is_none() {
                    let launched = rows.iter().filter(|row| phase_is_loaded(&row.phase) && row.class == class.as_str()).count();
                    if !carrier.tubes.quota_free(class, launched) { return Err(refuse()); }
                }
                let binding = bindings.iter().find(|(id, _)| *id == item.item_id).and_then(|(_, binding)| binding.as_ref());
                let existing = if binding.is_some() { fighters::read(tx, item.item_id).await.map_err(db_err)? } else { None };
                let source_definitions = if let Some(record) = &existing {
                    if record.state != crate::space::fighters::tubes::EMPTY || record.controller_ship_id.is_some() || record.controller_character_id.is_some() || infinity_storage::dao::items::fighters::tube_count(tx, item.item_id).await.map_err(db_err)? != 0 { return Err(refuse()); }
                    crate::lua::retained_content(&record.content_namespace, &record.content_version)?.fighters().ok_or_else(refuse)?.clone()
                } else {
                    current_definitions
                };
                let source_spec = source_definitions.carrier.iter().find(|spec| spec.type_id == locked.type_id).ok_or_else(refuse)?;
                let target = if let Some(id) = target_id {
                    let target_locked = target_locked.ok_or_else(refuse)?;
                    let target_item = load_items(tx, &sde, ItemQuery::Id(id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
                    if target_locked.type_id != locked.type_id || target_locked.owner_id != carrier.owner || target_locked.location_id != carrier.ship
                        || target_locked.flag_id != flag || !target_locked.singleton || target_locked.quantity <= 0 || target_locked.quantity >= max_size
                        || target_item.quantity != target_locked.quantity || target_item.type_id != target_locked.type_id || target_item.owner_id != target_locked.owner_id
                        || target_item.location_id != target_locked.location_id || target_item.flag_id != target_locked.flag_id || target_item.singleton != target_locked.singleton { return Err(refuse()); }
                    let record = fighters::read(tx, id).await.map_err(db_err)?.ok_or_else(refuse)?;
                    let binding = bindings.iter().find(|(candidate, _)| *candidate == id).and_then(|(_, binding)| binding.as_ref()).ok_or_else(refuse)?;
                    if binding.tube_flag != Some(flag) || infinity_storage::dao::items::fighters::tube_count(tx, id).await.map_err(db_err)? != 1 { return Err(refuse()); }
                    if record.state != READY || record.controller_ship_id != Some(carrier.ship) || record.controller_character_id != Some(carrier.owner) { return Err(refuse()); }
                    let definitions = crate::lua::retained_content(&record.content_namespace, &record.content_version)?.fighters().ok_or_else(refuse)?.clone();
                    let spec = definitions.carrier.iter().find(|spec| spec.type_id == locked.type_id).ok_or_else(refuse)?;
                    if spec != source_spec || definitions.shield_only != source_definitions.shield_only
                        || definitions.tube_repairs_survivors_only != source_definitions.tube_repairs_survivors_only
                        || definitions.tube_replenishes_charges_only != source_definitions.tube_replenishes_charges_only
                        || definitions.retain_cooldown_across_unload != source_definitions.retain_cooldown_across_unload
                        || definitions.cooldown_from_first_success != source_definitions.cooldown_from_first_success
                        || definitions.space_rearm != source_definitions.space_rearm || definitions.service_cost != source_definitions.service_cost
                        || target_row.is_none_or(|row| row.class != class.as_str() || row.task.is_some() || row.started_at.is_some() || row.deadline.is_some()) { return Err(refuse()); }
                    Some((target_item, target_locked, record, definitions))
                } else { None };
                let take = locked.quantity.min(target.as_ref().map_or(max_size, |(_, item, _, _)| max_size - item.quantity));
                if take <= 0 { return Err(refuse()); }
                let splitting = take < item.quantity;
                let delay = target.as_ref().map_or(source_definitions.stage_seconds[0], |(_, _, _, definitions)| definitions.stage_seconds[0]);
                let mut roster = None;
                let mut target_roster = None;
                for id in &ids {
                    if *id == item.item_id {
                        if let Some(record) = &existing {
                            roster = Some(std::sync::Arc::new(inventory::prepare(tx, &locked, record.clone(), source_spec).await?));
                        }
                    } else if let Some((_, target_locked, record, definitions)) = &target {
                        let spec = definitions.carrier.iter().find(|spec| spec.type_id == target_locked.type_id).ok_or_else(refuse)?;
                        target_roster = Some(std::sync::Arc::new(inventory::prepare(tx, target_locked, record.clone(), spec).await?));
                    }
                }
                if existing.is_none() && infinity_storage::dao::items::fighters::has_history(tx, &[item.item_id]).await.map_err(db_err)? { return Err(refuse()); }
                if let Some((target_item, _, target_record, _)) = &target {
                    let target_before = target_roster.as_ref().ok_or_else(refuse)?;
                    let original_tube = target_row.ok_or_else(refuse)?;
                    owned::retain_top_up(live, root, item.clone(), roster.clone(), target_item.clone(), original_tube.clone(), target_before.clone(), take);
                    let issuance = fighters::members::reserve_incarnations(tx, target_record.item_id, target_record.roster_generation, target_record.revision, take).await.map_err(db_err)?.ok_or_else(refuse)?;
                    owned::retain_issuance(live, target_record.item_id, target_record.roster_generation, issuance.first, issuance.count);
                    if let Some(source) = &roster {
                        let moves = std::sync::Arc::new(inventory::plan_relocation(source, Some(target_before), &issuance)?);
                        owned::retain_relocations(live, moves.clone());
                        inventory::apply_relocation(tx, source, target_record, &moves).await?;
                        if splitting {
                            for fence in &source.fences {
                                if fighters::abilities::advance(tx, fence).await.map_err(db_err)?.is_none() { return Err(refuse()); }
                            }
                            let source_record = &source.squadron;
                            if fighters::bind(tx, source_record.item_id, source_record.revision, source_record.controller_ship_id, source_record.controller_character_id, source_record.control_epoch, &source_record.state).await.map_err(db_err)?.is_none() { return Err(refuse()); }
                        }
                    } else {
                        let slots = crate::space::fighters::resources::pristine(source_spec).map_err(|error| CallError::Internal(anyhow::anyhow!("{error}")))?;
                        inventory::issue_pristine(tx, target_before, &issuance, &slots).await?;
                    }
                    for _ in 0..take { owned::member_inserted(live); }
                    for fence in &target_before.fences {
                        if fighters::abilities::advance(tx, fence).await.map_err(db_err)?.is_none() { return Err(refuse()); }
                    }
                    let target_after = fighters::bind(tx, target_record.item_id, issuance.squadron_revision, Some(carrier.ship), Some(carrier.owner), target_record.control_epoch, LOADING).await.map_err(db_err)?.ok_or_else(refuse)?;
                    let final_quantity = target_item.quantity.checked_add(take).ok_or_else(refuse)?;
                    let source_left = item.quantity.checked_sub(take).ok_or_else(refuse)?;
                    let changes = std::collections::BTreeMap::from([
                        (item.item_id, infinity_storage::dao::items::quantities::QuantityChange::new(&item, (source_left > 0).then_some(source_left))),
                        (target_item.item_id, infinity_storage::dao::items::quantities::QuantityChange::new(target_item, Some(final_quantity))),
                    ]);
                    if !infinity_storage::dao::items::quantities::apply(tx, &changes).await.map_err(db_err)? { return Err(refuse()); }
                    let started_at = infinity_core::time::filetime_now();
                    let deadline = infinity_core::time::filetime_deadline_from_seconds_saturating(started_at, delay);
                    let generation = original_tube.generation.checked_add(1).ok_or_else(refuse)?;
                    let next = Tube { controller_ship_id: carrier.ship, tube_flag: flag, squadron_id: Some(target_item.item_id), class: original_tube.class.clone(), task: Some("load".into()), phase: LOADING.into(), generation, started_at: Some(started_at), deadline: Some(deadline), revision: original_tube.revision };
                    let stored = fighters::tubes::advance(tx, &next).await.map_err(db_err)?.ok_or_else(refuse)?;
                    let task = lifecycle::task_from_row(tx, &sde, &stored, carrier.owner, lifecycle::Task::Load).await?;
                    if task.squadron_revision != target_after.revision { return Err(refuse()); }
                    lifecycle::schedule(tx, &task).await?;
                    owned::retain_task(live, task);
                    let mut notices = Outbox::default();
                    let source_after = if source_left > 0 { load_items(tx, &sde, ItemQuery::Id(item.item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)? } else { let mut deleted = item.clone(); deleted.location_id = infinity_core::consts::LOCATION_JUNKYARD; deleted };
                    let source_change = if source_left > 0 { (infinity_core::consts::IX_STACK_SIZE, marshal::Value::Int(item.quantity)) } else { (infinity_core::consts::IX_LOCATION_ID, marshal::Value::Int(item.location_id)) };
                    infinity_service::items::notify_owner_item_change(&mut notices, &source_after, carrier.owner, [source_change]);
                    let target_after = load_items(tx, &sde, ItemQuery::Id(target_item.item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
                    infinity_service::items::notify_owner_item_change(&mut notices, &target_after, carrier.owner, [(infinity_core::consts::IX_STACK_SIZE, marshal::Value::Int(target_item.quantity))]);
                    let bound = Bound { squadron: target_item.item_id, tube_flag: flag, quantity: final_quantity };
                    owned::seal(live, owned::Answer::Inventory(Some(bound)), notices)?;
                    return Ok(bound);
                }
                owned::retain_inventory(live, root, item.item_id, locked, rows.iter().find(|row| row.tube_flag == flag).cloned(), existing.clone(), roster.clone(), take);
                let squadron = if take == item.quantity {
                    if !inventory_dao::move_item(tx, &item, carrier.ship, flag, carrier.owner, true).await.map_err(db_err)? { return Err(refuse()); }
                    item.item_id
                } else {
                    let Some(id) = inventory_dao::split(tx, &item, take, carrier.owner, carrier.ship, flag, true).await.map_err(db_err)? else {
                        return Err(refuse());
                    };
                    owned::retain_split(live, id);
                    id
                };
                match existing {
                    Some(record) => {
                        if splitting {
                            let original = roster.as_ref().ok_or_else(refuse)?;
                            let target = fighters::Squadron {
                                item_id: squadron, content_namespace: record.content_namespace.clone(), content_version: record.content_version.clone(),
                                roster_generation: 1, controller_ship_id: Some(carrier.ship), controller_character_id: Some(carrier.owner),
                                control_epoch: 0, state: LOADING.into(), revision: 0,
                            };
                            if fighters::insert(tx, &target).await.map_err(db_err)? != 1 { return Err(refuse()); }
                            let issuance = fighters::members::reserve_incarnations(tx, squadron, target.roster_generation, target.revision, take).await.map_err(db_err)?.ok_or_else(refuse)?;
                            owned::retain_issuance(live, squadron, target.roster_generation, issuance.first, issuance.count);
                            for fence in &original.fences {
                                let target_fence = fighters::abilities::Ability { squadron_id: squadron, slot: fence.slot, incarnation: 1, revision: 0 };
                                if fighters::abilities::insert(tx, &target_fence).await.map_err(db_err)? != 1 { return Err(refuse()); }
                            }
                            let moves = std::sync::Arc::new(inventory::plan_relocation(original, None, &issuance)?);
                            owned::retain_relocations(live, moves.clone());
                            inventory::apply_relocation(tx, original, &target, &moves).await?;
                            for _ in 0..take { owned::member_inserted(live); }
                            for fence in &original.fences {
                                if fighters::abilities::advance(tx, fence).await.map_err(db_err)?.is_none() { return Err(refuse()); }
                            }
                            if fighters::bind(tx, record.item_id, record.revision, record.controller_ship_id, record.controller_character_id, record.control_epoch, &record.state).await.map_err(db_err)?.is_none() { return Err(refuse()); }
                        } else {
                            let Some(epoch) = record.control_epoch.checked_add(1) else { return Err(refuse()); };
                            if fighters::bind(tx, squadron, record.revision, Some(carrier.ship), Some(carrier.owner), epoch, LOADING).await.map_err(db_err)?.is_none() { return Err(refuse()); }
                        }
                    }
                    None => {
                        let target = fighters::Squadron {
                            item_id: squadron, content_namespace: namespace, content_version: version,
                            roster_generation: 1, controller_ship_id: Some(carrier.ship), controller_character_id: Some(carrier.owner),
                            control_epoch: 0, state: LOADING.into(), revision: 0,
                        };
                        if fighters::insert(tx, &target).await.map_err(db_err)? != 1 { return Err(refuse()); }
                        let issuance = fighters::members::reserve_incarnations(tx, squadron, target.roster_generation, target.revision, take).await.map_err(db_err)?.ok_or_else(refuse)?;
                        owned::retain_issuance(live, squadron, target.roster_generation, issuance.first, issuance.count);
                        inventory::initialize_pristine(tx, &target, &issuance, source_spec).await?;
                        for _ in 0..take { owned::member_inserted(live); }
                    }
                }
                let started_at = infinity_core::time::filetime_now();
                let deadline = infinity_core::time::filetime_deadline_from_seconds_saturating(started_at, delay);
                match rows.iter().find(|row| row.tube_flag == flag) {
                    Some(existing) => {
                        let Some(generation) = existing.generation.checked_add(1) else { return Err(refuse()); };
                        let row = Tube {
                            controller_ship_id: carrier.ship, tube_flag: flag, squadron_id: Some(squadron), class: class.as_str().into(),
                            task: Some("load".into()), phase: LOADING.into(), generation,
                            started_at: Some(started_at), deadline: Some(deadline), revision: existing.revision,
                        };
                        let Some(stored) = fighters::tubes::advance(tx, &row).await.map_err(db_err)? else { return Err(refuse()); };
                        let task = lifecycle::task_from_row(tx, &sde, &stored, carrier.owner, lifecycle::Task::Load).await?;
                        lifecycle::schedule(tx, &task).await?;
                        owned::retain_task(live, task);
                    }
                    None => {
                        let row = Tube {
                            controller_ship_id: carrier.ship, tube_flag: flag, squadron_id: Some(squadron), class: class.as_str().into(),
                            task: Some("load".into()), phase: LOADING.into(), generation: 1,
                            started_at: Some(started_at), deadline: Some(deadline), revision: 0,
                        };
                        fighters::tubes::insert(tx, &row).await.map_err(db_err)?;
                        let task = lifecycle::task_from_row(tx, &sde, &row, carrier.owner, lifecycle::Task::Load).await?;
                        lifecycle::schedule(tx, &task).await?;
                        owned::retain_task(live, task);
                    }
                }
                let mut notices = Outbox::default();
                let source = load_items(tx, sde.as_ref(), ItemQuery::Id(item.item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
                infinity_service::items::notify_owner_item_change(&mut notices, &source, carrier.owner, [
                    (infinity_core::consts::IX_FLAG, marshal::Value::Int(i64::from(item.flag_id))),
                    (infinity_core::consts::IX_STACK_SIZE, marshal::Value::Int(item.quantity)),
                ]);
                if squadron != item.item_id {
                    {
                        let created = infinity_service::items::load_items(tx, sde.as_ref(), ItemQuery::Id(squadron)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
                        infinity_service::items::notify_owner_item_change(&mut notices, &created, carrier.owner, [
                            (infinity_core::consts::IX_LOCATION_ID, marshal::Value::Int(item.location_id)),
                            (infinity_core::consts::IX_FLAG, marshal::Value::Int(i64::from(item.flag_id))),
                        ]);
                    }
                }
                let bound = Bound { squadron, tube_flag: flag, quantity: take };
                owned::seal(live, owned::Answer::Inventory(Some(bound)), notices)?;
                Ok(bound)
                }.await;
                result.map_err(owned::NoRetry)
            })
        },
        |bound, _outbox| async move { Ok(bound) },
    ).await.map_err(|error| error.0)?;
    Ok(bound)
}

/// Start unloading a ready tube back into the fighter bay.
///
/// The bay must already hold spare capacity for the whole squadron; the task
/// carries its own absolute deadline from the pinned package.
pub(crate) async fn unload(identity: &Identity, db: &Db, world: &World, sde: &Arc<Sde>, tube_flag: i64) -> Result<(), CallError> {
    let carrier = admission::carrier(db, sde, identity).await?;
    let owner = world.shared().ok_or_else(refuse)?;
    let answer = owner.fighters().submit(owner.clone(), carrier.ship, owned::Request::Unload { identity: *identity, flag: tube_flag })?.await;
    answer.map_err(|_| refuse())??;
    Ok(())
}

async fn unload_work(identity: &Identity, db: &Db, sde: &Arc<Sde>, tube_flag: i64, live: &Arc<owned::Live>) -> Result<(), CallError> {
    let carrier = admission::carrier(db, sde, identity).await?;
    let flag = i32::try_from(tube_flag).map_err(|_| refuse())?;
    if tube_slot(flag).ok_or_else(refuse)? >= carrier.tubes.tubes { return Err(refuse()); }
    let rows = fighters::tubes::list(db, carrier.ship).await.map_err(db_err)?;
    let row = rows.iter().find(|row| row.tube_flag == flag && row.squadron_id.is_some()).ok_or_else(refuse)?;
    if row.phase != READY { return Err(refuse()); }
    let squadron = row.squadron_id.ok_or_else(refuse)?;
    let item = load_items(db, sde, ItemQuery::Id(squadron)).await.map_err(db_err)?
        .into_iter().next().ok_or_else(refuse)?;
    if item.owner_id != carrier.owner || item.location_id != carrier.ship || item.flag_id != flag
        || item.category_id != i64::from(CATEGORY_FIGHTER) { return Err(refuse()); }

    let record = fighters::read(db, squadron).await.map_err(db_err)?.ok_or_else(refuse)?;
    let definitions = crate::lua::retained_content(&record.content_namespace, &record.content_version)?
        .fighters().ok_or_else(refuse)?.clone();
    let delay = definitions.stage_seconds[1];
    let revision = row.revision;
    let class = row.class.clone();
    db.transaction(
        |tx, _runner: &mut ()| {
            let class = class.clone();
            let sde = sde.clone();
            let item = item.clone();
            let record = record.clone();
            let definitions = definitions.clone();
            let (identity, live) = (*identity, Arc::clone(live));
            Box::pin(async move {
                let live = live.as_ref();
                let result: Result<_, CallError> = async {
                owned::capture(tx, live).await?;
                if !infinity_storage::dao::characters::ship::lock_location(tx, carrier.owner, None, carrier.ship, identity.station_id, carrier.system).await.map_err(db_err)? { return Err(refuse()); }
                let root = infinity_storage::dao::items::fighters::lock_item(tx, carrier.ship).await.map_err(db_err)?.ok_or_else(refuse)?;
                let locked = infinity_storage::dao::items::fighters::lock_item(tx, squadron).await.map_err(db_err)?.ok_or_else(refuse)?;
                if locked.owner_id != item.owner_id || locked.location_id != item.location_id || locked.flag_id != item.flag_id || locked.type_id != item.type_id || locked.quantity != item.quantity || locked.singleton != item.singleton { return Err(refuse()); }
                infinity_storage::dao::items::fighters::lock_binding(tx, squadron).await.map_err(db_err)?.ok_or_else(refuse)?;
                if fighters::read(tx, squadron).await.map_err(db_err)?.as_ref() != Some(&record) { return Err(refuse()); }
                let rows = fighters::tubes::list(tx, carrier.ship).await.map_err(db_err)?;
                let current = rows.iter().find(|row| row.tube_flag == flag).ok_or_else(refuse)?;
                if current.phase != READY || current.revision != revision || current.squadron_id != Some(squadron) { return Err(refuse()); }
                let spec = definitions.carrier.iter().find(|spec| spec.type_id == locked.type_id).ok_or_else(refuse)?;
                let roster = inventory::prepare(tx, &locked, record.clone(), spec).await?;
                let (limit, used, _locks) = crate::services::inventory::hold_storage::capacity(tx, &sde, carrier.owner, carrier.ship, FLAG_FIGHTER_BAY).await?.ok_or_else(refuse)?;
                let capacity = match limit { crate::services::inventory::holds::CapacityLimit::Finite(value) => value, crate::services::inventory::holds::CapacityLimit::Unlimited => return Err(refuse()) };
                let incoming = infinity_service::item_volume::item_volume(sde.as_ref(), item.type_id, false, item.quantity, None)?;
                if !incoming.is_finite() || incoming < 0.0 || !used.is_finite() || used + incoming > capacity { return Err(refuse()); }
                owned::retain_inventory(live, root, squadron, locked, Some(current.clone()), Some(record.clone()), Some(std::sync::Arc::new(roster)), item.quantity);
                let started_at = infinity_core::time::filetime_now();
                let deadline = infinity_core::time::filetime_deadline_from_seconds_saturating(started_at, delay);
                let Some(generation) = current.generation.checked_add(1) else { return Err(refuse()); };
                let next = Tube {
                    controller_ship_id: carrier.ship, tube_flag: flag, squadron_id: Some(squadron), class,
                    task: Some("unload".into()), phase: UNLOADING.into(), generation,
                    started_at: Some(started_at), deadline: Some(deadline), revision,
                };
                let Some(stored) = fighters::tubes::advance(tx, &next).await.map_err(db_err)? else { return Err(refuse()); };
                let task = lifecycle::task_from_row(tx, &sde, &stored, carrier.owner, lifecycle::Task::Unload).await?;
                lifecycle::schedule(tx, &task).await?;
                owned::retain_task(live, task);
                let notices = Outbox::default();
                owned::seal(live, owned::Answer::Inventory(None), notices)?;
                Ok(())
                }.await;
                result.map_err(owned::NoRetry)
            })
        },
        |(), _outbox| async move { Ok(()) },
    ).await.map_err(|error| error.0)?;
    Ok(())
}

/// Launch the selected ready tubes in one transaction.
///
/// A malformed id rejects the whole call. A legal tube is admitted with the
/// others; an illegal tube is returned as a refusal and is not changed.
pub(crate) async fn launch(identity: &Identity, db: &Db, world: &World, sde: &Arc<Sde>, tubes: &[i64]) -> Result<Vec<LaunchResult>, CallError> {
    if tubes.is_empty() || tubes.iter().any(|flag| i32::try_from(*flag).ok().and_then(tube_slot).is_none()) { return Err(refuse()); }
    let carrier = admission::carrier(db, sde, identity).await?;
    let owner = world.shared().ok_or_else(refuse)?;
    let answer = owner.fighters().submit(owner.clone(), carrier.ship, owned::Request::Launch { identity: *identity, tubes: Arc::from(tubes) })?.await.map_err(|_| refuse())??;
    match answer { owned::Answer::Launched(bounds) => Ok(tubes.iter().map(|tube| LaunchResult { tube: *tube, bound: bounds.iter().copied().find(|bound| i64::from(bound.tube_flag) == *tube) }).collect()), _ => Err(refuse()) }
}
/// A reserved hull lane for the real Landing start. Awaiting it reports an
/// actual business failure to the log instead of discarding it.
pub(crate) struct LandingReservation(tokio::sync::oneshot::Receiver<Result<owned::Answer, CallError>>);

impl LandingReservation {
    pub(crate) async fn wait(self) {
        match self.0.await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => tracing::warn!(target: "infinity_server::services::fighters", ?error, "fighter landing start failed"),
            Err(_) => tracing::warn!(target: "infinity_server::services::fighters", "fighter landing start waiter dropped"),
        }
    }
}

/// Synchronously reserve the existing hull lane for a real Landing start. The
/// caller removes its navigation intent only after this succeeds, so a busy
/// lane keeps the intent for the existing tick to retry.
pub(crate) fn reserve_landing(identity: &Identity, world: &World, fighter: i64, tube: i64) -> Result<LandingReservation, CallError> {
    let hull = identity.ship_id.filter(|hull| *hull > 0).ok_or_else(refuse)?;
    let owner = world.shared().ok_or_else(refuse)?;
    let receiver = owner.fighters().submit(owner.clone(), hull, owned::Request::BeginLanding { identity: *identity, fighter, tube })?;
    Ok(LandingReservation(receiver))
}

/// What one requested tube's recall did in this call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecallOutcome { Landing, Warping, Approaching, Refused }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RecallResult { pub tube: i64, pub squadron: Option<i64>, pub outcome: RecallOutcome }

/// Authenticated carrier recall core. It validates the selected hull, the
/// requested in-space tubes and their retained package, deduplicates execution
/// and returns one result per original input. A fighter already in scoop range
/// starts the real Landing; otherwise the request is one legal shared warp from
/// the fighter's own resident operands.
pub(crate) async fn recall(identity: &Identity, db: &Db, world: &World, sde: &Arc<Sde>, requests: &[(i64, i64)]) -> Result<Vec<RecallResult>, CallError> {
    if requests.is_empty() || requests.iter().any(|(flag, fighter)| *fighter <= 0 || i32::try_from(*flag).ok().and_then(tube_slot).is_none()) { return Err(refuse()); }
    let carrier = admission::carrier(db, sde, identity).await?;
    let mut requested: Vec<(i32, i64)> = requests.iter().map(|(flag, fighter)| Ok((i32::try_from(*flag).map_err(|_| refuse())?, *fighter))).collect::<Result<_, CallError>>()?;
    requested.sort_unstable();
    requested.dedup();
    let rows = fighters::tubes::list(db, carrier.ship).await.map_err(db_err)?;
    let mut outcomes: HashMap<(i32, i64), (Option<i64>, RecallOutcome)> = HashMap::new();
    for (flag, expected) in requested {
        let Some(row) = rows.iter().find(|row| row.tube_flag == flag) else { outcomes.insert((flag, expected), (None, RecallOutcome::Refused)); continue; };
        let Some(squadron) = row.squadron_id.filter(|_| row.phase == INSPACE) else { outcomes.insert((flag, expected), (row.squadron_id, RecallOutcome::Refused)); continue; };
        if squadron != expected { outcomes.insert((flag, expected), (Some(squadron), RecallOutcome::Refused)); continue; }
        let item = load_items(db, sde, ItemQuery::Id(squadron)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
        if item.owner_id != carrier.owner || item.location_id != carrier.system || item.flag_id != 0 || !item.singleton
            || item.category_id != i64::from(CATEGORY_FIGHTER) || item.quantity <= 0 {
            outcomes.insert((flag, expected), (Some(squadron), RecallOutcome::Refused)); continue;
        }
        let record = fighters::read(db, squadron).await.map_err(db_err)?.ok_or_else(refuse)?;
        if record.controller_ship_id != Some(carrier.ship) || record.controller_character_id != Some(identity.char_id) {
            outcomes.insert((flag, expected), (Some(squadron), RecallOutcome::Refused)); continue;
        }
        crate::lua::retained_content(&record.content_namespace, &record.content_version)?;
        let (parent, system) = (carrier.ship, carrier.system);
        let identity_copy = *identity;
        let step = world.with(system, move |s| s.start_recall(&identity_copy, parent, expected, i64::from(flag))).await;
        let outcome = match step {
            Some(crate::space::fighters::movement::RecallStart::Landing) => RecallOutcome::Landing,
            Some(crate::space::fighters::movement::RecallStart::Warping) => RecallOutcome::Warping,
            Some(crate::space::fighters::movement::RecallStart::Approaching) => RecallOutcome::Approaching,
            _ => RecallOutcome::Refused,
        };
        outcomes.insert((flag, expected), (Some(squadron), outcome));
    }
    Ok(requests.iter().map(|(flag, expected)| {
        let key = i32::try_from(*flag).ok().map(|flag| (flag, *expected));
        let (squadron, outcome) = key.and_then(|key| outcomes.get(&key).copied()).unwrap_or((None, RecallOutcome::Refused));
        RecallResult { tube: *flag, squadron, outcome }
    }).collect())
}

async fn launch_work(identity: &Identity, db: &Db, world: &World, tubes: &[i64], live: &Arc<owned::Live>) -> Result<Arc<Vec<Bound>>, CallError> {
    let carrier = admission::carrier(db, world.sde(), identity).await?;
    let mut requested: Vec<i32> = tubes.iter().map(|flag| i32::try_from(*flag).map_err(|_| refuse())).collect::<Result<_, _>>()?;
    requested.sort_unstable();
    requested.dedup();
    let position = world.with(carrier.system, { let (ship, owner) = (carrier.ship, carrier.owner); move |system| system.ball(ship).filter(|ball| ball.char_id == Some(owner) && ball.mode != crate::space::MODE_WARP && ball.cloak == 0).map(|ball| ball.position_at(system.now_ms())) }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("system actor stopped")))?.filter(|position| position.iter().all(|value| value.is_finite())).ok_or_else(refuse)?;
    let mut fit = Some(carrier.fit);
    let bounds = db.transaction(|tx, _runner: &mut ()| {
        let (sde, requested) = (world.sde().clone(), requested.clone());
        let (identity, live, fit) = (*identity, Arc::clone(live), fit.take());
        Box::pin(async move {
            let live = live.as_ref();
            let result: Result<_, CallError> = async {
                owned::capture(tx, live).await?;
                if !infinity_storage::dao::characters::ship::lock_location(tx, carrier.owner, None, carrier.ship, identity.station_id, carrier.system).await.map_err(db_err)? { return Err(refuse()); }
                let root = infinity_storage::dao::items::fighters::lock_item(tx, carrier.ship).await.map_err(db_err)?.filter(|root| root.location_id == carrier.system && root.flag_id == 0 && root.singleton && root.quantity == 1).ok_or_else(refuse)?;
                let rows = fighters::tubes::list(tx, carrier.ship).await.map_err(db_err)?;
                let mut legal: Vec<_> = requested.iter().filter_map(|flag| rows.iter().find(|row| row.tube_flag == *flag && row.phase == READY && row.task.is_none() && row.squadron_id.is_some()).cloned()).collect();
                legal.sort_by_key(|row| row.squadron_id);
                let mut items = Vec::new();
                for row in &legal { items.push(infinity_storage::dao::items::fighters::lock_item(tx, row.squadron_id.ok_or_else(refuse)?).await.map_err(db_err)?.ok_or_else(refuse)?); }
                let bindings = infinity_storage::dao::items::fighters::lock_bindings(tx, &legal.iter().filter_map(|row| row.squadron_id).collect::<Vec<_>>(), None).await.map_err(db_err)?;
                let mut accepted = Vec::new();
                for (row, item) in legal.iter().zip(&items) {
                    let squadron = row.squadron_id.ok_or_else(refuse)?;
                    let record = fighters::read(tx, squadron).await.map_err(db_err)?.ok_or_else(refuse)?;
                    let definitions = crate::lua::retained_content(&record.content_namespace, &record.content_version)?.fighters().ok_or_else(refuse)?.clone();
                    let loaded = load_items(tx, &sde, ItemQuery::Id(squadron)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
                    let class = class_of(sde.as_ref(), item.type_id);
                    let ready = class.is_some() && item.owner_id == carrier.owner && item.location_id == carrier.ship && item.flag_id == row.tube_flag && item.singleton && item.quantity > 0 && loaded.quantity == item.quantity && record.state == READY && record.controller_ship_id == Some(carrier.ship) && record.controller_character_id == Some(carrier.owner) && bindings.iter().any(|(id, binding)| *id == squadron && binding.as_ref().is_some_and(|binding| binding.tube_flag == Some(row.tube_flag)));
                    let Some(spec) = definitions.carrier.iter().find(|spec| spec.type_id == item.type_id).filter(|_| ready).cloned() else { continue; };
                    let roster = inventory::prepare(tx, item, record.clone(), &spec).await?;
                    accepted.push((row.clone(), item.clone(), record, definitions, spec, roster));
                }
                for class in crate::services::fit::fighters::FighterClass::ALL {
                    let count = rows.iter().filter(|row| phase_is_loaded(&row.phase) && row.class == class.as_str()).count();
                    if count > carrier.tubes.slots(class) { return Err(refuse()); }
                }
                let mut fit = fit.ok_or_else(refuse)?;
                let mut admitted = Vec::new(); let mut tasks = Vec::new(); let mut bounds = Vec::new();
                for (row, item, record, definitions, _, _) in &accepted {
                    fit.dogma.include_drone(record.item_id, item.type_id, Vec::new());
                    if let Err(error) = crate::services::effects::fitting::required_skills(&fit.dogma, &sde, infinity_dogma::Key::Drone(record.item_id), item.type_id, false) {
                        if matches!(error, CallError::User { .. }) { continue; }
                        return Err(error);
                    }
                    let squadron = record.item_id;
                    let started_at = infinity_core::time::filetime_now();
                    let next = Tube { controller_ship_id: carrier.ship, tube_flag: row.tube_flag, squadron_id: Some(squadron), class: row.class.clone(), task: Some("launch".into()), phase: LAUNCHING.into(), generation: row.generation.checked_add(1).ok_or_else(refuse)?, started_at: Some(started_at), deadline: Some(infinity_core::time::filetime_deadline_from_seconds_saturating(started_at, definitions.stage_seconds[2])), revision: row.revision };
                    let stored = fighters::tubes::advance(tx, &next).await.map_err(db_err)?.ok_or_else(refuse)?;
                    if fighters::bind(tx, squadron, record.revision, Some(carrier.ship), Some(carrier.owner), record.control_epoch, LAUNCHING).await.map_err(db_err)?.is_none() { return Err(refuse()); }
                    let task = lifecycle::task_from_row(tx, &sde, &stored, carrier.owner, lifecycle::Task::Launch).await?;
                    lifecycle::schedule(tx, &task).await?;
                    admitted.push(squadron); tasks.push(task); bounds.push(Bound { squadron, tube_flag: row.tube_flag, quantity: item.quantity });
                }
                let bounds = Arc::new(bounds);
                owned::retain_launch(live, root, carrier.system, admitted, tasks, position);
                owned::seal(live, owned::Answer::Launched(bounds.clone()), Outbox::default())?;
                Ok(bounds)
            }.await;
            result.map_err(owned::NoRetry)
        })
    }, |bounds, _| async move { Ok(bounds) }).await.map_err(|error| error.0)?;
    Ok(bounds)
}


#[cfg(all(test, feature = "tests-services"))]
pub(in crate::services) mod tests;
