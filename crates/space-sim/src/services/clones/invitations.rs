//! Ship clone installation for jumpCloneSvc.
//!
//! Mirrors `eve/client/script/ui/services/clonejumpsvc.py` offer, accept and
//! cancel. The actor owns the invitation and its content admission; this
//! module owns the empty clone, the pinned fee and the two wallet writes.
//!
//! One accepted installation lives in the service owner in `ownership`: the
//! complete original claim, the same-attempt native id and the created witness
//! stay together until the database reports a definitive outcome. A native id
//! is captured before the first business write of its attempt and never reused
//! by a later attempt. Absence of the clone row is never proof of rollback: a
//! later carrier loss can remove a committed clone. The two legal RPC inputs and
//! shutdown resume the owner; nothing polls. Process exit drops the in-memory
//! owner. The database transaction remains atomic and is never replayed.

pub mod ownership;

use std::sync::Arc;

use infinity_core::consts::{dogma::ATTR_MAX_JUMP_CLONES, CATEGORY_SHIP};
use infinity_core::messages;
use marshal::Value;

use infinity_storage::dao::characters::clones as clone_dao;
use infinity_storage::dao::items::parent_locks::{LockRequest, LockStrength};
use infinity_storage::dao::transaction_attempt::{self, AttemptStatus};
use {infinity_storage::Executor, crate::db::outbox::Outbox};
use infinity_core::isk::IskAmount;
use crate::lua::content::OwnedAdmission;
use infinity_sde::Sde;
use crate::services::fit::{Fit};
use infinity_dogma::Key;
use infinity_service::items::custody::lock_items;
use infinity_service::call::{db_err, notify_error, CallError}; use infinity_economy::wallets;
use crate::services::effects::online;
use crate::space::clone_bays::{self, InstallationClaim, InvitationIdentity, PinnedQuote, Settlement};
use crate::space::World;
use infinity_core::session::OnlineSession;

use ownership::{Owned, Phase, Resolution};

use super::{policy, CloneEffect};

/// Personal wallet key the client reads on `OnAccountChange`.
const CASH_WALLET_KEY: &str = "cash";

pub(super) fn unavailable() -> CallError { notify_error(messages::clones::STALE_BODY) }

fn pinned_refusal(policy: &crate::lua::content::PinnedPolicy, key: &str) -> CallError {
    match policy.clone_bays().and_then(|policy| policy.message(key)) {
        Some(text) => notify_error(text),
        None => db_err(anyhow::anyhow!("missing declared clone refusal text {key}")),
    }
}

fn owned_unavailable(owned: &Owned) -> CallError {
    ownership::lock(&owned.data).claim.as_ref().map(|claim| pinned_refusal(claim.admission().policy(), crate::lua::content::clone_bays::STALE)).unwrap_or_else(unavailable)
}


/// Facts frozen with the accepted claim before COMMIT. Replaying them never
/// creates a second clone or moves the fee again.
#[derive(Clone)]
pub(super) struct InstallationWitness {
    pub claim: ClaimFacts,
    pub clone_id: i64,
    pub fee: IskAmount,
    pub payee: i64,
    pub attempt: String,
}

/// The invitation tuple frozen with the accepted claim.
#[derive(Clone, Copy)]
pub(super) struct ClaimFacts {
    pub identity: InvitationIdentity,
}

impl ClaimFacts {
    pub(super) fn from_claim(claim: &InstallationClaim) -> Self {
        Self { identity: claim.identity() }
    }
}

/// Whether the current host can offer an installation to a nearby player.
/// The actor turn validates the live facility, the nearby ship and the pinned
/// content admission; no predicate is duplicated outside it.
pub(super) async fn offer(world: &World, offerer: i64, target: i64) -> Result<PinnedQuote, CallError> {
    let (system, owned) = offer_admission(world, offerer, target).await?;
    world.with(system, move |actor| actor.offer_clone_installation(offerer, target, owned))
        .await.ok_or_else(unavailable)?.map_err(|(admission, _)| pinned_refusal(admission.policy(), crate::lua::content::clone_bays::INVITE))
}

async fn offer_admission(world: &World, offerer: i64, target: i64) -> Result<(i64, OwnedAdmission), CallError> {
    if offerer <= 0 || target <= 0 || offerer == target { return Err(unavailable()); }
    let session = world.online_session(offerer).ok_or_else(unavailable)?;
    let system = session.system_id.filter(|id| session.station_id.is_none() && *id > 0).ok_or_else(unavailable)?;
    world.admission(system).map_err(|_| unavailable())?;
    let pin = crate::lua::content_policy("ship_clone_bays").map_err(|_| unavailable())?;
    crate::lua::admit_content(&pin).map_err(|_| unavailable()).map(|owned| (system, owned))
}

