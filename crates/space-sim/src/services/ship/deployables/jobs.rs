//! Durable recovery for one accepted deployable terminal.
//! The job id is `deployable-terminal/<deployment>/<revision>`. Its payload is
//! the immutable fact plus the execution epoch. A resident actor and a cold
//! reader share the same terminal core; neither forges an identity.
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use serde::{Deserialize, Serialize};
use {infinity_storage::{dao::items::space_items, jobs::Job}, crate::{db::Db, space::World}};
use super::terminal::{self, Attempt};

pub(crate) const KIND: &str = "deployable-terminal";
/// Durable phase deadline: one transitional Anchor/Lift readiness.
pub(crate) const LIFECYCLE_KIND: &str = "deployable-lifecycle";

pub(crate) fn id(deployment_id: i64, revision: i64) -> String {
    format!("deployable-terminal/{deployment_id}/{revision}")
}

/// Stable identity of one durable phase-readiness deadline.
pub(crate) fn lifecycle_id(deployment_id: i64, revision: i64) -> String {
    format!("{LIFECYCLE_KIND}/{deployment_id}/{revision}")
}

/// Stable identity of one expiry wakeup. It is not the phase deadline.
pub(crate) fn expiry_id(deployment_id: i64, expires_at: i64) -> String {
    format!("{LIFECYCLE_KIND}/expiry/{deployment_id}/{expires_at}")
}

/// Exact identity one phase deadline needs; the phase to reach is derived from
/// the durable row, never from the payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LifecycleJob {
    pub item_id: i64,
    pub deployment_id: i64,
    pub operation: i64,
    pub epoch: i64,
    pub location_id: i64,
}

/// Register the readiness deadline for one accepted manual phase. The job is
/// idempotent on its deployment/revision identity.
pub(crate) async fn ensure_lifecycle(ex: &(impl infinity_storage::Executor + ?Sized), claim: &crate::space::system::PhaseClaim) -> Result<(), infinity_storage::Error> {
    let job = Job {
        id: lifecycle_id(claim.deployment_id, claim.operation),
        kind: LIFECYCLE_KIND.into(),
        due_at: claim.candidate.phase_ready_at,
        payload: serde_json::to_string(&LifecycleJob {
            item_id: claim.item_id, deployment_id: claim.deployment_id, operation: claim.operation,
            epoch: claim.epoch, location_id: claim.location_id,
        }).map_err(|error| infinity_storage::Error::Progress(anyhow::anyhow!("lifecycle job payload: {error}")))?,
    };
    infinity_storage::dao::jobs::ensure_once(ex, &job, infinity_core::time::filetime_now()).await.map(|_| ())
}
/// Repair missing phase and expiry wakeups for deployments that predate those jobs.
/// `ensure_once` leaves an existing job, its lease and its deadline untouched.
pub async fn recover_deadlines(db: &crate::db::Db) -> Result<(), infinity_service::call::CallError> {
    let mut after = 0;
    loop {
        let page = space_items::page_after(db, after, 256).await.map_err(infinity_service::call::db_err)?;
        if page.is_empty() { break; }
        for row in &page {
            after = row.item_id;
            let location = infinity_storage::dao::items::loading::load_items(db, infinity_storage::dao::items::loading::ItemQuery::Id(row.item_id)).await
                .map_err(infinity_service::call::db_err)?.into_iter().next().map(|item| item.location_id);
            let Some(location_id) = location else { continue; };
            let identity = LifecycleJob { item_id: row.item_id, deployment_id: row.deployment_id, operation: row.revision, epoch: row.terminal_epoch, location_id };
            let payload = serde_json::to_string(&identity).map_err(|error| infinity_service::call::CallError::Internal(error.into()))?;
            let now = infinity_core::time::filetime_now();
            if matches!(row.phase.as_str(), "anchoring" | "unanchoring" | "deploying" | "reinforced") {
                let phase = Job { id: lifecycle_id(row.deployment_id, row.revision), kind: LIFECYCLE_KIND.into(), due_at: row.phase_ready_at, payload: payload.clone() };
                infinity_storage::dao::jobs::ensure_once(db, &phase, now).await.map_err(infinity_service::call::db_err)?;
            }
            let expiry = Job { id: expiry_id(row.deployment_id, row.expires_at), kind: LIFECYCLE_KIND.into(), due_at: row.expires_at, payload };
            infinity_storage::dao::jobs::ensure_once(db, &expiry, now).await.map_err(infinity_service::call::db_err)?;
        }
        if page.len() < 256 { break; }
    }
    Ok(())
}

