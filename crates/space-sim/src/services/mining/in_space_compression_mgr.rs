//! In-space compression for `itemcompression/client/itemCompression.py` and
//! `itemcompression/client/inSpaceCompression.py`. The one-to-one preview in
//! `itemcompression/client/ui/compression_window.py:150-157` uses the native SDE
//! mapping; inventory is persisted in game.items. Explicit compression uses fresh
//! inventory access checks, preserving shared-bay stack ownership. Wire stack
//! quantities project to the client display limit; stored amounts stay exact.
//! Live own or fleet ship compressors support explicit compression. Automatic
//! preferences live only in the system actor and are cleared on departure.
//! Compression preserves source bindings and never merges them into ordinary output stacks.
use std::collections::BTreeMap;
use infinity_core::{consts::{CATEGORY_SHIP, FLAG_CARGO, FLAG_FLEET_HANGAR, FLAG_GENERAL_MINING_HOLD, FLAG_SPECIAL_ASTEROID_HOLD, FLAG_SPECIALIZED_ICE_HOLD, FLAG_SPECIALIZED_GAS_HOLD, IX_LOCATION_ID, IX_STACK_SIZE, LOCATION_JUNKYARD}, messages::mining as msg};
use {crate::{client::Client, db::outbox::{dispatch_client, Outbox}, services::{fleets, inventory}, space::dist}, infinity_storage::{dao::{self, items::{loading::{Item, ItemQuery}, quantities::{self, QuantityChange}, transfers}}, Executor}};  use infinity_service::call::{db_err, notify_error, Call, CallError, CallResult}; use infinity_service::items::load_items;
use infinity_sde::Sde;
use marshal::Value;
use std::sync::Arc;
mod automatic;

#[derive(Clone)]
struct Context { character: i64, ship: i64, system: i64 }

#[derive(Clone, Copy, PartialEq, Eq)]
struct SourceGuard { item_id: i64, type_id: i32, owner_id: i64, location_id: i64, flag_id: i32, quantity: i64, singleton: bool }

impl From<&Item> for SourceGuard {
    fn from(item: &Item) -> Self {
        Self { item_id: item.item_id, type_id: item.type_id, owner_id: item.owner_id, location_id: item.location_id, flag_id: item.flag_id, quantity: item.quantity, singleton: item.singleton }
    }
}

fn arguments(call: &Call<'_>) -> Result<(i64, i64), CallError> {
    if !matches!(call.kwargs, Value::None) && !matches!(call.kwargs, Value::Dict(v) if v.is_empty()) {
        return Err(notify_error(msg::COMPRESSION_ARGUMENT));
    }
    match call.args {
        [Value::Int(source), Value::Int(facility)] if *source > 0 && *facility > 0 => Ok((*source, *facility)),
        _ => Err(notify_error(msg::COMPRESSION_ARGUMENT)),
    }
}

fn auto_arguments(call: &Call<'_>) -> Result<(i64, bool), CallError> {
    if !matches!(call.kwargs, Value::None) && !matches!(call.kwargs, Value::Dict(v) if v.is_empty()) {
        return Err(notify_error(msg::COMPRESSION_ARGUMENT));
    }
    match call.args {
        [Value::Int(module), Value::Bool(enabled)] if *module > 0 => Ok((*module, *enabled)),
        [Value::Int(module), Value::Int(enabled @ (0 | 1))] if *module > 0 => Ok((*module, *enabled == 1)),
        _ => Err(notify_error(msg::COMPRESSION_ARGUMENT)),
    }
}

pub(in crate::services) fn eligible_hold(flag: i32) -> bool {
    [FLAG_CARGO, FLAG_FLEET_HANGAR, FLAG_GENERAL_MINING_HOLD, FLAG_SPECIAL_ASTEROID_HOLD, FLAG_SPECIALIZED_ICE_HOLD, FLAG_SPECIALIZED_GAS_HOLD].contains(&flag)
}

