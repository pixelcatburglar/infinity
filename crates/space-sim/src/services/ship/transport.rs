//! Connected-pilot GM relocation authority. Station arrival shares ordinary
//! docking's checkpoint transaction; station departure shares ordinary undock's
//! single departure transaction and PreparedShip publication. Space transfers
//! retain the actor checkpoint, including loaded quantities and condition.
//! `chat/client/slash_command.py` submits the command; session changes and
//! `eve/client/script/environment/invCache.py` consume the committed outcome.
//! Sources are game characters/items, the startup map and live system actors.
//! Structures are unsupported. Forwarded moves run on the actual idle session
//! owner. GM moves do not emit ordinary undock or jump events.

use super::{Client, SessionChange}; use infinity_service::call::CallError;
use infinity_service::call::{db_err, notify_error}; use infinity_service::identity::Identity;
use crate::db::outbox::{dispatch_client, Outbox};
use infinity_core::vector::V3;
use infinity_core::messages;
use infinity_core::session::OnlineSession;
use marshal::Value;

pub(crate) mod station;

/// A resolved transport destination: an NPC station, or a point in space.
pub(crate) enum Destination {
    Station(i64),
    Space { system: i64, position: V3 },
}

/// Forward to the actual owner, never a copied session. Only an idle owner
/// accepts; a racing RPC drops the request before doing work.
pub(in crate::services) async fn other(c: &Client, expected: OnlineSession, destination: Destination) -> Result<(), CallError> {
    let refused = || notify_error(messages::gm::GM_TRANSPORT_TARGET_UNAVAILABLE);
    if c.world.online_session(expected.character_id).as_ref() != Some(&expected) {
        return Err(notify_error(messages::gm::GM_TRANSPORT_CONFLICT));
    }
    let account = expected.user_id.ok_or_else(refused)?;
    let (reply, result) = tokio::sync::oneshot::channel();
    if !crate::live_sessions::transport(account, crate::client::lifecycle::TransportRequest::Relocate { expected, destination, reply }) {
        return Err(refused());
    }
    result.await.map_err(|_| refused())?
}

/// Move the existing physical root through the canonical ordered position
/// action. Its brain, timers, membership and snapshot registration stay intact.
pub(in crate::services) async fn entity(c: &Client, system: i64, id: i64,
    token: crate::space::system::observers::BallToken, destination: Destination) -> Result<(), CallError> {
    let refused = || notify_error(messages::gm::GM_TRANSPORT_ENTITY_REFUSED);
    let Destination::Space { system: target_system, position } = destination else { return Err(refused()); };
    if target_system != system || !position.iter().all(|v| v.is_finite()) { return Err(refused()); }
    if c.sde.map.celestial(id).is_some() || c.sde.map.station(id).is_some() { return Err(refused()); }
    let receipt = c.world.with(system, move |s| {
        let ball = s.ball(id)?;
        if ball.char_id.is_some() || !s.ball_token_current(token) { return None; }
        let (reply, receipt) = tokio::sync::oneshot::channel();
        s.set_ball_position(id, position, move |ball, _| {
            let accepted = ball.char_id.is_none();
            let _ = reply.send(accepted);
            accepted
        });
        Some(receipt)
    }).await.flatten().ok_or_else(refused)?;
    if !receipt.await.map_err(|_| refused())? { return Err(refused()); }
    Ok(())
}