pub(crate) fn lifecycle_of(job: &Job) -> anyhow::Result<LifecycleJob> {
    if job.kind != LIFECYCLE_KIND { return Err(malformed()); }
    let data: LifecycleJob = serde_json::from_str(&job.payload).map_err(|_| malformed())?;
    let phase = job.id == lifecycle_id(data.deployment_id, data.operation);
    let expiry = job.id.strip_prefix(&format!("{LIFECYCLE_KIND}/expiry/{}/", data.deployment_id))
        .and_then(|rest| rest.parse::<i64>().ok()).is_some();
    if !phase && !expiry { return Err(malformed()); }
    Ok(data)
}


/// Scheduler entry for one phase deadline. This is a pure trigger: a resident
/// actor folds its in-memory `current` to the stable phase (dirty) and the next
/// joint checkpoint materializes it. It never writes the lifecycle row itself.
/// A missing actor is not success: the durable row must already be stable and
/// past this operation, otherwise the job stays pending for a later owner.
pub(crate) fn handle_lifecycle(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let data = lifecycle_of(&job)?;
        let expiry_job = job.id.starts_with(&format!("{LIFECYCLE_KIND}/expiry/"));
        // First turn classifies only: a due row is not reserved yet. The
        // market-ordered second turn below re-verifies the fresh row and
        // reserves. Ordinary folds still fold here without the market.
        enum Verdict { Consume, Refused, Due }
        let classified = world.with(data.location_id, {
            let data = data;
            move |system| {
                let now = infinity_core::time::filetime_now();
                let row = system.deployable(data.item_id)?;
                if row.deployment_id != data.deployment_id || row.epoch != data.epoch { return Some(Verdict::Consume); }
                if row.current.expires_at <= now { return Some(Verdict::Due); }
                // The deadline is consumed once the actor is already past its
                // operation: the cold fold or a later revision proves the row,
                // and an old expiry wakeup yields to the live extended deadline.
                // A depot's deploying/reinforced countdown outlives a renewal's
                // revision bump: its fold still owns the deadline.
                if expiry_job || (row.current.revision > data.operation
                    && !matches!(row.current.phase, super::PHASE_DEPLOYING | super::PHASE_REINFORCED)) { return Some(Verdict::Consume); }
                Some(if system.fold_due(data.item_id, data.deployment_id, data.operation) { Verdict::Consume } else { Verdict::Refused })
            }
        }).await;
        let decision = match classified {
            Some(Some(Verdict::Due)) => {
                // The due-expiry reservation runs in the market order: leave
                // the actor for the lock, then a second fresh turn re-verifies
                // the same deployment identity and current expiry before
                // reserving. A renewal that landed during the wait moves the
                // deadline and the stale reservation is refused.
                world.with(data.location_id, move |system| {
                    let now = infinity_core::time::filetime_now();
                    let row = system.deployable(data.item_id)?;
                    if row.deployment_id != data.deployment_id || row.epoch != data.epoch
                        || row.current.expires_at > now { return Some(false); }
                    Some(system.begin_expiry(data.item_id, data.deployment_id, row.current.expires_at, row.epoch))
                }).await
            }
            Some(Some(Verdict::Consume)) => Some(Some(true)),
            Some(Some(Verdict::Refused)) | Some(None) => Some(Some(false)),
            None => None,
        };
        match decision {
            Some(Some(true)) => Ok(()),
            Some(_) => Err(anyhow::anyhow!("lifecycle fold is not due or was refused")),
            None => {
                // A missing actor is success only for a genuinely cold system
                // whose durable row already proves the fold; otherwise the job
                // stays pending. A due expiry is not a fold: it stays pending
                // until the shared terminal deletes it.
                if world.require_cold_system(data.location_id).is_err() {
                    return Err(anyhow::anyhow!("lifecycle actor is absent for a live system"));
                }
                let row = space_items::get(&db, data.item_id).await
                    .map_err(|error| anyhow::anyhow!("lifecycle row read: {error}"))?;
                let Some(row) = row else { return Err(anyhow::anyhow!("lifecycle row is absent")); };
                if row.deployment_id != data.deployment_id || row.terminal_epoch < data.epoch {
                    return Err(anyhow::anyhow!("lifecycle row moved"));
                }
                let now = infinity_core::time::filetime_now();
                // A superseded expiry wakeup is consumed; a genuinely due one
                // stays pending until the shared terminal, never reported done.
                if expiry_job && row.expires_at > job.due_at { return Ok(()); }
                // A genuinely due expiry completes cold through the same
                // pending, job, receipt and subtree executor, never a
                // re-anchored publication and never a pending wakeup forever.
                if row.expires_at <= now {
                    return expire_cold(&db, &world, &data).await.map_err(|error| match error {
                        infinity_service::call::CallError::Internal(inner) => inner,
                        infinity_service::call::CallError::User { msg, .. } => anyhow::anyhow!("cold expiry refused: {msg}"),
                    });
                }
                if matches!(row.phase.as_str(), "anchored" | "unanchored" | "active") && row.revision > data.operation {
                    Ok(())
                } else {
                    Err(anyhow::anyhow!("cold lifecycle fold is still pending"))
                }
            }
        }
    })
}

