//! Hostile ship area projectors on the positional superweapon lifecycle.
//! `positionalControl.py` selects a fixed projected sphere; `OnSpecialFX`
//! targets a transient effect beacon. SDE supplies fitted range, warning,
//! duration, fuel and effect operands. Pulses use the shared projection, ECM,
//! capacitor, Crimewatch and interdiction authorities; no recurring SQL.
//! Standup projectors and automatic fuel cycling are deliberately excluded.
use std::sync::Arc;
use infinity_core::{consts::{dogma::*, CATEGORY_SHIP, CATEGORY_ENTITY, CATEGORY_DRONE, CATEGORY_FIGHTER}, messages, vector::V3};
use crate::services::{fit::{Fit}}; use infinity_service::call::{notify_error, CallError};
use infinity_dogma::Key;
use crate::space::{System, Ball, MODE_WARP, special_fx, FxModule};
use crate::space::system::super_weapons::FiringSpec;
use crate::space::combat_facts::CombatSource;
use super::super::{behaviors::Activation, parameters::{EcmInputs, SuperWeaponAim}, registry::{self, EffectAttribute}, projection::{Projection, ProjectionSource}};

/// Actor sampling cadence for the persistent sphere (one destiny second).
/// Instant neutralization fires once, not once per sampling tick.
pub(crate) const PULSE_MS: f64 = 1_000.0;

struct Projected {
    effect: registry::Effect,
    values: Vec<(i32, f64)>,
    charge_values: Vec<(i32, f64)>,
    resistance: Option<i32>,
}
pub(crate) struct Payload {
    pub(crate) radius: f64,
    pub(crate) duration_ms: f64,
    projections: Vec<Projected>,
    ecm: Option<EcmInputs>,
    neut_amount: f64,
    signature_radius: f64,
    resistance: i32,
}

pub(super) fn is_effect(effect: i64) -> bool {
    i32::try_from(effect).ok().is_some_and(|id| hostile_area::EFFECTS.contains(&id))
}

pub(super) fn validate(fit: &infinity_dogma::Evaluator, activation: &Activation) -> Result<(), CallError> {
    let key = Key::Module(activation.module.id);
    let admitted = fit.sde().types.get(activation.module.type_id).is_some_and(|ty|
        ty.published == Some(true) && ty.group_id == Some(hostile_area::GROUP_PROJECTOR))
        && fit.value(key, hostile_area::ATTR_IS_POINT_TARGETED) > 0.0
        && matches!(activation.aim, Some(SuperWeaponAim::Point { .. }));
    if !admitted { return Err(notify_error(messages::super_weapon::INVALID_REQUEST)); }
    Ok(())
}

