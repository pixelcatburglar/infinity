//! Proof of a returning squadron's captured survivor cohort against durable loss receipts.
//! This does not prove placement, terminal disposition, or a transaction commit.

use infinity_storage::dao::fighters::members::Member;
use infinity_storage::Executor;
use crate::services::combat::fighter_loss::{member_receipt, MemberReceipt};
use crate::space::combat::{ActorConditionSnapshot, squadron::InstallIdentity};

pub(super) struct VerifiedCohort {
    survivors: usize,
}

pub(super) enum CohortProof { Verified(VerifiedCohort), Unknown }

pub(super) struct LockedReturn {
    pub(super) roster: super::inventory::LockedRoster,
    tube: infinity_storage::dao::fighters::tubes::Tube,
    cohort: VerifiedCohort,
}

pub(super) enum LockedProof { Locked(LockedReturn), Unknown }

fn baseline_valid(baseline: &InstallIdentity) -> bool {
    let count = baseline.members.iter().flatten().count();
    count != 0 && i64::try_from(count).ok() == Some(baseline.original_quantity)
        && !baseline.members.iter().enumerate().any(|(index, entry)| entry.as_ref().is_some_and(|member| {
            member.roster_generation <= 0 || member.roster_generation != baseline.roster_generation || member.incarnation <= 0
                || usize::from(member.ordinal) != index
                || baseline.members[..index].iter().flatten().any(|other| other.ordinal == member.ordinal || other.incarnation == member.incarnation)
        }))
}

pub(super) fn task_matches_baseline(task: &super::lifecycle::OwnedTask, baseline: &InstallIdentity) -> bool {
    baseline_valid(baseline) && task.item_flag == 0 && task.item_singleton && baseline.singleton
        && task.ship > 0 && task.squadron > 0 && task.controller > 0 && task.item_location > 0
        && task.item_owner > 0 && task.item_type > 0 && task.item_quantity > 0
        && task.roster_generation > 0 && task.control_epoch >= 0
        && !task.content_namespace.is_empty() && !task.content_version.is_empty()
        && crate::space::fighters::tubes::tube_slot(task.tube_flag).is_some()
        && baseline.item == task.squadron && baseline.system == task.item_location
        && baseline.type_id == task.item_type && baseline.owner == task.item_owner
        && baseline.content_namespace == task.content_namespace && baseline.content_version == task.content_version
        && baseline.roster_generation == task.roster_generation && baseline.control_epoch == task.control_epoch
        && baseline.controller_ship == Some(task.ship) && baseline.controller_character == Some(task.controller)
        && baseline.tube_flag == Some(task.tube_flag)
}

fn header_matches_task(header: &infinity_storage::dao::fighters::Squadron, task: &super::lifecycle::OwnedTask, phase: &str) -> bool {
    header.item_id == task.squadron && header.content_namespace == task.content_namespace
        && header.content_version == task.content_version && header.roster_generation == task.roster_generation
        && header.control_epoch == task.control_epoch && header.revision == task.squadron_revision
        && header.state == phase && header.controller_ship_id == Some(task.ship)
        && header.controller_character_id == Some(task.controller)
}

/// Whether every original member has its exact irreversible receipt and the
/// physical item, header and roster are already gone. A missing or contradictory
/// receipt is not a success.
pub(super) enum TerminalProof { Gone, Unknown }

/// Prove only the complete irreversible member-loss cohort, not scene or parent disposition.
pub(super) async fn prove_terminal_in(
    tx: &crate::db::Transaction<'_>, task: &super::lifecycle::OwnedTask, baseline: &InstallIdentity,
) -> Result<TerminalProof, infinity_storage::Error> {
    if !task_matches_baseline(task, baseline) { return Ok(TerminalProof::Unknown); }
    for member in baseline.members.iter().flatten().copied() {
        match member_receipt(tx, task.squadron, member, None).await? {
            MemberReceipt::Matched => {}
            MemberReceipt::Missing | MemberReceipt::Contradictory => return Ok(TerminalProof::Unknown),
        }
    }
    if infinity_storage::dao::items::fighters::lock_item(tx, task.squadron).await?.is_some()
        || infinity_storage::dao::fighters::read(tx, task.squadron).await?.is_some()
        || !infinity_storage::dao::fighters::members::lock_roster(tx, task.squadron, task.roster_generation).await?.is_empty() {
        return Ok(TerminalProof::Unknown);
    }
    Ok(TerminalProof::Gone)
}

