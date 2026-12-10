//! Undocking, flying and docking through the location-bound `ship` service and
//! system-bound `beyonce` remote ballpark. Destiny updates are consumed by
//! `eve/client/script/remote/michelle.py`; gate destinations are consumed by
//! `eve/client/script/parklife/autopilot.py`. Ship attributes and celestial
//! data come from the SDE; locations are persisted in game tables.
//! Ship shield, armor and hull condition are persisted in item dogma overrides.
//! Selected and unpiloted persistent hulls share fitted ball construction.
//! Warp requests freeze effective fitted speed with their scramble snapshot. Capacitor
//! pricing uses the current actor fit and mass at activation; a partial debit shortens
//! only that ship's route. Only a full arrival completes its destination callback.
//! Corruption warp-speed increases are not modeled. Queued warp movement is discarded
//! if the ship's persistent or combat membership generation changes before the boundary.
//! NPC undocks use static graphic exit channels and fitted ship movement values;
//! locator rotations and Upwell-specific undock behavior are not modeled.
//! `eve/client/script/ui/services/shipConfigSvc.py` reads persistent owner-bound
//! bay settings; shared-bay ancestry uses current fleet and corporation authority.
//! Physical hull dirt timestamps persist independently of owner-bound bay settings;
//! the cleaning service does not implement a wallet charge. Cold ball preparation
//! reads the same shared timestamp, and a committed change republishes the live
//! slim through the owning system actor without a dedicated notification.
//! Hull player-kill counts persist per physical hull; automatic final-blow
//! attribution follows the admitted original hull lifetime.
//! Stored ships retain their contents and condition; boarding leaves the old hull
//! unpiloted in space, while storing replaces it with a capsule. Launch placement
//! is server-selected surface-tangent geometry, not a captured retail offset.
//! Ejecting leaves the hull unpiloted in space and puts the pilot in a capsule at its position.
//!
//! Movement commands apply at destiny boundaries; jump and docking waits and arrival cloak
//! expiry use the actor tick. During the four-second jump wait, the source ballpark
//! receives jump-out effects before the session changes. In-range docking stops and
//! uncloaks the ship, sends acceptance, then waits 5.5 seconds while forwarding destiny
//! before persisting condition and changing session. Entosis links prevent warp, docking
//! and jumps until their actor-owned cleanup; a positive fitted disallowDocking
//! attribute refuses docking at admission and again before the transition.
//! Docking and gate ranges, as well as live warp targets, use positions sampled at
//! the system actor's time. GOTO stores an
//! absolute point; direction commands project a point from the current position and send
//! the raw direction. Accepting a dock or a gate or wormhole jump also cancels
//! the missiles still inbound on that ship; the ship's own missiles keep their targets.
//! A positive gate scramble status refuses a stargate jump after the range check.
//! Movement, stop, accepted warp, docking and jumping cancel arrival cloak through the system actor.
//! Carbonengine `Ballpark::WarpTo` (`Ballpark.cpp:4102-4113`) falls back to
//! GotoPoint with no WarpFX when the raw destination is strictly below 100 km;
//! exactly 100 km takes the full-warp path. Exit callbacks are transient and
//! cancelled by replacement movement or restart; collision and bump physics are absent.
//! Local-chat invites use an outside-space delay for session settlement.
//! NPC workers are outside this module's scope.
//! Completed dock, undock, jump and committed ship loss hand off lifecycle events.
//! A committed loss writes the destroyed ship's removal batch to the pilot's
//! connection before the session switches to the escape ship, capsule or home.
//! Initial ballpark state and later updates share the binding's ordered stream.
//! Successful gate and wormhole arrivals record destination jumps and visits in
//! the same transaction as the persisted ship and character locations.
//! Asset boundaries acquire physical hull gates before system snapshot gates;
//! owned workers retain them through transaction publication and disposition.

use infinity_service::call::{db_err, Call, CallError, CallResult};
use infinity_service::call::notify_error;
use infinity_service::identity::Identity;
use crate::client::Client;
use infinity_core::consts::{dogma::{ATTR_DISALLOW_DOCKING, ATTR_GATE_SCRAMBLE_STATUS}, FILETIME_SECOND, UE_LOCID};
use crate::db::outbox::Outbox;
use crate::lua::events::GameEvent;
use infinity_storage::dao::{characters::ship as character_dao, items::ship as item_dao};
use infinity_core::messages;
use crate::space::{self, event, special_fx, Ball, CLOAK_RESTORE, SPECIAL_FX_UNSPECIFIED_DURATION};
use infinity_core::vector::V3;
use crate::space::system::{warp::WarpDestination, warp_arrival::{ArrivalCallback, WarpArrivalId}};
use marshal::Value;
use tracing::info;
use std::sync::Arc;
pub(crate) mod loss;
pub(crate) mod killmarks;
#[cfg(all(test, any(feature = "tests-ships", feature = "tests-combat", feature = "tests-gateway")))]
#[path = "tests/transition_fixture.rs"]
pub(in crate::services) mod transition_fixture;


/// Existing server policy: round to nearest milli-AU/s and floor at 500.
const MIN_SHIP_WARP_FACTOR: i64 = 500;

/// Docking interaction range in metres (`menusvc.DEFAULT_INTERACTION_RANGE`).
const DOCKING_RANGE: f64 = 2500.0;

/// Docking acceptance delay in milliseconds (`appConst.invulnerabilityDocking`).
const DOCK_DELAY_MS: u64 = 5500;

fn required<T>(value: Option<T>, field: &str) -> Result<T, CallError> {
    value.ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing SDE {field}")))
}

