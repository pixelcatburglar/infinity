//! Drone inventory identities, shared hull admission, space balls and item notices.
//! Restoration prepares positioned drones before the system actor starts; orders
//! and controller state are transient, and unsupported drone work is refused.
//! Restoration also carries each real owner's persistent GM NPC-ignore flag
//! from the positioned join into the prepared drone. Salvage cargo committed
//! to a drone stays durable: contact, return and scoop paths discover the
//! actual children inside their own transactions.

use std::sync::Arc;

use infinity_core::consts::{CATEGORY_DRONE, CATEGORY_SHIP, OWNER_UNOWNED};
use infinity_storage::dao::items::{drones, loading::ItemQuery, ship as ship_dao};
use {crate::db::Db, infinity_storage::Executor};
use infinity_sde::Sde;
use crate::services::{fit::{Fit}}; use infinity_service::call::{db_err, notify_error, CallError}; use infinity_service::items::load_items;
use infinity_dogma::Key;
use crate::space::drone::PreparedDrone;
pub(crate) mod launch;
pub(crate) mod returning;
pub(in crate::services::drones) mod cargo;
/// Lock and validate the currently selected hull before drone inventory changes.
pub(super) async fn prepare_ship(ex: &(impl Executor + ?Sized), sde: &Sde, owner: i64, ship: i64, system: i64) -> Result<(), CallError> {
    let unavailable = || notify_error(infinity_core::messages::drones::NOT_AVAILABLE);
    if !ship_dao::lock_reload_ship(ex, ship).await.map_err(db_err)? || infinity_storage::dao::characters::selection::ship_id(ex, owner).await.map_err(db_err)? != Some(ship) { return Err(unavailable()); }
    let hull = load_items(ex, sde, ItemQuery::Id(ship)).await.map_err(db_err)?.into_iter().next().ok_or_else(unavailable)?;
    if hull.owner_id != owner || hull.location_id != system || hull.category_id != i64::from(CATEGORY_SHIP) || !hull.singleton { return Err(unavailable()); }
    Ok(())
}


/// Transfer a live owned drone to neutral ownership without removing its ball.
pub(crate) async fn abandon(c: &mut crate::client::Client, id: i64) -> Result<(), CallError> {
    use crate::db::outbox::{dispatch_client, Outbox};
    use marshal::Value;

    let refuse = || notify_error(infinity_core::messages::drones::NOT_AVAILABLE);
    let owner = c.session.int("charid").ok_or_else(refuse)?;
    let system = c.session.int("solarsystemid").ok_or_else(refuse)?;
    let controller = c.world.with(system, move |s| s.drone(id).filter(|d|
        d.owner() == owner && s.ball(id).is_some()).map(|drone| drone.controller())).await.flatten().ok_or_else(refuse)?;
    let admission = c.world.admission(system).map_err(db_err)?;
    let market = infinity_economy::market::lock().await;
    let ship = c.session.int("shipid").ok_or_else(refuse)?;
    let ship_guards = c.world.lock_ships(&[ship, controller.unwrap_or(ship), id]).await;
    admission.check().map_err(db_err)?;
    let db = c.db.clone();
    let sde = c.sde.clone();
    let world = c.world.clone();
    let (outbox, task) = db.transaction(
        |tx, outbox: &mut Outbox| {
            let sde = sde.clone();
            Box::pin(async move {
                let item = load_items(tx, &sde, ItemQuery::Id(id)).await.map_err(db_err)?
                    .into_iter().next().ok_or_else(refuse)?;
                if item.owner_id != owner || item.location_id != system
                    || item.category_id != i64::from(CATEGORY_DRONE)
                    || !drones::abandon(tx, id, owner, system).await.map_err(db_err)? {
                    return Err(refuse());
                }
                infinity_service::items::notify_item_change(tx, &sde, outbox, id,
                    vec![(infinity_core::consts::IX_OWNER_ID, Value::Int(owner))]).await?;
                Ok(())
            })
        },
        |(), outbox| async move {
            let market = market;
            let task = tokio::spawn(async move {
                let _ship_guards = ship_guards;
                if world.with(system, move |s| {
                    if s.drone(id).is_some_and(|d| d.owner() == owner) { s.drone_abandoned(id); }
                }).await.is_none() {
                    match world.system_locked(system, &market).await {
                        Err(error) if error.downcast_ref::<crate::space::containment::ActorRetiring>().is_some() => return Err(CallError::Internal(error)),
                        Ok(()) => {
                            if world.with(system, move |s| {
                                if s.drone(id).is_some_and(|d| d.owner() == owner) { s.drone_abandoned(id); }
                            }).await.is_none() {
                                tracing::warn!(target: "infinity_server::services::drones::inventory", system, "system actor stopped during committed abandon restore");
                            }
                        }
                        Err(error) => tracing::warn!(target: "infinity_server::services::drones::inventory", system, %error, "failed to restore committed abandoned drone"),
                    }
                }
                Ok(())
            });
            Ok((outbox, task))
        },
    ).await?;
    let task = match task.await {
        Ok(result) => result,
        Err(error) => { tracing::warn!(target: "infinity_server::services::drones::inventory", system, %error, "committed drone abandon completion failed"); Ok(()) }
    };
    if let Err(error) = dispatch_client((), outbox, c) {
        tracing::warn!(target: "infinity_server::services::drones::inventory", system, ?error, "committed drone abandon notification failed");
    }
    task
}

/// Load positioned singleton identities without entering or constructing a world.
pub(crate) async fn restore_specs(db: &Db, sde: Arc<Sde>, system: i64) -> Result<Vec<PreparedDrone>, CallError> {
    let types: Vec<_> = sde.types.iter().filter(|data| data.category_id == Some(CATEGORY_DRONE)).map(|data| data.type_id).collect();
    let rows = drones::positioned(db, system, &types).await.map_err(db_err)?;
    let mut restored = Vec::with_capacity(rows.len());
    for row in rows {
        let (fit, key) = if row.owner_id == OWNER_UNOWNED {
            (Fit::for_space_type(sde.clone(), row.type_id, Vec::new()), Key::Ship)
        } else {
            crate::services::crimewatch::safety::prime(db, row.owner_id).await?;
            (Fit::drone(db, sde.clone(), row.owner_id, row.item_id).await?, Key::Drone(row.item_id))
        };
        let spec = super::worker::spec(&fit.dogma, key, row.type_id)?;
        let condition = crate::services::combat::prepare_condition_with_fit_key(db, row.item_id, &fit.dogma, key).await?;
        let corp = if row.owner_id == OWNER_UNOWNED { OWNER_UNOWNED } else {
            infinity_storage::dao::characters::crimewatch::corporation(db, row.owner_id).await.map_err(db_err)?
                .ok_or_else(|| CallError::Internal(anyhow::anyhow!("drone owner corporation missing")))?
        };
        let ball = crate::services::space_balls::owned_child(&fit.dogma, key, row.item_id, row.type_id, row.owner_id, (corp, -1), row.pos, condition.fractions().map(|v| v.clamp(0.0, 1.0)))?;
        restored.push(PreparedDrone { ball, spec, condition, fit, key, npc_ignored: row.npc_ignored });
    }
    Ok(restored)
}

#[cfg(all(test, feature = "tests-combat"))] mod tests;
