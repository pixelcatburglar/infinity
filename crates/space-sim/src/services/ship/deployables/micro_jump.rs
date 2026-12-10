//! Mobile micro jump unit activation through the client's microJumpDriver component.
//! Mirrors spacecomponents/client/components/microJumpDriver.py. Profiles and the
//! signature operand come from startup SDE; the ordinary deployable lifecycle owns
//! existence and expiry. Spools, slim FILETIMEs and projections are actor-owned,
//! transient, and do not survive restart. No cooldown is invented for this component.
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use infinity_core::{consts::{deployables::MICRO_JUMP_DISTANCE_M, dogma::{ATTR_MASS, auxiliary::ATTR_SIGNATURE_RADIUS_BONUS_PERCENT, EFFECT_MICRO_JUMP_DRIVE}}, time::filetime_from_unix_ms};
use infinity_sde::space_components::remaining::Behaviour;
use infinity_service::{call::{Call, CallError, CallResult, notify_error}, identity::Identity};
use marshal::Value;
use crate::{client::Client, services::effects::{self, projection::{Projection, ProjectionSource}}, space::{self, System, World}};

/// One ship's spool, fenced by both the deployment and the ship's membership.
pub(crate) struct Spool {
    unit: i64,
    deployment: i64,
    character: i64,
    membership: u64,
    started: i64,
    stop: Arc<AtomicBool>,
}

fn refused() -> CallError {
    notify_error(infinity_core::messages::effects::MICRO_JUMP_BLOCKED)
}

/// Exact bound-ballpark component call; identity and wire shape are checked once.
pub(crate) async fn call(c: &mut Client, call: &Call<'_>) -> CallResult {
    let identity = Identity::from_session(&c.session);
    let system = identity.system_id.ok_or_else(refused)?;
    if !call.bound || c.session.int("stationid").is_some()
        || !matches!(call.bind_params, Some(Value::Int(id)) if *id == system)
        || !(matches!(call.kwargs, Value::None) || matches!(call.kwargs, Value::Dict(rows) if rows.is_empty())) {
        return Err(refused());
    }
    let [Value::Int(unit), component, method] = call.args else { return Err(refused()) };
    if *unit <= 0 || component.as_text().as_deref() != Some("microJumpDriver")
        || method.as_text().as_deref() != Some("StartMicroJumpDriveForShip") { return Err(refused()); }
    activate(&identity, &c.world, *unit).await?;
    Ok(Value::None)
}

pub(crate) async fn activate(identity: &Identity, world: &Arc<World>, unit: i64) -> Result<(), CallError> {
    let system = identity.system_id.ok_or_else(refused)?;
    let ship = identity.ship_id.ok_or_else(refused)?;
    let character = identity.char_id;
    world.with(system, move |s| start(s, character, ship, unit)).await.unwrap_or(false)
        .then_some(()).ok_or_else(refused)
}

fn profile(s: &System, unit: i64) -> Option<(f64, i64, f64)> {
    let ty = s.ball(unit)?.type_id;
    match s.sde()?.space_components.remaining(ty)?.behaviour {
        Behaviour::MicroJump { interaction_range_m, spool_ms, max_ship_mass } => Some((interaction_range_m, spool_ms, max_ship_mass)),
        _ => None,
    }
}

fn unit_live(s: &System, unit: i64, deployment: i64) -> bool {
    s.deployable(unit).is_some_and(|row| row.deployment_id == deployment
        && row.current.phase == super::PHASE_ACTIVE && !row.lifecycle_owned()
        && row.current.expires_at > filetime_from_unix_ms(s.now_ms())
        && !row.generation.load(Ordering::Relaxed))
}

fn admitted(s: &System, character: i64, ship: i64, unit: i64, membership: u64) -> bool {
    let Some(ball) = s.ball(ship) else { return false };
    s.pilot_ball(character).is_some_and(|pilot| pilot.id == ship)
        && admitted_ball(s, ball, character, unit, membership)
}

fn admitted_ball(s: &System, ball: &space::Ball, character: i64, unit: i64, membership: u64) -> bool {
    let ship = ball.id;
    let Some((range, _, max_mass)) = profile(s, unit) else { return false };
    if ball.char_id != Some(character) || s.persistent_generation(ship) != Some(membership)
        || ball.mode == space::MODE_WARP || ball.cloak != 0
        || effects::active_cycle::mode_locked(s, ship)
        || effects::active_cycle::micro_jump_running(s, ship)
        || s.combat_phase(ship) != Some(crate::space::combat::CombatPhase::Live) { return false; }
    let Some(unit_ball) = s.ball(unit) else { return false };
    let position = ball.position_at(s.now_ms());
    let Some(unit_position) = s.sample_position(unit) else { return false };
    if (space::dist(position, unit_position) - f64::from(ball.radius) - f64::from(unit_ball.radius)).max(0.0) > range { return false; }
    s.resident_fit(ship, |fit, generation| generation == membership
        && !effects::mjd::ship_blocked(&fit.dogma, infinity_dogma::Key::Ship)
        && fit.dogma.value(infinity_dogma::Key::Ship, ATTR_MASS) <= max_mass).unwrap_or(false)
}

