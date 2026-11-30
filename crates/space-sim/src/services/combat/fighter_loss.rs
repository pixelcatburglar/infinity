//! Owned squadron member loss. One batch decrements `game.items` once and writes
//! a receipt that outlives the item. This is not a ship, capsule, wreck, or bounty loss.
//! A partial loss leaves the actor Live. Only a locked member table with no remaining
//! row deletes the item. A missing receipt is not a rollback.
//! The durable preimage (item custody and quantity, roster binding, member rows) is
//! read under the loss locks before the first possible write and kept with the token,
//! so the client notices still name the carrier and tube the commit cleared.

use infinity_storage::dao::items::fighters::Binding;
use infinity_storage::dao::items::quantities::{self, QuantityChange};
use {crate::db::outbox::Outbox, infinity_storage::Executor};
use infinity_service::call::CallError;
use crate::space::combat::squadron::{self, LossPreimage, LossProof, LossStep, MemberLossBatch};
use crate::space::World;

/// Client `fighters.SQUADRON_SIZE_SLIMITEM_NAME`, read by `GetSquadronSizeFromSlimItem`.
const SQUADRON_SIZE_SLIM: &str = "fighter.squadronSize";

pub(crate) type MemberLossWork = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;
type MemberLossCallback = Box<dyn FnOnce(&mut crate::space::System, MemberLossDisposition, u64) -> MemberLossWork + Send>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MemberLossDisposition { Committed, RolledBack }

/// Only an original actor batch can deliver this once; caller clones cannot.
/// Ordinary casualty batches carry None and allocate none of this state.
pub(crate) struct MemberLossCompletion {
    callback: std::sync::Mutex<Option<MemberLossCallback>>,
    work: std::sync::Mutex<Option<MemberLossWork>>,
}

impl std::fmt::Debug for MemberLossCompletion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemberLossCompletion").finish_non_exhaustive()
    }
}

impl MemberLossCompletion {
    pub(in crate::services) fn new(
        callback: impl FnOnce(&mut crate::space::System, MemberLossDisposition, u64) -> MemberLossWork + Send + 'static,
    ) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            callback: std::sync::Mutex::new(Some(Box::new(callback))),
            work: std::sync::Mutex::new(None),
        })
    }

    fn deliver(&self, system: &mut crate::space::System, disposition: MemberLossDisposition, token: u64) {
        let callback = infinity_core::poison::lock_or_exit(self.callback.lock()).take();
        if let Some(callback) = callback {
            let work = callback(system, disposition, token);
            *infinity_core::poison::lock_or_exit(self.work.lock()) = Some(work);
        }
    }

    fn take_work(&self) -> Option<MemberLossWork> {
        infinity_core::poison::lock_or_exit(self.work.lock()).take()
    }
}

fn sorted(batch: &MemberLossBatch) -> Vec<crate::space::combat::squadron::LossMember> {
    let mut members = batch.members.clone();
    members.sort_by_key(|member| member.ordinal);
    members
}

fn same_members(preimage: &LossPreimage, members: &[crate::space::combat::squadron::LossMember]) -> bool {
    preimage.members.len() == members.len() && preimage.members.iter().zip(members).all(|(row, member)|
        row.ordinal == i32::from(member.ordinal) && row.member_incarnation == member.incarnation
            && row.roster_generation == member.roster_generation && row.checkpoint_revision == member.checkpoint_revision)
}

/// Durable receipt state of the captured members, in ordinal order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Receipts {
    /// Every captured member has its receipt with the captured ordinal and settle stamp.
    Complete,
    /// No captured member has a receipt; the batch has not committed yet.
    None,
    /// Some receipts exist, or one carries another ordinal or settle stamp.
    Partial,
}

/// The durable receipt for one exact member, without inferring a commit from absence.
pub(crate) enum MemberReceipt {
    Matched,
    Missing,
    Contradictory,
}

