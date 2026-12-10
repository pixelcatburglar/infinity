//! Threshold/AND evaluation over durable legacy counters and compiled definitions.
//! Mirrors monolith_task_tracker/common/task.py. Completion is insert-only and
//! stores FILETIME, never a client authorization bit or a reward entitlement.
use std::collections::BTreeMap;
use infinity_storage::{dao::legacy_achievements as dao, Executor};
use infinity_service::call::CallError;
use infinity_sde::Sde;

pub(super) fn completed(row: &dao::State) -> Result<BTreeMap<i64, i64>, CallError> {
    serde_json::from_str(&row.completed).map_err(|error| CallError::Internal(error.into()))
}

pub(super) async fn evaluate(
    tx: &(impl Executor + ?Sized), sde: &Sde, character: i64, row: dao::State,
    client: bool, hints: &BTreeMap<i64, i64>, at: i64,
) -> Result<(), CallError> {
    let completed = completed(&row)?;
    let counts: BTreeMap<_, _> = dao::statistics(tx, character).await?.into_iter()
        .map(|r| (r.event, r.value)).collect();
    for definition in sde.legacy_achievements.iter().filter(|d| d.enabled && d.client == client) {
        if completed.contains_key(&definition.id) { continue; }
        if definition.conditions.iter().all(|condition|
            counts.get(&condition.event).is_some_and(|value| *value >= condition.target)) {
            let timestamp = if client { hints.get(&definition.id).copied().unwrap_or(at) } else { at };
            dao::complete(tx, character, definition.id, timestamp).await?;
        }
    }
    Ok(())
}