fn ancestry(sde: &infinity_sde::Sde, system: i64) -> Result<(i64, i64), CallError> {
    let row = required(sde.map.system(system), "solar system")?;
    Ok((required(row.constellation_id, "constellation ID")?, required(row.region_id, "region ID")?))
}

struct GateRow { dest_solar_system_id: i64, x: f64, y: f64, z: f64, radius: f64 }

fn gate_destination(sde: &infinity_sde::Sde, from: i64, to: i64, system: i64) -> Result<Option<GateRow>, CallError> {
    let Some(gate) = sde.map.stargate(from) else { return Ok(None); };
    if gate.solar_system_id != Some(system) || gate.dest_stargate_id != Some(to) { return Ok(None); }
    let Some(dest_system) = gate.dest_solar_system_id else { return Ok(None); };
    if sde.map.system(dest_system).is_none() { return Ok(None); }
    let Some(celestial) = sde.map.celestial(to) else { return Ok(None); };
    if celestial.type_id.and_then(|id| i32::try_from(id).ok()).and_then(|id| sde.types.get(id)).is_none() { return Ok(None); }
    Ok(Some(GateRow {
        dest_solar_system_id: dest_system,
        x: required(celestial.x, "gate x")?, y: required(celestial.y, "gate y")?, z: required(celestial.z, "gate z")?,
        radius: f64::from(sde.celestial_radius(celestial)),
    }))
}


fn f(v: Option<&Value>) -> f64 {
    v.and_then(|v| v.as_float()).unwrap_or(0.0)
}


/// Refuse docking, gate jumps and ejecting while the pilot's weapons timer runs (crimewatch).
fn check_weapons_timer(char_id: i64, what: &str) -> Result<(), CallError> {
    match super::crimewatch::weapons_timer(char_id) {
        Some(until) => {
            let secs = ((until - infinity_core::time::filetime_now()) / 10_000_000).max(1);
            Err(CallError::User {
                msg: messages::MSG_CUSTOM_NOTIFY.into(),
                dict: vec![("notify".into(), Value::unicode(messages::weapons_timer_message(secs, what)))],
            })
        }
        None => Ok(()),
    }
}