fn source(unit: i64, ship: i64) -> ProjectionSource {
    ProjectionSource::Area { module: unit, target: ship, effect: EFFECT_MICRO_JUMP_DRIVE }
}

fn publish(s: &mut System, unit: i64) {
    let started = s.micro_jump_spools.values().filter(|spool| spool.unit == unit).map(|spool| spool.started).max();
    s.publish_slim_field(unit, "component_microJumpDriver", Some(started.map_or(Value::None, Value::Int)));
}

fn visual(s: &mut System, ship: i64, start: bool, started: i64, duration_ms: i64) {
    s.command(ship, move |ball, stamp, _| vec![space::special_fx(
        stamp, ball.id, None, None, None, "effects.MicroJumpDriveEngage", false,
        i64::from(start), i64::from(start), Value::Int(duration_ms), 0,
        Some(started), 0, Value::None,
    )]);
}

fn start(s: &mut System, character: i64, ship: i64, unit: i64) -> bool {
    if s.micro_jump_spools.contains_key(&ship) { return false; }
    let Some((_, spool_ms, _)) = profile(s, unit) else { return false };
    let Some(deployment) = s.deployable(unit).map(|row| row.deployment_id) else { return false };
    let Some(membership) = s.persistent_generation(ship) else { return false };
    // Prepare expiring incoming effects once before both admission and capture.
    if s.with_combat_fit(ship, |_, _, _| ()).is_none()
        || !unit_live(s, unit, deployment) || !admitted(s, character, ship, unit, membership) { return false; }
    let Some(type_id) = s.ball(unit).map(|ball| ball.type_id) else { return false };
    let Some(bonus) = s.sde().and_then(|sde| sde.types.attribute(type_id, ATTR_SIGNATURE_RADIUS_BONUS_PERCENT)) else { return false };
    let started = filetime_from_unix_ms(s.now_ms());
    let stop = Arc::new(AtomicBool::new(false));
    s.micro_jump_spools.insert(ship, Spool { unit, deployment, character, membership, started, stop: stop.clone() });
    s.upsert_projection(ship, Projection {
        source_ship: unit, source: source(unit, ship), source_type: type_id,
        effect_id: EFFECT_MICRO_JUMP_DRIVE, kind: effects::EffectKind::Modifiers,
        until_ms: s.now_ms().saturating_add(spool_ms),
        values: vec![(ATTR_SIGNATURE_RADIUS_BONUS_PERCENT, bonus)], charge_values: Vec::new(),
        charge_type: None, resistance_attribute: None, scramble: None,
    });
    publish(s, unit);
    visual(s, ship, true, started, spool_ms);
    s.schedule(spool_ms as u64, move |s| complete(s, ship, stop));
    true
}

fn complete(s: &mut System, ship: i64, stop: Arc<AtomicBool>) {
    let Some(spool) = s.micro_jump_spools.get(&ship).filter(|spool| Arc::ptr_eq(&spool.stop, &stop)) else { return };
    let (unit, deployment, character, membership) = (spool.unit, spool.deployment, spool.character, spool.membership);
    if s.with_combat_fit(ship, |_, _, _| ()).is_none()
        || !unit_live(s, unit, deployment) || !admitted(s, character, ship, unit, membership) {
        interrupt(s, ship);
        return;
    }
    let Some(heading) = s.heading(ship) else { interrupt(s, ship); return };
    effects::mjd::queue_jump(s, ship, space::scale(heading, MICRO_JUMP_DISTANCE_M), stop.clone(), membership,
        effects::mjd::JumpMode::Strict,
        move |ball, s| unit_live(s, unit, deployment) && admitted_ball(s, ball, character, unit, membership),
        |_| {});
    // Cleanup follows the queued relocation, never invalidating its fence early.
    s.after_commands(move |s| {
        if s.micro_jump_spools.get(&ship).is_some_and(|spool| Arc::ptr_eq(&spool.stop, &stop)) { interrupt(s, ship); }
    });
}

/// Called before either participant leaves or the deployable begins a terminal.
pub(crate) fn interrupt(s: &mut System, item: i64) {
    let ships: Vec<_> = s.micro_jump_spools.iter().filter_map(|(&ship, spool)|
        (ship == item || spool.unit == item).then_some(ship)).collect();
    for ship in ships {
        let Some(spool) = s.micro_jump_spools.remove(&ship) else { continue };
        spool.stop.store(true, Ordering::Relaxed);
        s.remove_projection(source(spool.unit, ship));
        publish(s, spool.unit);
        visual(s, ship, false, spool.started, 0);
    }
}

