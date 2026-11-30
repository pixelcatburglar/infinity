//! Actor-owned deployable phase lifecycle: one field generation per classic
//! deployment, and the modern depot's activation and shield reinforcement.
//! A replacement deployment gets a new Arc. A callback must name the deployment,
//! the operation revision and the expected resulting phase; an older operation
//! of the same deployment cannot complete it. A terminal reservation also owns
//! the combat transition token and the frozen persistence input. Its lifecycle
//! revision is not the combat condition revision, and a checkpoint clears only
//! the exact pair it wrote.
//! Cold restoration admits only canonical stable survivors before scene publication;
//! overdue and transitional lifecycle phases remain owned by their phase handler.
#[path = "deployables/persistence.rs"]
pub(crate) mod persistence;
#[path = "deployables/reinforcement.rs"]
pub(crate) mod reinforcement;
#[path = "deployables/loading.rs"]
mod loading;
#[path = "deployables/tractor.rs"]
pub(crate) mod tractor;
#[path = "deployables/cyno.rs"]
mod cyno;
#[path = "deployables/placement.rs"]
mod placement;
use crate::services::effects::projection::ProjectionSource;
use std::collections::HashMap;
use std::sync::{atomic::AtomicBool, Arc};
use super::System;

/// Canonical condition and position captured with one terminal reservation.
#[derive(Clone, Debug)]
pub(crate) struct TerminalCapture {
    pub position: [f64; 3],
    pub position_generation: u64,
    pub previous_position: [f64; 3],
    pub membership: u64,
    pub condition_revision: u64,
    pub condition_saved_revision: u64,
    pub shield: f64,
    pub armor_damage: f64,
    pub hull_damage: f64,
    pub sampled_at: i64,
}

/// One durable lifecycle projection: phase and its absolute times.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Lifecycle {
    pub phase: &'static str,
    pub phase_started_at: i64,
    pub phase_ready_at: i64,
    pub expires_at: i64,
    pub last_interaction_at: i64,
    pub revision: i64,
}

/// The pieces one terminal admission owns: combat token, deployment field Arc,
/// condition/position capture and the lifecycle projections prepare reconciles.
pub(crate) struct Admission {
    pub deployment_id: i64,
    pub epoch: i64,
    pub saved: Lifecycle,
    pub current: Lifecycle,
    pub saved_revision: i64,
    pub operation: i64,
    pub combat: u64,
    pub field: Arc<AtomicBool>,
    pub capture: TerminalCapture,
}

/// The typed facts one admitted modern depot needs inside the actor. The SDE
/// definition stays the startup authority; admission carries only the values
/// the lifecycle mechanics consume so no per-hit path reloads them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DepotProfile {
    /// Surface range the owner may open and move cargo within.
    pub access_range_m: f64,
    /// Surface range the owner may refit at.
    pub fitting_range_m: f64,
    /// `activate.durationSeconds`: the deploying countdown the client shows.
    pub activate_seconds: i64,
    /// `reinforce.durationSeconds`: the countdown a qualifying hit arms.
    pub reinforce_seconds: i64,
}

impl DepotProfile {
    pub(crate) fn of(definition: &infinity_sde::space_components::DepotDefinition) -> Self {
        Self {
            access_range_m: definition.access_range_m,
            fitting_range_m: definition.fitting_range_m,
            activate_seconds: definition.activate_seconds,
            reinforce_seconds: definition.reinforce_seconds,
        }
    }
}

/// One accepted manual Anchor/Lift intent, owned until its outcome is settled.
/// `target` is the actor's current projection when the intent was accepted (a
/// dirty automatic completion may be ahead of `saved`); `candidate` is the
/// durable projection acceptance commits.
#[derive(Clone)]
pub(crate) struct PhaseClaim {
    pub item_id: i64,
    pub location_id: i64,
    pub owner_id: i64,
    pub deployment_id: i64,
    pub operation: i64,
    pub saved: Lifecycle,
    pub target: Lifecycle,
    pub candidate: Lifecycle,
    pub epoch: i64,
    pub field: Arc<AtomicBool>,
    pub capture: TerminalCapture,
    pub to_phase: &'static str,
}

/// One live deployment the actor has admitted.
pub(crate) struct Deployable {
    pub deployment_id: i64,
    /// Durable epoch admitted with the lifecycle row.
    pub epoch: i64,
    /// Durable projection last acknowledged by a joint write.
    pub saved: Lifecycle,
    /// Projection the actor currently owns; may be one automatic completion ahead
    /// of `saved` until the snapshot writer acknowledges it.
    pub current: Lifecycle,
    pub radius_m: f64,
    pub anchor_delay_ms: i64,
    pub decay_seconds: i64,
    /// Typed profile for a modern depot; absent for a classic deployment.
    pub depot: Option<DepotProfile>,
    pub(crate) tractor: Option<tractor::AutomaticTractor>,
    cyno: Option<cyno::CynoSource>,
    pub policy_namespace: String,
    pub policy_version: String,
    pub generation: Arc<AtomicBool>,
    /// The running phase operation's presentation, retired at its completion.
    fx: Option<FxOp>,
    claim: Option<PhaseClaim>,
    terminal: Option<TerminalHold>,
}
impl Deployable {
    /// A phase claim or terminal already owns this root's lifecycle: a new
    /// access proof treats the row as owned, never as open.
    pub(crate) fn lifecycle_owned(&self) -> bool {
        self.claim.is_some() || self.terminal.is_some()
    }
}

