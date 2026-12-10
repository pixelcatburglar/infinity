//! Activation-time capacitor payment and completed-state warp correction.
//! Fitted dogma supplies pricing; capacitor state remains process-local.
//! Corrections use the live observer audience rather than membership replay.

use super::*;
use crate::space::system::observers::DestinyAudience;
use infinity_core::consts::dogma::{ATTR_CAPACITOR_CAPACITY, ATTR_CHARGE, ATTR_RECHARGE_RATE, ATTR_WARP_CAPACITOR_NEED, ATTR_WARP_SCRAMBLE_STATUS};
use crate::services::combat::groups_health::drain_warp_capacitor;
use infinity_service::notifications::attribute_change;

impl System {
    pub(super) fn prepare_warp_activation(&mut self, ship: i64, stamp: i64, logical_ms: i64, collisions: bool) {
        let Some(intent) = self.warp_exits.get(&ship) else { return };
        if !intent.pending { return; }
        let Some(ball) = self.balls.get(&ship) else { self.cancel_warp_intent(ship); return };
        if !ball.free || logical_ms <= ball.last_ms || ball.mass * f64::from(ball.agility) <= 0.0 || !ball.is_aligned_for_warp() { return; }
        let generation = (self.persistent_generation(ship), self.combat_membership_generation(ship));
        let pos = ball.pos;
        if self.interdicted(ship) {
            self.abort_pending_warp(ship, stamp, collisions);
            return;
        }
        let mut endpoint = ball.resolved_warp_endpoint();
        let mut caught = false;
        if let Some(landing) = self.interdiction_landing(ship, pos, endpoint) {
            endpoint = landing;
            caught = true;
        }
        let mass = ball.mass;
        let pilot = ball.char_id;
        let record = self.actor_combat.get(&ship);
        let valid_record = generation == intent.generation && record.is_some_and(|r| r.phase == combat::CombatPhase::Live);
        // A fitted scramble applied after the request but before activation must
        // stop the warp here, before any capacitor payment or WarpFX.
        if record.is_some_and(|r| valid_record && r.fit.dogma.value(r.fit_key, ATTR_WARP_SCRAMBLE_STATUS) > 0.0) {
            self.abort_pending_warp(ship, stamp, collisions);
            return;
        }
        let values = record.filter(|_| valid_record).map(|r| {
            let coefficient = r.fit.dogma.value(r.fit_key, ATTR_WARP_CAPACITOR_NEED);
            let cost = coefficient * mass * (dist(pos, endpoint) / AU);
            let capacity_tau = if cost > 0.0 {
                Some((r.fit.dogma.value(r.fit_key, ATTR_CAPACITOR_CAPACITY), r.fit.dogma.value(r.fit_key, ATTR_RECHARGE_RATE)))
            } else { None };
            (coefficient, cost, capacity_tau)
        });
        let valid = values.is_some_and(|(coefficient, cost, capacity_tau)| {
            coefficient.is_finite() && coefficient >= 0.0 && mass.is_finite() && mass >= 0.0
                && pos.iter().chain(endpoint.iter()).all(|v| v.is_finite()) && cost.is_finite() && cost >= 0.0
                && capacity_tau.is_none_or(|(capacity, tau)| capacity.is_finite() && capacity >= 0.0 && tau.is_finite() && tau >= 0.0)
        });
        if !valid {
            tracing::error!(target: "infinity_server::space::system::warp_capacitor", ship, "invalid warp capacitor state");
            self.abort_pending_warp(ship, stamp, collisions);
            return;
        }
        let (_, cost, capacity_tau) = values.unwrap();
        // The final pre-payment/activate boundary: an admitted mode cancels
        // the pending warp through the existing stop path with no debit and
        // no WarpFX.
        if crate::services::effects::active_cycle::mode_locked(self, ship) {
            self.abort_pending_warp(ship, stamp, collisions);
            return;
        }
        if !self.reserve_legacy_warp(ship) {
            self.abort_pending_warp(ship, stamp, collisions);
            return;
        }
        if cost == 0.0 {
            if caught {
                self.activate_shortened_warp(ship, stamp, endpoint);
            } else {
                self.balls.get_mut(&ship).unwrap().activate_warp_to(stamp, endpoint);
                self.warp_exits.get_mut(&ship).unwrap().pending = false;
            }
            return;
        }
        let (capacity, tau) = capacity_tau.unwrap();
        let debit = drain_warp_capacitor(ship, capacity, tau, cost, infinity_core::time::filetime_now());
        if debit.drained > 0.0 {
            if let Some(pilot) = pilot {
                let change = attribute_change(pilot, Value::Int(ship), ATTR_CHARGE, Value::Float(debit.after), Value::Float(debit.before));
                self.notify_pilot(pilot, "OnModuleAttributeChanges", vec![Value::list([change])]);
            }
        }
        if debit.drained == 0.0 {
            self.abort_pending_warp(ship, stamp, collisions);
        } else if debit.drained < cost {
            let shortened = add(pos, scale(sub(endpoint, pos), debit.drained / cost));
            self.activate_shortened_warp(ship, stamp, shortened);
        } else if caught {
            self.activate_shortened_warp(ship, stamp, endpoint);
        } else {
            self.balls.get_mut(&ship).unwrap().activate_warp_to(stamp, endpoint);
            self.warp_exits.get_mut(&ship).unwrap().pending = false;
        }
    }

    fn activate_shortened_warp(&mut self, ship: i64, stamp: i64, endpoint: infinity_core::vector::V3) {
        self.balls.get_mut(&ship).unwrap().activate_warp_to(stamp, endpoint);
        let intent = self.warp_exits.get_mut(&ship).unwrap();
        intent.pending = false;
        intent.full = false;
        let arrival = intent.arrival.take();
        if let Some(id) = arrival { self.release_warp_arrival(id); }
        self.warp_corrections.push(ship);
    }

    fn abort_pending_warp(&mut self, ship: i64, stamp: i64, collisions: bool) {
        self.cancel_warp_intent(ship);
        self.apply_command(ship, stamp, collisions, |ball, stamp, _| {
            ball.stop();
            vec![event(stamp, "Stop", vec![Value::Int(ship)])]
        });
    }

    /// Completed-state warp corrections. They run before the boundary scene
    /// projection, so `Visible` resolves to the pre-delta committed holders:
    /// an observer that gains the ball only through this boundary's delta
    /// already gets its corrected state inside the Add, never a second one.
    pub(super) fn broadcast_warp_corrections(&mut self, stamp: i64, collisions: bool) {
        for index in 0..self.warp_corrections.len() {
            let ship = self.warp_corrections[index];
            if let Some(ball) = self.balls.get(&ship) {
                let visibility = (ball.id, ball.cloak);
                let Some(condition) = self.damage_state(ship) else { continue };
                let update = add_balls_event(stamp, ball, condition, collisions);
                self.emit_destiny(DestinyAudience::Visible { id: visibility.0, cloak: visibility.1 }, vec![update]);
            }
        }
    }
}

#[cfg(all(test, feature = "tests-space"))] mod tests;
