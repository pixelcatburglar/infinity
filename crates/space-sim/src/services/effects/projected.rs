//! Snapshot and apply targeted dogma modifiers for in-space sources.
//! Mirrors the projected effects in dogma/pythonEffects and uses SDE modifier
//! rows with effective source Fit values. Operand buffers are captured once and
//! reused; the typed packet crosses the actor boundary behind a shared handle.
//! Lifetime and notifications belong to the system actor; effects with no target
//! modifier rows are not synthesized here.
//! Remote assistance insertion is denied for capital targets with an active Entosis link.
use super::{parameters::{ProjectionInputs, SourceInputs}, projection::Projection, range::range_multiplier, registry::{Effect, EffectFlag}};
use super::space_source::{PreparedCombatAttempt, SourceContext, SourceGuard};
use infinity_core::messages;
use infinity_sde::dogma::Modifier;
use crate::services::{combat::Ctx}; use infinity_service::call::{user_error, CallError};
use infinity_dogma::Key;
use infinity_dogma::scaled;
use crate::space::{dist, World, drone::DronePhase};
use infinity_core::time::seconds_to_ms;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

fn snapshot_rows(fit: &infinity_dogma::Evaluator, key: Key, rows: &[Modifier], values: &mut Vec<(i32, f64, i32)>) {
    for row in rows.iter().filter(|row| row.domain == "targetID") {
        if values.iter().any(|entry| entry.0 == row.modifying) { continue; }
        let source = infinity_sde::dogma::python_effects::projected_interim_source(row.modifying).unwrap_or(row.modifying);
        values.push((row.modifying, fit.modifier_value(key, source), row.op));
    }
}

/// Refill the caller's operand buffers in place, keeping their capacity.
/// Module and charge domains stay separate; an absent charge clears only the
/// charge buffer. Operands keep raw modifier_value results. The resonance
/// floor applies at Fit::value only; range scaling happens at use.
pub(super) fn snapshot(fit: &infinity_dogma::Evaluator, key: Key, effect: &Effect, charge_type: Option<i32>, module_values: &mut Vec<(i32, f64, i32)>, charge_values: &mut Vec<(i32, f64, i32)>) {
    module_values.clear();
    charge_values.clear();
    let sde = fit.sde();
    if let Some(row) = sde.dogma.effect(effect.id as i32) {
        snapshot_rows(fit, key, row.modifiers(), module_values);
    }
    if let (Key::Module(module), Some(charge)) = (key, charge_type) {
        for entry in sde.types.effects(charge) {
            if let Some(row) = sde.dogma.effect(entry.effect_id) {
                snapshot_rows(fit, Key::Charge(module), row.modifiers(), charge_values);
            }
        }
    }
}

fn missing_target() -> CallError {
    user_error(messages::MSG_DENIED_ACTIVATE_TARGET_NOT_PRESENT, vec![])
}

/// A refusal raised inside the projection actor. Fact refusals keep the
/// existing capacity and safety mapping; a service error from the shared
/// offense reservation is returned as that same error.
enum ProjectedRefusal {
    Facts(crate::space::combat_facts::Refusal),
    Call(CallError),
}
impl From<crate::space::combat_facts::Refusal> for ProjectedRefusal {
    fn from(refusal: crate::space::combat_facts::Refusal) -> Self { Self::Facts(refusal) }
}
impl From<CallError> for ProjectedRefusal {
    fn from(error: CallError) -> Self { Self::Call(error) }
}

