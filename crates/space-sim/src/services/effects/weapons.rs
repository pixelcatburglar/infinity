//! Turret accuracy and missile launches using fitted dogma, module-owned
//! damage for turrets with no charge compatibility, and charge data otherwise.
//! Mirrors clientDogmaLocation and michelle, with accuracy from native GetAccuracy
//! and SDE attributes; missiles fly as actor-owned native-steered flights that
//! detonate on swept target contact or expire at their effective lifetime.
//! Admitted combat source identities remain frozen until their damage is resolved.
//! Fitted player turret banks fire as one volley: the master's captured roll
//! inputs, summed member raw damage and one `isBanked` report per observer.
//! The shared precursor-turret spool binds once per activation to a target
//! incarnation and resolves wholly inside the final actor turn.
use super::lifecycle::Module;
use super::parameters::{MissileInputs, SourceInputs, TurretInputs};
use super::space_source::PreparedCombatAttempt;
use super::spool::{SpoolBinding, SpoolParameters, SpoolState};
use crate::services::combat::{quantity_change, state, Ctx, ATTR_DAMAGE};
use crate::services::combat::damage::{apply_damage_in_actor, DamageSource};
use crate::services::combat::targeting_charges::targets_of;

use infinity_dogma::Key;
use crate::services::{rand01}; use infinity_service::call::CallError;
use infinity_core::consts::{dogma::ATTR_DAMAGE_MULTIPLIER, dogma::ATTR_FALLOFF, dogma::ATTR_MAX_RANGE, dogma::ATTR_OPTIMAL_SIG_RADIUS, dogma::ATTR_SIGNATURE_RADIUS, dogma::ATTR_TRACKING_SPEED};
use crate::db::Db;
use crate::space::combat::inputs::ChargeToken;
use crate::space::combat::loaded::LoadedPermit;
use crate::space::combat::CombatPhase;
use infinity_sde::Sde;
use crate::space::{dist, Ball, System, World, MODE_WARP};
use marshal::Value;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;

pub(in crate::services::effects) mod bank;
pub(crate) mod missile;

/// SDE signatureRadius default when the attribute metadata is unavailable.
const DEFAULT_SIGNATURE_RADIUS: f64 = 100.0;
/// Existing turret falloff hit-chance formula.
const TURRET_FALLOFF_CHANCE: f64 = 0.5;
/// Existing turret wrecking-hit probability.
const WRECKING_CHANCE: f64 = 0.01;
/// Existing turret wrecking-hit damage multiplier.
const WRECKING_DAMAGE_MULTIPLIER: f64 = 3.0;
/// Existing turret normal-hit damage formula.
const NORMAL_HIT_MULTIPLIER_OFFSET: f64 = 0.49;
/// Existing combat-log quality IDs and thresholds.
const HIT_MISS: i64 = 0;
/// Existing combat-log grazing quality.
const HIT_GRAZING: i64 = 1;
/// Existing combat-log glancing quality.
const HIT_GLANCING: i64 = 2;
/// Existing combat-log normal quality.
const HIT_NORMAL: i64 = 3;
/// Existing combat-log good quality.
const HIT_GOOD: i64 = 4;
/// Existing combat-log excellent quality.
const HIT_EXCELLENT: i64 = 5;
/// Existing combat-log wrecking quality.
const HIT_WRECKING: i64 = 6;
/// Existing combat-log wrecking threshold.
const HIT_WRECKING_THRESHOLD: f64 = 2.9;
/// Existing combat-log grazing threshold.
const HIT_GRAZING_THRESHOLD: f64 = 0.6;
/// Existing combat-log glancing threshold.
const HIT_GLANCING_THRESHOLD: f64 = 0.8;
/// Existing combat-log normal threshold.
const HIT_NORMAL_THRESHOLD: f64 = 1.0;
/// Existing combat-log good threshold.
const HIT_GOOD_THRESHOLD: f64 = 1.2;

/// Server design decision: missile IDs clear NPCs (9.0e12), exploration sites (9.5e12), probes (9.6e12), and asteroids (9.7e12).
const MISSILE_ID_START: i64 = 9_800_000_000_000;
/// Temporary item IDs for missiles in flight.
static NEXT_MISSILE_ID: AtomicI64 = AtomicI64::new(MISSILE_ID_START);

/// Allocate from the shared temporary projectile namespace.
pub(super) fn next_missile_id() -> i64 {
    NEXT_MISSILE_ID.fetch_add(1, Ordering::Relaxed)
}

/// Pay one admitted loaded use inside the actor: the member's captured permit
/// and charge token debit one unit and remove an emptied node in this same
/// turn. A missing token or a refused payment releases the permit unpaid and
/// returns nothing. The tuple is the slot flag, the paid type and the
/// quantity left in the slot.
pub(in crate::services::effects) fn consume_charge_in_actor(s: &mut System, permit: Option<LoadedPermit>, token: Option<ChargeToken>) -> Option<(i32, i32, i64)> {
    let permit = permit?;
    let Some(token) = token else {
        s.release_loaded_use(permit);
        return None;
    };
    let flag = permit.flag;
    match s.consume_fitted_loaded(permit, token) {
        Some((type_id, remaining)) => Some((flag, type_id, remaining)),
        None => { s.release_loaded_use(permit); None }
    }
}

