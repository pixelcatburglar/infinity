//! Propulsion kinematics applied through the system's destiny command queue.
//! Client destiny updates are consumed by `eve/client/script/remote/michelle.py`.
//! Values come from the fitted ship's SDE and item attributes; changes are transient
//! and do not model native propulsion physics beyond the fitted attributes.
use std::sync::{Arc, atomic::AtomicBool};

use infinity_core::consts::{dogma::ATTR_MASS, dogma::ATTR_MAX_VELOCITY, dogma::ATTR_SIGNATURE_RADIUS};
use crate::services::{combat::{self, Ctx}};
use infinity_dogma::Key;
use crate::space::{event, Ball, System};
use marshal::Value;

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Kinematics { speed: f64, mass: f64, agility: f64, signature: f64 }

pub(crate) fn kinematics(fit: &infinity_dogma::Evaluator, key: Key) -> Kinematics {
    Kinematics { speed: fit.value(key, ATTR_MAX_VELOCITY), mass: fit.value(key, ATTR_MASS),
        agility: fit.value(key, infinity_core::consts::dogma::ATTR_AGILITY), signature: fit.value(key, ATTR_SIGNATURE_RADIUS) }
}

pub(crate) fn queue_kinematics(system: &mut System, ship: i64, values: Kinematics) {
    system.command(ship, move |b, stamp, _| apply_kinematics(b, stamp, values));
}

pub(crate) fn queue_fitting_kinematics(system: &mut System, ship: i64, generation: u64, revision: u64, values: Kinematics) {
    system.command(ship, move |b, stamp, s| {
        if s.persistent_generation(ship) != Some(generation)
            || s.combat_membership_generation(ship) != Some(generation)
            || s.combat_phase(ship) != Some(crate::space::combat::CombatPhase::Live)
            || s.projection_revision(ship) != revision {
            return Vec::new();
        }
        apply_kinematics(b, stamp, values)
    });
}

fn apply_kinematics(b: &mut Ball, stamp: i64, values: Kinematics) -> Vec<Value> {
    let mut events = propulsion_transition(b, stamp, values.speed, values.mass, values.signature);
    if b.set_ball_agility(values.agility) {
        events.push(event(stamp, "SetBallAgility", vec![Value::Int(b.id), Value::Float(values.agility)]));
    }
    events
}

/// Restore the ship's current fitted kinematics for everyone's destiny once
/// the activation retired; also releases its activation-generation record.
pub(super) async fn stop_propulsion(cx: &Ctx, master: i64, generation: Arc<AtomicBool>) {
    let ship = cx.ship_id;
    cx.world.post(cx.system_id, move |s| {
        let mut st = combat::state();
        if !st.activation_generation.get(&master).is_some_and(|current| Arc::ptr_eq(current, &generation))
            || st.active.contains_key(&master) { return; }
        // The resident fit supplies kinematics and its projection snapshot in
        // the same actor turn; a projection write since the record's snapshot
        // rebuilds the record instead of queuing stale motion.
        let fitted = s.with_combat_fit(ship, |fit, _key, _stamp|
            fit.projection_revision().map(|revision| (revision, kinematics(&fit.dogma, Key::Ship))));
        let Some(Some((revision, values))) = fitted else { return };
        if s.projection_revision(ship) == revision {
            s.queue_projection_kinematics(ship, revision, values);
        } else {
            s.refresh_projection_target(ship);
        }
        st.activation_generation.remove(&master);
    });
}

fn propulsion_transition(b: &mut Ball, stamp: i64, speed: f64, mass: f64, signature: f64) -> Vec<Value> {
    let speed_accepted = b.set_max_speed(speed);
    let mass_accepted = b.set_ball_mass(mass);
    b.signature_radius = Some(signature);
    let mut events = Vec::new();
    if speed_accepted {
        events.push(event(stamp, "SetMaxSpeed", vec![Value::Int(b.id), Value::Float(speed)]));
    }
    if mass_accepted {
        events.push(event(stamp, "SetBallMass", vec![Value::Int(b.id), Value::Float(mass)]));
    }
    events
}

#[cfg(all(test, feature = "tests-effects"))] mod tests;
