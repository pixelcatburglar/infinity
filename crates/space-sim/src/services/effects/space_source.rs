//! Shared dispatch for actor-owned in-space effect sources.
use std::sync::Arc;
use crate::db::Db;
use infinity_service::call::CallError;
use crate::space::{Ball, System, World, drone::{DroneOrder, DronePhase, DroneSnapshot}};
use super::{EffectKind, parameters::SourceInputs, registry::Effect};

/// An admitted native attempt remains owned even if an async reply is dropped.
/// Actor-resident consumers finish it in place with `finish_in_actor`; `Drop`
/// remains only the fallback that posts the finish to the actor.
pub(crate) struct PreparedCombatAttempt {
    facts: crate::space::combat_facts::CombatSource,
    world: std::sync::Weak<World>,
    system: i64,
    armed: bool,
    activation: Option<(i64, Arc<std::sync::atomic::AtomicBool>)>,
    /// The already-enqueued canonical worker. `Some(offense)` is one accepted
    /// frozen result, including a miss or a fully resisted hit; `None` is
    /// cancellation or refusal. The sender is taken exactly once.
    acceptance: Option<tokio::sync::oneshot::Sender<Option<crate::space::combat::law::AcceptedOffense>>>,
    reserved_offense: Option<crate::space::combat::law::AcceptedOffense>,
    /// Pre-cost Burst receipts aligned with the frozen selection. Empty for
    /// ordinary and missile attempts, so those paths allocate nothing.
    area_receipts: Vec<Option<crate::services::crimewatch::law::CrimeAttempt>>,
}

impl PreparedCombatAttempt {
    pub(crate) fn new(facts: crate::space::combat_facts::CombatSource, world: std::sync::Weak<World>, system: i64) -> Self {
        Self { facts, world, system, armed: true, activation: None, acceptance: None, reserved_offense: None, area_receipts: Vec::new() }
    }

    pub(crate) fn facts(&self) -> crate::space::combat_facts::CombatSource { self.facts }

    pub(crate) fn with_activation(mut self, master: i64, generation: Arc<std::sync::atomic::AtomicBool>) -> Self {
        self.activation = Some((master, generation));
        self
    }

    /// The carried fitted activation, when this attempt has one. Absence means
    /// an NPC or drone source and is not a refusal.
    pub(crate) fn activation_current(&self, s: &System) -> bool {
        let Some((master, generation)) = &self.activation else { return true };
        let Some(ship) = self.facts.context.ship_id else { return false };
        crate::services::combat::state().active.get(master).is_some_and(|active|
            Some(active.char_id) == self.facts.actual_actor_character && !active.forced_inactive && std::sync::Arc::ptr_eq(&active.stop, generation))
            && !s.resident_fit(ship, |fit, _| super::lifecycle::activation_blocked(&fit.dogma, *master)).unwrap_or(true)
    }

    /// Notify the frozen pilot and stop only the activation that launched this attempt.
    pub(crate) fn report_capacity_refusal(&self) {
        let Some(world) = self.world.upgrade() else { return };
        let character = self.facts.actual_actor_character;
        let ship = self.facts.context.ship_id;
        let activation = self.activation.clone();
        world.post(self.system, move |s| {
            if let Some(character) = character {
                s.notify_pilot(character, "OnRemoteMessage", vec![
                    marshal::Value::str(infinity_core::messages::MSG_CUSTOM_NOTIFY),
                    marshal::Value::dict([("notify", marshal::Value::unicode(infinity_core::messages::effects::COMBAT_CAPACITY_FULL))]),
                ]);
            }
            if let (Some(ship), Some((master, generation))) = (ship, activation) {
                if super::lifecycle::force_inactive(master, &generation) {
                    s.fitted_module_active(ship, master, false);
                    s.refresh_projection_target(ship);
                }
            }
        });
    }

