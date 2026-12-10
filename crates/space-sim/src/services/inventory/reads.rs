//! Authorized `GetContainerContents` reads and `ValidateItemListCanBeOpened`
//! snapshot validation for `eve/client/script/environment/invCache.py`,
//! `fittingSvc.py` and `containerContentWindow.py`. Uses current `game.items`
//! ancestry, office custody, trade reservations, loaded charges, corporate roles
//! and SDE data. Structure inventories are unsupported.
//! Custom loaded-charge item rows apply display-only quantity projection;
//! stored amounts remain exact.

use std::collections::{HashMap, HashSet};
use marshal::{DbRowDescriptor, DbType, Value};
use infinity_core::{consts::{CARGO_CONTAINER_GROUPS, CATEGORY_SHIP, FLAG_CARGO, FLAG_CAPSULEER_DELIVERIES, FLAG_CORP_DELIVERIES, FLAG_FLEET_HANGAR, FLAG_SHIP_HANGAR, GROUP_SOLAR_SYSTEM, GROUP_STATION, GROUP_WRECK}, messages};
use {crate::{client::Client}, infinity_storage::dao::items::{charges, deliveries::LineageRow, loading::{Item, ItemQuery}}}; use infinity_service::call::{Call, CallError, CallResult, db_err, notify_error}; use infinity_service::items::load_items;
use super::reachability::{Endpoint, Reachability};

fn refusal() -> CallError { notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION) }

fn broker_bind(c: &Client, call: &Call<'_>) -> Result<(), CallError> {
    c.session.int("charid").filter(|id| *id > 0).ok_or_else(refusal)?;
    let (location, group) = if let Some(station) = c.session.int("stationid").filter(|id| *id > 0) {
        (station, GROUP_STATION)
    } else {
        (c.session.int("solarsystemid").filter(|id| *id > 0).ok_or_else(refusal)?, GROUP_SOLAR_SYSTEM)
    };
    if !call.bound || !matches!(call.bind_params, Some(Value::Tuple(v)) if matches!(v.as_slice(), [Value::Int(id), Value::Int(g)] if *id == location && *g == group))
        || !matches!(call.kwargs, Value::None) && !matches!(call.kwargs, Value::Dict(v) if v.is_empty()) {
        return Err(refusal());
    }
    Ok(())
}

fn request(c: &Client, call: &Call<'_>) -> Result<(i64, i64, Option<i64>), CallError> {
    broker_bind(c, call)?;
    match call.args {
        [Value::Int(id), Value::Int(dockable)] if *id > 0 && *dockable > 0 => Ok((*id, *dockable, None)),
        [Value::Int(id), Value::Int(dockable), system] if *id > 0 && *dockable > 0 => {
            let system = match system { Value::None => None, Value::Int(n) if *n > 0 => Some(*n), _ => return Err(refusal()) };
            Ok((*id, *dockable, system))
        }
        _ => Err(refusal()),
    }
}

fn charge_row(hull: &Item, charge: &charges::Charge, group: i64, category: i64) -> Result<Value, CallError> {
    let mut descriptor = infinity_service::values::item_descriptor();
    descriptor.columns[0].1 = DbType::Str;
    let flag = i16::try_from(charge.flag_id).map_err(|e| CallError::Internal(e.into()))?;
    Ok(descriptor.row(&[
        Value::tuple([Value::Int(hull.item_id), Value::Int(i64::from(charge.flag_id)), Value::Int(i64::from(charge.type_id))]),
        Value::Int(i64::from(charge.type_id)), Value::Int(hull.owner_id), Value::Int(hull.item_id),
        Value::Int(i64::from(flag)), Value::Int(infinity_service::items::wire_quantity(charge.type_id, false, charge.quantity)),
        Value::Int(group), Value::Int(category), Value::None,
    ]))
}

