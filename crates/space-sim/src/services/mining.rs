//! Mining: asteroid belts, ore/ice/gas sites' fields, mining lasers, strip miners, ice and
//! gas harvesters, the ship mining scanner and reprocessing at stations.
//!
//! Every asteroid belt of a system gets a field of rocks the first time a pilot enters
//! the system: ores by the system's security band, sized in the thousands of m3 each.
//! Exploration's ore, ice and gas sites get fields of their own (services/exploration).
//! Rocks are stored in game.asteroids; each World owns its system actor's committed
//! projection. Depletion and regrowth deadlines are durable and recovered on system load.
//!
//! A mining module runs through combat's activation loop (the `miningLaser` /
//! `miningClouds` effects): at the end of each cycle `extract` moves its yield
//! (miningAmount m3, with critical successes and residue waste) from the rock to
//! an accepting specialized hold, or cargo when no suitable hold exists, and tells the client
//! (OnOreMined -> notifications.oreMinedNotificationAdapter, OnItemChange).
//! Stack quantities sent on the wire project to the client display limit;
//! stored amounts stay exact.
//! Hold occupancy follows client item-aware packaged and assembled volumes.
//! A destination snapshot binds the fitted hold once; an unlimited ordinary
//! cargo still performs honest volume arithmetic against real rows.
//! Extraction range uses ship and rock positions sampled at the same system-actor time.
//! Laser extraction revalidates the online fitted module under row locks. Per-cycle
//! rounding is randomized as in `packages/mining/__init__.py`, with no fraction carry.
//! Attribute 3154 is percentage points, compared as in `mining/__init__.py:54`.
//! Completed cycles use clamp_factor=1 and server efficiency=1; partial cycles are
//! not delivered. Critical and waste consumption retain server-policy caps, which the
//! client shared formula does not specify. An owned task completes committed depletion
//! publication even if the initiating cycle is cancelled. Extraction still uses one
//! transaction per cycle: guarded stock, real stack creation, ledger, depleted-row
//! deletion and the belt deadline commit together; actor-resident ore is unsupported.
//! Each delivered extraction appends a personal fact to game.character_mining_ledger in
//! the caller's transaction, before post-commit notices. The client refreshes its
//! personal ledger normally; corporate observers are unsupported.
//! Successful laser-cycle counts are retained in the existing actor checkpoint,
//! not inferred from aggregated ledger rows. This adds no per-cycle SQL or Lua;
//! the legacy extraction transaction described above is unchanged.
//! Automatic compression samples live actor preferences with the extraction
//! facts and deposits the mapped product in that same legacy transaction.
//! Capacity uses the product volume; depletion and ledger retain the raw type.
//! Successful deliveries additionally sample one SDE-defined natural mining
//! cloud in the actor after commit. Its fitted character suppression uses the
//! shared dogma evaluator; area damage and losses use the shared combat path.
//!
//! Reprocessing (the station's bound reprocessingSvc) turns items into their
//! canonical SDE type materials per portion: the configured station yield times the
//! pilot's reprocessing multiplier, read from a character Fit loaded per request
//! (skills, implants and active boosters for ore and ice; Scrapmetal Processing for
//! everything else), capped at 100%, less the configured ISK tax.
//! Each output type is limited to one request's maximum quantity; deposits may span stacks.

pub(in crate::services) mod in_space_compression_mgr;
mod ledger;
pub(crate) mod retention;
pub(crate) mod progress;
mod cycle_fact;
mod cloud;
pub(crate) use cycle_fact::MiningCycleFact;
mod mining_scan_mgr;
mod reprocessing_svc;
pub(crate) mod rounding;
use super::fit::{Fit};
use infinity_dogma::Key;
use super::{rand01}; use infinity_service::call::{db_err, notify_error, value_id_list, Call, CallError, CallResult}; use infinity_service::values::keyval;
use crate::client::{Client};
use infinity_core::time::filetime_now;
use infinity_core::consts::{FILETIME_SECOND, FLAG_CARGO, FLAG_HANGAR, GROUP_ASTEROID_BELT, IX_LOCATION_ID, IX_STACK_SIZE};
use crate::db::Db;
use infinity_core::messages;
use crate::space::{dist, NotifyTx, World};
#[cfg(all(test, any(feature = "tests-combat", feature = "tests-effects", feature = "tests-lua", feature = "tests-runtime")))]
use infinity_core::vector::V3;
use crate::space::asteroids::{self, Field, generation::field_groups};
#[cfg(all(test, any(feature = "tests-combat", feature = "tests-effects", feature = "tests-lua", feature = "tests-runtime")))]
use crate::space::asteroids::generation::generation_inputs;
use marshal::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use tracing::{info, warn};

