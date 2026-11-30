//! Shadow kamikaze contact, signature-scaled target damage and irreversible
//! source cohort expenditure through the existing owned member-loss runner.
//! The thermal operand is ordinary effective thermalDamage as read by the
//! client's KamikazeAttack, not the unused dedicated thermal attribute.

use std::sync::Arc;
use crate::{db::Db, services::{effects::weapons, combat::{damage::{apply_damage_in_actor, DamageSource}, fighter_loss}}, space::{World, combat::squadron}}; use infinity_service::call::CallError;
use crate::space::fighters::abilities::Order;
use infinity_sde::dogma::python_effects::fighters as operands;

pub(super) async fn attack(db: &Db, world: &Arc<World>, system: i64, order: Order) -> Result<bool, CallError> {
    use fighter_loss::{MemberLossCompletion, MemberLossDisposition, MemberLossWork};
    let fence = order.fence;
    let Some((target, incarnation)) = fence.target else { return Err(super::abilities::refuse()) };
    let effect = order.spec().effect_id;
    let illegal = super::abilities::hostile(db, world, system, fence).await?;
    let mut attempt = super::abilities::attempt(world, system, fence, effect).await?;
    let actor_db = db.clone();
    let owned_db = db.clone();
    let owned_world = world.clone();
    let (notify, observed) = tokio::sync::oneshot::channel();
    let queued = world.with(system, move |s| -> Result<bool, CallError> {
        if !fence.valid(s) || !squadron::can_expend_cohort(s, fence.source) { return Ok(false); }
        let Some(duration) = super::abilities::duration(s, &order) else { return Ok(false) };
        let spec = order.spec();
        // This terminal's actual slot is unlimited; the cohort is its sole fee.
        if spec.charges.is_some() || spec.rearm_seconds.is_some() || spec.cooldown_seconds.is_some() {
            return Err(super::abilities::refuse());
        }
        let at = s.combat_fact_time();
        let Some((projection, count)) = s.installed_squadron(fence.source).and_then(|(squadron, _, _)| {
            let index = usize::from(fence.slot);
            if squadron.checkpointable().any(|member| member.slots[index].is_none()) { return None; }
            let projection = crate::space::fighters::resources::project_slot(spec,
                squadron.checkpointable().filter_map(|member| member.slots[index].as_ref()), at).ok()?;
            Some((projection, squadron.live()))
        }) else { return Ok(false) };
        if projection.remaining.is_some() || projection.cooldown.is_some() { return Ok(false); }
        let Some((from, victim)) = s.sample_position(fence.source).zip(s.sample_position(target)) else { return Ok(false) };
        let Some((source_type, radii)) = s.ball(fence.source).zip(s.ball(target))
            .map(|(source, target)| (source.type_id, f64::from(source.radius) + f64::from(target.radius))) else { return Ok(false) };
        let Some((raw, cloud, range)) = s.with_combat_fit(fence.source, |fit, key, _| (
            operands::KAMIKAZE_DAMAGE.map(|attribute| fit.dogma.value(key, attribute)),
            fit.dogma.value(key, operands::KAMIKAZE_CLOUD), fit.dogma.value(key, operands::KAMIKAZE_RANGE),
        )) else { return Ok(false) };
        let gap = (crate::space::dist(from, victim) - radii).max(0.0);
        if !range.is_finite() || range < 0.0 || gap > range || !cloud.is_finite() || cloud <= 0.0 { return Ok(false); }
        let raw = raw.map(|damage| damage * count as f64);
        if raw.iter().any(|damage| !damage.is_finite() || *damage < 0.0) { return Err(super::abilities::refuse()); }
        if !fence.valid(s) || !squadron::can_expend_cohort(s, fence.source) { return Ok(false); }
        let owed = weapons::reserve_offense(s, &mut attempt, target, illegal)?;
        let completion = MemberLossCompletion::new(move |s, disposition, token| -> MemberLossWork {
            s.release_contact(fence.source, token);
            if disposition == MemberLossDisposition::RolledBack {
                weapons::finish_reserved(s, &mut attempt, owed.as_deref(), false);
                return Box::pin(async move { let _ = notify.send(Ok(false)); });
            }
            // Source Committed + original actor take already owns this action.
            // Its source is dead: never reprepare or test the live-source Fence.
            let blast_at = s.combat_fact_time();
            let outcome = (|| -> Result<_, CallError> {
                if s.combat_membership_generation(target) != Some(incarnation) { return Ok(None); }
                let Some(victim) = s.ball(target).filter(|ball|
                    ball.cloak == 0 && ball.mode != crate::space::MODE_WARP) else { return Ok(None) };
                let Some(signature) = s.sde().map(|sde| weapons::target_signature(sde, victim)) else { return Ok(None) };
                let raw = raw.map(|damage| damage * (signature / cloud).min(1.0));
                let facts = attempt.facts();
                apply_damage_in_actor(s, &actor_db, system, target, raw, DamageSource {
                    attacker_id: facts.actual_actor_character, attacker_ball_id: Some(fence.source),
                    source_ship_id: Some(fence.source), source_ship_type: Some(source_type),
                    weapon_type_id: Some(source_type), facts: Some(facts), force_origin: None, illegal,
                }, false)
            })();
            let outcome = match outcome {
                Ok(Some((_, receipt))) => {
                    attempt.disarm();
                    weapons::finish_reserved(s, &mut attempt, owed.as_deref(), true);
                    crate::space::fighters::abilities::notify_terminal_ability(s, fence, blast_at, duration);
                    Ok((true, receipt))
                }
                Ok(None) => {
                    weapons::finish_reserved(s, &mut attempt, owed.as_deref(), false);
                    Ok((false, None))
                }
                Err(error) => {
                    weapons::finish_reserved(s, &mut attempt, owed.as_deref(), false);
                    Err(error)
                }
            };
            Box::pin(async move {
                let result: Result<bool, CallError> = async {
                    let (accepted, receipt) = outcome?;
                    if let Some(receipt) = receipt { receipt.await.map_err(|_| super::abilities::refuse())??; }
                    Ok(accepted)
                }.await;
                if let Err(error) = &result { tracing::warn!(target: "infinity_server::services::fighters::kamikaze", ?error, target, "committed fighter terminal target failed"); }
                let _ = notify.send(result);
            })
        });
        let batch = squadron::expend_cohort(s, fence.source, at, Some(completion)).ok_or_else(super::abilities::refuse)?;
        if !s.claim_contact(fence.source, batch.token) {
            fighter_loss::apply(s, &batch, squadron::LossProof::RolledBack)?;
            return Err(super::abilities::refuse());
        }
        s.stop_fighter_abilities(fence.source);
        let owned = batch.clone();
        if !s.try_defer(async move {
            if let Err(error) = fighter_loss::settle(owned_db, owned_world, system, owned).await {
                tracing::warn!(target: "infinity_server::services::fighters::kamikaze", ?error, fighter = fence.source, "fighter terminal source remains owned");
            }
        }) {
            // No worker means no SQL was possible. Restore this exact stage.
            fighter_loss::apply(s, &batch, squadron::LossProof::RolledBack)?;
            return Err(super::abilities::refuse());
        }
        Ok(true)
    }).await.ok_or_else(super::abilities::refuse)??;
    if !queued { return Ok(false); }
    observed.await.map_err(|_| super::abilities::refuse())?
}
