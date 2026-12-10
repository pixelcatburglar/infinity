//! Actor-owned completion of one deployable terminal attempt.
use super::*;
/// Retire the exact captured field, then the ball and combat transition. A
/// committed plan that spawned a can admits it into the same actor; a missing
/// actor leaves it durable until cold loading.
async fn finalize(db: &crate::db::Db, world: &Arc<World>, sde: &Arc<infinity_sde::Sde>, reservation: Reservation) -> bool {
    if !super::super::cargo::admit_can(db, world, sde, &reservation.fact).await.unwrap_or(false) { return false; }
    world.with(reservation.fact.source_location_id, {
        let reservation = reservation.clone();
        move |system| {
            system.finalize_terminal(reservation.fact.item_id, reservation.fact.deployment_id, reservation.fact.operation_revision, reservation.expected_epoch, reservation.combat_token, &reservation.generation)
        }
    }).await.unwrap_or(false)
}

/// Live claim checked against the immutable candidate before its epoch is overlaid.
struct RuntimeClaim {
    saved_revision: i64,
    epoch: i64,
    combat: u64,
    field: Arc<AtomicBool>,
    capture: TerminalCapture,
}

fn claim_matches(reserved: &Reservation, claim: &RuntimeClaim) -> bool {
    claim.saved_revision == reserved.saved_revision && claim.combat == reserved.combat_token
        && Arc::ptr_eq(&claim.field, &reserved.generation) && claim.capture.membership == reserved.capture.membership
}

async fn current_claim(world: &Arc<World>, reserved: &Reservation) -> Result<RuntimeClaim, CallError> {
    let found = world.with(reserved.fact.source_location_id, {
        let fact = reserved.fact.clone();
        move |system| system.terminal_claim(fact.item_id, fact.deployment_id, fact.operation_revision)
    }).await.flatten();
    let Some((saved_revision, epoch, combat, field, capture)) = found else { return Err(unknown()); };
    let claim = RuntimeClaim { saved_revision, epoch, combat, field, capture };
    if !claim_matches(reserved, &claim) { return Err(unknown()); }
    Ok(claim)
}

/// The selected sticky refusal on the exact hold, if one was recorded.
async fn selected_refusal(world: &Arc<World>, reserved: &Reservation) -> Option<Refusal> {
    let found = world.with(reserved.fact.source_location_id, {
        let (item, deployment, operation) = (reserved.fact.item_id, reserved.fact.deployment_id, reserved.fact.operation_revision);
        move |system| system.terminal_refusal(item, deployment, operation)
    }).await.flatten();
    found.map(Refusal::from_hold)
}

/// Record the first selected refusal before the abort transaction may run.
async fn mark_refusal(world: &Arc<World>, reserved: &Reservation, refusal: &Refusal) -> bool {
    let (item, deployment, operation, epoch, combat) =
        (reserved.fact.item_id, reserved.fact.deployment_id, reserved.fact.operation_revision, reserved.expected_epoch, reserved.combat_token);
    let field = reserved.generation.clone();
    let hold = refusal.clone().into_hold();
    world.with(reserved.fact.source_location_id, move |system| {
        system.mark_terminal_refusal(item, deployment, operation, epoch, combat, &field, hold)
    }).await.unwrap_or(false)
}

async fn refusal_present(world: &Arc<World>, reserved: &Reservation) -> bool {
    selected_refusal(world, reserved).await.is_some()
}

async fn adopt_epoch(world: &Arc<World>, reserved: &Reservation, next_epoch: i64) -> Result<(), CallError> {
    if next_epoch <= reserved.expected_epoch { return Err(unknown()); }
    let adopted = world.with(reserved.fact.source_location_id, {
        let reserved = reserved.clone();
        move |system| system.adopt_terminal_epoch(reserved.fact.item_id, reserved.fact.deployment_id, reserved.fact.operation_revision, reserved.expected_epoch, next_epoch, reserved.combat_token, &reserved.generation)
    }).await.unwrap_or(false);
    if !adopted { return Err(unknown()); }
    Ok(())
}

async fn release_attempt(world: &Arc<World>, reserved: &Reservation) {
    world.with(reserved.fact.source_location_id, {
        let reserved = reserved.clone();
        move |system| { system.release_pending_combat(reserved.fact.item_id, reserved.combat_token, reserved.capture.membership); }
    }).await;
}

