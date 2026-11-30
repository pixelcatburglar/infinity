//! Deployable-keyed fleet discovery consumed by fleetSvc.py.
//! The actor's deployment owns a runtime membership token; neither that token
//! nor numeric fleet IDs persist. Physical cold restoration grants no access.
use super::*;
use std::sync::{Arc, Weak};

#[derive(Clone)]
pub(crate) struct DeploymentFleet {
    fleet: i64,
    owner: i64,
    seat: Weak<()>,
}

pub(super) struct Beacon {
    pub deployment: i64,
    pub system: i64,
    pub owner: i64,
    pub expires: i64,
}

impl Beacon {
    fn args(&self, item: i64, active: bool) -> Vec<Value> {
        vec![Value::Int(item), Value::Int(self.system), Value::Int(item), Value::Int(self.owner), Value::Bool(active)]
    }
}

pub(crate) fn capture(owner: i64) -> Option<DeploymentFleet> {
    let st = state();
    let fleet = *st.of.get(&owner)?;
    if !st.is_member(fleet, owner) { return None; }
    let member = st.fleets.get(&fleet)?.members.get(&owner)?;
    Some(DeploymentFleet { fleet, owner, seat: Arc::downgrade(&member.beacon_seat) })
}

pub(crate) fn publish(world: &World, binding: &DeploymentFleet, item: i64, deployment: i64, system: i64, expires: i64) {
    let mut st = state();
    let Some(fleet) = st.fleets.get_mut(&binding.fleet) else { return };
    let Some(member) = fleet.members.get(&binding.owner) else { return };
    if !binding.seat.ptr_eq(&Arc::downgrade(&member.beacon_seat)) || expires <= infinity_core::time::filetime_now() { return; }
    let beacon = Beacon { deployment, system, owner: binding.owner, expires };
    broadcast(world, fleet, None, "OnFleetJumpBeaconDeployableChange", beacon.args(item, true));
    fleet.deployable_beacons.insert(item, beacon);
}

pub(crate) fn remove(world: Option<&World>, binding: &DeploymentFleet, item: i64, deployment: i64) {
    let mut st = state();
    let Some(fleet) = st.fleets.get_mut(&binding.fleet) else { return };
    if !fleet.deployable_beacons.get(&item).is_some_and(|beacon| beacon.deployment == deployment) { return; }
    let Some(beacon) = fleet.deployable_beacons.remove(&item) else { return };
    if let Some(world) = world { broadcast(world, fleet, None, "OnFleetJumpBeaconDeployableChange", beacon.args(item, false)); }
}

/// Called after the session fleet transition, not through invented init fields.
pub(super) fn seed(st: &State, world: &World, fleet: i64, character: i64) {
    if !st.is_member(fleet, character) { return; }
    let Some(fleet) = st.fleets.get(&fleet) else { return };
    let now = infinity_core::time::filetime_now();
    for (&item, beacon) in &fleet.deployable_beacons {
        if beacon.expires > now { world.notify_pilot(character, "OnFleetJumpBeaconDeployableChange", beacon.args(item, true)); }
    }
}

pub(super) fn leave(world: &World, fleet: &mut Fleet, owner: i64) {
    fleet.deployable_beacons.retain(|&item, beacon| {
        if beacon.owner != owner { return true; }
        // Broadcast after retaining: borrow only the independent member view.
        for (&character, member) in &fleet.members {
            if member.reconnect.is_none() {
                world.notify_pilot(character, "OnFleetJumpBeaconDeployableChange", beacon.args(item, false));
            }
        }
        false
    });
}

/// Current discovery grant, not a persisted or cold-restored fleet identifier.
pub(crate) fn target(caller: i64, item: i64, system: i64) -> Option<i64> {
    let st = state();
    let fleet = *st.of.get(&caller)?;
    if !st.is_member(fleet, caller) { return None; }
    let beacon = st.fleets.get(&fleet)?.deployable_beacons.get(&item)?;
    if beacon.system != system || beacon.expires <= infinity_core::time::filetime_now()
        || !st.is_member(fleet, beacon.owner) { return None; }
    Some(beacon.deployment)
}