/// Walk exact parent edges rather than treating the recursive SQL result as proof
/// of a complete, acyclic chain. Office custody is attached to its child edge.
fn resolve<'a>(c: &Client, root: &Item, rows: &'a [LineageRow]) -> Option<(i64, Option<i64>, Option<(i64, i64, i32)>, Vec<&'a LineageRow>)> {
    let by_id: HashMap<_, _> = rows.iter().map(|r| (r.ancestor.item_id, r)).collect();
    let mut id = root.item_id;
    let mut visited = HashSet::new();
    let mut chain = Vec::new();
    let mut custody = None;
    loop {
        if !visited.insert(id) { return None; }
        let row = *by_id.get(&id)?;
        let a = &row.ancestor;
        let ty = c.sde.types.get(a.type_id)?;
        if chain.is_empty() && (a.type_id != root.type_id || a.owner_id != root.owner_id || a.location_id != root.location_id || a.flag_id != root.flag_id || a.quantity != root.quantity || a.singleton != root.singleton) { return None; }
        chain.push(row);
        if let Some(office) = &row.office {
            let child = chain.get(chain.len().checked_sub(2)?)?;
            if c.sde.map.station(office.station_id).is_none() { return None; }
            // An inactive lease retains office identity but grants no ordinary
            // read; impound management views resolve elsewhere.
            if !office.is_active(infinity_core::time::filetime_now()) { return None; }
            custody = Some((office.corporation_id, office.station_id, child.ancestor.flag_id));
            let station = c.sde.map.station(office.station_id)?;
            return Some((office.station_id, station.solar_system_id, custody, chain));
        }
        let ship = ty.category_id == Some(CATEGORY_SHIP);
        if !a.singleton || (ship && a.quantity != 1)
            || !(ship || super::site_containers::candidate(&c.sde, a.type_id) || ty.group_id.is_some_and(|g| g == GROUP_WRECK || CARGO_CONTAINER_GROUPS.contains(&g))) { return None; }
        if let Some(station) = c.sde.map.station(a.location_id) {
            if matches!(a.flag_id, FLAG_CORP_DELIVERIES | FLAG_CAPSULEER_DELIVERIES) && infinity_service::corporation::is_player_corp(a.owner_id) {
                custody = Some((a.owner_id, station.station_id, a.flag_id));
            }
            return Some((station.station_id, station.solar_system_id, custody, chain));
        }
        if c.sde.map.system(a.location_id).is_some() { return Some((a.location_id, Some(a.location_id), custody, chain)); }
        id = a.location_id;
    }
}

