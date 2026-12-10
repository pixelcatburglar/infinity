//! Native `keeper.ActivateAccelerationGate(itemID, violateSafetyTimer=1)`.
//! Restrictions and routes come from the bound package; range and fitting are
//! sampled in the current actor. The shared warp owner retains all movement
//! admission, and room activation waits for the real arrival callback.
use super::*;
use infinity_service::{call::user_error, identity::Identity};
use crate::space::system::warp::WarpDestination;

fn refused() -> CallError { notify_error(messages::exploration::GATE_UNAVAILABLE) }

pub(in crate::services::exploration) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "keeper" { return None; }
    Some(match call.method {
        "ActivateAccelerationGate" => activate(c, call).await,
        "GetCurrentDungeonForCharacter" => current(c).await,
        _ => return None,
    })
}

async fn activate(c: &mut Client, call: &Call<'_>) -> CallResult {
    let identity = Identity::from_session(&c.session);
    let system = identity.system_id.filter(|_| identity.station_id.is_none()).ok_or_else(refused)?;
    let ship = identity.ship_id.ok_or_else(refused)?;
    if call.args.len() != 1 { return Err(refused()); }
    let gate_id = call.args[0].as_int().filter(|id| *id > 0).ok_or_else(refused)?;
    let (site, room_id, gate_index) = {
        let state = state();
        state.sites.values().filter(|site| site.system == system)
            .find_map(|site| site.run.gates.iter().find(|(id, _, _)| *id == gate_id)
                .map(|(_, room, index)| (site.clone(), *room, *index))).ok_or_else(refused)?
    };
    let definition = definition(&site)?;
    if !instances::active(&site) { return Err(refused()); }
    let gate = definition.room(room_id).and_then(|room| room.gates.get(gate_index)).ok_or_else(refused)?;
    if gate.requires_clear && definition.waves.iter().any(|wave| wave.room == room_id && !site.run.cleared.contains(&wave.key)) {
        return Err(notify_error(messages::exploration::GATE_LOCKED));
    }
    let destination_room = gate.destination;
    let arrival = definition.room(destination_room).ok_or_else(refused)?.arrival;
    let point = std::array::from_fn(|axis| site.pos[axis] + arrival[axis]);
    let sde = c.sde.clone();
    c.world.with(system, move |actor| {
        let ball = actor.pilot_ball(identity.char_id).filter(|ball| ball.id == ship && ball.owner_id == identity.char_id).ok_or_else(refused)?;
        let hull = sde.types.get(ball.type_id).ok_or_else(refused)?;
        let hull_radius = ball.radius as f64;
        let gate = definition.room(room_id).and_then(|room| room.gates.get(gate_index)).ok_or_else(refused)?;
        let gate_ball = actor.ball(gate_id).ok_or_else(refused)?;
        let gate_radius = gate_ball.radius as f64;
        if !actor.visible_to(identity.char_id, gate_id) { return Err(refused()); }
        let position = actor.sample_position(ship).ok_or_else(refused)?;
        let gate_position = actor.sample_position(gate_id).ok_or_else(refused)?;
        if dist(position, gate_position) > gate.range + hull_radius + gate_radius {
            return Err(user_error(messages::MSG_DUN_GATE_TOO_FAR_AWAY, vec![("maxdist".into(), Value::Float(gate.range))]));
        }
        if (!gate.allowed_types.is_empty() && !gate.allowed_types.contains(&hull.type_id))
            || (!gate.allowed_groups.is_empty() && hull.group_id.is_none_or(|group| !gate.allowed_groups.contains(&group)))
            || (!gate.allowed_races.is_empty() && hull.race_id.is_none_or(|race| !gate.allowed_races.contains(&race))) {
            return Err(user_error(messages::MSG_DUN_SHIP_CANNOT_WARP, Vec::new()));
        }
        if gate.allowed_types.is_empty() && gate.allowed_races.is_empty()
            && hull.group_id.is_some_and(|group| gate.denied_ship_groups.contains(&group)) {
            return Err(user_error(messages::MSG_DUN_BLACKLIST_CANNOT_WARP, Vec::new()));
        }
        if !gate.denied_fitted_types.is_empty() {
            let denied = &gate.denied_fitted_types;
            if actor.resident_fit(ship, |fit, _| fit.dogma.nodes().iter().any(|(key, node)|
                matches!(key, infinity_dogma::Key::Module(_)) && denied.contains(&node.type_id))).ok_or_else(refused)? {
                return Err(user_error(messages::MSG_DUN_SHIP_CANNOT_WARP, Vec::new()));
            }
        }
        Ok(())
    }).await.ok_or_else(refused)??;
    let callback = super::super::landing::callback(&c.db, &c.world, c.login.user_id, identity.char_id, site.id, Some(destination_room))?;
    crate::services::ship::warp_destination(&identity, &c.db, &c.world, Some(system), None,
        WarpDestination::Exact(point), Some(callback), Value::Dict(Vec::new())).await
}

async fn current(c: &Client) -> CallResult {
    let identity = Identity::from_session(&c.session);
    let (Some(system), Some(ship)) = (identity.system_id, identity.ship_id) else { return Ok(Value::None) };
    let character = identity.char_id;
    let position = c.world.with(system, move |actor| {
        actor.pilot_ball(character).filter(|ball| ball.id == ship)?;
        actor.sample_position(ship)
    }).await.flatten();
    let Some(position) = position else { return Ok(Value::None) };
    let mut sites = system_sites(system);
    sites.sort_unstable_by_key(|site| site.id);
    for site in sites.into_iter().filter(|site| site.dungeon_id.is_some()) {
        let definition = definition(&site)?;
        if let Some(room) = definition.rooms.iter().find(|room| (0..3).all(|axis|
            position[axis] >= site.pos[axis] + room.bounds[0][axis] && position[axis] <= site.pos[axis] + room.bounds[1][axis])) {
            let instance = super::instances::identifier_for(&site);
            return Ok(Value::tuple([Value::Int(definition.id), Value::Int(room.id), instance, super::instances::values(&site, &definition)]));
        }
    }
    Ok(Value::None)
}