fn eligible(context: &Context, item: &Item) -> bool {
    (item.owner_id == context.character || item.flag_id == FLAG_FLEET_HANGAR) && item.location_id == context.ship && item.quantity > 0 && !item.singleton
        && eligible_hold(item.flag_id)
}

pub(in crate::services) fn output_type(sde: &Sde, source: i32) -> Result<i32, CallError> {
    sde.compression.get(source).filter(|&output| output > 0 && output != source && sde.types.get(output).is_some())
        .ok_or_else(|| notify_error(msg::COMPRESSION_TYPE))
}

async fn item(ex: &(impl Executor + ?Sized), sde: &Sde, id: i64) -> Result<Option<Item>, CallError> {
    Ok(load_items(ex, sde, ItemQuery::Id(id)).await.map_err(db_err)?.into_iter().next())
}

async fn compress_tx(
    ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, outbox: &mut Outbox,
    context: &Context, expected_source: SourceGuard,
    locks: &infinity_storage::dao::items::parent_locks::LockedItems<'_>,
) -> Result<(Value, Item, crate::services::items::DepositReceipt), CallError> {
    if context.character <= 0 || context.ship <= 0 || context.system <= 0 { return Err(notify_error(msg::COMPRESSION_CONTEXT)); }
    let output_type = output_type(sde, expected_source.type_id)?;
    let source = item(ex, sde, expected_source.item_id).await?.ok_or_else(|| notify_error(msg::COMPRESSION_CHANGED))?;
    if SourceGuard::from(&source) != expected_source || !eligible(context, &source) { return Err(notify_error(msg::COMPRESSION_CHANGED)); }
    let ship = item(ex, sde, context.ship).await?.ok_or_else(|| notify_error(msg::COMPRESSION_CONTEXT))?;
    if ship.owner_id != context.character || ship.location_id != context.system || !ship.singleton || ship.quantity != 1 || ship.category_id != i64::from(CATEGORY_SHIP) {
        return Err(notify_error(msg::COMPRESSION_CONTEXT));
    }
    if !infinity_storage::dao::items::reservations::reserved(ex, &[source.item_id, context.ship]).await.map_err(db_err)?.is_empty() { return Err(notify_error(msg::COMPRESSION_RESERVED)); }
    let binding_owner = dao::items::soul_bound::bindings(ex, &[source.item_id]).await.map_err(db_err)?.get(&source.item_id).copied();
    if binding_owner.is_some_and(|owner| owner != source.owner_id) { return Err(notify_error(infinity_core::messages::soul_bound::TRANSFER_FORBIDDEN)); }
    let destination = inventory::destination::Destination::owned(source.owner_id, source.location_id, source.flag_id);
    let receipt = convert_stack_in(ex, sde, outbox, &source, &destination, source.quantity, binding_owner, locks).await?;
    let output_id = receipt.last().item_id;
    let display_quantity = infinity_service::items::cap_client_quantity(source.quantity);
    let result = Value::tuple([
        Value::Int(source.item_id), Value::Int(i64::from(source.type_id)), Value::Int(display_quantity),
        Value::Int(output_id), Value::Int(i64::from(output_type)), Value::Int(display_quantity),
    ]);
    Ok((result, source, receipt))
}

