//! Service-owned lifecycle for accepted ship-clone installations.
//!
//! One owner per guest character keeps the complete original claim, its
//! pre-commit attempt evidence (the same-attempt native id and the created
//! witness) and the original participants until a definitive outcome.
//! `GetCloneState` and `AcceptShipCloneInstallation` resume the owner. Shutdown
//! takes one final pass inside main's existing flush budget.
//! Nothing here polls, and a guest with no owner costs no proof SQL.
//!
//! The database transaction stays the record of the fee and the clone. A
//! process that exits before a definitive outcome loses this in-memory owner;
//! the module never replays business writes to rebuild it, and it never infers
//! an outcome from the presence or absence of a clone row.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, Weak};
use tokio::sync::oneshot;
use tokio::task::{Id, JoinSet};
use crate::db::Db;
use infinity_sde::Sde;
use infinity_service::call::CallError;
use crate::space::clone_bays::InstallationClaim;
use crate::space::{NotifyTx, World};
use infinity_core::session::OnlineSession;

use super::InstallationWitness;

/// One accepted installation request, built from the authenticated RPC call.
#[derive(Clone)]
pub(in crate::services::clones) struct AcceptRequest {
    /// The connection that authenticated the request; the acceptance refuses a
    /// session that was replaced before the task ran, and the claim turn checks
    /// this sender is still the guest's live binding.
    pub expected: OnlineSession,
    pub sender: NotifyTx,
}

/// The shared resources an owner needs after its RPC returns.
#[derive(Clone)]
pub(in crate::services::clones) struct Resources {
    pub world: Arc<World>,
    pub db: Db,
    pub sde: Arc<Sde>,
}

/// How far one owner has progressed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::services::clones) enum Phase { Acquiring, Admitted, Attempt, Unresolved, Terminal }

/// The definitive classification of one owner's native evidence.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::services::clones) enum Resolution { Committed, Aborted, Unknown, EvidenceMissing, Pending, Busy }