pub(crate) struct SessionChange {
    pub updates: Vec<(&'static str, Value)>,
}

fn dock_blocked(s: &mut space::System, ship: i64) -> bool {
    super::effects::cyno::action_blocked(s, ship, ATTR_DISALLOW_DOCKING)
        || s.with_combat_fit(ship, |fit, key, _| fit.dogma.value(key, ATTR_DISALLOW_DOCKING) > 0.0).unwrap_or(false)
}

/// Native jump/dock dbuffs forbid every ordinary drive transfer; gate
/// scramble additionally applies to the stargate admission itself.
fn jump_blocked(s: &mut space::System, ship: i64, gate: bool) -> bool {
    s.with_combat_fit(ship, |fit, key, _|
        fit.dogma.value(key, infinity_core::consts::dogma::ATTR_DISALLOW_DRIVE_JUMPING) > 0.0
            || gate && fit.dogma.value(key, ATTR_GATE_SCRAMBLE_STATUS) > 0.0).unwrap_or(false)
}

pub(crate) async fn dock<O: observer::DockObserver>(
    identity: &Identity, db: &crate::db::Db, world: &space::World, space_system: Option<i64>,
    station: i64, mut observer: Option<&mut O>,
) -> Result<SessionChange, CallError> {
    let (Some(system), Some(ship)) = (space_system, identity.ship_id) else {
        return Err(CallError::User { msg: messages::MSG_DOCKING_REQUEST_DENIED.into(), dict: vec![] });
    };
    check_weapons_timer(identity.char_id, messages::WEAPONS_TIMER_DOCK)?;
    let accepted = world.with(system, move |s| {
        if space::sovereignty::links::blocks(s, ship) {
            return Err(infinity_service::call::notify_error(messages::effects::ENTOSIS_ACTION_BLOCKED));
        }
        if super::effects::active_cycle::mode_locked(s, ship) {
            return Err(infinity_service::call::notify_error(messages::effects::MODE_ACTION_BLOCKED));
        }
        let gap = s.ball(ship).zip(s.ball(station)).map(|(b, station)|
            space::dist(b.position_at(s.now_ms()), station.position_at(s.now_ms()))
                - b.radius as f64 - station.radius as f64);
        if gap.is_none_or(|g| g > DOCKING_RANGE) {
            return Err(CallError::User { msg: messages::MSG_DOCKING_REQUEST_DENIED.into(), dict: vec![] });
        }
        if dock_blocked(s, ship) {
            return Err(CallError::User { msg: messages::MSG_DOCKING_REQUEST_DENIED.into(), dict: vec![] });
        }
        s.abort_safe_logoff(ship, space::safe_logoff::Reason::Session);
        s.command(ship, |b, t, _| {
            b.stop();
            vec![event(t, "Stop", vec![Value::Int(b.id)])]
        });
        s.uncloak(ship);
        s.invalidate_missile_target(ship);
        Ok(())
    }).await.ok_or_else(|| CallError::User {
        msg: messages::MSG_DOCKING_REQUEST_DENIED.into(), dict: vec![],
    })?;
    accepted?;
    if let Some(observer) = observer.as_mut() {
        observer.accepted(station);
        if !observer.wait_pumping(system, DOCK_DELAY_MS).await? {
            return Err(CallError::Internal(anyhow::anyhow!("system actor stopped during docking wait")));
        }
    }
    let destination = transport::station::resolve(world.sde().as_ref(), station)?;
    if destination.system_id != system {
        return Err(CallError::User { msg: messages::MSG_DOCKING_REQUEST_DENIED.into(), dict: vec![] });
    }
    // Refuse new loaded use on the departing hull and wait out admitted finite
    // work before the market guard serializes the boundary transaction.
    let held_loaded = space::system::boarding::quiesce_ship_loaded(world, system, &[ship]).await
        .map_err(|refusal| refusal.into_call_error(CallError::User { msg: messages::MSG_DOCKING_REQUEST_DENIED.into(), dict: vec![] }))?;
    let admission = world.admission(system).map_err(db_err)?;
    let market = infinity_economy::market::lock().await;
    let ship_guard = world.lock_ship(ship).await;
    admission.check().map_err(db_err)?;
    let gate = world.lock_condition_snapshot(system).await.map_err(db_err)?;
    let char_id = identity.char_id;
    let transition = world.with(system, move |s| {
        if space::sovereignty::links::blocks(s, ship) {
            return Err(infinity_service::call::notify_error(messages::effects::ENTOSIS_ACTION_BLOCKED));
        }
        if char_id != 0 && s.pilot_ball(char_id).is_none_or(|ball| ball.id != ship) {
            return Err(CallError::User { msg: messages::MSG_DOCKING_REQUEST_DENIED.into(), dict: vec![] });
        }
        if super::effects::active_cycle::mode_locked(s, ship) {
            return Err(infinity_service::call::notify_error(messages::effects::MODE_ACTION_BLOCKED));
        }
        if dock_blocked(s, ship) {
            return Err(CallError::User { msg: messages::MSG_DOCKING_REQUEST_DENIED.into(), dict: vec![] });
        }
        let mut transition = s.begin_condition_transitions(&[ship]).ok_or_else(|| CallError::User {
            msg: messages::MSG_DOCKING_REQUEST_DENIED.into(), dict: vec![],
        })?;
        transition.held_loaded = Some(held_loaded);
        transition.ship_hold = Some(space::system::boarding::TransitionShipHold::One(ship_guard));
        Ok(transition)
    }).await.ok_or_else(|| CallError::User {
        msg: messages::MSG_DOCKING_REQUEST_DENIED.into(), dict: vec![],
    })??;
    world.checkpoint_dock(db.clone(), char_id, ship, system, destination, transition, market, gate, admission).await?;
    if let Some(observer) = observer {
        observer.unobserve();
    }
    Ok(SessionChange {
        updates: vec![("solarsystemid", Value::None), ("stationid", Value::Int(station))],
    })
}

/// Jump range: ship and gate surfaces within this distance (m).
const JUMP_RANGE: f64 = 2500.0;


/// Stargate jump delay (ballparkCommon/jumpdelay.py: appConst.invulnerabilityJumping, ms):
/// the gate animation plays this long before the session moves to the next system.
const JUMP_DELAY_MS: u64 = 4000;
/// Existing server policy: allow the session change to settle before inviting Local chat.
const LOCAL_CHAT_INVITE_DELAY_MS: u64 = 2000;
/// Existing server timing for stopping the wormhole effects.CloakRegardless effect.
const WORMHOLE_EFFECT_STOP_DELAY_MS: u64 = 3000;
/// Arrival cloak duration in seconds (`appConst.invulnerabilityRestoring`).
const JUMP_CLOAK_SECONDS: i64 = 60;

async fn publish_ship(world: &space::World, system: i64, ship: balls::PreparedShip,
    market: &infinity_economy::market::economy_lock::Guard) -> Result<(), CallError> {
    world.system_locked(system, market).await.map_err(CallError::Internal)?;
    let cold = crate::services::crimewatch::law::LawCold::acquire(world).await;
    let mut ship = ship;
    crate::services::ship::balls::bind_law(&mut ship, world, &cold).await?;
    let installed = world.with(system, move |s| {
        if s.contains(ship.ball.id) { return false; }
        ship.install(s, |s, ball| s.add_ship(ball));
        true
    }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("system actor stopped")))?;
    if !installed { return Err(CallError::Internal(anyhow::anyhow!("ship already present in system"))); }
    Ok(())
}