/// Pay one admitted loaded use through the actor and emit the quantity delta.
/// Any refusal releases the permit unpaid.
pub(super) async fn consume_charge(cx: &Ctx, permit: Option<LoadedPermit>, token: Option<ChargeToken>) -> Option<i32> {
    let Some(permit) = permit else { return None };
    let Some(token) = token else {
        cx.world.post(cx.system_id, move |s| { let _ = consume_charge_in_actor(s, Some(permit), None); });
        return None;
    };
    let (flag, type_id, remaining) = cx.world.with(cx.system_id, move |s| consume_charge_in_actor(s, Some(permit), Some(token))).await.flatten()?;
    cx.notify("OnModuleAttributeChanges", vec![quantity_change(cx.char_id, cx.ship_id, flag, type_id, remaining, remaining + 1)]);
    Some(type_id)
}

/// An uncharged ancillary cycle may proceed only while the actor proves the
/// slot has no quantity and no pending, held or unknown race on it.
pub(super) async fn empty_charge(cx: &Ctx, module: &Module) -> bool {
    let (ship, module) = (cx.ship_id, module.id);
    cx.world.with(cx.system_id, move |s| s.loaded_empty_proof(ship, module)).await.unwrap_or(false)
}

/// The game's hit quality for the combat log: 0 miss .. 6 wrecking.
pub(crate) fn hit_quality(multiplier: f64) -> i64 {
    match multiplier {
        m if m <= 0.0 => HIT_MISS,
        m if m >= HIT_WRECKING_THRESHOLD => HIT_WRECKING,
        m if m < HIT_GRAZING_THRESHOLD => HIT_GRAZING,
        m if m < HIT_GLANCING_THRESHOLD => HIT_GLANCING,
        m if m < HIT_NORMAL_THRESHOLD => HIT_NORMAL,
        m if m < HIT_GOOD_THRESHOLD => HIT_GOOD,
        _ => HIT_EXCELLENT,
    }
}

/// Center distance, clamped surface distance, relative speed and squared angular velocity.
pub(crate) fn turret_geometry(src: &Ball, dst: &Ball) -> (f64, f64, f64, f64) {
    let r = [dst.pos[0] - src.pos[0], dst.pos[1] - src.pos[1], dst.pos[2] - src.pos[2]];
    let distance = dist(src.pos, dst.pos);
    let surface = ((distance - dst.radius as f64) - src.radius as f64).max(0.0);
    let v = [dst.vel[0] - src.vel[0], dst.vel[1] - src.vel[1], dst.vel[2] - src.vel[2]];
    let speed_squared = v.iter().map(|x| x * x).sum::<f64>();
    let angular_squared = if distance == 0.0 { 0.0 } else {
        let radial_speed = v.iter().zip(r).map(|(a, b)| a * b).sum::<f64>() / distance;
        ((speed_squared - radial_speed * radial_speed) / (distance * distance)).max(0.0)
    };
    (distance, surface, speed_squared.sqrt(), angular_squared)
}

/// Native GetAccuracy uses center-distance angular velocity and surface range.
/// NPC deviations: zero falloff is a range step, and zero tracking ignores angular velocity.
pub(crate) fn turret_chance(src: &Ball, dst: &Ball, optimal: f64, falloff: f64, tracking: f64, opt_sig: f64, dst_sig: f64) -> f64 {
    let (distance, surface, _, angular_squared) = turret_geometry(src, dst);
    if src.id == dst.id || optimal < 0.0 || distance == 0.0 { return 0.0; }
    let angular = if tracking == 0.0 { 0.0 } else { angular_squared * (opt_sig / (tracking * dst_sig)).powi(2) };
    let excess = (surface - optimal).max(0.0);
    if falloff == 0.0 && excess > 0.0 { return 0.0; }
    let range = if falloff == 0.0 { 0.0 } else { excess / falloff };
    TURRET_FALLOFF_CHANCE.powf(angular + range * range)
}

/// Resolve the effective cached signature, or the type and SDE attribute default.
pub(crate) fn target_signature(sde: &Sde, target: &Ball) -> f64 {
    target.signature_radius.filter(|v| *v > 0.0)
        .or_else(|| sde.types.attribute(target.type_id, ATTR_SIGNATURE_RADIUS).filter(|v| *v > 0.0))
        .or_else(|| sde.dogma.attribute(ATTR_SIGNATURE_RADIUS).and_then(|a| a.default_value).filter(|v| *v > 0.0))
        .unwrap_or(DEFAULT_SIGNATURE_RADIUS)
}

/// Missile damage fraction using the target's absolute impact-time speed.
pub(crate) fn missile_applied(dst_sig: f64, dst_speed: f64, aoe_cloud: f64, aoe_velocity: f64, drf: f64) -> f64 {
    let sig = dst_sig / aoe_cloud.max(1.0);
    let velocity = if dst_speed == 0.0 || aoe_velocity == 0.0 { 1.0 } else { (sig * aoe_velocity / dst_speed).powf(drf) };
    1.0_f64.min(sig).min(velocity)
}

