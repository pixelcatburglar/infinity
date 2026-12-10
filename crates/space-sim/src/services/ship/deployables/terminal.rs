//! One own-cargo Scoop terminal shared by the live call and its recovery job.
//! `TerminalFact` is the immutable receipt identity. Pending freezes the
//! admitted phase and expiry beside it. The execution epoch travels separately
//! and is the only value a retry may replace.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::{atomic::AtomicBool, Arc};

use {infinity_storage::{dao::{jobs, items::{inventory, loading::ItemQuery, parent_locks::{LockRequest, LockStrength}, positions, space_items::{self, SpaceItem, TerminalReceipt}}}, Executor}, crate::{db::{outbox::Outbox, Transaction}, services::{inventory::{destination::{Custody, Destination}, movement, reachability::Reachability, access::Container}}, space::{system::{persistence, TerminalCapture}, World}}}; use infinity_service::call::{db_err, notify_error, CallError}; use infinity_service::identity::Identity; use infinity_service::items::{load_items, custody as destination};
use infinity_core::time::filetime_now;
pub(crate) mod owner;
mod pending;

/// Typed format shared by the pending envelope, receipt and job payload.
const FORMAT_VERSION: i32 = space_items::TERMINAL_FORMAT_VERSION;
/// Terminal kinds this route accepts.
pub(super) const SCOOP: &str = "Scoop";
pub(super) const EXPIRED: &str = "Expired";
pub(super) const DESTROYED: &str = "Destroyed";
/// Frozen scalar receipt identity. A retry never rewrites these fields.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct TerminalFact {
    pub deployment_id: i64,
    pub item_id: i64,
    pub operation_revision: i64,
    pub format_version: i32,
    pub terminal_kind: String,
    pub type_id: i64,
    pub source_owner_id: i64,
    pub source_location_id: i64,
    pub source_flag_id: i64,
    pub policy_namespace: String,
    pub policy_version: String,
    pub occurred_at: i64,
    pub actor_character_id: Option<i64>,
    pub destination_owner_id: Option<i64>,
    pub destination_location_id: Option<i64>,
    pub destination_flag_id: Option<i64>,
    pub expected_expires_at: Option<i64>,
    /// The complete child dispositions prepare froze for this operation.
    /// `#[serde(default)]` keeps envelopes and jobs written before cargo
    /// plans decodable; those older facts always name a leaf root.
    #[serde(default)]
    pub cargo: Vec<super::cargo::TerminalCargoLine>,
    /// The can this operation spawns for `to_can` children, frozen before the
    /// first write so a retry never rolls a second one.
    #[serde(default)]
    pub can: Option<super::cargo::TerminalCanPlan>,
    /// Combat attribution frozen at first lethal, carried by the existing job.
    /// Historical terminals and natural expiry have no combat report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<crate::services::crimewatch::asset_report::Report>,
}

/// Immutable pending envelope. The lifecycle epoch advances outside this value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct PendingTerminal {
    pub format_version: i32,
    pub fact: TerminalFact,
    pub phase: String,
    pub expires_at: i64,
}

/// What one reconcile or execution attempt proved.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Disposition {
    Committed,
    /// A fresh prepare committed this attempt. `position_version` is the source
    /// xmin read in that same transaction after the eligible write, not the
    /// admission token and not part of the durable job identity.
    Prepared { attempt: Attempt, position_version: String },
    /// The committed epoch a later attempt must use. The old attempt keeps its own.
    RetryReady { expected_epoch: i64 },
    /// A proved refusal published this revision and epoch, then thawed that exact claim.
    Aborted { revision: i64, epoch: i64 },
    /// The current destination refused the move. No abort has committed yet, so
    /// this is not an `Aborted` outcome; the caller resolves the existing
    /// prepared operation separately.
    NotExecuted,
    Unknown,
}

/// Owned copy of a selected User refusal. It keeps the original message and
/// substitution dictionary so a lost abort result cannot replace the business
/// refusal with a later transport or proof error. Only this exceptional path
/// allocates; a normal Scoop never does.
#[derive(Clone, PartialEq)]
pub(crate) struct Refusal {
    msg: String,
    dict: Vec<(String, marshal::Value)>,
}

impl Refusal {
    /// Keep the actual User value, never a stringified or reparsed form. An
    /// internal or stopped error is not a refusal.
    fn capture(error: &CallError) -> Option<Self> {
        match error {
            CallError::User { msg, dict } => Some(Self { msg: msg.clone(), dict: dict.clone() }),
            CallError::Internal(_) => None,
        }
    }
    pub(super) fn error(&self) -> CallError {
        CallError::User { msg: self.msg.clone(), dict: self.dict.clone() }
    }
    /// The plain representation the space actor hold stores; `space` never
    /// depends on this crate's service error type.
    fn into_hold(self) -> (String, Vec<(String, marshal::Value)>) { (self.msg, self.dict) }
    fn from_hold((msg, dict): (String, Vec<(String, marshal::Value)>)) -> Self { Self { msg, dict } }
}

/// Completed domain outcome of a native, callback or recovery consumer.
/// `Aborted` is successful job disposal; the native call returns its refusal.
#[derive(Clone)]
pub(crate) enum Outcome {
    Committed,
    Aborted(Option<Refusal>),
}

/// Sealed positive identity of one cleared abort cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ClearedCut {
    pub revision: i64,
    pub epoch: i64,
}

/// Durable outcome of the shared root-locked observation.
pub(super) enum Observation {
    /// The immutable fact has its matching terminal receipt.
    Committed,
    /// The exact canonical abort cut survived with its original job lineage.
    Aborted(ClearedCut),
    /// The exact prepared envelope and job are still present.
    Prepared,
    /// Anything else: no mutation, no acknowledgement.
    Unknown,
}

/// One execution of an immutable fact at one captured epoch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Attempt {
    pub fact: TerminalFact,
    pub expected_epoch: i64,
}

/// Actor-owned reservation consumed by prepare and finalization.
#[derive(Clone)]
pub(crate) struct Reservation {
    pub fact: TerminalFact,
    pub saved_revision: i64,
    pub expected_epoch: i64,
    pub phase: String,
    pub expires_at: i64,
    pub saved: crate::space::system::Lifecycle,
    pub current: crate::space::system::Lifecycle,
    pub combat_token: u64,
    pub capture: TerminalCapture,
    pub generation: Arc<AtomicBool>,
    pub position_version: String,
}

fn refused() -> CallError { notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION) }
pub(super) fn unknown() -> CallError { CallError::Internal(anyhow::anyhow!("deployable terminal outcome is unknown")) }

