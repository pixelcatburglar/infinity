//! Shared ship/container assembly writes, personal assembly and GM hull creation.
//! Uses game items and the SDE; personal entries do not grant foreign custody
//! or structure access. New secure units initialize credentials atomically.
//! Space release supplies its own locked source authority.
//! An assembled hull of a stance-capable type gains its default hidden mode item
//! and never-switched timing inside the same transaction that assembles it.
//! Modular hulls require the four selected hangar subsystems and fit them in the
//! assembly transaction, following assembleModularShip.py Submit.
use infinity_service::items::notify_item_change;
use infinity_service::call::{db_err, user_error, value_ids, Call, CallResult};
use infinity_storage::dao::items::loading::ItemQuery;
use infinity_service::items::load_items;
use infinity_storage::dao::items::fitting as fitting_dao;
use crate::client::Client;
use infinity_core::consts::{CATEGORY_SHIP, FLAG_CARGO, FLAG_HANGAR, GROUP_STRATEGIC_CRUISER, IX_LOCATION_ID, IX_SINGLETON, IX_STACK_SIZE};
use crate::db::outbox::{dispatch_client, Outbox};
use infinity_core::messages;
use marshal::Value;
use std::collections::BTreeMap;

/// Plan one request against a packaged stack; zero in `remaining` marks conversion.
fn assembly_step(original: i64, remaining: Option<i64>) -> Option<(i64, bool, i64)> {
    if remaining == Some(0) { return None; }
    let quantity = remaining.unwrap_or(original);
    if quantity > 1 {
        Some((quantity - 1, true, quantity))
    } else {
        Some((0, false, quantity))
    }
}

fn assembly_source_change(original: i64, remaining: i64) -> Vec<(i64, Value)> {
    let mut change = vec![(IX_STACK_SIZE, Value::Int(original))];
    if remaining == 0 {
        change.push((IX_SINGLETON, Value::Bool(false)));
    }
    change
}

/// AssembleShip(itemIDs, name=, subSystems=) -> the assembled ship's itemID (or IDs).
pub(in crate::services) async fn assemble(c: &mut Client, call: &Call<'_>) -> CallResult {
    let ids = value_ids(call.args.first());
    let name = call.kwargs.get("name").and_then(|v| v.as_text()).map(|t| t.into_owned());
    let subsystems = match call.kwargs.get("subSystems") {
        None | Some(Value::None) => Vec::new(),
        Some(Value::List(items)) => items.iter().map(|item| item.as_int().filter(|id| *id > 0)
            .ok_or_else(super::subsystems::refused)).collect::<Result<Vec<_>, _>>()?,
        _ => return Err(super::subsystems::refused()),
    };
    let assembled = if subsystems.is_empty() {
        assemble_ships(c, ids, name).await?
    } else {
        assemble_items(c, ids, name, Assembly::Ship, subsystems).await?
    };
    Ok(match assembled.as_slice() {
        [one] => Value::Int(*one),
        _ => Value::list(assembled.into_iter().map(Value::Int)),
    })
}

#[derive(Clone, Copy)]
enum Assembly { Ship, Container }