    /// Finish this attempt inside the actor turn that already owns it and
    /// disarm. No-op when the attempt was already finished or disarmed; unlike
    /// `Drop` this never goes through `World::post`.
    pub(crate) fn finish_in_actor(&mut self, s: &mut System) {
        if !self.armed { return; }
        s.finish_combat_attempt(&self.facts);
        self.armed = false;
    }

    /// Disarm only after the actor has finished this attempt.
    pub(crate) fn disarm(&mut self) { self.armed = false; }
    pub(crate) fn acceptance_held(&self) -> bool { self.acceptance.is_some() }
    /// Enqueue this attempt's one canonical worker before any irreversible
    /// cost. A later accepted offense reaches this same job; refusal sends
    /// `None`. A second call does not enqueue another job.
    pub(crate) async fn enqueue_canonical(mut self, world: &Arc<World>) -> Result<Self, CallError> {
        if self.acceptance.is_some() { return Ok(self); }
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let owner = world.clone();
        let system = self.system;
        let facts = self.facts;
        let job = Self::canonical_job(receiver, owner, system, facts);
        let accepted = world.with(system, move |s| s.try_defer(job)).await.unwrap_or(false);
        if !accepted {
            return Err(CallError::Internal(anyhow::anyhow!("deferred owner cannot accept the offense")));
        }
        self.acceptance = Some(sender);
        Ok(self)
    }
    pub(crate) async fn canonical_job(receiver: tokio::sync::oneshot::Receiver<Option<crate::space::combat::law::AcceptedOffense>>, world: Arc<World>, system: i64, facts: crate::space::combat_facts::CombatSource) {
        let Ok(Some(offense)) = receiver.await else { return };
        crate::services::crimewatch::law::run_attempt(Some(world), system, facts, offense.event).await;
    }
    /// Construct and enqueue from inside the actor that already owns this
    /// attempt. The job is the same canonical worker.
    #[cfg(all(test, feature = "tests-effects"))]
    pub(crate) fn enqueue_in_actor(mut self, s: &crate::space::System) -> Result<Self, CallError> {
        if self.acceptance.is_some() { return Ok(self); }
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let Some(world) = s.combat_world() else {
            return Err(CallError::Internal(anyhow::anyhow!("deferred owner cannot accept the offense")));
        };
        let facts = self.facts;
        let system = self.system;
        if !s.try_defer(Self::canonical_job(receiver, world, system, facts)) {
            return Err(CallError::Internal(anyhow::anyhow!("deferred owner cannot accept the offense")));
        }
        self.acceptance = Some(sender);
        Ok(self)
    }
    /// Remember the real fallback member. Acceptance writes it into the
    /// frozen offense; activation and sequence stay this worker's own.
    pub(crate) fn reattribute(&mut self, module: i64, weapon_type: i32) {
        self.facts.module_id = Some(module);
        self.facts.weapon_type_id = Some(weapon_type);
    }
    /// Hand the stored frozen offense to the worker reserved before cost.
    /// A missing offense is not an accepted result.
    pub(crate) fn accept_owned(&mut self) { self.detach_acceptance().accept_owned(); }
    pub(crate) fn cancel_owned(&mut self) {
        self.detach_acceptance().cancel();
        for receipt in self.area_receipts.iter_mut() {
            if let Some(receipt) = receipt.take() { receipt.cancel_owned(); receipt.finish(crate::services::crimewatch::law::CrimeDisposition::Aborted); }
        }
    }
    pub(crate) fn hold_reserved(&mut self, offense: crate::space::combat::law::AcceptedOffense) { self.reserved_offense = Some(offense); }
    pub(crate) fn take_reserved(&mut self) -> Option<crate::space::combat::law::AcceptedOffense> { self.reserved_offense.take() }
    pub(in crate::services::effects) fn detach_acceptance(&mut self) -> DetachedCombatAcceptance {
        DetachedCombatAcceptance { acceptance: self.acceptance.take(), reserved_offense: self.reserved_offense.take(), module_id: self.facts.module_id, weapon_type_id: self.facts.weapon_type_id }
    }
    pub(in crate::services::effects) fn push_area_receipt(&mut self, receipt: Option<crate::services::crimewatch::law::CrimeAttempt>) { self.area_receipts.push(receipt); }
    pub(in crate::services::effects) fn finish_area_victim_in_actor(&mut self, s: &mut System, index: usize, admitted: bool) {
        let Some(slot) = self.area_receipts.get_mut(index) else { return };
        let Some(receipt) = slot.take() else { return };
        if admitted { receipt.accept_owned(); }
        else { receipt.cancel_owned(); super::weapons::release_offense(s, &self.facts, Some(receipt.key())); }
    }
}

