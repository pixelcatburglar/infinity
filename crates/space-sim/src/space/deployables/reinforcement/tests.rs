//! Depot reinforcement entry, immunity, exit and renewal on the actor itself.
//! These use the shared damage entry and the real lifecycle fold; nothing
//! touches a database.
use super::super::{DepotProfile, Lifecycle};
use super::*;
use infinity_core::time::filetime_now;
use crate::services::combat::damage::DamageSource;
use crate::services::combat::groups_health::{Condition, ShipStats};
use infinity_dogma::Key;
use crate::space::{Ball, System};

const DEPOT: i64 = 7;
const ATTACKER: i64 = 8;
const DEPLOYMENT: i64 = 11;

const EPOCH: i64 = 3;
const DECAY_SECONDS: i64 = 2592000;

fn depot_profile() -> DepotProfile {
    DepotProfile { access_range_m: 2500.0, fitting_range_m: 3000.0, activate_seconds: 60, reinforce_seconds: 172800 }
}

fn lifecycle(phase: &'static str, ready_at: i64) -> Lifecycle {
    Lifecycle {
        phase, phase_started_at: filetime_now(), phase_ready_at: ready_at,
        expires_at: filetime_now() + DECAY_SECONDS * FILETIME_SECOND,
        last_interaction_at: filetime_now(), revision: 0,
    }
}

fn ball(id: i64, type_id: i32, owner: i64) -> Ball {
    Ball {
        id, type_id, owner_id: owner, corp_id: -1, alliance_id: -1, char_id: None,
        signature_radius: None, mode: crate::space::MODE_STOP, radius: 1.0, mass: 0.0,
        max_vel: 0.0, agility: 0.0, speed_fraction: 0.0, pos: [0.0; 3], vel: [0.0; 3],
        goto: [0.0; 3], follow_id: 0, old_pos: [0.0; 3], old_vel: [0.0; 3],
        segment_acceleration: None, follow_range: 0.0, free: true, global: false, massive: false,
        interactive: true, warp: crate::space::WarpState::default(), last_ms: 0,
        interpolation_anchor_ms: 0, effect_stamp: 0, cloak: 0, cloak_until: 0,
        health: [1.0; 3], launcher: 0, slim: Vec::new(),
    }
}

/// One admitted depot in the given phase, with a live attacker ball beside it.
fn system_with(phase: &'static str) -> (System, f64) {
    crate::tests::init_config();
    let mut system = System::new(1, std::sync::Arc::default(), 0);
    let ready = match phase {
        crate::services::ship::deployables::PHASE_DEPLOYING => filetime_now() + 60 * FILETIME_SECOND,
        _ => filetime_now(),
    };
    system.admit_deployable(DEPOT, DEPLOYMENT, EPOCH, lifecycle(phase, ready), lifecycle(phase, ready),
        100.0, 0, DECAY_SECONDS, String::new(), String::new(), Some(depot_profile()));
    system.insert(ball(DEPOT, 1, 90));
    system.insert(ball(ATTACKER, 1, 91));
    for target in [DEPOT, ATTACKER] {
        let fit = crate::services::fit::attributes::tests::ship_fit(&[]);
        let stats = ShipStats::from_fit(&fit.dogma, Key::Ship);
        system.install_condition(target, Condition { now: stats.max, stats, shield_at: filetime_now() }, fit);
    }
    let max_shield = system.actor_combat[&DEPOT].health.single().expect("ordinary depot").stats.max[0];
    (system, max_shield)
}

fn source(system: &mut System, type_id: i32, sequence: u64) -> DamageSource {
    let facts = system.prepare_combat_source(ATTACKER, None, None, Some(type_id),
        infinity_service::facts::FactOrigin::Natural, crate::space::targeting::next_generation(), sequence, sequence, |_| true).unwrap();
    DamageSource { attacker_id: Some(9), facts: Some(facts), ..Default::default() }
}

fn type_id(system: &System) -> i32 { system.ball(DEPOT).unwrap().type_id }

