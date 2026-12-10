//! Durable, guarded application of the shared skill and augmentation timeline,
//! consumed by the skill handler and its characterskills/util.py client.
//! Persists game.skills, game.skill_queue, game.items, skill history and game.jobs;
//! One job per character tracks deadlines; only effective skill or brain changes
//! reconcile fitted resources. Queue rows are reused for deadlines and notices.
//! Settlement also journals queued intervals that really started before the cutoff.
//! Legacy boosters without expiry have no scheduled deadline.
use super::{timeline, view::incremental_skill_info}; use infinity_service::call::{db_err, CallError};
use infinity_core::{consts::{IX_LOCATION_ID, LOCATION_JUNKYARD}};
use infinity_storage::{dao::{items::{brain, loading::{Item, ItemQuery}}, skills::{queue, training}}, Executor, jobs::Job};
use super::runtime::{SkillExecutor, SkillEffects, SkillEvents};
use infinity_sde::Sde;
use infinity_core::time::filetime_now;
use marshal::Value;
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};

pub const KIND: &str = "skills.complete";

#[derive(Default)]
pub struct AdvanceResult {
    pub completed: Vec<(i32, i32)>,
    pub queue_changed: bool,
    pub brain_changed: bool,
    pub boosters_changed: bool,
    pub experts_changed: bool,
    pub expert_skills: BTreeSet<i32>,
}
impl AdvanceResult {
    pub fn merge(&mut self, other: Self) {
        self.completed.extend(other.completed);
        self.queue_changed |= other.queue_changed;
        self.brain_changed |= other.brain_changed;
        self.boosters_changed |= other.boosters_changed;
        self.experts_changed |= other.experts_changed;
        self.expert_skills.extend(other.expert_skills);
    }
}

pub async fn reschedule(tx: &(impl Executor + ?Sized), char_id: i64) -> Result<(), CallError> {
    let queue_due = queue::active(tx, char_id).await.map_err(db_err)?.and_then(|row| row.end_time);
    reschedule_queue(tx, char_id, queue_due).await
}

async fn reschedule_queue(tx: &(impl Executor + ?Sized), char_id: i64, queue_due: Option<i64>) -> Result<(), CallError> {
    let id = format!("{KIND}:{char_id}");
    let booster_due = brain::earliest_expiry(tx, char_id).await.map_err(db_err)?;
    let expert_due = infinity_storage::dao::skills::expert_systems::all(tx, char_id).await.map_err(db_err)?.into_iter().map(|row| row.expires_at).min();
    if let Some(due_at) = queue_due.into_iter().chain(booster_due).chain(expert_due).min() {
        infinity_storage::dao::jobs::schedule(tx, &Job { id, kind: KIND.into(), due_at, payload: char_id.to_string() }, filetime_now()).await.map_err(db_err)?;
    } else { infinity_storage::dao::jobs::cancel(tx, &id).await.map_err(db_err)?; }
    Ok(())
}
pub async fn seed<D, O>(db: &D, wake: fn()) -> Result<(), CallError>
where D: infinity_storage::transaction::TransactionContext<O>, O: Default + Send {
    let mut chars: BTreeSet<_> = queue::active_characters(db).await.map_err(db_err)?.into_iter().collect();
    chars.extend(brain::timed_characters(db).await.map_err(db_err)?);
    chars.extend(infinity_storage::dao::skills::expert_systems::timed_character_ids(db, i64::MAX).await.map_err(db_err)?);
    for char_id in chars {
        db.transaction(|tx, _: &mut O| Box::pin(async move {
            infinity_storage::dao::characters::selection::lock_character(tx, char_id).await.map_err(db_err)?;
            reschedule(tx, char_id).await
        }), |value, _: O| std::future::ready(Ok(value))).await?;
    }
    wake();
    Ok(())
}


