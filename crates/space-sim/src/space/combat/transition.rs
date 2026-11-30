//! Combat lifecycle transitions: freezing a live record for boarding, ship
//! swap or loss settlement, committing or rolling the transition back, and
//! the pending-combat mailbox the system's deferred workers claim. Moved out
//! of `combat.rs` to keep each file on one concern; behaviour is unchanged.
use super::*;

impl System {
    pub(crate) fn begin_combat_transition(&mut self, ship: i64) -> Option<(u64, ActorConditionSnapshot)> {
        let snapshot = self.combat_condition_snapshot(ship)?;
        let record = self.actor_combat.get_mut(&ship)?;
        if !matches!(record.phase, CombatPhase::Live) { return None; }
        // A reserved recloner first action owns its record until its consume
        // resolves; a competing transition is refused, never queued on top.
        if matches!(record.pending, Some(PendingCombat::ArrivalAction { .. })) { return None; }
        let token = crate::space::targeting::next_generation();
        record.phase = CombatPhase::Transition { token };
        Some((token, snapshot))
    }

    fn republish_thawed_condition(&mut self, ship: i64) {
        self.refresh_fitted_stats(ship);
        let Some((max, now)) = self.combat_health_scalars(ship) else { return };
        let health = [0, 1, 2].map(|i| if max[i] > 0.0 {
            if i == 0 { (now[i] / max[i]).clamp(0.0, 1.0) }
            else { (1.0 - now[i] / max[i]).clamp(0.0, 1.0) }
        } else { 0.0 });
        if self.ball(ship).is_some_and(|ball| ball.health != health) {
            self.set_health(ship, health);
        }
    }

    pub(crate) fn cancel_combat_transition(&mut self, ship: i64, token: u64, generation: u64) -> bool {
        let Some(record) = self.actor_combat.get(&ship) else { return false };
        if record.membership_generation != generation || record.phase != (CombatPhase::Transition { token }) { return false; }
        let marked = match &record.pending {
            Some(PendingCombat::Transition { token: pending_token, generation: pending_generation, member_loss_wake: Some(_), .. }) => {
                if *pending_token != token || *pending_generation != generation { return false; }
                true
            }
            _ => false,
        };
        if marked {
            let Some(parent) = self.installed_squadron(ship).and_then(|(squadron, _, _)|
                squadron.identity().and_then(|identity| identity.controller_ship)) else { return false };
            self.expire_return_projections(parent, ship);
            if crate::space::snapshot::prepare_fact_checkpoint_sources(self).is_err()
                || !self.prepare_frozen_fighter(ship, token, generation, infinity_core::time::filetime_now()) {
                return false;
            }
        }
        let Some(record) = self.actor_combat.get_mut(&ship) else { return false };
        if matches!(record.pending, Some(PendingCombat::Transition { token: pending_token, .. }) if pending_token == token) {
            record.pending = None;
        }
        record.phase = CombatPhase::Live;
        if marked { self.arm_character_expiry(ship); }
        self.republish_thawed_condition(ship);
        true
    }

    pub(crate) fn commit_combat_transition(&mut self, ship: i64, token: u64) -> bool {
        let Some(record) = self.actor_combat.get(&ship) else { return false };
        if record.phase != (CombatPhase::Transition { token }) { return false; }
        if record.health.squadron().is_some() { self.stop_fighter_abilities(ship); }
        self.retire_body_combat_source(ship);
        self.actor_combat.remove(&ship);
        true
    }

