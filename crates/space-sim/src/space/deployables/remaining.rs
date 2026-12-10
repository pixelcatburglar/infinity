//! Scan inhibition and observatory pulses on the shared deployable lifecycle.
//! Mirrors `spacecomponents/client/components/scanblocker.py` and
//! `spacecomponents/client/components/decloakEmitter.py`; profiles come from
//! startup-loaded space components. Cloak and timer state is actor-local and
//! deliberately not persisted. Only module cloaks, never gate cloaks, can be
//! disrupted; no recurring database reads or writes are performed.
use super::{Lifecycle, System};
use crate::services::ship::deployables::PHASE_ACTIVE;
use infinity_core::time::{filetime_from_unix_ms, seconds_to_ms, unix_ms_from_filetime_ceil};
use infinity_sde::space_components::remaining::Behaviour;
use marshal::Value;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

/// Server gameplay default: a newly established module cloak is stable for fifteen minutes.
const STABLE_CLOAK_SECONDS: i64 = 900;

impl System {
    fn unstable_module_cloaks(&self, stable_ms: i64) -> Vec<(i64, i64, Arc<AtomicBool>)> {
        self.module_cloaks.iter().filter_map(|(&ship, cloak)| {
            let started = cloak.started_ms?;
            (self.ms.saturating_sub(started) >= stable_ms
                && self.ball(ship).is_some_and(|ball| ball.cloak != 0))
                .then(|| (ship, cloak.module, cloak.generation.clone()))
        }).collect()
    }

    /// Scan blockers themselves remain visible even inside another blocker's field.
    pub(crate) fn scan_blocked(&self, subject: i64) -> bool {
        let Some(ball) = self.ball(subject) else { return false };
        let Some(sde) = self.sde() else { return false };
        if !matches!(sde.types.get(ball.type_id).and_then(|ty| ty.category_id),
            Some(infinity_core::consts::CATEGORY_SHIP | infinity_core::consts::CATEGORY_DEPLOYABLE)) {
            return false;
        }
        if sde.space_components.remaining(ball.type_id)
            .is_some_and(|definition| matches!(definition.behaviour, Behaviour::ScanBlocker { .. })) {
            return false;
        }
        let Some(position) = self.sample_position(subject) else { return false };
        let now = filetime_from_unix_ms(self.ms);
        self.deployables.by_item.iter().any(|(&item, row)| {
            if row.lifecycle_owned() || row.current.phase != PHASE_ACTIVE || row.current.expires_at <= now {
                return false;
            }
            let Some(blocker) = self.ball(item) else { return false };
            let Some(Behaviour::ScanBlocker { range_m }) = sde.space_components.remaining(blocker.type_id)
                .map(|definition| &definition.behaviour) else { return false };
            self.sample_position(item)
                .is_some_and(|center| crate::space::dist(position, center) <= *range_m)
        })
    }

    /// Called once the shared manual or cold admission owns the physical root.
    pub(crate) fn install_remaining_deployable(&mut self, item: i64) -> bool {
        let Some(ball) = self.ball(item) else { return false };
        if self.sde().and_then(|sde| sde.space_components.remaining(ball.type_id)).is_none() {
            return false;
        }
        let Some(row) = self.deployable(item) else { return false };
        let lifecycle = row.current;
        self.publish_remaining_deployable(item, &lifecycle);
        true
    }

