//! Authorized clone-grade grant business for omega/client/clone_grade_svc.py.
//! Writes account clone grades, audit and deadline jobs in the caller's transaction;
//! notifications capture the real active account sender before commit.
//! Payments and subscription commerce are not implemented.
use infinity_core::{consts::GM_ROLES, messages};
use infinity_service::{call::{notify_error, CallError}, outbox::AccountNotifications, subscriptions as rules};
use infinity_storage::{dao::accounts::subscriptions as dao, Executor};
use marshal::Value;

pub fn authorize(actor_roles: i64) -> Result<(), CallError> {
    if actor_roles & GM_ROLES == 0 { return Err(notify_error(messages::subscriptions::GRADE_CHANGE_FORBIDDEN)); }
    Ok(())
}

pub fn notify(outbox: &mut impl AccountNotifications, user: i64, grade: i16, time: i64, grade_changed: bool, time_changed: bool) {
    outbox.notify_account(user, [
        ("OnSubscriptionChangedServer", grade_changed, i64::from(grade)),
        ("OnSubscriptionTimeUpdateServer", grade_changed || time_changed, time),
    ].into_iter().filter_map(|(event, changed, value)| changed.then(|| (event, vec![Value::Int(value)]))));
}

pub async fn grant_tx(tx: &(impl Executor + ?Sized), outbox: &mut impl AccountNotifications,
    actor_user: i64, target_user: i64, grade: i16, duration: Option<i64>, grace_secs: i64, now: i64) -> Result<bool, CallError> {
    let before = dao::lock_opt(tx, target_user).await?.ok_or_else(|| notify_error(messages::subscriptions::ACCOUNT_NOT_FOUND))?;
    let (omega_until, grace_until) = rules::grant_deadlines(grade, duration, grace_secs, now)?;
    let old_grade = rules::effective_grade(&before, now);
    let old_time = rules::subscription_time(&before, now)?;
    if !dao::set_grade(tx, target_user, grade, omega_until, grace_until, before.revision).await? {
        return Err(CallError::Internal(anyhow::anyhow!("clone-grade revision conflict or overflow")));
    }
    dao::audit(tx, target_user, Some(actor_user), &before, grade, omega_until, grace_until, "grant").await?;
    let after = dao::CloneGrade { user_id: target_user, grade, omega_until, grace_until, revision: before.revision + 1 };
    super::deadlines::schedule(tx, &after).await?;
    let new_grade = rules::effective_grade(&after, now);
    let new_time = rules::subscription_time(&after, now)?;
    let stale_expired = before.grade == rules::OMEGA && old_grade == rules::ALPHA;
    notify(outbox, target_user, new_grade, new_time, old_grade != new_grade || stale_expired, old_time != new_time);
    Ok(old_grade != new_grade || stale_expired)
}
