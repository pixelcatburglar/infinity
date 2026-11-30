//! Fighter bomb launch through the shared damageable straight-flight bomb and
//! area terminal. Type and flight operands come from the effective real bomb
//! type pointer; one terminal applies signature-scaled damage once per ball.

use std::sync::Arc;
use infinity_core::consts::dogma::{ATTR_MAX_VELOCITY, ATTR_EXPLOSION_DELAY, ATTR_EMP_FIELD_RANGE, ATTR_AOE_CLOUD_SIZE};
use crate::{db::Db, services::{combat::ATTR_DAMAGE, effects::{bombs, aoe}}, space::World}; use infinity_service::call::CallError;
use infinity_dogma::SourceScope;
use crate::space::fighters::abilities::Order;
use infinity_sde::dogma::python_effects::fighters as operands;

pub(super) async fn launch(db: &Db, world: &Arc<World>, system: i64, order: Order) -> Result<bool, CallError> {
    let fence = order.fence;
    let effect = order.spec().effect_id;
    let mut attempt = super::abilities::attempt(world, system, fence, effect).await?;
    let db = db.clone();
    let flight_world = world.clone();
    world.with(system, move |s| {
        if !fence.valid(s) { return false; }
        if matches!(order.target, crate::space::fighters::abilities::Target::Point(point)
            if !s.fighter_point_aligned(fence.source, point)) { return false; }
        let Some(duration) = super::abilities::duration(s, &order) else { return false };
        let Some((bomb_type, velocity, delay, radius, cloud, raw)) = s.with_combat_fit(fence.source, |fit, key, _| {
            let ty = operands::pointer(fit.dogma.value(key, operands::BOMB_TYPE)).ok()??;
            let value = |attribute| fit.dogma.charge_value(0, ty, attribute, SourceScope::All);
            Some((ty, value(ATTR_MAX_VELOCITY), value(ATTR_EXPLOSION_DELAY), value(ATTR_EMP_FIELD_RANGE),
                value(ATTR_AOE_CLOUD_SIZE), ATTR_DAMAGE.map(value)))
        }).flatten() else { return false };
        if !velocity.is_finite() || velocity <= 0.0 || !delay.is_finite() || delay < 0.0
            || !radius.is_finite() || radius < 0.0 || !cloud.is_finite() || cloud < 0.0
            || raw.iter().any(|value| !value.is_finite() || *value < 0.0) { return false; }
        let Some(source) = s.sampled_ball(fence.source) else { return false };
        let Some(heading) = s.heading(fence.source) else { return false };
        let Some((mass, ball_radius)) = s.sde().and_then(|sde| sde.types.get(bomb_type))
            .map(|ty| (ty.mass.unwrap_or(1.0), ty.radius.unwrap_or(1.0) as f32)) else { return false };
        let Some(count) = s.installed_squadron(fence.source).map(|(squadron, _, _)| squadron.live()) else { return false };
        let raw = raw.map(|damage| damage * count as f64);
        if raw.iter().any(|damage| !damage.is_finite()) { return false; }
        let Some(start) = s.prepare_fighter_effect(fence, duration) else { return false };
        let mut bomb = bombs::build_bomb(&source, fence.owner, bomb_type, velocity, mass, ball_radius, None);
        bomb.slim.push(("abilitySlotID", marshal::Value::Int(i64::from(fence.slot))));
        let id = bomb.id;
        let weapon = source.type_id;
        s.launch_bomb(bomb, heading, delay as u64, radius, move |s, center| {
            let Some(center) = center else { attempt.finish_in_actor(s); return };
            let victims = aoe::victims(s, id, center, radius);
            s.defer(async move {
                if let Err(error) = aoe::apply_damage_guarded(&db, &flight_world, system, weapon, victims,
                    aoe::DamageApplication::Signature { raw, signature_radius: cloud }, None, attempt, false).await {
                    tracing::warn!(target: "infinity_server::services::fighters::bomb", ?error, bomb = id, "fighter bomb terminal failed");
                }
            });
        });
        if !s.contains(id) { return false; }
        s.commit_fighter_effect(start);
        true
    }).await.ok_or_else(super::abilities::refuse)
}
