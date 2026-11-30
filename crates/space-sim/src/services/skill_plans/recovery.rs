//! Recovery of viewer milestone snapshots after skill restoration and at startup.
//! Snapshots are derived from game skill tables; recovery never replays old levels.
//! It does not create completion notifications.
use std::{future::Future, pin::Pin, sync::Arc};
use crate::{db::Db, space::World}; use infinity_storage::jobs::Job; use infinity_service::call::CallError;
pub(crate) fn handle(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let character_id: i64 = serde_json::from_str(&job.payload)?;
        let result = async {
            crate::services::skills::expert_systems::advance_expired(&db, &world, world.sde(), character_id, infinity_core::time::filetime_now(), |notification| notification.dispatch(&world, None)).await?;
            infinity_social::skill_plans::recovery::character(&db, world.sde(), character_id).await
        }.await;
        result.map_err(|error| match error { CallError::Internal(error) => error, CallError::User { msg, .. } => anyhow::anyhow!("skill plan recovery refused: {msg}") })
    })
}
#[cfg(all(test, feature = "tests-skills"))] mod tests;
