//! Atomic QA day regeneration and unpaid-right expiration.
//! Reuses frozen assignment persistence and the existing audit ledger; never settles
//! rewards, changes payment tiers or reconstructs the monthly period.
use infinity_storage::{Executor, dao::daily_goals::{admin, instances::{self, GoalRow}, periods, receipts::{self, AuditRow}, rewards}};
use super::super::{assignment::{self, Prepared}, Error};

pub async fn regenerate<P>(tx: &(impl Executor + ?Sized), before: &periods::PeriodRow, goals: &[GoalRow], prepared: &Prepared<P>, audit: &AuditRow) -> Result<(), Error> {
    let ids: Vec<_> = goals.iter().map(|g| g.goal_id.clone()).collect();
    let locked = instances::lock_sorted(tx, before.character_id, &ids).await?;
    if locked != goals || periods::get(tx, before.character_id, "day", before.period_start).await?.as_ref() != Some(before) { return Err(Error::Unavailable); }
    if !admin::advance(tx, before, audit.recorded_at).await? { return Err(Error::Unavailable); }
    for goal in &locked {
        if goal.category == "ordinary" && goal.completed_at.is_none() && goal.voided_at.is_none() && !admin::retire_unfinished(tx, goal, audit.recorded_at).await? { return Err(Error::Unavailable); }
    }
    assignment::persist_regenerated(tx, prepared).await?;
    if !receipts::insert_audit(tx, audit).await? { return Err(Error::Unavailable); }
    Ok(())
}

pub async fn expire(tx: &(impl Executor + ?Sized), owner: i64, id: &str, audit_id: &str, at: i64) -> Result<(), Error> {
    let goal = instances::lock_sorted(tx, owner, &[id.to_owned()]).await?.pop().ok_or(Error::Missing)?;
    let assets = rewards::list(tx, owner, id, true).await?;
    if goal.paid || receipts::payment(tx, owner, id).await?.is_some() { return Err(Error::Forbidden); }
    let changed = goal.voided_at.is_none() && assets.iter().any(|r| r.claimed_at.is_none());
    if changed && !admin::expire(tx, &goal, at).await? { return Err(Error::Unavailable); }
    let before = serde_json::json!({"voided_at":goal.voided_at,"has_unclaimed":goal.has_unclaimed,"revision":goal.revision});
    let after = if changed { serde_json::json!({"voided_at":at,"has_unclaimed":false,"revision":goal.revision+1}) } else { before.clone() };
    let audit = AuditRow { audit_id: audit_id.into(), actor_id: owner, subject_id: owner, goal_id: id.into(), operation: "expire".into(), payload: "{}".into(), before_state: before.to_string(), after_state: after.to_string(), recorded_at: at };
    if !receipts::insert_audit(tx, &audit).await? { return Err(Error::Unavailable); }
    Ok(())
}