#[allow(clippy::too_many_arguments)]
async fn insert(world: &Arc<World>, system: i64, source: i64, target: i64, module: i64, source_type: i32, effect: &Effect, duration_ms: f64, inputs: Arc<ProjectionInputs>, guard: Option<SourceGuard>, player: Option<(i64, Arc<AtomicBool>)>, illegal: bool, mut attempt: Option<PreparedCombatAttempt>) -> Result<(Option<i64>, bool), CallError> {
    let kind = effect.kind;
    let effect_id = effect.id as i32;
    let offensive = effect.has(EffectFlag::Offensive);
    let assistance = effect.has(EffectFlag::Assistance);
    let charge_type = inputs.charge_type;
    let optimal = inputs.ranges.optimal;
    let falloff = inputs.ranges.falloff;
    let inserted = world.with(system, move |s| -> Result<Option<(Option<i64>, bool)>, ProjectedRefusal> {
        if let Some((character, generation)) = &player {
            if generation.load(Ordering::Relaxed) || !crate::services::combat::targeting_charges::targets_of(*character).contains(&target) { return Ok(None); }
            let state = crate::services::combat::state();
            if !state.active.get(&module).is_some_and(|active| Arc::ptr_eq(&active.stop, generation)) { return Ok(None); }
        }
        if guard.is_some_and(|guard| !guard.valid(s)) { return Ok(None); }
        if offensive && s.recloning_protected(target, infinity_core::time::filetime_now()) { return Ok(None); }
        if assistance && source != target && crate::space::combat::assistance_blocked(s, target) { return Ok(None); }
        let Some((a, b)) = s.sampled_ball(source).zip(s.sampled_ball(target)) else { return Ok(None) };
        let gap = (dist(a.pos, b.pos) - f64::from(a.radius) - f64::from(b.radius)).max(0.0);
        let strength = range_multiplier(gap, optimal, falloff);
        if strength <= 0.0 { return Ok(None); }
        let scale = |entries: &[(i32, f64, i32)]| entries.iter().map(|&(attr, value, op)| (attr, scaled(value, op, strength))).collect();
        let values = scale(&inputs.module_values);
        let charge_values = scale(&inputs.charge_values);
        let until_ms = if duration_ms < 0.0 { i64::MAX } else {
            s.now_ms().saturating_add(duration_ms as i64).saturating_add(seconds_to_ms(1.0) as i64)
        };
        let mut projection = Projection {
            source_ship: source, source: match guard {
                Some(SourceGuard::Fighter(fence)) => super::projection::ProjectionSource::Fighter { squadron: fence.source, slot: fence.slot },
                _ => super::projection::ProjectionSource::Module(module),
            }, source_type, effect_id, kind, until_ms,
            values, charge_values, charge_type, resistance_attribute: inputs.resistance_attribute, scramble: None,
        };
        if offensive {
            if let Some((character, _)) = player.as_ref() {
                if s.combat_owner(target).is_some_and(|owner| owner > 0 && owner != *character) {
                    if let Some(required) = crate::services::crimewatch::assistance::required_for_effect(s, *character, target, effect_id as i64, illegal) {
                        let level = crate::services::crimewatch::safety::current(*character)?;
                        crate::services::crimewatch::safety::check(level, required)?;
                    }
                }
            }
        }
        let fighter_start = if let Some(SourceGuard::Fighter(fence)) = guard {
            let Some(start) = s.prepare_fighter_effect(fence, duration_ms) else { return Ok(None) };
            Some(start)
        } else { None };
        let plan = match s.combat_owner(source) {
            Some(helper) => crate::services::crimewatch::assistance::prepare_effect_in_actor(s, helper, source, target, effect_id as i64, infinity_core::time::filetime_now())?,
            None => None,
        };
        let owed = if offensive {
            if let Some(token) = attempt.as_mut() { super::weapons::reserve_offense(s, token, target, illegal)? } else { None }
        } else { None };
        if matches!(kind, super::EffectKind::Projected { jamming: super::JammingType::Scramble })
            || matches!(guard, Some(SourceGuard::Fighter(_))) && matches!(kind, super::EffectKind::Projected { jamming: super::JammingType::Disrupt }) {
            let token = attempt.as_mut().ok_or(ProjectedRefusal::Facts(crate::space::combat_facts::Refusal::Invalid))?;
            let facts = token.facts();
            let result = s.accept_projection_scramble(target, &projection, facts);
            if result.is_err() {
                super::weapons::release_offense(s, &facts, owed.as_deref());
                s.finish_combat_attempt(&facts);
            }
            token.disarm();
            projection.scramble = Some(result.map_err(ProjectedRefusal::Facts)?);
        }
        s.upsert_projection(target, projection);
        if let Some(start) = fighter_start { s.commit_fighter_effect(start); }
        if let Some(key) = owed.as_deref() {
            if let Some(token) = attempt.as_mut() { super::weapons::accept_reserved(token, key); }
        }
        if let Some(plan) = plan {
            let applied = plan.apply_in_actor(s);
            crate::services::crimewatch::consequences::finish(s, &plan, applied);
        }
        if offensive { s.drone_attack(source, target); }
        Ok(Some((s.combat_owner(target), s.drone(target).is_some())))
    }).await.ok_or_else(missing_target)?;
    match inserted {
        Ok(value) => value.ok_or_else(missing_target),
        Err(ProjectedRefusal::Call(error)) => Err(error),
        Err(ProjectedRefusal::Facts(crate::space::combat_facts::Refusal::Full)) => Err(crate::services::combat::capacity::refusal(system)),
        Err(ProjectedRefusal::Facts(error @ (crate::space::combat_facts::Refusal::SafetyDenied | crate::space::combat_facts::Refusal::SafetyUnavailable))) => Err(crate::services::combat::damage::fact_refusal(system, error).unwrap_or_else(|| CallError::Internal(anyhow::anyhow!("scramble admission refused: {error:?}")))),
        Err(ProjectedRefusal::Facts(error)) => Err(CallError::Internal(anyhow::anyhow!("scramble admission refused: {error:?}"))),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn apply(cx: &Ctx, inputs: &Arc<ProjectionInputs>, source_module: i64, source_type: i32, effect: &Effect, target: i64, duration_ms: f64, illegal: bool, attempt: Option<PreparedCombatAttempt>) -> Result<(), CallError> {
    let generation = crate::services::combat::state().active.get(&source_module).map(|active| active.stop.clone()).ok_or_else(missing_target)?;
    let (_, _) = insert(&cx.world, cx.system_id, cx.ship_id, target, source_module, source_type, effect, duration_ms, Arc::clone(inputs), None, Some((cx.char_id, generation)), illegal, attempt).await?;
    Ok(())
}

pub(crate) async fn apply_source(cx: &SourceContext<'_>, attempt: Option<PreparedCombatAttempt>) -> Result<(), CallError> {
    if !matches!(cx.phase, DronePhase::Begin) { return Ok(()); }
    let SourceInputs::Projected(inputs) = cx.inputs else {
        return Err(CallError::Internal(anyhow::anyhow!("projected source captured without projection inputs")));
    };
    let mut hostile = None;
    if cx.effect.has(EffectFlag::Offensive) {
        let target_id = cx.target.id;
        if let Some(attacker) = cx.attacker.filter(|attacker| *attacker > 0) {
            let victim = cx.world.with(cx.system, move |s| s.combat_owner(target_id)).await.flatten()
                .filter(|owner| *owner > 0 && *owner != attacker);
            if let Some(victim) = victim {
                let illegal = crate::services::crimewatch::classify(cx.db, cx.world, cx.system, attacker, victim).await?;
                let effect_id = cx.effect.id;
                let required = cx.world.with(cx.system, move |s| {
                    crate::services::crimewatch::assistance::required_for_effect(s, attacker, target_id, effect_id, illegal)
                }).await.unwrap_or(None);
                if let Some(required) = required {
                    let level = crate::services::crimewatch::safety::current(attacker)
                        .map_err(|refusal| crate::services::crimewatch::assistance::safety_error(cx.system, refusal))?;
                    crate::services::crimewatch::safety::check(level, required)
                        .map_err(|refusal| crate::services::crimewatch::assistance::safety_error(cx.system, refusal))?;
                }
                hostile = Some((attacker, victim, illegal));
            }
        }
    }
    let direct_illegal = hostile.map(|(_, _, illegal)| illegal).unwrap_or(false);
    let (victim, _) = insert(cx.world, cx.system, cx.source.id, cx.target.id, cx.module, cx.source.type_id, cx.effect, cx.duration_ms, Arc::clone(inputs), Some(cx.guard), None, direct_illegal, attempt).await?;
    let _ = (victim, hostile);
    Ok(())
}

#[cfg(all(test, feature = "tests-effects"))] mod tests;
