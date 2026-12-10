//! Ship health and memory-only capacitor state; routing lives in the parent module.
//! The client reads capacitor charge through clientDogmaLocation; player attributes come
//! from the actor's resident fit through the shared gate and NPC attributes from the SDE.
//! Capacitor state is not persisted; ordinary warp debits and GM refills use the same
//! in-memory authority.
//! Guarded capacitor mutations validate source and range in the system actor; remote
//! injections also respect active Entosis assistance restrictions on capital hulls.
//! NPC death is journaled before native removal; bounty and wreck processing follow separately.
//! NPC bounty joins the pilot's per-character batch pool; wallet, tax, journal
//! and security settle at the batch deadline. Transient wreck and loot live in
//! `wreck` and the actor's `npc_wrecks` state; they are never persisted.
//! NPC repairs use actor-owned condition and are not persisted. Persistent ships and
//! drones publish live condition from their actor and checkpoint it in batches.
//! Positive pilot damage with a supplied source ball emits after actor health update or actual removal.
use infinity_core::time::{filetime_now};
use super::*;
use crate::npc_security::FrozenMultiplier;
pub(crate) mod death;
pub(crate) use death::settle_npc_loss;
pub(crate) mod wreck;
pub(crate) mod jump_drive;

// ---------------------------------------------------------------- capacitor and hit points

/// Capacitor or shield after `dt` seconds of passive recharge from `level` (the game's
/// curve: recharge peaks at 25%, ~98% after one recharge time `tau_ms`).
pub(crate) fn recharge(level: f64, max: f64, tau_ms: f64, dt: f64) -> f64 {
    if max <= 0.0 {
        return 0.0;
    }
    let dt = dt.max(0.0);
    if dt == 0.0 { return level.clamp(0.0, max); }
    let tau = (tau_ms / 1000.0).max(0.001);
    let c = 1.0 + ((level / max).clamp(0.0, 1.0).sqrt() - 1.0) * (-5.0 * dt / tau).exp();
    (max * c * c).clamp(0.0, max)
}
pub(super) fn restored_condition(stats: &ShipStats, values: [Option<f64>; 3], at: i64, now: i64) -> ([f64; 3], [f64; 3]) {
    let shield = values[0].unwrap_or(stats.max[0]).clamp(0.0, stats.max[0].max(0.0));
    let shield = if at > 0 { recharge(shield, stats.max[0], stats.shield_tau_ms, now.saturating_sub(at).max(0) as f64 / FILETIME_SECOND as f64) } else { shield };
    let levels = [shield, stats.max[1] - values[1].unwrap_or(0.0), stats.max[2] - values[2].unwrap_or(0.0)];
    let health = [0, 1, 2].map(|i| if stats.max[i] > 0.0 {
        (levels[i] / stats.max[i]).clamp(0.0, 1.0)
    } else { 0.0 });
    (levels, health)
}


/// Use `amount` of the ship's capacitor; false (and nothing used) when there isn't enough.
/// `capacity` and `tau` are the typed values the capture or gate already supplied.
pub(in crate::services) fn drain_capacitor(cx: &Ctx, capacity: f64, tau: f64, amount: f64) -> bool {
    if !amount.is_finite() || amount <= 0.0 {
        return true;
    }
    let now = filetime_now();
    let current = {
        let mut st = state();
        let result = mutate(&mut st.capacitor, cx.ship_id, capacity, tau, now, Operation::RefuseDrain(amount));
        if result.amount < amount {
            return false;
        }
        result.before
    };
    let change = attribute_change(cx.char_id, Value::Int(cx.ship_id), ATTR_CHARGE, Value::Float(current - amount), Value::Float(current));
    cx.notify("OnModuleAttributeChanges", vec![Value::list([change])]);
    true
}

/// Current capacitor capacity and recharged level.
pub(crate) struct CapacitorSnapshot {
    pub capacity: f64,
    pub level: f64,
}

