//! Durable skill job and real actor-refresh adapter for characterskills/util.py.
//! Social owns skill/augmentation advancement and game.jobs deadlines; this
//! adapter settles existing World hull custody and dispatches the real Outbox.
//! No second scheduler, retry policy or timeline model is maintained here.
use infinity_social::skills::completion::*;
use infinity_storage::{Executor, jobs::Job};
use infinity_service::call::{db_err, CallError};
use crate::{db::{Db, outbox::Outbox}, space::World, scheduler, services::effects::online::{self, OnlineChanged}};
use infinity_core::time::filetime_now;
use std::{future::Future, pin::Pin, sync::Arc};

pub async fn seed(db: &Db) -> Result<(), CallError> {
    infinity_social::skills::completion::seed::<_, Outbox>(db, scheduler::wake).await
}
/// The shared cold-reconcile boundary: lock character, then captured hulls,
/// and settle the existing actor batch before changing fitted inputs.
pub(super) async fn settle_fitting_tx(
    tx: &(impl Executor + ?Sized), outbox: &mut Outbox<OnlineChanged>, owner: i64,
    settlement: &crate::services::combat::loaded::Settlement,
) -> Result<(), CallError> {
    infinity_storage::dao::characters::selection::lock_character(tx, owner).await.map_err(db_err)?;
    settlement.lock_roots_in(tx).await?;
    settlement.settle_in(tx, outbox).await
}

fn job_error(error: CallError) -> anyhow::Error {
    match error { CallError::Internal(error) => error,
        CallError::User { msg, .. } => anyhow::anyhow!("skill completion refused: {msg}") }
}

pub(crate) fn handle(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let char_id: i64 = serde_json::from_str(&job.payload)?;
        let now = filetime_now();
        let fences = online::capture_online_fences(&world, &[char_id]).await;
        let armed = crate::services::combat::loaded::LoadedHolds::arm_online(&world, &fences).await.map_err(job_error)?;
        let _market = infinity_economy::market::lock().await;
        let _ships = world.lock_ships(&fences.ships().iter().map(|&(_, ship)| ship).collect::<Vec<_>>()).await;
        let mut holds = crate::services::combat::loaded::LoadedHolds::lock_online(&world, armed).await.map_err(job_error)?;
        let settlement = holds.settlement();
        holds.may_execute();
        let result = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
            let sde = world.sde().clone();
            let fences = fences.clone();
            let settlement = settlement.clone();
            Box::pin(async move {
                settle_fitting_tx(tx, outbox, char_id, &settlement).await?;
                let progress = advance_tx(tx, outbox, &sde, char_id, now).await?;
                finish_tx(tx, outbox, &sde, &fences, char_id, now, &progress, &[]).await
            })
        }, |value, outbox| {
            let world = &world;
            std::future::ready({ let result = online::dispatch_changed_world(value, outbox, world); scheduler::wake(); result })
        }).await;
        let result = holds.finish(&db, &world, result, &[]).await;
        result.map_err(job_error)
    })
}
#[cfg(all(test, feature = "tests-skills"))] mod tests;
