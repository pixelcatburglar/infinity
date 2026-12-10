use super::*;
use crate::services::drones::settings::{self, DroneSettings, Patch};
use crate::space::npc::{NpcBrain, NpcConfig};

fn ball(id: i64, pilot: Option<i64>, x: f64) -> Ball {
    Ball {
        id, type_id: 1, owner_id: pilot.unwrap_or(1), corp_id: 1, alliance_id: -1,
        char_id: pilot, signature_radius: Some(1.0), mode: MODE_STOP, radius: 1.0, mass: 1e6,
        max_vel: 0.0, agility: 1.0, speed_fraction: 0.0,
        pos: [x, 0.0, 0.0], vel: [0.0; 3], goto: [0.0; 3],
        old_pos: [x, 0.0, 0.0], old_vel: [0.0; 3], segment_acceleration: None,
        follow_id: 0, follow_range: 0.0, free: true, global: false, interactive: pilot.is_some(),
        massive: true, warp: crate::space::WarpState::default(), last_ms: 0, interpolation_anchor_ms: 0, effect_stamp: 0,
        cloak: 0, cloak_until: 0, health: [1.0; 3], launcher: 0, slim: Vec::new(),
    }
}

fn spec() -> DroneSpec {
    DroneSpec { type_id: 1, bandwidth: 5.0, scan_resolution: 100.0, control_range: 1000.0,
        cruise_speed: 0.0, chase_distance: 0.0,
        max_target_range: 1000.0, optimal_range: 100.0, orbit_range: 50.0, duration_ms: 1000.0, effect_id: Some(1) }
}

fn setup(base: i64) -> System {
    crate::tests::init_config();
    let mut s = System::new(1, Arc::default(), 1000);
    s.insert(ball(base, Some(base + 1), 0.0));
    let token = s.reserve_drone_launch(base + 1, base, &[5.0, 5.0], 2.0, 10.0).unwrap();
    let mut first = ball(base + 10, None, 10.0); first.owner_id = base + 1;
    let mut second = ball(base + 11, None, 10.0); second.owner_id = base + 1;
    let effects: DroneEffects = Arc::new(|_, _| Some(Box::pin(async {})));
    s.cancel_drone_launch(token);
    for drone in [second, first] {
        let id = drone.id;
        s.insert(drone);
        s.register_drone(id, spec(), effects.clone(), Some(base), Some(base + 1), false);
    }
    s
}

fn fixture_fit() -> crate::services::fit::Fit {
    crate::services::fit::Fit::for_space_type(infinity_sde::testing::types::combat_fixture(infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT)), 1, Vec::new())
}

fn npc(s: &mut System, id: i64, x: f64) {
    s.insert(ball(id, None, x));
    let fit = fixture_fit();
    let stats = crate::services::combat::groups_health::ShipStats::from_fit(&fit.dogma, infinity_dogma::Key::Ship);
    s.install_condition_with_key(id, crate::services::combat::groups_health::Condition {
        now: stats.max, stats, shield_at: infinity_core::time::filetime_now(),
    }, fit, infinity_dogma::Key::Ship);
    assert!(s.add_npc(id, NpcBrain::new(None, NpcConfig { fly_range: 20.0, aggro_range: 100.0,
        rate_of_fire_ms: 2500.0, scan_resolution: 100.0, repairs: (0.0, 0.0, 5000.0) },
        Arc::new(|_, _| Some(Box::pin(async {}))))));
}

fn preferences(owner: i64, aggressive: bool, focus_fire: bool) {
    settings::apply(owner, DroneSettings::default(), Patch { aggressive: Some(aggressive), focus_fire: Some(focus_fire) });
}

#[test]
fn passive_records_npc_attack_and_aggressive_idle_drones_engage() {
    let base = -720000; let owner = base + 1;
    settings::logged_off(owner);
    let mut s = setup(base); npc(&mut s, base + 40, 20.0);
    s.drone_attack(base + 40, base);
    s.think_drones();
    assert_eq!(s.drone(base + 10).unwrap().order(), DroneOrder::Idle);
    preferences(owner, true, true);
    s.think_drones();
    assert_eq!(s.drone(base + 10).unwrap().order(), DroneOrder::Engage(base + 40));
    settings::logged_off(owner);
}

