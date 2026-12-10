//! Persistent space-agent scene balls consumed by michelle and menusvc.
//! Identity/geometry come from SDE and committed game.space_agent_locations.
//! These rigid objects have no combat record, brain, loot or inventory row;
//! they cannot be destroyed or salvaged and do not implement agent missions.
use super::*;
use anyhow::{ensure, Context};
use infinity_storage::dao::space_agents::Location;

/// Use the same rounded collision radius in placement, warp and Destiny.
pub(crate) fn radius(sde: &Sde, type_id: i32) -> Result<f64> {
    let radius = sde.types.get(type_id).and_then(|ty| ty.radius).context("missing space-agent type radius")?;
    let rounded = radius as f32;
    ensure!(rounded.is_finite() && rounded > 0.0, "invalid space-agent radius");
    Ok(f64::from(rounded))
}

pub(super) fn ball(sde: &Sde, location: &Location) -> Result<Ball> {
    let agent = sde.agents_in_space.get(location.agent_id).context("missing space-agent projection")?;
    ensure!(location.solar_system_id == agent.solar_system_id && location.pos.iter().all(|n| n.is_finite()), "invalid persisted space-agent location");
    let radius = radius(sde, agent.type_id)? as f32;
    let owner = crate::services::missions::agent(agent.agent_id).map(|a| a.corp_id).filter(|id| *id > 0)
        .unwrap_or(crate::services::missions::GENERIC_NPC_CORP);
    let pos = location.pos;
    Ok(Ball { id: location.item_id, type_id: agent.type_id, owner_id: owner, corp_id: owner, alliance_id: -1,
        char_id: None, signature_radius: None, mode: MODE_RIGID, radius, mass: CELESTIAL_STATIC_MASS,
        max_vel: 0.0, agility: 1.0, speed_fraction: 0.0, pos, vel: V3::default(), old_pos: pos, old_vel: V3::default(),
        segment_acceleration: None, goto: V3::default(), follow_id: 0, follow_range: 0.0,
        free: false, global: false, massive: true, interactive: false, warp: WarpState::default(),
        last_ms: 0, interpolation_anchor_ms: 0, effect_stamp: 0, cloak: 0, cloak_until: 0,
        health: [1.0; 3], launcher: 0, slim: Vec::new() })
}

impl World {
    /// After commit, admit a scene entity once by its durable item identity.
    pub(crate) async fn ensure_space_agent(&self, location: &Location) -> Result<f64> {
        let ball = ball(&self.sde, location)?;
        let radius = f64::from(ball.radius);
        self.system(location.solar_system_id).await?;
        self.with(location.solar_system_id, move |system| {
            if !system.contains(ball.id) { system.insert(ball); }
        }).await.context("space-agent system unavailable")?;
        Ok(radius)
    }
}
