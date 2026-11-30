//! Corporation skill-plan publication ordering and committed audiences.
//! The notice hub holds one asynchronous gate per corporation across the write
//! transaction and its post-commit dispatch, so a later write cannot overtake an
//! earlier commit's notices on any stream. The audience is the corporation and
//! member snapshot committed with the write; the notice hub only intersects it
//! with current sessions and never reads the database.
use std::sync::Arc;
use infinity_storage::{dao::characters::members, Executor}; use infinity_service::call::CallError;
use super::runtime::PlanOutbox;
use super::Error;

/// The corporation and its sorted, deduplicated member identifiers committed
/// with the write.
pub struct Audience { pub corporation: i64, pub members: Arc<[i64]> }
async fn audience(ex: &(impl Executor + ?Sized), corporation: i64) -> Result<Audience, infinity_storage::Error> {
    let mut ids = members::active_ids(ex, corporation).await?;
    ids.sort_unstable();
    ids.dedup();
    Ok(Audience { corporation, members: ids.into() })
}

/// A gateway notice the adapter binds to the committed corporation and member
/// snapshot.
pub type Notice<N> = dyn Fn(Audience) -> Result<N, CallError> + Send + Sync;
pub type RuntimeNotice<R> = Notice<<<<R as super::runtime::PlanRuntime>::Database as super::runtime::PlanDatabase>::Outbox as PlanOutbox>::Notice>;

/// Snapshot the committed corporation and member set once inside the write
/// transaction and queue the bound notice for post-commit dispatch. A rollback
/// queues nothing.
pub async fn publish<O: PlanOutbox>(ex: &(impl Executor + ?Sized), outbox: &mut O, corporation: i64, notice: &Notice<O::Notice>) -> Result<(), Error> {
    let audience = audience(ex, corporation).await.map_err(Error::from)?;
    outbox.notify_gateway(notice(audience).map_err(Error::from)?);
    Ok(())
}

