//! Fleet ship portals consumed by cynoTravelSvc.py. Running module generations
//! and fleet seats authorize passage; resident dogma prices the passenger and
//! the boarding checkpoint commits provider fuel and passenger travel together.
//! Structure portals and multi-passenger Conduit travel are not implemented here.
use super::*;
use infinity_core::{consts::dogma::{jump_drive::*, ATTR_MASS}, time::filetime_now};
use infinity_dogma::Key;
use crate::services::{effects::bridge::{self, Binding}, fleets};
use infinity_storage::dao::{characters::jump_timers, items::loading::Item};

fn refusal() -> CallError { notify_error(messages::ship::JUMP_SOURCE_UNAVAILABLE) }

pub(super) async fn open(c: &mut Client, deployable: bool, args: [i64; 3]) -> CallResult {
    let character = c.session.int("charid").ok_or_else(refusal)?;
    let ship = c.session.int("shipid").ok_or_else(refusal)?;
    let system = c.session.int("solarsystemid").ok_or_else(refusal)?;
    let (target, destination) = jump_drive::Target::capture(character, deployable, args)?;
    let family = c.world.with(destination, { let target = target.clone(); move |s| target.resolve(s, character) }).await.flatten().ok_or_else(refusal)?.0;
    let module = c.world.with(system, move |s| s.resident_fit(ship, |fit, _| {
        fit.dogma.nodes().iter().filter_map(|(key, node)| match key {
            Key::Module(id) if node.online && PORTALS.iter().any(|&(ty, _, dest, _)| ty == node.type_id && dest == family) => Some(*id),
            _ => None,
        }).min()
    })).await.flatten().flatten().ok_or_else(refusal)?;
    bridge::activate(c, module, destination, target).await
}

#[derive(Clone)]
pub(crate) struct Cost {
    pub(crate) binding: Binding,
    pub(crate) fuel: (i32, i64),
    distance: f64,
    multiplier: f64,
}

impl Cost {
    pub(crate) fn capture(s: &mut space::System, binding: Binding, character: i64, ship: i64, distance: f64) -> Result<Self, CallError> {
        if ship == binding.ship || !bridge::running(s, &binding) { return Err(refusal()); }
        let passenger = s.pilot_ball(character).filter(|b| b.id == ship && !b.is_warping() && b.cloak == 0).ok_or_else(refusal)?;
        let provider = s.pilot_ball(binding.provider).filter(|b| b.id == binding.ship).ok_or_else(refusal)?;
        let gap = space::dist(passenger.position_at(s.now_ms()), provider.position_at(s.now_ms())) - f64::from(passenger.radius) - f64::from(provider.radius);
        if !gap.is_finite() || gap > BRIDGE_RANGE_M || jump_blocked(s, ship, false)
            || space::sovereignty::links::blocks(s, ship) || super::super::effects::active_cycle::mode_locked(s, ship)
            || s.super_weapon_jump_cloak_until(ship).is_some_and(|until| until > s.now_ms()) { return Err(refusal()); }
        let (selector, mass_factor, add, fuel_type, rate, portal_fatigue, range) = s.with_combat_fit(binding.ship, |fit, key, _| {
            let module = Key::Module(binding.module);
            let ty = fit.dogma.nodes().get(&module).ok_or_else(refusal)?.type_id;
            let fallback = PORTALS.iter().find(|&&(id, _, _, _)| id == ty).ok_or_else(refusal)?.3;
            let factor = fit.dogma.value(module, ATTR_PORTAL_MASS_FACTOR);
            Ok::<_, CallError>((fit.dogma.value(module, ATTR_PORTAL_PASSENGER_ATTRIBUTE), if factor.is_finite() && factor > 0.0 { factor } else { fallback },
                fit.dogma.value(module, ATTR_PORTAL_FUEL_ADD), fit.dogma.value(key, ATTR_JUMP_FUEL_TYPE),
                fit.dogma.value(key, ATTR_JUMP_FUEL_AMOUNT), fit.dogma.value(key, ATTR_PORTAL_FATIGUE_MULTIPLIER), fit.dogma.value(key, ATTR_JUMP_RANGE)))
        }).ok_or_else(refusal)??;
        if !range.is_finite() || range <= 0.0 || distance > range { return Err(notify_error(messages::ship::JUMP_RANGE)); }
        if !selector.is_finite() || selector.fract() != 0.0 || ![ATTR_PORTAL_ELIGIBLE, ATTR_COVERT_PORTAL_ELIGIBLE, ATTR_INDUSTRIAL_PORTAL_ELIGIBLE].contains(&(selector as i32)) { return Err(refusal()); }
        let (mass, fatigue, eligible) = s.with_combat_fit(ship, |fit, key, _| (fit.dogma.value(key, ATTR_MASS),
            fit.dogma.value(key, ATTR_JUMP_FATIGUE_MULTIPLIER), fit.dogma.value(key, selector as i32))).ok_or_else(refusal)?;
        let raw = distance * mass * mass_factor * rate + add;
        let multiplier = fatigue * portal_fatigue;
        if eligible <= 0.0 || !eligible.is_finite() || !mass.is_finite() || mass <= 0.0 || !rate.is_finite() || rate < 0.0
            || !add.is_finite() || add < 0.0 || !raw.is_finite() || raw < 0.0 || raw.ceil() >= i64::MAX as f64
            || !fuel_type.is_finite() || fuel_type <= 0.0 || fuel_type.fract() != 0.0 || fuel_type > f64::from(i32::MAX)
            || !fatigue.is_finite() || fatigue < 0.0 || !portal_fatigue.is_finite() || portal_fatigue < 0.0 || !multiplier.is_finite() { return Err(refusal()); }
        Ok(Self { binding, fuel: (fuel_type as i32, raw.ceil() as i64), distance, multiplier })
    }