pub(crate) async fn member_receipt(
    ex: &(impl Executor + ?Sized), squadron: i64,
    member: squadron::MemberIdentity, settled_at: Option<i64>,
) -> Result<MemberReceipt, infinity_storage::Error> {
    let Some(receipt) = infinity_storage::dao::fighters::losses::receipt(ex, squadron, member.roster_generation, member.incarnation).await? else {
        return Ok(MemberReceipt::Missing);
    };
    if receipt.squadron_id != squadron || receipt.roster_generation != member.roster_generation
        || receipt.member_incarnation != member.incarnation || receipt.ordinal != i32::from(member.ordinal)
        || settled_at.is_some_and(|expected| receipt.settled_at != expected) {
        return Ok(MemberReceipt::Contradictory);
    }
    Ok(MemberReceipt::Matched)
}

/// Reads only the durable receipts of this batch. The business key is the captured
/// roster generation, incarnation and ordinal plus the captured settle stamp.
async fn receipt_state(ex: &(impl Executor + ?Sized), batch: &MemberLossBatch,
    members: &[crate::space::combat::squadron::LossMember]) -> Result<Receipts, infinity_storage::Error> {
    let mut matched = 0usize;
    for member in members {
        let identity = squadron::MemberIdentity { roster_generation: member.roster_generation, ordinal: member.ordinal, incarnation: member.incarnation };
        match member_receipt(ex, batch.squadron_id, identity, Some(batch.settled_at)).await? {
            MemberReceipt::Matched => matched += 1,
            MemberReceipt::Contradictory => return Ok(Receipts::Partial),
            MemberReceipt::Missing => {}
        }
    }
    Ok(classify(matched, members.len()))
}

/// Receipt classification in one place. An empty captured set proves nothing:
/// there is no member whose receipt could make the attempt complete.
fn classify(matched: usize, captured: usize) -> Receipts {
    if captured == 0 || matched == 0 { Receipts::None }
    else if matched == captured { Receipts::Complete }
    else { Receipts::Partial }
}

/// Reads the same durable receipt state on its own connection, before any preimage
/// capture, so a replay never depends on rows the commit already cleared.
async fn durable_receipts(db: &crate::db::Db, batch: &MemberLossBatch) -> Result<Receipts, CallError> {
    let members = sorted(batch);
    db.transaction(|tx, _: &mut Outbox<()>| {
        let batch = batch.clone();
        let members = members.clone();
        Box::pin(async move { receipt_state(tx, &batch, &members).await.map_err(infinity_service::call::db_err) })
    }, |state, _| async move { Ok(state) }).await
}

