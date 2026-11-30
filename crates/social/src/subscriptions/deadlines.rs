//! Revision-fenced subscription grace expiry for clone_grade_svc.py.
//! Uses account clone grades, audit and game.jobs; omega_until alone never
//! changes effective grade. The caller owns transaction execution and wakeup.
use serde::{Deserialize, Serialize};
use infinity_service::{call::CallError, outbox::AccountNotifications, subscriptions as rules};
use infinity_storage::{dao::accounts::subscriptions as dao, Executor, jobs::Job};
use infinity_core::time::filetime_now;

pub const KIND: &str = "subscription.clone_grade.expire";
#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Payload { pub user: i64, pub revision: i64, pub deadline: i64 }
fn id(user: i64) -> String { format!("{KIND}:{user}") }

pub async fn schedule(ex: &(impl Executor + ?Sized), row: &dao::CloneGrade) -> Result<(), CallError> {
    if row.grade == rules::OMEGA && row.omega_until.is_some() {
        let deadline = row.grace_until.ok_or_else(|| CallError::Internal(anyhow::anyhow!("finite clone grade missing grace deadline")))?;
        let payload = serde_json::to_string(&Payload { user: row.user_id, revision: row.revision, deadline }).map_err(|e| CallError::Internal(e.into()))?;
        infinity_storage::dao::jobs::schedule(ex, &Job { id: id(row.user_id), kind: KIND.into(), due_at: deadline, payload }, filetime_now()).await?;
    } else { infinity_storage::dao::jobs::cancel(ex, &id(row.user_id)).await?; }
    Ok(())
}

pub fn payload(job: &Job) -> anyhow::Result<Option<Payload>> {
    let payload: Payload = serde_json::from_str(&job.payload)?;
    Ok((job.kind == KIND && job.id == id(payload.user)).then_some(payload))
}

pub async fn expire_tx(tx: &(impl Executor + ?Sized), outbox: &mut impl AccountNotifications, payload: Payload, now: i64) -> Result<bool, CallError> {
    let row = dao::lock(tx, payload.user).await?;
    if row.revision != payload.revision || row.grade != rules::OMEGA || row.omega_until.is_none() || row.grace_until != Some(payload.deadline) { return Ok(false); }
    if now < payload.deadline { schedule(tx, &row).await?; return Ok(false); }
    if !dao::set_grade(tx, row.user_id, rules::ALPHA, None, None, row.revision).await? {
        return Err(CallError::Internal(anyhow::anyhow!("clone-grade expiry revision conflict or overflow")));
    }
    dao::audit(tx, row.user_id, None, &row, rules::ALPHA, None, None, "expiry").await?;
    super::management::notify(outbox, row.user_id, rules::ALPHA, 0, true, true);
    Ok(true)
}

pub async fn recover(db: &(impl Executor + ?Sized)) -> Result<(), CallError> {
    for row in dao::finite(db).await? { schedule(db, &row).await?; }
    Ok(())
}
