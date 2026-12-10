//! Direct fleet-cyno travel for cynoTravelSvc.py's two distinct command tuples.
//! Live fleet discovery is checked against the actor's Running cycle/deployment.
//! Resident dogma prices the hull; the existing checkpoint transaction owns fuel,
//! character deadlines and physical transfer. Target capture, arrival geometry
//! and timer formulas are shared with ship portals; Conduit is not supported.
use super::*;
use infinity_core::{consts::{dogma::{jump_drive::*, ATTR_CAPACITOR_CAPACITY, ATTR_RECHARGE_RATE}, FILETIME_SECOND}, time::{filetime_now, filetime_ticks_from_seconds}};
use infinity_storage::dao::{characters::jump_timers::{self, Timers}, items::loading::{Item, ItemQuery}};
use infinity_service::call::notify_error;
use std::sync::{Arc, atomic::AtomicBool};

/// IAU light year in metres, used by the static map coordinates.
const LIGHT_YEAR: f64 = 9_460_730_472_580_800.0;
/// SDE mobile ordinary/covert root to the corresponding cynosural field family.
const MOBILE_FAMILIES: [(i32, i32); 2] = [(57319, 21094), (59630, 28650)];
/// Cynosural arrival gameplay rule: sources with no positive configured
/// cynosuralFieldSpawnRadius scatter arrivals within a five-kilometre volume.
const DEFAULT_SPAWN_RADIUS_M: f64 = 5_000.0;
/// Direct-jump whole-unit billing normalizes the final dogma product to six
/// decimal places before flooring; this is half of its last decimal place.
const FUEL_NORMALIZATION_HALF_STEP: f64 = 0.000_000_5;
/// Jump fatigue formula limits, in seconds (jump timer gameplay rules).
const FATIGUE_MIN: f64 = 600.0;
const FATIGUE_MAX: f64 = 18_000.0;
const ACTIVATION_MIN: f64 = 60.0;
const ACTIVATION_MAX: f64 = 1_800.0;
const FATIGUE_ACTIVATION_DIVISOR: f64 = 10.0;

#[derive(Clone)]
pub(crate) enum Target {
    Module { owner: i64, field: i64, module: i64, generation: Arc<AtomicBool> },
    Deployable { item: i64, deployment: i64 },
}
impl Target {
    pub(crate) fn capture(character: i64, deployable: bool, args: [i64; 3]) -> Result<(Self, i64), CallError> {
        if deployable {
            let [item, dest, beacon] = args;
            if item != beacon { return Err(notify_error(messages::ship::JUMP_SOURCE_UNAVAILABLE)); }
            let deployment = super::super::fleets::deployable_beacons::target(character, item, dest)
                .ok_or_else(|| notify_error(messages::ship::JUMP_SOURCE_UNAVAILABLE))?;
            Ok((Self::Deployable { item, deployment }, dest))
        } else {
            let [owner, field, dest] = args;
            let (module, generation) = super::super::fleets::module_beacons::target(character, owner, dest, field)
                .ok_or_else(|| notify_error(messages::ship::JUMP_SOURCE_UNAVAILABLE))?;
            Ok((Self::Module { owner, field, module, generation }, dest))
        }
    }
    pub(crate) fn field(&self) -> i64 { match self { Self::Module { field, .. } => *field, Self::Deployable { item, .. } => *item } }
    pub(crate) fn resolve(&self, s: &space::System, character: i64) -> Option<(i32, V3)> {
        match self {
            Self::Module { owner, field, module, generation } => {
                let (current, token) = super::super::fleets::module_beacons::target(character, *owner, s.system_id(), *field)?;
                if current != *module || !Arc::ptr_eq(&token, generation) { return None; }
            }
            Self::Deployable { item, deployment } => {
                if super::super::fleets::deployable_beacons::target(character, *item, s.system_id()) != Some(*deployment) { return None; }
            }
        }
        self.position(s)
    }

    /// Inspect the captured source in its actor without repeating fleet discovery.
    pub(crate) fn position(&self, s: &space::System) -> Option<(i32, V3)> {
        match self {
            Self::Module { owner, field, module, generation } => {
                if !super::super::effects::active_cycle::cyno_target(s, *module, *owner, *field, generation) { return None; }
                let ball = s.sampled_ball(*field)?;
                Some((ball.type_id, ball.pos))
            }
            Self::Deployable { item, deployment } => {
                let (root, pos) = s.jump_beacon(*item, *deployment)?;
                Some((MOBILE_FAMILIES.iter().find(|(id, _)| *id == root)?.1, pos))
            }
        }
    }

