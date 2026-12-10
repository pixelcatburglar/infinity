//! Shared locked inventory policy for dynamic-item operations from
//! `dogma/dynamicItemSvc.py`. Uses custody ancestry, reservations, service life,
//! quantities and binding rows. Transactions and rolls belong to the RPC boundary;
//! deployed and fitted items are not supported.
use std::collections::BTreeMap;
use infinity_core::{consts::IX_STACK_SIZE, messages::dynamic_items as msg};
use infinity_service::{call::{db_err, notify_error, CallError}, items::load_items};
use infinity_storage::{dao::{self, items::{loading::{Item, ItemQuery}, parent_locks::{LockRequest, LockStrength}, quantities::{self, QuantityChange}}}, Executor};
use infinity_sde::Sde;
use marshal::Value;
use crate::db::outbox::Outbox;
use super::mutation::{self, Context};

pub(super) async fn lock_inputs(ex: &(impl Executor + ?Sized), sde: &Sde, context: &Context, expected: &[Item]) -> Result<Vec<Item>, CallError> {
    let mut requests = Vec::new();
    let mut lineages = BTreeMap::new();
    for input in expected {
        requests.push(LockRequest { item_id: input.item_id, strength: LockStrength::Update });
        let lineage = dao::items::deliveries::ancestry(ex, input.location_id).await.map_err(db_err)?;
        requests.extend(infinity_service::items::custody::parent_requests(sde, lineage.iter().map(|row| (row.item_id, row.type_id)), LockStrength::Update, LockStrength::Share)?);
        if lineage.iter().any(|row| row.item_id == input.location_id && infinity_service::items::custody::is_ordinary_container(sde, row.type_id)) {
            requests.push(LockRequest { item_id: input.location_id, strength: LockStrength::Update });
        }
        lineages.insert(input.location_id, lineage);
    }
    let locks = infinity_service::items::custody::lock_items(ex, sde, &requests, &[]).await?;
    for (&location, lineage) in &lineages {
        if &dao::items::deliveries::ancestry(ex, location).await.map_err(db_err)? != lineage { return Err(notify_error(msg::CHANGED)); }
    }
    let ids: Vec<_> = expected.iter().map(|item| item.item_id).collect();
    let mut current = load_items(ex, sde, ItemQuery::Ids(&ids)).await.map_err(db_err)?;
    current.sort_unstable_by_key(|item| item.item_id);
    if current.len() != expected.len() { return Err(notify_error(msg::CHANGED)); }
    for input in &current {
        let old = expected.iter().find(|old| old.item_id == input.item_id).ok_or_else(|| notify_error(msg::CHANGED))?;
        if !locks.row(input.item_id).is_some_and(|row| row.jump_clone_id.is_none() && row.matches_item_metadata(old)) { return Err(notify_error(msg::CHANGED)); }
        if input.owner_id != context.character || context.ship == Some(input.item_id) { return Err(notify_error(msg::INVALID_ITEMS)); }
        mutation::custody(ex, sde, context, input).await?;
    }
    let physical = ids.iter().map(|&id| dao::repairable_ship::ItemId::new(id).ok_or_else(|| notify_error(msg::INVALID_ITEMS))).collect::<Result<Vec<_>, _>>()?;
    if !dao::items::repairable_ship::online(ex, &physical).await.map_err(db_err)?.is_empty() { return Err(notify_error(msg::INACCESSIBLE)); }
    crate::services::repairable_ship::service_life::require_pristine(ex, &physical).await?;
    if !dao::items::reservations::reserved(ex, &ids).await.map_err(db_err)?.is_empty() || dao::industry::has_active_blueprint_job(ex, &ids).await.map_err(db_err)? { return Err(notify_error(msg::RESERVED)); }
    Ok(current)
}

pub(super) async fn consume(ex: &(impl Executor + ?Sized), sde: &Sde, outbox: &mut Outbox, inputs: &[Item], required: &BTreeMap<i64, i64>) -> Result<(), CallError> {
    let mut changes = BTreeMap::new();
    for (&id, &quantity) in required {
        let input = inputs.iter().find(|item| item.item_id == id).ok_or_else(|| notify_error(msg::INVALID_ITEMS))?;
        if quantity <= 0 || input.quantity < quantity { return Err(notify_error(msg::INVALID_ITEMS)); }
        changes.insert(id, QuantityChange::new(input, (input.quantity > quantity).then_some(input.quantity - quantity)));
    }
    if !quantities::apply(ex, &changes).await.map_err(db_err)? { return Err(notify_error(msg::CHANGED)); }
    for (&id, &quantity) in required {
        let input = inputs.iter().find(|item| item.item_id == id).ok_or_else(|| notify_error(msg::INVALID_ITEMS))?;
        if input.quantity == quantity { infinity_service::items::notify_item_removed(outbox, input.clone()); }
        else { infinity_service::items::notify_item_change(ex, sde, outbox, id, vec![(IX_STACK_SIZE, Value::Int(input.quantity))]).await?; }
    }
    Ok(())
}

pub(super) async fn bind(ex: &(impl Executor + ?Sized), outbox: &mut Outbox, result: i64, owner: Option<i64>) -> Result<(), CallError> {
    if let Some(owner) = owner {
        let bound = dao::items::soul_bound::bindings(ex, &[result]).await.map_err(db_err)?.contains_key(&result);
        dao::items::soul_bound::bind(ex, result, owner).await.map_err(db_err)?;
        if !bound { infinity_service::soul_bound::notify_changed(outbox, result, owner, true); }
    }
    Ok(())
}

pub(in crate::services) fn damaged<X: Send>(outbox: &mut Outbox<X>, owner: i64, ids: &[i64]) {
    if !ids.is_empty() { outbox.notify_pilot(owner, "OnDynamicItemDamagedChange", vec![Value::Dict(ids.iter().map(|&id| (Value::Int(id), Value::None)).collect())]); }
}
