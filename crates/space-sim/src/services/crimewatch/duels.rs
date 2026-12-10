//! Session-bound duel offers and the existing mutual limited-engagement lifecycle.
//! Mirrors `crimewatchSvc.py` StartDuel/OnDuelChallenge and engagement notices.
//! Offers and legal combat deadlines are transient, like the other Crimewatch timers;
//! restart cancels them. Accepted-duel facts alone are journalled in the ordinary
//! progress transaction. No damage, combat outcome or reward authority lives here.

use super::*;
use infinity_core::session::OnlineSession;
use infinity_core::time::{filetime_deadline_from_seconds_saturating, ms_from_filetime_ticks};
use infinity_service::call::notify_error;

/// `crimewatch/const.py::duelOfferExpiryTimeout`, in seconds.
const DUEL_OFFER_EXPIRY_SECONDS: i64 = 30;

#[derive(Clone)]
struct Challenge {
    source: OnlineSession,
    target: OnlineSession,
    expires: i64,
}

#[derive(Default)]
struct Challenges {
    offers: HashMap<i64, Challenge>,
    last_expiry: i64,
}

// Only the rare invitation/acceptance operations serialize here. Combat reads
// and deadline refreshes continue to use the existing Crimewatch state lock.
fn challenges() -> &'static tokio::sync::Mutex<Challenges> {
    static OFFERS: OnceLock<tokio::sync::Mutex<Challenges>> = OnceLock::new();
    OFFERS.get_or_init(Default::default)
}

fn unavailable() -> CallError { notify_error(messages::crimewatch::DUEL_UNAVAILABLE) }

fn location(session: &OnlineSession) -> Option<(bool, i64)> {
    session.station_id.filter(|id| *id > 0).map(|id| (true, id))
        .or_else(|| session.system_id.filter(|id| *id > 0).map(|id| (false, id)))
}

/// `menucheckers/characterCheckers.py::OfferDuelMenuEntry` excludes
/// `SessionChecker.IsInZeroSec`, which compares `map.GetSecurityClass` with
/// `appConst.securityClassZeroSec`. Duels therefore require empire space.
fn valid_location(world: &World, session: &OnlineSession) -> bool {
    let Some(system) = session.system_id else { return false };
    if !empire_system(world.sde(), system) { return false; }
    match session.station_id {
        Some(station) => world.sde().map.station(station)
            .is_some_and(|station| station.solar_system_id == Some(system)),
        None => session.ship_id.is_some_and(|ship| ship > 0),
    }
}

fn current(world: &World, expected: &OnlineSession) -> bool {
    world.online_session(expected.character_id).is_some_and(|live| {
        live.session_id == expected.session_id && live.user_id == expected.user_id
            && location(&live).is_some() && location(&live) == location(expected)
    })
}

fn caller(c: &Client) -> Result<OnlineSession, CallError> {
    let character = c.session.int("charid").filter(|id| *id > 0).ok_or_else(unavailable)?;
    let live = c.world.online_session(character).ok_or_else(unavailable)?;
    let station = c.session.int("stationid");
    let system = c.session.int("solarsystemid").or_else(|| c.session.int("solarsystemid2"));
    if live.session_id != c.session.sid || live.user_id != c.session.int("userid")
        || live.station_id != station || live.system_id != system || location(&live).is_none() {
        return Err(unavailable());
    }
    Ok(live)
}

fn declined(world: &World, offer: &Challenge) {
    if current(world, &offer.source) {
        world.notify_pilot(offer.source.character_id, "OnRemoteMessage", vec![
            Value::str(messages::MSG_DUEL_CHALLENGE_DECLINED),
            Value::Dict(vec![(Value::str("targetCharID"), Value::Int(offer.target.character_id))]),
        ]);
    }
}

impl Challenges {
    fn prune(&mut self, world: &World, now: i64) {
        self.offers.retain(|_, offer| {
            let live = current(world, &offer.source) && current(world, &offer.target);
            if live && offer.expires <= now { declined(world, offer); }
            live && offer.expires > now
        });
    }
}

pub(super) async fn start(c: &Client, target: i64) -> CallResult {
    let source = caller(c)?;
    if target <= 0 || source.character_id == target { return Err(unavailable()); }
    let target = c.world.online_session(target).ok_or_else(unavailable)?;
    if location(&source) != location(&target)
        || !valid_location(&c.world, &source) || !valid_location(&c.world, &target) {
        return Err(unavailable());
    }
    let mut offers = challenges().lock().await;
    offers.prune(&c.world, filetime_now());
    if offers.offers.contains_key(&source.character_id)
        || offers.offers.values().any(|offer| offer.target.character_id == target.character_id)
        || retaliation_engagement(source.character_id, target.character_id, filetime_now()) {
        return Err(unavailable());
    }
    let blocked = infinity_storage::dao::characters::contacts::blocked(&c.db, target.character_id).await.map_err(db_err)?;
    if blocked.contains(&source.character_id) || !current(&c.world, &source) || !current(&c.world, &target) {
        return Err(unavailable());
    }
    let expires = filetime_deadline_from_seconds_saturating(filetime_now(), DUEL_OFFER_EXPIRY_SECONDS)
        .max(offers.last_expiry.saturating_add(1));
    offers.last_expiry = expires;
    c.world.notify_pilot(target.character_id, "OnDuelChallenge", vec![
        Value::Int(source.character_id), c.session.get("corpid").clone(),
        c.session.get("allianceid").clone(), Value::Int(expires),
    ]);
    let source_id = source.character_id;
    offers.offers.insert(source_id, Challenge { source, target, expires });
    let world = Arc::downgrade(&c.world);
    tokio::spawn(async move {
        sleep_until(expires).await;
        let Some(world) = world.upgrade() else { return };
        let mut offers = challenges().lock().await;
        if offers.offers.get(&source_id).is_some_and(|offer| offer.expires == expires) {
            offers.prune(&world, filetime_now());
        }
    });
    Ok(Value::None)
}