pub(super) async fn contents(c: &Client, call: &Call<'_>) -> CallResult {
    let (id, dockable, system) = request(c, call)?;
    let me = c.session.int("charid").filter(|id| *id > 0).ok_or_else(refusal)?;
    // The only in-memory inventory is the caller's own system actor: a remote
    // transient root keeps the ordinary refusal, and a busy or denied local
    // one reports its own outcome instead of falling back to the database.
    let actor_identity = super::npc_loot::client_identity(c);
    if let Some(space_system) = c.session.int("solarsystemid") {
        match super::npc_loot::view(&c.world, &actor_identity, space_system, id).await {
            crate::space::system::npc_wrecks::NpcWreckLookup::Ready(view) => {
                let actual = view.root.location_id;
                let local = c.session.int("stationid").is_none() && c.session.int("solarsystemid") == Some(dockable);
                if !local || actual != dockable || system.is_some_and(|system| system != actual) {
                    return Err(refusal());
                }
                return Ok(Value::List(super::npc_loot::list_rows(&view, None)));
            }
            crate::space::system::npc_wrecks::NpcWreckLookup::Busy(claim) => {
                super::npc_loot::reconcile_busy(&c.world, &c.sde, claim).await;
                return Err(super::npc_loot::busy());
            }
            crate::space::system::npc_wrecks::NpcWreckLookup::Refused(error) => return Err(error),
            crate::space::system::npc_wrecks::NpcWreckLookup::Denied => return Err(refusal()),
            crate::space::system::npc_wrecks::NpcWreckLookup::Absent => {}
        }
    }
    if crate::services::trade::is_trade_container(id) || crate::services::exploration::container_locked(id) { return Err(refusal()); }
    let root = load_items(&c.db, &c.sde, ItemQuery::Id(id)).await.map_err(db_err)?.pop().ok_or_else(refusal)?;
    // A published Mobile Homes root bypasses the ship/wreck/container lineage
    // walk: its access proof is the shared deployable sample, and a proven
    // open renews its decay exactly like the bound-inventory list.
    if c.sde.space_components.cargo_capacity(root.type_id).is_some() {
        let ship_id = c.session.int("shipid").ok_or_else(refusal)?;
        let local = c.session.int("stationid").is_none() && c.session.int("solarsystemid") == Some(dockable);
        if !local || !root.singleton || root.quantity != 1 || root.flag_id != 0
            || root.location_id != dockable || system.is_some_and(|system| system != dockable) {
            return Err(refusal());
        }
        let items = load_items(&c.db, &c.sde, ItemQuery::Location(id)).await.map_err(db_err)?;
        let mut ids = Vec::with_capacity(items.len() + 1);
        ids.push(id);
        ids.extend(items.iter().map(|item| item.item_id));
        let reserved: HashSet<_> = infinity_storage::dao::items::reservations::reserved(&c.db, &ids).await.map_err(db_err)?.into_iter().collect();
        if reserved.contains(&id) { return Err(refusal()) }
        // Every fallible load and filter is complete; the single actor turn
        // now proves identity, phase, expiry and range, and the admitted open
        // renews the root's decay inside that same turn.
        let rows: Vec<_> = items.into_iter()
            .filter(|item| !reserved.contains(&item.item_id) && !crate::services::trade::is_trade_container(item.item_id))
            .map(|item| infinity_service::items::item_row(&item)).collect();
        if super::deployable_access::admit_open(&c.world, dockable, ship_id, me, &root).await.is_none() {
            return Err(refusal());
        }
        return Ok(Value::List(rows));
    }
    let ship = root.category_id == i64::from(CATEGORY_SHIP);
    if !root.singleton || (ship && root.quantity != 1) || !(ship || super::site_containers::group(root.group_id) || root.group_id == i64::from(GROUP_WRECK) || CARGO_CONTAINER_GROUPS.iter().any(|g| i64::from(*g) == root.group_id)) { return Err(refusal()); }
    let local = c.session.int("stationid") == Some(dockable) || (c.session.int("stationid").is_none() && c.session.int("solarsystemid") == Some(dockable));
    if super::site_containers::group(root.group_id) && !local { return Err(refusal()); }
    let flags = [FLAG_CARGO, FLAG_FLEET_HANGAR, FLAG_SHIP_HANGAR];
    let endpoints: Vec<_> = flags.iter().map(|&flag| Endpoint { location: id, flag }).collect();
    let checked = if local {
        let identity = infinity_service::identity::Identity::from_session(&c.session);
        let reach = Reachability::capture(&identity, &c.db, &c.world, c.session.int("solarsystemid"), &endpoints).await?;
        Some(reach.inspect_mixed(&c.db, &c.sde, &endpoints, &[true; 3]).await?)
    } else { None };
    let remote_rows;
    let rows = if let Some(checked) = &checked { checked.full_lineage(id).ok_or_else(refusal)? } else {
        remote_rows = infinity_storage::dao::items::deliveries::ancestry_many(&c.db, &[id]).await.map_err(db_err)?;
        for row in &remote_rows {
            if super::secure::secure_type(&c.sde, row.ancestor.type_id) {
                super::secure::check_open(&c.db, &c.sde, row.ancestor.item_id, row.ancestor.owner_id, me, Some(c.session.sid)).await?;
            }
        }
        &remote_rows
    };
    let debris_root = if let Some(checked) = &checked {
        if checked.loss_expired(id) { return Err(refusal()); }
        checked.loss_root(id)?
    } else {
        let ancestor_ids: Vec<_> = rows.iter().map(|row| row.ancestor.item_id).collect();
        let debris = infinity_storage::dao::items::persistent_debris::by_roots(&c.db, &ancestor_ids).await.map_err(db_err)?;
        if debris.values().any(|meta| meta.expires_at <= infinity_core::time::filetime_now()) { return Err(refusal()); }
        debris.contains_key(&id).then_some(id)
    };
    let (actual, actual_system, custody, chain) = resolve(c, &root, rows).ok_or_else(refusal)?;
    if actual != dockable || system.is_some_and(|system| Some(system) != actual_system) || chain.iter().any(|row| crate::services::trade::is_trade_container(row.ancestor.item_id) || crate::services::exploration::container_locked(row.ancestor.item_id)) { return Err(refusal()); }
    let corp_allowed = if let Some((corp, station, flag)) = custody {
        let role = infinity_service::inventory::corp_hangar_role(flag, false).ok_or_else(refusal)?;
        infinity_service::corporation::load(&c.db, me).await?.is_some_and(|a| infinity_service::corporation::allows_at(&a, corp, station, role))
    } else { false };
    if custody.is_some() && !corp_allowed { return Err(refusal()); }
    let privately_owned = chain.iter().all(|r| r.ancestor.owner_id == me || custody.is_some_and(|(corp, _, _)| r.ancestor.owner_id == corp));
    let allowed = checked.as_ref().map(|v| v.admitted.as_slice());
    let nested_shared = root.owner_id == me && allowed.is_some_and(|a| a[0]);
    let full = (privately_owned && (root.owner_id == me || corp_allowed)) || nested_shared;
    if !full && !allowed.is_some_and(|a| a.iter().any(|v| *v)) { return Err(refusal()); }
    let items = load_items(&c.db, &c.sde, ItemQuery::Location(id)).await.map_err(db_err)?;
    let items = if ship && actual_system.is_some() {
        crate::space::combat::cargo::effective(&c.world, actual_system, items).await?
    } else { items };
    let mut ids = Vec::with_capacity(items.len() + 1);
    ids.push(id);
    ids.extend(items.iter().map(|item| item.item_id));
    let reserved: HashSet<_> = infinity_storage::dao::items::reservations::reserved(&c.db, &ids).await.map_err(db_err)?.into_iter().collect();
    if reserved.contains(&id) { return Err(refusal()); }
    let mut result: Vec<_> = items.into_iter().filter(|item| {
        !reserved.contains(&item.item_id) && !crate::services::trade::is_trade_container(item.item_id)
            && if debris_root == Some(id) { true }
            else if debris_root.is_some() && ship && allowed.is_some_and(|a| a[0])
                && infinity_service::inventory::is_fitting_flag(item.flag_id) { true }
            else if full { item.owner_id == root.owner_id || item.owner_id == me }
            else { flags.iter().position(|flag| *flag == item.flag_id).is_some_and(|index| allowed.is_some_and(|a| a[index])) }
    }).map(|item| infinity_service::items::item_row(&item)).collect();
    if full && ship {
        for charge in super::super::combat::loaded::rows(&c.db, &c.world, c.session.int("solarsystemid"), id).await?.into_iter().filter(|r| r.quantity > 0) {
            let ty = c.sde.types.get(charge.type_id).ok_or_else(refusal)?;
            result.push(charge_row(&root, &charge, i64::from(ty.group_id.ok_or_else(refusal)?), i64::from(ty.category_id.ok_or_else(refusal)?))?);
        }
    }
    Ok(Value::List(result))
}