enum Operation {
    Snapshot,
    Inject(f64),
    Drain(f64),
    RefuseDrain(f64),
    Fill,
}

struct Mutation {
    before: f64,
    after: f64,
    amount: f64,
}

fn mutate(entries: &mut HashMap<i64, (f64, i64)>, ship: i64, capacity: f64, tau: f64, now: i64, op: Operation) -> Mutation {
    let capacity = if capacity.is_finite() { capacity.max(0.0) } else { 0.0 };
    let (level, at) = entries.get(&ship).copied().unwrap_or((capacity, now));
    let dt = now.saturating_sub(at).max(0) as f64 / FILETIME_SECOND as f64;
    let before = recharge(level, capacity, tau, dt);
    let positive = |amount: f64| if amount.is_finite() { amount.max(0.0) } else { 0.0 };
    let (after, amount) = match op {
        Operation::Snapshot => (before, 0.0),
        Operation::Inject(amount) => {
            let accepted = positive(amount).min(capacity - before);
            (before + accepted, accepted)
        }
        Operation::Drain(amount) => {
            let drained = positive(amount).min(before);
            (before - drained, drained)
        }
        Operation::RefuseDrain(amount) => {
            let amount = positive(amount);
            if amount > before {
                return Mutation { before, after: before, amount: 0.0 };
            }
            (before - amount, amount)
        }
        Operation::Fill => (capacity, capacity - before),
    };
    entries.insert(ship, (after, now));
    Mutation { before, after, amount }
}
/// Fill a ship's capacitor after applying all recharge elapsed since its anchor.
pub(crate) fn fill_capacitor(ship: i64, capacity: f64, tau: f64, at: i64) -> (f64, f64) {
    let mut st = state();
    let result = mutate(&mut st.capacitor, ship, capacity, tau, at, Operation::Fill);
    (result.before, result.after)
}
/// Result of an atomic recharge and partial capacitor debit for warp.
pub(crate) struct WarpCapacitorDrain {
    pub(crate) before: f64,
    pub(crate) after: f64,
    pub(crate) drained: f64,
}

/// Debit a validated positive warp cost using the shared capacitor authority.
pub(crate) fn drain_warp_capacitor(
    ship: i64, capacity: f64, tau: f64, full_cost: f64, at: i64,
) -> WarpCapacitorDrain {
    let mut st = state();
    let result = mutate(&mut st.capacitor, ship, capacity, tau, at, Operation::Drain(full_cost));
    WarpCapacitorDrain { before: result.before, after: result.after, drained: result.amount }
}


/// Rebase the live capacitor using its old recharge curve before changing its capacity.
pub(crate) fn rebase_capacitor(ship: i64, old_capacity: f64, old_tau: f64, new_capacity: f64, _new_tau: f64) -> (f64, f64) {
    let mut st = state();
    rebase_capacitor_at(&mut st.capacitor, ship, old_capacity, old_tau, new_capacity, filetime_now())
}

fn rebase_capacitor_at(entries: &mut HashMap<i64, (f64, i64)>, ship: i64, old_capacity: f64, old_tau: f64, new_capacity: f64, now: i64) -> (f64, f64) {
    let before = mutate(entries, ship, old_capacity, old_tau, now, Operation::Snapshot).before;
    let capacity = if new_capacity.is_finite() { new_capacity.max(0.0) } else { 0.0 };
    let after = before.min(capacity);
    entries.insert(ship, (after, now));
    (before, after)
}
/// Read an NPC's recharged fraction synchronously from the shared combat state.
pub(crate) fn npc_capacitor_fraction(sde: &infinity_sde::Sde, ball: &Ball) -> Option<f64> {
    let capacity = attr(sde, ball.type_id, ATTR_CAPACITOR_CAPACITY, 0.0);
    if !capacity.is_finite() || capacity <= 0.0 { return None; }
    let tau = attr(sde, ball.type_id, ATTR_RECHARGE_RATE, 0.0);
    let now = filetime_now();
    let (level, at) = state().capacitor.get(&ball.id).copied().unwrap_or((capacity, now));
    let dt = now.saturating_sub(at).max(0) as f64 / FILETIME_SECOND as f64;
    Some(recharge(level, capacity, tau, dt) / capacity)
}