/// Apply an already-authorized conversion under its caller's hold and item locks.
/// Ownership, reservations, bindings and capacity are checked by the business boundary.
pub(in crate::services) async fn convert_stack_in<X: Send>(
    ex: &(impl Executor + ?Sized), sde: &Sde, outbox: &mut Outbox<X>,
    source: &Item, destination: &inventory::destination::Destination, quantity: i64, binding_owner: Option<i64>,
    locks: &infinity_storage::dao::items::parent_locks::LockedItems<'_>,
) -> Result<crate::services::items::DepositReceipt, CallError> {
    let output_type = output_type(sde, source.type_id)?;
    if quantity <= 0 || quantity > source.quantity { return Err(notify_error(msg::COMPRESSION_CHANGED)); }
    let remaining = source.quantity - quantity;
    let mut changes = BTreeMap::new();
    changes.insert(source.item_id, QuantityChange::new(source, (remaining > 0).then_some(remaining)));
    if !quantities::apply(ex, &changes).await.map_err(db_err)? { return Err(notify_error(msg::COMPRESSION_CHANGED)); }
    let deposited = transfers::deposit_stack(
        ex, destination.location, destination.flag, output_type, destination.item_owner, quantity, binding_owner,
        transfers::DepositCandidate::InStatement, Some(locks),
    ).await.map_err(db_err)?;
    let receipt = crate::services::items::enrich_deposit(sde, deposited, quantity)?;
    if remaining == 0 { infinity_service::items::notify_item_removed(outbox, source.clone()); }
    else {
        let left = Item { quantity: remaining, ..source.clone() };
        outbox.notify_client("OnItemChange", vec![infinity_service::items::item_row(&left),
            infinity_service::items::item_change_dict([(IX_STACK_SIZE, Value::Int(source.quantity))]), Value::None]);
    }
    for row in receipt.rows() {
        if row.old_quantity.is_none() {
            if let Some(owner) = binding_owner { infinity_service::soul_bound::notify_changed(outbox, row.item.item_id, owner, true); }
        }
        let change = row.old_quantity.map_or((IX_LOCATION_ID, Value::Int(0)), |old| (IX_STACK_SIZE, Value::Int(old)));
        outbox.notify_client("OnItemChange", vec![infinity_service::items::item_row(&row.item), infinity_service::items::item_change_dict([change]), Value::None]);
    }
    Ok(receipt)
}