/// What the native attempt evidence establishes about the business write.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::services::clones) enum History { NoBusinessWrite, Unknown, Committed, Aborted }

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(in crate::services::clones) enum AttemptStage { #[default] BeforeCapture, Captured, BodyReady }

/// One transaction attempt's evidence. Each runner attempt resets it, so a
/// retried attempt can never pair its own native id with the previous one's
/// created result.
#[derive(Default)]
pub(in crate::services::clones) struct Attempt {
    pub ordinal: u64,
    pub xid: Option<String>,
    pub witness: Option<InstallationWitness>,
    pub stage: AttemptStage,
}

/// What has already been delivered to one original connection.
#[derive(Clone, Copy, Default)]
pub(in crate::services::clones) struct Recipient {
    pub account: bool,
    pub done: bool,
    pub cache: bool,
    /// The original connection or actor is gone, so this UI delivery is over.
    pub abandoned: bool,
}

impl Recipient {
    pub(in crate::services::clones) fn complete(&self) -> bool {
        self.abandoned || (self.account && self.done && self.cache)
    }
}

/// Delivery progress for the two original participants.
#[derive(Clone, Copy, Default)]
pub(in crate::services::clones) struct Publication {
    pub target: Recipient,
    pub offerer: Recipient,
}

/// The participants and connections that accepted this installation. The
/// sender identifies the original connection: a replacement login has another
/// one and therefore never receives the old notices. The bindings are weak
/// observations of that connection. A strong binding would keep the connection
/// occupied and stop the replacement from logging in; a vanished binding is
/// not evidence that the installation rolled back.
#[derive(Clone)]
pub(in crate::services::clones) struct Original {
    pub offerer: i64,
    pub target: i64,
    pub ship: i64,
    pub offerer_session: OnlineSession,
    pub target_session: OnlineSession,
    pub offerer_sender: NotifyTx,
    pub target_sender: NotifyTx,
    pub offerer_binding: Weak<crate::space::containment::PilotBinding>,
    pub target_binding: Weak<crate::space::containment::PilotBinding>,
}

impl Original {
    /// The original connection, upgraded only for this check. Holding the
    /// strong binding across an await would keep a replacement from logging in.
    pub(in crate::services::clones) fn binding(&self, character: i64) -> Option<Arc<crate::space::containment::PilotBinding>> {
        if character == self.target { self.target_binding.upgrade() } else { self.offerer_binding.upgrade() }
    }
    pub(in crate::services::clones) fn sender(&self, character: i64) -> &NotifyTx {
        if character == self.target { &self.target_sender } else { &self.offerer_sender }
    }
}

pub(in crate::services::clones) struct OwnedData {
    pub phase: Phase,
    pub claim: Option<InstallationClaim>,
    pub original: Option<Original>,
    pub attempt: Attempt,
    pub history: History,
    /// Prepared effects of a commit whose dispatch has not finished. They stay
    /// here across the callback's await boundary so a cancelled run cannot lose
    /// a non-notification effect. `None` means nothing is outstanding.
    pub prepared: Option<crate::db::outbox::Outbox<super::super::CloneEffect>>,
    pub publication: Publication,
    /// The tracked task still executing for this owner; `None` after its
    /// `JoinSet` entry was reaped.
    pub running: Option<Id>,
    /// A resolver is inside `resolve_once`; producers do not start a second one.
    pub resolving: bool,
    /// The id of an actor action that was queued and has not reported back.
    /// While it is set no producer starts another actor action for this owner,
    /// so a cancelled task's late closure can never duplicate a claim/settle.
    pub step: Option<u64>,
    pub step_seq: u64,
    /// The last actor action was queued and then dropped unexecuted. Its claim
    /// or settlement never happened, so the next legal producer may continue.
    pub step_lost: bool,
    /// Why the tracked execution ended abnormally; the evidence itself stays.
    pub fault: Option<&'static str>,
    /// Prepared effects were taken for dispatch and that dispatch failed.
    /// `prepared: None` afterwards is not an empty success: the consumed
    /// effects cannot be reconstructed, so the responsibility stays pending.
    pub dispatch_unresolved: bool,
}

/// One guest's installation owner.
pub(in crate::services::clones) struct Owned {
    pub guest: i64,
    pub resources: Resources,
    pub data: Mutex<OwnedData>,
}

impl Owned {
    fn new(guest: i64, resources: Resources) -> Self {
        Self { guest, resources, data: Mutex::new(OwnedData {
            phase: Phase::Acquiring, claim: None, original: None, attempt: Attempt::default(),
            history: History::NoBusinessWrite, prepared: None, publication: Publication::default(),
            running: None, resolving: false, step: None, step_seq: 0, step_lost: false, fault: None,
            dispatch_unresolved: false,
        }) }
    }
}

/// A resumed owner's observed state.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::services::clones) enum ResumeResult { Absent, Running, Committed, Aborted, Unknown, Closing }

struct State {
    closed: bool,
    entries: HashMap<i64, Arc<Owned>>,
    tasks: JoinSet<()>,
    task_owners: HashMap<Id, Arc<Owned>>,
    /// Wakes the waiter of one exact task when that task is attributed.
    finished: HashMap<Id, oneshot::Sender<()>>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State {
    closed: false, entries: HashMap::new(), tasks: JoinSet::new(), task_owners: HashMap::new(), finished: HashMap::new(),
}));

/// The one admission to poll the service `JoinSet`. The guard is the poller.
/// Dropping it, including by cancelling the waiter, admits the next waiter.
/// It does not own or abort a task.
static REAPER: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

fn state() -> &'static Mutex<State> { &STATE }

pub(in crate::services::clones) fn lock(data: &Mutex<OwnedData>) -> MutexGuard<'_, OwnedData> {
    infinity_core::poison::lock_or_exit(data.lock())
}

/// Attribute one joined task to its owner. Only the same owner and the same run
/// id may clear or remove anything.
fn attribute(state: &mut State, id: Id, failed: bool) {
    if let Some(done) = state.finished.remove(&id) { let _ = done.send(()); }
    let Some(owner) = state.task_owners.remove(&id) else { return };
    let mut data = lock(&owner.data);
    if data.running != Some(id) { return; }
    data.running = None;
    if failed && data.fault.is_none() { data.fault = Some("installation run ended abnormally"); }
    let terminal = data.phase == Phase::Terminal;
    drop(data);
    if terminal && state.entries.get(&owner.guest).is_some_and(|row| Arc::ptr_eq(row, &owner)) {
        state.entries.remove(&owner.guest);
    }
}

/// Poll one ready tracked task. `None` means the set is empty, not that a
/// particular task finished. `Pending` has registered the caller's waker.
fn poll_join(state: &mut State, cx: &mut std::task::Context<'_>) -> std::task::Poll<Option<(Id, bool)>> {
    use std::task::Poll;
    match std::pin::Pin::new(&mut state.tasks).poll_join_next_with_id(cx) {
        Poll::Ready(Some(Ok((id, ())))) => Poll::Ready(Some((id, false))),
        Poll::Ready(Some(Err(error))) => Poll::Ready(Some((error.id(), true))),
        Poll::Ready(None) => Poll::Ready(None),
        Poll::Pending => Poll::Pending,
    }
}

