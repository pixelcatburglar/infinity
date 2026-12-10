//! Ordinary and selected native crate consumption behind captured inventory authority.
//! Mirrors the crate controllers using startup SDE definitions and guarded item quantities.
//! Rewards, special entitlements and request receipts commit together; unresolved rewards stay refused.
use infinity_core::{consts::{FLAG_CARGO, FLAG_HANGAR, IX_LOCATION_ID, IX_STACK_SIZE, LOCATION_JUNKYARD}, messages::crates as messages};
use infinity_service::{call::{db_err, notify_error, CallError, RequestKey}, identity::Identity, items::{load_items, notify_item_change, notify_item_removed, cap_client_quantity}, outbox::Notifications};
use infinity_storage::{Executor, dao::items::{loading::{Item, ItemQuery}, quantities::{self, QuantityChange}, transfers, crates as receipt}};
use infinity_sde::{Sde, crates::Choice};
use marshal::Value;
use std::{future::Future, sync::Arc};

/// Client crate controller's multi-open limit.
const MAX_OPEN: i32 = 30;
pub fn reward_quantity(per_open: i64, amount: i32) -> Option<i64> { per_open.checked_mul(i64::from(amount)) }

pub struct Quote {
    pub item: Item, pub rewards: Vec<Choice>, pub destination_location: i64, pub destination_flag: i32,
}
pub async fn quote(ex: &(impl Executor + ?Sized), sde: &Sde, identity: &Identity, source_id: i64, amount: i32, selected: Option<i32>) -> Result<Quote, CallError> {
    quote_for(ex, sde, identity, source_id, amount, selected, false).await
}

/// Destination inspection permits a complete docked choice catalogue without choosing.
pub async fn location_quote(ex: &(impl Executor + ?Sized), sde: &Sde, identity: &Identity, source_id: i64) -> Result<Quote, CallError> {
    quote_for(ex, sde, identity, source_id, 1, None, true).await
}

