//! Applies typed damage and repairs to actor-owned fitted health. Nonlethal
//! observations follow the actor mutation; player loss facts and notifications
//! commit atomically through the ship loss service. Live health is checkpointed
//! by the system snapshot worker. Flat Breacher boarding damage enters
//! through `apply_flat_damage_in_actor`.
//! `apply_damage_in_actor` is the shared in-actor entry; `apply_damage_guarded`
//! wraps it with an admission guard for callers outside the actor.
//! `area::apply_area_damage_in_actor` is the shared in-actor batch for one sampled
//! victim set; wrappers outside the actor run their admission guard first.
//! Incoming remote repair always evaluates the target's resident repair
//! impedance once, including sources without a dogma resistance selector.
//! Local and passive repair do not consume that incoming remote penalty.
use infinity_core::time::{filetime_now};
use super::*;
use crate::services::effects::online::OnlineChanged;
use crate::services::ship::loss::{destroy_ship_in_transaction, facts, medical, prepare_player_loss, publish_loss, LossInput};

pub(crate) mod area;
pub(super) mod recovery;
pub(super) mod reconciliation;
mod deployables;

#[derive(Clone, Debug, Default)]
pub(crate) struct DamageSource {
    pub attacker_id: Option<i64>,
    pub attacker_ball_id: Option<i64>,
    pub source_ship_id: Option<i64>,
    pub source_ship_type: Option<i32>,
    pub weapon_type_id: Option<i32>,
    pub facts: Option<crate::space::combat_facts::CombatSource>,
    pub force_origin: Option<infinity_service::facts::FactOrigin>,
    pub illegal: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct DamageOutcome {
    pub dealt: f64,
    pub lethal: bool,
}
pub(crate) fn fact_refusal(system: i64, refusal: crate::space::combat_facts::Refusal) -> Option<CallError> {
    use crate::space::combat_facts::Refusal;
    match refusal {
        Refusal::Full => Some(super::capacity::refusal(system)),
        Refusal::Replay | Refusal::Busy => None,
        Refusal::SafetyDenied => Some(infinity_service::call::notify_error(infinity_core::messages::crimewatch::SAFETY_PREVENTS_ACTION)),
        Refusal::SafetyUnavailable => Some(infinity_service::call::notify_error(infinity_core::messages::crimewatch::SAFETY_UNAVAILABLE)),
        Refusal::Invalid | Refusal::Overflow =>
            Some(CallError::Internal(anyhow::anyhow!("combat fact refusal: {refusal:?}"))),
    }
}




/// Shared in-actor damage entry: validates the typed raw values and sampled
/// target position, applies the damage and completes the outcome in one actor
/// turn. Early refusals finish the source attempt here; once `s.apply_damage`
/// is reached it finishes the attempt on every return, so this helper never
/// finishes twice. A returned loss receipt belongs to the caller's worker and
/// must be awaited outside the actor.
pub(crate) fn apply_damage_in_actor(
    s: &mut crate::space::System, db: &Db, system: i64, target: i64,
    raw: [f64; 4], source: DamageSource, force_loss: bool,
) -> Result<Option<(DamageOutcome, Option<tokio::sync::oneshot::Receiver<Result<(), CallError>>>)>, CallError> {
    if raw.iter().any(|v| !v.is_finite() || *v < 0.0) {
        if let Some(facts) = source.facts { s.finish_combat_attempt(&facts); }
        return Err(CallError::Internal(anyhow::anyhow!("invalid typed damage")));
    }
    if s.sample_position(target).is_some_and(|pos| !pos.iter().all(|v| v.is_finite())) {
        if let Some(facts) = source.facts { s.finish_combat_attempt(&facts); }
        return Err(CallError::Internal(anyhow::anyhow!("non-finite combat target position")));
    }
    let result = s.apply_damage(target, raw, source, force_loss);
    complete_in_actor(s, db, system, target, result)
}

/// Flat (resistance-free) sibling of `apply_damage_in_actor` for Breacher pod
/// ticks; same validation, admission and completion.
pub(crate) fn apply_flat_damage_in_actor(
    s: &mut crate::space::System, db: &Db, system: i64, target: i64,
    amount: f64, source: DamageSource,
) -> Result<Option<(DamageOutcome, Option<tokio::sync::oneshot::Receiver<Result<(), CallError>>>)>, CallError> {
    if !amount.is_finite() || amount < 0.0 {
        if let Some(facts) = source.facts { s.finish_combat_attempt(&facts); }
        return Err(CallError::Internal(anyhow::anyhow!("invalid flat damage")));
    }
    if s.sample_position(target).is_some_and(|pos| !pos.iter().all(|v| v.is_finite())) {
        if let Some(facts) = source.facts { s.finish_combat_attempt(&facts); }
        return Err(CallError::Internal(anyhow::anyhow!("non-finite combat target position")));
    }
    let result = s.apply_flat_damage(target, amount, source);
    complete_in_actor(s, db, system, target, result)
}

/// Shared completion of the two in-actor damage entries: `apply_damage` and
/// `apply_flat_damage` finish the source attempt on every return, so the
/// refusal mapping and outcome completion here never finish twice. A returned
/// loss receipt belongs to the caller's worker and must be awaited outside
/// the actor.
fn complete_in_actor(
    s: &mut crate::space::System, db: &Db, system: i64, target: i64,
    result: Result<Option<crate::space::combat::ActorDamageOutcome>, crate::space::combat_facts::Refusal>,
) -> Result<Option<(DamageOutcome, Option<tokio::sync::oneshot::Receiver<Result<(), CallError>>>)>, CallError> {
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(refusal) => return match fact_refusal(system, refusal) {
            Some(error) => Err(error),
            None => Ok(None),
        },
    };
    let Some(outcome) = outcome else {
        if s.ball(target).is_some() && s.combat_membership_generation(target).is_none() {
            return Err(CallError::Internal(anyhow::anyhow!("combat target condition unavailable")));
        }
        return Ok(None);
    };
    complete_damage_outcome(s, db, system, target, outcome).map(Some)
}