/// Wait until this exact task is attributed. The async gate admits one poller.
/// A closed outcome channel is not completion: a panic is joined first.
pub(super) async fn joined(id: Id, answer: oneshot::Receiver<RunOutcome>, mut done: oneshot::Receiver<()>) -> Result<RunOutcome, ()> {
    let completed = {
        let drive = async {
            let _gate = REAPER.lock().await;
            std::future::poll_fn(|context| {
                let mut state = infinity_core::poison::lock_or_exit(state().lock());
                loop {
                    if !state.task_owners.contains_key(&id) { return std::task::Poll::Ready(Ok(())); }
                    match poll_join(&mut state, context) {
                        std::task::Poll::Ready(Some((finished, failed))) => attribute(&mut state, finished, failed),
                        std::task::Poll::Ready(None) => return std::task::Poll::Ready(Err(())),
                        std::task::Poll::Pending => return std::task::Poll::Pending,
                    }
                }
            }).await
        };
        tokio::pin!(drive);
        tokio::select! {
            biased;
            signal = &mut done => match signal { Ok(()) => Ok(()), Err(_) => drive.as_mut().await },
            result = &mut drive => result,
        }
    };
    completed?;
    answer.await.map_err(|_| ())
}

/// Join every task currently in the service set, attributing each result once.
async fn join_all() {
    let gate = REAPER.lock().await;
    std::future::poll_fn(|context| {
        let mut state = infinity_core::poison::lock_or_exit(state().lock());
        loop {
            match poll_join(&mut state, context) {
                std::task::Poll::Ready(Some((id, failed))) => attribute(&mut state, id, failed),
                std::task::Poll::Ready(None) => return std::task::Poll::Ready(()),
                std::task::Poll::Pending => return std::task::Poll::Pending,
            }
        }
    }).await;
    drop(gate);
}

/// Reap finished tracked executions. A definitive owner is dropped here; an
/// unresolved one keeps its evidence for the next legal producer.
fn reap(state: &mut State) {
    while let Some(joined_one) = state.tasks.try_join_next_with_id() {
        let (id, failed) = match joined_one { Ok((id, ())) => (id, false), Err(error) => (error.id(), true) };
        attribute(state, id, failed);
    }
}
/// A tracked run or a queued actor action still owns this installation.
fn busy(owned: &Arc<Owned>) -> bool {
    let data = lock(&owned.data);
    data.running.is_some() || data.step.is_some()
}


/// The kind of tracked run. Every run that may resolve an owner is a real task
/// in this service's `JoinSet`, so cancellation cannot lose it and shutdown can
/// join it.
enum Run {
    Accept { request: AcceptRequest, now: i64 },
    Resume,
}

/// Register one run under the state lock and start its tracked task. The
/// oneshot carries the outcome and is not task completion: a caller that drops
/// it leaves the tracked run and its evidence in place.
fn schedule(state: &mut State, owned: &Arc<Owned>, run: Run) -> (Id, oneshot::Receiver<RunOutcome>, oneshot::Receiver<()>) {
    let (reply, answer) = oneshot::channel();
    let task_owned = Arc::clone(owned);
    let handle = state.tasks.spawn(async move {
        let outcome = match run {
            Run::Accept { request, now } => super::accept_body(&task_owned, request, now).await,
            Run::Resume => super::resume_body(&task_owned).await,
        };
        // Still inside the `JoinSet` here. The service reaps this task only
        // after it returns, so this send is not the run's completion.
        let _ = reply.send(outcome);
    });
    (handle.id(), answer, register(state, owned, handle.id()))
}
fn register(state: &mut State, owned: &Arc<Owned>, id: Id) -> oneshot::Receiver<()> {
    let (finished, done) = oneshot::channel();
    lock(&owned.data).running = Some(id);
    state.task_owners.insert(id, Arc::clone(owned));
    state.finished.insert(id, finished);
    done
}