/// One accepted AnchorDrop/AnchorLift presentation. Its stop timer belongs to
/// the shared current-effect record and retires with that generation.
struct FxOp {
    generation: Arc<AtomicBool>,
}

struct TerminalHold {
    operation: i64,
    saved_revision: i64,
    epoch: i64,
    combat: u64,
    field: Arc<AtomicBool>,
    capture: TerminalCapture,
    /// First selected User refusal for this exact operation, kept so a lost
    /// abort result never lets a later recovery restart the business request.
    refusal: Option<(String, Vec<(String, marshal::Value)>)>,
    /// A destruction holds the frozen lethal pending instead of a fresh
    /// transition: finalization retires the Dying record, not a Transition.
    dying: bool,
}

#[derive(Default)]
pub(super) struct Deployables {
    by_item: HashMap<i64, Deployable>,
    inhibitors: std::collections::HashSet<i64>,
}

/// One pure readiness fold shared by the live actor and cold loading. Returns the
/// stable projection only when the deadline is due and the stable phase has
/// not already expired; an unanchoring lift may complete after the old expiry.
/// Depot activation and reinforcement exits fold to `active` the same way, and
/// the caller applies their condition side effect when it owns the record.
pub(crate) fn fold_ready(current: Lifecycle, now: i64) -> Option<Lifecycle> {
    let phase = match current.phase {
        "anchoring" => "anchored",
        "unanchoring" => "unanchored",
        "deploying" => crate::services::ship::deployables::PHASE_ACTIVE,
        "reinforced" => crate::services::ship::deployables::PHASE_ACTIVE,
        _ => return None,
    };
    if now < current.phase_ready_at { return None; }
    if matches!(phase, "anchored" | "active") && now >= current.expires_at { return None; }
    let revision = current.revision.checked_add(1)?;
    Some(Lifecycle { phase, phase_started_at: current.phase_ready_at, revision, ..current })
}

/// Shared condition/position capture for one terminal admission. `record` is a
/// live combat snapshot for Scoop/expiry and the frozen lethal snapshot for a
/// destruction.
fn terminal_capture(record: &super::combat::ActorConditionSnapshot, position: [f64; 3], position_generation: u64, previous_position: [f64; 3]) -> Option<TerminalCapture> {
    let condition = record.single()?;
    let max = condition.stats.max;
    let now = condition.now;
    Some(TerminalCapture {
        position, position_generation, previous_position, membership: record.generation,
        condition_revision: record.revision, condition_saved_revision: record.saved_revision,
        shield: now[0], armor_damage: max[1] - now[1], hull_damage: max[2] - now[2], sampled_at: condition.shield_at,
    })
}
impl System {
    /// Admit a deployment. A different deployment id replaces the Arc.
    pub(crate) fn admit_deployable(
        &mut self, item: i64, deployment_id: i64, epoch: i64,
        saved: Lifecycle, current: Lifecycle, radius_m: f64,
        anchor_delay_ms: i64, decay_seconds: i64,
        policy_namespace: String, policy_version: String, depot: Option<DepotProfile>,
    ) -> Arc<AtomicBool> {
        let generation = match self.deployables.by_item.get(&item) {
            Some(row) if row.deployment_id == deployment_id => row.generation.clone(),
            _ => Arc::new(AtomicBool::new(false)),
        };
        self.deployables.by_item.insert(item, Deployable {
            deployment_id, epoch, saved, current, radius_m, anchor_delay_ms, decay_seconds, depot, tractor: None, cyno: None,
            policy_namespace, policy_version, generation: generation.clone(), fx: None, claim: None, terminal: None,
        });
        self.arm_depot_deadline(item, deployment_id);
        generation
    }
    /// Item ids admitted as deployables, copied so a later mutable snapshot can borrow them.
    pub(crate) fn deployables_ids(&self) -> Vec<i64> {
        self.deployables.by_item.keys().copied().collect()
    }
    pub(crate) fn deployable(&self, item: i64) -> Option<&Deployable> { self.deployables.by_item.get(&item) }

    pub(crate) fn depot_drop_position(
        &self, ship: i64, depot_group: i32, definition: &infinity_sde::space_components::DepotDefinition, depot_radius_m: f64,
    ) -> Option<[f64; 3]> {
        use infinity_core::consts::{GROUP_CONTROL_TOWER, GROUP_STARGATE, GROUP_STATION, TYPE_ESS, TYPE_MOON_MINING_BEACON};
        self.component_drop_position(ship, depot_radius_m, definition.deploy_range_m,
            &[(depot_group, definition.own_group_m), (GROUP_STARGATE, definition.stargates_stations_m),
                (GROUP_STATION as i32, definition.stargates_stations_m), (GROUP_CONTROL_TOWER, definition.control_tower_m)],
            &[(TYPE_MOON_MINING_BEACON, definition.moon_beacon_m), (TYPE_ESS, definition.ess_m)])
    }