/// Guarded entry for callers outside the actor: the guard runs first inside
/// the actor turn, then `apply_damage_in_actor` performs validation, damage
/// and completion. The guard only admits; a committed hit is not reverted by
/// later state changes.
pub(crate) async fn apply_damage_guarded(
    db: &Db, world: &World, system: i64, target: i64, raw: [f64; 4],
    source: DamageSource, force_loss: bool,
    guard: impl FnOnce(&crate::space::System) -> bool + Send + 'static,
) -> Result<Option<DamageOutcome>, CallError> {
    let db = db.clone();
    let result = world.with(system, move |s| {
        if !guard(s) {
            if let Some(facts) = source.facts { s.finish_combat_attempt(&facts); }
            return Ok(None);
        }
        apply_damage_in_actor(s, &db, system, target, raw, source, force_loss)
    }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("combat actor unavailable")))??;
    let Some((outcome, receipt)) = result else { return Ok(None) };
    if let Some(receipt) = receipt {
        receipt.await.map_err(|_| CallError::Internal(anyhow::anyhow!("combat loss worker stopped")))??;
    }
    Ok(Some(outcome))
}
pub(crate) fn complete_damage_outcome(
    s: &mut crate::space::System, db: &Db, system: i64, target: i64,
    outcome: crate::space::combat::ActorDamageOutcome,
) -> Result<(DamageOutcome, Option<tokio::sync::oneshot::Receiver<Result<(), CallError>>>), CallError> {
        let result = DamageOutcome { dealt: outcome.dealt, lethal: outcome.lethal };
        if outcome.dealt > 0.0 && outcome.source.force_origin.is_none() {
            let reason = if outcome.source.facts.is_some_and(|facts| facts.source_is_npc) || s.is_npc(target) {
                crate::space::safe_logoff::Reason::Pve
            } else { crate::space::safe_logoff::Reason::Aggression };
            s.abort_safe_logoff(target, reason);
            if let Some(attacker) = outcome.source.attacker_ball_id {
                s.abort_safe_logoff(attacker, reason);
            }
            if let Some(ship) = outcome.source.attacker_id.and_then(|character| s.pilot_ball(character).map(|ball| ball.id)) {
                s.abort_safe_logoff(ship, reason);
            }
        }
        if outcome.dealt > 0.0 && !outcome.lethal {
            s.skyhook_hit(target, outcome.old, outcome.new, s.combat_observed_time(), &outcome.source);
            s.mercenary_den_hit(target, outcome.new, s.combat_observed_time(), &outcome.source);
        }
        if let Some(batch) = outcome.member_loss.clone() {
            let Some(world) = s.combat_world() else {
                crate::space::combat::squadron::rollback_member_loss(s, target, batch.token, batch.generation);
                return Err(CallError::Internal(anyhow::anyhow!("combat world unavailable")));
            };
            let (tx, rx) = tokio::sync::oneshot::channel();
            let db = db.clone();
            let (token, generation) = (batch.token, batch.generation);
            if !s.try_defer(async move {
                let _ = tx.send(super::fighter_loss::settle(db, world, system, batch).await);
            }) {
                crate::space::combat::squadron::rollback_member_loss(s, target, token, generation);
                return Err(CallError::Internal(anyhow::anyhow!("combat worker unavailable")));
            }
            if outcome.dealt > 0.0 {
                if let Some(attacker) = outcome.source.attacker_id {
                    if s.is_npc(target) || s.drone(target).is_some() { s.add_aggressor(target, attacker); }
                }
                npc_combat_contact(s, &outcome.source, s.is_npc(target), s.ball(target).and_then(|ball| ball.char_id));
            }
            return Ok((result, Some(rx)));
        }
        if let Some(snapshot) = outcome.first_lethal {
            let Some(world) = s.combat_world() else {
                s.restore_known_rollback(target, snapshot.token, snapshot.generation);
                return Err(CallError::Internal(anyhow::anyhow!("combat world unavailable")));
            };
            let (tx, rx) = tokio::sync::oneshot::channel();
            let plan = snapshot.clone();
            let npc = snapshot.is_npc;
            let deployable = s.deployable(target).is_some();
            let skyhook = s.skyhook_parent(target) == Some(target);
            let mercenary_den = s.mercenary_den(target).is_some();
            let db = db.clone();
            let new = outcome.new;
            if !s.try_defer(async move {
                let result = if skyhook {
                    crate::services::skyhooks::combat::settle_loss(db, world, system, plan).await
                } else if mercenary_den {
                    crate::services::mercenary_dens::combat::settle_loss(db, world, system, plan).await
                } else if deployable {
                    deployables::settle_deployable_loss(db, world, system, plan).await
                } else if npc {
                    super::groups_health::settle_npc_loss(db, world, system, plan, new).await
                } else {
                    crate::runtime_watchdog::watch("player-loss", "settle_loss", settle_loss(db, world, system, plan, new)).await
                };
                let _ = tx.send(result);
            }) {
                s.restore_known_rollback(target, snapshot.token, snapshot.generation);
                return Err(CallError::Internal(anyhow::anyhow!("combat worker unavailable")));
            }
            if outcome.dealt > 0.0 {
                if let (Some(char_id), Some(attacker_ball_id)) = (snapshot.identity, outcome.source.attacker_ball_id) {
                    crate::progress::publish_live(s.progress_registry(), &crate::lua::events::GameEvent::Damaged { char_id, ship_id: target, attacker_ball_id, system_id: system });
                }
                npc_combat_contact(s, &outcome.source, snapshot.is_npc, snapshot.identity);
            }
            return Ok((result, Some(rx)));
        }
        if outcome.dealt > 0.0 {
            if let Some(attacker) = outcome.source.attacker_id {
                if s.is_npc(target) || s.drone(target).is_some() { s.add_aggressor(target, attacker); }
            }
            if let Some((max, _)) = s.combat_health_scalars(target) {
                let health = [0, 1, 2].map(|i| if max[i] > 0.0 { (outcome.new[i] / max[i]).clamp(0.0, 1.0) } else { 0.0 });
                s.set_health(target, health);
                if let Some(char_id) = s.ball(target).and_then(|ball| ball.char_id) {
                    let changes = health_changes(char_id, target,
                        [outcome.new[0], max[1] - outcome.new[1], max[2] - outcome.new[2]],
                        [outcome.old[0], max[1] - outcome.old[1], max[2] - outcome.old[2]]);
                    s.notify_pilot(char_id, "OnModuleAttributeChanges", vec![Value::List(changes)]);
                    if let Some(attacker_ball_id) = outcome.source.attacker_ball_id {
                        crate::progress::publish_live(s.progress_registry(), &crate::lua::events::GameEvent::Damaged { char_id, ship_id: target, attacker_ball_id, system_id: system });
                    }
                }
            }
            npc_combat_contact(s, &outcome.source, s.is_npc(target), s.ball(target).and_then(|ball| ball.char_id));
        }
        Ok((result, None))
}