/// Fighter missile application supplies both damage reduction operands rather
/// than an already reduced exponent (`dogma/const.py` fighter missile fields).
pub(crate) fn missile_reduction_exponent(factor: f64, sensitivity: f64) -> Option<f64> {
    if !factor.is_finite() || factor <= 0.0 || !sensitivity.is_finite()
        || sensitivity <= 0.0 || sensitivity == 1.0 { return None; }
    let exponent = factor.ln() / sensitivity.ln();
    (exponent.is_finite() && exponent >= 0.0).then_some(exponent)
}

/// A turret's damage multiplier: miss (0), 0.49..1.49, or a 1% wrecking 3x.
pub(crate) fn turret_roll(chance: f64) -> f64 {
    let roll = rand01();
    if roll >= chance {
        0.0
    } else if roll < WRECKING_CHANCE {
        WRECKING_DAMAGE_MULTIPLIER
    } else {
        roll + NORMAL_HIT_MULTIPLIER_OFFSET
    }
}

/// `OnDamageMessage` for the shooter (`target`) or the victim (`source`).
pub(super) fn damage_message(key: &str, other: i64, weapon: i32, damage: f64, quality: i64, banked: bool) -> Value {
    Value::dict([
        (key, Value::Int(other)),
        ("weapon", Value::Int(weapon as i64)),
        ("damage", Value::Float(damage)),
        ("hitQuality", Value::Int(quality)),
        ("isBanked", Value::Bool(banked)),
        // uilog: "me" picks AttackHits ("to {target}"), "otherPlayerWeapons" AttackHitsR
        // ("from {source}").
        ("attackType", Value::str(if key == "source" { "otherPlayerWeapons" } else { "me" })),
        ("damageTypes", Value::Dict(vec![])),
    ])
}

/// Tell both sides of a hit: the shooter (if a pilot) and the victim (if a pilot).
pub(crate) fn report_hit(world: &World, shooter: i64, target: i64, shooter_pilot: Option<i64>, target_pilot: Option<i64>, weapon: i32, damage: f64, quality: i64, banked: bool) {
    tracing::trace!(target: "infinity_server::services::effects::weapons", shooter, target, ?shooter_pilot, ?target_pilot, weapon, damage, hit_quality = quality, banked, "combat hit report");
    if let Some(ch) = shooter_pilot {
        world.notify_pilot(ch, "OnDamageMessage", vec![damage_message("target", target, weapon, damage, quality, banked)]);
    }
    if let Some(ch) = target_pilot {
        world.notify_pilot(ch, "OnDamageMessage", vec![damage_message("source", shooter, weapon, damage, quality, banked)]);
    }
}

/// Report one resolved hit after its optional loss receipt settles; `capacity`
/// reports the attempt's capacity refusal first.
pub(super) fn defer_hit_report(s: &mut System, world: std::sync::Weak<World>, label: i64, shooter: i64,
    target: i64, shooter_pilot: Option<i64>, victim: Option<i64>, weapon: i32, dealt: f64,
    receipt: Option<tokio::sync::oneshot::Receiver<Result<(), CallError>>>,
    capacity: Option<PreparedCombatAttempt>)
{
    s.defer(async move {
        let mut dealt = dealt;
        if let Some(receipt) = receipt {
            match receipt.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    tracing::warn!(target: "infinity_server::services::effects::weapons", ?error, missile = label, "missile loss settlement failed");
                    dealt = 0.0;
                }
                Err(_) => {
                    tracing::warn!(target: "infinity_server::services::effects::weapons", missile = label, "missile loss worker stopped");
                    dealt = 0.0;
                }
            }
        }
        let Some(world) = world.upgrade() else { return };
        if let Some(attempt) = capacity { attempt.report_capacity_refusal(); }
        report_hit(&world, shooter, target, shooter_pilot, victim, weapon, dealt, HIT_NORMAL, false);
    });
}

/// The shared fitted-source check inside the actor: master's activation
/// generation owns the activation, the pilot flies a live, unwarped ship and
/// the admitted source membership stands. Singleton shots and bank volleys
/// share this one predicate.
pub(crate) fn fitted_source_current(s: &System, ship: i64, master: i64, pilot: i64, stop: &Arc<AtomicBool>, source_membership: Option<u64>) -> bool {
    !stop.load(Ordering::Relaxed)
        && state().active.get(&master).is_some_and(|active|
            active.char_id == pilot && !active.forced_inactive && Arc::ptr_eq(&active.stop, stop))
        && s.combat_membership_generation(ship) == source_membership
        && s.combat_phase(ship) == Some(CombatPhase::Live)
        && s.pilot_ball(pilot).is_some_and(|ball| ball.id == ship && ball.mode != MODE_WARP)
        && !s.resident_fit(ship, |fit, _| super::lifecycle::activation_blocked(&fit.dogma, master)).unwrap_or(true)
}

/// The shared locked-target check: the frozen combat generation, still live
/// (not dying, transitioning or replaced) and still locked by the pilot.
pub(crate) fn fitted_target_current(s: &System, pilot: i64, target: i64, target_generation: u64) -> bool {
    s.combat_membership_generation(target) == Some(target_generation)
        && s.combat_phase(target) == Some(CombatPhase::Live)
        && targets_of(pilot).contains(&target)
}