#[derive(Clone)]
pub(crate) enum NpcCapacitorGuard {
    Assistance { source: i64, hostile: i64, target: i64, generation: u64, optimal: f64, falloff: f64 },
    DroneAssistance { source: i64, target: i64, generation: u64, optimal: f64, falloff: f64, owner: i64 },
    Attack { source: i64, target: i64, source_guard: Option<crate::services::effects::space_source::SourceGuard>, player: Option<(i64, i64, std::sync::Arc<std::sync::atomic::AtomicBool>)>, optimal: f64, falloff: f64, effect_id: i64 },
    /// One superweapon's warmup neutralization: only the firing activation's
    /// generation and source identity are required, never a target lock.
    SuperWeapon { source: i64, character: i64, module: i64, generation: std::sync::Arc<std::sync::atomic::AtomicBool> },
}

impl NpcCapacitorGuard {
    fn source(&self) -> i64 {
        match self {
            Self::Assistance { source, .. } | Self::DroneAssistance { source, .. } | Self::Attack { source, .. }
            | Self::SuperWeapon { source, .. } => *source,
        }
    }

    pub(crate) fn valid(&self, s: &crate::space::System) -> bool {
        match self.clone() {
            Self::Attack { source, target, source_guard, player, optimal, falloff, .. } => {
                if source_guard.is_some_and(|guard| !guard.valid(s)) { return false; }
                if let Some((character, module, generation)) = player {
                    if generation.load(std::sync::atomic::Ordering::Relaxed)
                        || !s.pilot_ball(character).is_some_and(|ball| ball.id == source)
                        || !crate::services::combat::targeting_charges::targets_of(character).contains(&target)
                        || !state().active.get(&module).is_some_and(|active| std::sync::Arc::ptr_eq(&active.stop, &generation)) { return false; }
                }
                s.sampled_ball(source).zip(s.sampled_ball(target)).is_some_and(|(a, b)| {
                    let distance = (crate::space::dist(a.pos, b.pos) - f64::from(a.radius) - f64::from(b.radius)).max(0.0);
                    a.mode != crate::space::MODE_WARP && b.mode != crate::space::MODE_WARP
                        && crate::services::effects::npc_capacitor::in_range(distance, optimal, falloff)
                })
            }
            Self::DroneAssistance { source, target, generation, optimal, falloff, owner } => {
                let guard = crate::services::effects::space_source::SourceGuard::Drone { source, target, generation };
                source != target && guard.valid(s) && s.drone(source).is_some_and(|drone| drone.owner() == owner)
                    && s.sampled_ball(source).zip(s.sampled_ball(target)).is_some_and(|(me, other)| {
                        let player = other.char_id.is_some_and(|pilot| s.pilot_ball(pilot).is_some_and(|ball| ball.id == target))
                            && s.sde().and_then(|sde| sde.types.get(other.type_id))
                                .is_some_and(|ty| ty.category_id == Some(infinity_core::consts::CATEGORY_SHIP));
                        let eligible = player || s.is_npc(target) || s.drone(target).is_some();
                        let distance = (crate::space::dist(me.pos, other.pos) - f64::from(me.radius) - f64::from(other.radius)).max(0.0);
                        eligible && me.mode != crate::space::MODE_WARP && other.mode != crate::space::MODE_WARP && other.cloak == 0
                            && crate::services::effects::npc_capacitor::in_range(distance, optimal, falloff)
                    })
            }
            Self::Assistance { source, hostile, target, generation, optimal, falloff } =>
                s.npc_projection_valid(source, hostile, generation) && s.npc_assist_eligible(source, target)
                && s.sampled_ball(source).zip(s.sampled_ball(target)).is_some_and(|(me, other)| {
                    let distance = (crate::space::dist(me.pos, other.pos) - f64::from(me.radius) - f64::from(other.radius)).max(0.0);
                    crate::services::effects::npc_capacitor::in_range(distance, optimal, falloff)
                }),
            Self::SuperWeapon { source, character, module, generation } =>
                !generation.load(std::sync::atomic::Ordering::Relaxed)
                && s.pilot_ball(character).is_some_and(|ball| ball.id == source && ball.mode != crate::space::MODE_WARP)
                && state().active.get(&module).is_some_and(|active| std::sync::Arc::ptr_eq(&active.stop, &generation)),
        }
    }
}


