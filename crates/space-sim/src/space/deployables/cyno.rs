//! Mobile cynosural beacons and local inhibitors on the shared deployable lifecycle.
//! Activation uses the existing actor deadline and dirty snapshot; expiry and
//! destruction use the generic terminal. Cold state restores the physical item,
//! never the old process-local fleet grant. Only physical inhibitors enter the
//! actor's narrow query index; their retirement publishes off before removing
//! the lifecycle row. No polling or recurring SQL.
use crate::services::fleets::deployable_beacons::{self, DeploymentFleet};
use crate::space::{System, World};
use std::sync::Weak;
use super::Lifecycle;
use marshal::Value;

pub(super) struct CynoSource {
    world: Weak<World>,
    binding: Option<DeploymentFleet>,
    item: i64,
    deployment: i64,
    activate_seconds: i64,
}

impl Drop for CynoSource {
    fn drop(&mut self) {
        if let Some(binding) = self.binding.as_ref() {
            deployable_beacons::remove(self.world.upgrade().as_deref(), binding, self.item, self.deployment);
        }
    }
}

pub(super) fn component_fields(activate_seconds: i64, lifecycle: &Lifecycle) -> Vec<(&'static str, Value)> {
    let deploying = lifecycle.phase == crate::services::ship::deployables::PHASE_DEPLOYING;
    vec![
        ("component_activate", Value::tuple([Value::Bool(!deploying), if deploying { Value::Int(lifecycle.phase_ready_at) } else { Value::None }])),
        ("activate_comp_durationSeconds", Value::Int(activate_seconds)),
        ("component_decay", Value::Int(lifecycle.expires_at)),
    ]
}

impl System {
    /// Display deduplication only; every decision still reads the physical roots.
    pub(in crate::space::system) fn refresh_cyno_pilot(&mut self, subject: i64) {
        let Some(character) = self.ball(subject).and_then(|ball| ball.char_id) else { return };
        let state = self.cyno_jammer_state(subject);
        let Some(pilot) = self.pilots.get_mut(&character).filter(|pilot| pilot.ship_id == subject) else { return };
        if pilot.jammer_view == state { return; }
        pilot.jammer_view = state;
        self.notify_pilot(character, "OnCynoJammerChanged",
            vec![Value::Int(self.system_id()), state.map(Value::Int).unwrap_or(Value::None)]);
    }

    /// Manual deployment, one-shot phase completion and departure fan out only
    /// to the real pilot index. The movement hot path refreshes one pilot.
    fn publish_cyno_jammer_changes(&mut self) {
        let ships: Vec<_> = self.pilots.values().map(|pilot| pilot.ship_id).collect();
        for ship in ships { self.refresh_cyno_pilot(ship); }
    }

    pub(in crate::space::system) fn refresh_cyno_position(&mut self, subject: i64) {
        if self.ball(subject).is_some_and(|ball| ball.char_id.is_some()) {
            self.refresh_cyno_pilot(subject);
        } else if self.deployables.inhibitors.contains(&subject) {
            self.publish_cyno_jammer_changes();
        }
    }

    /// The client's None/off, zero/on, future FILETIME/pending representation.
    /// Only physical, unexpired, unclaimed roots in the source's local scene count.
    pub(crate) fn cyno_jammer_state(&self, subject: i64) -> Option<i64> {
        if self.deployables.inhibitors.is_empty() { return None; }
        let ball = self.ball(subject)?;
        let position = self.sample_position(subject)?;
        let now = infinity_core::time::filetime_now();
        let mut pending: Option<i64> = None;
        for &item in &self.deployables.inhibitors {
            let Some(row) = self.deployables.by_item.get(&item) else { continue };
            if row.lifecycle_owned() || row.current.expires_at <= now { continue; }
            let Some(inhibitor) = self.ball(item) else { continue };
            if !self.local_pair_from(ball, inhibitor) { continue; }
            let Some(range) = self.sde().and_then(|sde| sde.space_components.cyno(inhibitor.type_id))
                .and_then(|definition| definition.inhibition_range_m) else { continue };
            let Some(center) = self.sample_position(item) else { continue };
            if crate::space::dist(position, center) > range { continue; }
            match row.current.phase {
                crate::services::ship::deployables::PHASE_ACTIVE => return Some(0),
                crate::services::ship::deployables::PHASE_DEPLOYING => {
                    pending = Some(pending.map_or(row.current.phase_ready_at, |at| at.min(row.current.phase_ready_at)));
                }
                _ => {}
            }
        }
        pending
    }

    pub(crate) fn cyno_suppressed(&self, subject: i64) -> bool {
        self.cyno_jammer_state(subject) == Some(0)
    }

    /// The fleet discovery entry must still name this live active deployment.
    pub(crate) fn jump_beacon(&self, item: i64, deployment: i64) -> Option<(i32, infinity_core::vector::V3)> {
        let row = self.deployables.by_item.get(&item)?;
        if row.deployment_id != deployment || row.cyno.as_ref()?.binding.is_none()
            || row.current.phase != crate::services::ship::deployables::PHASE_ACTIVE
            || row.current.expires_at <= infinity_core::time::filetime_now() { return None; }
        let ball = self.sampled_ball(item)?;
        Some((ball.type_id, ball.pos))
    }

    pub(crate) fn cyno_beacon_departure(&mut self, item: i64) {
        if let Some(row) = self.deployables.by_item.get_mut(&item) { drop(row.cyno.take()); }
        if self.deployables.inhibitors.remove(&item) {
            self.publish_cyno_jammer_changes();
        }
    }

    pub(crate) fn install_cyno_beacon(&mut self, item: i64, binding: Option<DeploymentFleet>) -> bool {
        let Some(ball) = self.ball(item) else { return false };
        let Some(definition) = self.sde().and_then(|sde| sde.space_components.cyno(ball.type_id)) else { return false };
        let activate_seconds = definition.activate_seconds;
        let inhibitor = definition.inhibition_range_m.is_some();
        let Some(world) = self.combat_world() else { return false };
        let Some(row) = self.deployables.by_item.get_mut(&item) else { return false };
        let deployment = row.deployment_id;
        row.cyno = Some(CynoSource { world: std::sync::Arc::downgrade(&world), binding, item, deployment, activate_seconds });
        if inhibitor { self.deployables.inhibitors.insert(item); }
        let lifecycle = row.current;
        self.publish_cyno_beacon(item, &lifecycle);
        self.arm_depot_deadline(item, deployment);
        true
    }

    pub(super) fn publish_cyno_beacon(&mut self, item: i64, lifecycle: &Lifecycle) {
        let Some(source) = self.deployables.by_item.get(&item).and_then(|row| row.cyno.as_ref()) else { return };
        if lifecycle.phase == crate::services::ship::deployables::PHASE_ACTIVE {
            if let (Some(world), Some(binding)) = (source.world.upgrade(), source.binding.as_ref()) {
                deployable_beacons::publish(&world, binding, item, source.deployment, self.system_id(), lifecycle.expires_at);
            }
        }
        let fields = component_fields(source.activate_seconds, lifecycle);
        for (key, value) in fields { self.publish_slim_field(item, key, Some(value)); }
        if self.deployables.inhibitors.contains(&item) { self.publish_cyno_jammer_changes(); }
    }
}
