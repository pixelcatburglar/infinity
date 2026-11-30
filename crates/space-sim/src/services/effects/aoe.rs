//! Player and NPC smartbomb radius damage from fitted dogma attributes, plus
//! the shared area settlement Vorton chain strikes use.
//! Mirrors EMPWave.py's empFieldRange; candidates use actor-sampled positions and
//! damage uses the shared combat pipeline. Damageable projectiles in range take
//! the shared projectile capability after the pulse's source admission and never
//! enter ship plans, combat facts or loss. Effects and damage are transient.
//! Vorton victims apply the shared missile formula per target, never a turret roll.
use std::future::Future;
use super::lifecycle::{self, Cycle, CycleOutcome};
use super::parameters::MemberPacket;
use super::registry::Effect;
use super::space_source::PreparedCombatAttempt;
use super::EffectKind;
use infinity_core::consts::dogma::ATTR_EMP_FIELD_RANGE;
use infinity_core::messages;
use crate::db::Db;
use crate::services::combat::{self, Ctx, ATTR_DAMAGE};
use crate::services::combat::damage;
use crate::services::fit::{Fit};
use infinity_dogma::Key;
use infinity_service::call::{user_error, CallError};
use crate::space::{dist, Ball, System, World, MODE_WARP};
use infinity_core::vector::V3;
use std::sync::{Arc, atomic::AtomicBool};

/// Sample only victims within the inclusive radius; the source is never hit.
pub(crate) fn victims(s: &System, source: i64, center: V3, radius: f64) -> Vec<(i64, Option<i64>, Option<u64>, bool, Option<(i64, f64)>)> {
    if !radius.is_finite() || radius < 0.0 { return Vec::new(); }
    let mut victims: Vec<_> = s.balls().filter(|ball| ball.id != source)
        .filter_map(|ball| s.sample_position(ball.id).filter(|pos| dist(*pos, center) <= radius)
            .map(|_| (ball.id, ball.char_id, s.combat_membership_generation(ball.id), false, None)))
        .collect();
    victims.sort_unstable_by_key(|entry| entry.0);
    victims
}
/// Victims selected by one member's own fitted footprint, with the membership
/// observed now and the independent in-actor hostile assessment of each
/// actual player victim. Later payload consumes this proof and does not
/// resample it; a non-player victim carries no player consequence.
pub(super) fn member_selection(s: &System, cycle: &super::lifecycle::Cycle, index: usize) -> Vec<(i64, Option<i64>, Option<u64>, bool)> {
    let Some(member) = cycle.inputs.members.get(index) else { return Vec::new() };
    let source = cycle.cx.ship_id;
    // The activation law is reused; the prepayment gate replaces this bool
    // with each actual victim's one real classification before any cost.
    let prove = |id: i64, pilot: Option<i64>| (id, pilot, s.combat_membership_generation(id), cycle.illegal);
    match &member.packet {
        MemberPacket::Smartbomb(inputs) => {
            let Some(center) = s.sample_position(source) else { return Vec::new() };
            victims(s, source, center, inputs.radius).into_iter().map(|(id, pilot, ..)| prove(id, pilot)).collect()
        }
        MemberPacket::Vorton(inputs) => {
            let Some(primary) = cycle.target else { return Vec::new() };
            let Some(primary_ball) = s.sampled_ball(primary) else { return Vec::new() };
            let mut selected = vec![prove(primary, primary_ball.char_id)];
            if let Some(sde) = s.sde() {
                if let Some(extra) = super::vorton::select_targets(s, sde, source, primary, inputs.arc_range, super::vorton::secondary_count(inputs.arc_targets)) {
                    selected.extend(extra.into_iter().map(|(id, pilot)| prove(id, pilot)));
                }
            }
            selected
        }
        MemberPacket::None if cycle.effect.kind == EffectKind::BurstJammer => {
            let Some(super::parameters::MasterPacket::Ecm(inputs)) = cycle.inputs.frame.as_ref().map(|frame| &frame.packet) else { return Vec::new() };
            super::ecm::burst_selection(s, source, inputs)
        }
        MemberPacket::None | MemberPacket::Turret(_) | MemberPacket::Missile(_) | MemberPacket::Bomb(_) | MemberPacket::Projected(_) | MemberPacket::Festival(_) => Vec::new(),
    }
}
pub(super) async fn reserve_selected_offenses(world: &Arc<World>, system: i64, selected: Vec<(i64, Option<i64>, Option<u64>, bool)>, mut attempt: PreparedCombatAttempt, ship: i64, character: i64, membership: Option<u64>, module: super::lifecycle::Module, effect: i64, activation: Arc<AtomicBool>, revision: Option<u64>) -> Result<(Vec<(i64, Option<i64>, Option<u64>, bool)>, PreparedCombatAttempt), CallError> {
    let turn = world.with(system, move |s| -> Result<(Vec<(i64, Option<i64>, Option<u64>, bool)>, PreparedCombatAttempt), CallError> {
        let source_current = membership.is_some_and(|membership|
            super::lifecycle::source_subject_current(s, ship, character, membership, &module, effect, &activation))
            && !activation.load(std::sync::atomic::Ordering::Relaxed)
            && s.ball(ship).is_some_and(|ball| ball.mode != crate::space::MODE_WARP)
            && revision.is_none_or(|revision| s.projection_revision(ship) == revision);
        if !source_current {
            attempt.cancel_owned();
            attempt.finish_in_actor(s);
            return Err(CallError::Internal(anyhow::anyhow!("burst source changed before cost")));
        }
        let facts = attempt.facts();
        for (target, pilot, membership, illegal) in &selected {
            let body = s.sampled_ball(*target).filter(|ball|
                ball.char_id == *pilot && s.combat_membership_generation(*target) == *membership);
            let Some(body) = body else {
                attempt.cancel_owned();
                attempt.finish_in_actor(s);
                return Err(CallError::Internal(anyhow::anyhow!(
                    "selected burst victim changed before cost")));
            };
            let receipt = if let Some(entity) = s.combat_entity(*target) {
                match super::weapons::reserve_area_offense(s, &facts, *target, entity.incarnation, *illegal) {
                    Ok(receipt) => receipt,
                    Err(error) => {
                        attempt.cancel_owned();
                        attempt.finish_in_actor(s);
                        return Err(error);
                    }
                }
            } else if !super::ecm::resident_target(s, &body) {
                None
            } else {
                attempt.cancel_owned();
                attempt.finish_in_actor(s);
                return Err(CallError::Internal(anyhow::anyhow!(
                    "selected burst victim has no native authority")));
            };
            attempt.push_area_receipt(receipt);
        }
        Ok((selected, attempt))
    }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("combat actor unavailable")))?;
    turn
}

