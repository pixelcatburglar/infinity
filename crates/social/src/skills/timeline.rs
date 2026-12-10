//! Read-only chronological skill, booster, and expert-system projection for characterskills/util.py.
//! The plan captures initial installations so historical fits retain grants through expiry.
//! Completions precede booster, expert and clone-grace expiries at equal timestamps.
//! A queue head with a start and no end is an active interval blocked by a zero
//! rate; an expiry that restores a positive rate banks no SP for the blocked span
//! and retimes the queue from the expiry instant, keeping the next real deadline.
//! Rows past a stopped time cursor carry no times.
//! Historical Fit snapshots cannot reconstruct brain items already removed from the database.
use std::sync::Arc;
use infinity_core::consts::FLAG_BOOSTER;
use infinity_storage::dao::{items::brain::BrainItem, skills::{expert_systems::ExpertSystem, queue::QueueEntry, training::Skill}};
use infinity_service::call::{db_err, CallError};
use super::runtime::SkillExecutor;
use infinity_sde::Sde;
use super::training;

pub struct Completion { pub type_id: i32, pub level: i32, pub points: i64, pub end_time: i64 }
pub enum Event { Completion(Completion), Expiry { at: i64, items: Vec<BrainItem> }, ExpertExpiry { installations: Vec<ExpertSystem> }, CloneExpiry }

/// Final persisted state excludes partial progress at the cutoff unless an
/// earlier attribute change required banking it. `trained_points` includes it.
pub struct AdvancePlan {
    pub char_id: i64,
    pub through: i64,
    pub initial_skills: Vec<Skill>,
    pub initial_queue: Vec<QueueEntry>,
    pub initial_brain: Vec<BrainItem>,
    pub initial_installations: Vec<ExpertSystem>,
    pub skills: Vec<Skill>,
    pub queue: Vec<QueueEntry>,
    pub events: Vec<Event>,
    pub training_starts: Vec<(i32, i32, i64)>,
    pub queue_changed: bool,
    pub brain_changed: bool,
    pub boosters_changed: bool,
}


impl AdvancePlan {
    pub fn trained_points(&self) -> Result<i64, CallError> {
        let mut total = 0i64;
        for skill in &self.skills {
            let mut points = skill.skill_points;
            if let Some(row) = self.queue.first().filter(|row| row.type_id == skill.type_id) {
                if let (Some(start), Some(end)) = (row.start_time, row.end_time) {
                    points = points.max(training::points_at(row.start_sp, row.dest_sp, start, end, self.through));
                }
            }
            total = total.checked_add(points).ok_or_else(|| CallError::Internal(anyhow::anyhow!("skill points overflow")))?;
        }
        Ok(total)
    }
}