pub(super) async fn cancel(world: &World, character: i64) -> bool {
    let Some(system) = world.online_session(character).and_then(|session| session.system_id) else { return false };
    world.with(system, move |actor| actor.cancel_clone_installation(character)).await.unwrap_or(false)
}

pub(super) async fn pinned_price(world: &World, character: i64) -> Option<IskAmount> {
    let system = world.online_session(character)?.system_id?;
    world.with(system, move |actor| actor.pinned_clone_quote(character).map(|quote| quote.fee())).await.flatten()
}

/// Install the empty clone and move the pinned fee. The caller holds the
/// market guard and the actor claim, and has discovered every affected
/// character before the first character or item lock. `attempt` is this
/// transaction's own native id, captured before the first write.
async fn install_from_facts(
    ex: &(impl infinity_social::skills::runtime::SkillExecutor + ?Sized), outbox: &mut Outbox<CloneEffect>, sde: &Arc<Sde>,
    facts: ClaimFacts, quote: &PinnedQuote, now: i64, attempt: String,
) -> Result<InstallationWitness, CallError> {
    let identity = facts.identity;
    let (offerer, target, ship) = (identity.offerer, identity.target, identity.ship);
    if quote.payee() != crate::lua::content::clone_bays::Payee::InvitingCaptain || offerer == target { return Err(unavailable()); }
    let fee = quote.fee();
    let mut characters = [offerer, target];
    characters.sort_unstable();
    for character in characters {
        clone_dao::lock_character(ex, character).await.map_err(db_err)?.ok_or_else(unavailable)?;
    }
    let requests = [LockRequest { item_id: ship, strength: LockStrength::Update }];
    let locked = lock_items(ex, sde, &requests, &[]).await?;
    let hull = locked.row(ship).ok_or_else(unavailable)?;
    if hull.owner_id != offerer || hull.jump_clone_id.is_some() { return Err(unavailable()); }
    let category = sde.types.get(hull.type_id).and_then(|ty| ty.category_id);
    if category != Some(CATEGORY_SHIP) { return Err(unavailable()); }
    let fit = Fit::load(ex, Arc::clone(sde), offerer, ship).await?;
    // The claimed invitation already carries the actor's live facility and its
    // admitting content; a cold fit's `active` bit records no activation, so
    // only its fitted module and effective capacity are read here.
    clone_bays::facility_facts(&fit.dogma, identity.module).ok_or_else(unavailable)?;
    if identity.facility == 0 { return Err(unavailable()); }
    let capacity = fit.dogma.value(Key::Ship, ATTR_MAX_JUMP_CLONES);
    if !capacity.is_finite() || capacity < 0.0 { return Err(db_err(anyhow::anyhow!("invalid ship clone capacity"))); }
    let carried = clone_dao::carrier_clones(ex, &[ship]).await.map_err(db_err)?;
    if carried.len() >= usize::try_from(capacity.trunc() as u64).unwrap_or(usize::MAX) { return Err(pinned_refusal(quote.policy(), crate::lua::content::clone_bays::CAPACITY)); }
    let owned = clone_dao::lock_clones(ex, target).await.map_err(db_err)?;
    if owned.iter().any(|row| row.location_id == ship) { return Err(notify_error(messages::JUMP_CLONE_ALREADY_AT_STATION)); }
    let issues = policy::capacity_and_funds(ex, sde, target, owned.len(), fee, now).await?;
    if let Some(issue) = issues.into_iter().next() { return Err(issue.error()); }
    let created = clone_dao::create_on_ship(ex, target, ship).await.map_err(db_err)?;
    wallets::debit(ex, outbox, target, fee).await?;
    wallets::credit(ex, outbox, offerer, fee).await?;
    // The original connections, not whatever session is registered later.
    // Wallet, Done and cache notices reach `dispatch_installation`, which routes
    // the two participants to their original connections and records progress.
    for character in [target, offerer] {
        outbox.notify_pilot(character, "OnShipJumpCloneInstallationDone", clone_bays::notice_args(offerer, target, ship));
        outbox.notify_pilot(character, "OnShipJumpCloneCacheInvalidated", clone_bays::cache_args(ship, character));
    }
    Ok(InstallationWitness { claim: facts, clone_id: created.clone_id, fee, payee: offerer, attempt })
}

