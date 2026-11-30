//! Actor-owned fighter ability execution, reached only through the Lua-owned
//! fighter manager bridge. Three slot orders use the resident fit, shared combat
//! attempts and actor timers; no recurring content, fitting or inventory load.
//! Offensive orders do not resume after restart. Standup hosts are not accepted.

use std::{future::Future, pin::Pin, sync::Arc};
use infinity_core::consts::dogma::*;
use crate::{db::Db, services::{effects::space_source::PreparedCombatAttempt}, space::{System, World}}; use infinity_service::call::CallError;
use crate::space::fighters::abilities::{Fence, Order, Target};
use infinity_sde::dogma::python_effects::fighters as operands;

pub(super) fn refuse() -> CallError {
    infinity_service::call::notify_error(infinity_core::messages::fighters::UNAVAILABLE)
}

/// The already-validated public batch executes in one actor turn. Each distinct
/// squadron is admitted once; the result retains the original input keys.
pub(crate) async fn command(
    identity: infinity_service::identity::Identity, db: Db, world: Arc<World>,
    ids: Vec<i64>, slot: u8, target: Option<Target>,
) -> Result<marshal::Value, CallError> {
    let system = identity.system_id.ok_or_else(refuse)?;
    let actor_db = db.clone();
    let actor_world = world.clone();
    let outcomes = world.with(system, move |s| {
        let mut outcomes = Vec::with_capacity(ids.len());
        for source in ids {
            if let Some((_, outcome)) = outcomes.iter().find(|(id, _)| *id == source) {
                outcomes.push((source, *outcome));
                continue;
            }
            let admitted = match target {
                Some(target) => match s.activate_fighter(identity, source, slot, target) {
                    Some(fence) => {
                        let db = actor_db.clone();
                        let world = actor_world.clone();
                        if s.try_defer(async move { drive(db, world, system, fence).await; }) { true }
                        else { s.cancel_fighter_admission(fence); false }
                    }
                    None => false,
                },
                None => s.deactivate_fighter(identity, source, slot),
            };
            outcomes.push((source, admitted));
        }
        outcomes
    }).await.ok_or_else(refuse)?;
    use marshal::Value;
    Ok(Value::Dict(outcomes.into_iter().map(|(id, admitted)| (Value::Int(id), if admitted { Value::None } else {
        infinity_service::values::user_error(infinity_core::messages::MSG_CUSTOM_NOTIFY, vec![("notify".into(), Value::unicode(infinity_core::messages::fighters::UNAVAILABLE))])
    })).collect()))
}

pub(crate) fn duration(s: &mut System, order: &Order) -> Option<f64> {
    let effect = order.spec().effect_id;
    let attribute = operands::profile(effect).map(|profile| profile.duration)
        .or_else(|| s.sde()?.dogma.effect(effect)?.duration_attribute_id)?;
    s.with_combat_fit(order.fence.source, |fit, key, _| fit.dogma.value(key, attribute))
        .filter(|duration| duration.is_finite() && *duration > 0.0)
}

pub(super) async fn attempt(world: &Arc<World>, system: i64, fence: Fence, effect: i32) -> Result<PreparedCombatAttempt, CallError> {
    let weak = Arc::downgrade(world);
    let facts = world.with(system, move |s| {
        let weapon = s.ball(fence.source).map(|ball| ball.type_id);
        s.prepare_body_combat_source(fence.source, None, Some(i64::from(effect)), weapon,
            infinity_service::facts::FactOrigin::Natural, move |s| fence.valid(s))
    }).await.ok_or_else(refuse)?.map_err(|refusal| crate::services::crimewatch::assistance::safety_error(system, refusal))?;
    PreparedCombatAttempt::new(facts, weak, system).enqueue_canonical(world).await
}

pub(super) async fn hostile(db: &Db, world: &Arc<World>, system: i64, fence: Fence) -> Result<bool, CallError> {
    let Some((target, _)) = fence.target else { return Ok(false) };
    let victim = world.with(system, move |s| {
        fence.valid(s).then(|| s.combat_owner(target)).flatten()
    }).await.flatten();
    match victim.filter(|victim| *victim > 0 && *victim != fence.owner) {
        Some(victim) => crate::services::crimewatch::classify(db, world, system, fence.owner, victim).await,
        None => Ok(false),
    }
}

async fn cycle(db: &Db, world: &Arc<World>, system: i64, order: Order) -> Result<bool, CallError> {
    match order.spec().effect_id {
        EFFECT_EXCLUDED_6465 | EFFECT_EXCLUDED_6431 => super::damage::fire(db, world, system, order).await,
        EFFECT_EXCLUDED_6435 | EFFECT_EXCLUDED_6436 | EFFECT_EXCLUDED_6464 |
        EFFECT_EXCLUDED_6437 | EFFECT_EXCLUDED_6434 => super::ewar::apply(db, world, system, order).await,
        EFFECT_EXCLUDED_6440 | EFFECT_EXCLUDED_6441 | EFFECT_EXCLUDED_6439 |
        EFFECT_EXCLUDED_6442 => super::mobility::apply(db, world, system, order).await,
        EFFECT_EXCLUDED_6485 => super::bomb::launch(db, world, system, order).await,
        EFFECT_EXCLUDED_6554 => super::kamikaze::attack(db, world, system, order).await,
        _ => Err(refuse()),
    }
}

fn drive(db: Db, world: Arc<World>, system: i64, fence: Fence) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move {
        let Some((order, duration, ready)) = world.with(system, move |s| {
            let Some(order) = s.fighter_order(fence) else { s.stop_fighter_order(fence); return None };
            let Some(duration) = duration(s, &order) else { s.stop_fighter_order(fence); return None };
            let Some(ready) = s.fighter_ability_in_range(&order) else { s.stop_fighter_order(fence); return None };
            Some((order, duration, ready))
        }).await.flatten() else { return };
        if !ready {
            let next_world = world.clone();
            world.with(system, move |s| {
                if !fence.valid(s) { s.stop_fighter_order(fence); return; }
                // Approach/alignment waits consume neither rounds nor cooldown.
                s.schedule(infinity_core::time::seconds_to_ms(1.0), move |s| {
                    if fence.valid(s) { s.defer(drive(db, next_world, system, fence)); }
                    else { s.stop_fighter_order(fence); }
                });
            }).await;
            return;
        }
        let repeat = order.spec().charges.is_none() && order.spec().cooldown_seconds.is_none();
        let result = cycle(&db, &world, system, order).await;
        let accepted = matches!(result, Ok(true));
        if let Err(error) = result {
            tracing::warn!(target: "infinity_server::services::fighters::abilities", ?error, fighter = fence.source, slot = fence.slot, "fighter ability failed");
        }
        let next_world = world.clone();
        world.with(system, move |s| {
            if !fence.valid(s) { s.stop_fighter_order(fence); return; }
            if !accepted { s.stop_fighter_order(fence); return; }
            s.schedule(duration as u64, move |s| {
                if repeat && s.next_fighter_cycle(fence) { s.defer(drive(db, next_world, system, fence)); }
                else { s.stop_fighter_order(fence); }
            });
        }).await;
    })
}