pub(super) fn capture(fit: &Fit, module: i64, effect: i32) -> Result<Arc<Payload>, CallError> {
    let key = Key::Module(module);
    let duration_ms = fit.dogma.value(key, ATTR_DOOMSDAY_AOE_DURATION).max(0.0);
    let canonical: &[i32] = match effect {
        EFFECT_EXCLUDED_6476 => &[EFFECT_REMOTE_WEBIFIER_FALLOFF],
        EFFECT_EXCLUDED_6481 => &[EFFECT_REMOTE_SENSOR_DAMP_FALLOFF],
        EFFECT_EXCLUDED_6478 => &[EFFECT_REMOTE_TARGET_PAINT_FALLOFF],
        EFFECT_EXCLUDED_6479 => &[EFFECT_TRACKING_DISRUPTOR, EFFECT_GUIDANCE_DISRUPTOR],
        _ => &[],
    };
    let mut projections = Vec::with_capacity(canonical.len());
    for &id in canonical {
        let effect = registry::resolve(fit.dogma.sde(), id)
            .ok_or_else(|| CallError::Internal(anyhow::anyhow!("projector requires shared effect {id}")))?;
        let (mut values, mut charge_values) = (Vec::new(), Vec::new());
        super::super::projected::snapshot(&fit.dogma, key, &effect, None, &mut values, &mut charge_values);
        let resistance = effect.attribute(EffectAttribute::Resistance);
        projections.push(Projected { effect,
            values: values.into_iter().map(|(attr, value, _)| (attr, value)).collect(),
            charge_values: charge_values.into_iter().map(|(attr, value, _)| (attr, value)).collect(), resistance });
    }
    let ecm = if effect == EFFECT_EXCLUDED_6513 {
        let definition = registry::resolve(fit.dogma.sde(), EFFECT_REMOTE_ECM_FALLOFF)
            .ok_or_else(|| CallError::Internal(anyhow::anyhow!("projector requires shared ECM effect")))?;
        Some(super::super::parameters::capture_ecm(fit, key, &definition, duration_ms))
    } else { None };
    let resistance = fit.dogma.sde().dogma.effect(effect).and_then(|row| row.resistance_attribute_id)
        .map_or_else(|| fit.dogma.value(key, ATTR_REMOTE_RESISTANCE_ID) as i32, |id| id);
    Ok(Arc::new(Payload { radius: fit.dogma.value(key, ATTR_DOOMSDAY_AOE_RANGE), duration_ms, projections, ecm,
        neut_amount: fit.dogma.value(key, ATTR_ENERGY_NEUTRALIZER_AMOUNT),
        signature_radius: fit.dogma.value(key, ATTR_DOOMSDAY_AOE_SIGNATURE_RADIUS), resistance }))
}

/// Use the same beacon acquisition and shared special-FX envelope as lances;
/// the SDE effect GUID, not a fabricated racial beam, owns the area visual.
#[allow(clippy::too_many_arguments)]
pub(super) fn visual(s: &mut System, source: &Ball, module: i64, weapon: i32, effect: i32,
    destination: V3, warning_ms: f64, duration_ms: f64) {
    let guid = s.sde().and_then(|sde| sde.dogma.effect(effect))
        .and_then(|row| row.guid.as_deref()).and_then(|guid| guid.split(',').next()).map(str::to_owned);
    let Some(beacon) = crate::space::system::super_weapons::disruptive::beacon(s, module, source, destination,
        (warning_ms + duration_ms + PULSE_MS) as i64) else { return };
    let ship = source.id;
    if let Some(guid) = guid.filter(|guid| !guid.is_empty()) {
        s.publish_destiny(beacon, move |stamp| vec![special_fx(stamp, ship,
            Some(FxModule::Item { item: Some(module), type_id: weapon }), Some(beacon), None,
            &guid, true, 1, 1, marshal::Value::Float(warning_ms + duration_ms), 0, None, 0, marshal::Value::None)]);
    }
}

fn eligible(s: &System, target: i64) -> bool {
    s.ball(target).is_some_and(|ball| ball.cloak == 0 && ball.mode != MODE_WARP
        && s.sde().and_then(|sde| sde.types.get(ball.type_id)).is_some_and(|ty|
            matches!(ty.category_id, Some(CATEGORY_SHIP | CATEGORY_ENTITY | CATEGORY_DRONE | CATEGORY_FIGHTER))))
        && !s.recloning_protected(target, infinity_core::time::filetime_now())
        && !s.is_damage_immune(target)
}