fn reservation_at(reserved: &Reservation, epoch: i64, position_version: String) -> Reservation {
    let mut current = reserved.clone();
    current.expected_epoch = epoch;
    current.position_version = position_version;
    current
}

/// Own one accepted Scoop from its current claim through prepare and the shared outcome.
pub(crate) async fn run_candidate(db: &crate::db::Db, world: &Arc<World>, sde: &Arc<infinity_sde::Sde>, reserved: Reservation) -> Result<Outcome, CallError> {
    let claim = match current_claim(world, &reserved).await {
        Ok(value) => value,
        Err(error) => return retain(world, &reserved, Err(error)).await,
    };
    let mut current = reservation_at(&reserved, claim.epoch, reserved.position_version.clone());
    let classed = match classify_candidate(db, sde, &current).await {
        Ok(value) => value,
        Err(error) => return retain(world, &current, Err(error)).await,
    };
    let mut prior_error = None;
    let (attempt, position_version) = match classed {
        CandidateClass::Committed => return finish_committed(db, world, sde, current).await,
        CandidateClass::Aborted { revision, epoch } => {
            return complete_abort(world, &current, current.expected_epoch, revision, epoch, None).await;
        }
        CandidateClass::Prepared { epoch, position_version, fact } => {
            if epoch < current.expected_epoch { return retain(world, &current, Err(unknown())).await; }
            if epoch > current.expected_epoch {
                if let Err(error) = adopt_epoch(world, &current, epoch).await { return retain(world, &current, Err(error)).await; }
                current.expected_epoch = epoch;
            }
            (Attempt { fact, expected_epoch: epoch }, position_version)
        }
        CandidateClass::Fresh => match prepare_fresh(db, world, sde, &current).await {
            Ok(Disposition::Committed) => return finish_committed(db, world, sde, current).await,
            Ok(Disposition::Prepared { attempt, position_version }) => (attempt, position_version),
            Ok(_) => return retain(world, &current, Err(unknown())).await,
            Err(error) => match prove_candidate(db, sde, &current).await {
                Ok(Disposition::Committed) => return finish_committed(db, world, sde, current).await.map_err(|failure| prefer(Some(error), failure)),
                Ok(Disposition::Aborted { revision, epoch }) => {
                    return complete_abort(world, &current, current.expected_epoch, revision, epoch, None).await.map_err(|failure| prefer(Some(error), failure));
                }
                Ok(Disposition::RetryReady { expected_epoch }) if expected_epoch > current.expected_epoch => {
                    let candidate = reservation_at(&current, expected_epoch, current.position_version.clone());
                    let classed = match classify_candidate(db, sde, &candidate).await {
                        Ok(CandidateClass::Committed) => return finish_committed(db, world, sde, current).await.map_err(|failure| prefer(Some(error), failure)),
                        Ok(CandidateClass::Aborted { revision, epoch }) => {
                            return complete_abort(world, &current, current.expected_epoch, revision, epoch, None).await.map_err(|failure| prefer(Some(error), failure));
                        }
                        Ok(CandidateClass::Prepared { epoch, position_version, fact }) if epoch == expected_epoch =>
                            CandidateClass::Prepared { epoch, position_version, fact },
                        Ok(CandidateClass::Fresh) => CandidateClass::Fresh,
                        Ok(_) => return retain(world, &current, Err(error)).await,
                        Err(proof) => return retain(world, &current, Err(prefer(Some(error), proof))).await,
                    };
                    if let Err(adopt) = adopt_epoch(world, &current, expected_epoch).await {
                        return retain(world, &current, Err(prefer(Some(error), adopt))).await;
                    }
                    current.expected_epoch = expected_epoch;
                    match classed {
                        CandidateClass::Prepared { epoch, position_version, fact } => {
                            prior_error = Some(error);
                            (Attempt { fact, expected_epoch: epoch }, position_version)
                        }
                        CandidateClass::Fresh => match prepare_fresh(db, world, sde, &current).await {
                            Ok(Disposition::Committed) => return finish_committed(db, world, sde, current).await.map_err(|failure| prefer(Some(error), failure)),
                            Ok(Disposition::Prepared { attempt, position_version }) => {
                                prior_error = Some(error);
                                (attempt, position_version)
                            }
                            Ok(_) => return retain(world, &current, Err(error)).await,
                            Err(retry) => return retain(world, &current, Err(prefer(Some(error), retry))).await,
                        },
                        CandidateClass::Committed | CandidateClass::Aborted { .. } | CandidateClass::Unknown => return retain(world, &current, Err(error)).await,
                    }
                }
                Ok(_) => return retain(world, &current, Err(error)).await,
                Err(proof) => return retain(world, &current, Err(prefer(Some(error), proof))).await,
            },
        },
        CandidateClass::Unknown => return retain(world, &current, Err(unknown())).await,
    };
    if attempt.expected_epoch > current.expected_epoch {
        if let Err(error) = adopt_epoch(world, &current, attempt.expected_epoch).await { return retain(world, &current, Err(prefer(prior_error, error))).await; }
    }
    current.expected_epoch = attempt.expected_epoch;
    current.position_version = position_version;
    match run_prepared(db, world, sde, attempt, current).await {
        Ok(outcome) => Ok(outcome),
        Err(error) => Err(prefer(prior_error, error)),
    }
}