/// One authenticated acceptance: claim the invitation inside the actor, run the
/// business transaction, then resolve its native outcome. The claim and the
/// original participants are stored in the owner by the actor turn itself, so a
/// cancelled RPC future cannot drop them. A real refusal returns its error;
/// an unknown native outcome stays on the owner.
pub(super) async fn accept_body(owned: &Arc<Owned>, request: ownership::AcceptRequest, now: i64) -> ownership::RunOutcome {
    match accept_owned(owned, &request, now).await {
        Ok(()) => ownership::RunOutcome::Accepted,
        Err(error) => {
            let data = ownership::lock(&owned.data);
            let no_capture = data.attempt.stage == ownership::AttemptStage::BeforeCapture && data.attempt.xid.is_none();
            let proved_no_write = no_capture && matches!(data.history, ownership::History::NoBusinessWrite | ownership::History::Unknown);
            let safe_to_abandon = proved_no_write && data.claim.is_none() && data.step.is_none();
            let known_refusal = data.history == ownership::History::Aborted || proved_no_write;
            drop(data);
            if safe_to_abandon { ownership::abandon(owned); }
            if known_refusal { ownership::RunOutcome::Refused(error) } else { ownership::RunOutcome::Resumed(Resolution::Unknown) }
        },
    }
}

/// Resume an existing owner: classify its evidence and, when recoverable,
/// finish the pending publication and settlement.
pub(super) async fn resume_body(owned: &Arc<Owned>) -> ownership::RunOutcome {
    ownership::RunOutcome::Resumed(resolve_once(owned, true).await)
}

async fn accept_owned(owned: &Arc<Owned>, request: &ownership::AcceptRequest, now: i64) -> Result<(), CallError> {
    let guest = owned.guest;
    // The request must still be the connection that authenticated it. Both
    // sessions are taken before the actor turn; the turn checks those same
    // values against the live bindings and does not call back into the world.
    let guest_session = owned.resources.world.online_session(guest).ok_or_else(unavailable)?;
    if guest_session != request.expected { return Err(unavailable()); }
    let system = request.expected.system_id.filter(|id| request.expected.station_id.is_none() && *id > 0).ok_or_else(unavailable)?;
    // The guest is known here. The inviter is not: the claim minted inside the
    // actor names that character, and the offerer session is read after the
    // claim returns, still before the business transaction.
    let admission = owned.resources.world.admission(system).map_err(|_| unavailable())?;
    let market = infinity_economy::market::lock().await;
    if admission.check().is_err() { drop(market); return Err(unavailable()) }
    let gate = match owned.resources.world.lock_condition_snapshot(system).await {
        Ok(gate) => gate,
        Err(_) => { drop(market); return Err(unavailable()); }
    };
    let claimed = actor_step(owned, system, {
        let owned = Arc::clone(owned);
        let request = request.clone();
        let guest_session = guest_session.clone();
        move |actor| claim_in_actor(actor, &owned, guest, &request, &guest_session)
    }).await;
    match claimed {
        Some(Ok(())) => {}
        Some(Err(reason)) => {
            tracing::info!(target: "infinity_server::services::clones::invitations", guest, reason, "ship clone invitation is not claimable");
            let refused = owned_unavailable(owned);
            drop(gate);
            drop(market);
            // A claim minted before a later check failed is still this actor's
            // handle. Settle that known no-write after the guards are released.
            let _ = settle_owned(owned, Settlement::KnownRollback).await;
            return Err(refused);
        }
        None if ownership::lock(&owned.data).step_lost => { drop(gate); drop(market); return Err(unavailable()); }
        None => { drop(gate); drop(market); return Err(unavailable()); }
    }
    let offerer = match ownership::lock(&owned.data).claim.as_ref().map(|claim| claim.identity().offerer) {
        Some(offerer) => offerer,
        None => { drop(gate); drop(market); return Err(unavailable()); }
    };
    let Some(offerer_session) = owned.resources.world.online_session(offerer).filter(|session| session.character_id == offerer) else {
        let refused = owned_unavailable(owned);
        drop(gate);
        drop(market);
        let _ = settle_owned(owned, Settlement::KnownRollback).await;
        return Err(refused);
    };
    let recorded = actor_step(owned, system, {
        let owned = Arc::clone(owned);
        let offerer_session = offerer_session.clone();
        move |actor| record_offerer(actor, &owned, offerer, &offerer_session)
    }).await;
    if recorded != Some(true) {
        let refused = owned_unavailable(owned);
        drop(gate);
        drop(market);
        let _ = settle_owned(owned, Settlement::KnownRollback).await;
        return Err(refused);
    }
    // A known commit uses the same resolver. Publication sees that this caller
    // already holds the market lock and does not take it again. An uncertain
    // native status is read only after these guards are released.
    let committed = install_owned(owned, now, system, &market, &gate).await;
    match committed {
        Ok(true) => {
            let resolution = resolve_once(owned, false).await;
            drop(gate); drop(market);
            return match resolution { Resolution::Committed => Ok(()), _ => Err(unavailable()) };
        }
        Ok(false) => {}
        Err(error) => {
            drop(gate); drop(market);
            let resolution = resolve_once(owned, true).await;
            return if resolution == Resolution::Committed { Ok(()) } else { Err(error) };
        }
    }
    drop(gate);
    drop(market);
    match resolve_once(owned, true).await {
        Resolution::Committed => Ok(()),
        Resolution::Aborted => Err(unavailable()),
        _ => Err(unavailable()),
    }
}

