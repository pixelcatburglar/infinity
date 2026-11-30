//! `dynamicItemService` information and creation RPCs used by
//! `eve/client/script/dogma/dynamicItemSvc.py`. Reads game provenance, typed factor
//! rows from `game.dynamic_item_modifiers`, and item overrides; uses SDE ranges for
//! creation only. Escrowed provenance is visible only to its recovery beneficiary.
//! Renewal, erase and roguelike variants are unsupported; deployed inputs require
//! World removal and are refused.
use infinity_core::{consts::dogma::ATTR_HULL_DAMAGE, messages::dynamic_items as msg};
use {crate::{client::Client, db::outbox::{dispatch_client, Outbox}, services::{rand01}}, infinity_storage::{dao::{dynamic_items, items::{dogma, loading::ItemQuery}}, Executor}};  use infinity_service::call::{db_err, notify_error, Call, CallError, CallResult}; use infinity_service::items::load_items; use infinity_service::values::keyval;
use infinity_sde::Sde;
use marshal::Value;
use super::mutation::{self, Context};

pub(super) async fn info(ex: &(impl Executor + ?Sized), sde: &Sde, item_id: i64, reader: i64) -> CallResult {
    let metadata = dynamic_items::get(ex, item_id).await.map_err(db_err)?.ok_or_else(|| notify_error(msg::NOT_FOUND))?;
    let item = load_items(ex, sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(|| notify_error(msg::NOT_FOUND))?;
    if item.owner_id == infinity_core::consts::NPC_CORP_INTERBUS
        && infinity_storage::dao::repairable_ship::RecoveryGroupId::new(item.location_id).is_some() {
        let id = infinity_storage::dao::repairable_ship::ItemId::new(item_id).ok_or_else(|| notify_error(msg::NOT_FOUND))?;
        if infinity_storage::dao::repairable_ship::escrow_beneficiary(ex, id).await.map_err(db_err)? != Some(reader) {
            return Err(notify_error(msg::NOT_FOUND));
        }
    }
    if item.type_id != metadata.result_type_id { return Err(notify_error(msg::NOT_FOUND)); }
    let overrides = dogma::overrides(ex, item_id).await.map_err(db_err)?;
    let damage = overrides.iter().find(|row| row.attribute_id == ATTR_HULL_DAMAGE).map_or(0.0, |row| row.value);
    let modifiers = Value::Dict(metadata.modifiers.into_iter().map(|(id, value)| (Value::Int(i64::from(id)), Value::Float(value))).collect());
    let attributes = Value::Dict(overrides.into_iter().map(|row| (Value::Int(i64::from(row.attribute_id)), Value::Float(row.value))).collect());
    Ok(keyval([("itemID", Value::Int(item_id)), ("typeID", Value::Int(i64::from(item.type_id))), ("sourceTypeID", Value::Int(i64::from(metadata.source_type_id))), ("mutatorTypeID", Value::Int(i64::from(metadata.mutator_type_id))), ("modifiers", modifiers), ("attributes", attributes), ("damaged", Value::Float(damage))]))
}

fn ids<const N: usize>(args: &[Value]) -> Result<[i64; N], CallError> {
    if args.len() != N { return Err(notify_error(msg::INVALID_ARGUMENT)); }
    let mut ids = [0; N];
    for (id, value) in ids.iter_mut().zip(args) { *id = infinity_service::call::value_positive_id(Some(value)).ok_or_else(|| notify_error(msg::INVALID_ARGUMENT))?; }
    Ok(ids)
}

async fn create(c: &mut Client, mutator_id: i64, source_id: i64) -> CallResult {
    let context = Context { character: c.session.int("charid").unwrap_or(0), station: c.session.int("stationid"), ship: c.session.int("shipid"), system: c.session.int("solarsystemid") };
    let mut inputs = load_items(&c.db, &c.sde, ItemQuery::Ids(&[mutator_id, source_id])).await.map_err(db_err)?;
    let changes_cargo = context.station.is_none() && inputs.iter().any(|item| !item.singleton
        && context.ship == Some(item.location_id) && infinity_service::inventory::is_cycle_cargo_flag(item.flag_id));
    let ships: Vec<_> = context.system.zip(context.ship).filter(|_| changes_cargo).into_iter().collect();
    let armed = crate::services::combat::loaded::LoadedHolds::arm(&c.world, &ships, notify_error(msg::CHANGED)).await?;
    let _lock = infinity_economy::market::lock().await;
    let _ship = if context.station.is_none() {
        match context.ship { Some(ship) => Some(c.world.lock_ship(ship).await), None => None }
    } else { None };
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock(&c.world, armed, notify_error(msg::CHANGED)).await?;
    holds.project_items(&mut inputs);
    let mutator_index = inputs.iter().position(|item| item.item_id == mutator_id).ok_or_else(|| notify_error(msg::INVALID_ITEMS))?;
    let mutator = inputs.swap_remove(mutator_index);
    let source = inputs.into_iter().find(|item| item.item_id == source_id).ok_or_else(|| notify_error(msg::INVALID_ITEMS))?;
    let draws = mutation::draws(&c.sde, mutator.type_id, rand01)?;
    let db = c.db.clone();
    let sde = c.sde.clone();
    let settle = holds.settlement();
    let world = c.world.clone();
    holds.may_execute();
    let result = db.transaction(move |tx, outbox: &mut Outbox| {
        let sde = sde.clone();
        let context = context.clone();
        let draws = draws.clone();
        let mutator = mutator.clone();
        let source = source.clone();
        let settle = settle.clone();
        Box::pin(async move {
            settle.lock_roots_in(tx).await?;
            settle.settle_in(tx, outbox).await?;
            let result = mutation::create(tx, &sde, outbox, &context, &mutator, &source, &draws).await?;
            if changes_cargo { settle.refresh_cargo_on_commit(outbox); }
            Ok(Value::Int(result))
        })
    }, |value, outbox| async move { dispatch_client(value, outbox, c) }).await;
    holds.finish(&db, &world, result, &[]).await
}

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.method {
        "GetDynamicItemInfo" => Some(match ids::<1>(call.args) { Ok(ids) => info(&c.db, &c.sde, ids[0], c.session.int("charid").unwrap_or(0)).await, Err(e) => Err(e) }),
        "CreateDynamicItem" => Some(match ids::<2>(call.args) { Ok(ids) => create(c, ids[0], ids[1]).await, Err(e) => Err(e) }),
        _ => None,
    }
}