async fn compress(c: &mut Client, source_id: i64, facility: i64) -> CallResult {
    let context = Context { character: c.session.int("charid").unwrap_or(0), ship: c.session.int("shipid").unwrap_or(0), system: c.session.int("solarsystemid").unwrap_or(0) };
    if context.character <= 0 || context.ship <= 0 || context.system <= 0 || c.session.int("stationid").is_some() { return Err(notify_error(msg::COMPRESSION_CONTEXT)); }
    let armed = crate::services::combat::loaded::LoadedHolds::arm(
        &c.world, &[(context.system, context.ship)], notify_error(msg::COMPRESSION_ITEM),
    ).await?;
    let _ship_guard = c.world.lock_ship(context.ship).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock(
        &c.world, armed, notify_error(msg::COMPRESSION_ITEM),
    ).await?;
    let finish_db = c.db.clone();
    let finish_world = c.world.clone();
    let result = async {
    let mut sources = load_items(&c.db, &c.sde, ItemQuery::Id(source_id)).await.map_err(db_err)?;
    holds.project_items(&mut sources);
    let source = sources.pop().ok_or_else(|| notify_error(msg::COMPRESSION_ITEM))?;
    if !eligible(&context, &source) { return Err(notify_error(msg::COMPRESSION_ITEM)); }
    output_type(&c.sde, source.type_id)?;
    if !infinity_storage::dao::items::reservations::reserved(&c.db, &[source_id]).await.map_err(db_err)?.is_empty() { return Err(notify_error(msg::COMPRESSION_RESERVED)); }
    let actor_context = context.clone();
    let source_type = source.type_id;
    let sde = c.sde.clone();
    let admitted = c.world.with(context.system, move |s| {
        let Some(pilot) = s.pilot_ball(actor_context.character).filter(|ball| ball.id == actor_context.ship) else { return false };
        let Some(target) = s.ball(facility) else { return false };
        if facility != actor_context.ship && !target.char_id.is_some_and(|character| s.pilot_ball(character).is_some_and(|ball| ball.id == facility) && fleets::same_fleet(actor_context.character, character)) { return false; }
        let Some(range) = s.compressor_range(facility, source_type, &sde) else { return false };
        let Some((a, b)) = s.sample_position(pilot.id).zip(s.sample_position(target.id)) else { return false };
        let gap = (dist(a, b) - f64::from(pilot.radius) - f64::from(target.radius)).max(0.0);
        gap.is_finite() && gap <= range
    }).await.unwrap_or(false);
    if !admitted { return Err(notify_error(msg::COMPRESSION_FACILITY)); }
    let db = c.db.clone();
    let sde = c.sde.clone();
    let identity = infinity_service::identity::Identity { system_id: Some(context.system), ..infinity_service::identity::Identity::from_session(&c.session) };
    let endpoint = inventory::reachability::Endpoint { location: source.location_id, flag: source.flag_id };
    let reach = inventory::reachability::Reachability::capture(&identity, &db, &c.world, Some(context.system), &[endpoint]).await?;
    let audience = inventory::notifications::Audience::capture(&identity, &db, &c.world, Some(context.system), &[endpoint]).await?;
    let expected_source = SourceGuard::from(&source);
    let settle = holds.settlement();
    holds.may_execute();
    db.transaction(move |tx, outbox: &mut Outbox| {
        let sde = sde.clone();
        let context = context.clone();
        let reach = reach.clone();
        let audience = audience.clone();
        let identity = identity.clone();
        let source = source.clone();
        let settle = settle.clone();
        Box::pin(async move {
            settle.lock_roots_in(tx).await?;
            settle.settle_in(tx, outbox).await?;
            if source.flag_id == FLAG_CARGO { settle.refresh_cargo_on_commit(outbox); }
            let locks = inventory::hold_storage::check_destination(tx, &sde, context.character, context.ship, expected_source.flag_id,
                &[inventory::hold_storage::Addition { type_id: output_type(&sde, expected_source.type_id)?, singleton: false, quantity: expected_source.quantity }],
                inventory::hold_storage::Replaced { items: &[expected_source.item_id], reloads: &[] }, inventory::hold_storage::CapacitySource::Current).await?
                .ok_or_else(|| notify_error(msg::COMPRESSION_ITEM))?;
            let container = inventory::access::Container::Item(context.ship);
            let (destination, _, _) = inventory::movement::authority::authorize_move(tx, &sde, &identity, &reach, &source, Some(source.location_id), &container, Some(source.flag_id), false, None).await?
                .ok_or_else(|| notify_error(msg::COMPRESSION_ITEM))?;
            if destination.item_owner != source.owner_id || destination.capacity_owner != context.character {
                return Err(notify_error(msg::COMPRESSION_ITEM));
            }
            let viewers = audience.resolve(tx, &sde).await?;
            let (result, source, receipt) = compress_tx(tx, &sde, outbox, &context, expected_source, &locks).await?;
            let gone = Item { location_id: LOCATION_JUNKYARD, ..source.clone() };
            viewers.item_change(outbox, &source, &gone, vec![(IX_LOCATION_ID, Value::Int(source.location_id))], context.character);
            for row in receipt.rows() {
                let previous = row.old_quantity.map_or_else(
                    || Item { location_id: LOCATION_JUNKYARD, ..row.item.clone() },
                    |old| Item { quantity: old, ..row.item.clone() },
                );
                let change = row.old_quantity.map_or((IX_LOCATION_ID, Value::Int(0)), |old| (IX_STACK_SIZE, Value::Int(old)));
                viewers.item_change(outbox, &previous, &row.item, vec![change], context.character);
            }
            Ok(result)
        })
    }, |value, outbox| async move { dispatch_client(value, outbox, c) }).await
    }.await;
    holds.finish(&finish_db, &finish_world, result, &[]).await
}

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.method {
        "CompressItemInSpace" => Some(match arguments(call) { Ok((source, facility)) => compress(c, source, facility).await, Err(error) => Err(error) }),
        "SetAutoCompressionEnabled" => Some(match auto_arguments(call) { Ok((module, enabled)) => automatic::set(c, module, enabled).await, Err(error) => Err(error) }),
        _ => None,
    }
}

#[cfg(all(test, feature = "tests-economy"))] mod tests;