/// Report an accepted real hit to the pilot's crimewatch NPC timer
/// (`timers::npc_contact` does the mutation and pilot notice inside this
/// actor turn). The victim's character is contacted when an explicitly NPC
/// source dealt damage to a player; the attacking pilot is contacted when
/// damage landed on an explicit NPC target, preferring the facts' actual
/// actor so player drones keep their owner's attribution. Forced-loss
/// origins, refused and zero damage never count, and without the explicit
/// NPC source flag no NPC is guessed.
fn npc_combat_contact(s: &crate::space::System, source: &DamageSource, target_is_npc: bool, victim: Option<i64>) {
    if source.force_origin.is_some() { return; }
    let facts = source.facts;
    let source_is_npc = facts.is_some_and(|f| f.source_is_npc);
    if !source_is_npc && !target_is_npc { return; }
    let at = filetime_now();
    if source_is_npc {
        if let Some(character) = victim {
            crate::services::crimewatch::timers::npc_contact(s, character, at);
        }
    }
    // Only a non-NPC source can make contact on an NPC target: an explicitly
    // NPC source fighting an NPC must never mint a phantom player timer off
    // the legacy attacker attribution.
    if target_is_npc && !source_is_npc {
        if let Some(character) = facts.and_then(|f| f.actual_actor_character).or(source.attacker_id) {
            crate::services::crimewatch::timers::npc_contact(s, character, at);
        }
    }
}

