//! One World-held owner for cold fighter load, unload, launch, completion and
//! the physical Landing start. Admission, the retained attempt and the child
//! handle are registered under one standard mutex before the waiter returns.
//! The driver is a retained JoinHandle. It polls children without holding that
//! mutex across the wait.
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use tokio::sync::{oneshot, Notify};
use tokio::task::{Id, JoinHandle, JoinSet};

use infinity_storage::dao::transaction_attempt::{self, AttemptStatus};
use crate::db::{outbox::Outbox, Db, Transaction};
use infinity_service::call::{notify_error, CallError};
use crate::space::World;

use super::lifecycle::{self, Completion, OwnedTask};
mod custody;
mod return_capture;
mod terminal;
use return_capture::{ReturnCapture, ReturnWriteGuards};

/// A cold request accepted by one carrier hull.
#[derive(Clone)]
pub(super) enum Request {
    Load { identity: infinity_service::identity::Identity, fighter: i64, flag: i64, policy: crate::lua::content::PinnedPolicy },
    Unload { identity: infinity_service::identity::Identity, flag: i64 },
    Complete { task: OwnedTask, internal: bool },
    Launch { identity: infinity_service::identity::Identity, tubes: Arc<[i64]> },
    /// Real physical contact that starts the authored one-second Landing.
    BeginLanding { identity: infinity_service::identity::Identity, fighter: i64, tube: i64 },
    /// Terminate control of one controlled in-space squadron.
    Abandon { identity: infinity_service::identity::Identity, fighter: i64 },
    /// Take physical custody of one abandoned in-space squadron into a legal hold.
    Scoop { identity: infinity_service::identity::Identity, fighter: i64, flag: i64 },
}

#[derive(Clone)]
pub(super) enum Answer { Inventory(Option<super::Bound>), Launched(Arc<Vec<super::Bound>>), Deadline(Completion), Custody }
#[derive(PartialEq)]
enum ChildKind { Business, Publication { abort: bool } }
pub(super) enum BusinessStep { Finished, PendingLoss }
enum ChildResult { Business(Result<BusinessStep, CallError>), Publication(Result<(), CallError>) }
pub(super) enum ReturnStatus { PendingLoss, Ready, Refused }

enum Input {
    Inventory {
        root: infinity_storage::dao::items::fighters::LockedItem,
        source: i64,
        item: infinity_storage::dao::items::fighters::LockedItem,
        tube: Option<infinity_storage::dao::fighters::tubes::Tube>,
        squadron: Option<infinity_storage::dao::fighters::Squadron>,
        roster: Option<Arc<super::inventory::ColdRoster>>,
        amount: i64,
    },
    TopUp {
        root: infinity_storage::dao::items::fighters::LockedItem,
        source: infinity_storage::dao::items::loading::Item,
        source_roster: Option<Arc<super::inventory::ColdRoster>>,
        target: infinity_storage::dao::items::loading::Item,
        target_tube: infinity_storage::dao::fighters::tubes::Tube,
        target_roster: Arc<super::inventory::ColdRoster>,
        moved: i64,
    },
    Launch { root: infinity_storage::dao::items::fighters::LockedItem, system: i64, admitted: Arc<Vec<i64>>, tasks: Arc<Vec<OwnedTask>>, position: [f64; 3] },
    Completion { task: OwnedTask, system: Option<i64>, prepared: Option<crate::space::fighters::InstallSlot>, control: Option<crate::space::fighters::ControlIntent>, affiliation: Option<(i64, i64)>, snapshot: Option<([f64; 3], Vec<crate::services::effects::projection::Projection>, Vec<crate::services::effects::projection::Projection>, Vec<infinity_dogma::runtime::RuntimeModifierSource>)>, gate: Option<tokio::sync::OwnedMutexGuard<()>>, returning: Option<ReturnCapture>, refuel: Option<super::returning::RefuelWritten> },
    /// The one non-clone physical claim and its retained write guards. The
    /// claim is created inside the actor turn and moves to the seal exactly once.
    Start {
        claim: Option<crate::space::fighters::movement::LandingContact>,
        released: Option<crate::space::fighters::movement::ReleasedLandingContact>,
        guards: Option<ReturnWriteGuards>,
    },
    /// The retained no-contact capture of an Abandon or Scoop attempt.
    Custody { capture: Option<super::custody::CustodyCapture> },
}

struct Issuance { squadron: i64, roster: i64, first: i64, count: i64, completed: i64 }


pub(super) struct Seal {
    pub answer: Answer,
    pub notices: Outbox,
    committed: bool,
    _input: Input,
    _task: Option<OwnedTask>,
    _split_id: Option<i64>,
    _relocations: Option<Arc<Vec<super::inventory::Relocation>>>,
    _issuance: Option<Issuance>,
}

pub(super) struct Live {
    request: Request,
    db: Db,
    world: std::sync::Weak<World>,
    xid: Mutex<Option<String>>,
    input: Mutex<Option<Input>>,
    split_id: Mutex<Option<i64>>,
    issuance: Mutex<Option<Issuance>>,
    relocations: Mutex<Option<Arc<Vec<super::inventory::Relocation>>>>,
    task: Mutex<Option<OwnedTask>>,
    seal: Mutex<Option<Seal>>,
    result: Mutex<Option<Result<Answer, CallError>>>,
    reply: Mutex<Option<oneshot::Sender<Result<Answer, CallError>>>>,
    #[cfg(all(test, feature = "tests-services"))]
    publication_gate: Mutex<Option<tests::PublicationGate>>,
}

impl Live {
    pub(super) fn retain_refuel(&self, expected: &OwnedTask, written: super::returning::RefuelWritten) -> Result<(), super::returning::RefuelWritten> {
        let mut input = infinity_core::poison::lock_or_exit(self.input.lock());
        match input.as_mut() {
            Some(Input::Completion { task, refuel, returning: None, .. })
                if task == expected && task.task == lifecycle::Task::Refuelling && refuel.is_none() && written.matches_task(task) => {
                    *refuel = Some(written);
                    Ok(())
                }
            _ => { drop(input); Err(written) }
        }
    }

