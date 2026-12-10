//! Bound `invInventory` requests from `eve/client/script/environment/invCache.py`
//! and `invCacheContainer`. Reads `game.items`, corporate roles and SDE types and
//! delegates movement, reachability and stack mutations. Shared ship-bay reads
//! revalidate current physical reachability and access. An admitted owner's
//! read of a supported hull's hidden modifier flag or full contents initializes
//! missing tactical stance state in one hull-locked transaction under the economy
//! lock; initialized or unauthorized reads never create state.
//! Service-life damage first reads only attached rows in the bound container;
//! nonempty results retain the ordinary listing's authority and visibility.
//! Bound `StripFitting` and `FitFitting` on an own assembled station-hangar ship
//! reuse the same custody, movement, charge, bank and fitting rules.
//! Soul-binding queries use the same visible item set as List; GM changes
//! delegate to the shared transactional binding mechanism.
//! Project-hangar deposits validate the complete Add/MultiAdd selection and
//! allocate its physical quantities inside the same project/item transaction.

use super::access::{container_of, Container}; use infinity_service::inventory::{custody_allowed, may_view_corp_hangar};
use super::movement;
use super::fitting;
use super::stacks::{merge_operations, stack_all};
use super::reachability::{Endpoint, Reachability};
use crate::client::{short, Client};
use infinity_core::consts::{CARGO_CONTAINER_GROUPS, CATEGORY_SHIP, FLAG_CARGO, FLAG_FLEET_HANGAR, FLAG_HANGAR, FLAG_HIDDEN_MODIFIERS, FLAG_PILOT, FLAG_SHIP_HANGAR, GROUP_WRECK, TYPE_CHARACTER, TYPE_PLASTIC_WRAP};
use infinity_storage::dao::items::loading::{self, GameItem, Item, ItemQuery};
use infinity_storage::Executor;
use infinity_core::messages;
use infinity_sde::Sde;
use infinity_service::call::{db_err, notify_error, value_id_list, Call, CallError, CallResult}; use infinity_service::items::load_items; use infinity_service::values::keyval;
use marshal::Value;
use tracing::warn;
fn kw_or_arg<'a>(call: &'a Call<'_>, name: &str, idx: usize) -> Option<&'a Value> {
    call.kwargs.get(name).or_else(|| call.args.get(idx)).filter(|v| !v.is_none())
}

fn physical_container(item: &Item) -> bool {
    item.category_id == i64::from(CATEGORY_SHIP)
        || i64::from(GROUP_WRECK) == item.group_id
        || super::site_containers::group(item.group_id)
        || CARGO_CONTAINER_GROUPS.iter().any(|group| i64::from(*group) == item.group_id)
}

async fn admitted(c: &Client, endpoints: &[Endpoint]) -> Result<Vec<bool>, CallError> {
    let identity = infinity_service::identity::Identity::from_session(&c.session);
    let reach = Reachability::capture(&identity, &c.db, &c.world, c.session.int("solarsystemid"), endpoints).await?;
    reach.check_many(&c.db, &c.sde, endpoints).await
}

async fn office_access(c: &Client, id: i64, require_query: bool, admission: &mut ReadAdmission) -> Result<Option<bool>, CallError> {
    let Some(lease) = infinity_storage::dao::offices::get(&c.db, id).await.map_err(db_err)? else { return Ok(None) };
    if !lease.is_active(infinity_core::time::filetime_now()) || c.session.int("stationid") != Some(lease.station_id)
        || c.sde.map.station(lease.station_id).is_none() {
        return Ok(Some(false));
    }
    admission.lease = Some(lease);
    admission.item = load_items(&c.db, &c.sde, ItemQuery::Id(id)).await.map_err(db_err)?.into_iter().next();
    if !admission.item.as_ref().is_some_and(|item| item.owner_id == lease.corporation_id && item.location_id == lease.station_id) {
        return Ok(Some(false));
    }
    let me = c.session.int("charid").unwrap_or(0);
    let authority = infinity_service::corporation::load(&c.db, me).await?;
    let query_roles = (0..infinity_core::consts::CORP_HANGAR_DIVISIONS)
        .fold(infinity_core::consts::ROLE_DELIVERIES_VIEW, |mask, n| mask | (infinity_core::consts::ROLE_HANGAR_CAN_QUERY_1 << n));
    Ok(Some(authority.is_some_and(|a| a.live && a.corporation == lease.corporation_id
        && (!require_query || infinity_service::corporation::allows_at(&a, lease.corporation_id, lease.station_id, query_roles)))))
}