fn generation_valid(master: i64, generation: &Arc<AtomicBool>) -> bool {
    combat::state().active.get(&master).is_some_and(|active| Arc::ptr_eq(&active.stop, generation))
}

#[derive(Clone)]
pub(in crate::services) enum DamageGuard {
    Player(i64, Arc<AtomicBool>),
    Npc(i64, i64, u64),
}

/// How each accepted victim's raw damage vector is derived inside the actor
/// settlement. Vorton application samples every target's signature and
/// absolute sampled velocity independently through the shared missile
/// formula; there is no turret chance, miss or wrecking roll.
#[derive(Clone, Copy)]
pub(crate) enum DamageApplication {
    /// One fixed typed damage vector applied to every victim.
    Fixed([f64; 4]),
    /// Vorton packet: charge-raw damage scaled per target by missile
    /// application on that target's own signature and absolute speed.
    Vorton(super::parameters::VortonInputs),
    /// Fitted-signature scaling: `raw` scaled per target by
    /// `min(1, target_signature / signature_radius)`; a non-positive radius
    /// applies the full vector and a zero factor skips the victim.
    Signature { raw: [f64; 4], signature_radius: f64 },
}

pub(in crate::services) async fn apply_damage_guarded(
    db: &Db, world: &Arc<World>, system: i64, weapon: i32,
    mut victims: Vec<(i64, Option<i64>, Option<u64>, bool, Option<(i64, f64)>)>,
    application: DamageApplication,
    guard: Option<DamageGuard>, mut attempt: PreparedCombatAttempt, frozen: bool,
) -> Result<(), CallError> {
    let facts = attempt.facts();
    let ship = facts.entity.item_id;
    let attacker = facts.actual_actor_character.filter(|character| *character > 0);
    // A player-owned source owes Crimewatch consequences; a genuine NPC source
    // has no preference and no player consequence. The identity comes from the
    // admitted source facts, never from the per-victim boolean.
    let player = attacker.is_some() && !facts.source_is_npc;
    let sde = world.sde().clone();
    // Classification only, never a consequence, and only once per actual
    // victim. Frozen area unions were classified at prepayment; a paid bomb
    // classifies each real future victim when it is actually admitted.
    if player && !frozen {
        for (_, pilot, _, illegal, _) in &mut victims {
            *illegal = match (attacker, *pilot) {
                (Some(attacker), Some(pilot)) if pilot > 0 && pilot != attacker =>
                    crate::services::crimewatch::classify(db, world, system, attacker, pilot).await?,
                _ => false,
            };
        }
    }
    let actor_db = db.clone();
    let deferred = guard.is_none();
    let result = world.with(system, move |s| {
        let valid_source = match guard {
            None => true,
            Some(DamageGuard::Player(master, generation)) => generation_valid(master, &generation)
                && attacker.is_some_and(|character| s.pilot_ball(character).is_some_and(|ball| ball.id == ship && ball.mode != MODE_WARP)),
            Some(DamageGuard::Npc(source, hostile, generation)) => s.npc_projection_valid(source, hostile, generation)
                && s.ball(source).is_some_and(|ball| ball.mode != MODE_WARP),
        };
        let completion = damage::area::apply_area_damage_in_actor(s, &actor_db, system, weapon, &mut victims, application, facts, &sde, valid_source);
        if completion.attempt_finished { attempt.disarm(); }
        let result = match completion.fatal {
            Some(error) => Err(error),
            None => Ok((completion.receipts, completion.first_error, victims)),
        };
        (result, attempt)
    }).await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("combat actor unavailable")))?;
    let (result, attempt) = result;
    if deferred && matches!(&result, Err(CallError::User { msg, dict })
        if msg == infinity_core::messages::MSG_CUSTOM_NOTIFY && *dict == vec![("notify".into(), marshal::Value::unicode(infinity_core::messages::effects::COMBAT_CAPACITY_FULL))]) {
        attempt.report_capacity_refusal();
    }
    let result = result?;
    let (receipts, mut first_error, victims) = result;
    for receipt in receipts {
        let result = receipt.await.map_err(|_| CallError::Internal(anyhow::anyhow!("combat loss worker stopped"))).and_then(|result| result);
        if let Err(error) = result { if first_error.is_none() { first_error = Some(error); } }
    }
    for (target, pilot, _, _, report) in victims {
        if let Some((quality, dealt)) = report {
            super::weapons::report_hit(world, ship, target, attacker, pilot, weapon, dealt, quality, false);
        }
    }
    match first_error { Some(error) => Err(error), None => Ok(()) }
}

