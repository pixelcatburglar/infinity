//! Contact admission and delivery for a drone already inside scoop range.

use super::*;
use infinity_core::consts::DRONE_SCOOP_RANGE;

impl System {
    fn drone_contact_current(&self, id: i64, generation: u64) -> Option<drone::DroneSnapshot> {
        let d = self.drone(id)?;
        let b = self.drones.get(&id)?;
        if !self.drone_current(id, generation) || self.controlled_craft.get(&id).is_some_and(|control| control.contact_token().is_some()) || !b.contact_queued
            || (d.pending().is_none() && !b.salvage.carried && d.order() != DroneOrder::ReturnBay) { return None; }
        let destination = if d.order() == DroneOrder::ReturnBay { d.target()? } else { d.controller()? };
        if !self.drone_ship_live(d.owner(), destination) { return None; }
        let (source, ship) = self.sampled_ball(id).zip(self.sampled_ball(destination))?;
        if dist(source.pos, ship.pos) - f64::from(source.radius) - f64::from(ship.radius) > DRONE_SCOOP_RANGE { return None; }
        self.drone_snapshot(id)
    }
    pub(crate) fn drone_owns_contact(&self, id: i64, generation: u64) -> bool {
        self.owns_contact(id, generation)
    }
    pub(crate) fn drone_claim_contact(&mut self, id: i64, generation: u64) -> Option<drone::DroneSnapshot> {
        self.drone_contact_current(id, generation)?;
        self.claim_contact(id, generation).then(|| self.drone_snapshot(id)).flatten()
    }
    pub(crate) fn drone_release_contact(&mut self, id: i64, generation: u64) {
        if self.release_contact(id, generation) && self.controlled_craft.get(&id).is_some_and(|control| control.controller.is_none()) {
            if let Some(brain) = self.drones.get_mut(&id) { brain.record.pending = None; }
        }
    }
    pub(crate) fn drone_delivered(&mut self, id: i64, generation: u64, repeat: bool) {
        let current = self.drone_current(id, generation);
        let owned = self.owns_contact(id, generation);
        let Some(b) = self.drones.get_mut(&id) else { return };
        if !current && !owned { return; }
        if b.record.pending.take().is_none() { return; }
        b.contact_queued = false;
        if !current { return; }
        let order = b.record.order;
        let range = b.record.spec.optimal_range.max(0.0);
        if repeat && matches!(order, DroneOrder::Mine(_)) {
            if let DroneOrder::Mine(target) = order { self.drone_follow(id, target, range); }
        } else if order != DroneOrder::ReturnBay { self.drone_idle(id, generation); }
    }
}
