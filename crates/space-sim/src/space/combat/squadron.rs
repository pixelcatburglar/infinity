//! Squadron typed health: one ball, one fixed front member, shield-only pools.
//! Each member keeps its own effective shield capacity and resonance; a real
//! sub-hit is applied to the front member only and its excess never spills to
//! the next member. A member whose shield reaches zero becomes pending and stops
//! firing while the surviving members stay damageable. The wire projection is a
//! single live squadron ball: `((front_fraction, 0.0, filetime), 1.0, 1.0)`.
//! Ordinary ships and drones keep the unchanged single `Condition` authority.

use std::collections::BTreeSet;

/// Read-only preparation for one immediate actor-local resource commit.
/// The token is consumed, never cloned or retained across an actor turn.
pub(crate) struct SlotExpenditure {
    index: usize,
    members: u16,
    projection: crate::space::fighters::resources::SlotProjection,
}

/// One squadron member's durable identity and shield pool.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Member {
    /// Roster ordinal in the fixed front order.
    pub(crate) ordinal: u8,
    /// Persisted roster generation this member belongs to.
    pub(crate) roster_generation: i64,
    /// This member's own persisted incarnation. A squadron does not share one.
    pub(crate) incarnation: i64,
    /// Last checkpoint revision written for this member row.
    pub(crate) checkpoint_revision: i64,
    pub(crate) shield: f64,
    /// Absolute capacity this member's shield fraction is measured against.
    pub(crate) capacity: f64,
    pub(crate) resonance: [f64; 4],
    /// Fixed member-local slot resources. An outer `None` is an undefined type slot.
    pub(crate) slots: crate::space::fighters::resources::MemberSlots,
}

impl Member {
    /// Fraction of the member's effective shield still standing.
    pub(crate) fn fraction(&self) -> f64 {
        if self.capacity > 0.0 { (self.shield / self.capacity).clamp(0.0, 1.0) } else { 0.0 }
    }
}


/// The front member one planned sub-hit will change. Commit applies this value;
/// it does not carry the rest of the roster.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MemberHit {
    pub(crate) ordinal: u8,
    pub(crate) roster_generation: i64,
    pub(crate) incarnation: i64,
    pub(crate) revision: i64,
    pub(crate) old_shield: f64,
    pub(crate) new_shield: f64,
    pub(crate) dealt: f64,
    pub(crate) killed: bool,
}

/// One survivor row the checkpoint should write. Pending and settled members are absent.
#[derive(Clone, Debug)]
pub(crate) struct MemberWrite {
    pub roster_generation: i64,
    pub ordinal: u8,
    pub incarnation: i64,
    pub expected_revision: i64,
    pub shield: f64,
    pub slots: crate::space::fighters::resources::MemberSlots,
}

/// A member row the existing checkpoint actually saved.
#[derive(Clone)]
pub(crate) struct SavedMember {
    pub roster_generation: i64,
    pub ordinal: u8,
    pub incarnation: i64,
    pub expected_revision: i64,
    pub revision: i64,
    pub shield: f64,
    pub slots: crate::space::fighters::resources::MemberSlots,
}

/// Survivors captured for one squadron checkpoint, not a second live roster.
#[derive(Clone, Debug)]
pub(crate) struct SquadronCapture {
    pub item_id: i64,
    pub generation: u64,
    pub revision: u64,
    pub sampled_at: i64,
    pub members: Vec<MemberWrite>,
    pub entry: std::sync::Arc<Entry>,
}

/// Rows one committed attempt saved, plus whether that was every captured survivor.
#[derive(Clone)]
pub(crate) struct SquadronSave {
    pub item_id: i64,
    pub sampled_at: i64,
    pub generation: u64,
    pub revision: u64,
    pub complete: bool,
    pub saved: Vec<SavedMember>,
}

/// Single item ids and the member rows one committed attempt actually saved.
/// A partial squadron keeps its saved rows and does not count as a saved actor.
#[derive(Clone, Default)]
pub(crate) struct CommittedCheckpoint {
    pub singles: Vec<i64>,
    pub saves: Vec<SquadronSave>,
}

impl CommittedCheckpoint {
    pub(crate) fn saved(&self, item: i64) -> bool {
        self.singles.contains(&item) || self.saves.iter().any(|save| save.item_id == item && save.complete)
    }

}

/// Ordinary three-layer checkpoint. A squadron capture is the other variant, not armor or hull.
#[derive(Clone, Debug)]
pub(crate) struct SingleCapture {
    pub item_id: i64,
    pub generation: u64,
    pub revision: u64,
    pub shield: f64,
    pub armor_damage: f64,
    pub hull_damage: f64,
    pub sampled_at: i64,
}

