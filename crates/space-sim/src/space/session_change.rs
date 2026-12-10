//! Live pilot registration, shared ship-change deadlines and published affiliation.
//! One authoritative record per live pilot in the notification registry.
//!
//! The client applies `SESSIONCHANGEDELAY`
//! (carbon/common/script/sys/basesession.py) before every PerformSessionChange
//! Ship changes: Board docked or in space, StoreVessel, BoardStoredShip and
//! Eject. Launching a stored hull is not a ship change, and neither is
//! refreshing the already-selected one. The registry enforces the same wait
//! itself because the client delay is advisory: a genuinely new live
//! registration arms the interval. A repeated callback on the same channel
//! changes nothing. Replacing the channel keeps the later of the running
//! deadline and the replacement's own interval, and clears the session
//! snapshot. A committed change records the deadline frozen at its admission.
//! Refused or uncommitted changes never arm or refresh the deadline, and a
//! stale session generation cannot write another session's record. The record
//! Its lifetime follows the live registration, with no timer, queue, tombstone or
//! persistence; a restarted process has no live pilots and nothing to fence.

use super::*;

/// `basesession.py` SESSIONCHANGEDELAY, in whole seconds.
const SHIP_CHANGE_DELAY_SECONDS: i64 = 10;

/// The deadline a ship change admitted at FILETIME `now` records once it
/// commits.
pub(crate) fn ship_change_deadline(now: i64) -> i64 {
    infinity_core::time::filetime_deadline_from_seconds_saturating(now, SHIP_CHANGE_DELAY_SECONDS)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct PublishedAffiliation {
    pub(super) session_id: i64,
    pub(super) corporation_id: Option<i64>,
    pub(super) corp_account_key: Option<i32>,
    pub(super) alliance_id: Option<i64>,
    pub(super) corporation_role: i64,
}

/// One live pilot's notification channel, live session snapshot and the
/// earliest FILETIME its next ship change may be admitted.
pub(super) struct Registration {
    pub(super) tx: NotifyTx,
    pub(super) session: Option<infinity_core::session::OnlineSession>,
    pub(super) affiliation: Option<PublishedAffiliation>,
    pub(super) ready_at: i64,
    pub(super) jetcan_ready_at: i64,
}

impl Pilots {
    pub(crate) fn set_online_session(&self, char_id: i64, mut session: Option<infinity_core::session::OnlineSession>) {
        let mut notify = infinity_core::poison::lock_or_exit(self.notify.lock());
        let Some(entry) = notify.get_mut(&char_id) else { return };
        if let (Some(live), Some(next)) = (entry.session.as_ref(), session.as_ref()) {
            if live.session_id != next.session_id { return; }
        } else if session.is_none() && entry.session.is_some() {
            return;
        }
        if let Some(next) = session.as_mut() {
            if entry.affiliation.is_some_and(|affiliation| affiliation.session_id != next.session_id) {
                entry.affiliation = None;
            }
            if let Some(affiliation) = entry.affiliation {
                next.corporation_id = affiliation.corporation_id;
                next.corp_account_key = affiliation.corp_account_key;
                next.alliance_id = affiliation.alliance_id;
                next.corporation_role = affiliation.corporation_role;
            }
        }
        entry.session = session;
    }

    pub(crate) fn set_corp_account_key(&self, char_id: i64, session_id: i64, corporation_id: Option<i64>, key: i32) {
        let mut notify = infinity_core::poison::lock_or_exit(self.notify.lock());
        let Some(entry) = notify.get_mut(&char_id).filter(|entry| !entry.tx.is_closed()) else { return };
        let Some(live) = entry.session.as_mut().filter(|live| live.character_id == char_id && live.session_id == session_id && live.corporation_id == corporation_id) else { return };
        live.corp_account_key = Some(key);
        if let Some(affiliation) = entry.affiliation.as_mut().filter(|affiliation| affiliation.session_id == session_id && affiliation.corporation_id == corporation_id) {
            affiliation.corp_account_key = Some(key);
        }
    }

    pub fn notify_pilot(&self, char_id: i64, event: &str, args: Vec<Value>) {
        if let Some(entry) = infinity_core::poison::lock_or_exit(self.notify.lock()).get_mut(&char_id) {
            if event == "__session" && !entry.tx.is_closed() {
                let pairs = infinity_core::session::decode_pairs(&args);
                if let Some(live) = entry.session.as_mut().filter(|live| live.character_id == char_id) {
                    live.apply_updates(pairs.iter().map(|(key, value)| (key.as_str(), value)));
                    if pairs.iter().any(|(key, _)| matches!(key.as_str(), "corpid" | "allianceid" | "corprole" | "corpAccountKey")) {
                        entry.affiliation = Some(session_change::PublishedAffiliation {
                            session_id: live.session_id,
                            corporation_id: live.corporation_id,
                            corp_account_key: live.corp_account_key,
                            alliance_id: live.alliance_id,
                            corporation_role: live.corporation_role,
                        });
                    }
                }
            }
            let _ = entry.tx.send((event.to_string(), args));
        }
    }

    /// Register or replace a pilot's notification channel. A genuinely new
    /// live character arms the client's ship-change interval from the current
    /// FILETIME. The same channel again is a duplicate callback and changes
    /// neither the deadline nor the session. A different channel is a
    /// replacement: it keeps the later deadline and clears the session
    /// snapshot, exactly as a fresh notification channel requires.
    pub fn register_pilot(&self, char_id: i64, tx: NotifyTx) {
        self.register_pilot_clock(char_id, tx, infinity_core::time::filetime_now());
    }

    fn register_pilot_clock(&self, char_id: i64, tx: NotifyTx, now: i64) {
        let mut notify = infinity_core::poison::lock_or_exit(self.notify.lock());
        match notify.get_mut(&char_id) {
            Some(entry) if entry.tx.same_channel(&tx) => {}
            Some(entry) => {
                entry.tx = tx;
                entry.session = None;
                entry.affiliation = None;
                entry.jetcan_ready_at = 0;
                let fresh = ship_change_deadline(now);
                if fresh > entry.ready_at { entry.ready_at = fresh; }
            }
            None => {
                notify.insert(char_id, Registration { tx, session: None, affiliation: None, ready_at: ship_change_deadline(now), jetcan_ready_at: 0 });
            }
        }
    }

    /// Whether `character`'s live session `session_id` may start a ship change
    /// at FILETIME `now`: the channel is open, the generation matches and the
    /// recorded deadline has elapsed.
    pub(crate) fn ship_change_ready(&self, character: i64, session_id: i64, now: i64) -> bool {
        infinity_core::poison::lock_or_exit(self.notify.lock()).get(&character).is_some_and(|entry| {
            !entry.tx.is_closed()
                && entry.session.as_ref().is_some_and(|live| live.character_id == character && live.session_id == session_id)
                && entry.ready_at <= now
        })
    }

    /// Record the deadline frozen at the admission of a change this session
    /// actually committed. A later frozen deadline replaces an earlier one;
    /// replaying the same or an older value leaves the record unchanged.
    /// Returns false when the live generation does not match: a stale session
    /// cannot write another session's deadline, and a refusal or an unknown
    /// outcome records nothing.
    pub(crate) fn commit_ship_change(&self, character: i64, session_id: i64, ready_at: i64) -> bool {
        let mut notify = infinity_core::poison::lock_or_exit(self.notify.lock());
        let Some(entry) = notify.get_mut(&character) else { return false };
        if entry.tx.is_closed()
            || entry.session.as_ref().is_none_or(|live| live.character_id != character || live.session_id != session_id) {
            return false;
        }
        if ready_at > entry.ready_at { entry.ready_at = ready_at; }
        true
    }

    pub(crate) fn jetcan_ready(&self, character: i64, session_id: i64, now: i64) -> bool {
        infinity_core::poison::lock_or_exit(self.notify.lock()).get(&character).is_some_and(|entry|
            !entry.tx.is_closed() && entry.session.as_ref().is_some_and(|live| live.session_id == session_id)
                && entry.jetcan_ready_at <= now)
    }

    pub(crate) fn commit_jetcan(&self, character: i64, session_id: i64, deadline: i64) {
        if let Some(entry) = infinity_core::poison::lock_or_exit(self.notify.lock()).get_mut(&character) {
            if !entry.tx.is_closed() && entry.session.as_ref().is_some_and(|live| live.session_id == session_id) {
                entry.jetcan_ready_at = entry.jetcan_ready_at.max(deadline);
            }
        }
    }
}

impl system::System {
    /// Actor-turn readiness check against the registry this actor already
    /// holds. The turn does not upgrade or call `World`.
    pub(crate) fn ship_change_ready(&self, character: i64, session_id: i64, now: i64) -> bool {
        self.registry.ship_change_ready(character, session_id, now)
    }
}

impl World {
    /// Readiness check outside an actor turn (the station ship-change path).
    pub(crate) fn ship_change_ready(&self, character: i64, session_id: i64, now: i64) -> bool {
        self.pilots.ship_change_ready(character, session_id, now)
    }

    /// Record the frozen deadline of a change `session_id` actually committed.
    pub(crate) fn commit_ship_change(&self, character: i64, session_id: i64, ready_at: i64) -> bool {
        self.pilots.commit_ship_change(character, session_id, ready_at)
    }
}

#[cfg(all(test, any(feature = "tests-space", feature = "tests-ships", feature = "tests-combat")))]
#[path = "session_change/test_support.rs"]
pub(crate) mod test_support;

#[cfg(all(test, feature = "tests-space"))]
#[path = "session_change/tests.rs"]
mod tests;