    pub(crate) async fn spend(&self, tx: &(impl infinity_storage::Executor + ?Sized), outbox: &mut Outbox,
        sde: &infinity_sde::Sde, character: i64) -> Result<Vec<Item>, CallError> {
        let mut items = jump_drive::spend_fuel(tx, outbox, sde, self.binding.provider, self.binding.ship, self.fuel).await?;
        let old = jump_timers::get(tx, character).await.map_err(db_err)?.ok_or_else(refusal)?;
        jump_drive::write_timers(tx, outbox, character, old, filetime_now(), self.distance, self.multiplier).await?;
        items.retain(|item| item.quantity > 0 && !item.singleton);
        Ok(items)
    }
}

pub(super) async fn jump(c: &mut Client, args: [i64; 4]) -> CallResult {
    let [provider, provider_ship, field, dest] = args;
    let character = c.session.int("charid").ok_or_else(refusal)?;
    let ship = c.session.int("shipid").ok_or_else(refusal)?;
    let system = c.session.int("solarsystemid").ok_or_else(refusal)?;
    let binding = fleets::bridges::target(character, provider, provider_ship, field, dest).ok_or_else(refusal)?;
    let distance = jump_drive::distance(&c.sde, system, dest)?;
    if binding.system != system || !binding.passenger_session(c.session.sid) { return Err(refusal()); }
    let source = c.world.admission(system).map_err(db_err)?;
    let initial = binding.clone();
    c.world.with(system, move |s| {
        Cost::capture(s, initial, character, ship, distance)?;
        s.uncloak(ship);
        s.command(ship, move |ball, stamp, _| {
            ball.stop();
            vec![event(stamp, "Stop", vec![Value::Int(ship)]), special_fx(stamp, ship, None, Some(provider_ship), None,
                "effects.JumpDriveOut", false, 1, 0, Value::Int(SPECIAL_FX_UNSPECIFIED_DURATION), 0, None, 0, Value::tuple([Value::Int(dest)]))]
        });
        s.invalidate_missile_target(ship);
        Ok::<_, CallError>(())
    }).await.ok_or_else(refusal)??;
    if !c.wait_pumping(system, JUMP_DELAY_MS).await.map_err(CallError::Internal)? { return Err(refusal()); }
    let destination = c.world.admission(dest).map_err(db_err)?;
    let held = space::system::boarding::quiesce_ship_loaded(&c.world, system, &[ship, provider_ship]).await
        .map_err(|held| held.into_call_error(refusal()))?;
    let market = infinity_economy::market::lock().await;
    c.world.system_locked(dest, &market).await.map_err(db_err)?;
    if c.world.request_entry(dest, character).await.is_err() { return Err(refusal()); }
    let security = super::super::crimewatch::security_status(&c.db, character).await?;
    let position = c.world.with(dest, { let target = binding.target.clone(); move |s| target.arrival(s, character) }).await.flatten().ok_or_else(refusal)?;
    let ball = c.world.with(system, move |s| s.sampled_ball(ship)).await.flatten().ok_or_else(refusal)?;
    let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: ship, type_id: ball.type_id, owner_id: ball.owner_id,
        corporation_id: ball.corp_id, alliance_id: ball.alliance_id, pos: position };
    let mut prepared = balls::piloted(&c.db, c.sde.clone(), &row, character, security).await?;
    let ships = c.world.lock_ships(&[ship, provider_ship]).await;
    let mut gates = vec![c.world.lock_condition_snapshot(system.min(dest)).await.map_err(db_err)?];
    if system != dest { gates.push(c.world.lock_condition_snapshot(system.max(dest)).await.map_err(db_err)?); }
    source.check().map_err(db_err)?;
    destination.check().map_err(db_err)?;
    let (transition, cost) = c.world.with(system, move |s| {
        let cost = Cost::capture(s, binding, character, ship, distance)?;
        let mut transition = s.begin_condition_transitions(&[ship, provider_ship]).ok_or_else(refusal)?;
        transition.held_loaded = Some(held);
        transition.ship_hold = Some(space::system::boarding::TransitionShipHold::Many(ships));
        Ok::<_, CallError>((transition, cost))
    }).await.ok_or_else(refusal)??;
    let ancestry = ancestry(&c.sde, dest)?;
    let until = filetime_now() + JUMP_CLOAK_SECONDS * FILETIME_SECOND;
    prepared.ball.cloak = CLOAK_RESTORE;
    prepared.ball.cloak_until = until;
    c.world.checkpoint_bridge(c.db.clone(), character, ship, system, dest, position, ancestry, prepared, until,
        transition, market, gates, (source, Some(destination)), cost).await?;
    finish_jump(c, character, ship, dest, ancestry, until);
    c.world.post(dest, move |s| s.publish_destiny(ship, |stamp| vec![special_fx(stamp, ship, None, None, None,
        "effects.JumpDriveIn", false, 1, 0, Value::Int(SPECIAL_FX_UNSPECIFIED_DURATION), 0, None, 0, Value::None)]));
    Ok(Value::None)
}

#[cfg(all(test, feature = "tests-ships"))] mod tests;
