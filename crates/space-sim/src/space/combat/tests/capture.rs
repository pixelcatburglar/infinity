//! Test-only deterministic fitted-hit planning for real TCP damage captures.
//! Uses the actor's existing single-target plan and singleton area admission;
//! the caller completes the returned outcome through the production notifier.
use super::super::*;
use crate::space::combat_facts::{CombatSource, Refusal, reservation::ReservedTarget};

/// One sampled hit, owned until its existing actor reservation/commit accepts it.
/// Keep planning and commit in the same actor turn so clock and revision match.
pub(crate) struct FrozenDamage {
    target: ReservedTarget<DamageBatchEntry>,
    source: CombatSource,
    at: i64,
}

/// Return actual producer quantities for comparison with an independently frozen
/// oracle. Sampling changes only the existing planner's random input, never its
/// absorption, reservation, contribution or health mutation rules.
pub(crate) fn plan_sampled_damage(
    system: &System, target: i64, raw: [f64; 4], source: DamageSource, at: i64, sample: f64,
) -> Option<(FrozenDamage, [f64; 3], [f64; 4], [f64; 3])> {
    let facts = source.facts?;
    let plan = system.plan_damage_with_sample(target, raw, source, false, at, Absorption::Fitted, || sample)?;
    let after = plan.condition.as_ref()?.now;
    let layers = plan.layers;
    let armor = plan.armor;
    let target = ReservedTarget::new(plan.victim, layers, DamageBatchEntry { plan: Some(plan), outcome: None });
    Some((FrozenDamage { target, source: facts, at }, layers, armor, after))
}

impl FrozenDamage {
    /// The normal singleton union owns all reservation, replay, contribution and
    /// commit work; this bridge does not duplicate the combat mutation algorithm.
    pub(crate) fn commit(self, system: &mut System) -> Result<Option<ActorDamageOutcome>, Refusal> {
        let mut targets = [self.target];
        if !system.apply_area_damage(self.source, &mut targets, self.at, |_| true)? { return Ok(None); }
        Ok(targets[0].payload.outcome.take())
    }
}
