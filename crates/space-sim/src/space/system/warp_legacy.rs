//! Retained facts from natural warp-flight completion, not arrival callbacks.
//! `eve/client/script/ui/camera/enterSpaceCamera.py` reads the durable legacy
//! first-warp projection. Facts share the combat checkpoint's bounded retained
//! storage and boundary flush; no database or Lua runs inside the actor.
//! Shortened flights count when they finish; alignment, approach and interrupted
//! flights do not. This module does not change the live `WarpArrived` event.

use super::*;

impl System {
    /// Reserve before activation/payment so checkpoint backpressure cannot
    /// discard a flight that has already completed.
    pub(super) fn reserve_legacy_warp(&mut self, ship: i64) -> bool {
        let Some(ball) = self.balls.get(&ship) else { return false };
        let Some(char_id) = ball.char_id else { return true };
        let ship_type_id = ball.type_id;
        match self.reserve_warp_completed(char_id, ship, ship_type_id) {
            Ok(token) => {
                self.warp_exits.get_mut(&ship).unwrap().legacy_fact = Some(token);
                true
            }
            Err(_) => false,
        }
    }

    pub(super) fn completed_legacy_warp(&mut self, ship: i64, intent: &mut warp::WarpIntent) {
        let Some(token) = intent.legacy_fact.take() else { return };
        if intent.pending || intent.generation != (self.persistent_generation(ship), self.combat_membership_generation(ship))
            || self.actor_combat.get(&ship).is_none_or(|record| record.phase != combat::CombatPhase::Live) {
            self.cancel_warp_completed(token);
            return;
        }
        self.record_warp_completed(token, infinity_core::time::filetime_now());
        if intent.full {
            if let Some(site_id) = intent.site_id { self.record_distribution_site_entered(token, site_id); }
        }
    }
}