#[derive(Clone, Debug)]
pub(crate) enum DirtyConditionCapture {
    Single(SingleCapture),
    Squadron(SquadronCapture),
}

/// One pending casualty captured for the single owned loss batch.
/// `shield` is the absolute pre-hit value the actor restores on a known rollback.
/// `quantity` is the locked stack size at capture, not a per-casualty constant.
/// The durable member row's shield is a checkpoint projection that legitimately
/// lags the live value, so `checkpoint_revision` is its write fence.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LossMember {
    pub roster_generation: i64,
    pub ordinal: u8,
    pub incarnation: i64,
    pub checkpoint_revision: i64,
    pub shield: f64,
    pub quantity: i64,
    pub owner_id: i64,
    pub location_id: i64,
    pub type_id: i32,
    pub singleton: bool,
}

/// The durable state one loss attempt must still see before it may write.
/// Captured under the original item, squadron and tube locks, then each member
/// row lock, and kept with the token: an unknown outcome is resolved against
/// this value, never against a fresh read of rows the commit may have cleared.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LossPreimage {
    /// Carrier control, tube and roster generation that named the squadron.
    pub binding: infinity_storage::dao::items::fighters::Binding,
    /// The locked item row: quantity authority and the real custody flag.
    pub item: infinity_storage::dao::items::fighters::LockedItem,
    /// One locked member row per captured casualty, in ascending ordinal order.
    pub members: Vec<infinity_storage::dao::fighters::members::Member>,
}

/// The one owned loss currently in flight for a squadron. Further kills stay
/// pending in the squadron and do not replace this token.
#[derive(Clone, Debug)]
pub(crate) struct MemberLossBatch {
    pub token: u64,
    pub squadron_id: i64,
    pub generation: u64,
    pub settled_at: i64,
    pub terminal: bool,
    /// Set while a deferred worker owns the token. Wake retries only when this is clear.
    pub in_flight: bool,
    /// The durable preimage read under the loss locks before the first possible
    /// write. A later claim reuses this value; it is never recaptured.
    pub preimage: Option<LossPreimage>,
    /// The damage fact of the killing hit. It enters the outbox only with the
    /// member write, so a rolled-back attempt publishes nothing.
    pub pending_damage: Option<crate::space::combat_facts::PendingDamage>,
    /// Optional terminal action, retained by the original owned loss token.
    pub completion: Option<std::sync::Arc<crate::services::combat::fighter_loss::MemberLossCompletion>>,
    pub members: Vec<LossMember>,
}

/// What a reacquired gate proved about one captured batch.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LossProof {
    /// The transaction is known not to have committed, and every row still
    /// equals the captured preimage.
    RolledBack,
    /// The receipt is durable. `preimage` is the value the attempt captured
    /// before its writes, kept for the controller and tube notices.
    Committed { preimage: Option<LossPreimage> },
    /// The commit outcome is not yet known. Keep the token and the batch.
    Unknown,
}

/// A known rollback returns one captured casualty to the live front, and only
/// while its shield is still the captured value. A newer survivor shield, a
/// different incarnation, or a member already settled stays untouched.
pub(crate) fn restore_pending(squadron: &mut Squadron, captured: &LossMember) -> bool {
    let Some(index) = squadron.members.iter().position(|member| member.roster_generation == captured.roster_generation
        && member.ordinal == captured.ordinal && member.incarnation == captured.incarnation) else { return false };
    if squadron.settled.contains(&captured.ordinal) { return false; }
    if squadron.pending.contains(&captured.ordinal) {
        if squadron.members[index].shield != 0.0 { return false; }
        squadron.members[index].shield = captured.shield;
        squadron.pending.remove(&captured.ordinal);
        return true;
    }
    squadron.members[index].shield == captured.shield
}

impl DirtyConditionCapture {
    pub(crate) fn single(&self) -> Option<&SingleCapture> {
        match self { Self::Single(capture) => Some(capture), Self::Squadron(_) => None }
    }
    pub(crate) fn squadron(&self) -> Option<&SquadronCapture> {
        match self { Self::Squadron(capture) => Some(capture), Self::Single(_) => None }
    }
}

