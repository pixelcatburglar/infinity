//! Guarded QA generation and expiration writes over daily-goal persistence.
//! Uses existing periods, instances and reward receipts; never moves player assets.
use crate::Executor;
use super::{instances::GoalRow, periods::PeriodRow};

pub async fn advance(ex: &(impl Executor + ?Sized), before: &PeriodRow, at: i64) -> Result<bool, crate::Error> {
    Ok(ex.execute("UPDATE game.daily_goal_periods SET generation=generation+1,revision=revision+1,assigned_at=$6 WHERE character_id=$1 AND kind=$2 AND period_start=$3 AND generation=$4 AND revision=$5", &[&before.character_id,&before.kind,&before.period_start,&before.generation,&before.revision,&at]).await? == 1)
}

/// Completed generations retain all earned rights and their original receipts.
pub async fn retire_unfinished(ex: &(impl Executor + ?Sized), goal: &GoalRow, at: i64) -> Result<bool, crate::Error> {
    Ok(ex.execute("UPDATE game.daily_goal_instances SET voided_at=$4,revision=revision+1 WHERE character_id=$1 AND goal_id=$2::text::uuid AND revision=$3 AND completed_at IS NULL AND voided_at IS NULL AND NOT paid", &[&goal.character_id,&goal.goal_id,&goal.revision,&at]).await? == 1)
}

/// Expiration revokes only unissued, unpaid rights; claim and payment receipts survive.
pub async fn expire(ex: &(impl Executor + ?Sized), goal: &GoalRow, at: i64) -> Result<bool, crate::Error> {
    Ok(ex.execute("UPDATE game.daily_goal_instances g SET voided_at=$4,has_unclaimed=false,revision=revision+1 WHERE g.character_id=$1 AND g.goal_id=$2::text::uuid AND g.revision=$3 AND g.voided_at IS NULL AND NOT g.paid AND NOT EXISTS (SELECT 1 FROM game.daily_goal_payments p WHERE p.goal_id=g.goal_id) AND EXISTS (SELECT 1 FROM game.daily_goal_rewards r WHERE r.goal_id=g.goal_id AND r.claimed_at IS NULL)", &[&goal.character_id,&goal.goal_id,&goal.revision,&at]).await? == 1)
}
