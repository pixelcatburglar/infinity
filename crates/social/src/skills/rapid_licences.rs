//! Rapid skill licences for `skillsvc.py` and `menuSvcExtras/invItemFunctions.py`.
//! Startup licence closures and clone caps drive grants; `game.items`, skills,
//! history, queue and character free points are changed in one caller transaction.
//! Preview is connection-local and read-only, including due training projection;
//! expert-system virtual grants never count as trained points or refundable value.
//! Alpha grants are persisted in full; global Alpha dogma suppression is not owned here.
use std::{collections::BTreeMap, sync::Arc};
use infinity_core::consts::{FLAG_CARGO, FLAG_HANGAR};
use infinity_sde::Sde;
use infinity_service::{call::{db_err, CallError}, identity::Identity, items::load_items, subscriptions};
use infinity_storage::{dao::{accounts::subscriptions as grades, characters::{attributes, selection}, items::{loading::{Item, ItemQuery}, transfers}, skills::{history, queue, training as skill_dao}}, Executor};
use marshal::Value;
use super::{completion, formulas, runtime::{SkillEffects, SkillExecutor}, trading::{consume, refusal, source}, training};

pub struct SkillChange {
    pub skill_id: i32,
    pub from_level: i32,
    pub to_level: i32,
}

pub struct RapidLicenceResult {
    pub changes: Vec<SkillChange>,
    pub return_skill_points: i64,
    pub alpha_restriction: bool,
    pub cargo_changed: bool,
}

impl RapidLicenceResult {
    pub fn value(&self) -> Value {
        Value::Tuple(vec![
            Value::List(self.changes.iter().map(|change| Value::Dict(vec![
                (Value::str("skillID"), Value::Int(i64::from(change.skill_id))),
                (Value::str("skillLevelFrom"), Value::Int(i64::from(change.from_level))),
                (Value::str("skillLevelTo"), Value::Int(i64::from(change.to_level))),
            ])).collect()),
            Value::Int(self.return_skill_points),
            Value::Bool(self.alpha_restriction),
        ])
    }
}

/// No durable or cross-connection authority: activation always reads real state.
pub struct RapidLicencePreview {
    item_id: i64,
    licence_id: i32,
    remaining: i64,
    simulated_skills: BTreeMap<i32, (i32, i64)>,
    is_alpha: bool,
    race_id: i32,
}

async fn clone_state(ex: &(impl Executor + ?Sized), character: i64, user: i64, now: i64) -> Result<(bool, i32), CallError> {
    let grade = grades::by_user_opt(ex, user).await.map_err(db_err)?;
    let is_alpha = grade.as_ref().map_or(subscriptions::ALPHA, |row| subscriptions::effective_grade(row, now)) == subscriptions::ALPHA;
    let race = skill_dao::race(ex, character).await.map_err(db_err)?.ok_or_else(refusal)?;
    Ok((is_alpha, race))
}

/// Unlike the mutating shared `source`, this access check must never acquire a
/// custody lock. It reads the same personal hangar / piloted owned cargo policy.
async fn preview_source(ex: &(impl Executor + ?Sized), sde: &Sde, identity: &Identity, item_id: i64, licence_id: i32) -> Result<Item, CallError> {
    if identity.char_id <= 0 || sde.rapid_licences.get(licence_id).is_none() { return Err(refusal()); }
    let item = load_items(ex, sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refusal)?;
    if item.owner_id != identity.char_id || item.type_id != licence_id || item.quantity < 1 { return Err(refusal()); }
    let station = transfers::docked(ex, identity.char_id).await.map_err(db_err)?;
    let hangar = station.is_some_and(|station| station == item.location_id && item.flag_id == FLAG_HANGAR);
    let cargo = if item.flag_id == FLAG_CARGO && identity.ship_id == Some(item.location_id) {
        let piloted = selection::ship_id(ex, identity.char_id).await.map_err(db_err)?;
        piloted == Some(item.location_id) && load_items(ex, sde, ItemQuery::Id(item.location_id)).await.map_err(db_err)?.iter().any(|ship| ship.owner_id == identity.char_id)
    } else { false };
    if (!hangar && !cargo) || !infinity_storage::dao::items::reservations::reserved(ex, &[item_id]).await.map_err(db_err)?.is_empty() { return Err(refusal()); }
    Ok(item)
}

/// Snapshot without locks, jobs, queue writes, training settlement or notifications.
/// The shared timeline includes every due completion and attribute-expiry retime.
pub async fn snapshot(ex: &(impl SkillExecutor + ?Sized), sde: &Arc<Sde>, identity: &Identity, user_id: i64, item_id: i64, licence_id: i32, now: i64) -> Result<RapidLicencePreview, CallError> {
    let item = preview_source(ex, sde, identity, item_id, licence_id).await?;
    let (is_alpha, race_id) = clone_state(ex, identity.char_id, user_id, now).await?;
    let plan = super::timeline::plan_tx(ex, sde, identity.char_id, now).await?;
    let mut skills: BTreeMap<_, _> = plan.skills.into_iter().map(|skill| (skill.type_id, (skill.level, skill.skill_points))).collect();
    if let Some(head) = plan.queue.first() {
        if let (Some(start), Some(end)) = (head.start_time, head.end_time) {
            let points = training::points_at(head.start_sp, head.dest_sp, start, end, now);
            if let Some((_, current)) = skills.get_mut(&head.type_id) { *current = (*current).max(points); }
        }
    }
    Ok(RapidLicencePreview { item_id, licence_id, remaining: item.quantity, simulated_skills: skills, is_alpha, race_id })
}

