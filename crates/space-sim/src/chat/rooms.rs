//! Runtime MUC occupant lifecycle for `xmppchatsvc.py` and room settings clients.
//! Authority and durable ACLs live in chat services/DAO; cached occupant roles are
//! refreshed after commits. Virtual occupants have no transport and join only
//! authority-derived system rooms; durable custom virtual rooms are unsupported.
//! Password admission uses durable credentials; proxy ownership is unsupported.
//! Room membership and its reverse nick index share the same state lock.
use super::*;
use crate::services::{chat::authority}; use infinity_service::call::CallError;

/// Server-designated XMPP resource for protocol metadata, not an authenticated socket.
pub(super) const VIRTUAL_RESOURCE: &str = "virtual";

pub(super) enum JoinError { Forbidden, NotAuthorized, Conflict, Domain(CallError) }

impl Rooms {
    fn unindex(&mut self, room: &str, nick: &str) {
        if let Some(joined) = self.by_nick.get_mut(nick) {
            joined.remove(room);
            if joined.is_empty() { self.by_nick.remove(nick); }
        }
    }

    fn remove_room(&mut self, room: &str) {
        if let Some(occupants) = self.entries.remove(room) {
            for nick in occupants.keys() { self.unindex(room, nick); }
        }
    }
}

impl Hub {
    pub(super) async fn join_room(&self, session: &infinity_core::session::OnlineSession, name: &str, full: &str, real: Option<(&Tx, &str)>, password: Option<&str>) -> Result<(), JoinError> {
        let epoch = infinity_core::poison::lock_or_exit(self.rooms.lock()).epoch;
        let admission = authority::admit(&self.db, self.world.sde(), session, name).await.map_err(JoinError::Domain)?.ok_or(JoinError::Forbidden)?;
        if !authority::password_matches(&self.db, name, &admission, password).await.map_err(JoinError::Domain)? { return Err(JoinError::NotAuthorized); }
        self.commit_admissions(session, epoch, &[(name.to_owned(), admission)], full, real)
    }

    pub(super) fn commit_admissions(&self, session: &infinity_core::session::OnlineSession, epoch: u64, admissions: &[(String, authority::Admission)], full: &str, real: Option<(&Tx, &str)>) -> Result<(), JoinError> {
        let nick = session.character_id.to_string();
        let mut rooms = infinity_core::poison::lock_or_exit(self.rooms.lock());
        if rooms.epoch != epoch || self.world.online_session(session.character_id).as_ref() != Some(session) { return Err(JoinError::Forbidden); }
        for (name, _) in admissions {
            let room = format!("{name}@{}", self.conference());
            if let Some(old) = rooms.entries.get(&room).and_then(|occupants| occupants.get(&nick)) {
                match real {
                    Some((tx, _)) if old.matches_socket(full, tx) => (),
                    None if old.tx.is_none() && old.full_jid == full => (),
                    _ => return Err(JoinError::Conflict),
                }
            }
        }
        for (name, admission) in admissions {
            let room = format!("{name}@{}", self.conference());
            let occupants = rooms.entries.entry(room.clone()).or_default();
            if real.is_none() && occupants.get(&nick).is_some_and(|old| old.tx.is_none() && old.full_jid == full) { continue; }
            if let Some((tx, _)) = real {
                for (n, o) in occupants.iter() {
                    let _ = tx.send(format!("<presence from='{}' to='{}'><x xmlns='http://jabber.org/protocol/muc#user'><item affiliation='{}' role='{}' jid='{}'/></x>{}</presence>", esc(&format!("{room}/{n}")), esc(full), esc(&o.affiliation), esc(&o.role), esc(&o.full_jid), self.profile(n)));
                }
            }
            let p = format!("<presence from='{}'><x xmlns='http://jabber.org/protocol/muc#user'><item affiliation='{}' role='{}' jid='{}'/></x>{}</presence>", esc(&format!("{room}/{nick}")), esc(&admission.affiliation), esc(&admission.role), esc(full), self.profile(&nick));
            for o in occupants.values() { o.send(p.clone()); }
            occupants.insert(nick.clone(), Occupant { full_jid: full.to_owned(), tx: real.map(|(tx, _)| tx.clone()), affiliation: admission.affiliation.clone(), role: admission.role.clone() });
            if let Some((tx, id)) = real {
                let _ = tx.send(format!("<presence id='{}' from='{}' to='{}'><x xmlns='http://jabber.org/protocol/muc#user'><item affiliation='{}' role='{}' jid='{}'/><status code='{MUC_SELF_PRESENCE}'/></x>{}</presence>", esc(id), esc(&format!("{room}/{nick}")), esc(full), esc(&admission.affiliation), esc(&admission.role), esc(full), self.profile(&nick)));
                let _ = tx.send(format!("<message from='{}' to='{}' type='groupchat'><subject>{}</subject></message>", esc(&room), esc(full), esc(&admission.motd)));
            }
            rooms.by_nick.entry(nick.clone()).or_default().insert(room);
        }
        Ok(())
    }