/// One dirty checkpoint for this ball: the ordinary three layers, or squadron survivors.
pub(crate) fn capture(system: &super::super::System, ship: i64, persistent: bool, at: i64) -> Option<DirtyConditionCapture> {
    let record = system.actor_combat.get(&ship)?;
    if !persistent || at != system.nativefact_clock { return None; }
    if let Some(squadron) = record.health.squadron() {
        if record.revision == record.saved_revision { return None; }
        let members = squadron.member_writes();
        if members.is_empty() { return None; }
        return Some(DirtyConditionCapture::Squadron(SquadronCapture {
            item_id: ship, generation: record.membership_generation, revision: record.revision, sampled_at: at, members, entry: squadron.entry.clone(),
        }));
    }
    let (condition, revision, sampled_at) = match record.pending.as_ref() {
        Some(super::PendingCombat::Dying { snapshot, .. }) =>
            (&snapshot.condition, snapshot.before_revision, snapshot.lethal_at),
        _ => (record.health.single()?, record.revision, at),
    };
    if revision == record.saved_revision { return None; }
    let dt = sampled_at.saturating_sub(condition.shield_at).max(0) as f64 / super::FILETIME_SECOND as f64;
    Some(DirtyConditionCapture::Single(SingleCapture {
        item_id: ship, generation: record.membership_generation, revision,
        shield: super::recharge(condition.now[0], condition.stats.max[0], condition.stats.shield_tau_ms, dt),
        armor_damage: condition.stats.max[1] - condition.now[1],
        hull_damage: condition.stats.max[2] - condition.now[2], sampled_at,
    }))
}

/// The actor result of one proved member-loss attempt.
pub(crate) enum LossStep {
    /// The token matched. `next` is the queued casualty now in flight, if any.
    Settled {
        next: Option<MemberLossBatch>,
        completion: Option<std::sync::Arc<crate::services::combat::fighter_loss::MemberLossCompletion>>,
    },
    /// The token, generation, or captured shield did not match. The batch stays.
    Rejected,
}

/// Opens the one in-flight batch, or queues a later casualty behind it.
/// A killed member without a ball is an error and must not be applied.
/// A killing hit needs one unused unit of the resident stack. A non-killing hit does not.
pub(crate) fn stack_covers(record: &super::ActorCombatRecord, hit: &MemberHit) -> bool {
    if !hit.killed { return true; }
    let owned = record.member_loss.as_ref().map_or(0, |batch| batch.members.len()) + record.member_loss_queue.len();
    i64::try_from(owned + 1).is_ok_and(|needed| record.stack >= needed)
}

/// `quantity` is the resident stack while this batch is the owned one.
/// Non-killing hits still commit their fenced shield change without opening a batch.
pub(crate) fn stage_member_loss(
    system: &mut super::super::System, target: i64, hit: Option<&MemberHit>,
    pending: Option<&crate::space::combat_facts::PendingDamage>, at: i64, quantity: i64,
) -> Result<Option<MemberLossBatch>, ()> {
    let Some(hit) = hit else { return Ok(None) };
    if !hit.killed {
        return system.actor_combat.get_mut(&target)
            .is_some_and(|record| record.health.squadron_mut().is_some_and(|squadron| squadron.apply_hit(hit)))
            .then_some(None).ok_or(());
    }
    if quantity <= 0 { return Ok(None); }
    let custody = system.ball(target).map(|ball| (ball.owner_id, ball.type_id));
    let Some((owner_id, type_id)) = custody else { return Err(()) };
    let token = super::super::targeting::next_generation();
    let Some(record) = system.actor_combat.get_mut(&target) else { return Err(()) };
    let live = record.health.squadron().ok_or(())?.live();
    if !record.health.squadron_mut().is_some_and(|squadron| squadron.apply_hit(hit)) { return Err(()) }
    let owned = record.member_loss.is_none();
    let batch = MemberLossBatch {
        token, squadron_id: target, generation: record.membership_generation, settled_at: at,
        terminal: live == 1, in_flight: owned, preimage: None, pending_damage: pending.cloned(), completion: None,
        members: vec![LossMember {
            roster_generation: hit.roster_generation, ordinal: hit.ordinal, incarnation: hit.incarnation,
            checkpoint_revision: hit.revision, shield: hit.old_shield,
            quantity: if owned { quantity } else { 0 },
            owner_id, location_id: system.id, type_id, singleton: true,
        }],
    };
    if owned {
        record.member_loss = Some(batch.clone());
        Ok(Some(batch))
    } else {
        record.member_loss_queue.push(batch);
        Ok(None)
    }
}

