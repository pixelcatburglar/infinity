//! Published safety preference and the one cold gate that confirms it.
//! Mirrors `crimewatch.const` safety levels through `control::SafetyLevel`.
//! The persisted value lives in `game.characters`; recurring decisions read
//! only the value published on the existing `Pilot` and never query it.
//! One finite owned write per character confirms a new value under the
//! character's gate, a same-row-locked transaction and a fenced reread;
//! publication and marker release happen under that same gate before the
//! answer. A monotonically increasing token orders publications so a stale
//! older writer can never replace a newer one, and an ambiguous or panicking
//! owner seals the value unavailable. Missing, deleted or unconfirmed
//! preferences refuse. Loot rights, kill rights and law-enforcement graphs
//! are not handled here.

use super::{control::SafetyLevel, state, Pilot}; use infinity_service::call::CallError;
use crate::db::Db;
use crate::runtime_watchdog;
use infinity_core::messages;
use std::sync::Arc;
use tokio::sync::{oneshot, Mutex as AsyncMutex};

/// What an accepted action owes Crimewatch once it is admitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Consequence { None, Suspect, Criminal }

/// The preference an action requires and the flag it inherits when accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Assessment {
    pub required: SafetyLevel,
    pub consequence: Consequence,
}

/// Reject when the published preference is stricter than the action requires.
pub(crate) fn check(level: SafetyLevel, required: SafetyLevel) -> Result<(), crate::space::combat_facts::Refusal> {
    if (level as i64) > (required as i64) { Err(crate::space::combat_facts::Refusal::SafetyDenied) } else { Ok(()) }
}

pub(super) fn published(pilot: &Pilot) -> Result<SafetyLevel, crate::space::combat_facts::Refusal> {
    if pilot.safety_unavailable { return Err(crate::space::combat_facts::Refusal::SafetyUnavailable); }
    pilot.safety.ok_or(crate::space::combat_facts::Refusal::SafetyUnavailable)
}

/// The confirmed preference, or a refusal when none is confirmed.
pub(crate) fn current(character: i64) -> Result<SafetyLevel, crate::space::combat_facts::Refusal> {
    let st = state();
    st.pilots.get(&character).map(published).unwrap_or(Err(crate::space::combat_facts::Refusal::SafetyUnavailable))
}

pub(super) fn gate(character: i64) -> Arc<AsyncMutex<super::Publication>> {
    let mut st = state();
    let pilot = st.pilots.entry(character).or_default();
    pilot.publication_gate.get_or_init(|| Arc::new(AsyncMutex::new(super::Publication::default()))).clone()
}

/// Claim the next monotonic publication identity. No wrap and no ABA: an
/// exhausted counter seals the value unavailable instead of reusing a token.
fn next_token(character: i64) -> Option<u64> {
    let mut st = state();
    let pilot = st.pilots.entry(character).or_default();
    match pilot.safety_next.checked_add(1) {
        Some(token) => { pilot.safety_next = token; Some(token) }
        None => { pilot.safety_unavailable = true; None }
    }
}

/// Record the gate-owning writer before it may write.
fn begin(character: i64) -> Option<u64> {
    let token = next_token(character)?;
    state().pilots.entry(character).or_default().safety_pending = Some(token);
    Some(token)
}

/// Clear the pending marker only while this exact writer still owns it.
fn finish(character: i64, token: u64) {
    let mut st = state();
    if let Some(pilot) = st.pilots.get_mut(&character) {
        if pilot.safety_pending == Some(token) {
            pilot.safety_pending = None;
        }
    }
}

/// Seal an ambiguous owner while it still holds the gate.
fn seal(character: i64, token: u64) {
    let mut st = state();
    if let Some(pilot) = st.pilots.get_mut(&character) {
        pilot.safety_published = pilot.safety_published.max(token);
        pilot.safety_unavailable = true;
        if pilot.safety_pending == Some(token) {
            pilot.safety_pending = None;
        }
    }
}

/// Apply a confirmed level in publication order; a strictly older token is
/// stale and never replaces a newer committed value.
fn publish_level(character: i64, token: u64, level: SafetyLevel) {
    let mut st = state();
    let pilot = st.pilots.entry(character).or_default();
    if token < pilot.safety_published { return; }
    pilot.safety_published = token;
    pilot.safety = Some(level);
    pilot.safety_unavailable = false;
}

fn publish_unavailable(character: i64, token: u64) {
    let mut st = state();
    let pilot = st.pilots.entry(character).or_default();
    pilot.safety_published = pilot.safety_published.max(token);
    pilot.safety_unavailable = true;
}

/// Drops without a result (panic or cancellation of the owned task) seal the
/// publication rather than clearing the obligation.
struct Owner { character: i64, token: u64, done: bool }