impl TerminalFact {
    /// Scalar receipt identity without the frozen cargo plan: the actor's
    /// reservation never carries it, while a stored envelope or job always
    /// does. Recognition compares the admission scalars; execution still
    /// compares the exact stored bytes.
    fn same_admission(&self, other: &TerminalFact) -> bool {
        TerminalFact { cargo: Vec::new(), can: None, ..self.clone() }
            == TerminalFact { cargo: Vec::new(), can: None, ..other.clone() }
    }
    fn receipt(&self) -> TerminalReceipt {
        TerminalReceipt {
            deployment_id: self.deployment_id, item_id: self.item_id, operation_revision: self.operation_revision,
            format_version: self.format_version, terminal_kind: self.terminal_kind.clone(), type_id: self.type_id,
            source_owner_id: self.source_owner_id, source_location_id: self.source_location_id, source_flag_id: self.source_flag_id,
            policy_namespace: self.policy_namespace.clone(), policy_version: self.policy_version.clone(), occurred_at: self.occurred_at,
            actor_character_id: self.actor_character_id, destination_owner_id: self.destination_owner_id,
            destination_location_id: self.destination_location_id, destination_flag_id: self.destination_flag_id,
            expected_expires_at: self.expected_expires_at,
            cargo_evidence: (!self.cargo.is_empty() || self.can.is_some()).then(|| {
                serde_json::json!({ "cargo": self.cargo, "can": self.can })
            }),
        }
    }
    pub(super) fn matches_receipt(&self, row: &TerminalReceipt) -> bool { &self.receipt() == row }
}

impl Reservation {
    fn pending(&self) -> PendingTerminal {
        PendingTerminal { format_version: self.fact.format_version, fact: self.fact.clone(), phase: self.phase.clone(), expires_at: self.expires_at }
    }
}


/// Fresh admission: durable revision is the captured saved revision, not the operation.
fn fresh_source(row: &SpaceItem, reservation: &Reservation) -> bool {
    row.item_id == reservation.fact.item_id && row.deployment_id == reservation.fact.deployment_id
        && row.revision == reservation.saved_revision && row.terminal_epoch == reservation.expected_epoch
        && row.phase == reservation.saved.phase && row.expires_at == reservation.expires_at
        && row.policy_namespace == reservation.fact.policy_namespace && row.policy_version == reservation.fact.policy_version
        && row.pending_terminal.is_none()
}

/// Prepared recognition: operation revision, exact pending and the attempt epoch.
fn prepared_source(row: &SpaceItem, pending: &PendingTerminal, expected_epoch: i64) -> bool {
    row.item_id == pending.fact.item_id && row.deployment_id == pending.fact.deployment_id
        && pending::decode_pending(row.pending_terminal.as_ref().unwrap_or(&Value::Null)).as_ref() == Some(pending)
        && row.revision == pending.fact.operation_revision && row.terminal_epoch == expected_epoch
        && row.phase == pending.phase && row.expires_at == pending.expires_at
        && row.policy_namespace == pending.fact.policy_namespace && row.policy_version == pending.fact.policy_version
}

/// Prepared admission: the same row checks as `prepared_source`, but the
/// envelope compares by admission scalars. A caller's reservation never knows
/// the frozen cargo plan, so classify and prove recognize the stored envelope
/// by the admission alone and keep the stored fact for the attempt.
fn prepared_admission(row: &SpaceItem, reservation: &Reservation, expected_epoch: i64) -> bool {
    row.item_id == reservation.fact.item_id && row.deployment_id == reservation.fact.deployment_id
        && pending::decode_pending(row.pending_terminal.as_ref().unwrap_or(&Value::Null)).is_some_and(|stored| {
            stored.fact.same_admission(&reservation.fact)
                && stored.phase == reservation.phase && stored.expires_at == reservation.expires_at
        })
        && row.revision == reservation.fact.operation_revision && row.terminal_epoch == expected_epoch
        && row.phase == reservation.phase && row.expires_at == reservation.expires_at
        && row.policy_namespace == reservation.fact.policy_namespace && row.policy_version == reservation.fact.policy_version
}

pub(super) async fn read_committed(tx: &Transaction<'_>) -> Result<(), CallError> {
    tx.batch_execute("SET TRANSACTION ISOLATION LEVEL READ COMMITTED").await.map_err(|error| db_err(infinity_storage::Error::from(error)))
}

async fn fresh_receipt(ex: &(impl Executor + ?Sized), deployment_id: i64) -> Result<Option<TerminalReceipt>, CallError> {
    space_items::receipt(ex, deployment_id).await.map_err(db_err)
}
/// Receipt recognition follows the lifecycle lock, including for a missing root.
async fn receipt_committed(ex: &(impl Executor + ?Sized), fact: &TerminalFact, state: Option<&SpaceItem>) -> Result<bool, CallError> {
    let Some(receipt) = fresh_receipt(ex, fact.deployment_id).await? else { return Ok(false) };
    if !fact.matches_receipt(&receipt) || state.is_some_and(|row| row.deployment_id == fact.deployment_id) {
        return Err(unknown());
    }
    Ok(true)
}

/// A reservation predates cargo planning. Recognize the canonical receipt by
/// admission identity without replacing its frozen cargo evidence.
async fn admission_committed(ex: &(impl Executor + ?Sized), fact: &TerminalFact, state: Option<&SpaceItem>) -> Result<bool, CallError> {
    let Some(mut receipt) = fresh_receipt(ex, fact.deployment_id).await? else { return Ok(false) };
    if let Some(evidence) = &receipt.cargo_evidence {
        let cargo = evidence.get("cargo").cloned().ok_or_else(unknown)?;
        let can = evidence.get("can").cloned().ok_or_else(unknown)?;
        let cargo: Vec<super::cargo::TerminalCargoLine> = serde_json::from_value(cargo).map_err(|_| unknown())?;
        let can: Option<super::cargo::TerminalCanPlan> = serde_json::from_value(can).map_err(|_| unknown())?;
        if can.is_some() != cargo.iter().any(|line| line.to_can) { return Err(unknown()); }
    }
    receipt.cargo_evidence = None;
    let admission = TerminalFact { cargo: Vec::new(), can: None, ..fact.clone() };
    if receipt != admission.receipt() || state.is_some_and(|row| row.deployment_id == fact.deployment_id) {
        return Err(unknown());
    }
    Ok(true)
}

pub(super) async fn historical(db: &crate::db::Db, sde: &Arc<infinity_sde::Sde>, fact: &TerminalFact) -> Result<bool, CallError> {
    let (sde, fact) = (sde.clone(), fact.clone());
    db.transaction(|tx, _: &mut Outbox| {
        let (sde, fact) = (sde.clone(), fact.clone());
        Box::pin(async move {
            read_committed(tx).await?;
            let requests = [LockRequest { item_id: fact.item_id, strength: LockStrength::Update }];
            let _locks = destination::lock_items(tx, &sde, &requests, &[fact.item_id]).await?;
            let state = space_items::lock(tx, fact.item_id).await.map_err(db_err)?;
            receipt_committed(tx, &fact, state.as_ref()).await
        })
    }, |value, _| async move { Ok(value) }).await
}

