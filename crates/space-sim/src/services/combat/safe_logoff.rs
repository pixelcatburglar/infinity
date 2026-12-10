//! Safe-logoff snapshots of player targeting and module activation.
//!
//! Mirrors the condition labels consumed by
//! `eve/client/script/ui/services/menuSvcExtras/menuFunctions.py::SafeLogoff`.
//! Reads the existing combat registry under one lock, without copying target
//! sets or module maps. NPC targeting and cloak are supplied by the system actor;
//! no database state or independent activation registry is maintained here.

use super::{state, ActiveCycle};
use infinity_core::messages::safe_logoff as labels;

pub(crate) fn conditions(character: i64, ship: i64) -> Vec<&'static str> {
    let state = state();
    let mut conditions = Vec::new();
    if state.targets.get(&character).is_some_and(|targets| !targets.is_empty())
        || state.locking.keys().any(|&(owner, _)| owner == character) {
        conditions.push(labels::CONDITION_TARGETING);
    }
    if state.targets.iter().any(|(&owner, targets)| owner != character && targets.contains(&ship))
        || state.locking.keys().any(|&(owner, target)| owner != character && target == ship) {
        conditions.push(labels::CONDITION_TARGETED);
    }
    // Match active_modules: pending acceptance and forced-inactive markers do
    // not apply a running effect; a requested stop can still finish its cycle.
    if state.active.iter().any(|(module, active)| active.char_id == character
        && !active.forced_inactive
        && !matches!(state.active_cycles.get(module), Some(ActiveCycle::Pending { .. }))) {
        conditions.push(labels::CONDITION_MODULES);
    }
    conditions
}