/// Read the return write set under the caller's root and physical-item locks.
pub(super) async fn lock_in(
    tx: &crate::db::Transaction<'_>, task: &super::lifecycle::OwnedTask,
    baseline: &InstallIdentity, snapshot: &ActorConditionSnapshot,
) -> Result<LockedProof, infinity_service::call::CallError> {
    use infinity_storage::dao::fighters::{self, abilities, members, tubes};
    use infinity_service::call::db_err;
    let item = super::lifecycle::lock_squadron(tx, task.squadron).await?;
    let Some(squadron) = fighters::read(tx, task.squadron).await.map_err(db_err)? else { return Ok(LockedProof::Unknown) };
    let Some(tube) = tubes::list(tx, task.ship).await.map_err(db_err)?.into_iter().find(|row| row.tube_flag == task.tube_flag) else { return Ok(LockedProof::Unknown) };
    if !super::lifecycle::same_attempt(&tube, task) || tube.phase != crate::space::fighters::tubes::LANDING
        || item.location_id != task.item_location || item.flag_id != 0 || task.item_flag != 0
        || item.singleton != task.item_singleton || !item.singleton || item.type_id != task.item_type
        || item.owner_id != task.item_owner || !task_matches_baseline(task, baseline)
        || !header_matches_task(&squadron, task, crate::space::fighters::tubes::LANDING) {
        return Ok(LockedProof::Unknown);
    }
    let members = members::lock_roster(tx, task.squadron, task.roster_generation).await.map_err(db_err)?;
    let fences = abilities::lock_fences(tx, task.squadron).await.map_err(db_err)?;
    let states = abilities::member_states(tx, task.squadron, task.roster_generation).await.map_err(db_err)?;
    let CohortProof::Verified(cohort) = prove_cohort(tx, baseline, Some(snapshot), &members, item.quantity).await.map_err(db_err)? else {
        return Ok(LockedProof::Unknown);
    };
    let roster = super::inventory::LockedRoster { item, squadron, members, fences, states };
    Ok(LockedProof::Locked(LockedReturn { roster, tube, cohort }))
}

/// Compute parallel service time from the resident fit and current living resources.
pub(super) fn service_duration_ms(
    fit: &infinity_dogma::Evaluator, key: infinity_dogma::Key, sde: &infinity_sde::Sde,
    spec: &crate::lua::content::fighters::FighterType, snapshot: &ActorConditionSnapshot,
) -> Option<f64> {
    let refuel = sde.dogma.attributes_by_name("fighterRefuelingTime").next()?.attribute_id;
    let mut duration = fit.value(key, refuel);
    if !duration.is_finite() || duration < 0.0 { return None; }
    let squadron = snapshot.health.squadron()?;
    if squadron.checkpointable().next().is_none() { return None; }
    for (index, slot) in spec.slots.iter().enumerate() {
        let slot_index = usize::try_from(slot.slot).ok()?;
        if slot_index >= crate::space::fighters::resources::MemberSlots::default().len()
            || spec.slots[..index].iter().any(|other| other.slot == slot.slot) { return None; }
        let per_charge = match slot.charges {
            Some(cap) if cap >= 0 => {
                let effective = infinity_core::time::seconds_to_ms_f64(crate::services::fit::fighters::rearm_seconds(sde, fit, spec.type_id, slot)?);
                if !effective.is_finite() || effective < 0.0 { return None; }
                Some((i64::from(cap), effective))
            }
            Some(_) => return None,
            None => None,
        };
        for member in squadron.checkpointable() {
            let resource = member.slots.get(slot_index)?.as_ref()?;
            crate::space::fighters::resources::project_slot(slot, std::iter::once(resource), 0).ok()?;
            if let Some((cap, per_charge)) = per_charge {
                let missing = cap.checked_sub(resource.remaining?)?;
                let work = (missing as f64) * per_charge;
                if !work.is_finite() || work < 0.0 { return None; }
                duration = duration.max(work);
            }
        }
    }
    for member in squadron.checkpointable() {
        if member.slots.iter().enumerate().any(|(index, slot)| slot.is_some()
            && !spec.slots.iter().any(|definition| usize::try_from(definition.slot).ok() == Some(index))) { return None; }
    }
    let ticks_per_ms = infinity_core::consts::FILETIME_SECOND as f64 / infinity_core::time::seconds_to_ms_f64(1.0);
    (duration * ticks_per_ms < i64::MAX as f64).then_some(duration)
}