    /// Resolve the admitted source before drawing one uniform-in-volume endpoint.
    /// Only the handler calls this, outside the transaction and its retries.
    pub(crate) fn arrival(&self, s: &space::System, character: i64) -> Option<V3> {
        let (_, center) = self.resolve(s, character)?;
        let ball = s.ball(self.field())?;
        let configured = match self {
            Self::Module { .. } => ball.slim.iter().find(|(key, _)| *key == "cynosuralFieldSpawnRadius")
                .and_then(|(_, value)| value.as_float()),
            // resolve already requires a live deployment and an explicit
            // ordinary/covert mobile family; no other cyno component qualifies.
            Self::Deployable { .. } => s.sde()?.types.attribute(ball.type_id, ATTR_SPAWN_RADIUS),
        };
        let radius = configured.filter(|value| value.is_finite() && *value > 0.0).unwrap_or(DEFAULT_SPAWN_RADIUS_M);
        Some(space::add(center, space::scale(crate::services::rand_dir(), radius * crate::services::rand01().cbrt())))
    }
}

/// Immutable admission data carried by the existing travel settlement.
#[derive(Clone)]
pub(crate) struct Cost {
    pub target: Target,
    pub sender: space::NotifyTx,
    pub fuel: (i32, i64),
    pub capacity: f64,
    pub tau: f64,
    pub capacitor: f64,
    distance: f64,
    fatigue_multiplier: f64,
}

fn timer_args(timers: Timers) -> Vec<Value> {
    let deadline = |value| if value > 0 { Value::Int(value) } else { Value::None };
    vec![deadline(timers.activation), deadline(timers.fatigue), deadline(timers.updated)]
}

pub(crate) fn timer_values(timers: Timers) -> Value { Value::tuple(timer_args(timers)) }

impl Cost {
    pub(super) fn refresh(self, s: &mut space::System, ship: i64, character: i64, family: i32) -> Result<Self, CallError> {
        price(s, ship, character, family, self.distance, self.target, self.sender)
    }
    /// Called after the captured actor quantities have been checkpointed, in the
    /// same transaction that moves the hull. The destination receives this view.
    pub(crate) async fn spend(&self, tx: &(impl infinity_storage::Executor + ?Sized), outbox: &mut Outbox,
        sde: &infinity_sde::Sde, character: i64, ship: i64) -> Result<Vec<Item>, CallError> {
        let now = filetime_now();
        let old = jump_timers::get(tx, character).await.map_err(db_err)?.ok_or_else(|| notify_error(messages::ship::JUMP_COOLDOWN))?;
        if old.activation > now { return Err(notify_error(messages::ship::JUMP_COOLDOWN)); }
        let items = spend_fuel(tx, outbox, sde, character, ship, self.fuel).await?;
        write_timers(tx, outbox, character, old, now, self.distance, self.fatigue_multiplier).await?;
        Ok(items)
    }
}

/// Spend only after all participating hull checkpoints, retaining the payer's
/// own post-payment view rather than installing it on another traveler.
pub(super) async fn spend_fuel(tx: &(impl infinity_storage::Executor + ?Sized), outbox: &mut Outbox,
    sde: &infinity_sde::Sde, character: i64, ship: i64, fuel: (i32, i64)) -> Result<Vec<Item>, CallError> {
    let mut items = infinity_service::items::load_items(tx, sde,
        ItemQuery::LocationFlags(ship, &infinity_service::inventory::CYCLE_CARGO_FLAGS)).await.map_err(db_err)?;
    let ids: Vec<_> = items.iter().map(|item| item.item_id).collect();
    let reserved = infinity_storage::dao::items::reservations::reserved(tx, &ids).await.map_err(db_err)?;
    let requirements = if fuel.1 == 0 { &[][..] } else { std::slice::from_ref(&fuel) };
    let changes = super::super::inventory::fuel::plan(requirements, &items, &reserved, sde, character,
        super::super::inventory::fuel::HoldOrder::ClientDefault).map_err(|_| space::combat::cargo::refusal())?;
    super::super::inventory::fuel::spend(tx, sde, outbox, &items, &changes, space::combat::cargo::refusal).await?;
    for item in &mut items {
        if let Some(change) = changes.get(&item.item_id) { item.quantity = change.quantity.unwrap_or(0); }
    }
    items.retain(|item| item.quantity > 0);
    Ok(items)
}

