//! Durable vote close business over corporation cases, snapshots and sanctioned actions.
//! Mirrors voting.py deadlines; callers retain policy selection, economic lock and the real runner.
use super::*;
use infinity_storage::{jobs::Job, dao::corporations::votes as dao};

pub const KIND: &str = "corp.vote.close";

/// Guarded close of one case inside the caller's transaction, which already holds
/// the corporation admission locks. A repeated or early call is a no-op.
async fn close_inner(ex: &(impl Executor + ?Sized), sde: &infinity_sde::Sde, outbox: &mut impl runtime::GovernanceEffects, id: i64, now: i64, window: i64) -> Result<(), CallError> {
    let Some(case) = dao::lock_case(ex, id).await.map_err(db_err)? else { return Ok(()); };
    if case.closed_at.is_some() { return Ok(()); }
    if case.ends > now { return Err(CallError::Internal(anyhow::anyhow!("vote close before deadline"))); }
    if !dao::close(ex, id, now).await.map_err(db_err)? { return Ok(()); }
    sanctions::finish_in(ex, sde, outbox, &case, now, window).await?;
    votes::notify(ex, outbox, case.corporation_id, id, "OnVoteCaseChanged").await?;
    Ok(())
}

/// Revalidate the pre-transaction lock classification and admit every affected member.
pub async fn close_admitted(tx: &(impl Executor + ?Sized), sde: &Sde, outbox: &mut impl runtime::GovernanceEffects, id: i64, kind: i64, window: i64, now: impl FnOnce() -> i64 + Send) -> Result<(), CallError> {
                let Some(case) = dao::case(tx, id).await.map_err(db_err)? else { return Ok(()) };
                if case.vote_type != kind {
                    return Err(CallError::Internal(anyhow::anyhow!("vote case kind changed during close")));
                }
                // Admission covers the corporation plus every character the close
                // may touch: the frozen CEO and the elected candidate.
                let mut characters = Vec::new();
                if let Some(previous) = case.previous_ceo_id { characters.push(previous); }
                if case.vote_type == vote_request::VOTE_CEO {
                    let candidate = dao::options(tx, id).await.map_err(db_err)?.into_iter()
                        .find(|option| option.option_id == vote_request::OPTION_POSITIVE)
                        .and_then(|option| option.parameter);
                    if let Some(candidate) = candidate { characters.push(candidate); }
                }
                if !registry::lock_admission(tx, &[], &[case.corporation_id], &characters).await.map_err(db_err)? {
                    return Err(CallError::Internal(anyhow::anyhow!("corporation association changed during vote close")));
                }
                close_inner(tx, sde, outbox, id, now(), window).await
}

/// Recover each unclosed case's original deadline, reviving only dead jobs.
pub async fn seed_in(tx: &(impl Executor + ?Sized), now: i64) -> Result<(), CallError> {
    for deadline in dao::open_deadlines(tx).await.map_err(db_err)? {
        let job = Job { id: format!("{KIND}:{}", deadline.case_id), kind: KIND.into(), due_at: deadline.due_at, payload: deadline.case_id.to_string() };
        infinity_storage::dao::jobs::seed(tx, &job, now).await.map_err(db_err)?;
    }
    Ok(())
}
