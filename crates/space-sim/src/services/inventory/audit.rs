//! Secure audit-container policy and invInventory configuration, locking and logs.
//! Mirrors menuFunctions.py and AuditLogSecureContainerLogViewer.py. Uses items,
//! secure_containers and alsc_logs through the existing custody and grant authority.
//! Password retrieval is intentionally impossible for one-way credentials.
use crate::{client::Client, db::outbox::{Outbox, dispatch_client}};
use infinity_core::{consts::{containers::*, GROUP_AUDIT_LOG_SECURE_CONTAINER, FLAG_CARGO, IX_FLAG}, messages};
use infinity_service::{call::{Call, CallError, CallResult, db_err, notify_error}, identity::Identity, items::{load_items, notify_item_change}, values::rowset};
use infinity_storage::{Executor, dao::items::{alsc_logs as logs, secure_containers as store, loading::{Item, ItemQuery}, parent_locks::{LockRequest, LockStrength}}};
use infinity_sde::Sde;
use marshal::Value;
use super::{access::Container, reachability::{Endpoint, Reachability}};

pub(crate) fn is_audit(sde: &Sde, type_id: i32) -> bool {
    sde.types.get(type_id).and_then(|ty| ty.group_id) == Some(GROUP_AUDIT_LOG_SECURE_CONTAINER)
}
fn refused() -> CallError { notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION) }
pub(crate) async fn record(ex: &(impl Executor + ?Sized), sde: &Sde, item: &Item, actor: i64, action: i32, status: bool, arg1: i64, arg2: i64) -> Result<(), CallError> {
    if !is_audit(sde, item.type_id) { return Ok(()); }
    let ancestry = infinity_storage::dao::items::deliveries::ancestry_many(ex, &[item.item_id]).await.map_err(db_err)?;
    let outer = ancestry.iter().filter(|row| row.office.is_some()).filter_map(|row| row.office.as_ref().map(|office| office.station_id)).next()
        .or_else(|| ancestry.iter().find(|row| !ancestry.iter().any(|parent| parent.ancestor.item_id == row.ancestor.location_id)).map(|row| row.ancestor.location_id)).unwrap_or(item.location_id);
    logs::insert(ex, item.item_id, &logs::Entry { log_id: 0, log_date: infinity_core::time::filetime_now(),
        inventory_mgr_location_id: outer, location_id: item.location_id, flag_id: item.flag_id,
        actor_id: actor, action_id: action, status: i32::from(status), arg1, arg2 }).await.map_err(db_err)
}
pub(crate) async fn refuse_locked(ex: &(impl Executor + ?Sized), sde: &Sde, item: &Item) -> Result<(), CallError> {
    if item.flag_id != FLAG_LOCKED { return Ok(()); }
    if let Some(parent) = load_items(ex, sde, ItemQuery::Id(item.location_id)).await.map_err(db_err)?.first() {
        if is_audit(sde, parent.type_id) { return Err(notify_error(messages::inventory::ALSC_ITEM_LOCKED)); }
    }
    Ok(())
}
pub(crate) async fn refuse_nonempty(ex: &(impl Executor + ?Sized), sde: &Sde, item: &Item) -> Result<(), CallError> {
    if is_audit(sde, item.type_id) && logs::nonempty(ex, item.item_id).await.map_err(db_err)? {
        return Err(notify_error(messages::inventory::ALSC_NOT_EMPTY));
    }
    Ok(())
}
pub(crate) async fn gate(ex: &(impl Executor + ?Sized), item: &Item, character: i64, session: Option<i64>, bit: i32) -> Result<store::Protection, CallError> {
    let row = store::get(ex, item.item_id).await.map_err(db_err)?.ok_or_else(|| super::secure::required(super::secure::GENERAL))?;
    if row.config_flags & bit != 0 { super::secure::check(ex, item.item_id, item.owner_id, character, session, super::secure::GENERAL).await?; }
    Ok(row)
}
pub(crate) async fn added_flag(ex: &(impl Executor + ?Sized), sde: &Sde, location: i64, requested: i32) -> Result<i32, CallError> {
    let Some(parent) = load_items(ex, sde, ItemQuery::Id(location)).await.map_err(db_err)?.pop() else { return Ok(requested) };
    if !is_audit(sde, parent.type_id) { return Ok(requested); }
    let row = store::get(ex, location).await.map_err(db_err)?.ok_or_else(refused)?;
    Ok(if row.config_flags & LOCK_ADDED != 0 { FLAG_LOCKED } else { FLAG_UNLOCKED })
}
pub(crate) async fn movement(ex: &(impl Executor + ?Sized), sde: &Sde, item: &Item, destination: i64, actor: i64, quantity: i64) -> Result<(), CallError> {
    if item.location_id == destination { return Ok(()); }
    for (location, action) in [(item.location_id, MOVE), (destination, ADD)] {
        if let Some(parent) = load_items(ex, sde, ItemQuery::Id(location)).await.map_err(db_err)?.first() {
            record(ex, sde, parent, actor, action, true, i64::from(item.type_id), quantity).await?;
        }
    }
    Ok(())
}