/// Writes one captured batch. The durable receipts decide a replay before any
/// row state is read; a fresh attempt needs the retained preimage to still hold
/// every captured row. Anything else returns Unknown before a write.
pub(crate) async fn commit<E>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, batch: &MemberLossBatch) -> Result<LossProof, infinity_storage::Error> {
    if batch.members.is_empty() || batch.members.iter().any(|member| member.quantity <= 0) { return Ok(LossProof::Unknown); }
    let quantity = batch.members[0].quantity;
    if batch.members.iter().any(|member| member.quantity != quantity) { return Ok(LossProof::Unknown); }
    let members = sorted(batch);
    // Replay first: a complete receipt set already settled this batch, whatever the
    // rows say now. A surviving member keeps the item row alive, so a present item
    // is the normal case for a partial loss and never makes the receipt contradictory.
    match receipt_state(ex, batch, &members).await? {
        Receipts::Complete => return Ok(LossProof::Committed { preimage: batch.preimage.clone() }),
        Receipts::Partial => return Ok(LossProof::Unknown),
        Receipts::None => {}
    }
    let Some(preimage) = batch.preimage.as_ref() else { return Ok(LossProof::Unknown); };
    // Root first: the item row, then the squadron and tube rows, then the members in ordinal order.
    let Some(item) = infinity_storage::dao::items::fighters::lock_item(ex, batch.squadron_id).await? else {
        // No receipt and no item: this attempt cannot be proven, so it is not a rollback.
        return Ok(LossProof::Unknown);
    };
    let Some(binding) = infinity_storage::dao::items::fighters::lock_binding(ex, batch.squadron_id).await? else {
        return Ok(LossProof::Unknown);
    };
    if item != preimage.item || binding != preimage.binding || item.quantity != quantity || !same_members(preimage, &members) {
        return Ok(LossProof::Unknown);
    }
    let mut fresh = Vec::new();
    for member in &members {
        let Some(row) = infinity_storage::dao::fighters::members::lock(ex, batch.squadron_id, member.roster_generation, i32::from(member.ordinal)).await? else {
            return Ok(LossProof::Unknown);
        };
        if !preimage.members.iter().any(|expected| *expected == row) { return Ok(LossProof::Unknown); }
        fresh.push(*member);
    }
    let ordinals: Vec<i32> = members.iter().map(|member| i32::from(member.ordinal)).collect();
    let left = infinity_storage::dao::fighters::members::others(ex, batch.squadron_id, binding.roster_generation, &ordinals).await?;
    if left == 0 && i64::try_from(fresh.len()).ok() != Some(item.quantity) { return Ok(LossProof::Unknown); }
    let mut remaining = item.quantity;
    for member in &fresh {
        let change = QuantityChange {
            type_id: item.type_id, expected_quantity: remaining, quantity: Some(remaining - 1),
            owner_id: item.owner_id, location_id: item.location_id, flag_id: item.flag_id, singleton: item.singleton,
        };
        if !quantities::apply(ex, &std::collections::BTreeMap::from([(batch.squadron_id, change)])).await? {
            return Err(infinity_storage::Error::StaleSnapshot("squadron quantity changed"));
        }
        if infinity_storage::dao::fighters::losses::settle(ex, &infinity_storage::dao::fighters::losses::Loss {
            squadron_id: batch.squadron_id, roster_generation: member.roster_generation,
            member_incarnation: member.incarnation, ordinal: i32::from(member.ordinal), settled_at: batch.settled_at,
        }).await? != 1 {
            return Err(infinity_storage::Error::StaleSnapshot("squadron member receipt changed"));
        }
        if infinity_storage::dao::fighters::members::remove(ex, batch.squadron_id, member.roster_generation, i32::from(member.ordinal), member.incarnation, member.checkpoint_revision).await? != 1 {
            return Err(infinity_storage::Error::StaleSnapshot("squadron member row changed"));
        }
        remaining -= 1;
    }
    if let Some(damage) = &batch.pending_damage { damage.append(outbox); }
    if left == 0 && remaining == 0 { infinity_storage::dao::items::ship::delete_lost(ex, batch.squadron_id, &[]).await?; }
    Ok(LossProof::Committed { preimage: Some(preimage.clone()) })
}

/// Locks the item and every captured member. A missing receipt is a known rollback
/// only while the whole retained preimage still matches; without a preimage, or with
/// partial or mismatched receipts, the outcome stays Unknown and keeps the batch.
pub(crate) async fn prove(ex: &(impl Executor + ?Sized), batch: &MemberLossBatch) -> Result<LossProof, infinity_storage::Error> {
    if batch.members.is_empty() { return Ok(LossProof::Unknown); }
    let quantity = batch.members[0].quantity;
    if quantity <= 0 || batch.members.iter().any(|member| member.quantity != quantity) { return Ok(LossProof::Unknown); }
    let members = sorted(batch);
    match receipt_state(ex, batch, &members).await? {
        Receipts::Complete => return Ok(LossProof::Committed { preimage: batch.preimage.clone() }),
        Receipts::Partial => return Ok(LossProof::Unknown),
        Receipts::None => {}
    }
    let Some(preimage) = batch.preimage.as_ref() else { return Ok(LossProof::Unknown); };
    let item = infinity_storage::dao::items::fighters::lock_item(ex, batch.squadron_id).await?;
    let binding = infinity_storage::dao::items::fighters::lock_binding(ex, batch.squadron_id).await?;
    if item.as_ref() != Some(&preimage.item) || binding.as_ref() != Some(&preimage.binding) || !same_members(preimage, &members) {
        return Ok(LossProof::Unknown);
    }
    for member in &members {
        let row = infinity_storage::dao::fighters::members::lock(ex, batch.squadron_id, member.roster_generation, i32::from(member.ordinal)).await?;
        if row.is_none_or(|row| !preimage.members.iter().any(|expected| *expected == row)) { return Ok(LossProof::Unknown); }
    }
    Ok(LossProof::RolledBack)
}

