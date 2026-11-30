//! Capacitor boosters, neutralizers, nosferatu and remote transfers.
//! Mirrors dogma/const.py and client dogma activation: fitted attributes and SDE
//! effect metadata determine amounts and falloff. Cycles consume the typed packet
//! captured from the resident fit; a database fit is only read by cold validation.
//! Accepted player assistance propagates remaining Crimewatch deadlines;
//! NPC assistance remains unaffected.
use std::future::Future;
use super::lifecycle::{Cycle, CycleOutcome, Module};
use super::registry::{Effect, EffectFlag};
use super::{parameters::{MasterPacket, MemberInputs}, range::range_multiplier, weapons::consume_charge, EffectKind};
use infinity_core::consts::{CATEGORY_DRONE, CATEGORY_ENTITY, CATEGORY_SHIP};
use infinity_core::messages;
use crate::services::combat::{Ctx, groups_health::{capacitor_snapshot, drain_exact_guarded, inject, inject_guarded, NpcCapacitorGuard}, targeting_charges::targets_of};
use infinity_service::call::{user_error, CallError};
use crate::space::{dist, MODE_WARP};
use marshal::Value;

/// Client UserError type-ID substitution tag.
const UE_TYPEID: i64 = 4;

fn target_error() -> CallError {
    user_error(messages::MSG_DENIED_ACTIVATE_TARGET_NOT_PRESENT, vec![])
}

/// Sample both balls together so the falloff uses one actor-time position.
pub(super) async fn target_distance(cx: &Ctx, target: Option<i64>) -> Result<(f64, bool), CallError> {
    let target = target.filter(|&id| id != cx.ship_id && targets_of(cx.char_id).contains(&id)).ok_or_else(target_error)?;
    let source = cx.ship_id;
    let Some((ship, victim, npc, drone)) = cx.world.with(cx.system_id, move |s| Some((s.sampled_ball(source)?, s.sampled_ball(target)?, s.is_npc(target), s.drone(target).is_some()))).await.flatten() else {
        return Err(target_error());
    };
    if ship.mode == MODE_WARP || victim.mode == MODE_WARP {
        return Err(user_error(messages::MSG_DENIED_ACTIVATE_IN_WARP, vec![]));
    }
    let category = cx.world.sde().types.get(victim.type_id).and_then(|t| t.category_id);
    if category != Some(CATEGORY_SHIP) && category != Some(CATEGORY_DRONE) && !(category == Some(CATEGORY_ENTITY) && npc) { return Err(target_error()); }
    Ok(((dist(ship.pos, victim.pos) - f64::from(ship.radius) - f64::from(victim.radius)).max(0.0), drone))
}

pub(super) fn validate(cx: &Ctx, module: &Module, effect: &Effect, target: Option<i64>) -> impl Future<Output = Result<(), CallError>> + Send + use<> {
    let cx = cx.clone();
    let module = module.clone();
    let kind = effect.kind;
    async move {
        if kind == EffectKind::CapBooster {
            let ship = cx.ship_id;
            let module_id = module.id;
            let (mode, charged) = cx.world.with(cx.system_id, move |s| {
                (s.ball(ship).map(|b| b.mode), s.loaded_effective(ship, module_id))
            }).await.unwrap_or((None, None));
            let Some(mode) = mode else { return Err(target_error()) };
            if mode == MODE_WARP { return Err(user_error(messages::MSG_DENIED_ACTIVATE_IN_WARP, vec![])); }
            if charged.is_none_or(|(_, _, quantity, pending)| quantity <= 0 || pending) {
                return Err(user_error(messages::MSG_NO_CHARGES, vec![("launcher".into(), Value::tuple([Value::Int(UE_TYPEID), Value::Int(i64::from(module.type_id))]))]));
            }
        } else {
            target_distance(&cx, target).await?;
        }
        Ok(())
    }
}

pub(super) fn nos_allowed(source_level: f64, source_capacity: f64, target_level: f64, target_capacity: f64, override_enabled: bool) -> bool {
    override_enabled || (source_capacity > 0.0 && target_capacity > 0.0 && target_level / target_capacity > source_level / source_capacity)
}