/// Request-local metadata and office admission, never a cached hold permission.
#[derive(Default)]
struct ReadAdmission {
    item: Option<Item>,
    office: bool,
    lease: Option<infinity_storage::dao::offices::Lease>,
}

async fn read_admission(c: &Client, id: i64, mut admission: ReadAdmission, metadata: bool) -> Result<ReadAdmission, CallError> {
    if !admission.office {
        admission.item = load_items(&c.db, &c.sde, ItemQuery::Id(id)).await.map_err(db_err)?.into_iter().next();
    }
    if let Some(item) = &admission.item {
        // Root metadata admission never grants access to an individual hold.
        if !admission.office && (metadata || !physical_container(item)) {
            metadata_access(c, item).await?;
        }
    }
    Ok(admission)
}

async fn metadata_access(c: &Client, item: &Item) -> Result<(), CallError> {
    if c.sde.space_components.cargo_capacity(item.type_id).is_some() {
        // A deployed depot root's metadata proof is the live actor's own
        // read admission against the row the caller loaded, not the generic
        // container endpoint walk, and a metadata read never renews.
        let (Some(system), Some(ship), Some(me)) = (
            c.session.int("solarsystemid"), c.session.int("shipid"), c.session.int("charid"),
        ) else { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)) };
        return if super::deployable_access::admit_read(&c.world, system, ship, me, item).await.is_some() {
            Ok(())
        } else { Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)) };
    }
    let endpoints = if !physical_container(item) || item.category_id == i64::from(CATEGORY_SHIP) && item.flag_id == FLAG_SHIP_HANGAR {
        vec![Endpoint { location: item.location_id, flag: item.flag_id }]
    } else {
        [FLAG_CARGO, FLAG_FLEET_HANGAR, FLAG_SHIP_HANGAR].into_iter()
            .map(|flag| Endpoint { location: item.item_id, flag }).collect()
    };
    if admitted(c, &endpoints).await?.into_iter().any(|allowed| allowed) {
        Ok(())
    } else {
        Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))
    }
}

