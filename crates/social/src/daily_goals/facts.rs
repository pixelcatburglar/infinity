//! Daily completion and earned EverMark fact admission over frozen persisted rows.
//! Canonical event representation and journalling remain in the upper outbox.
use infinity_core::consts::CORP_HERALDRY;
use infinity_storage::dao::daily_goals::{instances::GoalRow, rewards::RewardRow};
use super::{Error, GoalSnapshot, ids, model::Category};

pub fn completed(goal: &GoalRow, snapshot: &GoalSnapshot, at: i64) -> Result<(), Error> {
    let (category, period) = match snapshot.template.category { Category::Ordinary => ("ordinary", "day"), Category::Bonus => ("bonus", "day"), Category::Month => ("month", "month") };
    let stored: GoalSnapshot = serde_json::from_str(&goal.definition).map_err(|_| Error::Invalid)?;
    if goal.goal_id != ids::goal(goal.character_id, goal.period_start, &goal.version, &goal.slot_key, goal.generation) || serde_json::to_value(&stored).map_err(|_| Error::Invalid)? != serde_json::to_value(snapshot).map_err(|_| Error::Invalid)? || goal.category != category || goal.kind != period || goal.target == 0 || goal.target != snapshot.template.target || goal.progress != goal.target || goal.completed_at != Some(at) || goal.voided_at.is_some() { return Err(Error::Invalid); }
    Ok(())
}

pub fn evermarks(goal: &GoalRow, reward: &RewardRow, at: i64) -> Result<i64, Error> {
    let uuid = infinity_content::uuid_text::parse(&goal.goal_id, infinity_content::uuid_text::Case::Lowercase).ok_or(Error::Invalid)?;
    let amount = reward.amount_units.and_then(|n| i64::try_from(n).ok()).ok_or(Error::Invalid)?;
    if reward.goal_id != goal.goal_id || goal.goal_id != ids::goal(goal.character_id, goal.period_start, &goal.version, &goal.slot_key, goal.generation) || goal.completed_at.is_none() || goal.voided_at.is_some() || reward.unit != "lp" || reward.issuer_id != Some(CORP_HERALDRY) || reward.amount_isk.is_some() || reward.type_id.is_some() || !reward.earned || reward.claimed_at != Some(at) || reward.asset_id != ids::asset(goal.character_id, goal.period_start, &goal.version, &goal.slot_key, goal.generation, &uuid, reward.reward_index) { return Err(Error::Invalid); }
    Ok(amount)
}
