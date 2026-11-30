//! Conduit fleet consent snapshots and the final actor-turn authorization.
//! Mirrors fleetSvc.py's acceptsConduitJumps preference. Only the existing
//! process-local fleet owner is consulted; disconnected seats cannot travel.
use super::*;
use infinity_core::session::OnlineSession;

#[derive(Clone)]
pub(crate) struct Selection { fleet: i64, anchor: i64, session: i64 }

pub(crate) fn candidates(anchor: i64, session: i64) -> Option<(Selection, Vec<(i64, i64)>)> {
    let st = state();
    let fleet = *st.of.get(&anchor)?;
    let f = st.fleets.get(&fleet)?;
    let member = f.members.get(&anchor)?;
    if member.reconnect.is_some() || member.active_session != Some(session) { return None; }
    let mut members: Vec<_> = f.members.iter().filter(|(id, m)| **id != anchor && m.reconnect.is_none()
        && m.opt_outs.accepts_conduit_jumps).filter_map(|(&id, m)| Some((id, m.active_session?))).collect();
    members.sort_unstable_by_key(|&(id, _)| id);
    Some((Selection { fleet, anchor, session }, members))
}

/// Hold the fleet lock through final actor validation and transition admission.
pub(crate) fn commit<T>(selection: &Selection, members: &[OnlineSession], f: impl FnOnce() -> T) -> Option<T> {
    let st = state();
    let fleet = st.fleets.get(&selection.fleet)?;
    if st.of.get(&selection.anchor) != Some(&selection.fleet) { return None; }
    let anchor = fleet.members.get(&selection.anchor)?;
    if anchor.reconnect.is_some() || anchor.active_session != Some(selection.session) { return None; }
    for expected in members {
        if expected.character_id == selection.anchor { continue; }
        let member = fleet.members.get(&expected.character_id)?;
        if st.of.get(&expected.character_id) != Some(&selection.fleet) || member.reconnect.is_some()
            || !member.opt_outs.accepts_conduit_jumps || member.active_session != Some(expected.session_id) { return None; }
    }
    Some(f())
}
