//! Durable corporation kick intent jobs using the canonical stored scheduler contract.
//! Job writes join the caller's admission transaction; live trigger/handler and post-commit
//! wake stay in the server adapter. There is no polling loop.
use super::exit;
use infinity_storage::{dao::corporations::pending_kicks as dao, Executor, jobs::Job};
use serde::Deserialize;
pub const KIND: &str = "corporations.pending_kick";
#[derive(Deserialize)] struct Payload { corporation_id: i64, character_id: i64, requested_at: i64 }
pub async fn schedule(ex: &(impl Executor + ?Sized), row: &dao::PendingKick) -> Result<(), infinity_storage::Error> {
    let Some(due_at) = row.eligible_at else { return Ok(()) };
    let payload = format!(r#"{{"corporation_id":{},"character_id":{},"requested_at":{}}}"#, row.corporation_id, row.character_id, row.requested_at);
    infinity_storage::dao::jobs::schedule(ex, &Job { id: exit::job_id(row.character_id), kind: KIND.into(), due_at, payload }, infinity_core::time::filetime_now()).await?;
    Ok(())
}
pub fn payload(job: &Job) -> anyhow::Result<(i64, i64, i64)> { let p: Payload = serde_json::from_str(&job.payload)?; Ok((p.corporation_id,p.character_id,p.requested_at)) }
pub async fn cancel(ex: &(impl Executor + ?Sized), pending: &dao::PendingKick) -> Result<(), infinity_storage::Error> {
    let id = exit::job_id(pending.character_id);
    let Some(job) = infinity_storage::dao::jobs::lock_job(ex, &id).await? else { return Ok(()) };
    if job.kind != KIND { return Ok(()) }
    let Ok((corp, target, stamp)) = payload(&job) else { return Ok(()) };
    if corp == pending.corporation_id && target == pending.character_id && stamp == pending.requested_at {
        infinity_storage::dao::jobs::cancel(ex, &id).await?;
    }
    Ok(())
}

pub async fn cancel_issued(ex: &(impl Executor + ?Sized), corp: i64, issuer: i64) -> Result<(), infinity_storage::Error> {
    for row in dao::by_issuer(ex, corp, issuer).await? {
        dao::delete(ex, corp, row.character_id).await?;
        cancel(ex, &row).await?;
    }
    Ok(())
}

pub async fn for_character(ex: &(impl Executor + ?Sized), target: i64) -> Result<Option<dao::PendingKick>, infinity_service::call::CallError> {
    let (corp, _) = infinity_service::corporation::membership(ex, target).await?;
    Ok(dao::get(ex, corp, target).await?)
}

pub async fn due(ex: &(impl Executor + ?Sized), job: &Job) -> anyhow::Result<Option<dao::PendingKick>> {
    let (corp, target, stamp) = payload(job)?;
    Ok(dao::get(ex, corp, target).await?.filter(|row| row.requested_at == stamp))
}
