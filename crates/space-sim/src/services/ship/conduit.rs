//! Real fleet Conduit travel for cynoTravelSvc.py's module/deployable commands.
//! Original request children retain their Clients through one owned cohort
//! settlement. Resident SDE dogma, fleet consent and game jump timers authorize
//! hull-native carrier and module-backed Conduits; structure conduits are unsupported.
use super::*;
use infinity_core::{consts::dogma::{jump_drive::*, ATTR_CAPACITOR_CAPACITY, ATTR_RECHARGE_RATE}, session::OnlineSession, time::filetime_now};
use infinity_storage::dao::{characters::jump_timers, items::loading::Item};
use crate::services::fleets;
use tokio::sync::oneshot;
mod admission;

pub(crate) struct Arrival {
    pub character: i64, pub ship: i64, pub dest: i64,
    pub ancestry: (i64, i64), pub cloak_until: i64, pub anchor: i64,
}
impl Arrival {
    pub(crate) fn apply(self, c: &mut Client) {
        super::finish_jump(c, self.character, self.ship, self.dest, self.ancestry, self.cloak_until);
        if self.character != self.anchor {
            c.notify("OnGroupJumpedPassenger", vec![Value::Int(self.anchor), Value::Int(self.dest)]);
        }
        c.world.post(self.dest, move |s| s.publish_destiny(self.ship, |stamp| vec![special_fx(stamp, self.ship, None, None, None,
            "effects.JumpDriveIn", false, 1, 0, Value::Int(SPECIAL_FX_UNSPECIFIED_DURATION), 0, None, 0, Value::None)]));
    }
}

#[derive(Clone)]
pub(crate) struct Cost {
    pub target: jump_drive::Target, pub fuel: (i32, i64), pub distance: f64,
    pub capacity: f64, pub tau: f64, pub capacitor: f64,
}
impl Cost {
    pub(crate) async fn spend_in(&self, tx: &(impl infinity_storage::Executor + ?Sized), outbox: &mut Outbox,
        sde: &infinity_sde::Sde, anchor: i64, ship: i64) -> Result<Vec<Item>, CallError> {
        jump_drive::spend_fuel(tx, outbox, sde, anchor, ship, self.fuel).await
    }
}
fn refusal() -> CallError { notify_error(messages::ship::JUMP_SOURCE_UNAVAILABLE) }

pub(super) async fn jump(c: &mut Client, deployable: bool, args: [i64; 3]) -> CallResult {
    let anchor = OnlineSession::from_session(&c.session).ok_or_else(refusal)?;
    let system = anchor.system_id.ok_or_else(refusal)?;
    let ship = anchor.ship_id.ok_or_else(refusal)?;
    let character = anchor.character_id;
    let (target, dest) = jump_drive::Target::capture(character, deployable, args)?;
    let distance = jump_drive::distance(&c.sde, system, dest)?;
    let family = c.world.with(dest, { let target = target.clone(); move |s| target.resolve(s, character) }).await.flatten().ok_or_else(refusal)?.0;
    let (selection, candidates) = fleets::conduit::candidates(character, anchor.session_id).ok_or_else(refusal)?;
    let (cost, selector, limit) = c.world.with(system, { let target = target.clone(); move |s| admission::price(s, ship, character, family, distance, target) }).await.ok_or_else(refusal)??;
    let mut possible = Vec::new();
    for (id, sid) in candidates {
        if let Some(expected) = c.world.online_session(id).filter(|e| e.session_id == sid && e.system_id == Some(system) && e.station_id.is_none() && e.ship_id.is_some()) {
            let old = jump_timers::get(&c.db, id).await.map_err(db_err)?;
            if old.is_some_and(|t| t.activation <= filetime_now()) { possible.push(expected); }
        }
    }
    let candidates = possible;
    let selected = c.world.with(system, move |s| {
        candidates.into_iter().filter(|e| admission::passenger(s, ship, e, selector).is_some()).take(limit).collect::<Vec<_>>()
    }).await.ok_or_else(refusal)?;
    let mut participants = vec![(anchor.clone(), c.notify_tx.clone())];
    let mut terminals = Vec::new();
    for expected in selected {
        let (ready, receipt) = oneshot::channel();
        let (terminal, outcome) = oneshot::channel();
        let account = expected.user_id.ok_or_else(refusal)?;
        if !crate::live_sessions::transport(account, crate::client::lifecycle::TransportRequest::Conduit {
            expected: expected.clone(), ready, terminal: outcome,
        }) { return Err(refusal()); }
        let sender = receipt.await.map_err(|_| refusal())?;
        participants.push((expected, sender));
        terminals.push(terminal);
    }
    let departing: Vec<_> = participants.iter().filter_map(|(expected, _)| expected.ship_id).collect();
    let through = target.field();
    c.world.with(system, move |s| {
        for ship in departing {
            s.command(ship, move |ball, stamp, _| {
                ball.stop();
                vec![event(stamp, "Stop", vec![Value::Int(ship)]), special_fx(stamp, ship, None, Some(through), Some(i64::from(family)),
                    "effects.JumpDriveOut", false, 1, 0, Value::Int(SPECIAL_FX_UNSPECIFIED_DURATION), 0, None, 0, Value::tuple([Value::Int(dest)]))]
            });
            s.invalidate_missile_target(ship);
        }
    }).await.ok_or_else(refusal)?;
    if !c.wait_pumping(system, JUMP_DELAY_MS).await.map_err(CallError::Internal)? { return Err(refusal()); }
    let count = terminals.len();
    let (reply, result) = oneshot::channel();
    let completion = Box::new(move |outcome: Result<Vec<Arrival>, CallError>| {
        match outcome {
            Ok(mut arrivals) => {
                let anchor = arrivals.remove(0);
                for (sender, arrival) in terminals.into_iter().zip(arrivals) { let _ = sender.send(arrival); }
                let _ = reply.send(Ok(anchor));
            }
            Err(error) => { drop(terminals); let _ = reply.send(Err(error)); }
        }
    });
    admission::execute(c, system, dest, family, cost, selection, participants, completion).await?;
    // No cancellation or socket failure may drop this wait after worker admission.
    let arrival = c.wait_conduit(result).await.map_err(|_| refusal())??;
    arrival.apply(c);
    c.notify("OnGroupJumpAnchorActivated", vec![Value::Int(dest), Value::Int(count as i64)]);
    Ok(Value::None)
}

#[cfg(all(test, feature = "tests-ships", feature = "tests-runtime"))]
mod tests;