/// One capacitor operation executed inside the system actor's own turn: the
/// gate prepares current defense with the same body membership; a miss refuses.
fn capacitor_operation_in_actor(s: &mut crate::space::System, sde: &infinity_sde::Sde, ship: i64, op: Operation, resistance_attribute: Option<i32>, guard: Option<NpcCapacitorGuard>) -> Result<Option<(CapacitorSnapshot, f64, Option<i64>)>, crate::space::combat_facts::Refusal> {
    if matches!(op, Operation::Drain(_))
        && guard.as_ref().is_some_and(|guard| matches!(guard,
            NpcCapacitorGuard::Attack { source, .. } | NpcCapacitorGuard::SuperWeapon { source, .. } if *source != ship))
        && s.recloning_protected(ship, infinity_core::time::filetime_now()) { return Ok(None); }
    let Some(ball) = s.ball(ship) else { return Ok(None) };
    let (type_id, pilot) = (ball.type_id, ball.char_id);
    let drone = s.drone(ship);
    // Player-piloted ships, owned drones and persistent unpiloted hulls with a
    // resident record read through the fit gate; a gate miss refuses instead of
    // falling back. NPCs and unowned drones keep the original SDE type values.
    let resident = pilot.is_some()
        || drone.as_ref().is_some_and(|drone| drone.owner() != infinity_core::consts::OWNER_UNOWNED)
        || (drone.is_none() && s.persistent_generation(ship).is_some())
        || matches!(&guard, Some(NpcCapacitorGuard::Attack {
            source_guard: Some(crate::services::effects::space_source::SourceGuard::Fighter(_)), ..
        }));
    let (capacity, tau) = if resident {
        match s.with_combat_fit(ship, |fit, key, _| {
            (fit.dogma.value(key, ATTR_CAPACITOR_CAPACITY), fit.dogma.value(key, ATTR_RECHARGE_RATE))
        }) {
            Some(values) => values,
            None => return Ok(None),
        }
    } else {
        (attr(sde, type_id, ATTR_CAPACITOR_CAPACITY, 0.0), attr(sde, type_id, ATTR_RECHARGE_RATE, 0.0))
    };
    let capacity = if capacity.is_finite() { capacity.max(0.0) } else { 0.0 };
    // The gate may have expired inputs or rebased outputs; re-read the ball
    // identity and guards inside the same actor turn before mutating.
    let Some(ball) = s.ball(ship) else { return Ok(None) };
    if (ball.type_id, ball.char_id) != (type_id, pilot)
        || guard.as_ref().is_some_and(|guard| !guard.valid(s))
        || matches!(op, Operation::Inject(_)) && guard.as_ref().is_some_and(|guard|
            guard.source() != ship && crate::space::combat::assistance_blocked(s, ship))
    {
        return Ok(None);
    }
    let op = match resistance_attribute {
        Some(attribute) => {
            let factor = s.with_combat_fit(ship, |fit, key, _| fit.dogma.value(key, attribute)).unwrap_or(1.0);
            match op { Operation::Inject(amount) => Operation::Inject(amount * factor), Operation::Drain(amount) => Operation::Drain(amount * factor), other => other }
        }
        None => op,
    };
    let plan = match &guard {
        Some(NpcCapacitorGuard::Attack { source, target, effect_id, .. }) if ship == *target => {
            match s.combat_owner(*source).filter(|helper| *helper > 0) {
                Some(helper) => crate::services::crimewatch::assistance::prepare_effect_in_actor(s, helper, *source, *target, *effect_id, infinity_core::time::filetime_now())?,
                None => None,
            }
        }
        Some(NpcCapacitorGuard::DroneAssistance { target, owner, .. }) if ship == *target =>
            crate::services::crimewatch::assistance::prepare_assistance_in_actor(s, *owner, *target, infinity_core::time::filetime_now())?,
        _ => None,
    };
    let fighter_start = if let Some(NpcCapacitorGuard::Attack {
        source_guard: Some(crate::services::effects::space_source::SourceGuard::Fighter(fence)), ..
    }) = &guard {
        let Some(order) = s.fighter_order(*fence) else { return Ok(None) };
        let Some(duration) = crate::services::fighters::abilities::duration(s, &order) else { return Ok(None) };
        let Some(start) = s.prepare_fighter_effect(*fence, duration) else { return Ok(None) };
        Some(start)
    } else { None };
    let result = {
        let mut st = state();
        mutate(&mut st.capacitor, ship, capacity, tau, filetime_now(), op)
    };
    if let Some(start) = fighter_start { s.commit_fighter_effect(start); }
    if let Some(plan) = plan {
        let applied = plan.apply_in_actor(s);
        crate::services::crimewatch::consequences::finish(s, &plan, applied);
    }
    if let Some(pilot) = pilot.filter(|_| result.amount > 0.0) {
        let change = attribute_change(pilot, Value::Int(ship), ATTR_CHARGE, Value::Float(result.after), Value::Float(result.before));
        s.notify_pilot(pilot, "OnModuleAttributeChanges", vec![Value::list([change])]);
    }
    if let Some(NpcCapacitorGuard::Attack { source, target, effect_id, .. }) = &guard {
        if ship == *target {
            if let Some(effect) = sde.dogma.effect(*effect_id as i32) {
                if effect.is_offensive { s.drone_attack(*source, *target); }
            }
        }
    }
    Ok(Some((CapacitorSnapshot { capacity, level: result.after }, result.amount, s.combat_owner(ship))))
}