pub(crate) const ATTR_MINING_AMOUNT: i32 = 77;
const ATTR_WASTE_MULTIPLIER: i32 = 3153;
const ATTR_WASTE_PROBABILITY: i32 = 3154;
const ATTR_CRIT_CHANCE: i32 = 5967;
const ATTR_CRIT_BONUS: i32 = 5969;
const ATTR_PROCESSING_SKILL: i32 = 790; // reprocessingSkillType
const SKILL_SCRAPMETAL: i32 = 12196;
/// Inclusive waste check maximum from `mining/__init__.py:54`.
const WASTE_CHECK_MAX: u32 = 100;


// ---------------------------------------------------------------- fields

/// Shared test-fixture field generation. Production dungeons supply compiled
/// candidates directly to the asteroid field owner; belts retain their producer.
#[cfg(all(test, any(feature = "tests-combat", feature = "tests-effects", feature = "tests-lua", feature = "tests-runtime")))]
pub(crate) async fn grow_field(db: &Db, world: &World, system: i64, field_id: i64, center: V3, field: Field, security: f64, jspace: bool) -> Result<Vec<i64>, CallError> {
    let admission = world.admission(system).map_err(db_err)?;
    let market = infinity_economy::market::lock().await;
    admission.check().map_err(db_err)?;
    world.system_locked(system, &market).await.map_err(CallError::Internal)?;
    let actor = world.asteroid_actor(system).ok_or_else(|| CallError::Internal(anyhow::anyhow!("asteroid actor unavailable")))?;
    let inputs = Arc::new(generation_inputs(world.sde(), center, field, security, jspace));
    let now = filetime_now();
    let prepared = db.transaction::<_, _, CallError, crate::db::outbox::Outbox<()>, _, _, _>(
        |tx, _| {
            let inputs = Arc::clone(&inputs);
            Box::pin(async move { asteroids::prepare_field(tx, system, field_id, now, &inputs, false).await })
        },
        |batch, _| async move { Ok(batch) },
    ).await?;
    let ids = prepared.ids();
    if !asteroids::publish(world, system, &actor, prepared).await {
        return Err(CallError::Internal(anyhow::anyhow!("asteroid field publication failed")));
    }
    Ok(ids)
}

/// Capture the cleanup scope before the transaction, from the exact live actor.
pub(crate) async fn depletion_target(world: &World, system: i64, id: i64) -> Option<(asteroids::ActorIdentity, i64)> {
    let actor = world.asteroid_actor(system)?;
    let field = actor.rock_field(id).await?;
    Some((actor, field))
}

#[derive(Clone, Copy)]
pub(crate) struct DepletedRock {
    rock: i64,
    field: i64,
    deadline: Option<i64>,
}

/// Join extraction's transaction; deletion and the belt deadline commit with ore and ledger.
async fn deplete_in(ex: &(impl infinity_storage::Executor + ?Sized), sde: &infinity_sde::Sde, system: i64, field: i64, rock: i64) -> Result<Option<DepletedRock>, CallError> {
    let regrowth = sde.map.celestial(field).filter(|b| b.group_id == Some(GROUP_ASTEROID_BELT as i64))
        .map(|_| infinity_config::game().mining.belt_regrowth_secs.saturating_mul(FILETIME_SECOND));
    match infinity_storage::dao::asteroids::deplete_scoped(ex, system, field, rock, filetime_now(), regrowth).await.map_err(db_err)? {
        infinity_storage::dao::asteroids::Depletion::Deleted { field, deadline }
        | infinity_storage::dao::asteroids::Depletion::AlreadyDepleted { field, deadline } => Ok(Some(DepletedRock { rock, field, deadline })),
        infinity_storage::dao::asteroids::Depletion::AbsentWrongField => Ok(None),
    }
}

