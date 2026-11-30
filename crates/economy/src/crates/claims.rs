//! Crate reward acknowledgement using the original transaction context.
//! Mirrors ClaimLoot; only an existing exact receipt is acknowledged, without item movement.
use infinity_storage::{transaction::TransactionContext, dao::items::crates};
use infinity_service::call::{db_err, Call, CallResult, value_int};
use marshal::Value;

pub async fn claim_loot(db: &impl TransactionContext<()>, character_id: i64, reward_item_id: i64, destination_id: i64, destination_flag: i32) -> CallResult {
    if character_id <= 0 { return Err(super::invalid_source()); }
    let acknowledged_at = infinity_core::time::filetime_now();
    db.transaction(|tx, _: &mut ()| Box::pin(async move {
        if crates::acknowledge(tx, reward_item_id, character_id, destination_id, destination_flag, acknowledged_at).await.map_err(db_err)? { Ok(Value::None) }
        else { Err(super::invalid_source()) }
    }), |value, _| async move { Ok(value) }).await
}
pub fn arguments(call: &Call<'_>) -> Option<(i64, i64, i32)> {
    let [item, destination, flag] = call.args else { return None };
    Some((value_int(Some(item))?, value_int(Some(destination))?, i32::try_from(value_int(Some(flag))?).ok()?))
}
