//! Effective mutation-owned bases shared by item information and real fits.
//! Mirrors the attribute inputs read by `dogma/dynamicItemSvc.py`; provenance
//! and raw factors come from game dynamic-item rows, skill bonuses and polarity
//! from the startup SDE. This is server policy, not a recovered official formula:
//! favorable deviations grow by the good skill percentage per level; unfavorable
//! deviations shrink by the bad skill percentage per level, never crossing zero.
//! This module neither changes raw factors nor owns independent item condition.
use std::collections::BTreeMap;
use infinity_core::consts::dogma::dynamic_items::{ATTR_MUTATOR_BAD_DECREASE_BONUS, ATTR_MUTATOR_GOOD_MULTIPLIER_BONUS};
use infinity_core::consts::dogma::{ATTR_ARMOR_DAMAGE, ATTR_CAPACITY, ATTR_CHARGE, ATTR_HULL_DAMAGE, ATTR_MASS, ATTR_RADIUS, ATTR_SHIELD_CHARGE, ATTR_VOLUME};
use infinity_sde::Sde;
use infinity_storage::dao::dynamic_items::MutationMetadata;

pub(super) fn condition(attribute: i32) -> bool {
    matches!(attribute, ATTR_HULL_DAMAGE | ATTR_ARMOR_DAMAGE | ATTR_SHIELD_CHARGE | ATTR_CHARGE)
}

/// Source bases owned by mutation persistence, never the item's independent condition.
pub(super) fn source_bases(sde: &Sde, source_type: i32) -> BTreeMap<i32, f64> {
    let mut bases: BTreeMap<_, _> = sde.types.attributes(source_type).filter(|(id, _)| !condition(*id)).collect();
    if let Some(data) = sde.types.get(source_type) {
        for id in [ATTR_MASS, ATTR_CAPACITY, ATTR_VOLUME, ATTR_RADIUS] {
            if let Some(value) = data.fit_attribute(id) { bases.entry(id).or_insert(value); }
        }
    }
    bases
}

/// One ownership set for information, Fit, renewal and erasure.
pub(crate) fn owned_attributes(sde: &Sde, metadata: &MutationMetadata) -> Vec<i32> {
    let mut ids: Vec<_> = sde.types.attributes(metadata.source_type_id).map(|(id, _)| id)
        .chain(metadata.modifiers.keys().copied()).filter(|id| !condition(*id)).collect();
    if let Some(data) = sde.types.get(metadata.source_type_id) {
        ids.extend([ATTR_MASS, ATTR_CAPACITY, ATTR_VOLUME, ATTR_RADIUS].into_iter()
            .filter(|&id| data.fit_attribute(id).is_some()));
    }
    ids.sort_unstable();
    ids.dedup();
    ids
}
/// SDE skill bonus values are percentages.
const PERCENT_SCALE: f64 = 100.0;
/// Sorted mutation-owned overrides, with absent pilot skills supplied as zero.
pub(crate) fn effective_attributes(
    sde: &Sde,
    metadata: &MutationMetadata,
    skill_level: impl Fn(i32) -> i32,
) -> Vec<(i32, f64)> {
    let mutation = sde.dynamic_items.get(metadata.mutator_type_id);
    let bonus = |skill: Option<i32>, attribute| skill.map_or(0.0, |id| {
        let amount = sde.types.get(id).and_then(|data| data.fit_attribute(attribute)).unwrap_or(0.0);
        amount / PERCENT_SCALE * f64::from(skill_level(id))
    });
    let good = mutation.map_or(0.0, |rule| bonus(rule.good_mutator_skill_type_id, ATTR_MUTATOR_GOOD_MULTIPLIER_BONUS));
    let bad = mutation.map_or(0.0, |rule| bonus(rule.bad_mutator_skill_type_id, ATTR_MUTATOR_BAD_DECREASE_BONUS));
    owned_attributes(sde, metadata).into_iter().map(|attribute| {
        let raw = metadata.modifiers.get(&attribute).copied().unwrap_or(1.0);
        let base = infinity_dogma::base_attribute(sde.types.get(metadata.source_type_id), sde.dogma.attribute(attribute), attribute);
        let factor = if metadata.mutation_disabled { 1.0 } else {
            let delta = raw - 1.0;
            let high_is_good = mutation.and_then(|rule| rule.attributes.get(&attribute)).is_none_or(|range| range.high_is_good);
            let favorable = if high_is_good { delta >= 0.0 } else { delta <= 0.0 };
            1.0 + delta * if favorable { 1.0 + good } else { (1.0 - bad).max(0.0) }
        };
        (attribute, base * factor)
    }).collect()
}