async fn settle_loss(
    db: Db, world: Arc<World>, system: i64, snapshot: Arc<crate::space::combat::FirstLethalSnapshot>, new: [f64; 3],
) -> Result<(), CallError> {
    let identity = facts::loss_identity(system, &snapshot);
    let sde = world.sde().clone();
    // Only a real piloted capsule-group hull captures the owner's online fences,
    // and only before any gate; ordinary and unpiloted losses keep the source
    // system gate alone.
    let piloted_capsule = identity.is_some() && snapshot.kind.is_some_and(|kind| medical::is_capsule(&sde, kind));
    let lost_ship = snapshot.item_id;
    let abyssal = world.with(system, move |s| crate::services::abyssal::death::loss_key(s, lost_ship)).await.flatten();
    let fences = if piloted_capsule || abyssal.is_some() {
        Some(crate::services::effects::online::capture_online_fences(&world, &[identity.unwrap().char_id]).await)
    } else { None };
    let ships: Vec<_> = snapshot.recloner.as_ref().into_iter().flat_map(|at| at.candidates.iter())
        .map(|candidate| (system, candidate.carrier)).collect();
    #[cfg(all(test, feature = "tests-social"))]
    crate::services::projects::tests::after_lethal_capture(snapshot.item_id).await;
    let armed = match super::loaded::LoadedHolds::arm(&world, &ships,
        infinity_service::call::notify_error(infinity_core::messages::fitting::CHARGES_SETTLING)).await {
        Ok(armed) => armed,
        Err(error) => { release_loss(&world, system, &snapshot).await; return Err(error); }
    };
    let _market = infinity_economy::market::lock().await;
    let mut hulls: Vec<_> = ships.iter().map(|(_, ship)| *ship).collect();
    hulls.push(snapshot.item_id);
    if let Some(fences) = &fences { hulls.extend(fences.ships().iter().map(|(_, ship)| *ship)); }
    let _ship_guards = world.lock_ships(&hulls).await;
    let mut systems: Vec<_> = fences.as_ref().into_iter().flat_map(|fences| fences.systems()).collect();
    systems.push(system);
    let mut cargo_holds = match super::loaded::LoadedHolds::lock_systems(&world, armed, &systems,
        infinity_service::call::notify_error(infinity_core::messages::fitting::CHARGES_SETTLING)).await {
        Ok(holds) => holds,
        Err(error) => { release_loss(&world, system, &snapshot).await; return Err(error); }
    };
    let carrier_settlement = cargo_holds.settlement();
    let (ship, token, generation) = (snapshot.item_id, snapshot.token, snapshot.generation);
    let piloted = identity.is_some();
    let result = world.with(system, move |s| {
        if let Some(context) = s.player_loss_context(ship, token, generation) { return Ok(context); }
        let checkpoint = if piloted {
            crate::space::snapshot::capture_fact_checkpoint(s)
                .map_err(|error| CallError::Internal(anyhow::anyhow!("loss checkpoint refused: {error:?}")))?
        } else { None };
        let context = Arc::new(crate::services::ship::loss::facts::PlayerLossContext::new(checkpoint, new));
        if !s.install_player_loss_context(ship, token, generation, context.clone()) {
            return Err(CallError::Internal(anyhow::anyhow!("loss context fence changed")));
        }
        Ok(context)
    }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("loss actor unavailable"))).and_then(|result| result);
    let pending = match result {
        Ok(context) => context,
        Err(error) => { release_loss(&world, system, &snapshot).await; return Err(error); }
    };
    *infinity_core::poison::lock_or_exit(pending.rights.lock()) = Some(snapshot.loot_rights);
    if !snapshot.is_drone {
        if let Err(error) = pending.prepare_policy() {
            release_loss(&world, system, &snapshot).await;
            return Err(error);
        }
    }
    let recloner = if let (Some(pilot), Some(mut at)) = (identity.as_ref(), snapshot.recloner.clone()) {
        let character = pilot.char_id;
        match world.with(system, move |s| {
            s.revalidate_recloner_candidates(character, &mut at);
            at
        }).await {
            Some(at) => Some(at),
            None => {
                release_loss(&world, system, &snapshot).await;
                return Err(CallError::Internal(anyhow::anyhow!("loss actor unavailable")));
            }
        }
    } else { None };
    if let (Some(identity), Some(at)) = (identity.as_ref(), recloner.as_ref()) {
        let endpoints: Vec<_> = at.candidates.iter().flat_map(|candidate| at.fuel_hold_order.iter().map(move |&flag|
            crate::services::inventory::reachability::Endpoint { location: candidate.carrier, flag })).collect();
        let audience = match crate::services::inventory::notifications::Audience::capture(identity, &db, &world, Some(system), &endpoints).await {
            Ok(audience) => audience,
            Err(error) => { release_loss(&world, system, &snapshot).await; return Err(error); }
        };
        *infinity_core::poison::lock_or_exit(pending.recloner_audience.lock()) = Some(audience);
    }
    let input = Arc::new(LossInput {
        position: snapshot.position, source: snapshot.source.clone(), lethal_at: snapshot.lethal_at,
        contributions: snapshot.contributions.clone(),
        victim: snapshot.victim, context: snapshot.victim_context, conflict: snapshot.conflict,
        recloner,
        pending: pending.clone(),
    });
    let positive_lethal = !snapshot.is_npc && !snapshot.is_drone && snapshot.pending_damage.as_ref()
        .is_some_and(|damage| Some(damage.source) == snapshot.source.facts && damage.target == snapshot.victim);
    if let Err(error) = pending.prepare_killmarks(&input, &sde, positive_lethal) {
        release_loss(&world, system, &snapshot).await;
        return Err(error);
    }
    // The victim's freshest unheld loaded absolute, captured under the market
    // guard and system gates, rides the same transaction as the loss and
    // settles after its locks; a dying ship takes no business hold.
    let (loaded, modules, cargo) = world.with(system, move |s| (s.capture_dirty_loaded(&[ship]), s.capture_module_conditions(&[ship]), s.capture_cargo(&[ship], false))).await.unwrap_or_default();
    let window = infinity_config::game().crimewatch.killmail_attacker_window_secs.saturating_mul(infinity_core::consts::FILETIME_SECOND);
    let cutoff = snapshot.lethal_at.saturating_sub(window);
    let mut characters: Vec<i64> = snapshot.contributions.iter().filter(|entry| entry.illegal && entry.last_damage_at >= cutoff).map(|entry| entry.attacker_id).collect();
    characters.sort_unstable();
    characters.dedup();
    let mut security_owners = Vec::new();
    for character in characters {
        security_owners.push(crate::services::crimewatch::law::SecurityOwner::acquire(character).await?);
    }
    let writers: Vec<_> = security_owners.iter().map(|owner| owner.writer()).collect();
    let security_owners = std::sync::Arc::new(std::sync::Mutex::new(security_owners));
    // The dispatch closure resolves the owners it was handed; the proof below
    // still drains whatever the dispatch left behind.
    let dispatch_owners = std::sync::Arc::clone(&security_owners);
    cargo_holds.may_execute();
    let result = db.transaction(
        |tx, outbox: &mut Outbox<OnlineChanged>| {
            let identity = identity;
            let snapshot = Arc::clone(&snapshot);
            let sde = Arc::clone(&sde);
            let input = Arc::clone(&input);
            let fences = fences.clone();
            let loaded = loaded.clone();
            let modules = modules.clone();
            let cargo = cargo.clone();
            let carrier_settlement = carrier_settlement.clone();
            let writers = writers.clone();
            Box::pin(async move {
                if !snapshot.is_drone {
                    let xid = infinity_storage::dao::transaction_attempt::current_in(tx).await.map_err(db_err)?;
                    let mut ordinal = infinity_core::poison::lock_or_exit(input.pending.attempt_ordinal.lock());
                    *ordinal = ordinal.checked_add(1).ok_or_else(|| CallError::Internal(anyhow::anyhow!("loss attempt ordinal exhausted")))?;
                    drop(ordinal);
                    *infinity_core::poison::lock_or_exit(input.pending.attempt.lock()) = Some(xid);
                }
                if let Some(identity) = identity.as_ref() {
                    // The shared preparation captures carried clones before
                    // character locks, then takes the complete item union and
                    // freezes the original physical source before any HP/fact
                    // checkpoint or loaded write. A victim that is already lost
                    // or no longer current is the existing no-loss outcome and
                    // leaves those writes untouched.
                    let Some(prepared) = prepare_player_loss(tx, &sde, identity, &input, fences.as_ref(), &carrier_settlement, outbox, abyssal).await? else {
                        return Ok((false, None, crate::space::combat::squadron::CommittedCheckpoint::default(), Vec::new()));
                    };
                    crate::services::effects::heat::damage::checkpoint(tx, &modules).await?;
                    crate::space::combat::cargo::settle(tx, &cargo).await?;
                    let committed = if let Some(frame) = input.pending.checkpoint.as_ref() {
                        frame.is_committed(tx).await.map_err(db_err)?
                    } else { false };
                    let written = if committed {
                        if let Some(frame) = input.pending.checkpoint.as_ref() {
                            frame.append(outbox);
                            frame.verified_checkpoint(tx).await.map_err(db_err)?
                        } else { Default::default() }
                    } else {
                        let condition = crate::space::combat::ActorConditionSnapshot {
                            item_id: snapshot.item_id, generation: snapshot.generation,
                            revision: snapshot.before_revision, saved_revision: snapshot.before_revision.wrapping_add(1),
                            sampled_at: snapshot.lethal_at,
                            health: crate::space::combat::Health::Single(snapshot.condition.clone()),
                            contributions: snapshot.undo_contributions.clone(),
                            loaded: loaded.clone(),
                            modules: Vec::new(),
                            cargo: Vec::new(),
                            cargo_view: Vec::new(),
                        };
                        super::checkpoint_conditions_in(tx, outbox, system, &[condition], input.pending.checkpoint.as_deref()).await?
                    };
                    let (loss, shifted) = destroy_ship_in_transaction(tx, outbox, identity, &sde, &input, prepared, fences.as_ref(), &loaded, &writers).await?;
                    if loss.is_some() {
                        if let Some(damage) = &snapshot.pending_damage { damage.append(outbox); }
                        let old = snapshot.condition.now;
                        let max = snapshot.condition.stats.max;
                        let changes = health_changes(identity.char_id, snapshot.item_id,
                            [new[0], max[1] - new[1], max[2] - new[2]],
                            [old[0], max[1] - old[1], max[2] - old[2]]);
                        outbox.notify_pilot(identity.char_id, "OnModuleAttributeChanges", vec![Value::List(changes)]);
                    }
                    Ok((loss.is_some(), loss, written, shifted))
                } else {
                    Ok((super::unpiloted::destroy_in(tx, outbox, &sde, system, &snapshot, &input.pending, &loaded).await?, None, Default::default(), Vec::new()))
                }
            })
        },
        |(committed, loss, written, shifted), outbox| {
            let (db, world, sde, snapshot, identity, piloted_capsule) = (&db, &world, &sde, &snapshot, &identity, piloted_capsule);
            let security_owners = dispatch_owners;
            async move {
            let security_pending: Vec<_> = infinity_core::poison::lock_or_exit(security_owners.lock()).drain(..).collect();
            let mut security_pending = security_pending;
            for (character, value) in &shifted {
                if let Some(index) = security_pending.iter().position(|owner| owner.writer().character() == *character) {
                    security_pending.swap_remove(index).publish(*value);
                }
            }
            for owner in security_pending { owner.prove(db).await.ok(); }
            if committed {
            if !snapshot.is_drone {
                if let Err(error) = world.converge_loss_debris(snapshot.item_id).await {
                    tracing::warn!(target: "infinity_server::services::combat::damage", ship = snapshot.item_id, %error, "loss debris projection failed");
                }
            }
            let receipt = { infinity_core::poison::lock_or_exit(pending.prepared.lock()).as_ref().map(|prepared| prepared.killmark.clone()) };
            if let Some(receipt) = receipt {
                if let Err(error) = crate::services::ship::killmarks::refresh(&db, &world, &receipt).await {
                    tracing::warn!(target: "infinity_server::services::combat::damage", "committed killmark appearance refresh failed: {error:?}");
                }
            }
            if let Some(frame) = pending.checkpoint.as_ref() {
                let frame = frame.clone();
                world.with(system, move |s| frame.acknowledge(s, &written)).await;
            }
            let mut stale_body = None;
            if let (Some(identity), Some(loss)) = (identity.as_ref(), loss) {
                let publication = publish_loss(identity, &db, &world, &sde, loss.clone(),
                    snapshot.token, snapshot.generation, snapshot.expected_online_session.clone()).await;
                let published = matches!(&publication, Ok(true));
                if published {
                    forget_target(&world, snapshot.item_id);
                    reset_pilot(&world, identity.char_id, Some((system, snapshot.item_id)));
                    let mut args = vec![Value::Int(snapshot.item_id), Value::Float(loss.position[0]), Value::Float(loss.position[1]), Value::Float(loss.position[2]), Value::Int(loss.replacement_ship)];
                    if let Some((a, b, c, d)) = loss.home_projection() { args.extend([Value::Int(a), Value::Int(b), Value::Int(c), Value::Int(d)]); }
                    else if matches!(loss.destination, crate::services::ship::loss::LossDestination::Fleet(_)) { args.push(Value::Bool(true)); }
                    world.notify_pilot(identity.char_id, "__ship_destroyed", args);
                } else if matches!(&publication, Ok(false)) {
                    if let Err(error) = retire_loss(&world, system, &snapshot).await {
                        tracing::warn!(target: "infinity_server::services::combat::damage", "committed loss retirement failed: {error:?}");
                        release_loss(&world, system, &snapshot).await;
                    }
                }
                if !published && (piloted_capsule || abyssal.is_some()) {
                    // A stale session CAS must not deliver the old body's refresh
                    // to the substitute connection; other recipients, durable
                    // events and generation-guarded online operations still run.
                    stale_body = Some(identity.char_id);
                }
            } else {
                if let Err(error) = retire_loss(&world, system, &snapshot).await {
                    tracing::warn!(target: "infinity_server::services::combat::damage", "committed loss retirement failed: {error:?}");
                    release_loss(&world, system, &snapshot).await;
                }
            }
            crate::scheduler::wake();
            let dispatched = crate::services::effects::online::dispatch_entries((), outbox, &world, |notification| {
                if matches!(&notification, crate::db::outbox::Notification::Pilot { char_id, .. } if Some(*char_id) == stale_body) {
                    return Ok(());
                }
                notification.dispatch(world, None)
            });
            if let Some(identity) = identity.as_ref() {
                if world.with(system, { let ship = snapshot.item_id; let token = snapshot.token; let generation = snapshot.generation;
                    move |s| s.combat_phase(ship) == Some(crate::space::combat::CombatPhase::Dying { token })
                        && s.combat_membership_generation(ship) == Some(generation) }).await.unwrap_or(false) {
                    tracing::warn!(target: "infinity_server::services::combat::damage", character = identity.char_id, "committed combat loss awaits reconciliation");
                    release_loss(&world, system, &snapshot).await;
                }
            }
            dispatched
            } else {
                let result = reconciliation::reconcile_locked(&db, &world, system, &snapshot).await;
                if result.is_err() { release_loss(&world, system, &snapshot).await; }
                result
            }
            }
        },
    ).await;
    // A failed loss leaves its captured rows unproven: invalidate the exact
    // captured keys, then one fresh reseed under the gates still held above.
    if result.is_err() {
        let pending: Vec<_> = infinity_core::poison::lock_or_exit(security_owners.lock()).drain(..).collect();
        for owner in pending { owner.prove(&db).await.ok(); }
        let keys: Vec<_> = loaded.iter().map(|write| infinity_storage::dao::items::charges::LoadedSlotKey { ship: write.ship, module: write.module, flag: write.flag }).collect();
        if !keys.is_empty() {
            let invalidate = keys.clone();
            world.with(system, move |s| s.invalidate_held_loaded(&invalidate)).await;
            let _ = super::loaded::reseed_held(&db, &world, system, &keys).await;
        }
    }
    let result = match result {
        Ok(()) => Ok(()),
        Err(error) => {
            if let Err(reconcile_error) = reconciliation::reconcile_locked(&db, &world, system, &snapshot).await {
                tracing::warn!(target: "infinity_server::services::combat::damage", "combat loss reconciliation failed: {reconcile_error:?}");
                release_loss(&world, system, &snapshot).await;
            }
            Err(error)
        }
    };
    let result = cargo_holds.finish(&db, &world, result, &[]).await;
    drop(_ship_guards);
    drop(_market);
    if let Some(key) = abyssal {
        crate::services::abyssal::evacuation::finish_if_terminal(&db, &world, key.run_id).await?;
    }
    result
}

