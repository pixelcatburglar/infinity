//! Character-keyed ship cyno discovery owned by the existing runtime Fleet.
//! Mirrors fleetSvc.py OnFleetJumpBeaconModuleChange. Entries are only a view
//! of a source cycle, never persisted or moved to the owner's next fleet.
//! Deployable beacons have a different tuple and are not stored here.

use super::*;
use std::sync::{Arc, atomic::AtomicBool};

const EVENT: &str = "OnFleetJumpBeaconModuleChange";

pub(super) struct Beacon {
    module: i64,
    generation: Arc<AtomicBool>,
    system: i64,
    field: i64,
    type_id: i32,
}

impl Beacon {
    pub(super) fn matches(&self, system: i64, field: Option<i64>, type_id: Option<i64>) -> bool {
        self.system == system && field == Some(self.field) && type_id == Some(i64::from(self.type_id))
    }

    fn args(&self, character: i64, active: bool) -> Vec<Value> {
        vec![Value::Int(character), Value::Int(self.system), Value::Int(self.field),
            Value::Int(i64::from(self.type_id)), Value::Bool(active)]
    }
}

/// Freeze the eligible fleet at the source's birth; a reservation is not live.
pub(crate) fn eligible(character: i64) -> Option<i64> {
    loot_fleet(character)
}

pub(crate) fn publish(world: &World, fleet: i64, character: i64, module: i64,
    generation: Arc<AtomicBool>, system: i64, field: i64, type_id: i32) {
    let mut st = state();
    if !st.is_member(fleet, character) { return; }
    let Some(f) = st.fleets.get_mut(&fleet) else { return };
    let beacon = Beacon { module, generation, system, field, type_id };
    if let Some(old) = f.module_beacons.insert(character, beacon) {
        broadcast(world, f, None, EVENT, old.args(character, false));
    }
    broadcast(world, f, None, EVENT, f.module_beacons[&character].args(character, true));
}

/// A stale terminal cannot remove a successor's discovery entry.
pub(crate) fn retire(world: &World, fleet: i64, character: i64, module: i64, generation: &Arc<AtomicBool>) {
    let mut st = state();
    let Some(f) = st.fleets.get_mut(&fleet) else { return };
    if !f.module_beacons.get(&character).is_some_and(|b| b.module == module && Arc::ptr_eq(&b.generation, generation)) { return; }
    leave(world, f, character);
}

pub(super) fn leave(world: &World, fleet: &mut Fleet, character: i64) {
    if let Some(beacon) = fleet.module_beacons.remove(&character) {
        broadcast(world, fleet, None, EVENT, beacon.args(character, false));
    }
}

/// Called only after the calling client's fleet session transition is queued.
/// Direct notifications preserve that packet order; GetInitState cannot seed
/// the client's maps, which are cleared when fleetid changes.
pub(super) fn replay(client: &mut Client, fleet: i64, character: i64) {
    let st = state();
    if !st.is_member(fleet, character) { return; }
    for (&owner, beacon) in &st.fleets[&fleet].module_beacons {
        client.notify(EVENT, beacon.args(owner, true));
    }
}

/// Resolve the caller's current fleet view, retaining the actual paid cycle.
pub(crate) fn target(caller: i64, owner: i64, system: i64, field: i64) -> Option<(i64, Arc<AtomicBool>)> {
    let st = state();
    let fleet = *st.of.get(&caller)?;
    if !st.is_member(fleet, caller) || !st.is_member(fleet, owner) { return None; }
    let beacon = st.fleets.get(&fleet)?.module_beacons.get(&owner)?;
    if beacon.system != system || beacon.field != field || beacon.generation.load(std::sync::atomic::Ordering::Acquire) { return None; }
    Some((beacon.module, beacon.generation.clone()))
}
