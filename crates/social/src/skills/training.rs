//! Skill training calculations and queue policy for characterskills/util.py.
//! Uses game.skills, game.skill_queue, game.characters and startup SDE data;
//! missing ranks and attributes use server fallbacks.
//! Finished levels are committed by the durable completion scheduler or mutations;
//! training rates use effective character attributes computed by Fit. Only
//! skill, brain or expert changes reconcile fitted resources before dispatch.
//! Queue state lives only in start_time/end_time: an all-None head is paused by
//! the user; a Some(start)/None head keeps the active intent while its rate is
//! zero (a blocked interval accrues no SP and schedules no completion job), and
//! once a Some cursor stops the trailing rows carry no times. State changes that
//! restore a positive rate re-derive ends from that moment; the blocked interval
//! is never backfilled.
//! SaveNewQueue validates whole queues against skillQueueSvc.py:186-234,259-263.
//! Malformed maps use QueueInvalidPosition; levels must be consecutive (server
//! policy preventing skipped levels). For a dependency found later in the saved
//! queue, the whole-queue check reports QueueCannotPlaceSkillAfterDependentSkills.
//! Alpha activation enforces race skill caps and the 5M trained-SP ceiling.
//! Queue rebuilds split in two: save_queue_tx settles training (lock, advance,
//! banking) and delegates to save_settled_queue_tx, which mutations that
//! already settled training (attribute remaps, the /setattr GM command) call
//! directly so the finish, job and notifications still run exactly once.
//! Training-start facts describe a newly active positive-duration head, not queue saves or completions.
use infinity_service::call::{db_err, CallError};
use super::formulas::sp_for_level;
use super::runtime::{SkillExecutor, SkillEffects};
use infinity_core::consts::{CATEGORY_SKILL, FILETIME_MINUTE, dogma::{CHAR_ATTRIBUTES, MAX_SKILL_LEVEL}};
use infinity_storage::Executor;
use infinity_service::identity::Identity;
use infinity_storage::dao::skills::{queue as queue_dao, training as training_dao};
use marshal::Value;
use std::collections::{BTreeMap, HashMap};
use infinity_service::values::keyval;

/// SDE dgmAttributeTypes: primaryAttribute.
const ATTR_PRIMARY: i32 = 180;
/// SDE dgmAttributeTypes: secondaryAttribute.
const ATTR_SECONDARY: i32 = 181;
/// SDE dgmAttributeTypes: skillTimeConstant.
pub(super) const ATTR_RANK: i32 = 275;
/// Server fallback rank when an SDE skill rank attribute is missing.
const FALLBACK_SKILL_RANK: f64 = 1.0;
/// Server fallback for missing training attributes.
pub(super) const FALLBACK_TRAINING_ATTRIBUTE: f64 = 20.0;
/// Client characterskills/util.py secondary attribute divisor.
const SECONDARY_ATTRIBUTE_DIVISOR: f64 = 2.0;
/// Client characterskills/queue.py: SKILLQUEUE_MAX_NUM_SKILLS.
const MAX_QUEUE_ENTRIES: usize = 150;
/// Client const.UE_TYPEID UserError substitution tag.
const UE_TYPEID: i64 = 4;

fn refusal(msg: &'static str) -> CallError {
    CallError::User { msg: msg.into(), dict: vec![] }
}

pub fn parse_queue(queue: &Value) -> Result<Vec<(i64, i64, i64)>, CallError> {
    let Value::Dict(pairs) = queue else { return Err(refusal(infinity_core::messages::MSG_QUEUE_INVALID_POSITION)) };
    if pairs.len() > MAX_QUEUE_ENTRIES {
        return Err(CallError::User { msg: infinity_core::messages::MSG_QUEUE_TOO_MANY.into(), dict: vec![("num".into(), Value::Int(MAX_QUEUE_ENTRIES as i64))] });
    }
    let mut entries = Vec::with_capacity(pairs.len());
    for (key, value) in pairs {
        let Value::Int(position) = key else { return Err(refusal(infinity_core::messages::MSG_QUEUE_INVALID_POSITION)) };
        let (Value::Tuple(values) | Value::List(values)) = value else { return Err(refusal(infinity_core::messages::MSG_QUEUE_INVALID_POSITION)) };
        let [Value::Int(type_id), Value::Int(level)] = values.as_slice() else { return Err(refusal(infinity_core::messages::MSG_QUEUE_INVALID_POSITION)) };
        if *position < 0 { return Err(refusal(infinity_core::messages::MSG_QUEUE_INVALID_POSITION)); }
        entries.push((*position, *type_id, *level));
    }
    entries.sort_unstable_by_key(|entry| entry.0);
    if entries.iter().enumerate().any(|(index, entry)| entry.0 != index as i64) {
        return Err(refusal(infinity_core::messages::MSG_QUEUE_INVALID_POSITION));
    }
    Ok(entries)
}

