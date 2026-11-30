//! Crate consumption and receipt writes behind real captured inventory authority.
//! Uses direct-list SDE definitions and guarded item quantities; custom rewards remain unavailable.
use infinity_core::{consts::{FLAG_CARGO, FLAG_HANGAR, IX_LOCATION_ID, IX_STACK_SIZE, LOCATION_JUNKYARD}, messages::crates as messages};
use infinity_service::{call::{db_err, notify_error, CallError}, identity::Identity, items::{load_items, notify_item_change, notify_item_removed, cap_client_quantity}, outbox::Notifications};
use infinity_storage::{Executor, dao::items::{loading::{Item, ItemQuery}, quantities::{self, QuantityChange}, transfers, crates as receipt}};
use infinity_sde::Sde;
use marshal::Value;
use std::{future::Future, sync::Arc};

/// Client crate controller's multi-open limit.
const MAX_OPEN: i32 = 30;
pub fn reward_quantity(per_open: i64, amount: i32) -> Option<i64> { per_open.checked_mul(i64::from(amount)) }

pub struct Quote {
    pub item: Item, pub rewards: Vec<(i32, i64)>, pub destination_location: i64, pub destination_flag: i32,
}
pub async fn quote(ex: &(impl Executor + ?Sized), sde: &Sde, identity: &Identity, source_id: i64, amount: i32) -> Result<Quote, CallError> {
    if identity.char_id == 0 || !(1..=MAX_OPEN).contains(&amount) { return Err(super::invalid_source()); }
    let item = load_items(ex, sde, ItemQuery::Id(source_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(super::invalid_source)?;
    if item.singleton || item.quantity < i64::from(amount) { return Err(super::invalid_source()); }
    let definition = sde.crates.get(item.type_id).ok_or_else(super::invalid_source)?;
    let rewards = definition.preview(false, None).map_err(|_| notify_error(messages::METADATA_UNAVAILABLE))?;
    if rewards.is_empty() { return Err(notify_error(messages::OPENING_UNAVAILABLE)); }
    let (destination_location, destination_flag) = match identity.station_id {
        Some(station) => (station, FLAG_HANGAR),
        None => (identity.ship_id.ok_or_else(super::invalid_source)?, FLAG_CARGO),
    };
    Ok(Quote { item, rewards, destination_location, destination_flag })
}

pub trait OpeningAccess<O>: Sync {
    type Permit<'tx>: Send + Sync + 'tx;
    type Audience: Send + Sync;
    type Empty: Send;
    fn lock<'tx, X: Executor + ?Sized>(&self, tx: &'tx X, sde: &Sde, source: &Item, destination: (i64, i32)) -> impl Future<Output = Result<Self::Permit<'tx>, CallError>> + Send;
    fn authorize<X: Executor + ?Sized>(&self, tx: &X, sde: &Sde, current: &Item, destination: (i64, i32)) -> impl Future<Output = Result<i64, CallError>> + Send;
    fn audience<X: Executor + ?Sized>(&self, tx: &X, sde: &Sde) -> impl Future<Output = Result<Self::Audience, CallError>> + Send;
    fn capacity<'tx, X: Executor + ?Sized>(&self, tx: &'tx X, sde: &Arc<Sde>, source: &Item, destination: (i64, i32), capacity_owner: i64, quantities: &[(i32, i64)], amount: i32) -> impl Future<Output = Result<Option<infinity_storage::dao::items::parent_locks::LockedItems<'tx>>, CallError>> + Send;
    fn source_changed(&self, outbox: &mut O, audience: &Self::Audience, source: &Item, changed: &Item, recipient: i64);
    fn empty<'tx, X: Executor + ?Sized>(&self, tx: &X, permit: &Self::Permit<'tx>, source: &Item) -> impl Future<Output = Result<Self::Empty, CallError>> + Send;
}

pub fn open_in<'a, O: Notifications, R: OpeningAccess<O>>(
    tx: &'a (impl Executor + ?Sized), outbox: &'a mut O, sde: &'a Arc<Sde>, access: &'a R,
    source: &'a Item, rewards: &'a [(i32, i64)], destination: (i64, i32), recipient: i64, amount: i32, stack_response: bool,
) -> impl Future<Output = Result<(Value, R::Empty), CallError>> + Send + 'a {
    async move {
    let source_id = source.item_id;
    let (destination_location, destination_flag) = destination;
    let permit = access.lock(tx, sde, source, destination).await?;
    let current = load_items(tx, sde, ItemQuery::Id(source_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(super::invalid_source)?;
    if current.owner_id != source.owner_id || current.location_id != source.location_id || current.flag_id != source.flag_id
        || current.type_id != source.type_id || current.quantity != source.quantity || current.singleton != source.singleton {
        return Err(super::invalid_source());
    }
    let capacity_owner = access.authorize(tx, sde, &current, destination).await?;
    if !infinity_storage::dao::trades::reserved(tx, &[source_id, source.location_id]).await.map_err(db_err)?.is_empty()
        || infinity_storage::dao::industry::has_active_blueprint_job(tx, &[source_id]).await.map_err(db_err)? { return Err(super::invalid_source()); }
    let audience = access.audience(tx, sde).await?;
    let mut quantities = Vec::with_capacity(rewards.len());
    for &(type_id, per_open) in rewards {
        quantities.push((type_id, reward_quantity(per_open, amount).ok_or_else(super::invalid_source)?));
    }
    let _capacity_locks = access.capacity(tx, sde, source, destination, capacity_owner, &quantities, amount).await?;
    let remaining = source.quantity.checked_sub(i64::from(amount)).ok_or_else(super::invalid_source)?;
    let mut changes = std::collections::BTreeMap::new();
    changes.insert(source_id, QuantityChange::new(source, (remaining > 0).then_some(remaining)));
    if !quantities::apply(tx, &changes).await.map_err(db_err)? { return Err(super::invalid_source()); }
    let new_source = if remaining == 0 { Item { location_id: LOCATION_JUNKYARD, ..source.clone() } } else { Item { quantity: remaining, ..source.clone() } };
    access.source_changed(outbox, &audience, source, &new_source, recipient);
    if remaining == 0 { notify_item_removed(outbox, source.clone()); }
    else { notify_item_change(tx, sde, outbox, source_id, vec![(IX_STACK_SIZE, Value::Int(source.quantity))]).await?; }
    let now = infinity_core::time::filetime_now();
    let mut rows = Vec::with_capacity(quantities.len());
    for (type_id, quantity) in quantities {
        let id = transfers::insert(tx, type_id, recipient, destination_location, destination_flag, quantity).await.map_err(db_err)?;
        receipt::insert(tx, receipt::RewardReceipt { item_id: id, character_id: recipient, crate_type_id: source.type_id, destination_location, destination_flag, opened_at: now }).await.map_err(db_err)?;
        notify_item_change(tx, sde, outbox, id, vec![(IX_LOCATION_ID, Value::Int(destination_location)), (infinity_core::consts::IX_FLAG, Value::Int(i64::from(destination_flag))), (IX_STACK_SIZE, Value::Int(quantity))]).await?;
        rows.push(Value::tuple([Value::Int(id), Value::Int(i64::from(type_id)), Value::Int(cap_client_quantity(quantity))]));
    }
    let empty = access.empty(tx, &permit, source).await?;
    let reply = if stack_response { Value::tuple([Value::Int(i64::from(amount)), Value::Int(i64::from(amount))]) } else { Value::list(rows) };
    Ok((reply, empty))
    }
}

#[cfg(test)] mod tests;
