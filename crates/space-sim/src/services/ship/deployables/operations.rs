//! Anchor, lift and scoop for deployed mobile warp disruptors and depots.
//! dogmaIM Activate names anchorDrop or anchorLift. Ship scoop methods take an
//! object id and select their respective holds; a password is not a flag.
//! Committed lift ends the exact retained Arc. Scoop reserves one candidate,
//! submits its owner and awaits the listener; it does not execute the terminal.
//! Secure and audit-log boxes share inventory owner/corporate EquipmentConfig
//! and configuration-password authority; other deployables retain their own admission.
use infinity_core::consts::{dogma::{ATTR_REQUIRED_SKILL_LEVELS, ATTR_REQUIRED_SKILLS, EFFECT_ANCHOR_DROP, EFFECT_ANCHOR_LIFT}, FLAG_CARGO};
use {infinity_storage::dao::{characters::ship, items::{loading::ItemQuery, parent_locks::{LockRequest, LockStrength}, positions, space_items}, skills}, crate::{db::outbox::{dispatch_world, Outbox}, space::{system::persistence, World}}}; use infinity_service::call::{db_err, notify_error, CallError}; use infinity_service::identity::Identity; use infinity_service::items::{load_items, custody as destination};
use infinity_core::time::filetime_now;

use std::sync::Arc;

pub(super) fn refused() -> CallError { notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION) }

pub(crate) async fn activate(identity: &Identity, db: &crate::db::Db, world: &Arc<World>, sde: &Arc<infinity_sde::Sde>, item_id: i64, effect: i32) -> Result<(), CallError> {
    if !matches!(effect, EFFECT_ANCHOR_DROP | EFFECT_ANCHOR_LIFT) { return Err(refused()); }
    let character = identity.char_id;
    let current = ship::current(db, character).await.map_err(db_err)?.ok_or_else(refused)?;
    let system_id = current.system.ok_or_else(refused)?;
    let ship_id = current.ship.ok_or_else(refused)?;
    if identity.ship_id != Some(ship_id) || identity.system_id != Some(system_id) { return Err(refused()); }
    let session = world.online_session(character).filter(|session| session.ship_id == Some(ship_id)
        && session.system_id == Some(system_id) && session.station_id.is_none()).map(|session| session.session_id);
    let identity = *identity;
    let levels = skills::levels::levels(db, character).await.map_err(db_err)?;
    let lift = effect == EFFECT_ANCHOR_LIFT;
    let from_phase = if lift { super::PHASE_ANCHORED } else { super::PHASE_UNANCHORED };
    let (listener_tx, listener_rx) = tokio::sync::oneshot::channel();
    let admitted = world.with(system_id, {
        let sde = sde.clone();
        let (db, world) = (db.clone(), world.clone());
        move |system| {
            let claim = reserve(system, &sde, item_id, ship_id, &levels, from_phase)?;
            // The acceptance is owned by the actor executor, not the RPC stack.
            // Cancelling the client does not cancel a committed intent.
            let work = {
                let (db, world, sde, claim) = (db.clone(), world.clone(), sde.clone(), claim.clone());
                async move {
                    let result = accept(&db, &world, &sde, claim, identity, session).await;
                    let _ = listener_tx.send(result);
                }
            };
            if !system.try_defer(work) {
                let released = claim.clone();
                system.release_phase_claim(item_id, released.deployment_id);
                return None;
            }
            Some(claim)
        }
    }).await;
    if admitted.flatten().is_none() { return Err(refused()); }
    match listener_rx.await {
        Ok(result) => result,
        Err(_) => Err(CallError::Internal(anyhow::anyhow!("deployable phase owner stopped"))),
    }
}

