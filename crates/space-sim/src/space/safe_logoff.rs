//! Generation-fenced, connection-owned safe ship logoff leases.
//! `safeLogoffTimer.py` consumes simulation FILETIME deadlines; `gameui.py`
//! consumes abort/failure notifications. State lives only in PilotBinding;
//! actor timers never own or close a transport and never query the database.
//! Restart and ordinary abrupt disconnect do not preserve a countdown.

use std::sync::{Arc, Weak};
use infinity_core::{messages::safe_logoff as labels, session::OnlineSession, time};
use marshal::Value;
use super::{World, System, containment::PilotBinding};

mod state;
pub(crate) use state::{State, Ticket};
use state::Phase;

/// Internal owner-channel event, never a client broadcast.
pub(crate) const COMPLETE: &str = "__safe_logoff_complete";

#[derive(Clone, Copy)]
pub(crate) enum Reason {
    Manual, Movement, Warp, Module, Aggression, Pve, Target, Targeted,
    Cloak, Drones, Launch, Fleet, Session,
}

impl Reason {
    fn label(self) -> Option<&'static str> {
        Some(match self {
            Self::Manual => return None,
            Self::Movement => labels::ABORT_MOVEMENT,
            Self::Warp => labels::ABORT_WARP,
            Self::Module => labels::ABORT_MODULE,
            Self::Aggression => labels::ABORT_PVP,
            Self::Pve => labels::ABORT_PVE,
            Self::Target => labels::ABORT_TARGET,
            Self::Targeted => labels::ABORT_TARGETED,
            Self::Cloak => labels::ABORT_CLOAK,
            Self::Drones => labels::ABORT_DRONES,
            Self::Launch => labels::ABORT_LAUNCH,
            Self::Fleet => labels::ABORT_FLEET,
            Self::Session => labels::ABORT_SESSION,
        })
    }
}

impl PilotBinding {
    pub(crate) fn abort_safe_logoff(&self, reason: Reason) {
        let mut state = infinity_core::poison::lock_or_exit(self.safe_logoff.lock());
        if state.pending.as_ref().is_none_or(|pending| pending.phase == Phase::Completing) { return; }
        state.pending = None;
        if let Some(label) = reason.label() {
            let _ = self.sender().send(("OnSafeLogoffAborted".into(), vec![Value::str(label)]));
        }
    }

    pub(crate) fn safe_logoff_ticket(&self, generation: i64) -> Option<Ticket> {
        let state = infinity_core::poison::lock_or_exit(self.safe_logoff.lock());
        state.pending.as_ref().filter(|pending| pending.phase == Phase::Ready
            && pending.ticket.generation == generation).map(|pending| pending.ticket)
    }
}

impl System {
    /// Interrupt the current hull's countdown without entering World from an actor.
    pub(crate) fn abort_safe_logoff(&self, ship: i64, reason: Reason) {
        let Some(character) = self.ball(ship).and_then(|ball| ball.char_id) else { return };
        if let Some(binding) = self.safe_logoff_binding(character) { binding.abort_safe_logoff(reason); }
    }

    pub(super) fn safe_logoff_identity(&self, binding: &Arc<PilotBinding>, ticket: &Ticket) -> bool {
        self.system_id() == ticket.system
            && self.pilot_ball(ticket.character).is_some_and(|ball| ball.id == ticket.ship)
            && self.safe_logoff_binding(ticket.character).is_some_and(|live| Arc::ptr_eq(&live, binding))
            && self.registry.online_session(ticket.character).is_some_and(|session|
                session.session_id == ticket.session && session.ship_id == Some(ticket.ship)
                    && session.station_id.is_none() && session.system_id == Some(ticket.system))
    }

    fn safe_logoff_conditions(&self, character: i64, ship: i64) -> Vec<&'static str> {
        let mut failed = self.safe_logoff_actor_conditions(character, ship);
        failed.extend(crate::services::combat::safe_logoff::conditions(character, ship));
        if crate::services::exploration::has_active_probes(character) { failed.push(labels::CONDITION_PROBES); }
        failed.extend(crate::services::crimewatch::safe_logoff::conditions(character));
        if self.registry.online_session(character).is_some_and(|session| session.fleet_id.is_some()) {
            failed.push(labels::CONDITION_FLEET);
        }
        failed.sort_unstable();
        failed.dedup();
        failed
    }
}

