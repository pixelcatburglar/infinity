//! Shared fitting-apply plan types: slot ordering and fitted-item partitioning.
//! Slot order mirrors `fittingSvc.py`'s saved-fit apply: subsystems land first
//! (they decide how many subsystem slots the hull has), then rigs, then
//! everything else by flag, in the same order the online gate needs.

use infinity_core::consts::{FLAG_FITTING_FIRST, FLAG_FITTING_LAST, FLAG_RIG_FIRST, FLAG_RIG_LAST, FLAG_SUBSYSTEM_FIRST, FLAG_SUBSYSTEM_LAST};
use infinity_storage::dao::items::loading::Item;
use infinity_service::inventory::is_fitting_flag;

/// Ordinary high/med/low slot flags: the only rack family a strip unloads
/// and the only one a saved fit swaps occupant-first.
pub(super) fn is_ordinary_slot(flag: i32) -> bool {
    (FLAG_FITTING_FIRST..=FLAG_FITTING_LAST).contains(&flag)
}

pub(in crate::services) fn is_rig_flag(flag: i32) -> bool {
    (FLAG_RIG_FIRST..=FLAG_RIG_LAST).contains(&flag)
}

pub(super) fn is_subsystem_flag(flag: i32) -> bool {
    (FLAG_SUBSYSTEM_FIRST..=FLAG_SUBSYSTEM_LAST).contains(&flag)
}

/// One `modulesByFlag` entry: a slot the saved fit wants filled.
#[derive(Clone, Copy)]
pub(in crate::services) struct SlotRequest {
    pub flag: i32,
    pub type_id: i32,
}

/// Slot apply order: subsystems, rigs, then everything else by flag.
pub(super) fn apply_order(slots: &mut [SlotRequest]) {
    slots.sort_by_key(|slot| {
        let rank = if is_subsystem_flag(slot.flag) { 0 } else if is_rig_flag(slot.flag) { 1 } else { 2 };
        (rank, slot.flag)
    });
}

/// Direct children of the ship partitioned by the fitting surface.
/// `fitted` holds ordinary slots, rigs and subsystems so occupant checks see
/// what a saved fit must not displace.
/// `retained` is hidden modifiers, cargo and every other bay.
pub(super) struct Fitted<'a> {
    pub fitted: Vec<&'a Item>,
    pub retained: Vec<&'a Item>,
}

pub(super) fn partition(children: &[Item]) -> Fitted<'_> {
    let mut fitted = Vec::new();
    let mut retained = Vec::new();
    for item in children {
        if is_fitting_flag(item.flag_id) { fitted.push(item) } else { retained.push(item) }
    }
    Fitted { fitted, retained }
}