async fn list(c: &Client, container: &Container, flags: Option<Vec<i64>>, admission: &ReadAdmission) -> Result<Vec<Item>, CallError> {
    let flags: Option<Vec<i32>> = flags.map(|f| f.into_iter().filter_map(|x| i32::try_from(x).ok()).collect());
    let me = c.session.int("charid").unwrap_or(0);
    let mut depot_parent = None;
    let items = match container {
        Container::Hangar { station_id, owner_id } => {
            if *owner_id != me || c.session.int("stationid") != Some(*station_id) { return Ok(vec![]); }
            let flags = flags.unwrap_or_else(|| vec![FLAG_HANGAR]);
            load_items(&c.db, &c.sde, ItemQuery::LocationOwnerFlags(*station_id, *owner_id, &flags)).await.map_err(db_err)?
        }
        Container::Deliveries { station_id, owner_id, flag } => {
            if c.session.int("stationid") != Some(*station_id) || c.sde.map.station(*station_id).is_none()
                || !may_view_corp_hangar(&c.db, me, *owner_id, *station_id, *flag).await?
                || flags.as_ref().is_some_and(|f| !f.contains(flag)) { return Ok(vec![]); }
            load_items(&c.db, &c.sde, ItemQuery::LocationOwnerFlags(*station_id, *owner_id, &[*flag])).await.map_err(db_err)?
        }
        Container::Item(item_id) => {
            let mut items = match &flags {
                Some(flags) => load_items(&c.db, &c.sde, ItemQuery::LocationFlags(*item_id, flags)).await.map_err(db_err)?,
                None => load_items(&c.db, &c.sde, ItemQuery::Location(*item_id)).await.map_err(db_err)?,
            };
            items = crate::space::combat::cargo::effective(&c.world, c.session.int("solarsystemid").filter(|_| c.session.int("stationid").is_none()), items).await?;
            let parent = admission.item.as_ref();
            if parent.is_none() && c.sde.map.celestial(*item_id).is_none()
                && Some(*item_id) != c.session.int("charid") && !admission.office {
                return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
            }
            if admission.lease.is_some_and(|lease| !lease.is_active(infinity_core::time::filetime_now())) {
                return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
            }
            if parent.is_some_and(physical_container) {
                let mut requested: Vec<i32> = flags.clone().unwrap_or_else(|| items.iter().map(|item| item.flag_id).collect());
                if requested.is_empty() {
                    requested.extend([FLAG_CARGO, FLAG_FLEET_HANGAR, FLAG_SHIP_HANGAR]);
                }
                requested.sort_unstable();
                requested.dedup();
                let mut endpoints: Vec<_> = requested.iter().map(|&flag| Endpoint { location: *item_id, flag }).collect();
                // Access is settled before any state is created; the capture is
                // reused to recheck the flags of the post-commit reload.
                let identity = infinity_service::identity::Identity::from_session(&c.session);
                let reach = Reachability::capture(&identity, &c.db, &c.world, c.session.int("solarsystemid"), &endpoints).await?;
                let mut permissions = reach.check_many(&c.db, &c.sde, &endpoints).await?;
                // The owner's own assembled stance-capable hull initializes its
                // mode item and timing once when the hidden modifier flag or the
                // full list is requested; foreign readers never create state.
                if let Some(hull) = parent {
                    if hull.owner_id == me && hull.singleton
                        && infinity_sde::ship_stances::for_hull(hull.type_id).is_some()
                        && flags.as_ref().is_none_or(|flags| flags.contains(&FLAG_HIDDEN_MODIFIERS))
                        && !items.iter().any(|item| item.flag_id == FLAG_HIDDEN_MODIFIERS)
                        && permissions.iter().any(|allowed| *allowed)
                    {
                        let authorized = hull.clone();
                        let sde = c.sde.clone();
                        let world = c.world.clone();
                        {
                            // The economy lock covers the locked initialization
                            // transaction only, never actor reachability checks.
                            let _market = infinity_economy::market::lock().await;
                            let _ship = if c.session.int("stationid").is_none() { Some(c.world.lock_ship(hull.item_id).await) } else { None };
                            c.db.transaction(
                                move |tx, outbox: &mut crate::db::outbox::Outbox| {
                                    let sde = sde.clone();
                                    let authorized = authorized.clone();
                                    Box::pin(async move {
                                        let refuse = || notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION);
                                        if !infinity_storage::dao::items::ship::lock_reload_ship(tx, authorized.item_id).await.map_err(db_err)? {
                                            return Err(refuse());
                                        }
                                        let hull = load_items(tx, &sde, ItemQuery::Id(authorized.item_id)).await.map_err(db_err)?
                                            .into_iter().next().ok_or_else(refuse)?;
                                        if hull.owner_id != authorized.owner_id || hull.type_id != authorized.type_id
                                            || hull.location_id != authorized.location_id || hull.flag_id != authorized.flag_id
                                            || hull.quantity != authorized.quantity || !hull.singleton
                                            || infinity_sde::ship_stances::for_hull(hull.type_id).is_none()
                                        {
                                            return Err(refuse());
                                        }
                                        crate::services::ship_stance::state::ensure_initialized_tx(tx, &sde, outbox, &hull).await
                                    })
                                },
                                |_, outbox| async move { crate::db::outbox::dispatch_world((), outbox, &world) },
                            ).await?;
                        }
                        items = match &flags {
                            Some(flags) => load_items(&c.db, &c.sde, ItemQuery::LocationFlags(*item_id, flags)).await.map_err(db_err)?,
                            None => load_items(&c.db, &c.sde, ItemQuery::Location(*item_id)).await.map_err(db_err)?,
                        };
                        if items.iter().any(|item| requested.binary_search(&item.flag_id).is_err()) {
                            requested = flags.clone().unwrap_or_else(|| items.iter().map(|item| item.flag_id).collect());
                            if requested.is_empty() {
                                requested.extend([FLAG_CARGO, FLAG_FLEET_HANGAR, FLAG_SHIP_HANGAR]);
                            }
                            requested.sort_unstable();
                            requested.dedup();
                            endpoints = requested.iter().map(|&flag| Endpoint { location: *item_id, flag }).collect();
                            permissions = reach.check_many(&c.db, &c.sde, &endpoints).await?;
                        }
                    }
                }
                items.retain(|item| requested.binary_search(&item.flag_id).ok().is_some_and(|index| permissions[index]));
                return Ok(items);
            }
            depot_parent = parent.filter(|p| c.sde.space_components.cargo_capacity(p.type_id).is_some()).cloned();
            items
        }
    };
    // Only the owner-bound NPC-station hangar has no corporate ancestry.
    if matches!(container, Container::Hangar { station_id, owner_id }
        if *owner_id == me && c.sde.map.station(*station_id).is_some()) {
        return Ok(items);
    }
    let mut permissions = std::collections::BTreeMap::new();
    let mut visible = Vec::new();
    for item in items {
        let partition = (item.location_id, item.flag_id, item.owner_id);
        let allowed = if let Some(allowed) = permissions.get(&partition) {
            *allowed
        } else {
            let allowed = custody_allowed(&c.db, &c.sde, item.item_id, me, c.session.int("stationid"), false).await?;
            permissions.insert(partition, allowed);
            allowed
        };
        if allowed == Some(false) { continue; }
        if allowed.is_none() && matches!(container, Container::Item(id) if c.sde.map.station(*id).is_some()) && item.owner_id != me {
            continue;
        }
        visible.push(item);
    }
    // Every fallible load and filter is complete; the single actor turn now
    // proves identity, phase, expiry and range against the row this caller
    // loaded, and the admitted open renews inside that same turn. A refusal
    // here fails the whole list rather than opening stale.
    if let Some(parent) = depot_parent {
        let (Some(system), Some(ship)) = (c.session.int("solarsystemid"), c.session.int("shipid"))
            else { return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)) };
        if super::deployable_access::admit_open(&c.world, system, ship, me, &parent).await.is_none() {
            return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
        }
    }
    Ok(visible)
}