/// Actual write prefix retained for the remaining tube/refuelling transaction work.
pub(super) struct PlacementWritten {
    moved: infinity_storage::dao::items::loading::Item,
    checkpoint: std::sync::Arc<crate::space::combat::squadron::CommittedCheckpoint>,
    resources: Vec<infinity_storage::dao::fighters::abilities::MemberAbility>,
    locked: LockedReturn,
    source_revision: u64,
    source_saved_revision: u64,
}

pub(super) async fn write_placement_in<E: Send>(
    tx: &crate::db::Transaction<'_>, task: &super::lifecycle::OwnedTask, locked: LockedReturn,
    snapshot: &ActorConditionSnapshot, facts: Option<&crate::space::snapshot::FactCheckpoint>,
    spec: &crate::lua::content::fighters::FighterType, sde: &infinity_sde::Sde,
    managed: &mut crate::db::outbox::Outbox<E>, notices: &mut crate::db::outbox::Outbox,
) -> Result<PlacementWritten, infinity_service::call::CallError> {
    use infinity_storage::dao::items::{inventory, loading::ItemQuery};
    use infinity_service::call::{db_err, notify_error};
    let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
    if infinity_core::time::filetime_now() < task.deadline || locked.cohort.survivors == 0
        || locked.roster.item.quantity != locked.cohort.survivors as i64 || locked.roster.item.location_id != task.item_location
        || locked.roster.item.flag_id != 0 || locked.roster.squadron.item_id != task.squadron
        || !super::lifecycle::same_attempt(&locked.tube, task) || snapshot.item_id != task.squadron {
        return Err(refuse());
    }
    let checkpoint = std::sync::Arc::new(crate::space::system::boarding::transitions::checkpoint(
        tx, managed, task.item_location, std::slice::from_ref(snapshot), facts,
    ).await?);
    let resources = checkpoint_resources(&checkpoint, &locked.roster, snapshot, spec)?;
    let item = infinity_service::items::load_items(tx, sde, ItemQuery::Id(task.squadron))
        .await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
    if item.item_id != task.squadron || item.quantity != locked.roster.item.quantity || item.type_id != locked.roster.item.type_id
        || item.owner_id != locked.roster.item.owner_id || item.location_id != locked.roster.item.location_id
        || item.flag_id != locked.roster.item.flag_id || item.singleton != locked.roster.item.singleton || !item.singleton {
        return Err(refuse());
    }
    if !inventory::move_item(tx, &item, task.ship, task.tube_flag, item.owner_id, true).await.map_err(db_err)? {
        return Err(refuse());
    }
    let moved = infinity_service::items::load_items(tx, sde, ItemQuery::Id(task.squadron))
        .await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
    if moved.location_id != task.ship || moved.flag_id != task.tube_flag || moved.owner_id != item.owner_id
        || moved.quantity != item.quantity || moved.type_id != item.type_id || !moved.singleton {
        return Err(refuse());
    }
    infinity_service::items::notify_owner_item_change(notices, &moved, task.controller, [
        (infinity_core::consts::IX_LOCATION_ID, marshal::Value::Int(item.location_id)),
        (infinity_core::consts::IX_FLAG, marshal::Value::Int(i64::from(item.flag_id))),
    ]);
    Ok(PlacementWritten { moved, checkpoint, resources, locked, source_revision: snapshot.revision, source_saved_revision: snapshot.saved_revision })
}

