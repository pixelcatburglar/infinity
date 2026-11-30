//! Fighter propulsion, evasion and micro jump adapters. Self modifiers use the
//! same typed projection/effective-fit rebase as incoming effects. Micro jumps
//! spool on actor timers and use the shared blocker and queued relocation; a
//! selected point steers alignment rather than replacing the jump distance.

use std::sync::Arc;
use infinity_core::consts::dogma::{EFFECT_EXCLUDED_6441, EFFECT_EXCLUDED_6442};
use crate::{db::Db, services::{effects::{self, projection::{Projection, ProjectionSource}}}, space::World}; use infinity_service::call::CallError;
use crate::space::fighters::abilities::{Order, Target};
use infinity_sde::dogma::python_effects::fighters as operands;

pub(super) async fn apply(_db: &Db, world: &Arc<World>, system: i64, order: Order) -> Result<bool, CallError> {
    let fence = order.fence;
    let effect_id = order.spec().effect_id;
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let accepted = world.with(system, move |s| {
        if !fence.valid(s) { return false; }
        if matches!(order.target, Target::Point(point) if !s.fighter_point_aligned(fence.source, point)) { return false; }
        let Some(effect) = s.sde().and_then(|sde| effects::registry::fighter(sde, effect_id)) else { return false };
        let Some(duration) = super::abilities::duration(s, &order) else { return false };
        let mwd_blocked = effect_id == EFFECT_EXCLUDED_6441 && s.fighter_mwd_blocked(fence.source);
        let Some((inputs, blocked, distance)) = s.with_combat_fit(fence.source, |fit, key, _| (
            effects::parameters::projection(&fit.dogma, key, &effect, None),
            if effect_id == EFFECT_EXCLUDED_6442 { effects::mjd::ship_blocked(&fit.dogma, key) }
                else { mwd_blocked },
            fit.dogma.value(key, operands::MICROJUMP_DISTANCE),
        )) else { return false };
        if blocked || effect_id == EFFECT_EXCLUDED_6442 && (!distance.is_finite() || distance <= 0.0) { return false; }
        let Some(source_type) = s.ball(fence.source).map(|ball| ball.type_id) else { return false };
        let Some(start) = s.prepare_fighter_effect(fence, duration) else { return false };
        s.upsert_projection(fence.source, Projection {
            source_ship: fence.source, source: ProjectionSource::Fighter { squadron: fence.source, slot: fence.slot },
            source_type, effect_id, kind: effect.kind,
            until_ms: s.now_ms().saturating_add(duration as i64),
            values: inputs.module_values.into_iter().map(|(attribute, value, _)| (attribute, value)).collect(),
            charge_values: Vec::new(), charge_type: None, resistance_attribute: None, scramble: None,
        });
        s.commit_fighter_effect(start);
        if effect_id != EFFECT_EXCLUDED_6442 { return true; }
        s.schedule(duration as u64, move |s| {
            if !fence.valid(s) { let _ = sender.send(false); return; }
            if matches!(order.target, Target::Point(point) if !s.fighter_point_aligned(fence.source, point)) {
                let _ = sender.send(false);
                return;
            }
            let valid = s.with_combat_fit(fence.source, |fit, key, _| !effects::mjd::ship_blocked(&fit.dogma, key)).unwrap_or(false);
            let Some(heading) = s.heading(fence.source) else { let _ = sender.send(false); return };
            if !valid { let _ = sender.send(false); return; }
            let displacement = crate::space::scale(heading, distance);
            effects::mjd::queue_jump(s, fence.source, displacement, order.stop, fence.membership, effects::mjd::JumpMode::Strict,
                move |ball, s| fence.valid_body(s, ball), move |applied| { let _ = sender.send(applied); });
        });
        true
    }).await.unwrap_or(false);
    if !accepted || effect_id != EFFECT_EXCLUDED_6442 { return Ok(accepted); }
    let jumped = receiver.await.unwrap_or(false);
    world.with(system, move |s| s.stop_fighter_order(fence)).await;
    Ok(jumped)
}