fn malformed() -> anyhow::Error { anyhow::anyhow!("malformed deployable terminal job") }

/// Decode the original immutable payload. Its stored execution epoch is not
/// rewritten when the durable pending or actor epoch advances.
pub(super) fn attempt_of(job: &Job) -> anyhow::Result<Attempt> {
    let mut parts = job.id.split('/');
    if parts.next() != Some(KIND) || job.kind != KIND { return Err(malformed()); }
    let deployment: i64 = parts.next().ok_or_else(malformed)?.parse().map_err(|_| malformed())?;
    let revision: i64 = parts.next().ok_or_else(malformed)?.parse().map_err(|_| malformed())?;
    if parts.next().is_some() || deployment <= 0 || revision < 0 { return Err(malformed()); }
    let attempt: Attempt = serde_json::from_str(&job.payload).map_err(|_| malformed())?;
    let fact = &attempt.fact;
    let kind_ok = match fact.terminal_kind.as_str() {
        "Scoop" => fact.expected_expires_at.is_none() && fact.destination_owner_id.is_some()
            && fact.destination_location_id.is_some() && fact.destination_flag_id.is_some() && fact.actor_character_id.is_some(),
        "Expired" => fact.expected_expires_at.is_some() && fact.destination_owner_id.is_none()
            && fact.destination_location_id.is_none() && fact.destination_flag_id.is_none() && fact.actor_character_id.is_none(),
        "Destroyed" => fact.expected_expires_at.is_none() && fact.destination_owner_id.is_none()
            && fact.destination_location_id.is_none() && fact.destination_flag_id.is_none() && fact.actor_character_id.is_none(),
        _ => false,
    };
    if fact.deployment_id != deployment || fact.operation_revision != revision || fact.format_version != space_items::TERMINAL_FORMAT_VERSION
        || !kind_ok || fact.policy_namespace.is_empty() || fact.policy_version.is_empty() || attempt.expected_epoch < 0 {
        return Err(malformed());
    }
    Ok(attempt)
}


/// Retire the exact claim for a positively committed terminal, then admit the
/// can its cargo plan spawned. `finalizes` is bool-shaped like the callers'
/// bail contract; a missing row or actor stays durable for cold loading.
async fn claim_finalizes(db: &Db, world: &Arc<World>, sde: &std::sync::Arc<infinity_sde::Sde>, attempt: &Attempt, claim: &(i64, i64, u64, Arc<std::sync::atomic::AtomicBool>, crate::space::system::TerminalCapture)) -> bool {
    let (epoch, combat, generation) = (claim.1, claim.2, claim.3.clone());
    let fact = attempt.fact.clone();
    if !super::cargo::admit_can(db, world, sde, &fact).await.unwrap_or(false) { return false; }
    world.with(fact.source_location_id, {
        let fact = fact.clone();
        move |system| system.finalize_terminal(fact.item_id, fact.deployment_id, fact.operation_revision, epoch, combat, &generation)
    }).await.unwrap_or(false)
}
/// Resolve a genuine cold destination refusal as an abort of the existing
/// operation. Shared by both cold attempts so a retry cannot leave a
/// re-Scoopable pending. A missing job/authority stays unresolved.
async fn cold_refusal(db: &Db, sde: &std::sync::Arc<infinity_sde::Sde>, attempt: &Attempt) -> Result<(), infinity_service::call::CallError> {
    let unknown = || infinity_service::call::CallError::Internal(anyhow::anyhow!("deployable terminal outcome is unknown"));
    match terminal::abort_pending(db, sde, attempt).await {
        Ok(terminal::Disposition::Aborted { .. }) | Ok(terminal::Disposition::Committed) => Ok(()),
        Ok(_) => Err(unknown()),
        Err(error) => Err(error),
    }
}