pub(super) async fn start(cx: &Ctx, cycle: &mut Cycle) -> Result<CycleOutcome, CallError> {
    let module = &cycle.modules[0];
    let Some(MasterPacket::Capacitor(packet)) = cycle.inputs.frame.as_ref().map(|frame| &frame.packet) else {
        return Err(CallError::Internal(anyhow::anyhow!("capacitor cycle captured without capacitor inputs")));
    };
    let (optimal, falloff) = (packet.ranges.optimal, packet.ranges.falloff);
    let (amount, nos_override, resistance_attribute) = (packet.amount, packet.nos_override, packet.resistance_attribute);
    if cycle.effect.kind == EffectKind::CapBooster {
        let ship = cx.ship_id;
        if cx.world.with(cx.system_id, move |s| s.ball(ship).is_some_and(|b| b.mode != MODE_WARP)).await != Some(true) {
            return Ok(CycleOutcome::Stop("source lost or in warp"));
        }
        let amount = amount.max(0.0);
        let (permit, token) = cycle.inputs.members.first_mut().map_or((None, None), MemberInputs::take_charge);
        let Some(charge) = consume_charge(cx, permit, token).await else { return Ok(CycleOutcome::Stop("out of charges")); };
        cycle.charge_type = Some(charge);
        inject(&cx.db, &cx.world, cx.system_id, cx.ship_id, amount).await?;
        return Ok(CycleOutcome::Continue);
    }
    let (distance, _) = match target_distance(cx, cycle.target).await {
        Ok(distance) => distance,
        Err(CallError::User { .. }) => return Ok(super::lifecycle::target_loss(cycle).await),
        Err(error) => return Err(error),
    };
    let target = cycle.target.expect("validated target");
    let scale = range_multiplier(distance, optimal, falloff);
    let effect_id = cycle.effect.id;
    let offensive = cycle.effect.has(EffectFlag::Offensive);
    let guard = NpcCapacitorGuard::Attack {
        source: cx.ship_id, target, source_guard: None,
        player: Some((cx.char_id, module.id, cycle.stop.clone())), optimal, falloff,
        effect_id,
    };
    let attempt = if offensive {
        let Some(attempt) = cycle.inputs.members.first_mut()
            .and_then(super::parameters::MemberInputs::take_pre_cost) else {
            return Ok(CycleOutcome::Stop("activation lost"));
        };
        Some(attempt)
    } else { None };
    let offense = attempt.map(|attempt| (attempt, cycle.illegal));
    match cycle.effect.kind {
        EffectKind::Neutralizer => {
            let amount = amount.max(0.0) * scale;
            drain_exact_guarded(&cx.db, &cx.world, cx.system_id, target, amount, resistance_attribute, guard, offense).await?;
        }
        EffectKind::Nosferatu => {
            let Some(source) = capacitor_snapshot(&cx.db, &cx.world, cx.system_id, cx.ship_id).await? else { return Ok(CycleOutcome::Stop("source lost")); };
            let Some(victim) = capacitor_snapshot(&cx.db, &cx.world, cx.system_id, target).await? else { return Ok(super::lifecycle::target_loss(cycle).await); };
            if nos_allowed(source.level, source.capacity, victim.level, victim.capacity, nos_override) {
                let amount = amount.max(0.0) * scale;
                if let Some((drained, _)) = drain_exact_guarded(&cx.db, &cx.world, cx.system_id, target, amount, resistance_attribute, guard, offense).await? {
                    inject(&cx.db, &cx.world, cx.system_id, cx.ship_id, drained).await?;
                }
            }
        }
        EffectKind::CapTransfer => {
            let amount = amount.max(0.0) * scale;
            inject_guarded(&cx.db, &cx.world, cx.system_id, target, amount, resistance_attribute, guard).await?;
        }
        _ => unreachable!("not a capacitor effect"),
    }
    Ok(CycleOutcome::Continue)
}

#[cfg(all(test, feature = "tests-effects"))] mod tests;
