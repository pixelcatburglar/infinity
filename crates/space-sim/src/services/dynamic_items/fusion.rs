//! Fusion slot admission and favorable interval sampling for
//! `roguelikeDynamicItem/controllers.py`. Reads startup SDE only; persistent
//! creation shares the ordinary mutation inventory transaction. No dungeon logic.
use std::collections::{BTreeMap, BTreeSet};
use infinity_core::messages::dynamic_items as msg;
use infinity_service::call::{notify_error, CallError};
use infinity_storage::dao::items::loading::Item;
use infinity_sde::{Sde, dynamic_items::Mutation};

/// Client `roguelikeDynamicItem/controllers.py`: at most four input slots.
const MAX_INPUT_SLOTS: usize = 4;

pub(super) fn validate_slot_count(count: usize) -> Result<(), CallError> {
    if count > MAX_INPUT_SLOTS { return Err(notify_error(msg::INVALID_ARGUMENT)); }
    Ok(())
}

pub(super) fn draws(sde: &Sde, mutation: &Mutation, slots: &[Item], guarantees: &[i32], mut sample: impl FnMut() -> f64) -> Result<BTreeMap<i32, f64>, CallError> {
    if !mutation.is_fusion()
        || guarantees.len() as i64 != mutation.can_ensure_good_attribute_count { return Err(notify_error(msg::INCOMPATIBLE)); }
    let mut meta_sum = 0.0;
    for slot in slots {
        if !mutation.input_item_types.contains(&slot.type_id) { return Err(notify_error(msg::INCOMPATIBLE)); }
        let ty = sde.types.get(slot.type_id).ok_or_else(|| notify_error(msg::INVALID_DATA))?;
        meta_sum += sde.types.attributes(slot.type_id).find_map(|(id, value)| (id == infinity_core::consts::dogma::dynamic_items::ATTR_META_LEVEL).then_some(value)).or_else(|| ty.meta_level.map(|level| level as f64)).ok_or_else(|| notify_error(msg::INVALID_DATA))?;
    }
    if !meta_sum.is_finite() || meta_sum < mutation.input_item_meta_level_sum as f64 { return Err(notify_error(msg::INCOMPATIBLE)); }
    let selected: BTreeSet<_> = guarantees.iter().copied().collect();
    if selected.len() != guarantees.len() { return Err(notify_error(msg::INVALID_ARGUMENT)); }
    for id in &selected {
        let range = mutation.attributes.get(id).ok_or_else(|| notify_error(msg::INVALID_ARGUMENT))?;
        if !range.can_ensure_good || (if range.high_is_good { range.min.max(range.max) < 1.0 } else { range.min.min(range.max) > 1.0 }) { return Err(notify_error(msg::INVALID_ARGUMENT)); }
    }
    // Capture unit draws once; the shared creation path interpolates the admitted
    // favorable interval directly, avoiding a normalized-factor round trip.
    Ok(mutation.attributes.keys().map(|&id| (id, sample())).collect())
}