/// A kamikaze terminal spends the actual living cohort through the same owned
/// member-loss runner as hostile damage, with one original receipt batch.
/// It cannot race an already-owned casualty or turn a pending death live.
pub(crate) fn can_expend_cohort(system: &super::super::System, source: i64) -> bool {
    system.actor_combat.get(&source).is_some_and(|record| {
        record.phase == super::CombatPhase::Live && record.revision.checked_add(1).is_some()
            && record.member_loss.is_none() && record.member_loss_queue.is_empty()
            && record.health.squadron().is_some_and(|squadron| squadron.live() > 0
                && record.stack == squadron.live() as i64)
    })
}

pub(crate) fn expend_cohort(
    system: &mut super::super::System, source: i64, at: i64,
    completion: Option<std::sync::Arc<crate::services::combat::fighter_loss::MemberLossCompletion>>,
) -> Option<MemberLossBatch> {
    if !can_expend_cohort(system, source) { return None; }
    let ball = system.ball(source)?;
    let (owner_id, type_id, location_id) = (ball.owner_id, ball.type_id, system.id);
    let record = system.actor_combat.get_mut(&source)?;
    let revision = record.revision.checked_add(1)?;
    let squadron = record.health.squadron_mut()?;
    let quantity = record.stack;
    let members = squadron.checkpointable().map(|member| LossMember {
        roster_generation: member.roster_generation, ordinal: member.ordinal,
        incarnation: member.incarnation, checkpoint_revision: member.checkpoint_revision,
        shield: member.shield, quantity, owner_id, location_id, type_id, singleton: true,
    }).collect();
    for member in &mut squadron.members {
        if squadron.settled.contains(&member.ordinal) || squadron.pending.contains(&member.ordinal) { continue; }
        member.shield = 0.0;
        squadron.pending.insert(member.ordinal);
    }
    let batch = MemberLossBatch {
        token: super::super::targeting::next_generation(), squadron_id: source,
        generation: record.membership_generation, settled_at: at,
        terminal: true, in_flight: true, preimage: None, pending_damage: None, completion, members,
    };
    record.revision = revision;
    record.member_loss = Some(batch.clone());
    Some(batch)
}

fn promote(record: &mut super::ActorCombatRecord) -> Option<MemberLossBatch> {
    let mut next = if record.member_loss_queue.is_empty() { None } else { Some(record.member_loss_queue.remove(0)) };
    if let Some(batch) = next.as_mut() {
        let last = record.health.squadron().is_some_and(|squadron| squadron.live() == 0) && record.member_loss_queue.is_empty();
        batch.terminal = last;
        batch.in_flight = true;
        let stack = record.stack;
        for member in &mut batch.members { member.quantity = stack; }
    }
    record.member_loss = next.clone();
    next
}

/// Settles the captured ordinals for this token and promotes the next queued casualty.
pub(crate) fn settle_member_loss(system: &mut super::super::System, ship: i64, token: u64, generation: u64) -> LossStep {
    let Some(record) = system.actor_combat.get_mut(&ship) else { return LossStep::Rejected };
    let Some(batch) = record.member_loss.as_ref() else { return LossStep::Rejected };
    if batch.token != token || batch.generation != generation { return LossStep::Rejected; }
    let Some(squadron) = record.health.squadron_mut() else { return LossStep::Rejected };
    for member in &batch.members {
        let Some(row) = squadron.members.iter().find(|row| row.ordinal == member.ordinal) else { return LossStep::Rejected };
        if row.roster_generation != member.roster_generation || row.incarnation != member.incarnation || row.checkpoint_revision != member.checkpoint_revision { return LossStep::Rejected; }
        if !squadron.pending.contains(&member.ordinal) && !squadron.settled.contains(&member.ordinal) { return LossStep::Rejected; }
    }
    for member in &batch.members {
        if squadron.pending.contains(&member.ordinal) { squadron.settle(member.ordinal); }
    }
    record.stack = record.stack.saturating_sub(i64::try_from(batch.members.len()).unwrap_or(0)).max(0);
    let completion = record.member_loss.take().and_then(|batch| batch.completion);
    LossStep::Settled { next: promote(record), completion }
}

/// Known rollback. Restores a captured member only while its shield is unchanged.
pub(crate) fn rollback_member_loss(system: &mut super::super::System, ship: i64, token: u64, generation: u64) -> LossStep {
    let Some(record) = system.actor_combat.get_mut(&ship) else { return LossStep::Rejected };
    let Some(batch) = record.member_loss.as_ref() else { return LossStep::Rejected };
    if batch.token != token || batch.generation != generation { return LossStep::Rejected; }
    let Some(squadron) = record.health.squadron_mut() else { return LossStep::Rejected };
    for member in &batch.members {
        let live = squadron.members.iter().any(|row| row.ordinal == member.ordinal && row.shield == member.shield)
            && !squadron.pending.contains(&member.ordinal) && !squadron.settled.contains(&member.ordinal);
        if !live && !restore_pending(squadron, member) { return LossStep::Rejected; }
    }
    let completion = record.member_loss.take().and_then(|batch| batch.completion);
    LossStep::Settled { next: promote(record), completion }
}