/// Publishes the committed survivor state. The order the client relies on is the
/// damage state, then the slim squadron size, then the controller notices; a
/// terminal commit removes the ball and the actor record last.
fn publish(system: &mut crate::space::System, ship: i64, binding: Option<&Binding>) {
    let Some((terminal, size, fraction)) = squadron::projection(system, ship) else { return };
    let controller = binding.and_then(|binding| binding.controller_character_id);
    let tube = binding.and_then(|binding| binding.tube_flag);
    if terminal {
        system.set_health(ship, [0.0, 0.0, 0.0]);
        system.publish_slim_field(ship, SQUADRON_SIZE_SLIM, Some(marshal::Value::Int(0)));
        if let Some(controller) = controller {
            system.notify_pilot(controller, "OnInSpaceSquadronSizeChanged", vec![marshal::Value::Int(ship), marshal::Value::Int(0)]);
            if let Some(tube) = tube { system.notify_pilot(controller, "OnFighterRemovedFromController", vec![marshal::Value::Int(ship), marshal::Value::Int(i64::from(tube))]); }
        }
        system.destroy_ball(ship);
        squadron::remove_lost(system, ship);
        return;
    }
    system.set_health(ship, [fraction, 1.0, 1.0]);
    system.publish_slim_field(ship, SQUADRON_SIZE_SLIM, Some(marshal::Value::Int(size)));
    if let Some(controller) = controller {
        system.notify_pilot(controller, "OnInSpaceSquadronSizeChanged", vec![marshal::Value::Int(ship), marshal::Value::Int(size)]);
    }
}

/// Applies one proof to the actor. `Ok((true, next))` owns the promoted batch.
/// A replay returns `Ok((false, None))`: its durable proof is known, but this
/// actor no longer owns its token and must not drive another batch.
/// A missing actor record alone is an error, not a success.
pub(crate) fn apply(system: &mut crate::space::System, batch: &MemberLossBatch, proof: LossProof) -> Result<(bool, Option<MemberLossBatch>), CallError> {
    // Only a real proof may pass silently when the actor no longer owns the token.
    // A missing record is not evidence of a commit, and this value is never inferred
    // from the token alone.
    let committed = match &proof {
        LossProof::Committed { preimage } => Some(preimage.clone()),
        LossProof::RolledBack | LossProof::Unknown => None,
    };
    let step = match proof {
        LossProof::Committed { .. } => squadron::settle_member_loss(system, batch.squadron_id, batch.token, batch.generation),
        LossProof::RolledBack => squadron::rollback_member_loss(system, batch.squadron_id, batch.token, batch.generation),
        LossProof::Unknown => {
            if squadron::release_member_loss(system, batch.squadron_id, batch.token, batch.generation) {
                return Err(CallError::Internal(anyhow::anyhow!("squadron member loss unproved")));
            }
            // Not owned any more is not a proof either: only the durable receipts can
            // settle this attempt, and they were read before the actor was touched.
            return Err(CallError::Internal(anyhow::anyhow!("squadron member loss token mismatched")));
        }
    };
    match step {
        LossStep::Settled { next, completion } => {
            if let Some(completion) = completion {
                let disposition = if committed.is_some() { MemberLossDisposition::Committed } else { MemberLossDisposition::RolledBack };
                completion.deliver(system, disposition, batch.token);
            }
            if let Some(wake) = system.fighter_return_loss_wake(batch.squadron_id, batch.generation) { wake(); }
            // A rollback restored the live front and published nothing; only a commit
            // owns survivor publication.
            if let Some(preimage) = committed {
                publish(system, batch.squadron_id, preimage.as_ref().map(|preimage| &preimage.binding));
            }
            Ok((true, next))
        }
        LossStep::Rejected => replay_outcome(squadron::resume(system, batch.squadron_id, batch.token, batch.generation)).map(|settled| (settled, None)),
    }
}

/// A rejected actor step after a durable proof. It is a no-op only while the actor no
/// longer owns this token; a token it still owns means the actor state refused its own
/// proof, which is a real failure and never a silent replay.
fn replay_outcome(resume: squadron::LossResume) -> Result<bool, CallError> {
    match resume {
        squadron::LossResume::Resolved => Ok(false),
        squadron::LossResume::Owned | squadron::LossResume::Preimage(_) =>
            Err(CallError::Internal(anyhow::anyhow!("squadron member loss rejected"))),
    }
}