    /// Phase changes reuse the deployment's existing operation and expiry authority.
    pub(crate) fn publish_remaining_deployable(&mut self, item: i64, lifecycle: &Lifecycle) {
        let Some(ball) = self.ball(item) else { return };
        let Some(definition) = self.sde().and_then(|sde| sde.space_components.remaining(ball.type_id)) else { return };
        let (activate_seconds, behaviour) = (definition.deploy.activate_seconds, definition.behaviour);
        for (key, value) in super::cyno::component_fields(activate_seconds, lifecycle) {
            self.publish_slim_field(item, key, Some(value));
        }
        let Behaviour::Observatory { interval_seconds, .. } = behaviour else { return };
        let interval_ms = seconds_to_ms(interval_seconds as f64) as i64;
        if lifecycle.phase != PHASE_ACTIVE || lifecycle.expires_at <= filetime_from_unix_ms(self.ms) {
            self.stop_remaining_deployable(item);
            return;
        }
        let Some(row) = self.deployables.by_item.get_mut(&item) else { return };
        if row.remaining_pulse.is_some() { return; }
        let generation = Arc::new(AtomicBool::new(false));
        row.remaining_pulse = Some(generation.clone());
        let deployment = row.deployment_id;
        // Keep the cadence tied to activation after a cold reload, without replaying old pulses.
        let activated_ms = unix_ms_from_filetime_ceil(lifecycle.phase_ready_at);
        let elapsed = self.ms.saturating_sub(activated_ms).max(0);
        let next_ms = activated_ms + (elapsed / interval_ms + 1) * interval_ms;
        self.arm_observatory(item, deployment, generation, next_ms);
    }

    /// Terminal reservation/removal retires the token before releasing the root.
    pub(crate) fn stop_remaining_deployable(&mut self, item: i64) {
        crate::services::ship::deployables::micro_jump::interrupt(self, item);
        if let Some(token) = self.deployables.by_item.get_mut(&item).and_then(|row| row.remaining_pulse.take()) {
            token.store(true, Ordering::Relaxed);
            self.publish_slim_field(item, "component_decloakemitter_nextPing", Some(Value::None));
        }
    }

    fn observatory_current(&self, item: i64, deployment: i64, generation: &Arc<AtomicBool>) -> bool {
        !generation.load(Ordering::Relaxed) && self.ball(item).is_some()
            && self.deployable(item).is_some_and(|row| row.deployment_id == deployment
                && !row.lifecycle_owned() && row.current.phase == PHASE_ACTIVE
                && row.current.expires_at > filetime_from_unix_ms(self.ms)
                && row.remaining_pulse.as_ref().is_some_and(|current| Arc::ptr_eq(current, generation)))
    }

    fn arm_observatory(&mut self, item: i64, deployment: i64, generation: Arc<AtomicBool>, at_ms: i64) {
        if !self.observatory_current(item, deployment, &generation) { return; }
        if self.deployable(item).is_none_or(|row| row.current.expires_at <= filetime_from_unix_ms(at_ms)) {
            self.publish_slim_field(item, "component_decloakemitter_nextPing", Some(Value::None));
            return;
        }
        self.publish_slim_field(item, "component_decloakemitter_nextPing", Some(Value::Int(filetime_from_unix_ms(at_ms))));
        self.schedule_at_named(at_ms, "observatory pulse", move |system| {
            if !system.observatory_current(item, deployment, &generation) { return; }
            system.observatory_pulse(item, deployment, &generation, rand::random::<f64>);
            let Some(ball) = system.ball(item) else { return };
            let Some(Behaviour::Observatory { interval_seconds, .. }) = system.sde()
                .and_then(|sde| sde.space_components.remaining(ball.type_id))
                .map(|definition| &definition.behaviour) else { return };
            let next_ms = system.ms + seconds_to_ms(*interval_seconds as f64) as i64;
            system.arm_observatory(item, deployment, generation, next_ms);
        });
    }

    /// The real pulse path accepts a probability sample source for deterministic scenarios.
    fn observatory_pulse(&mut self, item: i64, deployment: i64, generation: &Arc<AtomicBool>, mut sample: impl FnMut() -> f64) {
        if !self.observatory_current(item, deployment, generation) { return; }
        let Some(ball) = self.ball(item) else { return };
        let Some(Behaviour::Observatory { decloak_probability, .. }) = self.sde()
            .and_then(|sde| sde.space_components.remaining(ball.type_id))
            .map(|definition| &definition.behaviour) else { return };
        let probability = *decloak_probability;
        let stable_ms = seconds_to_ms(STABLE_CLOAK_SECONDS as f64) as i64;
        for (ship, module, cloak) in self.unstable_module_cloaks(stable_ms) {
            if sample() < probability {
                self.stop_module_cloak(ship, module, &cloak);
            }
        }
    }
}

#[cfg(all(test, feature = "tests-space"))]
#[path = "remaining/tests.rs"]
mod tests;