    pub(crate) async fn join_virtual(&self, character_id: i64) -> Result<(), CallError> {
        let denied = || infinity_service::call::notify_error(infinity_core::messages::chat::FORBIDDEN);
        let session = self.world.online_session(character_id).filter(|s| s.character_id == character_id).ok_or_else(denied)?;
        let epoch = infinity_core::poison::lock_or_exit(self.rooms.lock()).epoch;
        let full = format!("{character_id}@{}/{VIRTUAL_RESOURCE}", self.host);
        let mut admissions = Vec::new();
        for name in authority::system_channels(self.world.sde(), &session) {
            let admission = authority::admit(&self.db, self.world.sde(), &session, &name).await?.ok_or_else(denied)?;
            admissions.push((name, admission));
        }
        self.commit_admissions(&session, epoch, &admissions, &full, None)
            .map_err(|error| match error { JoinError::Domain(error) => error, JoinError::Forbidden | JoinError::NotAuthorized | JoinError::Conflict => denied() })?;
        Ok(())
    }
}


fn unavailable(room: &str, nick: &str, destroy: bool) -> String {
    format!("<presence from='{}' type='unavailable'><x xmlns='http://jabber.org/protocol/muc#user'><item affiliation='none' role='none'/>{}</x></presence>", esc(&format!("{room}/{nick}")), if destroy { "<destroy/>" } else { "" })
}

impl Hub {
    fn remove_matching(&self, predicate: impl Fn(&str, &str, &Occupant) -> bool, destroy: bool) {
        self.remove_matching_in(None, predicate, destroy);
    }

    fn remove_matching_in(&self, nick: Option<&str>, predicate: impl Fn(&str, &str, &Occupant) -> bool, destroy: bool) {
        let mut rooms = infinity_core::poison::lock_or_exit(self.rooms.lock());
        rooms.epoch = rooms.epoch.wrapping_add(1);
        let candidates: Vec<_> = match nick {
            Some(nick) => rooms.by_nick.get(nick).into_iter().flatten().cloned().collect(),
            None => rooms.entries.keys().cloned().collect(),
        };
        for room in candidates {
            let Some(occupants) = rooms.entries.get_mut(&room) else { continue };
            let channel = room.split_once('@').map_or(room.as_str(), |(channel, _)| channel);
            let selected = nick.filter(|nick| occupants.get(*nick).is_some_and(|o| predicate(&room, nick, o)));
            let gone: Vec<_> = if nick.is_none() {
                occupants.iter().filter(|(nick, o)| predicate(&room, nick, o)).map(|(nick, _)| nick.clone()).collect()
            } else { Vec::new() };
            let mut console_room = false;
            for nick in selected.into_iter().chain(gone.iter().map(String::as_str)) {
                if let Some(removed) = occupants.remove(nick) {
                    let stanza = unavailable(&room, nick, destroy);
                    removed.send(stanza.clone());
                    for occupant in occupants.values() { occupant.send(stanza.clone()); }
                    if console::recipient(channel).is_some_and(|id| nick.parse::<i64>().ok() == Some(id)) {
                        console_room = true;
                    }
                }
            }
            let empty = occupants.is_empty();
            for nick in selected.into_iter().chain(gone.iter().map(String::as_str)) { rooms.unindex(&room, nick); }
            if console_room || empty { rooms.remove_room(&room); }
        }
    }

