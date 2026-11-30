//! Physical mining intents use system-owned asteroid identity and post-contact extraction.
use std::sync::Arc;
use crate::db::Db;
use crate::services::{mining}; use infinity_service::call::CallError;
use crate::space::{dist, drone::{DroneOrder, DroneSnapshot}, World};

pub(crate) async fn finish_cycle(_db: &Db, world: &Arc<World>, system: i64, drone: DroneSnapshot, target: i64, values: [f64; 5]) -> Result<(), CallError> {
    let sde = world.sde().clone();
    let range = drone.record.spec.optimal_range.max(0.0);
    let id = drone.id();
    let generation = drone.order_generation();
    world.with(system, move |s| {
        let Some(type_id) = s.rock_type(target) else {
            s.drone_idle(id, generation);
            return Ok(());
        };
        let volume = sde.types.get(type_id).ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing type {type_id}")))?.volume.unwrap_or(1.0).max(0.01);
        if !s.drone_valid(id, target, generation) || !matches!(s.drone(id).map(|d| d.order()), Some(DroneOrder::Mine(t)) if t == target) { return Ok(()); }
        let Some((source, rock)) = s.ball(id).zip(s.ball(target)) else { return Ok(()) };
        let Some((a, b)) = s.sample_position(id).zip(s.sample_position(target)) else { return Ok(()) };
        if dist(a, b) - f64::from(source.radius) - f64::from(rock.radius) > range { return Ok(()); }
        let pending = mining::yield_intent(values, target, type_id, volume);
        s.drone_pending(id, generation, pending);
        Ok(())
    }).await.unwrap_or(Ok(()))
}