    /// Accept one manual phase intent. The reserved operation is the exact
    /// accepted current revision plus one; the claim freezes the durability
    /// projection and the captured condition/position so the outcome cannot be
    /// lost before it is written. It does not take a combat transition token:
    /// no terminal will commit one back to Live.
    pub(crate) fn claim_phase(
        &mut self, item: i64, deployment_id: i64, epoch: i64,
        from_phase: &'static str, to_phase: &'static str, accepted_at: i64,
    ) -> Option<PhaseClaim> {
        let (saved, target, anchor_delay_ms, decay_seconds) = {
            let row = self.deployables.by_item.get(&item)?;
            if row.claim.is_some() || row.terminal.is_some() || row.deployment_id != deployment_id
                || row.epoch != epoch || row.current.phase != from_phase { return None; }
            (row.saved, row.current, row.anchor_delay_ms, row.decay_seconds)
        };
        let operation = target.revision.checked_add(1)?;
        // Both manual phases extend life. A request at or past the old expiry
        // is refused; the new expiry is checked max(old, accepted+decay).
        if accepted_at >= target.expires_at { return None; }
        let (position, position_generation, previous_position, owner_id) = {
            let ball = self.ball(item)?;
            if !ball.pos.iter().all(|coordinate| coordinate.is_finite()) { return None; }
            let &(generation, previous) = self.snapshot_positions.get(&item)?;
            (ball.pos, generation, previous, ball.owner_id)
        };
        let snapshot = self.combat_condition_snapshot(item)?;
        let capture = terminal_capture(&snapshot, position, position_generation, previous_position)?;
        let delay = infinity_core::time::filetime_ticks_from_ms(anchor_delay_ms as f64);
        let phase_ready_at = accepted_at.checked_add(delay)?;
        let decay_ticks = decay_seconds.checked_mul(infinity_core::consts::FILETIME_SECOND)?;
        let proposed_expiry = accepted_at.checked_add(decay_ticks)?;
        let candidate = Lifecycle {
            phase: to_phase,
            phase_started_at: accepted_at,
            phase_ready_at,
            expires_at: target.expires_at.max(proposed_expiry),
            last_interaction_at: target.last_interaction_at.max(accepted_at),
            revision: operation,
        };
        let claim = PhaseClaim {
            item_id: item, location_id: self.id, owner_id, deployment_id, operation, saved, target, candidate, epoch,
            field: self.deployables.by_item.get(&item)?.generation.clone(), capture,
            to_phase,
        };
        self.deployables.by_item.get_mut(&item)?.claim = Some(claim.clone());
        Some(claim)
    }

    /// Release one unaccepted claim (a pre-commit failure) without touching `current`.
    pub(crate) fn release_phase_claim(&mut self, item: i64, deployment_id: i64) -> bool {
        let Some(row) = self.deployables.by_item.get_mut(&item) else { return false };
        if row.deployment_id != deployment_id || row.claim.is_none() { return false; }
        row.claim = None;
        true
    }

    /// Publish one committed manual claim. The durable acceptance already wrote
    /// `candidate`, so both projections become it. D1: a Lift acceptance stops
    /// the old field immediately; an Anchor awaits the stable readiness deadline.
    pub(crate) fn complete_phase_claim(
        &mut self, item: i64, deployment_id: i64, operation: i64, generation: &Arc<AtomicBool>, to_phase: &'static str,
    ) -> bool {
        let claim = {
            let Some(row) = self.deployables.by_item.get(&item) else { return false };
            if row.deployment_id != deployment_id || !Arc::ptr_eq(&row.generation, generation) { return false; }
            let Some(claim) = row.claim.as_ref() else { return false };
            if claim.operation != operation || claim.to_phase != to_phase { return false; }
            claim.clone()
        };
        if to_phase == "unanchoring" {
            let field = claim.field.clone();
            self.end_interdiction(item, &field);
        }
        // Publication runs through the stamped action queue: the accepted phase
        // is never free, whatever the incoming projection was.
        self.command(item, move |ball, stamp, _| {
            ball.free = false;
            vec![crate::space::event(stamp, "SetBallFree", vec![marshal::Value::Int(item), marshal::Value::Int(0)])]
        });
        // Presentation of the accepted drop/lift, a fresh generation per phase
        // operation; the superseded operation's own records retire first, and a
        // missing graph is not a reason to undo the committed phase.
        self.retire_deployable_fx(item);
        let type_id = self.ball(item).map(|ball| ball.type_id).unwrap_or(0);
        let delay_ms = self.deployables.by_item.get(&item).map(|row| row.anchor_delay_ms).unwrap_or(0);
        let fx = Arc::new(AtomicBool::new(false));
        let guid = if to_phase == "anchoring" { "effects.AnchorDrop" } else { "effects.AnchorLift" };
        let published = delay_ms > 0
            && self.begin_fx_activation(ProjectionSource::Module(item), item, None, fx.clone())
            && self.publish_module_fx(ProjectionSource::Module(item), &fx, crate::space::system::presentation::ModuleFx {
                module: crate::space::FxModule::Item { item: Some(item), type_id },
                guid: guid.into(), charge: None, offensive: false,
                duration_ms: delay_ms as f64, repeat: 0,
                graphic_info: marshal::Value::Dict(vec![]),
            }, true, crate::space::system::presentation::FxRetention::Current);
        let fx_op = if published {
            Some(FxOp { generation: fx })
        } else {
            self.retire_fx_activation(ProjectionSource::Module(item), &fx);
            None
        };
        let Some(row) = self.deployables.by_item.get_mut(&item) else { return false };
        row.fx = fx_op;
        row.saved = claim.candidate;
        row.current = claim.candidate;
        row.claim = None;
        true
    }

