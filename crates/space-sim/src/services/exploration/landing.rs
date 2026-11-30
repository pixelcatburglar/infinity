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
        actor.notify_pilot(character, "OnEnteringDungeonRoom", vec![
            Value::Int(dungeon), Value::Int(room), pos_value(position), Value::Int(site_id), Value::Dict(Vec::new()),
        ]);
        actor.defer(async move {
            let Some(world) = weak.upgrade() else { return };
            let result = if destination.is_some() { dungeons::arrive(&db, &world, site_id, Some(room)).await }
                else { arrive(&db, &world, user, site.system, site_id).await };
            if let Err(error) = result {
                warn!(target: "infinity_server::services::exploration", site_id, "dungeon arrival: {}", err_text(error));
            }
        });
    }))
}

#[cfg(all(test, feature = "tests-content"))] mod tests;
