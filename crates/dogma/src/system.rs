//! Persistent system-wide modifier operands supplied by the owning space actor.
//! Uses the ordinary dogma operation order and SDE overload effects; no clocks,
//! database, Lua, collections or producer registry live in the evaluator.
use std::sync::Arc;
use crate::{Evaluator, Key, Node};

/// A system effect's receiver domain. Module operands only apply when the
/// target carries the authored attribute, never to charges or copied skills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemTarget { Ship, ShieldBooster, ArmorRepairer, Overheat, WarpSpeed }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SystemModifier {
    pub attribute_id: Option<i32>,
    pub operation: i32,
    pub value: f64,
    pub target: SystemTarget,
}

impl Evaluator {
    /// Replace the complete immutable system source, clearing the same memo as
    /// every other input publication. An empty slice withdraws it entirely.
    pub fn replace_system_modifiers(&mut self, modifiers: Arc<[SystemModifier]>) -> bool {
        if self.system_modifiers == modifiers { return false; }
        self.system_overheat_strength = crate::apply(1.0, &modifiers.iter()
            .filter(|modifier| modifier.target == SystemTarget::Overheat)
            .map(|modifier| (modifier.operation, modifier.value, false)).collect::<Vec<_>>());
        self.system_warp_speed_bonus = modifiers.iter()
            .filter(|modifier| modifier.target == SystemTarget::WarpSpeed)
            .map(|modifier| modifier.value).sum();
        self.system_modifiers = modifiers;
        infinity_core::poison::lock_or_exit(self.memo.get_mut()).clear();
        true
    }

    pub fn system_modifiers(&self) -> &[SystemModifier] { &self.system_modifiers }

    pub(crate) fn collect_system_modifiers(&self, key: Key, node: &Node, attr: i32, mods: &mut Vec<(i32, f64, bool)>) {
        for modifier in self.system_modifiers.iter().filter(|modifier| modifier.attribute_id == Some(attr)) {
            let applies = match modifier.target {
                SystemTarget::Ship => key == Key::Ship,
                SystemTarget::ShieldBooster | SystemTarget::ArmorRepairer => {
                    use infinity_core::consts::dogma::{EFFECT_SHIELD_BOOSTING, EFFECT_FUELED_SHIELD_BOOSTING,
                        EFFECT_ARMOR_REPAIR, EFFECT_FUELED_ARMOR_REPAIR};
                    let effects = match modifier.target {
                        SystemTarget::ShieldBooster => [EFFECT_SHIELD_BOOSTING, EFFECT_FUELED_SHIELD_BOOSTING],
                        _ => [EFFECT_ARMOR_REPAIR, EFFECT_FUELED_ARMOR_REPAIR],
                    };
                    matches!(key, Key::Module(_)) && node.data_position.is_some_and(|index|
                        self.sde.types.at_position(index).effects().iter().any(|effect| effects.contains(&effect.effect_id)))
                }
                SystemTarget::Overheat | SystemTarget::WarpSpeed => false,
            };
            if applies { mods.push((modifier.operation, modifier.value, false)); }
        }
    }

    /// Overheat improvements scale the overload benefit around its operation's
    /// neutral operand, not the whole final attribute or incoming rack heat.
    pub(crate) fn system_overload_operand(&self, value: f64, operation: i32) -> f64 {
        crate::scaled(value, operation, self.system_overheat_strength)
    }

    /// Absolute AU/s bonuses follow the ordinary attribute's complete modifier
    /// pipeline. Normalize by the live evaluated base, never a frozen hull base.
    pub(crate) fn system_warp_bonus(&self, key: Key, attr: i32,
        visiting: &mut std::collections::HashSet<(Key, i32)>) -> f64 {
        use infinity_core::consts::dogma::{ATTR_BASE_WARP_SPEED, ATTR_WARP_SPEED_MULTIPLIER};
        if key != Key::Ship || attr != ATTR_WARP_SPEED_MULTIPLIER || self.system_warp_speed_bonus == 0.0 { return 0.0; }
        let base = self.value_guarded(Key::Ship, ATTR_BASE_WARP_SPEED, visiting);
        if base.is_finite() && base > 0.0 { self.system_warp_speed_bonus / base } else { 0.0 }
    }
}
