//! Ordinary crate destination queries and transactional opening for the client crate controller.
//! Authorized shared sources preserve guest ownership until consumption; rewards go
//! to the opener's station hangar or active ship cargo. Uses game.items and crate
//! receipts; special and custom crate definitions remain unavailable.
//! The open-reply reward rows are projected to the client display limit;
//! inserted item quantities stay exact.

use crate::{client::Client, db::outbox::{dispatch_client, Outbox}, services::inventory::{self, access::Container, notifications::Audience, reachability::{Endpoint, Reachability}}};
use infinity_service::{call::{CallError, CallResult}, identity::Identity};
use infinity_storage::dao::items::loading::Item;
use marshal::Value;

struct Preparation {
    identity: Identity,
    item: Item,
    rewards: Vec<(i32, i64)>,
    destination_location: i64,
    destination_flag: i32,
    reach: Reachability,
    container: Container,
}

async fn prepare(c: &Client, source_id: i64, amount: i32) -> Result<Preparation, CallError> {
    let identity = Identity { system_id: c.session.int("solarsystemid"), ..Identity::from_session(&c.session) };
    let infinity_economy::crates::opening::Quote { item, rewards, destination_location, destination_flag } = infinity_economy::crates::opening::quote(&c.db, &c.sde, &identity, source_id, amount).await?;
    let endpoint = Endpoint { location: item.location_id, flag: item.flag_id };
    let destination_endpoint = Endpoint { location: destination_location, flag: destination_flag };
    let endpoints = [endpoint, destination_endpoint];
    let reach = Reachability::capture(&identity, &c.db, &c.world, identity.system_id, &endpoints).await?;
    let container = if identity.station_id == Some(destination_location) {
        Container::Hangar { station_id: destination_location, owner_id: identity.char_id }
    } else { Container::Item(destination_location) };
    let (allowed, _, _) = inventory::movement::authority::authorize_move(&c.db, &c.sde, &identity, &reach, &item, Some(item.location_id), &container, Some(destination_flag), false, None).await?.ok_or_else(super::invalid_source)?;
    if allowed.location != destination_location || allowed.flag != destination_flag || allowed.item_owner != identity.char_id { return Err(super::invalid_source()); }
    Ok(Preparation { identity, item, rewards, destination_location, destination_flag, reach, container })
}

pub(super) async fn location(c: &Client, source_id: i64) -> CallResult {
    let prepared = prepare(c, source_id, 1).await?;
    Ok(Value::tuple([Value::Int(prepared.destination_location), Value::Int(i64::from(prepared.destination_flag))]))
}

pub(super) async fn open(c: &mut Client, source_id: i64, amount: i32, stack_response: bool) -> CallResult {
    let Preparation { identity, item, rewards, destination_location, destination_flag, reach, container } = prepare(c, source_id, amount).await?;
    let ships: Vec<_> = identity.system_id.filter(|_| identity.station_id.is_none()).into_iter()
        .flat_map(|system| [item.location_id, destination_location].map(move |ship| (system, ship))).collect();
    let armed = crate::services::combat::loaded::LoadedHolds::arm(&c.world, &ships, super::invalid_source()).await?;
    let _market = infinity_economy::market::lock().await;
    let hulls: Vec<_> = reach.ship_ids(&c.sde).filter(|_| identity.station_id.is_none()).collect();
    let _ship_guards = c.world.lock_ships(&hulls).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock(&c.world, armed, super::invalid_source()).await?;
    let settle = holds.settlement();
    let endpoints = [Endpoint { location: item.location_id, flag: item.flag_id }, Endpoint { location: destination_location, flag: destination_flag }];
    let audience = Audience::capture(&identity, &c.db, &c.world, identity.system_id, &endpoints).await?;
    // The crate's source may sit in a Mobile Homes root: with the market and
    // every prefetch held, one fresh actor turn refreshes this capture's
    // depot facts and judges their Take proof.
    let mut reach = reach;
    let depot_writes: Vec<(i64, crate::services::inventory::deployable_access::DepotCapability)> =
        reach.depot_root(item.location_id)
            .map(|observed| (observed.item_id, crate::services::inventory::deployable_access::DepotCapability::Take)).into_iter().collect();
    if reach.refresh_depots(&c.world, &depot_writes, false).await.is_none() {
        return Err(super::invalid_source());
    }
    let depot_accessed: Vec<crate::services::inventory::deployable_access::DepotObserved> =
        depot_writes.iter().filter_map(|&(id, _)| reach.depot(id)).collect();
    let recipient = identity.char_id;
    let sde = c.sde.clone();
    let db = c.db.clone();
    let source = item.clone();
    let destination = (destination_location, destination_flag);
    let world = c.world.clone();
    holds.may_execute();
    let result = db.transaction(
        move |tx, outbox: &mut Outbox| {
            let rewards = rewards.clone();
            let source = source.clone();
            let sde = sde.clone();
            let reach = reach.clone();
            let audience = audience.clone();
            let identity = identity.clone();
            let container = container.clone();
            let settle = settle.clone();
            Box::pin(async move {
                settle.lock_roots_in(tx).await?;
                settle.settle_in(tx, outbox).await?;
                settle.refresh_cargo_on_commit(outbox);
                let access = super::runtime::Runtime { identity: &identity, reach: &reach, container: &container, audience: &audience };
                infinity_economy::crates::opening::open_in(tx, outbox, &sde, &access, &source, &rewards, destination, recipient, amount, stack_response).await
            })
        },
        move |(value, empty), outbox| async move {
            if let (Some(system), Some((id, empty, token))) = (identity.system_id, empty) {
                c.world.with(system, move |actor| inventory::reachability::publish_can_empty(actor, id, token, empty)).await;
            }
            dispatch_client(value, outbox, c)
        },
    ).await;
    let result = holds.finish(&db, &world, result, &[]).await;
    // A committed open consumed the crate's source: the depot that held it
    // renews its decay; a failed or empty attempt renews nothing.
    if result.is_ok() {
        if let Some(system) = identity.system_id {
            for observed in &depot_accessed {
                let _ = crate::services::inventory::deployable_access::renew(&world, system, observed).await;
            }
        }
    }
    result
}
