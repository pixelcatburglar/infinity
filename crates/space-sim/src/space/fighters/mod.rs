//! Carrier fighter domain shared by the actor turn and durable services.

pub(crate) mod tubes;
pub(crate) mod resources;
pub(crate) mod movement;
pub(crate) mod abilities;
pub(crate) enum SquadronPlacement { #[cfg(all(test, any(feature = "tests-combat", feature = "tests-space")))] ExistingPersistent, FreshPersistent }
pub(crate) struct SquadronAdmission { pub(crate) item: i64, pub(crate) membership: u64 }
pub(crate) struct SquadronReceipt { pub(crate) item: i64, pub(crate) membership: u64, pub(crate) installation: u64 }
pub(crate) struct PreparedSquadron { fit: crate::services::fit::Fit, key: infinity_dogma::Key, squadron: super::combat::squadron::Squadron }
impl PreparedSquadron { pub(crate) fn key(&self) -> infinity_dogma::Key { self.key } }
pub(crate) struct FittedSquadron { fit: crate::services::fit::Fit, key: infinity_dogma::Key, defense: super::combat::squadron::ShieldDefense }
impl FittedSquadron { pub(crate) fn new(fit: crate::services::fit::Fit, key: infinity_dogma::Key) -> Result<Self, crate::services::fit::Fit> { let stats = crate::services::combat::groups_health::ShipStats::from_fit(&fit.dogma, key); let Some(defense) = super::combat::squadron::ShieldDefense::new(stats.max[0], stats.resonance[0]) else { return Err(fit); }; Ok(Self { fit, key, defense }) } pub(crate) fn fit(&self) -> &crate::services::fit::Fit { &self.fit } pub(crate) fn key(&self) -> infinity_dogma::Key { self.key } pub(crate) fn defense(&self) -> (f64, [f64; 4]) { (self.defense.capacity(), self.defense.resonance()) } pub(crate) fn prepare(self, mut squadron: super::combat::squadron::Squadron) -> PreparedSquadron { squadron.redefense(self.defense.capacity(), self.defense.resonance()); PreparedSquadron { fit: self.fit, key: self.key, squadron } } }
#[derive(Debug)]
pub(crate) enum InstallRefusal { MissingPayload, WrongSystem, Occupied, MembershipUnavailable, ReceiptMismatch }
pub(crate) struct InstallReceipt { item: i64, membership: u64, installation: u64, token: super::system::observers::BallToken, control: super::controlled_craft::ControlSnapshot, identity: std::sync::Arc<super::combat::squadron::InstallIdentity> }
pub(crate) struct InstallSlot { pending: Option<crate::services::fighters::prepare::Prepared>, installed: Option<InstallReceipt> }
impl InstallSlot { pub(crate) fn new(prepared: crate::services::fighters::prepare::Prepared) -> Self { Self { pending: Some(prepared), installed: None } } pub(crate) fn installed(&self) -> bool { self.installed.is_some() && self.pending.is_none() } pub(crate) fn system(&self) -> Result<i64, InstallRefusal> { match (&self.pending, &self.installed) { (Some(prepared), None) => Ok(prepared.system), (None, Some(receipt)) => Ok(receipt.identity.system), _ => Err(InstallRefusal::MissingPayload) } } }
impl InstallSlot {
    pub(crate) fn identity(&self) -> Option<(i64, i32)> {
        self.pending.as_ref().map(|prepared| (prepared.ball.owner_id, prepared.ball.type_id))
    }
    pub(crate) fn attach_law(&mut self, law: crate::space::combat::law::LawInputs) -> bool {
        let Some(prepared) = self.pending.as_mut() else { return false; };
        let (corp, alliance) = crate::services::crimewatch::law::ball_affiliation(&law.owner);
        prepared.ball.corp_id = corp;
        prepared.ball.alliance_id = alliance;
        prepared.law = Some(law);
        true
    }
}
#[derive(Clone)]
pub(crate) struct ParentFence { pub(crate) parent: i64, pub(crate) child: i64, pub(crate) token: super::system::observers::BallToken, pub(crate) membership: u64, pub(crate) session: infinity_core::session::OnlineSession, pub(crate) sender: super::NotifyTx, state: std::sync::Weak<super::actor::lifecycle::ActorState>, pub(crate) fit_revision: u64, pub(crate) parent_projection: u64, pub(crate) child_projection: u64 }
#[derive(Clone)]
pub(crate) enum ControlIntent { Live(ParentFence), Dormant }
pub(crate) fn capture_parent(system: &mut super::System, parent: i64, child: i64, controller: i64) -> Option<ParentFence> {
    let token = system.capture_ball(parent)?;
    let membership = system.persistent_generation(parent)?;
    let session = system.registry.online_session(controller).filter(|session| session.ship_id == Some(parent) && session.system_id == Some(system.id) && session.station_id.is_none())?;
    let sender = system.pilot_sender(controller)?;
    let state = std::sync::Arc::downgrade(&system.snapshot_context.as_ref()?.state);
    let fit_revision = system.actor_combat.get(&parent)?.fit_revision;
    let parent_projection = system.projection_revision(parent);
    let child_projection = system.projection_revision(child);
    Some(ParentFence { parent, child, token, membership, session, sender, state, fit_revision, parent_projection, child_projection })
}

/// Install one prepared fighter in the actor that owns its system state.
/// A matching committed occupant is accepted. A replacement is left untouched,
/// and a refused new insertion removes every record it added.
pub(crate) fn install(system: &mut super::System, slot: &mut InstallSlot) -> Result<(), InstallRefusal> {
    if slot.installed.is_some() { return replay(system, slot); }
    let prepared = slot.pending.as_ref().ok_or(InstallRefusal::MissingPayload)?;
    if prepared.law.is_none() { return Err(InstallRefusal::MissingPayload); }
    let id = prepared.ball.id;
    let Some(identity) = prepared.core.squadron.identity() else { return Err(InstallRefusal::WrongSystem); };
    let members_match = identity.members.iter().flatten().count() == prepared.core.squadron.members().len() && identity.members.iter().flatten().all(|expected| prepared.core.squadron.members().iter().any(|member| member.ordinal == expected.ordinal && member.roster_generation == expected.roster_generation && member.incarnation == expected.incarnation));
    if prepared.system != system.id || !matches!(prepared.core.key(), infinity_dogma::Key::Drone(item) if item == id) || prepared.ball.id != identity.item || prepared.ball.type_id != identity.type_id || prepared.ball.owner_id != identity.owner || prepared.ball.char_id.is_some() || !prepared.ball.pos.iter().all(|value| value.is_finite()) || !identity.singleton || identity.original_quantity != prepared.core.squadron.members().len() as i64 || !members_match || system.contains(id) || system.persistent_generation(id).is_some() || system.installed_squadron(id).is_some() || system.controlled_craft.contains_key(&id) || system.npc_wreck_blocks_insert(id) { return Err(InstallRefusal::WrongSystem); }
    let controller = match &prepared.control {
        ControlIntent::Live(fence) if system.snapshot_context.as_ref().is_some_and(|context| system.ball_token_current(fence.token) && system.persistent_generation(fence.parent) == Some(fence.membership) && system.registry.online_session(fence.session.character_id).as_ref() == Some(&fence.session) && fence.session.ship_id == Some(fence.parent) && system.pilot_sender(fence.session.character_id).is_some_and(|sender| sender.same_channel(&fence.sender)) && fence.state.upgrade().is_some_and(|state| std::sync::Arc::ptr_eq(&state, &context.state) && !state.failed()) && system.actor_combat.get(&fence.parent).is_some_and(|record| record.fit_revision == fence.fit_revision) && system.projection_revision(fence.parent) == fence.parent_projection && system.projection_revision(fence.child) == fence.child_projection) => (Some(fence.parent), Some(fence.session.character_id)),
        ControlIntent::Dormant => (None, None),
        ControlIntent::Live(_) => return Err(InstallRefusal::WrongSystem),
    };
    let admission = system.admit_squadron(id, SquadronPlacement::FreshPersistent)?;
    let mut prepared = slot.pending.take().ok_or(InstallRefusal::MissingPayload)?;
    let law = prepared.law.take().expect("fighter law was present before admission");
    if !system.contains(id) { system.add_persistent_ship(prepared.ball); }
    let receipt = system.install_squadron(admission, prepared.core);
    if !system.bind_cold_law(id, receipt.membership, law) {
        system.remove_control(id);
        system.remove_ball(id);
        system.actor_combat.remove(&id);
        system.snapshot_positions.remove(&id);
        return Err(InstallRefusal::MembershipUnavailable);
    }
    assert!(system.bind_control(id, controller.0, controller.1), "fighter control binding failed after admission");
    let token = system.capture_ball(id).expect("fighter ball missing after admission");
    let control = system.control_snapshot(id).expect("fighter control missing after admission");
    slot.installed = Some(InstallReceipt { item: receipt.item, membership: receipt.membership, installation: receipt.installation, token, control, identity: prepared.identity });
    Ok(())
}
pub(crate) enum ReturnRefresh {
    PendingLoss,
    Terminal,
    Ready(super::combat::ActorConditionSnapshot, Option<std::sync::Arc<super::snapshot::FactCheckpoint>>, f64, i64),
    Refused,
}

/// A matching transition's in-memory loss dependency, or None for a stale capture.
pub(crate) fn return_pending_loss(system: &super::System, ship: i64, token: u64, membership: u64, contact: u64) -> Option<bool> {
    if !system.owns_contact(ship, contact) { return None; }
    let record = system.actor_combat.get(&ship)?;
    if record.membership_generation != membership || record.phase != (super::combat::CombatPhase::Transition { token }) { return None; }
    Some(record.member_loss.is_some() || !record.member_loss_queue.is_empty())
}

/// Recapture a frozen return only after the actor's original loss queue drains.
pub(crate) fn refresh_return(
    system: &mut super::System, ship: i64, token: u64, membership: u64, contact: u64,
    installation: u64, baseline: &std::sync::Arc<super::combat::squadron::InstallIdentity>,
    duration: impl FnOnce(&crate::services::fit::Fit, infinity_dogma::Key, &super::combat::ActorConditionSnapshot) -> Option<f64>,
) -> ReturnRefresh {
    let Some(record) = system.actor_combat.get(&ship) else { return ReturnRefresh::Refused };
    if record.membership_generation != membership || record.phase != (super::combat::CombatPhase::Transition { token }) { return ReturnRefresh::Refused; }
    if record.member_loss.is_some() || !record.member_loss_queue.is_empty() { return ReturnRefresh::PendingLoss; }
    let Some(squadron) = record.health.squadron() else { return ReturnRefresh::Refused };
    if squadron.installation() != Some(installation) || !squadron.identity().is_some_and(|identity| std::sync::Arc::ptr_eq(&identity, baseline)) { return ReturnRefresh::Refused; }
    let contact_held = system.controlled_craft.get(&ship).and_then(|record| record.contact_token()) == Some(contact);
    if squadron.live() == 0 { return if !system.ball(ship).is_some() && contact_held { ReturnRefresh::Terminal } else { ReturnRefresh::Refused }; }
    if !system.owns_contact(ship, contact) { return ReturnRefresh::Refused; }
    let Some(parent) = system.installed_squadron(ship).and_then(|(squadron, _, _)|
        squadron.identity().and_then(|identity| identity.controller_ship)) else { return ReturnRefresh::Refused };
    system.expire_return_projections(parent, ship);
    let Ok(fact_at) = super::snapshot::prepare_fact_checkpoint_sources(system) else { return ReturnRefresh::Refused };
    let at = infinity_core::time::filetime_now();
    if !system.prepare_frozen_fighter(ship, token, membership, at) { return ReturnRefresh::Refused; }
    let Some(snapshot) = system.combat_condition_snapshot(ship) else { return ReturnRefresh::Refused };
    let Some(record) = system.actor_combat.get(&ship) else { return ReturnRefresh::Refused };
    let Some(duration) = duration(&record.fit, record.fit_key, &snapshot) else { return ReturnRefresh::Refused };
    let Ok(facts) = super::snapshot::capture_fact_checkpoint_at(system, fact_at) else { return ReturnRefresh::Refused };
    ReturnRefresh::Ready(snapshot, facts, duration, at)
}

/// A matching custody transition's in-memory loss dependency, or None for a stale capture.
/// Unlike the return probe it does not require a contact claim: Abandon and
/// Scoop freeze the squadron without one.
pub(crate) fn custody_pending_loss(system: &super::System, ship: i64, token: u64, membership: u64) -> Option<bool> {
    let record = system.actor_combat.get(&ship)?;
    if record.membership_generation != membership || record.phase != (super::combat::CombatPhase::Transition { token }) { return None; }
    Some(record.member_loss.is_some() || !record.member_loss_queue.is_empty())
}

/// Whether the craft currently holds no contact claim. Custody admissions
/// keep the existing contact priority instead of claiming a second one.
pub(crate) fn contact_free(system: &super::System, id: i64) -> bool {
    system.controlled_craft.get(&id).and_then(|record| record.contact_token()).is_none()
}

pub(crate) enum CustodyRefresh {
    PendingLoss,
    Ready(super::combat::ActorConditionSnapshot, Option<std::sync::Arc<super::snapshot::FactCheckpoint>>),
    Refused,
}

/// Recapture a frozen custody transition only after the actor's loss queue drains.
pub(crate) fn refresh_custody(system: &mut super::System, ship: i64, token: u64, membership: u64) -> CustodyRefresh {
    match custody_pending_loss(system, ship, token, membership) {
        None => return CustodyRefresh::Refused,
        Some(true) => return CustodyRefresh::PendingLoss,
        Some(false) => {}
    }
    if system.installed_squadron(ship).is_none() { return CustodyRefresh::Refused; }
    let Ok(fact_at) = super::snapshot::prepare_fact_checkpoint_sources(system) else { return CustodyRefresh::Refused };
    let Some(snapshot) = system.combat_condition_snapshot(ship) else { return CustodyRefresh::Refused };
    let Ok(facts) = super::snapshot::capture_fact_checkpoint_at(system, fact_at) else { return CustodyRefresh::Refused };
    CustodyRefresh::Ready(snapshot, facts)
}
/// Apply one committed abandonment in the actor turn: the ball and roster
/// stay, the frozen transition closes back to live, the squadron's persisted
/// entry rebinds to the same detached binding the transaction wrote, and the
/// squadron stops moving. `epoch`/`revision` are the exact durable
/// `control_epoch`/`revision` the committed bind produced.
pub(crate) fn apply_abandon(system: &mut super::System, ship: i64, token: u64, membership: u64, epoch: i64, revision: i64) -> bool {
    if custody_pending_loss(system, ship, token, membership) != Some(false) { return false; }
    {
        let Some(record) = system.actor_combat.get_mut(&ship) else { return false };
        let Some(squadron) = record.health.squadron_mut() else { return false };
        if !squadron.detach_persisted(epoch, revision) { return false; }
    }
    system.fighter_recall.remove(&ship);
    if !system.cancel_combat_transition(ship, token, membership) { return false; }
    system.lose_control(ship);
    system.command(ship, move |ball, stamp, _| { ball.stop(); vec![super::event(stamp, "Stop", vec![marshal::Value::Int(ship)])] });
    true
}

/// Adopt only the detached rows read after the parent's proven loss commit.
/// All children are checked before any live state is changed.
pub(crate) fn apply_controller_loss(
    system: &mut super::System, parent: i64, token: u64, generation: u64,
    detached: &[(std::sync::Arc<super::combat::squadron::InstallIdentity>, u64, i64, i64)],
) -> bool {
    if system.combat_phase(parent) != Some(super::combat::CombatPhase::Dying { token })
        || system.combat_membership_generation(parent) != Some(generation) { return false; }
    for (identity, membership, epoch, revision) in detached {
        let Some((squadron, _, current)) = system.installed_squadron(identity.item) else { return false };
        let entry = squadron.checkpoint_authority();
        if current != *membership || identity.controller_ship != Some(parent)
            || identity.controller_character.is_none() || identity.tube_flag.is_none()
            || !squadron.identity().is_some_and(|current| std::sync::Arc::ptr_eq(&current, identity))
            || entry.control_epoch.checked_add(1) != Some(*epoch)
            || entry.squadron_revision.checked_add(1) != Some(*revision) { return false; }
    }
    for (identity, _, epoch, revision) in detached {
        let id = identity.item;
        let record = system.actor_combat.get(&id).expect("checked child");
        let transition = match record.phase {
            super::combat::CombatPhase::Transition { token } => Some((token, record.membership_generation)),
            _ => None,
        };
        if let Some((token, membership)) = transition {
            if !system.cancel_combat_transition(id, token, membership) { return false; }
        }
        let record = system.actor_combat.get_mut(&id).expect("checked child");
        if !record.health.squadron_mut().expect("checked squadron").detach_persisted(*epoch, *revision) { return false; }
        record.fit.strip_to_own_drone(id);
        record.fit_revision = record.fit_revision.saturating_add(1);
        system.lose_control(id);
        system.fighter_recall.remove(&id);
        system.rebase_fitted_outputs(id);
        system.command(id, move |ball, stamp, _| {
            ball.stop(); vec![super::event(stamp, "Stop", vec![marshal::Value::Int(id)])]
        });
    }
    true
}

/// Apply one committed scoop in the actor turn: the frozen transition commits,
/// control ends and the ball leaves the system.
pub(crate) fn apply_scoop(system: &mut super::System, ship: i64, token: u64, membership: u64) -> bool {
    if custody_pending_loss(system, ship, token, membership) != Some(false) { return false; }
    system.fighter_recall.remove(&ship);
    if !system.commit_combat_transition(ship, token) { return false; }
    system.remove_control(ship);
    system.remove_ball(ship).is_some()
}
/// Remove the frozen combat record after the durable terminal result. The ball
/// is already gone; this commits the matching transition instead of thawing it.
pub(crate) fn release_terminal_return(
    system: &mut super::System, ship: i64, token: u64, membership: u64, contact: u64,
    ball: super::system::observers::BallToken,
) -> bool {
    if system.ball_token_current(ball) || system.ball(ship).is_some() { return false; }
    let Some(record) = system.actor_combat.get(&ship) else { return false; };
    if record.membership_generation != membership || record.phase != (super::combat::CombatPhase::Transition { token }) { return false; }
    if system.owns_contact(ship, contact) && !system.release_contact(ship, contact) { return false; }
    system.fighter_recall.remove(&ship);
    system.remove_control(ship);
    system.commit_combat_transition(ship, token)
}

impl super::System {
    pub(crate) fn admit_squadron(&self, ship: i64, placement: SquadronPlacement) -> Result<SquadronAdmission, InstallRefusal> {
        if self.actor_combat.contains_key(&ship) { return Err(InstallRefusal::Occupied); }
        let membership = match placement {
            #[cfg(all(test, any(feature = "tests-combat", feature = "tests-space")))]
            SquadronPlacement::ExistingPersistent => self.persistent_generation(ship).ok_or(InstallRefusal::MembershipUnavailable)?,
            SquadronPlacement::FreshPersistent => self.snapshot_generation.checked_add(1).ok_or(InstallRefusal::MembershipUnavailable)?,
        };
        Ok(SquadronAdmission { item: ship, membership })
    }
    pub(crate) fn install_squadron(&mut self, admission: SquadronAdmission, mut prepared: PreparedSquadron) -> SquadronReceipt {
        let installation = crate::space::targeting::next_generation();
        prepared.squadron.install(installation);
        let stack = i64::try_from(prepared.squadron.members().len()).unwrap_or(0);
        self.actor_combat.insert(admission.item, super::combat::ActorCombatRecord {
            _ship_pin: self.ship_locks.as_ref().map(|registry| registry.pin(admission.item)),
            health: super::combat::Health::Squadron(prepared.squadron), fit: prepared.fit, fit_key: prepared.key, fit_revision: 0, membership_generation: admission.membership,
            body_source_generation: None, source_sequence: 0, assembly: None, revision: 1, saved_revision: 1, character_timer: None, contributions: std::collections::HashMap::new(),
            phase: super::combat::CombatPhase::Live, pending: None, member_loss: None, member_loss_queue: Vec::new(), stack, loaded: std::collections::HashMap::new(), spool_readouts: Vec::new(),
            modules: Default::default(),
            reactive_armor: None, law: super::combat::law::LawSlot::unavailable(),
        });
        SquadronReceipt { item: admission.item, membership: admission.membership, installation }
    }
}
fn replay(system: &super::System, slot: &InstallSlot) -> Result<(), InstallRefusal> {
    let receipt = slot.installed.as_ref().ok_or(InstallRefusal::ReceiptMismatch)?;
    let token = system.ball_token_current(receipt.token);
    let control = system.control_snapshot(receipt.item).ok_or(InstallRefusal::ReceiptMismatch)?;
    let Some((squadron, key, membership)) = system.installed_squadron(receipt.item) else { return Err(InstallRefusal::ReceiptMismatch); };
    let Some(identity) = squadron.identity() else { return Err(InstallRefusal::ReceiptMismatch); };
    let members_match = identity.members.iter().flatten().all(|expected| squadron.members().iter().any(|member| member.ordinal == expected.ordinal && member.roster_generation == expected.roster_generation && member.incarnation == expected.incarnation));
    if !token || control != receipt.control || membership != receipt.membership || squadron.installation() != Some(receipt.installation) || key != infinity_dogma::Key::Drone(identity.item) || !std::sync::Arc::ptr_eq(&identity, &receipt.identity) || !members_match { return Err(InstallRefusal::ReceiptMismatch); }
    Ok(())
}

#[cfg(all(test, any(feature = "tests-combat", feature = "tests-effects", feature = "tests-services", feature = "tests-ships", feature = "tests-slash", feature = "tests-space")))]
pub(crate) mod tests;
