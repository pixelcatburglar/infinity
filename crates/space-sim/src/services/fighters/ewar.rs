//! Fighter web, disruption, tackle, ECM and neutralization adapters. Effective
//! fighter operands feed the existing projected, jammer and capacitor engines.
//! Living members contribute summed ECM strength and bounded web/tackle speed
//! penalties; point strength and neutralization retain their declared scope.
//! Probabilities, target defense, safety and native receipts are not duplicated.

use std::sync::Arc;
use infinity_core::consts::dogma::*;
use crate::{db::Db, services::{effects::{self, parameters::{SourceInputs, EcmInputs, CapacitorInputs, Ranges}, space_source::{SourceContext, SourceGuard}}}, space::{World, drone::DronePhase}}; use infinity_service::call::CallError;
use crate::space::fighters::abilities::Order;
use infinity_sde::dogma::python_effects::fighters as operands;

pub(super) async fn apply(db: &Db, world: &Arc<World>, system: i64, order: Order) -> Result<bool, CallError> {
    let fence = order.fence;
    let effect_id = order.spec().effect_id;
    let profile = operands::profile(effect_id).ok_or_else(super::abilities::refuse)?;
    let effect = effects::registry::fighter(world.sde(), effect_id).ok_or_else(super::abilities::refuse)?;
    let captured_effect = effect.clone();
    let captured = world.with(system, move |s| {
        if !fence.valid(s) { return None; }
        let (target, _) = fence.target?;
        let from = s.sampled_ball(fence.source)?;
        let victim = s.sampled_ball(target)?;
        let count = s.installed_squadron(fence.source)?.0.live() as f64;
        // Web and tackle speed operands are per member; disruption points are
        // already squadron-scoped. Aggregate before native range/stacking.
        let speed_operand = if matches!(effect_id, EFFECT_EXCLUDED_6435 | EFFECT_EXCLUDED_6464) {
            Some(s.sde()?.dogma.effect(effect_id)?.modifiers().iter()
                .find(|row| row.modified == ATTR_MAX_VELOCITY)?.modifying)
        } else { None };
        let (duration, inputs) = s.with_combat_fit(fence.source, |fit, key, _| {
            let duration = fit.dogma.value(key, profile.duration);
            let ranges = Ranges {
                optimal: profile.optimal.map_or(0.0, |attribute| fit.dogma.value(key, attribute)),
                falloff: profile.falloff.map_or(0.0, |attribute| fit.dogma.value(key, attribute)),
            };
            let resistance_attribute = match profile.resistance {
                Some(attribute) => operands::pointer(fit.dogma.value(key, attribute)).ok()?,
                None => None,
            };
            let inputs = match effect_id {
                EFFECT_EXCLUDED_6437 => SourceInputs::Ecm(EcmInputs {
                    source_type: Some(from.type_id), ranges,
                    strengths: operands::ECM_STRENGTH.map(|attribute| fit.dogma.value(key, attribute) * count),
                    duration_ms: duration, projection_revision: None, owner_projection: None,
                    resistance_attribute,
                }),
                EFFECT_EXCLUDED_6434 => SourceInputs::Capacitor(CapacitorInputs {
                    ranges, amount: fit.dogma.value(key, operands::NEUT_AMOUNT), nos_override: false,
                    resistance_attribute,
                }),
                _ => {
                    let mut inputs = effects::parameters::projection(&fit.dogma, key, &captured_effect, None);
                    inputs.ranges = ranges;
                    inputs.resistance_attribute = resistance_attribute;
                    if let Some(speed_operand) = speed_operand {
                        for (attribute, value, _) in &mut inputs.module_values {
                            if *attribute == speed_operand { *value = (*value * count).max(-100.0); }
                        }
                    }
                    SourceInputs::Projected(Arc::new(inputs))
                }
            };
            Some((duration, inputs))
        }).flatten()?;
        (duration.is_finite() && duration > 0.0).then_some((from, victim, duration, inputs))
    }).await.flatten().ok_or_else(super::abilities::refuse)?;
    let (source, target, duration_ms, inputs) = captured;
    let attempt = super::abilities::attempt(world, system, fence, effect_id).await?;
    let context = SourceContext {
        db, world, system, source: &source, target: &target, module: fence.source,
        effect: &effect, duration_ms, inputs: &inputs, guard: SourceGuard::Fighter(fence),
        attacker: Some(fence.owner), drone: None, phase: DronePhase::Begin,
    };
    match effect_id {
        EFFECT_EXCLUDED_6437 => effects::ecm::apply_source(&context, Some(attempt)).await?,
        EFFECT_EXCLUDED_6434 => effects::npc_capacitor::apply_source(&context, Some(attempt)).await?,
        _ => effects::projected::apply_source(&context, Some(attempt)).await?,
    }
    // The shared native engine sets this only after its actual accepted turn.
    // A generic `Ok(())` from a stale early return is not an expenditure receipt.
    Ok(world.with(system, move |s| s.fighter_order(fence).is_some_and(|order| order.cycle_started)).await.unwrap_or(false))
}
