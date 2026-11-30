//! Vote creation runtime bridge: retained Lua policy, real transaction and scheduler wake.
//! Proposal validation, admission and persistence live in infinity-social.
use super::*;
use infinity_social::corps::vote_request::{create_inner, Request};

pub(super) async fn create(db: &Db, world: &World, sde: &Arc<Sde>, actor: i64, request: Arc<Request>) -> Result<i64, CallError> {
    let policy = crate::services::alliances::policy::prepare()?;
    let share_percent = crate::services::alliances::policy::rules(&policy)?.ceo_share_percent;
    let _guard = infinity_economy::market::lock().await;
    db.transaction(|tx, outbox: &mut Outbox| {
        let request = Arc::clone(&request);
        let sde = Arc::clone(sde);
        Box::pin(async move { create_inner(tx, &sde, outbox, actor, &request, share_percent).await })
    }, |value, outbox| std::future::ready({
        let result = dispatch_world(value, outbox, world);
        crate::scheduler::wake();
        result
    })).await
}
