//! Dividend transaction dispatch through the real World outbox.
//! Allocation, money and authority rules live in infinity-social; this adapter retains
//! the real post-commit publication boundary and no independent state.
use super::*;
use infinity_storage::dao::corporations::shares;
use infinity_core::messages::corporations as text;
use infinity_social::corps::dividends::payout_core;
pub(super) async fn payout(db: &Db, world: &World, actor: i64, bound: i64, amount: f64) -> Result<(), CallError> {
    if !amount.is_finite() || amount <= 0.0 { return Err(notify_error(text::INVALID_DIVIDEND)); }
    let _lock = infinity_economy::market::lock().await;
    let op = shares::operation_id(db).await.map_err(db_err)?;
    let now = filetime_now();
    db.transaction(|tx, outbox| Box::pin(payout_core(tx, outbox, op, actor, bound, amount, now)), |value, outbox| std::future::ready(dispatch_world(value, outbox, world))).await
}