/// Run one actor action for this owner. The step is reserved and its drop
/// guard is armed before the job is queued, then moved into the job. A mailbox
/// that drops the job before it runs drops the guard and records that loss.
/// The guard is disarmed only after the turn has stored its result.
async fn actor_step<T: Send + 'static>(owned: &Arc<Owned>, system: i64, action: impl FnOnce(&mut crate::space::System) -> T + Send + 'static) -> Option<T> {
    let step = ownership::begin_step(owned)?;
    let mut guard = ownership::StepGuard::arm(owned, step);
    let owned_for_job = Arc::clone(owned);
    let result = owned.resources.world.with(system, move |actor| {
        let value = action(actor);
        ownership::end_step(&owned_for_job, step);
        guard.disarm();
        value
    }).await;
    result
}

/// Claim the guest's invitation and store the handle before any later check.
/// The inviter session is captured after this returns, from the claim's own
/// identity, so this turn does not look for an inviter among other pilots.
fn claim_in_actor(actor: &mut crate::space::System, owned: &Arc<Owned>, guest: i64, request: &ownership::AcceptRequest, guest_session: &OnlineSession) -> Result<(), &'static str> {
    if !actor.pilot_sender(guest).is_some_and(|sender| sender.same_channel(&request.sender)) { return Err("request connection replaced") }
    if !actor.combat_session_current(guest, Some(guest_session)) { return Err("request session replaced") }
    let claim = actor.claim_clone_installation(guest)?;
    let identity = claim.identity();
    if identity.target != guest { ownership::lock(&owned.data).claim = Some(claim); return Err("claim is not this guest"); }
    let Some(target_binding) = actor.pilot_binding(guest).filter(|binding| binding.sender().same_channel(&request.sender)) else {
        ownership::lock(&owned.data).claim = Some(claim);
        return Err("request connection replaced");
    };
    let mut data = ownership::lock(&owned.data);
    data.original = Some(ownership::Original {
        offerer: identity.offerer, target: identity.target, ship: identity.ship,
        offerer_session: guest_session.clone(), target_session: guest_session.clone(),
        offerer_sender: request.sender.clone(), target_sender: target_binding.sender().clone(),
        offerer_binding: Arc::downgrade(target_binding), target_binding: Arc::downgrade(target_binding),
    });
    data.claim = Some(claim);
    data.phase = Phase::Admitted;
    Ok(())
}

/// Record the inviter named by the stored claim. The session was observed
/// outside this turn; the turn checks that this actor still has that character.
fn record_offerer(actor: &mut crate::space::System, owned: &Arc<Owned>, offerer: i64, session: &OnlineSession) -> bool {
    let Some(binding) = actor.pilot_binding(offerer) else { return false };
    if !actor.combat_session_current(offerer, Some(session)) { return false }
    let mut data = ownership::lock(&owned.data);
    let Some(claim) = data.claim.as_ref() else { return false };
    if claim.identity().offerer != offerer { return false }
    let Some(original) = data.original.as_mut() else { return false };
    original.offerer_session = session.clone();
    original.offerer_sender = binding.sender().clone();
    original.offerer_binding = Arc::downgrade(binding);
    true
}


