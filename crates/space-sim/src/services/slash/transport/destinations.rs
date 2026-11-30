//! GM destination resolution, shared by self transport and online-character shortcuts.
//! Mirrors GM menu destination forms from `slash_command.py`; reads startup map/NPC
//! identities, live World sessions, item ancestry and the bookmark USE authority.
//! Player structures and agents without an authoritative station or live ball refuse.
use super::{slash_error, Client, Destination, messages, TELEPORT_CLEARANCE, SYSTEM_CLEARANCE}; use infinity_service::call::{db_err, CallError};
use infinity_core::{consts::{CATEGORY_ORBITAL, CATEGORY_SOVEREIGNTY_STRUCTURE, CATEGORY_STARBASE, CATEGORY_STRUCTURE, GROUP_PLANET}, vector::V3};

/// Client `inventorycommon/const.py`: station, starbase, sovereignty, orbital
/// and structure categories. Static NPC stations are recognized before this guard.
const STRUCTURE_CATEGORIES: [i32; 5] = [3, CATEGORY_STARBASE, CATEGORY_SOVEREIGNTY_STRUCTURE, CATEGORY_ORBITAL, CATEGORY_STRUCTURE];

pub(super) struct Resolved {
    pub destination: Destination,
    anchor: Option<V3>,
}

impl Resolved {
    fn station(id: i64) -> Self { Self { destination: Destination::Station(id), anchor: None } }
    fn point(system: i64, position: V3) -> Self {
        Self { destination: Destination::Space { system, position }, anchor: Some(position) }
    }
    fn nearby(system: i64, anchor: V3, clearance: f64) -> Self {
        Self { destination: Destination::Space { system, position: [anchor[0] + clearance, anchor[1], anchor[2]] }, anchor: Some(anchor) }
    }
    pub(super) fn offset(self, offset: V3) -> Result<Destination, CallError> {
        let Some(anchor) = self.anchor else { return Err(refused(messages::gm::GM_TRANSPORT_NO_ANCHOR)); };
        let Destination::Space { system, .. } = self.destination else { return Err(refused(messages::gm::GM_TRANSPORT_NO_ANCHOR)); };
        let position = std::array::from_fn(|i| anchor[i] + offset[i]);
        if !position.iter().all(|v| v.is_finite()) { return Err(refused(messages::gm::GM_TELEPORT_USAGE)); }
        Ok(Destination::Space { system, position })
    }
}

fn refused(text: &str) -> CallError { slash_error(text.into()) }
fn missing(id: i64) -> CallError { slash_error(messages::gm::gm_target_not_found(id)) }

pub(super) fn structure(c: &Client, type_id: i32) -> Result<(), CallError> {
    if c.sde.types.get(type_id).and_then(|ty| ty.category_id).is_some_and(|category| STRUCTURE_CATEGORIES.contains(&category)) {
        return Err(refused(messages::gm::GM_TRANSPORT_STRUCTURE_UNSUPPORTED));
    }
    Ok(())
}

/// `/tele` and `/tr` use the same online identity fence and sampled actor lookup.
/// Self anchors do not add clearance: a bare offset is relative to the moved hull.
pub(super) async fn online(c: &Client, character: i64, clearance: bool) -> Result<Resolved, CallError> {
    let expected = c.world.online_session(character).ok_or_else(|| refused(messages::gm::GM_TRANSPORT_TARGET_OFFLINE))?;
    let resolved = if let Some(station) = expected.station_id {
        crate::services::ship::transport::station::resolve(&c.sde, station)?;
        Resolved::station(station)
    } else {
        let system = expected.system_id.filter(|&id| c.sde.map.system(id).is_some()).ok_or_else(|| refused(messages::gm::GM_TRANSPORT_CONFLICT))?;
        let actor_session = expected.clone();
        let (position, radius) = c.world.with(system, move |s| {
            if !s.combat_session_current(character, Some(&actor_session)) { return None; }
            let ball = s.pilot_ball(character).filter(|ball| Some(ball.id) == actor_session.ship_id)?;
            Some((s.sample_position(ball.id)?, ball.radius))
        }).await.flatten().ok_or_else(|| refused(messages::gm::GM_TRANSPORT_CONFLICT))?;
        if clearance { Resolved::nearby(system, position, f64::from(radius) + TELEPORT_CLEARANCE) }
        else { Resolved::point(system, position) }
    };
    if c.world.online_session(character).as_ref() != Some(&expected) { return Err(refused(messages::gm::GM_TRANSPORT_CONFLICT)); }
    Ok(resolved)
}