#[test]
fn focus_and_round_robin_use_sorted_physical_ids() {
    for (base, focus) in [(-721000, true), (-722000, false)] {
        let owner = base + 1; settings::logged_off(owner);
        let mut s = setup(base); npc(&mut s, base + 41, 20.0); npc(&mut s, base + 40, 20.0);
        s.drone_attack(base + 41, base); s.drone_attack(base + 40, base);
        preferences(owner, true, focus); s.think_drones();
        assert_eq!(s.drone(base + 10).unwrap().order(), DroneOrder::Engage(base + 40));
        assert_eq!(s.drone(base + 11).unwrap().order(), DroneOrder::Engage(base + if focus { 40 } else { 41 }));
        settings::logged_off(owner);
    }
}

#[test]
fn explicit_orders_and_ineligible_sources_are_not_retargeted() {
    let base = -723000; let owner = base + 1;
    settings::logged_off(owner);
    let mut s = setup(base); npc(&mut s, base + 40, 2000.0); npc(&mut s, base + 41, 20.0);
    s.insert(ball(base + 42, Some(base + 2), 20.0));
    s.drone_attack(base + 40, base); s.drone_attack(base + 41, base); s.drone_attack(base + 42, base);
    s.remove_ball(base + 41);
    assert!(s.drone_order(base + 10, owner, base, DroneOrder::Guard(owner)));
    preferences(owner, true, true); s.think_drones();
    assert_eq!(s.drone(base + 10).unwrap().order(), DroneOrder::Guard(owner));
    assert_eq!(s.drone(base + 11).unwrap().order(), DroneOrder::Idle);
    settings::logged_off(owner);
}

#[test]
fn jam_and_controller_loss_prevent_acquisition() {
    let base = -724000; let owner = base + 1;
    settings::logged_off(owner);
    let mut s = setup(base); npc(&mut s, base + 40, 20.0);
    s.drone_attack(base + 40, base); preferences(owner, true, true);
    crate::services::combat::jamming::apply(&mut s, base + 40, base + 50, base, 10000.0);
    s.think_drones();
    assert_eq!(s.drone(base + 10).unwrap().order(), DroneOrder::Idle);
    s.drone_controller_lost(base);
    assert!(!s.drone_aggressors.contains_key(&owner));
    settings::logged_off(owner);
}

#[test]
fn dead_and_cloaked_aggressors_are_excluded() {
    let base = -725000; let owner = base + 1;
    settings::logged_off(owner);
    let mut s = setup(base); npc(&mut s, base + 40, 20.0); npc(&mut s, base + 41, 20.0);
    s.drone_attack(base + 40, base); s.drone_attack(base + 41, base);
    s.command(base + 40, |ball, _, _| { ball.health[2] = 0.0; Vec::new() });
    s.command(base + 41, |ball, _, _| { ball.cloak = 1; Vec::new() });
    s.tick(2000);
    preferences(owner, true, true); s.think_drones();
    assert_eq!(s.drone(base + 10).unwrap().order(), DroneOrder::Idle);
    assert_eq!(s.drone(base + 11).unwrap().order(), DroneOrder::Idle);
    settings::logged_off(owner);
}

fn install_combat(s: &mut System, id: i64) {
    let fit = fixture_fit();
    let stats = crate::services::combat::groups_health::ShipStats {
        max: [100.0; 3], resonance: [[1.0; 4]; 3], shield_tau_ms: 1e30,
        shield_uniformity: 1.0,
    };
    s.install_condition(id, crate::services::combat::groups_health::Condition {
        now: [99.0; 3], stats, shield_at: infinity_core::time::filetime_now() + infinity_core::consts::FILETIME_SECOND,
    }, fit);
}