/// Run the one business transaction and record its same-attempt evidence.
/// Returns whether the runner committed and its prepared effects were published
/// under the guards the caller still holds.
async fn install_owned(owned: &Arc<Owned>, now: i64, system: i64, market: &infinity_economy::market::economy_lock::Guard, gate: &tokio::sync::OwnedMutexGuard<()>) -> Result<bool, CallError> {
    let (facts, quote) = {
        let data = ownership::lock(&owned.data);
        if data.original.is_none() { return Ok(false) }
        let Some(claim) = data.claim.as_ref() else { return Ok(false) };
        (ClaimFacts::from_claim(claim), claim.quote().clone())
    };
    let resources = owned.resources.clone();
    let result = resources.db.transaction(
        |tx, outbox: &mut Outbox<CloneEffect>| {
            let sde = Arc::clone(&resources.sde);
            let owned = Arc::clone(owned);
            let quote = quote.clone();
            Box::pin(async move {
                // Every runner attempt starts a new ordinal with no evidence, so
                // a retried attempt can never inherit the previous one's result.
                let ordinal = {
                    let mut data = ownership::lock(&owned.data);
                    data.attempt = ownership::Attempt { ordinal: data.attempt.ordinal + 1, ..Default::default() };
                    data.attempt.ordinal
                };
                let xid = transaction_attempt::current_in(tx).await.map_err(db_err)?;
                {
                    let mut data = ownership::lock(&owned.data);
                    if data.attempt.ordinal == ordinal {
                        data.attempt.xid = Some(xid.clone());
                        data.attempt.stage = ownership::AttemptStage::Captured;
                        data.history = ownership::History::Unknown;
                        data.phase = Phase::Attempt;
                    }
                }
                let witness = install_from_facts(tx, outbox, &sde, facts, &quote, now, xid).await?;
                {
                    let mut data = ownership::lock(&owned.data);
                    if data.attempt.ordinal == ordinal {
                        data.attempt.witness = Some(witness.clone());
                        data.attempt.stage = ownership::AttemptStage::BodyReady;
                    }
                }
                Ok(witness)
            })
        },
        |witness, outbox| async move {
            // The runner only reaches this callback after a real COMMIT. The
            // prepared effects stay on the owner until dispatch finishes, so a
            // cancelled run cannot drop a non-notification effect.
            {
                let mut data = ownership::lock(&owned.data);
                data.history = ownership::History::Committed;
                data.prepared = Some(outbox);
            }
            let _ = (system, market, gate);
            tracing::info!(target: "infinity_server::services::clones::invitations", guest = witness.claim.identity.target, ship = witness.claim.identity.ship, clone = witness.clone_id, attempt = witness.attempt, "ship clone installation committed");
            Ok(())
        },
    ).await;
    match result {
        Ok(()) => Ok(publish_prepared(owned)),
        Err(error) => {
            tracing::warn!(target: "infinity_server::services::clones::invitations", ?error, guest = owned.guest, "installation transaction returned an error");
            Err(error)
        }
    }
}

/// Dispatch the effects a fresh commit stored. The shared dispatcher consumes
/// its entries, so a failure cannot return the unsent ones. The fault stays on
/// the owner and publication stays pending; this does not invent replacements.
fn publish_prepared(owned: &Arc<Owned>) -> bool {
    let mut data = ownership::lock(&owned.data);
    if data.dispatch_unresolved { return false; }
    let Some(outbox) = data.prepared.take() else { return true };
    drop(data);
    if dispatch_installation(owned, outbox).is_ok() { return true }
    ownership::lock(&owned.data).dispatch_unresolved = true;
    false
}

/// Classify the owner's evidence. Only one resolver runs at a time, and it is
/// always the tracked run. `observe` is false while the caller still holds the
/// admission guards: an uncertain native status is not read under them.
pub(super) async fn resolve_once(owned: &Arc<Owned>, observe: bool) -> Resolution {
    struct Resolving(Arc<Owned>);
    impl Drop for Resolving {
        fn drop(&mut self) { ownership::lock(&self.0.data).resolving = false; }
    }
    {
        let mut data = ownership::lock(&owned.data);
        if data.resolving || data.step.is_some() { return Resolution::Busy; }
        if data.phase == Phase::Terminal {
            return if data.history == ownership::History::Committed { Resolution::Committed } else { Resolution::Aborted };
        }
        data.resolving = true;
    }
    let _guard = Resolving(Arc::clone(owned));
    let resolution = classify(owned, observe).await;
    if matches!(resolution, Resolution::Committed | Resolution::Aborted) { ownership::finish(owned); }
    else if matches!(resolution, Resolution::Unknown | Resolution::EvidenceMissing | Resolution::Pending) {
        ownership::lock(&owned.data).phase = Phase::Unresolved;
    }
    resolution
}