/// The original absolute tube-service deadline for this landing attempt.
#[derive(Clone)]
pub(super) struct RefuelPlan {
    landing: super::lifecycle::OwnedTask,
    started_at: i64,
    deadline: i64,
}

pub(super) fn plan_refuel(task: &super::lifecycle::OwnedTask, service_ms: f64, started_at: i64) -> Option<RefuelPlan> {
    if started_at < task.deadline || !service_ms.is_finite() || service_ms < 0.0 { return None; }
    let ticks_per_ms = infinity_core::consts::FILETIME_SECOND as f64 / infinity_core::time::seconds_to_ms_f64(1.0);
    let ticks = (service_ms * ticks_per_ms).ceil();
    if !ticks.is_finite() || ticks < 0.0 || ticks >= i64::MAX as f64 { return None; }
    let deadline = started_at.checked_add(ticks as i64)?;
    Some(RefuelPlan { landing: task.clone(), started_at, deadline })
}

/// The complete written landing transaction prefix and its next durable task.
pub(super) struct ReturnWritten {
    placement: PlacementWritten,
    bound: infinity_storage::dao::fighters::Squadron,
    tube: infinity_storage::dao::fighters::tubes::Tube,
    refuel: super::lifecycle::OwnedTask,
    notices: Option<crate::db::outbox::Outbox>,
}
impl ReturnWritten {
    pub(super) fn matches_task(&self, task: &super::lifecycle::OwnedTask, plan: &RefuelPlan) -> bool {
        let moved = &self.placement.moved;
        let old = &self.placement.locked;
        plan.landing == *task
            && moved.item_id == task.squadron && moved.location_id == task.ship && moved.flag_id == task.tube_flag
            && moved.owner_id == task.item_owner && moved.type_id == task.item_type && moved.singleton
            && moved.quantity == old.roster.item.quantity && old.cohort.survivors as i64 == moved.quantity
            && (self.placement.source_revision == self.placement.source_saved_revision || self.placement.checkpoint.saved(task.squadron))
            && self.placement.resources.len() == old.roster.states.len()
            && self.bound.item_id == task.squadron && self.bound.state == crate::space::fighters::tubes::REFUELLING
            && old.roster.squadron.revision.checked_add(1) == Some(self.bound.revision)
            && self.tube.squadron_id == Some(task.squadron) && self.tube.controller_ship_id == task.ship
            && self.tube.tube_flag == task.tube_flag && self.tube.phase == crate::space::fighters::tubes::REFUELLING
            && old.tube.generation.checked_add(1) == Some(self.tube.generation)
            && old.tube.revision.checked_add(1) == Some(self.tube.revision)
            && self.tube.started_at == Some(plan.started_at) && self.tube.deadline == Some(plan.deadline)
            && self.refuel.task == super::lifecycle::Task::Refuelling && self.refuel.ship == task.ship
            && self.refuel.squadron == task.squadron && self.refuel.tube_flag == task.tube_flag
            && self.refuel.generation == self.tube.generation && self.refuel.revision == self.tube.revision
            && self.refuel.started_at == plan.started_at && self.refuel.deadline == plan.deadline
            && self.refuel.item_quantity == moved.quantity && self.refuel.item_location == task.ship
            && self.refuel.item_flag == task.tube_flag
    }

    pub(super) fn has_notices(&self) -> bool { self.notices.is_some() }
    pub(super) fn checkpoint(&self) -> &std::sync::Arc<crate::space::combat::squadron::CommittedCheckpoint> { &self.placement.checkpoint }
    pub(super) fn take_notices(&mut self) -> Option<crate::db::outbox::Outbox> { self.notices.take() }
}

