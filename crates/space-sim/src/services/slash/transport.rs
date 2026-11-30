//! GM transport target parsing and destination resolution. The client forwards
//! raw commands through `chat/client/slash_command.py`.
//! `/tr [me|characterID|entityID]` accepts locations, finite metre coordinates,
//! offsets and authorized bookmarks. `/dock` uses the saved home NPC station;
//! `/solar` resolves a unique system name; `/tele` follows an online character.
//! Static destinations come from startup data, live locations from World,
//! and item ancestry and bookmark authority from their shared services.
//! All movement uses ship transport. Other pilots run on their actual idle
//! connection owner; dynamic roots move in place within the current system.
//! Player structures remain unsupported; station arrival is always true docking.

use super::{slash_error, Client}; use infinity_service::call::{db_err, CallError};
use infinity_core::messages;
use crate::services::ship::transport::{relocate, Destination};

mod parser;
mod destinations;

/// Server design: clearance in metres when teleporting to an item.
const TELEPORT_CLEARANCE: f64 = 5000.0;
/// Server design: clearance in metres when arriving next to a system celestial.
const SYSTEM_CLEARANCE: f64 = 100_000.0;

/// Numeric source IDs precede a destination; a bare ID remains self transport.
/// Retain the legacy destination-plus-offset shortcut for stored cargo items.
pub(super) async fn command(c: &mut Client, args: &[String]) -> Result<String, CallError> {
    let mut target = None;
    let mut source_ball = None;
    let mut words = args;
    let raw_coordinates = args.len() == 3 && args.iter().all(|word| word.parse::<f64>().is_ok());
    if args.len() > 1 && !raw_coordinates && !args[1].eq_ignore_ascii_case("noblock") {
        if let Some(id) = args[0].parse::<i64>().ok().filter(|id| *id > 0) {
            let system = super::args::current_system(&c.session);
            source_ball = if let Some(system) = system {
                c.world.with(system, move |s| {
                    let ball = s.ball(id)?;
                    let (pilot, type_id) = (ball.char_id, ball.type_id);
                    Some((system, pilot, type_id, s.capture_ball(id)?))
                }).await.flatten()
            } else { None };
            let online = c.world.online_session(id).or_else(|| source_ball.and_then(|(_, pilot, _, _)| pilot).and_then(|pilot| c.world.online_session(pilot)));
            let legacy_offset = args[1].split_once('=').is_some_and(|(tag, _)| tag.eq_ignore_ascii_case("offset"))
                && online.is_none() && (source_ball.is_none()
                    || c.sde.map.celestial(id).is_some() || c.sde.map.station(id).is_some());
            if legacy_offset && c.sde.map.celestial(id).is_none()
                && c.sde.map.station(id).is_none() && c.sde.map.system(id).is_none() {
                let lineage = infinity_storage::dao::items::deliveries::ancestry(&c.db, id).await.map_err(db_err)?;
                if lineage.iter().find(|item| item.item_id == id).is_some_and(|item| c.sde.map.system(item.location_id).is_some()) {
                    return Err(slash_error(messages::gm::GM_TRANSPORT_ENTITY_REFUSED.into()));
                }
            }
            if !legacy_offset {
                if online.is_none() && (source_ball.is_none()
                    || c.sde.map.celestial(id).is_some() || c.sde.map.station(id).is_some())
                {
                    return Err(slash_error(messages::gm::GM_TRANSPORT_ENTITY_REFUSED.into()));
                }
                if let Some((_, None, type_id, _)) = source_ball { destinations::structure(c, type_id)?; }
                if source_ball.is_some_and(|(_, pilot, _, _)| pilot.is_some())
                    && online.as_ref().is_none_or(|session| session.ship_id != Some(id)) {
                    return Err(slash_error(messages::gm::GM_TRANSPORT_CONFLICT.into()));
                }
                target = Some((id, online));
                words = &args[1..];
            }
        }
    }
    let request = parser::parse(words)?;
    let resolved = match request.base {
        parser::Base::Location(text) => destinations::location(c, &text).await?,
        parser::Base::Bookmark(id) => destinations::bookmark(c, id).await?,
        parser::Base::Position(position) => destinations::point(c, position)?,
        parser::Base::SelfPosition => {
            if let Some((id, online)) = &target {
                if let Some(online) = online {
                    destinations::online(c, online.character_id, false).await?
                } else {
                    let system = source_ball.ok_or_else(|| slash_error(messages::gm::GM_TRANSPORT_ENTITY_REFUSED.into()))?.0;
                    let id = *id;
                    let position = c.world.with(system, move |s| s.sample_position(id)).await.flatten()
                        .ok_or_else(|| slash_error(messages::gm::GM_TRANSPORT_ENTITY_REFUSED.into()))?;
                    destinations::point(c, position)?
                }
            } else {
                let character = c.session.int("charid").ok_or_else(|| slash_error(messages::gm::GM_TRANSPORT_NO_SHIP.into()))?;
                destinations::online(c, character, false).await?
            }
        }
    };
    let destination = match request.offset {
        Some(offset) => resolved.offset(offset)?,
        None => resolved.destination,
    };
    match target {
        Some((_, Some(expected))) if Some(expected.character_id) != c.session.int("charid") => {
            crate::services::ship::transport::other(c, expected, destination).await?;
        }
        Some((id, None)) => {
            let (system, _, _, token) = source_ball.ok_or_else(|| slash_error(messages::gm::GM_TRANSPORT_ENTITY_REFUSED.into()))?;
            crate::services::ship::transport::entity(c, system, id, token, destination).await?;
        }
        _ => relocate(c, destination).await?,
    }
    Ok(messages::gm::GM_TRANSPORT_COMPLETED.into())
}

