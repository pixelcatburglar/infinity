//! `dynamicItemService` lifecycle RPCs used by `dogma/dynamicItemSvc.py`,
//! `roguelikeDynamicItem/controllers.py` and mutation renewal/clearing dialogs.
//! Reads provenance, raw factors and condition overrides with startup SDE rules.
//! Escrowed provenance is visible only to its recovery beneficiary. All inventory
//! mutations share LoadedHolds settlement and the ordinary creation transaction.
//! Fitted and deployed inputs requiring World removal are refused.
use std::collections::BTreeMap;
use infinity_core::messages::dynamic_items as msg;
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
    let skills = infinity_service::skills::snapshot_at(ex, sde, reader, infinity_core::time::filetime_now()).await?;
    let mut attributes: BTreeMap<_, _> = overrides.into_iter().map(|row| (row.attribute_id, row.value)).collect();
    attributes.extend(super::effective::effective_attributes(sde, &metadata, |id| skills.level(id)));
    let modifiers = Value::Dict(metadata.modifiers.iter().map(|(&id, &value)| (Value::Int(i64::from(id)), Value::Float(value))).collect());
    let attributes = Value::Dict(attributes.into_iter().map(|(id, value)| (Value::Int(i64::from(id)), Value::Float(value))).collect());
    Ok(keyval([("itemID", Value::Int(item_id)), ("typeID", Value::Int(i64::from(item.type_id))), ("sourceTypeID", Value::Int(i64::from(metadata.source_type_id))), ("mutatorTypeID", Value::Int(i64::from(metadata.mutator_type_id))), ("modifiers", modifiers), ("attributes", attributes), ("damaged", Value::Float(if metadata.mutation_disabled { 1.0 } else { 0.0 }))]))
}

fn ids<const N: usize>(args: &[Value]) -> Result<[i64; N], CallError> {
    if args.len() != N { return Err(notify_error(msg::INVALID_ARGUMENT)); }
    let mut ids = [0; N];
    for (id, value) in ids.iter_mut().zip(args) { *id = infinity_service::call::value_positive_id(Some(value)).ok_or_else(|| notify_error(msg::INVALID_ARGUMENT))?; }
    Ok(ids)
}

#[derive(Clone)]
enum Action {
    Create { mutator: i64, source: i64, slots: Option<Vec<i64>>, guarantees: Vec<i32> },
    Renew { target: i64, materials: BTreeMap<i64, i64> },
    Erase { target: i64, eraser: i64 },
}

fn sequence(value: &Value) -> Result<&[Value], CallError> {
    match value { Value::List(values) | Value::Tuple(values) => Ok(values), _ => Err(notify_error(msg::INVALID_ARGUMENT)) }
}

fn fusion_args(args: &[Value]) -> Result<Action, CallError> {
    if args.len() != 4 { return Err(notify_error(msg::INVALID_ARGUMENT)); }
    let pair = ids::<2>(&args[..2])?;
    let slots = sequence(&args[2])?.iter().map(|value| infinity_service::call::value_positive_id(Some(value)).ok_or_else(|| notify_error(msg::INVALID_ARGUMENT))).collect::<Result<Vec<_>, _>>()?;
    let guarantees = sequence(&args[3])?.iter().map(|value| infinity_service::call::value_positive_id(Some(value)).and_then(|id| i32::try_from(id).ok()).ok_or_else(|| notify_error(msg::INVALID_ARGUMENT))).collect::<Result<Vec<_>, _>>()?;
    super::fusion::validate_slot_count(slots.len())?;
    Ok(Action::Create { mutator: pair[0], source: pair[1], slots: Some(slots), guarantees })
}

fn renewal_args(args: &[Value]) -> Result<Action, CallError> {
    if args.len() != 2 { return Err(notify_error(msg::INVALID_ARGUMENT)); }
    let target = ids::<1>(&args[..1])?[0];
    let Value::Dict(entries) = &args[1] else { return Err(notify_error(msg::INVALID_ARGUMENT)); };
    let mut materials = BTreeMap::new();
    for (id, quantity) in entries {
        let id = infinity_service::call::value_positive_id(Some(id)).ok_or_else(|| notify_error(msg::INVALID_ARGUMENT))?;
        let quantity = infinity_service::call::value_positive_id(Some(quantity)).ok_or_else(|| notify_error(msg::INVALID_ARGUMENT))?;
        if id == target || materials.insert(id, quantity).is_some() { return Err(notify_error(msg::INVALID_ARGUMENT)); }
    }
    Ok(Action::Renew { target, materials })
}

