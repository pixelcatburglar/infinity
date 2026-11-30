//! Cold loading of one exact persisted fighter roster and its member resources.
use infinity_storage::dao::fighters::{abilities, members, Squadron};
use infinity_storage::dao::items::fighters::LockedItem;
use infinity_storage::Executor;
use crate::lua::content::fighters::FighterType;
use infinity_service::call::{db_err, CallError};
use crate::space::fighters::resources::{self, Cooldown, MemberSlot, MemberSlots};

pub(super) struct ColdRoster {
    pub squadron: Squadron,
    pub members: Vec<(members::Member, MemberSlots)>,
    pub fences: Vec<abilities::Ability>,
}

/// The locked durable roster a custody write revalidates and checkpoints.
/// `game.items` stays the physical quantity authority; the squadron, member,
/// slot-fence and slot-resource rows carry the roster's provenance.
pub(super) struct LockedRoster {
    pub(super) item: LockedItem,
    pub(super) squadron: Squadron,
    pub(super) members: Vec<members::Member>,
    pub(super) fences: Vec<abilities::Ability>,
    pub(super) states: Vec<abilities::MemberAbility>,
}


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Relocation {
    pub source_ordinal: i32,
    pub source_incarnation: i64,
    pub target_ordinal: i32,
    pub target_incarnation: i64,
}

pub(super) fn member_state(target: &Squadron, incarnation: i64, slot: i16, resource: &MemberSlot) -> abilities::MemberAbility {
    abilities::MemberAbility { squadron_id: target.item_id, roster_generation: target.roster_generation,
        member_incarnation: incarnation, slot, remaining: resource.remaining,
        cooldown_start: resource.cooldown.map(|value| value.started_at),
        cooldown_end: resource.cooldown.map(|value| value.ends_at) }
}

fn append_states(states: &mut Vec<abilities::MemberAbility>, target: &Squadron, incarnation: i64, slots: &MemberSlots) {
    for (slot, resource) in slots.iter().enumerate() {
        if let Some(resource) = resource {
            states.push(member_state(target, incarnation, slot as i16, resource));
        }
    }
}

/// Issue newly admitted physical members into holes of an existing roster.
pub(super) async fn issue_pristine(ex: &(impl Executor + ?Sized), target: &ColdRoster, issuance: &members::Issuance, slots: &MemberSlots) -> Result<(), CallError> {
    let invalid = || CallError::Internal(anyhow::anyhow!("invalid pristine fighter issuance"));
    let count = usize::try_from(issuance.count).map_err(db_err)?;
    if count == 0 || count > resources::MAX_MEMBERS { return Err(invalid()); }
    let mut occupied = [false; resources::MAX_MEMBERS];
    for (member, _) in &target.members {
        *occupied.get_mut(usize::try_from(member.ordinal).map_err(db_err)?).ok_or_else(invalid)? = true;
    }
    let mut states = Vec::with_capacity(count * 3);
    for index in 0..count {
        let ordinal = occupied.iter().position(|used| !used).ok_or_else(invalid)?;
        occupied[ordinal] = true;
        let incarnation = issuance.first.checked_add(index as i64).ok_or_else(invalid)?;
        let member = members::Member { squadron_id: target.squadron.item_id, roster_generation: target.squadron.roster_generation, ordinal: ordinal as i32, member_incarnation: incarnation, shield: 1.0, checkpoint_revision: 0 };
        if members::insert(ex, &member).await.map_err(db_err)? != 1 { return Err(invalid()); }
        append_states(&mut states, &target.squadron, incarnation, slots);
    }
    if abilities::insert_member_states(ex, &states).await.map_err(db_err)? != states.len() as u64 { return Err(invalid()); }
    Ok(())
}

/// Initialize only the admitted members of a proven ordinary stack.
pub(super) async fn initialize_pristine(ex: &(impl Executor + ?Sized), target: &Squadron, issuance: &members::Issuance, spec: &FighterType) -> Result<(), CallError> {
    let slots = resources::pristine(spec).map_err(|error| CallError::Internal(anyhow::anyhow!("{error}")))?;
    for slot in &spec.slots {
        let fence = abilities::Ability { squadron_id: target.item_id, slot: slot.slot, incarnation: 1, revision: 0 };
        if abilities::insert(ex, &fence).await.map_err(db_err)? != 1 { return Err(CallError::Internal(anyhow::anyhow!("fighter slot fence insert failed"))); }
    }
    let roster = ColdRoster { squadron: target.clone(), members: Vec::new(), fences: Vec::new() };
    issue_pristine(ex, &roster, issuance, &slots).await
}

/// Select a deterministic source suffix and unused target ordinals.
pub(super) fn plan_relocation(source: &ColdRoster, target: Option<&ColdRoster>, issuance: &members::Issuance) -> Result<Vec<Relocation>, CallError> {
    let count = usize::try_from(issuance.count).map_err(db_err)?;
    if count == 0 || count > source.members.len() || count > resources::MAX_MEMBERS { return Err(CallError::Internal(anyhow::anyhow!("invalid fighter transfer size"))); }
    let mut occupied = [false; resources::MAX_MEMBERS];
    if let Some(target) = target {
        for (member, _) in &target.members {
            let index = usize::try_from(member.ordinal).map_err(db_err)?;
            *occupied.get_mut(index).ok_or_else(|| CallError::Internal(anyhow::anyhow!("invalid fighter ordinal")))? = true;
        }
    }
    let mut result = Vec::with_capacity(count);
    for (member, _) in &source.members[source.members.len() - count..] {
        let ordinal = if target.is_none() {
            usize::try_from(member.ordinal).map_err(db_err)?
        } else {
            occupied.iter().position(|used| !used).ok_or_else(|| CallError::Internal(anyhow::anyhow!("fighter destination is full")))?
        };
        let used = occupied.get_mut(ordinal).ok_or_else(|| CallError::Internal(anyhow::anyhow!("invalid fighter ordinal")))?;
        if *used { return Err(CallError::Internal(anyhow::anyhow!("duplicate fighter ordinal"))); }
        *used = true;
        let target_incarnation = issuance.first.checked_add(result.len() as i64).ok_or_else(|| CallError::Internal(anyhow::anyhow!("fighter incarnation overflow")))?;
        result.push(Relocation { source_ordinal: member.ordinal, source_incarnation: member.member_incarnation, target_ordinal: ordinal as i32, target_incarnation });
    }
    if result.len() != count { return Err(CallError::Internal(anyhow::anyhow!("fighter destination is full"))); }
    Ok(result)
}

