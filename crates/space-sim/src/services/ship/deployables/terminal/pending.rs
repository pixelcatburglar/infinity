//! Decode the existing deployable terminal envelope and validate its shape.
//! Reads the retained JSON pending fact used by the terminal and recovery job;
//! this module performs no persistence, lifecycle transition or publication.
use super::{PendingTerminal, FORMAT_VERSION, SCOOP, EXPIRED, DESTROYED};
use serde_json::Value;

pub(super) fn decode_pending(value: &Value) -> Option<PendingTerminal> {
    let pending: PendingTerminal = serde_json::from_value(value.clone()).ok()?;
    let fact = &pending.fact;
    let shaped = pending.format_version == FORMAT_VERSION && fact.format_version == FORMAT_VERSION
        && fact.can.is_some() == fact.cargo.iter().any(|line| line.to_can)
        && match fact.terminal_kind.as_str() {
            SCOOP => fact.expected_expires_at.is_none() && fact.destination_owner_id.is_some()
                && fact.destination_location_id.is_some() && fact.destination_flag_id.is_some() && fact.actor_character_id.is_some()
                && fact.cargo.iter().all(|line| line.to_can),
            EXPIRED => fact.expected_expires_at.is_some() && fact.destination_owner_id.is_none()
                && fact.destination_location_id.is_none() && fact.destination_flag_id.is_none() && fact.actor_character_id.is_none()
                && fact.can.is_none() && fact.cargo.iter().all(|line| !line.to_can),
            DESTROYED => fact.expected_expires_at.is_none() && fact.destination_owner_id.is_none()
                && fact.destination_location_id.is_none() && fact.destination_flag_id.is_none() && fact.actor_character_id.is_none(),
            _ => false,
        };
    shaped.then_some(pending)
}