async fn capacitor_operation(_db: &Db, world: &World, system: i64, ship: i64, op: Operation, resistance_attribute: Option<i32>, guard: Option<NpcCapacitorGuard>, offense: Option<(crate::services::effects::space_source::PreparedCombatAttempt, bool)>) -> Result<Option<(CapacitorSnapshot, f64, Option<i64>)>, CallError> {
    let sde = world.sde().clone();
    let turn = world.with(system, move |s| -> Result<Option<(CapacitorSnapshot, f64, Option<i64>)>, CallError> {
        let mut offense = offense;
        let key = if let Some((attempt, illegal)) = offense.as_mut() {
            match crate::services::effects::weapons::reserve_offense(s, attempt, ship, *illegal) {
                Ok(key) => key,
                Err(error) => { attempt.cancel_owned(); attempt.finish_in_actor(s); return Err(error); }
            }
        } else { None };
        let result = capacitor_operation_in_actor(s, &sde, ship, op, resistance_attribute, guard);
        let admitted = matches!(result, Ok(Some(_)));
        if let Some((attempt, _)) = offense.as_mut() { crate::services::effects::weapons::finish_reserved(s, attempt, key.as_deref(), admitted); }
        result.map_err(|refusal| crate::services::combat::damage::fact_refusal(system, refusal).unwrap_or_else(|| CallError::Internal(anyhow::anyhow!("capacitor refusal: {refusal:?}"))))
    }).await;
    match turn {
        Some(value) => value,
        None => Ok(None),
    }
}

/// Return the current capacitor for a ship present in the system.
pub(crate) async fn capacitor_snapshot(db: &Db, world: &World, system: i64, ship: i64) -> Result<Option<CapacitorSnapshot>, CallError> {
    Ok(capacitor_operation(db, world, system, ship, Operation::Snapshot, None, None, None).await?.map(|(snapshot, _, _)| snapshot))
}

