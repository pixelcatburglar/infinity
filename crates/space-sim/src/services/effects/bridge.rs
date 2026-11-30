//! Paid ordinary, covert and industrial ship jump portals.
//! Mirrors cynoTravelSvc.py and fleetSvc.py. Effective module costs, heat and
//! FX use the existing actor cycle; Fleet is only a discovery/seat projection.
//! Remote destinations retain the original cyno token or deployment. There is
//! no second timer, recurring SQL, structure portal or Conduit implementation.
use super::lifecycle::{self, Cycle, activation};
use crate::{client::Client, services::{combat::{self, ActiveCycle}, fleets::bridges, ship::jump_drive::{self, Target}}, space::{System, World, MODE_WARP}};
use infinity_core::{consts::dogma::jump_drive::*, messages};
use infinity_dogma::Key;
use infinity_service::{call::{notify_error, CallError, CallResult}, identity::Identity};
use marshal::Value;
use std::sync::{Arc, Weak, atomic::{AtomicBool, Ordering}};

#[derive(Clone)]
pub(crate) struct Admission {
    destination: i64,
    distance: f64,
    target: Target,
    provider_seat: bridges::Seat,
}
impl Admission {
    pub(super) fn authorized(&self) -> bool { bridges::authorized(&self.provider_seat, None) }
}

/// Discovery retains exactly the accepted source incarnation. Passenger seats
/// are attached by Fleet lookup, never synthesized by the transit consumer.
#[derive(Clone)]
pub(crate) struct Binding {
    pub(crate) module: i64,
    pub(crate) provider: i64,
    pub(crate) ship: i64,
    pub(crate) system: i64,
    pub(crate) destination: i64,
    pub(crate) field: i64,
    pub(crate) target: Target,
    pub(crate) generation: Arc<AtomicBool>,
    pub(crate) provider_seat: bridges::Seat,
    pub(crate) passenger_seat: Option<bridges::Seat>,
    pub(crate) end_ms: i64,
    pub(super) world: Weak<World>,
}

impl Binding {
    pub(crate) fn passenger_session(&self, session: i64) -> bool {
        self.passenger_seat.as_ref().is_some_and(|seat| seat.session(session))
    }
}

pub(super) fn effect(effect: i64) -> bool { PORTALS.iter().any(|row| i64::from(row.1) == effect) }
pub(super) fn module_allowed(module_type: i32, effect: i32) -> bool {
    PORTALS.iter().any(|row| row.0 == module_type && row.1 == effect)
}
fn unavailable() -> CallError { notify_error(messages::ship::JUMP_SOURCE_UNAVAILABLE) }

/// The command supplies a typed remote target before generic activation.
/// Ordinary dogma Activate has no such admission and cannot create a bridge.
pub(crate) async fn activate(c: &mut Client, module: i64, destination: i64, target: Target) -> CallResult {
    let identity = Identity::from_session(&c.session);
    let ship = identity.ship_id.ok_or_else(unavailable)?;
    let system = identity.system_id.ok_or_else(unavailable)?;
    let provider_seat = bridges::seat(identity.char_id).ok_or_else(unavailable)?;
    let module_type = c.world.with(system, move |s| s.resident_fit(ship, |fit, _| fit.dogma.source_type(Key::Module(module)))).await.flatten().flatten().ok_or_else(unavailable)?;
    if !provider_seat.session(c.session.sid) { return Err(unavailable()); }
    let (_, effect_id, family, _) = PORTALS.iter().find(|row| row.0 == module_type).copied().ok_or_else(unavailable)?;
    if !c.sde.types.get(module_type).is_some_and(|row| row.published == Some(true)) { return Err(unavailable()); }
    let distance = jump_drive::distance(&c.sde, system, destination)?;
    let destination_target = target.clone();
    if c.world.with(destination, move |s| destination_target.resolve(s, identity.char_id).map(|row| row.0)).await.flatten() != Some(family) {
        return Err(unavailable());
    }
    let in_range = c.world.with(system, move |s| in_range(s, ship, distance)).await.unwrap_or(false);
    if !in_range { return Err(notify_error(messages::ship::JUMP_RANGE)); }
    let name = c.sde.dogma.effect(effect_id).and_then(|row| row.name.clone()).ok_or_else(unavailable)?;
    let bridge = Admission { destination, distance, target, provider_seat };
    let db = c.db.clone();
    let world = c.world.clone();
    let sde = c.sde.clone();
    let sender = c.notify_tx.clone();
    let admitted = activation::admit_activation(&identity, &db, &world, &sde, Some(system), sender,
        c.login.user_id, module, &name, None, 1, None, Some(bridge),
        |n| super::online::dispatch_notification(n, &world, &c.notify_tx, Some(identity.char_id))).await?;
    match admitted {
        activation::Admission::Complete(value) => Ok(value),
        activation::Admission::Cycle { cycle, lock } => {
            world.post(system, move |s| { let now = s.now_ms(); lifecycle::cycle_start(s, cycle, now); });
            drop(lock);
            Ok(Value::None)
        }
    }
}

