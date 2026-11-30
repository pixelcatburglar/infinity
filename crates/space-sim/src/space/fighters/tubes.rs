//! Tube flag vocabulary, durable phases and the pinned original stage delay.
//! Flags follow the client `inventorycommon.const` set: `flagFighterTube0`
//! through `flagFighterTube4`, so five tubes is the real client bound, not an
//! invented protocol limit. The schema stores the phase text and one absolute
//! deadline per task.
/// Client `inventorycommon.const.flagFighterTube0`.
pub(crate) const TUBE_FLAG_BASE: i32 = 159;
/// Client defines `flagFighterTube0..flagFighterTube4` and nothing above it.
pub(crate) const MAX_TUBES: usize = 5;

pub(crate) const EMPTY: &str = "EMPTY";
pub(crate) const LOADING: &str = "LOADING";
pub(crate) const READY: &str = "READY";
pub(crate) const LAUNCHING: &str = "LAUNCHING";
pub(crate) const INSPACE: &str = "INSPACE";
pub(crate) const RECALLING: &str = "RECALLING";
pub(crate) const LANDING: &str = "LANDING";
pub(crate) const REFUELLING: &str = "REFUELLING";
pub(crate) const UNLOADING: &str = "UNLOADING";


/// Zero-based slot for one tube flag; a flag outside the tube range is refused.
pub(crate) fn tube_slot(flag: i32) -> Option<usize> {
    let slot = usize::try_from(flag.checked_sub(TUBE_FLAG_BASE)?).ok()?;
    (slot < MAX_TUBES).then_some(slot)
}

/// Whether a tube in this phase still occupies its loaded squadron.
pub(crate) fn phase_is_loaded(phase: &str) -> bool {
    matches!(phase, READY | LAUNCHING | INSPACE | RECALLING | LANDING | REFUELLING)
}