async fn release_loss(world: &World, system: i64, snapshot: &crate::space::combat::FirstLethalSnapshot) {
    let (ship, token, generation) = (snapshot.item_id, snapshot.token, snapshot.generation);
    world.with(system, move |s| { s.release_pending_combat(ship, token, generation); }).await;
}

async fn retire_loss(world: &World, system: i64, snapshot: &crate::space::combat::FirstLethalSnapshot) -> Result<(), CallError> {
    let (ship, token, generation) = (snapshot.item_id, snapshot.token, snapshot.generation);
    crate::services::fighters::prepare::retire_controller(world.db(), world, system, ship, token, generation).await?;
    let removed = world.with(system, move |s| {
        if s.combat_phase(ship) != Some(crate::space::combat::CombatPhase::Dying { token })
            || s.combat_membership_generation(ship) != Some(generation) { return false; }
        s.destroy_ball(ship);
        s.finalize_dying(ship, token, generation);
        true
    }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("combat actor unavailable during retirement")))?;
    if removed { forget_target(world, ship); }
    Ok(())
}


pub(crate) async fn reconcile_pending_loss(
    db: Db, world: Arc<World>, system: i64, ship: i64,
    snapshot: Arc<crate::space::combat::FirstLethalSnapshot>,
) {
    if world.with(system,move |s|s.mercenary_den(ship).is_some()).await.unwrap_or(false) {
        if let Err(error)=crate::services::mercenary_dens::combat::settle_loss(db,world.clone(),system,snapshot.clone()).await {
            tracing::warn!(ship,?error,"pending mercenary den loss failed");
            release_loss(&world,system,&snapshot).await;
        }
        return;
    }
    if world.with(system,move |s|s.skyhook_parent(ship)==Some(ship)).await.unwrap_or(false) {
        if let Err(error)=crate::services::skyhooks::combat::settle_loss(db,world.clone(),system,snapshot.clone()).await {
            tracing::warn!(ship,?error,"pending skyhook loss failed");
            release_loss(&world,system,&snapshot).await;
        }
        return;
    }
    let deployable = world.with(system, {
        let item = ship;
        move |actor| actor.deployable(item).is_some()
    }).await.unwrap_or(false);
    if deployable {
        if let Err(error) = deployables::settle_deployable_loss(db, world.clone(), system, snapshot.clone()).await {
            tracing::warn!(target: "infinity_server::services::combat::damage", ship, "pending deployable destruction failed: {error:?}");
            release_loss(&world, system, &snapshot).await;
        }
        return;
    }
    if snapshot.is_npc {
        if let Err(error) = super::groups_health::settle_npc_loss(db, world.clone(), system, snapshot.clone(), [0.0; 3]).await {
            tracing::warn!(target: "infinity_server::services::combat::damage", ship, "pending NPC loss reconciliation failed: {error:?}");
            release_loss(&world, system, &snapshot).await;
        }
        return;
    }
    let _market = infinity_economy::market::lock().await;
    let mut hulls: Vec<_> = snapshot.recloner.as_ref().into_iter().flat_map(|at| at.candidates.iter())
        .map(|candidate| candidate.carrier).collect();
    hulls.push(ship);
    let _ship_guards = world.lock_ships(&hulls).await;
    let result = match world.lock_condition_snapshot(system).await {
        Ok(_gate) => reconciliation::reconcile_locked(&db, &world, system, &snapshot).await,
        Err(error) => Err(db_err(error)),
    };
    if let Err(error) = result {
        tracing::warn!(target: "infinity_server::services::combat::damage", ship, "pending combat loss reconciliation failed: {error:?}");
        release_loss(&world, system, &snapshot).await;
    }
}

