//! The one pending loot-theft consequence a persistent take may owe.
//! An admitted unauthorized take claims the character's single slot before
//! its business transaction runs; the owned task then proves or seals its
//! commit under the same `dao::progress` fence and source the attempt itself
//! wrote. A proven commit publishes only the original frozen suspect
//! deadline, never a fresh duration, before the slot clears. A sealed
//! Unknown stays observable until one explicit proof entry
//! (`GetClientStates`, the shared `SetSafetyLevel` writer or the next risky
//! take admission) settles it; a cancelled caller drops only its waiter,
//! and logout keeps while restart discards the obligation like every other
//! Crimewatch timer.

use super::{control::TimerKind, safety, state, timers}; use infinity_service::call::CallError;
use infinity_core::time::filetime_now;
use crate::db::{outbox::{Outbox, SourceKey}, Db};
use crate::lua::events::GameEvent;
use std::future::Future;
use std::sync::{Arc, Mutex};
use infinity_core::poison::lock_or_exit;
use crate::space::World;

/// Source-key namespace of the take attempt's journal row.
const NAMESPACE: &str = "business";

/// The slot's own lifecycle: an active owner is `Executing`; only the owner
/// itself may seal the attempt `Unknown` once its transaction's commit is
/// genuinely ambiguous.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LootStatus { Executing, Unknown }

/// One admitted risky take's completion obligation: the frozen source
/// receipt, the original fixed suspect deadline and the live status.
/// No inventory copy and no second claim is retained.
pub(crate) struct PendingLootConsequence {
    /// Character this obligation belongs to.
    character: i64,
    /// The business source key this attempt's `ItemsMoved` journals under.
    key: String,
    /// The exact expected event, bound inside the attempt's transaction once
    /// the real moved ID exists and before the journal stages.
    expected: Mutex<Option<GameEvent>>,
    /// Absolute FILETIME suspect deadline frozen at admission.
    deadline: i64,
    status: Mutex<LootStatus>,
    /// Post-commit witness: the dispatch step records the real committed
    /// item answer once the transaction provably committed. `None` means no
    /// commit is witnessed; a notification failure after commit can never
    /// turn this back into a rollback.
    witness: Mutex<Option<Option<i64>>>,
}

impl PendingLootConsequence {
    /// The full business source key the attempt's journal and fence share.
    pub(crate) fn key(&self) -> String { format!("LootTaken:{}", self.key) }

    /// A unique-per-attempt source key: serialized same-character slots make
    /// the frozen admission timestamp and item unambiguous across restarts.
    fn new(character: i64, item: i64, deadline: i64) -> Self {
        static NONCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nonce = NONCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self {
            character,
            key: format!("{character}/{item}/{}/{nonce}", filetime_now()),
            expected: Mutex::new(None),
            deadline,
            status: Mutex::new(LootStatus::Executing),
            witness: Mutex::new(None),
        }
    }

    /// Bind this attempt's exact `ItemsMoved` inside its transaction, before
    /// the journal stages. A demonstrably rolled-back retry refreshes the
    /// freshly allocated ID; a sealed receipt is never overwritten.
    pub(crate) fn expect(&self, event: GameEvent) {
        if *lock_or_exit(self.status.lock()) == LootStatus::Executing {
            *lock_or_exit(self.expected.lock()) = Some(event);
        }
    }

    /// The attempt's current expected event, when already bound.
    pub(crate) fn expected_event(&self) -> Option<GameEvent> {
        lock_or_exit(self.expected.lock()).clone()
    }

    /// A demonstrably not-journaled transaction attempt starts unbound:
    /// the rolled-back attempt's bound event is stale work, never a
    /// receipt. Called only after the attempt's own settled-fence read
    /// proves no journal row exists; the sealed-Unknown proof path never
    /// reaches it.
    pub(crate) fn begin_attempt(&self) {
        if *lock_or_exit(self.status.lock()) == LootStatus::Executing {
            *lock_or_exit(self.expected.lock()) = None;
        }
    }

    /// A SourceKey view of the frozen receipt for the shared canonical proof.
    pub(crate) fn source_key(&self) -> SourceKey {
        SourceKey::canonical("LootTaken", &self.key, 0)
    }

    /// Seal the attempt while it is still the character's slot. Dropping the
    /// owner after an ambiguous commit leaves the same observable state.
    fn seal(&self) {
        *lock_or_exit(self.status.lock()) = LootStatus::Unknown;
    }

    /// The slot's observable state for `control::snapshot` and the proof
    /// entries: `true` means sealed Unknown awaiting its one proof.
    pub(crate) fn unknown(&self) -> bool {
        *lock_or_exit(self.status.lock()) == LootStatus::Unknown
    }

    /// Record the dispatch step's post-commit answer: the real item the
    /// committed transaction produced (or `None` for a no-item commit).
    /// Called inside the dispatch, after the commit is already durable.
    pub(crate) fn mark_committed(&self, item: Option<i64>) {
        *lock_or_exit(self.witness.lock()) = Some(item);
    }

