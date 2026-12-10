//! Safe-logoff snapshots of the authoritative character aggression timers.
//!
//! Mirrors the localization conditions consumed by
//! `eve/client/script/ui/services/menuSvcExtras/menuFunctions.py::SafeLogoff`.
//! Reads the existing transient Crimewatch deadlines once under their registry
//! lock. These FILETIME deadlines use Crimewatch's wall clock, independently of
//! the actor simulation clock used to display the logoff countdown. No database
//! query, timer mutation or restart persistence is introduced.

use super::state;
use infinity_core::{messages::safe_logoff as labels, time::filetime_now};

pub(crate) fn conditions(character: i64) -> Vec<&'static str> {
    let now = filetime_now();
    let state = state();
    let mut conditions = Vec::new();
    if let Some(pilot) = state.pilots.get(&character) {
        if pilot.pvp_until > now { conditions.push(labels::CONDITION_PVP); }
        if pilot.npc_until > now { conditions.push(labels::CONDITION_PVE); }
        if pilot.weapons_until > now { conditions.push(labels::CONDITION_WEAPONS); }
    }
    conditions
}