impl Drop for Owner {
    fn drop(&mut self) {
        if !self.done {
            seal(self.character, self.token);
            tracing::warn!(target: "infinity_server::services::crimewatch::safety", character = self.character, "crimewatch safety write ended without a result");
        }
    }
}

/// One same-row-fenced durable read. The caller already holds the gate, so
/// this never re-acquires it.
async fn fenced(db: &Db, character: i64) -> Result<SafetyLevel, CallError> {
    db.transaction(|tx, _: &mut ()| {
        Box::pin(async move {
            infinity_storage::dao::characters::selection::lock_character(tx, character).await.map_err(infinity_service::call::db_err)?;
            let stored = infinity_storage::dao::characters::crimewatch::safety(tx, character).await.map_err(infinity_service::call::db_err)?
                .ok_or_else(|| infinity_service::call::notify_error(messages::crimewatch::CHARACTER_UNAVAILABLE))?;
            SafetyLevel::from_stored(stored)
        })
    }, |level: SafetyLevel, ()| async move { Ok::<SafetyLevel, CallError>(level) }).await
}

fn latest_token(character: i64) -> u64 {
    state().pilots.get(&character).map(|pilot| pilot.safety_next).unwrap_or(0)
}

async fn confirm(db: &Db, character: i64) -> Result<SafetyLevel, CallError> {
    let gate = gate(character);
    let _held = gate.lock().await;
    if let Ok(level) = current(character) { return Ok(level); }
    let token = latest_token(character);
    match fenced(db, character).await {
        Ok(level) => { publish_level(character, token, level); Ok(level) }
        Err(error) => { publish_unavailable(character, token); Err(error) }
    }
}

/// Publish the persisted preference before a cold entry. A failed proof of an
/// earlier write leaves the publication unavailable instead of guessing.
pub(crate) async fn prime(db: &Db, character: i64) -> Result<SafetyLevel, CallError> {
    confirm(db, character).await
}

/// Persist one level and publish the confirmed row. The caller's
/// cancellation drops only its waiter; the owned write still finishes.
pub(crate) fn commit(db: Db, world: std::sync::Arc<crate::space::World>, character: i64, level: SafetyLevel) -> oneshot::Receiver<Result<SafetyLevel, CallError>> {
    let (tx, rx) = oneshot::channel();
    tokio::spawn(async move {
        let result = runtime_watchdog::watch("crimewatch", "safety_commit", async move {
            let gate = gate(character);
            let _held = gate.lock().await;
            let Some(token) = begin(character) else {
                publish_unavailable(character, latest_token(character));
                return Err(infinity_service::call::notify_error(messages::crimewatch::SAFETY_UNAVAILABLE));
            };
            let mut owner = Owner { character, token, done: false };
            let written = db.transaction(|tx, _: &mut ()| {
                Box::pin(async move {
                    infinity_storage::dao::characters::selection::lock_character(tx, character).await.map_err(infinity_service::call::db_err)?;
                    let stored = infinity_storage::dao::characters::crimewatch::set_safety(tx, character, level as i64)
                        .await.map_err(infinity_service::call::db_err)?
                        .ok_or_else(|| infinity_service::call::notify_error(messages::crimewatch::CHARACTER_UNAVAILABLE))?;
                    SafetyLevel::from_stored(stored)
                })
            }, |level: SafetyLevel, ()| async move { Ok::<SafetyLevel, CallError>(level) }).await;
            let result = match written {
                Ok(level) => Ok(level),
                // The transaction may have committed before the error: one
                // same-row-fenced proof under this same gate decides.
                Err(error) => match fenced(&db, character).await {
                    Ok(level) => Ok(level),
                    Err(_) => Err(error),
                },
            };
            // Publish the confirmed state and release the ownership marker
            // while this writer still holds the gate, before the answer.
            match &result {
                Ok(level) => publish_level(character, token, *level),
                Err(_) => publish_unavailable(character, token),
            }
            owner.done = true;
            finish(character, token);
            // The same gate serializes the character's pending-loot proof:
            // one sealed attempt may be proved here exactly once, never
            // cleared or ignored. Its real outcome joins the answer: a failed
            // proof is observable busy, not a silent internal success.
            match super::loot_completion::reconcile_locked(&db, &world, character).await {
                Ok(()) => result,
                Err(error) => Err(error),
            }
        }).await;
        let _ = tx.send(result);
    });
    rx
}

/// The committed result of `commit`, mapped when the waiter is still there.
pub(crate) async fn committed(receiver: oneshot::Receiver<Result<SafetyLevel, CallError>>) -> Result<SafetyLevel, CallError> {
    receiver.await.map_err(|_| infinity_service::call::notify_error(messages::crimewatch::SAFETY_UNAVAILABLE))?
}

#[cfg(all(test, feature = "tests-combat"))]
mod tests;
