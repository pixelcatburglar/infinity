//! Alpha training eligibility and rate policy from clonegrade/const.py and skillQueueSvc.py.
//! Uses shared clone authority and persistent trained SP, never virtual expert grants.
//! Queues are retained when paused; no trained level or SP is reduced.
use std::collections::HashMap;
use infinity_service::{call::CallError, skills::CloneState, subscriptions::{ALPHA, ALPHA_MAX_TRAINING_SP, ALPHA_TRAINING_MULTIPLIER}};
use infinity_storage::dao::skills::{queue::QueueEntry, training::Skill};

pub(super) fn scale_attributes(attrs: &mut HashMap<i64, f64>, state: CloneState, at: i64) {
    if state.effective_grade(at) == ALPHA {
        for id in infinity_core::consts::dogma::CHAR_ATTRIBUTES {
            *attrs.entry(id).or_insert(super::training::FALLBACK_TRAINING_ATTRIBUTE) *= ALPHA_TRAINING_MULTIPLIER;
        }
    }
}

pub(super) fn validate(sde: &infinity_sde::Sde, state: CloneState, at: i64, rows: &[QueueEntry], current: impl Iterator<Item = (i32, i64)>) -> Result<(), CallError> {
    if state.effective_grade(at) != ALPHA { return Ok(()); }
    if rows.iter().any(|row| row.to_level > sde.clone_grades.alpha_cap(state.race_id, row.type_id)) {
        return Err(CallError::User { msg: infinity_core::messages::MSG_SKILL_QUEUE_REQUIRES_OMEGA.into(), dict: vec![] });
    }
    let mut targets = HashMap::with_capacity(rows.len());
    for row in rows { targets.entry(row.type_id).and_modify(|sp: &mut i64| *sp = (*sp).max(row.dest_sp)).or_insert(row.dest_sp); }
    let mut total = 0i128;
    for (type_id, points) in current {
        total += i128::from(points.max(targets.remove(&type_id).unwrap_or(points)));
    }
    total += targets.values().map(|&sp| i128::from(sp)).sum::<i128>();
    if total > i128::from(ALPHA_MAX_TRAINING_SP) {
        return Err(CallError::User { msg: infinity_core::messages::MSG_SKILL_QUEUE_OVER_ALPHA_SP.into(), dict: vec![] });
    }
    Ok(())
}

/// A grant/injection can make a formerly valid active head exceed the free-training budget.
/// Bank only earned SP up to the ceiling, retain every queue row, and stop its clock.
pub(super) fn guard_head(sde: &infinity_sde::Sde, state: CloneState, at: i64, skills: &mut [Skill], rows: &mut [QueueEntry]) -> bool {
    if state.effective_grade(at) != ALPHA { return false; }
    let Some(head) = rows.first() else { return false; };
    if head.start_time.is_none() { return false; }
    let total: i128 = skills.iter().map(|skill| i128::from(skill.skill_points)).sum();
    let banked = skills.iter().find(|skill| skill.type_id == head.type_id).map_or(0, |skill| skill.skill_points);
    let available = (i128::from(ALPHA_MAX_TRAINING_SP) - total).max(0);
    let restricted = head.to_level > sde.clone_grades.alpha_cap(state.race_id, head.type_id);
    if !restricted && i128::from(head.dest_sp.saturating_sub(banked)) <= available { return false; }
    if !restricted {
        if let (Some(start), Some(end)) = (head.start_time, head.end_time) {
            let earned = super::training::points_at(head.start_sp, head.dest_sp, start, end, at);
            let points = i128::from(earned).min(i128::from(banked) + available) as i64;
            if let Some(skill) = skills.iter_mut().find(|skill| skill.type_id == head.type_id) { skill.skill_points = skill.skill_points.max(points); }
        }
    }
    for row in rows { row.start_time = None; row.end_time = None; }
    true
}

#[cfg(test)] mod tests;
