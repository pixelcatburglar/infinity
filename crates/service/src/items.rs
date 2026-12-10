//! Inventory row enrichment, client quantity projections and item-change payloads.
//! Uses game.items and loaded SDE types; live custody and capacity remain runtime-owned.
use infinity_storage::{Executor, dao::items::loading::{self, Item, ItemQuery}};
use infinity_sde::Sde;
use infinity_core::consts::{BLUEPRINT_COPY_QUANTITY, CLIENT_MAX_SHORT_AMOUNT, SINGLETON_QUANTITY, TYPE_PLASTIC_WRAP, IX_QUANTITY, IX_STACK_SIZE};
use marshal::Value;
use crate::{call::{db_err, CallError}, outbox::Notifications};

pub mod custody;
pub mod repair;

/// Largest stack quantity the client displays correctly: its short amount
/// formats reject absolute amounts above the cap, so wire quantities project
/// it; stored quantities remain unchanged. Upper bound only: singleton and
/// plastic-wrap negative encodings are handled by `wire_quantity`.
pub fn cap_client_quantity(quantity: i64) -> i64 {
    quantity.min(CLIENT_MAX_SHORT_AMOUNT)
}

/// Inventory wire quantity preserves encoded plastic wrap volumes; other singleton
/// originals are -1 and blueprint copies are -2.
pub fn wire_quantity(type_id: i32, singleton: bool, quantity: i64) -> i64 {
    if !singleton {
        cap_client_quantity(quantity)
    } else if type_id == TYPE_PLASTIC_WRAP && quantity < 0 {
        quantity
    } else if quantity == BLUEPRINT_COPY_QUANTITY {
        BLUEPRINT_COPY_QUANTITY
    } else {
        SINGLETON_QUANTITY
    }
}

/// Encode one item for inventory rows and OnItemChange notifications.
pub fn item_row(item: &Item) -> Value {
    item_row_at(item, item.location_id, item.quantity)
}

/// Encode a borrowed item at its effective location and quantity without
/// copying its metadata or changing the inventory authority.
pub fn item_row_at(item: &Item, location: i64, quantity: i64) -> Value {
    let quantity = wire_quantity(item.type_id, item.singleton, quantity);
    crate::values::item_descriptor().row(&[
        Value::Int(item.item_id),
        Value::Int(item.type_id as i64),
        Value::Int(item.owner_id),
        Value::Int(location),
        Value::Int(item.flag_id as i64),
        Value::Int(quantity),
        Value::Int(item.group_id),
        Value::Int(item.category_id),
        item.custom_info.as_ref().map(Value::str).unwrap_or(Value::None),
    ])
}

pub fn enrich_item(sde: &Sde, row: loading::GameItem) -> Option<Item> {
    let data = sde.types.get(row.type_id)?;
    Some(Item {
        item_id: row.item_id, type_id: row.type_id, owner_id: row.owner_id,
        location_id: row.location_id, flag_id: row.flag_id, quantity: row.quantity,
        singleton: row.singleton, group_id: i64::from(data.group_id.unwrap_or(0)),
        category_id: i64::from(data.category_id.unwrap_or(0)), custom_info: row.custom_info,
        binding_owner: row.binding_owner,
    })
}

/// Load game rows in DAO order, retaining the former type inner join.
pub async fn load_items(ex: &(impl Executor + ?Sized), sde: &Sde, query: ItemQuery<'_>) -> Result<Vec<Item>, infinity_storage::Error> {
    Ok(loading::load_items(ex, query).await?.into_iter().filter_map(|row| enrich_item(sde, row)).collect())
}

/// `OnItemChange` change dict: quantity columns project to the client display
/// limit (invCache and inventorysvc rebuild the old row from the changed keys);
/// every other key, value type and the order are preserved.
pub fn item_change_dict(change: impl IntoIterator<Item = (i64, Value)>) -> Value {
    Value::Dict(change.into_iter().map(|(key, value)| {
        let value = match value {
            Value::Int(quantity) if key == IX_QUANTITY || key == IX_STACK_SIZE => {
                Value::Int(cap_client_quantity(quantity))
            }
            value => value,
        };
        (Value::Int(key), value)
    }).collect())
}

/// `OnItemChange(item, change, location)` for `item_id` as it is now in the database.
pub async fn notify_item_change(db: &(impl Executor + ?Sized), sde: &Sde, outbox: &mut (impl Notifications + ?Sized), item_id: i64, change: Vec<(i64, Value)>) -> Result<(), CallError> {
    if let Some(item) = load_items(db, sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next() {
        let change = item_change_dict(change);
        outbox.notify_client("OnItemChange", vec![item_row(&item), change, Value::None]);
    }
    Ok(())
}

/// `OnItemChange` for an already loaded row addressed to its selected pilot.
pub fn notify_owner_item_change(outbox: &mut (impl Notifications + ?Sized), item: &Item, owner: i64, change: impl IntoIterator<Item = (i64, Value)>) {
    outbox.notify_pilot(owner, "OnItemChange", vec![item_row(item), item_change_dict(change), Value::None]);
}

/// The standard junkyard removal payload shared by every removed-item target.
pub fn removed_payload(item: Item) -> (Value, Value) {
    (item_row_at(&item, infinity_core::consts::LOCATION_JUNKYARD, item.quantity),
        Value::Dict(vec![(Value::Int(infinity_core::consts::IX_LOCATION_ID), Value::Int(item.location_id))]))
}

/// Queue the standard junkyard notification for a removed item.
pub fn notify_item_removed(outbox: &mut (impl Notifications + ?Sized), item: Item) {
    let (row, change) = removed_payload(item);
    outbox.notify_client("OnItemChange", vec![row, change, Value::None]);
}

/// Queue the same removal notification addressed to the item owner.
pub fn notify_owner_item_removed(outbox: &mut (impl Notifications + ?Sized), item: Item, owner: i64) {
    let (row, change) = removed_payload(item);
    outbox.notify_pilot(owner, "OnItemChange", vec![row, change, Value::None]);
}

/// Queue a provided corporate row to members authorized to view its division.
pub async fn notify_corp_item_change(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), item: &Item, change: Vec<(i64, Value)>) -> Result<(), CallError> {
    let mut source = item.clone();
    if item.location_id == infinity_core::consts::LOCATION_JUNKYARD {
        source.location_id = change.iter().find_map(|(key, value)| (*key == infinity_core::consts::IX_LOCATION_ID).then(|| value.as_int()).flatten()).unwrap_or(item.location_id);
    }
    let viewers = crate::inventory::corp_item_viewers(ex, &source).await?;
    let change = item_change_dict(change);
    for character in viewers {
        outbox.notify_pilot(character, "OnItemChange", vec![item_row(item), change.clone(), Value::None]);
    }
    Ok(())
}

/// Queue deletion to corporate viewers using the item's captured pre-delete location.
pub async fn notify_corp_item_removed(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), item: &Item) -> Result<(), CallError> {
    let old = item.location_id;
    let gone = Item { location_id: infinity_core::consts::LOCATION_JUNKYARD, ..item.clone() };
    notify_corp_item_change(ex, outbox, &gone, vec![(infinity_core::consts::IX_LOCATION_ID, Value::Int(old))]).await
}

#[cfg(test)]
mod tests;