pub(super) fn point(c: &Client, position: V3) -> Result<Resolved, CallError> {
    let system = super::super::args::current_system(&c.session)
        .filter(|&id| c.sde.map.system(id).is_some()).ok_or_else(|| refused(messages::gm::GM_TRANSPORT_CONFLICT))?;
    Ok(Resolved::point(system, position))
}

async fn live(c: &Client, system: i64, id: i64) -> Result<Option<Resolved>, CallError> {
    let ball = c.world.with(system, move |s| {
        let ball = s.ball(id)?;
        Some((s.sample_position(id)?, ball.radius, ball.type_id))
    }).await.flatten();
    let Some((position, radius, type_id)) = ball else { return Ok(None); };
    structure(c, type_id)?;
    Ok(Some(Resolved::nearby(system, position, f64::from(radius) + TELEPORT_CLEARANCE)))
}

fn world(c: &Client, id: i64) -> Result<Option<Resolved>, CallError> {
    if c.sde.map.station(id).is_some() { return Ok(Some(Resolved::station(id))); }
    if c.sde.map.system(id).is_some() {
        let priority = c.sde.map.celestials(id).map(|p| (p.group_id.is_none(), p.group_id == Some(i64::from(GROUP_PLANET)))).max();
        let candidates = || c.sde.map.celestials(id).filter(|p| Some((p.group_id.is_none(), p.group_id == Some(i64::from(GROUP_PLANET)))) == priority);
        let count = candidates().count();
        let p = candidates().nth((crate::services::rand01() * count as f64) as usize).ok_or_else(|| slash_error(messages::gm::gm_unknown_system(id)))?;
        return Ok(Some(Resolved::nearby(id, [p.x.expect("celestial x"), p.y.expect("celestial y"), p.z.expect("celestial z")], f64::from(c.sde.celestial_radius(p)) + SYSTEM_CLEARANCE)));
    }
    if let Some(p) = c.sde.map.celestial(id) {
        if let Some(type_id) = p.type_id.and_then(|id| i32::try_from(id).ok()) { structure(c, type_id)?; }
        return Ok(Some(Resolved::nearby(p.solar_system_id.expect("celestial system"), [p.x.expect("celestial x"), p.y.expect("celestial y"), p.z.expect("celestial z")], f64::from(c.sde.celestial_radius(p)) + TELEPORT_CLEARANCE)));
    }
    Ok(None)
}

/// No bookmark fallback within an item's ancestry: a dangling/cyclic chain refuses.
async fn item(c: &Client, id: i64) -> Result<Option<Resolved>, CallError> {
    let lineage = infinity_storage::dao::items::deliveries::ancestry(&c.db, id).await.map_err(db_err)?;
    if lineage.is_empty() { return Ok(None); }
    let mut current = id;
    for _ in 0..lineage.len() {
        let ancestor = lineage.iter().find(|row| row.item_id == current).ok_or_else(|| missing(id))?;
        structure(c, ancestor.type_id)?;
        if c.world.online_session(ancestor.owner_id).is_some_and(|session| session.ship_id == Some(ancestor.item_id)) {
            return online(c, ancestor.owner_id, true).await.map(Some);
        }
        if c.sde.map.system(ancestor.location_id).is_some() {
            if let Some(at) = live(c, ancestor.location_id, ancestor.item_id).await? { return Ok(Some(at)); }
            let pos = infinity_storage::dao::items::social::position(&c.db, ancestor.item_id).await.map_err(db_err)?.ok_or_else(|| missing(id))?;
            let position = [pos.x, pos.y, pos.z];
            if pos.location_id != ancestor.location_id || !position.iter().all(|v| v.is_finite()) { return Err(missing(id)); }
            return Ok(Some(Resolved::nearby(pos.location_id, position, TELEPORT_CLEARANCE)));
        }
        if let Some(at) = world(c, ancestor.location_id)? { return Ok(Some(at)); }
        current = ancestor.location_id;
    }
    Err(missing(id))
}