/// Checkpoint and transfer the same live hull while the caller holds market.
async fn transfer_ship(c: &mut Client, system: i64, dest: i64, ship: i64, char_id: i64,
    pos: V3, ancestry: (i64, i64), cloaked: bool, market: infinity_economy::market::economy_lock::Guard,
    held_loaded: space::system::boarding::HeldLoaded,
    source: crate::space::containment::ActorAdmission, destination: Option<crate::space::containment::ActorAdmission>,
    jump_cost: Option<jump_drive::Cost>, mut wormhole: Option<super::exploration::sites::WormholeTransit>,
    source_gate: Option<i64>) -> Result<Option<i64>, CallError> {
    let ship_guard = c.world.lock_ship(ship).await;
    destination.as_ref().map(|admission| admission.check()).transpose().map_err(db_err)?;
    c.world.system_locked(dest, &market).await.map_err(CallError::Internal)?;
    if cloaked {
        if let Err(position) = c.world.request_entry(dest, char_id).await {
            info!(target: "infinity_server::services::ship", user = c.login.user_id, "jump into {dest} queued at {position}");
            let msg = if position == 0 { "SystemCheck_JumpFailed_Loading" } else { "SystemCheck_JumpFailed_Queued" };
            return Err(CallError::User {
                msg: msg.into(),
                dict: vec![("system".into(), Value::tuple([Value::Int(UE_LOCID), Value::Int(dest)])), ("position".into(), Value::Int(position.max(1)))],
            });
        }
    }
    let first = system.min(dest);
    let second = system.max(dest);
    let mut gates = vec![c.world.lock_condition_snapshot(first).await.map_err(db_err)?];
    if second != first { gates.push(c.world.lock_condition_snapshot(second).await.map_err(db_err)?); }
    let family = if let Some(cost) = &jump_cost {
        let target = cost.target.clone();
        Some(c.world.with(dest, move |s| target.resolve(s, char_id)).await.flatten()
            .ok_or_else(|| notify_error(messages::ship::JUMP_SOURCE_UNAVAILABLE))?.0)
    } else { None };
    let (transition, ball, jump_cost, wormhole) = c.world.with(system, move |s| {
        if cloaked && space::sovereignty::links::blocks(s, ship) {
            return Err(infinity_service::call::notify_error(messages::effects::ENTOSIS_ACTION_BLOCKED));
        }
        // Ordinary cloaked transfers recheck the mode lock immediately
        // before the condition transition; GM teleport never reaches here.
        if cloaked && super::effects::active_cycle::mode_locked(s, ship) {
            return Err(infinity_service::call::notify_error(messages::effects::MODE_ACTION_BLOCKED));
        }
        if cloaked && jump_blocked(s, ship, false) {
            return Err(CallError::User { msg: messages::MSG_GATE_SCRAMBLED.into(), dict: vec![] });
        }
        let ball = s.pilot_ball(char_id).filter(|ball| ball.id == ship)
            .ok_or_else(|| infinity_service::call::notify_error(messages::MUST_BE_IN_SPACE))?.clone();
        let jump_cost = match (jump_cost, family) {
            (Some(cost), Some(family)) => Some(cost.refresh(s, ship, char_id, family)?),
            _ => None,
        };
        if let Some(transit) = wormhole.as_mut() { transit.capture(s, ship)?; }
        let mut transition = s.begin_condition_transitions(&[ship])
            .ok_or_else(|| infinity_service::call::notify_error(messages::MUST_BE_IN_SPACE))?;
        transition.held_loaded = Some(held_loaded);
        transition.ship_hold = Some(space::system::boarding::TransitionShipHold::One(ship_guard));
        Ok((transition, ball, jump_cost, wormhole))
    }).await.ok_or_else(|| infinity_service::call::notify_error(messages::MUST_BE_IN_SPACE))??;
    let row = infinity_storage::dao::items::space_ships::FreeShip {
        item_id: ship, type_id: ball.type_id, owner_id: ball.owner_id,
        corporation_id: ball.corp_id, alliance_id: ball.alliance_id, pos,
    };
    let security = super::crimewatch::security_status(&c.db, char_id).await?;
    let mut prepared = balls::piloted(&c.db, c.sde.clone(), &row, char_id, security).await?;
    let cloak_until = cloaked.then(|| infinity_core::time::filetime_now() + JUMP_CLOAK_SECONDS * FILETIME_SECOND);
    if let Some(until) = cloak_until {
        prepared.ball.cloak = CLOAK_RESTORE;
        prepared.ball.cloak_until = until;
    }
    c.world.checkpoint_transfer(c.db.clone(), char_id, ship, system, dest, pos, ancestry,
        prepared, cloak_until, transition, Some(market), gates, (source, destination), jump_cost, wormhole, source_gate, None).await?;
    Ok(cloak_until)
}

/// Abyss movement uses the same condition and inventory boundary as ordinary jumps.
pub(crate) async fn transfer_abyssal(db: &crate::db::Db, world: &Arc<space::World>,
    identity: &Identity, source: i64, dest: i64, position: V3,
    intent: crate::services::abyssal::transfer::Intent) -> Result<(), CallError> {
    Box::pin(async move {
    let ship = identity.ship_id.ok_or_else(|| notify_error(messages::MUST_BE_IN_SPACE))?;
    let character = identity.char_id;
    let admission = world.admission(source).map_err(db_err)?;
    let destination = world.admission(dest).map_err(db_err)?;
    let evacuation = intent.is_evacuation();
    let quiesce = async {
        loop {
            match space::system::boarding::quiesce_ship_loaded(world, source, &[ship]).await {
                Err(space::system::boarding::LoadedQuiesceRefusal::Busy) if evacuation =>
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await,
                result => break result,
            }
        }
    };
    let held_loaded = if evacuation {
        tokio::time::timeout(std::time::Duration::from_secs(10), quiesce).await
            .map_err(|_| super::abyssal::refusal(super::abyssal::INVALID))?
    } else { quiesce.await }
        .map_err(|error| error.into_call_error(super::abyssal::refusal(super::abyssal::INVALID)))?;
    let ship_guard = world.lock_ship(ship).await;
    world.system(dest).await.map_err(CallError::Internal)?;
    admission.check().map_err(db_err)?;
    destination.check().map_err(db_err)?;
    let mut gates = vec![world.lock_condition_snapshot(source.min(dest)).await.map_err(db_err)?];
    if source != dest { gates.push(world.lock_condition_snapshot(source.max(dest)).await.map_err(db_err)?); }
    let (transition, ball) = world.with(source, move |s| {
        if !evacuation { super::abyssal::access::check_ship(s, character, ship)?; }
        let ball = s.pilot_ball(character).filter(|ball| ball.id == ship)
            .ok_or_else(|| notify_error(messages::MUST_BE_IN_SPACE))?.clone();
        let mut transition = s.begin_condition_transitions(&[ship])
            .ok_or_else(|| notify_error(messages::MUST_BE_IN_SPACE))?;
        transition.held_loaded = Some(held_loaded);
        transition.ship_hold = Some(space::system::boarding::TransitionShipHold::One(ship_guard));
        Ok::<_, CallError>((transition, ball))
    }).await.ok_or_else(|| notify_error(messages::MUST_BE_IN_SPACE))??;
    let row = infinity_storage::dao::items::space_ships::FreeShip {
        item_id: ship, type_id: ball.type_id, owner_id: ball.owner_id,
        corporation_id: ball.corp_id, alliance_id: ball.alliance_id, pos: position,
    };
    let security = super::crimewatch::security_status(db, character).await?;
    let prepared = balls::piloted(db, world.sde().clone(), &row, character, security).await?;
    world.checkpoint_transfer(db.clone(), character, ship, source, dest, position,
        ancestry(world.sde(), dest)?, prepared, None, transition, None, gates,
        (admission, Some(destination)), None, None, None, Some(intent)).await
    }).await
}