    pub(super) fn leave_all(&self, full_jid: &str, tx: &Tx) {
        let users = infinity_core::poison::lock_or_exit(self.users.lock());
        let pending_room = full_jid.split_once('/').and_then(|(bare, _)| {
            users.get(bare).is_some_and(|(current, current_tx)| current == full_jid && current_tx.same_channel(tx))
                .then(|| bare.split_once('@').and_then(|(id, _)| id.parse::<i64>().ok()))
                .flatten()
        }).map(|id| format!("{}@{}", console::room(id), self.conference()));
        self.remove_matching(|room, nick, occupant| {
            occupant.matches_socket(full_jid, tx)
                || pending_room.as_deref() == Some(room)
                    && nick == console::SYSTEM_NICK
        }, false);
    }

    pub(super) fn leave_room(&self, room: &str, full_jid: &str, tx: &Tx) {
        self.remove_matching(|r, _, o| r == room && o.matches_socket(full_jid, tx), false);
    }

    pub(crate) fn disconnect_character(&self, id: i64) {
        let character = id.to_string();
        infinity_core::poison::lock_or_exit(self.tokens.lock()).remove(&character);
        infinity_core::poison::lock_or_exit(self.users.lock()).remove(&format!("{character}@{}", self.host));
        self.remove_matching_in(Some(&character), |_, _, _| true, false);
        let room = format!("{}@{}", console::room(id), self.conference());
        infinity_core::poison::lock_or_exit(self.rooms.lock()).remove_room(&room);
    }

    pub(crate) fn session_changed(&self, id: i64) {
        let allowed = self.world.online_session(id).map(|s| authority::system_channels(self.world.sde(), &s)).unwrap_or_default();
        let character = id.to_string();
        self.remove_matching_in(Some(&character), |room, _, _| {
            let channel = room.split('@').next().unwrap_or("");
            ["local_", "wormhole_", "nolocal_", "nullsec_", "triglavian_", "corp_", "alliance_", "faction_", "fleet_"].iter().any(|prefix| channel.starts_with(prefix)) && !allowed.iter().any(|name| name == channel)
        }, false);
        let channels: Vec<_> = {
            let rooms = infinity_core::poison::lock_or_exit(self.rooms.lock());
            rooms.by_nick.get(&character).into_iter().flatten()
                .filter_map(|room| room.split_once('@').map(|(name, _)| name))
                .filter(|name| name.starts_with("player_")).map(str::to_owned).collect()
        };
        if !channels.is_empty() {
            let weak = self.weak.clone();
            // Event-driven refresh, not a timer; speech independently rechecks admission.
            tokio::spawn(async move {
                let Some(hub) = weak.upgrade() else { return };
                for channel in channels {
                    if let Err(error) = hub.refresh_permissions(&channel).await {
                        tracing::warn!(?error, "session chat permissions refresh failed");
                    }
                }
            });
        }
    }

