//! Authoritative `invbroker.SetLabel` validation and post-commit location-cache updates.
//!
//! Client limits come from `eve/client/script/ui/shared/shipNameDialog.py`
//! (ship names) and `eve/client/script/ui/services/menuSvcExtras/menuFunctions.py`
//! (container labels). `game.items.name` is the persisted name source; after the
//! rename commits, the caller receives a single seven-column `evelocations`
//! record that the client's `Config`/`Recordset` cache consumes, so subsequent
//! location queries return the new name. Foreign ship ancestors require current
//! bay access; naming guest-owned items without taking them is not supported.
//! When the renamed item sits at a solar-system root, the same record also
//! refreshes that system actor's ball slim and the `evelocations` cache of
//! ballpark-visible pilots; the caller always receives the record directly.
use infinity_service::inventory::{corporate_custody, custody_allowed};
use infinity_core::{consts::{CARGO_CONTAINER_GROUPS, CATEGORY_SHIP}, messages};
use {crate::{client::Client, db::outbox::{dispatch_client, Outbox}, services::{config}}, infinity_storage::dao::items::{inventory as inventory_dao, loading::ItemQuery}}; use infinity_service::call::{db_err, notify_error, CallError}; use infinity_service::items::load_items;
use super::reachability::{Endpoint, Reachability};
use infinity_service::identity::Identity;
use marshal::Value;

/// `shipNameDialog` maximum ship-name length.
const SHIP_NAME_LIMIT: usize = 32;
/// `menuFunctions` maximum container-label length.
const CONTAINER_NAME_LIMIT: usize = 100;

fn valid_name(name: &str, limit: usize) -> bool { name.chars().count() <= limit && !name.chars().any(char::is_control) }