/// Accept one authenticated request and reply with its real outcome.
///
/// The owner is registered inside the state lock before the first await, so a
/// cancelled RPC future cannot drop a claim the actor already minted: the claim
/// is stored by the actor turn itself and the tracked task keeps running.
/// An old owner that this request proves aborted is reaped here, and the same
/// request then claims a fresh invitation under the same admission rules.
pub(in crate::services::clones) async fn accept(
    world: Arc<World>, db: Db, sde: Arc<Sde>, request: AcceptRequest, now: i64,
) -> Result<(), CallError> {
    let guest = request.expected.character_id;
    if guest <= 0 { return Err(super::unavailable()); }
    let mut continued = false;
    loop {
        let (task, answer, done, existing) = {
            let mut state = infinity_core::poison::lock_or_exit(state().lock());
            if state.closed { return Err(super::unavailable()); }
            reap(&mut state);
            match state.entries.get(&guest).cloned() {
                Some(owner) if busy(&owner) => return Err(super::unavailable()),
                Some(owner) => {
                    let (task, answer, done) = schedule(&mut state, &owner, Run::Resume);
                    (task, answer, done, Some(owner))
                }
                None => {
                    let owned = Arc::new(Owned::new(guest, Resources { world: Arc::clone(&world), db: db.clone(), sde: Arc::clone(&sde) }));
                    state.entries.insert(guest, Arc::clone(&owned));
                    let (task, answer, done) = schedule(&mut state, &owned, Run::Accept { request: request.clone(), now });
                    (task, answer, done, None)
                }
            }
        };
        // The answer names the outcome. `done` completes when this exact task
        // is reaped, including by another producer.
        let outcome = match joined(task, answer, done).await { Ok(outcome) => outcome, Err(()) => return Err(super::unavailable()) };
        match outcome {
            RunOutcome::Accepted => return Ok(()),
            RunOutcome::Refused(error) => return Err(error),
            // This explicit request proved the old installation aborted, and
            // that run has been reaped. The same request may claim once more
            // unless acceptance closed or another owner won the guest.
            RunOutcome::Resumed(Resolution::Aborted) if existing.is_some() && !continued => { continued = true; }
            RunOutcome::Resumed(Resolution::Committed) if existing.is_some() => return Ok(()),
            _ => return Err(super::unavailable()),
        }
    }
}

/// Resume a guest at a legal RPC boundary through a tracked run. With no owner
/// this costs no SQL.
pub(in crate::services::clones) async fn resume_guest(world: &Arc<World>, guest: i64) -> ResumeResult {
    let scheduled = {
        let mut state = infinity_core::poison::lock_or_exit(state().lock());
        if !state.entries.contains_key(&guest) { return ResumeResult::Absent; }
        reap(&mut state);
        if state.closed { return if state.entries.contains_key(&guest) { ResumeResult::Closing } else { ResumeResult::Absent }; }
        match state.entries.get(&guest).cloned() {
            None => return ResumeResult::Absent,
            Some(owner) if busy(&owner) => return ResumeResult::Running,
            Some(owner) => {
                if !Arc::ptr_eq(world, &owner.resources.world) { return ResumeResult::Absent; }
                Some(schedule(&mut state, &owner, Run::Resume))
            }
        }
    };
    let Some((task, answer, done)) = scheduled else { return ResumeResult::Absent };
    match joined(task, answer, done).await {
        Ok(RunOutcome::Resumed(Resolution::Committed)) => ResumeResult::Committed,
        Ok(RunOutcome::Resumed(Resolution::Aborted)) => ResumeResult::Aborted,
        Ok(_) => ResumeResult::Unknown,
        Err(()) => ResumeResult::Unknown,
    }
}

/// What one tracked run established.
pub(in crate::services::clones) enum RunOutcome { Accepted, Refused(CallError), Resumed(Resolution) }

/// Stop accepting new installations. Accepted owners and their evidence stay.
pub fn close_acceptance() {
    infinity_core::poison::lock_or_exit(state().lock()).closed = true;
}

/// One bounded final pass inside main's existing shutdown budget.
/// The `JoinSet` stays in the service state, so a cancelled drain future leaves
/// the owned tasks running for the runtime's lifetime. A completed task wakes
/// this future through `poll_join_next_with_id`; nothing polls or notifies.
pub async fn drain() -> Result<(), DrainFailure> {
    {
        let mut state = infinity_core::poison::lock_or_exit(state().lock());
        state.closed = true;
        reap(&mut state);
    }
    join_all().await;
    // One resolver run per remaining owner, still tracked in this service.
    let owners: Vec<Arc<Owned>> = { infinity_core::poison::lock_or_exit(state().lock()).entries.values().cloned().collect() };
    let mut reasons: Vec<&'static str> = Vec::new();
    for owned in &owners {
        let (running, step, fault) = { let data = lock(&owned.data); (data.running.is_some(), data.step.is_some(), data.fault) };
        if running || step { reasons.push("task did not finish inside the shutdown budget"); continue; }
        if let Some(fault) = fault { reasons.push(fault); }
        let scheduled = {
            let mut state = infinity_core::poison::lock_or_exit(state().lock());
            if !state.closed { None } else { Some(schedule(&mut state, owned, Run::Resume)) }
        };
        let Some((task, answer, done)) = scheduled else { continue };
        match joined(task, answer, done).await {
            Ok(RunOutcome::Resumed(Resolution::Committed | Resolution::Aborted)) => {}
            Ok(RunOutcome::Resumed(Resolution::Unknown)) => reasons.push("native attempt outcome unknown"),
            Ok(RunOutcome::Resumed(Resolution::EvidenceMissing)) => reasons.push("committed without result evidence"),
            Ok(RunOutcome::Resumed(Resolution::Pending)) => reasons.push("publication or settlement still pending"),
            Ok(RunOutcome::Resumed(Resolution::Busy)) => reasons.push("resolver still running at shutdown"),
            Ok(RunOutcome::Accepted) => {}
            Ok(RunOutcome::Refused(_)) => reasons.push("resume refused"),
            Err(()) => reasons.push("resolver task ended without an answer"),
        }
    }
    // The final passes are real tracked runs as well; join and attribute them
    // so a finished owner is reaped and a panic is reported.
    join_all().await;
    let remaining = {
        let state = infinity_core::poison::lock_or_exit(state().lock());
        state.entries.values().filter(|owned| lock(&owned.data).phase != Phase::Terminal).count()
    };
    if reasons.is_empty() && remaining == 0 { Ok(()) } else { Err(DrainFailure { owners: owners.len(), remaining, reasons }) }
}