async fn prepare_fresh(db: &crate::db::Db, world: &Arc<World>, sde: &Arc<infinity_sde::Sde>, current: &Reservation) -> Result<Disposition, CallError> {
    if matches!(current.fact.terminal_kind.as_str(), "Expired" | "Destroyed") {
        let mut reserved = current.clone();
        if reserved.position_version.is_empty() {
            let versions = infinity_storage::dao::items::positions::versions(db, &[reserved.fact.item_id], reserved.fact.source_location_id).await.map_err(db_err)?;
            reserved.position_version = versions.get(&reserved.fact.item_id).filter(|token| !token.is_empty()).cloned().ok_or_else(unknown)?;
        }
        return prepare(db, world, sde, reserved, &Default::default()).await;
    }
    let ship_id = current.fact.destination_location_id.ok_or_else(unknown)?;
    let engaged = crate::services::combat::loaded::LoadedHolds::arm(world, &[(current.fact.source_location_id, ship_id)], refused()).await?;
    let _ship_guard = world.lock_ship(ship_id).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock(world, engaged, refused()).await?;
    holds.may_execute();
    let rows = holds.settlement();
    let prepared = prepare(db, world, sde, current.clone(), &rows).await;
    holds.unknown(db, world).await;
    prepared
}


async fn finish_committed(db: &crate::db::Db, world: &Arc<World>, sde: &Arc<infinity_sde::Sde>, current: Reservation) -> Result<Outcome, CallError> {
    if matches!(current.fact.terminal_kind.as_str(), "Expired" | "Destroyed") {
        if !finalize(db, world, sde, current.clone()).await {
            release_attempt(world, &current).await;
            return Err(unknown());
        }
        return Ok(Outcome::Committed);
    }
    let ship_id = match current.fact.destination_location_id {
        Some(value) => value,
        None => return retain(world, &current, Err(unknown())).await,
    };
    let engaged = match crate::services::combat::loaded::LoadedHolds::arm(world, &[(current.fact.source_location_id, ship_id)], refused()).await {
        Ok(value) => value,
        Err(error) => return retain(world, &current, Err(error)).await,
    };
    let _ship_guard = world.lock_ship(ship_id).await;
    let holds = match crate::services::combat::loaded::LoadedHolds::lock(world, engaged, refused()).await {
        Ok(value) => value,
        Err(error) => return retain(world, &current, Err(error)).await,
    };
    holds.commit(world, &[]).await;
    if !finalize(db, world, sde, current.clone()).await {
        release_attempt(world, &current).await;
        return Err(unknown());
    }
    Ok(Outcome::Committed)
}

fn prefer(original: Option<CallError>, resolution: CallError) -> CallError {
    let Some(original) = original else { return resolution };
    tracing::warn!(target: "infinity_server::services::ship::deployables::terminal::owner", error = ?resolution, "deployable terminal resolution failed beside the original error");
    original
}

async fn retain(world: &Arc<World>, current: &Reservation, error: Result<Outcome, CallError>) -> Result<Outcome, CallError> {
    release_attempt(world, current).await;
    error
}