async fn object(c: &Client, id: i64) -> Result<Option<Resolved>, CallError> {
    if let Some(at) = world(c, id)? { return Ok(Some(at)); }
    if c.world.online_session(id).is_some() { return online(c, id, true).await.map(Some); }
    if let Some(system) = c.session.int("solarsystemid") {
        if let Some(at) = live(c, system, id).await? { return Ok(Some(at)); }
    }
    // Characters retain the existing offline destination lookup, never movement authority.
    if let Some(character) = infinity_storage::dao::characters::ship::current(&c.db, id).await.map_err(db_err)? {
        if let Some(station) = character.station { return world(c, station)?.map(Some).ok_or_else(|| missing(id)); }
        return item(c, character.ship.ok_or_else(|| missing(id))?).await?.map(Some).ok_or_else(|| missing(id));
    }
    item(c, id).await
}

pub(super) async fn bookmark(c: &Client, id: i64) -> Result<Resolved, CallError> {
    let authorized = infinity_social::bookmarks::navigation::authorized_record(&c.db, c.session.int("charid"), id).await?;
    if let Some(item) = authorized.item_id { return object(c, item).await?.ok_or_else(|| missing(item)); }
    let point = infinity_social::bookmarks::navigation::stored_destination(&c.sde, &authorized)?;
    Ok(Resolved::point(point.system, point.pos))
}

pub(super) async fn id(c: &Client, id: i64) -> Result<Resolved, CallError> {
    if let Some(at) = object(c, id).await? { return Ok(at); }
    if let Some(agent) = crate::services::missions::agent(id) {
        if agent.station_id > 0 {
            crate::services::ship::transport::station::resolve(&c.sde, agent.station_id)?;
            return Ok(Resolved::station(agent.station_id));
        }
        if c.sde.map.system(agent.system_id).is_some() {
            if let Some(at) = live(c, agent.system_id, id).await? { return Ok(at); }
        }
        return Err(refused(messages::gm::GM_TRANSPORT_AGENT_NO_LOCATION));
    }
    bookmark(c, id).await
}

pub(super) async fn location(c: &Client, text: &str) -> Result<Resolved, CallError> {
    if text.eq_ignore_ascii_case("me") {
        return online(c, c.session.int("charid").ok_or_else(|| refused(messages::gm::GM_TRANSPORT_NO_SHIP))?, false).await;
    }
    if let Ok(value) = text.parse::<i64>() { return id(c, value).await; }
    let location = c.sde.map.find_location(text).map_err(|_| refused(messages::gm::GM_TRANSPORT_AMBIGUOUS_DESTINATION))?;
    let characters = infinity_storage::dao::characters::lookup::search(&c.db, text, true).await.map_err(db_err)?;
    let mut ids: Vec<_> = characters.into_iter().map(|row| row.id).collect();
    if let Some(location) = location { ids.push(location); }
    ids.sort_unstable(); ids.dedup();
    match ids.as_slice() {
        [value] => id(c, *value).await,
        [] => Err(refused(messages::gm::GM_TRANSPORT_DESTINATION_NOT_FOUND)),
        _ => Err(refused(messages::gm::GM_TRANSPORT_AMBIGUOUS_DESTINATION)),
    }
}