/// Install an arriving ship with the actor-managed restoring cloak.
pub(super) async fn arrive_cloaked(world: &crate::space::World, system: i64, mut ship: balls::PreparedShip,
    market: &infinity_economy::market::economy_lock::Guard) -> Result<i64, CallError> {
    let cloak_until = infinity_core::time::filetime_now() + JUMP_CLOAK_SECONDS * FILETIME_SECOND;
    ship.ball.cloak = CLOAK_RESTORE;
    ship.ball.cloak_until = cloak_until;
    publish_ship(world, system, ship, market).await?;
    Ok(cloak_until)
}

/// Send the restoring cloak timer after the arrival session change.
pub(super) fn notify_jump_cloak(c: &mut Client, ship: i64, cloak_until: i64) {
    c.notify("OnJumpCloakUpdated", vec![Value::Int(ship), Value::Int(cloak_until), Value::Int(JUMP_CLOAK_SECONDS * FILETIME_SECOND)]);
}

/// CmdStargateJump(fromStargateID, toStargateID, shipID): leave through the gate and
/// arrive, cloaked, next to its destination gate in the neighbouring system.
async fn stargate_jump(c: &mut Client, from_gate: i64, to_gate: i64) -> CallResult {
    let (Some(system), Some(ship), Some(char_id)) = (c.session.int("solarsystemid"), c.session.int("shipid"), c.session.int("charid")) else {
        return Err(CallError::User { msg: messages::MSG_JUMP_GATE_HAS_NO_DESTINATION.into(), dict: vec![] });
    };
    check_weapons_timer(char_id, messages::WEAPONS_TIMER_JUMP)?;
    let dest = gate_destination(&c.sde, from_gate, to_gate, system)?
        .ok_or_else(|| CallError::User { msg: messages::MSG_JUMP_GATE_HAS_NO_DESTINATION.into(), dict: vec![] })?;
    let dest_system: i64 = dest.dest_solar_system_id;

    // In range of the gate, and not gate-scrambled? One actor turn reads both:
    // the distance scalar first, then the ship's resident fit, so a missing
    // combat record refuses nothing extra.
    let (gap, gate_scrambled) = c.world.with(system, move |s| {
        let (b, gate) = (s.ball(ship)?, s.ball(from_gate)?);
        let gap = space::dist(b.position_at(s.now_ms()), gate.position_at(s.now_ms()))
            - gate.radius as f64
            - b.radius as f64;
        let scrambled = jump_blocked(s, ship, true);
        Some((gap, scrambled))
    }).await.flatten().unwrap_or((f64::MAX, false));
    if gap > JUMP_RANGE {
        return Err(CallError::User { msg: messages::MSG_NOT_CLOSE_ENOUGH_TO_JUMP.into(), dict: vec![("maxdist".into(), Value::Int(JUMP_RANGE as i64))] });
    }
    if gate_scrambled {
        return Err(CallError::User { msg: messages::MSG_GATE_SCRAMBLED.into(), dict: vec![] });
    }
    // Arrive a few kilometres off the destination gate, on a heading fixed per gate pair.
    let gate_pos: [f64; 3] = [dest.x, dest.y, dest.z];
    let a = ((from_gate ^ to_gate) % 360) as f64 * std::f64::consts::PI / 180.0;
    let dist = dest.radius + 5000.0;
    let pos = [gate_pos[0] + a.cos() * dist, gate_pos[1], gate_pos[2] + a.sin() * dist];
    let out = Jump { through: from_gate, source_gate: Some(from_gate), guid: "effects.JumpOut", other_type: None, dest_system, pos };
    jump_out_and_arrive(c, system, ship, char_id, out).await?;
    info!(target: "infinity_server::services::ship", user = c.login.user_id, "ship {ship} jumped {from_gate} ({system}) -> {to_gate} ({dest_system})");
    Ok(Value::None)
}

/// A jump out of `system` through `through` (a gate, a wormhole) to `pos` in `dest_system`.
pub(super) struct Jump {
    pub through: i64,
    /// Accepted departure stargate; other transfer sources never supply one.
    pub source_gate: Option<i64>,
    pub guid: &'static str,
    pub other_type: Option<i64>,
    pub dest_system: i64,
    pub pos: V3,
}