    pub(crate) fn transfer_combat_state(&mut self, ship: i64, destination_generation: u64,
        snapshot: ActorConditionSnapshot, mut fit: Fit, fit_key: Key, cargo_source: super::cargo::TransferSource) -> bool {
        let Some(condition) = snapshot.single().cloned() else { return false };
        if self.persistent_generation(ship) != Some(destination_generation)
            || snapshot.item_id != ship || !valid_condition(&condition)
            || self.has_loaded_obligations(ship) { return false; }
        fit.restore_module_conditions(&snapshot.modules);
        if matches!(cargo_source, super::cargo::TransferSource::Captured) {
            fit.cycle_cargo.restore(snapshot.cargo_view);
        }
        self.retire_body_combat_source(ship);
        self.nativefact_clock = self.nativefact_clock.max(condition.shield_at);
        let loaded = loaded::seed_map(fit.loaded_seeds());
        let assembly = self.ship_assembly(ship);
        self.actor_combat.insert(ship, ActorCombatRecord {
            _ship_pin: self.ship_locks.as_ref().map(|registry| registry.pin(ship)),
            health: Health::Single(condition), fit, fit_key, fit_revision: 0, membership_generation: destination_generation,
            body_source_generation: None, source_sequence: 0, assembly,
            revision: snapshot.revision, saved_revision: snapshot.saved_revision,
            character_timer: None,
            contributions: snapshot.contributions.into_iter().map(|e| (e.attacker_id, e)).collect(),
            phase: CombatPhase::Live, pending: None, member_loss: None, member_loss_queue: Vec::new(), stack: 0, loaded, spool_readouts: Vec::new(),
            modules: Default::default(),
            reactive_armor: None,
            law: super::law::LawSlot::unavailable(),
        });
        self.arm_character_expiry(ship);
        self.rebase_fitted_outputs(ship);
        true
    }


    pub(crate) fn mark_pending_transition(
        &mut self,
        ship: i64,
        token: u64,
        generation: u64,
        callback: Arc<dyn Fn() -> crate::space::npc::NpcFuture + Send + Sync>,
    ) -> bool {
        let Some(record) = self.actor_combat.get_mut(&ship) else { return false };
        if record.membership_generation != generation || record.phase != (CombatPhase::Transition { token }) { return false; }
        record.pending = Some(PendingCombat::Transition { token, generation, callback, member_loss_wake: None, in_flight: true });
        true
    }