    pub(crate) fn refresh_profile(&self, session: &infinity_core::session::OnlineSession) {
        let nick = session.character_id.to_string();
        let xml = {
            let mut profiles = infinity_core::poison::lock_or_exit(self.profiles.lock());
            let Some(profile) = profiles.get_mut(&nick) else { return };
            profile.corp = session.corporation_id.unwrap_or(0);
            profile.alliance = session.alliance_id;
            profile.faction = session.faction_id;
            profile.role = session.role;
            profile.xml()
        };
        let rooms = infinity_core::poison::lock_or_exit(self.rooms.lock());
        for room in rooms.by_nick.get(&nick).into_iter().flatten() {
            let Some(occupants) = rooms.entries.get(room) else { continue };
            let Some(occupant) = occupants.get(&nick) else { continue };
            let stanza = format!("<presence from='{}'><x xmlns='http://jabber.org/protocol/muc#user'><item affiliation='{}' role='{}' jid='{}'/></x>{xml}</presence>",
                esc(&format!("{room}/{nick}")), esc(&occupant.affiliation), esc(&occupant.role), esc(&occupant.full_jid));
            for target in occupants.values() { target.send(stanza.clone()); }
        }
    }

    pub(crate) fn evict_room(&self, channel: &str) {
        let room = format!("{channel}@{}", self.conference());
        self.remove_matching(|r, _, _| r == room, true);
    }

    pub(crate) fn evict_member(&self, channel: &str, id: i64) {
        let room = format!("{channel}@{}", self.conference());
        self.remove_matching(|r, nick, _| r == room && nick == id.to_string(), false);
    }

    pub(crate) fn broadcast_subject(&self, channel: &str, subject: &str) {
        let room = format!("{channel}@{}", self.conference());
        let rooms = infinity_core::poison::lock_or_exit(self.rooms.lock());
        if let Some(occupants) = rooms.entries.get(&room) {
            for o in occupants.values() { o.send(format!("<message from='{}' to='{}' type='groupchat'><subject>{}</subject></message>", esc(&room), esc(&o.full_jid), esc(subject))); }
        }
    }

    pub(crate) async fn refresh_permissions(&self, channel: &str) -> Result<(), CallError> {
        let room = format!("{channel}@{}", self.conference());
        let occupants = {
            let mut rooms = infinity_core::poison::lock_or_exit(self.rooms.lock());
            rooms.epoch = rooms.epoch.wrapping_add(1);
            rooms.entries.get(&room).cloned().unwrap_or_default()
        };
        for (nick, old) in occupants {
            let id = match nick.parse::<i64>() { Ok(id) => id, Err(_) => continue };
          loop {
            let epoch = infinity_core::poison::lock_or_exit(self.rooms.lock()).epoch;
            let session = self.world.online_session(id);
            let admission = match &session {
                Some(s) => match authority::admit(&self.db, self.world.sde(), s, channel).await {
                    Ok(admission) => admission,
                    Err(error) => { self.remove_matching(|r, _, _| r == room, false); return Err(error); }
                },
                None => None,
            };
            let mut rooms = infinity_core::poison::lock_or_exit(self.rooms.lock());
            if rooms.epoch != epoch || self.world.online_session(id) != session { continue; }
            let Some(occupants) = rooms.entries.get_mut(&room) else { break };
            if !occupants.get(&nick).is_some_and(|o| o.same_identity(&old)) { break; }
            if let Some(admission) = admission {
                let o = occupants.get_mut(&nick).unwrap();
                if o.role != admission.role || o.affiliation != admission.affiliation {
                    o.role = admission.role; o.affiliation = admission.affiliation;
                    let p = format!("<presence from='{}'><x xmlns='http://jabber.org/protocol/muc#user'><item affiliation='{}' role='{}' jid='{}'/></x></presence>", esc(&format!("{room}/{nick}")), esc(&o.affiliation), esc(&o.role), esc(&o.full_jid));
                    for target in occupants.values() { target.send(p.clone()); }
                }
            } else {
                let removed = occupants.remove(&nick).unwrap();
                let p = unavailable(&room, &nick, false);
                removed.send(p.clone());
                for target in occupants.values() { target.send(p.clone()); }
                let empty = occupants.is_empty();
                rooms.unindex(&room, &nick);
                if empty { rooms.remove_room(&room); }
            }
            break;
          }
        }
        Ok(())
    }
}