    /// Retire one phase operation's presentation. The shared current-effect
    /// record stops its own timer with this generation.
    fn retire_deployable_fx(&mut self, item: i64) {
        let Some(fx) = self.deployables.by_item.get_mut(&item).and_then(|row| row.fx.take()) else { return };
        self.retire_fx_activation(ProjectionSource::Module(item), &fx.generation);
    }

    pub(crate) fn fold_due(&mut self, item: i64, deployment_id: i64, operation: i64) -> bool {
        let now = infinity_core::time::filetime_now();
        let (radius, current, adopted) = {
            let Some(row) = self.deployables.by_item.get(&item) else { return false };
            if row.deployment_id != deployment_id || row.terminal.is_some() { return false; }
            match row.claim.as_ref() {
                Some(claim) if claim.operation == operation => (row.radius_m, claim.candidate, true),
                Some(_) => return false,
                // A depot transition is owned by its deadline, not the entry
                // revision: a renewal may advance the revision while the same
                // activation or reinforcement countdown still stands.
                None if row.current.revision == operation
                    || (row.current.revision > operation && matches!(row.current.phase,
                        crate::services::ship::deployables::PHASE_DEPLOYING
                            | crate::services::ship::deployables::PHASE_REINFORCED))
                    => (row.radius_m, row.current, false),
                None => return false,
            }
        };
        let Some(next) = fold_ready(current, now) else { return false };
        // A reinforcement exit zeroes the shield at its original deadline and
        // recharges naturally from there; it commits only with the fold.
        if current.phase == crate::services::ship::deployables::PHASE_REINFORCED
            && next.phase == crate::services::ship::deployables::PHASE_ACTIVE
            && !self.exit_reinforcement(item, current.phase_ready_at) { return false; }
        let Some(field) = self.deployables.by_item.get(&item).map(|row| row.generation.clone()) else { return false };
        if next.phase == "anchored" && radius > 0.0 {
            if !self.begin_interdiction(item, item, field, radius) { return false; }
        } else {
            self.end_interdiction(item, &field);
        }
        let Some(row) = self.deployables.by_item.get_mut(&item) else { return false };
        if adopted { row.saved = current; }
        row.current = next;
        row.claim = None;
        if matches!(current.phase, crate::services::ship::deployables::PHASE_DEPLOYING
            | crate::services::ship::deployables::PHASE_REINFORCED) {
            self.publish_depot_component(item, &next);
            self.publish_cyno_beacon(item, &next);
        }
        if radius == 0.0 && matches!(next.phase, "anchored" | "unanchored") {
            self.command(item, move |ball, stamp, _| {
                ball.free = next.phase == "unanchored";
                vec![crate::space::event(stamp, "SetBallFree", vec![marshal::Value::Int(item), marshal::Value::Int(i64::from(ball.free))])]
            });
        }
        true
    }

    /// Reserve one terminal and its combat transition together.
    /// `saved_revision` is the durable revision; `operation` is the reserved identity.
    /// The actor's `current` may be one automatic completion ahead of `saved`; the
    /// terminal still writes from the acknowledged revision.
    pub(crate) fn reserve_terminal(&mut self, item: i64, deployment_id: i64, saved_revision: i64, operation: i64, epoch: i64, from_phase: &'static str) -> Option<(u64, Arc<AtomicBool>, TerminalCapture)> {
        let row = self.deployables.by_item.get(&item)?;
        if row.claim.is_some() || row.terminal.is_some() || row.deployment_id != deployment_id || row.epoch != epoch
            || row.tractor.as_ref().is_some_and(|tractor| tractor.in_flight) || row.saved.revision != saved_revision || row.saved.phase != from_phase
            || row.current.phase != from_phase || operation <= saved_revision { return None; }
        let (position, position_generation, previous_position) = {
            let ball = self.ball(item)?;
            if !ball.pos.iter().all(|coordinate| coordinate.is_finite()) { return None; }
            let &(generation, previous) = self.snapshot_positions.get(&item)?;
            (ball.pos, generation, previous)
        };
        self.actor_combat.get(&item)?.health.single()?;
        let (token, snapshot) = self.begin_combat_transition(item)?;
        let capture = terminal_capture(&snapshot, position, position_generation, previous_position)?;
        let field = self.deployables.by_item.get(&item)?.generation.clone();
        let row = self.deployables.by_item.get_mut(&item)?;
        row.terminal = Some(TerminalHold { operation, saved_revision, epoch, combat: token, field: field.clone(), capture: capture.clone(), refusal: None, dying: false });
        self.stop_automatic_tractor(item);
        Some((token, field, capture))
    }

