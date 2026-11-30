//! Durable Alpha injector delivery adapter using the canonical social cooldown.
use infinity_social::skills::alpha_injections::{Payload, available_tx};
use infinity_storage::jobs::Job;
use infinity_service::call::CallError;
use crate::{db::{Db, outbox::{dispatch_world, Outbox}}, space::World};
use infinity_core::time::filetime_now;
use std::{future::Future, pin::Pin, sync::Arc};
pub(crate) fn handle(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let payload: Payload = serde_json::from_str(&job.payload)?;
        let now = filetime_now();
        let result = db.transaction(|tx, outbox: &mut Outbox| {
            let payload = payload.clone();
            Box::pin(async move {
                available_tx(tx, outbox, &payload, now).await
            })
        }, |value, outbox| std::future::ready(dispatch_world(value, outbox, &world))).await;
        result.map_err(|error| match error {
            CallError::Internal(error) => error,
            CallError::User { msg, .. } => anyhow::anyhow!("Alpha injector availability refused: {msg}"),
        })
    })
}