/// Commit one phase intent atomically, then publish through the same actor.
/// A failed transaction releases its claim; no post-commit proof path exists.
async fn accept(db: &crate::db::Db, world: &Arc<World>, sde: &Arc<infinity_sde::Sde>, claim: crate::space::system::PhaseClaim, identity: Identity, session: Option<i64>) -> Result<(), CallError> {
    let world = world.clone();
    let acceptance = claim.clone();
    let transaction_sde = sde.clone();
    let committed = db.transaction(move |tx, _outbox: &mut Outbox| {
        let sde = transaction_sde.clone();
        let claim = acceptance.clone();
        Box::pin(async move {
            let requests = [LockRequest { item_id: claim.item_id, strength: LockStrength::Update }];
            let locks = destination::lock_items(tx, &sde, &requests, &[claim.item_id]).await?;
            let row = space_items::lock(tx, claim.item_id).await.map_err(db_err)?.ok_or_else(refused)?;
            let pin = crate::lua::retained_content(&row.policy_namespace, &row.policy_version).map_err(|_| refused())?;
            if pin.fields_deployables().is_none_or(|definitions| !definitions.lifecycle()
                || if row.kind == crate::services::ship::space_items::KIND_PHYSICAL {
                    definitions.ordinary().is_none()
                } else { !definitions.extensions().is_some_and(|rule| rule.manual) }) { return Err(refused()); }
            if row.deployment_id != claim.deployment_id || row.revision != claim.saved.revision
                || row.terminal_epoch != claim.epoch || row.phase != claim.saved.phase
                || row.expires_at != claim.saved.expires_at || row.pending_terminal.is_some() { return Err(refused()); }
            let item = load_items(tx, &sde, ItemQuery::Id(claim.item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refused)?;
            if item.location_id != claim.location_id || item.owner_id != claim.owner_id || !item.singleton || item.quantity != 1 { return Err(refused()); }
            if crate::services::inventory::secure::secure_type(&sde, item.type_id) {
                if session.is_none() { return Err(refused()); }
                crate::services::inventory::secure::administration(tx, &item, identity.char_id).await?;
                crate::services::inventory::secure::check(tx, item.item_id, item.owner_id, identity.char_id,
                    session, crate::services::inventory::secure::CONFIGURATION).await?;
                let policy = pin.fields_deployables().and_then(|definitions| definitions.ordinary())
                    .and_then(|ordinary| ordinary.secure).ok_or_else(refused)?;
                if claim.to_phase == super::PHASE_ANCHORING
                    && !crate::services::inventory::secure::anchoring_allowed(&sde, item.type_id, claim.location_id, policy.max_security) { return Err(refused()); }
            } else if crate::services::crimewatch::empire_system(&sde, claim.location_id) || claim.location_id == infinity_core::consts::ZARZAKH_SYSTEM_ID { return Err(refused()); }
            let versions = positions::versions(tx, &[claim.item_id], claim.location_id).await.map_err(db_err)?;
            let Some(position_version) = versions.get(&claim.item_id).filter(|token| !token.is_empty()).cloned() else { return Err(refused()); };
            let root = persistence::EligibleRoot {
                item_id: claim.item_id, deployment_id: claim.deployment_id, location_id: claim.location_id,
                owner_id: claim.owner_id, flag_id: 0, type_id: item.type_id,
                saved: claim.saved, current: claim.target,
                saved_condition_revision: claim.capture.condition_saved_revision,
                current_condition_revision: claim.capture.condition_revision,
                membership_generation: claim.capture.membership,
                position_generation: claim.capture.position_generation,
                previous_position: claim.capture.previous_position, epoch: claim.epoch,
                position: claim.capture.position, position_version,
                shield: claim.capture.shield, armor_damage: claim.capture.armor_damage,
                hull_damage: claim.capture.hull_damage, sampled_at: claim.capture.sampled_at,
            };
            let source = locks.row(claim.item_id).ok_or_else(refused)?;
            if persistence::write_eligible(tx, &root, source).await.map_err(db_err)?.is_none() { return Err(refused()); }
            if !space_items::advance_phase(
                tx, claim.item_id, claim.deployment_id, claim.target.revision, claim.operation, claim.epoch,
                claim.candidate.phase, claim.candidate.phase_started_at, claim.candidate.phase_ready_at,
                claim.candidate.expires_at, claim.candidate.last_interaction_at,
            ).await.map_err(db_err)? { return Err(refused()); }
            super::jobs::ensure_lifecycle(tx, &claim).await.map_err(db_err)?;
            if claim.candidate.expires_at != claim.target.expires_at {
                let extended = super::jobs::LifecycleJob {
                    item_id: claim.item_id, deployment_id: claim.deployment_id, operation: claim.operation,
                    epoch: claim.epoch, location_id: claim.location_id,
                };
                let job = infinity_storage::jobs::Job {
                    id: super::jobs::expiry_id(claim.deployment_id, claim.candidate.expires_at),
                    kind: super::jobs::LIFECYCLE_KIND.into(), due_at: claim.candidate.expires_at,
                    payload: serde_json::to_string(&extended).map_err(|error| CallError::Internal(error.into()))?,
                };
                if infinity_storage::dao::jobs::ensure_once(tx, &job, infinity_core::time::filetime_now()).await.map_err(db_err)? != 1 {
                    return Err(refused());
                }
                infinity_storage::dao::jobs::cancel(tx, &super::jobs::expiry_id(claim.deployment_id, claim.target.expires_at)).await.map_err(db_err)?;
            }
            Ok(claim)
        })
    }, {
        let world = world.clone();
        move |value, outbox| async move { dispatch_world(value, outbox, &world) }
    }).await;
    let claim = match committed {
        Ok(value) => value,
        Err(error) => {
            let released = claim.clone();
            world.with(claim.location_id, move |system| system.release_phase_claim(released.item_id, released.deployment_id)).await;
            return Err(error);
        }
    };
    let field = claim.field.clone();
    let candidate = claim.candidate;
    let published = world.with(claim.location_id, move |system| {
        system.complete_phase_claim(claim.item_id, claim.deployment_id, claim.operation, &field, candidate.phase)
    }).await;
    if published != Some(true) { return Err(CallError::Internal(anyhow::anyhow!("deployable phase actor is absent"))); }
    crate::scheduler::wake();
    Ok(())
}


fn reserve(system: &mut crate::space::System, sde: &infinity_sde::Sde, item_id: i64, ship_id: i64, levels: &[infinity_storage::dao::skills::levels::SkillLevel], from_phase: &'static str) -> Option<crate::space::system::PhaseClaim> {
    let ball = system.ball(item_id)?;
    let ship = system.ball(ship_id)?;
    if ship.mode == crate::space::MODE_WARP || ship.cloak != 0 { return None; }
    let distance = crate::space::dist(system.sample_position(ship_id)?, system.sample_position(item_id)?);
    if distance > super::SURFACE_RANGE_M + f64::from(ball.radius) { return None; }
    let ty = sde.types.get(ball.type_id)?;
    let secure = crate::services::inventory::secure::secure_type(sde, ball.type_id);
    if secure {
        let row = system.deployable(item_id)?;
        let pin = crate::lua::retained_content(&row.policy_namespace, &row.policy_version).ok()?;
        let policy = pin.fields_deployables()?.ordinary()?.secure?;
        // Ownership and current corporate roles are checked in accept's transaction.
        if !crate::services::inventory::secure::anchoring_allowed(sde, ball.type_id, system.system_id(), policy.max_security) && from_phase != super::PHASE_ANCHORED { return None; }
    } else if sde.space_components.decay(ball.type_id).is_none() { return None; }
    if !skills_allow(ty, levels) { return None; }
    let deployment = system.deployable(item_id)?.deployment_id;
    let epoch = system.deployable(item_id)?.epoch;
    let to_phase = if from_phase == super::PHASE_ANCHORED { super::PHASE_UNANCHORING } else { super::PHASE_ANCHORING };
    system.claim_phase(item_id, deployment, epoch, from_phase, to_phase, filetime_now())
}

/// Shared SDE skill admission for manual anchoring and cargo deployment.
pub(super) fn skills_allow(ty: &infinity_sde::types::TypeData, levels: &[infinity_storage::dao::skills::levels::SkillLevel]) -> bool {
    ATTR_REQUIRED_SKILLS.iter().zip(ATTR_REQUIRED_SKILL_LEVELS).all(|(&skill_attr, level_attr)| {
        let (Some(skill), Some(need)) = (ty.attribute(skill_attr), ty.attribute(level_attr)) else { return true };
        let skill = skill as i32;
        skill <= 0 || levels.iter().find(|row| row.type_id == skill).map(|row| row.level).unwrap_or(0) >= need as i32
    })
}

fn handback(system: &mut crate::space::System, reserved: &super::terminal::Reservation) {
    system.abort_terminal(reserved.fact.item_id, reserved.fact.deployment_id, reserved.fact.operation_revision, reserved.expected_epoch, reserved.combat_token);
}

/// Scoop into the requested permitted hold.
/// The pilot must own the deployment, share its player corporation, or share its fleet.
/// The typed destination flag is the client method's hold; a depot accepts it
/// only for the owner inside its component access range.
pub(crate) async fn scoop(identity: &Identity, db: &crate::db::Db, world: &Arc<World>, sde: &Arc<infinity_sde::Sde>, item_id: i64, destination_flag: i32) -> Result<(), CallError> {
    if !matches!(destination_flag, FLAG_CARGO | infinity_core::consts::FLAG_FLEET_HANGAR
        | infinity_core::consts::FLAG_COLONY_RESOURCES_HOLD | infinity_core::consts::FLAG_MOBILE_DEPOT_HOLD) { return Err(refused()); }
    let character = identity.char_id;
    let current = ship::current(db, character).await.map_err(db_err)?.ok_or_else(refused)?;
    let system_id = current.system.ok_or_else(refused)?;
    let ship_id = current.ship.ok_or_else(refused)?;
    if identity.ship_id != Some(ship_id) || identity.system_id != Some(system_id) || identity.corp_id != current.corporation { return Err(refused()); }
    let source = load_items(db, sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refused)?;
    if sde.space_components.cyno(source.type_id).is_some() { return Err(refused()); }
    if !source_authority(db, character, source.owner_id).await? { return Err(refused()); }
    let durable = space_items::get(db, item_id).await.map_err(db_err)?.ok_or_else(refused)?;
    let pin = crate::lua::retained_content(&durable.policy_namespace, &durable.policy_version).map_err(|_| refused())?;
    let definitions = pin.fields_deployables().filter(|definitions| definitions.lifecycle()).ok_or_else(refused)?;
    if !definitions.extensions().is_some_and(|rule| rule.manual) { return Err(refused()); }
    let policy_version = durable.policy_version.clone();
    let policy_namespace = durable.policy_namespace.clone();
    let version = positions::versions(db, &[item_id], system_id).await.map_err(db_err)?.remove(&item_id).ok_or_else(refused)?;
    let (listener_tx, listener_rx) = tokio::sync::oneshot::channel();
    // The terminal reservation runs in the market order: the lock covers the
    // admission turn and the owned handoff (`mark_pending_transition` +
    // `try_defer`), then releases before the listener wait, never held
    // across it.
    let admitted = {
        world.with(system_id, {
            let (namespace, version_text, epoch, sde) = (policy_namespace, policy_version, durable.terminal_epoch, std::sync::Arc::clone(sde));
            let (db, world) = (db.clone(), world.clone());
            move |system| {
                let reserved = reserve_scoop(system, system_id, &sde, item_id, ship_id, character, &namespace, &version_text, epoch, version, destination_flag)?;
                let callback = std::sync::Arc::new({
                    let (db, world, sde, reserved) = (db.clone(), world.clone(), sde.clone(), reserved.clone());
                    move || -> crate::space::NpcFuture {
                        let (db, world, sde, reserved) = (db.clone(), world.clone(), sde.clone(), reserved.clone());
                        Box::pin(async move {
                            match super::terminal::owner::run_candidate(&db, &world, &sde, reserved).await {
                                Ok(super::terminal::Outcome::Committed) => {}
                                Ok(super::terminal::Outcome::Aborted(refusal)) => {
                                    tracing::warn!(target: "infinity_server::services::ship::deployables::operations", error = ?refusal.map(|held| held.error()), "scoop candidate completed with its refusal");
                                }
                                Err(error) => tracing::warn!(target: "infinity_server::services::ship::deployables::operations", error = ?error, "scoop candidate retained"),
                            }
                        })
                    }
                });
                let work = {
                    let (db, world, sde, reserved) = (db.clone(), world.clone(), sde.clone(), reserved.clone());
                    async move {
                        let result = match super::terminal::owner::run_candidate(&db, &world, &sde, reserved).await {
                            Ok(super::terminal::Outcome::Committed) => Ok(()),
                            Ok(super::terminal::Outcome::Aborted(refusal)) => Err(refusal.map(|held| held.error()).unwrap_or_else(refused)),
                            Err(error) => Err(error),
                        };
                        let _ = listener_tx.send(result);
                    }
                };
                if !system.mark_pending_transition(item_id, reserved.combat_token, reserved.capture.membership, callback) { handback(system, &reserved); return None; }
                if !system.try_defer(work) { handback(system, &reserved); return None; }
                Some(reserved)
            }
        }).await
    };
    if admitted.flatten().is_none() { return Err(refused()); }
    match listener_rx.await {
        Ok(result) => result,
        Err(_) => Err(CallError::Internal(anyhow::anyhow!("scoop owner stopped"))),
    }
}

fn reserve_scoop(system: &mut crate::space::System, system_id: i64, sde: &infinity_sde::Sde, item_id: i64, ship_id: i64, character: i64, namespace: &str, version: &str, epoch: i64, position_version: String, destination_flag: i32) -> Option<super::terminal::Reservation> {
    let ball = system.ball(item_id)?;
    let ship = system.sampled_ball(ship_id)?;
    if ship.mode == crate::space::MODE_WARP || ship.cloak != 0 { return None; }
    let distance = crate::space::dist(ship.pos, ball.position_at(system.now_ms()));
    let deployment = system.deployable(item_id)?;
    // A depot is owner-only inside its component access range on an active or
    // reinforced lifecycle; no corporation, fleet or decay component admits it.
    // The classic arm keeps the surface range and the unanchored phase.
    let from_phase = if let Some(definition) = sde.space_components.depot(ball.type_id).or_else(|| sde.space_components.tractor(ball.type_id).map(|row| &row.deploy)) {
        if ball.owner_id != character { return None; }
        if distance > definition.access_range_m + f64::from(ball.radius) { return None; }
        if !matches!(deployment.current.phase, super::PHASE_ACTIVE | super::PHASE_REINFORCED) { return None; }
        deployment.current.phase
    } else {
        if sde.space_components.decay(ball.type_id).is_none() { return None; }
        if distance > super::SURFACE_RANGE_M + f64::from(ball.radius) { return None; }
        if deployment.current.phase != super::PHASE_UNANCHORED { return None; }
        super::PHASE_UNANCHORED
    };
    let type_id = i64::from(ball.type_id);
    let source_owner = ball.owner_id;
    let (deployment_id, saved_revision) = (deployment.deployment_id, deployment.saved.revision);
    let saved = deployment.saved;
    let current = deployment.current;
    let operation_revision = saved_revision.checked_add(1)?;
    let (combat, generation, capture) = system.reserve_terminal(item_id, deployment_id, saved_revision, operation_revision, epoch, from_phase)?;
    let fact = super::terminal::TerminalFact {
        deployment_id, item_id, operation_revision, format_version: infinity_storage::dao::items::space_items::TERMINAL_FORMAT_VERSION, terminal_kind: "Scoop".into(),
        type_id, source_owner_id: source_owner, source_location_id: system_id, source_flag_id: 0,
        policy_namespace: namespace.into(), policy_version: version.into(), occurred_at: filetime_now(), actor_character_id: Some(character),
        destination_owner_id: Some(ship.owner_id), destination_location_id: Some(ship_id), destination_flag_id: Some(i64::from(destination_flag)),
        expected_expires_at: None, cargo: Vec::new(), can: None,
        report: None,
    };
    Some(super::terminal::Reservation { fact, saved_revision, expected_epoch: epoch, phase: from_phase.into(), expires_at: saved.expires_at, saved, current, combat_token: combat, capture, generation, position_version })
}
/// Owner, a member of the owning player corporation, or a live fleet member of a character owner.
/// A corporation id is not a character. An NPC corporation grants no representative.
pub(super) async fn source_authority(db: &(impl infinity_storage::Executor + ?Sized), actor: i64, owner: i64) -> Result<bool, CallError> {
    if actor > 0 && actor == owner { return Ok(true); }
    if !infinity_service::corporation::is_player_corp(owner) && crate::services::fleets::same_fleet(actor, owner) { return Ok(true); }
    let membership = infinity_storage::dao::corporations::registry::membership(db, actor).await.map_err(db_err)?;
    if infinity_service::corporation::is_player_corp(owner) {
        return Ok(membership.corporation_id == owner);
    }
    let theirs = infinity_storage::dao::characters::members::organization(db, owner).await.map_err(db_err)?;
    Ok(theirs.is_some_and(|theirs| theirs.corporation_id > 0 && theirs.corporation_id == membership.corporation_id
        && infinity_service::corporation::is_player_corp(membership.corporation_id)))
}