pub(super) async fn validate(c: &Client, call: &Call<'_>) -> CallResult {
    broker_bind(c, call)?;
    let [Value::List(rows) | Value::Tuple(rows)] = call.args else { return Err(refusal()) };
    let canonical = infinity_service::values::item_descriptor();
    let mut snapshots: HashMap<i64, (i64, i64, i64, i64)> = HashMap::new();
    let mut order = Vec::new();
    let mut inconsistent = HashSet::new();
    for row in rows {
        let Value::DbRow { descriptor, .. } = row else { return Err(refusal()) };
        let descriptor = DbRowDescriptor::from_value(descriptor).filter(|d| *d == canonical).ok_or_else(refusal)?;
        let integer = |name| match descriptor.get(row, name) {
            Some(Value::Int(n)) => Ok(n),
            _ => Err(refusal()),
        };
        let id = integer("itemID")?;
        if id <= 0 { return Err(refusal()); }
        let snapshot = (integer("typeID")?, integer("ownerID")?, integer("locationID")?, integer("flagID")?);
        if let Some(previous) = snapshots.get(&id) {
            if *previous != snapshot { inconsistent.insert(id); }
        } else {
            snapshots.insert(id, snapshot);
            order.push(id);
        }
    }
    if order.is_empty() { return Ok(Value::List(Vec::new())); }
    let actor_identity = super::npc_loot::client_identity(c);
    let views = match c.session.int("solarsystemid") {
        Some(system) => super::npc_loot::views(&c.world, &actor_identity, system, &order).await,
        None => order.iter().map(|_| crate::space::system::npc_wrecks::NpcWreckLookup::Absent).collect(),
    };
    let persistent: Vec<i64> = order.iter().zip(views.iter())
        .filter(|(_, view)| matches!(view, crate::space::system::npc_wrecks::NpcWreckLookup::Absent))
        .map(|(&id, _)| id).collect();
    let items = load_items(&c.db, &c.sde, ItemQuery::Ids(&persistent)).await.map_err(db_err)?;
    let items: HashMap<_, _> = items.into_iter().map(|item| (item.item_id, item)).collect();
    let endpoints: Vec<_> = persistent.iter().map(|&location| Endpoint { location, flag: FLAG_CARGO }).collect();
    let identity = infinity_service::identity::Identity::from_session(&c.session);
    let reach = Reachability::capture(&identity, &c.db, &c.world, c.session.int("solarsystemid"), &endpoints).await?;
    let checked = reach.inspect_mixed(&c.db, &c.sde, &endpoints, &vec![true; endpoints.len()]).await?;
    let reserved: HashSet<_> = infinity_storage::dao::items::reservations::reserved(&c.db, &persistent).await.map_err(db_err)?.into_iter().collect();
    let me = c.session.int("charid").ok_or_else(refusal)?;
    let mut resolved = HashMap::new();
    let mut needs_authority = false;
    for &id in &persistent {
        if let Some((_, _, custody, chain)) = items.get(&id).and_then(|item|
            checked.full_lineage(id).and_then(|rows| resolve(c, item, rows))) {
            needs_authority |= custody.is_some();
            resolved.insert(id, (custody, chain));
        }
    }
    let authority = if needs_authority {
        infinity_service::corporation::load(&c.db, me).await?
    } else { None };
    let persistent_pos: HashMap<i64, usize> = persistent.iter().enumerate().map(|(index, &id)| (id, index)).collect();
    // A claimed transient root is unprovable for this request: a sealed one
    // gets its single gated proof here, a live one stays invalid until the
    // next call.
    for view in &views {
        if let crate::space::system::npc_wrecks::NpcWreckLookup::Busy(claim) = view {
            super::npc_loot::reconcile_busy(&c.world, &c.sde, claim.clone()).await;
        }
    }
    let mut invalid = Vec::new();
    for (index, &id) in order.iter().enumerate() {
        let valid = match &views[index] {
            // A compliant transient replacement container answers the same
            // type/singleton/snapshot predicate; a wreck stays invalid and a
            // busy or denied root can never prove its rows.
            crate::space::system::npc_wrecks::NpcWreckLookup::Ready(view) =>
                !inconsistent.contains(&id)
                    && view.kind == crate::space::system::npc_wrecks::NpcWreckKind::LooseLootContainer
                    && view.root.singleton
                    && CARGO_CONTAINER_GROUPS.iter().any(|g| i64::from(*g) == view.root.group_id)
                    && snapshots[&id] == (i64::from(view.root.type_id), view.root.owner_id, view.root.location_id, i64::from(view.root.flag_id)),
            crate::space::system::npc_wrecks::NpcWreckLookup::Absent => items.get(&id).is_some_and(|item| {
                // A depot root validates on its own row shape plus the shared
                // read proof; it has no ship/wreck/container lineage to walk.
                if c.sde.space_components.cargo_capacity(item.type_id).is_some() {
                    return !inconsistent.contains(&id) && !reserved.contains(&id)
                        && checked.admitted[persistent_pos[&id]]
                        && item.singleton && item.quantity == 1 && item.flag_id == 0
                        && snapshots[&id] == (i64::from(item.type_id), item.owner_id, item.location_id, i64::from(item.flag_id));
                }
                if inconsistent.contains(&id) || reserved.contains(&id) || !checked.admitted[persistent_pos[&id]]
                    || !item.singleton || !(super::site_containers::group(item.group_id) || CARGO_CONTAINER_GROUPS.iter().any(|g| i64::from(*g) == item.group_id))
                    || snapshots[&id] != (i64::from(item.type_id), item.owner_id, item.location_id, i64::from(item.flag_id)) {
                    return false;
                }
                let Some((custody, chain)) = resolved.get(&id) else { return false };
                if chain.iter().any(|r| crate::services::trade::is_trade_container(r.ancestor.item_id)
                    || crate::services::exploration::container_locked(r.ancestor.item_id)) { return false; }
                if c.session.int("stationid").is_some() && custody.is_none()
                    && chain.iter().any(|r| r.ancestor.owner_id != me) { return false; }
                if let Some((corp, station, flag)) = custody {
                    let Some(role) = infinity_service::inventory::corp_hangar_role(*flag, false) else { return false };
                    if !authority.as_ref().is_some_and(|a| infinity_service::corporation::allows_at(a, *corp, *station, role)) { return false; }
                }
                true
            }),
            _ => false,
        };
        if !valid { invalid.push(Value::Int(id)); }
    }
    Ok(Value::List(invalid))
}