/// Finish one positively proved abort as an exact same-claim handback. The row
/// epoch must be exactly the verified actor epoch plus one and the revision the
/// operation plus one; otherwise nothing is thawed.
async fn complete_abort(world: &Arc<World>, reserved: &Reservation, actor_epoch: i64, revision: i64, epoch: i64, refusal: Option<Refusal>) -> Result<Outcome, CallError> {
    let expected_revision = reserved.fact.operation_revision.checked_add(1);
    let expected_epoch = actor_epoch.checked_add(1);
    if expected_revision != Some(revision) || expected_epoch != Some(epoch) {
        tracing::warn!(target: "infinity_server::services::ship::deployables::terminal::owner", revision, epoch, actor_epoch, "deployable abort cut did not match the live claim");
        return retain(world, reserved, Err(refusal.map(|value| value.error()).unwrap_or_else(unknown))).await;
    }
    let thawed = world.with(reserved.fact.source_location_id, {
        let reserved = reserved.clone();
        move |system| system.thaw_terminal(
            reserved.fact.item_id, reserved.fact.deployment_id, reserved.fact.operation_revision,
            actor_epoch, epoch, revision, reserved.combat_token, &reserved.generation,
        )
    }).await.unwrap_or(false);
    if !thawed {
        tracing::warn!(target: "infinity_server::services::ship::deployables::terminal::owner", "deployable terminal thaw missed its reservation");
        return retain(world, reserved, Err(refusal.map(|value| value.error()).unwrap_or_else(unknown))).await;
    }
    Ok(Outcome::Aborted(refusal))
}

/// What a sticky-refusal abort attempt proved while the source gate is held.
enum AbortStep {
    /// The exact abort was recognized and the same claim handed back.
    Aborted(Outcome),
    /// A matching receipt wins; the caller releases the gate before finalizing.
    Committed,
    /// Unresolved: the caller releases the gate and retains the claim/job.
    Unresolved(CallError),
}

/// Resolve a sticky refusal: commit or recognize the exact abort, then hand the
/// same claim back. This never runs the business request again. The caller holds
/// the source checkpoint gate so this must not acquire a loaded hold.
async fn resolve_abort(db: &crate::db::Db, world: &Arc<World>, sde: &Arc<infinity_sde::Sde>, reserved: &Reservation, attempt: &Attempt, actor_epoch: i64, selected: Refusal) -> AbortStep {
    match abort_pending(db, sde, attempt).await {
        Ok(Disposition::Aborted { revision, epoch }) => match complete_abort(world, reserved, actor_epoch, revision, epoch, Some(selected)).await {
            Ok(outcome) => AbortStep::Aborted(outcome),
            Err(error) => AbortStep::Unresolved(error),
        },
        Ok(Disposition::Committed) => AbortStep::Committed,
        Ok(_) => AbortStep::Unresolved(selected.error()),
        Err(error) => match observe(db, sde, &attempt.fact, None).await {
            Ok(Observation::Aborted(cut)) => match complete_abort(world, reserved, actor_epoch, cut.revision, cut.epoch, Some(selected)).await {
                Ok(outcome) => AbortStep::Aborted(outcome),
                Err(failure) => AbortStep::Unresolved(failure),
            },
            Ok(Observation::Committed) => AbortStep::Committed,
            // Still prepared: at most one bounded retry of that exact clear.
            Ok(Observation::Prepared) => match abort_pending(db, sde, attempt).await {
                Ok(Disposition::Aborted { revision, epoch }) => match complete_abort(world, reserved, actor_epoch, revision, epoch, Some(selected)).await {
                    Ok(outcome) => AbortStep::Aborted(outcome),
                    Err(failure) => AbortStep::Unresolved(failure),
                },
                Ok(Disposition::Committed) => AbortStep::Committed,
                Ok(_) => AbortStep::Unresolved(prefer(Some(selected.error()), error)),
                Err(second) => AbortStep::Unresolved(prefer(Some(selected.error()), second)),
            },
            Ok(_) => AbortStep::Unresolved(prefer(Some(selected.error()), error)),
            Err(proof) => AbortStep::Unresolved(prefer(Some(selected.error()), proof)),
        },
    }
}