/// Publish a committed deletion without opening a second transaction or finding a replacement actor.
pub(crate) async fn depleted(world: &World, system: i64, actor: &asteroids::ActorIdentity, result: DepletedRock) -> Result<(), CallError> {
    let center = world.sde().map.celestial(result.field).filter(|b| b.group_id == Some(GROUP_ASTEROID_BELT as i64))
        .map(|b| [b.x.expect("belt x"), b.y.expect("belt y"), b.z.expect("belt z")]);
    if !asteroids::publish_depletion(world, system, actor, result.rock, result.field, result.deadline, center).await {
        return Err(CallError::Internal(anyhow::anyhow!("asteroid depletion publication failed")));
    }
    Ok(())
}

// ---------------------------------------------------------------- extraction


fn extraction_amounts(units: i64, waste: i64, available: i64, room: i64) -> (i64, i64) {
    let taken = units.max(0).min(available.max(0)).min(room.max(0));
    let wasted = if taken == 0 { 0 } else { waste.max(0).min(available - taken) };
    (taken, wasted)
}

/// Capture fitted values before entering an actor turn.
pub(crate) fn yield_values(fit: &infinity_dogma::Evaluator, key: Key) -> [f64; 5] {
    [fit.value(key, ATTR_MINING_AMOUNT).max(0.0), fit.value(key, ATTR_CRIT_CHANCE),
     fit.value(key, ATTR_CRIT_BONUS), fit.value(key, ATTR_WASTE_PROBABILITY), fit.value(key, ATTR_WASTE_MULTIPLIER)]
}

/// A source's fitted yield is an intent until a transaction commits it.
pub(crate) fn yield_intent(values: [f64; 5], target: i64, type_id: i32, unit_volume: f64) -> crate::space::drone::PendingMining {
    let [volume, crit_probability, crit_quantity_multiplier, waste_probability, waste_volume_multiplier] = values;
    crate::space::drone::PendingMining {
        rock: target, type_id, unit_volume,
        inputs: rounding::MiningInputs { clamp_factor: 1.0, volume, waste_volume_multiplier, waste_probability, crit_quantity_multiplier, crit_probability, efficiency: 1.0 },
        draws: rounding::MiningDraws {
            waste_check: (rand01() * f64::from(WASTE_CHECK_MAX + 1)) as u32,
            normal_round: rand01(), waste_round: rand01(), crit_check: rand01(), crit_round: rand01(),
        },
    }
}


pub(crate) struct Delivery {
    rock: i64,
    left: i64,
    removed: i64,
    full: bool,
    depletion: Option<DepletedRock>,
}

impl Delivery {
    pub(crate) fn repeat(&self) -> bool { self.left > 0 && !self.full }
}

pub(crate) enum DeliveryOutcome {
    Missing,
    Depleted(DepletedRock),
    NoYield,
    Full { flag: i32 },
    Delivered(Delivery),
}

/// The mining hold of the fitted ship as a capacity snapshot; special bays
/// capture finite limits and only ordinary cargo can be unlimited.
pub(crate) fn destination(fit: &Fit, type_id: i32) -> Result<super::inventory::hold_storage::HoldCapacity, CallError> {
    let flag = super::inventory::holds::mining_flag(fit.dogma.sde(), fit, type_id);
    super::inventory::hold_storage::HoldCapacity::capture(fit, flag)
}