/// The typed spool context a turret shot carries between its admission and
/// the final actor turn. `Fitted` borrows the member buffer's bound state so
/// the caller can write the advanced ramp back; `Npc` reads and commits the
/// brain-owned ramp inside the actor, so its result carries no state.
pub(crate) enum TurretSpool {
    Fitted {
        binding: SpoolBinding,
        module: i64,
        master: i64,
        pilot: i64,
        stop: Arc<AtomicBool>,
        parameters: SpoolParameters,
        state: SpoolState,
    },
    Npc { binding: SpoolBinding, parameters: SpoolParameters },
}

/// A fitted member's committed ramp after a fired shot: the advanced pure
/// state and the bonus this shot actually applied.
pub(crate) struct FittedSpoolResult {
    pub(crate) state: SpoolState,
    pub(crate) applied_bonus: f64,
}

/// How one turret shot ended: only an admitted, rolled shot counts as fired —
/// a genuine miss and a fully resisted accepted hit both advance the ramp,
/// while guard refusal, an unadmitted source, a replaced incarnation or an
/// out-of-optimal gap do not.
pub(crate) enum TurretResolution {
    NotFired,
    Fired { fitted_spool: Option<FittedSpoolResult> },
}

fn target_generation_bytes(s: &crate::space::System, target: i64) -> [u8; 16] {
    s.combat_entity(target).map(|entity| entity.incarnation).unwrap_or([0; 16])
}

/// Attach the owed offense before native finalization. A full deferred owner
/// refuses before the payload; a lawful or NPC attempt attaches nothing.
pub(in crate::services) fn reserve_offense(s: &mut crate::space::System, attempt: &mut PreparedCombatAttempt, target: i64, illegal: bool) -> Result<Option<String>, CallError> {
    let facts = attempt.facts();
    let incarnation = target_generation_bytes(s, target);
    let Some(offense) = s.accept_offense(&facts, target, incarnation, illegal)
        .map_err(|refusal| crate::services::crimewatch::assistance::safety_error(s.system_id(), refusal))? else { return Ok(None) };
    let key = offense.key.clone();
    let receipt = crate::services::crimewatch::law::CrimeAttempt::new(offense.event.clone(), key.clone(), facts);
    if !s.attach_crime_attempt(&facts, receipt) {
        return Err(CallError::Internal(anyhow::anyhow!("crime receipt could not attach to the native attempt")));
    }
    attempt.hold_reserved(offense);
    // The canonical worker is the one enqueued before capacitor, fuel and
    // ammunition. This reservation only attaches the frozen offense; it does
    // not acquire another owner after those costs.
    if !attempt.acceptance_held() {
        s.finish_crime_attempt(&facts, &key, crate::services::crimewatch::law::CrimeDisposition::Aborted);
        return Err(CallError::Internal(anyhow::anyhow!("canonical owner was not reserved before cost")));
    }
    Ok(Some(key))
}
pub(in crate::services) fn release_offense(s: &mut crate::space::System, facts: &crate::space::combat_facts::CombatSource, key: Option<&str>) {
    if let Some(key) = key { s.finish_crime_attempt(facts, key, crate::services::crimewatch::law::CrimeDisposition::Aborted); }
}
fn reserved_matches(attempt: &mut PreparedCombatAttempt, key: &str) -> bool {
    let Some(stored) = attempt.take_reserved() else { attempt.cancel_owned(); return false };
    if stored.key != key { attempt.hold_reserved(stored); attempt.cancel_owned(); return false; }
    attempt.hold_reserved(stored);
    true
}
pub(super) fn accept_reserved(attempt: &mut PreparedCombatAttempt, key: &str) {
    if reserved_matches(attempt, key) { attempt.accept_owned(); }
}
pub(super) fn detach_reserved(attempt: &mut PreparedCombatAttempt, key: Option<&str>) -> Option<super::space_source::DetachedCombatAcceptance> {
    let Some(key) = key else { attempt.cancel_owned(); return None };
    reserved_matches(attempt, key).then(|| attempt.detach_acceptance())
}
pub(in crate::services) fn finish_reserved(s: &mut crate::space::System, attempt: &mut PreparedCombatAttempt, key: Option<&str>, admitted: bool) {
    if admitted { if let Some(key) = key { accept_reserved(attempt, key); } }
    else { release_offense(s, &attempt.facts(), key); }
    attempt.cancel_owned();
    attempt.finish_in_actor(s);
}
/// Attach one owed area victim to the shared source. `Ok(None)` is lawful or
/// has no player consequence. The returned receipt is the exact queued owner.
pub(crate) fn reserve_area_offense(s: &mut crate::space::System, facts: &crate::space::combat_facts::CombatSource, target: i64, incarnation: [u8; 16], illegal: bool) -> Result<Option<crate::services::crimewatch::law::CrimeAttempt>, CallError> {
    let Some(offense) = s.accept_offense(facts, target, incarnation, illegal)
        .map_err(|refusal| crate::services::crimewatch::assistance::safety_error(s.system_id(), refusal))? else { return Ok(None) };
    let key = offense.key.clone();
    let receipt = crate::services::crimewatch::law::CrimeAttempt::new(offense.event.clone(), key.clone(), *facts);
    if !s.attach_crime_attempt(facts, receipt.clone()) {
        return Err(CallError::Internal(anyhow::anyhow!("accepted area victim could not join its source attempt")));
    }
    let Some(world) = s.combat_world() else {
        s.finish_crime_attempt(facts, &key, crate::services::crimewatch::law::CrimeDisposition::Aborted);
        return Err(CallError::Internal(anyhow::anyhow!("deferred owner cannot accept the offense")));
    };
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let system = s.system_id();
    let source = *facts;
    let event = offense.event;
    let owned = async move { if receiver.await.ok() == Some(true) { crate::services::crimewatch::law::run_attempt(Some(world), system, source, event).await; } };
    if !s.try_defer(owned) {
        s.finish_crime_attempt(facts, &key, crate::services::crimewatch::law::CrimeDisposition::Aborted);
        return Err(CallError::Internal(anyhow::anyhow!("deferred owner cannot accept the offense")));
    }
    receipt.hold_acceptance(sender);
    Ok(Some(receipt))
}
/// Resolve and apply one source-neutral turret shot.
pub(crate) async fn turret_shot(db: &Db, world: &Arc<World>, system: i64, source: &Ball, target: &Ball,
    attacker: Option<i64>, weapon: i32, illegal: bool, parameters: (f64, f64, f64, f64), raw: [f64; 4],
    guard: Option<super::space_source::SourceGuard>, spool: Option<TurretSpool>, attempt: PreparedCombatAttempt) -> Result<TurretResolution, CallError> {
    turret_shot_with_roll(db, world, system, source, target, attacker, weapon, illegal, parameters, raw, guard, spool, attempt, turret_roll).await
}