/// Unknown commit. The token and the queue stay until a receipt proves them.
pub(crate) fn release_member_loss(system: &mut super::super::System, ship: i64, token: u64, generation: u64) -> bool {
    let Some(record) = system.actor_combat.get_mut(&ship) else { return false };
    let Some(batch) = record.member_loss.as_mut() else { return false };
    if batch.token != token || batch.generation != generation { return false; }
    batch.in_flight = false;
    true
}

/// Batches whose worker is gone. Claiming marks them in flight again.
pub(crate) fn claim_member_losses(system: &mut super::super::System) -> Vec<(i64, MemberLossBatch)> {
    let mut claimed = Vec::new();
    for (ship, record) in system.actor_combat.iter_mut() {
        if let Some(batch) = record.member_loss.as_mut().filter(|batch| !batch.in_flight) {
            batch.in_flight = true;
            claimed.push((*ship, batch.clone()));
        }
    }
    claimed
}

/// Drops the actor record of a squadron whose last member committed. The item
/// and its tube binding are gone, so nothing can be checkpointed again; the
/// member-loss receipts deliberately outlive the item and are untouched here.
pub(crate) fn remove_lost(system: &mut super::super::System, ship: i64) -> bool {
    system.stop_fighter_abilities(ship);
    system.actor_combat.remove(&ship).is_some()
}

/// The committed survivor projection: terminal, live member count and the
/// front fraction the wire shows while the squadron is still live.
pub(crate) fn projection(system: &super::super::System, ship: i64) -> Option<(bool, i64, f64)> {
    let squadron = system.actor_combat.get(&ship)?.health.squadron()?;
    Some((squadron.terminal(), i64::try_from(squadron.live()).unwrap_or(0), squadron.front().map_or(0.0, Member::fraction)))
}


/// What the actor still knows about one loss token. A `Resolved` answer is never
/// durable evidence by itself: the caller must prove the attempt with its receipts.
pub(crate) enum LossResume {
    /// The attempt is still owned and kept its captured preimage.
    Preimage(LossPreimage),
    /// The attempt is still owned but has not captured a preimage yet.
    Owned,
    /// The record is gone, no batch is owned, or a different token owns the slot.
    Resolved,
}

/// Reads the actor's own state for a token without touching any other batch.
pub(crate) fn resume(system: &super::super::System, ship: i64, token: u64, generation: u64) -> LossResume {
    match system.actor_combat.get(&ship).and_then(|record| record.member_loss.as_ref()) {
        Some(owned) if owned.token == token && owned.generation == generation => match owned.preimage.clone() {
            Some(preimage) => LossResume::Preimage(preimage),
            None => LossResume::Owned,
        },
        _ => LossResume::Resolved,
    }
}

/// Keeps a fenced preimage on the owned batch while the token still matches.
/// The first capture wins and a later claim never replaces it; a token that no
/// longer names the owned batch yields None, so no caller substitutes its own read.
pub(crate) fn retain_preimage(system: &mut super::super::System, ship: i64, token: u64, generation: u64,
    preimage: LossPreimage) -> Option<LossPreimage> {
    let owned = system.actor_combat.get_mut(&ship)?.member_loss.as_mut()?;
    if owned.token != token || owned.generation != generation { return None; }
    if owned.preimage.is_none() { owned.preimage = Some(preimage); }
    owned.preimage.clone()
}

/// A squadron's typed health: members in fixed front order, pending casualties
/// (shield exhausted, not yet settled) and settled deaths (loss COMMIT done).
#[derive(Clone, Debug)]
pub(crate) struct Squadron {
    entry: std::sync::Arc<Entry>,
    installation: Option<u64>,
    members: Vec<Member>,
    pending: BTreeSet<u8>,
    settled: BTreeSet<u8>,
    pub(in crate::space) orders: [Option<crate::space::fighters::abilities::Order>; 3],
}