async fn finish_landing_in(
    tx: &crate::db::Transaction<'_>, task: &super::lifecycle::OwnedTask, plan: &RefuelPlan,
    placement: PlacementWritten, sde: &std::sync::Arc<infinity_sde::Sde>,
    notices: crate::db::outbox::Outbox,
) -> Result<ReturnWritten, infinity_service::call::CallError> {
    use infinity_service::call::{db_err, notify_error};
    let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
    if plan.landing != *task || plan.started_at < task.deadline || plan.deadline < plan.started_at {
        return Err(refuse());
    }
    let old = &placement.locked;
    let generation = old.tube.generation.checked_add(1).ok_or_else(refuse)?;
    let bound = infinity_storage::dao::fighters::bind(tx, task.squadron, old.roster.squadron.revision,
        Some(task.ship), Some(task.controller), old.roster.squadron.control_epoch, crate::space::fighters::tubes::REFUELLING)
        .await.map_err(db_err)?.ok_or_else(refuse)?;
    let next = infinity_storage::dao::fighters::tubes::Tube {
        controller_ship_id: old.tube.controller_ship_id, tube_flag: old.tube.tube_flag,
        squadron_id: old.tube.squadron_id, class: old.tube.class.clone(),
        task: Some(super::lifecycle::Task::Refuelling.name().into()), phase: crate::space::fighters::tubes::REFUELLING.into(),
        generation, started_at: Some(plan.started_at), deadline: Some(plan.deadline), revision: old.tube.revision,
    };
    let tube = infinity_storage::dao::fighters::tubes::advance(tx, &next).await.map_err(db_err)?.ok_or_else(refuse)?;
    let refuel = super::lifecycle::task_from_row(tx, sde, &tube, task.controller, super::lifecycle::Task::Refuelling).await?;
    super::lifecycle::release_job(tx, task).await?;
    super::lifecycle::schedule(tx, &refuel).await?;
    Ok(ReturnWritten { placement, bound, tube, refuel, notices: Some(notices) })
}

/// Execute all landing writes in the caller's transaction, without committing or publishing.
pub(super) async fn write_in<E: Send>(
    tx: &crate::db::Transaction<'_>, task: &super::lifecycle::OwnedTask,
    baseline: &InstallIdentity, snapshot: &ActorConditionSnapshot,
    facts: Option<&crate::space::snapshot::FactCheckpoint>, plan: &RefuelPlan,
    spec: &crate::lua::content::fighters::FighterType, sde: &std::sync::Arc<infinity_sde::Sde>,
    managed: &mut crate::db::outbox::Outbox<E>, mut notices: crate::db::outbox::Outbox,
) -> Result<ReturnWritten, infinity_service::call::CallError> {
    let LockedProof::Locked(locked) = lock_in(tx, task, baseline, snapshot).await? else {
        return Err(infinity_service::call::notify_error(infinity_core::messages::fighters::UNAVAILABLE));
    };
    let placement = write_placement_in(tx, task, locked, snapshot, facts, spec, sde.as_ref(), managed, &mut notices).await?;
    finish_landing_in(tx, task, plan, placement, sde, notices).await
}

/// Extract the resources saved by this exact checkpoint receipt.
pub(super) fn checkpoint_resources(
    checkpoint: &crate::space::combat::squadron::CommittedCheckpoint,
    roster: &super::inventory::LockedRoster, snapshot: &ActorConditionSnapshot,
    spec: &crate::lua::content::fighters::FighterType,
) -> Result<Vec<infinity_storage::dao::fighters::abilities::MemberAbility>, infinity_service::call::CallError> {
    use infinity_service::call::notify_error;
    let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
    let squadron = snapshot.health.squadron().ok_or_else(refuse)?;
    let save = checkpoint.saves.iter().find(|save| save.item_id == snapshot.item_id
        && save.generation == snapshot.generation && save.revision == snapshot.revision && save.sampled_at == snapshot.sampled_at && save.complete).ok_or_else(refuse)?;
    if snapshot.item_id != roster.squadron.item_id || spec.type_id != roster.item.type_id
        || save.saved.len() != roster.members.len() || save.saved.len() != squadron.checkpointable().count()
        || roster.fences.len() != spec.slots.len()
        || roster.states.len() != roster.members.len().checked_mul(spec.slots.len()).ok_or_else(refuse)? {
        return Err(refuse());
    }
    let mut resources = Vec::with_capacity(roster.states.len());
    for member in squadron.checkpointable() {
        let saved = save.saved.iter().find(|row| row.roster_generation == member.roster_generation
            && row.ordinal == member.ordinal && row.incarnation == member.incarnation
            && row.expected_revision == member.checkpoint_revision && row.shield == member.fraction() && row.slots == member.slots).ok_or_else(refuse)?;
        if !roster.members.iter().any(|row| row.roster_generation == saved.roster_generation
            && row.ordinal == i32::from(saved.ordinal) && row.member_incarnation == saved.incarnation
            && row.checkpoint_revision == saved.expected_revision) { return Err(refuse()); }
        for definition in &spec.slots {
            let index = usize::try_from(definition.slot).map_err(|_| refuse())?;
            let resource = saved.slots.get(index).and_then(|resource| resource.as_ref()).ok_or_else(refuse)?;
            resources.push(super::inventory::member_state(&roster.squadron, member.incarnation, definition.slot, resource));
        }
    }
    Ok(resources)
}