    /// Reserve one expiry terminal: a due deadline claims its own combat
    /// transition and freezes the current projections. Any committed phase is
    /// admissible; a dirty automatic completion is settled by the shared writer
    /// before the pending envelope claims the next revision.
    pub(crate) fn reserve_expiry(&mut self, item: i64, deployment_id: i64, expires_at: i64, epoch: i64) -> Option<Admission> {
        let (saved, current, saved_revision) = {
            let row = self.deployables.by_item.get(&item)?;
            if row.claim.is_some() || row.terminal.is_some() || row.tractor.as_ref().is_some_and(|tractor| tractor.in_flight) || row.deployment_id != deployment_id || row.epoch != epoch
                || row.current.expires_at != expires_at || expires_at > infinity_core::time::filetime_now()
                || !matches!(row.saved.phase, "unanchored" | "anchoring" | "anchored" | "unanchoring" | "deploying" | "active" | "reinforced")
                || !matches!(row.current.phase, "unanchored" | "anchoring" | "anchored" | "unanchoring" | "deploying" | "active" | "reinforced") { return None; }
            (row.saved, row.current, row.saved.revision)
        };
        let operation = current.revision.checked_add(1)?;
        let (position, position_generation, previous_position) = {
            let ball = self.ball(item)?;
            if !ball.pos.iter().all(|coordinate| coordinate.is_finite()) { return None; }
            let &(generation, previous) = self.snapshot_positions.get(&item)?;
            (ball.pos, generation, previous)
        };
        self.actor_combat.get(&item)?.health.single()?;
        let (token, snapshot) = self.begin_combat_transition(item)?;
        let capture = terminal_capture(&snapshot, position, position_generation, previous_position)?;
        let field = self.deployables.by_item.get(&item)?.generation.clone();
        let row = self.deployables.by_item.get_mut(&item)?;
        row.terminal = Some(TerminalHold { operation, saved_revision, epoch, combat: token, field: field.clone(), capture: capture.clone(), refusal: None, dying: false });
        self.stop_automatic_tractor(item);
        Some(Admission { deployment_id, epoch, saved, current, saved_revision, operation, combat: token, field, capture })
    }
    /// Start one due expiry through the shared terminal owner. The reservation
    /// is the same claim Scoop uses; a missing worker releases it.
    pub(crate) fn begin_expiry(&mut self, item: i64, deployment_id: i64, expires_at: i64, epoch: i64) -> bool {
        let Some(admission) = self.reserve_expiry(item, deployment_id, expires_at, epoch) else { return false };
        let Some(world) = self.combat_world() else {
            self.abort_terminal(item, deployment_id, admission.operation, epoch, admission.combat);
            return false;
        };
        let ball = match self.ball(item) {
            Some(ball) => ball,
            None => {
                self.abort_terminal(item, deployment_id, admission.operation, epoch, admission.combat);
                return false;
            }
        };
        let (type_id, owner_id) = (i64::from(ball.type_id), ball.owner_id);
        let row = match self.deployables.by_item.get(&item) {
            Some(row) => row,
            None => return false,
        };
        let (namespace, version) = (row.policy_namespace.clone(), row.policy_version.clone());
        let fact = crate::services::ship::deployables::terminal::TerminalFact {
            deployment_id, item_id: item, operation_revision: admission.operation,
            format_version: infinity_storage::dao::items::space_items::TERMINAL_FORMAT_VERSION,
            terminal_kind: "Expired".into(), type_id, source_owner_id: owner_id, source_location_id: self.id,
            source_flag_id: 0, policy_namespace: namespace, policy_version: version,
            occurred_at: infinity_core::time::filetime_now(), actor_character_id: None,
            destination_owner_id: None, destination_location_id: None, destination_flag_id: None,
            expected_expires_at: Some(expires_at), cargo: Vec::new(), can: None,
            report: None,
        };
        let reserved = crate::services::ship::deployables::terminal::Reservation {
            fact, saved_revision: admission.saved_revision, expected_epoch: epoch,
            phase: admission.current.phase.into(), expires_at, saved: admission.saved, current: admission.current,
            combat_token: admission.combat, capture: admission.capture.clone(), generation: admission.field.clone(),
            position_version: String::new(),
        };
        let callback = std::sync::Arc::new({
            let (world, reserved) = (world.clone(), reserved.clone());
            move || -> crate::space::NpcFuture {
                let (world, reserved) = (world.clone(), reserved.clone());
                Box::pin(async move {
                    let db = world.db().clone();
                    let sde = world.sde().clone();
                    if let Err(error) = crate::services::ship::deployables::terminal::owner::run_candidate(&db, &world, &sde, reserved).await {
                        tracing::warn!(target: "infinity_server::space::system::deployables", error = ?error, "deployable expiry retained");
                    }
                })
            }
        });
        if !self.mark_pending_transition(item, admission.combat, admission.capture.membership, callback.clone()) {
            self.abort_terminal(item, deployment_id, admission.operation, epoch, admission.combat);
            return false;
        }
        if !self.try_defer(callback()) {
            self.abort_terminal(item, deployment_id, admission.operation, epoch, admission.combat);
            return false;
        }
        true
    }

