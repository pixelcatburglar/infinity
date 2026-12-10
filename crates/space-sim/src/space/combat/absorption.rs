//! Shared damage-layer absorption: shield, armor and hull for one raw
//! four-channel hit (em, thermal, kinetic, explosive).
//!
//! The client applies the same resonant layer order in
//! `dotWeapons/common/dotRegistry.py`; Breacher pod boarding damage is the
//! resistance-free `Flat` case. Both callers pass an owned `Condition` and get
//! the layer totals back, so nothing here reads the database, allocates, or
//! mutates actor state outside that `Condition`. Only the armor layer is typed;
//! the armor result is its actual post-resistance damage.
//!
//! Squadron and member terminal handling is not part of this calculation: a
//! squadron hit is planned per member by `squadron::plan_hit`, and the typed
//! armor tally feeds the adaptive hardener in `reactive_armor`.
//! Fitted hits below the cached uniformity threshold sample one server-selected
//! Bernoulli outcome during planning: a bypass starts the entire original hit at
//! armor. The frozen plan carries its resulting condition and typed damage;
//! committing it never samples again. Flat hits and squadrons do not use seepage.
//! Shield-gated reinforcement targets drain shield without low-shield seepage.

use super::*;

/// Layer totals plus the armor layer's actual post-resistance damage, in raw
/// order (em, thermal, kinetic, explosive). Only the armor layer is typed;
/// shield and hull stay in `layers`.
pub(in crate::space) struct AbsorbedDamage {
    pub(in crate::space) layers: [f64; 3],
    pub(in crate::space) armor: [f64; 4],
}

fn absorb_layers(condition: &mut Condition, raw: [f64; 4], resonance: [[f64; 4]; 3], first: usize) -> AbsorbedDamage {
    let mut left = raw;
    let mut dealt = [0.0; 3];
    let mut armor = [0.0; 4];
    for layer in first..3 {
        let product: [f64; 4] = std::array::from_fn(|i| left[i] * resonance[layer][i]);
        let effective: f64 = product.iter().sum();
        if effective <= 0.0 { break; }
        let available = condition.now[layer].max(0.0);
        let taken = effective.min(available);
        if layer == 1 && effective > 0.0 {
            let scale = taken / effective;
            armor = std::array::from_fn(|i| product[i] * scale);
        }
        if effective <= available {
            condition.now[layer] = available - effective;
            dealt[layer] = effective;
            break;
        }
        dealt[layer] = available;
        let overflow = effective - available;
        if condition.now[layer] > 0.0 { condition.now[layer] = 0.0; }
        left = left.map(|value| value * (overflow / effective));
    }
    AbsorbedDamage { layers: dealt, armor }
}

/// Fitted absorption: the target's own resonances spill the hit through
/// shield, armor and hull, preserving overdamage into the next layer.
pub(in crate::space) fn absorb_preserving_overdamage(condition: &mut Condition, raw: [f64; 4]) -> AbsorbedDamage {
    absorb_layers(condition, raw, condition.stats.resonance, 0)
}

/// Resistance-free spill through shield, armor and hull, preserving
/// overdamage into the next layer (Breacher pod boarding damage).
pub(super) fn absorb_flat_preserving_overdamage(condition: &mut Condition, amount: f64) -> [f64; 3] {
    absorb_layers(condition, [amount, 0.0, 0.0, 0.0], [[1.0; 4]; 3], 0).layers
}

impl System {
    /// Shield-gated reinforcement protects armor until its transition clears;
    /// bypassing shield would damage protected armor or stall that transition.
    fn shield_seepage_exempt(&self, target: i64) -> bool {
        self.mercenary_den(target).is_some_and(|row| !row.reinforced)
            || self.skyhook_row(target).is_some_and(|row| target != row.item_id || row.state == "shield_vulnerable")
            || self.depot_reinforcement_armed(target)
    }

    pub(crate) fn plan_damage(&self, target: i64, raw: [f64; 4], source: DamageSource,
        force_loss: bool, at: i64, absorption: Absorption) -> Option<DamagePlan> {
        self.plan_damage_with_sample(target, raw, source, force_loss, at, absorption, rand::random::<f64>)
    }