/// Verify one locked roster against the actual frozen snapshot and original member identities.
pub(super) async fn prove_cohort(
    ex: &(impl Executor + ?Sized), baseline: &InstallIdentity,
    snapshot: Option<&ActorConditionSnapshot>, roster: &[Member], quantity: i64,
) -> Result<CohortProof, infinity_storage::Error> {
    let Some(snapshot) = snapshot.filter(|snapshot| snapshot.item_id == baseline.item) else { return Ok(CohortProof::Unknown) };
    let Some(squadron) = snapshot.health.squadron() else { return Ok(CohortProof::Unknown) };
    if squadron.identity().as_deref() != Some(baseline) { return Ok(CohortProof::Unknown); }
    if !baseline_valid(baseline) { return Ok(CohortProof::Unknown); }
    let survivor_count = squadron.checkpointable().count();
    if i64::try_from(survivor_count).ok() != Some(quantity) || roster.len() != survivor_count
        || squadron.checkpointable().enumerate().any(|(index, member)| {
            !baseline.members.iter().flatten().any(|base| base.roster_generation == member.roster_generation
                && base.ordinal == member.ordinal && base.incarnation == member.incarnation)
                || squadron.checkpointable().take(index).any(|other| other.ordinal == member.ordinal || other.incarnation == member.incarnation)
                || roster.iter().filter(|row| row.squadron_id == baseline.item
                    && row.roster_generation == member.roster_generation && row.ordinal == i32::from(member.ordinal)
                    && row.member_incarnation == member.incarnation && row.checkpoint_revision == member.checkpoint_revision).count() != 1
        }) {
        return Ok(CohortProof::Unknown);
    }
    for member in baseline.members.iter().flatten().copied() {
        let live = squadron.checkpointable().any(|survivor| survivor.roster_generation == member.roster_generation
            && survivor.ordinal == member.ordinal && survivor.incarnation == member.incarnation);
        match (live, member_receipt(ex, baseline.item, member, None).await?) {
            (true, MemberReceipt::Missing) => {}
            (false, MemberReceipt::Matched) => {}
            _ => return Ok(CohortProof::Unknown),
        }
    }
    Ok(CohortProof::Verified(VerifiedCohort { survivors: survivor_count }))
}

/// Actual member and slot rows observed or written by one tube-service pass.
pub(super) struct RefuelWritten {
    task: super::lifecycle::OwnedTask,
    members: Vec<Member>,
    states: Vec<infinity_storage::dao::fighters::abilities::MemberAbility>,
}
impl RefuelWritten {
    pub(super) fn matches_task(&self, task: &super::lifecycle::OwnedTask) -> bool {
        self.task == *task && i64::try_from(self.members.len()).ok() == Some(task.item_quantity)
            && self.members.iter().all(|member| member.squadron_id == task.squadron && member.roster_generation == task.roster_generation && member.shield == 1.0)
            && self.states.iter().all(|state| state.squadron_id == task.squadron && state.roster_generation == task.roster_generation)
    }
}