/// Every connected GM relocation, including exploration shortcuts, enters here.
pub(crate) async fn relocate(c: &mut Client, destination: Destination) -> Result<(), CallError> {
    let identity = Identity::from_session(&c.session);
    if identity.ship_id.is_none() {
        return Err(notify_error(messages::gm::GM_TRANSPORT_NO_SHIP));
    }
    let expected = OnlineSession::from_session(&c.session)
        .filter(|session| session.user_id == Some(c.login.user_id))
        .ok_or_else(|| notify_error(messages::gm::GM_TRANSPORT_CONFLICT))?;
    if c.world.online_session(identity.char_id).as_ref() != Some(&expected) {
        return Err(notify_error(messages::gm::GM_TRANSPORT_CONFLICT));
    }
    let old_channels = crate::services::chat::authority::system_channels(&c.sde, &expected);
    match destination {
        Destination::Space { system, position } => {
            if !position.iter().all(|value| value.is_finite()) {
                return Err(notify_error(messages::gm::GM_TRANSPORT_CONFLICT));
            }
            let ancestry = super::ancestry(&c.sde, system)?;
            if let Some(station) = identity.station_id {
                let (departure, hull) = super::ship::depart(&identity, &c.db, &c.world, &c.sde,
                    None, c.session.int("allianceid"), Some((system, position)), Some(&expected)).await?;
                c.change_session(departure.change.updates);
                if let Some(hull) = hull {
                    let mut outbox = Outbox::default();
                    outbox.notify_client("OnItemChange", station::item_change_args(&hull, station, infinity_core::consts::FLAG_HANGAR));
                    dispatch_client((), outbox, c)?;
                }
                invite_new_channels(c, &old_channels);
                drop(departure.ship_guard);
                drop(departure.economy);
                return Ok(());
            }
            let source_system = identity.system_id.ok_or_else(|| notify_error(messages::gm::GM_TRANSPORT_CONFLICT))?;
            let ship = expected.ship_id.ok_or_else(|| notify_error(messages::gm::GM_TRANSPORT_NO_SHIP))?;
            let source = c.world.admission(source_system).map_err(db_err)?;
            let destination = (system != source_system).then(|| c.world.admission(system)).transpose().map_err(db_err)?;
            let held_loaded = crate::space::system::boarding::quiesce_ship_loaded(&c.world, source_system, &[ship]).await
                .map_err(|refusal| refusal.into_call_error(notify_error(messages::fitting::CHARGES_SETTLING)))?;
            let market = infinity_economy::market::lock().await;
            source.check().map_err(db_err)?;
            if c.world.online_session(identity.char_id).as_ref() != Some(&expected) {
                return Err(notify_error(messages::gm::GM_TRANSPORT_CONFLICT));
            }
            super::transfer_ship(c, source_system, system, ship, identity.char_id, position, ancestry,
                false, market, held_loaded, source, destination, None, None, None).await?;
            detach(c).await;
            c.change_session(vec![
                ("stationid", Value::None), ("solarsystemid", Value::Int(system)),
                ("solarsystemid2", Value::Int(system)), ("constellationid", Value::Int(ancestry.0)),
                ("regionid", Value::Int(ancestry.1)),
            ]);
            invite_new_channels(c, &old_channels);
            if system == source_system { super::send_state(c).await?; }
            Ok(())
        }
        Destination::Station(station) => {
            let destination = station::resolve(&c.sde, station)?;
            let in_space = identity.station_id.is_none();
            let db = c.db.clone();
            let world = c.world.clone();
            let mut pending = None;
            station::enter(&identity, &expected, &db, &world, destination,
                |change: SessionChange, outbox: Outbox| {
                    if in_space {
                        pending = Some((change, outbox));
                    } else {
                        publish_station(c, change, outbox, &old_channels)?;
                    }
                    Ok(())
                }).await?;
            if let Some((change, outbox)) = pending {
                detach(c).await;
                publish_station(c, change, outbox, &old_channels)?;
            }
            Ok(())
        }
    }
}

async fn detach(c: &mut Client) {
    c.world.unobserve_wait(c.login.client_id).await;
    c.reset_destiny();
}

fn publish_station(c: &mut Client, change: SessionChange, outbox: Outbox, old_channels: &[String]) -> Result<(), CallError> {
    c.change_session(change.updates);
    dispatch_client((), outbox, c)?;
    invite_new_channels(c, old_channels);
    Ok(())
}

fn invite_new_channels(c: &Client, old_channels: &[String]) {
    if let Some(session) = OnlineSession::from_session(&c.session) {
        for channel in crate::services::chat::authority::system_channels(&c.sde, &session) {
            if !old_channels.contains(&channel) { c.chat.invite(session.character_id, &channel); }
        }
    }
}

#[cfg(all(test, feature = "tests-ships"))]
mod tests;