/// Join the caller's transaction; all notices remain in its post-commit outbox.
pub(crate) async fn deliver(ex: &(impl infinity_storage::Executor + ?Sized), outbox: &mut crate::db::outbox::Outbox, sde: &infinity_sde::Sde, owner: i64, system: i64, source: i64, pending: &crate::space::drone::PendingMining, capacity: super::inventory::hold_storage::HoldCapacity, field: i64, room: super::inventory::hold_storage::Room, output_type: i32) -> Result<DeliveryOutcome, CallError> {
    let Some(available) = infinity_storage::dao::asteroids::lock(ex, system, pending.rock, pending.type_id).await.map_err(db_err)? else {
        return Ok(match deplete_in(ex, sde, system, field, pending.rock).await? {
            Some(result) => DeliveryOutcome::Depleted(result),
            None => DeliveryOutcome::Missing,
        });
    };
    if available <= 0 {
        return Ok(match deplete_in(ex, sde, system, field, pending.rock).await? {
            Some(result) => DeliveryOutcome::Depleted(result),
            None => DeliveryOutcome::Missing,
        });
    }
    let result = rounding::mining_result(pending.inputs, pending.unit_volume, available, pending.draws)
        .map_err(|error| CallError::Internal(anyhow::anyhow!("{error}")))?;
    let units = result.normal_quantity.saturating_add(result.critical_hit_quantity);
    if units <= 0 { return Ok(DeliveryOutcome::NoYield); }
    let t = sde.types.get(pending.type_id).ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing type {}", pending.type_id)))?;
    let room = room.units(sde, capacity.flag(), output_type, false, units)?;
    let (taken, wasted) = extraction_amounts(units, result.wasted_quantity, available, room);
    if taken <= 0 { return Ok(DeliveryOutcome::Full { flag: capacity.flag() }); }
    let removed = taken + wasted;
    if !infinity_storage::dao::asteroids::take(ex, pending.rock, available, removed).await.map_err(db_err)? {
        return Err(CallError::Internal(anyhow::anyhow!("asteroid extraction guard failed")));
    }
    let stack = infinity_storage::dao::items::transfers::deposit_stack(
        ex, capacity.ship(), capacity.flag(), output_type, owner, taken, None,
        infinity_storage::dao::items::transfers::DepositCandidate::InStatement, None,
    ).await.map_err(db_err)?;
    let receipt = super::items::enrich_deposit(sde, stack, taken)?;
    let gas = t.name.as_deref().is_some_and(|name| {
        field_groups(Field::Gas, 1.0, false).0.contains(&name)
            || field_groups(Field::Gas, 0.0, false).0.contains(&name)
            || field_groups(Field::Gas, 0.0, true).0.contains(&name)
    });
    let fact = crate::dao::mining_ledger::DeliveryFact {
        character_id: owner, ship_id: capacity.ship(), solar_system_id: system, type_id: pending.type_id,
        quantity: taken, quantity_wasted: wasted, event_time: filetime_now(),
        unit_volume_m3: t.volume.unwrap_or(1.0).max(0.01),
        resource_kind: if gas { crate::lua::events::resources::MiningResourceKind::Gas } else { crate::lua::events::resources::MiningResourceKind::Ore },
    };
    crate::dao::mining_ledger::append(ex, &fact).await.map_err(db_err)?;
    for row in receipt.rows() {
        let change = match row.old_quantity {
            Some(old) => (IX_STACK_SIZE, Value::Int(old)),
            None => (IX_LOCATION_ID, Value::Int(0)),
        };
        outbox.notify_pilot(owner, "OnItemChange", vec![infinity_service::items::item_row(&row.item), infinity_service::items::item_change_dict([change]), Value::None]);
    }
    outbox.notify_client("OnOreMined", vec![Value::dict([
        ("oreType", Value::Int(pending.type_id as i64)), ("quantity_added", Value::Int(taken)),
        ("quantity_removed", Value::Int(taken)), ("hasRewards", Value::Bool(false)),
        ("amountWasted", Value::Int(wasted)), ("amountCritBonus", Value::Int(result.critical_hit_quantity.max(0).min(taken))),
        ("itemID", Value::Int(pending.rock)), ("moduleItemID", Value::Int(source)),
    ])]);
    let left = available - removed;
    let depletion = if left == 0 {
        Some(deplete_in(ex, sde, system, field, pending.rock).await?
            .ok_or_else(|| CallError::Internal(anyhow::anyhow!("asteroid depletion scope changed")))?)
    } else { None };
    Ok(DeliveryOutcome::Delivered(Delivery { rock: pending.rock, left, removed, full: taken < units.min(available), depletion }))
}

/// Apply only committed results to the space cache and observers.
pub(crate) async fn delivered(world: &Arc<World>, system: i64, actor: &asteroids::ActorIdentity, owner: i64, delivery: &Delivery) -> Result<(), CallError> {
    let rock = delivery.rock;
    let left = delivery.left;
    let senders = world.with(system, move |s| {
        s.apply_mining_delivery(rock, left);
        s.pilots().filter_map(|ball| ball.char_id.filter(|character| *character != owner).and_then(|character| s.pilot_sender(character))).collect::<Vec<_>>()
    }).await.unwrap_or_default();
    for sender in senders {
        let _ = sender.send(("OnOreMinedByOther".into(), vec![Value::Int(delivery.rock), Value::Int(delivery.removed)]));
    }
    if let Some(result) = delivery.depletion { depleted(world, system, actor, result).await?; }
    Ok(())
}

