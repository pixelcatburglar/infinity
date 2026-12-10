//! Historical movement terminal facts for the server event journal.
//! These are not client protocol callbacks; data comes from the actual flight
//! terminal, with no live handles or database reads in the actor.
use super::GameEvent;
use infinity_service::facts::FactContext;

pub(crate) fn metadata(event: &GameEvent) -> Option<(i64, &FactContext)> {
    match event {
        GameEvent::WarpCompleted { occurred_at, context, .. } => Some((*occurred_at, context)),
        _ => None,
    }
}

#[cfg(all(test, feature = "tests-lua"))]
mod tests;