    /// The witnessed committed item answer when the dispatch recorded one.
    pub(crate) fn committed_witness(&self) -> Option<Option<i64>> {
        *lock_or_exit(self.witness.lock())
    }
}

/// Guard marking the owned task's orderly finish: a panic or an aborted
/// task leaves the same sealed state a proven ambiguous commit does.
struct Owner { pending: Arc<PendingLootConsequence>, done: bool }
impl Drop for Owner {
    fn drop(&mut self) {
        if !self.done { self.pending.seal(); }
    }
}

/// `fitting::CHARGES_SETTLING` is the shared "try again shortly" refusal.
fn busy() -> CallError { infinity_service::call::notify_error(infinity_core::messages::fitting::CHARGES_SETTLING) }

fn slot(character: i64) -> Option<Arc<PendingLootConsequence>> {
    state().pilots.get(&character).and_then(|pilot| pilot.pending_loot.clone())
}

fn install(character: i64, pending: Arc<PendingLootConsequence>) {
    let mut st = state();
    st.pilots.entry(character).or_default().pending_loot = Some(pending);
}

/// Clear the slot only while it still holds this exact obligation.
fn clear(character: i64, pending: &Arc<PendingLootConsequence>) {
    let mut st = state();
    if let Some(pilot) = st.pilots.get_mut(&character) {
        if pilot.pending_loot.as_ref().is_some_and(|slot| Arc::ptr_eq(slot, pending)) {
            pilot.pending_loot = None;
        }
    }
}

/// Publish the original suspect deadline when it is still in the future.
/// An expired deadline produces no flag and no notice.
async fn publish_deadline(world: &Arc<World>, character: i64, deadline: i64) {
    if deadline > filetime_now() {
        timers::set(world, character, TimerKind::Suspect, deadline, true).await;
    }
}

/// One explicit proof entry: the owned task acquires the character's
/// existing publication gate once, then performs the single locked proof.
/// `GetClientStates`, the unique safety setter and risky take admission
/// are the only callers.
pub(crate) async fn reconcile_pending_loot(db: &Db, world: &Arc<World>, character: i64) -> Result<(), CallError> {
    let (db, world) = (db.clone(), world.clone());
    super::law::owned(async move {
        let gate = safety::gate(character);
        let _held = gate.lock().await;
        reconcile_locked(&db, &world, character).await
    }).await
}

/// The locked proof: the caller already holds the character's gate. An
/// active owner is busy without any source query; a sealed Unknown is
/// proved once under its own fence and never replays the business write.
/// `Ok` means the slot is free; `Err` leaves an honest busy/Unknown.
pub(crate) async fn reconcile_locked(db: &Db, world: &Arc<World>, character: i64) -> Result<(), CallError> {
    let Some(pending) = slot(character) else { return Ok(()) };
    if !pending.unknown() { return Err(busy()) }
    prove_locked(db, world, pending).await.map(|_| ())
}

/// The disposition one proof established about the slot.
pub(crate) enum Proven { Committed, RolledBack }

/// Under the held gate: re-verify the slot is still this same sealed
/// obligation before the fenced source read, then settle it. `None` means
/// the slot already left (nothing to settle); `Err` keeps it sealed.
async fn prove_locked(db: &Db, world: &Arc<World>, pending: Arc<PendingLootConsequence>) -> Result<Option<Proven>, CallError> {
    let character = pending.character;
    if !slot(character).is_some_and(|slot| Arc::ptr_eq(&slot, &pending)) || !pending.unknown() { return Ok(None) }
    let key = pending.key();
    let stored = db.transaction(
        move |tx, _: &mut Outbox<()>| {
            let key = key.clone();
            Box::pin(async move {
                crate::dao::progress::fence_source(tx, &key).await.map_err(infinity_service::call::db_err)?;
                crate::dao::progress::source(tx, NAMESPACE, &key).await.map_err(infinity_service::call::db_err)
            })
        },
        |stored, _| async move { Ok::<_, CallError>(stored) },
    ).await;
    let committed = match stored {
        Ok(Some(envelope)) => match pending.expected_event() {
            // The same source carrying any other event is a contradiction:
            // the slot stays sealed Unknown rather than claiming a rollback.
            Some(event) => if crate::progress::receipt_matches(&envelope, &pending.source_key(), &event)? { true } else { return Err(busy()) },
            // A bound attempt with no expected event never journaled: the
            // stored source belongs to a different operation entirely.
            None => return Err(CallError::Internal(anyhow::anyhow!("loot consequence receipt missing its expected event"))),
        },
        Ok(None) => false,
        // A failed read proves nothing: the slot stays sealed Unknown.
        Err(error) => return Err(error),
    };
    // Recheck identity and status under the gate before the terminal write.
    if !slot(character).is_some_and(|slot| Arc::ptr_eq(&slot, &pending)) || !pending.unknown() { return Ok(None) }
    if committed {
        publish_deadline(world, character, pending.deadline).await;
    }
    clear(character, &pending);
    Ok(Some(if committed { Proven::Committed } else { Proven::RolledBack }))
}

