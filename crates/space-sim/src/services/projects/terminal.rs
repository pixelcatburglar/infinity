//! Corporation project closure, deletion and durable economic finalization.
//! Mirrors goal Close/Delete and completion/expiry notices. Eligible committed
//! sources are caught up through the sole progress driver before closure.
//! Earned liabilities survive all terminal transitions and finalizer retries.
use std::{sync::Arc, future::Future, pin::Pin};
use infinity_storage::{Executor, dao::projects::{self, ProjectRow}, jobs::Job};
use infinity_service::identity::Identity;
use crate::{db::{outbox::{self, Outbox}, Db}, scheduler, space::World};
use super::{Error, Resources, model, notices, queries, rewards, progress::batch::Batch};

/// Server-owned durable identities, one job of each kind per project.
pub(crate) const FINALIZE: &str = "corporation-projects.finalize";
pub(crate) const EXPIRY_KIND: &str = "corporation-projects.expire";
pub(super) async fn on_completed_in<E: Send>(
    tx: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, project: &ProjectRow, at: i64,
) -> Result<(), Error> {
    scheduler::schedule(tx, &Job {
        id: format!("{FINALIZE}:{}", project.id), kind: FINALIZE.into(), due_at: at,
        payload: serde_json::json!({"project": project.id}).to_string(),
    }).await?;
    notices::completed(tx, outbox, project).await
}

#[derive(Clone, Copy)]
enum Operation { Close(i64), Delete(i64), Automatic }

pub(crate) async fn close(resources: &Resources, identity: &Identity, id: &str, namespace: &str, at: i64) -> Result<(), Error> {
    let row = if namespace == super::freelance::NAMESPACE { super::freelance::queries::authorized(resources, identity, id).await?.0 } else { queries::authorized(resources, identity, id).await? };
    if row.namespace != namespace { return Err(Error::NotFound); }
    run(resources, id, at, Operation::Close(identity.char_id)).await
}
pub(crate) async fn delete(resources: &Resources, identity: &Identity, id: &str, at: i64) -> Result<(), Error> {
    queries::authorized(resources, identity, id).await?;
    run(resources, id, at, Operation::Delete(identity.char_id)).await
}
/// The real scheduler cutoff body is also callable with an authored deadline.
pub(crate) async fn advance(resources: &Resources, id: &str, at: i64) -> Result<(), Error> {
    run(resources, id, at, Operation::Automatic).await
}
async fn run(resources: &Resources, id: &str, at: i64, operation: Operation) -> Result<(), Error> {
    loop {
        let Some(expected) = projects::instances::get(&resources.db, id).await? else {
            return if matches!(operation, Operation::Automatic) { Ok(()) } else { Err(Error::NotFound) };
        };
        if expected.status == "deleted" { return if matches!(operation, Operation::Automatic) { Ok(()) } else { Err(Error::NotFound) }; }
        resources.policies.resolve(&expected.namespace, &expected.version)?;
        let batch = match Batch::prepare_with_extra(resources, expected.corporation_id, &[id.to_owned()]).await {
            Ok(batch) => Arc::new(batch), Err(Error::Conflict) => continue, Err(error) => return Err(error),
        };
        #[cfg(all(test, feature = "tests-social"))]
        super::tests::after_terminal_prepare(id).await;
        let id = id.to_owned();
        let _market = infinity_economy::market::lock().await;
        let result = resources.db.transaction::<_, _, Error, Outbox, _, _, _>(|tx, outbox| {
            let batch = Arc::clone(&batch);
            let id = id.clone();
            let expected = expected.clone();
            let resources = resources.clone();
            Box::pin(async move {
                let characters = match operation { Operation::Close(actor) | Operation::Delete(actor) => vec![actor], Operation::Automatic => Vec::new() };
                batch.prelock(tx, std::slice::from_ref(&id), &characters).await?;
                let before = projects::instances::get(tx, &id).await?.ok_or(Error::NotFound)?;
                if before != expected { return Err(Error::Conflict); }
                if let Operation::Close(actor) | Operation::Delete(actor) = operation { model::manager(tx, actor, before.corporation_id).await?; }
                if before.namespace == super::freelance::NAMESPACE && matches!(operation, Operation::Close(_)) && before.status != "active" { return Err(Error::Invalid); }
                batch.apply(tx, outbox, &resources).await?;
                let current = projects::instances::get(tx, &id).await?.ok_or(Error::NotFound)?;
                if let Operation::Delete(_) = operation {
                    if current.progress != 0 { return Err(Error::Forbidden); }
                    rewards::refund_in(tx, outbox, &id).await?;
                    if !projects::instances::delete_zero(tx, &id, current.revision, at).await? { return Err(Error::Conflict); }
                    notices::deleted(tx, outbox, &current).await?;
                    scheduler::cancel(tx, &format!("{EXPIRY_KIND}:{id}")).await?;
                    scheduler::cancel(tx, &format!("{FINALIZE}:{id}")).await?;
                    return Ok(());
                }
                if current.status == "active" {
                    let status = if current.progress == current.target { Some("completed") }
                        else if matches!(operation, Operation::Close(_)) { Some("closed") }
                        else if current.deadline.is_some_and(|deadline| at >= deadline) { Some("expired") } else { None };
                    let Some(status) = status else { return Ok(()); };
                    if !projects::instances::finish(tx, &id, current.revision, status, at).await? { return Err(Error::Conflict); }
                    match status {
                        "closed" => if let Operation::Close(actor) = operation { notices::closed(tx, outbox, &current, actor).await?; },
                        "expired" => notices::expired(tx, outbox, &current).await?,
                        _ => {},
                    }
                }
                rewards::refund_in(tx, outbox, &id).await?;
                scheduler::cancel(tx, &format!("{EXPIRY_KIND}:{id}")).await?;
                scheduler::cancel(tx, &format!("{FINALIZE}:{id}")).await?;
                Ok(())
            })
        }, |value, outbox| {
            if let Err(error) = outbox::dispatch_world((), outbox, &resources.world) { tracing::warn!(?error, "committed project terminal publication failed"); }
            scheduler::wake();
            std::future::ready(Ok(value))
        }).await;
        // Stale plans roll back and release every guard before policy preparation.
        // Database deadlock/serialization retries remain solely the runner's budget.
        match result { Err(Error::Conflict) => continue, other => return other }
    }
}
pub(crate) fn handle_expiry(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    handle(db, world, job, EXPIRY_KIND)
}
pub(crate) fn handle_finalize(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    handle(db, world, job, FINALIZE)
}
fn handle(db: Db, world: Arc<World>, job: Job, kind: &'static str) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let value: serde_json::Value = serde_json::from_str(&job.payload)?;
        let id = value.get("project").and_then(serde_json::Value::as_str).ok_or_else(|| anyhow::anyhow!("missing project job identity"))?;
        if job.kind != kind || job.id != format!("{kind}:{id}") { anyhow::bail!("invalid project job identity"); }
        model::uuid(id).map_err(|error| anyhow::anyhow!("invalid project job UUID: {error:?}"))?;
        let resources = Resources { db, world: world.clone(), sde: world.sde().clone(), policies: crate::lua::retained_policies().map_err(|error| anyhow::anyhow!("project policy unavailable: {error:?}"))?, config: infinity_config::game().projects.clone(), request_policy: None };
        if kind == EXPIRY_KIND && projects::instances::get(&resources.db, id).await?.is_some_and(|row| row.deadline != Some(job.due_at)) { return Ok(()); }
        advance(&resources, id, infinity_core::time::filetime_now()).await.map_err(|error| anyhow::anyhow!("project terminal job: {error:?}"))
    })
}
