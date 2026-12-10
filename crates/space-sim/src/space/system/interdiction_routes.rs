//! Mid-cruise field interception shares the stamped scene action boundary.
//! The sweep runs at the FIFO tail so fields raised earlier in the same prefix
//! participate without draining new actions or changing the movement cadence.
use super::System;
impl System {
    pub(super) fn intercept_warp_routes(&mut self) {
        if !self.balls.values().any(|ball| ball.is_warping()) { return; }
        self.actions.push_back((self.current_time, Box::new(|system, stamp| {
            system.free_ids.clear();
            for &id in system.balls.keys() {
                if system.interdiction_warp_landing(id).is_some() { system.free_ids.push(id); }
            }
            for index in 0..system.free_ids.len() {
                let id = system.free_ids[index];
                let Some(endpoint) = system.interdiction_warp_landing(id) else { continue };
                if !system.balls.get_mut(&id).is_some_and(|ball| ball.intercept_warp(endpoint, stamp)) { continue; }
                let arrival = system.warp_exits.get_mut(&id).and_then(|intent| {
                    intent.full = false;
                    intent.arrival.take()
                });
                if let Some(arrival) = arrival { system.release_warp_arrival(arrival); }
                system.warp_corrections.push(id);
            }
        })));
    }
}