fn grant(sde: &Sde, licence_id: i32, skills: &mut BTreeMap<i32, (i32, i64)>, is_alpha: bool, race_id: i32) -> Result<RapidLicenceResult, CallError> {
    let licence = sde.rapid_licences.get(licence_id).ok_or_else(refusal)?;
    let points = |skill, level| formulas::sp_for_level(training::skill_type(sde, skill).rank, i64::from(level));
    let refund = licence.targets.iter().try_fold(0_i64, |sum, &(skill, level)| {
        sum.checked_add(skills.get(&skill).map_or(0, |(_, sp)| *sp).min(points(skill, level))).ok_or_else(refusal)
    })?;
    let mut changes = Vec::new();
    for &(skill, level) in &licence.closure {
        let current = skills.entry(skill).or_insert((0, 0));
        let before = current.0;
        current.0 = current.0.max(level);
        current.1 = current.1.max(points(skill, level));
        if current.0 > before { changes.push(SkillChange { skill_id: skill, from_level: before, to_level: current.0 }); }
    }
    let alpha_restriction = is_alpha && licence.closure.iter().any(|&(skill, level)| level > sde.clone_grades.alpha_cap(race_id, skill));
    Ok(RapidLicenceResult { changes, return_skill_points: refund, alpha_restriction, cargo_changed: false })
}

/// Consume one virtual unit. Invalid continuations invalidate the whole preview.
pub fn advance(sde: &Sde, preview: &mut Option<RapidLicencePreview>, item_id: i64, licence_id: i32, is_last: bool) -> Result<RapidLicenceResult, CallError> {
    let mut state = preview.take().ok_or_else(refusal)?;
    if state.item_id != item_id || state.licence_id != licence_id || state.remaining <= 0 { return Err(refusal()); }
    let result = grant(sde, licence_id, &mut state.simulated_skills, state.is_alpha, state.race_id)?;
    state.remaining -= 1;
    if !is_last && state.remaining > 0 { *preview = Some(state); }
    Ok(result)
}

/// Caller owns online fences, loaded-hold settlement and the transaction runner.
/// Every call consumes exactly one real item, independently of preview flags.
pub async fn apply_tx<O: SkillEffects>(tx: &(impl SkillExecutor + ?Sized), outbox: &mut O, sde: &Arc<Sde>, fences: &O::Fences, identity: &Identity, user_id: i64, item_id: i64, licence_id: i32, now: i64) -> Result<RapidLicenceResult, CallError> {
    if identity.char_id <= 0 || sde.rapid_licences.get(licence_id).is_none() { return Err(refusal()); }
    let char_id = identity.char_id;
    selection::lock_character(tx, char_id).await.map_err(db_err)?;
    let item = source(tx, sde, char_id, identity.ship_id, item_id, false).await?;
    if item.type_id != licence_id { return Err(refusal()); }
    if item.flag_id == FLAG_CARGO && selection::ship_id(tx, char_id).await.map_err(db_err)? != Some(item.location_id) { return Err(refusal()); }
    let (is_alpha, race_id) = clone_state(tx, char_id, user_id, now).await?;
    let progress = completion::advance_tx(tx, outbox, sde, char_id, now).await?;
    let accrued = training::in_training_sp(tx, char_id, now).await?;
    skill_dao::write_skills(tx, char_id, &training::plan_skills(&[], accrued)).await.map_err(db_err)?;
    let skills = skill_dao::current(tx, char_id).await.map_err(db_err)?;
    let mut simulated: BTreeMap<_, _> = skills.iter().map(|skill| (skill.type_id, (skill.level, skill.skill_points))).collect();
    let mut result = grant(sde, licence_id, &mut simulated, is_alpha, race_id)?;
    let mut writes = BTreeMap::new();
    for (&skill, &(level, sp)) in &simulated {
        if skills.iter().find(|old| old.type_id == skill).is_none_or(|old| old.level != level || old.skill_points != sp) {
            writes.insert(skill, (Some(level), sp));
        }
    }
    skill_dao::write_skills(tx, char_id, &writes).await.map_err(db_err)?;
    for (&skill, &(_, sp)) in &writes {
        history::append(tx, char_id, skill, super::history::FREE_POINTS_USED, sp, now).await.map_err(db_err)?;
    }
    if !writes.is_empty() { outbox.skill_state_changed(char_id); }
    if result.return_skill_points > 0 {
        let free = attributes::grant_free_points(tx, char_id, result.return_skill_points).await.map_err(db_err)?.ok_or_else(refusal)?;
        outbox.notify_client("OnFreeSkillPointsChanged", vec![Value::Int(free)]);
    }
    result.cargo_changed = item.flag_id == FLAG_CARGO;
    consume(tx, outbox, item, 1).await?;
    let rows = queue::list(tx, char_id).await.map_err(db_err)?;
    let activate = rows.first().is_some_and(|row| row.start_time.is_some());
    let entries = rows.into_iter().filter(|row| simulated.get(&row.type_id).is_none_or(|(level, _)| row.to_level > *level)).enumerate().map(|(position, row)| (position as i64, i64::from(row.type_id), i64::from(row.to_level))).collect();
    let changed: Vec<_> = writes.keys().copied().collect();
    training::save_queue_tx(tx, outbox, sde, fences, char_id, entries, activate, true, now, progress, &changed).await?;
    Ok(result)
}

#[cfg(test)]
mod tests;