fn validate_queue(sde: &infinity_sde::Sde, entries: &[(i64, i64, i64)], current: &HashMap<i32, (i32, i64)>) -> Result<(), CallError> {
    use infinity_core::messages as m;
    if entries.len() > MAX_QUEUE_ENTRIES {
        return Err(CallError::User { msg: m::MSG_QUEUE_TOO_MANY.into(), dict: vec![("num".into(), Value::Int(MAX_QUEUE_ENTRIES as i64))] });
    }
    let mut levels = HashMap::new();
    for (index, &(position, raw_type, raw_level)) in entries.iter().enumerate() {
        if position != index as i64 { return Err(refusal(m::MSG_QUEUE_INVALID_POSITION)); }
        let type_id = i32::try_from(raw_type).map_err(|_| refusal(m::MSG_QUEUE_SKILL_NOT_UPLOADED))?;
        if !sde.types.get(type_id).is_some_and(|t| t.category_id == Some(CATEGORY_SKILL)) {
            return Err(refusal(m::MSG_QUEUE_SKILL_NOT_UPLOADED));
        }
        let &(trained, points) = current.get(&type_id).ok_or_else(|| refusal(m::MSG_QUEUE_SKILL_NOT_UPLOADED))?;
        if raw_level <= i64::from(trained) { return Err(refusal(m::MSG_QUEUE_PREVIOUSLY_TRAINED)); }
        if raw_level > i64::from(MAX_SKILL_LEVEL) {
            return Err(CallError::User { msg: m::MSG_QUEUE_PAST_MAXIMUM.into(), dict: vec![("typeName".into(), Value::tuple([Value::Int(UE_TYPEID), Value::Int(raw_type)]))] });
        }
        let level = raw_level as i32;
        let previous = levels.get(&type_id).copied().unwrap_or(trained);
        if level <= previous { return Err(refusal(m::MSG_QUEUE_ALREADY_PRESENT)); }
        if level != previous + 1 { return Err(refusal(m::MSG_QUEUE_LEVELS_OUT_OF_ORDER)); }
        if points == 0 {
            for (required, required_level) in super::requirements::requirements(sde, type_id) {
                let trained_required = match current.get(&required) {
                    Some(&(level, _)) => level,
                    None if required_level == 0 => 0,
                    None => return Err(refusal(m::MSG_QUEUE_BEFORE_REQUIREMENTS)),
                };
                if trained_required.max(levels.get(&required).copied().unwrap_or(0)) < required_level {
                    let later = entries[index + 1..].iter().any(|&(_, t, l)| t == i64::from(required) && l == i64::from(required_level));
                    return Err(refusal(if later { m::MSG_QUEUE_AFTER_DEPENDENTS } else { m::MSG_QUEUE_BEFORE_REQUIREMENTS }));
                }
            }
        }
        levels.insert(type_id, level);
    }
    Ok(())
}

pub struct SkillType {
    pub rank: f64,
    primary: i64,
    secondary: i64,
}

pub fn skill_type(sde: &infinity_sde::Sde, type_id: i32) -> SkillType {
    let attribute = |id| sde.types.attribute(type_id, id);
    SkillType {
        rank: attribute(ATTR_RANK).unwrap_or(FALLBACK_SKILL_RANK),
        primary: attribute(ATTR_PRIMARY).map(|v| v as i64).unwrap_or(CHAR_ATTRIBUTES[1]),
        secondary: attribute(ATTR_SECONDARY).map(|v| v as i64).unwrap_or(CHAR_ATTRIBUTES[2]),
    }
}