/// Complete one durable terminal while the exact system has no actor owner.
async fn run_cold(db: &Db, world: &World, scope: &crate::services::inventory::reachability::ColdScope<'_>, job: &Job, original: &Attempt) -> Result<(), infinity_service::call::CallError> {
    use crate::services::inventory::reachability::ColdOwnEndpoint; use infinity_service::call::{db_err, CallError}; use infinity_service::identity::Identity;
    use infinity_storage::dao::items::parent_locks::{LockRequest, LockStrength};
    use crate::db::outbox::Outbox;
    let unknown = || CallError::Internal(anyhow::anyhow!("deployable terminal outcome is unknown"));
    if !std::ptr::eq(world, scope.world()) || original.fact.source_location_id != scope.system() { return Err(unknown()); }
    // Applied by the runner: an exact aborted cut or committed receipt is positive
    // disposal even with no actor, actor claim, destination or pending envelope.
    match terminal::observe(db, world.sde(), &original.fact, Some(job)).await? {
        terminal::Observation::Committed | terminal::Observation::Aborted(_) => return Ok(()),
        _ => {}
    }
    let (job, original, sde) = (job.clone(), original.clone(), world.sde().clone());
    let attempt = db.transaction(|tx, _: &mut Outbox| {
        let (job, original, sde) = (job.clone(), original.clone(), sde.clone());
        Box::pin(async move {
            terminal::read_committed(tx).await?;
            let fact = &original.fact;
            let requests = [LockRequest { item_id: fact.item_id, strength: LockStrength::Update }];
            let _locks = infinity_service::items::custody::lock_items(tx, &sde, &requests, &[fact.item_id]).await?;
            let state = space_items::lock(tx, fact.item_id).await.map_err(db_err)?.ok_or_else(unknown)?;
            let pending: terminal::PendingTerminal = serde_json::from_value(state.pending_terminal.clone().ok_or_else(unknown)?).map_err(|_| unknown())?;
            let kind_ok = match state.kind.as_str() {
                super::KIND_DISRUPTOR => state.field_radius_m.is_finite() && state.field_radius_m > 0.0,
                super::KIND_DEPOT | super::KIND_TRACTOR => state.field_radius_m == 0.0,
                super::KIND_CYNO => state.field_radius_m == 0.0 && fact.terminal_kind != "Scoop",
                kind if super::remaining_kind(kind) => state.field_radius_m == 0.0 && fact.terminal_kind != "Scoop",
                kind if crate::services::ship::space_items::container_kind(kind) => state.field_radius_m == 0.0,
                _ => false,
            };
            if pending.fact != *fact || pending.format_version != fact.format_version || pending.phase != state.phase
                || pending.expires_at != state.expires_at || state.deployment_id != fact.deployment_id
                || state.revision != fact.operation_revision || state.terminal_epoch < original.expected_epoch
                || !kind_ok
                || (fact.terminal_kind == "Scoop" && !matches!(state.phase.as_str(), super::PHASE_UNANCHORED | super::PHASE_DEPLOYING | super::PHASE_ACTIVE | super::PHASE_REINFORCED))
                || fact.source_flag_id != 0
                || state.policy_namespace != fact.policy_namespace || state.policy_version != fact.policy_version {
                return Err(unknown());
            }
            let stored = infinity_storage::dao::jobs::lock_job(tx, &job.id).await.map_err(db_err)?.ok_or_else(unknown)?;
            if stored.kind != job.kind || stored.payload != job.payload || attempt_of(&stored).map_err(|_| unknown())? != original {
                return Err(unknown());
            }
            Ok(Attempt { fact: original.fact, expected_epoch: state.terminal_epoch })
        })
    }, |value, _| async move { Ok(value) }).await?;
    let fact = &attempt.fact;
    let pin = crate::lua::retained_content(&fact.policy_namespace, &fact.policy_version)?;
    if pin.fields_deployables().is_none_or(|policy| !policy.lifecycle() || !policy.extensions().is_some_and(|rule| rule.manual)) {
        return Err(unknown());
    }
    if matches!(fact.terminal_kind.as_str(), "Expired" | "Destroyed") {
        let execute = |attempt: Attempt| {
            let sde = sde.clone();
            async move {
                db.transaction(|tx, outbox: &mut Outbox| {
                    let (sde, attempt) = (sde.clone(), attempt.clone());
                    Box::pin(async move { terminal::execute_in(tx, &sde, outbox, &attempt, terminal::ExecutionInput::Expiry { rows: &[] }).await })
                }, |value, outbox| async move { crate::db::outbox::dispatch_world(value, outbox, world) }).await
            }
        };
        let first_error = match execute(attempt.clone()).await {
            Ok(terminal::Disposition::Committed) => return Ok(()),
            Ok(_) => None,
            Err(error) => Some(error),
        };
        return match terminal::reconcile(db, &sde, &attempt).await {
            Ok(terminal::Disposition::Committed) => Ok(()),
            Ok(terminal::Disposition::RetryReady { expected_epoch }) => match execute(Attempt { expected_epoch, ..attempt }).await {
                Ok(terminal::Disposition::Committed) => Ok(()),
                Ok(_) => Err(first_error.unwrap_or_else(unknown)),
                Err(error) => Err(match first_error {
                    Some(first) => CallError::Internal(anyhow::anyhow!("terminal attempt failed: {first:?}; retry failed: {error:?}")),
                    None => error,
                }),
            },
            Ok(_) => Err(first_error.unwrap_or_else(unknown)),
            Err(error) => Err(match first_error {
                Some(first) => CallError::Internal(anyhow::anyhow!("terminal attempt failed: {first:?}; reconciliation failed: {error:?}")),
                None => error,
            }),
        };
    }
    let character = fact.actor_character_id.ok_or_else(unknown)?;
    let ship = fact.destination_location_id.ok_or_else(unknown)?;
    let flag = fact.destination_flag_id;
    if fact.source_location_id != scope.system() || fact.destination_owner_id.is_none()
        || !matches!(flag, Some(value) if value == i64::from(infinity_core::consts::FLAG_CARGO) || value == i64::from(infinity_core::consts::FLAG_FLEET_HANGAR)) {
        return Err(unknown());
    }
    let current = infinity_storage::dao::characters::ship::current(db, character).await.map_err(db_err)?.ok_or_else(unknown)?;
    let identity = Identity { char_id: character, ship_id: Some(ship), corp_id: current.corporation, station_id: current.station, system_id: current.system };
    let endpoint = match ColdOwnEndpoint::capture(scope, db, identity).await {
        Ok(mut endpoint) => {
            if let Some(flag) = flag.and_then(|value| i32::try_from(value).ok()) { endpoint.set_flag(flag); }
            endpoint
        }
        Err(error) => return if terminal::historical(db, &sde, fact).await? { Ok(()) } else { Err(error) },
    };
    let capture = endpoint.capture_data();
    let execute = |attempt: Attempt| {
        let (capture, sde) = (capture.clone(), sde.clone());
        async move {
            db.transaction(|tx, outbox: &mut Outbox| {
                let (capture, sde, attempt) = (capture.clone(), sde.clone(), attempt.clone());
                Box::pin(async move { terminal::execute_in(tx, &sde, outbox, &attempt, terminal::ExecutionInput::Cold { capture: &capture }).await })
            }, |value, outbox| async move { crate::services::inventory::notifications::dispatch_pilot(value, outbox, world, character) }).await
        }
    };
    let first_error = match execute(attempt.clone()).await {
        Ok(terminal::Disposition::Committed) => return Ok(()),
        // A genuine cold destination refusal resolves the existing operation as
        // an abort; it never retries the old Scoop. Missing authority is Internal
        // and stays unresolved.
        Ok(terminal::Disposition::NotExecuted) => return cold_refusal(db, &sde, &attempt).await,
        Ok(_) => None,
        Err(error) => Some(error),
    };
    let resolution = match terminal::reconcile(db, &sde, &attempt).await {
        Ok(resolution) => resolution,
        Err(error) => return Err(match first_error {
            Some(first) => CallError::Internal(anyhow::anyhow!("terminal attempt failed: {first:?}; reconciliation failed: {error:?}")),
            None => error,
        }),
    };
    match resolution {
        terminal::Disposition::Committed => Ok(()),
        terminal::Disposition::RetryReady { expected_epoch } => {
            let retry = Attempt { expected_epoch, ..attempt };
            match execute(retry.clone()).await {
                Ok(terminal::Disposition::Committed) => Ok(()),
                // The retried T can also be refused; resolve it as the same cold
                // abort instead of leaving a re-Scoopable pending.
                Ok(terminal::Disposition::NotExecuted) => cold_refusal(db, &sde, &retry).await,
                Ok(_) => Err(first_error.unwrap_or_else(unknown)),
                Err(error) => Err(match first_error {
                    Some(first) => CallError::Internal(anyhow::anyhow!("terminal attempt failed: {first:?}; retry failed: {error:?}")),
                    None => error,
                }),
            }
        }
        _ => Err(first_error.unwrap_or_else(unknown)),
    }
}

