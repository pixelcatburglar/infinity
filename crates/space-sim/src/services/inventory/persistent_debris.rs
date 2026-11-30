//! Durable expiry for ordinary player-loss wrecks and salvage containers.
//! The scheduler carries the original absolute deadline; the item closure and
//! lifecycle row are checked under the existing economy and condition gates.
//! Legacy debris without this lifecycle is owned by its original producer.

use std::{future::Future, pin::Pin, sync::Arc};
use serde::Deserialize;
use crate::{db::{outbox::{dispatch_world, Outbox}, Db}, space::World}; use infinity_storage::jobs::Job; use infinity_service::call::{db_err, CallError};
use infinity_core::time::filetime_now;

pub(crate) const KIND: &str = "inventory.persistent_debris.expiry";

#[derive(Clone, Copy, Deserialize)]
struct Payload { root: i64, deadline: i64 }

pub(crate) fn job_id(root: i64) -> String { format!("{KIND}:{root}") }

pub(crate) fn job(root: i64, deadline: i64) -> Job {
    Job { id: job_id(root), kind: KIND.into(), due_at: deadline,
        payload: serde_json::json!({"root": root, "deadline": deadline}).to_string() }
}

pub(crate) fn handle(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let payload: Payload = serde_json::from_str(&job.payload)?;
        if payload.root <= 0 || job.kind != KIND || job.id != job_id(payload.root) { return Ok(()); }
        let _market = infinity_economy::market::lock().await;
        let Some(root) = infinity_storage::dao::items::loot_rights::root(&db, payload.root).await? else { return Ok(()) };
        let system = root.location_id;
        let _gate = if world.with(system, |_| ()).await.is_some() {
            Some(world.lock_condition_snapshot(system).await?)
        } else { None };
        let sde = world.sde().clone();
        let removed = db.transaction(
            |tx, outbox: &mut Outbox| {
                let sde = sde.clone();
                Box::pin(async move {
                    let Some(items) = crate::services::ship::loss::lock_loss_items(tx, &sde, payload.root, None, None, None, None, &[]).await? else { return Ok(false) };
                    let Some(meta) = infinity_storage::dao::items::persistent_debris::get_for_update(tx, payload.root).await.map_err(db_err)? else { return Ok(false) };
                    if meta.expires_at != payload.deadline || filetime_now() < meta.expires_at { return Ok(false); }
                    if !items.locks.row(payload.root).is_some_and(|row| row.location_id == system) { return Ok(false); }
                    crate::services::clones::carrier::destroy_carried_tx(tx, outbox, &sde, &items.carriers,
                        &items.locks, crate::services::clones::carrier::CarrierCloneLoss::HostLost, meta.expires_at).await?;
                    infinity_storage::dao::items::ship::delete_lost(tx, payload.root, &[]).await.map_err(db_err)?;
                    Ok(true)
                })
            },
            |removed, outbox| {
                let world = &world;
                async move { dispatch_world(removed, outbox, world) }
            },
        ).await.map_err(|error: CallError| anyhow::anyhow!("debris expiry failed: {error:?}"))?;
        if removed { world.remove_ball(system, payload.root).await; }
        Ok(())
    })
}

#[cfg(all(test, feature = "tests-inventory"))]
mod tests;
