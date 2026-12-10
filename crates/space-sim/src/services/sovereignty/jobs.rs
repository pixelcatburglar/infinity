//! Durable Hub self-destruct and alliance-policy scheduler identities and guards.
//! Payloads bind the real item/claim or alliance revision and retained decision versions.
//! Cancellation deletes the same ID even if its lease was already claimed.

use std::{future::Future, pin::Pin, sync::Arc};
use serde::{Deserialize, Serialize};
use crate::{db::Db, scheduler, space::World};
use infinity_storage::jobs::Job;

/// Durable scheduler kind for Hub self-destruction.
pub(crate) const DESTRUCT_KIND: &str = "sovereignty.destruct";

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct DestructPayload {
    pub item: i64,
    pub system: i64,
    pub ownership_epoch: i64,
    pub system_revision: i64,
    pub due: i64,
}

pub fn registration() -> scheduler::Registration {
    scheduler::register(DESTRUCT_KIND, handle)
}

fn handle(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let payload: DestructPayload = serde_json::from_str(&job.payload)?;
        if job.kind != DESTRUCT_KIND || job.id != destruct_id(payload.item) || job.due_at != payload.due {
            return Err(anyhow::anyhow!("invalid Hub destruct job"));
        }
        let resources = super::Resources { db, sde: world.sde().clone(), world };
        super::lifecycle::finish_destruct(resources, payload).await.map_err(|error| anyhow::anyhow!("Hub destruct failed: {error:?}"))
    })
}
/// Stable per-item job identity; rescheduling invalidates the previous scheduler lease.
pub(crate) fn destruct_id(item: i64) -> String {
    format!("sovereignty:destruct:{item}")
}

/// One per-alliance deadline, coalescing independent capital and prime obligations.
pub(crate) const POLICY_KIND: &str = "sovereignty.policy";
#[derive(Serialize, Deserialize)]
struct PolicyPayload {
    alliance: i64, revision: i64, system: Option<i64>, epoch: Option<i64>,
    capital_version: Option<String>, prime_version: Option<String>,
}
pub(crate) fn policy_id(alliance: i64) -> String { format!("sovereignty:policy:{alliance}") }
pub fn policy_registration() -> scheduler::Registration { scheduler::register(POLICY_KIND, handle_policy) }
pub(crate) async fn schedule_policy(ex: &(impl infinity_storage::Executor + ?Sized), row: &infinity_storage::dao::sovereignty::policy::PolicyRow) -> Result<(), infinity_service::call::CallError> {
    use infinity_service::call::db_err;
    let id = policy_id(row.alliance_id);
    let due = [row.pending_effective_at, row.prime_valid_after].into_iter().flatten().min();
    if let Some(due_at) = due {
        let payload = serde_json::to_string(&PolicyPayload { alliance: row.alliance_id, revision: row.revision,
            system: row.pending_capital_system, epoch: row.pending_capital_epoch,
            capital_version: row.pending_content_version.clone(), prime_version: row.prime_content_version.clone() }).map_err(db_err)?;
        scheduler::schedule(ex, &Job { id, kind: POLICY_KIND.into(), due_at, payload }).await.map_err(db_err)?;
    } else { scheduler::cancel(ex, &id).await.map_err(db_err)?; }
    Ok(())
}
fn handle_policy(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let payload: PolicyPayload = serde_json::from_str(&job.payload)?;
        anyhow::ensure!(job.kind == POLICY_KIND && job.id == policy_id(payload.alliance), "invalid sovereignty policy job");
        let row = infinity_storage::dao::sovereignty::policy::read(&db, payload.alliance).await?;
        let Some(row) = row.filter(|row| row.revision == payload.revision) else { return Ok(()); };
        anyhow::ensure!(row.pending_capital_system == payload.system && row.pending_capital_epoch == payload.epoch
            && row.pending_content_version == payload.capital_version && row.prime_content_version == payload.prime_version
            && [row.pending_effective_at, row.prime_valid_after].into_iter().flatten().min() == Some(job.due_at),
            "invalid sovereignty policy job guards");
        let resources = super::Resources { db, sde: world.sde().clone(), world };
        super::policy::council::advance(&resources, payload.alliance).await.map_err(|error| anyhow::anyhow!("alliance policy deadline failed: {error:?}"))
    })
}