fn pending_matches(row: &SpaceItem, fact: &TerminalFact) -> bool {
    pending::decode_pending(row.pending_terminal.as_ref().unwrap_or(&Value::Null)).is_some_and(|pending| pending.fact == *fact)
}

/// Read the exact immutable job for `fact` and return its original P epoch.
/// When a scheduler caller supplied its copy, that copy must still be the
/// stored bytes; a recovery never rewrites the job.
async fn job_lineage(
    tx: &Transaction<'_>, fact: &TerminalFact, supplied: Option<&infinity_storage::jobs::Job>,
) -> Result<Option<i64>, CallError> {
    let stored = jobs::lock_job(tx, &super::jobs::id(fact.deployment_id, fact.operation_revision)).await.map_err(db_err)?;
    let Some(stored) = stored else { return Ok(None) };
    let recognized = super::jobs::attempt_of(&stored).map_err(|_| unknown())?;
    if recognized.fact != *fact { return Err(unknown()); }
    if let Some(supplied) = supplied {
        if stored.id != supplied.id || stored.kind != supplied.kind || stored.payload != supplied.payload { return Err(unknown()); }
        if super::jobs::attempt_of(supplied).map_err(|_| unknown())? != recognized { return Err(unknown()); }
    }
    Ok(Some(recognized.expected_epoch))
}

/// Positive abort proof, called with `state` read under this transaction's
/// UPDATE lock. Every predicate is checked; any shortfall returns `None`
/// (Unknown), never an abort. `supplied` is the scheduler's own copy when one
/// exists.
async fn cleared_cut(
    tx: &Transaction<'_>, sde: &Arc<infinity_sde::Sde>, fact: &TerminalFact,
    state: &SpaceItem, supplied: Option<&infinity_storage::jobs::Job>,
) -> Result<Option<ClearedCut>, CallError> {
    if state.pending_terminal.is_some() { return Ok(None); }
    if state.item_id != fact.item_id || state.deployment_id != fact.deployment_id { return Ok(None); }
    let phase_ok = match state.kind.as_str() {
        super::KIND_DISRUPTOR => state.phase == super::PHASE_UNANCHORED,
        super::KIND_DEPOT | super::KIND_TRACTOR => matches!(state.phase.as_str(), super::PHASE_DEPLOYING | super::PHASE_ACTIVE | super::PHASE_REINFORCED),
        super::KIND_CYNO => fact.terminal_kind != SCOOP && matches!(state.phase.as_str(), super::PHASE_DEPLOYING | super::PHASE_ACTIVE),
        kind if super::remaining_kind(kind) => fact.terminal_kind != SCOOP && matches!(state.phase.as_str(), super::PHASE_DEPLOYING | super::PHASE_ACTIVE),
        _ => false,
    };
    if !phase_ok { return Ok(None); }
    if state.policy_namespace != fact.policy_namespace || state.policy_version != fact.policy_version { return Ok(None); }
    if fact.source_flag_id != 0 { return Ok(None); }
    let Some(expected_revision) = fact.operation_revision.checked_add(1) else { return Ok(None) };
    if state.revision != expected_revision { return Ok(None); }
    let item = load_items(tx, sde, ItemQuery::Id(fact.item_id)).await.map_err(db_err)?.into_iter().next();
    let Some(item) = item else { return Ok(None) };
    if item.owner_id != fact.source_owner_id || item.location_id != fact.source_location_id
        || i64::from(item.flag_id) != fact.source_flag_id || i64::from(item.type_id) != fact.type_id
        || !item.singleton || item.quantity != 1 { return Ok(None); }
    // An aborted terminal leaves the frozen subtree untouched: the subtree
    // is exactly the root plus the fact's cargo lines, each still matching.
    let subtree = inventory::descendants(tx, &[fact.item_id]).await.map_err(db_err)?;
    if subtree.len() != fact.cargo.len() + 1 || !subtree.contains(&fact.item_id)
        || !fact.cargo.iter().all(|line| subtree.contains(&line.item_id)) { return Ok(None); }
    let cargo_ids: Vec<i64> = fact.cargo.iter().map(|line| line.item_id).collect();
    if !cargo_ids.is_empty() {
        let children = load_items(tx, sde, ItemQuery::Ids(&cargo_ids)).await.map_err(db_err)?;
        if children.len() != cargo_ids.len()
            || !fact.cargo.iter().all(|line| children.iter().find(|item| item.item_id == line.item_id)
                .is_some_and(|item| super::cargo::line_matches(line, item))) { return Ok(None); }
    }
    if inventory::has_clone_child(tx, &subtree).await.map_err(db_err)? { return Ok(None); }
    let Some(p) = job_lineage(tx, fact, supplied).await? else { return Ok(None) };
    // The original P epoch is only a lower bound; the abort epoch is the
    // observed lifecycle epoch and is never inferred from the job.
    if p >= state.terminal_epoch { return Ok(None); }
    Ok(Some(ClearedCut { revision: state.revision, epoch: state.terminal_epoch }))
}

/// One root-locked observation of receipt, abort cut or prepared envelope.
/// The job is read last, after the source proof.
pub(super) async fn observe(
    db: &crate::db::Db, sde: &Arc<infinity_sde::Sde>, fact: &TerminalFact, supplied: Option<&infinity_storage::jobs::Job>,
) -> Result<Observation, CallError> {
    let (sde, fact, supplied) = (sde.clone(), fact.clone(), supplied.cloned());
    db.transaction(|tx, _: &mut Outbox| {
        let (sde, fact, supplied) = (sde.clone(), fact.clone(), supplied.clone());
        Box::pin(async move {
            read_committed(tx).await?;
            let requests = [LockRequest { item_id: fact.item_id, strength: LockStrength::Update }];
            let _locks = destination::lock_items(tx, &sde, &requests, &[fact.item_id]).await?;
            let state = space_items::lock(tx, fact.item_id).await.map_err(db_err)?;
            if receipt_committed(tx, &fact, state.as_ref()).await? { return Ok(Observation::Committed); }
            let Some(row) = state else { return Ok(Observation::Unknown) };
            if row.pending_terminal.is_some() {
                return if pending_matches(&row, &fact) && job_lineage(tx, &fact, supplied.as_ref()).await?.is_some() {
                    Ok(Observation::Prepared)
                } else {
                    Ok(Observation::Unknown)
                };
            }
            match cleared_cut(tx, &sde, &fact, &row, supplied.as_ref()).await? {
                Some(cut) => Ok(Observation::Aborted(cut)),
                None => Ok(Observation::Unknown),
            }
        })
    }, |value, _| async move { Ok(value) }).await
}

