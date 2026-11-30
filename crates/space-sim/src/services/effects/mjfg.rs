//! Ordinary and capital micro jump field generators share one single-spool
//! consumer and the MJD SetBallPosition authority. Mirrors
//! `eve/common/script/dogma/pythonEffects/microJumpPortalDrive.py`.
//! Fitted SDE attributes supply range, radius, separate passenger budgets and
//! post-jump duration. Piloted ships retain their own heading and velocity.
//! Capital passengers may retain siege, never another movement-locked mode.
//! Timed native dbuffs block warp and subsequent micro jumps only on moved
//! ships and expire on the existing actor clock. No recurring database work.
//! Not supported: carried drones, fighters, probes or bombs, passenger
//! Crimewatch aggression, structure tether authority and passenger jump flashes.
use super::{lifecycle::{Cycle, CycleOutcome}, mjd};
use infinity_core::consts::{CATEGORY_SHIP, GROUP_CARRIER, GROUP_COMMAND_CARRIER, GROUP_FORCE_AUX,
    GROUP_DREADNOUGHT, GROUP_LANCER_DREADNOUGHT, GROUP_CAPITAL_INDUSTRIAL_SHIP, GROUP_TITAN,
    GROUP_SUPERCARRIER, GROUP_FREIGHTER, GROUP_JUMP_FREIGHTER, GROUP_INDUSTRIAL_COMMAND_SHIP};
use crate::services::{combat::{self, ActiveCycle, Ctx}, rand01}; use infinity_service::call::CallError;
use infinity_dogma::Key;
use infinity_sde::Sde;
use crate::space::{dist, scale, System, MODE_WARP};
use infinity_core::vector::V3;
use crate::lua::events::ModuleCycleOutcome;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use infinity_dogma::{runtime::RuntimeProducerNamespace, runtime::RuntimeReceiverKey, runtime::RuntimeSourceKey};
use crate::space::dbuff::TimedRuntimeInput;
use infinity_core::consts::dogma::{ATTR_IS_CAPITAL_SIZE, ATTR_WARP_SCRAMBLE_STATUS, EFFECT_MICRO_JUMP_PORTAL_CAPITAL, EFFECT_SIEGE};

/// Client dogma/const.py: mjdCapitalShipJumpCap, mjdPostActivationScramDuration
/// (milliseconds), networkedSensorArrayDisallowCapitalMicroJump.
const ATTR_CAPITAL_CAP: i32 = 5686;
const ATTR_POST_SCRAM_DURATION: i32 = 5687;
const ATTR_NETWORK_ARRAY_BLOCKED: i32 = 5700;
/// Client dogma/const.py: siegeModeWarpStatus, the additive siege self-warp lock.
const ATTR_SIEGE_WARP_STATUS: i32 = 852;
/// Native dbuff collections: Warp penalty and MJFG Blocked.
const POST_JUMP_COLLECTIONS: [i32; 2] = [4, 2428];
/// Runtime producer allocation following command bursts, breach, probes and PANIC.
const MJFG_NAMESPACE: RuntimeProducerNamespace = RuntimeProducerNamespace::new(5);

pub(super) fn capital_blocked(fit: &infinity_dogma::Evaluator) -> bool {
    fit.value(Key::Ship, ATTR_NETWORK_ARRAY_BLOCKED) > 0.0
}

/// Siege adds its own warp lock; subtract only that admitted module's additive
/// operand, not hostile scramble or the native post-jump microJumpBlocked.
fn passenger_blocked(fit: &infinity_dogma::Evaluator, capital: bool) -> bool {
    if !capital { return mjd::ship_blocked(fit, Key::Ship); }
    let siege = {
        let st = combat::state();
        fit.fitted_modules().filter(|(module, _)| fit.module_state(*module) == Some((true, true))
            && matches!(st.active_cycles.get(module), Some(ActiveCycle::Running { effect, .. }) if *effect == i64::from(EFFECT_SIEGE)))
            .map(|(module, _)| fit.value(Key::Module(module), ATTR_SIEGE_WARP_STATUS)).sum::<f64>()
    };
    fit.value(Key::Ship, ATTR_WARP_SCRAMBLE_STATUS) > siege
        || fit.value(Key::Ship, mjd::ATTR_MICRO_JUMP_BLOCKED) > 0.0
}

/// Client dogma/const.py: attributeMicroJumpPortalRadius (mjfgRadius), metres.
const ATTR_MJFG_RADIUS: i32 = 2067;
/// Client dogma/const.py: attributeMicroJumpPortalMaxShipCandidates
/// (mjdShipJumpCap): passengers per activation; the source is not charged.
const ATTR_MJD_SHIP_JUMP_CAP: i32 = 2832;