#[test]
fn body_reinstall_and_retirement_preserve_receipt_ownership() {
    use infinity_service::facts::FactOrigin;
    use crate::space::combat_facts::Refusal;
    let mut s = setup(730_900);
    let id = 730_940;
    npc(&mut s, id, 20.0);
    let lower = crate::space::targeting::next_generation();
    let first = s.prepare_body_combat_source(id, None, None, None, FactOrigin::Natural, |s| s.is_npc(id)).unwrap();
    let upper = crate::space::targeting::next_generation();
    let body_generation = u64::from_be_bytes(first.activation[8..].try_into().unwrap());
    assert!(lower < body_generation && body_generation < upper);
    assert_eq!(first.sequence, 1);
    let record = &s.actor_combat[&id];
    let (condition, key) = (record.health.single().unwrap().clone(), record.fit_key);
    s.install_condition_with_key(id, condition, fixture_fit(), key);
    let second = s.prepare_body_combat_source(id, None, None, None, FactOrigin::Natural, |s| s.is_npc(id)).unwrap();
    assert_eq!((second.activation, second.sequence), (first.activation, first.sequence + 1));
    let (token, snapshot) = s.begin_combat_transition(id).unwrap();
    assert!(s.cancel_combat_transition(id, token, snapshot.generation));
    let (token, _) = s.begin_combat_transition(id).unwrap();
    assert!(s.remove_ball(id).is_some());
    let record = &s.actor_combat[&id];
    assert_eq!((record.body_source_generation, record.source_sequence), (None, 0));
    let at = s.combat_observed_time();
    let facts = s.combat_facts.as_mut().unwrap();
    let receipt = facts.reserve_damage(first, &first.entity, at).unwrap();
    facts.release(receipt);
    assert!(matches!(facts.reserve_damage(first, &first.entity, at), Err(Refusal::Replay)));
    facts.finish_attempt(&second);
    assert!(s.commit_combat_transition(id, token));
    let other = id + 1;
    npc(&mut s, other, 40.0);
    let pending = s.prepare_body_combat_source(other, None, None, None, FactOrigin::Natural, |s| s.is_npc(other)).unwrap();
    let (token, _) = s.begin_combat_transition(other).unwrap();
    assert!(s.commit_combat_transition(other, token));
    assert!(s.ball(other).is_some());
    let at = s.combat_observed_time();
    let facts = s.combat_facts.as_mut().unwrap();
    let receipt = facts.reserve_damage(pending, &pending.entity, at).unwrap();
    facts.release(receipt);
}

#[test]
fn body_transfer_and_fallback_install_start_new_activations() {
    use infinity_service::facts::FactOrigin;
    let id = 731_040;
    let mut source = setup(731_000);
    npc(&mut source, id, 20.0);
    let old = source.prepare_body_combat_source(id, None, None, None, FactOrigin::Natural, |s| s.is_npc(id)).unwrap();
    let record = &source.actor_combat[&id];
    let (condition, key) = (record.health.single().unwrap().clone(), record.fit_key);
    source.install_condition_with_key(id, condition, fixture_fit(), key);
    let next = source.prepare_body_combat_source(id, None, None, None, FactOrigin::Natural, |s| s.is_npc(id)).unwrap();
    assert_eq!((next.activation, next.sequence), (old.activation, old.sequence + 1));
    assert!(source.set_condition_fraction_mask(id, 0b010, 0.5));
    assert_eq!(source.repair_condition(id, 1, 1.0, crate::space::combat::RepairSource::Remote(old)).unwrap(), crate::space::combat::RepairOutcome::Accepted { changed: true });
    let frame = crate::space::snapshot::capture_fact_checkpoint(&mut source).unwrap().unwrap();
    let later = source.prepare_body_combat_source(id, None, None, None, FactOrigin::Natural, |s| s.is_npc(id)).unwrap();
    assert_eq!(source.repair_condition(id, 1, 1.0, crate::space::combat::RepairSource::Remote(later)).unwrap(), crate::space::combat::RepairOutcome::Accepted { changed: true });
    frame.acknowledge(&mut source, &crate::space::combat::squadron::CommittedCheckpoint::default());
    assert!(source.combat_facts.as_ref().unwrap().is_dirty());
    let snapshot = source.combat_condition_snapshot(id).unwrap();
    let mut destination = setup(732_000);
    destination.add_persistent_ship(ball(id, None, 20.0));
    install_combat(&mut destination, id);
    assert!(destination.add_npc(id, NpcBrain::new(None, NpcConfig { fly_range: 20.0, aggro_range: 100.0,
        rate_of_fire_ms: 2500.0, scan_resolution: 100.0, repairs: (0.0, 0.0, 5000.0) },
        Arc::new(|_, _| Some(Box::pin(async {}))))));
    let existing = destination.prepare_body_combat_source(id, None, None, None, FactOrigin::Natural, |s| s.is_npc(id)).unwrap();
    let generation = destination.persistent_generation(id).unwrap();
    let key = destination.actor_combat[&id].fit_key;
    assert!(!destination.transfer_combat_state(id, generation + 1, snapshot.clone(), fixture_fit(), key, crate::space::combat::cargo::TransferSource::Captured));
    assert_eq!((destination.actor_combat[&id].body_source_generation, destination.actor_combat[&id].source_sequence),
        (Some(u64::from_be_bytes(existing.activation[8..].try_into().unwrap())), existing.sequence));
    assert!(destination.transfer_combat_state(id, generation, snapshot, fixture_fit(), key, crate::space::combat::cargo::TransferSource::Captured));
    let new = destination.prepare_body_combat_source(id, None, None, None, FactOrigin::Natural, |s| s.is_npc(id)).unwrap();
    assert_ne!(new.activation, old.activation);
    assert_eq!(new.sequence, 1);
    assert_ne!(new.activation, existing.activation);
    destination.finish_combat_attempt(&existing);
    source.finish_combat_attempt(&old);
    source.finish_combat_attempt(&next);
    destination.finish_combat_attempt(&new);
}