/// Wrap one owned risky business attempt. The claim itself runs inside
/// this task: under the character's gate it proves any sealed predecessor,
/// installs the fresh obligation and hands it its `Owner` marker before the
/// gate releases, so a dropped caller waiter cancels nothing and the
/// business body's `committed`/`settle_error` paths re-acquire the same
/// gate themselves. `body` runs the real transaction work; an ambiguous
/// result gets its one same-source proof. The result the waiter sees stays
/// honest: a proven commit is the committed fact the caller supplies, a
/// proven rollback is the original error, an undecidable outcome is busy.
pub(crate) async fn settle<T, Fut>(
    db: &Db, world: &Arc<World>, character: i64, item: i64, deadline: i64,
    body: impl FnOnce(Arc<PendingLootConsequence>) -> Fut,
    committed_fact: impl FnOnce(&Arc<PendingLootConsequence>) -> T,
) -> Result<T, CallError>
where
    Fut: Future<Output = Result<T, CallError>>,
{
    let (pending, mut owner) = {
        let gate = safety::gate(character);
        let held = gate.lock().await;
        // The locked proof of any sealed predecessor runs inside this same
        // owned task: a cancelled caller releases no gate mid-proof, and the
        // fresh slot installs before the gate ever releases.
        reconcile_locked(db, world, character).await?;
        let pending = Arc::new(PendingLootConsequence::new(character, item, deadline));
        let owner = Owner { pending: pending.clone(), done: false };
        install(character, pending.clone());
        drop(held);
        (pending, owner)
    };
    match crate::runtime_watchdog::watch("crimewatch", "loot_take", body(pending.clone())).await {
        Ok(value) => { owner.done = true; Ok(value) }
        Err(error) => match settle_error(db, world, pending.clone(), error).await {
            SettleError::Committed => { owner.done = true; Ok(committed_fact(&pending)) }
            SettleError::RolledBack(error) => { owner.done = true; Err(error) }
            SettleError::Unknown => Err(busy()),
        },
    }
}

/// What a failed business attempt's proof established.
enum SettleError {
    /// The attempt provably committed; the caller answers with the committed
    /// fact, not the original error.
    Committed,
    /// The attempt provably rolled back; the original error stands.
    RolledBack(CallError),
    /// The outcome is undecidable; the slot stays sealed Unknown and the
    /// caller reports busy.
    Unknown,
}

/// Seal the task's ambiguous outcome and prove it once, still as the slot's
/// own owner. A proven commit publishes the original deadline; a proven
/// rollback clears without consequence; anything else stays sealed Unknown.
async fn settle_error(db: &Db, world: &Arc<World>, pending: Arc<PendingLootConsequence>, error: CallError) -> SettleError {
    pending.seal();
    // The dispatch already witnessed a durable commit: a post-commit
    // notification error never re-reports it as a rollback.
    if pending.committed_witness().is_some() { return SettleError::Committed; }
    let gate = safety::gate(pending.character);
    let _held = gate.lock().await;
    match prove_locked(db, world, pending.clone()).await {
        Ok(Some(Proven::Committed)) => SettleError::Committed,
        Ok(Some(Proven::RolledBack)) => SettleError::RolledBack(error),
        Ok(None) if pending.committed_witness().is_some() => SettleError::Committed,
        Ok(None) => match slot(pending.character) {
            // The slot settled while the proof ran: the original
            // transaction's own result stands.
            None => SettleError::RolledBack(error),
            Some(slot) if !Arc::ptr_eq(&slot, &pending) => SettleError::RolledBack(error),
            Some(_) => SettleError::Unknown,
        },
        Err(_) => SettleError::Unknown,
    }
}

/// A committed attempt's terminal step, run inside the transaction's
/// dispatch before the movement notices: the still-installed obligation
/// records the real committed item answer, publishes the original suspect
/// deadline only when the bound take was actually unauthorized, and clears
/// the slot once either way. A changed slot identity never resurrects
/// anything.
pub(crate) async fn committed(world: &Arc<World>, pending: &Arc<PendingLootConsequence>, committed_item: Option<i64>) {
    let gate = safety::gate(pending.character);
    let _held = gate.lock().await;
    if !slot(pending.character).is_some_and(|slot| Arc::ptr_eq(&slot, pending)) { return; }
    pending.mark_committed(committed_item);
    // Cheap existence read on the private slot, lock released before the await:
    // the rare proof path still clones the bound event through expected_event.
    let owed = lock_or_exit(pending.expected.lock()).is_some();
    if owed {
        publish_deadline(world, pending.character, pending.deadline).await;
    }
    clear(pending.character, pending);
}


#[cfg(all(test, feature = "tests-combat"))]
mod tests;
