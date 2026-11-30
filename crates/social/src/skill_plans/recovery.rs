//! Recovery of derived milestone snapshots and durable startup job seeding.
//! Uses game skill-plan progress; scheduling and wake-up use the real upper owner.
//! Recovery does not replay old levels or create completion notices.
use std::sync::Arc;
use infinity_sde::Sde;
use infinity_service::call::{db_err, CallError};
use super::runtime::PlanDatabase;

/// Durable one-shot reconciliation after startup skill recovery.
pub const KIND: &str = "skill_plans.recover";
pub async fn character<C: PlanDatabase>(db: &C, sde: &Arc<Sde>, character: i64) -> Result<(), CallError> {
    db.transaction(|tx, _: &mut C::Outbox| {
        let sde = Arc::clone(sde);
        Box::pin(async move {
            super::progress::reconcile_tx(tx, &sde, character, None).await
        })
    }, |(), _| std::future::ready(Ok(()))).await
}
pub async fn seed<C: PlanDatabase>(db: &C) -> Result<(), CallError> {
    let mut after = 0;
    let now = infinity_core::time::filetime_now();
    loop {
        let page = infinity_storage::dao::skills::plan_progress::characters_after(db, after).await.map_err(db_err)?;
        if page.is_empty() { break; }
        for character in page {
            let job = infinity_storage::jobs::Job { id: format!("{KIND}:{character}"), kind: KIND.into(), due_at: now, payload: character.to_string() };
            infinity_storage::dao::jobs::seed(db, &job, now).await.map_err(db_err)?;
            after = character;
        }
    }
    C::wake_recovery();
    Ok(())
}