#[test]
fn native_remote_repair_captures_capped_layers_and_local_is_not_a_fact() {
    use crate::lua::events::{GameEvent, combat::HpLayer}; use infinity_core::binary_amount::BinaryAmount; use infinity_service::facts::FactOrigin;
    use crate::space::combat::RepairSource;
    for (layer, expected) in [(0, HpLayer::Shield), (1, HpLayer::Armor), (2, HpLayer::Hull)] {
        let base = 730_000 + layer as i64 * 100;
        let mut s = setup(base);
        install_combat(&mut s, base);
        install_combat(&mut s, base + 10);
        npc(&mut s, base + 40, 20.0);
        s.actor_combat.get_mut(&(base + 40)).unwrap().health.single_mut().unwrap().now = [99.0; 3];
        s.actor_combat.get_mut(&(base + 40)).unwrap().health.single_mut().unwrap().shield_at = infinity_core::time::filetime_now() + infinity_core::consts::FILETIME_SECOND;
        let source = s.prepare_body_combat_source(base + 10, None, Some(1), None, FactOrigin::Natural, |_| true).unwrap();
        assert_eq!(source.actual_actor_character, Some(base + 1));
        assert_eq!(source.context.ship_id, Some(base));
        assert_eq!(s.repair_condition(base + 40, layer, 0.25, RepairSource::Local).unwrap(), crate::space::combat::RepairOutcome::Accepted { changed: true });
        assert!(!s.combat_facts.as_ref().unwrap().is_dirty());
        assert_eq!(s.repair_condition(base + 40, layer, 10.0, RepairSource::Remote(source)).unwrap(), crate::space::combat::RepairOutcome::Accepted { changed: true });
        assert_eq!(s.actor_combat[&(base + 40)].health.single().unwrap().now[layer], 100.0);
        let at = s.combat_fact_time();
        let batch = s.combat_facts.as_mut().unwrap().capture(at).unwrap().unwrap();
        let events = batch.events();
        assert_eq!(events.len(), 2);
        assert!(matches!(&events[1].event, GameEvent::CombatActionsApplied { actions, .. }
            if actions.len() == 1 && actions[0].amounts[layer] == BinaryAmount::from_f64(0.75).unwrap()));
        match &events[0].event {
            GameEvent::RemoteRepairApplied { char_id, source: physical, target, layer, slices, .. } => {
                assert_eq!(*char_id, Some(base + 1));
                assert_eq!(physical.item_id, base + 10);
                assert_eq!(target.item_id, base + 40);
                assert_eq!(*layer, expected);
                assert_eq!(slices[0].amount, BinaryAmount::from_f64(0.75).unwrap());
                assert_eq!(slices[0].successful_count, 1);
            }
            _ => panic!("expected one remote repair fact"),
        }
    }
}