/// Repair and refill only the already locked live roster inside the caller's transaction.
pub(super) async fn refuel_survivors_in(
    tx: &impl Executor, task: &super::lifecycle::OwnedTask,
    item: &infinity_storage::dao::items::fighters::LockedItem, roster: &super::inventory::ColdRoster,
    spec: &crate::lua::content::fighters::FighterType, now: i64,
) -> Result<RefuelWritten, infinity_service::call::CallError> {
    use infinity_storage::dao::fighters::{abilities, members, tubes};
    use infinity_service::call::{db_err, notify_error};
    let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
    let tube = tubes::list(tx, task.ship).await.map_err(db_err)?.into_iter()
        .find(|tube| tube.tube_flag == task.tube_flag).ok_or_else(refuse)?;
    if task.deadline > now || !super::lifecycle::same_attempt(&tube, task)
        || tube.phase != crate::space::fighters::tubes::REFUELLING
        || !header_matches_task(&roster.squadron, task, crate::space::fighters::tubes::REFUELLING)
        || item.location_id != task.ship || item.location_id != task.item_location
        || item.flag_id != task.tube_flag || item.flag_id != task.item_flag
        || !item.singleton || item.singleton != task.item_singleton
        || item.owner_id != task.item_owner || item.type_id != task.item_type || spec.type_id != item.type_id
        || item.quantity != task.item_quantity || item.quantity <= 0
        || usize::try_from(item.quantity).ok() != Some(roster.members.len())
        || roster.fences.len() != spec.slots.len() {
        return Err(refuse());
    }
    for (index, definition) in spec.slots.iter().enumerate() {
        if usize::try_from(definition.slot).ok().is_none_or(|slot| slot >= crate::space::fighters::resources::MemberSlots::default().len())
            || spec.slots[..index].iter().any(|other| other.slot == definition.slot)
            || roster.fences.iter().filter(|fence| fence.squadron_id == task.squadron && fence.slot == definition.slot).count() != 1 {
            return Err(refuse());
        }
    }
    for (index, (member, slots)) in roster.members.iter().enumerate() {
        if member.squadron_id != task.squadron || member.roster_generation != task.roster_generation
            || member.member_incarnation <= 0 || !member.shield.is_finite() || !(0.0..=1.0).contains(&member.shield)
            || roster.members[..index].iter().any(|(other, _)| other.ordinal == member.ordinal || other.member_incarnation == member.member_incarnation) {
            return Err(refuse());
        }
        for (slot, resource) in slots.iter().enumerate() {
            let definition = spec.slots.iter().find(|definition| usize::try_from(definition.slot).ok() == Some(slot));
            match (definition, resource) {
                (None, None) => {}
                (Some(definition), Some(resource)) => {
                    crate::space::fighters::resources::project_slot(definition, std::iter::once(resource), now).map_err(|_| refuse())?;
                }
                _ => return Err(refuse()),
            }
        }
    }
    let mut saved_members = Vec::with_capacity(roster.members.len());
    let mut saved_states = Vec::with_capacity(roster.members.len() * spec.slots.len());
    for (member, slots) in &roster.members {
        let saved = if member.shield == 1.0 { member.clone() } else {
            let mut repaired = member.clone();
            repaired.shield = 1.0;
            members::checkpoint(tx, &repaired).await.map_err(db_err)?.ok_or_else(refuse)?
        };
        saved_members.push(saved);
        for definition in &spec.slots {
            let slot = usize::try_from(definition.slot).map_err(|_| refuse())?;
            let resource = slots.get(slot).and_then(Option::as_ref).ok_or_else(refuse)?;
            let old = super::inventory::member_state(&roster.squadron, member.member_incarnation, definition.slot, resource);
            let mut refreshed = *resource;
            refreshed.remaining = definition.charges.map(i64::from);
            if refreshed.cooldown.is_some_and(|cooldown| cooldown.ends_at <= now) { refreshed.cooldown = None; }
            let wanted = super::inventory::member_state(&roster.squadron, member.member_incarnation, definition.slot, &refreshed);
            let fence = roster.fences.iter().find(|fence| fence.squadron_id == task.squadron && fence.slot == definition.slot).ok_or_else(refuse)?;
            let saved = if old == wanted { old } else {
                abilities::checkpoint_member(tx, &old, &wanted, fence).await.map_err(db_err)?.ok_or_else(refuse)?
            };
            saved_states.push(saved);
        }
    }
    Ok(RefuelWritten { task: task.clone(), members: saved_members, states: saved_states })
}