async fn classify(owned: &Arc<Owned>, observe: bool) -> Resolution {
    let (history, stage, xid, witness) = {
        let data = ownership::lock(&owned.data);
        (data.history, data.attempt.stage, data.attempt.xid.clone(), data.attempt.witness.clone())
    };
    match history {
        ownership::History::Committed => complete_committed(owned, xid.as_deref(), witness, observe).await,
        ownership::History::Aborted => settle_known(owned, Settlement::KnownRollback, Resolution::Aborted).await,
        ownership::History::NoBusinessWrite => {
            // Nothing was written in this attempt: release the claim. Any other
            // shape is not proof of a rollback.
            if stage == ownership::AttemptStage::BeforeCapture && xid.is_none() {
                settle_known(owned, Settlement::KnownRollback, Resolution::Aborted).await
            } else { Resolution::Unknown }
        }
        ownership::History::Unknown => match xid {
            None if stage == ownership::AttemptStage::BeforeCapture => settle_known(owned, Settlement::KnownRollback, Resolution::Aborted).await,
            None => Resolution::Unknown,
            Some(_) if !observe => Resolution::Unknown,
            Some(xid) => match transaction_attempt::status_in(&owned.resources.db, &xid).await {
                Ok(AttemptStatus::Committed) => {
                    ownership::lock(&owned.data).history = ownership::History::Committed;
                    complete_committed(owned, Some(&xid), witness, observe).await
                }
                Ok(AttemptStatus::Aborted) => {
                    ownership::lock(&owned.data).history = ownership::History::Aborted;
                    settle_known(owned, Settlement::KnownRollback, Resolution::Aborted).await
                }
                Ok(AttemptStatus::Unknown) => {
                    tracing::warn!(target: "infinity_server::services::clones::invitations", guest = owned.guest, %xid, "installation native attempt still unknown");
                    Resolution::Unknown
                }
                Err(error) => {
                    // The native id stays. The read error is a diagnostic, not
                    // a replacement for an execution or dispatch fault.
                    tracing::warn!(target: "infinity_server::services::clones::invitations", ?error, guest = owned.guest, %xid, "installation native status read failed");
                    Resolution::Unknown
                }
            },
        },
    }
}

/// A known settlement is terminal when the actor consumed the claim. An actor
/// that no longer exists, or that has been replaced, closes the old authority
/// without consuming anything that now belongs to a successor.
async fn settle_known(owned: &Arc<Owned>, settlement: Settlement, done: Resolution) -> Resolution {
    match settle_owned(owned, settlement).await {
        ClaimDisposition::Consumed | ClaimDisposition::Obsolete => done,
    }
}

/// Finish a known-committed installation. The witness must be this attempt's
/// own result for the same claim, payee and pinned fee. A mismatch is evidence
/// damage, not a closure; a failed publication or settlement keeps the owner
/// pending and never regresses the history.
async fn complete_committed(owned: &Arc<Owned>, xid: Option<&str>, witness: Option<InstallationWitness>, observe: bool) -> Resolution {
    let quote = ownership::lock(&owned.data).claim.as_ref().map(|claim| (ClaimFacts::from_claim(claim), claim.quote().fee()));
    let Some(witness) = witness.filter(|witness| xid == Some(witness.attempt.as_str())) else { return Resolution::EvidenceMissing };
    if quote.is_none_or(|(facts, fee)| facts.identity != witness.claim.identity || witness.payee != facts.identity.offerer || witness.fee != fee) {
        return Resolution::EvidenceMissing;
    }
    if ownership::lock(&owned.data).dispatch_unresolved { return Resolution::Pending }
    // The caller still holds the original guards when observation is deferred.
    // Prepared notices publish there, including a zero-fee commit that has no
    // wallet notice. A resumed call never takes those guards again.
    if !observe {
        if !publish_prepared(owned) { return Resolution::Pending }
        let mut data = ownership::lock(&owned.data);
        if data.dispatch_unresolved { return Resolution::Pending }
        let publication = &mut data.publication;
        for progress in [&mut publication.target, &mut publication.offerer] {
            if !progress.abandoned && progress.done && progress.cache { progress.account = true; }
        }
        if !(data.publication.target.complete() && data.publication.offerer.complete()) { return Resolution::Pending }
    } else {
        ownership::lock(&owned.data).prepared = None;
        if !publish_committed(owned).await { return Resolution::Pending }
    }
    match settle_owned(owned, Settlement::Committed).await {
        ClaimDisposition::Consumed | ClaimDisposition::Obsolete => Resolution::Committed,
    }
}