/// Caller holds the market guard and character lock in the transaction.
/// The observations are checked before any writes; a stale nonempty plan is refused.
pub(super) async fn apply_plan_tx(tx: &(impl Executor + ?Sized), outbox: &mut impl SkillEvents, sde: &Arc<Sde>, plan: &timeline::AdvancePlan) -> Result<AdvanceResult, CallError> {
    let char_id = plan.char_id;
    let mut current = training::current(tx, char_id).await.map_err(db_err)?;
    current.sort_unstable_by_key(|row| row.type_id);
    if current != plan.initial_skills || queue::list(tx, char_id).await.map_err(db_err)? != plan.initial_queue || brain::list(tx, char_id).await.map_err(db_err)? != plan.initial_brain || infinity_storage::dao::skills::expert_systems::all(tx, char_id).await.map_err(db_err)? != plan.initial_installations {
        return Err(CallError::Internal(anyhow::anyhow!("stale skill timeline plan for character {char_id}")));
    }
    let mut expiry_credits = BTreeMap::new();
    for event in &plan.events {
        if let timeline::Event::Expiry { at, .. } = event {
            let before = at.checked_sub(1).ok_or_else(|| CallError::Internal(anyhow::anyhow!("booster expiry time underflow")))?;
            let before = super::trading::available_credits(tx, sde, char_id, before).await?;
            let after = super::trading::available_credits(tx, sde, char_id, *at).await?;
            expiry_credits.insert(*at, (before, after));
        }
    }
    let mut writes = BTreeMap::new();
    for skill in &plan.skills {
        if current.binary_search_by_key(&skill.type_id, |old| old.type_id).map_or(true, |index| current[index] != *skill) { writes.insert(skill.type_id, (Some(skill.level), skill.skill_points)); }
    }
    training::write_skills(tx, char_id, &writes).await.map_err(db_err)?;
    if plan.queue_changed {
        queue::clear(tx, char_id).await.map_err(db_err)?;
        queue::insert_many(tx, char_id, &plan.queue).await.map_err(db_err)?;
    }
    let mut removed: Vec<_> = plan.events.iter().flat_map(|event| match event { timeline::Event::Expiry { items, .. } => items.as_slice(), _ => &[] }).collect();
    removed.sort_unstable_by_key(|item| item.item_id);
    let expert_removed: Vec<_> = plan.events.iter().flat_map(|event| match event { timeline::Event::ExpertExpiry { installations, .. } => installations.as_slice(), _ => &[] }).collect();
    let mut payloads = BTreeMap::new();
    for item in removed {
        let loaded = infinity_service::items::load_items(tx, sde, ItemQuery::Id(item.item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing expired item {}", item.item_id)))?;
        if !brain::remove(tx, char_id, item).await.map_err(db_err)? { return Err(CallError::Internal(anyhow::anyhow!("stale expired item {}", item.item_id))); }
        payloads.insert(item.item_id, Item { location_id: LOCATION_JUNKYARD, ..loaded });
    }
    for installation in expert_removed {
        if !infinity_storage::dao::skills::expert_systems::delete(tx, char_id, installation.type_id, installation.expires_at).await.map_err(db_err)? {
            return Err(CallError::Internal(anyhow::anyhow!("stale expired expert system {}", installation.type_id)));
        }
    }
    let mut result = AdvanceResult { queue_changed: plan.queue_changed, brain_changed: plan.brain_changed, boosters_changed: plan.boosters_changed, experts_changed: false, expert_skills: BTreeSet::new(), ..Default::default() };
    for event in &plan.events {
        match event {
            timeline::Event::Completion(done) => {
                let history_id = infinity_storage::dao::skills::history::append(tx, char_id, done.type_id, super::history::TRAINING_COMPLETE, done.points, done.end_time).await.map_err(db_err)?;
                result.completed.push((done.type_id, done.level));
                outbox.skill_trained(history_id, char_id, done.type_id, done.level);
            }
            timeline::Event::Expiry { at, items } => {
                for item in items {
                    let id = item.item_id;
                    let gone = payloads.remove(&id).ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing removed item {id}")))?;
                    outbox.notify_pilot(char_id, "OnItemChange", vec![infinity_service::items::item_row(&gone), Value::Dict(vec![(Value::Int(IX_LOCATION_ID), Value::Int(char_id))]), Value::None]);
                }
                let (before, after) = expiry_credits[at];
                if before > after {
                    outbox.notify_pilot(char_id, "OnNonDiminishingInjectionsRemoved", vec![]);
                    if after > 0 { outbox.notify_pilot(char_id, "OnNonDiminishingInjectionsAdded", vec![Value::Int(after)]); }
                }
            }
            timeline::Event::ExpertExpiry { installations, .. } => {
                result.experts_changed = true;
                for installation in installations {
                    if let Some(definition) = sde.expert_systems.get(installation.type_id) {
                        result.expert_skills.extend(definition.skills.iter().map(|(type_id, _)| *type_id));
                    }
                }
            }
            timeline::Event::CloneExpiry => { result.expert_skills.extend(plan.skills.iter().map(|skill| skill.type_id)); }
        }
    }
    for &(type_id, level, start) in &plan.training_starts {
        outbox.skill_training_started(char_id, type_id, level, start);
    }
    Ok(result)
}

pub async fn advance_tx(tx: &(impl SkillExecutor + ?Sized), outbox: &mut impl SkillEvents, sde: &Arc<Sde>, char_id: i64, through: i64) -> Result<AdvanceResult, CallError> {
    let plan = timeline::plan_tx(tx, sde, char_id, through).await?;
    apply_plan_tx(tx, outbox, sde, &plan).await
}

pub async fn finish_tx<O: SkillEffects>(tx: &(impl Executor + ?Sized), outbox: &mut O, sde: &Arc<Sde>, fences: &O::Fences, char_id: i64, now: i64, progress: &AdvanceResult, additional: &[i32]) -> Result<(), CallError> {
    let rows = queue::list(tx, char_id).await.map_err(db_err)?;
    finish_queue_tx(tx, outbox, sde, fences, char_id, now, progress, additional, &rows).await
}

pub(super) async fn finish_queue_tx<O: SkillEffects>(tx: &(impl Executor + ?Sized), outbox: &mut O, sde: &Arc<Sde>, fences: &O::Fences, char_id: i64, now: i64, progress: &AdvanceResult, additional: &[i32], rows: &[queue::QueueEntry]) -> Result<(), CallError> {
    reschedule_queue(tx, char_id, rows.first().and_then(|row| row.end_time)).await?;
    if !progress.completed.is_empty() || !additional.is_empty() || progress.brain_changed || progress.experts_changed {
        outbox.reconcile(tx, sde, fences, char_id, now).await?;
    }
    let types: BTreeSet<_> = progress.completed.iter().map(|(type_id, _)| *type_id).chain(progress.expert_skills.iter().copied()).chain(additional.iter().copied()).collect();
    if !types.is_empty() {
        let snapshot = infinity_service::skills::snapshot_at(tx, sde, char_id, now).await?;
        let mut changed = Vec::new();
        let mut removed = Vec::new();
        for &type_id in &types {
            let entry = snapshot.get(type_id);
            let (level, points) = entry.map(|entry| super::view::trained_contribution(sde, type_id, entry, None)).unwrap_or((None, None));
            let info = incremental_skill_info(sde, type_id, level, points, entry.and_then(|entry| entry.virtual_level), now);
            let pair = (Value::Int(i64::from(type_id)), info);
            if entry.is_some() { changed.push(pair); } else { removed.push(pair); }
        }
        if !changed.is_empty() { outbox.notify_pilot(char_id, "OnServerSkillsChanged", vec![Value::Dict(changed), Value::None, Value::Int(now)]); }
        if !removed.is_empty() { outbox.notify_pilot(char_id, "OnServerSkillsRemoved", vec![Value::Dict(removed), Value::Int(now)]); }
    }
    if progress.experts_changed {
        let rows = infinity_storage::dao::skills::expert_systems::active(tx, char_id, now).await.map_err(db_err)?;
        let map = super::expert_systems::map(&rows);
        outbox.notify_pilot(char_id, "OnExpertSystemsUpdated", vec![map, Value::Bool(false), Value::None]);
    }
    if !types.is_empty() || progress.brain_changed || progress.experts_changed { outbox.brain_refresh(char_id); }
    if progress.queue_changed { notify_queue_saved(outbox, char_id, rows); }
    if progress.boosters_changed { outbox.notify_pilot(char_id, "OnServerBoostersChanged", vec![]); }
    Ok(())
}

pub(super) async fn finish_queue_edit_tx(tx: &(impl Executor + ?Sized), outbox: &mut impl infinity_service::outbox::Notifications, char_id: i64, rows: &[queue::QueueEntry], notify: bool) -> Result<(), CallError> {
    reschedule_queue(tx, char_id, rows.first().and_then(|row| row.end_time)).await?;
    if notify { notify_queue_saved(outbox, char_id, rows); }
    Ok(())
}

pub(super) fn notify_queue_saved(outbox: &mut impl infinity_service::outbox::Notifications, char_id: i64, rows: &[queue::QueueEntry]) {
    outbox.notify_pilot(char_id, "OnNewSkillQueueSaved", vec![super::training::queue_value(rows)]);
}


