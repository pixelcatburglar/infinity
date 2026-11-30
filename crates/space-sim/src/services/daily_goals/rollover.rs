//! Bounded online daily-goal rollover using the shared durable scheduler.
//! Client daily periods use UTC boundaries from game daily-goal persistence.
//! Offline characters are not assigned missed periods; login handles their current period.
use std::{future::Future, pin::Pin, sync::Arc};
use infinity_storage::jobs::Job;
use infinity_social::daily_goals::rollover::{self as business, cursor};
use crate::{db::Db, lua, scheduler, space::World};
use infinity_core::time::filetime_now;
use super::{assignment, Resources};


pub async fn seed(db: &Db) -> Result<(), infinity_storage::Error> {
    business::seed(db).await?;
    scheduler::wake();
    Ok(())
}

pub fn run(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    run_batch(db, world, job, infinity_config::game().daily_goals.rollover_batch_size)
}

fn run_batch(db: Db, world: Arc<World>, job: Job, batch: usize) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let bounds = business::begin(&db, &job).await?;
        let cursor = cursor(&job.payload, bounds.day_start)?;
        let mut ids = world.online_pilots();
        let more = business::select(&mut ids, &cursor, batch);
        if lua::enabled() {
            let resources = Resources::from_world(&world).map_err(|error| anyhow::anyhow!("daily rollover resources: {error:?}"))?;
            for &character in ids.iter().take(batch) {
                let Some(session) = world.online_session(character) else { continue };
                let Some(user) = session.user_id.filter(|id| *id > 0) else { continue };
                assignment::ensure_at(&resources, user, character, filetime_now(), true).await
                    .map_err(|error| anyhow::anyhow!("daily rollover character {character}: {error:?}"))?;
            }
        }
        let now = filetime_now();
        let next = business::continuation(&db, &bounds, more, lua::enabled, &ids, batch, now).await?;
        scheduler::schedule(&db, &next).await?;
        scheduler::wake();
        Ok(())
    })
}

#[cfg(all(test, feature = "tests-content"))] mod tests;