/// Client inventorycommon/const.py `capitalShipsGroups` and
/// `superCapitalShipsGroups`, plus the freighter, jump freighter and
/// industrial command ship groups the field generator's type description
/// names as excluded.
const EXCLUDED_HULL_GROUPS: [i32; 11] = [
    GROUP_CARRIER, GROUP_COMMAND_CARRIER, GROUP_FORCE_AUX, GROUP_DREADNOUGHT,
    GROUP_LANCER_DREADNOUGHT, GROUP_CAPITAL_INDUSTRIAL_SHIP, GROUP_TITAN,
    GROUP_SUPERCARRIER, GROUP_FREIGHTER, GROUP_JUMP_FREIGHTER,
    GROUP_INDUSTRIAL_COMMAND_SHIP,
];

/// Only ship-category hulls outside the excluded groups ride the field;
/// capsules are ordinary ship-category hulls and are carried.
pub(super) fn hull_eligible(category: Option<i32>, group: Option<i32>) -> bool {
    category == Some(CATEGORY_SHIP) && group.is_some_and(|group| !EXCLUDED_HULL_GROUPS.contains(&group))
}

/// Pick up to `cap` passengers without replacement: a partial Fisher-Yates
/// over an injected uniform source keeps the choice deterministic under test.
/// A cap that covers every candidate keeps the input order and draws nothing.
pub(super) fn select_passengers<T>(mut candidates: Vec<T>, cap: usize, mut next: impl FnMut() -> f64) -> Vec<T> {
    let len = candidates.len();
    if cap >= len { return candidates; }
    for i in 0..cap {
        let j = i + (next().clamp(0.0, 1.0 - f64::EPSILON) * (len - i) as f64) as usize;
        candidates.swap(i, j);
    }
    candidates.truncate(cap);
    candidates
}

/// Eligible passengers inside the field radius: piloted ships that are not
/// the source, not warping or cloaked, on an eligible hull, inside the radius
/// centre to centre, and not micro-jump blocked in their resident fit. Each
/// entry carries the ship ID and persistent membership; translation resolves
/// the current position only when its ordered movement command applies.
fn candidates(s: &mut System, sde: &Sde, source: i64, center: V3, radius: f64, capital_field: bool) -> (Vec<(i64, u64)>, Vec<(i64, u64)>) {
    if !(radius.is_finite() && radius > 0.0) { return (Vec::new(), Vec::new()); }
    let pilots: Vec<(i64, i32, u8, u8)> = s.pilots().map(|ball| (ball.id, ball.type_id, ball.mode, ball.cloak)).collect();
    let (mut found, mut capitals) = (Vec::new(), Vec::new());
    for (id, type_id, mode, cloak) in pilots {
        if id == source || mode == MODE_WARP || cloak != 0 { continue; }
        let except = capital_field.then_some(EFFECT_SIEGE);
        if super::active_cycle::mode_locked_except(s, id, except) { continue; }
        let Some(data) = sde.types.get(type_id) else { continue; };
        if data.category_id != Some(CATEGORY_SHIP) { continue; }
        let capital = sde.types.attribute(type_id, ATTR_IS_CAPITAL_SIZE).unwrap_or(0.0) > 0.0
            || data.group_id == Some(GROUP_INDUSTRIAL_COMMAND_SHIP);
        if !capital_field && !hull_eligible(data.category_id, data.group_id) { continue; }
        let Some(pos) = s.sample_position(id) else { continue; };
        if dist(pos, center) > radius { continue; }
        if s.with_combat_fit(id, |fit, _, _| passenger_blocked(&fit.dogma, capital_field)) != Some(false) { continue; }
        let Some(membership) = s.persistent_generation(id) else { continue; };
        if capital { capitals.push((id, membership)); } else { found.push((id, membership)); }
    }
    found.sort_unstable_by_key(|entry| entry.0);
    capitals.sort_unstable_by_key(|entry| entry.0);
    (found, capitals)
}