fn in_range(s: &System, ship: i64, distance: f64) -> bool {
    s.resident_fit(ship, |fit, _| {
        let range = fit.dogma.value(Key::Ship, ATTR_JUMP_RANGE);
        range.is_finite() && range > 0.0 && distance <= range
    }).unwrap_or(false)
}

pub(super) fn ready(s: &mut System, cycle: &Cycle) -> Result<(), CallError> {
    let admission = cycle.inputs.bridge.as_ref().ok_or_else(unavailable)?;
    if !in_range(s, cycle.cx.ship_id, admission.distance) { return Err(notify_error(messages::ship::JUMP_RANGE)); }
    if !admission.authorized() || !cycle.source_membership.is_some_and(|membership|
        lifecycle::source_subject_current(s, cycle.cx.ship_id, cycle.cx.char_id, membership,
            &cycle.modules[0], cycle.presented_effect, &cycle.stop))
        || !s.ball(cycle.cx.ship_id).is_some_and(|ball| ball.mode != MODE_WARP && ball.cloak == 0) {
        return Err(unavailable());
    }
    Ok(())
}

pub(super) async fn prepayment(cycle: &Cycle) -> Result<(), CallError> {
    let admission = cycle.inputs.bridge.as_ref().ok_or_else(unavailable)?;
    if !admission.authorized() { return Err(unavailable()); }
    let target = admission.target.clone();
    let owner = cycle.cx.char_id;
    let family = PORTALS.iter().find(|row| row.0 == cycle.modules[0].type_id).map(|row| row.2).ok_or_else(unavailable)?;
    if cycle.cx.world.with(admission.destination, move |s| target.resolve(s, owner).map(|row| row.0)).await.flatten() != Some(family) {
        return Err(unavailable());
    }
    let (ship, owner, membership, module, effect, generation) = (cycle.cx.ship_id, cycle.cx.char_id,
        cycle.source_membership, cycle.modules[0].clone(), cycle.presented_effect, cycle.stop.clone());
    let distance = admission.distance;
    if !cycle.cx.world.with(cycle.cx.system_id, move |s| membership.is_some_and(|membership|
        lifecycle::source_subject_current(s, ship, owner, membership, &module, effect, &generation))
        && s.ball(ship).is_some_and(|ball| ball.mode != MODE_WARP && ball.cloak == 0)
        && in_range(s, ship, distance)).await.unwrap_or(false) {
        return Err(unavailable());
    }
    Ok(())
}

pub(super) fn birth(cycle: &Cycle, start: i64) -> Result<Binding, CallError> {
    let admission = cycle.inputs.bridge.as_ref().ok_or_else(unavailable)?;
    Ok(Binding { module: cycle.modules[0].id, provider: cycle.cx.char_id, ship: cycle.cx.ship_id,
        system: cycle.cx.system_id, destination: admission.destination, field: admission.target.field(),
        target: admission.target.clone(), generation: cycle.stop.clone(), provider_seat: admission.provider_seat.clone(),
        passenger_seat: None, end_ms: lifecycle::cycle_deadline(start, cycle.duration_ms), world: Arc::downgrade(&cycle.cx.world) })
}

/// Runs after heat acceptance and the fitted active bit in the same actor turn.
pub(super) fn publish_accepted(cycle: &Cycle) {
    let st = combat::state();
    if let Some(ActiveCycle::Running { bridge: Some(binding), generation, .. }) = st.active_cycles.get(&cycle.modules[0].id) {
        if Arc::ptr_eq(generation, &cycle.stop) { bridges::publish(&cycle.cx.world, binding.clone()); }
    }
}

/// Final source-actor check. Fleet alone, Pending, stale/expired generations,
/// disconnected or replaced seats, inactive/offline modules never authorize a debit.
pub(crate) fn running(s: &System, binding: &Binding) -> bool {
    let st = combat::state();
    if binding.passenger_seat.is_none() { return false; }
    let Some(ActiveCycle::Running { owner, ship, membership, generation, bridge: Some(current), start, duration_ms, .. }) = st.active_cycles.get(&binding.module) else { return false };
    *owner == binding.provider && *ship == binding.ship && s.system_id() == binding.system
        && Arc::ptr_eq(generation, &binding.generation) && !generation.load(Ordering::Acquire)
        && current.destination == binding.destination && current.field == binding.field
        && s.now_ms() < lifecycle::cycle_deadline(*start, *duration_ms)
        && s.combat_membership_generation(*ship) == Some(*membership)
        && st.active.get(&binding.module).is_some_and(|a| a.char_id == *owner && !a.forced_inactive && Arc::ptr_eq(&a.stop, generation))
        && s.pilot_ball(*owner).is_some_and(|ball| ball.id == *ship && ball.mode != MODE_WARP && ball.cloak == 0)
        && s.resident_fit(*ship, |fit, _| fit.dogma.module_state(binding.module) == Some((true, true))).unwrap_or(false)
        && bridges::authorized(&binding.provider_seat, binding.passenger_seat.as_ref())
}