    /// Claim one frozen lethal outcome as this deployment's terminal. The first
    /// lethal already owns the combat pending: the hold binds its dying token
    /// and generation instead of opening a fresh transition. An existing hold
    /// for the same lethal is the surviving owner and is returned again.
    pub(crate) fn claim_destroyed(&mut self, item: i64, deployment_id: i64) -> Option<Admission> {
        self.stop_automatic_tractor(item);
        let (epoch, saved, current) = {
            let row = self.deployables.by_item.get(&item)?;
            if row.claim.is_some() || row.tractor.as_ref().is_some_and(|tractor| tractor.in_flight) || row.deployment_id != deployment_id { return None; }
            (row.epoch, row.saved, row.current)
        };
        let (token, generation) = {
            let record = self.actor_combat.get(&item)?;
            match record.pending.as_ref()? {
                super::combat::PendingCombat::Dying { token, generation, .. }
                    if record.phase == (super::combat::CombatPhase::Dying { token: *token }) => (*token, *generation),
                _ => return None,
            }
        };
        self.cyno_beacon_departure(item);
        if let Some(hold) = self.deployables.by_item.get(&item).and_then(|row| row.terminal.as_ref()) {
            if hold.dying && hold.combat == token && hold.capture.membership == generation {
                return Some(Admission {
                    deployment_id, epoch, saved, current, saved_revision: hold.saved_revision,
                    operation: hold.operation, combat: token, field: hold.field.clone(), capture: hold.capture.clone(),
                });
            }
            return None;
        }
        let operation = current.revision.checked_add(1)?;
        let (position, position_generation, previous_position) = {
            let ball = self.ball(item)?;
            if !ball.pos.iter().all(|coordinate| coordinate.is_finite()) { return None; }
            let &(generation, previous) = self.snapshot_positions.get(&item)?;
            (ball.pos, generation, previous)
        };
        let snapshot = self.combat_condition_snapshot(item)?;
        let capture = TerminalCapture {
            membership: generation,
            ..terminal_capture(&snapshot, position, position_generation, previous_position)?
        };
        let field = self.deployables.by_item.get(&item)?.generation.clone();
        let row = self.deployables.by_item.get_mut(&item)?;
        row.terminal = Some(TerminalHold { operation, saved_revision: saved.revision, epoch, combat: token, field: field.clone(), capture: capture.clone(), refusal: None, dying: true });
        Some(Admission { deployment_id, epoch, saved, current, saved_revision: saved.revision, operation, combat: token, field, capture })
    }
    pub(crate) fn terminal_claim(&self, item: i64, deployment_id: i64, operation: i64) -> Option<(i64, i64, u64, Arc<AtomicBool>, TerminalCapture)> {
        let row = self.deployables.by_item.get(&item)?;
        let hold = row.terminal.as_ref()?;
        (row.deployment_id == deployment_id && hold.operation == operation)
            .then(|| (hold.saved_revision, hold.epoch, hold.combat, hold.field.clone(), hold.capture.clone()))
    }
    /// Record the first selected User refusal for one exact hold, before the
    /// abort transaction may run. A later proof or transport error cannot
    /// replace it.
    pub(crate) fn mark_terminal_refusal(
        &mut self, item: i64, deployment_id: i64, operation: i64, epoch: i64, combat: u64,
        generation: &Arc<AtomicBool>, refusal: (String, Vec<(String, marshal::Value)>),
    ) -> bool {
        let Some(row) = self.deployables.by_item.get_mut(&item) else { return false };
        if row.deployment_id != deployment_id { return false; }
        let Some(hold) = row.terminal.as_mut() else { return false };
        if hold.operation != operation || hold.epoch != epoch || hold.combat != combat || !Arc::ptr_eq(&hold.field, generation) { return false; }
        if hold.refusal.is_none() { hold.refusal = Some(refusal); }
        true
    }
    /// The selected refusal of one exact hold, if any.
    pub(crate) fn terminal_refusal(&self, item: i64, deployment_id: i64, operation: i64) -> Option<(String, Vec<(String, marshal::Value)>)> {
        let row = self.deployables.by_item.get(&item)?;
        if row.deployment_id != deployment_id { return None; }
        let hold = row.terminal.as_ref()?;
        if hold.operation != operation { return None; }
        hold.refusal.clone()
    }
    /// Take one parked exact claim for scheduler recovery. It stays owned by the
    /// original native or callback executor while that work is in flight, so a
    /// job cannot consume the witness of an active executor.
    pub(crate) fn acquire_parked_terminal(&mut self, item: i64, deployment_id: i64, operation: i64) -> Option<(i64, i64, u64, Arc<AtomicBool>, TerminalCapture)> {
        let (claim, membership) = {
            let row = self.deployables.by_item.get(&item)?;
            if row.deployment_id != deployment_id { return None; }
            let hold = row.terminal.as_ref()?;
            if hold.operation != operation { return None; }
            ((hold.saved_revision, hold.epoch, hold.combat, hold.field.clone(), hold.capture.clone()), hold.capture.membership)
        };
        let record = self.actor_combat.get_mut(&item)?;
        match record.pending.as_mut() {
            Some(crate::space::combat::PendingCombat::Transition { token, generation, in_flight, .. })
                | Some(crate::space::combat::PendingCombat::Dying { token, generation, in_flight, .. })
                if *token == claim.2 && *generation == membership => {
                if *in_flight { return None; }
                *in_flight = true;
                Some(claim)
            }
            _ => None,
        }
    }
    /// Minimal released determination for a job whose exact abort cut or receipt
    /// is proven but which no longer finds this operation's claim. Any remaining
    /// terminal hold, including a new operation's claim, keeps it unresolved.
    pub(crate) fn terminal_released(&self, item: i64, deployment_id: i64, _operation: i64, revision: i64) -> bool {
        let Some(row) = self.deployables.by_item.get(&item) else { return true };
        if row.terminal.is_some() { return false; }
        if row.deployment_id != deployment_id { return true; }
        row.current.revision == revision
    }
    /// Captured identity a periodic snapshot must recheck before writing health or position.
    /// Item keys come from the independently observed version map, so this does not collect
    /// another inventory. Complete guarded coverage stays with the caller.
    pub(crate) fn deployable_snapshot(&mut self, versions: &std::collections::HashMap<i64, String>) -> Vec<persistence::EligibleRoot> {
        let mut roots = Vec::with_capacity(versions.len());
        for (&item, version) in versions {
            if version.is_empty() { continue; }
            let version = version.clone();
            let Some(row) = self.deployables.by_item.get(&item) else { continue };
            let Some(ball) = self.ball(item) else { continue };
            if !ball.pos.iter().all(|coordinate| coordinate.is_finite()) { continue; }
            let Some(&(position_generation, previous_position)) = self.snapshot_positions.get(&item) else { continue };
            let (deployment_id, saved, current, epoch, owner_id, type_id, position) =
                (row.deployment_id, row.saved, row.current, row.epoch, ball.owner_id, ball.type_id, ball.pos);
            if self.actor_combat.get(&item).is_none_or(|record| !matches!(record.phase, crate::space::combat::CombatPhase::Live)) { continue; }
            let Some(snapshot) = self.combat_condition_snapshot(item) else { continue };
            let Some(condition) = snapshot.single() else { continue };
            let at = self.combat_observed_time();
            if snapshot.item_id != item { continue; }
            let dirty = self.capture_dirty_condition(item, true, at);
            let dirty = dirty.as_ref().and_then(|capture| capture.single());
            let (shield, armor_damage, hull_damage, sampled_at) = match dirty {
                Some(captured) if captured.generation == snapshot.generation && captured.revision == snapshot.revision =>
                    (captured.shield, captured.armor_damage, captured.hull_damage, captured.sampled_at),
                None if snapshot.revision == snapshot.saved_revision => {
                    let dt = at.saturating_sub(condition.shield_at).max(0) as f64 / infinity_core::consts::FILETIME_SECOND as f64;
                    let shield = crate::services::combat::groups_health::recharge(condition.now[0], condition.stats.max[0], condition.stats.shield_tau_ms, dt);
                    (shield, condition.stats.max[1] - condition.now[1], condition.stats.max[2] - condition.now[2], at)
                }
                _ => continue,
            };
            if sampled_at <= 0 { continue; }
            roots.push(persistence::EligibleRoot {
                item_id: item, deployment_id, location_id: self.id, owner_id, flag_id: 0, type_id,
                saved, current,
                saved_condition_revision: snapshot.saved_revision, current_condition_revision: snapshot.revision,
                membership_generation: snapshot.generation, position_generation, previous_position, epoch,
                position, position_version: version, shield, armor_damage, hull_damage, sampled_at,
            });
        }
        roots
    }