/// Resolve one refusal under the already-held source gate, then release the gate
/// before any committed finalization that acquires the loaded-hold gate.
async fn finish_abort(db: &crate::db::Db, world: &Arc<World>, sde: &Arc<infinity_sde::Sde>, reserved: &Reservation, attempt: &Attempt, claim_epoch: i64, gate: tokio::sync::OwnedMutexGuard<()>, selected: Refusal) -> Result<Outcome, CallError> {
    match resolve_abort(db, world, sde, reserved, attempt, claim_epoch, selected).await {
        AbortStep::Aborted(outcome) => { drop(gate); Ok(outcome) }
        AbortStep::Committed => { drop(gate); finish_committed(db, world, sde, reserved.clone()).await }
        AbortStep::Unresolved(error) => { drop(gate); retain(world, reserved, Err(error)).await }
    }
}

/// Resume a known sticky refusal under the source gate. Shared by the native
/// candidate and the durable job so neither can bypass it.
async fn resume_refusal_at(db: &crate::db::Db, world: &Arc<World>, sde: &Arc<infinity_sde::Sde>, reserved: &Reservation, attempt: &Attempt, claim_epoch: i64, selected: Refusal) -> Result<Outcome, CallError> {
    let gate = match world.lock_condition_snapshot(reserved.fact.source_location_id).await {
        Ok(gate) => gate,
        Err(error) => return retain(world, reserved, Err(prefer(Some(selected.error()), db_err(error)))).await,
    };
    finish_abort(db, world, sde, reserved, attempt, claim_epoch, gate, selected).await
}

/// Owner handback for a job that proved the exact abort cut on a live claim.
/// It reuses the same gated consumer as the native refusal path.
pub(in crate::services::ship::deployables) async fn handback_abort(world: &Arc<World>, reserved: &Reservation, cut: ClearedCut) -> Result<Outcome, CallError> {
    let gate = match world.lock_condition_snapshot(reserved.fact.source_location_id).await {
        Ok(gate) => gate,
        Err(_) => return retain(world, reserved, Err(unknown())).await,
    };
    let outcome = complete_abort(world, reserved, reserved.expected_epoch, cut.revision, cut.epoch, None).await;
    drop(gate);
    outcome
}

/// A claim that vanished before its refusal was recorded: recognize committed
/// or aborted history, else stay unresolved.
async fn settle_released(db: &crate::db::Db, world: &Arc<World>, sde: &Arc<infinity_sde::Sde>, reserved: &Reservation, attempt: &Attempt, selected: Refusal) -> Result<Outcome, CallError> {
    match observe(db, sde, &attempt.fact, None).await {
        Ok(Observation::Aborted(_)) => Ok(Outcome::Aborted(Some(selected))),
        Ok(Observation::Committed) => finish_committed(db, world, sde, reserved.clone()).await,
        Ok(_) => retain(world, reserved, Err(selected.error())).await,
        Err(error) => retain(world, reserved, Err(prefer(Some(selected.error()), error))).await,
    }
}

/// One prepared Scoop execution shared by the live candidate and the durable job.
/// An uncertain commit may fence and retry once. The second attempt does not call this function.
pub(in crate::services::ship::deployables) async fn run_prepared(db: &crate::db::Db, world: &Arc<World>, sde: &Arc<infinity_sde::Sde>, attempt: Attempt, reserved: Reservation) -> Result<Outcome, CallError> {
    // Sticky refusal lives on the shared prepared entry so the native call, the
    // retained callback and the durable job cannot resume T after the pilot returns.
    if let Some(selected) = selected_refusal(world, &reserved).await {
        return resume_refusal_at(db, world, sde, &reserved, &attempt, attempt.expected_epoch, selected).await;
    }
    match attempt_once(db, world, sde, &attempt, &reserved, reserved.expected_epoch).await {
        AttemptStep::Done(result) => result,
        AttemptStep::Fence { error } => {
            let classed = match classify_candidate(db, sde, &reserved).await {
                Ok(value) => value,
                Err(proof) => return retain(world, &reserved, Err(prefer(error, proof))).await,
            };
            let (epoch, position_version) = match classed {
                CandidateClass::Prepared { epoch, position_version, .. } => (epoch, position_version),
                CandidateClass::Committed => return finish_committed(db, world, sde, reserved).await.map_err(|failure| prefer(error, failure)),
                CandidateClass::Aborted { revision, epoch } => {
                    return complete_abort(world, &reserved, reserved.expected_epoch, revision, epoch, None).await.map_err(|failure| prefer(error, failure));
                }
                CandidateClass::Fresh | CandidateClass::Unknown => return retain(world, &reserved, Err(error.unwrap_or_else(unknown))).await,
            };
            if epoch != reserved.expected_epoch { return retain(world, &reserved, Err(error.unwrap_or_else(unknown))).await; }
            let advanced = match reconcile(db, sde, &attempt).await {
                Ok(Disposition::RetryReady { expected_epoch }) => expected_epoch,
                Ok(Disposition::Committed) => return finish_committed(db, world, sde, reserved).await.map_err(|failure| prefer(error, failure)),
                Ok(_) => return retain(world, &reserved, Err(error.unwrap_or_else(unknown))).await,
                Err(proof) => return retain(world, &reserved, Err(prefer(error, proof))).await,
            };
            if advanced <= epoch { return retain(world, &reserved, Err(error.unwrap_or_else(unknown))).await; }
            let mut retried = attempt;
            retried.expected_epoch = advanced;
            let mut settled = reserved.clone();
            settled.expected_epoch = advanced;
            settled.position_version = position_version;
            if let Err(adopt) = adopt_epoch(world, &reserved, advanced).await {
                return retain(world, &reserved, Err(prefer(error, adopt))).await;
            }
            match attempt_once(db, world, sde, &retried, &settled, advanced).await {
                AttemptStep::Done(result) => result.map_err(|retry| prefer(error, retry)),
                AttemptStep::Fence { error: retry } => {
                    retain(world, &settled, Err(prefer(error, retry.unwrap_or_else(unknown)))).await
                }
            }
        }
    }
}

