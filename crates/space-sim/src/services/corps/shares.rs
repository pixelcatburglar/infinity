//! Corporation share transaction dispatch through the real World outbox.
//! The ledger and authority rules live in infinity-social; this adapter keeps publication
//! on the server transaction runner, after commit. No independent state is maintained.
use super::*;
use infinity_storage::dao::corporations::shares as dao;
use infinity_social::corps::shares::transfer_core;
pub(super) async fn transfer(db: &Db, world: &World, actor: i64, bound: i64, issuer: i64, to: i64, quantity: i64, company: bool) -> Result<(), CallError> {
    let _lock = infinity_economy::market::lock().await;
    let op = dao::operation_id(db).await.map_err(db_err)?;
    let now = filetime_now();
    db.transaction(|tx, outbox| Box::pin(transfer_core(tx, outbox, op, actor, bound, issuer, to, quantity, company, now)), |value, outbox| std::future::ready(dispatch_world(value, outbox, world))).await
}
