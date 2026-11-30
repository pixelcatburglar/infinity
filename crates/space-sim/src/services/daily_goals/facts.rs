//! Canonical facts queued after guarded daily completion and reward writes.
//! The caller owns the transaction and must not invoke these on replay.
use infinity_core::consts::CORP_HERALDRY;
use crate::{db::outbox::{Outbox, SourceKey}, lua::events::{GameEvent, goals::{EverMarkReason, GoalCategory, GoalPeriod}}};
use infinity_storage::dao::daily_goals::{instances::GoalRow, rewards::RewardRow};
use infinity_social::daily_goals::{facts as business, model::Category};
use infinity_service::facts::{FactContext, FactOrigin, CompletionReason};
use super::{Error, GoalSnapshot};

fn context(origin: FactOrigin) -> FactContext {
    FactContext { corporation_id: None, alliance_id: None, faction_id: None, ship_id: None, ship_type_id: None, system_id: None, station_id: None, origin }
}

/// Queue only after the first guarded transition to completion succeeds.
pub(crate) fn completed(outbox: &mut Outbox, goal: &GoalRow, snapshot: &GoalSnapshot, reason: CompletionReason, origin: FactOrigin, at: i64) -> Result<(), Error> {
    let category = match snapshot.template.category { Category::Ordinary => GoalCategory::Ordinary, Category::Bonus => GoalCategory::Bonus, Category::Month => GoalCategory::Month };
    let period = match category { GoalCategory::Ordinary | GoalCategory::Bonus => GoalPeriod::Day, GoalCategory::Month => GoalPeriod::Month };
    let event = GameEvent::DailyGoalCompleted { char_id: goal.character_id, goal_id: goal.goal_id.clone(), category, period, period_start: goal.period_start, period_end: goal.period_end, paid: goal.paid, reason, occurred_at: at, context: context(origin) };
    business::completed(goal, snapshot, at)?;
    crate::lua::events::goals::validate(&event).map_err(|_| Error::Invalid)?;
    outbox.event_from(SourceKey::canonical("DailyGoalCompleted", &goal.goal_id, 0), event);
    Ok(())
}

/// Queue only after the LP credit and guarded reward receipt both succeed.
pub(crate) fn evermarks(outbox: &mut Outbox, goal: &GoalRow, reward: &RewardRow, at: i64) -> Result<(), Error> {
    let amount = business::evermarks(goal, reward, at)?;
    let event = GameEvent::EverMarksEarned { char_id: goal.character_id, goal_id: goal.goal_id.clone(), reward_index: reward.reward_index, asset_id: reward.asset_id.clone(), issuer_id: CORP_HERALDRY, amount, reason: EverMarkReason::DailyReward, occurred_at: at, context: context(FactOrigin::Natural) };
    crate::lua::events::goals::validate(&event).map_err(|_| Error::Invalid)?;
    outbox.event_from(SourceKey::canonical("EverMarksEarned", format!("{}:{}:{}", goal.goal_id, reward.reward_index, reward.asset_id), 0), event);
    Ok(())
}
#[cfg(all(test, feature = "tests-content"))] mod tests;