/// Reads the durable preimage under the loss lock order without writing: item root,
/// squadron and tube rows, then the captured members in ordinal order. The value is
/// kept with the token before the write attempt, because a commit clears those rows
/// even when its outcome is not yet known.
async fn capture_preimage(db: &crate::db::Db, batch: &MemberLossBatch) -> Result<Option<LossPreimage>, CallError> {
    let squadron = batch.squadron_id;
    let members = sorted(batch);
    let quantity = members.first().map_or(0, |member| member.quantity);
    db.transaction(|tx, _: &mut Outbox<()>| {
        let members = members.clone();
        let squadron = squadron;
        let quantity = quantity;
        Box::pin(async move {
            let Some(item) = infinity_storage::dao::items::fighters::lock_item(tx, squadron).await.map_err(infinity_service::call::db_err)? else { return Ok(None) };
            let Some(binding) = infinity_storage::dao::items::fighters::lock_binding(tx, squadron).await.map_err(infinity_service::call::db_err)? else { return Ok(None) };
            if item.quantity != quantity || !item.singleton
                || members.iter().any(|member| member.owner_id != item.owner_id || member.type_id != item.type_id
                    || member.location_id != item.location_id || member.roster_generation != binding.roster_generation) {
                return Ok(None);
            }
            let mut rows = Vec::with_capacity(members.len());
            for member in &members {
                let Some(row) = infinity_storage::dao::fighters::members::lock(tx, squadron, member.roster_generation, i32::from(member.ordinal)).await.map_err(infinity_service::call::db_err)? else { return Ok(None) };
                if row.member_incarnation != member.incarnation || row.checkpoint_revision != member.checkpoint_revision { return Ok(None); }
                rows.push(row);
            }
            Ok(Some(LossPreimage { binding, item, members: rows }))
        })
    }, |preimage, _| async move { Ok(preimage) }).await
}

