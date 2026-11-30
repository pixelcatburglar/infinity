//! Event and durable-job entry points for corporation kick intents.
//! There is no polling loop; the scheduler and completed lifecycle events call the same check.
use super::exit;
use infinity_storage::jobs::Job;
use crate::space::World;
use infinity_service::call::CallError;
use infinity_social::corps::pending_kicks as business;
use std::{future::Future, pin::Pin, sync::Arc};
use anyhow::Result;


pub(crate) async fn trigger(db: &crate::db::Db, world: &World, target: i64) -> Result<(), CallError> {
    let Some(row) = business::for_character(db, target).await? else { return Ok(()) };
    exit::execute(db, world.sde(), world, row.corporation_id, target, row.issuer_id, Some(row.requested_at)).await.map(|_| ())
}

pub(crate) fn handle(db: crate::db::Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = Result<()>> + Send>> {
    Box::pin(async move {
        let Some(row) = business::due(&db, &job).await? else { return Ok(()) };
        exit::execute(&db, world.sde(), &world, row.corporation_id, row.character_id, row.issuer_id, Some(row.requested_at)).await.map_err(|error| anyhow::anyhow!(format_call_error(error)))?;
        Ok(())
    })
}
fn format_call_error(error: CallError) -> String { match error { CallError::Internal(error) => error.to_string(), CallError::User { msg, .. } => msg } }
