//! Persistent server-placed space-agent scenes for agentContentPiece and journal links.
//! SDE supplies identity/type; game.space_agent_scenes fixes the shared anchor and
//! game.space_agent_locations fixes each entity. Retail dungeon layouts and space
//! cargo delivery are not reconstructed. No scene is published before COMMIT.
use super::{Agent, Client};
use infinity_core::{consts::GROUP_PLANET, messages::missions as text, vector::V3};
use infinity_service::call::{notify_error, CallError, CallResult};
use infinity_storage::dao::space_agents::{self, Location, SceneKey};
use marshal::Value;

fn position_error() -> CallError { notify_error(text::SPACE_AGENT_POSITION) }

fn clear(sde: &infinity_sde::Sde, system: i64, pos: V3, margin: f64) -> bool {
    pos.iter().all(|n| n.is_finite()) && sde.map.celestials(system).all(|body| {
        let (Some(x), Some(y), Some(z)) = (body.x, body.y, body.z) else { return false };
        let distance = crate::space::dist(pos, [x, y, z]);
        distance.is_finite() && distance > f64::from(sde.celestial_radius(body)) + margin
    })
}

/// Resolve and publish the one committed location; callers need not have a mission.
pub(super) async fn ensure(c: &Client, agent: &Agent) -> Result<Location, CallError> {
    let projected = c.sde.agents_in_space.get(agent.id).ok_or_else(|| notify_error(text::SPACE_AGENT_REQUIRED))?;
    if c.sde.map.station(agent.station_id).is_some() { return Err(notify_error(text::SPACE_AGENT_REQUIRED)); }
    let system = projected.solar_system_id;
    if let Some(location) = space_agents::get(&c.db, agent.id).await? {
        validate(c, &location, system)?;
        c.world.ensure_space_agent(&location).await?;
        return Ok(location);
    }
    let key = SceneKey { solar_system_id: system, dungeon_id: projected.dungeon_id, spawn_point_id: projected.spawn_point_id };
    let distance = infinity_config::game().missions.site_distance_m;
    let candidate = if let Some(scene) = space_agents::scene(&c.db, key).await? {
        scene.pos
    } else {
        // site_position relies on complete planet coordinates in the loaded SDE.
        if c.sde.map.celestials(system).filter(|p| p.group_id == Some(i64::from(GROUP_PLANET)))
            .any(|p| [p.x, p.y, p.z].iter().any(|n| !n.is_some_and(f64::is_finite))) {
            return Err(position_error());
        }
        let (center, _) = crate::services::site_position(&c.sde, system).ok_or_else(position_error)?;
        let planet = c.sde.map.celestials(system).find(|p| p.group_id == Some(i64::from(GROUP_PLANET)) && [p.x, p.y, p.z] == center.map(Some)).ok_or_else(position_error)?;
        crate::services::off_surface(center, f64::from(c.sde.celestial_radius(planet)), distance)
    };
    if !distance.is_finite() || distance <= 0.0 || !clear(&c.sde, system, candidate, 0.0) { return Err(position_error()); }
    let mut offset = 0.0;
    let mut previous = 0.0;
    let mut radius = 0.0;
    for member in c.sde.agents_in_space.in_system(system)
        .filter(|a| a.dungeon_id == key.dungeon_id && a.spawn_point_id == key.spawn_point_id) {
        let next = crate::space::agents::radius(&c.sde, member.type_id)?;
        if previous > 0.0 { offset += previous + next + distance; }
        if member.agent_id == agent.id { radius = next; break; }
        previous = next;
    }
    if radius <= 0.0 || !offset.is_finite() { return Err(position_error()); }
    let sde = c.sde.clone();
    let id = agent.id;
    let location = c.db.transaction(|tx, _: &mut crate::db::outbox::Outbox| {
        let sde = sde.clone();
        Box::pin(async move {
            let scene = space_agents::ensure_scene(tx, key, candidate).await?;
            let nearest = sde.map.celestials(system).min_by(|a, b| {
                let ad = crate::space::dist(scene.pos, [a.x.unwrap_or(f64::NAN), a.y.unwrap_or(f64::NAN), a.z.unwrap_or(f64::NAN)]);
                let bd = crate::space::dist(scene.pos, [b.x.unwrap_or(f64::NAN), b.y.unwrap_or(f64::NAN), b.z.unwrap_or(f64::NAN)]);
                ad.total_cmp(&bd)
            }).ok_or_else(position_error)?;
            let center = [nearest.x.ok_or_else(position_error)?, nearest.y.ok_or_else(position_error)?, nearest.z.ok_or_else(position_error)?];
            let direction = crate::space::sub(scene.pos, center);
            let length = crate::space::dist(scene.pos, center);
            if !length.is_finite() || length <= 0.0 { return Err(position_error()); }
            let pos = crate::space::add(scene.pos, crate::space::scale(direction, offset / length));
            if !clear(&sde, system, pos, radius) { return Err(position_error()); }
            Ok::<_, CallError>(space_agents::insert_if_absent(tx, id, system, pos).await?)
        })
    }, |location, _| async { Ok(location) }).await?;
    validate(c, &location, system)?;
    c.world.ensure_space_agent(&location).await?;
    Ok(location)
}

fn validate(c: &Client, location: &Location, system: i64) -> Result<(), CallError> {
    if location.solar_system_id != system || !clear(&c.sde, system, location.pos, 0.0) { return Err(position_error()); }
    Ok(())
}

pub(super) async fn warp(c: &mut Client, agent: &Agent, range: f64, order: Option<crate::services::fleets::warp::Order>) -> CallResult {
    let projected = c.sde.agents_in_space.get(agent.id).ok_or_else(|| notify_error(text::SPACE_AGENT_REQUIRED))?;
    if agent.station_id > 0 { return Err(notify_error(text::SPACE_AGENT_REQUIRED)); }
    if c.session.int("charid").filter(|id| *id > 0).is_none() || c.session.int("stationid").filter(|id| *id > 0).is_some()
        || c.session.int("shipid").filter(|id| *id > 0).is_none() { return Err(notify_error(text::SPACE_AGENT_PILOT)); }
    let system = projected.solar_system_id;
    if c.session.int("solarsystemid") != Some(system) { return Err(notify_error(text::SPACE_AGENT_SYSTEM)); }
    let me = c.session.int("charid").unwrap_or(0);
    let ship = c.session.int("shipid").unwrap_or(0);
    if !c.world.with(system, move |s| s.pilot_ball(me).is_some_and(|b| b.id == ship)).await.unwrap_or(false) {
        return Err(notify_error(text::SPACE_AGENT_PILOT));
    }
    let location = ensure(c, agent).await?;
    let radius = crate::space::agents::radius(&c.sde, projected.type_id)?;
    crate::services::ship::warp_destination(&infinity_service::identity::Identity::from_session(&c.session), &c.db, &c.world, Some(system), order,
        crate::space::system::warp::WarpDestination::Ordinary { point: location.pos, object_radius: Some(radius), min_range: range }, None,
        Value::dict([("celestialID", Value::Int(location.item_id))])).await
}
