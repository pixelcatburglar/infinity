//! Direct fighter missile-family sub-hits using the shared missile application,
//! range, native damage/loss and combat-fact attempt pipeline. The client data
//! for these families supplies no real flight type, so no projectile is invented.
//! Each living member resolves independently and retains its sub-hit boundary.

use std::sync::Arc;
use infinity_core::consts::dogma::EFFECT_EXCLUDED_6465;
use crate::{db::Db, services::{effects::{weapons, range::range_multiplier}, combat::damage::{apply_damage_in_actor, DamageSource}}, space::World}; use infinity_service::call::CallError;
use crate::space::fighters::{abilities::Order, resources::MAX_MEMBERS};
use infinity_sde::dogma::python_effects::fighters as operands;

pub(super) async fn fire(db: &Db, world: &Arc<World>, system: i64, order: Order) -> Result<bool, CallError> {
    let fence = order.fence;
    let Some((target, _)) = fence.target else { return Err(super::abilities::refuse()) };
    let effect = order.spec().effect_id;
    let members = world.with(system, move |s| {
        if !fence.valid(s) { return None; }
        let mut members = [None; MAX_MEMBERS];
        for (index, member) in s.installed_squadron(fence.source)?.0.checkpointable().enumerate() {
            members[index] = Some((member.ordinal, member.incarnation));
        }
        Some(members)
    }).await.flatten().ok_or_else(super::abilities::refuse)?;
    let illegal = super::abilities::hostile(db, world, system, fence).await?;
    let mut fired = false;
    for member in members.into_iter().flatten() {
        let mut attempt = super::abilities::attempt(world, system, fence, effect).await?;
        let actor_db = db.clone();
        let profile = operands::profile(effect).ok_or_else(super::abilities::refuse)?;
        let result = world.with(system, move |s| -> Result<_, CallError> {
            if !fence.valid(s) || !s.installed_squadron(fence.source).is_some_and(|(squadron, _, _)|
                squadron.checkpointable().any(|live| (live.ordinal, live.incarnation) == member)) {
                attempt.finish_in_actor(s);
                return Ok(None);
            }
            let Some((source, victim)) = s.ball(fence.source).zip(s.ball(target)) else { return Ok(None) };
            let Some(sde) = s.sde() else { return Ok(None) };
            let source_type = source.type_id;
            let (source_position, _) = source.state_at(s.now_ms());
            let (target_position, target_velocity) = victim.state_at(s.now_ms());
            let distance = (crate::space::dist(source_position, target_position) - f64::from(source.radius) - f64::from(victim.radius)).max(0.0);
            let signature = weapons::target_signature(sde, victim);
            let target_speed = crate::space::dist(target_velocity, [0.0; 3]);
            let attack = effect == EFFECT_EXCLUDED_6465;
            let damage_attrs = if attack { operands::ATTACK_DAMAGE } else { operands::SALVO_DAMAGE };
            let application_attrs = if attack { operands::ATTACK_APPLICATION } else { operands::SALVO_APPLICATION };
            let Some((raw, application, duration, optimal, falloff, resistance)) = s.with_combat_fit(fence.source, |fit, key, _| (
                damage_attrs.map(|attribute| fit.dogma.value(key, attribute)),
                application_attrs.map(|attribute| fit.dogma.value(key, attribute)), fit.dogma.value(key, profile.duration),
                profile.optimal.map_or(0.0, |attribute| fit.dogma.value(key, attribute)),
                profile.falloff.map_or(0.0, |attribute| fit.dogma.value(key, attribute)),
                profile.resistance.map(|attribute| fit.dogma.value(key, attribute)),
            )) else { return Ok(None) };
            let resistance = match resistance {
                Some(value) => operands::pointer(value).map_err(|()| super::abilities::refuse())?,
                None => None,
            };
            let range = range_multiplier(distance, optimal, falloff);
            if range <= 0.0 { return Ok(None); }
            let [multiplier, cloud, velocity, reduction, sensitivity] = application;
            let Some(exponent) = weapons::missile_reduction_exponent(reduction, sensitivity) else { return Err(super::abilities::refuse()) };
            let applied = weapons::missile_applied(signature, target_speed, cloud, velocity, exponent);
            let resistance = resistance.map_or(Some(1.0), |attribute| s.with_combat_fit(target, |fit, key, _| fit.dogma.value(key, attribute)));
            let Some(resistance) = resistance else { return Ok(None) };
            let raw = raw.map(|damage| damage.max(0.0) * multiplier * applied * range * resistance);
            if raw.iter().any(|value| !value.is_finite() || *value < 0.0) { return Err(super::abilities::refuse()); }
            if !duration.is_finite() || duration <= 0.0 { return Err(super::abilities::refuse()); }
            let Some(start) = s.prepare_fighter_effect(fence, duration) else { return Ok(None) };
            let facts = attempt.facts();
            let owed = weapons::reserve_offense(s, &mut attempt, target, illegal)?;
            let result = apply_damage_in_actor(s, &actor_db, system, target, raw, DamageSource {
                attacker_id: facts.actual_actor_character, attacker_ball_id: Some(fence.source),
                source_ship_id: Some(fence.source), source_ship_type: Some(source_type),
                weapon_type_id: Some(source_type), facts: Some(facts), force_origin: None, illegal,
            }, false);
            match result {
                Ok(Some((outcome, receipt))) => {
                    attempt.disarm();
                    weapons::finish_reserved(s, &mut attempt, owed.as_deref(), true);
                    s.commit_fighter_effect(start);
                    Ok(Some((outcome.dealt, receipt, source_type, s.combat_owner(target))))
                }
                Ok(None) => { weapons::finish_reserved(s, &mut attempt, owed.as_deref(), false); Ok(None) }
                Err(error) => { weapons::finish_reserved(s, &mut attempt, owed.as_deref(), false); Err(error) }
            }
        }).await.ok_or_else(super::abilities::refuse)??;
        if let Some((dealt, receipt, weapon, victim)) = result {
            fired = true;
            if let Some(receipt) = receipt {
                receipt.await.map_err(|_| super::abilities::refuse())??;
            }
            weapons::report_hit(world, fence.source, target, Some(fence.owner), victim, weapon, dealt,
                weapons::hit_quality(1.0), false);
        }
    }
    Ok(fired)
}