/// Leave through a gate or wormhole: play the jump-out effect where everyone sees it, wait
/// out the animation, then arrive cloaked in the destination system and move the session.
pub(super) async fn jump_out_and_arrive(c: &mut Client, system: i64, ship: i64, char_id: i64, jump: Jump) -> Result<(), CallError> {
    let Jump { through, source_gate, guid, other_type, dest_system, pos } = jump;
    let (constellation, region) = ancestry(&c.sde, dest_system)?;
    // Destination exploration loading happens at the caller before admission:
    // its expiry path must never recursively acquire this connection gate.
    let wormhole = if guid == "effects.JumpOutWormhole" {
        Some(super::exploration::sites::WormholeTransit::admit(through, char_id).await?)
    } else { None };

    // Jump out where everyone can see it, and let the gate animation run.
    c.world.with(system, move |s| {
        if space::sovereignty::links::blocks(s, ship) {
            return Err(infinity_service::call::notify_error(messages::effects::ENTOSIS_ACTION_BLOCKED));
        }
        if s.super_weapon_jump_cloak_until(ship).is_some_and(|until| until > s.now_ms()) {
            return Err(infinity_service::call::notify_error(messages::super_weapon::JUMP_LOCKED));
        }
        if super::effects::active_cycle::mode_locked(s, ship) {
            return Err(infinity_service::call::notify_error(messages::effects::MODE_ACTION_BLOCKED));
        }
        if jump_blocked(s, ship, false) {
            return Err(CallError::User { msg: messages::MSG_GATE_SCRAMBLED.into(), dict: vec![] });
        }
        s.abort_safe_logoff(ship, space::safe_logoff::Reason::Session);
        s.uncloak(ship);
        s.command(ship, move |b, t, _| {
            b.stop();
            vec![
                event(t, "Stop", vec![Value::Int(b.id)]),
                special_fx(t, b.id, None, Some(through), other_type, guid, false, 1, 0,
                    Value::Int(SPECIAL_FX_UNSPECIFIED_DURATION), 0, None, 0,
                    Value::tuple([Value::Int(dest_system)])),
            ]
        });
        s.invalidate_missile_target(ship);
        Ok(())
    }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("source system actor stopped")))??;
    if !c.wait_pumping(system, JUMP_DELAY_MS).await.map_err(CallError::Internal)? {
        return Err(CallError::Internal(anyhow::anyhow!("source system actor stopped during jump wait")));
    }
    let source = c.world.admission(system).map_err(db_err)?;
    let destination = (dest_system != system).then(|| c.world.admission(dest_system)).transpose().map_err(db_err)?;
    // Refuse new loaded use on the departing hull and wait out admitted finite
    // work before the market guard serializes the boundary transaction.
    let held_loaded = space::system::boarding::quiesce_ship_loaded(&c.world, system, &[ship]).await
        .map_err(|refusal| refusal.into_call_error(infinity_service::call::notify_error(messages::fitting::CHARGES_SETTLING)))?;
    let market = infinity_economy::market::lock().await;
    source.check().map_err(db_err)?;
    let cloak_until = transfer_ship(c, system, dest_system, ship, char_id, pos, (constellation, region), true, market, held_loaded, source, destination, None, wormhole, source_gate).await?
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("jump cloak missing")))?;
    finish_jump(c, char_id, ship, dest_system, (constellation, region), cloak_until);
    // effects.JumpOutWormhole hides the jumping ship with a repeating client-side
    // CloakRegardless effect; it ends only when told to, once the pilot sees the new system.
    if guid == "effects.JumpOutWormhole" {
        c.world.post(dest_system, move |s| {
            let Some(token) = s.capture_ball(ship) else { return };
            s.schedule(WORMHOLE_EFFECT_STOP_DELAY_MS, move |s| {
                if s.ball_token_current(token) {
                    s.publish_destiny(ship, |stamp| vec![special_fx(stamp, ship, None, None, None,
                        "effects.CloakRegardless", false, 0, 0, Value::Int(SPECIAL_FX_UNSPECIFIED_DURATION),
                        0, None, 0, Value::None)]);
                }
            });
        });
    }
    Ok(())
}

pub(crate) fn finish_jump(c: &mut Client, character: i64, ship: i64, dest: i64, ancestry: (i64, i64), until: i64) {
    c.leave_space();
    c.change_session(vec![
        ("solarsystemid", Value::Int(dest)), ("solarsystemid2", Value::Int(dest)),
        ("constellationid", Value::Int(ancestry.0)), ("regionid", Value::Int(ancestry.1)),
    ]);
    notify_jump_cloak(c, ship, until);
    let chat = c.chat.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(LOCAL_CHAT_INVITE_DELAY_MS)).await;
        chat.invite(character, &format!("local_{dest}"));
    });
}



/// Apply a committed ship loss to the connected pilot's session.
pub async fn lose_ship(c: &mut Client, ship: i64, replacement_ship: i64, home: Option<(i64, i64, i64, i64)>, _pos: [f64; 3]) -> Result<(), CallError> {
    let (Some(char_id), Some(system)) = (c.session.int("charid"), c.session.int("solarsystemid")) else { return Ok(()) };
    if c.session.int("shipid") != Some(ship) { return Ok(()); }
    // The committed loss's destroy/removal batch must reach the pilot's connection
    // before the session switch to the replacement ship or the home station.
    if home.is_some() {
        c.notify("OnPodDeath", vec![]);
        c.notify("OnPlayerPodDeath", vec![]);
    }
    c.flush_destiny_actions(system).await.map_err(CallError::Internal)?;
    if let Some((station, system, constellation, region)) = home {
        c.notify("OnPodKilled", vec![Value::Int(ship)]);
        c.leave_space();
        c.change_session(vec![
            ("solarsystemid", Value::None), ("stationid", Value::Int(station)),
            ("solarsystemid2", Value::Int(system)), ("constellationid", Value::Int(constellation)),
            ("regionid", Value::Int(region)), ("shipid", Value::Int(replacement_ship)),
        ]);
        Ok(())
    } else {
        info!(target: "infinity_server::services::ship", user = c.login.user_id, "ship {ship} lost; {char_id} moved to ship {replacement_ship}");
        c.change_session(vec![("shipid", Value::Int(replacement_ship))]);
        send_state(c).await
    }
}