pub(crate) async fn set_label(c: &mut Client, item_id: i64, name: String) -> Result<Value, CallError> {
    let me = c.session.int("charid").unwrap_or(0);
    if !valid_name(&name, CONTAINER_NAME_LIMIT) { return Err(notify_error(messages::inventory::NAME_INVALID)); }
    // A transient root is renamed inside its actor: the loose-loot container
    // keeps the ordinary owner rule, a wreck is never renameable, and the same
    // location row refreshes the caller's cache. No market, no SQL.
    if let Some(system) = c.session.int("solarsystemid") {
        let actor_identity = super::npc_loot::client_identity(c);
        match super::npc_loot::view(&c.world, &actor_identity, system, item_id).await {
            crate::space::system::npc_wrecks::NpcWreckLookup::Ready(view) => {
                if !super::npc_loot::renameable(&view) {
                    return Err(notify_error(messages::inventory::NAME_NOT_RENAMEABLE));
                }
                if view.root.owner_id != me {
                    return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                }
                let row = config::location_row(item_id, &name);
                let actor_row = row.clone();
                let expected = view.identity.clone();
                c.world.with(system, move |s| s.mutate_npc_loot(&actor_identity, &expected,
                    crate::space::system::npc_wrecks::NpcLootMutation::Rename { name, row: actor_row, caller: me })).await
                    .unwrap_or_else(|| Err(super::npc_loot::busy()))?;
                c.notify("OnCfgDataChanged", vec![Value::str("evelocations"), row]);
                return Ok(Value::None);
            }
            crate::space::system::npc_wrecks::NpcWreckLookup::Refused(error) =>
                return Err(error),
            crate::space::system::npc_wrecks::NpcWreckLookup::Denied =>
                return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)),
            crate::space::system::npc_wrecks::NpcWreckLookup::Busy(claim) => {
                super::npc_loot::reconcile_busy(&c.world, &c.sde, claim).await;
                return Err(super::npc_loot::busy());
            }
            crate::space::system::npc_wrecks::NpcWreckLookup::Absent => {}
        }
    }
    let db = c.db.clone();
    let sde = c.sde.clone();
    let observed = load_items(&db, &sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
    let endpoint = Endpoint { location: observed.location_id, flag: observed.flag_id };
    let identity = Identity::from_session(&c.session);
    let session = c.session.sid;
    let root_endpoint = Endpoint { location: item_id, flag: observed.flag_id };
    let mut reach = Reachability::capture(&identity, &db, &c.world, identity.system_id, &[endpoint, root_endpoint]).await?;
    if reach.refresh_depots(&c.world, &[], false).await.is_none() {
        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    }
    db.transaction(move |tx, _outbox: &mut Outbox| {
        let sde = sde.clone(); let name = name.clone();
        let reach = reach.clone();
        Box::pin(async move {
            if !infinity_storage::dao::items::reservations::reserved(tx, &[item_id]).await.map_err(db_err)?.is_empty() { return Err(notify_error(messages::trade::TRADE_ITEM_RESERVED)); }
            let item = load_items(tx, &sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
            super::audit::refuse_locked(tx, &sde, &item).await?;
            let ship = item.category_id == i64::from(CATEGORY_SHIP);
            if !ship && !CARGO_CONTAINER_GROUPS.contains(&(item.group_id as i32)) { return Err(notify_error(messages::inventory::NAME_NOT_RENAMEABLE)); }
            if ship && name.chars().count() > SHIP_NAME_LIMIT { return Err(notify_error(messages::inventory::NAME_INVALID)); }
            let endpoint = Endpoint { location: item.location_id, flag: item.flag_id };
            let ancestors = infinity_storage::dao::items::deliveries::ancestry(tx, endpoint.location).await.map_err(db_err)?;
            if super::secure::secure_type(&sde, item.type_id) {
                super::secure::check(tx, item_id, item.owner_id, me, Some(session), super::secure::CONFIGURATION).await?;
                super::secure::administration(tx, &item, me).await?;
            }
            if ancestors.iter().any(|row| super::secure::secure_type(&sde, row.type_id)) {
                reach.check(tx, &sde, endpoint).await?;
            }
            let mut ids: Vec<_> = ancestors.iter().map(|row| row.item_id).collect();
            ids.push(item_id);
            let states = infinity_storage::dao::items::space_items::by_items(tx, &ids).await.map_err(db_err)?;
            if states.iter().any(|state| crate::services::ship::space_items::container_kind(&state.kind)) {
                let requests: Vec<_> = states.iter().filter(|state| crate::services::ship::space_items::container_kind(&state.kind))
                    .map(|state| infinity_storage::dao::items::parent_locks::LockRequest { item_id: state.item_id, strength: infinity_storage::dao::items::parent_locks::LockStrength::Update }).collect();
                let _locks = infinity_service::items::custody::lock_items(tx, &sde, &requests, &[]).await?;
                let checked = reach.inspect_many(tx, &sde, &[if states.iter().any(|state| state.item_id == item_id && crate::services::ship::space_items::container_kind(&state.kind)) { root_endpoint } else { endpoint }]).await?;
                if !checked.admitted[0] { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)); }
            }
            if ancestors.iter().any(|row| row.owner_id != me && sde.types.get(row.type_id).is_some_and(|ty| ty.category_id == Some(CATEGORY_SHIP))) {
                let checked = reach.inspect_many(tx, &sde, &[endpoint]).await?;
                if !checked.admitted[0] { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)); }
            }
            let custody = corporate_custody(tx, Some(&sde), item_id).await?;
            if let Some(false) = custody_allowed(tx, &sde, item_id, me, None, true).await? { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)); }
            if custody.is_none() && item.owner_id != me { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)); }
            let limit = if ship { SHIP_NAME_LIMIT as i32 } else { CONTAINER_NAME_LIMIT as i32 };
            if !inventory_dao::rename(tx, item_id, &name, item.owner_id, item.type_id, item.location_id, item.flag_id, limit).await.map_err(db_err)? { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)); }
            let row = config::location_row(item_id, &name);
            super::audit::record(tx, &sde, &item, me, infinity_core::consts::containers::SET_NAME, true, 0, 0).await?;
            Ok((item.location_id, name, row))
        })
    }, |(location, name, row), mut outbox| async move {
        // The market guard is still held through this projection and the caller
        // dispatch: renames of one item commit and project in lock order, so a
        // slower earlier callback cannot overwrite a later committed name. This
        // orders same-item projections only, not two clients' event channels.
        if c.sde.map.system(location).is_some() {
            let observer_row = row.clone();
            c.world.with(location, move |s| s.set_item_name(item_id, name, &observer_row, me)).await;
        }
        outbox.notify_client("OnCfgDataChanged", vec![Value::str("evelocations"), row]);
        dispatch_client(Value::None, outbox, c)
    }).await
}

#[cfg(all(test, feature = "tests-inventory"))]
mod tests;
