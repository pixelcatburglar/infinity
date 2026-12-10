//! Funded project committed-source normalization and retained preparation.
//! Uses immutable source subjects and organization, complete participant intervals,
//! and project snapshots. Policies run only outside locks; corporation and
//! freelance projects share the prepared-delivery receipt and acknowledgement path.
mod source;
mod prepare;
mod mining;
mod amount;
mod delivery;
pub(crate) mod batch;

/// One durable consumer across all retained project policy versions.
const CONSUMER: &str = "corporation-projects";
pub fn registration() -> crate::progress::DurableRegistration {
    crate::progress::DurableRegistration {
        consumer_key: CONSUMER, kinds: source::KINDS,
        mode: crate::progress::DeliveryMode::Prepared(delivery::prepare),
    }
}

/// Immutable event-time eligibility scope; never consult current membership.
pub(crate) fn event_corporation(event: &crate::lua::events::GameEvent) -> Option<i64> {
    event.resource_metadata().or_else(|| crate::lua::events::combat::metadata(event))
        .and_then(|(_, context)| context.corporation_id)
}

/// Full collateral frame union, not only the pilot triggering the checkpoint.
pub(crate) fn frame_corporations(frame: Option<&crate::space::snapshot::FactCheckpoint>) -> Vec<i64> {
    let mut corporations: Vec<_> = frame.into_iter().flat_map(|frame| frame.events())
        .filter_map(|captured| event_corporation(&captured.event)).collect();
    corporations.sort_unstable();
    corporations.dedup();
    corporations
}

/// Authoritative event subject, retained independently of event-time membership.
pub(crate) fn event_actor(event: &crate::lua::events::GameEvent) -> Option<i64> {
    use crate::lua::events::GameEvent;
    crate::lua::events::combat::subject(event).or_else(|| match event {
        GameEvent::OreMined { char_id, .. } | GameEvent::GasHarvested { char_id, .. }
        | GameEvent::ManufacturingInstalled { char_id, .. } | GameEvent::ManufacturingDelivered { char_id, .. }
        | GameEvent::SignatureResolved { char_id, .. } | GameEvent::WreckSalvaged { char_id, .. }
        | GameEvent::ContainerHacked { char_id, .. } | GameEvent::LoyaltyPointsEarned { char_id, .. } => Some(*char_id),
        GameEvent::DailyGoalCompleted { char_id, .. } | GameEvent::EverMarksEarned { char_id, .. }
        | GameEvent::StargateJumped { char_id, .. } => Some(*char_id),
        _ => None,
    })
}

/// Complete checkpoint subjects; called at the existing persistence boundary.
pub(crate) fn frame_actors(frame: Option<&crate::space::snapshot::FactCheckpoint>) -> Vec<i64> {
    let mut actors: Vec<_> = frame.into_iter().flat_map(|frame| frame.events())
        .filter_map(|captured| event_actor(&captured.event)).collect();
    actors.sort_unstable();
    actors.dedup();
    actors
}
