//! Safe-logoff facts owned by the solar-system actor.
//!
//! Mirrors `eve/client/script/ui/services/menuSvcExtras/menuFunctions.py` and
//! `eve/client/script/ui/inflight/shipHud/safeLogoffTimer.py`. Reads live pilot,
//! ball, NPC and controlled-craft state; performs no database work. Self-destruct
//! countdowns are actor-owned. Scanner probes and character combat timers
//! belong to their services, not this actor snapshot.

use super::System;
use crate::space::{containment::PilotBinding, MODE_FOLLOW, MODE_ORBIT};
use infinity_core::{consts::FILETIME_UNIX_EPOCH, messages::safe_logoff as labels};
use infinity_core::time::filetime_ticks_from_seconds;
use std::sync::Arc;

impl System {
    /// The exact binding installed with the character's current actor membership.
    pub(crate) fn safe_logoff_binding(&self, character: i64) -> Option<Arc<PilotBinding>> {
        self.pilots.get(&character)?.binding.clone()
    }

    /// Confirmed client localization labels for currently resident actor facts.
    pub(crate) fn safe_logoff_actor_conditions(&self, character: i64, ship: i64) -> Vec<&'static str> {
        let mut conditions = Vec::new();
        if self.abyssal.is_some() { conditions.push(labels::CONDITION_ABYSSAL); }
        if self.self_destructs.contains_key(&ship) { conditions.push(labels::CONDITION_SELF_DESTRUCT); }
        if let Some(ball) = self.balls.get(&ship) {
            if ball.is_warping() { conditions.push(labels::CONDITION_WARP); }
            if matches!(ball.mode, MODE_FOLLOW | MODE_ORBIT) { conditions.push(labels::CONDITION_MOVEMENT); }
            if ball.cloak != 0 { conditions.push(labels::CONDITION_CLOAK); }
        }
        let mut drones = false;
        let mut fighters = false;
        for (&craft, control) in &self.controlled_craft {
            if control.controller != Some(ship) || control.controller_owner != Some(character) || !self.contains(craft) { continue; }
            if self.drones.contains_key(&craft) { drones = true; } else { fighters = true; }
            if drones && fighters { break; }
        }
        if drones { conditions.push(labels::CONDITION_DRONES); }
        if fighters { conditions.push(labels::CONDITION_FIGHTERS); }
        if self.brains.iter().any(|(&id, brain)| brain.target.is_some_and(|(target, _, _)| target == ship)
            && self.contains(id) && self.contains(ship)) {
            conditions.push(labels::CONDITION_TARGETED);
        }
        conditions
    }

    /// The Destiny simulation clock expressed in the client's FILETIME epoch.
    pub(crate) fn safe_logoff_sim_time(&self) -> i64 {
        FILETIME_UNIX_EPOCH + filetime_ticks_from_seconds(self.current_time())
    }
}
