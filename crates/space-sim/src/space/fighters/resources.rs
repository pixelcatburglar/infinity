//! Canonical member-local slot resources and conservative projections.
use crate::lua::content::fighters::{FighterType, Slot};

pub(crate) const MAX_MEMBERS: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cooldown { pub started_at: i64, pub ends_at: i64 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MemberSlot { pub remaining: Option<i64>, pub cooldown: Option<Cooldown> }

pub(crate) type MemberSlots = [Option<MemberSlot>; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SlotProjection { pub remaining: Option<i64>, pub cooldown: Option<Cooldown> }

/// Initial values are only for physical members independently proved pristine.
pub(crate) fn pristine(spec: &FighterType) -> Result<MemberSlots, &'static str> {
    let mut slots = [None; 3];
    for slot in &spec.slots {
        let index = usize::try_from(slot.slot).map_err(|_| "invalid fighter slot")?;
        let target = slots.get_mut(index).ok_or("invalid fighter slot")?;
        if target.is_some() || slot.charges.is_some_and(|cap| cap < 0) { return Err("invalid fighter slot definition"); }
        *target = Some(MemberSlot { remaining: slot.charges.map(i64::from), cooldown: None });
    }
    Ok(slots)
}

/// Project a complete nonempty roster without changing any stored member tuple.
pub(crate) fn project_slot<'a>(slot: &Slot, members: impl Iterator<Item = &'a MemberSlot>, now: i64) -> Result<SlotProjection, &'static str> {
    let mut count = 0;
    let mut remaining = slot.charges.map(i64::from);
    let mut cooldown: Option<Cooldown> = None;
    for member in members {
        count += 1;
        match (slot.charges, member.remaining) {
            (Some(cap), Some(value)) if cap >= 0 && value >= 0 && value <= i64::from(cap) => {
                remaining = Some(remaining.expect("finite slot").min(value));
            }
            (None, None) => {}
            _ => return Err("invalid fighter member charges"),
        }
        if let Some(candidate) = member.cooldown {
            if candidate.ends_at < candidate.started_at { return Err("invalid fighter cooldown"); }
            if candidate.ends_at > now && cooldown.is_none_or(|current| candidate.ends_at > current.ends_at) { cooldown = Some(candidate); }
        }
    }
    if count == 0 { return Err("empty fighter roster"); }
    Ok(SlotProjection { remaining, cooldown })
}

#[cfg(all(test, feature = "tests-space"))]
mod tests;