/// menusvc.AssembleContainer supplies (itemID, None, 0.0); its result is unread.
pub(in crate::services) async fn assemble_container(c: &mut Client, call: &Call<'_>) -> CallResult {
    let [Value::Int(item), name, quantity] = call.args else {
        return Err(infinity_service::call::notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    };
    if *item <= 0 || !name.is_none() || !matches!(quantity, Value::Float(value) if *value == 0.0)
        || crate::services::current_location_binding(c, call).is_none()
        || !matches!(call.kwargs, Value::None) && !matches!(call.kwargs, Value::Dict(values) if values.is_empty()) {
        return Err(infinity_service::call::notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    }
    assemble_items(c, vec![*item], None, Assembly::Container, Vec::new()).await?;
    Ok(Value::None)
}

/// Assemble packaged hulls with the same transaction and notifications as AssembleShip.
pub(in crate::services) async fn assemble_ships(c: &mut Client, ids: Vec<i64>, name: Option<String>) -> Result<Vec<i64>, infinity_service::call::CallError> {
    assemble_items(c, ids, name, Assembly::Ship, Vec::new()).await
}

async fn assemble_items(c: &mut Client, ids: Vec<i64>, name: Option<String>, kind: Assembly, subsystems: Vec<i64>) -> Result<Vec<i64>, infinity_service::call::CallError> {
    let char_id = c.session.int("charid").unwrap_or(0);
    let station = c.session.int("stationid");
    let active_ship = c.session.int("shipid");
    let db = c.db.clone();
    let sde = std::sync::Arc::clone(&c.sde);
    db.transaction(
        move |tx, outbox: &mut Outbox| {
            let (ids, name, subsystems) = (ids.clone(), name.clone(), subsystems.clone());
            let sde = std::sync::Arc::clone(&sde);
            Box::pin(async move {
                let mut lock_ids = ids.clone();
                lock_ids.extend(&subsystems);
                let requests: Vec<_> = lock_ids.iter().map(|&item_id| infinity_storage::dao::items::parent_locks::LockRequest {
                    item_id, strength: infinity_storage::dao::items::parent_locks::LockStrength::Update,
                }).collect();
                let _locks = infinity_storage::dao::items::parent_locks::lock(tx, &ids, &requests).await.map_err(db_err)?;
                assemble_core(tx, &sde, outbox, char_id, station, active_ship, ids, name, kind, &subsystems).await
            })
        },
        |assembled, outbox| async move { dispatch_client(assembled, outbox, c) },
    ).await
}

async fn assemble_core(
    tx: &(impl infinity_storage::Executor + ?Sized), sde: &infinity_sde::Sde,
    outbox: &mut Outbox, char_id: i64, station: Option<i64>, active_ship: Option<i64>,
    ids: Vec<i64>, name: Option<String>, kind: Assembly, subsystems: &[i64],
) -> Result<Vec<i64>, infinity_service::call::CallError> {
                if matches!(kind, Assembly::Container)
                    && !infinity_storage::dao::items::reservations::reserved(tx, &ids).await.map_err(db_err)?.is_empty() {
                    return Err(infinity_service::call::notify_error(messages::trade::TRADE_ITEM_RESERVED));
                }
                // Simulate requests in their original order, but write each source once
                // in primary-key order before inserting any generated hulls.
                let mut sources = BTreeMap::new();
                let mut actions = Vec::new();
                let single_hull = ids.len() == 1;
                let mut subsystem_plan = None;
                for id in ids {
                    if !sources.contains_key(&id) {
                        let item = load_items(tx, &sde, ItemQuery::Id(id)).await.map_err(db_err)?.into_iter().next()
                            .ok_or_else(|| infinity_service::call::notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
                        let valid_source = if let Some(station) = station {
                            item.location_id == station && item.flag_id == FLAG_HANGAR
                        } else if Some(item.location_id) == active_ship && item.flag_id == FLAG_CARGO {
                            let carrier = load_items(tx, &sde, ItemQuery::Id(item.location_id)).await.map_err(db_err)?.into_iter().next();
                            carrier.is_some_and(|carrier| carrier.owner_id == char_id && carrier.category_id == CATEGORY_SHIP as i64)
                        } else {
                            false
                        };
                        let corporate = matches!(kind, Assembly::Container) && crate::services::inventory::audit::is_audit(sde, item.type_id)
                            && station.is_some() && infinity_service::inventory::custody_station(tx, item.location_id, item.flag_id).await? == station
                            && infinity_service::inventory::custody_allowed(tx, sde, item.item_id, char_id, station, true).await? == Some(true);
                        if corporate { crate::services::inventory::secure::administration(tx, &item, char_id).await?; }
                        if !corporate && (item.owner_id != char_id || !valid_source) {
                            return Err(infinity_service::call::notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                        }
                        if station.is_none() && item.group_id == GROUP_STRATEGIC_CRUISER && !item.singleton {
                            return Err(user_error(messages::MSG_CANT_ASSEMBLE_MODULAR_SHIP_IN_SPACE, vec![]));
                        }
                        sources.insert(id, (item, None::<i64>));
                    }
                    let Some((item, remaining)) = sources.get_mut(&id) else { continue };
                    let eligible = match kind {
                        Assembly::Ship => item.category_id == i64::from(CATEGORY_SHIP),
                        Assembly::Container => i32::try_from(item.group_id).ok().is_some_and(|group|
                            infinity_core::consts::CARGO_CONTAINER_GROUPS.contains(&group)),
                    };
                    if matches!(kind, Assembly::Container) && (!eligible || item.singleton) {
                        return Err(infinity_service::call::notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                    }
                    if !eligible || item.singleton {
                        continue;
                    }
                    if item.group_id == GROUP_STRATEGIC_CRUISER {
                        if !single_hull || item.quantity < 1 { return Err(super::subsystems::refused()); }
                        subsystem_plan = Some(super::subsystems::plan(tx, sde, item, char_id, station, subsystems).await?);
                    } else if !subsystems.is_empty() {
                        return Err(super::subsystems::refused());
                    }
                    if let Some((next, split, _)) = assembly_step(item.quantity, *remaining) {
                        *remaining = Some(next);
                        actions.push((id, split));
                    }
                }
                let assembled = assemble_prepared(tx, sde, outbox, char_id, &sources, actions, &name).await?;
                if let Some(plan) = subsystem_plan {
                    super::subsystems::fit(tx, sde, outbox, assembled[0], plan).await?;
                }
                Ok(assembled)
}

/// Write an already-authorized assembly plan, including its lifetime and default stance.
/// Source validation belongs to the consumer; the guarded DAO retains exact custody.
pub(in crate::services) async fn assemble_prepared<X: Send>(
    tx: &(impl infinity_storage::Executor + ?Sized), sde: &infinity_sde::Sde,
    outbox: &mut Outbox<X>, char_id: i64,
    sources: &BTreeMap<i64, (infinity_storage::dao::items::loading::Item, Option<i64>)>,
    actions: Vec<(i64, bool)>, name: &Option<String>,
) -> Result<Vec<i64>, infinity_service::call::CallError> {
    let owner = sources.values().next().map_or(char_id, |(item, _)| item.owner_id);
    if !fitting_dao::assemble_sources(tx, sources, owner, name).await.map_err(db_err)? {
        return Err(infinity_service::call::notify_error(messages::INSUFFICIENT_ITEM_QUANTITY));
    }
    let mut assembled = Vec::new();
    let mut any_stance_hull = false;
    let mut any_hull = false;
    let mut notified = std::collections::BTreeSet::new();
    for (id, split) in actions {
        let (item, remaining) = &sources[&id];
        if notified.insert(id) {
            notify_item_change(tx, sde, outbox, id, assembly_source_change(item.quantity, remaining.unwrap())).await?;
        }
        let ship_id = if split {
            let new_id = fitting_dao::insert_assembled(tx, item, item.owner_id, name).await.map_err(db_err)?;
            notify_item_change(tx, sde, outbox, new_id, vec![(IX_LOCATION_ID, Value::Int(0))]).await?;
            new_id
        } else {
            id
        };
        if crate::services::inventory::secure::secure_type(sde, item.type_id) {
            infinity_storage::dao::items::secure_containers::initialize(tx, ship_id).await.map_err(db_err)?;
            let assembled_item = infinity_storage::dao::items::loading::Item { item_id: ship_id, quantity: 1, singleton: true, ..item.clone() };
            crate::services::inventory::audit::record(tx, sde, &assembled_item, char_id, infinity_core::consts::containers::ASSEMBLE, true, item.owner_id, i64::from(item.type_id)).await?;
        }
        any_hull |= item.category_id == i64::from(CATEGORY_SHIP);
        any_stance_hull |= infinity_sde::ship_stances::for_hull(item.type_id).is_some();
        assembled.push(ship_id);
    }
    // Every personal batch is one category; release supplies one hull.
    if any_hull { infinity_storage::dao::items::ship_assembly::begin_new(tx, &assembled).await.map_err(db_err)?; }
    // Types without stances do not pay for a hull reload.
    if any_stance_hull {
        for hull in load_items(tx, sde, ItemQuery::Ids(&assembled)).await.map_err(db_err)? {
            crate::services::ship_stance::state::ensure_initialized_tx(tx, sde, outbox, &hull).await?;
        }
    }
    Ok(assembled)
}

/// Create and assemble a hull atomically in the target character's station hangar.
pub(in crate::services) async fn gm_create_ship(c: &mut Client, owner: i64, type_id: i32) -> Result<i64, infinity_service::call::CallError> {
    if c.sde.types.get(type_id).and_then(|t| t.category_id) != Some(CATEGORY_SHIP) {
        return Err(infinity_service::call::notify_error(messages::gm::GM_SHIP_TYPE_REQUIRED));
    }
    let db = c.db.clone();
    let sde = c.sde.clone();
    let caller = c.session.int("charid");
    let world = c.world.clone();
    db.transaction(
        move |tx, outbox: &mut Outbox| {
            let sde = sde.clone();
            Box::pin(async move {
                let station = infinity_storage::dao::items::transfers::docked(tx, owner).await.map_err(db_err)?
                    .ok_or_else(|| infinity_service::call::notify_error(messages::gm::GM_SHIP_DOCKED_REQUIRED))?;
                let id = infinity_storage::dao::items::transfers::insert(tx, type_id, owner, station, FLAG_HANGAR, 1).await.map_err(db_err)?;
                notify_item_change(tx, &sde, outbox, id, vec![(IX_LOCATION_ID, Value::Int(0))]).await?;
                let hull = load_items(tx, &sde, ItemQuery::Id(id)).await.map_err(db_err)?.into_iter().next()
                    .ok_or_else(|| infinity_service::call::notify_error(messages::gm::GM_SHIP_TYPE_REQUIRED))?;
                let sources = BTreeMap::from([(id, (hull, Some(0)))]);
                let assembled = assemble_prepared(tx, &sde, outbox, owner, &sources, vec![(id, false)], &None).await?;
                assembled.into_iter().next().ok_or_else(|| infinity_service::call::notify_error(messages::gm::GM_SHIP_TYPE_REQUIRED))
            })
        },
        |id, outbox| async move {
            if caller == Some(owner) {
                dispatch_client(id, outbox, c)
            } else {
                for entry in outbox.into_entries() {
                    match entry {
                        crate::db::outbox::Effect::Notification(crate::db::outbox::Notification::DirectClient { event, args }) => world.notify_pilot(owner, &event, args),
                        crate::db::outbox::Effect::Notification(notification) => notification.dispatch(&world, Some(c))?,
                        crate::db::outbox::Effect::Operation(never) => match never {},
                    }
                }
                Ok(id)
            }
        },
    ).await
}

/// Create a caller-owned assembled hull without changing the active ship.
pub(in crate::services) async fn gm_spawn_ship(c: &mut Client, type_id: i32) -> Result<i64, infinity_service::call::CallError> {
    let owner = c.session.int("charid").ok_or_else(|| db_err(anyhow::anyhow!("missing spawn character")))?;
    if c.session.int("stationid").is_some() { return gm_create_ship(c, owner, type_id).await; }
    if c.sde.types.get(type_id).and_then(|t| t.category_id) != Some(CATEGORY_SHIP) {
        return Err(infinity_service::call::notify_error(messages::gm::GM_SHIP_TYPE_REQUIRED));
    }
    let system = c.session.int("solarsystemid").ok_or_else(|| db_err(anyhow::anyhow!("missing spawn system")))?;
    let active = c.session.int("shipid").ok_or_else(|| db_err(anyhow::anyhow!("missing active ship")))?;
    let admission = c.world.admission(system).map_err(db_err)?;
    let _lock = infinity_economy::market::lock().await;
    admission.check().map_err(db_err)?;
    let pilot = c.world.with(system, move |s| {
        let id = s.pilot_ball(owner)?.id;
        if id != active { return None; }
        s.sampled_ball(id)
    }).await.flatten().ok_or_else(|| db_err(anyhow::anyhow!("active pilot not present in system")))?;
    let radius = crate::services::ship::balls::radius(&c.sde, type_id)?;
    let distance = infinity_config::game().gm.spawn_distance_m + f64::from(pilot.radius) + f64::from(radius);
    let pos = crate::space::add(pilot.pos, crate::space::scale(crate::services::rand_dir(), distance));
    let db = c.db.clone();
    let sde = c.sde.clone();
    let world = c.world.clone();
    let id = db.transaction(
        move |tx, outbox: &mut Outbox| {
            let sde = sde.clone();
            Box::pin(async move {
                let id = infinity_storage::dao::items::creation::positioned(tx, type_id, owner, system, pos).await.map_err(db_err)?;
                infinity_storage::dao::items::ship_assembly::begin_new(tx, &[id]).await.map_err(db_err)?;
                // A stance-capable hull must carry its state before the
                // unpiloted ball below reads the persisted slim field; other
                // hull types keep the plain creation cost.
                if infinity_sde::ship_stances::for_hull(type_id).is_some() {
                    let hull = load_items(tx, &sde, ItemQuery::Id(id)).await.map_err(db_err)?.into_iter().next()
                        .ok_or_else(|| db_err(anyhow::anyhow!("spawned ship missing")))?;
                    crate::services::ship_stance::state::ensure_initialized_tx(tx, &sde, outbox, &hull).await?;
                }
                Ok(id)
            })
        },
        |id, outbox| async move { crate::db::outbox::dispatch_world(id, outbox, &world) },
    ).await?;
    let row = infinity_storage::dao::items::space_ships::FreeShip {
        item_id: id, type_id, owner_id: owner, corporation_id: pilot.corp_id,
        alliance_id: pilot.alliance_id, pos,
    };
    let ball = crate::services::ship::balls::unpiloted(&db, c.sde.clone(), &row).await?;
    c.world.add_persistent_ship_locked(system, ball, &_lock).await.map_err(db_err)?;
    Ok(id)
}


#[cfg(all(test, feature = "tests-effects"))] mod tests;