async fn quote_for(ex: &(impl Executor + ?Sized), sde: &Sde, identity: &Identity, source_id: i64, amount: i32, selected: Option<i32>, location_only: bool) -> Result<Quote, CallError> {
    if identity.char_id == 0 || !(1..=MAX_OPEN).contains(&amount) { return Err(super::invalid_source()); }
    let item = load_items(ex, sde, ItemQuery::Id(source_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(super::invalid_source)?;
    if item.singleton || item.quantity < i64::from(amount) { return Err(super::invalid_source()); }
    let definition = sde.crates.get(item.type_id).ok_or_else(super::invalid_source)?;
    let unavailable = |_| notify_error(messages::METADATA_UNAVAILABLE);
    let choices = definition.choices();
    let rewards = if selected.is_some() || choices.as_ref().is_ok_and(|choices| !choices.is_empty()) {
        let choices = choices.map_err(unavailable)?;
        if identity.station_id.is_none() || amount != 1 { return Err(super::invalid_source()); }
        match selected {
            Some(type_id) => vec![choices.into_iter().find(|choice| choice.type_id == type_id).ok_or_else(super::invalid_source)?],
            None if location_only && !choices.is_empty() => choices,
            None => return Err(notify_error(messages::OPENING_UNAVAILABLE)),
        }
    } else {
        definition.ordinary_rewards().map_err(unavailable)?
    };
    if let Some(_) = definition.special_rewards() {
        if identity.station_id.is_none() || item.owner_id != identity.char_id || selected.is_some() || amount != 1 {
            return Err(super::invalid_source());
        }
    } else if rewards.is_empty() { return Err(notify_error(messages::OPENING_UNAVAILABLE)); }
    let (destination_location, destination_flag) = match identity.station_id {
        Some(station) => (station, FLAG_HANGAR),
        None => (identity.ship_id.ok_or_else(super::invalid_source)?, FLAG_CARGO),
    };
    Ok(Quote { item, rewards, destination_location, destination_flag })
}

/// Exact request replay, independent of the continued existence of the source item.
pub async fn replay(ex: &(impl Executor + ?Sized), recipient: i64, request: Option<RequestKey>, source_id: i64, amount: i32, stack_response: bool, selected: Option<i32>) -> Result<Option<Value>, CallError> {
    let Some(request) = request else { return Ok(None); };
    let Some(opening) = receipt::lookup_opening(ex, recipient, request.session_id, request.call_id).await.map_err(db_err)? else { return Ok(None); };
    if opening.source_item_id != source_id || opening.amount != amount || opening.stack_response != stack_response || opening.selected != selected {
        return Err(super::invalid_source());
    }
    Ok(Some(reply(&opening)))
}

fn reply(opening: &receipt::Opening) -> Value {
    if opening.stack_response {
        Value::tuple([Value::Int(i64::from(opening.amount)), Value::Int(i64::from(opening.amount))])
    } else {
        Value::list(opening.rewards.iter().map(|&(id, type_id, quantity)| {
            let quantity = if opening.selected.is_some() { quantity } else { cap_client_quantity(quantity) };
            Value::tuple([Value::Int(id), Value::Int(i64::from(type_id)), Value::Int(quantity)])
        }))
    }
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
    source: &'a Item, rewards: &'a [Choice], destination: (i64, i32), recipient: i64, amount: i32, stack_response: bool, selected: Option<i32>, request: Option<RequestKey>,
) -> impl Future<Output = Result<(Value, R::Empty), CallError>> + Send + 'a {
    async move {
    // The stack RPC has no special-claim phase; never consume an entitlement
    // that this client path cannot subsequently claim.
    if stack_response && sde.crates.get(source.type_id).is_some_and(|definition| definition.special_rewards().is_some()) {
        return Err(notify_error(messages::OPENING_UNAVAILABLE));
    }
    let source_id = source.item_id;
    let (destination_location, destination_flag) = destination;
    let permit = access.lock(tx, sde, source, destination).await?;
    let current = load_items(tx, sde, ItemQuery::Id(source_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(super::invalid_source)?;
    if current.owner_id != source.owner_id || current.location_id != source.location_id || current.flag_id != source.flag_id
        || current.type_id != source.type_id || current.quantity != source.quantity || current.singleton != source.singleton {
        return Err(super::invalid_source());
    }
    let capacity_owner = access.authorize(tx, sde, &current, destination).await?;
    if !infinity_storage::dao::items::reservations::reserved(tx, &[source_id, source.location_id]).await.map_err(db_err)?.is_empty()
        || infinity_storage::dao::industry::has_active_blueprint_job(tx, &[source_id]).await.map_err(db_err)? { return Err(super::invalid_source()); }
    let audience = access.audience(tx, sde).await?;
    let binding_owner = infinity_storage::dao::items::soul_bound::bindings(tx, &[source_id]).await.map_err(db_err)?.get(&source_id).copied();
    if binding_owner.is_some_and(|owner| owner != recipient) { return Err(super::invalid_source()); }
    let mut quantities = Vec::with_capacity(rewards.len());
    for reward in rewards {
        quantities.push((reward.type_id, reward_quantity(reward.quantity, amount).ok_or_else(super::invalid_source)?));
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
    if let Some((fittings, bundle)) = sde.crates.get(source.type_id).and_then(|definition| definition.special_rewards()) {
        for (kind, id) in fittings.iter().copied().map(|id| ("fitting", id)).chain(bundle.map(|id| ("skill", id))) {
            if !receipt::authorize_special(tx, source_id, recipient, source.type_id, destination_location, kind, i64::from(id), i64::from(amount), now).await.map_err(db_err)? {
                return Err(super::invalid_source());
            }
        }
    }
    let mut rows = Vec::with_capacity(quantities.len());
    for ((type_id, quantity), reward) in quantities.into_iter().zip(rewards) {
        let id = transfers::insert(tx, type_id, recipient, destination_location, destination_flag, quantity).await.map_err(db_err)?;
        if let Some(owner) = binding_owner.or(reward.soulbound.then_some(recipient)) {
            infinity_storage::dao::items::soul_bound::bind(tx, id, owner).await.map_err(db_err)?;
            infinity_service::soul_bound::notify_changed(outbox, id, owner, true);
        }
        receipt::insert(tx, receipt::RewardReceipt { item_id: id, character_id: recipient, crate_type_id: source.type_id, destination_location, destination_flag, opened_at: now }).await.map_err(db_err)?;
        notify_item_change(tx, sde, outbox, id, vec![(IX_LOCATION_ID, Value::Int(destination_location)), (infinity_core::consts::IX_FLAG, Value::Int(i64::from(destination_flag))), (IX_STACK_SIZE, Value::Int(quantity))]).await?;
        rows.push((id, type_id, quantity));
    }
    let empty = access.empty(tx, &permit, source).await?;
    let opening = receipt::Opening { source_item_id: source_id, amount, stack_response, selected, rewards: rows };
    if let Some(request) = request {
        receipt::store_opening(tx, recipient, request.session_id, request.call_id, &opening).await.map_err(db_err)?;
    }
    Ok((reply(&opening), empty))
    }
}

#[cfg(test)] mod tests;