enum AttemptStep { Done(Result<Outcome, CallError>), Fence { error: Option<CallError> } }

async fn attempt_once(db: &crate::db::Db, world: &Arc<World>, sde: &Arc<infinity_sde::Sde>, attempt: &Attempt, reserved: &Reservation, actor_epoch: i64) -> AttemptStep {
    if matches!(attempt.fact.terminal_kind.as_str(), "Expired" | "Destroyed") {
        let executed = db.transaction(|tx, outbox: &mut Outbox| {
            let (attempt, sde) = (attempt.clone(), sde.clone());
            Box::pin(async move { execute_in(tx, &sde, outbox, &attempt, ExecutionInput::Expiry { rows: &[] }).await })
        }, |value, outbox| async move { crate::db::outbox::dispatch_world(value, outbox, world) }).await;
        return match executed {
            Ok(Disposition::Committed) => {
                let mut settled = reserved.clone();
                settled.expected_epoch = attempt.expected_epoch;
                AttemptStep::Done(if finalize(db, world, sde, settled).await { Ok(Outcome::Committed) } else { retain(world, reserved, Err(unknown())).await })
            }
            Ok(Disposition::Unknown) | Err(_) => AttemptStep::Fence { error: executed.err() },
            Ok(_) => AttemptStep::Done(retain(world, reserved, Err(unknown())).await),
        };
    }
    let ship_id = match attempt.fact.destination_location_id { Some(value) => value, None => return AttemptStep::Done(retain(world, reserved, Err(unknown())).await) };
    let character = match attempt.fact.actor_character_id { Some(value) => value, None => return AttemptStep::Done(retain(world, reserved, Err(unknown())).await) };
    let current = match infinity_storage::dao::characters::ship::current(db, character).await.map_err(db_err) {
        Ok(Some(row)) => row,
        Ok(None) => return AttemptStep::Done(refuse_prepared(db, world, sde, attempt, reserved, actor_epoch, refused()).await),
        Err(error) => return AttemptStep::Done(retain(world, reserved, Err(error)).await),
    };
    if current.system != Some(attempt.fact.source_location_id) || current.ship != Some(ship_id) { return AttemptStep::Done(refuse_prepared(db, world, sde, attempt, reserved, actor_epoch, refused()).await); }
    let identity = Identity { char_id: character, ship_id: Some(ship_id), corp_id: current.corporation, station_id: current.station, system_id: current.system };
    let flag = match attempt.fact.destination_flag_id.and_then(|value| i32::try_from(value).ok()) { Some(value) => value, None => return AttemptStep::Done(retain(world, reserved, Err(unknown())).await) };
    let reachability = match Reachability::capture(&identity, db, world, Some(attempt.fact.source_location_id), &[crate::services::inventory::reachability::Endpoint { location: ship_id, flag }]).await {
        Ok(value) => value,
        Err(error) => return AttemptStep::Done(retain(world, reserved, Err(error)).await),
    };
    let engaged = match crate::services::combat::loaded::LoadedHolds::arm(world, &[(attempt.fact.source_location_id, ship_id)], refused()).await {
        Ok(value) => value,
        // An internal stopped refusal is unresolved, not a blanket abort.
        Err(error) => return AttemptStep::Done(refuse_or_retain(db, world, sde, attempt, reserved, actor_epoch, error).await),
    };
    let _ship_guard = world.lock_ship(ship_id).await;
    let mut holds = match crate::services::combat::loaded::LoadedHolds::lock(world, engaged, refused()).await {
        Ok(value) => value,
        Err(error) => return AttemptStep::Done(refuse_or_retain(db, world, sde, attempt, reserved, actor_epoch, error).await),
    };
    holds.may_execute();
    let rows = holds.settlement();
    let executed = db.transaction(|tx, outbox: &mut Outbox| {
        let (attempt, sde, reachability, rows) = (attempt.clone(), sde.clone(), reachability.clone(), rows.clone());
        Box::pin(async move { execute_in(tx, &sde, outbox, &attempt, ExecutionInput::Resident { identity: &identity, reachability: &reachability, rows: &rows }).await })
    }, |value, outbox| async move { crate::services::inventory::notifications::dispatch_pilot(value, outbox, world, character) }).await;
    match executed {
        Ok(Disposition::Committed) => {
            holds.commit(world, &[]).await;
            let mut settled = reserved.clone();
            settled.expected_epoch = attempt.expected_epoch;
            AttemptStep::Done(if finalize(db, world, sde, settled).await { Ok(Outcome::Committed) } else { retain(world, reserved, Err(unknown())).await })
        }
        Ok(Disposition::NotExecuted) => {
            holds.unknown(db, world).await;
            AttemptStep::Done(refuse_prepared(db, world, sde, attempt, reserved, actor_epoch, refused()).await)
        }
        Ok(Disposition::Aborted { revision, epoch }) => {
            holds.unknown(db, world).await;
            AttemptStep::Done(complete_abort(world, reserved, actor_epoch, revision, epoch, None).await)
        }
        Err(error @ CallError::User { .. }) => {
            holds.unknown(db, world).await;
            AttemptStep::Done(refuse_prepared(db, world, sde, attempt, reserved, actor_epoch, error).await)
        }
        Ok(Disposition::Unknown) | Err(_) => {
            holds.unknown(db, world).await;
            AttemptStep::Fence { error: executed.err() }
        }
        Ok(_) => {
            holds.unknown(db, world).await;
            AttemptStep::Done(retain(world, reserved, Err(unknown())).await)
        }
    }
}