/// Commits one batch under the system gate and, when that proof promotes a queued casualty, commits it too.
pub(crate) async fn settle(db: crate::db::Db, world: std::sync::Arc<World>, system: i64, batch: MemberLossBatch) -> Result<(), CallError> {
    let mut current = Some(batch);
    while let Some(mut batch) = current.take() {
        let _market = infinity_economy::market::lock().await;
        let _gate = match world.lock_condition_snapshot(system).await {
            Ok(gate) => gate,
            Err(error) => {
                let (ship, token, generation) = (batch.squadron_id, batch.token, batch.generation);
                let _ = world.with(system, move |actor| squadron::release_member_loss(actor, ship, token, generation)).await;
                return Err(infinity_service::call::db_err(error));
            }
        };
        let mut receipts = None;
        if batch.preimage.is_none() {
            // The caller's clone may predate the capture. Adopt only the attempt's own
            // retained value under the same token; never rebuild it from live rows.
            let (token, generation, squadron) = (batch.token, batch.generation, batch.squadron_id);
            match world.with(system, move |actor| squadron::resume(actor, squadron, token, generation)).await
                .ok_or_else(|| CallError::Internal(anyhow::anyhow!("member loss actor unavailable")))? {
                squadron::LossResume::Preimage(preimage) => batch.preimage = Some(preimage),
                // The actor no longer owns this token. Only a complete durable receipt
                // set proves the attempt settled; otherwise nothing is claimed, nothing
                // is captured for a successor token and no state is edited.
                squadron::LossResume::Resolved => return match durable_receipts(&db, &batch).await? {
                    Receipts::Complete => Ok(()),
                    Receipts::Partial | Receipts::None => Err(CallError::Internal(anyhow::anyhow!("squadron member loss unproved"))),
                },
                squadron::LossResume::Owned => {}
            }
            if batch.preimage.is_none() {
                // Receipts decide a replay before any preimage capture: a committed batch
                // no longer has the rows a capture needs, and a partial or mismatched
                // receipt must never be recaptured as if it were the original attempt.
                let state = match durable_receipts(&db, &batch).await {
                    Ok(state) => state,
                    Err(error) => {
                        let (ship, token, generation) = (batch.squadron_id, batch.token, batch.generation);
                        let _ = world.with(system, move |actor| squadron::release_member_loss(actor, ship, token, generation)).await;
                        return Err(error);
                    }
                };
                // A commit retains the preimage before its first write, so an attempt the
                // actor still owns and never captured cannot have receipts of its own:
                // that state is contradictory and is never published without the binding.
                if state == Receipts::Complete {
                    return Err(CallError::Internal(anyhow::anyhow!("squadron member loss preimage unavailable")));
                }
                receipts = Some(state);
            }
        }
        if batch.preimage.is_none() {
            let Some(state) = receipts else {
                return Err(CallError::Internal(anyhow::anyhow!("squadron member loss unproved")));
            };
            match state {
                // Already rejected above: a complete set without an original binding.
                Receipts::Complete => {
                    return Err(CallError::Internal(anyhow::anyhow!("squadron member loss preimage unavailable")));
                }
                Receipts::Partial => {
                    let (token, generation, squadron) = (batch.token, batch.generation, batch.squadron_id);
                    world.with(system, move |actor| squadron::release_member_loss(actor, squadron, token, generation)).await
                        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("member loss actor unavailable")))?;
                    return Err(CallError::Internal(anyhow::anyhow!("squadron member loss unproved")));
                }
                Receipts::None => {
                    let captured = match capture_preimage(&db, &batch).await {
                        Ok(preimage) => preimage,
                        Err(error) => {
                            let (ship, token, generation) = (batch.squadron_id, batch.token, batch.generation);
                            let _ = world.with(system, move |actor| squadron::release_member_loss(actor, ship, token, generation)).await;
                            return Err(error);
                        }
                    };
                    let Some(preimage) = captured else {
                        // Nothing is provable under the original locks: keep the token, write nothing.
                        let (token, generation, squadron) = (batch.token, batch.generation, batch.squadron_id);
                        world.with(system, move |actor| squadron::release_member_loss(actor, squadron, token, generation)).await
                            .ok_or_else(|| CallError::Internal(anyhow::anyhow!("member loss actor unavailable")))?;
                        return Err(CallError::Internal(anyhow::anyhow!("squadron member loss preimage unavailable")));
                    };
                    let (token, generation, squadron) = (batch.token, batch.generation, batch.squadron_id);
                    let retained = world.with(system, move |actor| squadron::retain_preimage(actor, squadron, token, generation, preimage)).await
                        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("member loss actor unavailable")))?;
                    // A token that no longer names the owned batch is never replaced by this read.
                    let Some(retained) = retained else {
                        return Err(CallError::Internal(anyhow::anyhow!("squadron member loss token mismatched")));
                    };
                    batch.preimage = Some(retained);
                }
            }
        }
        let proved = match db.transaction(|tx, outbox: &mut Outbox<()>| {
            let batch = batch.clone();
            Box::pin(async move { commit(tx, outbox, &batch).await.map_err(infinity_service::call::db_err) })
        }, |proof, _| async move { Ok(proof) }).await {
            Ok(proof) => proof,
            Err(_) => match db.transaction(|tx, _: &mut Outbox<()>| {
                let batch = batch.clone();
                Box::pin(async move { prove(tx, &batch).await.map_err(infinity_service::call::db_err) })
            }, |proof, _| async move { Ok(proof) }).await {
                Ok(proof) => proof,
                Err(_) => LossProof::Unknown,
            },
        };
        let (settled, next) = world.with(system, {
            let batch = batch.clone();
            move |actor| apply(actor, &batch, proved)
        }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("member loss actor unavailable")))??;
        // A replay never drives the next queued casualty; only a settle of this token may.
        current = if settled { next } else { None };
        let work = batch.completion.as_ref().and_then(|completion| completion.take_work());
        // Target loss needs these same locks. Its receipt is never awaited
        // inside the source proof/apply/publication critical section.
        drop(_gate);
        drop(_market);
        if let Some(work) = work { work.await; }
    }
    Ok(())
}

#[cfg(all(test, feature = "tests-combat"))]
mod tests;

#[cfg(all(test, feature = "tests-space"))]
pub(crate) mod test_support;