/// The shared single-shot core behind `turret_shot`; the roll step is a plain
/// injected call so singleton tests can steer it without any global hook.
/// A spooled shot resolves entirely inside one actor turn; a plain shot keeps
/// the original sample-then-guarded-apply shape.
#[allow(clippy::too_many_arguments)]
async fn turret_shot_with_roll(db: &Db, world: &Arc<World>, system: i64, source: &Ball, target: &Ball,
    attacker: Option<i64>, weapon: i32, illegal: bool, parameters: (f64, f64, f64, f64), raw: [f64; 4],
    guard: Option<super::space_source::SourceGuard>, spool: Option<TurretSpool>, mut attempt: PreparedCombatAttempt,
    roll: impl FnOnce(f64) -> f64 + Send + 'static) -> Result<TurretResolution, CallError> {
    if let Some(spool) = spool {
        return turret_spool_shot(db, world, system, source, target, weapon, illegal, parameters, raw, guard, spool, attempt, roll).await;
    }
    let (optimal, falloff, tracking, signature) = parameters;
    let source_id = source.id;
    let target_id = target.id;
    let facts = attempt.facts();
    let shooter_pilot = facts.actual_actor_character;
    let sampled = world.with(system, move |s| {
        if !attempt.activation_current(s) { attempt.finish_in_actor(s); return None; }
        let source = s.sampled_ball(source_id)?;
        let target = s.sampled_ball(target_id)?;
        let generation = s.combat_membership_generation(target_id)?;
        let victim = s.combat_owner(target_id);
        Some((source, target, victim, generation, attempt))
    }).await.flatten();
    let Some((sampled_source, sampled_target, victim_pilot, target_generation, mut attempt)) = sampled else {
        tracing::trace!(target: "infinity_server::services::effects::weapons", source = source_id, target = target_id, weapon, reason = "sample/activation unavailable", "turret not fired");
        return Ok(TurretResolution::NotFired);
    };
    let chance = turret_chance(&sampled_source, &sampled_target, optimal, falloff, tracking, signature, target_signature(world.sde(), &sampled_target));
    let multiplier = roll(chance);
    tracing::trace!(target: "infinity_server::services::effects::weapons", source = source_id, target = target_id, weapon, chance, multiplier, "turret sampled roll");
    let mut illegal = illegal;
    let mut drone_law = None;
    if matches!(guard, Some(super::space_source::SourceGuard::Drone { .. })) {
        if let (Some(owner), Some(victim)) = (attacker.filter(|owner| *owner > 0 && *owner != infinity_core::consts::OWNER_UNOWNED), victim_pilot) {
            illegal = crate::services::crimewatch::classify(db, world, system, owner, victim).await?;
            // The accepted actor turn rechecks the current preference.
            drone_law = Some((owner, victim));
        }
    }
    let db_worker = db.clone();
    let turn = world.with(system, move |s| -> Result<Option<(f64, Option<tokio::sync::oneshot::Receiver<Result<(), CallError>>>)>, CallError> {
        if s.combat_membership_generation(target_id) != Some(target_generation)
            || guard.is_some_and(|guard| !guard.valid(s))
            || drone_law.is_some_and(|(owner, victim)| s.combat_owner(source_id) != Some(owner) || s.combat_owner(target_id) != Some(victim)) {
            attempt.finish_in_actor(s);
            return Ok(None);
        }
        let owed = reserve_offense(s, &mut attempt, target_id, illegal)?;
        let shot_facts = facts;
        let (dealt, receipt) = if multiplier > 0.0 {
            let result = apply_damage_in_actor(s, &db_worker, system, target_id, raw.map(|d| d * multiplier), DamageSource {
                attacker_id: shooter_pilot, attacker_ball_id: Some(shot_facts.entity.item_id),
                source_ship_id: Some(shot_facts.entity.item_id), source_ship_type: Some(shot_facts.entity.type_id),
                weapon_type_id: Some(weapon), facts: Some(shot_facts), force_origin: None, illegal,
            }, false);
            attempt.disarm();
            match result {
                Ok(Some((outcome, receipt))) => (outcome.dealt, receipt),
                Ok(None) => { release_offense(s, &shot_facts, owed.as_deref()); return Ok(None); }
                Err(error) => { release_offense(s, &shot_facts, owed.as_deref()); return Err(error); }
            }
        } else {
            attempt.finish_in_actor(s);
            (0.0, None)
        };
        if let Some(key) = &owed { accept_reserved(&mut attempt, key); }
        s.drone_attack(source_id, target_id);
        Ok(Some((dealt, receipt)))
    }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("combat actor unavailable")))??;
    let Some((dealt, receipt)) = turn else {
        tracing::trace!(target: "infinity_server::services::effects::weapons", source = source_id, target = target_id, weapon, reason = "guard/outcome unavailable", "turret not fired");
        return Ok(TurretResolution::NotFired);
    };
    if let Some(receipt) = receipt {
        receipt.await.map_err(|_| CallError::Internal(anyhow::anyhow!("combat loss worker stopped")))??;
    }
    report_hit(world, source_id, target_id, shooter_pilot, victim_pilot, weapon, dealt, hit_quality(multiplier), false);
    Ok(TurretResolution::Fired { fitted_spool: None })
}

