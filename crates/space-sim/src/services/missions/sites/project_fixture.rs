//! Read-only access to the NPCs spawned by the real mission site driver.
pub(in crate::services::missions) fn encounter_npcs(character:i64,agent:i64)->Vec<i64>{
    infinity_core::poison::lock_or_exit(super::sites().lock())
        .get(&(character,agent)).expect("the actual accepted mission site must exist").npcs.clone()
}
