//! Modern depot activation and shield reinforcement inside the actor.
//! A published Mobile Homes type drops into `deploying`, reaches `active` on
//! its component deadline and, while active, clamps the one shield hit that
//! would cross the quarter-shield threshold into a `reinforced` countdown.
//! Normal hits are then immune without extending the deadline; at the original
//! deadline the shield is zeroed and recharges naturally from that instant.
//! Below the threshold there is no protection, a cold system charges by the
//! real elapsed time, and reaching the threshold again re-arms the next hit.
//! All of it rides the shared lifecycle revision and joint checkpoint: no
//! per-hit database work, polling, second condition or Lua reload.
use super::{DepotProfile, Lifecycle};
use crate::services::ship::deployables::{PHASE_ACTIVE, PHASE_DEPLOYING, PHASE_REINFORCED};
use crate::space::System;
use infinity_core::consts::FILETIME_SECOND;
use marshal::Value;

/// Fraction of the maximum shield where a crossing hit clamps its damage and
/// reinforces the depot. Published Mobile Homes rule; not an SDE attribute.
pub(crate) const REINFORCE_SHIELD_FRACTION: f64 = 0.25;

/// The slim fields the client's component registry reads on a depot ball:
/// activation state and its duration, reinforcement state and its deadline,
/// and the decay timestamp, all wallclock FILETIME values.
pub(crate) fn component_fields(profile: &DepotProfile, lifecycle: &Lifecycle) -> Vec<(&'static str, Value)> {
    let deploying = lifecycle.phase == PHASE_DEPLOYING;
    let reinforced = lifecycle.phase == PHASE_REINFORCED;
    vec![
        ("component_activate", Value::tuple([Value::Bool(!deploying), if deploying { Value::Int(lifecycle.phase_ready_at) } else { Value::None }])),
        ("activate_comp_durationSeconds", Value::Int(profile.activate_seconds)),
        ("component_reinforce", Value::tuple([Value::Bool(reinforced), if reinforced { Value::Int(lifecycle.phase_ready_at) } else { Value::None }])),
        ("component_decay", Value::Int(lifecycle.expires_at)),
    ]
}

impl System {
    /// The admitted profile for one typed depot definition.
    pub(crate) fn depot_profile(definition: &infinity_sde::space_components::DepotDefinition) -> DepotProfile {
        DepotProfile::of(definition)
    }

    /// Republish every depot component field from the admitted profile and
    /// current lifecycle; one `OnSlimItemChange` per key like any other update.
    pub(crate) fn publish_depot_component(&mut self, item: i64, lifecycle: &Lifecycle) {
        let Some(profile) = self.deployables.by_item.get(&item).and_then(|row| row.depot.or_else(|| row.tractor.as_ref().map(|tractor| tractor.access_profile()))) else { return };
        let automatic = self.deployables.by_item.get(&item).is_some_and(|row| row.tractor.is_some());
        for (key, value) in component_fields(&profile, lifecycle) {
            if automatic && key == "component_reinforce" { continue; }
            self.publish_slim_field(item, key, Some(value));
        }
    }

    /// Whether `target` is an admitted depot currently holding damage immunity.
    pub(crate) fn depot_reinforced(&self, target: i64) -> bool {
        self.deployables.by_item.get(&target).is_some_and(|row| row.current.phase == PHASE_REINFORCED)
    }

    pub(crate) fn depot_reinforcement_armed(&self, target: i64) -> bool {
        self.deployables.by_item.get(&target).is_some_and(|row| {
            row.depot.is_some() && row.current.phase == PHASE_ACTIVE
                && row.claim.is_none() && row.terminal.is_none()
        })
    }

    /// The shield clamp one absorbed hit triggers, when it arms reinforcement.
    /// `pre_shield` is the naturally recharged shield at the hit instant and
    /// `post_shield` the value after the whole absorbed hit; the hit clamps
    /// only when it actually crosses the threshold (ending at or below it),
    /// so an oversized single hit cannot bypass the protection and an empty
    /// hit at the threshold cannot arm it. The gates here mirror
    /// `depot_enter_reinforcement` exactly, keeping a clamped hit and its arm
    /// atomic on this actor.
    pub(crate) fn depot_entry_clamp(&self, target: i64, pre_shield: f64, post_shield: f64, max_shield: f64, at: i64) -> Option<f64> {
        let row = self.deployables.by_item.get(&target)?;
        let depot = row.depot?;
        if row.current.phase != PHASE_ACTIVE || row.claim.is_some() || row.terminal.is_some() { return None; }
        let duration = depot.reinforce_seconds.checked_mul(FILETIME_SECOND)?;
        at.checked_add(duration)?;
        row.current.revision.checked_add(1)?;
        let threshold = max_shield * REINFORCE_SHIELD_FRACTION;
        (threshold > 0.0 && pre_shield >= threshold && post_shield <= threshold && post_shield < pre_shield).then_some(threshold)
    }