pub(in crate::services::effects) struct DetachedCombatAcceptance {
    acceptance: Option<tokio::sync::oneshot::Sender<Option<crate::space::combat::law::AcceptedOffense>>>,
    reserved_offense: Option<crate::space::combat::law::AcceptedOffense>,
    module_id: Option<i64>,
    weapon_type_id: Option<i32>,
}

impl DetachedCombatAcceptance {
    pub(in crate::services::effects) fn accept_owned(mut self) {
        let Some(mut offense) = self.reserved_offense.take() else { self.cancel(); return };
        if let crate::lua::events::GameEvent::CrimeAccepted { module_id, weapon_type_id, .. } = &mut offense.event {
            *module_id = self.module_id;
            *weapon_type_id = self.weapon_type_id;
        }
        if let Some(sender) = self.acceptance.take() { let _ = sender.send(Some(offense)); }
    }
    pub(in crate::services::effects) fn cancel_owned(mut self) { self.cancel(); }
    fn cancel(&mut self) {
        self.reserved_offense = None;
        if let Some(sender) = self.acceptance.take() { let _ = sender.send(None); }
    }
}

impl Drop for DetachedCombatAcceptance {
    fn drop(&mut self) { self.cancel(); }
}

impl Drop for PreparedCombatAttempt {
    fn drop(&mut self) {
        self.cancel_owned();
        if !self.armed { return; }
        if let Some(world) = self.world.upgrade() {
            let facts = self.facts;
            world.post(self.system, move |s| s.finish_combat_attempt(&facts));
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum SourceGuard {
    Npc { source: i64, target: i64, generation: u64 },
    Drone { source: i64, target: i64, generation: u64 },
    Fighter(crate::space::fighters::abilities::Fence),
}

impl SourceGuard {
    pub(crate) fn valid(self, s: &System) -> bool {
        match self {
            Self::Npc { source, target, generation } => s.npc_projection_valid(source, target, generation),
            Self::Fighter(fence) => fence.valid(s),
            Self::Drone { source, target, generation } => {
                if !s.drone_valid(source, target, generation) { return false; }
                let Some(drone) = s.drone(source) else { return false };
                match drone.order() {
                    DroneOrder::Assist(delegate) | DroneOrder::Guard(delegate) =>
                        crate::services::fleets::same_fleet(drone.owner(), delegate)
                        && s.pilot_ball(delegate).is_some_and(|ball| {
                            let Some(sde) = s.sde() else { return false };
                            let capsule_group = sde.types.get(infinity_core::consts::TYPE_CAPSULE).and_then(|ty| ty.group_id);
                            sde.types.get(ball.type_id).is_some_and(|ty|
                                ty.category_id == Some(infinity_core::consts::CATEGORY_SHIP)
                                && ty.group_id.is_some() && capsule_group.is_some() && ty.group_id != capsule_group)
                                && ball.mode != crate::space::MODE_WARP && ball.cloak == 0
                        }),
                    _ => true,
                }
            }
        }
    }
}

pub(crate) struct SourceContext<'a> {
    pub db: &'a Db,
    pub world: &'a Arc<World>,
    pub system: i64,
    pub source: &'a Ball,
    pub target: &'a Ball,
    pub module: i64,
    pub effect: &'a Effect,
    pub duration_ms: f64,
    pub inputs: &'a SourceInputs,
    pub guard: SourceGuard,
    pub attacker: Option<i64>,
    pub drone: Option<&'a DroneSnapshot>,
    pub phase: DronePhase,
}

/// Owned-player, non-NPC direct source. A genuine NPC guard is not a player.
/// An absent or unowned drone record is not a player. A positive unrelated id
/// is not an owner.
pub(in crate::services::effects) fn direct_player_source(cx: &SourceContext<'_>) -> bool {
    if !matches!(cx.phase, crate::space::drone::DronePhase::Begin) { return false; }
    if !cx.effect.has(super::registry::EffectFlag::Offensive) { return false; }
    if !matches!(cx.effect.kind, EffectKind::Turret | EffectKind::Missile | EffectKind::Ecm | EffectKind::Neutralizer | EffectKind::Nosferatu) { return false; }
    if matches!(cx.guard, SourceGuard::Npc { .. }) { return false; }
    cx.drone.is_some_and(|drone| drone.owner() > 0 && drone.owner() != infinity_core::consts::OWNER_UNOWNED)
}

pub(crate) async fn apply(cx: &SourceContext<'_>, mut attempt: Option<PreparedCombatAttempt>) -> Result<(), CallError> {
    if direct_player_source(cx) {
        let Some(owned) = attempt.take() else {
            return Err(CallError::Internal(anyhow::anyhow!(
                "owned player source missing its required offense")));
        };
        attempt = Some(owned.enqueue_canonical(cx.world).await?);
    }
    match cx.effect.kind {
        EffectKind::Turret | EffectKind::Missile => super::weapons::fire_source(cx, attempt).await,
        EffectKind::Projected { .. } => super::projected::apply_source(cx, attempt).await,
        EffectKind::Ecm => super::ecm::apply_source(cx, attempt).await,
        EffectKind::Neutralizer | EffectKind::Nosferatu | EffectKind::CapTransfer => super::npc_capacitor::apply_source(cx, attempt).await,
        EffectKind::RemoteRepair { .. } => super::npc_repair::apply_source(cx, attempt).await,
        EffectKind::Mining if matches!(cx.phase, DronePhase::End) && cx.drone.is_some() => {
            let SourceInputs::DroneMining(mining) = cx.inputs else {
                return Err(CallError::Internal(anyhow::anyhow!("mining phase captured without drone mining inputs")));
            };
            crate::services::drones::mining::finish_cycle(cx.db, cx.world, cx.system, cx.drone.unwrap().clone(), cx.target.id, mining.values).await
        }
        EffectKind::Salvage if matches!(cx.phase, DronePhase::End) && cx.drone.is_some() => {
            let SourceInputs::DroneSalvage { range, bonus } = cx.inputs else {
                return Err(CallError::Internal(anyhow::anyhow!("salvage phase captured without drone salvage inputs")));
            };
            crate::services::drones::salvage::finish_cycle(cx.db, cx.world, cx.system, cx.drone.unwrap().clone(), cx.target.clone(), *range, *bonus).await
        }
        EffectKind::Salvage if cx.drone.is_some() => Ok(()),
        EffectKind::Mining if matches!(cx.phase, DronePhase::Begin) && cx.drone.is_some() => Ok(()),
        EffectKind::Vorton => super::vorton::apply_source(cx, attempt).await,
        _ => {
            let id = cx.effect.id as i32;
            let name = cx.world.sde().dogma.effect(id).and_then(|row| row.name.as_deref()).unwrap_or("unknown");
            Err(super::unsupported::refusal(Some(id), name, cx.source.type_id))
        }
    }
}

#[cfg(all(test, feature = "tests-effects"))] mod tests;
