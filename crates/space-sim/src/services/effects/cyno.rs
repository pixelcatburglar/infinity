//! Ship-sourced ordinary, covert and industrial cynosural fields.
//! Mirrors client fleetSvc.py module beacon events and dogma cynosuralGeneration.
//! Effective module values and field geometry come from the resident fit and SDE.
//! The existing Running activation owns the field; its terminal removes scene
//! and discovery state. Nothing here persists fleet IDs or implements travel.
//! Incursion and sovereignty jammer suppression are not integrated.

use std::future::Future;
use super::{behaviors::Activation, lifecycle::{Cycle, Module, source_subject_current},
    parameters::{ActiveCycleInputs, MasterPacket}};
use crate::{services::{combat::{self, ActiveCycle, Ctx}, fleets::module_beacons},
    space::{Ball, System, WarpState, MODE_STOP, MODE_WARP}};
use infinity_core::{consts::dogma::{EFFECT_CYNO_GENERATION, jump_drive::ATTR_SPAWN_RADIUS}, messages};
use infinity_dogma::Key;
use infinity_service::call::{notify_error, user_error, CallError};
use marshal::Value;
use std::sync::{Arc, atomic::{AtomicBool, AtomicI64, Ordering}};

/// SDE published ship cynosural generator and corresponding field type IDs.
const GENERATORS: [(i32, i32); 3] = [(21096, 21094), (28646, 28650), (52694, 52696)];
/// SDE dogma maxVelocityLimited, maxVelocityActivationLimit and isCovert attributes.
const ATTR_VELOCITY_LIMITED: i32 = 1333;
const ATTR_ACTIVATION_VELOCITY: i32 = 1334;
const ATTR_IS_COVERT: i32 = 1252;
/// Server transient field identity range, after recovery group/member IDs.
const FIELD_ID_START: i64 = 10_050_000_000_000;
/// Server allocation policy: last process-local ship field ID.
const FIELD_ID_END: i64 = 10_099_999_999_999;
static NEXT_FIELD: AtomicI64 = AtomicI64::new(FIELD_ID_START);

#[derive(Clone, Copy)]
pub(crate) struct Inputs {
    pub(super) cycle: ActiveCycleInputs,
    field_type: i32,
    field_radius: f32,
    field_mass: f64,
    spawn_radius: f64,
    velocity_limit: Option<f64>,
    covert: bool,
}

/// Physical identity retained only by the existing Running generation.
#[derive(Clone)]
pub(crate) struct Field {
    id: i64,
    fleet: Option<i64>,
    world: std::sync::Weak<crate::space::World>,
}

impl Field {
    pub(super) fn id(&self) -> i64 { self.id }
}

pub(super) fn effect(id: i64) -> bool { id == i64::from(EFFECT_CYNO_GENERATION) }

pub(super) fn capture(fit: &infinity_dogma::Evaluator, module: &Module) -> Result<Inputs, CallError> {
    let field_type = GENERATORS.iter().find_map(|&(generator, field)| (generator == module.type_id).then_some(field))
        .ok_or_else(|| notify_error(messages::effects::CYNO_UNAVAILABLE))?;
    let data = fit.sde().types.get(field_type).ok_or_else(|| notify_error(messages::effects::CYNO_UNAVAILABLE))?;
    let (Some(radius), Some(mass)) = (data.radius, data.mass) else {
        return Err(CallError::Internal(anyhow::anyhow!("cynosural field has no SDE geometry")));
    };
    if !radius.is_finite() || radius <= 0.0 || radius > f64::from(f32::MAX) || !mass.is_finite() || mass < 0.0 {
        return Err(CallError::Internal(anyhow::anyhow!("invalid cynosural field SDE geometry")));
    }
    let key = Key::Module(module.id);
    let spawn_radius = fit.value(key, ATTR_SPAWN_RADIUS);
    let velocity_limit = (fit.value(key, ATTR_VELOCITY_LIMITED) > 0.0).then(|| fit.value(key, ATTR_ACTIVATION_VELOCITY));
    if !spawn_radius.is_finite() || spawn_radius < 0.0
        || velocity_limit.is_some_and(|limit| !limit.is_finite() || limit < 0.0) {
        return Err(CallError::Internal(anyhow::anyhow!("invalid fitted cynosural geometry or activation limit")));
    }
    Ok(Inputs { cycle: super::active_cycle::capture(fit, module.id), field_type,
        field_radius: radius as f32, field_mass: mass, spawn_radius,
        velocity_limit, covert: fit.value(key, ATTR_IS_COVERT) > 0.0 })
}

fn source_ready(system: &System, ship: i64, owner: i64, inputs: Inputs) -> Result<(), CallError> {
    let source = system.ball(ship).filter(|source| source.char_id == Some(owner)
        && source.mode != MODE_WARP && source.cloak == 0)
        .ok_or_else(|| notify_error(messages::effects::CYNO_UNAVAILABLE))?;
    let velocity = source.state_at(system.now_ms()).1;
    if inputs.velocity_limit.is_some_and(|limit| crate::space::dot(velocity, velocity).sqrt() > limit) {
        return Err(notify_error(messages::effects::CYNO_TOO_FAST));
    }
    if !inputs.covert && system.cyno_suppressed(ship) {
        return Err(notify_error(messages::effects::CYNO_UNAVAILABLE));
    }
    Ok(())
}

