//! One tube-task completion core for the online actor and the offline scheduler.
//! The durable row is the task: its generation, absolute deadline and bound
//! squadron are the ownership fence. A retry reads that same row and never
//! mints a generation, a member or a second deadline. Unload admission is not
//! a reservation; the bay is measured again under the canonical hold lock
//! before the squadron moves.
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use infinity_core::consts::FLAG_FIGHTER_BAY;

use infinity_storage::dao::fighters::{self, tubes::Tube};
use infinity_storage::dao::items::inventory as inventory_dao;
use infinity_storage::dao::items::loading::ItemQuery;
use infinity_storage::Executor;
use crate::db::outbox::Outbox;
use infinity_sde::Sde;
use infinity_service::call::{db_err, notify_error, CallError};
use crate::services::inventory::holds::CapacityLimit;
use infinity_service::items::load_items;
use crate::space::fighters::tubes::{EMPTY, INSPACE, LANDING, LAUNCHING, LOADING, READY, REFUELLING, UNLOADING};

/// Captured contact and installed identity for a real landing task.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct LandingAuthority {
    pub contact: u64,
    pub identity: crate::space::combat::squadron::InstallIdentity,
}

/// The stored task this completion still owns. Missing task, deadline or
/// squadron is not an owned attempt and is refused rather than invented.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct OwnedTask {
    pub version: u8,
    pub ship: i64,
    pub tube_flag: i32,
    pub squadron: i64,
    pub controller: i64,
    pub task: Task,
    pub generation: i64,
    pub revision: i64,
    pub deadline: i64,
    pub started_at: i64,
    pub content_namespace: String,
    pub content_version: String,
    pub roster_generation: i64,
    pub control_epoch: i64,
    pub squadron_revision: i64,
    pub item_type: i32,
    pub item_quantity: i64,
    pub item_singleton: bool,
    pub item_location: i64,
    pub item_flag: i32,
    pub landing: Option<LandingAuthority>,
    pub item_owner: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Task { Load, Unload, Launch, Refuelling, Landing }

impl Task {
    fn phase(self) -> &'static str { match self { Self::Load => LOADING, Self::Unload => UNLOADING, Self::Launch => LAUNCHING, Self::Refuelling => REFUELLING, Self::Landing => LANDING } }
    pub(super) fn name(self) -> &'static str { match self { Self::Load => "load", Self::Unload => "unload", Self::Launch => "launch", Self::Refuelling => "refuel", Self::Landing => "landing" } }
}

/// Only the current version and payload shape are admitted to business work.
pub(super) fn payload_shape(owned: &OwnedTask) -> bool {
    owned.version == 2 && match (owned.task, &owned.landing) {
        (Task::Landing, Some(authority)) => authority.contact != 0 && super::returning::task_matches_baseline(owned, &authority.identity),
        (Task::Landing, None) => false,
        (_, None) => true,
        (_, Some(_)) => false,
    }
}

/// Scheduler kind. The job wakes this handler; its due time is only the wake.
pub(crate) const KIND: &str = "fighters.tube";

/// One tube has one job. A later task replaces the payload, so an old claim
/// can see that it no longer owns the row and must not delete the new job.
pub(crate) fn job_id(ship: i64, flag: i32) -> String { format!("{KIND}:{ship}:{flag}") }

/// Capture the committed task authority from the transaction that creates it.
pub(crate) async fn task_from_row(tx: &impl Executor, sde: &Arc<Sde>, row: &Tube, controller: i64, task: Task) -> Result<OwnedTask, CallError> {
    task_from_row_inner(tx, sde, row, controller, task, None).await
}

/// Construct a landing task only from its original claimed contact and identity.
pub(super) async fn landing_from_row(tx: &impl Executor, sde: &Arc<Sde>, row: &Tube, controller: i64, authority: LandingAuthority) -> Result<OwnedTask, CallError> {
    task_from_row_inner(tx, sde, row, controller, Task::Landing, Some(authority)).await
}