/// Retained control, roster and slot fences captured with a launched squadron.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    pub control_epoch: i64,
    pub squadron_revision: i64,
    pub roster_generation: i64,
    pub fences: [Option<(i64, i64)>; 3],
    pub slots: Vec<crate::lua::content::fighters::Slot>,
    pub source: EntrySource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct MemberIdentity { pub roster_generation: i64, pub ordinal: u8, pub incarnation: i64 }
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct InstallIdentity { pub item: i64, pub type_id: i32, pub owner: i64, pub system: i64, pub singleton: bool, pub original_quantity: i64, pub content_namespace: String, pub content_version: String, pub controller_ship: Option<i64>, pub controller_character: Option<i64>, pub tube_flag: Option<i32>, pub control_epoch: i64, pub roster_generation: i64, pub members: [Option<MemberIdentity>; crate::space::fighters::resources::MAX_MEMBERS] }
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum EntrySource {
    Persisted(std::sync::Arc<InstallIdentity>),
    #[cfg(all(test, any(feature = "tests-combat", feature = "tests-effects", feature = "tests-services", feature = "tests-ships", feature = "tests-slash", feature = "tests-space")))]
    Synthetic,
}
pub(crate) struct ShieldDefense { capacity: f64, resonance: [f64; 4] }
impl ShieldDefense { pub(crate) fn new(capacity: f64, resonance: [f64; 4]) -> Option<Self> { (capacity.is_finite() && capacity > 0.0 && resonance.iter().all(|value| value.is_finite() && *value >= 0.0)).then_some(Self { capacity, resonance }) } pub(crate) fn capacity(&self) -> f64 { self.capacity } pub(crate) fn resonance(&self) -> [f64; 4] { self.resonance } }
impl Squadron {
    /// Builds a squadron from an explicit complete entry. Every member must
    /// carry a finite nonnegative shield, a positive finite capacity and valid
    /// resistance. Ordinals and incarnations must be unique, and every defined
    /// slot must have one validated member tuple.
    pub(crate) fn new(entry: Entry, members: Vec<Member>) -> Option<Self> {
        if entry.control_epoch < 0 || entry.squadron_revision < 0 || entry.roster_generation <= 0 || entry.slots.len() > 3 { return None; }
        let mut ordinals = BTreeSet::new();
        let mut incarnations = BTreeSet::new();
        let now = infinity_core::time::filetime_now();
        let valid = !members.is_empty() && members.iter().all(|member| {
            ordinals.insert(member.ordinal) && member.ordinal < 12
                && incarnations.insert(member.incarnation)
                && member.roster_generation == entry.roster_generation
                && member.incarnation > 0
                && member.checkpoint_revision >= 0
                && member.shield.is_finite() && member.shield > 0.0 && member.shield <= member.capacity
                && member.capacity.is_finite() && member.capacity > 0.0
                && member.resonance.iter().all(|resonance| resonance.is_finite() && *resonance >= 0.0)
                && entry.slots.iter().all(|slot| {
                    let Ok(index) = usize::try_from(slot.slot) else { return false };
                    let Some(Some(resource)) = member.slots.get(index) else { return false };
                    crate::space::fighters::resources::project_slot(slot, std::iter::once(resource), now).is_ok()
                })
        });
        let covered = entry.slots.iter().all(|slot| {
            let Ok(index) = usize::try_from(slot.slot) else { return false };
            entry.fences.get(index).is_some_and(|fence| fence.is_some())
                && crate::space::fighters::resources::project_slot(slot, members.iter().filter_map(|member| member.slots.get(index).and_then(|slot| slot.as_ref())), now).is_ok()
        });
        (valid && covered).then_some(Self { entry: std::sync::Arc::new(entry), installation: None, members, pending: BTreeSet::new(), settled: BTreeSet::new(), orders: [None, None, None] })
    }

    #[cfg(all(test, feature = "tests-space"))]
    pub(crate) fn entry(&self) -> &Entry { &self.entry }
    #[cfg(all(test, feature = "tests-space"))]
    pub(crate) fn entry_mut(&mut self) -> &mut Entry { std::sync::Arc::make_mut(&mut self.entry) }
    pub(crate) fn install(&mut self, installation: u64) -> bool { self.installation.replace(installation).is_none() }
    pub(crate) fn installation(&self) -> Option<u64> { self.installation }
    pub(crate) fn identity(&self) -> Option<std::sync::Arc<InstallIdentity>> {
        match &self.entry.source {
            EntrySource::Persisted(identity) => Some(identity.clone()),
            #[cfg(all(test, any(feature = "tests-combat", feature = "tests-effects", feature = "tests-services", feature = "tests-ships", feature = "tests-slash", feature = "tests-space")))]
            EntrySource::Synthetic => None,
        }
    }