/// The container's own item row (`GetSelfInvItem`).
async fn self_item(c: &Client, container: &Container, admission: &ReadAdmission) -> Result<Value, CallError> {
    let id = match container {
        Container::Hangar { station_id, .. } | Container::Deliveries { station_id, .. } => *station_id,
        Container::Item(id) => *id,
    };
    if let Some(item) = crate::space::combat::cargo::effective(&c.world, c.session.int("solarsystemid").filter(|_| c.session.int("stationid").is_none()),
        match container {
            Container::Item(_) => admission.item.iter().cloned().collect(),
            _ => load_items(&c.db, &c.sde, ItemQuery::Id(id)).await.map_err(db_err)?,
        }).await?.into_iter().next() {
        return Ok(infinity_service::items::item_row(&item));
    }
    if Some(id) == c.session.int("charid") {
        return Ok(infinity_service::items::item_row(&Item {
            item_id: id,
            type_id: TYPE_CHARACTER,
            owner_id: id,
            location_id: c.session.int("shipid").unwrap_or(0),
            flag_id: FLAG_PILOT,
            quantity: 1,
            singleton: true,
            group_id: 1,
            category_id: 1,
            custom_info: None,
            binding_owner: None,
        }));
    }
    // A station (or other static location) as an item.
    let item = c.sde.map.celestial(id).and_then(|celestial| {
        let type_id = i32::try_from(celestial.type_id?).ok()?;
        let data = c.sde.types.get(type_id)?;
        Some(infinity_service::items::item_row(&Item {
            item_id: id, type_id,
            owner_id: c.sde.map.station(id).and_then(|station| station.owner_id).unwrap_or(1),
            location_id: celestial.solar_system_id.unwrap_or(0),
            flag_id: 0, quantity: 1, singleton: true,
            group_id: celestial.group_id.unwrap_or(0),
            category_id: i64::from(data.category_id.unwrap_or(0)),
            custom_info: None,
            binding_owner: None,
        }))
    });
    item.ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))
}

