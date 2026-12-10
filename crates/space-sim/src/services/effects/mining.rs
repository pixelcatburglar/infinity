//! Mining effect validation, animations and yield phase.
//! Client dogma mining effects use the cycle-start fit when extracting ore.
//! Rock identity is system-owned; storage and depletion are owned by services/mining.
//! Effect animations are published through the system's ordered scene channel.
//! Initial starts and delivered cycles enter the actor's retained checkpoint
//! counters; repeats never journal a new event or invoke Lua themselves.
use std::future::Future;
use crate::services::effects::projection::ProjectionSource;
use super::lifecycle::{Cycle, CycleOutcome, Module};
use super::parameters::MasterPacket;
use super::registry::EffectFlag;
use infinity_core::consts::{dogma::ATTR_MAX_RANGE, dogma::EFFECT_MINING_CLOUDS};
use infinity_core::messages;
use crate::services::{combat::{Ctx, targeting_charges::targets_of}}; use infinity_service::call::{user_error, CallError};
use infinity_dogma::Key;
use crate::space::{dist, metres_to_km, FxModule, System, system::presentation::{FxRetention, ModuleFx}};
use marshal::Value;
use tracing::warn;

fn guid(id: i64) -> &'static str {
    if id == EFFECT_MINING_CLOUDS as i64 { "effects.CloudMining" } else { "effects.Mining" }
}

pub(super) fn validate(cx: &Ctx, fit: &infinity_dogma::Evaluator, module: &Module, target: Option<i64>) -> impl Future<Output = Result<(), CallError>> + Send + use<> {
    let cx = cx.clone();
    let range = fit.value(Key::Module(module.id), ATTR_MAX_RANGE);
    async move {
        let Some(t) = target.filter(|t| targets_of(cx.char_id).contains(t)) else {
            return Err(user_error(messages::MSG_DENIED_ACTIVATE_TARGET_NOT_PRESENT, vec![]));
        };
        let ship = cx.ship_id;
        let (valid, gap) = cx.world.with(cx.system_id, move |s| {
            let valid = s.rock_type(t).is_some();
            let gap = s.ball(ship).zip(s.ball(t)).map(|(a, b)| dist(a.position_at(s.now_ms()), b.position_at(s.now_ms())) - a.radius as f64 - b.radius as f64);
            (valid, gap)
        }).await.unwrap_or((false, None));
        if !valid {
            return Err(user_error(messages::MSG_CUSTOM_NOTIFY, vec![("notify".into(), Value::unicode(messages::MINING_MODULE_TARGET_INVALID))]));
        }
        if gap.is_none_or(|g| g > range) {
            return Err(user_error(messages::MSG_CUSTOM_NOTIFY, vec![("notify".into(), Value::unicode(messages::mining_range(metres_to_km(range))))]));
        }
        Ok(())
    }
}

pub(super) async fn start(cx: &Ctx, cycle: &Cycle) -> CycleOutcome {
    if let Some(rock) = cycle.target {
        if !targets_of(cx.char_id).contains(&rock) { return CycleOutcome::Stop("target lost"); }
        if cycle.cycles == 0 {
            if cycle.effect.id != i64::from(EFFECT_MINING_CLOUDS) {
                let (character, ship, module) = (cx.char_id, cx.ship_id, cycle.modules[0].id);
                if !cx.world.with(cx.system_id, move |s| {
                    let asteroid = s.rock_type(rock).and_then(|id| s.sde()?.types.get(id)?.category_id)
                        == Some(infinity_core::consts::CATEGORY_ASTEROID);
                    if !asteroid { return Ok(()); }
                    s.reserve_mining_fact(character, ship, module)?;
                    s.record_mining_fact(character, ship, module, true, true, infinity_core::time::filetime_now());
                    Ok::<_, crate::space::combat_facts::Refusal>(())
                }).await.is_some_and(|result| result.is_ok()) {
                    return CycleOutcome::Stop("mining progress capacity");
                }
            }
            let modules = cycle.modules.clone();
            let (master, generation, duration, repeat, guid, is_offensive) = (cycle.modules[0].id, cycle.stop.clone(), cycle.duration_ms, cycle.repeat, guid(cycle.effect.id).to_owned(), cycle.effect.has(EffectFlag::Offensive));
            cx.world.post(cx.system_id, move |s| {
                for m in &modules {
                    s.publish_module_fx(ProjectionSource::Module(master), &generation, ModuleFx {
                        module: FxModule::Item { item: Some(m.id), type_id: m.type_id },
                        guid: guid.clone(),
                        charge: None,
                        offensive: is_offensive,
                        duration_ms: duration,
                        repeat,
                        graphic_info: Value::None,
                    }, true, FxRetention::Current);
                }
            });
        }
    }
    CycleOutcome::Continue
}

fn extraction_outcome(extraction: crate::services::mining::Extraction) -> CycleOutcome {
    let reason = if extraction.error.is_some() { "mining failed" } else { "mining finished" };
    if extraction.repeat { CycleOutcome::Continue }
    else if let Some(outcome) = extraction.outcome { CycleOutcome::Ended { reason, outcome } }
    else { CycleOutcome::Stop(reason) }
}

pub(super) async fn end(cx: &Ctx, cycle: &mut Cycle) -> CycleOutcome {
    let Some(rock) = cycle.target else { return CycleOutcome::Continue };
    let master = cycle.modules[0].id;
    let packet = cycle.inputs.frame.as_mut().map(|frame| std::mem::replace(&mut frame.packet, MasterPacket::None));
    let Some(MasterPacket::Mining(inputs)) = packet else {
        warn!(target: "infinity_server::services::effects::mining", "mining {master}: end without captured mining inputs");
        return CycleOutcome::Stop("mining failed");
    };
    match crate::services::mining::extract(&cx.db, &cx.world, &cx.notify, cx.char_id, cx.ship_id, cx.system_id, inputs, master, cycle.modules[0].type_id, cycle.modules[0].flag, rock).await {
        Ok(extraction) => {
            if let Some(e) = &extraction.error {
                warn!(target: "infinity_server::services::effects::mining", "mining {master}: {}", match e { CallError::Internal(e) => format!("{e:#}"), CallError::User { msg, .. } => msg.clone() });
            }
            extraction_outcome(extraction)
        }
        Err(e) => {
            warn!(target: "infinity_server::services::effects::mining", "mining {master}: {}", match e { CallError::Internal(e) => format!("{e:#}"), CallError::User { msg, .. } => msg });
            CycleOutcome::Stop("mining failed")
        }
    }
}

pub(super) fn stop(s: &mut System, _cx: &Ctx, cycle: &Cycle) {
    s.retire_fx_activation(ProjectionSource::Module(cycle.modules[0].id), &cycle.stop);
}

#[cfg(all(test, feature = "tests-effects"))] mod tests;