/// Resolve one spooling turret shot inside a single actor turn: the bound
/// identities, sampled geometry, bonus-scaled roll, damage application and
/// ramp commit share the turn, so a queued successor can never observe or
/// spend a stale bonus. The member's ramp bonus scales its own raw before the
/// roll multiplier; the turn's surface gap gates the beam at `optimal` rather
/// than degrading into a zero chance roll. A genuine miss and a fully
/// resisted accepted hit both count as fired and advance the ramp.
#[allow(clippy::too_many_arguments)]
async fn turret_spool_shot(
    db: &Db, world: &Arc<World>, system: i64, source: &Ball, target: &Ball,
    weapon: i32, illegal: bool, parameters: (f64, f64, f64, f64), raw: [f64; 4],
    guard: Option<super::space_source::SourceGuard>, mut spool: TurretSpool,
    mut attempt: PreparedCombatAttempt,
    roll: impl FnOnce(f64) -> f64 + Send + 'static,
) -> Result<TurretResolution, CallError> {
    let source_id = source.id;
    let target_id = target.id;
    let facts = attempt.facts();
    let shooter_pilot = facts.actual_actor_character;
    let sde = world.sde().clone();
    let db_worker = db.clone();
    /// The actor turn's verdict carried back to the worker: the typed
    /// resolution, the report values and any loss receipt to await outside.
    struct Turn {
        resolution: TurretResolution,
        dealt: f64,
        multiplier: f64,
        victim_pilot: Option<i64>,
        receipt: Option<tokio::sync::oneshot::Receiver<Result<(), CallError>>>,
    }
    let turn = world.with(system, move |s| -> Result<Turn, CallError> {
        if !attempt.activation_current(s) { attempt.finish_in_actor(s); return Ok(Turn { resolution: TurretResolution::NotFired, dealt: 0.0, multiplier: 0.0, victim_pilot: None, receipt: None }); }
        // An NPC bound shot that cannot fire ends its ramp and beam inside
        // this same turn: nothing queues a reset behind a later shot.
        let npc_binding = match &spool { TurretSpool::Npc { binding, .. } => Some(*binding), _ => None };
        let not_fired = |attempt: &mut PreparedCombatAttempt, s: &mut crate::space::System| {
            if let Some(binding) = npc_binding { s.npc_spool_reset(source_id, binding); }
            attempt.finish_in_actor(s);
            Turn { resolution: TurretResolution::NotFired, dealt: 0.0, multiplier: 0.0, victim_pilot: None, receipt: None }
        };
        if guard.is_some_and(|guard| !guard.valid(s)) { return Ok(not_fired(&mut attempt, s)); }
        // The bound identity is the only ramp authority; current membership
        // values are compared, never rebound.
        let bonus = match &mut spool {
            TurretSpool::Fitted { binding, module, master, pilot, stop, parameters, state, .. } => {
                // The singleton path only fires the activation's own master.
                debug_assert_eq!(module, master);
                if binding.target != target_id
                    || !fitted_source_current(s, source_id, *master, *pilot, stop, Some(binding.source_membership))
                    || !fitted_target_current(s, *pilot, target_id, binding.target_membership) {
                    return Ok(not_fired(&mut attempt, s));
                }
                state.current(*parameters)
            }
            TurretSpool::Npc { binding, parameters } => {
                if binding.target != target_id { return Ok(not_fired(&mut attempt, s)); }
                match s.npc_spool_current(source_id, *binding, *parameters) {
                    Some(bonus) => bonus,
                    None => return Ok(not_fired(&mut attempt, s)),
                }
            }
        };
        let Some((sampled_source, sampled_target)) = s.sampled_ball(source_id).zip(s.sampled_ball(target_id)) else {
            return Ok(not_fired(&mut attempt, s));
        };
        let (_, surface, _, _) = turret_geometry(&sampled_source, &sampled_target);
        if surface > parameters.0 { return Ok(not_fired(&mut attempt, s)); }
        let chance = turret_chance(&sampled_source, &sampled_target, parameters.0, parameters.1, parameters.2, parameters.3,
            target_signature(&sde, &sampled_target));
        let multiplier = roll(chance);
        let victim_pilot = s.combat_owner(target_id);
        let owed = match reserve_offense(s, &mut attempt, target_id, illegal) {
            Ok(owed) => owed,
            Err(error) => return Err(error),
        };
        let shot_facts = facts;
        let (dealt, receipt) = if multiplier > 0.0 {
            match apply_damage_in_actor(s, &db_worker, system, target_id,
                raw.map(|damage| damage * (1.0 + bonus) * multiplier), DamageSource {
                    attacker_id: shooter_pilot, attacker_ball_id: Some(shot_facts.entity.item_id),
                    source_ship_id: Some(shot_facts.entity.item_id), source_ship_type: Some(shot_facts.entity.type_id),
                    weapon_type_id: Some(weapon), facts: Some(shot_facts), force_origin: None, illegal,
                }, false)
            {
                Ok(Some((outcome, receipt))) => (outcome.dealt, receipt),
                Ok(None) => { release_offense(s, &shot_facts, owed.as_deref()); attempt.disarm(); return Ok(not_fired(&mut attempt, s)); },
                Err(error) => { release_offense(s, &shot_facts, owed.as_deref()); attempt.disarm(); return Err(error); }
            }
        } else {
            attempt.finish_in_actor(s);
            (0.0, None)
        };
        if let Some(key) = &owed { accept_reserved(&mut attempt, key); }
        s.drone_attack(source_id, target_id);
        // The accepted point advances the ramp exactly once, in the same turn.
        let fitted_spool = match spool {
            TurretSpool::Fitted { mut state, parameters, .. } => {
                state.advance(parameters);
                Some(FittedSpoolResult { state, applied_bonus: bonus })
            }
            TurretSpool::Npc { binding, parameters } => {
                s.npc_spool_advance(source_id, binding, parameters);
                None
            }
        };
        if multiplier > 0.0 { attempt.disarm(); }
        Ok(Turn { resolution: TurretResolution::Fired { fitted_spool }, dealt, multiplier, victim_pilot, receipt })
    }).await;
    let Some(turn) = turn else { return Err(CallError::Internal(anyhow::anyhow!("combat actor unavailable"))) };
    let turn = turn?;
    if let Some(receipt) = turn.receipt {
        receipt.await.map_err(|_| CallError::Internal(anyhow::anyhow!("combat loss worker stopped")))??;
    }
    if matches!(turn.resolution, TurretResolution::Fired { .. }) {
        report_hit(world, source_id, target_id, shooter_pilot, turn.victim_pilot, weapon, turn.dealt, hit_quality(turn.multiplier), false);
    }
    Ok(turn.resolution)
}

