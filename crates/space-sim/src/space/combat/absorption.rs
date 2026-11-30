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

use crate::services::combat::groups_health::Condition;

/// Layer totals plus the armor layer's actual post-resistance damage, in raw
/// order (em, thermal, kinetic, explosive). Only the armor layer is typed;
/// shield and hull stay in `layers`.
pub(in crate::space) struct AbsorbedDamage {
    pub(in crate::space) layers: [f64; 3],
    pub(in crate::space) armor: [f64; 4],
}

fn absorb_layers(condition: &mut Condition, raw: [f64; 4], resonance: [[f64; 4]; 3]) -> AbsorbedDamage {
    let mut left = raw;
    let mut dealt = [0.0; 3];
    let mut armor = [0.0; 4];
    for layer in 0..3 {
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
    absorb_layers(condition, raw, condition.stats.resonance)
}

/// Resistance-free spill through shield, armor and hull, preserving
/// overdamage into the next layer (Breacher pod boarding damage).
pub(super) fn absorb_flat_preserving_overdamage(condition: &mut Condition, amount: f64) -> [f64; 3] {
    absorb_layers(condition, [amount, 0.0, 0.0, 0.0], [[1.0; 4]; 3]).layers
}