/// One original connection is still the session captured with the claim, and
/// its observed binding is still that connection.
fn recipient_current(owned: &Arc<Owned>, original: &ownership::Original, character: i64) -> bool {
    let captured = if character == original.target { &original.target_session } else { &original.offerer_session };
    let same_session = owned.resources.world.online_session(character).as_ref() == Some(captured);
    let same_binding = original.binding(character).is_some_and(|binding| binding.sender().same_channel(original.sender(character)));
    same_session && same_binding
}

/// Deliver one pending notice to an original recipient and record that one bit.
/// A connection that is gone is abandoned after the history is known; a closed
/// sender is recorded the same way and is never retried onto a replacement.
fn deliver(owned: &Arc<Owned>, original: &ownership::Original, character: i64, event: &str, args: Vec<Value>) -> bool {
    let progress = if character == original.target { ownership::lock(&owned.data).publication.target } else { ownership::lock(&owned.data).publication.offerer };
    if progress.complete() { return true }
    if !recipient_current(owned, original, character) || original.sender(character).is_closed() {
        let mut data = ownership::lock(&owned.data);
        let progress = if character == original.target { &mut data.publication.target } else { &mut data.publication.offerer };
        progress.abandoned = true;
        return true;
    }
    if original.sender(character).send((String::from(event), args)).is_err() {
        let mut data = ownership::lock(&owned.data);
        let progress = if character == original.target { &mut data.publication.target } else { &mut data.publication.offerer };
        progress.abandoned = true;
        return true;
    }
    let mut data = ownership::lock(&owned.data);
    let progress = if character == original.target { &mut data.publication.target } else { &mut data.publication.offerer };
    match event {
        "OnAccountChange" => progress.account = true,
        "OnShipJumpCloneInstallationDone" => progress.done = true,
        "OnShipJumpCloneCacheInvalidated" => progress.cache = true,
        _ => {}
    }
    progress.complete()
}

/// Publish a resumed commit under a newly admitted destination gate and the
/// market guard. The current balances are read inside that guard. A fresh
/// commit already sent its prepared notices under the original guards, so this
/// path never replays their absolute amounts. A missing actor or connection is
/// an abandoned old UI; a balance read that fails stays pending.
async fn publish_committed(owned: &Arc<Owned>) -> bool {
    let Some(original) = ownership::lock(&owned.data).original.clone() else { return abandon_publication(owned) };
    let Some(system) = ownership::lock(&owned.data).claim.as_ref().map(|claim| claim.system()) else { return abandon_publication(owned) };
    let Ok(admission) = owned.resources.world.admission(system) else { return abandon_publication(owned) };
    let market = infinity_economy::market::lock().await;
    if admission.check().is_err() { drop(market); return abandon_publication(owned) }
    let Ok(gate) = owned.resources.world.lock_condition_snapshot(system).await else { drop(market); return abandon_publication(owned) };
        for character in [original.target, original.offerer] {
            let progress = if character == original.target { ownership::lock(&owned.data).publication.target } else { ownership::lock(&owned.data).publication.offerer };
            if progress.complete() { continue }
            if !progress.account && !progress.abandoned {
                match wallets::balance(&owned.resources.db, character).await {
                    Ok(balance) => {
                        let args = vec![Value::str(CASH_WALLET_KEY), Value::Int(character), Value::Float(balance.client_isk(infinity_core::isk::personal_client_cap()))];
                        deliver(owned, &original, character, "OnAccountChange", args);
                    }
                    Err(error) => {
                        tracing::warn!(target: "infinity_server::services::clones::invitations", ?error, character, "committed installation wallet refresh failed");
                        drop(gate);
                        drop(market);
                        return false;
                    }
                }
            }
            let progress = if character == original.target { ownership::lock(&owned.data).publication.target } else { ownership::lock(&owned.data).publication.offerer };
            if !progress.complete() && !progress.done { deliver(owned, &original, character, "OnShipJumpCloneInstallationDone", clone_bays::notice_args(original.offerer, original.target, original.ship)); }
            let progress = if character == original.target { ownership::lock(&owned.data).publication.target } else { ownership::lock(&owned.data).publication.offerer };
            if !progress.complete() && !progress.cache { deliver(owned, &original, character, "OnShipJumpCloneCacheInvalidated", clone_bays::cache_args(original.ship, character)); }
        }
    let done = {
        let data = ownership::lock(&owned.data);
        data.publication.target.complete() && data.publication.offerer.complete()
    };
    drop(gate);
    drop(market);
    done
}
/// The original actor or connection cannot receive this installation. The
/// history stays; only the old UI delivery is closed.
fn abandon_publication(owned: &Arc<Owned>) -> bool {
    let mut data = ownership::lock(&owned.data);
    data.publication.target.abandoned = true;
    data.publication.offerer.abandoned = true;
    true
}