    /// Clear one joint checkpoint only when the live deployment, condition and
    /// position baseline still are that capture, and the written result names
    /// the same membership, revisions, epoch and position. Generic condition
    /// acknowledgement never clears a guarded root.
    pub(crate) fn acknowledge_deployable(&mut self, captured: &persistence::EligibleRoot, written: &persistence::WrittenRoot) -> bool {
        let live = self.actor_combat.get(&written.item_id).is_some_and(|record| matches!(record.phase, crate::space::combat::CombatPhase::Live));
        if !live { return false; }
        let matches = self.deployables.by_item.get(&written.item_id).is_some_and(|row| {
            row.deployment_id == captured.deployment_id && row.saved == captured.saved && row.epoch == captured.epoch
                && row.current == captured.current && row.terminal.is_none()
                && written.item_id == captured.item_id && written.deployment_id == captured.deployment_id
                && written.membership_generation == captured.membership_generation
                && written.lifecycle_revision == captured.current.revision
                && written.condition_revision == captured.current_condition_revision
                && written.epoch == captured.epoch && written.position == captured.position
                && written.position_version == captured.position_version
        });
        if !matches { return false; }
        let Some(record) = self.actor_combat.get(&written.item_id) else { return false; };
        if record.saved_revision != captured.saved_condition_revision { return false; }
        let baseline = self.snapshot_positions.get(&written.item_id).copied();
        if baseline != Some((captured.position_generation, captured.previous_position)) { return false; }
        if !self.acknowledge_condition(written.item_id, captured.membership_generation, captured.current_condition_revision) { return false; }
        if let Some((generation, previous)) = self.snapshot_positions.get_mut(&written.item_id) {
            if *generation == captured.position_generation && *previous == captured.previous_position { *previous = captured.position; }
        }
        let Some(row) = self.deployables.by_item.get_mut(&written.item_id) else { return false };
        if row.current != captured.current || row.terminal.is_some() { return false; }
        row.saved = captured.current;
        true
    }
    /// Adopt one committed execution epoch without rewriting the immutable capture.
    pub(crate) fn adopt_terminal_epoch(&mut self, item: i64, deployment_id: i64, operation: i64, old_epoch: i64, next_epoch: i64, combat: u64, generation: &Arc<AtomicBool>) -> bool {
        let Some(row) = self.deployables.by_item.get_mut(&item) else { return false };
        let Some(hold) = row.terminal.as_mut() else { return false };
        if row.deployment_id != deployment_id || hold.operation != operation || hold.epoch != old_epoch || next_epoch <= old_epoch || hold.combat != combat || !Arc::ptr_eq(&hold.field, generation) { return false; }
        hold.epoch = next_epoch;
        row.epoch = next_epoch;
        true
    }