    /// Rebind this entry to the detached custody binding a committed
    /// transaction already wrote: the squadron loses its controller, tube and
    /// old control epoch, and advances `control_epoch`/`squadron_revision` to
    /// the committed values. Refuses when the entry is synthetic, already
    /// detached, or does not precede the committed binding by exactly one
    /// revision; the durable write is the only authority for the new values.
    pub(crate) fn detach_persisted(&mut self, control_epoch: i64, revision: i64) -> bool {
        let entry = std::sync::Arc::make_mut(&mut self.entry);
        match &entry.source {
            EntrySource::Persisted(identity) => {
                if identity.controller_ship.is_none() || identity.controller_character.is_none() || identity.tube_flag.is_none()
                    || entry.control_epoch.checked_add(1) != Some(control_epoch)
                    || entry.squadron_revision.checked_add(1) != Some(revision) { return false; }
                let mut detached = (**identity).clone();
                detached.controller_ship = None;
                detached.controller_character = None;
                detached.tube_flag = None;
                detached.control_epoch = control_epoch;
                entry.control_epoch = control_epoch;
                entry.squadron_revision = revision;
                entry.source = EntrySource::Persisted(std::sync::Arc::new(detached));
                true
            }
            #[cfg(all(test, any(feature = "tests-combat", feature = "tests-effects", feature = "tests-services", feature = "tests-ships", feature = "tests-slash", feature = "tests-space")))]
            EntrySource::Synthetic => false,
        }
    }
    /// Shield, armor and structure fractions used by the persistent ball.
    pub(crate) fn wire_fractions(&self) -> [f64; 3] {
        if self.terminal() { [0.0, 0.0, 0.0] } else { [self.front().map_or(0.0, Member::fraction), 1.0, 1.0] }
    }


    pub(crate) fn members(&self) -> &[Member] { &self.members }
    #[cfg(all(test, any(feature = "tests-combat", feature = "tests-effects", feature = "tests-services", feature = "tests-ships", feature = "tests-slash", feature = "tests-space")))]
    pub(crate) fn members_mut(&mut self) -> &mut [Member] { &mut self.members }