enum ClaimDisposition {
    /// The actor consumed it, or there was none to consume.
    Consumed,
    /// The actor is gone or has been replaced. The old authority is closed
    /// without consuming a claim that may now belong to a successor.
    Obsolete,
}

/// Settle the owner's claim. The claim never leaves the owner across an await:
/// the actor closure takes it, settles and writes the result back synchronously.
/// A queued settlement that the mailbox drops is recorded lost and is not run
/// a second time by this call.
async fn settle_owned(owned: &Arc<Owned>, settlement: Settlement) -> ClaimDisposition {
    let system = ownership::lock(&owned.data).claim.as_ref().map(|claim| claim.system());
    let Some(system) = system else { return ClaimDisposition::Consumed };
    let settled = actor_step(owned, system, {
        let owned = Arc::clone(owned);
        move |actor| {
            let Some(claim) = ownership::lock(&owned.data).claim.take() else { return ClaimDisposition::Consumed };
            let disposition = match actor.settle_clone_installation(claim, settlement) {
                Ok(()) => ClaimDisposition::Consumed,
                Err(returned) => { ownership::lock(&owned.data).claim = Some(returned); ClaimDisposition::Obsolete }
            };
            {
                let mut data = ownership::lock(&owned.data);
                let proved = match settlement {
                    Settlement::Committed => data.history == ownership::History::Committed && data.prepared.is_none() && !data.dispatch_unresolved
                        && data.publication.target.complete() && data.publication.offerer.complete(),
                    Settlement::KnownRollback => data.history == ownership::History::Aborted
                        || (data.attempt.stage == ownership::AttemptStage::BeforeCapture && data.attempt.xid.is_none()
                            && matches!(data.history, ownership::History::NoBusinessWrite | ownership::History::Unknown)),
                };
                if proved { data.phase = Phase::Terminal; }
            }
            disposition
        }
    }).await;
    // The queued action was dropped and never settled. Known history closes the
    // old authority. The claim remains evidence and is not consumed elsewhere.
    if ownership::lock(&owned.data).step_lost { return ClaimDisposition::Obsolete }
    // No actor answered. The old authority cannot be settled there.
    settled.unwrap_or(ClaimDisposition::Obsolete)
}

/// Dispatch the transaction's effects. Wallet, Done and cache notices for the
/// two participants go to their original connections and record progress; every
/// other notification keeps its ordinary routing.
fn dispatch_installation(owned: &Arc<Owned>, outbox: Outbox<CloneEffect>) -> Result<(), CallError> {
    let world = &owned.resources.world;
    let original = ownership::lock(&owned.data).original.clone();
    online::dispatch_mixed_entries((), outbox, world,
        |effect| match effect { CloneEffect::Online(change) => Ok(change), other => Err(other) },
        |effect| match effect {
            CloneEffect::Trade(effects) => crate::services::trade::dispatch((), effects, world),
            CloneEffect::Online(_) => unreachable!("online effects were split"),
        },
        |notification| {
            match (&original, notification) {
                (Some(original), crate::db::outbox::Notification::Pilot { char_id, event, args })
                    if char_id == original.target || char_id == original.offerer => {
                    let _ = deliver(owned, original, char_id, &event, args);
                }
                (_, notification) => { notification.dispatch(world, None)?; }
            }
            Ok(())
        })
}

/// Current selected hull for the legitimate owner or the character piloting it,
/// including a docked hull and independent of module online state.
pub(super) async fn selected_ship_clones(ex: &(impl Executor + ?Sized), sde: &Sde, me: i64, ship: i64) -> Result<Vec<clone_dao::CloneRow>, CallError> {
    let character = clone_dao::lock_character(ex, me).await.map_err(db_err)?.ok_or_else(unavailable)?;
    if character.ship_id != Some(ship) { return Err(unavailable()); }
    let rows = clone_dao::carrier_clones(ex, &[ship]).await.map_err(db_err)?;
    let requests = [LockRequest { item_id: ship, strength: LockStrength::Share }];
    let locked = lock_items(ex, sde, &requests, &[]).await?;
    // The hull locks under a share request and the caller's selected ship is
    // this hull, so an owner is not required: the current pilot may also read
    // and evict from the hull it flies.
    locked.row(ship).ok_or_else(unavailable)?;
    Ok(rows.into_iter().filter(|row| row.kind == clone_dao::CloneLocation::Ship && row.location_id == ship).collect())
}

#[cfg(all(test, feature = "tests-ships"))]
mod tests;
