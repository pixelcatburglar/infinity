//! Capacitor effects for NPC and drone sources; values come from the captured
//! typed packet the actor gate produced for this phase.
use super::{capacitor::nos_allowed, parameters::SourceInputs, range::range_multiplier, registry::EffectFlag,
    space_source::{PreparedCombatAttempt, SourceContext, SourceGuard}, EffectKind};
use crate::services::{combat::groups_health::{capacitor_snapshot, drain_exact_guarded, inject_guarded, npc_capacitor_fraction, NpcCapacitorGuard}}; use infinity_service::call::CallError;
use crate::space::{dist, drone::DronePhase};

fn scaled_amount(amount: f64, distance: f64, optimal: f64, falloff: f64) -> f64 {
    if !amount.is_finite() { return 0.0; }
    amount.max(0.0) * range_multiplier(distance, optimal, falloff)
}
pub(crate) fn in_range(distance: f64, optimal: f64, falloff: f64) -> bool {
    range_multiplier(distance, optimal, falloff) > 0.0
}

pub(crate) async fn apply_source(cx: &SourceContext<'_>, attempt: Option<PreparedCombatAttempt>) -> Result<(), CallError> {
    if !matches!(cx.phase, DronePhase::Begin) { return Ok(()); }
    let SourceInputs::Capacitor(inputs) = cx.inputs else {
        return Err(CallError::Internal(anyhow::anyhow!("capacitor source captured without capacitor inputs")));
    };
    let optimal = inputs.ranges.optimal;
    let falloff = inputs.ranges.falloff;
    let amount = inputs.amount;
    let nos_override = inputs.nos_override;
    let distance = (dist(cx.source.pos, cx.target.pos) - f64::from(cx.source.radius) - f64::from(cx.target.radius)).max(0.0);
    let guard = NpcCapacitorGuard::Attack {
        source: cx.source.id, target: cx.target.id, source_guard: Some(cx.guard), player: None,
        optimal, falloff, effect_id: cx.effect.id,
    };
    // A player-owned drone's hostile capacitor cycle checks the owner's
    // published preference before the operation; an NPC source is unaffected.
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
    let offense = attempt.map(|attempt| (attempt, hostile.as_ref().map(|(_, _, illegal)| *illegal).unwrap_or(false)));
    let mut admitted_owner = None;
    match cx.effect.kind {
        EffectKind::Neutralizer => {
            let amount = scaled_amount(amount, distance, optimal, falloff);
            admitted_owner = drain_exact_guarded(cx.db, cx.world, cx.system, cx.target.id, amount, inputs.resistance_attribute, guard, offense).await?;
        }
        EffectKind::Nosferatu => {
            let Some(source) = capacitor_snapshot(cx.db, cx.world, cx.system, cx.source.id).await? else { return Ok(()) };
            let Some(target) = capacitor_snapshot(cx.db, cx.world, cx.system, cx.target.id).await? else { return Ok(()) };
            if nos_allowed(source.level, source.capacity, target.level, target.capacity, nos_override) {
                let amount = scaled_amount(amount, distance, optimal, falloff);
                if let Some((drained, owner)) = drain_exact_guarded(cx.db, cx.world, cx.system, cx.target.id, amount, inputs.resistance_attribute, guard.clone(), offense).await? {
                    admitted_owner = Some((drained, owner));
                    inject_guarded(cx.db, cx.world, cx.system, cx.source.id, drained, None, guard).await?;
                }
            }
        }
        EffectKind::CapTransfer => {
            let (target, distance, guard) = match cx.guard {
                SourceGuard::Fighter(_) => {
                    return Err(super::unsupported::refusal(Some(cx.effect.id as i32), "fighter capacitor transfer", cx.source.type_id));
                }
                SourceGuard::Npc { source, target: hostile, generation } => {
                    let sde = cx.world.sde().clone();
                    let Some((source_ball, target)) = cx.world.with(cx.system, move |s| {
                        if !s.npc_projection_valid(source, hostile, generation) { return None; }
                        let target = s.assist_target(source, |me, candidate| {
                            let distance = (dist(me.pos, candidate.pos) - f64::from(me.radius) - f64::from(candidate.radius)).max(0.0);
                            if !in_range(distance, optimal, falloff) { return None; }
                            npc_capacitor_fraction(&sde, candidate).filter(|fraction| *fraction < 1.0)
                        })?;
                        Some((s.sampled_ball(source)?, target))
                    }).await.flatten() else { return Ok(()) };
                    let distance = (dist(source_ball.pos, target.pos) - f64::from(source_ball.radius) - f64::from(target.radius)).max(0.0);
                    (target.id, distance, NpcCapacitorGuard::Assistance { source, hostile, target: target.id, generation, optimal, falloff })
                }
                SourceGuard::Drone { source, target, generation } => {
                    let Some(owner) = cx.attacker else { return Ok(()) };
                    (target, distance, NpcCapacitorGuard::DroneAssistance { source, target, generation, optimal, falloff, owner })
                }
            };
            let amount = scaled_amount(amount, distance, optimal, falloff);
            inject_guarded(cx.db, cx.world, cx.system, target, amount, inputs.resistance_attribute, guard).await?;
        }
        _ => unreachable!("not a capacitor effect"),
    }
    let _ = admitted_owner;
    Ok(())
}

#[cfg(all(test, feature = "tests-effects"))] mod tests;