#[test]
fn crossing_hit_clamps_and_arms_while_deploying_and_empty_hits_cannot() {
    let (mut system, max_shield) = system_with(crate::services::ship::deployables::PHASE_ACTIVE);
    let threshold = max_shield * REINFORCE_SHIELD_FRACTION;
    assert!(system.set_condition_fraction_mask(DEPOT, 0b001, 0.40));
    let (initial_shield, initial_at, tau_ms) = {
        let condition = system.actor_combat[&DEPOT].health.single().expect("ordinary depot");
        (condition.now[0], condition.shield_at, condition.stats.shield_tau_ms)
    };
    let depot_type = type_id(&system);
    let src = source(&mut system, depot_type, 1);
    let outcome = system.apply_damage(DEPOT, [1e30; 4], src, false).unwrap().unwrap();
    assert!(!outcome.lethal);
    let condition = system.actor_combat[&DEPOT].health.single().expect("ordinary depot");
    assert!((condition.now[0] - threshold).abs() < 1e-6, "shield clamps at the threshold");
    assert_eq!(&condition.now[1..], &condition.stats.max[1..], "armor and hull stay untouched");
    let hit_at = condition.shield_at;
    let elapsed = hit_at.saturating_sub(initial_at).max(0) as f64 / FILETIME_SECOND as f64;
    let expected = crate::services::combat::groups_health::recharge(initial_shield, max_shield, tau_ms, elapsed) - threshold;
    assert!((outcome.dealt - expected).abs() < 1e-3, "dealt={}, expected={expected}, initial_at={initial_at}, hit_at={hit_at}", outcome.dealt);
    let row = system.deployable(DEPOT).unwrap();
    assert_eq!(row.current.phase, crate::services::ship::deployables::PHASE_REINFORCED);
    assert_eq!(row.current.revision, 1);
    assert!(row.current.phase_ready_at >= filetime_now() + depot_profile().reinforce_seconds * FILETIME_SECOND - FILETIME_SECOND,
        "the component countdown starts at the hit");

    // A hit at the threshold arms after spending only any shield recharged
    // between setting the threshold and accepting the hit.
    let (mut system, max_shield) = system_with(crate::services::ship::deployables::PHASE_ACTIVE);
    let threshold = max_shield * REINFORCE_SHIELD_FRACTION;
    assert!(system.set_condition_fraction_mask(DEPOT, 0b001, REINFORCE_SHIELD_FRACTION));
    let (initial_shield, initial_at, tau_ms) = {
        let condition = system.actor_combat[&DEPOT].health.single().expect("ordinary depot");
        (condition.now[0], condition.shield_at, condition.stats.shield_tau_ms)
    };
    let depot_type = type_id(&system);
    let src = source(&mut system, depot_type, 1);
    let outcome = system.apply_damage(DEPOT, [max_shield * 0.05; 4], src, false).unwrap().unwrap();
    assert!(!outcome.lethal);
    let hit_at = system.actor_combat[&DEPOT].health.single().expect("ordinary depot").shield_at;
    let elapsed = hit_at.saturating_sub(initial_at).max(0) as f64 / FILETIME_SECOND as f64;
    let expected = crate::services::combat::groups_health::recharge(initial_shield, max_shield, tau_ms, elapsed) - threshold;
    assert!((outcome.dealt - expected).abs() < 1e-3, "dealt={}, expected={expected}, initial_at={initial_at}, hit_at={hit_at}", outcome.dealt);
    let row = system.deployable(DEPOT).unwrap();
    assert_eq!(row.current.phase, crate::services::ship::deployables::PHASE_REINFORCED);
    let condition = system.actor_combat[&DEPOT].health.single().expect("ordinary depot");
    assert!((condition.now[0] - threshold).abs() < 1e-6, "shield stays at the threshold");

    // A still-deploying depot gets no protection at all.
    let (mut deploying, _) = system_with(crate::services::ship::deployables::PHASE_DEPLOYING);
    let depot_type = type_id(&deploying);
    let src = source(&mut deploying, depot_type, 1);
    let outcome = deploying.apply_damage(DEPOT, [1e30; 4], src, false).unwrap();
    assert!(outcome.is_none_or(|outcome| outcome.lethal), "an inactive depot gets no protection");
    assert_eq!(deploying.deployable(DEPOT).unwrap().current.phase, crate::services::ship::deployables::PHASE_DEPLOYING);
}

