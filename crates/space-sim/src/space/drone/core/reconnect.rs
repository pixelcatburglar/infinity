//! Rebinding owned, uncontrolled drones to the pilot's current ship: the one
//! actor turn behind `entity.CmdReconnectToDrones`
//! (`eve/client/script/ui/services/menuSvcExtras/droneFunctions.py`).
//! Reconnect and launch share a count/bandwidth check that includes pending
//! launch reservations. Rebinding performs no database work and leaves
//! durable cargo, condition and ball ownership untouched. Orders and
//! controller state stay transient.

use super::*;
use infinity_dogma::Key;
use infinity_service::call::{notify_error, CallError};
use crate::space::combat::CombatPhase;
use infinity_core::messages::drones as text;

/// The shared capacity limit an added drone batch tripped. Launch maps every
/// refusal to its existing optional result; reconnect reports the named limit.
pub(super) enum DroneQuota { Ship, Count, Bandwidth }

/// One admissible reconnect candidate, captured before its quota slot.
struct ReconnectCandidate { generation: u64, membership: u64, bandwidth: f64 }

impl System {
    /// The controlled-plus-pending fold launch and reconnect share: drones
    /// already controlled by `controller`, this controller's open launch
    /// reservations and the incoming batch, against the mothership's caps.
    pub(super) fn drone_quota(&self, owner: i64, controller: i64,
        bandwidths: &[f64], max_active: f64, total_bandwidth: f64,
    ) -> Result<(), DroneQuota> {
        if !self.drone_ship_live(owner, controller) { return Err(DroneQuota::Ship); }
        if !max_active.is_finite() || max_active < 0.0 || !total_bandwidth.is_finite() || total_bandwidth < 0.0
            || bandwidths.is_empty() || bandwidths.iter().any(|v| !v.is_finite() || *v < 0.0) { return Err(DroneQuota::Bandwidth); }
        let (mut count, mut used) = self.drones().filter(|d| d.controller() == Some(controller))
            .fold((0usize, 0.0), |(n, sum), d| (n + 1, sum + d.spec().bandwidth));
        for reservation in self.drone_reservations.values().filter(|r| r.controller == controller) {
            count += reservation.bandwidths.len();
            used += reservation.bandwidths.iter().sum::<f64>();
        }
        used += bandwidths.iter().sum::<f64>();
        if (count + bandwidths.len()) as f64 > max_active { return Err(DroneQuota::Count); }
        if !used.is_finite() || used > total_bandwidth { return Err(DroneQuota::Bandwidth); }
        Ok(())
    }

    /// An owned, uncontrolled drone that can be rebound now: the live ball
    /// owner, a real category-drone ball on the pilot's scene, a live
    /// publishable membership, and no claimed or queued contact or in-flight
    /// settlement. Durable cargo and the unproven-settlement latch are kept.
    fn reconnect_candidate(&self, id: i64, owner: i64) -> Option<ReconnectCandidate> {
        let view = self.drone(id)?;
        let control = self.controlled_craft.get(&id)?;
        let brain = self.drones.get(&id)?;
        if view.owner() != owner || view.controller().is_some()
            || control.contact_token().is_some() || brain.contact_queued || brain.salvage.in_flight { return None; }
        let ball = self.ball(id)?;
        if ball.owner_id != owner
            || self.sde().and_then(|sde| sde.types.get(ball.type_id)).and_then(|t| t.category_id) != Some(CATEGORY_DRONE)
            || !self.visible_to(owner, id) { return None; }
        let record = self.actor_combat.get(&id)?;
        if !matches!(record.phase, CombatPhase::Live) || record.fit_key != Key::Drone(id)
            || self.persistent_generation(id) != Some(record.membership_generation) { return None; }
        Some(ReconnectCandidate { generation: view.order_generation(), membership: record.membership_generation, bandwidth: view.spec().bandwidth })
    }

    /// `entity.CmdReconnectToDrones`: one actor turn that rebinds each
    /// admissible owned, uncontrolled drone to `ship`. Input order is kept;
    /// drones already granted stay granted when a later candidate trips a
    /// capacity limit, which is the refusal the client shows.
    pub(crate) fn reconnect_drones(&mut self, owner: i64, ship: i64, ids: &[i64]) -> Result<(), CallError> {
        let live = self.pilot_ball(owner).is_some_and(|b| b.id == ship && b.char_id == Some(owner)
            && b.owner_id == owner && b.mode != MODE_WARP && b.cloak == 0)
            && matches!(self.combat_phase(ship), Some(CombatPhase::Live));
        if !live { return Err(notify_error(text::NOT_IN_SPACE)); }
        // One owner package from the current mothership's resident fit: the
        // same ship/character domain a cold handoff publishes, no DB load.
        let Some((inputs, max_active, total_bandwidth)) = self.with_combat_fit(ship, |fit, _, _|
            (fit.owner_inputs(), fit.dogma.value(Key::Char, ATTR_MAX_ACTIVE_DRONES), fit.dogma.value(Key::Ship, ATTR_DRONE_BANDWIDTH))
        ) else { return Err(notify_error(text::NOT_IN_SPACE)); };
        let Some(inputs) = inputs else {
            return Err(CallError::Internal(anyhow::anyhow!("live pilot ship fit has no owner domain")));
        };
        for &id in ids {
            let Some(candidate) = self.reconnect_candidate(id, owner) else { continue };
            match self.drone_quota(owner, ship, &[candidate.bandwidth], max_active, total_bandwidth) {
                Ok(()) => {}
                Err(DroneQuota::Count) => return Err(notify_error(text::MAX_ACTIVE_EXCEEDED)),
                Err(DroneQuota::Ship) => return Err(notify_error(text::NOT_IN_SPACE)),
                Err(DroneQuota::Bandwidth) => return Err(notify_error(text::BANDWIDTH_EXCEEDED)),
            }
            // The pending-reservation slot guards the grant under the same
            // fold launches use; the grant consumes it rather than completing.
            let token = generation();
            self.drone_reservations.insert(token, Reservation { owner, controller: ship, bandwidths: vec![candidate.bandwidth] });
            if !self.publish_drone_owner_inputs(id, owner, candidate.generation, candidate.membership, &inputs) {
                self.drone_reservations.remove(&token);
                continue;
            }
            self.drone_reservations.remove(&token);
            self.remove_projections_from(id);
            self.salvage_stop(id);
            if !self.bind_control(id, Some(ship), Some(owner)) { continue; }
            self.abort_safe_logoff(ship, crate::space::safe_logoff::Reason::Drones);
            let b = self.drones.get_mut(&id).unwrap();
            b.salvage.auto = false;
            b.salvage.blocked = false;
            b.record.order_generation = generation();
            b.record.order = DroneOrder::Idle;
            b.record.target = None;
            b.record.state = DRONE_STATE_IDLE;
            b.record.pending = None;
            b.locked = false; b.lock_at = 0; b.cycle_at = 0; b.end_at = None;
            b.contact_queued = false;
            b.combat_attempt = None;
            self.notify_drone(id);
            self.notify_pilot(owner, "OnDroneActivityChange",
                crate::services::effects::notify::drone_activity(id, None, None));
            self.drone_stop(id);
        }
        Ok(())
    }
}