pub(super) fn item_capacity(items: &[GameItem], id: i64, sde: &Sde) -> Result<(f64, f64), CallError> {
    let Some(parent) = items.iter().find(|item| item.item_id == id) else { return Ok((0.0, 0.0)) };
    let used = items.iter().filter(|item| item.location_id == parent.item_id).try_fold(0.0_f64, |total, item| {
        Ok::<_, CallError>(total + infinity_service::item_volume::item_volume(sde, item.type_id, item.singleton, i64::from(item.quantity), None)?)
    })?;
    let capacity = if parent.type_id == TYPE_PLASTIC_WRAP { used }
        else if let Some(capacity) = sde.space_components.cargo_capacity(parent.type_id) { capacity }
        else { super::hold_storage::static_capacity(sde, parent.type_id)? };
    Ok((capacity, used))
}

pub(super) async fn item_capacity_reply(ex: &(impl Executor + ?Sized), sde: &Sde, id: i64, expected: Option<&Item>) -> Result<Value, CallError> {
    let (cap, used) = if expected.is_some_and(|item| infinity_service::items::custody::is_ordinary_container(sde, item.type_id)) {
        let snapshot = loading::capacity_snapshot(ex, id).await.map_err(db_err)?;
        let parent = snapshot.parent.as_ref().ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
        let item = expected.ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
        if parent.item_id != item.item_id || parent.type_id != item.type_id || parent.owner_id != item.owner_id
            || parent.location_id != item.location_id || parent.flag_id != item.flag_id
            || parent.quantity != item.quantity || parent.singleton != item.singleton {
            return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
        }
        let room = super::hold_storage::container_room(sde, parent, &snapshot.items, &snapshot.reloads)?
            .ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
        let cap = match room.capacity {
            super::holds::CapacityLimit::Finite(value) => value,
            super::holds::CapacityLimit::Unlimited => return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)),
        };
        (cap, room.used)
    } else {
        let items = loading::load_items(ex, ItemQuery::IdOrLocation(id)).await.map_err(db_err)?;
        item_capacity(&items, id, sde)?
    };
    Ok(keyval([("capacity", Value::Float(cap)), ("used", Value::Float(used))]))
}