    /// Thaw one proved abort and publish its committed revision and epoch.
    /// The row epoch must be exactly the verified actor epoch plus one, and the
    /// revision exactly the operation plus one; anything else is a conflict.
    pub(crate) fn thaw_terminal(&mut self, item: i64, deployment_id: i64, operation: i64, old_epoch: i64, next_epoch: i64, next_revision: i64, combat: u64, generation: &Arc<AtomicBool>) -> bool {
        let Some(row) = self.deployables.by_item.get(&item) else { return false };
        let Some(hold) = row.terminal.as_ref() else { return false };
        if row.deployment_id != deployment_id || hold.operation != operation || hold.epoch != old_epoch || hold.combat != combat || !Arc::ptr_eq(&hold.field, generation) { return false; }
        let Some(expected_epoch) = old_epoch.checked_add(1) else { return false };
        let Some(expected_revision) = operation.checked_add(1) else { return false };
        if next_epoch != expected_epoch || next_revision != expected_revision { return false; }
        let membership = hold.capture.membership;
        if !self.cancel_combat_transition(item, combat, membership) { return false; }
        let Some(row) = self.deployables.by_item.get_mut(&item) else { return false };
        row.terminal = None;
        row.claim = None;
        let lifecycle = Lifecycle { revision: next_revision, ..row.saved };
        row.saved = lifecycle;
        row.current = lifecycle;
        row.epoch = next_epoch;
        true
    }

    /// Release one terminal only when its operation, epoch and combat token match.
    pub(crate) fn abort_terminal(&mut self, item: i64, deployment_id: i64, revision: i64, epoch: i64, combat: u64) -> bool {
        let Some(row) = self.deployables.by_item.get(&item) else { return false };
        let Some(hold) = row.terminal.as_ref() else { return false };
        if row.deployment_id != deployment_id || hold.operation != revision || hold.epoch != epoch || hold.combat != combat { return false; }
        let membership = hold.capture.membership;
        if !self.cancel_combat_transition(item, combat, membership) { return false; }
        let Some(row) = self.deployables.by_item.get_mut(&item) else { return false };
        row.terminal = None;
        true
    }

    /// Retire the exact reserved incarnation: field Arc first, then the ball and combat record.
    /// A failed combat commit keeps the registration so recovery can retry it.
    pub(crate) fn finalize_terminal(&mut self, item: i64, deployment_id: i64, operation: i64, epoch: i64, combat: u64, generation: &Arc<AtomicBool>) -> bool {
        let Some(row) = self.deployables.by_item.get(&item) else { return false };
        let Some(hold) = row.terminal.as_ref() else { return false };
        if row.deployment_id != deployment_id || hold.operation != operation || hold.epoch != epoch || hold.combat != combat || !Arc::ptr_eq(&hold.field, generation) { return false; }
        let dying = hold.dying;
        let field = generation.clone();
        self.end_interdiction(item, &field);
        let committed = if dying {
            self.actor_combat.get(&item).is_some_and(|record| matches!(record.phase, super::combat::CombatPhase::Dying { token } if token == combat))
                && { self.actor_combat.remove(&item); true }
        } else {
            self.commit_combat_transition(item, combat)
        };
        if !committed { return false; }
        self.cyno_beacon_departure(item);
        self.deployables.by_item.remove(&item);
        self.remove_ball(item);
        true
    }
    /// Retire an intact collected box after its custody transaction committed.
    pub(crate) fn collect_deployable(&mut self, item: i64, deployment: i64, epoch: i64, persistent: u64, membership: u64, combat: u64) -> bool {
        let Some(row) = self.deployables.by_item.get(&item) else { return false };
        if row.deployment_id != deployment || row.epoch != epoch || row.claim.is_some() || row.terminal.is_some()
            || self.persistent_generation(item) != Some(persistent)
            || self.combat_membership_generation(item) != Some(membership)
            || self.combat_phase(item) != Some(super::combat::CombatPhase::Transition { token: combat }) {
            return false;
        }
        if !self.commit_combat_transition(item, combat) { return false; }
        self.cyno_beacon_departure(item);
        self.deployables.by_item.remove(&item);
        self.remove_ball(item);
        true
    }
    /// A clean admitted root may leave with the system. A claim, a dirty
    /// projection or a mismatched combat record still blocks.
    pub(crate) fn deployable_clean(&self, item: i64) -> bool {
        let Some(row) = self.deployables.by_item.get(&item) else { return false };
        row.claim.is_none() && row.terminal.is_none() && row.saved == row.current
            && self.actor_combat.get(&item).is_some_and(|record| matches!(record.phase, super::combat::CombatPhase::Live))
    }
}

#[cfg(all(test, feature = "tests-space"))]
#[path = "deployables/tests.rs"]
mod tests;
