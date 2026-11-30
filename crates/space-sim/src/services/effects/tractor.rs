//! Tractor beam cycles for wrecks and cargo containers.
//! Destiny FOLLOW and movement restoration are owned by the system actor; target
//! existence, group and positioning are read from actor balls and the SDE, so
//! transient actor-owned wrecks tract identically to persistent ones. Loot-right
//! restrictions are not modelled, matching the inventory service's existing
//! access policy. Tractor beams follow to surface contact; the client supplies
//! no stand-off distance. Effect animations are published through the system's
//! ordered scene channel.
use std::future::Future;
use crate::services::effects::projection::ProjectionSource;
use super::{lifecycle::{cycle_subject_valid, source_subject_current, Cycle, CycleOutcome, Module}, parameters::MasterPacket, registry::{Effect, EffectAttribute, EffectFlag}};
use infinity_core::consts::{dogma::ATTR_MAX_RANGE, CARGO_CONTAINER_GROUPS, GROUP_WRECK};
use infinity_core::messages;
use crate::services::{combat::{Ctx, targeting_charges::targets_of}}; use infinity_service::call::{user_error, CallError};
use infinity_dogma::Key;
use crate::space::{dist, FxModule, System, MODE_WARP, system::presentation::{FxRetention, ModuleFx}};
use marshal::Value;


fn container_group(group: i64) -> bool {
    group == i64::from(GROUP_WRECK) || i32::try_from(group).ok().is_some_and(|id| CARGO_CONTAINER_GROUPS.contains(&id))
}

fn in_range(s: &System, source: i64, target: i64, range: f64) -> bool {
    if !range.is_finite() || range < 0.0 || source == target { return false; }
    let Some((a, b)) = s.sampled_ball(source).zip(s.sampled_ball(target)) else { return false; };
    a.mode != MODE_WARP && b.mode != MODE_WARP && (dist(a.pos, b.pos) - f64::from(a.radius) - f64::from(b.radius)).max(0.0) <= range
}


pub(super) fn range(fit: &infinity_dogma::Evaluator, module: &Module, effect: &Effect) -> f64 {
    fit.value(Key::Module(module.id), effect.attribute(EffectAttribute::Range).unwrap_or(ATTR_MAX_RANGE))
}

pub(super) fn validate(cx: &Ctx, fit: &infinity_dogma::Evaluator, module: &Module, effect: &Effect, target: Option<i64>) -> impl Future<Output = Result<(), CallError>> + Send + use<> {
    let cx = cx.clone();
    let range = range(fit, module, effect);
    async move {
        let refuse = || user_error(messages::MSG_DENIED_ACTIVATE_TARGET_NOT_PRESENT, vec![]);
        let target = target.filter(|id| targets_of(cx.char_id).contains(id)).ok_or_else(refuse)?;
        let (source, character) = (cx.ship_id, cx.char_id);
        let sde = cx.world.sde().clone();
        let valid = cx.world.with(cx.system_id, move |s| {
            s.sampled_ball(target)
                .is_some_and(|ball| sde.types.get(ball.type_id).and_then(|t| t.group_id).is_some_and(|g| container_group(i64::from(g))))
                && s.visible_to(character, target)
                && in_range(s, source, target, range)
        }).await.unwrap_or(false);
        if !valid { return Err(refuse()); }
        Ok(())
    }
}

pub(super) async fn start(cx: &Ctx, cycle: &mut Cycle) -> Result<CycleOutcome, CallError> {
    if !cycle_subject_valid(cycle).await { return Ok(CycleOutcome::Stop("target lost")); }
    let Some(MasterPacket::Tractor(inputs)) = cycle.inputs.frame.as_ref().map(|frame| &frame.packet) else {
        return Err(CallError::Internal(anyhow::anyhow!("tractor cycle captured without tractor inputs")));
    };
    let (range, velocity) = (inputs.range, inputs.velocity);
    let Some(target) = cycle.target.filter(|id| targets_of(cx.char_id).contains(id)) else {
        return Ok(super::lifecycle::target_loss(cycle).await);
    };
    let source = cx.ship_id;
    let sde = cx.world.sde().clone();
    let character = cx.char_id;
    let present = cx.world.with(cx.system_id, move |s| {
        s.sampled_ball(target)
            .is_some_and(|ball| sde.types.get(ball.type_id).and_then(|t| t.group_id).is_some_and(|g| container_group(i64::from(g))))
            && s.visible_to(character, target)
            && in_range(s, source, target, range)
    }).await.unwrap_or(false);
    if !present { return Ok(super::lifecycle::target_loss(cycle).await); }
    if !velocity.is_finite() || velocity <= 0.0 { return Ok(CycleOutcome::Stop("invalid tractor velocity")); }
    if cycle.cycles == 0 {
        let Some(membership) = cycle.source_membership else { return Ok(CycleOutcome::Stop("target lost")) };
        let (master, generation, module, effect_id) =
            (cycle.modules[0].id, cycle.stop.clone(), cycle.modules[0].clone(), cycle.presented_effect);
        let modules = cycle.modules.clone();
        let guid = cycle.effect.guid.as_deref().and_then(|g| g.split(',').next()).map(str::to_owned);
        let sde = cx.world.sde().clone();
        let (duration, repeat, offensive) = (cycle.duration_ms, cycle.repeat, cycle.effect.has(EffectFlag::Offensive));
        let accepted = cx.world.with(cx.system_id, move |s| {
            let target_ok = s.sampled_ball(target)
                .is_some_and(|ball| sde.types.get(ball.type_id).and_then(|t| t.group_id).is_some_and(|g| container_group(i64::from(g))))
                && s.visible_to(character, target)
                && in_range(s, source, target, range);
            if !target_ok || !source_subject_current(s, source, character, membership, &module, effect_id, &generation)
                || !targets_of(character).contains(&target) { return false; }
            if !s.begin_tractor(target, master, generation.clone(), velocity, 0.0, source) { return false; }
            if let Some(guid) = guid {
                for m in &modules {
                    s.publish_module_fx(ProjectionSource::Module(master), &generation, ModuleFx {
                        module: FxModule::Item { item: Some(m.id), type_id: m.type_id },
                        guid: guid.clone(), charge: None, offensive,
                        duration_ms: duration, repeat, graphic_info: Value::None,
                    }, true, FxRetention::Current);
                }
            }
            true
        }).await.unwrap_or(false);
        if !accepted { return Ok(CycleOutcome::Stop("tractor unavailable")); }
    }
    Ok(CycleOutcome::Continue)
}

pub(super) fn stop(s: &mut System, _cx: &Ctx, cycle: &Cycle) {
    if let Some(target) = cycle.target { s.end_tractor(target, cycle.modules[0].id, &cycle.stop); }
    s.retire_fx_activation(ProjectionSource::Module(cycle.modules[0].id), &cycle.stop);
}

#[cfg(all(test, feature = "tests-effects"))] mod tests;