/// Relocate existing HP and slot tuples without inventing loss receipts.
pub(super) async fn apply_relocation(ex: &(impl Executor + ?Sized), source: &ColdRoster, target: &Squadron, moves: &[Relocation]) -> Result<(), CallError> {
    let invalid = || CallError::Internal(anyhow::anyhow!("fighter relocation changed during transfer"));
    let mut states = Vec::with_capacity(moves.len() * 3);
    for relocation in moves {
        let (old, slots) = source.members.iter().find(|(member, _)| member.ordinal == relocation.source_ordinal && member.member_incarnation == relocation.source_incarnation).ok_or_else(invalid)?;
        if members::remove(ex, old.squadron_id, old.roster_generation, old.ordinal, old.member_incarnation, old.checkpoint_revision).await.map_err(db_err)? != 1 { return Err(invalid()); }
        let member = members::Member { squadron_id: target.item_id, roster_generation: target.roster_generation, ordinal: relocation.target_ordinal, member_incarnation: relocation.target_incarnation, shield: old.shield, checkpoint_revision: 0 };
        if members::insert(ex, &member).await.map_err(db_err)? != 1 { return Err(invalid()); }
        append_states(&mut states, target, member.member_incarnation, slots);
    }
    if abilities::insert_member_states(ex, &states).await.map_err(db_err)? != states.len() as u64 { return Err(invalid()); }
    Ok(())
}

/// Missing or contradictory persisted state is never treated as pristine.
pub(super) async fn prepare(ex: &(impl Executor + ?Sized), item: &LockedItem, squadron: Squadron, spec: &FighterType) -> Result<ColdRoster, CallError> {
    let item_id = squadron.item_id;
    let generation = squadron.roster_generation;
    let invalid = || CallError::Internal(anyhow::anyhow!("incomplete fighter provenance for item {item_id} roster {generation}"));
    if item.type_id != spec.type_id || item.quantity <= 0 || item.quantity > resources::MAX_MEMBERS as i64 { return Err(invalid()); }
    let members = members::lock_roster(ex, squadron.item_id, squadron.roster_generation).await.map_err(db_err)?;
    if members.len() != item.quantity as usize || members::live_has_receipts(ex, squadron.item_id, squadron.roster_generation).await.map_err(db_err)? { return Err(invalid()); }
    let fences = abilities::lock_fences(ex, squadron.item_id).await.map_err(db_err)?;
    if fences.len() != spec.slots.len() || spec.slots.iter().any(|slot| !fences.iter().any(|fence| fence.slot == slot.slot)) { return Err(invalid()); }
    let rows = abilities::member_states(ex, squadron.item_id, squadron.roster_generation).await.map_err(db_err)?;
    let row_count = rows.len();
    let mut tuples: Vec<_> = members.into_iter().map(|member| (member, [None; 3])).collect();
    for row in rows {
        let index = usize::try_from(row.slot).map_err(|_| invalid())?;
        let incarnation = row.member_incarnation;
        let slot_id = row.slot;
        let (_, slots) = tuples.iter_mut().find(|(member, _)| member.member_incarnation == incarnation)
            .ok_or_else(|| CallError::Internal(anyhow::anyhow!("fighter item {item_id} roster {generation} has unknown member {incarnation} slot {slot_id}")))?;
        let target = slots.get_mut(index).ok_or_else(invalid)?;
        if target.is_some() || !spec.slots.iter().any(|slot| slot.slot == row.slot) {
            return Err(CallError::Internal(anyhow::anyhow!("fighter item {item_id} roster {generation} member {incarnation} has duplicate or undefined slot {slot_id}")));
        }
        let cooldown = match (row.cooldown_start, row.cooldown_end) {
            (Some(started_at), Some(ends_at)) => Some(Cooldown { started_at, ends_at }),
            (None, None) => None,
            _ => return Err(invalid()),
        };
        *target = Some(MemberSlot { remaining: row.remaining, cooldown });
    }
    for slot in &spec.slots {
        let index = usize::try_from(slot.slot).map_err(|_| invalid())?;
        if index >= 3 { return Err(invalid()); }
        for (member, slots) in &tuples {
            if slots[index].is_none() {
                return Err(CallError::Internal(anyhow::anyhow!("fighter item {item_id} roster {generation} member {} missing slot {}", member.member_incarnation, slot.slot)));
            }
        }
        resources::project_slot(slot, tuples.iter().map(|(_, slots)| slots[index].as_ref().expect("validated slot")), infinity_core::time::filetime_now()).map_err(|_| invalid())?;
    }
    if row_count != tuples.len() * spec.slots.len() { return Err(invalid()); }
    Ok(ColdRoster { squadron, members: tuples, fences })
}