async fn execute(c: &mut Client, action: Action) -> CallResult {
    let context = Context { character: c.session.int("charid").unwrap_or(0), station: c.session.int("stationid"), ship: c.session.int("shipid"), system: c.session.int("solarsystemid") };
    if context.character <= 0 { return Err(notify_error(msg::INVALID_ARGUMENT)); }
    if matches!(&action, Action::Renew { .. }) && context.station.is_none() { return Err(notify_error(msg::DOCKED_REQUIRED)); }
    let mut ids = match &action {
        Action::Create { mutator, source, slots, .. } => [*mutator, *source].into_iter().chain(slots.iter().flatten().copied()).collect::<Vec<_>>(),
        Action::Renew { target, materials } => std::iter::once(*target).chain(materials.keys().copied()).collect(),
        Action::Erase { target, eraser } => vec![*target, *eraser],
    };
    ids.sort_unstable();
    ids.dedup();
    let mut inputs = load_items(&c.db, &c.sde, ItemQuery::Ids(&ids)).await.map_err(db_err)?;
    if inputs.len() != ids.len() { return Err(notify_error(msg::INVALID_ITEMS)); }
    let changes_cargo = context.station.is_none() && inputs.iter().any(|item| !item.singleton
        && context.ship == Some(item.location_id) && infinity_service::inventory::is_cycle_cargo_flag(item.flag_id));
    let ships: Vec<_> = context.system.zip(context.ship).filter(|_| changes_cargo).into_iter().collect();
    let armed = crate::services::combat::loaded::LoadedHolds::arm(&c.world, &ships, notify_error(msg::CHANGED)).await?;
    let _lock = if matches!(&action, Action::Create { .. }) { Some(infinity_economy::market::lock().await) } else { None };
    let _ship = if context.station.is_none() {
        match context.ship { Some(ship) => Some(c.world.lock_ship(ship).await), None => None }
    } else { None };
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock(&c.world, armed, notify_error(msg::CHANGED)).await?;
    holds.project_items(&mut inputs);
    let draws = match &action {
        Action::Create { mutator, source, slots, guarantees } => {
            if mutator == source { return Err(notify_error(msg::INVALID_ARGUMENT)); }
            let input = inputs.iter().find(|item| item.item_id == *mutator).ok_or_else(|| notify_error(msg::INVALID_ITEMS))?;
            match slots {
                None => mutation::draws(&c.sde, input.type_id, rand01)?,
                Some(slots) => {
                    if slots.iter().any(|id| id == mutator || id == source) { return Err(notify_error(msg::INVALID_ARGUMENT)); }
                    let slots = slots.iter().map(|id| inputs.iter().find(|item| item.item_id == *id).cloned().ok_or_else(|| notify_error(msg::INVALID_ITEMS))).collect::<Result<Vec<_>, _>>()?;
                    let rule = c.sde.dynamic_items.get(input.type_id).ok_or_else(|| notify_error(msg::INCOMPATIBLE))?;
                    super::fusion::draws(&c.sde, rule, &slots, guarantees, rand01)?
                }
            }
        }
        _ => BTreeMap::new(),
    };
    let db = c.db.clone();
    let sde = c.sde.clone();
    let settle = holds.settlement();
    let world = c.world.clone();
    holds.may_execute();
    let result = db.transaction(move |tx, outbox: &mut Outbox| {
        let sde = sde.clone();
        let context = context.clone();
        let draws = draws.clone();
        let inputs = inputs.clone();
        let action = action.clone();
        let settle = settle.clone();
        Box::pin(async move {
            settle.lock_roots_in(tx).await?;
            settle.settle_in(tx, outbox).await?;
            let value = match action {
                Action::Create { mutator, source, slots, guarantees } => {
                    let mutator = inputs.iter().find(|item| item.item_id == mutator).ok_or_else(|| notify_error(msg::INVALID_ITEMS))?;
                    let source = inputs.iter().find(|item| item.item_id == source).ok_or_else(|| notify_error(msg::INVALID_ITEMS))?;
                    let result = match slots {
                        None => mutation::create(tx, &sde, outbox, &context, mutator, source, &draws).await?,
                        Some(slots) => {
                            let slots = slots.iter().map(|id| inputs.iter().find(|item| item.item_id == *id).cloned().ok_or_else(|| notify_error(msg::INVALID_ITEMS))).collect::<Result<Vec<_>, _>>()?;
                            mutation::create_inputs(tx, &sde, outbox, &context, mutator, source, &slots, &draws, &guarantees).await?
                        }
                    };
                    Value::Int(result)
                }
                Action::Renew { target, materials } => { super::renewal::renew(tx, &sde, outbox, &context, target, &inputs, &materials).await?; Value::None }
                Action::Erase { target, eraser } => { super::erasure::erase(tx, &sde, outbox, &context, target, eraser, &inputs).await?; Value::None }
            };
            if changes_cargo { settle.refresh_cargo_on_commit(outbox); }
            Ok(value)
        })
    }, |value, outbox| std::future::ready(dispatch_client(value, outbox, c))).await;
    holds.finish(&db, &world, result, &[]).await
}

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.method {
        "GetDynamicItemInfo" => Some(match ids::<1>(call.args) { Ok(ids) => info(&c.db, &c.sde, ids[0], c.session.int("charid").unwrap_or(0)).await, Err(e) => Err(e) }),
        "CreateDynamicItem" => Some(match ids::<2>(call.args) { Ok(ids) => execute(c, Action::Create { mutator: ids[0], source: ids[1], slots: None, guarantees: Vec::new() }).await, Err(e) => Err(e) }),
        "CreateRoguelikeDynamicItem" => Some(match fusion_args(call.args) { Ok(action) => execute(c, action).await, Err(e) => Err(e) }),
        "RenewDynamicItem" => Some(match renewal_args(call.args) { Ok(action) => execute(c, action).await, Err(e) => Err(e) }),
        "EraseDynamicAttributes" => Some(match ids::<2>(call.args) { Ok(ids) => execute(c, Action::Erase { target: ids[0], eraser: ids[1] }).await, Err(e) => Err(e) }),
        _ => None,
    }
}