/// Push the full destiny state for the client's current system (on beyonce bind / UpdateStateRequest).
pub async fn send_state(c: &mut Client) -> Result<(), CallError> {
    let (Some(system), Some(ship)) = (c.session.int("solarsystemid"), c.session.int("shipid")) else { return Ok(()) };
    super::abyssal::access::authorize_state(&c.db, &c.world, &Identity::from_session(&c.session), system, ship).await?;
    c.reset_destiny();
    c.world.observe(system, c.login.client_id, ship, c.destiny_tx.clone()).await.map_err(CallError::Internal)?;
    c.drain_destiny();
    Ok(())
}

/// Steer or stop the ship, dropping a jump cloak. A recloner-protected ball
/// compares the command intent in the actor admission: refused, duplicate or
/// unchanged requests keep the ordinary wire result and never touch the
/// arrival receipt; a real changed command awaits its durable consume before
/// it enters the ordered queue.
pub(crate) async fn movement(identity: &Identity, world: &space::World, space_system: Option<i64>, command: space::system::navigation::NavigationCommand) -> CallResult {
    let (Some(system), Some(ship)) = (space_system, identity.ship_id) else { return Ok(Value::None) };
    let admission = world.with(system, move |s| match s.navigation_admission(ship, command) {
        space::system::navigation::NavAdmission::Ordinary => {
            s.drop_jump_cloak(ship);
            s.command(ship, move |ball, stamp, s| command.apply(ball, stamp, s));
            space::system::navigation::NavAdmission::Ordinary
        }
        other => other,
    }).await;
    match admission {
        Some(space::system::navigation::NavAdmission::Pending(rx)) => match rx.await {
            Ok(Ok(space::recloner::actions::Resolution::Applied)) => Ok(Value::None),
            Ok(Ok(space::recloner::actions::Resolution::Released)) => Err(notify_error(messages::effects::COMBAT_CAPACITY_FULL)),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(CallError::Internal(anyhow::anyhow!("arrival consume unresolved"))),
        },
        _ => Ok(Value::None),
    }
}

pub(crate) async fn warp_to(identity: &Identity, db: &crate::db::Db, world: &space::World, space_system: Option<i64>,
    destination: WarpDestination, on_arrival: Option<ArrivalCallback>) -> CallResult {
    if !destination.is_valid() { return Ok(Value::None); }
    let (Some(system), Some(ship)) = (space_system, identity.ship_id) else { return Ok(Value::None) };
    let guard = match on_arrival {
        Some(callback) => match world.begin_warp_arrival(system, callback).await {
            Some(guard) => Some(guard), None => return Ok(Value::None),
        },
        None => None,
    };
    warp_pilot(db, world, system, identity.char_id, ship, destination, guard.as_ref().map(|g| g.id()), None).await?;
    Ok(Value::None)
}

pub(super) async fn warp_destination(identity: &Identity, db: &crate::db::Db, world: &space::World, space_system: Option<i64>,
    order: Option<super::fleets::warp::Order>, destination: WarpDestination, on_arrival: Option<ArrivalCallback>, fleet_destination: Value) -> CallResult {
    let on_arrival = match space_system {
        Some(system) => super::exploration::dungeons::instances::departure(world, identity.char_id, system, on_arrival).await,
        None => on_arrival,
    };
    match order {
        Some(order) => super::fleets::warp::execute(db, world, space_system, order, destination, on_arrival, fleet_destination).await,
        None => warp_to(identity, db, world, space_system, destination, on_arrival).await,
    }
}

pub(crate) fn fitted_warp_factor(fit: &super::fit::Fit, key: infinity_dogma::Key) -> Result<i64, CallError> {
    use infinity_core::consts::dogma::{ATTR_BASE_WARP_SPEED, ATTR_WARP_SPEED_MULTIPLIER};
    let base = fit.dogma.value(key, ATTR_BASE_WARP_SPEED);
    let multiplier = fit.dogma.value(key, ATTR_WARP_SPEED_MULTIPLIER);
    if !base.is_finite() || base <= 0.0 || !multiplier.is_finite() || multiplier <= 0.0 {
        return Err(CallError::Internal(anyhow::anyhow!("invalid fitted warp speed attributes")));
    }
    Ball::warp_factor_from_speed(base * multiplier)
        .map(|factor| factor.max(MIN_SHIP_WARP_FACTOR))
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("invalid fitted warp speed")))
}