fn price(s: &mut space::System, ship: i64, character: i64, family: i32, distance: f64, target: Target, sender: space::NotifyTx) -> Result<Cost, CallError> {
    let ball = s.pilot_ball(character).filter(|ball| ball.id == ship && !ball.is_warping() && ball.cloak == 0)
        .ok_or_else(|| notify_error(messages::ship::JUMP_DRIVE_UNAVAILABLE))?;
    if ball.type_id == infinity_core::consts::TYPE_CAPSULE { return Err(notify_error(messages::ship::JUMP_DRIVE_UNAVAILABLE)); }
    s.with_combat_fit(ship, move |fit, key, _| {
        let value = |attribute| fit.dogma.value(key, attribute);
        let range = value(ATTR_JUMP_RANGE);
        let list = value(ATTR_JUMP_TARGET_BEACON_LIST);
        let sde = &fit.dogma.sde;
        let ty = sde.types.get(family).ok_or_else(|| notify_error(messages::ship::JUMP_SOURCE_UNAVAILABLE))?;
        if !list.is_finite() || list <= 0.0 || list >= i64::MAX as f64 || list.fract() != 0.0
            || !sde.typelists.contains(list as i64, family, ty.group_id, ty.category_id) {
            return Err(notify_error(messages::ship::JUMP_DRIVE_UNAVAILABLE));
        }
        if !range.is_finite() || range <= 0.0 { return Err(notify_error(messages::ship::JUMP_DRIVE_UNAVAILABLE)); }
        if distance <= 0.0 || distance > range { return Err(notify_error(messages::ship::JUMP_RANGE)); }
        let rate = value(ATTR_JUMP_FUEL_AMOUNT);
        let capacity = value(ATTR_CAPACITOR_CAPACITY);
        let tau = value(ATTR_RECHARGE_RATE);
        let fraction = value(ATTR_JUMP_CAPACITOR_NEED);
        let fatigue_multiplier = value(ATTR_JUMP_FATIGUE_MULTIPLIER);
        if !rate.is_finite() || rate <= 0.0 || !capacity.is_finite() || capacity <= 0.0
            || !tau.is_finite() || tau <= 0.0 || !fraction.is_finite() || fraction <= 0.0 || fraction > 1.0
            || !fatigue_multiplier.is_finite() || fatigue_multiplier < 0.0 { return Err(notify_error(messages::ship::JUMP_DRIVE_UNAVAILABLE)); }
        let fuel_type = value(ATTR_JUMP_FUEL_TYPE);
        let raw = distance * rate;
        if !fuel_type.is_finite() || fuel_type <= 0.0 || fuel_type.fract() != 0.0 || fuel_type > f64::from(i32::MAX)
            || !raw.is_finite() || raw >= i64::MAX as f64 { return Err(notify_error(messages::ship::JUMP_DRIVE_UNAVAILABLE)); }
        // Only the upper integer boundary can change floor(normalize6(raw)).
        // Comparing its distance avoids allocation and scaling large quantities.
        let upper = raw.ceil();
        let units = if upper - raw <= FUEL_NORMALIZATION_HALF_STEP { upper } else { raw.floor() };
        let fuel = (fuel_type as i32, units as i64);
        Ok(Cost { target, sender, fuel, capacity, tau, capacitor: fraction * capacity, distance, fatigue_multiplier })
    }).ok_or_else(|| notify_error(messages::ship::JUMP_DRIVE_UNAVAILABLE))?
}

pub(crate) fn distance(sde: &infinity_sde::Sde, source: i64, dest: i64) -> Result<f64, CallError> {
    let coordinates = |id| -> Result<V3, CallError> {
        let row = sde.map.system(id).ok_or_else(|| notify_error(messages::ship::JUMP_RANGE))?;
        Ok([required(row.x, "system x")?, required(row.y, "system y")?, required(row.z, "system z")?])
    };
    let distance = space::dist(coordinates(source)?, coordinates(dest)?) / LIGHT_YEAR;
    if !distance.is_finite() || distance <= 0.0 { return Err(notify_error(messages::ship::JUMP_RANGE)); }
    Ok(distance)
}