fn deadline(system: &mut System, binding: Weak<PilotBinding>, ticket: Ticket) {
    let Some(owner) = binding.upgrade() else { return };
    let mut state = infinity_core::poison::lock_or_exit(owner.safe_logoff.lock());
    if !state.is(ticket, Phase::Counting) { return; }
    if !system.safe_logoff_identity(&owner, &ticket) {
        state.pending = None;
        return;
    }
    let remaining = ticket.deadline - system.safe_logoff_sim_time();
    if remaining > 0 {
        drop(state);
        // The actor's logical clock can lag wall time during catchup. Never
        // activate before the simulation deadline displayed by the client.
        let delay = time::ms_from_filetime_ticks(remaining) as u64;
        system.schedule(delay, move |system| deadline(system, binding, ticket));
        return;
    }
    let failed = system.safe_logoff_conditions(ticket.character, ticket.ship);
    if !failed.is_empty() {
        state.pending = None;
        let _ = owner.sender().send(("OnSafeLogoffFailed".into(), vec![label_list(failed)]));
        return;
    }
    if let Some(pending) = state.pending.as_mut() { pending.phase = Phase::Ready; }
    let _ = owner.sender().send((COMPLETE.into(), vec![Value::Int(ticket.generation)]));
}

pub(crate) fn label_list(labels: Vec<&'static str>) -> Value {
    Value::list(labels.into_iter().map(Value::str))
}

impl World {
    /// Synchronous shared interruption, addressed to the current binding only.
    pub(crate) fn abort_safe_logoff(&self, character: i64, reason: Reason) {
        if let Some(binding) = self.bindings.binding(character) { binding.abort_safe_logoff(reason); }
    }

    pub(crate) async fn start_safe_logoff(&self, binding: Arc<PilotBinding>, expected: OnlineSession,
        seconds: i64) -> Option<Vec<&'static str>> {
        let (system, ship) = (expected.system_id?, expected.ship_id?);
        let duration = time::filetime_ticks_from_seconds(seconds);
        let started = self.with(system, move |actor| {
            let mut state = infinity_core::poison::lock_or_exit(binding.safe_logoff.lock());
            let probe = Ticket { generation: 0, character: expected.character_id, ship, system,
                session: expected.session_id, deadline: actor.safe_logoff_sim_time() + duration };
            if !actor.safe_logoff_identity(&binding, &probe) { return None; }
            let mut failed = actor.safe_logoff_conditions(probe.character, ship);
            if state.pending.is_some() { failed.push(labels::CONDITION_IN_PROGRESS); }
            if !failed.is_empty() { return Some((failed, None)); }
            let generation = state.generation.checked_add(1)?;
            state.generation = generation;
            let ticket = Ticket { generation, ..probe };
            state.pending = Some(state::Pending { ticket, phase: Phase::Counting });
            let _ = binding.sender().send(("OnSafeLogoffTimerStarted".into(), vec![Value::Int(ticket.deadline)]));
            Some((Vec::new(), Some((Arc::downgrade(&binding), ticket))))
        }).await??;
        let (failed, timer) = started;
        if let Some((binding, ticket)) = timer {
            self.schedule(system, time::seconds_to_ms(seconds as f64), move |actor| deadline(actor, binding, ticket));
        }
        Some(failed)
    }

    /// The original Client claims Ready inside the actor, with a second exact
    /// owner and condition check. The supervisor then owns the sole departure.
    pub(crate) async fn claim_safe_logoff(&self, binding: Arc<PilotBinding>, ticket: Ticket) -> bool {
        self.with(ticket.system, move |actor| {
            let mut state = infinity_core::poison::lock_or_exit(binding.safe_logoff.lock());
            if !state.is(ticket, Phase::Ready) { return false; }
            if !actor.safe_logoff_identity(&binding, &ticket) {
                state.pending = None;
                return false;
            }
            let failed = actor.safe_logoff_conditions(ticket.character, ticket.ship);
            if !failed.is_empty() {
                state.pending = None;
                let _ = binding.sender().send(("OnSafeLogoffFailed".into(), vec![label_list(failed)]));
                return false;
            }
            if let Some(pending) = state.pending.as_mut() { pending.phase = Phase::Completing; }
            true
        }).await.unwrap_or(false)
    }
}
