//! Shared expert-system lifecycle and timeline integration.
//!
//! Source: expertSystemMgr and the expert-system client rules.
//! State: game expert installations, skill timeline, inventory and scheduled jobs.
//! Notifications are queued transactionally and dispatched only after commit.
//! Unsupported: client-supplied duration or lifecycle overrides.
use std::sync::Arc;
use marshal::Value;
use infinity_core::messages;
use {infinity_storage::dao::items::loading::ItemQuery, crate::{db::{self, outbox::{Notification, Outbox}}, services::{effects::online::{self, OnlineChanged}, inventory::{self, reachability::{Endpoint, Reachability}}}, space::World}}; use infinity_service::call::{db_err, notify_error, CallError}; use infinity_service::identity::Identity;
use infinity_sde::Sde;
use infinity_core::time::filetime_now;
use infinity_social::skills::{completion, expert_systems as business};


/// Advance the same timeline used by skill completion, including expert expiry.
pub(crate) async fn advance_expired<F>(db: &db::Db, world: &World, sde: &Arc<Sde>, char_id: i64, at: i64, mut dispatch: F) -> Result<(), CallError>
where F: FnMut(Notification) -> Result<(), CallError> + Send {
    if char_id <= 0 { return Err(notify_error(messages::expert_systems::INVALID)); }
    let fences = online::capture_online_fences(world, &[char_id]).await;
    let armed = crate::services::combat::loaded::LoadedHolds::arm_online(world, &fences).await?;
    let _market = infinity_economy::market::lock().await;
    let sde = Arc::clone(sde);
    let _ships = world.lock_ships(&fences.ships().iter().map(|&(_, ship)| ship).collect::<Vec<_>>()).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock_online(world, armed).await?;
    let settlement = holds.settlement();
    holds.may_execute();
    let result = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
        let sde = Arc::clone(&sde);
        let fences = fences.clone();
        let settlement = settlement.clone();
        Box::pin(async move {
            super::completion::settle_fitting_tx(tx, outbox, char_id, &settlement).await?;
            let at = at.max(filetime_now());
            let progress = completion::advance_tx(tx, outbox, &sde, char_id, at).await?;
            completion::finish_tx(tx, outbox, &sde, &fences, char_id, at, &progress, &[]).await
        })
    }, |value, outbox| std::future::ready({ let result = online::dispatch_entries(value, outbox, world, &mut dispatch); crate::scheduler::wake(); result })).await;
    holds.finish(db, world, result, &[]).await
}

pub(crate) async fn current<F>(identity: &Identity, db: &db::Db, world: &World, sde: &Arc<Sde>, dispatch: F) -> Result<Value, CallError>
where F: FnMut(Notification) -> Result<(), CallError> + Send {
    advance_expired(db, world, sde, identity.char_id, filetime_now(), dispatch).await?;
    business::current(db, identity.char_id, filetime_now()).await
}

#[derive(Clone, Copy)]
enum Action { Consume(i64), Install(i32), Remove(i32) }

async fn mutate<F>(identity: &Identity, db: &db::Db, world: &World, sde: &Arc<Sde>, action: Action, mut dispatch: F) -> Result<(), CallError>
where F: FnMut(Notification) -> Result<(), CallError> + Send {
    if identity.char_id <= 0 { return Err(notify_error(messages::expert_systems::INVALID)); }
    let fences = online::capture_online_fences(world, &[identity.char_id]).await;
    let armed = crate::services::combat::loaded::LoadedHolds::arm_online(world, &fences).await?;
    let _market = infinity_economy::market::lock().await;
    let captured = if let Action::Consume(item_id) = action {
        let item = infinity_service::items::load_items(db, sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(|| notify_error(messages::expert_systems::ITEM_NOT_FOUND))?;
        let endpoint = Endpoint { location: item.location_id, flag: item.flag_id };
        Some((Reachability::capture(identity, db, world, identity.system_id, &[endpoint]).await?,
            inventory::notifications::Audience::capture(identity, db, world, identity.system_id, &[endpoint]).await?))
    } else { None };
    let identity_fields = (identity.char_id, identity.ship_id, identity.corp_id, identity.station_id, identity.system_id);
    let sde = Arc::clone(sde);
    let _ships = world.lock_ships(&fences.ships().iter().map(|&(_, ship)| ship).collect::<Vec<_>>()).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock_online(world, armed).await?;
    let settlement = holds.settlement();
    holds.may_execute();
    let result = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
        let (char_id, ship_id, corp_id, station_id, system_id) = identity_fields;
        let identity = Identity { char_id, ship_id, corp_id, station_id, system_id };
        let sde = Arc::clone(&sde);
        let captured = captured.clone();
        let fences = fences.clone();
        let settlement = settlement.clone();
        Box::pin(async move {
            super::completion::settle_fitting_tx(tx, outbox, char_id, &settlement).await?;
            let now = filetime_now();
            let state = business::begin_tx(tx, outbox, &sde, char_id, now).await?;
            let type_id = match action {
                Action::Consume(item_id) => {
                    let (reachability, audience) = captured.as_ref().expect("consume capture");
                    let item = inventory::expert_systems::validate_and_consume(tx, &identity, &sde, reachability, audience, item_id, outbox).await?;
                    if infinity_service::inventory::is_cycle_cargo_flag(item.flag_id) {
                        settlement.refresh_cargo_on_commit(outbox);
                    }
                    item.type_id
                },
                Action::Install(type_id) | Action::Remove(type_id) => type_id,
            };
            business::finish_tx(tx, outbox, &sde, &fences, char_id, now, state, type_id, matches!(action, Action::Remove(_))).await
        })
    }, |value, outbox| std::future::ready({ let result = online::dispatch_entries(value, outbox, world, &mut dispatch); crate::scheduler::wake(); result })).await;
    holds.finish(db, world, result, &[]).await
}

pub(crate) async fn consume<F>(identity: &Identity, db: &db::Db, world: &World, sde: &Arc<Sde>, item_id: i64, dispatch: F) -> Result<(), CallError>
where F: FnMut(Notification) -> Result<(), CallError> + Send { mutate(identity, db, world, sde, Action::Consume(item_id), dispatch).await }

pub(crate) async fn remove<F>(identity: &Identity, db: &db::Db, world: &World, sde: &Arc<Sde>, type_id: i32, dispatch: F) -> Result<(), CallError>
where F: FnMut(Notification) -> Result<(), CallError> + Send { mutate(identity, db, world, sde, Action::Remove(type_id), dispatch).await }

pub(crate) async fn gm<F>(identity: &Identity, db: &db::Db, world: &World, sde: &Arc<Sde>, add: bool, type_id: i32, dispatch: F) -> Result<String, CallError>
where F: FnMut(Notification) -> Result<(), CallError> + Send {
    mutate(identity, db, world, sde, if add { Action::Install(type_id) } else { Action::Remove(type_id) }, dispatch).await?;
    Ok(if add { messages::gm::gm_expert_system_added(type_id) } else { messages::gm::gm_expert_system_removed(type_id) })
}

#[cfg(all(test, feature = "tests-skills"))] mod tests;