#[test]
fn native_repair_full_refuses_before_mutation_but_local_still_repairs() {
    use infinity_service::facts::FactOrigin;
    use crate::space::{combat::RepairSource, combat_facts::{CombatFacts, Refusal}};
    let base = 731_000;
    let mut s = setup(base);
    install_combat(&mut s, base);
    install_combat(&mut s, base + 10);
    npc(&mut s, base + 40, 20.0);
    npc(&mut s, base + 41, 20.0);
    s.actor_combat.get_mut(&(base + 40)).unwrap().health.single_mut().unwrap().now[1] = 90.0;
    s.actor_combat.get_mut(&(base + 41)).unwrap().health.single_mut().unwrap().now[1] = 90.0;
    // A controlled remote repair needs one aggregate key and one action slot.
    s.combat_facts = Some(CombatFacts::new(7, 1, 2, 4));
    let first = s.prepare_body_combat_source(base + 10, None, Some(1), None, FactOrigin::Natural, |_| true).unwrap();
    assert_eq!(s.repair_condition(base + 40, 1, 1.0, RepairSource::Remote(first)).unwrap(), crate::space::combat::RepairOutcome::Accepted { changed: true });
    let second = s.prepare_body_combat_source(base + 10, None, Some(1), None, FactOrigin::Natural, |_| true).unwrap();
    let before = s.actor_combat[&(base + 41)].health.single().unwrap().now;
    assert!(matches!(s.repair_condition(base + 41, 1, 1.0, RepairSource::Remote(second)), Err(Refusal::Full)));
    assert_eq!(s.actor_combat[&(base + 41)].health.single().unwrap().now, before);
    assert_eq!(s.repair_condition(base + 41, 1, 1.0, RepairSource::Local).unwrap(), crate::space::combat::RepairOutcome::Accepted { changed: true });
    assert_eq!(s.actor_combat[&(base + 41)].health.single().unwrap().now[1], before[1] + 1.0);
    let refusal = crate::services::combat::capacity::refusal(1);
    assert!(crate::services::combat::capacity::is_refusal(&refusal));
    assert!(matches!(refusal, infinity_service::call::CallError::User { .. }));
}

#[test]
fn drone_repair_freezes_source_and_controller_but_samples_target_at_impact() {
    use crate::lua::events::{GameEvent}; use infinity_service::facts::FactOrigin;
    use crate::space::combat::RepairSource;
    let base = 732_000;
    let mut s = setup(base);
    install_combat(&mut s, base);
    install_combat(&mut s, base + 10);
    npc(&mut s, base + 40, 20.0);
    s.actor_combat.get_mut(&(base + 40)).unwrap().health.single_mut().unwrap().now[1] = 90.0;
    let source = s.prepare_body_combat_source(base + 10, None, Some(1), None, FactOrigin::Natural, |_| true).unwrap();
    let controller_incarnation = source.controller_incarnation;
    s.command(base, |ball, _, _| { ball.corp_id = 42; ball.alliance_id = 43; Vec::new() });
    s.command(base + 10, |ball, _, _| { ball.corp_id = 44; Vec::new() });
    s.command(base + 40, |ball, _, _| { ball.corp_id = 45; Vec::new() });
    s.tick(2000);
    assert_eq!(source.context.corporation_id, Some(1));
    assert_eq!(source.controller_incarnation, controller_incarnation);
    assert_eq!(s.repair_condition(base + 40, 1, 1.0, RepairSource::Remote(source)).unwrap(), crate::space::combat::RepairOutcome::Accepted { changed: true });
    let at = s.combat_fact_time();
    let batch = s.combat_facts.as_mut().unwrap().capture(at).unwrap().unwrap();
    let events = batch.events();
    match &events[0].event {
        GameEvent::RemoteRepairApplied { char_id, context, source: physical, target, .. } => {
            assert_eq!(*char_id, Some(base + 1));
            assert_eq!(context.corporation_id, Some(1));
            assert_eq!(context.ship_id, Some(base));
            assert_eq!(physical.corporation_id, Some(1));
            assert_eq!(target.corporation_id, Some(45));
        }
        _ => panic!("expected remote repair fact"),
    }
}

#[test]
fn moving_outside_action_range_discards_paused_repair_cast() {
    use infinity_service::facts::FactOrigin;
    let base = 733_000;
    let mut s = setup(base);
    install_combat(&mut s, base);
    install_combat(&mut s, base + 10);
    npc(&mut s, base + 40, 20.0);
    assert!(s.drone_order(base + 10, base + 1, base, DroneOrder::Engage(base + 40)));
    let generation = s.drone(base + 10).unwrap().order_generation();
    let facts = s.prepare_body_combat_source(base + 10, None, Some(1), None, FactOrigin::Natural, |_| true).unwrap();
    let token = crate::services::effects::space_source::PreparedCombatAttempt::new(facts, std::sync::Weak::new(), 1);
    s.drone_store_combat_attempt(base + 10, generation, token);
    s.command(base + 40, |ball, _, _| { ball.pos = [200.0, 0.0, 0.0]; ball.old_pos = ball.pos; Vec::new() });
    s.tick(2000);
    s.think_drones();
    assert!(s.drone_take_combat_attempt(base + 10, generation).is_none());
    assert!(!s.combat_facts.as_ref().unwrap().is_dirty());
    s.finish_combat_attempt(&facts);
}