pub(crate) async fn apply_npc(
    db: &Db, world: &Arc<World>, system: i64, _source_module: i64, me: &Ball, victim: &Ball,
    _effect: &Effect, _duration_ms: f64, generation: u64, attempt: PreparedCombatAttempt,
) -> Result<(), CallError> {
    let source = me.id;
    let hostile = victim.id;
    let sde = world.sde().clone();
    let Some((targets, raw, weapon)) = world.with(system, move |s| {
        if !s.npc_projection_valid(source, hostile, generation) { return None; }
        let me = s.sampled_ball(source)?;
        if me.mode == MODE_WARP { return None; }
        let fit = Fit::for_space_type(sde, me.type_id, s.projections_on(source));
        let radius = fit.dogma.value(Key::Ship, ATTR_EMP_FIELD_RANGE);
        let raw = ATTR_DAMAGE.map(|attr| fit.dogma.value(Key::Ship, attr).max(0.0));
        Some((victims(s, source, me.pos, radius), raw, me.type_id))
    }).await.flatten() else { return Ok(()) };
    apply_damage_guarded(db, world, system, weapon, targets, DamageApplication::Fixed(raw),
        Some(DamageGuard::Npc(source, hostile, generation)), attempt, false).await
}

pub(super) fn validate(cx: &Ctx) -> impl Future<Output = Result<(), CallError>> + Send + use<> {
    let cx = cx.clone();
    async move {
        let ship = cx.ship_id;
        let mode = cx.world.with(cx.system_id, move |s| s.ball(ship).map(|b| b.mode)).await.flatten()
            .ok_or_else(|| user_error(messages::MSG_DENIED_ACTIVATE_TARGET_NOT_PRESENT, vec![]))?;
        if mode == MODE_WARP { return Err(user_error(messages::MSG_DENIED_ACTIVATE_IN_WARP, vec![])); }
        Ok(())
    }
}

pub(super) async fn start(cx: &Ctx, cycle: &mut Cycle) -> Result<CycleOutcome, CallError> {
    let master = cycle.modules[0].id;
    let generation = cycle.stop.clone();
    for index in 0..cycle.modules.len() {
        let module = cycle.modules[index].clone();
        let Some(attempt) = lifecycle::combat_source::prepare_combat_source(cycle, module.id, Some(module.type_id)).await? else {
            return Ok(CycleOutcome::Stop("source lost or activation replaced"));
        };
        let Some(member) = cycle.inputs.members.get(index) else {
            return Err(CallError::Internal(anyhow::anyhow!("smartbomb cycle captured without member inputs")));
        };
        let MemberPacket::Smartbomb(inputs) = &member.packet else {
            return Err(CallError::Internal(anyhow::anyhow!("smartbomb cycle captured without smartbomb inputs")));
        };
        let raw = inputs.raw;
        let ship = cx.ship_id;
        let check = generation.clone();
        let frozen = member.selected.clone();
        let Some(targets) = cx.world.with(cx.system_id, move |s| {
            if !generation_valid(master, &check) { return None; }
            let source = s.sampled_ball(ship)?;
            if source.mode == MODE_WARP { return None; }
            Some(frozen.into_iter().filter(|(id, _, membership, _)| s.combat_membership_generation(*id) == *membership).map(|(id, pilot, membership, illegal)| (id, pilot, membership, illegal, None)).collect())
        }).await.flatten() else { return Ok(CycleOutcome::Stop("source lost or in warp")); };
        apply_damage_guarded(&cx.db, &cx.world, cx.system_id, module.type_id, targets, DamageApplication::Fixed(raw),
            Some(DamageGuard::Player(master, generation.clone())), attempt, true).await?;
        if !generation_valid(master, &generation) { return Ok(CycleOutcome::Stop("activation replaced")); }
    }
    Ok(CycleOutcome::Continue)
}

#[cfg(all(test, feature = "tests-effects"))] mod tests;
