//! Mission inventory planning over canonical item rows; custody and actor-aware deposits stay upper.
//! Uses game.items and shared SDE, preserving guarded quantities and original notice order.
use infinity_storage::{Executor, dao::items::parent_locks::{LockRequest, LockedItems}};
use infinity_service::{call::{db_err, CallError}, outbox::Notifications};
use infinity_core::{consts::{FLAG_HANGAR, FLAG_CARGO, IX_STACK_SIZE}, messages};
use infinity_sde::Sde;
use marshal::Value;
use std::{future::Future, sync::Arc};

pub trait Preparation: Send {
    fn is_excluded(&self) -> bool;
    fn candidate_request(&self) -> Option<LockRequest>;
}

/// Delegate to the existing inventory custody owner, never a second deposit implementation.
pub trait MissionInventory: Notifications {
    type Preparation: Preparation;
    fn capture(ex: &(impl Executor + ?Sized), sde: &Sde, owner: i64, station: i64, type_id: i32) -> impl Future<Output = Result<Self::Preparation, CallError>> + Send;
    fn deposit_prepared(&mut self, ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, preparation: &mut Self::Preparation, quantity: i64, locks: Option<&LockedItems<'_>>) -> impl Future<Output = Result<(), CallError>> + Send;
    fn deposit(&mut self, ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, owner: i64, station: i64, type_id: i32, quantity: i64) -> impl Future<Output = Result<(), CallError>> + Send;
}
/// Plan delivered goods before acquiring item locks.
pub(super) async fn plan_goods(db: &(impl infinity_storage::Executor + ?Sized), sde: &infinity_sde::Sde, me: i64, station: i64, ship: i64, (type_id, qty): (i32, i32)) -> Result<(Vec<infinity_storage::dao::items::loading::Item>, std::collections::BTreeMap<i64, infinity_storage::dao::items::quantities::QuantityChange>), CallError> {
    use infinity_storage::dao::items::loading::ItemQuery;
    let items = infinity_service::items::load_items(db, sde, ItemQuery::OwnerTypeTwoLocations(me, type_id, station, FLAG_HANGAR, ship, FLAG_CARGO)).await.map_err(db_err)?;
    let changes = plan_items(&items, qty)?;
    Ok((items, changes))
}

fn plan_items(items: &[infinity_storage::dao::items::loading::Item], qty: i32) -> Result<std::collections::BTreeMap<i64, infinity_storage::dao::items::quantities::QuantityChange>, CallError> {
    use infinity_storage::dao::items::quantities::QuantityChange;
    if qty <= 0 { return Err(infinity_service::call::notify_error(messages::MISSION_DELIVER_TO_STATION_HANGAR)); }
    let mut left = i64::from(qty);
    let mut changes = std::collections::BTreeMap::new();
    for item in items {
        if left <= 0 { break; }
        let available = infinity_service::item_volume::stack_size(item.singleton, item.quantity);
        let take = available.min(left).max(0);
        if take == 0 { continue; }
        left -= take;
        let remaining = if item.singleton || take == available { None } else { Some(item.quantity - take) };
        changes.insert(item.item_id, QuantityChange::new(item, remaining));
    }
    if left > 0 { return Err(infinity_service::call::notify_error(messages::MISSION_DELIVER_TO_STATION_HANGAR)); }
    Ok(changes)
}

/// Apply the guarded plan, retaining inventory notification order.
pub(super) async fn take_goods(db: &(impl infinity_storage::Executor + ?Sized), sde: &infinity_sde::Sde, outbox: &mut (impl infinity_service::outbox::Notifications + ?Sized), items: Vec<infinity_storage::dao::items::loading::Item>, changes: std::collections::BTreeMap<i64, infinity_storage::dao::items::quantities::QuantityChange>) -> Result<(), CallError> {
    if !infinity_storage::dao::items::quantities::apply(db, &changes).await.map_err(db_err)? {
        return Err(infinity_service::call::notify_error(messages::MISSION_DELIVER_TO_STATION_HANGAR));
    }
    for item in items {
        if let Some(change) = changes.get(&item.item_id) {
            if change.quantity.is_none() {
                infinity_service::items::notify_item_removed(outbox, item);
            } else {
                infinity_service::items::notify_item_change(db, sde, outbox, item.item_id, vec![(IX_STACK_SIZE, Value::Int(item.quantity))]).await?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
