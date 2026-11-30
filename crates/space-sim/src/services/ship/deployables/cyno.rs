//! Published mobile cynosural admission at the shared cargo Drop boundary.
//! Uses startup components, shared skill admission, optional live fleet grants
//! and one actor position sample. Dungeon and upper-domain jammers remain separate.
use infinity_service::{call::{db_err, CallError}, identity::Identity};
use infinity_core::consts::{dogma::ATTR_RADIUS, GROUP_CONTROL_TOWER, GROUP_STARGATE, GROUP_STATION, KNOWN_SPACE_SYSTEM_START, WORMHOLE_SYSTEM_START, TYPE_ESS};
use crate::{space::World, services::fleets::deployable_beacons};
use std::sync::Arc;

/// SDE mapRegions: Pochven, excluded by deploy.disallowInTriglavianSpace.
const REGION_POCHVEN: i64 = 10000070;

pub(super) async fn admit(db: &crate::db::Db, world: &Arc<World>, sde: &infinity_sde::Sde, identity: &Identity, source_type: i32, definition: &infinity_sde::space_components::cyno::CynoDefinition) -> Result<(Option<deployable_beacons::DeploymentFleet>, [f64; 3]), CallError> {
    let refused = super::operations::refused;
    let system = identity.system_id.ok_or_else(refused)?;
    let ship = identity.ship_id.ok_or_else(refused)?;
    let map = sde.map.system(system).ok_or_else(refused)?;
    let security = map.security.filter(|value| value.is_finite()).ok_or_else(refused)?;
    let region = map.region_id.ok_or_else(refused)?;
    if system < KNOWN_SPACE_SYSTEM_START
        || (definition.disallow_in_wormhole && system >= WORMHOLE_SYSTEM_START)
        || security > definition.max_security
        || (definition.disallow_in_triglavian && region == REGION_POCHVEN) { return Err(refused()); }
    let fleet = if definition.requires_fleet {
        Some(deployable_beacons::capture(identity.char_id).ok_or_else(refused)?)
    } else { None };
    let ty = sde.types.get(source_type).ok_or_else(refused)?;
    let levels = infinity_storage::dao::skills::levels::levels(db, identity.char_id).await.map_err(db_err)?;
    if !super::operations::skills_allow(ty, &levels) { return Err(refused()); }
    let radius = ty.fit_attribute(ATTR_RADIUS).filter(|radius| radius.is_finite() && *radius > 0.0).ok_or_else(refused)?;
    let group = ty.group_id.ok_or_else(refused)?;
    let (range, own_group, tower, ess, gate, station) = (definition.deploy_range_m, definition.own_group_m,
        definition.control_tower_m, definition.ess_m, definition.stargate_m, definition.station_m);
    let blocked = definition.disallow_if_cyno_blocked;
    let dungeon_blocked = definition.disallow_in_warp_disrupted_dungeon;
    let position = world.with(system, move |actor| {
        if blocked && actor.cyno_suppressed(ship) { return None; }
        let position = actor.component_drop_position(ship, radius, range,
            &[(group, own_group), (GROUP_CONTROL_TOWER, tower), (GROUP_STARGATE, gate), (GROUP_STATION as i32, station)], &[(TYPE_ESS, ess)])?;
        if dungeon_blocked && actor.dungeon_restricts_deployment(position) { return None; }
        Some(position)
    }).await.flatten().ok_or_else(refused)?;
    Ok((fleet, position))
}

/// Native jammer-icon query for the actual querying pilot, never a system-wide flag.
pub(crate) async fn dispatch(c: &mut crate::client::Client, call: &infinity_service::call::Call<'_>) -> Option<infinity_service::call::CallResult> {
    if !matches!((call.service, call.method), ("beyonce" | "sovDashboard", "GetCynoJammerState")) { return None; }
    let identity = Identity::from_session(&c.session);
    let state = match (identity.system_id, identity.ship_id) {
        (Some(system), Some(ship)) => c.world.with(system, move |actor| {
            if actor.pilot_ball(identity.char_id).is_none_or(|ball| ball.id != ship) { return None; }
            actor.cyno_jammer_state(ship)
        }).await.flatten(),
        _ => None,
    };
    Some(Ok(state.map(marshal::Value::Int).unwrap_or(marshal::Value::None)))
}
