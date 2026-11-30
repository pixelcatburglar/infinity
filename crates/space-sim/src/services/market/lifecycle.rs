//! Durable scheduler handoff to the canonical market expiry operation.
use crate::{db::Db, space::World};
use std::{future::Future, sync::Arc, pin::Pin};

pub(crate) fn expire_orders(db: Db, world: Arc<World>, _: infinity_storage::jobs::Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        infinity_economy::market::lifecycle::expire(&db, world.sde(), &*world).await.map_err(infinity_service::call::startup_call_error)
    })
}

#[cfg(all(test, feature = "tests-economy"))]
mod tests;