#[test]
fn reinforced_hit_is_immune_deadline_never_extends_and_forced_loss_still_kills() {
    let (mut system, _) = system_with(crate::services::ship::deployables::PHASE_ACTIVE);
    let depot_type = type_id(&system);
    let src = source(&mut system, depot_type, 1);
    system.apply_damage(DEPOT, [1e30; 4], src, false).unwrap().unwrap();
    assert!(system.depot_reinforced(DEPOT));
    let deadline = system.deployable(DEPOT).unwrap().current.phase_ready_at;
    assert!(system.is_damage_immune(DEPOT));
    let src = source(&mut system, depot_type, 2);
    assert!(system.apply_damage(DEPOT, [1e30; 4], src, false).unwrap().is_none());
    assert_eq!(system.deployable(DEPOT).unwrap().current.phase_ready_at, deadline);
    // A force loss ignores the immunity and kills normally.
    let forced = DamageSource { force_origin: Some(infinity_service::facts::FactOrigin::Gm), ..Default::default() };
    assert!(system.apply_damage(DEPOT, [0.0; 4], forced, true).unwrap().unwrap().lethal);
}

#[test]
fn exit_fold_zeroes_reanchors_and_rearms() {
    let (mut system, max_shield) = system_with(crate::services::ship::deployables::PHASE_ACTIVE);
    // The shared synthetic fit recharges in one second; use a slower shield
    // here so one second after exit remains below the reinforcement threshold.
    system.actor_combat.get_mut(&DEPOT).unwrap().health.single_mut().expect("ordinary depot").stats.shield_tau_ms = 1_000_000.0;
    let depot_type = type_id(&system);
    let src = source(&mut system, depot_type, 1);
    system.apply_damage(DEPOT, [1e30; 4], src, false).unwrap().unwrap();
    let deadline = filetime_now() - FILETIME_SECOND;
    {
        let row = system.deployables.by_item.get_mut(&DEPOT).unwrap();
        row.current = Lifecycle { phase_ready_at: deadline, ..row.current };
    }
    let revision = system.deployable(DEPOT).unwrap().current.revision;
    assert!(system.fold_due(DEPOT, DEPLOYMENT, revision));
    let row = system.deployable(DEPOT).unwrap();
    assert_eq!((row.current.phase, row.current.revision), (crate::services::ship::deployables::PHASE_ACTIVE, revision + 1));
    let (shield, shield_at, max_armor) = {
        let condition = system.actor_combat[&DEPOT].health.single().expect("ordinary depot");
        (condition.now[0], condition.shield_at, condition.stats.max[1])
    };
    assert_eq!((shield, shield_at), (0.0, deadline), "exit zeroes the shield at the deadline and recharges from there");
    // A hit below the threshold now lands normally into armor.
    let src = source(&mut system, depot_type, 2);
    system.apply_damage(DEPOT, [max_shield * 0.10; 4], src, false).unwrap().unwrap();
    assert_eq!(system.deployable(DEPOT).unwrap().current.phase, crate::services::ship::deployables::PHASE_ACTIVE);
    assert!(system.actor_combat[&DEPOT].health.single().expect("ordinary depot").now[1] < max_armor, "armor takes the below-threshold hit");
    // Reaching the threshold re-arms the next qualifying hit.
    assert!(system.set_condition_fraction_mask(DEPOT, 0b001, 0.30));
    let src = source(&mut system, depot_type, 3);
    system.apply_damage(DEPOT, [1e30; 4], src, false).unwrap().unwrap();
    assert_eq!(system.deployable(DEPOT).unwrap().current.phase, crate::services::ship::deployables::PHASE_REINFORCED);
}