/// A selected User refusal resolves the existing prepared operation; an
/// internal error stays unresolved and releases only the in-flight slot.
async fn refuse_or_retain(db: &crate::db::Db, world: &Arc<World>, sde: &Arc<infinity_sde::Sde>, attempt: &Attempt, reserved: &Reservation, actor_epoch: i64, error: CallError) -> Result<Outcome, CallError> {
    if Refusal::capture(&error).is_some() {
        refuse_prepared(db, world, sde, attempt, reserved, actor_epoch, error).await
    } else {
        retain(world, reserved, Err(error)).await
    }
}

async fn refuse_prepared(db: &crate::db::Db, world: &Arc<World>, sde: &Arc<infinity_sde::Sde>, attempt: &Attempt, reserved: &Reservation, actor_epoch: i64, refusal: CallError) -> Result<Outcome, CallError> {
    let Some(selected) = Refusal::capture(&refusal) else {
        return retain(world, reserved, Err(refusal)).await;
    };
    // Stick the refusal before the first abort transaction can run.
    if !mark_refusal(world, reserved, &selected).await {
        return settle_released(db, world, sde, reserved, attempt, selected).await;
    }
    let gate = match world.lock_condition_snapshot(reserved.fact.source_location_id).await {
        Ok(gate) => gate,
        Err(error) => return retain(world, reserved, Err(prefer(Some(refusal), db_err(error)))).await,
    };
    if !refusal_present(world, reserved).await {
        drop(gate);
        return settle_released(db, world, sde, reserved, attempt, selected).await;
    }
    finish_abort(db, world, sde, reserved, attempt, actor_epoch, gate, selected).await
}