// None level means banking only: it must not create a missing skill row.
pub(super) fn plan_skills(done: &[(i32, i32, i64)], training: Option<(i32, i64)>) -> BTreeMap<i32, (Option<i32>, i64)> {
    let mut plan = BTreeMap::new();
    for &(type_id, level, sp) in done {
        plan.entry(type_id)
            .and_modify(|(old_level, old_sp): &mut (Option<i32>, i64)| {
                *old_level = Some(old_level.unwrap_or(level).max(level));
                *old_sp = (*old_sp).max(sp);
            })
            .or_insert((Some(level), sp));
    }
    if let Some((type_id, sp)) = training {
        plan.entry(type_id).and_modify(|(_, old_sp)| *old_sp = (*old_sp).max(sp)).or_insert((None, sp));
    }
    plan
}


/// Interpolate a queue interval, clamped to its stored bounds.
pub fn points_at(start_sp: i64, dest_sp: i64, start: i64, end: i64, at: i64) -> i64 {
    let elapsed = (at as i128 - start as i128).max(0);
    let duration = (end as i128 - start as i128).max(1);
    let fraction = (elapsed as f64 / duration as f64).clamp(0.0, 1.0);
    let delta = dest_sp as i128 - start_sp as i128;
    (start_sp as i128 + (delta as f64 * fraction) as i128).clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

/// Schedule one queue interval using the effective character attributes.
/// start_time is written on every call; end_time is Some for a finite duration.
/// A zero rate keeps the entry active (Some(at), None); a fully trained entry
/// completes at `at` even at zero rate; a negative or non-finite rate is a data
/// or computation fault, not a valid duration.
fn schedule(sde: &infinity_sde::Sde, row: &mut queue_dao::QueueEntry, attrs: &HashMap<i64, f64>, at: i64) -> Result<Option<i64>, CallError> {
    let st = skill_type(sde, row.type_id);
    let rate = attrs.get(&st.primary).copied().unwrap_or(FALLBACK_TRAINING_ATTRIBUTE) + attrs.get(&st.secondary).copied().unwrap_or(FALLBACK_TRAINING_ATTRIBUTE) / SECONDARY_ATTRIBUTE_DIVISOR;
    if !rate.is_finite() || rate < 0.0 {
        return Err(CallError::Internal(anyhow::anyhow!("invalid skill training rate")));
    }
    let remaining = (row.dest_sp as i128 - row.start_sp as i128).max(0);
    row.start_time = Some(at);
    if remaining == 0 {
        row.end_time = Some(at);
        return Ok(Some(at));
    }
    if rate == 0.0 {
        row.end_time = None;
        return Ok(None);
    }
    let ticks = (remaining as f64 / rate) * FILETIME_MINUTE as f64;
    if !ticks.is_finite() || ticks < 0.0 || ticks >= i64::MAX as f64 {
        return Err(CallError::Internal(anyhow::anyhow!("invalid skill training duration")));
    }
    let end = at.checked_add(ticks as i64).ok_or_else(|| CallError::Internal(anyhow::anyhow!("skill training time overflow")))?;
    row.end_time = Some(end);
    Ok(Some(end))
}

/// Retime every entry in place from an optional start cursor. Entries scheduled
/// while the cursor is Some keep their training intent; a blocked interval ends
/// the cursor, and an absent cursor (a user-paused queue) leaves all rows without
/// times. Rows carry their own start_sp/dest_sp; only the times are rewritten.
pub(super) fn schedule_queue(sde: &infinity_sde::Sde, rows: &mut [queue_dao::QueueEntry], attrs: &HashMap<i64, f64>, start: Option<i64>) -> Result<(), CallError> {
    let mut cursor = start;
    for row in rows.iter_mut() {
        match cursor {
            Some(at) => cursor = schedule(sde, row, attrs, at)?,
            None => {
                row.start_time = None;
                row.end_time = None;
            }
        }
    }
    Ok(())
}

/// Bank the old interval and retime only when effective training attributes changed.
pub(super) async fn retime_after_change_tx(tx: &(impl SkillExecutor + ?Sized), outbox: &mut impl super::runtime::SkillEvents, sde: &std::sync::Arc<infinity_sde::Sde>, char_id: i64, now: i64, before: &HashMap<i64, f64>, progress: &mut super::completion::AdvanceResult) -> Result<(), CallError> {
    let after = super::runtime::attributes(tx, sde, char_id, now, None).await?;
    if CHAR_ATTRIBUTES.iter().all(|id| before.get(id) == after.get(id)) { return Ok(()); }
    let mut rows = queue_dao::list(tx, char_id).await.map_err(db_err)?;
    let Some(first) = rows.first_mut() else { return Ok(()) };
    let Some(start) = first.start_time else { return Ok(()) };
    let blocked = first.end_time.is_none();
    // A blocked head has no interval to interpolate or write; it still merges
    // the persisted skill points so the retime never regresses banked SP.
    let interpolated = first.end_time.map(|end| points_at(first.start_sp, first.dest_sp, start, end, now));
    if let Some(points) = interpolated {
        training_dao::write_skills(tx, char_id, &plan_skills(&[], Some((first.type_id, points)))).await.map_err(db_err)?;
    }
    let fallback = interpolated.unwrap_or(first.start_sp);
    let banked = training_dao::current(tx, char_id).await.map_err(db_err)?.into_iter().find(|skill| skill.type_id == first.type_id).map_or(fallback, |skill| skill.skill_points.max(fallback));
    first.start_sp = banked.min(first.dest_sp);
    let state = infinity_service::skills::clone_state(tx, char_id).await?;
    let mut after = after;
    super::alpha::scale_attributes(&mut after, state, now);
    schedule_queue(sde, &mut rows, &after, Some(now))?;
    queue_dao::clear(tx, char_id).await.map_err(db_err)?;
    queue_dao::insert_many(tx, char_id, &rows).await.map_err(db_err)?;
    if blocked { notify_training_started(outbox, char_id, &[], &rows, now); }
    progress.queue_changed = true;
    Ok(())
}

/// SP accrued so far by the entry currently in training, if any.
pub(super) async fn in_training_sp(db: &(impl Executor + ?Sized), char_id: i64, now: i64) -> Result<Option<(i32, i64)>, CallError> {
    let r = queue_dao::active(db, char_id).await.map_err(db_err)?;
    Ok(r.and_then(|r| {
        let (start, end) = (r.start_time?, r.end_time?);
        Some((r.type_id, points_at(r.start_sp, r.dest_sp, start, end, now)))
    }))
}

/// Bank the active finite interval before a settled skill mutation changes its queue.
pub async fn bank_training_tx(tx: &(impl Executor + ?Sized), char_id: i64, now: i64) -> Result<(), CallError> {
    let training = in_training_sp(tx, char_id, now).await?;
    training_dao::write_skills(tx, char_id, &plan_skills(&[], training)).await.map_err(db_err)
}


/// The caller already advanced and banked the old grade before writing authority.
/// Invalid Alpha queues retain every row but lose their active clock.
pub async fn grade_changed_tx<O: SkillEffects>(tx: &(impl SkillExecutor + ?Sized), outbox: &mut O, sde: &std::sync::Arc<infinity_sde::Sde>, fences: &O::Fences, char_id: i64, now: i64, mut progress: super::completion::AdvanceResult) -> Result<(), CallError> {
    let skills = training_dao::current(tx, char_id).await.map_err(db_err)?;
    let state = infinity_service::skills::clone_state(tx, char_id).await?;
    let mut rows = queue_dao::list(tx, char_id).await.map_err(db_err)?;
    let active = rows.first().is_some_and(|row| row.start_time.is_some());
    if let Some(head) = rows.first_mut() {
        if let Some(skill) = skills.iter().find(|skill| skill.type_id == head.type_id) { head.start_sp = head.start_sp.max(skill.skill_points).min(head.dest_sp); }
    }
    let valid = super::alpha::validate(sde, state, now, &rows, skills.iter().map(|skill| (skill.type_id, skill.skill_points))).is_ok();
    let mut attrs = super::runtime::attributes(tx, sde, char_id, now, None).await?;
    super::alpha::scale_attributes(&mut attrs, state, now);
    schedule_queue(sde, &mut rows, &attrs, (active && valid).then_some(now))?;
    queue_dao::clear(tx, char_id).await.map_err(db_err)?;
    queue_dao::insert_many(tx, char_id, &rows).await.map_err(db_err)?;
    progress.queue_changed = true;
    progress.brain_changed = true;
    let types: Vec<_> = skills.iter().map(|skill| skill.type_id).collect();
    super::completion::finish_queue_tx(tx, outbox, sde, fences, char_id, now, &progress, &types, &rows).await
}

pub async fn queue_list(identity: &Identity, db: &(impl Executor + ?Sized)) -> Result<Vec<queue_dao::QueueEntry>, CallError> {
    queue_dao::list(db, identity.char_id).await.map_err(db_err)
}

/// Rebuild an already-settled queue from its entries with the current
/// attributes, then run the shared completion aftermath exactly once.
/// Callers settle training first (character lock, advance, banking); this
/// function performs none of those itself.
pub async fn save_settled_queue_tx<O: SkillEffects>(tx: &(impl SkillExecutor + ?Sized), outbox: &mut O, sde: &std::sync::Arc<infinity_sde::Sde>, fences: &O::Fences, char_id: i64, entries: Vec<(i64, i64, i64)>, activate: bool, notify: bool, now: i64, mut progress: super::completion::AdvanceResult, additional: &[i32]) -> Result<super::completion::AdvanceResult, CallError> {
    let current = training_dao::current(tx, char_id).await.map_err(db_err)?.into_iter().map(|r| (r.type_id, (r.level, r.skill_points))).collect();
    let old_queue = queue_dao::list(tx, char_id).await.map_err(db_err)?;
    let rows = save_planned_queue_tx(tx, sde, char_id, entries, activate, now, current).await?;
    notify_training_started(outbox, char_id, &old_queue, &rows, now);
    let changed = rows != old_queue;
    let previous_queue_changed = progress.queue_changed;
    progress.queue_changed |= changed;
    if !notify { progress.queue_changed = previous_queue_changed; }
    super::completion::finish_queue_tx(tx, outbox, sde, fences, char_id, now, &progress, additional, &rows).await?;
    if notify && !progress.queue_changed {
        super::completion::notify_queue_saved(outbox, char_id, &rows);
    }
    progress.queue_changed |= changed;
    Ok(progress)
}

async fn save_planned_queue_tx(tx: &(impl SkillExecutor + ?Sized), sde: &std::sync::Arc<infinity_sde::Sde>, char_id: i64, entries: Vec<(i64, i64, i64)>, activate: bool, now: i64, current: HashMap<i32, (i32, i64)>) -> Result<Vec<queue_dao::QueueEntry>, CallError> {
    validate_queue(sde, &entries, &current)?;
    let mut attrs = super::runtime::attributes(tx, sde, char_id, now, None).await?;
    let state = infinity_service::skills::clone_state(tx, char_id).await?;
    super::alpha::scale_attributes(&mut attrs, state, now);
    let mut rows = Vec::with_capacity(entries.len());
    for (pos, (_, type_id, to_level)) in entries.into_iter().enumerate() {
        let st = skill_type(&sde, type_id as i32);
        let (cur_level, cur_sp) = current.get(&(type_id as i32)).copied().unwrap_or((0, 0));
        let start_sp = if cur_level as i64 == to_level - 1 { cur_sp.max(sp_for_level(st.rank, to_level - 1)) } else { sp_for_level(st.rank, to_level - 1) };
        let dest_sp = sp_for_level(st.rank, to_level);
        let row = queue_dao::QueueEntry { position: pos as i32, type_id: type_id as i32, to_level: to_level as i32, start_sp, dest_sp, start_time: None, end_time: None };
        rows.push(row);
    }
    if activate { super::alpha::validate(sde, state, now, &rows, current.iter().map(|(&id, &(_, sp))| (id, sp)))?; }
    schedule_queue(sde, &mut rows, &attrs, activate.then_some(now))?;
    queue_dao::clear(tx, char_id).await.map_err(db_err)?;
    queue_dao::insert_many(tx, char_id, &rows).await.map_err(db_err)?;
    Ok(rows)
}
pub async fn save_queue_tx<O: SkillEffects>(tx: &(impl SkillExecutor + ?Sized), outbox: &mut O, sde: &std::sync::Arc<infinity_sde::Sde>, fences: &O::Fences, char_id: i64, entries: Vec<(i64, i64, i64)>, activate: bool, notify: bool, now: i64, mut progress: super::completion::AdvanceResult, additional: &[i32]) -> Result<super::completion::AdvanceResult, CallError> {
    infinity_storage::dao::characters::selection::lock_character(tx, char_id).await.map_err(db_err)?;
    progress.merge(super::completion::advance_tx(tx, outbox, sde, char_id, now).await?);
    bank_training_tx(tx, char_id, now).await?;
    save_settled_queue_tx(tx, outbox, sde, fences, char_id, entries, activate, notify, now, progress, additional).await
}

/// Return without writes when a timeline event needs the full hull settlement.
/// An event-free queue edit needs no fitting fences or character publication.
pub async fn try_save_queue_tx(tx: &(impl SkillExecutor + ?Sized), outbox: &mut impl super::runtime::SkillEvents, sde: &std::sync::Arc<infinity_sde::Sde>, char_id: i64, entries: Vec<(i64, i64, i64)>, activate: bool, notify: bool, now: i64) -> Result<bool, CallError> {
    infinity_storage::dao::characters::selection::lock_character(tx, char_id).await.map_err(db_err)?;
    let plan = super::timeline::plan_tx(tx, sde, char_id, now).await?;
    if !plan.events.is_empty() || !plan.training_starts.is_empty() { return Ok(false); }
    let training = plan.queue.first().and_then(|row| {
        Some((row.type_id, points_at(row.start_sp, row.dest_sp, row.start_time?, row.end_time?, now)))
    });
    let mut writes = plan_skills(&[], training);
    for skill in &plan.skills {
        if plan.initial_skills.binary_search_by_key(&skill.type_id, |old| old.type_id).map_or(true, |index| plan.initial_skills[index] != *skill) {
            writes.entry(skill.type_id).and_modify(|entry| {
                entry.0 = Some(skill.level);
                entry.1 = entry.1.max(skill.skill_points);
            }).or_insert((Some(skill.level), skill.skill_points));
        }
    }
    training_dao::write_skills(tx, char_id, &writes).await.map_err(db_err)?;
    let mut current: HashMap<_, _> = plan.skills.into_iter().map(|row| (row.type_id, (row.level, row.skill_points))).collect();
    if let Some((skill, points)) = training {
        if let Some((_, banked)) = current.get_mut(&skill) { *banked = (*banked).max(points); }
    }
    let rows = save_planned_queue_tx(tx, sde, char_id, entries, activate, now, current).await?;
    notify_training_started(outbox, char_id, &plan.queue, &rows, now);
    super::completion::finish_queue_edit_tx(tx, outbox, char_id, &rows, notify || plan.queue_changed).await?;
    Ok(true)
}

/// Retiming the same active skill is not a new start; resuming a paused or
/// zero-rate interval is. Future queued intervals are emitted by timeline settlement.
pub(super) fn notify_training_started(outbox: &mut impl super::runtime::SkillEvents, char_id: i64, before: &[queue_dao::QueueEntry], after: &[queue_dao::QueueEntry], at: i64) {
    let active = |rows: &[queue_dao::QueueEntry]| rows.first().and_then(|row| {
        let start = row.start_time?;
        let end = row.end_time?;
        (start <= at && end > start && end > at).then_some((row.type_id, row.to_level, start))
    });
    if let Some((type_id, level, start)) = active(after) {
        if active(before).map(|(type_id, level, _)| (type_id, level)) != Some((type_id, level)) {
            outbox.skill_training_started(char_id, type_id, level, start);
        }
    }
}

pub fn queue_value(rows: &[infinity_storage::dao::skills::queue::QueueEntry]) -> Value {
    let opt = |v: Option<i64>| v.map(Value::Int).unwrap_or(Value::None);
    Value::List(
        rows.iter()
            .map(|r| {
                keyval([
                    ("queuePosition", Value::Int(r.position as i64)),
                    ("trainingTypeID", Value::Int(r.type_id as i64)),
                    ("trainingToLevel", Value::Int(r.to_level as i64)),
                    ("trainingStartSP", Value::Int(r.start_sp)),
                    ("trainingDestinationSP", Value::Int(r.dest_sp)),
                    ("trainingStartTime", opt(r.start_time)),
                    ("trainingEndTime", opt(r.end_time)),
                ])
            })
            .collect(),
    )
}
#[cfg(test)] mod tests;
