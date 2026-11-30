//! Ship jump portal discovery and live Fleet-seat authorization.
//! Mirrors fleetSvc.py's four-argument OnBridgeModeChange. Fleet entries are
//! runtime-only projections; the paid Running generation remains authority.
//! Structures and Conduit are not represented here.
use super::*;
use crate::services::effects::bridge::Binding;
use std::sync::{Arc, atomic::Ordering};

const EVENT: &str = "OnBridgeModeChange";

/// Structural seat and its actual connected session, not a reconnect reservation.
#[derive(Clone)]
pub(crate) struct Seat {
    fleet: i64,
    character: i64,
    identity: Arc<()>,
    session: i64,
}

impl Seat {
    pub(crate) fn session(&self, session: i64) -> bool { self.session == session }
}

pub(crate) fn seat(character: i64) -> Option<Seat> {
    let st = state();
    let fleet = *st.of.get(&character)?;
    if !st.is_member(fleet, character) { return None; }
    let member = st.fleets.get(&fleet)?.members.get(&character)?;
    Some(Seat { fleet, character, identity: member.beacon_seat.clone(), session: member.active_session? })
}

fn current(st: &State, seat: &Seat) -> bool {
    st.is_member(seat.fleet, seat.character) && st.fleets[&seat.fleet].members.get(&seat.character)
        .is_some_and(|m| Arc::ptr_eq(&m.beacon_seat, &seat.identity) && m.active_session == Some(seat.session))
}

pub(crate) fn authorized(provider: &Seat, passenger: Option<&Seat>) -> bool {
    let st = state();
    current(&st, provider) && passenger.is_none_or(|p| p.fleet == provider.fleet && current(&st, p))
}

fn args(bridge: &Binding, active: bool) -> Vec<Value> {
    vec![Value::Int(bridge.ship), Value::Int(bridge.destination), Value::Int(bridge.field), Value::Bool(active)]
}

pub(crate) fn publish(world: &World, binding: Binding) {
    let mut st = state();
    if !current(&st, &binding.provider_seat) || binding.generation.load(Ordering::Acquire) { return; }
    let Some(fleet) = st.fleets.get_mut(&binding.provider_seat.fleet) else { return };
    if let Some(old) = fleet.bridges.insert(binding.provider, binding.clone()) {
        broadcast(world, fleet, None, EVENT, args(&old, false));
    }
    broadcast(world, fleet, None, EVENT, args(&binding, true));
}

pub(crate) fn retire(world: &World, binding: &Binding) {
    let mut st = state();
    let Some(fleet) = st.fleets.get_mut(&binding.provider_seat.fleet) else { return };
    if !fleet.bridges.get(&binding.provider).is_some_and(|b| b.module == binding.module
        && Arc::ptr_eq(&b.generation, &binding.generation)) { return; }
    fleet.bridges.remove(&binding.provider);
    broadcast(world, fleet, None, EVENT, args(binding, false));
}

pub(super) fn leave(world: &World, fleet: &mut Fleet, character: i64) {
    if let Some(binding) = fleet.bridges.remove(&character) {
        binding.generation.store(true, Ordering::Release);
        broadcast(world, fleet, None, EVENT, args(&binding, false));
        world.post(binding.system, move |s| {
            if crate::services::effects::lifecycle::activation_current(binding.module, binding.provider, &binding.generation) {
                crate::services::effects::active_cycle::finish_module(s, binding.ship, binding.module);
            }
        });
    }
}

pub(super) fn replay(client: &mut Client, fleet: i64, character: i64) {
    let st = state();
    if !st.is_member(fleet, character) { return; }
    for binding in st.fleets[&fleet].bridges.values() {
        if current(&st, &binding.provider_seat) && !binding.generation.load(Ordering::Acquire)
            && infinity_core::time::now_ms() < binding.end_ms {
            client.notify(EVENT, args(binding, true));
        }
    }
}

pub(crate) fn target(caller: i64, provider: i64, ship: i64, field: i64, destination: i64) -> Option<Binding> {
    let passenger = seat(caller)?;
    let st = state();
    if !current(&st, &passenger) { return None; }
    let binding = st.fleets.get(&passenger.fleet)?.bridges.get(&provider)?;
    if binding.ship != ship || binding.field != field || binding.destination != destination
        || !current(&st, &binding.provider_seat) || binding.generation.load(Ordering::Acquire)
        || infinity_core::time::now_ms() >= binding.end_ms { return None; }
    let mut binding = binding.clone();
    binding.passenger_seat = Some(passenger);
    Some(binding)
}