/// The field completes its single spool cycle: the source's jump queues first
/// and every selected passenger queues the same displacement from its own
/// position; a passenger moves only when the source's guard actually applied.
pub(super) async fn end(cx: &Ctx, cycle: &mut Cycle) -> Result<CycleOutcome, CallError> {
    let module = &cycle.modules[0];
    let ship = cx.ship_id;
    let has_row = mjd::has_range_row(&cx.world.sde(), module.type_id);
    let module = module.id;
    let admitted = cycle.source_membership;
    let generation = cycle.stop.clone();
    let capital_field = cycle.effect.id == i64::from(EFFECT_MICRO_JUMP_PORTAL_CAPITAL);
    let sde = cx.world.sde().clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    cx.world.with(cx.system_id, move |s| {
        if !mjd::activation_live(module, &generation) { return; }
        let Some((range, radius, cap, capital_cap, post_scram)) = s.with_combat_fit(ship, move |fit, _key, stamp| {
            if Some(stamp.membership) != admitted || mjd::blocked(&fit.dogma, module) || (capital_field && capital_blocked(&fit.dogma)) { return None; }
            Some((mjd::jump_range(&fit.dogma, has_row, module)?,
                fit.dogma.value(Key::Module(module), ATTR_MJFG_RADIUS),
                fit.dogma.value(Key::Module(module), ATTR_MJD_SHIP_JUMP_CAP),
                fit.dogma.value(Key::Module(module), ATTR_CAPITAL_CAP),
                fit.dogma.value(Key::Module(module), ATTR_POST_SCRAM_DURATION)))
        }).flatten() else { return };
        let Some(ball) = s.sampled_ball(ship).filter(|ball| ball.mode != MODE_WARP) else { return };
        let Some(membership) = s.persistent_generation(ship) else { return };
        let Some(heading) = s.heading(ship) else { return };
        let displacement = scale(heading, range);
        let (ordinary, capitals) = candidates(s, &sde, ship, ball.pos, radius, capital_field);
        let mut passengers = select_passengers(ordinary, cap.max(0.0) as usize, rand01);
        passengers.extend(select_passengers(capitals, capital_cap.max(0.0) as usize, rand01));
        let moved = (post_scram.is_finite() && post_scram > 0.0)
            .then(|| Arc::new(std::sync::Mutex::new(Vec::with_capacity(passengers.len() + 1))));
        let source_moved = moved.clone();
        let applied = Arc::new(AtomicBool::new(false));
        let cycle_generation = generation.clone();
        // Commands run in FIFO order at the next destiny boundary: the
        // source's guard settles before every passenger admit reads it.
        let source = applied.clone();
        mjd::queue_jump(s, ship, displacement, generation.clone(), membership, mjd::JumpMode::Strict,
            move |_, s| mjd::activation_live(module, &generation)
                && s.resident_fit(ship, |fit, _| !mjd::blocked(&fit.dogma, module) && (!capital_field || !capital_blocked(&fit.dogma))).unwrap_or(false),
            move |ok| {
                source.store(ok, Ordering::Relaxed);
                if ok { if let Some(moved) = source_moved { infinity_core::poison::lock_or_exit(moved.lock()).push((ship, membership)); } }
                let _ = tx.send(ok);
            });
        for (id, membership) in passengers {
            let admit = applied.clone();
            let passenger_moved = moved.clone();
            let mode = if capital_field { mjd::JumpMode::CapitalPassenger } else { mjd::JumpMode::Strict };
            mjd::queue_jump(s, id, displacement, cycle_generation.clone(), membership, mode,
                move |_, s| admit.load(Ordering::Relaxed)
                    && s.resident_fit(id, |fit, _| !passenger_blocked(&fit.dogma, capital_field)).unwrap_or(false),
                move |ok| { if ok { if let Some(moved) = passenger_moved { infinity_core::poison::lock_or_exit(moved.lock()).push((id, membership)); } } });
        }
        if let Some(moved) = moved {
            s.after_commands(move |s| {
                let source = RuntimeSourceKey { producer: MJFG_NAMESPACE, source_id: module, incarnation: membership };
                let expires_at_ms = s.now_ms().saturating_add(post_scram as i64);
                let moved = infinity_core::poison::lock_or_exit(moved.lock());
                for &(ship, membership) in moved.iter() {
                    if s.persistent_generation(ship) != Some(membership) { continue; }
                    let inputs = POST_JUMP_COLLECTIONS.map(|collection_id| TimedRuntimeInput {
                        receiver: RuntimeReceiverKey::Ship(ship), collection_id, source, value: 1.0, expires_at_ms,
                    });
                    s.land_runtime_inputs(&inputs);
                }
            });
        }
    }).await;
    Ok(if rx.await.unwrap_or(false) {
        CycleOutcome::Ended { reason: "micro jump field completed", outcome: ModuleCycleOutcome::Completed }
    } else { CycleOutcome::Stop("micro jump field completed") })
}

#[cfg(all(test, feature = "tests-effects"))]
mod tests;