/// Prepare the entire selected offense batch before any payload. The shared
/// admission finishes this source attempt without inventing zero-damage hits.
pub(crate) fn pulse(s: &mut System, spec: &FiringSpec, payload: &Payload,
    facts: CombatSource, until_ms: i64,
    mut victims: Vec<(i64, Option<i64>, Option<u64>, bool, Option<(i64, f64)>)>,
    affected: &mut Vec<(i64, u64)>, field_started: &mut bool) {
    if !spec.single && s.now_ms() >= until_ms {
        for (target, membership) in affected.drain(..) { withdraw(s, spec, payload, target, membership); }
        s.finish_combat_attempt(&facts);
        return;
    }
    let Some(world) = s.combat_world() else { s.finish_combat_attempt(&facts); return };
    let sde = world.sde().clone();
    if s.observe_combat_utc().is_err() { s.finish_combat_attempt(&facts); return; }
    victims.retain(|entry| eligible(s, entry.0));
    victims.sort_unstable_by_key(|entry| entry.0);
    for &(target, _, _, illegal, _) in &victims {
        if affected.binary_search_by_key(&target, |entry| entry.0).ok()
            .is_some_and(|index| Some(affected[index].1) == s.combat_membership_generation(target)) { continue; }
        let Some(incarnation) = s.combat_entity(target).map(|entity| entity.incarnation) else { continue };
        if super::super::weapons::reserve_area_offense(s, &facts, target, incarnation, illegal).is_err() {
            for receipt in s.retained_crimes(&facts) {
                receipt.cancel_owned();
                super::super::weapons::release_offense(s, &facts, Some(receipt.key()));
            }
            s.finish_combat_attempt(&facts);
            return;
        }
    }
    let admitted = matches!(s.admit_area_source(facts, &mut [], s.combat_observed_time(), |_| true), Ok(true));
    for receipt in s.retained_crimes(&facts) {
        if admitted { receipt.accept_owned(); }
        else { receipt.cancel_owned(); super::super::weapons::release_offense(s, &facts, Some(receipt.key())); }
    }
    if !admitted { s.finish_combat_attempt(&facts); return; }
    affected.retain(|&(target, membership)| {
        let current = victims.binary_search_by_key(&target, |entry| entry.0).ok()
            .is_some_and(|index| victims[index].2 == Some(membership));
        if !current { withdraw(s, spec, payload, target, membership); }
        current
    });
    if spec.effect == i64::from(EFFECT_EXCLUDED_6482) && !*field_started && s.now_ms() < until_ms {
        *field_started = s.begin_interdiction(spec.master, spec.master, spec.generation.clone(), payload.radius);
    }
    for (target, _, membership, _, _) in victims {
        let Some(membership) = membership else { continue };
        let index = match affected.binary_search_by_key(&target, |entry| entry.0) {
            Ok(_) => continue,
            Err(index) => index,
        };
        if spec.effect == i64::from(EFFECT_EXCLUDED_6477) {
            let guard = crate::services::combat::groups_health::NpcCapacitorGuard::SuperWeapon {
                source: spec.ship, character: spec.character, module: spec.master, generation: spec.generation.clone() };
            let _ = crate::services::combat::groups_health::drain_target_in_actor(s, &sde, target,
                payload.neut_amount, payload.signature_radius, payload.resistance, &guard);
        } else if s.now_ms() < until_ms {
            if let Some(inputs) = &payload.ecm {
                super::super::ecm::apply_area_in_actor(s, &sde, spec.ship, spec.master, target, inputs,
                    (until_ms - s.now_ms()) as f64);
            }
            for projected in &payload.projections {
                s.upsert_projection(target, Projection { source_ship: spec.ship,
                    source: ProjectionSource::Area { module: spec.master, target, effect: projected.effect.id as i32 }, source_type: spec.weapon_type,
                    effect_id: projected.effect.id as i32, kind: projected.effect.kind, until_ms,
                    values: projected.values.clone(), charge_values: projected.charge_values.clone(),
                    charge_type: None, resistance_attribute: projected.resistance, scramble: None });
            }
            affected.insert(index, (target, membership));
        }
    }
}

/// A sampled area exit or source retirement removes only this emitter's
/// exact receiver. A replaced target body never inherits its predecessor's
/// cleanup, and another module's ECM or projections remain effective.
pub(crate) fn withdraw(s: &mut System, spec: &FiringSpec, payload: &Payload, target: i64, membership: u64) {
    if s.combat_membership_generation(target) != Some(membership) { return; }
    for projected in &payload.projections {
        s.remove_projection(ProjectionSource::Area { module: spec.master, target, effect: projected.effect.id as i32 });
    }
    if payload.ecm.is_some() {
        crate::services::combat::jamming::remove(s, spec.ship, spec.master, target);
    }
}

#[cfg(all(test, feature = "tests-effects"))]
mod tests;