/// Caller must serialize the character and provide a consistent transaction.
/// This function only reads; applying the result requires guarding observed state.
pub async fn plan_tx(ex: &(impl SkillExecutor + ?Sized), sde: &Arc<Sde>, char_id: i64, through: i64) -> Result<AdvancePlan, CallError> {
    let mut initial_skills = infinity_storage::dao::skills::training::current(ex, char_id).await.map_err(db_err)?;
    initial_skills.sort_unstable_by_key(|skill| skill.type_id);
    let initial_queue = infinity_storage::dao::skills::queue::list(ex, char_id).await.map_err(db_err)?;
    let initial_brain = infinity_storage::dao::items::brain::list(ex, char_id).await.map_err(db_err)?;
    let initial_installations = infinity_storage::dao::skills::expert_systems::all(ex, char_id).await.map_err(db_err)?;
    let mut plan = AdvancePlan { char_id, skills: initial_skills.clone(), queue: initial_queue.clone(), initial_skills, initial_queue, initial_brain, initial_installations, through, events: Vec::new(), training_starts: Vec::new(), queue_changed: false, brain_changed: false, boosters_changed: false };
    let mut expired = Vec::new();
    let mut expert_expired = Vec::new();
    let state = infinity_service::skills::clone_state(ex, char_id).await?;
    let mut clone_expiry = (state.clone_grade == infinity_service::subscriptions::OMEGA).then_some(state.grace_until).flatten().filter(|&at| at <= through && plan.queue.first().and_then(|row| row.start_time).is_none_or(|start| start < at));
    loop {
        let completion = plan.queue.first().and_then(|row| row.end_time).filter(|&at| at <= through);
        let expiry = plan.initial_brain.iter().filter(|row| row.flag_id == FLAG_BOOSTER && !expired.contains(&row.item_id)).filter_map(|row| row.expires_at).filter(|&at| at <= through).min();
        let expert_expiry = plan.initial_installations.iter().filter(|row| row.installed_at <= row.expires_at && row.expires_at <= through && !expert_expired.contains(&row.type_id)).map(|row| row.expires_at).min();
        let next_expiry = expiry.into_iter().chain(expert_expiry).chain(clone_expiry).min();
        let cutoff = completion.into_iter().chain(next_expiry).min().unwrap_or(through).min(through);
        let grade_at = if clone_expiry == Some(cutoff) { cutoff.saturating_sub(1) } else { cutoff };
        let mut active_state = state;
        active_state.clone_grade = state.effective_grade(grade_at);
        active_state.grace_until = None;
        if super::alpha::guard_head(sde, active_state, cutoff, &mut plan.skills, &mut plan.queue) {
            plan.queue_changed = true;
            continue;
        }
        if let Some(at) = completion.filter(|at| next_expiry.is_none_or(|expiry| *at <= expiry)) {
            let row = plan.queue.remove(0);
            for (position, entry) in plan.queue.iter_mut().enumerate() { entry.position = position as i32; }
            let skill = if let Some(index) = plan.skills.iter().position(|s| s.type_id == row.type_id) { &mut plan.skills[index] } else {
                plan.skills.push(Skill { type_id: row.type_id, level: 0, skill_points: 0 });
                plan.skills.last_mut().unwrap()
            };
            if row.to_level > skill.level {
                plan.events.push(Event::Completion(Completion { type_id: row.type_id, level: row.to_level, points: row.dest_sp, end_time: at }));
                skill.level = row.to_level;
            }
            skill.skill_points = skill.skill_points.max(row.dest_sp);
            plan.queue_changed = true;
            if let Some(next) = plan.queue.first() {
                if let (Some(start), Some(end)) = (next.start_time, next.end_time) {
                    if start <= through && end > start {
                        plan.training_starts.push((next.type_id, next.to_level, start));
                    }
                }
            }
            continue;
        }
        let Some(at) = next_expiry else { break };
        let before_at = at.checked_sub(1).ok_or_else(|| CallError::Internal(anyhow::anyhow!("skill expiry time underflow")))?;
        let mut old = super::runtime::attributes(ex, sde, char_id, before_at, Some((&plan.skills, &plan.initial_installations))).await?;
        let mut new = super::runtime::attributes(ex, sde, char_id, at, Some((&plan.skills, &plan.initial_installations))).await?;
        super::alpha::scale_attributes(&mut old, state, before_at);
        super::alpha::scale_attributes(&mut new, state, at);
        if clone_expiry == Some(at) {
            clone_expiry = None;
            plan.events.push(Event::CloneExpiry);
            plan.brain_changed = true;
        }
        let items: Vec<_> = plan.initial_brain.iter().filter(|row| row.flag_id == FLAG_BOOSTER && row.expires_at == Some(at)).cloned().collect();
        expired.extend(items.iter().map(|row| row.item_id));
        if !items.is_empty() {
            plan.events.push(Event::Expiry { at, items });
            plan.brain_changed = true;
            plan.boosters_changed = true;
        }
        let installations: Vec<_> = plan.initial_installations.iter().filter(|row| row.expires_at == at && !expert_expired.contains(&row.type_id)).cloned().collect();
        expert_expired.extend(installations.iter().map(|row| row.type_id));
        if !installations.is_empty() {
            plan.events.push(Event::ExpertExpiry { installations });
            plan.brain_changed = true;
        }
        if old != new {
            if let Some(head) = plan.queue.first() {
                let blocked = head.end_time.is_none();
                if let Some(start) = head.start_time {
                    // A blocked interval has no end to interpolate; its persisted
                    // points still merge into start_sp so nothing banked is lost.
                    let interpolated = head.end_time.map(|end| training::points_at(head.start_sp, head.dest_sp, start, end, at));
                    let fallback = interpolated.unwrap_or(head.start_sp);
                    let mut base = fallback;
                    if let Some(skill) = plan.skills.iter_mut().find(|skill| skill.type_id == head.type_id) {
                        if let Some(points) = interpolated {
                            skill.skill_points = skill.skill_points.max(points);
                        }
                        base = skill.skill_points.max(fallback);
                    }
                    let head = plan.queue.first_mut().unwrap();
                    head.start_sp = base.min(head.dest_sp);
                    let valid = super::alpha::validate(sde, state, at, &plan.queue, plan.skills.iter().map(|skill| (skill.type_id, skill.skill_points))).is_ok();
                    training::schedule_queue(sde, &mut plan.queue, &new, valid.then_some(at))?;
                    if blocked {
                        if let Some(head) = plan.queue.first() {
                            if let (Some(start), Some(end)) = (head.start_time, head.end_time) {
                                if end > start {
                                    plan.training_starts.push((head.type_id, head.to_level, start));
                                }
                            }
                        }
                    }
                    plan.queue_changed = true;
                }
            }
        }
    }
    Ok(plan)
}

#[cfg(test)] mod tests;
