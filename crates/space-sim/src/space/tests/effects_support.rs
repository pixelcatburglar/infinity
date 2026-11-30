//! Test-only completion fence for the actor's real FIFO effect worker.
use super::World;

pub(crate) async fn effect_fifo_barrier(world: &World, system: i64) -> anyhow::Result<()> {
    let (sent, received) = tokio::sync::oneshot::channel();
    let enqueued = world.with(system, move |actor| {
        if actor.effect_jobs.as_ref().is_none_or(|tx| tx.is_closed()) { return false; }
        actor.admit_effect_jobs();
        actor.effect_jobs.as_ref().is_some_and(|tx| tx.send(Box::pin(async move {
            let _ = sent.send(());
        })).is_ok())
    }).await.ok_or_else(|| anyhow::anyhow!("system actor stopped before effect fence"))?;
    anyhow::ensure!(enqueued, "effect worker closed before fence admission");
    received.await.map_err(|_| anyhow::anyhow!("effect fence cancelled before completion"))?;
    let alive = world.with(system, |actor| actor.effect_jobs.as_ref().is_some_and(|tx| !tx.is_closed()))
        .await.ok_or_else(|| anyhow::anyhow!("system actor stopped after effect fence"))?;
    anyhow::ensure!(alive, "effect worker closed after fence completion");
    Ok(())
}