/// Preserve native repair acceptance separately from HP changes. `None`
/// retains the existing unavailable-target signal for the async consumer.
pub(crate) fn repair_target_in_system(s: &mut crate::space::System, target: i64, layer: usize, amount: f64, resistance_attribute: Option<i32>, source: crate::space::combat::RepairSource) -> Result<Option<crate::space::combat::RepairOutcome>, crate::space::combat_facts::Refusal> {
    let Some((max, old)) = s.combat_health_scalars(target) else {
        if let crate::space::combat::RepairSource::Remote(facts) = source { s.finish_combat_attempt(&facts); }
        return Ok(None);
    };
    let Some(ball) = s.ball(target) else {
        if let crate::space::combat::RepairSource::Remote(facts) = source { s.finish_combat_attempt(&facts); }
        return Ok(None);
    };
    let pilot = ball.char_id;
    // All remote repair shares target impedance, including NPC/drone effects
    // that declare no resistance selector. A selector already naming it must
    // not apply the same incoming penalty twice.
    let remote = matches!(source, crate::space::combat::RepairSource::Remote(_));
    let amount = if remote || resistance_attribute.is_some() {
        s.with_combat_fit(target, |fit, key, _| {
            let selected = resistance_attribute.map_or(1.0, |attribute| fit.dogma.value(key, attribute));
            let impedance = if remote && resistance_attribute != Some(infinity_core::consts::dogma::disruptive_lance::ATTR_REMOTE_REPAIR_IMPEDANCE) {
                fit.dogma.value(key, infinity_core::consts::dogma::disruptive_lance::ATTR_REMOTE_REPAIR_IMPEDANCE)
            } else { 1.0 };
            amount * selected * impedance
        }).unwrap_or(amount)
    } else { amount };
    let outcome = s.repair_condition(target, layer, amount, source)?;
    if !matches!(outcome, crate::space::combat::RepairOutcome::Accepted { changed: true }) { return Ok(Some(outcome)); }
    let Some((_, new)) = s.combat_health_scalars(target) else { return Ok(None) };
    let health = [0, 1, 2].map(|i| if max[i] > 0.0 {
        (if i == 0 { new[i] } else { max[i] - new[i] } / max[i]).clamp(0.0, 1.0)
    } else { 0.0 });
    s.set_health(target, health);
    if let Some(char_id) = pilot {
        let changes = health_changes(char_id, target, new, old);
        s.notify_pilot(char_id, "OnModuleAttributeChanges", vec![Value::List(changes)]);
    }
    Ok(Some(outcome))
}