async fn capacity(c: &Client, container: &Container, flag: i32, admission: &ReadAdmission) -> Result<Value, CallError> {
    let (cap, used) = match container {
        Container::Hangar { .. } | Container::Deliveries { .. } => (1e12, 0.0),
        Container::Item(id) => {
            if let Some(item) = admission.item.as_ref() {
                if item.category_id == i64::from(CATEGORY_SHIP) {
                    let id = *id;
                    let endpoint = Endpoint { location: id, flag };
                    let identity = infinity_service::identity::Identity::from_session(&c.session);
                    let reach = Reachability::capture(&identity, &c.db, &c.world, c.session.int("solarsystemid"), &[endpoint]).await?;
                    let sde = c.sde.clone();
                    let ships: Vec<_> = c.session.int("solarsystemid").filter(|_| c.session.int("stationid").is_none()).map(|system| (system, id)).into_iter().collect();
                    let armed = crate::services::combat::loaded::LoadedHolds::arm(&c.world, &ships, notify_error(messages::fitting::CHARGES_SETTLING)).await?;
                    let _ship = if ships.is_empty() { None } else { Some(c.world.lock_ship(id).await) };
                    let mut holds = crate::services::combat::loaded::LoadedHolds::lock(&c.world, armed, notify_error(messages::fitting::CHARGES_SETTLING)).await?;
                    let settle = holds.settlement();
                    holds.may_execute();
                    let result = c.db.transaction(
                        move |tx, outbox: &mut crate::db::outbox::Outbox| {
                            let reach = reach.clone();
                            let sde = sde.clone();
                            let settle = settle.clone();
                            Box::pin(async move {
                                let refuse = || notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION);
                                if !infinity_storage::dao::items::ship::lock_reload_ship(tx, id).await.map_err(db_err)? {
                                    return Err(refuse());
                                }
                                settle.settle_in(tx, outbox).await?;
                                let hull = loading::load_items(tx, ItemQuery::Id(id)).await.map_err(db_err)?
                                    .into_iter().next().ok_or_else(refuse)?;
                                if !reach.check_many(tx, &sde, &[endpoint]).await?[0] {
                                    return Err(refuse());
                                }
                                let (cap, used, _locks) = super::hold_storage::capacity(tx, &sde, hull.owner_id, id, flag).await?.ok_or_else(refuse)?;
                                Ok((match cap { super::holds::CapacityLimit::Finite(value) => value, super::holds::CapacityLimit::Unlimited => crate::services::fit::cargo::UNLIMITED_CARGO_WIRE_CAPACITY }, used))
                            })
                        },
                        |values, _| async move { Ok(values) },
                    ).await;
                    holds.finish(&c.db, &c.world, result, &[]).await?
                } else {
                    if physical_container(&item) {
                        let endpoint = Endpoint { location: *id, flag };
                        if !admitted(c, &[endpoint]).await?[0] {
                            return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                        }
                    }
                    return item_capacity_reply(&c.db, &c.sde, *id, Some(item)).await;
                }
            } else if c.sde.map.celestial(*id).is_some() || Some(*id) == c.session.int("charid") {
                return item_capacity_reply(&c.db, &c.sde, *id, None).await;
            } else {
                return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
            }
        }
    };
    Ok(keyval([("capacity", Value::Float(cap)), ("used", Value::Float(used))]))
}
/// Calls on a bound inventory.
pub(super) async fn inventory(c: &mut Client, call: &Call<'_>) -> CallResult {
    // PI has no item or wallet path until colony commodity transfers are modelled.
    if call.method == "ImportExportWithPlanet" {
        return Err(notify_error(messages::skyhooks::PI_UNAVAILABLE));
    }
    let Some(container) = container_of(call.bind_params) else {
        return Err(CallError::Internal(anyhow::anyhow!("bad inventory bind params {:?}", call.bind_params)));
    };
    if matches!(call.method, "Add" | "MultiAdd")
        && call.kwargs.get("flag").and_then(Value::as_int) == Some(i64::from(infinity_core::consts::FLAG_CORP_GOAL_DELIVERIES)) {
        return super::project_deliveries::deposit_at(c, call, &container, infinity_core::time::filetime_now()).await;
    }
    if matches!(call.method, "ALSCConfigGet" | "ALSCConfigSet" | "ALSCLockItems" | "ALSCUnlockItems" | "ALSCLogGet" | "RetrievePassword") {
        return super::audit::rpc(c, call, &container).await;
    }
    if matches!(call.method, "HasExistingPasswordSet" | "SetPassword" | "EnterPassword") {
        return super::secure::rpc(c, call, &container).await;
    }
    if matches!(call.method, "QABound" | "QAUnBound") {
        return super::gm::soul_binding(c, call, &container).await;
    }
    if let Container::Hangar { station_id, owner_id } = &container {
        if matches!(call.method, "List" | "ListByFlags" | "GetSelfInvItem" | "GetItem" | "GetCapacity"
            | "GetAvailableTurretSlots" | "ListSoulBound" | "ListServiceLifeDamage")
            && (c.session.int("stationid") != Some(*station_id) || c.session.int("charid") != Some(*owner_id)) {
            return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
        }
    }
    if let Container::Deliveries { station_id, owner_id, flag } = &container {
        let me = c.session.int("charid").unwrap_or(0);
        if c.session.int("stationid") != Some(*station_id) || c.sde.map.station(*station_id).is_none()
            || !may_view_corp_hangar(&c.db, me, *owner_id, *station_id, *flag).await? {
            return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
        }
    }
    let mut transient = None;
    let mut admission = ReadAdmission::default();
    if let Container::Item(id) = &container {
        if infinity_storage::dao::skyhooks::custody(&c.db, &[*id]).await.map_err(db_err)?
            || infinity_storage::dao::mercenary_dens::custody(&c.db, &[*id]).await.map_err(db_err)?
            || infinity_storage::dao::sov_upgrades::custody(&c.db, &[*id]).await.map_err(db_err)? {
            return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
        }
        // A root this actor knows is answered from the actor in one turn; the
        // trade reservation, office and corporate custody checks exist only for
        // database items and are skipped for it.
        let actor_identity = super::npc_loot::client_identity(c);
        let lookup = match c.session.int("solarsystemid") {
            Some(system) => super::npc_loot::view(&c.world, &actor_identity, system, *id).await,
            None => crate::space::system::npc_wrecks::NpcWreckLookup::Absent,
        };
        match lookup {
            crate::space::system::npc_wrecks::NpcWreckLookup::Ready(view) => transient = Some(view),
            crate::space::system::npc_wrecks::NpcWreckLookup::Refused(error) =>
                return Err(error),
            crate::space::system::npc_wrecks::NpcWreckLookup::Denied =>
                return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION)),
            crate::space::system::npc_wrecks::NpcWreckLookup::Busy(claim) => {
                super::npc_loot::reconcile_busy(&c.world, &c.sde, claim).await;
                return Err(super::npc_loot::busy());
            }
            crate::space::system::npc_wrecks::NpcWreckLookup::Absent => {
                if super::super::trade::is_trade_container(*id) {
                    return Err(notify_error(messages::trade::TRADE_CONTAINER_RESERVED));
                }
                if !infinity_storage::dao::items::reservations::reserved(&c.db, &[*id]).await.map_err(db_err)?.is_empty() {
                    return Err(notify_error(messages::trade::TRADE_CONTAINER_RESERVED));
                }
                let read = matches!(call.method, "List" | "ListByFlags" | "GetSelfInvItem" | "GetItem" | "GetCapacity" | "GetAvailableTurretSlots" | "ListSoulBound" | "ListServiceLifeDamage");
                admission.office = if let Some(allowed) = office_access(c, *id, read, &mut admission).await? {
                    if !allowed {
                        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                    }
                    true
                } else {
                    let me = c.session.int("charid").unwrap_or(0);
                    if custody_allowed(&c.db, &c.sde, *id, me, c.session.int("stationid"), false).await? == Some(false) {
                        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                    }
                    false
                };
                if read && call.method != "ListServiceLifeDamage" {
                    admission = read_admission(c, *id, admission,
                        matches!(call.method, "GetSelfInvItem" | "GetItem" | "GetAvailableTurretSlots" | "ListSoulBound")).await?;
                }
            }
        }
    }
    match call.method {
        "List" => {
            let flag = kw_or_arg(call, "flag", 0).and_then(|v| v.as_int());
            if let Some(view) = &transient {
                return Ok(Value::List(super::npc_loot::list_rows(view, flag.map(|f| vec![f]))));
            }
            let items = list(c, &container, flag.map(|f| vec![f]), &admission).await?;
            Ok(Value::List(items.iter().map(infinity_service::items::item_row).collect()))
        }
        "ListByFlags" => {
            let flags = kw_or_arg(call, "flags", 0).and_then(|v| v.items()).map(|f| f.iter().filter_map(|x| x.as_int()).collect());
            if let Some(view) = &transient {
                return Ok(Value::List(super::npc_loot::list_rows(view, flags)));
            }
            let items = list(c, &container, flags, &admission).await?;
            Ok(Value::List(items.iter().map(infinity_service::items::item_row).collect()))
        }
        "GetSelfInvItem" | "GetItem" => match &transient {
            Some(view) => Ok(infinity_service::items::item_row(&view.root)),
            None => self_item(c, &container, &admission).await,
        },
        "GetCapacity" => {
            let flag = match kw_or_arg(call, "flag", 0) {
                None => FLAG_CARGO,
                Some(value) => value.as_int().and_then(|v| i32::try_from(v).ok())
                    .ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?,
            };
            if let Some(view) = &transient {
                return super::npc_loot::capacity_reply(&c.sde, view);
            }
            capacity(c, &container, flag, &admission).await
        }
        "GetAvailableTurretSlots" => {
            if transient.is_none() { self_item(c, &container, &admission).await?; }
            Ok(Value::list([]))
        }
        // Add(itemID, sourceID, flag=, qty=) -> itemID now in this container
        "Add" => {
            let item_id = call.args.first().and_then(|v| v.as_int()).unwrap_or(0);
            let flag = call.kwargs.get("flag").and_then(|v| v.as_int()).map(|f| f as i32);
            let qty = call.kwargs.get("qty").or_else(|| call.kwargs.get("quantity")).and_then(|v| v.as_int());
            movement::move_item(&infinity_service::identity::Identity::from_session(&c.session), &c.db, &c.world, &c.sde, c.session.int("solarsystemid"), c.notify_tx.clone(), &container, item_id, call.args.get(1).and_then(Value::as_int), flag, qty).await.map(|id| id.map(Value::Int).unwrap_or(Value::None))
        }
        // MultiAdd(itemIDs, sourceID, flag=)
        "MultiAdd" => {
            let flag = call.kwargs.get("flag").and_then(|v| v.as_int()).map(|f| f as i32);
            movement::batch::move_items(&infinity_service::identity::Identity::from_session(&c.session), &c.db, &c.world, &c.sde,
                c.session.int("solarsystemid"), c.notify_tx.clone(), &container, value_id_list(call.args.first()),
                call.args.get(1).and_then(Value::as_int), flag).await?;
            Ok(Value::None)
        }
        // MultiMerge([(sourceID, destID, qty)], sourceContainerID)
        "MultiMerge" => {
            let ops: Vec<(i64, i64, i64)> = call
                .args
                .first()
                .and_then(|v| v.items())
                .unwrap_or_default()
                .iter()
                .filter_map(|op| match op.items()? {
                    [s, d, q] => Some((s.as_int()?, d.as_int()?, q.as_int()?)),
                    _ => None,
                })
                .collect();
            merge_operations(c, &container, call.args.get(1).and_then(Value::as_int), ops).await?;
            Ok(Value::None)
        }
        "StackAll" => {
            let flag = kw_or_arg(call, "flag", 0).and_then(|v| v.as_int());
            stack_all(c, &container, flag).await.map(|_| Value::None)
        }
        "ListServiceLifeDamage" => {
            // Fresh plain loot carries no service-life attachments, so the
            // proven empty set is returned without touching the repair DAO.
            if transient.is_some() { return Ok(Value::Dict(vec![])); }
            let flag = kw_or_arg(call, "flag", 0).and_then(|v| v.as_int());
            let (location, owner, flag) = match &container {
                Container::Hangar { station_id, owner_id } => (*station_id, Some(*owner_id), Some(flag.unwrap_or(i64::from(FLAG_HANGAR)))),
                Container::Deliveries { station_id, owner_id, flag } => (*station_id, Some(*owner_id), Some(i64::from(*flag))),
                Container::Item(id) => (*id, None, flag),
            };
            let mut damage = infinity_storage::dao::items::service_life::in_container(&c.db, location, owner, flag).await.map_err(db_err)?;
            if damage.is_empty() { return Ok(Value::Dict(vec![])); }
            if let Container::Item(id) = &container {
                admission = read_admission(c, *id, admission, true).await?;
            }
            self_item(c, &container, &admission).await?;
            let items = list(c, &container, kw_or_arg(call, "flag", 0).and_then(|v| v.as_int()).map(|f| vec![f]), &admission).await?;
            let visible: std::collections::BTreeSet<_> = items.iter().map(|item| item.item_id).collect();
            damage.retain(|id, _| visible.contains(&id.get()));
            Ok(Value::Dict(damage.into_iter().map(|(id, value)| (Value::Int(id.get()), Value::Float(value))).collect()))
        }
        "ListSoulBound" => {
            if transient.is_some() { return Ok(Value::List(vec![])); }
            self_item(c, &container, &admission).await?;
            let flag = kw_or_arg(call, "flag", 0).and_then(Value::as_int);
            let items = list(c, &container, flag.map(|flag| vec![flag]), &admission).await?;
            let ids: Vec<_> = items.iter().map(|item| item.item_id).collect();
            let bindings = infinity_storage::dao::items::soul_bound::bindings(&c.db, &ids).await.map_err(db_err)?;
            Ok(Value::List(items.iter().filter_map(|item| bindings.get(&item.item_id)
                .map(|owner| infinity_service::soul_bound::binding_value(item.item_id, *owner, true))).collect()))
        }
        "StripFitting" => fitting::strip(c, &container, call).await,
        "FitFitting" => fitting::fit(c, &container, call).await,
        _ => {
            warn!(target: "infinity_server::services::inventory::inv_inventory",
                user = c.login.user_id,
                "UNHANDLED inventory::{} args={} kwargs={}",
                call.method,
                short(&marshal::Value::Tuple(call.args.to_vec())),
                short(call.kwargs)
            );
            Ok(Value::None)
        }
    }
}

#[cfg(all(test, feature = "tests-inventory"))]
#[path = "tests/deliveries.rs"]
mod deliveries;

#[cfg(all(test, feature = "tests-inventory"))] pub(in crate::services) mod tests;