/// Calculate a fitted turret's parameters and unscaled typed damage. A turret
/// with no charge compatibility reads raw damage from the module itself.
pub(super) fn turret_parameters(fit: &infinity_dogma::Evaluator, module: &Module, direct_damage: bool) -> ((f64, f64, f64, f64), [f64; 4]) {
    let (m, ch) = (Key::Module(module.id), Key::Charge(module.id));
    let damage = if direct_damage { m } else { ch };
    let raw = ATTR_DAMAGE.map(|id| fit.value(damage, id) * fit.value(m, ATTR_DAMAGE_MULTIPLIER).max(0.0));
    ((fit.value(m, ATTR_MAX_RANGE), fit.value(m, ATTR_FALLOFF),
        fit.value(m, ATTR_TRACKING_SPEED), fit.value(m, ATTR_OPTIMAL_SIG_RADIUS)), raw)
}

pub(super) async fn fire_turret(cx: &Ctx, inputs: &TurretInputs, module: &Module, target: i64, illegal: bool, spool: Option<TurretSpool>, attempt: PreparedCombatAttempt) -> Result<TurretResolution, CallError> {
    let ship_id = cx.ship_id;
    let Some((ship, t)) = cx.world.with(cx.system_id, move |s| Some((s.sampled_ball(ship_id)?, s.sampled_ball(target)?))).await.flatten() else { return Ok(TurretResolution::NotFired) };
    turret_shot(&cx.db, &cx.world, cx.system_id, &ship, &t, Some(cx.char_id), module.type_id, illegal,
        inputs.parameters, inputs.raw, None, spool, attempt).await
}