pub(crate) async fn repair_target(
    world: &World, system: i64, target: i64, layer: usize, amount: f64, resistance_attribute: Option<i32>, source: crate::space::combat::RepairSource,
    guard: impl FnOnce(&crate::space::System) -> bool + Send + 'static,
) -> Result<(), CallError> {
    if layer >= 3 || !amount.is_finite() || amount <= 0.0 {
        if let crate::space::combat::RepairSource::Remote(facts) = source {
            let _ = world.with(system, move |s| s.finish_combat_attempt(&facts)).await;
        }
        return Ok(());
    }
    let present = world.with(system, move |s| {
        if !guard(s) {
            if let crate::space::combat::RepairSource::Remote(facts) = source { s.finish_combat_attempt(&facts); }
            return Ok(Some(crate::space::combat::RepairOutcome::NotApplied));
        }
        repair_target_in_system(s, target, layer, amount, resistance_attribute, source)
    }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("combat actor unavailable")))?;
    let present = match present {
        Ok(present) => present,
        Err(refusal) => match fact_refusal(system, refusal) {
            Some(error) => return Err(error),
            None => return Ok(()),
        },
    };
    if present.is_none() { return Err(CallError::Internal(anyhow::anyhow!("combat target condition unavailable"))); }
    Ok(())
}

#[cfg(all(test, feature = "tests-combat"))] mod tests;