    /// Atomically admit the original physical claim into this turn. A refusal
    /// hands the claim and guards back so the caller can release them in the
    /// same actor turn; once stored, the lane owns their cleanup.
    pub(in crate::services::fighters::owned) fn retain_start(
        &self,
        claim: crate::space::fighters::movement::LandingContact,
        guards: ReturnWriteGuards,
    ) -> Result<(), (crate::space::fighters::movement::LandingContact, ReturnWriteGuards)> {
        let mut input = infinity_core::poison::lock_or_exit(self.input.lock());
        let xid = infinity_core::poison::lock_or_exit(self.xid.lock());
        let seal = infinity_core::poison::lock_or_exit(self.seal.lock());
        let accepted = match input.as_mut() {
            Some(Input::Start { claim: slot, released, guards: slot_guards })
                if slot.is_none() && released.is_none() && slot_guards.is_none() && xid.is_none() && seal.is_none() => {
                    *slot = Some(claim);
                    *slot_guards = Some(guards);
                    return Ok(());
                }
            _ => (claim, guards),
        };
        drop(seal);
        drop(xid);
        drop(input);
        Err(accepted)
    }


    pub(super) fn retain_prepared(&self, prepared: super::prepare::Prepared) -> bool {
        match infinity_core::poison::lock_or_exit(self.input.lock()).as_mut() {
            Some(Input::Completion { prepared: slot, .. }) => { *slot = Some(crate::space::fighters::InstallSlot::new(prepared)); true }
            _ => false,
        }
    }
    pub(super) fn retain_snapshot(&self, snapshot: ([f64; 3], Vec<crate::services::effects::projection::Projection>, Vec<crate::services::effects::projection::Projection>, Vec<infinity_dogma::runtime::RuntimeModifierSource>)) -> bool {
        match infinity_core::poison::lock_or_exit(self.input.lock()).as_mut() {
            Some(Input::Completion { snapshot: slot, .. }) => { *slot = Some(snapshot); true }
            _ => false,
        }
    }
    pub(super) fn retain_control(&self, control: crate::space::fighters::ControlIntent) -> bool {
        match infinity_core::poison::lock_or_exit(self.input.lock()).as_mut() { Some(Input::Completion { control: slot, .. }) => { *slot = Some(control); true } _ => false }
    }
    pub(super) fn control(&self) -> Option<crate::space::fighters::ControlIntent> {
        match infinity_core::poison::lock_or_exit(self.input.lock()).as_ref() { Some(Input::Completion { control, .. }) => control.clone(), _ => None }
    }
    pub(super) fn retain_affiliation(&self, affiliation: (i64, i64)) -> bool { match infinity_core::poison::lock_or_exit(self.input.lock()).as_mut() { Some(Input::Completion { affiliation: slot, .. }) => { *slot = Some(affiliation); true } _ => false } }
    pub(super) fn affiliation(&self) -> Option<(i64, i64)> { match infinity_core::poison::lock_or_exit(self.input.lock()).as_ref() { Some(Input::Completion { affiliation, .. }) => *affiliation, _ => None } }
    pub(super) fn take_snapshot(&self) -> Option<(i64, ([f64; 3], Vec<crate::services::effects::projection::Projection>, Vec<crate::services::effects::projection::Projection>, Vec<infinity_dogma::runtime::RuntimeModifierSource>))> {
        let mut input = infinity_core::poison::lock_or_exit(self.input.lock());
        let Some(Input::Completion { system: Some(system), snapshot, gate: Some(_), .. }) = input.as_mut() else { return None; };
        let system = *system;
        snapshot.take().map(|snapshot| (system, snapshot))
    }
    pub(super) fn completion_system(&self) -> Option<i64> {
        infinity_core::poison::lock_or_exit(self.seal.lock()).as_ref().and_then(|seal| match &seal._input { Input::Completion { returning: Some(capture), .. } => Some(capture.system), Input::Custody { capture: Some(capture), .. } => Some(capture.system), Input::Completion { prepared: Some(slot), .. } => slot.system().ok(), _ => None })
    }
    pub(super) fn returning_publication(&self) -> bool {
        infinity_core::poison::lock_or_exit(self.seal.lock()).as_ref().is_some_and(|seal| matches!(&seal._input, Input::Completion { returning: Some(_), .. }))
    }
    pub(super) fn terminal_return(&self) -> bool {
        infinity_core::poison::lock_or_exit(self.seal.lock()).as_ref().is_some_and(|seal| matches!(&seal._input,
            Input::Completion { returning: Some(capture), .. } if capture.terminal.is_some()))
    }
    pub(super) fn retain_gate(&self, captured_system: i64, gate: tokio::sync::OwnedMutexGuard<()>) -> bool { match infinity_core::poison::lock_or_exit(self.input.lock()).as_mut() { Some(Input::Completion { system, gate: slot, .. }) if system.is_none() && slot.is_none() => { *system = Some(captured_system); *slot = Some(gate); true } _ => false } }
    pub(super) fn launch_publication(&self) -> bool {
        infinity_core::poison::lock_or_exit(self.seal.lock()).as_ref().is_some_and(|seal| matches!(&seal._input, Input::Completion { prepared: Some(slot), .. } if !slot.installed()))
    }
    pub(super) fn prepared_identity(&self) -> Option<(i64, i32)> {
        let seal = infinity_core::poison::lock_or_exit(self.seal.lock());
        seal.as_ref().and_then(|seal| match &seal._input { Input::Completion { prepared, .. } => prepared.as_ref(), _ => None }).and_then(crate::space::fighters::InstallSlot::identity)
    }
    pub(super) fn attach_law(&self, law: crate::space::combat::law::LawInputs) -> bool {
        let mut seal = infinity_core::poison::lock_or_exit(self.seal.lock());
        seal.as_mut().and_then(|seal| match &mut seal._input { Input::Completion { prepared, .. } => prepared.as_mut(), _ => None }).is_some_and(|slot| slot.attach_law(law))
    }
    pub(super) fn install_in_actor(&self, system: &mut crate::space::System) -> Result<(), infinity_service::call::CallError> {
        #[cfg(all(test, feature = "tests-services"))]
        let gate = infinity_core::poison::lock_or_exit(self.publication_gate.lock()).take();
        #[cfg(all(test, feature = "tests-services"))]
        if let Some(gate) = gate.as_ref() { gate.before(); }
        #[cfg(all(test, feature = "tests-services"))]
        let pending = {
            let seal = infinity_core::poison::lock_or_exit(self.seal.lock());
            seal.as_ref().and_then(|seal| match &seal._input { Input::Completion { prepared, .. } => prepared.as_ref(), _ => None }).is_some_and(|slot| !slot.installed())
        };
        {
            let mut seal = infinity_core::poison::lock_or_exit(self.seal.lock());
            if seal.as_ref().is_none_or(|seal| !seal.committed || !matches!(seal.answer, Answer::Deadline(Completion::Applied(crate::space::fighters::tubes::INSPACE)))) { return Err(infinity_service::call::notify_error(infinity_core::messages::fighters::UNAVAILABLE)); }
            let Some(slot) = seal.as_mut().and_then(|seal| match &mut seal._input { Input::Completion { prepared, .. } => prepared.as_mut(), _ => None }) else { return Err(infinity_service::call::notify_error(infinity_core::messages::fighters::UNAVAILABLE)); };
            crate::space::fighters::install(system, slot).map_err(|_| infinity_service::call::notify_error(infinity_core::messages::fighters::UNAVAILABLE))?;
        }
        #[cfg(all(test, feature = "tests-services"))]
        if pending { if let Some(gate) = gate { gate.after(); } }
        Ok(())
    }
    pub(super) fn has_install_receipt(&self) -> bool {
        infinity_core::poison::lock_or_exit(self.seal.lock()).as_ref().is_some_and(|seal| matches!(&seal._input, Input::Completion { prepared: Some(slot), .. } if slot.installed()))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunStage { Business, PendingLoss, ReturnWriting, NativeUnknown, Terminal }

struct Lane {
    live: Arc<Live>,
    stage: RunStage,
    child_active: bool,
    resume_requested: bool,
}

struct State {
    lanes: HashMap<i64, Lane>,
    children: JoinSet<ChildResult>,
    tasks: HashMap<Id, (i64, Arc<Live>, ChildKind)>,
    unknown: VecDeque<(i64, Arc<Live>)>,
    publish: VecDeque<(i64, Arc<Live>, tokio::time::Instant, bool)>,
    open: bool,
    internal: bool,
}

/// The process-local owner. One lane per hull; the state lock covers no SQL.
pub struct Owner {
    state: Mutex<State>,
    wake: Notify,
    retry_delay: OnceLock<std::time::Duration>,
    driver: Mutex<Option<JoinHandle<()>>>,
}

impl Owner {
    pub(crate) fn new() -> Self { Self { state: Mutex::new(State { lanes: HashMap::new(), children: JoinSet::new(), tasks: HashMap::new(), unknown: VecDeque::new(), publish: VecDeque::new(), open: true, internal: true }), wake: Notify::new(), retry_delay: OnceLock::new(), driver: Mutex::new(None) } }
    pub fn initialize_retry(&self, seconds: u64) -> anyhow::Result<()> {
        anyhow::ensure!(seconds > 0, "fighter retry delay must be positive");
        let delay = std::time::Duration::from_secs(seconds);
        anyhow::ensure!(tokio::time::Instant::now().checked_add(delay).is_some(), "fighter retry delay is too large");
        self.retry_delay.set(delay).map_err(|_| anyhow::anyhow!("fighter retry delay already initialized"))
    }
    pub(crate) fn close_public(&self) { infinity_core::poison::lock_or_exit(self.state.lock()).open = false; self.wake.notify_one(); }
    pub(crate) fn close_internal(&self) { infinity_core::poison::lock_or_exit(self.state.lock()).internal = false; self.wake.notify_one(); }

    /// Check admission, retain the attempt and spawn its child under one lock.
    pub(super) fn submit(self: &Arc<Self>, world: Arc<World>, hull: i64, request: Request) -> Result<oneshot::Receiver<Result<Answer, CallError>>, CallError> {
        let public = !matches!(request, Request::Complete { internal: true, .. });
        let (sender, receiver) = oneshot::channel();
        let input = match &request {
            Request::Complete { task, .. } => Some(Input::Completion { task: task.clone(), system: None, prepared: None, control: None, affiliation: None, snapshot: None, gate: None, returning: None, refuel: None }),
            Request::BeginLanding { .. } => Some(Input::Start { claim: None, released: None, guards: None }),
            Request::Abandon { .. } | Request::Scoop { .. } => Some(Input::Custody { capture: None }),
            _ => None,
        };
        let live = Arc::new(Live { request, db: world.db().clone(), world: Arc::downgrade(&world), xid: Mutex::new(None), input: Mutex::new(input), split_id: Mutex::new(None), issuance: Mutex::new(None), relocations: Mutex::new(None), task: Mutex::new(None), seal: Mutex::new(None), result: Mutex::new(None), reply: Mutex::new(Some(sender)), #[cfg(all(test, feature = "tests-services"))] publication_gate: Mutex::new(None) });
        let mut state = infinity_core::poison::lock_or_exit(self.state.lock());
        let Some(&retry_delay) = self.retry_delay.get() else { return Err(notify_error(infinity_core::messages::fighters::UNAVAILABLE)); };
        if (public && !state.open) || !state.internal || state.lanes.contains_key(&hull) { return Err(notify_error(infinity_core::messages::fighters::UNAVAILABLE)); }
        self.ensure_driver(&world, retry_delay);
        state.lanes.insert(hull, Lane { live: live.clone(), stage: RunStage::Business, child_active: true, resume_requested: false });
        self.spawn_business(&mut state, hull, live, world);
        self.wake.notify_one();
        Ok(receiver)
    }

    fn spawn_business(self: &Arc<Self>, state: &mut State, hull: i64, live: Arc<Live>, world: Arc<World>) {
        let owner = self.clone();
        let child = live.clone();
        let handle = state.children.spawn(async move { ChildResult::Business(owner.run(&world, &child).await) });
        state.tasks.insert(handle.id(), (hull, live, ChildKind::Business));
    }


    /// Linearize native admission against the retained pre-transaction lane.
    pub(super) fn admit_return_write(&self, hull: i64, live: &Arc<Live>, expected: &OwnedTask) -> bool {
        let mut state = infinity_core::poison::lock_or_exit(self.state.lock());
        let Some(lane) = state.lanes.get_mut(&hull).filter(|lane| Arc::ptr_eq(&lane.live, live)
            && lane.child_active && lane.stage == RunStage::PendingLoss) else { return false };
        let input = infinity_core::poison::lock_or_exit(live.input.lock());
        let xid = infinity_core::poison::lock_or_exit(live.xid.lock());
        let ready = matches!(input.as_ref(), Some(Input::Completion { task, returning: Some(capture), .. })
            if task == expected && capture.system == expected.item_location
                && capture.written.is_none() && capture.terminal.is_none()
                && (capture.plan.is_some() || capture.baseline.members.iter().flatten().count() > 0)
                && capture.guards.as_ref().is_some_and(|guards| guards.gate.is_some() && guards.market.is_some()));
        if !ready || xid.is_some() { return false; }
        lane.stage = RunStage::ReturnWriting;
        lane.resume_requested = false;
        true
    }

    /// Return one unproved terminal attempt to the original pending lane.
    /// The capture, baseline and transition stay; only the write guards go.
    pub(super) fn park_unproved_return(&self, hull: i64, live: &Arc<Live>, expected: &OwnedTask) -> bool {
        let mut state = infinity_core::poison::lock_or_exit(self.state.lock());
        let Some(lane) = state.lanes.get_mut(&hull).filter(|lane| Arc::ptr_eq(&lane.live, live)
            && lane.child_active && lane.stage == RunStage::ReturnWriting) else { return false };
        let mut input = infinity_core::poison::lock_or_exit(live.input.lock());
        let Some(Input::Completion { task, returning: Some(capture), .. }) = input.as_mut() else { return false };
        if task != expected || capture.written.is_some() || capture.terminal.is_some() { return false; }
        drop(capture.guards.take());
        lane.stage = RunStage::PendingLoss;
        lane.resume_requested = false;
        true
    }

    fn return_write_admitted(&self, hull: i64, live: &Arc<Live>, expected: &OwnedTask) -> bool {
        let state = infinity_core::poison::lock_or_exit(self.state.lock());
        if !state.lanes.get(&hull).is_some_and(|lane| Arc::ptr_eq(&lane.live, live)
            && lane.child_active && lane.stage == RunStage::ReturnWriting) { return false; }
        let input = infinity_core::poison::lock_or_exit(live.input.lock());
        let xid = infinity_core::poison::lock_or_exit(live.xid.lock());
        xid.is_none() && matches!(input.as_ref(), Some(Input::Completion { task, returning: Some(capture), .. })
            if task == expected && capture.written.is_none() && capture.terminal.is_none()
                && capture.guards.as_ref().is_some_and(|guards| guards.gate.is_some() && guards.market.is_some()))
    }

    /// A wake belongs to the original lane even if its child has not yet exited.
    pub(super) fn request_resume(&self, hull: i64, live: &Arc<Live>) {
        let mut state = infinity_core::poison::lock_or_exit(self.state.lock());
        if let Some(lane) = state.lanes.get_mut(&hull).filter(|lane| Arc::ptr_eq(&lane.live, live) && lane.stage == RunStage::PendingLoss) {
            lane.resume_requested = true;
            self.wake.notify_one();
        }
    }


    fn resume_ready(self: &Arc<Self>, world: &Arc<World>) {
        let mut state = infinity_core::poison::lock_or_exit(self.state.lock());
        let ready: Vec<_> = state.lanes.iter_mut().filter_map(|(&hull, lane)| {
            if lane.stage != RunStage::PendingLoss || lane.child_active || !lane.resume_requested { return None; }
            lane.child_active = true;
            lane.resume_requested = false;
            Some((hull, lane.live.clone()))
        }).collect();
        for (hull, live) in ready { self.spawn_business(&mut state, hull, live, world.clone()); }
    }

    fn ensure_driver(self: &Arc<Self>, world: &Arc<World>, retry_delay: std::time::Duration) {
        let mut driver = infinity_core::poison::lock_or_exit(self.driver.lock());
        if driver.is_some() { return; }
        let owner = self.clone();
        let world = world.clone();
        *driver = Some(tokio::spawn(async move { owner.drive(world, retry_delay).await; }));
    }

    async fn drive(self: Arc<Self>, world: Arc<World>, retry_delay: std::time::Duration) {
        let mut next_probe = tokio::time::Instant::now() + retry_delay;
        let mut probes = JoinSet::new();
        let mut probe_tasks = HashMap::new();
        loop {
            let notified = self.wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            self.resume_ready(&world);
            let (done, has_children, has_unknown, has_publish) = {
                let state = infinity_core::poison::lock_or_exit(self.state.lock());
                (!state.internal && state.lanes.is_empty() && state.children.is_empty() && state.tasks.is_empty() && state.unknown.is_empty() && state.publish.is_empty() && probes.is_empty() && probe_tasks.is_empty(), !state.children.is_empty(), !state.unknown.is_empty(), !state.publish.is_empty())
            };
            if !has_unknown { next_probe = tokio::time::Instant::now() + retry_delay; }
            if done { break; }
            tokio::select! {
                joined = std::future::poll_fn(|cx| {
                    let mut state = infinity_core::poison::lock_or_exit(self.state.lock());
                    state.children.poll_join_next_with_id(cx)
                }), if has_children => {
                    if let Some(joined) = joined {
                        let id = match &joined { Ok((id, _)) => *id, Err(error) => error.id() };
                        let entry = infinity_core::poison::lock_or_exit(self.state.lock()).tasks.remove(&id);
                        if let Some((hull, live, kind)) = entry {
                            if let Ok((_, ChildResult::Publication(Err(error)))) = &joined {
                                tracing::warn!(target: "infinity_server::services::fighters::owned", hull, ?error, "fighter publication returned an error; receipt decides disposition");
                            }
                            let pending = if kind == ChildKind::Business {
                                let mut state = infinity_core::poison::lock_or_exit(self.state.lock());
                                state.lanes.get_mut(&hull).filter(|lane| Arc::ptr_eq(&lane.live, &live)).map_or(false, |lane| {
                                    lane.child_active = false;
                                    lane.stage == RunStage::PendingLoss
                                })
                            } else { false };
                            // A finished write pass releases the global market guard but keeps
                            // the condition gate; this covers both a due return and a Landing start.
                            if kind == ChildKind::Business { let _ = live.finish_return_write(); }
                            match (kind, joined) {
                                (ChildKind::Business, Ok((_, ChildResult::Business(Ok(BusinessStep::Finished))))) => {
                                    {
                                        let mut state = infinity_core::poison::lock_or_exit(self.state.lock());
                                        if let Some(lane) = state.lanes.get_mut(&hull).filter(|lane| Arc::ptr_eq(&lane.live, &live)) {
                                            lane.stage = RunStage::NativeUnknown;
                                            lane.resume_requested = false;
                                        }
                                    }
                                    if let Some(seal) = infinity_core::poison::lock_or_exit(live.seal.lock()).as_mut() { seal.committed = true; }
                                    self.committed(hull, &live);
                                }
                                (ChildKind::Business, Ok((_, ChildResult::Business(Ok(BusinessStep::PendingLoss))))) if pending => {}
                                (ChildKind::Business, other) => {
                                    let result = match other {
                                        Ok((_, ChildResult::Business(Err(error)))) => Err(error),
                                        _ => Err(notify_error(infinity_core::messages::fighters::UNAVAILABLE)),
                                    };
                                    let xid = infinity_core::poison::lock_or_exit(live.xid.lock()).clone();
                                    if let Some(xid) = xid {
                                        *infinity_core::poison::lock_or_exit(live.result.lock()) = Some(result);
                                        let mut state = infinity_core::poison::lock_or_exit(self.state.lock());
                                        if let Some(lane) = state.lanes.get_mut(&hull).filter(|lane| Arc::ptr_eq(&lane.live, &live)) {
                                            lane.stage = RunStage::NativeUnknown;
                                            lane.resume_requested = false;
                                        }
                                        drop(state);
                                        let db = live.db.clone();
                                        let handle = probes.spawn(async move { transaction_attempt::status_in(&db, &xid).await });
                                        probe_tasks.insert(handle.id(), (hull, live));
                                    } else if !pending { self.fail_known(hull, &live, result); }
                                }
                                (ChildKind::Publication { abort: true }, _) if live.has_abort_receipt() => {
                                    let result = infinity_core::poison::lock_or_exit(live.result.lock()).take().unwrap_or_else(|| Err(notify_error(infinity_core::messages::fighters::UNAVAILABLE)));
                                    self.terminal(hull, &live, result);
                                }
                                (ChildKind::Publication { abort: false }, _) if live.has_install_receipt() || live.has_return_receipt() || live.has_custody_receipt() => self.finalize(hull, &live),
                                (ChildKind::Publication { abort }, _) => { infinity_core::poison::lock_or_exit(self.state.lock()).publish.push_back((hull, live, tokio::time::Instant::now() + retry_delay, abort)); }
                            }
                        }
                    }
                }
                _ = tokio::time::sleep_until(next_probe), if has_unknown => {
                    next_probe = tokio::time::Instant::now() + retry_delay;
                    let entry = infinity_core::poison::lock_or_exit(self.state.lock()).unknown.pop_front();
                    if let Some((hull, live)) = entry {
                        let xid = infinity_core::poison::lock_or_exit(live.xid.lock()).clone();
                        let Some(xid) = xid else {
                            infinity_core::poison::lock_or_exit(self.state.lock()).unknown.push_back((hull, live));
                            continue;
                        };
                        let db = live.db.clone();
                        let handle = probes.spawn(async move { transaction_attempt::status_in(&db, &xid).await });
                        probe_tasks.insert(handle.id(), (hull, live));
                    }
                }
                Some(outcome) = probes.join_next_with_id(), if !probes.is_empty() => {
                    let id = match &outcome { Ok((id, _)) => *id, Err(error) => error.id() };
                    if let Some((hull, live)) = probe_tasks.remove(&id) {
                        let sealed = infinity_core::poison::lock_or_exit(live.seal.lock()).is_some();
                        match outcome {
                            Ok((_, Ok(AttemptStatus::Committed))) if sealed => self.committed(hull, &live),
                            Ok((_, Ok(AttemptStatus::Aborted))) => {
                                let result = infinity_core::poison::lock_or_exit(live.result.lock()).take().unwrap_or_else(|| Err(notify_error(infinity_core::messages::fighters::UNAVAILABLE)));
                                self.fail_known(hull, &live, result);
                            }
                            _ => {
                                tracing::warn!(target: "infinity_server::services::fighters::owned", hull, "fighter attempt remains unknown");
                                infinity_core::poison::lock_or_exit(self.state.lock()).unknown.push_back((hull, live));
                            }
                        }
                    }
                }
                _ = tokio::time::sleep_until(infinity_core::poison::lock_or_exit(self.state.lock()).publish.front().map(|entry| entry.2).unwrap_or_else(tokio::time::Instant::now)), if has_publish => {
                    let entry = { let mut state = infinity_core::poison::lock_or_exit(self.state.lock()); state.publish.pop_front() };
                    if let Some((hull, live, _due, abort)) = entry {
                        let world = live.world.upgrade();
                        let child = live.clone();
                        let handle = infinity_core::poison::lock_or_exit(self.state.lock()).children.spawn(async move {
                            let Some(world) = world else { return ChildResult::Publication(Err(notify_error(infinity_core::messages::fighters::UNAVAILABLE))); };
                            ChildResult::Publication(super::prepare::publish(&world, &child, abort).await)
                        });
                        infinity_core::poison::lock_or_exit(self.state.lock()).tasks.insert(handle.id(), (hull, live, ChildKind::Publication { abort }));
                    }
                }
                _ = &mut notified => {}
            }
        }
    }

    fn committed(&self, hull: i64, live: &Arc<Live>) {
        let publish = {
            let mut state = infinity_core::poison::lock_or_exit(self.state.lock());
            if !state.lanes.get(&hull).is_some_and(|lane| Arc::ptr_eq(&lane.live, live)) { return; }
            let mut seal_guard = infinity_core::poison::lock_or_exit(live.seal.lock());
            let Some(seal) = seal_guard.as_mut() else { state.unknown.push_back((hull, live.clone())); return; };
            seal.committed = true;
            let publish = matches!(&seal._input, Input::Completion { returning: Some(_), .. })
                || matches!(&seal._input, Input::Custody { capture: Some(_), .. })
                || matches!(seal.answer, Answer::Deadline(Completion::Applied(crate::space::fighters::tubes::INSPACE)));
            if publish { state.publish.push_back((hull, live.clone(), tokio::time::Instant::now(), false)); }
            publish
        };
        if publish { self.wake.notify_one(); } else { self.finalize(hull, live); }
    }
    fn finalize(&self, hull: i64, live: &Arc<Live>) {
        let Some(mut seal) = infinity_core::poison::lock_or_exit(live.seal.lock()).take() else { return; };
        drop(Self::release_input(&mut seal._input));
        crate::scheduler::wake();
        if let Some(world) = live.world.upgrade() { if let Err(error) = crate::db::outbox::dispatch_world((), seal.notices, &world) { tracing::warn!(target: "infinity_server::services::fighters::owned", ?error, "fighter notification failed"); } }
        self.terminal(hull, live, Ok(seal.answer));
    }
    fn fail_known(&self, hull: i64, live: &Arc<Live>, result: Result<Answer, CallError>) {
        if live.abort_system().is_none() { self.terminal(hull, live, result); return; }
        *infinity_core::poison::lock_or_exit(live.result.lock()) = Some(result);
        let mut state = infinity_core::poison::lock_or_exit(self.state.lock());
        if let Some(lane) = state.lanes.get_mut(&hull).filter(|lane| Arc::ptr_eq(&lane.live, live)) {
            lane.stage = RunStage::NativeUnknown;
            lane.resume_requested = false;
            state.publish.push_back((hull, live.clone(), tokio::time::Instant::now(), true));
            self.wake.notify_one();
        }
    }


    async fn run(self: &Arc<Self>, world: &Arc<World>, live: &Arc<Live>) -> Result<BusinessStep, CallError> {
        if let Request::Complete { task, .. } = &live.request {
            if task.task == lifecycle::Task::Landing {
                let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
                if !lifecycle::payload_shape(task) { return Err(refuse()); }
                if !live.has_return_capture(task) {
                    if infinity_core::time::filetime_now() < task.deadline
                        || matches!(lifecycle::prove(&live.db, task).await?, lifecycle::Proof::Superseded) {
                        lifecycle::complete(&live.db, world, task, live).await?;
                        return Ok(BusinessStep::Finished);
                    }
                    let authority = task.landing.as_ref().ok_or_else(refuse)?;
                    if !self.capture_due_return(world, task.ship, live, task, authority.contact).await? { return Err(refuse()); }
                }
                return match self.refresh_return(world, task.ship, live, task).await? {
                    ReturnStatus::PendingLoss => Ok(BusinessStep::PendingLoss),
                    ReturnStatus::Ready => {
                        match self.complete_return(world, live, task).await? {
                            Completion::Applied(_) => Ok(BusinessStep::Finished),
                            Completion::NotDue => {
                                let parked = {
                                    let input = infinity_core::poison::lock_or_exit(live.input.lock());
                                    let Some(Input::Completion { returning: Some(capture), .. }) = input.as_ref() else { return Err(refuse()) };
                                    (capture.system, task.squadron, capture.token, capture.membership)
                                };
                                let released = world.with(parked.0, move |actor| actor.release_pending_combat(parked.1, parked.2, parked.3)).await;
                                if released != Some(true) { return Err(refuse()); }
                                Ok(BusinessStep::PendingLoss)
                            }
                            Completion::Obsolete => Err(refuse()),
                        }
                    }
                    ReturnStatus::Refused => Err(refuse()),
                };
            }
        }
        match &live.request {
            Request::Load { identity, fighter, flag, policy } => {
                super::load_work(identity, &live.db, world.sde(), *fighter, *flag, policy, live).await?;
            }
            Request::Unload { identity, flag } => {
                super::unload_work(identity, &live.db, world.sde(), *flag, live).await?;
            }
            Request::Complete { task, .. } => { lifecycle::complete(&live.db, world, task, live).await?; }
            Request::Launch { identity, tubes } => { super::launch_work(identity, &live.db, world, tubes, live).await?; }
            Request::BeginLanding { identity, fighter, tube } => {
                self.begin_landing(world, live, *identity, *fighter, *tube).await?;
            }
            Request::Abandon { identity, fighter } => return self.run_abandon(world, live, identity, *fighter).await,
            Request::Scoop { identity, fighter, flag } => return self.run_scoop(world, live, identity, *fighter, *flag).await,
        }
        Ok(BusinessStep::Finished)
    }

    /// Drain until every child and retained receipt is terminal.
    pub(crate) async fn close_and_drain(&self) {
        self.close_public();
        self.close_internal();
        loop {
            let notified = self.wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let done = {
                let state = infinity_core::poison::lock_or_exit(self.state.lock());
                state.lanes.is_empty() && state.children.is_empty() && state.tasks.is_empty() && state.unknown.is_empty() && state.publish.is_empty()
            };
            if done { break; }
            notified.await;
        }
        let driver = infinity_core::poison::lock_or_exit(self.driver.lock()).take();
        if let Some(driver) = driver { let _ = driver.await; }
    }
}


/// Capture the native id inside this exact transaction, before its first write.
pub(super) async fn capture(tx: &Transaction<'_>, live: &Live) -> Result<(), CallError> {
    let xid = transaction_attempt::current_in(tx).await.map_err(infinity_service::call::db_err)?;
    *infinity_core::poison::lock_or_exit(live.xid.lock()) = Some(xid);
    Ok(())
}
pub(super) fn retain_split(live: &Live, id: i64) { *infinity_core::poison::lock_or_exit(live.split_id.lock()) = Some(id); }
pub(super) fn retain_issuance(live: &Live, squadron: i64, roster: i64, first: i64, count: i64) { *infinity_core::poison::lock_or_exit(live.issuance.lock()) = Some(Issuance { squadron, roster, first, count, completed: 0 }); }
pub(super) fn member_inserted(live: &Live) { if let Some(issuance) = infinity_core::poison::lock_or_exit(live.issuance.lock()).as_mut() { issuance.completed += 1; } }
pub(super) fn retain_relocations(live: &Live, moves: Arc<Vec<super::inventory::Relocation>>) { *infinity_core::poison::lock_or_exit(live.relocations.lock()) = Some(moves); }
pub(super) fn retain_launch(live: &Live, root: infinity_storage::dao::items::fighters::LockedItem, system: i64, admitted: Vec<i64>, tasks: Vec<OwnedTask>, position: [f64; 3]) {
    *infinity_core::poison::lock_or_exit(live.input.lock()) = Some(Input::Launch { root, system, admitted: Arc::new(admitted), tasks: Arc::new(tasks), position });
}
pub(super) fn retain_task(live: &Live, task: OwnedTask) { *infinity_core::poison::lock_or_exit(live.task.lock()) = Some(task); }
pub(super) fn retain_inventory(live: &Live, root: infinity_storage::dao::items::fighters::LockedItem, source: i64, item: infinity_storage::dao::items::fighters::LockedItem, tube: Option<infinity_storage::dao::fighters::tubes::Tube>, squadron: Option<infinity_storage::dao::fighters::Squadron>, roster: Option<Arc<super::inventory::ColdRoster>>, amount: i64) {
    *infinity_core::poison::lock_or_exit(live.input.lock()) = Some(Input::Inventory { root, source, item, tube, squadron, roster, amount });
}
pub(super) fn retain_top_up(live: &Live, root: infinity_storage::dao::items::fighters::LockedItem, source: infinity_storage::dao::items::loading::Item, source_roster: Option<Arc<super::inventory::ColdRoster>>, target: infinity_storage::dao::items::loading::Item, target_tube: infinity_storage::dao::fighters::tubes::Tube, target_roster: Arc<super::inventory::ColdRoster>, moved: i64) {
    *infinity_core::poison::lock_or_exit(live.input.lock()) = Some(Input::TopUp { root, source, source_roster, target, target_tube, target_roster, moved });
}


/// Move the completed output and notices into the attempt before COMMIT.
pub(super) fn seal(live: &Live, answer: Answer, notices: Outbox) -> Result<(), CallError> {
    let mut input = infinity_core::poison::lock_or_exit(live.input.lock());
    let mut task = infinity_core::poison::lock_or_exit(live.task.lock());
    let mut split_id = infinity_core::poison::lock_or_exit(live.split_id.lock());
    let mut issuance = infinity_core::poison::lock_or_exit(live.issuance.lock());
    let mut relocations = infinity_core::poison::lock_or_exit(live.relocations.lock());
    let complete = match (&live.request, input.as_ref(), &answer, task.as_ref()) {
        (Request::Complete { task: expected, .. }, Some(Input::Completion { task: original, prepared: None, returning: Some(capture), refuel: None, .. }), Answer::Deadline(Completion::Applied(phase)), None)
            if *phase == crate::space::fighters::tubes::REFUELLING || *phase == crate::space::fighters::tubes::EMPTY => {
                let survivor = *phase == crate::space::fighters::tubes::REFUELLING
                    && capture.plan.as_ref().zip(capture.written.as_ref()).is_some_and(|(plan, written)| written.matches_task(expected, plan) && written.has_notices())
                    && capture.terminal.is_none();
                let terminal = *phase == crate::space::fighters::tubes::EMPTY && capture.plan.is_none() && capture.written.is_none()
                    && capture.terminal.as_ref().is_some_and(|written| written.matches(expected));
                expected == original && capture.system == expected.item_location
                    && matches!(capture.transition.entries.as_slice(), [(token, snapshot)] if *token == capture.token && snapshot.item_id == expected.squadron && snapshot.generation == capture.membership)
                    && (survivor || terminal)
                    && split_id.is_none() && issuance.is_none() && relocations.is_none()
            }
        (Request::Complete { task: expected, .. }, Some(Input::Completion { task: original, prepared, returning: None, refuel, .. }), Answer::Deadline(completion), None) => {
            let service = if expected.task == lifecycle::Task::Refuelling {
                match completion {
                    Completion::Applied(phase) => *phase == crate::space::fighters::tubes::READY && refuel.as_ref().is_some_and(|written| written.matches_task(expected)),
                    Completion::NotDue | Completion::Obsolete => refuel.is_none(),
                }
            } else { refuel.is_none() };
            expected == original && service && (!matches!(completion, Completion::Applied(crate::space::fighters::tubes::INSPACE)) || prepared.is_some()) && split_id.is_none() && issuance.is_none() && relocations.is_none()
        }
        (Request::Load { fighter, flag, .. }, Some(Input::Inventory { root, source, item, tube, squadron, roster, amount }), Answer::Inventory(Some(bound)), Some(task)) => {
            let issued = match (issuance.as_ref(), squadron) {
                (None, Some(old)) => relocations.is_none() && roster.as_ref().is_some_and(|before| before.squadron == *old) && old.item_id == *source && old.roster_generation == task.roster_generation && old.control_epoch.checked_add(1) == Some(task.control_epoch),
                (Some(range), None) => relocations.is_none() && roster.is_none() && range.squadron == bound.squadron && range.roster == task.roster_generation && range.first > 0 && range.count == *amount && range.completed == range.count,
                (Some(range), Some(old)) => roster.as_ref().is_some_and(|before| before.squadron == *old) && *amount < item.quantity && range.squadron == bound.squadron && range.roster == task.roster_generation && range.first > 0 && range.count == *amount && range.completed == range.count && relocations.as_ref().is_some_and(|moves| moves.len() == *amount as usize && moves.iter().enumerate().all(|(index, entry)| range.first.checked_add(index as i64) == Some(entry.target_incarnation))),
                _ => false,
            };
            *source == *fighter && i64::from(bound.tube_flag) == *flag && bound.quantity == *amount
                && *amount > 0 && *amount <= item.quantity
                && (match tube { Some(row) => row.tube_flag == bound.tube_flag && row.generation.checked_add(1) == Some(task.generation) && row.revision.checked_add(1) == Some(task.revision), None => task.generation == 1 && task.revision == 0 })
                && task.task == lifecycle::Task::Load && task.squadron == bound.squadron && task.tube_flag == bound.tube_flag
                && task.item_type == item.type_id && task.item_owner == item.owner_id && task.item_quantity == *amount
                && root.owner_id == item.owner_id && root.quantity == 1 && root.singleton
                && task.ship == item.location_id && task.item_location == task.ship && task.item_flag == task.tube_flag && task.item_singleton
                && (if *amount < item.quantity { *split_id == Some(bound.squadron) } else { split_id.is_none() && bound.squadron == *source })
                && issued
        }
        (Request::Load { fighter, flag, .. }, Some(Input::TopUp { root, source, source_roster, target, target_tube, target_roster, moved }), Answer::Inventory(Some(bound)), Some(task)) => {
            let final_quantity = target.quantity.checked_add(*moved);
            let valid_moves = match (source_roster, relocations.as_ref()) {
                (Some(before), Some(moves)) => before.squadron.item_id == source.item_id && moves.len() == *moved as usize && issuance.as_ref().is_some_and(|range| moves.iter().enumerate().all(|(index, entry)| range.first.checked_add(index as i64) == Some(entry.target_incarnation))),
                (None, None) => true,
                _ => false,
            };
            *fighter == source.item_id && i64::from(target.flag_id) == *flag && root.owner_id == source.owner_id && root.quantity == 1 && root.singleton
                && source.owner_id == target.owner_id && source.location_id == target.location_id && source.type_id == target.type_id && target.singleton
                && source.item_id != target.item_id && *moved > 0 && *moved <= source.quantity
                && final_quantity == Some(bound.quantity) && bound.squadron == target.item_id && bound.tube_flag == target.flag_id
                && target_roster.squadron.item_id == target.item_id && task.task == lifecycle::Task::Load
                && task.squadron == target.item_id && task.item_quantity == bound.quantity && task.control_epoch == target_roster.squadron.control_epoch
                && task.ship == target.location_id && task.item_owner == target.owner_id && task.item_type == target.type_id && task.item_flag == target.flag_id
                && target_roster.squadron.revision.checked_add(2) == Some(task.squadron_revision)
                && target_tube.generation.checked_add(1) == Some(task.generation) && target_tube.revision.checked_add(1) == Some(task.revision)
                && issuance.as_ref().is_some_and(|range| range.squadron == target.item_id && range.roster == task.roster_generation && range.first > 0 && range.count == *moved && range.completed == range.count)
                && split_id.is_none() && valid_moves
        }
        (Request::Unload { flag, .. }, Some(Input::Inventory { root, source, item, tube: Some(tube), squadron: Some(squadron), roster: Some(roster), amount }), Answer::Inventory(None), Some(task)) => {
            roster.squadron == *squadron &&
            *source == squadron.item_id && *amount == item.quantity && i64::from(tube.tube_flag) == *flag
                && task.task == lifecycle::Task::Unload && task.squadron == *source && task.tube_flag == tube.tube_flag
                && tube.generation.checked_add(1) == Some(task.generation) && tube.revision.checked_add(1) == Some(task.revision)
                && task.item_type == item.type_id && task.item_owner == item.owner_id && task.item_quantity == item.quantity
                && task.item_location == item.location_id && task.item_flag == item.flag_id && task.item_singleton == item.singleton
                && root.owner_id == item.owner_id && root.quantity == 1 && root.singleton
                && task.roster_generation == squadron.roster_generation && task.control_epoch == squadron.control_epoch && task.squadron_revision == squadron.revision
                && split_id.is_none() && issuance.is_none() && relocations.is_none()
        }
        (Request::Launch { .. }, Some(Input::Launch { root, system, admitted, tasks, position }), Answer::Launched(bounds), None) => {
            root.quantity == 1 && root.singleton && root.flag_id == 0 && root.location_id == *system && position.iter().all(|value| value.is_finite())
                && admitted.len() == tasks.len() && bounds.len() == tasks.len() && tasks.iter().zip(bounds.iter()).all(|(task, bound)| task.task == lifecycle::Task::Launch && task.squadron == bound.squadron && task.tube_flag == bound.tube_flag && task.item_quantity == bound.quantity && admitted.contains(&task.squadron))
                && split_id.is_none() && issuance.is_none() && relocations.is_none()
        }
        (Request::BeginLanding { identity, fighter, tube }, Some(Input::Start { claim: Some(claim), released: None, guards: Some(_), .. }), Answer::Deadline(Completion::Applied(phase)), Some(task))
            if *phase == crate::space::fighters::tubes::LANDING => {
            let expected = claim.identity();
            task.task == lifecycle::Task::Landing && task.squadron == *fighter && i64::from(task.tube_flag) == *tube
                && task.controller == identity.char_id && task.ship == claim.parent_ship()
                && task.item_flag == 0 && task.item_location == expected.system
                && task.item_type == expected.type_id && task.item_owner == expected.owner
                && task.item_singleton == expected.singleton
                && task.control_epoch == expected.control_epoch && task.roster_generation == expected.roster_generation
                && task.content_namespace == expected.content_namespace && task.content_version == expected.content_version
                && expected.item == task.squadron && expected.singleton && expected.owner == task.item_owner
                && expected.controller_ship == Some(task.ship) && expected.controller_character == Some(task.controller)
                && expected.tube_flag == Some(task.tube_flag)
                && task.landing.as_ref().is_some_and(|authority| authority.contact == claim.contact() && &authority.identity == expected)
                && split_id.is_none() && issuance.is_none() && relocations.is_none()
        }
        (Request::Abandon { fighter, .. }, Some(Input::Custody { capture: Some(capture) }), Answer::Custody, None) => {
            matches!(capture.kind, super::custody::CustodyKind::Abandon { .. })
                && matches!(capture.transition.entries.as_slice(), [(token, snapshot)]
                    if *token == capture.token && snapshot.item_id == *fighter && snapshot.generation == capture.membership)
                && capture.written.as_ref().is_some_and(|written| matches!(written, super::custody::CustodyWritten::Abandon(_))
                    && written.matches(capture) && written.has_notices())
                && split_id.is_none() && issuance.is_none() && relocations.is_none()
        }
        (Request::Scoop { fighter, .. }, Some(Input::Custody { capture: Some(capture) }), Answer::Custody, None) => {
            matches!(capture.kind, super::custody::CustodyKind::Scoop { .. })
                && matches!(capture.transition.entries.as_slice(), [(token, snapshot)]
                    if *token == capture.token && snapshot.item_id == *fighter && snapshot.generation == capture.membership)
                && capture.written.as_ref().is_some_and(|written| matches!(written, super::custody::CustodyWritten::Scoop(_))
                    && written.matches(capture) && written.has_notices())
                && split_id.is_none() && issuance.is_none() && relocations.is_none()
        }
        _ => false,
    };
    if !complete { return Err(notify_error(infinity_core::messages::fighters::UNAVAILABLE)); }
    let mut unused_notices = None;
    let notices = if let Some(Input::Completion { returning: Some(capture), .. }) = input.as_mut() {
        let actual = capture.written.as_mut().and_then(|written| written.take_notices()).unwrap_or_default();
        unused_notices = Some(notices);
        actual
    } else if let Some(Input::Custody { capture: Some(capture), .. }) = input.as_mut() {
        let actual = capture.written.as_mut().and_then(|written| written.take_notices())
            .ok_or_else(|| notify_error(infinity_core::messages::fighters::UNAVAILABLE))?;
        unused_notices = Some(notices);
        actual
    } else { notices };
    let retained = input.take().unwrap();
    *infinity_core::poison::lock_or_exit(live.seal.lock()) = Some(Seal { answer, notices, committed: false, _input: retained, _task: task.take(), _split_id: split_id.take(), _issuance: issuance.take(), _relocations: relocations.take() });
    drop(relocations);
    drop(issuance);
    drop(split_id);
    drop(task);
    drop(input);
    drop(unused_notices);
    Ok(())
}

/// A cold fighter transaction is not replayed.
pub(super) struct NoRetry(pub CallError);
impl From<infinity_storage::Error> for NoRetry { fn from(error: infinity_storage::Error) -> Self { Self(error.into()) } }
impl From<CallError> for NoRetry { fn from(error: CallError) -> Self { Self(error) } }
impl infinity_storage::transaction::TransactionError for NoRetry { fn is_retryable_transaction(&self) -> bool { false } }

#[cfg(all(test, feature = "tests-services"))]
#[path = "tests/owned.rs"]
mod tests;
