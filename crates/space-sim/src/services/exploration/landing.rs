//! Actual warp-exit admission into the single compiled dungeon consumer. A
//! cancelled or partial warp never activates a room. Durable object and resource
//! facts commit together before the scene is published.
use super::*;
use crate::space::system::warp_arrival::ArrivalCallback;

pub(super) async fn arrive(db: &Db, world: &Arc<World>, user: i64, system: i64, site_id: i64) -> Result<(), CallError> {
    if !state().sites.get(&site_id).is_some_and(|site| site.system == system && site.dungeon_id.is_some()) { return Ok(()); }
    info!(target: "infinity_server::services::exploration", user, site_id, "actual dungeon arrival");
    dungeons::arrive(db, world, site_id, None).await
}

pub(super) fn callback(db: &Db, world: &Arc<World>, user: i64, character: i64, site_id: i64,
    destination: Option<i64>) -> Result<ArrivalCallback, CallError> {
    let site = state().sites.get(&site_id).cloned().ok_or_else(|| CallError::Internal(anyhow::anyhow!("arrival site disappeared")))?;
    let definition = dungeons::definition(&site)?;
    let room = destination.unwrap_or(definition.entry);
    let point = definition.room(room).ok_or_else(|| CallError::Internal(anyhow::anyhow!("arrival room disappeared")))?.arrival;
    let position = std::array::from_fn(|axis| site.pos[axis] + point[axis]);
    let dungeon = definition.id;
    let (db, weak) = (db.clone(), Arc::downgrade(world));
    Ok(Box::new(move |actor| {
        let live = state().sites.get(&site_id).cloned();
        let Some(live) = live.filter(dungeons::instances::active) else { return };
        if live.run.instance.is_some() {
            let Some(actual) = actor.pilot_ball(character).and_then(|ball| actor.sample_position(ball.id)) else { return };
            let Some(bounds) = definition.room(room).map(|room| room.bounds) else { return };
            if !(0..3).all(|axis| actual[axis] >= live.pos[axis] + bounds[0][axis]
                && actual[axis] <= live.pos[axis] + bounds[1][axis]) { return; }
        }
        let identifier = dungeons::instances::identifier_for(&live);
        let values = dungeons::instances::values(&live, &definition);
        let occurred_at = filetime_now();
        actor.notify_pilot(character, "OnEnteringDungeonRoom", vec![
            Value::Int(dungeon), Value::Int(room), pos_value(position), identifier, values,
        ]);
        actor.defer(async move {
            let Some(world) = weak.upgrade() else { return };
            let result = async {
                if destination.is_none() {
                    db.transaction(
                        |tx, outbox: &mut Outbox<()>| {
                            let site = site.clone();
                            Box::pin(async move {
                                if infinity_storage::dao::exploration::lock_site(tx, site_id).await.map_err(db_err)?.is_some() {
                                    outbox.event(crate::lua::events::GameEvent::ExplorationSiteEntered {
                                        char_id: character, site_id, dungeon_type: dungeon, archetype: site.archetype,
                                        system_id: site.system, occurred_at,
                                    });
                                }
                                Ok::<(), CallError>(())
                            })
                        },
                        |(), outbox| async {
                            for effect in outbox.into_entries() {
                                if let Effect::Notification(notification) = effect { notification.dispatch(&world, None)?; }
                            }
                            Ok(())
                        },
                    ).await?;
                    arrive(&db, &world, user, site.system, site_id).await
                } else {
                    dungeons::arrive(&db, &world, site_id, Some(room)).await
                }
            }.await;
            if let Err(error) = result {
                warn!(target: "infinity_server::services::exploration", site_id, "dungeon arrival: {}", err_text(error));
            }
        });
    }))
}

#[cfg(all(test, feature = "tests-content"))] pub(in crate::services::exploration) mod tests;