/// Load and fence each pilot's own fit, retrying stale projection snapshots.
pub(super) async fn warp_pilot(db: &crate::db::Db, world: &space::World, system: i64, pilot: i64, ship: i64,
    destination: WarpDestination, arrival: Option<WarpArrivalId>,
    order: Option<std::sync::Arc<super::fleets::warp::Order>>) -> Result<bool, CallError> {
    loop {
        let fit = super::fit::Fit::load_in_space(db, world, system, pilot, ship).await?;
        let Some(revision) = fit.projection_revision() else { return Ok(false) };
        let scrambled = fit.dogma.value(infinity_dogma::Key::Ship, infinity_core::consts::dogma::ATTR_WARP_SCRAMBLE_STATUS) > 0.0;
        let factor = fitted_warp_factor(&fit, infinity_dogma::Key::Ship)?;
        let is_fleet = order.is_some();
        let guard = order.clone();
        let result = world.with(system, move |s| {
            if let Some(order) = guard {
                super::fleets::warp::commit(s, &order, pilot, ship, |s| commit_warp(s, ship, revision, scrambled, factor, destination, arrival))
            } else {
                Some(commit_warp(s, ship, revision, scrambled, factor, destination, arrival))
            }
        }).await.flatten().unwrap_or(WarpSubmission { admission: WarpCommit::Unavailable, completion: None });
        match result.admission {
            WarpCommit::Queued => {
                // A protected queueing is a submission: the accepted warp
                // enters the ordered stream only after its consume resolves.
                if let Some(completion) = result.completion {
                    return match completion.await {
                        Ok(Ok(space::recloner::actions::Resolution::Applied)) => Ok(true),
                        Ok(Ok(space::recloner::actions::Resolution::Released)) => Ok(false),
                        Ok(Err(error)) => Err(error),
                        Err(_) => Err(CallError::Internal(anyhow::anyhow!("arrival consume unresolved"))),
                    };
                }
                return Ok(true);
            }
            WarpCommit::RetryProjection => continue,
            WarpCommit::Unavailable => return Ok(false),
            WarpCommit::EntosisBlocked if !is_fleet => return Err(infinity_service::call::notify_error(messages::effects::ENTOSIS_ACTION_BLOCKED)),
            WarpCommit::ModeBlocked if !is_fleet => return Err(infinity_service::call::notify_error(messages::effects::MODE_ACTION_BLOCKED)),
            WarpCommit::Scrambled if !is_fleet => return Err(infinity_service::call::notify_error(messages::effects::WARP_SCRAMBLED)),
            WarpCommit::Immobile if !is_fleet => return Err(infinity_service::call::notify_error(messages::super_weapon::WARP_LOCKED)),
            WarpCommit::EntosisBlocked | WarpCommit::ModeBlocked | WarpCommit::Scrambled | WarpCommit::Immobile => return Ok(false),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WarpCommit { Queued, RetryProjection, Scrambled, Immobile, EntosisBlocked, ModeBlocked, Unavailable }

/// The warp admission's result plus, for a protected first action, the
/// resolution the caller awaits before reporting success.
pub(crate) struct WarpSubmission {
    pub(crate) admission: WarpCommit,
    pub(super) completion: Option<tokio::sync::oneshot::Receiver<Result<space::recloner::actions::Resolution, CallError>>>,
}

pub(crate) fn commit_warp(s: &mut space::System, ship: i64, revision: u64, scrambled: bool,
    factor: i64, destination: WarpDestination, arrival: Option<WarpArrivalId>) -> WarpSubmission {
    let failed = |admission| WarpSubmission { admission, completion: None };
    if s.structure_access_held(ship) {return failed(WarpCommit::Immobile);}
    s.break_skyhook_links(ship);
    if super::effects::active_cycle::mode_locked(s, ship) { return failed(WarpCommit::ModeBlocked); }
    if space::sovereignty::links::blocks(s, ship) { return failed(WarpCommit::EntosisBlocked); }
    if s.super_weapon_immobile_until(ship).is_some_and(|until| until > s.now_ms()) { return failed(WarpCommit::Immobile); }
    if s.projection_revision(ship) != revision { return failed(WarpCommit::RetryProjection); }
    if scrambled || s.interdicted(ship) { return failed(WarpCommit::Scrambled); }
    s.abort_safe_logoff(ship, space::safe_logoff::Reason::Warp);
    if s.recloning_protected(ship, infinity_core::time::filetime_now()) {
        let Some(ball) = s.ball(ship) else { return failed(WarpCommit::Unavailable) };
        let point = match destination {
            WarpDestination::Ordinary { point, .. } | WarpDestination::Exact(point) | WarpDestination::Site { point, .. } => point,
        };
        match ball.warp_intent(point) {
            space::WarpOutcome::Ignored => {
                // Unchanged steering consumes nothing and changes nothing.
                return failed(WarpCommit::Unavailable);
            }
            space::WarpOutcome::Approach | space::WarpOutcome::Align => {
                let operation = space::recloner::actions::PreparedArrivalOperation::Navigation(
                    space::recloner::actions::PreparedNavigation::Warp { factor, destination, arrival });
                let Some(action) = s.begin_arrival_action(ship, operation) else { return failed(WarpCommit::Unavailable) };
                let (tx, rx) = tokio::sync::oneshot::channel();
                action.set_reply(tx);
                if s.try_defer(space::recloner::actions::consume(action.clone())) {
                    return WarpSubmission { admission: WarpCommit::Queued, completion: Some(rx) };
                }
                s.rollback_arrival_action(&action);
                return failed(WarpCommit::Unavailable);
            }
        }
    }
    s.drop_jump_cloak(ship);
    failed(if s.queue_warp(ship, factor, destination, arrival) { WarpCommit::Queued } else { WarpCommit::Unavailable })
}

pub(crate) mod appearance;
mod ship_kill_counter;
pub(crate) mod balls;
pub(in crate::services) mod boarding;
mod configuration;
mod cleaning;
mod corpse;
mod stored;
mod eject;
mod eject_service;
pub(crate) mod observer;
pub(crate) mod ship;
pub(crate) mod safe_logoff;
mod self_destruct;
mod deployment;
pub(crate) mod space_items;
pub mod deployables;
mod undock_point;
pub(crate) mod beyonce;
pub(crate) mod transport;
mod navigation;
pub(crate) mod jump_drive;
pub(crate) mod bridges;
pub(crate) mod conduit;

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.service {
        "ship" => ship::dispatch(c, call).await,
        "eject" => eject_service::dispatch(c, call).await,
        "beyonce" => beyonce::dispatch(c, call).await,
        "shipKillCounter" => ship_kill_counter::dispatch(c, call).await,
        _ => None,
    }
}

#[cfg(all(test, feature = "tests-ships"))] mod tests;
#[cfg(all(test, feature = "tests-ships"))]
#[path = "tests/anchor_fixture.rs"]
mod anchor_fixture;