#[test]
fn npc_remote_repair_journals_without_a_fabricated_pilot() {
    use crate::lua::events::{GameEvent}; use infinity_service::facts::FactOrigin;
    use crate::space::combat::RepairSource;
    let base = 734_000;
    let mut s = setup(base);
    npc(&mut s, base + 40, 20.0);
    npc(&mut s, base + 41, 20.0);
    s.actor_combat.get_mut(&(base + 41)).unwrap().health.single_mut().unwrap().now[2] = 90.0;
    let source = s.prepare_body_combat_source(base + 40, None, Some(1), None, FactOrigin::Natural, |_| true).unwrap();
    assert!(source.source_is_npc);
    assert_eq!(source.actual_actor_character, None);
    assert_eq!(source.controller_incarnation, None);
    assert_eq!(s.repair_condition(base + 41, 2, 2.0, RepairSource::Remote(source)).unwrap(), crate::space::combat::RepairOutcome::Accepted { changed: true });
    let at = s.combat_fact_time();
    let events = s.combat_facts.as_mut().unwrap().capture(at).unwrap().unwrap().events();
    match &events[0].event {
        GameEvent::RemoteRepairApplied { char_id, context, source, target, layer, slices, .. } => {
            assert_eq!(*char_id, None);
            assert_eq!(context.ship_id, None);
            assert_eq!(source.item_id, base + 40);
            assert_eq!(target.item_id, base + 41);
            assert_eq!(*layer, crate::lua::events::combat::HpLayer::Hull);
            assert_eq!(slices[0].amount, infinity_core::binary_amount::BinaryAmount::from_f64(2.0).unwrap());
        }
        _ => panic!("expected NPC remote repair fact"),
    }
}

#[test]
fn target_loss_discards_pending_drone_repair() {
    use infinity_service::facts::FactOrigin;
    let base = 735_000;
    let mut s = setup(base);
    install_combat(&mut s, base);
    install_combat(&mut s, base + 10);
    npc(&mut s, base + 40, 20.0);
    assert!(s.drone_order(base + 10, base + 1, base, DroneOrder::Engage(base + 40)));
    let generation = s.drone(base + 10).unwrap().order_generation();
    let facts = s.prepare_body_combat_source(base + 10, None, Some(1), None, FactOrigin::Natural, |_| true).unwrap();
    let token = crate::services::effects::space_source::PreparedCombatAttempt::new(facts, std::sync::Weak::new(), 1);
    s.drone_store_combat_attempt(base + 10, generation, token);
    s.remove_ball(base + 40);
    s.think_drones();
    assert!(s.drone_take_combat_attempt(base + 10, generation).is_none());
    assert!(!s.combat_facts.as_ref().unwrap().is_dirty());
    s.finish_combat_attempt(&facts);
}