    /// Sample lazily, once, only for a fitted hit strictly below the threshold.
    pub(super) fn plan_damage_with_sample(&self, target: i64, raw: [f64; 4], source: DamageSource,
        force_loss: bool, at: i64, absorption: Absorption, sample: impl FnOnce() -> f64) -> Option<DamagePlan> {
        if at != self.nativefact_clock || !valid_raw(raw) { return None; }
        if self.is_damage_immune(target) && !(force_loss && self.depot_reinforced(target)) { return None; }
        let position = self.sample_position(target)?;
        if !position.iter().all(|value| value.is_finite()) { return None; }
        let ball = self.ball(target)?;
        let identity = ball.char_id;
        let kind = Some(ball.type_id);
        let owner_id = ball.owner_id;
        let corp_id = ball.corp_id;
        let is_drone = self.drone(target).is_some();
        let is_npc = self.is_npc(target) && !is_drone;
        let victim = self.combat_entity(target)?;
        if (!force_loss && source.facts.is_none()) || (force_loss && source.force_origin.is_none()) { return None; }
        if source.facts.is_some_and(|facts| facts.actual_actor_character.is_some() && facts.controller_entity().is_none()) { return None; }
        let record = self.actor_combat.get(&target)?;
        let generation = record.membership_generation;
        if !matches!(record.phase, CombatPhase::Live) { return None; }
        let revision = record.revision;
        revision.checked_add(1)?;
        let (condition, member, old, layers, armor, dealt, lethal, reinforce) = if let Some(squadron) = record.health.squadron() {
            if force_loss { return None; }
            let hit = squadron.plan_hit(raw, matches!(absorption, Absorption::Flat))?;
            if !squadron::stack_covers(record, &hit) { return None; }
            (None, Some(hit), [hit.old_shield, 0.0, 0.0], [hit.dealt, 0.0, 0.0], [0.0; 4], hit.dealt, false, false)
        } else {
            if !valid_condition(record.health.single()?) { return None; }
            let mut condition = record.health.single()?.clone();
            let dt = at.saturating_sub(condition.shield_at).max(0) as f64 / FILETIME_SECOND as f64;
            condition.now[0] = if self.skyhook_shield_frozen(target) {0.0}else{recharge(condition.now[0], condition.stats.max[0],
                condition.stats.shield_tau_ms, dt)};
            condition.shield_at = at;
            let old = condition.now;
            let (mut layers, mut armor) = if force_loss {
                condition.now[2] = 0.0;
                ([0.0; 3], [0.0; 4])
            } else {
                match absorption {
                    Absorption::Fitted => {
                        let threshold = 1.0 - condition.stats.shield_uniformity;
                        let ratio = if condition.stats.max[0] > 0.0 {
                            (condition.now[0] / condition.stats.max[0]).clamp(0.0, 1.0)
                        } else { 0.0 };
                        let bypass = ratio > 0.0 && ratio < threshold && !self.shield_seepage_exempt(target)
                            && sample() < (threshold - ratio) / threshold;
                        let absorbed = absorb_layers(&mut condition, raw, record.health.single()?.stats.resonance, usize::from(bypass));
                        (absorbed.layers, absorbed.armor)
                    }
                    Absorption::Flat => (crate::space::combat::absorption::absorb_flat_preserving_overdamage(&mut condition, raw[0]), [0.0; 4]),
                }
            };
            // An oversized hit cannot bypass the clamp an active depot arms.
            let reinforce = !force_loss && self.depot_clamp_plan(target, old, &mut condition, &mut layers, &mut armor, at);
            if !force_loss { self.skyhook_clamp_plan(target, old, &mut condition, &mut layers, &mut armor, at); self.mercenary_den_clamp(target, old, &mut condition, &mut layers, &mut armor); }
            let dealt = layers.iter().sum::<f64>();
            if !dealt.is_finite() || !valid_condition(&condition) { return None; }
            let lethal = force_loss || (dealt > 0.0 && condition.now[2] <= 0.0);
            (Some(condition), None, old, layers, armor, dealt, lethal, reinforce)
        };
        let mut exact_damage = source.facts.and_then(|facts| facts.actual_actor_character).map(|attacker| {
            let window = infinity_config::game().crimewatch.killmail_attacker_window_secs.saturating_mul(FILETIME_SECOND);
            record.contributions.get(&attacker).filter(|entry| entry.last_damage_at >= at.saturating_sub(window))
                .map(|entry| entry.exact_damage.clone()).unwrap_or_default()
        });
        if let Some(sum) = exact_damage.as_mut() {
            for amount in layers { if amount > 0.0 && !sum.try_add(amount) { return None; } }
        }
        Some(DamagePlan { target, victim, source, condition, member, stack: if member.is_some() { record.stack } else { 0 }, old, layers, armor, dealt, lethal, force_loss, at,
            generation, revision, reinforce, position, identity, kind, owner_id, corp_id, is_drone, is_npc, exact_damage })
    }
}
