//! Mission tracker projection from stored mission state and caller-supplied encounter facts.
//! Mirrors missionObjectiveData and missionObjectivesTracker; no actor or database access.
use super::{Mission, Kind, STATE_ACCEPTED};

pub fn active(m: &Mission) -> bool { m.state == STATE_ACCEPTED && m.kind == Kind::Kill }

pub fn objectives(m: &Mission) -> [Vec<String>; 3] {
    [vec!["TravelTo".into(), m.system_id.to_string()], vec!["DestroyAll".into()], vec!["AllObjectivesComplete".into(), m.agent_id.to_string()]]
}

pub fn current(m: &Mission, done: bool, at_site: bool) -> Vec<String> {
    let [travel, destroy, complete] = objectives(m);
    if done { complete } else if at_site { destroy } else { travel }
}