async fn task_from_row_inner(tx: &impl Executor, sde: &Arc<Sde>, row: &Tube, controller: i64, task: Task, landing: Option<LandingAuthority>) -> Result<OwnedTask, CallError> {
    let squadron = row.squadron_id.ok_or_else(refuse)?;
    let record = fighters::read(tx, squadron).await.map_err(db_err)?.ok_or_else(refuse)?;
    let item = load_items(tx, sde.as_ref(), ItemQuery::Id(squadron)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
    if record.controller_ship_id != Some(row.controller_ship_id) || record.controller_character_id != Some(controller)
        || item.owner_id != controller || (task != Task::Landing && (item.location_id != row.controller_ship_id || item.flag_id != row.tube_flag))
        || (task == Task::Landing && (item.flag_id != 0 || landing.as_ref().is_none_or(|authority| item.location_id != authority.identity.system))) { return Err(refuse()); }
    let owned = OwnedTask {
        version: 2, ship: row.controller_ship_id, tube_flag: row.tube_flag, squadron, controller, task,
        generation: row.generation, revision: row.revision, deadline: row.deadline.ok_or_else(refuse)?,
        started_at: row.started_at.ok_or_else(refuse)?, content_namespace: record.content_namespace,
        content_version: record.content_version, roster_generation: record.roster_generation,
        control_epoch: record.control_epoch, squadron_revision: record.revision,
        item_type: item.type_id, item_quantity: item.quantity, item_singleton: item.singleton,
        item_location: item.location_id, item_flag: item.flag_id, item_owner: item.owner_id, landing,
    };
    if !payload_shape(&owned) || (task == Task::Landing && !same_attempt(row, &owned)) { return Err(refuse()); }
    Ok(owned)
}

/// Wake the offline scheduler at the original absolute deadline. `schedule`
/// resets a leased row, so this is only for a newly committed attempt, never
/// for an unknown retry of one already written.
pub(crate) async fn schedule(tx: &impl Executor, owned: &OwnedTask) -> Result<(), CallError> {
    if !payload_shape(owned) { return Err(refuse()); }
    let job = infinity_storage::jobs::Job {
        id: job_id(owned.ship, owned.tube_flag), kind: KIND.into(), due_at: owned.deadline,
        payload: serde_json::to_string(owned).map_err(db_err)?,
    };
    crate::scheduler::schedule(tx, &job).await.map_err(db_err)?;
    Ok(())
}

fn refuse() -> CallError { notify_error(infinity_core::messages::fighters::UNAVAILABLE) }

/// The locked row is this attempt only when kind, phase, generation, deadline,
/// squadron and controller all match. A present task alone is not enough.
pub(super) fn same_attempt(row: &Tube, owned: &OwnedTask) -> bool {
    payload_shape(owned) && row.controller_ship_id == owned.ship && row.tube_flag == owned.tube_flag
        && row.squadron_id == Some(owned.squadron) && row.generation == owned.generation
        && row.revision == owned.revision && row.deadline == Some(owned.deadline)
        && row.started_at == Some(owned.started_at) && row.phase == owned.task.phase() && row.task.as_deref() == Some(owned.task.name())
}

/// Squadron item, then squadron and tube. The caller already holds the root
/// hull lock; `hold_storage::capacity` takes that same row again.
pub(super) async fn lock_squadron(tx: &impl Executor, squadron: i64) -> Result<infinity_storage::dao::items::fighters::LockedItem, CallError> {
    let item = infinity_storage::dao::items::fighters::lock_item(tx, squadron).await.map_err(db_err)?.ok_or_else(refuse)?;
    infinity_storage::dao::items::fighters::lock_binding(tx, squadron).await.map_err(db_err)?.ok_or_else(refuse)?;
    Ok(item)
}

async fn locked_row(tx: &impl Executor, owned: &OwnedTask) -> Result<Option<(Tube, i64)>, CallError> {
    let ship = infinity_storage::dao::items::fighters::lock_item(tx, owned.ship).await.map_err(db_err)?.ok_or_else(refuse)?;
    let rows = fighters::tubes::list(tx, owned.ship).await.map_err(db_err)?;
    Ok(rows.into_iter().find(|row| row.tube_flag == owned.tube_flag).map(|row| (row, ship.location_id)))
}

/// What one durable read proves. A later phase is not this transaction's commit.
pub(crate) enum Proof { Pending(Tube, i64), Superseded }

/// Read the attempt after the hull lock. Only the exact stored attempt is pending.
pub(crate) async fn prove(tx: &impl Executor, owned: &OwnedTask) -> Result<Proof, CallError> {
    if !payload_shape(owned) { return Err(refuse()); }
    let Some((row, system)) = locked_row(tx, owned).await? else { return Ok(Proof::Superseded) };
    if same_attempt(&row, owned) { Ok(Proof::Pending(row, system)) } else { Ok(Proof::Superseded) }
}

/// Authoritative fighter-bay room under the canonical hold lock. The fighter
/// bay is a finite special hold; unlimited cargo mode does not apply to it.
async fn bay_room(tx: &impl Executor, sde: &Arc<Sde>, owner: i64, ship: i64) -> Result<(f64, f64), CallError> {
    let (limit, used, _locks) = crate::services::inventory::hold_storage::capacity(tx, sde, owner, ship, FLAG_FIGHTER_BAY).await?.ok_or_else(refuse)?;
    let capacity = match limit { CapacityLimit::Finite(value) => value, CapacityLimit::Unlimited => return Err(refuse()) };
    Ok((capacity, used))
}

/// Delete this attempt's job only while its stored payload is still this attempt.
/// `cancel` has no lease token, so a replaced payload must keep the new job.
pub(super) async fn release_job(tx: &impl Executor, owned: &OwnedTask) -> Result<(), CallError> {
    if !payload_shape(owned) { return Err(refuse()); }
    let id = job_id(owned.ship, owned.tube_flag);
    let Some(job) = infinity_storage::dao::jobs::lock_job(tx, &id).await.map_err(db_err)? else { return Err(refuse()) };
    if job.kind != KIND || serde_json::from_str::<OwnedTask>(&job.payload).ok().as_ref() != Some(owned) { return Err(refuse()); }
    crate::scheduler::cancel(tx, &id).await.map_err(db_err)?;
    Ok(())
}

/// Scheduler-visible completion. `NotDue` is not success.
#[derive(Clone, Copy)]
pub(crate) enum Completion { Applied(&'static str), NotDue, Obsolete }

/// Complete the attempt named by `owned`, or leave it when it is no longer current.
///
/// `LOADING` becomes `READY`. `UNLOADING` rechecks the bay and moves the
/// squadron only while this generation and squadron are still bound. A stale
/// attempt cannot clear another task or its job. `now` is the caller's clock;
/// the stored deadline, not a scheduler retry time, is the authority.
pub(super) async fn complete_owned<X: Send>(tx: &crate::db::Transaction<'_>, outbox: &mut Outbox<X>, sde: &Arc<Sde>, owned: &OwnedTask, now: i64, owner: &super::owned::Owner, live: &Arc<super::owned::Live>) -> Result<Option<&'static str>, CallError> {
    if owned.task == Task::Landing {
        let completion = owner.write_return_in(tx, owned.ship, live, owned, sde, outbox).await.map_err(|error| error.0)?;
        return match completion {
            Completion::Applied(phase) => Ok(Some(phase)),
            Completion::NotDue => Ok(None),
            Completion::Obsolete => Err(refuse()),
        };
    }
    if !matches!(prove(tx, owned).await?, Proof::Pending(_, _)) { return Ok(None); }
    if owned.deadline > now { return Ok(None); }
    let locked = lock_squadron(tx, owned.squadron).await?;
    let Proof::Pending(row, system) = prove(tx, owned).await? else { return Ok(None) };
    let Some(generation) = row.generation.checked_add(1) else { return Err(refuse()); };
    let squadron = owned.squadron;
    let record = fighters::read(tx, squadron).await.map_err(db_err)?.ok_or_else(refuse)?;
    if record.controller_ship_id != Some(owned.ship) || record.controller_character_id != Some(owned.controller) { return Err(refuse()); }
    if record.content_namespace != owned.content_namespace || record.content_version != owned.content_version
        || record.roster_generation != owned.roster_generation || record.control_epoch != owned.control_epoch
        || record.revision != owned.squadron_revision { return Err(refuse()); }
    if record.state != match owned.task { Task::Load => LOADING, Task::Unload => READY, Task::Launch => LAUNCHING, Task::Refuelling => REFUELLING, Task::Landing => LANDING } { return Err(refuse()); }
    let definitions = crate::lua::retained_content(&owned.content_namespace, &owned.content_version)?
        .fighters().ok_or_else(refuse)?.clone();
    let spec = definitions.carrier.iter().find(|spec| spec.type_id == locked.type_id).ok_or_else(refuse)?;
    let roster = super::inventory::prepare(tx, &locked, record.clone(), spec).await?;
    let current_item = load_items(tx, sde.as_ref(), ItemQuery::Id(squadron)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
    if current_item.type_id != owned.item_type || current_item.quantity != owned.item_quantity || current_item.singleton != owned.item_singleton
        || current_item.owner_id != owned.item_owner || current_item.location_id != owned.item_location || current_item.flag_id != owned.item_flag { return Err(refuse()); }
    let phase = if owned.task == Task::Load {
            if current_item.owner_id != owned.controller || current_item.location_id != owned.ship || current_item.flag_id != owned.tube_flag { return Err(refuse()); }
            if fighters::bind(tx, squadron, record.revision, Some(owned.ship), Some(owned.controller), record.control_epoch, READY).await.map_err(db_err)?.is_none() { return Err(refuse()); }
            READY
        } else if owned.task == Task::Unload {
            let item = current_item;
            if item.owner_id != owned.controller || item.location_id != owned.ship || item.flag_id != owned.tube_flag { return Err(refuse()); }
            let (capacity, used) = bay_room(tx, sde, owned.controller, owned.ship).await?;
            let incoming = infinity_service::item_volume::item_volume(sde.as_ref(), item.type_id, false, item.quantity, None)?;
            if !incoming.is_finite() || incoming < 0.0 || !used.is_finite() || used + incoming > capacity { return Err(refuse()); }
            if !inventory_dao::move_item(tx, &item, owned.ship, FLAG_FIGHTER_BAY, owned.controller, false).await.map_err(db_err)? { return Err(refuse()); }
            let Some(epoch) = record.control_epoch.checked_add(1) else { return Err(refuse()); };
            if fighters::bind(tx, squadron, record.revision, None, None, epoch, EMPTY).await.map_err(db_err)?.is_none() { return Err(refuse()); }
            let moved = infinity_service::items::load_items(tx, sde.as_ref(), ItemQuery::Id(squadron)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
            infinity_service::items::notify_owner_item_change(outbox, &moved, owned.controller, [
                (infinity_core::consts::IX_FLAG, marshal::Value::Int(i64::from(item.flag_id))),
                (infinity_core::consts::IX_SINGLETON, marshal::Value::Bool(item.singleton)),
            ]);
            EMPTY
        } else if owned.task == Task::Launch {
            if current_item.owner_id != owned.controller || current_item.location_id != owned.ship || current_item.flag_id != owned.tube_flag { return Err(refuse()); }
            let Some((captured, (pos, ship_projections, child_projections, sources))) = live.take_snapshot() else { return Err(refuse()); };
            if system <= 0 || system != captured { return Err(refuse()); }
            if !infinity_storage::dao::items::fighters::place(tx, squadron, &locked, system, pos).await.map_err(db_err)? { return Err(refuse()); }
            let bound = fighters::bind(tx, squadron, record.revision, Some(owned.ship), Some(owned.controller), record.control_epoch, INSPACE).await.map_err(db_err)?.ok_or_else(refuse)?;
            let roster = super::inventory::prepare(tx, &locked, bound, spec).await?;
            let prepared = super::prepare::prepare_roster(tx, sde, &roster, &infinity_storage::dao::items::fighters::LockedItem { location_id: system, flag_id: 0, ..locked }, Some(&row), pos, live.affiliation().ok_or_else(refuse)?, live.control().ok_or_else(refuse)?, ship_projections, child_projections, sources).await?;
            if !live.retain_prepared(prepared) { return Err(refuse()); }
            let placed = load_items(tx, sde.as_ref(), ItemQuery::Id(squadron)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
            infinity_service::items::notify_owner_item_change(outbox, &placed, owned.controller, [
                (infinity_core::consts::IX_LOCATION_ID, marshal::Value::Int(current_item.location_id)),
                (infinity_core::consts::IX_FLAG, marshal::Value::Int(i64::from(current_item.flag_id))),
            ]);
            INSPACE
        } else {
            let written = super::returning::refuel_survivors_in(tx, owned, &locked, &roster, spec, now).await?;
            if fighters::bind(tx, squadron, record.revision, Some(owned.ship), Some(owned.controller), record.control_epoch, READY).await.map_err(db_err)?.is_none() { return Err(refuse()); }
            live.retain_refuel(owned, written).map_err(|_| refuse())?;
            READY
        };
    let next = Tube {
        controller_ship_id: owned.ship, tube_flag: owned.tube_flag, squadron_id: (phase != EMPTY).then_some(squadron),
        class: row.class, task: None, phase: phase.into(), generation, started_at: None, deadline: None, revision: row.revision,
    };
    if fighters::tubes::advance(tx, &next).await.map_err(db_err)?.is_none() { return Err(refuse()); }
    release_job(tx, owned).await?;
    Ok(Some(phase))
}

/// Complete one captured task through the shared core. Not due is returned,
/// not treated as applied.
pub(super) async fn complete(db: &crate::db::Db, world: &crate::space::World, task: &OwnedTask, live: &std::sync::Arc<super::owned::Live>) -> Result<Completion, CallError> {
    if !payload_shape(task) { return Err(refuse()); }
    let now = infinity_core::time::filetime_now();
    let due = task.task == Task::Launch && task.deadline <= now && matches!(prove(db, task).await?, Proof::Pending(_, _));
    let _market = if due { Some(infinity_economy::market::lock().await) } else { None };
    if due {
        let carrier = infinity_storage::dao::characters::selection::ship_id(db, task.controller).await.map_err(db_err)?.filter(|ship| *ship == task.ship).ok_or_else(refuse)?;
        let location = infinity_storage::dao::items::fighters::lock_item(db, carrier).await.map_err(db_err)?.filter(|item| item.owner_id == task.controller && item.flag_id == 0 && item.singleton && item.location_id > 0).ok_or_else(refuse)?;
        let gate = world.lock_condition_snapshot(location.location_id).await.map_err(|_| refuse())?;
        if !live.retain_gate(location.location_id, gate) { return Err(refuse()); }
        let snapshot = world.with(location.location_id, { let (ship, child, controller) = (task.ship, task.squadron, task.controller); move |system| {
            system.expire_projections();
            let ball = system.pilot_ball(controller).filter(|ball| ball.id == ship && ball.mode != crate::space::MODE_WARP && ball.cloak == 0)?;
            let mut sources = system.runtime_sources_anchored(ship, ball.char_id);
            sources.extend(system.runtime_sources_anchored(child, None));
            Some((ball.position_at(system.now_ms()), ball.corp_id, ball.alliance_id, system.projections_on(ship), system.projections_on(child), sources, crate::space::fighters::capture_parent(system, ship, child, controller)))
        } }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("system actor stopped")))?.ok_or_else(refuse)?;
        if !live.retain_snapshot((snapshot.0, snapshot.3, snapshot.4, snapshot.5)) || !live.retain_affiliation((snapshot.1, snapshot.2)) || !snapshot.6.is_some_and(|control| live.retain_control(crate::space::fighters::ControlIntent::Live(control))) { return Err(refuse()); }
    }
    let sde = world.sde().clone();
    let owner = world.fighters().clone();
    db.transaction(|tx, _runner: &mut ()| {
        let sde = sde.clone();
        let owner = owner.clone();
        let (task, live) = (task.clone(), std::sync::Arc::clone(live));
        Box::pin(async move {
            let task = &task;
            super::owned::capture(tx, &live).await.map_err(super::owned::NoRetry)?;
            let mut notices = Outbox::default();
            let completion = match prove(tx, task).await.map_err(super::owned::NoRetry)? {
                Proof::Pending(_, _) if task.task == Task::Landing && now < task.deadline => Completion::NotDue,
                Proof::Pending(_, _) => match complete_owned(tx, &mut notices, &sde, task, now, &owner, &live).await.map_err(super::owned::NoRetry)? {
                    Some(phase) => Completion::Applied(phase),
                    None if now < task.deadline => Completion::NotDue,
                    None => Completion::Obsolete,
                },
                Proof::Superseded => Completion::Obsolete,
            };
            super::owned::seal(&live, super::owned::Answer::Deadline(completion), notices).map_err(super::owned::NoRetry)?;
            Ok::<_, super::owned::NoRetry>(completion)
        })
    }, |completion, ()| async move { Ok(completion) }).await.map_err(|error| error.0)
}

/// Offline scheduler entry. The payload is the committed attempt. A later
/// `jobs::fail` due time is only the retry wake and is never read as the deadline.
pub(crate) fn handle(db: crate::db::Db, world: Arc<crate::space::World>, job: infinity_storage::jobs::Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        // Production constructs both scheduler and World from clones of the same Db.
        // The owner retains World's Db for both the transaction and native status probe.
        let _db = db;
        let owned: OwnedTask = serde_json::from_str(&job.payload)?;
        if !payload_shape(&owned) || job.kind != KIND || job.id != job_id(owned.ship, owned.tube_flag) { anyhow::bail!("invalid fighter completion job"); }
        let owner = world.shared().ok_or_else(|| anyhow::anyhow!("fighter world stopped"))?;
        let answer = owner.fighters().submit(owner.clone(), owned.ship, super::owned::Request::Complete { task: owned, internal: true })
            .map_err(|error| anyhow::anyhow!("{error:?}"))?.await.map_err(|_| anyhow::anyhow!("fighter completion waiter dropped"))?
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        match answer {
            super::owned::Answer::Deadline(Completion::Applied(_)) | super::owned::Answer::Deadline(Completion::Obsolete) => Ok(()),
            super::owned::Answer::Deadline(Completion::NotDue) => Err(anyhow::anyhow!("fighter tube task is not due")),
            super::owned::Answer::Inventory(_) | super::owned::Answer::Launched(_) => Err(anyhow::anyhow!("fighter completion returned inventory")),
            super::owned::Answer::Custody => Err(anyhow::anyhow!("fighter completion returned custody")),
        }
    })
}