    /// Truncate one absorbed hit at the threshold when it arms reinforcement,
    /// rewriting the plan's layers and post-hit condition in place.
    pub(crate) fn depot_clamp_plan(&self, target: i64, old: [f64; 3], condition: &mut crate::services::combat::groups_health::Condition, layers: &mut [f64; 3], armor: &mut [f64; 4], at: i64) -> bool {
        let Some(threshold) = self.depot_entry_clamp(target, old[0], condition.now[0], condition.stats.max[0], at) else { return false };
        *layers = [old[0] - threshold, 0.0, 0.0];
        *armor = [0.0; 4];
        condition.now = [threshold, old[1], old[2]];
        true
    }

    /// Commit one accepted entry: flip the lifecycle projection into the
    /// reinforced countdown, present it on the slim item and arm this actor's
    /// own deadline timer for the exit. The joint checkpoint materializes the
    /// phase and re-ensures the durable deadline job as recovery only.
    pub(crate) fn depot_enter_reinforcement(&mut self, target: i64, at: i64) -> bool {
        let Some(row) = self.deployables.by_item.get(&target) else { return false; };
        if row.current.phase != PHASE_ACTIVE || row.claim.is_some() || row.terminal.is_some() { return false; }
        let Some(depot) = row.depot else { return false; };
        let Some(duration) = depot.reinforce_seconds.checked_mul(FILETIME_SECOND) else { return false; };
        let Some(revision) = row.current.revision.checked_add(1) else { return false; };
        let Some(ready) = at.checked_add(duration) else { return false; };
        let deployment_id = row.deployment_id;
        let Some(row) = self.deployables.by_item.get_mut(&target) else { return false; };
        row.current = Lifecycle { phase: PHASE_REINFORCED, phase_started_at: at, phase_ready_at: ready, revision, ..row.current };
        let current = row.current;
        self.publish_depot_component(target, &current);
        self.arm_depot_deadline(target, deployment_id);
        true
    }

    /// Arm this actor's own millisecond timer for a transitional depot
    /// deadline: a live fold no longer waits for the durable job, and the job
    /// remains the recovery authority for an absent or restarted actor. A
    /// timer whose fold loses to another owner or fires ahead of the deadline
    /// re-arms itself only while the same countdown still stands.
    pub(super) fn arm_depot_deadline(&mut self, item: i64, deployment_id: i64) {
        let Some(row) = self.deployables.by_item.get(&item) else { return };
        if row.deployment_id != deployment_id || (row.depot.is_none() && row.tractor.is_none() && row.cyno.is_none())
            || !matches!(row.current.phase, PHASE_DEPLOYING | PHASE_REINFORCED)
            || row.current.phase_ready_at <= infinity_core::time::filetime_now() { return; }
        let due_ms = infinity_core::time::unix_ms_from_filetime_ceil(row.current.phase_ready_at).max(self.ms);
        let (revision, expected_phase, expected_ready) = (row.current.revision, row.current.phase, row.current.phase_ready_at);
        self.schedule_at_named(due_ms, "depot phase deadline", move |system| {
            // A timer belongs to one exact countdown: a revision match alone
            // cannot prove it, so reverify phase and deadline before folding.
            let same = system.deployable(item).is_some_and(|row| row.deployment_id == deployment_id
                && row.current.phase == expected_phase && row.current.phase_ready_at == expected_ready);
            if same && system.fold_due(item, deployment_id, revision) { return; }
            system.arm_depot_deadline(item, deployment_id);
        });
    }

    /// Zero the shield at the original reinforcement deadline so it recharges
    /// naturally from there. The condition revision dirties for the same joint
    /// checkpoint as the fold; the caller republishes the cleared component.
    /// A record that is absent has nothing to re-anchor; a record that left
    /// the live phase is not owned by this fold and refuses it.
    pub(super) fn exit_reinforcement(&mut self, target: i64, deadline: i64) -> bool {
        if let Some(record) = self.actor_combat.get_mut(&target) {
            if !matches!(record.phase, crate::space::combat::CombatPhase::Live) { return false; }
            let Some(revision) = record.revision.checked_add(1) else { return false; };
            let Some(condition) = record.health.single_mut() else { return false };
            condition.now[0] = 0.0;
            condition.shield_at = deadline;
            record.revision = revision;
        }
        true
    }


    /// Renew one admitted depot's decay at the caller's operation time: the
    /// dirty projection resets `expires_at` to now plus its durable duration
    /// and bumps the lifecycle revision for the joint checkpoint, which
    /// materializes the deadline and its durable expiry job in one commit.
    /// An already due or reserved root cannot be renewed alive.
    pub(crate) fn renew_depot(&mut self, item: i64, deployment_id: i64, epoch: i64, now: i64) -> Option<(i64, i64)> {
        let row = self.deployables.by_item.get(&item)?;
        row.depot?;
        if row.claim.is_some() || row.terminal.is_some() || row.deployment_id != deployment_id
            || row.epoch != epoch || now >= row.current.expires_at { return None; }
        let revision = row.current.revision.checked_add(1)?;
        let expires = now.checked_add(row.decay_seconds.checked_mul(FILETIME_SECOND)?)?;
        let previous = row.current.expires_at;
        let row = self.deployables.by_item.get_mut(&item)?;
        row.current = Lifecycle { expires_at: expires, last_interaction_at: now, revision, ..row.current };
        let current = row.current;
        self.publish_depot_component(item, &current);
        Some((expires, previous))
    }
}

#[cfg(all(test, feature = "tests-space"))]
#[path = "reinforcement/tests.rs"]
mod tests;