pub(super) enum ExecutionInput<'a> {
    Resident { identity: &'a Identity, reachability: &'a Reachability, rows: &'a crate::services::combat::loaded::Settlement },
    Cold { capture: &'a crate::services::inventory::reachability::ColdOwnCapture },
    /// A due expiry has no destination and no loaded cargo to settle.
    Expiry { rows: &'a [infinity_storage::dao::items::charges::LoadedWrite] },
}



fn next_epoch(epoch: i64) -> Result<i64, CallError> {
    epoch.checked_add(1).ok_or_else(|| CallError::Internal(anyhow::anyhow!("terminal epoch overflow")))
}

/// Root-locked durable prepare. A matching receipt is recognition, not a rewrite.
pub(crate) async fn prepare(
    db: &crate::db::Db, world: &Arc<World>, sde: &Arc<infinity_sde::Sde>, reservation: Reservation, rows: &crate::services::combat::loaded::Settlement,
) -> Result<Disposition, CallError> {
    let prepared = db.transaction::<_, _, CallError, Outbox<()>, _, _, _>(|tx, outbox: &mut Outbox<()>| {
        let mut reservation = reservation.clone();
        let rows = rows.clone();
        let sde = sde.clone();
        Box::pin(async move {
            read_committed(tx).await?;
            let removal = matches!(reservation.fact.terminal_kind.as_str(), EXPIRED | DESTROYED);
            let ship_id = if removal { None } else { Some(reservation.fact.destination_location_id.ok_or_else(refused)?) };
            // The complete subtree rides one lock set: no child can be inserted
            // under the UPDATE-held root or move out once the lock lands.
            let subtree = inventory::descendants(tx, &[reservation.fact.item_id]).await.map_err(db_err)?;
            let mut requests: Vec<_> = subtree.iter().map(|item_id| LockRequest { item_id: *item_id, strength: LockStrength::Update }).collect();
            if !subtree.contains(&reservation.fact.item_id) { requests.push(LockRequest { item_id: reservation.fact.item_id, strength: LockStrength::Update }); }
            if let Some(ship_id) = ship_id { requests.insert(0, LockRequest { item_id: ship_id, strength: LockStrength::Update }); }
            let mut locked = vec![reservation.fact.item_id];
            if let Some(ship_id) = ship_id { locked.push(ship_id); }
            let locks = destination::lock_items(tx, &sde, &requests, &locked).await?;
            let state = space_items::lock(tx, reservation.fact.item_id).await.map_err(db_err)?;
            if admission_committed(tx, &reservation.fact, state.as_ref()).await? { return Ok(Disposition::Committed); }
            if !subtree.contains(&reservation.fact.item_id) { return Err(if removal { unknown() } else { refused() }); }
            let row = state.ok_or_else(unknown)?;
            if (row.kind == super::KIND_CYNO || super::remaining_kind(&row.kind)) && !removal { return Err(refused()); }
            if inventory::descendants(tx, &[reservation.fact.item_id]).await.map_err(db_err)? != subtree
                || inventory::has_clone_child(tx, &subtree).await.map_err(db_err)? { return Err(if removal { unknown() } else { refused() }); }
            let item = load_items(tx, &sde, ItemQuery::Id(reservation.fact.item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refused)?;
            if item.owner_id != reservation.fact.source_owner_id || item.location_id != reservation.fact.source_location_id
                || i64::from(item.flag_id) != reservation.fact.source_flag_id || i64::from(item.type_id) != reservation.fact.type_id
                || !item.singleton || item.quantity != 1 { return Err(refused()); }
            // Recognition precedes planning: an exact prepared envelope is
            // answered by its own canonical plan and job, never by a freshly
            // re-rolled cargo plan or a second deployment id.
            let prepared_epoch = next_epoch(reservation.expected_epoch)?;
            if prepared_admission(&row, &reservation, prepared_epoch) {
                let stored = jobs::lock_job(tx, &super::jobs::id(reservation.fact.deployment_id, reservation.fact.operation_revision)).await.map_err(db_err)?;
                let Some(stored) = stored else { return Err(unknown()) };
                let recognized = super::jobs::attempt_of(&stored).map_err(|_| unknown())?;
                let pending = pending::decode_pending(row.pending_terminal.as_ref().ok_or_else(unknown)?).ok_or_else(unknown)?;
                return if recognized.fact == pending.fact && recognized.expected_epoch <= prepared_epoch { Ok(Disposition::RetryReady { expected_epoch: prepared_epoch }) } else { Err(unknown()) };
            }
            // Freeze the complete child disposition into the fact before any
            // durable write: the pending envelope, receipt and durable job all
            // carry exactly this plan.
            let cargo_ids: Vec<i64> = subtree.iter().copied().filter(|item_id| *item_id != reservation.fact.item_id).collect();
            let children = load_items(tx, &sde, ItemQuery::Ids(&cargo_ids)).await.map_err(db_err)?;
            if children.len() != cargo_ids.len() { return Err(if removal { unknown() } else { refused() }); }
            if !children.is_empty() {
                if !(row.kind == super::KIND_DEPOT || row.kind == super::KIND_TRACTOR || super::super::space_items::container_kind(&row.kind)) { return Err(if removal { unknown() } else { refused() }); }
                if space_items::any_state(tx, &cargo_ids).await.map_err(db_err)? { return Err(if removal { unknown() } else { refused() }); }
            }
            let loot_drop = sde.space_components.depot(item.type_id).or_else(|| sde.space_components.tractor(item.type_id).map(|row| &row.deploy)).map(|definition| definition.loot_drop_percent).unwrap_or(0);
            reservation.fact.cargo = super::cargo::plan(&children, reservation.fact.item_id, &reservation.fact.terminal_kind, loot_drop,
                reservation.fact.deployment_id, reservation.fact.operation_revision)
                .ok_or_else(|| if removal { unknown() } else { refused() })?;
            reservation.fact.can = if reservation.fact.cargo.iter().any(|line| line.to_can) {
                let can_deployment = space_items::next_deployment_id(tx).await.map_err(db_err)?;
                super::cargo::plan_can(&reservation.fact.cargo, &reservation.fact.policy_namespace, &reservation.fact.policy_version,
                    reservation.fact.source_owner_id, reservation.capture.position, can_deployment)?
            } else { None };
            let pending = reservation.pending();
            let committed = Attempt { fact: reservation.fact.clone(), expected_epoch: prepared_epoch };
            if !fresh_source(&row, &reservation) { return Err(unknown()); }
            if reservation.fact.terminal_kind == EXPIRED && reservation.fact.expected_expires_at != Some(reservation.expires_at) { return Err(unknown()); }
            let versions = positions::versions(tx, &[reservation.fact.item_id], reservation.fact.source_location_id).await.map_err(db_err)?;
            if versions.get(&reservation.fact.item_id).is_none_or(|current| current != &reservation.position_version) { return Err(unknown()); }
            rows.settle_in(tx, outbox).await?;
            let eligible = persistence::EligibleRoot {
                item_id: reservation.fact.item_id, deployment_id: reservation.fact.deployment_id, location_id: reservation.fact.source_location_id,
                owner_id: reservation.fact.source_owner_id, flag_id: reservation.fact.source_flag_id, type_id: item.type_id,
                saved: reservation.saved, current: reservation.current,
                saved_condition_revision: reservation.capture.condition_saved_revision, current_condition_revision: reservation.capture.condition_revision,
                membership_generation: reservation.capture.membership, position_generation: reservation.capture.position_generation,
                previous_position: reservation.capture.previous_position, epoch: reservation.expected_epoch,
                position: reservation.capture.position, position_version: reservation.position_version.clone(), shield: reservation.capture.shield,
                armor_damage: reservation.capture.armor_damage, hull_damage: reservation.capture.hull_damage, sampled_at: reservation.capture.sampled_at,
            };
            let source = locks.row(reservation.fact.item_id).ok_or_else(unknown)?;
            let written = persistence::write_eligible(tx, &eligible, source).await.map_err(db_err)?.ok_or_else(unknown)?;
            if written.item_id != reservation.fact.item_id || written.deployment_id != reservation.fact.deployment_id { return Err(unknown()); }
            let envelope = serde_json::to_value(&pending).map_err(|error| CallError::Internal(error.into()))?;
            if !space_items::claim_pending(tx, reservation.fact.item_id, reservation.fact.deployment_id, reservation.current.revision, reservation.fact.operation_revision, reservation.expected_epoch, prepared_epoch, &reservation.phase, &reservation.fact.policy_namespace, &reservation.fact.policy_version, &envelope).await.map_err(db_err)? {
                return Err(unknown());
            }
            let versions = positions::versions(tx, &[reservation.fact.item_id], reservation.fact.source_location_id).await.map_err(db_err)?;
            let Some(position_version) = versions.get(&reservation.fact.item_id).filter(|token| !token.is_empty()).cloned() else { return Err(unknown()); };
            let job = infinity_storage::jobs::Job {
                id: super::jobs::id(reservation.fact.deployment_id, reservation.fact.operation_revision), kind: super::jobs::KIND.into(), due_at: filetime_now(),
                payload: serde_json::to_string(&committed).map_err(|error| CallError::Internal(error.into()))?,
            };
            if jobs::ensure_once(tx, &job, filetime_now()).await.map_err(db_err)? != 1 { return Err(unknown()); }
            outbox.operation(());
            Ok(Disposition::Prepared { attempt: committed, position_version })
        })
    }, |value, outbox| async move {
        for effect in outbox.into_entries() {
            match effect {
                crate::db::outbox::Effect::Notification(notification) => { let _ = notification.dispatch(world, None); }
                crate::db::outbox::Effect::Operation(()) => crate::scheduler::wake(),
            }
        }
        Ok(value)
    }).await?;
    Ok(prepared)
}

/// Execute or recognize one frozen terminal at one epoch. Receipt is read before lifecycle.
/// Scoop moves the root into the admitted cargo; expiry deletes that one root.
pub(super) async fn execute_in(
    tx: &Transaction<'_>, sde: &Arc<infinity_sde::Sde>, outbox: &mut Outbox,
    attempt: &Attempt, input: ExecutionInput<'_>,
) -> Result<Disposition, CallError> {
    read_committed(tx).await?;
    let fact = &attempt.fact;
    let removal = matches!(fact.terminal_kind.as_str(), EXPIRED | DESTROYED);
    let ship_id = if removal { None } else { Some(fact.destination_location_id.ok_or_else(refused)?) };
    let identity = match &input {
        ExecutionInput::Resident { identity, .. } => Some(**identity),
        ExecutionInput::Cold { capture } => Some(capture.identity()),
        ExecutionInput::Expiry { .. } => None,
    };
    if matches!(&input, ExecutionInput::Cold { .. })
        && !infinity_storage::dao::characters::ship::lock_location(tx, identity.ok_or_else(unknown)?.char_id, None, ship_id.ok_or_else(unknown)?, None, fact.source_location_id).await.map_err(db_err)? {
        return Err(unknown());
    }
            // The complete frozen subtree rides one lock set, exactly like
            // prepare: cargo lines name the expected children.
            let subtree = inventory::descendants(tx, &[fact.item_id]).await.map_err(db_err)?;
            let mut requests: Vec<_> = subtree.iter().map(|item_id| LockRequest { item_id: *item_id, strength: LockStrength::Update }).collect();
            if !subtree.contains(&fact.item_id) { requests.push(LockRequest { item_id: fact.item_id, strength: LockStrength::Update }); }
            if let Some(ship_id) = ship_id { requests.insert(0, LockRequest { item_id: ship_id, strength: LockStrength::Update }); }
            let mut locked = vec![fact.item_id];
            if let Some(ship_id) = ship_id { locked.push(ship_id); }
            let locks = destination::lock_items(tx, sde, &requests, &locked).await?;
    let state = space_items::lock(tx, fact.item_id).await.map_err(db_err)?;
    if receipt_committed(tx, fact, state.as_ref()).await? { return Ok(Disposition::Committed); }
    if !subtree.contains(&fact.item_id) { return Err(unknown()); }
    let Some(row) = state else { return Err(unknown()) };
    if (row.kind == super::KIND_CYNO || super::remaining_kind(&row.kind)) && !removal { return Err(refused()); }
    let pending = PendingTerminal { format_version: fact.format_version, fact: fact.clone(), phase: row.phase.clone(), expires_at: row.expires_at };
    if !prepared_source(&row, &pending, attempt.expected_epoch) { return Err(unknown()); }
    if fact.terminal_kind == EXPIRED && (fact.expected_expires_at != Some(row.expires_at) || filetime_now() < row.expires_at) { return Err(unknown()); }
    match &input {
        ExecutionInput::Resident { rows, .. } => {
            rows.settle_in(tx, outbox).await?;
            rows.refresh_cargo_on_commit(outbox);
        }
        ExecutionInput::Expiry { rows } => crate::services::combat::loaded::settle_in(tx, rows).await?,
        ExecutionInput::Cold { .. } => {}
    }
    let item = load_items(tx, sde, ItemQuery::Id(fact.item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(unknown)?;
    if item.owner_id != fact.source_owner_id || item.location_id != fact.source_location_id || i64::from(item.type_id) != fact.type_id
        || i64::from(item.flag_id) != fact.source_flag_id || !item.singleton || item.quantity != 1 { return Err(unknown()); }
            // The locked subtree must be exactly the frozen plan: every cargo
            // line still names a live child whose row matches the fact.
            if inventory::descendants(tx, &[fact.item_id]).await.map_err(db_err)? != subtree { return Err(if removal { unknown() } else { refused() }); }
            if subtree.len() != fact.cargo.len() + 1 || !fact.cargo.iter().all(|line| subtree.contains(&line.item_id)) { return Err(if removal { unknown() } else { refused() }); }
            let cargo_ids: Vec<i64> = fact.cargo.iter().map(|line| line.item_id).collect();
            let children = load_items(tx, sde, ItemQuery::Ids(&cargo_ids)).await.map_err(db_err)?;
            if children.len() != cargo_ids.len()
                || !fact.cargo.iter().all(|line| children.iter().find(|item| item.item_id == line.item_id)
                    .is_some_and(|item| super::cargo::line_matches(line, item))) { return Err(if removal { unknown() } else { refused() }); }
            if inventory::has_clone_child(tx, &subtree).await.map_err(db_err)?
                || (!cargo_ids.is_empty() && space_items::any_state(tx, &cargo_ids).await.map_err(db_err)?) { return Err(if removal { unknown() } else { refused() }); }
            let envelope = serde_json::to_value(&pending).map_err(|error| CallError::Internal(error.into()))?;
    if removal {
        if !space_items::delete_claimed(tx, fact.item_id, fact.deployment_id, fact.operation_revision, attempt.expected_epoch, &envelope).await.map_err(db_err)? { return Err(unknown()); }
        if !space_items::insert_receipt(tx, &fact.receipt()).await.map_err(db_err)? { return Err(unknown()); }
        // Point of no return passed: spawn the can, land the surviving children
        // under flag 0 and delete the root plus every destroyed line.
        let dead = super::cargo::apply_cargo(tx, sde, outbox, fact, &children).await?;
        if inventory::delete_guarded(tx, &dead, &locks).await.map_err(db_err)? != dead.len() as u64 { return Err(unknown()); }
        if fact.terminal_kind == DESTROYED {
            if let Some(report) = &fact.report {
                report.write_in(tx, outbox, sde, fact.source_location_id, fact.source_owner_id,
                    fact.item_id, item.type_id, &Vec::new(), fact.occurred_at).await?;
            }
        }
        return Ok(Disposition::Committed);
    }
    let ship_id = ship_id.ok_or_else(unknown)?;
    let identity = identity.ok_or_else(unknown)?;
    let flag = i32::try_from(fact.destination_flag_id.ok_or_else(unknown)?).map_err(|_| unknown())?;
    let ship = load_items(tx, sde, ItemQuery::Id(ship_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(unknown)?;
    if fact.destination_owner_id != Some(ship.owner_id) { return Err(unknown()); }
    if !super::operations::source_authority(tx, identity.char_id, fact.source_owner_id).await? { return Ok(Disposition::NotExecuted); }
    if flag == infinity_core::consts::FLAG_FLEET_HANGAR && identity.char_id != ship.owner_id {
        let grants = crate::services::inventory::bay_access::permissions_many(tx, identity.char_id, &[(ship_id, ship.owner_id)]).await?;
        if !grants.get(&(ship_id, ship.owner_id)).is_some_and(|grant| grant.allows(flag)) { return Ok(Disposition::NotExecuted); }
    }
    let expected = Destination { item_owner: fact.source_owner_id, capacity_owner: ship.owner_id, location: ship_id, flag };
    let admitted = match &input {
        ExecutionInput::Resident { reachability, .. } => movement::authority::authorize_destination(tx, sde, &identity, reachability, &Container::Item(ship_id), Some(flag)).await?,
        ExecutionInput::Cold { capture } => movement::authority::authorize_cold_destination(tx, sde, capture).await?,
        ExecutionInput::Expiry { .. } => return Err(unknown()),
    };
    let Some(admitted) = admitted else { return Ok(Disposition::NotExecuted); };
    if admitted.capacity_owner != expected.capacity_owner
        || admitted.location != expected.location || admitted.flag != expected.flag {
        return Ok(Disposition::NotExecuted);
    }
    let destination = Destination { item_owner: fact.source_owner_id, capacity_owner: admitted.capacity_owner, location: admitted.location, flag: admitted.flag };
    if !space_items::delete_claimed(tx, fact.item_id, fact.deployment_id, fact.operation_revision, attempt.expected_epoch, &envelope).await.map_err(db_err)? { return Err(unknown()); }
    if !space_items::insert_receipt(tx, &fact.receipt()).await.map_err(db_err)? { return Err(unknown()); }
            // The same frozen plan lands for a scoop: the can spawns and its
            // children move under flag 0 inside this commit, before the root.
            let _dead = super::cargo::apply_cargo(tx, sde, outbox, fact, &children).await?;
    let moved = movement::move_core(tx, sde, outbox, &item, &destination, None, Custody::Preserve, &locks, None, None, fact.actor_character_id.unwrap_or(identity.char_id)).await?;
    if moved != Some(fact.item_id) { return Err(unknown()); }
    outbox.event(crate::lua::events::GameEvent::ItemsMoved {
        char_id: fact.actor_character_id.unwrap_or(identity.char_id), item_id: fact.item_id, from_location_id: fact.source_location_id,
        to_location_id: ship_id, quantity: 1,
    });
    Ok(Disposition::Committed)
}


/// Settle an older writer. A committed fence returns the epoch the next attempt must use.
pub(crate) async fn reconcile(db: &crate::db::Db, sde: &Arc<infinity_sde::Sde>, attempt: &Attempt) -> Result<Disposition, CallError> {
    let sde = sde.clone();
    let attempt = attempt.clone();
    db.transaction(|tx, _: &mut Outbox| {
        let (attempt, sde) = (attempt.clone(), sde.clone());
        Box::pin(async move {
            read_committed(tx).await?;
            let requests = vec![LockRequest { item_id: attempt.fact.item_id, strength: LockStrength::Update }];
            destination::lock_items(tx, &sde, &requests, &[attempt.fact.item_id]).await?;
            let state = space_items::lock(tx, attempt.fact.item_id).await.map_err(db_err)?;
            if receipt_committed(tx, &attempt.fact, state.as_ref()).await? { return Ok(Disposition::Committed); }
            let Some(row) = state else { return Err(unknown()) };
            let item = load_items(tx, &sde, ItemQuery::Id(attempt.fact.item_id)).await.map_err(db_err)?.into_iter().next();
            let Some(item) = item else { return Err(unknown()) };
            if item.owner_id != attempt.fact.source_owner_id || item.location_id != attempt.fact.source_location_id || i64::from(item.flag_id) != attempt.fact.source_flag_id
                || i64::from(item.type_id) != attempt.fact.type_id || !item.singleton || item.quantity != 1 { return Err(unknown()); }
            let subtree = inventory::descendants(tx, &[attempt.fact.item_id]).await.map_err(db_err)?;
            if subtree.len() != attempt.fact.cargo.len() + 1 || !subtree.contains(&attempt.fact.item_id)
                || !attempt.fact.cargo.iter().all(|line| subtree.contains(&line.item_id))
                || inventory::has_clone_child(tx, &subtree).await.map_err(db_err)? { return Err(unknown()); }
            let pending = PendingTerminal { format_version: attempt.fact.format_version, fact: attempt.fact.clone(), phase: row.phase.clone(), expires_at: row.expires_at };
            if !prepared_source(&row, &pending, row.terminal_epoch) { return Err(unknown()); }
            let advanced = next_epoch(row.terminal_epoch)?;
            let envelope = serde_json::to_value(&pending).map_err(|error| CallError::Internal(error.into()))?;
            if !space_items::advance_epoch(tx, attempt.fact.item_id, attempt.fact.deployment_id, attempt.fact.operation_revision, row.terminal_epoch, advanced, &envelope).await.map_err(db_err)? { return Err(unknown()); }
            Ok(Disposition::RetryReady { expected_epoch: advanced })
        })
    }, |value, _| async move { Ok(value) }).await
}

/// Clear one exact pending envelope only after a committed no-receipt fence.
/// If the row is already the canonical cleared cut, recognize it without a
/// second clear. The clear uses the observed lifecycle epoch, never an epoch
/// inferred from the job's original P value.
pub(crate) async fn abort_pending(db: &crate::db::Db, sde: &Arc<infinity_sde::Sde>, attempt: &Attempt) -> Result<Disposition, CallError> {
    let sde = sde.clone();
    let attempt = attempt.clone();
    db.transaction(|tx, _: &mut Outbox| {
        let (attempt, sde) = (attempt.clone(), sde.clone());
        Box::pin(async move {
            read_committed(tx).await?;
            let requests = vec![LockRequest { item_id: attempt.fact.item_id, strength: LockStrength::Update }];
            destination::lock_items(tx, &sde, &requests, &[attempt.fact.item_id]).await?;
            let state = space_items::lock(tx, attempt.fact.item_id).await.map_err(db_err)?;
            if receipt_committed(tx, &attempt.fact, state.as_ref()).await? { return Ok(Disposition::Committed); }
            let row = state.ok_or_else(unknown)?;
            if row.pending_terminal.is_none() {
                return match cleared_cut(tx, &sde, &attempt.fact, &row, None).await? {
                    Some(cut) => Ok(Disposition::Aborted { revision: cut.revision, epoch: cut.epoch }),
                    None => Err(unknown()),
                };
            }
            // Exact prepared envelope and full source custody at the row's epoch.
            let pending = PendingTerminal { format_version: attempt.fact.format_version, fact: attempt.fact.clone(), phase: row.phase.clone(), expires_at: row.expires_at };
            let Some(stored) = pending::decode_pending(row.pending_terminal.as_ref().unwrap_or(&Value::Null)) else { return Err(unknown()) };
            if stored != pending { return Err(unknown()); }
            let phase_ok = match row.kind.as_str() {
                super::KIND_DISRUPTOR => row.phase == super::PHASE_UNANCHORED,
                super::KIND_DEPOT | super::KIND_TRACTOR => matches!(row.phase.as_str(), super::PHASE_DEPLOYING | super::PHASE_ACTIVE | super::PHASE_REINFORCED),
                super::KIND_CYNO => attempt.fact.terminal_kind != SCOOP && matches!(row.phase.as_str(), super::PHASE_DEPLOYING | super::PHASE_ACTIVE),
                kind if super::remaining_kind(kind) => attempt.fact.terminal_kind != SCOOP && matches!(row.phase.as_str(), super::PHASE_DEPLOYING | super::PHASE_ACTIVE),
                _ => false,
            };
            if row.item_id != attempt.fact.item_id || row.deployment_id != attempt.fact.deployment_id
                || row.revision != attempt.fact.operation_revision || !phase_ok
                || row.policy_namespace != attempt.fact.policy_namespace || row.policy_version != attempt.fact.policy_version
                || attempt.fact.source_flag_id != 0 { return Err(unknown()); }
            let item = load_items(tx, &sde, ItemQuery::Id(attempt.fact.item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(unknown)?;
            if item.owner_id != attempt.fact.source_owner_id || item.location_id != attempt.fact.source_location_id
                || i64::from(item.flag_id) != attempt.fact.source_flag_id || i64::from(item.type_id) != attempt.fact.type_id
                || !item.singleton || item.quantity != 1 { return Err(unknown()); }
            let subtree = inventory::descendants(tx, &[attempt.fact.item_id]).await.map_err(db_err)?;
            if subtree.len() != attempt.fact.cargo.len() + 1 || !subtree.contains(&attempt.fact.item_id)
                || !attempt.fact.cargo.iter().all(|line| subtree.contains(&line.item_id))
                || inventory::has_clone_child(tx, &subtree).await.map_err(db_err)? { return Err(unknown()); }
            if job_lineage(tx, &attempt.fact, None).await?.is_none() { return Err(unknown()); }
            let envelope = serde_json::to_value(&pending).map_err(|error| CallError::Internal(error.into()))?;
            let fenced_epoch = next_epoch(row.terminal_epoch)?;
            let fenced_revision = attempt.fact.operation_revision.checked_add(1).ok_or_else(|| CallError::Internal(anyhow::anyhow!("terminal revision overflow")))?;
            if !space_items::clear_pending(tx, attempt.fact.item_id, attempt.fact.deployment_id, attempt.fact.operation_revision, row.terminal_epoch, fenced_epoch, fenced_revision, &envelope).await.map_err(db_err)? { return Err(unknown()); }
            Ok(Disposition::Aborted { revision: fenced_revision, epoch: fenced_epoch })
        })
    }, |value, _| async move { Ok(value) }).await
}
/// Classify one immutable candidate after the root and lifecycle locks.
/// A matching receipt is committed; a prepared envelope returns its durable epoch;
/// only an exact unprepared source advances the fence.
pub(crate) async fn prove_candidate(db: &crate::db::Db, sde: &Arc<infinity_sde::Sde>, reservation: &Reservation) -> Result<Disposition, CallError> {
    let (sde, reservation) = (sde.clone(), reservation.clone());
    db.transaction(|tx, _: &mut Outbox| {
        let (sde, reservation) = (sde.clone(), reservation.clone());
        Box::pin(async move {
            read_committed(tx).await?;
            let requests = vec![LockRequest { item_id: reservation.fact.item_id, strength: LockStrength::Update }];
            destination::lock_items(tx, &sde, &requests, &[reservation.fact.item_id]).await?;
            let state = space_items::lock(tx, reservation.fact.item_id).await.map_err(db_err)?;
            if admission_committed(tx, &reservation.fact, state.as_ref()).await? { return Ok(Disposition::Committed); }
            let Some(row) = state else { return Ok(Disposition::Unknown) };
            if row.pending_terminal.is_none() && row.phase == reservation.phase && row.expires_at == reservation.expires_at {
                if let Some(cut) = cleared_cut(tx, &sde, &reservation.fact, &row, None).await? {
                    return Ok(Disposition::Aborted { revision: cut.revision, epoch: cut.epoch });
                }
            }
            if prepared_admission(&row, &reservation, row.terminal_epoch) { return Ok(Disposition::RetryReady { expected_epoch: row.terminal_epoch }); }
            if !fresh_source(&row, &reservation) { return Ok(Disposition::Unknown); }
            let item = load_items(tx, &sde, ItemQuery::Id(reservation.fact.item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(unknown)?;
            if item.owner_id != reservation.fact.source_owner_id || item.location_id != reservation.fact.source_location_id || i64::from(item.flag_id) != reservation.fact.source_flag_id || i64::from(item.type_id) != reservation.fact.type_id || !item.singleton || item.quantity != 1 { return Ok(Disposition::Unknown); }
            let versions = positions::versions(tx, &[reservation.fact.item_id], reservation.fact.source_location_id).await.map_err(db_err)?;
            if versions.get(&reservation.fact.item_id).is_none_or(|current| current != &reservation.position_version) { return Ok(Disposition::Unknown); }
            // A fresh depot may still carry its cargo subtree; a disruptor or
            // any clone-marked or lifecycle-owning child is not provable.
            let subtree = inventory::descendants(tx, &[reservation.fact.item_id]).await.map_err(db_err)?;
            let child_ids: Vec<i64> = subtree.iter().copied().filter(|item_id| *item_id != reservation.fact.item_id).collect();
            if inventory::has_clone_child(tx, &subtree).await.map_err(db_err)?
                || (!child_ids.is_empty() && (!(row.kind == super::KIND_DEPOT || row.kind == super::KIND_TRACTOR || super::super::space_items::container_kind(&row.kind))
                    || space_items::any_state(tx, &child_ids).await.map_err(db_err)?)) { return Ok(Disposition::Unknown); }
            let next = next_epoch(reservation.expected_epoch)?;
            if !space_items::fence_unprepared(tx, reservation.fact.item_id, reservation.fact.deployment_id, reservation.saved_revision, reservation.expected_epoch, next, &reservation.phase, reservation.fact.source_owner_id, reservation.fact.source_location_id, item.type_id).await.map_err(db_err)? { return Ok(Disposition::Unknown); }
            Ok(Disposition::RetryReady { expected_epoch: next })
        })
    }, |value, _| async move { Ok(value) }).await
}

/// Read one candidate without writing.
enum CandidateClass {
    /// The immutable fact already has its matching receipt.
    Committed,
    /// Exact unprepared source at the caller's epoch. Prepare may use it.
    Fresh,
    /// Exact prepared envelope and job at this durable epoch, with the source
    /// xmin read under the same locks and the stored frozen fact. This is not
    /// a fresh admission token.
    Prepared { epoch: i64, position_version: String, fact: TerminalFact },
    /// The exact canonical abort cut survived with its own job lineage.
    Aborted { revision: i64, epoch: i64 },
    /// The locked source does not prove any of those outcomes.
    Unknown,
}

async fn classify_candidate(db: &crate::db::Db, sde: &Arc<infinity_sde::Sde>, reservation: &Reservation) -> Result<CandidateClass, CallError> {
    let (sde, reservation) = (sde.clone(), reservation.clone());
    db.transaction(|tx, _: &mut Outbox| {
        let (sde, reservation) = (sde.clone(), reservation.clone());
        Box::pin(async move {
            read_committed(tx).await?;
            let requests = vec![LockRequest { item_id: reservation.fact.item_id, strength: LockStrength::Update }];
            destination::lock_items(tx, &sde, &requests, &[reservation.fact.item_id]).await?;
            let state = space_items::lock(tx, reservation.fact.item_id).await.map_err(db_err)?;
            if admission_committed(tx, &reservation.fact, state.as_ref()).await? { return Ok(CandidateClass::Committed); }
            let Some(row) = state else { return Ok(CandidateClass::Unknown) };
            let prepared = prepared_admission(&row, &reservation, row.terminal_epoch);
            if prepared {
                let stored_pending = pending::decode_pending(row.pending_terminal.as_ref().unwrap_or(&Value::Null)).ok_or_else(unknown)?;
                let stored = stored_pending.fact;
                let item = load_items(tx, &sde, ItemQuery::Id(reservation.fact.item_id)).await.map_err(db_err)?.into_iter().next();
                let Some(item) = item else { return Ok(CandidateClass::Unknown) };
                if item.owner_id != reservation.fact.source_owner_id || item.location_id != reservation.fact.source_location_id
                    || i64::from(item.flag_id) != reservation.fact.source_flag_id || i64::from(item.type_id) != reservation.fact.type_id
                    || !item.singleton || item.quantity != 1 { return Ok(CandidateClass::Unknown); }
                let subtree = inventory::descendants(tx, &[item.item_id]).await.map_err(db_err)?;
                if subtree.len() != stored.cargo.len() + 1 || !subtree.contains(&item.item_id)
                    || !stored.cargo.iter().all(|line| subtree.contains(&line.item_id))
                    || inventory::has_clone_child(tx, &subtree).await.map_err(db_err)? { return Ok(CandidateClass::Unknown); }
                let job = jobs::lock_job(tx, &super::jobs::id(reservation.fact.deployment_id, reservation.fact.operation_revision)).await.map_err(db_err)?;
                let Some(job) = job else { return Err(unknown()) };
                let recognized = super::jobs::attempt_of(&job).map_err(|_| unknown())?;
                if recognized.fact != stored || recognized.expected_epoch > row.terminal_epoch { return Err(unknown()); }
                let versions = positions::versions(tx, &[reservation.fact.item_id], reservation.fact.source_location_id).await.map_err(db_err)?;
                let Some(position_version) = versions.get(&reservation.fact.item_id).filter(|token| !token.is_empty()).cloned() else { return Err(unknown()); };
                return Ok(CandidateClass::Prepared { epoch: row.terminal_epoch, position_version, fact: stored });
            }
            if row.pending_terminal.is_none() && row.phase == reservation.phase && row.expires_at == reservation.expires_at {
                if let Some(cut) = cleared_cut(tx, &sde, &reservation.fact, &row, None).await? {
                    return Ok(CandidateClass::Aborted { revision: cut.revision, epoch: cut.epoch });
                }
            }
            if fresh_source(&row, &reservation) { return Ok(CandidateClass::Fresh); }
            Ok(CandidateClass::Unknown)
        })
    }, |value, _| async move { Ok(value) }).await
}