async fn native_drone_fixture(base: i64) -> (System, DroneEffects, i32) {
    use crate::services::{drones::worker, effects::{registry, EffectKind}, fit::{Fit}};
    use infinity_dogma::Key;
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let ty = sde.types.iter().find(|ty| {
        if ty.published != Some(true) || ty.category_id != Some(infinity_core::consts::CATEGORY_DRONE) { return false; }
        let fit = Fit::for_space_type(sde.clone(), ty.type_id, Vec::new());
        worker::spec(&fit.dogma, Key::Ship, ty.type_id).unwrap().effect_id
            .and_then(|id| registry::resolve(&sde, id))
            .is_some_and(|effect| matches!(effect.kind, EffectKind::Turret))
    }).expect("published turret drone").type_id;
    let mut s = setup(base);
    s.projection_sde = Some(sde.clone());
    install_combat(&mut s, base);
    s.remove_ball(base + 10);
    let mut physical = ball(base + 10, None, 10.0);
    physical.type_id = ty;
    physical.owner_id = base + 1;
    s.insert(physical);
    let fit = Fit::for_space_type(sde, ty, Vec::new());
    let mut spec = worker::spec(&fit.dogma, Key::Ship, ty).unwrap();
    spec.scan_resolution = 0.0;
    spec.control_range = 1000.0;
    spec.max_target_range = 1000.0;
    spec.optimal_range = 1000.0;
    spec.duration_ms = 1000.0;
    let callback = worker::effects(db, std::sync::Weak::new(), 1);
    s.register_drone(base + 10, spec, callback.clone(), Some(base), Some(base + 1), false);
    install_combat(&mut s, base + 10);
    npc(&mut s, base + 40, 20.0);
    (s, callback, ty)
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE"]
async fn full_native_replay_admission_does_not_queue_drone_cycle() {
    use infinity_service::facts::FactOrigin;
    use crate::space::combat_facts::CombatFacts;
    let base = 736_000;
    let (mut s, callback, ty) = native_drone_fixture(base).await;
    assert!(s.drone_order(base + 10, base + 1, base, DroneOrder::Engage(base + 40)));
    s.think_drones();
    let drone = s.drone_snapshot(base + 10).unwrap();
    assert!(s.drone_valid(drone.id(), base + 40, drone.order_generation()));
    s.combat_facts = Some(CombatFacts::new(7, 1, 1, 4));
    let guard = crate::services::effects::space_source::SourceGuard::Drone {
        source: drone.id(), target: base + 40, generation: drone.order_generation(),
    };
    let outstanding = s.prepare_body_combat_source(drone.id(), None, None, Some(ty), FactOrigin::Natural,
        move |s| guard.valid(s)).unwrap();
    let before = s.combat_condition_snapshot(base + 40).unwrap().single().unwrap().now;
    assert!(callback(&mut s, DroneAction::Cycle { drone, target: base + 40, phase: DronePhase::Begin }).is_none());
    assert_eq!(s.combat_condition_snapshot(base + 40).unwrap().single().unwrap().now, before);
    assert!(!s.combat_facts.as_ref().unwrap().is_dirty());
    s.finish_combat_attempt(&outstanding);
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE"]
async fn invalid_delegation_idles_before_full_native_admission() {
    use infinity_service::facts::FactOrigin;
    use crate::space::combat_facts::{CombatFacts, Refusal};
    use crate::services::effects::space_source::SourceGuard;
    let base = 737_000;
    let delegate = base + 2;
    let (mut s, callback, ty) = native_drone_fixture(base).await;
    s.insert(ball(base + 20, Some(delegate), 0.0));
    assert!(!crate::services::fleets::same_fleet(base + 1, delegate));
    for order in [DroneOrder::Assist(delegate), DroneOrder::Guard(delegate)] {
        assert!(s.drone_order(base + 10, base + 1, base, order));
        if matches!(order, DroneOrder::Assist(_)) { s.drone_attack(base + 20, base + 40); }
        else { s.drone_attack(base + 40, base + 20); }
        s.think_drones();
        let drone = s.drone_snapshot(base + 10).unwrap();
        let id = drone.id();
        let generation = drone.order_generation();
        let effect_id = drone.record.spec.effect_id;
        let guard = SourceGuard::Drone { source: id, target: base + 40, generation };
        assert_eq!(drone.order(), order);
        assert!(s.drone_valid(id, base + 40, generation));
        assert!(!guard.valid(&s));
        s.combat_facts = Some(CombatFacts::new(7, 1, 1, 4));
        let outstanding = s.prepare_body_combat_source(id, None, None, Some(ty), FactOrigin::Natural,
            move |s| s.drone_valid(id, base + 40, generation)).unwrap();
        assert!(matches!(s.prepare_body_combat_source(id, None, effect_id.map(i64::from), Some(ty),
            FactOrigin::Natural, move |s| s.drone_valid(id, base + 40, generation)), Err(Refusal::Full)));
        assert!(callback(&mut s, DroneAction::Cycle { drone, target: base + 40, phase: DronePhase::Begin }).is_none());
        let state = s.drone_snapshot(base + 10).unwrap();
        s.finish_combat_attempt(&outstanding);
        assert_eq!(state.order(), DroneOrder::Idle);
        assert_eq!(state.record.target, None);
    }
}