/// Inject energy, returning the amount accepted.
pub(crate) async fn inject(db: &Db, world: &World, system: i64, ship: i64, amount: f64) -> Result<f64, CallError> {
    Ok(capacitor_operation(db, world, system, ship, Operation::Inject(amount), None, None, None).await?.map_or(0.0, |(_, amount, _)| amount))
}

/// Inject energy only while the source and range guard remain valid.
pub(crate) async fn inject_guarded(db: &Db, world: &World, system: i64, ship: i64, amount: f64, resistance_attribute: Option<i32>, guard: NpcCapacitorGuard) -> Result<f64, CallError> {
    Ok(capacitor_operation(db, world, system, ship, Operation::Inject(amount), resistance_attribute, Some(guard), None).await?.map_or(0.0, |(_, amount, _)| amount))
}

/// Drain only while the guarded attack remains valid. `None` means refused;
/// an accepted drain can have a zero amount.
pub(crate) async fn drain_exact_guarded(db: &Db, world: &World, system: i64, ship: i64, amount: f64, resistance_attribute: Option<i32>, guard: NpcCapacitorGuard, offense: Option<(crate::services::effects::space_source::PreparedCombatAttempt, bool)>) -> Result<Option<(f64, Option<i64>)>, CallError> {
    Ok(capacitor_operation(db, world, system, ship, Operation::Drain(amount), resistance_attribute, Some(guard), offense).await?.map(|(_, amount, owner)| (amount, owner)))
}

/// One superweapon warmup neutralization inside the system actor's own turn:
/// every ball inside `radius` of `center` except `source` loses `amount`
/// scaled by its signature factor against `signature_radius` and by its fitted
/// resistance attribute `resistance_attr`, through the same resident-fit gate
/// and pilot notifications as every other capacitor debit. The
/// source-generation `guard` admits each debit; no target lock is required and
/// nothing here touches the database.
/// The selected dogma value is an incoming resonance: one applies fully and
/// zero is immune (`dogma/attributes/format.py` unitInverseAbsolutePercent).
/// This lookup stays separate from ordinary capacitor operations because a
/// warmup's nonresident gate miss reads the type's SDE value; the ordinary
/// operation's existing gate-miss policy is an unmodified amount.
#[allow(clippy::too_many_arguments)]
pub(crate) fn drain_area_in_actor(
    s: &mut crate::space::System, sde: &infinity_sde::Sde,
    source: i64, center: infinity_core::vector::V3, radius: f64, amount: f64,
    signature_radius: f64, resistance_attr: i32, guard: &NpcCapacitorGuard,
) {
    if !radius.is_finite() || radius < 0.0 || !amount.is_finite() || amount <= 0.0 { return; }
    let victims: Vec<i64> = s.balls()
        .filter(|ball| ball.id != source)
        .filter(|ball| s.sample_position(ball.id).is_some_and(|pos| crate::space::dist(pos, center) <= radius))
        .map(|ball| ball.id)
        .collect();
    for victim in victims {
        if let Err(refusal) = drain_target_in_actor(s, sde, victim, amount, signature_radius, resistance_attr, guard) {
            tracing::error!(target: "infinity_server::services::combat::groups_health", ?refusal, source, victim, "superweapon capacitor admission failed");
            return;
        }
    }
}