pub(super) async fn dock(c: &mut Client, args: &[String]) -> Result<String, CallError> {
    if !args.is_empty() { return Err(slash_error(messages::gm::GM_HELP_DOCK.into())); }
    let character = c.session.int("charid").ok_or_else(|| slash_error(messages::gm::GM_TRANSPORT_NO_SHIP.into()))?;
    let station = infinity_storage::dao::characters::social::home_station_id(&c.db, character).await.map_err(db_err)?
        .ok_or_else(|| slash_error(messages::gm::GM_TRANSPORT_NO_HOME.into()))?;
    // Resolve only NPC stations: an invalid home must not become a space point.
    crate::services::ship::transport::station::resolve(&c.sde, station)?;
    let destination = destinations::id(c, station).await?.destination;
    relocate(c, destination).await?;
    Ok(messages::gm::gm_teleported(station))
}

pub(super) async fn solar(c: &mut Client, args: &[String]) -> Result<String, CallError> {
    if args.is_empty() { return Err(slash_error(messages::gm::GM_HELP_SOLAR.into())); }
    let text = args.join(" ");
    let system = c.sde.map.find_system(&text)
        .map_err(|_| slash_error(messages::gm::GM_TRANSPORT_AMBIGUOUS_SYSTEM.into()))?
        .ok_or_else(|| slash_error(messages::gm::GM_TRANSPORT_SYSTEM_NOT_FOUND.into()))?.solar_system_id;
    let destination = destinations::id(c, system).await?.destination;
    relocate(c, destination).await?;
    Ok(messages::gm::gm_teleported_to_system(system))
}

pub(super) async fn tele(c: &mut Client, args: &[String]) -> Result<String, CallError> {
    if args.is_empty() { return Err(slash_error(messages::gm::GM_HELP_TELE.into())); }
    let text = args.join(" ");
    let character = infinity_storage::dao::characters::lookup::find(&c.db, &text, text.parse::<i64>().ok()).await.map_err(db_err)?
        .ok_or_else(|| slash_error(messages::gm::GM_TRANSPORT_TARGET_OFFLINE.into()))?;
    let destination = destinations::online(c, character, true).await?.destination;
    relocate(c, destination).await?;
    Ok(messages::gm::gm_teleported(character))
}

#[cfg(all(test, feature = "tests-slash"))]
mod tests;