pub(super) async fn fire_missile(cx: &Ctx, inputs: &MissileInputs, module: &Module, charge: i32, target: i64, illegal: bool, attempt: PreparedCombatAttempt) -> Result<(), CallError> {
    let ship_id = cx.ship_id;
    let Some((ship, t)) = cx.world.with(cx.system_id, move |s| Some((s.sampled_ball(ship_id)?, s.sampled_ball(target)?))).await.flatten() else { return Ok(()) };
    let missile = missile::Missile {
        charge,
        raw: inputs.raw,
        aoe_cloud: inputs.aoe_cloud,
        aoe_velocity: inputs.aoe_velocity,
        drf: inputs.drf,
        velocity: inputs.velocity,
        flight_time_ms: inputs.flight_time_ms,
        weapon: module.type_id,
        illegal,
        dot: inputs.dot,
    };
    missile::launch_missile(cx.db.clone(), cx.world.clone(), cx.system_id, ship, t, cx.char_id, Some(module.id), missile, None, attempt).await
}

/// Launch a no-damage Defender flight using an actor-local target reservation.
pub(super) async fn launch_defender(cx: &Ctx, inputs: &MissileInputs, module: &Module, charge: i32, target_id: i64,
    target_token: crate::space::system::observers::BallToken, attempt: PreparedCombatAttempt) -> Result<(), CallError> {
    let ship_id = cx.ship_id;
    let system_id = cx.system_id;
    let character_id = cx.char_id;
    let module_id = module.id;
    let velocity = inputs.velocity;
    let lifetime = inputs.flight_time_ms;
    if !lifetime.is_finite() || lifetime <= 0.0 {
        super::defenders::release_target(cx, target_id).await;
        return Err(CallError::Internal(anyhow::anyhow!("invalid missile flight time {lifetime}")));
    }
    let sde = cx.world.sde().clone();
    let mut pending_attempt = Some(attempt);
    let result = cx.world.with(system_id, move |s| {
        let Some(source) = s.sampled_ball(ship_id) else {
            s.release_defender_target(target_id);
            if let Some(mut attempt) = pending_attempt.take() { attempt.finish_in_actor(s); }
            return None;
        };
        let Some(target) = s.sampled_ball(target_id) else {
            s.release_defender_target(target_id);
            if let Some(mut attempt) = pending_attempt.take() { attempt.finish_in_actor(s); }
            return None;
        };
        let ball = match missile::build_projectile_ball(&sde, &source, &target, character_id, Some(module_id), charge, velocity) {
            Ok(ball) => ball,
            Err(_) => {
                s.release_defender_target(target_id);
                if let Some(mut attempt) = pending_attempt.take() { attempt.finish_in_actor(s); }
                return None;
            }
        };
        s.launch_defender(ball, target_id, target_token, ship_id, lifetime, move |s, _contact| {
            if let Some(mut attempt) = pending_attempt.take() { attempt.finish_in_actor(s); }
        });
        Some(())
    }).await;
    if result.flatten().is_none() {
        super::defenders::release_target(cx, target_id).await;
    }
    Ok(())
}

/// Execute an actor-owned weapon using the sampled source and its typed inputs.
pub(crate) async fn fire_source(cx: &super::space_source::SourceContext<'_>, attempt: Option<PreparedCombatAttempt>) -> Result<(), CallError> {
    use crate::space::drone::DronePhase;
    if !matches!(cx.phase, DronePhase::Begin) { return Ok(()); }
    let attempt = attempt.ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing admitted combat attempt")))?;
    let source = cx.source.id;
    let target = cx.target.id;
    let guard = cx.guard;
    let sample = || async {
        cx.world.with(cx.system, move |s| {
            if !guard.valid(s) { return None; }
            Some((s.sampled_ball(source)?, s.sampled_ball(target)?))
        }).await.flatten()
    };
    let Some((from, victim)) = sample().await else { return Ok(()) };
    match cx.inputs {
        SourceInputs::Turret(inputs) => {
            turret_shot(cx.db, cx.world, cx.system, &from, &victim, cx.attacker, from.type_id, false,
                inputs.parameters, inputs.raw, Some(cx.guard), None, attempt).await.map(|_| ())
        }
        SourceInputs::Missile(inputs) => {
            let Some(charge) = inputs.charge else {
                let id = cx.effect.id as i32;
                let name = cx.world.sde().dogma.effect(id).and_then(|row| row.name.as_deref()).unwrap_or("unknown");
                return Err(super::unsupported::refusal(Some(id), name, from.type_id));
            };
            let missile = missile::Missile {
                charge,
                raw: inputs.raw,
                aoe_cloud: inputs.aoe_cloud,
                aoe_velocity: inputs.aoe_velocity,
                drf: inputs.drf,
                velocity: inputs.velocity,
                flight_time_ms: inputs.flight_time_ms,
                weapon: from.type_id,
                illegal: false,
                dot: inputs.dot,
            };
            let owner = cx.attacker.unwrap_or(from.owner_id);
            missile::launch_missile(cx.db.clone(), cx.world.clone(), cx.system, from, victim, owner, None, missile, Some(cx.guard), attempt).await
        }
        _ => Err(CallError::Internal(anyhow::anyhow!("weapon source captured without weapon inputs"))),
    }
}


#[cfg(all(test, feature = "tests-effects"))] mod tests;
