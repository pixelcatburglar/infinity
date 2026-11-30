//! Fleet-facing projection of active tactical recloner facilities.
//!
//! The system actor owns facility eligibility. This projection only supplies
//! the fleet client's full respawn-point list; reconnect reservations are not
//! live fleet members and receive no notification.
use super::*;
use std::sync::{Arc, atomic::AtomicBool};

pub(super) struct Point {
    pub pilot: i64,
    pub system: i64,
    pub generation: Arc<AtomicBool>,
}
/// Live seat incarnations sampled alongside a lethal facility candidate.
pub(crate) fn seats(victim: i64, captain: i64) -> Option<(Arc<()>, Arc<()>)> {
    let st = state();
    let fleet = *st.of.get(&victim)?;
    if !st.is_member(fleet, victim) || !st.is_member(fleet, captain) { return None; }
    let members = &st.fleets.get(&fleet)?.members;
    Some((members.get(&victim)?.recloner_seat.clone(), members.get(&captain)?.recloner_seat.clone()))
}

/// Bind the same decision to both unchanged, live fleet seats.
pub(crate) fn register(victim: i64, captain: i64, seats: &(Arc<()>, Arc<()>),
    decision: &Arc<crate::space::recloner::CandidateDecision>) -> bool {
    let mut st = state();
    let Some(&fleet) = st.of.get(&victim) else { return false };
    if !st.is_member(fleet, victim) || !st.is_member(fleet, captain) { return false; }
    let Some(members) = st.fleets.get_mut(&fleet).map(|fleet| &mut fleet.members) else { return false };
    if !members.get(&victim).is_some_and(|member| Arc::ptr_eq(&member.recloner_seat, &seats.0))
        || !members.get(&captain).is_some_and(|member| Arc::ptr_eq(&member.recloner_seat, &seats.1)) { return false; }
    for character in [victim, captain] {
        if let Some(member) = members.get_mut(&character) {
            member.recloner_candidates.retain(|entry| entry.strong_count() > 0);
            member.recloner_candidates.push(Arc::downgrade(decision));
        }
    }
    true
}

pub(super) fn veto(member: &mut Member) {
    for candidate in member.recloner_candidates.drain(..).filter_map(|candidate| candidate.upgrade()) {
        candidate.veto();
    }
}

fn points(st: &State, fleet_id: i64) -> Value {
    let mut points: Vec<_> = st.recloners.iter().filter(|(_, point)| st.is_member(fleet_id, point.pilot)
        && !point.generation.load(std::sync::atomic::Ordering::Acquire))
        .map(|(&(ship, module), point)| (ship, module, point.pilot, point.system)).collect();
    points.sort_unstable();
    Value::list(points.into_iter().map(|(_, _, pilot, system)| keyval([
        ("solarsystemID", Value::Int(system)),
        ("extraClientState", keyval([("characterID", Value::Int(pilot))])),
    ])))
}

pub(super) fn publish_fleet(st: &State, world: &World, fleet_id: i64) {
    if let Some(fleet) = st.fleets.get(&fleet_id) {
        broadcast(world, fleet, None, "OnFleetRespawnPointsUpdate", vec![points(st, fleet_id)]);
    }
}

pub(super) fn publish_member(st: &State, world: &World, fleet_id: i64, character: i64) {
    if st.is_member(fleet_id, character) {
        world.notify_pilot(character, "OnFleetRespawnPointsUpdate", vec![points(st, fleet_id)]);
    }
}

/// Apply the actor-owned facility transition to the display projection.
pub(crate) fn change(ship: i64, module: i64, pilot: i64, system: i64, generation: Arc<AtomicBool>, active: bool) -> Option<i64> {
    let mut st = state();
    if active {
        st.recloners.insert((ship, module), Point { pilot, system, generation });
    } else if st.recloners.get(&(ship, module)).is_some_and(|point| Arc::ptr_eq(&point.generation, &generation)) {
        st.recloners.remove(&(ship, module));
    } else { return None; }
    st.of.get(&pilot).copied()
}

/// Publish the current full list, never an earlier deferred snapshot.
pub(crate) fn refresh(world: &World, fleet_id: i64) {
    let st = state();
    publish_fleet(&st, world, fleet_id);
}

#[cfg(all(test, feature = "tests-social"))]
mod tests;