fn tell(notify: &NotifyTx, text: &str) {
    let _ = notify.send(("OnRemoteMessage".into(), vec![Value::str(messages::MSG_CUSTOM_NOTIFY), Value::dict([("notify", Value::unicode(text))])]));
}

fn full_notice(flag: i32) -> &'static str {
    if flag == FLAG_CARGO { messages::CARGO_HOLD_FULL } else { messages::MINING_HOLD_FULL }
}

pub(crate) struct Extraction {
    pub repeat: bool,
    pub outcome: Option<crate::lua::events::ModuleCycleOutcome>,
    pub error: Option<CallError>,
}

enum ExtractionDelivery {
    InvalidSource,
    Delivery(DeliveryOutcome),
}

/// The end of a mining cycle of `module` on rock `target`: move the yield to the hold.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn extract(db: &Db, world: &Arc<World>, notify: &NotifyTx, char_id: i64, ship: i64, system: i64, inputs: crate::services::effects::parameters::MiningInputs, module: i64, module_type: i32, module_flag: i32, target: i64) -> Result<Extraction, CallError> {
    extract_with_cloud_draw(db, world, notify, char_id, ship, system, inputs, module, module_type, module_flag, target, rand::random::<f64>).await
}

/// The draw is invoked once, inside the post-commit actor turn, and nowhere
/// on refused, rolled-back or zero-yield deliveries.
#[allow(clippy::too_many_arguments)]
async fn extract_with_cloud_draw(db: &Db, world: &Arc<World>, notify: &NotifyTx, char_id: i64, ship: i64, system: i64, inputs: crate::services::effects::parameters::MiningInputs, module: i64, module_type: i32, module_flag: i32, target: i64, cloud_draw: fn() -> f64) -> Result<Extraction, CallError> {
    use crate::lua::events::ModuleCycleOutcome;
    let sde_for_actor = world.sde().clone();
    let facts = world.with(system, move |s| {
        let me = s.ball(ship)?;
        let position = s.sample_position(ship)?;
        Some((me.char_id == Some(char_id), s.rock_type(target).map(|type_id| (type_id, s.auto_compresses(ship, type_id, &sde_for_actor))), match s.ball(target) {
            None => Some(None),
            Some(it) => s.sample_position(target).map(|target_position| Some(
                dist(position, target_position) - me.radius as f64 - it.radius as f64
            )),
        }))
    }).await.flatten();
    let Some((source_valid, type_id, Some(gap))) = facts else { return Ok(Extraction { repeat: false, outcome: None, error: None }) };
    let target_lost = source_valid.then_some(ModuleCycleOutcome::TargetLost);
    let Some(gap) = gap else { return Ok(Extraction { repeat: false, outcome: target_lost, error: None }) };
    let Some((type_id, auto_compress)) = type_id else { return Ok(Extraction { repeat: false, outcome: target_lost, error: None }) };
    let output_type = if auto_compress { in_space_compression_mgr::output_type(world.sde(), type_id)? } else { type_id };
    if gap > inputs.range {
        tell(notify, messages::TARGET_OUTSIDE_MINING_RANGE);
        return Ok(Extraction { repeat: false, outcome: None, error: None });
    }
    let volume = world.sde().types.get(type_id).ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing type {type_id}")))?.volume.unwrap_or(1.0).max(0.01);
    let values = inputs.values;
    let Some((_, destination)) = inputs.destination? else {
        return Err(CallError::Internal(anyhow::anyhow!("mining cycle captured without a destination")));
    };
    let Some((asteroid_actor, field)) = depletion_target(world, system, target).await else {
        return Ok(Extraction { repeat: false, outcome: target_lost, error: None });
    };
    let cycle_fact = MiningCycleFact::reserve(world, system, char_id, ship, module).await?;
    let cloud = cloud::Cloud::prepare(world, system, ship, char_id, target, type_id).await?;
    let db = db.clone();
    let world = world.clone();
    let notify = notify.clone();
    tokio::spawn(async move {
        let result: Result<Extraction, CallError> = async {
            let _lock = infinity_economy::market::lock().await;
            let pending = yield_intent(values, target, type_id, volume);
            let sde = world.sde().clone();
            let (result, publication_error, cloud_completion) = db.transaction(
                |tx, outbox: &mut crate::db::outbox::Outbox| {
                    let pending = pending.clone();
                    let sde = sde.clone();
                    Box::pin(async move {
                        let Some(bound) = super::inventory::hold_storage::bind_hull(tx, &sde, char_id, &destination).await? else { return Ok(ExtractionDelivery::InvalidSource); };
                        if bound.item.location_id != system
                            || !infinity_service::inventory::is_fitting_flag(module_flag)
                            || !infinity_storage::dao::items::mining::lock_module(tx, char_id, ship, module, module_type, module_flag).await.map_err(db_err)? {
                            return Ok(ExtractionDelivery::InvalidSource);
                        }
                        let room = super::inventory::hold_storage::bound_room(tx, &sde, &destination, &bound).await?;
                        deliver(tx, outbox, &sde, char_id, system, module, &pending, destination, field, room, output_type).await.map(ExtractionDelivery::Delivery)
                    })
                },
                |value, outbox| {
                    cycle_fact.finish(matches!(&value, ExtractionDelivery::Delivery(DeliveryOutcome::Delivered(_))));
                    let world = world.clone();
                    let notify = notify.clone();
                    let actor = &asteroid_actor;
                    let cloud_db = db.clone();
                    async move {
                        // Publish even when notification dispatch subsequently fails.
                        let publication = match &value {
                            ExtractionDelivery::Delivery(DeliveryOutcome::Delivered(receipt)) => delivered(&world, system, actor, char_id, receipt).await,
                            ExtractionDelivery::Delivery(DeliveryOutcome::Depleted(result)) => depleted(&world, system, actor, *result).await,
                            _ => Ok(()),
                        };
                        let cloud_completion = if matches!(&value, ExtractionDelivery::Delivery(DeliveryOutcome::Delivered(_))) {
                            match cloud { Some(cloud) => cloud.start(&cloud_db, &world, cloud_draw).await, None => Ok(None) }
                        } else { Ok(None) };
                        let dispatched = crate::db::outbox::dispatch_sender((), outbox, &world, Some(&notify));
                        dispatched?;
                        Ok((value, publication.err(), cloud_completion))
                    }
                },
            ).await?;
            // Ship loss takes the economy lock itself; never await its receipt
            // while extraction still owns that lock.
            drop(_lock);
            let cloud_error = match cloud_completion {
                Ok(completion) => cloud::complete(completion).await.err(),
                Err(error) => Some(error),
            };
            let publication_error = publication_error.or(cloud_error);
            let (repeat, outcome, error) = match result {
                ExtractionDelivery::InvalidSource => (false, None, None),
                ExtractionDelivery::Delivery(DeliveryOutcome::Missing) => (false, target_lost, None),
                ExtractionDelivery::Delivery(DeliveryOutcome::Depleted(_)) => {
                    let error = publication_error;
                    (false, target_lost, error)
                }
                ExtractionDelivery::Delivery(DeliveryOutcome::NoYield) => (true, Some(ModuleCycleOutcome::Completed), None),
                ExtractionDelivery::Delivery(DeliveryOutcome::Full { flag }) => {
                    tell(&notify, full_notice(flag));
                    (false, Some(ModuleCycleOutcome::CargoFull), None)
                }
                ExtractionDelivery::Delivery(DeliveryOutcome::Delivered(result)) => {
                    let repeat = result.repeat();
                    if result.full { tell(&notify, full_notice(destination.flag())); }
                    let error = publication_error;
                    (repeat && error.is_none(), Some(ModuleCycleOutcome::Completed), error)
                }
            };
            if let Some(error) = &error { warn!(target: "infinity_server::services::mining", module, ?error, "mining extraction failed"); }
            Ok(Extraction { repeat, outcome, error })
        }.await;
        if let Err(error) = &result { warn!(target: "infinity_server::services::mining", module, ?error, "mining extraction failed"); }
        result
    }).await.map_err(|error| CallError::Internal(error.into()))?
}



pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.service {
        "inSpaceCompressionMgr" => in_space_compression_mgr::dispatch(c, call).await,
        "characterMiningLedger" => ledger::dispatch(c, call).await,
        "miningScanMgr" => mining_scan_mgr::dispatch(c, call).await,
        "reprocessingSvc" => reprocessing_svc::dispatch(c, call).await,
        _ => None,
    }
}

#[cfg(all(test, feature = "tests-economy"))] mod tests;