pub(crate) async fn write_timers(tx: &(impl infinity_storage::Executor + ?Sized), outbox: &mut Outbox,
    character: i64, old: Timers, now: i64, distance: f64, multiplier: f64) -> Result<(), CallError> {
    if old.activation > now { return Err(notify_error(messages::ship::JUMP_COOLDOWN)); }
    let remaining = (old.fatigue - now).max(0) as f64 / FILETIME_SECOND as f64;
    let factor = 1.0 + distance * multiplier;
    let fatigue = (remaining * factor).max(FATIGUE_MIN * factor).min(FATIGUE_MAX);
    let activation = ACTIVATION_MIN.max(ACTIVATION_MIN * factor).max(remaining / FATIGUE_ACTIVATION_DIVISOR).min(ACTIVATION_MAX);
    let timers = Timers { activation: now + filetime_ticks_from_seconds(activation.ceil() as i64),
        fatigue: now + filetime_ticks_from_seconds(fatigue.ceil() as i64), updated: now };
    if !jump_timers::set(tx, character, timers).await.map_err(db_err)? { return Err(notify_error(messages::ship::JUMP_COOLDOWN)); }
    outbox.notify_pilot(character, "OnJumpTimersUpdated", timer_args(timers));
    Ok(())
}

pub(super) async fn jump(c: &mut Client, deployable: bool, args: [i64; 3]) -> CallResult {
    let identity = Identity::from_session(&c.session);
    let character = identity.char_id;
    let ship = identity.ship_id.ok_or_else(|| notify_error(messages::MUST_BE_IN_SPACE))?;
    let system = identity.system_id.ok_or_else(|| notify_error(messages::MUST_BE_IN_SPACE))?;
    let (target, dest) = Target::capture(character, deployable, args)?;
    let distance = distance(&c.sde, system, dest)?;
    let (family, _) = c.world.with(dest, { let target = target.clone(); move |s| target.position(s) }).await.flatten()
        .ok_or_else(|| notify_error(messages::ship::JUMP_SOURCE_UNAVAILABLE))?;
    let sender = c.notify_tx.clone();
    let cost = c.world.with(system, move |s| price(s, ship, character, family, distance, target, sender)).await
        .ok_or_else(|| notify_error(messages::MUST_BE_IN_SPACE))??;
    let old = jump_timers::get(&c.db, character).await.map_err(db_err)?.ok_or_else(|| notify_error(messages::ship::JUMP_COOLDOWN))?;
    if old.activation > filetime_now() { return Err(notify_error(messages::ship::JUMP_COOLDOWN)); }
    let through = cost.target.field();
    c.world.with(system, move |s| {
        if space::sovereignty::links::blocks(s, ship) || super::super::effects::active_cycle::mode_locked(s, ship)
            || jump_blocked(s, ship, false) || s.super_weapon_jump_cloak_until(ship).is_some_and(|until| until > s.now_ms()) {
            return Err(notify_error(messages::ship::JUMP_DRIVE_UNAVAILABLE));
        }
        s.uncloak(ship);
        s.command(ship, move |ball, stamp, _| {
            ball.stop();
            vec![event(stamp, "Stop", vec![Value::Int(ship)]), special_fx(stamp, ship, None, Some(through), Some(i64::from(family)),
                "effects.JumpDriveOut", false, 1, 0, Value::Int(SPECIAL_FX_UNSPECIFIED_DURATION), 0, None, 0, Value::tuple([Value::Int(dest)]))]
        });
        s.invalidate_missile_target(ship);
        Ok(())
    }).await.ok_or_else(|| notify_error(messages::MUST_BE_IN_SPACE))??;
    if !c.wait_pumping(system, JUMP_DELAY_MS).await.map_err(CallError::Internal)? { return Err(notify_error(messages::MUST_BE_IN_SPACE)); }
    let position = c.world.with(dest, { let target = cost.target.clone(); move |s| target.arrival(s, character) }).await.flatten()
        .ok_or_else(|| notify_error(messages::ship::JUMP_SOURCE_UNAVAILABLE))?;
    let ancestry = ancestry(&c.sde, dest)?;
    let source = c.world.admission(system).map_err(db_err)?;
    let destination = c.world.admission(dest).map_err(db_err)?;
    let held = space::system::boarding::quiesce_ship_loaded(&c.world, system, &[ship]).await
        .map_err(|refusal| refusal.into_call_error(notify_error(messages::fitting::CHARGES_SETTLING)))?;
    let market = infinity_economy::market::lock().await;
    let until = transfer_ship(c, system, dest, ship, character, position, ancestry, true, market, held, source, Some(destination), Some(cost), None, None).await?
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("jump cloak missing")))?;
    finish_jump(c, character, ship, dest, ancestry, until);
    c.world.post(dest, move |s| s.publish_destiny(ship, |stamp| vec![special_fx(stamp, ship, None, None, None,
        "effects.JumpDriveIn", false, 1, 0, Value::Int(SPECIAL_FX_UNSPECIFIED_DURATION), 0, None, 0, Value::None)]));
    Ok(Value::None)
}