/// One already-selected area victim, using the shared signature, incoming
/// resonance and capacitor mutation authority. No database work.
pub(crate) fn drain_target_in_actor(
    s: &mut crate::space::System, sde: &infinity_sde::Sde, victim: i64,
    amount: f64, signature_radius: f64, resistance_attr: i32, guard: &NpcCapacitorGuard,
) -> Result<(), crate::space::combat_facts::Refusal> {
    let signature = s.sampled_ball(victim)
        .map(|ball| crate::services::effects::weapons::target_signature(sde, &ball)).unwrap_or(0.0);
    let factor = if signature_radius > 0.0 { (signature / signature_radius).clamp(0.0, 1.0) } else { 1.0 };
    let resonance = if resistance_attr > 0 {
        s.with_combat_fit(victim, |fit, key, _stamp| fit.dogma.value(key, resistance_attr))
            .unwrap_or_else(|| attr(sde, s.ball(victim).map(|ball| ball.type_id).unwrap_or(0), resistance_attr, 1.0))
            .clamp(0.0, 1.0)
    } else { 1.0 };
    let scaled = amount * factor * resonance;
    if scaled <= 0.0 { return Ok(()); }
    capacitor_operation_in_actor(s, sde, victim, Operation::Drain(scaled), None, Some(guard.clone()))?;
    Ok(())
}

/// A ship's hit points, resistances and low-shield uniformity, cached from its fit.
#[derive(Clone, Debug)]
pub(crate) struct ShipStats {
    pub(crate) max: [f64; 3],
    pub(crate) resonance: [[f64; 4]; 3],
    pub(crate) shield_tau_ms: f64,
    pub(crate) shield_uniformity: f64,
}

impl ShipStats {
    pub(crate) fn from_fit(fit: &infinity_dogma::Evaluator, key: Key) -> Self {
        Self {
            max: ATTR_HP.map(|a| fit.value(key, a)),
            resonance: ATTR_RESONANCE.map(|layer| layer.map(|a| fit.value(key, a))),
            shield_tau_ms: fit.value(key, ATTR_SHIELD_RECHARGE_RATE),
            shield_uniformity: {
                let attr = infinity_core::consts::dogma::ATTR_SHIELD_UNIFORMITY;
                let value = if fit.attribute_explicitly_present(key, attr) { fit.value(key, attr) } else { 1.0 };
                if value.is_finite() { value.clamp(0.0, 1.0) } else { 1.0 }
            },
        }
    }
}

/// A player ship's condition: shield (recharging since `shield_at`), armor and structure left.
#[derive(Clone, Debug)]
pub(crate) struct Condition {
    pub(crate) stats: ShipStats,
    pub(crate) now: [f64; 3],
    pub(crate) shield_at: i64,
}

/// Apply selected damage fractions while preserving absolute unselected damage.
pub(crate) fn set_damage_layers(now: [f64; 3], old_max: [f64; 3], max: [f64; 3], layers: [bool; 3], fraction: f64) -> [f64; 3] {
    [0, 1, 2].map(|i| {
        if layers[i] { max[i] * (1.0 - fraction.clamp(0.0, 1.0)) }
        else if i == 0 { now[i].min(max[i]) }
        else { max[i] - (old_max[i] - now[i]).max(0.0) }
    })
}

/// The admitted controller and the multiplier frozen with that same source.
#[derive(Clone, Copy)]
pub(super) struct NpcKiller {
    pub(super) character_id: i64,
    pub(super) multiplier: FrozenMultiplier,
}






async fn finish_npc_kill(db: &Db, world: &World, system: i64, target: i64, ball: Ball, killer: Option<NpcKiller>) -> Result<(), CallError> {
    info!(target: "infinity_server::services::combat::groups_health", "ball {target} (type {}) destroyed", ball.type_id);
    super::super::map::events::npc_lost(db, system, filetime_now()).await;
    if let Err(e) = reward_kill(db, world, system, &ball, killer).await {
        warn!(target: "infinity_server::services::combat::groups_health", "wreck of {target}: {}", match e {
            CallError::Internal(e) => format!("{e:#}"),
            CallError::User { msg, .. } => msg,
        });
    }
    Ok(())
}

/// NPC layer health for assistance selection; the actor publishes authoritative fractions on the ball.
pub(crate) fn npc_health_fraction(ball: &Ball, layer: usize) -> Option<f64> {
    if layer >= 3 { return None; }
    let value = ball.health[layer];
    value.is_finite().then_some(value.clamp(0.0, 1.0))
}