pub(super) async fn respond(c: &Client, source: i64, expires: i64, accept: bool) -> CallResult {
    let target = caller(c)?;
    let db = c.db.clone();
    let world = c.world.clone();
    // The acceptance and its after-commit publication finish even if the RPC
    // waiter disconnects; no new queue or recovery protocol is necessary.
    law::owned(async move {
        let mut offers = challenges().lock().await;
        offers.prune(&world, filetime_now());
        let Some(offer) = offers.offers.get(&source).filter(|offer| {
            offer.target.character_id == target.character_id && offer.expires == expires
                && offer.target.session_id == target.session_id
        }).cloned() else { return Ok(Value::None) };
        if !accept {
            offers.offers.remove(&source);
            declined(&world, &offer);
            return Ok(Value::None);
        }
        let blocked = infinity_storage::dao::characters::contacts::blocked(&db, target.character_id).await.map_err(db_err)?;
        if blocked.contains(&source) || !current(&world, &offer.source) || !current(&world, &offer.target)
            || offer.expires <= filetime_now() || retaliation_engagement(source, target.character_id, filetime_now()) {
            offers.offers.remove(&source);
            return Err(unavailable());
        }
        let now = filetime_now();
        let until = filetime_deadline_from_seconds_saturating(now, infinity_config::game().crimewatch.engagement_secs);
        let duel_id = format!("{source}:{}:{expires}", target.character_id);
        let target_id = target.character_id;
        // Consume before trying the transaction: a failed acceptance may be
        // challenged again, but the same echoed token can never be replayed.
        offers.offers.remove(&source);
        db.transaction(|_, outbox: &mut Outbox| {
            let duel_id = duel_id.clone();
            Box::pin(async move {
                outbox.event_from(crate::db::outbox::SourceKey::canonical("duel", &duel_id, 0),
                    crate::lua::events::GameEvent::DuelAccepted {
                        duel_id, challenger_id: source, challenged_id: target_id,
                        challenge_expires_at: expires, engagement_expires_at: until, occurred_at: now,
                    });
                Ok::<_, CallError>(())
            })
        }, |(), outbox| {
            // The shared engagement authority is published only after COMMIT,
            // before notifications and durable-event consumers are dispatched.
            let spawn = begin(&mut state(), &world, source, target_id, until, now);
            if spawn { spawn_engagement(&world, source, target_id); }
            std::future::ready(crate::db::outbox::dispatch_world(Value::None, outbox, &world))
        }).await
    }).await
}

fn retaliation_engagement(a: i64, b: i64, now: i64) -> bool {
    state().engagements.get(&(a, b)).is_some_and(|until| *until > now)
}

/// Use the same ordered pair entries consulted by all legal-attack admissions.
/// Returns whether this pair needs an expiry worker; refreshes reuse its worker.
pub(super) fn begin(st: &mut State, world: &World, a: i64, b: i64, until: i64, now: i64) -> bool {
    let active = st.engagements.get(&(a, b)).is_some_and(|deadline| *deadline > now);
    let until = until.max(st.engagements.get(&(a, b)).copied().unwrap_or(0));
    st.engagements.insert((a, b), until);
    st.engagements.insert((b, a), until);
    let event = if active { "OnCrimewatchEngagementStartTimeout" } else { "OnCrimewatchEngagementCreated" };
    for (pilot, other) in [(a, b), (b, a)] {
        world.notify_pilot(pilot, event, vec![Value::Int(other), Value::Int(until)]);
    }
    !active
}

fn expire(st: &mut State, a: i64, b: i64, now: i64) -> bool {
    if !st.engagements.get(&(a, b)).is_some_and(|until| *until <= now) { return false; }
    st.engagements.remove(&(a, b));
    st.engagements.remove(&(b, a));
    true
}

async fn sleep_until(until: i64) {
    loop {
        let remaining = until.saturating_sub(filetime_now());
        if remaining <= 0 { return; }
        let delay = ms_from_filetime_ticks(remaining).max(1) as u64;
        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
    }
}

pub(super) fn spawn_engagement(world: &Arc<World>, a: i64, b: i64) {
    let world = Arc::downgrade(world);
    tokio::spawn(async move {
        loop {
            let Some(until) = state().engagements.get(&(a, b)).copied() else { return };
            sleep_until(until).await;
            let Some(world) = world.upgrade() else { return };
            let mut st = state();
            if expire(&mut st, a, b, filetime_now()) {
                for (pilot, other) in [(a, b), (b, a)] {
                    world.notify_pilot(pilot, "OnCrimewatchEngagementEnded", vec![Value::Int(other)]);
                }
                return;
            }
        }
    });
}

#[cfg(all(test, feature = "tests-combat"))]
mod tests;