/// Memory-only diagnostics for main's timeout path.
pub fn unfinished() -> Unfinished {
    let state = infinity_core::poison::lock_or_exit(state().lock());
    Unfinished { owners: state.entries.values().filter(|owned| lock(&owned.data).phase != Phase::Terminal).count() }
}

#[derive(Debug)]
pub struct DrainFailure {
    pub owners: usize,
    pub remaining: usize,
    pub reasons: Vec<&'static str>,
}

impl std::fmt::Display for DrainFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "clone installation drain incomplete: {} owners, {} unresolved, {}", self.owners, self.remaining, self.reasons.join("; "))
    }
}

impl std::error::Error for DrainFailure {}

#[derive(Debug)]
pub struct Unfinished { pub owners: usize }

impl std::fmt::Display for Unfinished {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} clone installation owners unresolved", self.owners)
    }
}

/// Dispose of an owner whose request was refused before any business write.
/// A resident claim is never dropped here: it may belong to this actor and must
/// go through the actor settlement instead.
pub(in crate::services::clones) fn abandon(owned: &Arc<Owned>) {
    let mut data = lock(&owned.data);
    if data.claim.is_some() { return }
    data.phase = Phase::Terminal;
    data.history = History::NoBusinessWrite;
}
/// Reserve the next actor action. A producer that finds one already outstanding
/// must not enqueue a second claim or settlement for this owner.
pub(in crate::services::clones) fn begin_step(owned: &Arc<Owned>) -> Option<u64> {
    let mut data = lock(&owned.data);
    if data.step.is_some() { return None }
    data.step_seq = data.step_seq.checked_add(1)?;
    data.step = Some(data.step_seq);
    data.step_lost = false;
    data.step
}

/// The actor turn finished this action. A later action's id is left alone, so
/// a closure that ran after its owner moved on cannot clear the successor.
pub(in crate::services::clones) fn end_step(owned: &Arc<Owned>, step: u64) {
    let mut data = lock(&owned.data);
    if data.step == Some(step) { data.step = None; }
}

/// The queued actor job was dropped before its turn. The owner's claim and
/// evidence stay; only this outstanding action is released.
pub(in crate::services::clones) fn lose_step(owned: &Arc<Owned>, step: u64) {
    let mut data = lock(&owned.data);
    if data.step == Some(step) {
        data.step = None;
        data.step_lost = true;
    }
}

/// Drop guard carried inside one actor job. It records the drop when the job
/// leaves the mailbox unexecuted; the actor turn disarms it after storing the
/// result, so a completed action is not reported lost.
pub(in crate::services::clones) struct StepGuard { owned: Arc<Owned>, step: u64, live: bool }

impl StepGuard {
    pub(in crate::services::clones) fn arm(owned: &Arc<Owned>, step: u64) -> Self {
        Self { owned: Arc::clone(owned), step, live: true }
    }
    pub(in crate::services::clones) fn disarm(&mut self) { self.live = false; }
}

impl Drop for StepGuard {
    fn drop(&mut self) { if self.live { lose_step(&self.owned, self.step); } }
}

/// Record a known settlement on the owner and drop it from the table when it is
/// the terminal disposition.
pub(in crate::services::clones) fn finish(owned: &Arc<Owned>) {
    lock(&owned.data).phase = Phase::Terminal;
}

#[cfg(all(test, feature = "tests-ships"))]
mod tests;
