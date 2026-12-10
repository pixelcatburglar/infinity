//! Complete immutable corporation-or-participant project-consumer snapshots.
//! Reads game.progress_events/deliveries using original context and subject.
//! Source decoding independently verifies provenance, never current membership.
//! No limit, lease cutoff or skip-locked clause may hide an eligible receipt.
use infinity_storage::{Executor, Error};
use crate::progress::DeliveryKey;

/// Include terminal failures: terminal settlement must surface them rather than
/// silently refunding while an eligible source remains unapplied.
pub(crate) async fn pending_for_corporation(
    ex: &(impl Executor + ?Sized), consumer: &str, corporation: i64, actors: &[i64],
) -> Result<Vec<DeliveryKey>, Error> {
    let rows = ex.query(
        "SELECT d.event_id::text AS event_id FROM game.progress_events e \
         JOIN game.progress_deliveries d ON d.event_id=e.event_id \
         WHERE d.consumer_key=$1 AND d.state<>'applied' \
         AND (e.context->>'corporation_id'=$2 OR e.subject_character_id=ANY($3::bigint[])) ORDER BY e.event_id",
        &[&consumer, &corporation.to_string(), &actors],
    ).await?;
    Ok(rows.into_iter().map(|row| DeliveryKey {
        consumer_key: consumer.to_owned(), event_id: row.get("event_id"),
    }).collect())
}