/// Complete one genuinely due expiry while the exact system has no actor. The
/// cold path locks the same complete subtree, freezes the Expired fact,
/// pending envelope and durable job the resident reservation would have
/// produced, then runs the shared executor with the same receipt and Unknown.
async fn expire_cold(db: &Db, world: &World, data: &LifecycleJob) -> Result<(), infinity_service::call::CallError> {
    use infinity_service::call::{db_err, CallError};
    use infinity_storage::dao::items::parent_locks::{LockRequest, LockStrength};
    use crate::db::outbox::Outbox;
    let unknown = || CallError::Internal(anyhow::anyhow!("deployable terminal outcome is unknown"));
    let (sde, data) = (world.sde().clone(), *data);
    let attempt = db.transaction(|tx, _: &mut Outbox| {
        let (sde, data) = (sde.clone(), data);
        Box::pin(async move {
            terminal::read_committed(tx).await?;
            let state = space_items::lock(tx, data.item_id).await.map_err(db_err)?.ok_or_else(unknown)?;
            let now = infinity_core::time::filetime_now();
            if state.deployment_id != data.deployment_id || state.terminal_epoch < data.epoch
                || state.expires_at <= 0 || state.expires_at > now || state.pending_terminal.is_some()
                || !(state.kind == super::KIND_DISRUPTOR || state.kind == super::KIND_DEPOT || state.kind == super::KIND_TRACTOR || state.kind == super::KIND_CYNO || super::remaining_kind(&state.kind) || crate::services::ship::space_items::container_kind(&state.kind))
                || !matches!(state.phase.as_str(), "unanchored" | "anchoring" | "anchored" | "unanchoring" | super::PHASE_DEPLOYING | super::PHASE_ACTIVE | super::PHASE_REINFORCED) {
                return Err(unknown());
            }
            let subtree = infinity_storage::dao::items::inventory::descendants(tx, &[data.item_id]).await.map_err(db_err)?;
            if !subtree.contains(&data.item_id) { return Err(unknown()); }
            let requests: Vec<_> = subtree.iter().map(|item_id| LockRequest { item_id: *item_id, strength: LockStrength::Update }).collect();
            let _locks = infinity_service::items::custody::lock_items(tx, &sde, &requests, &[data.item_id]).await?;
            if infinity_storage::dao::items::inventory::descendants(tx, &[data.item_id]).await.map_err(db_err)? != subtree
                || infinity_storage::dao::items::inventory::has_clone_child(tx, &subtree).await.map_err(db_err)? { return Err(unknown()); }
            let item = infinity_service::items::load_items(tx, &sde, infinity_storage::dao::items::loading::ItemQuery::Id(data.item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(unknown)?;
            if item.owner_id <= 0 || item.location_id != data.location_id || item.flag_id != 0 || !item.singleton || item.quantity != 1 { return Err(unknown()); }
            let cargo_ids: Vec<i64> = subtree.iter().copied().filter(|item_id| *item_id != data.item_id).collect();
            let children = infinity_service::items::load_items(tx, &sde, infinity_storage::dao::items::loading::ItemQuery::Ids(&cargo_ids)).await.map_err(db_err)?;
            if children.len() != cargo_ids.len() { return Err(unknown()); }
            if !children.is_empty()
                && (!(state.kind == super::KIND_DEPOT || state.kind == super::KIND_TRACTOR || crate::services::ship::space_items::container_kind(&state.kind))
                    || space_items::any_state(tx, &cargo_ids).await.map_err(db_err)?) { return Err(unknown()); }
            let operation_revision = state.revision.checked_add(1).ok_or_else(unknown)?;
            let prepared_epoch = state.terminal_epoch.checked_add(1).ok_or_else(unknown)?;
            let fact = terminal::TerminalFact {
                deployment_id: data.deployment_id, item_id: data.item_id, operation_revision,
                format_version: infinity_storage::dao::items::space_items::TERMINAL_FORMAT_VERSION, terminal_kind: terminal::EXPIRED.into(),
                type_id: i64::from(item.type_id), source_owner_id: item.owner_id, source_location_id: data.location_id, source_flag_id: 0,
                policy_namespace: state.policy_namespace.clone(), policy_version: state.policy_version.clone(),
                occurred_at: now, actor_character_id: None, destination_owner_id: None,
                destination_location_id: None, destination_flag_id: None, expected_expires_at: Some(state.expires_at),
                cargo: super::cargo::plan(&children, data.item_id, terminal::EXPIRED, 0, data.deployment_id, operation_revision).ok_or_else(unknown)?, can: None,
                report: None,
            };
            let attempt = terminal::Attempt { fact: fact.clone(), expected_epoch: prepared_epoch };
            let pending = terminal::PendingTerminal { format_version: fact.format_version, fact, phase: state.phase.clone(), expires_at: state.expires_at };
            let envelope = serde_json::to_value(&pending).map_err(|error| CallError::Internal(error.into()))?;
            if !space_items::claim_pending(tx, data.item_id, data.deployment_id, state.revision, operation_revision, state.terminal_epoch,
                prepared_epoch, &state.phase, &state.policy_namespace, &state.policy_version, &envelope).await.map_err(db_err)? { return Err(unknown()); }
            let job = infinity_storage::jobs::Job {
                id: super::jobs::id(data.deployment_id, operation_revision), kind: KIND.into(), due_at: now,
                payload: serde_json::to_string(&attempt).map_err(|error| CallError::Internal(error.into()))?,
            };
            if infinity_storage::dao::jobs::ensure_once(tx, &job, now).await.map_err(db_err)? != 1 { return Err(unknown()); }
            Ok(attempt)
        })
    }, |value, _| async move { Ok(value) }).await?;
    // The shared executor, the run_cold recipe: execute once, fence, retry once.
    let execute = |attempt: terminal::Attempt| {
        let sde = sde.clone();
        async move {
            db.transaction(|tx, outbox: &mut Outbox| {
                let (sde, attempt) = (sde.clone(), attempt.clone());
                Box::pin(async move { terminal::execute_in(tx, &sde, outbox, &attempt, terminal::ExecutionInput::Expiry { rows: &[] }).await })
            }, |value, outbox| async move { crate::db::outbox::dispatch_world(value, outbox, world) }).await
        }
    };
    let first_error = match execute(attempt.clone()).await {
        Ok(terminal::Disposition::Committed) => return Ok(()),
        Ok(_) => None,
        Err(error) => Some(error),
    };
    match terminal::reconcile(db, &sde, &attempt).await {
        Ok(terminal::Disposition::Committed) => Ok(()),
        Ok(terminal::Disposition::RetryReady { expected_epoch }) => match execute(terminal::Attempt { expected_epoch, ..attempt }).await {
            Ok(terminal::Disposition::Committed) => Ok(()),
            Ok(_) => Err(first_error.unwrap_or_else(unknown)),
            Err(error) => Err(match first_error {
                Some(first) => CallError::Internal(anyhow::anyhow!("cold expiry attempt failed: {first:?}; retry failed: {error:?}")),
                None => error,
            }),
        },
        Ok(_) => Err(first_error.unwrap_or_else(unknown)),
        Err(error) => Err(match first_error {
            Some(first) => CallError::Internal(anyhow::anyhow!("cold expiry attempt failed: {first:?}; reconciliation failed: {error:?}")),
            None => error,
        }),
    }
}
/// Recover every pending lifecycle before the cold system can be published.
pub(crate) async fn recover_cold(db: &Db, world: &World, scope: &crate::services::inventory::reachability::ColdScope<'_>) -> Result<(), infinity_service::call::CallError> {
    use infinity_service::call::{db_err, CallError};
    use crate::db::outbox::Outbox;
    if !std::ptr::eq(world, scope.world()) {
        return Err(CallError::Internal(anyhow::anyhow!("cold scope belongs to another world")));
    }
    for state in space_items::in_system(db, scope.system()).await.map_err(db_err)? {
        if state.pending_terminal.is_none() { continue; }
        let id = id(state.deployment_id, state.revision);
        let job = db.transaction(|tx, _: &mut Outbox| {
            let id = id.clone();
            Box::pin(async move { infinity_storage::dao::jobs::lock_job(tx, &id).await.map_err(db_err) })
        }, |job, _| async move { Ok(job) }).await?
            .ok_or_else(|| CallError::Internal(anyhow::anyhow!("pending deployable job is missing")))?;
        let attempt = attempt_of(&job).map_err(|error| CallError::Internal(error))?;
        if terminal::historical(db, world.sde(), &attempt.fact).await? { continue; }
        if let Err(error) = run_cold(db, world, scope, &job, &attempt).await {
            match terminal::historical(db, world.sde(), &attempt.fact).await {
                Ok(true) => {}
                Ok(false) => return Err(error),
                Err(proof) => return Err(CallError::Internal(anyhow::anyhow!("cold terminal failed: {error:?}; receipt proof failed: {proof:?}"))),
            }
        }
    }
    Ok(())
}



/// Release the in-flight executor slot after a recovery took it but could not
/// hand the claim to the shared owner (SQL or ordinary payload failure).
async fn release_slot(world: &Arc<World>, fact: &terminal::TerminalFact, combat: u64, membership: u64) {
    let fact = fact.clone();
    world.with(fact.source_location_id, move |system| { system.release_pending_combat(fact.item_id, combat, membership); }).await;
}

pub(crate) fn handle(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let attempt = attempt_of(&job)?;
        let observation = terminal::observe(&db, world.sde(), &attempt.fact, Some(&job)).await.map_err(|error| anyhow::anyhow!("{error:?}"))?;
        let resident = world.with(attempt.fact.source_location_id, {
            let fact = attempt.fact.clone();
            move |system| system.terminal_claim(fact.item_id, fact.deployment_id, fact.operation_revision)
        }).await;
        let claim = resident.flatten();
        if claim.is_none() {
            match &observation {
                terminal::Observation::Committed | terminal::Observation::Aborted(_) => {
                    // Positive disposal only once the old claim is genuinely
                    // released; a surviving terminal hold keeps the job pending.
                    let revision = attempt.fact.operation_revision.saturating_add(1);
                    let released = world.with(attempt.fact.source_location_id, {
                        let (item, deployment, operation) = (attempt.fact.item_id, attempt.fact.deployment_id, attempt.fact.operation_revision);
                        move |system| system.terminal_released(item, deployment, operation, revision)
                    }).await.unwrap_or(true);
                    if !released { anyhow::bail!("deployable terminal claim is still live"); }
                    return Ok(());
                }
                terminal::Observation::Prepared | terminal::Observation::Unknown => {}
            }
            let market = infinity_economy::market::lock().await;
            if world.require_cold_system(attempt.fact.source_location_id).is_err() {
                drop(market);
                if terminal::historical(&db, world.sde(), &attempt.fact).await.map_err(|error| anyhow::anyhow!("{error:?}"))? {
                    let claim = world.with(attempt.fact.source_location_id, {
                        let fact = attempt.fact.clone();
                        move |system| system.terminal_claim(fact.item_id, fact.deployment_id, fact.operation_revision)
                    }).await.flatten();
                    if let Some(claim) = claim {
                        if !claim_finalizes(&db, &world, world.sde(), &attempt, &claim).await { anyhow::bail!("deployable terminal finalization missed its reservation"); }
                    }
                    return Ok(());
                }
                anyhow::bail!("deployable terminal actor reservation is absent");
            }
            let scope = crate::services::inventory::reachability::ColdScope::new(&world, attempt.fact.source_location_id, &market)
                .map_err(|error| anyhow::anyhow!("{error:?}"))?;
            return match run_cold(&db, &world, &scope, &job, &attempt).await {
                Ok(()) => Ok(()),
                Err(error) => match terminal::historical(&db, world.sde(), &attempt.fact).await {
                    Ok(true) => Ok(()),
                    Ok(false) => Err(anyhow::anyhow!("{error:?}")),
                    Err(proof) => Err(anyhow::anyhow!("cold terminal failed: {error:?}; receipt proof failed: {proof:?}")),
                },
            };
        }
        // Take the existing parked executor before acting: an active native or
        // callback owns the same in-flight slot and must not lose its witness.
        let Some(claim) = world.with(attempt.fact.source_location_id, {
            let fact = attempt.fact.clone();
            move |system| system.acquire_parked_terminal(fact.item_id, fact.deployment_id, fact.operation_revision)
        }).await.flatten() else {
            anyhow::bail!("deployable terminal executor is active");
        };
        let claim_epoch = claim.1;
        if claim_epoch < attempt.expected_epoch {
            release_slot(&world, &attempt.fact, claim.2, claim.4.membership).await;
            anyhow::bail!("deployable terminal epoch is older than its attempt");
        }
        let placeholder = crate::space::system::Lifecycle {
            phase: "unanchored", phase_started_at: 0, phase_ready_at: 0, expires_at: 0,
            last_interaction_at: 0, revision: claim.0,
        };
        let mut reserved = terminal::Reservation {
            fact: attempt.fact.clone(), saved_revision: claim.0, expected_epoch: claim_epoch, phase: String::new(), expires_at: 0,
            saved: placeholder, current: placeholder,
            combat_token: claim.2, capture: claim.4.clone(), generation: claim.3.clone(), position_version: String::new(),
        };
        let mut current = attempt.clone();
        current.expected_epoch = claim_epoch;
        match observation {
            terminal::Observation::Committed => {
                if !claim_finalizes(&db, &world, world.sde(), &current, &claim).await {
                    release_slot(&world, &current.fact, claim.2, claim.4.membership).await;
                    anyhow::bail!("deployable terminal finalization missed its reservation");
                }
                Ok(())
            }
            terminal::Observation::Aborted(cut) => {
                terminal::owner::handback_abort(&world, &reserved, cut).await.map(|_| ()).map_err(|error| anyhow::anyhow!("{error:?}"))
            }
            terminal::Observation::Prepared => {
                let pending = match space_items::get(&db, attempt.fact.item_id).await {
                    Ok(Some(pending)) => pending,
                    Ok(None) => {
                        release_slot(&world, &attempt.fact, claim.2, claim.4.membership).await;
                        anyhow::bail!("deployable terminal pending row is absent");
                    }
                    Err(error) => {
                        release_slot(&world, &attempt.fact, claim.2, claim.4.membership).await;
                        return Err(error.into());
                    }
                };
                if pending.deployment_id != attempt.fact.deployment_id || pending.revision != attempt.fact.operation_revision || pending.terminal_epoch != claim_epoch {
                    release_slot(&world, &attempt.fact, claim.2, claim.4.membership).await;
                    anyhow::bail!("deployable terminal pending envelope moved");
                }
                let stored: terminal::PendingTerminal = match serde_json::from_value(pending.pending_terminal.clone().unwrap_or(serde_json::Value::Null)) {
                    Ok(stored) => stored,
                    Err(_) => {
                        release_slot(&world, &attempt.fact, claim.2, claim.4.membership).await;
                        return Err(malformed());
                    }
                };
                if stored.fact != attempt.fact || stored.phase != pending.phase || stored.expires_at != pending.expires_at {
                    release_slot(&world, &attempt.fact, claim.2, claim.4.membership).await;
                    anyhow::bail!("deployable terminal pending envelope moved");
                }
                reserved.phase = pending.phase;
                reserved.expires_at = pending.expires_at;
                match terminal::owner::run_prepared(&db, &world, world.sde(), current, reserved).await {
                    Ok(_) => Ok(()),
                    Err(error) => Err(anyhow::anyhow!("{error:?}")),
                }
            }
            terminal::Observation::Unknown => {
                release_slot(&world, &attempt.fact, claim.2, claim.4.membership).await;
                anyhow::bail!("deployable terminal pending state is unknown");
            }
        }
    })
}