pub(super) async fn rpc(c: &mut Client, call: &Call<'_>, container: &Container) -> CallResult {
    if call.method == "RetrievePassword" { return Err(notify_error(messages::inventory::ALSC_PASSWORD_IRRECOVERABLE)); }
    let (flags, mut ids, date, cursor, forward) = match (call.method, call.args) {
        ("ALSCConfigGet", []) => (None, Vec::new(), None, None, true),
        ("ALSCConfigSet", [Value::Int(flags)]) if (0..=i64::from(CONFIG_MASK)).contains(flags) =>
            (Some(i32::try_from(*flags).map_err(|_| refused())?), Vec::new(), None, None, true),
        ("ALSCLockItems" | "ALSCUnlockItems", [Value::List(values)]) => {
            let ids = values.iter().map(|value| value.as_int().filter(|id| *id > 0).ok_or_else(refused)).collect::<Result<Vec<_>, _>>()?;
            (None, ids, None, None, true)
        }
        ("ALSCLogGet", [date, cursor, direction]) => {
            let optional_int = |value: &Value| match value {
                Value::None => Ok(None),
                Value::Int(value) => Ok(Some(*value)),
                _ => Err(refused()),
            };
            let forward = match direction {
                Value::Int(0) | Value::Bool(false) => false,
                Value::Int(1) | Value::Bool(true) => true,
                _ => return Err(refused()),
            };
            (None, Vec::new(), optional_int(date)?, optional_int(cursor)?, forward)
        }
        _ => return Err(refused()),
    };
    ids.sort_unstable(); ids.dedup();
    let Container::Item(id) = container else {
        return if call.method == "ALSCConfigGet" { Ok(Value::Int(0)) } else { Err(refused()) };
    };
    let item = load_items(&c.db, &c.sde, ItemQuery::Id(*id)).await.map_err(db_err)?.pop().ok_or_else(refused)?;
    if !is_audit(&c.sde, item.type_id) {
        return if call.method == "ALSCConfigGet" { Ok(Value::Int(0)) } else { Err(refused()) };
    }
    if !item.singleton || item.quantity != 1 { return Err(refused()); }
    let identity = Identity::from_session(&c.session);
    let endpoint = Endpoint { location: *id, flag: FLAG_CARGO };
    let mut reach = Reachability::capture(&identity, &c.db, &c.world, identity.system_id, &[endpoint]).await?;
    reach.password_endpoint();
    let method = call.method.to_owned();
    let db = c.db.clone(); let sde = c.sde.clone(); let session = c.session.sid;
    db.transaction(move |tx, outbox: &mut Outbox| {
        let (sde, reach, item, ids, method) = (sde.clone(), reach.clone(), item.clone(), ids.clone(), method.clone());
        Box::pin(async move {
            let mut requests = vec![LockRequest { item_id: item.item_id, strength: LockStrength::Update }];
            let lineage = infinity_storage::dao::items::deliveries::ancestry(tx, item.item_id).await.map_err(db_err)?;
            requests.extend(infinity_service::items::custody::parent_requests(&sde, lineage.iter().map(|row| (row.item_id, row.type_id)), LockStrength::Update, LockStrength::Share)?);
            requests.extend(ids.iter().map(|&item_id| LockRequest { item_id, strength: LockStrength::Update }));
            let locks = infinity_service::items::custody::lock_items(tx, &sde, &requests, &[]).await?;
            if locks.row(item.item_id).is_none_or(|r| r.owner_id != item.owner_id || r.location_id != item.location_id || r.flag_id != item.flag_id || !r.singleton) { return Err(refused()); }
            reach.check(tx, &sde, endpoint).await?;
            if infinity_service::inventory::custody_allowed(tx, &sde, item.item_id, identity.char_id, identity.station_id, flags.is_some() || !ids.is_empty()).await? == Some(false) { return Err(refused()); }
            super::secure::administration(tx, &item, identity.char_id).await?;
            let protection = store::get(tx, item.item_id).await.map_err(db_err)?.ok_or_else(refused)?;
            match method.as_str() {
                "ALSCConfigGet" => Ok(Value::Int(i64::from(protection.config_flags))),
                "ALSCConfigSet" => {
                    super::secure::check(tx, item.item_id, item.owner_id, identity.char_id, Some(session), super::secure::CONFIGURATION).await?;
                    let flags = flags.ok_or_else(refused)?;
                    if !store::configure(tx, item.item_id, protection.revision, flags).await.map_err(db_err)? { return Err(refused()); }
                    record(tx, &sde, &item, identity.char_id, CONFIGURE, true, i64::from(protection.config_flags), i64::from(flags)).await?;
                    Ok(Value::None)
                }
                "ALSCLogGet" => {
                    gate(tx, &item, identity.char_id, Some(session), PASSWORD_LOG).await?;
                    let mut rows = logs::page(tx, item.item_id, date, cursor, forward).await.map_err(db_err)?;
                    if !forward { rows.reverse(); }
                    Ok(rowset(&["logID", "logDate", "containerID", "inventoryMgrLocationID", "locationID", "flagID", "actorID", "actionID", "status", "arg1", "arg2"], rows.into_iter().map(|r| vec![Value::Int(r.log_id), Value::Int(r.log_date), Value::Int(item.item_id), Value::Int(r.inventory_mgr_location_id), Value::Int(r.location_id), Value::Int(i64::from(r.flag_id)), Value::Int(r.actor_id), Value::Int(i64::from(r.action_id)), Value::Int(r.status as i64), Value::Int(r.arg1), Value::Int(r.arg2)]).collect()))
                }
                "ALSCLockItems" | "ALSCUnlockItems" => {
                    let locking = method == "ALSCLockItems";
                    gate(tx, &item, identity.char_id, Some(session), if locking { PASSWORD_LOCK } else { PASSWORD_UNLOCK }).await?;
                    let new_flag = if locking { FLAG_LOCKED } else { FLAG_UNLOCKED };
                    for id in ids {
                        let child = load_items(tx, &sde, ItemQuery::Id(id)).await.map_err(db_err)?.pop().ok_or_else(refused)?;
                        if child.location_id != item.item_id || !matches!(child.flag_id, FLAG_LOCKED | FLAG_UNLOCKED) { return Err(refused()); }
                        if child.flag_id == new_flag { continue; }
                        if !logs::set_flag(tx, &child, item.item_id, new_flag).await.map_err(db_err)? { return Err(refused()); }
                        notify_item_change(tx, &sde, outbox, id, vec![(IX_FLAG, Value::Int(i64::from(child.flag_id)))]).await?;
                        record(tx, &sde, &item, identity.char_id, if locking { LOCK } else { UNLOCK }, true, i64::from(child.type_id), child.quantity).await?;
                    }
                    Ok(Value::None)
                }
                _ => Err(refused()),
            }
        })
    }, |value, outbox| async move { dispatch_client(value, outbox, c) }).await
}
