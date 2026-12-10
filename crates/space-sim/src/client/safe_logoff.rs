//! Consume actor-authorized safe departure on the original connection owner.
//! The actor sends only a generation, not a socket-close instruction. The
//! request child rechecks its binding and session before claiming completion;
//! SessionRun's existing supervisor performs leave/activation/flush/close.
//! No task or timer can close a replacement connection. No database reads.

use super::Client;
use crate::{live_sessions::Registration, space::safe_logoff::Ticket};
use marshal::Value;

impl Client {
    pub(super) async fn accept_safe_logoff(&mut self, registration: &Registration, args: &[Value]) -> bool {
        let [Value::Int(generation)] = args else { return false };
        if registration.is_cancelled() { return false; }
        let Some(binding) = self.binding.clone() else { return false };
        let Some(ticket) = binding.safe_logoff_ticket(*generation) else { return false };
        if !self.safe_logoff_session(ticket) { return false; }
        if !self.world.claim_safe_logoff(binding, ticket).await || registration.is_cancelled() { return false; }
        self.safe_logoff_completion = Some(ticket);
        true
    }

    fn safe_logoff_session(&self, ticket: Ticket) -> bool {
        self.session.sid == ticket.session
            && self.session.int("charid") == Some(ticket.character)
            && self.session.int("shipid") == Some(ticket.ship)
            && self.session.int("solarsystemid") == Some(ticket.system)
            && self.session.int("stationid").is_none()
            && self.world.online_session(ticket.character).is_some_and(|session|
                session.session_id == ticket.session && session.ship_id == Some(ticket.ship)
                    && session.system_id == Some(ticket.system) && session.station_id.is_none())
    }
}