    pub(crate) fn mark_pending_fighter_return(
        &mut self, ship: i64, token: u64, generation: u64,
        callback: Arc<dyn Fn() -> crate::space::npc::NpcFuture + Send + Sync>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> bool {
        if !self.mark_pending_transition(ship, token, generation, callback) { return false; }
        let Some(PendingCombat::Transition { member_loss_wake, .. }) = self.actor_combat.get_mut(&ship).and_then(|record| record.pending.as_mut()) else { return false };
        *member_loss_wake = Some(wake);
        true
    }

    pub(crate) fn fighter_return_loss_wake(&self, ship: i64, generation: u64) -> Option<Arc<dyn Fn() + Send + Sync>> {
        let record = self.actor_combat.get(&ship)?;
        match &record.pending {
            Some(PendingCombat::Transition { token, generation: pending_generation, member_loss_wake, .. })
                if record.membership_generation == generation && *pending_generation == generation
                    && record.phase == (CombatPhase::Transition { token: *token }) => member_loss_wake.clone(),
            _ => None,
        }
    }

    pub(crate) fn release_pending_combat(&mut self, ship: i64, token: u64, generation: u64) -> bool {
        let Some(record) = self.actor_combat.get_mut(&ship) else { return false };
        let Some(pending) = record.pending.as_mut() else { return false };
        let (stored_token, stored_generation, in_flight) = match pending {
            PendingCombat::Dying { token, generation, in_flight, .. }
            | PendingCombat::Transition { token, generation, in_flight, .. }
            | PendingCombat::ArrivalAction { token, generation, in_flight, .. } => (token, generation, in_flight),
        };
        if *stored_token != token || *stored_generation != generation { return false; }
        *in_flight = false;
        true
    }

    pub(crate) fn claim_pending_combat(&mut self) -> Vec<(i64, PendingCombat)> {
        self.actor_combat.iter_mut().filter_map(|(&ship, record)| {
            let pending = record.pending.as_mut()?;
            let in_flight = match pending {
                PendingCombat::Dying { in_flight, .. }
                | PendingCombat::Transition { in_flight, .. }
                | PendingCombat::ArrivalAction { in_flight, .. } => in_flight,
            };
            if *in_flight { return None; }
            *in_flight = true;
            Some((ship, pending.clone()))
        }).collect()
    }

    pub(in crate::space) fn wake_pending_combat(&mut self) {
        let since = self.combat_fact_time().saturating_sub(
            infinity_config::game().crimewatch.killmail_attacker_window_secs.saturating_mul(FILETIME_SECOND));
        for record in self.actor_combat.values_mut() {
            record.prune_contributions(since);
        }
        for (ship, pending) in self.claim_pending_combat() {
            match pending {
                PendingCombat::Transition { token, generation, callback, .. }
                | PendingCombat::ArrivalAction { token, generation, callback, .. } => {
                    if !self.try_defer(callback()) {
                        self.release_pending_combat(ship, token, generation);
                    }
                }
                PendingCombat::Dying { token, generation, snapshot, .. } => {
                    let Some(db) = self.snapshot_context.as_ref().map(|context| context.db.clone()) else {
                        self.release_pending_combat(ship, token, generation);
                        continue;
                    };
                    let Some(world) = self.world.upgrade() else {
                        self.release_pending_combat(ship, token, generation);
                        continue;
                    };
                    let system = self.id;
                    let npc = snapshot.is_npc;
                    let reconcile = crate::services::combat::damage::reconcile_pending_loss(db, world, system, ship, snapshot);
                    let job = async move {
                        if npc { reconcile.await } else {
                            crate::runtime_watchdog::watch("player-loss", "reconcile_pending_loss", reconcile).await
                        }
                    };
                    if !self.try_defer(job) {
                        self.release_pending_combat(ship, token, generation);
                    }
                }
            }
        }
        let db = self.snapshot_context.as_ref().map(|context| context.db.clone());
        let world = self.world.upgrade();
        if let (Some(db), Some(world)) = (db, world) {
            let system = self.id;
            for (ship, batch) in squadron::claim_member_losses(self) {
                let token = batch.token;
                let generation = batch.generation;
                let (db, world) = (db.clone(), world.clone());
                if !self.try_defer(async move { let _ = crate::services::combat::fighter_loss::settle(db, world, system, batch).await; }) {
                    squadron::release_member_loss(self, ship, token, generation);
                }
            }
        }
    }

    pub(crate) fn restore_known_rollback(&mut self, ship: i64, token: u64, generation: u64) -> bool {
        if self.ball(ship).is_none() || self.persistent_generation(ship).is_some_and(|current| current != generation) { return false; }
        let Some(record) = self.actor_combat.get_mut(&ship) else { return false };
        if record.membership_generation != generation || record.phase != (CombatPhase::Dying { token }) { return false; }
        let Some(next_revision) = record.revision.checked_add(1) else { return false };
        let Some(PendingCombat::Dying { snapshot, .. }) = record.pending.take() else { return false };
        record.health = Health::Single(snapshot.condition.clone());
        record.contributions = snapshot.undo_contributions.clone().into_iter().map(|e| (e.attacker_id, e)).collect();
        record.revision = next_revision;
        record.saved_revision = record.saved_revision.min(record.revision.saturating_sub(1));
        record.phase = CombatPhase::Live;
        self.republish_thawed_condition(ship);
        true
    }

    pub(crate) fn finalize_dying(&mut self, ship: i64, token: u64, generation: u64) -> bool {
        let Some(record) = self.actor_combat.get(&ship) else { return false };
        if record.membership_generation != generation || record.phase != (CombatPhase::Dying { token }) { return false; }
        if record.health.squadron().is_some() { self.stop_fighter_abilities(ship); }
        self.retire_body_combat_source(ship);
        self.actor_combat.remove(&ship);
        true
    }
}