    /// Survivors that can be checkpointed. Pending and settled members stay out.
    pub(crate) fn checkpointable(&self) -> impl Iterator<Item = &Member> + '_ {
        self.members.iter().filter(|member| !self.pending.contains(&member.ordinal) && !self.settled.contains(&member.ordinal))
    }

    pub(crate) fn member_writes(&self) -> Vec<MemberWrite> {
        self.checkpointable().map(|member| MemberWrite {
            roster_generation: member.roster_generation, ordinal: member.ordinal,
            incarnation: member.incarnation, expected_revision: member.checkpoint_revision,
            shield: member.fraction(), slots: member.slots,
        }).collect()
    }

    pub(crate) fn checkpoint_authority(&self) -> std::sync::Arc<Entry> { self.entry.clone() }

    /// Validate every participating tuple before the native action can begin.
    pub(crate) fn prepare_expend_slot(&self, slot: u8, at: i64) -> Option<SlotExpenditure> {
        use crate::space::fighters::resources::{Cooldown, project_slot};
        let index = usize::from(slot);
        let spec = self.entry.slots.iter().find(|spec| spec.slot == i16::from(slot))?;
        let mut members = 0u16;
        for member in self.checkpointable() {
            member.slots.get(index)?.as_ref()?;
            members |= 1u16.checked_shl(u32::from(member.ordinal))?;
        }
        let projected = project_slot(spec, self.checkpointable().filter_map(|member| member.slots[index].as_ref()), at).ok()?;
        if projected.remaining == Some(0) || projected.cooldown.is_some() { return None; }
        let cooldown = spec.cooldown_seconds.map(|seconds| Cooldown {
            started_at: at,
            ends_at: at.saturating_add(infinity_core::time::filetime_ticks_from_ms(infinity_core::time::seconds_to_ms(seconds) as f64)),
        });
        Some(SlotExpenditure { index, members, projection: crate::space::fighters::resources::SlotProjection {
            remaining: projected.remaining.map(|remaining| remaining - 1), cooldown,
        } })
    }

    /// Commit the already prepared tuples immediately after native acceptance.
    /// No target or resource refusal may be introduced after that acceptance.
    pub(crate) fn commit_expend_slot(&mut self, payment: SlotExpenditure) -> crate::space::fighters::resources::SlotProjection {
        for member in &mut self.members {
            if payment.members & (1u16 << member.ordinal) == 0 { continue; }
            let resource = member.slots[payment.index].as_mut().expect("prepared member slot");
            if let Some(remaining) = &mut resource.remaining { *remaining -= 1; }
            resource.cooldown = payment.projection.cooldown;
        }
        payment.projection
    }

    /// Records committed revisions for the captured identities. A repeat or a newer
    /// revision is left untouched. Returns whether every supplied row matched.
    pub(crate) fn acknowledge_saved(&mut self, saved: &[SavedMember]) -> bool {
        let mut complete = true;
        for row in saved {
            let Some(member) = self.members.iter_mut().find(|member| member.roster_generation == row.roster_generation
                && member.ordinal == row.ordinal && member.incarnation == row.incarnation) else {
                complete = false;
                continue;
            };
            if member.slots != row.slots || member.fraction() != row.shield { complete = false; }
            if member.checkpoint_revision == row.expected_revision {
                member.checkpoint_revision = row.revision;
            } else if member.checkpoint_revision != row.revision {
                complete = false;
            }
        }
        complete
    }

    /// The member that currently takes damage: the lowest live ordinal.
    pub(crate) fn front(&self) -> Option<&Member> {
        self.members.iter().filter(|member| !self.pending.contains(&member.ordinal) && !self.settled.contains(&member.ordinal))
            .min_by_key(|member| member.ordinal)
    }

    /// Members that are no longer firing but have not been settled yet.
    #[cfg(all(test, any(feature = "tests-combat", feature = "tests-effects", feature = "tests-services", feature = "tests-ships", feature = "tests-slash", feature = "tests-space")))]
    pub(crate) fn pending(&self) -> &BTreeSet<u8> { &self.pending }

    pub(crate) fn live(&self) -> usize { self.members.iter().filter(|member| !self.pending.contains(&member.ordinal) && !self.settled.contains(&member.ordinal)).count() }

    /// Marks one pending casualty as settled by a successful loss COMMIT. A
    /// settled member never returns to the live wire state.
    pub(crate) fn settle(&mut self, ordinal: u8) -> bool {
        self.pending.remove(&ordinal) && self.settled.insert(ordinal)
    }

    /// Whether every member has been settled by a loss COMMIT.
    pub(crate) fn terminal(&self) -> bool {
        self.members.iter().all(|member| self.settled.contains(&member.ordinal))
    }

    /// One front-member hit. The excess does not cross to the next member.
    pub(crate) fn plan_hit(&self, raw: [f64; 4], flat: bool) -> Option<MemberHit> {
        if raw.iter().any(|value| !value.is_finite() || *value < 0.0) { return None; }
        let member = self.front()?;
        if !flat && member.resonance.iter().any(|resonance| !resonance.is_finite() || *resonance < 0.0) { return None; }
        let incoming: f64 = (0..4).map(|channel| raw[channel] * if flat { 1.0 } else { member.resonance[channel] }).sum();
        if !incoming.is_finite() { return None; }
        let dealt = incoming.min(member.shield.max(0.0));
        let new_shield = member.shield - dealt;
        Some(MemberHit { roster_generation: member.roster_generation, ordinal: member.ordinal, incarnation: member.incarnation, revision: member.checkpoint_revision, old_shield: member.shield, new_shield, dealt, killed: new_shield <= 0.0 })
    }

    pub(crate) fn apply_hit(&mut self, hit: &MemberHit) -> bool {
        let Some(index) = self.members.iter().position(|member| member.roster_generation == hit.roster_generation && member.ordinal == hit.ordinal && member.incarnation == hit.incarnation && member.checkpoint_revision == hit.revision && member.shield == hit.old_shield && !self.pending.contains(&member.ordinal) && !self.settled.contains(&member.ordinal)) else { return false };
        self.members[index].shield = hit.new_shield;
        if hit.killed { self.pending.insert(hit.ordinal); }
        true
    }

    /// Keeps each member's shield fraction while replacing the shared fitted defense.
    pub(crate) fn redefense(&mut self, capacity: f64, resonance: [f64; 4]) -> bool {
        if !capacity.is_finite() || capacity <= 0.0 || resonance.iter().any(|value| !value.is_finite() || *value < 0.0) { return false; }
        if self.members.iter().all(|member| member.capacity == capacity && member.resonance == resonance) { return false; }
        for member in &mut self.members {
            let fraction = member.fraction();
            member.capacity = capacity;
            member.resonance = resonance;
            member.shield = (fraction * capacity).clamp(0.0, capacity);
        }
        true
    }

}