/// Set the damage fraction of selected layers of the active player ship.
pub(crate) async fn set_damage(c: &Client, system: i64, ship: i64, char_id: i64, layers: [bool; 3], fraction: f64) -> Result<(), CallError> {
    if !fraction.is_finite() { return Ok(()); }
    let mask = layers.into_iter().enumerate().fold(0, |mask, (layer, selected)| {
        if selected { mask | (1 << layer) } else { mask }
    });
    let changed = c.world.with(system, move |s| {
        if !s.ball(ship).is_some_and(|ball| ball.char_id == Some(char_id)) { return None; }
        let (_, old) = s.combat_health_scalars(ship)?;
        if !s.set_condition_fraction_mask(ship, mask, 1.0 - fraction.clamp(0.0, 1.0)) { return None; }
        let (max, now) = s.combat_health_scalars(ship)?;
        let health = [0, 1, 2].map(|i| if max[i] > 0.0 {
            if i == 0 { (now[i] / max[i]).clamp(0.0, 1.0) }
            else { (1.0 - now[i] / max[i]).clamp(0.0, 1.0) }
        } else { 0.0 });
        s.set_health(ship, health);
        Some((old, now))
    }).await.flatten();
    if let Some((old, now)) = changed {
        let changes = health_changes(char_id, ship, now, old);
        c.world.notify_pilot(char_id, "OnModuleAttributeChanges", vec![Value::List(changes)]);
    }
    Ok(())
}



fn bounty_payout(bounty: f64, multiplier: f64) -> Option<f64> {
    let payout = bounty * multiplier;
    payout.is_finite().then_some(payout)
}

/// A destroyed NPC pays its bounty to the pilot who killed it. Its wreck and
/// ordinary loot are transient actor state: the draw was frozen in the death
/// context and the system actor publishes it at finalize (see `wreck` and
/// `space::system::npc_wrecks`), so no persistent items are created here.
pub(super) async fn reward_kill(_db: &Db, world: &World, system: i64, npc: &Ball, killer: Option<NpcKiller>) -> Result<(), CallError> {
    let bounty = attr(world.sde(), npc.type_id, ATTR_ENTITY_KILL_BOUNTY, 0.0);
    if let Some(killer) = killer.filter(|_| bounty > 0.0) {
        let payout = bounty_payout(bounty, infinity_config::game().combat.bounty_multiplier)
            .ok_or_else(|| CallError::Internal(anyhow::anyhow!("nonfinite bounty payout for NPC type {}", npc.type_id)))?;
        let rounded_payout = infinity_economy::market::round2(payout);
        if !rounded_payout.is_finite() {
            return Err(CallError::Internal(anyhow::anyhow!("corporation reward overflow")));
        }
        // A zero multiplier or a payout rounding to zero cents still counts as
        // one kill for the batch's security settlement.
        let gross = infinity_core::isk::IskAmount::from_isk(rounded_payout)?;
        // The kill records into the character's durable batch; wallet, tax,
        // journal and security settle at the batch deadline. A pool record
        // failure must not prevent transient wreck publication.
        match world.record_npc_bounty(system, killer.character_id, npc.type_id, gross, killer.multiplier, filetime_now()).await {
            Ok(()) => info!(target: "infinity_server::services::combat::groups_health", "{} earned {payout:.0} ISK bounty for {}", killer.character_id, npc.type_id),
            Err(error) => warn!(target: "infinity_server::services::combat::groups_health", "bounty pool record for {}: {}", killer.character_id, match error {
                CallError::Internal(e) => format!("{e:#}"),
                CallError::User { msg, .. } => msg,
            }),
        }
    }

    Ok(())
}

#[cfg(all(test, any(feature = "tests-combat", feature = "tests-effects", feature = "tests-ships")))] pub(in crate::services) mod tests;



#[cfg(all(test, feature = "tests-combat"))] mod damage_tests;