pub(super) fn validate(cx: &Ctx, fit: &infinity_dogma::Evaluator, activation: &Activation) -> impl Future<Output = Result<(), CallError>> + Send + use<> {
    let inputs = capture(fit, &activation.module);
    let module_type = activation.module.type_id;
    let cx = cx.clone();
    async move {
        let inputs = inputs?;
        let sde = cx.world.sde();
        if !sde.types.get(module_type).is_some_and(|row| row.published == Some(true)) {
            return Err(notify_error(messages::effects::CYNO_UNAVAILABLE));
        }
        if infinity_service::security::highsec_system(sde, cx.system_id) {
            return Err(user_error(messages::MSG_CANT_IN_HIGH_SEC_SPACE, vec![]));
        }
        let (ship, owner) = (cx.ship_id, cx.char_id);
        cx.world.with(cx.system_id, move |s| source_ready(s, ship, owner, inputs)).await
            .ok_or_else(|| notify_error(messages::effects::CYNO_UNAVAILABLE))?
    }
}

/// Acceptance retains the admitted source incarnation. Speed was checked
/// before payment, not re-admitted after fuel has already been consumed.
pub(super) fn ready(system: &mut System, cycle: &Cycle) -> Result<(), CallError> {
    if !cycle.source_membership.is_some_and(|membership| source_subject_current(system,
        cycle.cx.ship_id, cycle.cx.char_id, membership, &cycle.modules[0], cycle.presented_effect, &cycle.stop)) {
        return Err(notify_error(messages::effects::CYNO_UNAVAILABLE));
    }
    Ok(())
}

pub(super) async fn prepayment(cycle: &Cycle) -> Result<(), CallError> {
    let Some(MasterPacket::Cyno(inputs)) = cycle.inputs.frame.as_ref().map(|frame| &frame.packet) else {
        return Err(CallError::Internal(anyhow::anyhow!("cyno activation without captured inputs")));
    };
    let (ship, owner, membership, module, effect_id, generation, first, inputs) =
        (cycle.cx.ship_id, cycle.cx.char_id, cycle.source_membership, cycle.modules[0].clone(),
            cycle.presented_effect, cycle.stop.clone(), cycle.cycles == 0, *inputs);
    cycle.cx.world.with(cycle.cx.system_id, move |s| {
        if !membership.is_some_and(|membership| source_subject_current(s, ship, owner, membership, &module, effect_id, &generation)) {
            return Err(notify_error(messages::effects::CYNO_UNAVAILABLE));
        }
        if first { source_ready(s, ship, owner, inputs)?; }
        Ok(())
    }).await.ok_or_else(|| notify_error(messages::effects::CYNO_UNAVAILABLE))?
}

/// Birth runs after paid acceptance in the same actor turn; there is no
/// independent timer or registration. The running cycle remains authority.
pub(super) fn birth(system: &mut System, cycle: &Cycle) -> Option<Field> {
    let MasterPacket::Cyno(inputs) = &cycle.inputs.frame.as_ref()?.packet else { return None };
    let source = system.ball(cycle.cx.ship_id)?;
    let pos = source.position_at(system.now_ms());
    let id = NEXT_FIELD.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| {
        (id <= FIELD_ID_END).then_some(id + 1)
    }).expect("ship cynosural field identity space exhausted");
    let field = Field { id, fleet: module_beacons::eligible(cycle.cx.char_id), world: Arc::downgrade(&cycle.cx.world) };
    let ball = Ball {
        id, type_id: inputs.field_type, owner_id: cycle.cx.char_id, corp_id: source.corp_id,
        alliance_id: source.alliance_id, char_id: None, signature_radius: None,
        mode: MODE_STOP, radius: inputs.field_radius, mass: inputs.field_mass, max_vel: 0.0, agility: 1.0, speed_fraction: 0.0,
        pos, vel: [0.0; 3], old_pos: pos, old_vel: [0.0; 3], segment_acceleration: None,
        goto: pos, follow_id: 0, follow_range: 0.0, free: false, global: !inputs.covert,
        massive: false, interactive: true, warp: WarpState::default(), last_ms: 0,
        interpolation_anchor_ms: 0, effect_stamp: 0, cloak: 0, cloak_until: 0,
        health: [1.0; 3], launcher: source.id,
        slim: vec![("sourceShipID", Value::Int(source.id)),
            ("sourceCharacterID", Value::Int(cycle.cx.char_id)),
            ("sourceModuleID", Value::Int(cycle.modules[0].id)),
            ("cynosuralFieldSpawnRadius", Value::Float(inputs.spawn_radius))],
    };
    system.add_ship(ball);
    if let Some(fleet) = field.fleet {
        module_beacons::publish(&cycle.cx.world, fleet, cycle.cx.char_id, cycle.modules[0].id,
            cycle.stop.clone(), cycle.cx.system_id, id, inputs.field_type);
    }
    Some(field)
}

/// Discovery must retire even if no actor remains to apply the scene terminal.
pub(super) fn withdraw(owner: i64, module: i64, generation: &Arc<AtomicBool>, field: &Field) {
    if let (Some(fleet), Some(world)) = (field.fleet, field.world.upgrade()) {
        module_beacons::retire(&world, fleet, owner, module, generation);
    }
}

pub(super) fn retire(system: &mut System, field: Field) {
    system.remove_ball(field.id);
}

/// Docking and tethering are type-level declarations, unlike the SDE ship
/// warp/speed/cloak modifiers. Read only active cyno modules on this ship.
pub(crate) fn action_blocked(system: &System, ship: i64, attribute: i32) -> bool {
    let state = combat::state();
    system.resident_fit(ship, |fit, _| fit.dogma.fitted_modules().any(|(module, _)| {
        matches!(state.active_cycles.get(&module), Some(ActiveCycle::Running { ship: fitted, effect: id, .. })
            if *fitted == ship && effect(*id))
            && fit.dogma.module_state(module) == Some((true, true))
            && fit.dogma.value(Key::Module(module), attribute) > 0.0
    })).unwrap_or(false)
}

