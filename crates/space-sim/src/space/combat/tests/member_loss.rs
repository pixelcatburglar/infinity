//! One shared matrix for an owned squadron member loss.
//! Hits go through the real plan and commit. The durable proof itself is the DAO test.
use infinity_core::time::{filetime_now};
use super::*;
use crate::services::fit::{Fit};
use infinity_dogma::Key;
use crate::space::combat::squadron::{self, LossProof};

/// Client `inventorycommon.const.flagFighterTube0`; a carrier tube flag is never zero.
const TUBE_FLAG: i32 = 159;

/// The carrier binding the loss transaction locks before it clears it.
fn binding(controller: i64) -> infinity_storage::dao::items::fighters::Binding {
    infinity_storage::dao::items::fighters::Binding {
        roster_generation: 1, controller_ship_id: Some(7), controller_character_id: Some(controller), tube_flag: Some(TUBE_FLAG),
    }
}

/// Actor-level stand-in for the fenced preimage: only its binding identity is
/// read here, because the durable rows are proven by the DAO and runner tests.
fn preimage(controller: i64) -> squadron::LossPreimage {
    squadron::LossPreimage {
        binding: binding(controller),
        item: infinity_storage::dao::items::fighters::LockedItem { quantity: 1, owner_id: 1, type_id: 1, location_id: 0, flag_id: 0, singleton: true },
        members: Vec::new(),
    }
}


fn scene(size: u8) -> (System, f64, u64, std::cell::Cell<u64>) {
    crate::tests::init_config();
    let mut system = System::default();
    let good = Fit::for_space_type(infinity_sde::testing::types::combat_fixture(infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT)), 1, Vec::new());
    let capacity = ShipStats::from_fit(&good.dogma, Key::Ship).max[0];
    // A squadron ball has no pilot of its own; the controller comes from the durable binding.
    system.add_persistent_ship(crate::space::fighters::tests::ball(8, None));
    system.add_persistent_ship(crate::space::fighters::tests::ball(3, Some(3)));
    let admission = system.admit_squadron(8, crate::space::fighters::SquadronPlacement::ExistingPersistent).unwrap();
    system.install_squadron(admission, crate::space::fighters::tests::prepared(super::squadron(size), Fit::for_space_type(infinity_sde::testing::types::combat_fixture(infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT)), 1, Vec::new()), Key::Ship).unwrap());
    system.install_condition(3, Condition { now: [capacity; 3], stats: ShipStats::from_fit(&good.dogma, Key::Ship), shield_at: filetime_now() }, good);
    (system, capacity, crate::space::targeting::next_generation(), std::cell::Cell::new(0))
}

fn hit(system: &mut System, activation: u64, sequence: &std::cell::Cell<u64>, raw: f64) -> Option<ActorDamageOutcome> {
    let next = sequence.get() + 1;
    sequence.set(next);
    let facts = system.prepare_combat_source(3, None, None, Some(4), infinity_service::facts::FactOrigin::Natural, activation, next, 1, |_| true).ok()?;
    let plan = system.plan_damage(8, [raw, 0.0, 0.0, 0.0], DamageSource { facts: Some(facts), ..Default::default() }, false, system.combat_observed_time(), Absorption::Fitted)?;
    system.commit_damage_plan(plan, None)
}

#[test]
fn owned_batch_keeps_one_stack_while_the_next_casualty_waits() {
    let (mut system, capacity, activation, sequence) = scene(3);
    let opened = hit(&mut system, activation, &sequence, f64::MAX).unwrap();
    let owned = opened.member_loss.unwrap();
    assert_eq!(owned.members[0].quantity, 3);

    assert!(hit(&mut system, activation, &sequence, f64::MAX).unwrap().member_loss.is_none());
    let queued = &system.actor_combat[&8].member_loss_queue;
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].members[0].quantity, 0);
    assert_eq!(system.actor_combat[&8].member_loss.as_ref().unwrap().token, owned.token);
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().front().unwrap().ordinal, 2);
    let survivor = hit(&mut system, activation, &sequence, 10.0).unwrap();
    assert!(survivor.member_loss.is_none());
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().members()[2].shield, capacity - 10.0);
    system.actor_combat.get_mut(&8).unwrap().health.squadron_mut().unwrap().members_mut()[2].shield = 4.0;
    assert!(crate::services::combat::fighter_loss::apply(&mut system, &owned, LossProof::RolledBack).is_ok());
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().members()[2].shield, 4.0);
    assert_eq!(system.actor_combat[&8].member_loss.as_ref().unwrap().members[0].quantity, 3);
}

#[test]
fn unknown_keeps_the_token_and_a_commit_publishes_then_removes_the_ball() {
    let (mut system, capacity, activation, sequence) = scene(2);
    let (tx, mut notices) = tokio::sync::mpsc::unbounded_channel();
    system.registry.register_pilot(4, tx);
    let first = hit(&mut system, activation, &sequence, f64::MAX).unwrap().member_loss.unwrap();
    // A later hit on the surviving member must stay in the actor and never be overwritten.
    assert!(hit(&mut system, activation, &sequence, 1.0).unwrap().member_loss.is_none());
    let survivor = system.actor_combat[&8].health.squadron().unwrap().members()[1].shield;
    assert!(survivor > 0.0 && survivor < capacity);
    assert!(crate::services::combat::fighter_loss::apply(&mut system, &first, LossProof::Unknown).is_err());
    system.actor_combat.get_mut(&8).unwrap().member_loss.as_mut().unwrap().preimage = Some(preimage(4));
    let retained = system.actor_combat[&8].member_loss.clone().unwrap();
    assert!(!retained.in_flight && retained.token == first.token && retained.preimage == Some(preimage(4)));
    let claimed = squadron::claim_member_losses(&mut system);
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].1.preimage, Some(preimage(4)));
    assert!(squadron::claim_member_losses(&mut system).is_empty());
    // The partial commit publishes the smaller squadron and keeps the ball and the later hit.
    assert!(crate::services::combat::fighter_loss::apply(&mut system, &claimed[0].1, LossProof::Committed { preimage: Some(preimage(4)) }).is_ok());
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().members()[1].shield, survivor);
    assert_eq!(system.ball(8).unwrap().health[0], survivor / capacity);
    assert_wire(&system.damage_state(8).unwrap(), survivor / capacity, 0.0, 1.0, 1.0);
    assert_eq!(system.ball(8).unwrap().slim.iter().find(|(key, _)| *key == "fighter.squadronSize").unwrap().1.as_int(), Some(1));
    assert_eq!(notices.try_recv().unwrap(), ("OnInSpaceSquadronSizeChanged".to_string(), vec![marshal::Value::Int(8), marshal::Value::Int(1)]));
    // The last member is admitted by the same actor state and only its commit removes the ball.
    let last = hit(&mut system, activation, &sequence, f64::MAX).unwrap().member_loss.unwrap();
    assert_eq!(last.members[0].quantity, 1);
    assert!(system.ball(8).is_some() && system.actor_combat.contains_key(&8));
    assert!(crate::services::combat::fighter_loss::apply(&mut system, &last, LossProof::Committed { preimage: Some(preimage(4)) }).is_ok());
    assert_eq!(notices.try_recv().unwrap(), ("OnInSpaceSquadronSizeChanged".to_string(), vec![marshal::Value::Int(8), marshal::Value::Int(0)]));
    assert_eq!(notices.try_recv().unwrap(), ("OnFighterRemovedFromController".to_string(), vec![marshal::Value::Int(8), marshal::Value::Int(i64::from(TUBE_FLAG))]));
    assert!(notices.try_recv().is_err());
    assert!(system.ball(8).is_none() && system.actor_combat.get(&8).is_none());
}

#[test]
fn a_settled_member_is_absent_from_the_next_checkpoint() {
    let (mut system, _capacity, activation, sequence) = scene(3);
    let opened = hit(&mut system, activation, &sequence, f64::MAX).unwrap().member_loss.unwrap();
    assert!(crate::services::combat::fighter_loss::apply(&mut system, &opened, LossProof::Committed { preimage: None }).is_ok());
    let capture = system.capture_dirty_condition(8, true, system.nativefact_clock).unwrap();
    let members = capture.squadron().unwrap().members.iter().map(|member| member.ordinal).collect::<Vec<_>>();
    assert!(!members.contains(&0));
    assert!(members.contains(&1) && members.contains(&2));
}

#[test]
fn a_newer_shield_blocks_restore_of_the_captured_member() {
    let (mut system, capacity, activation, sequence) = scene(3);
    let _ = hit(&mut system, activation, &sequence, f64::MAX).unwrap();
    let captured = squadron::LossMember {
        roster_generation: 1, ordinal: 0, incarnation: 7, checkpoint_revision: 0, shield: capacity, quantity: 3,
        owner_id: 1, location_id: system.id, type_id: 1, singleton: true,
    };
    system.actor_combat.get_mut(&8).unwrap().health.squadron_mut().unwrap().members_mut()[0].shield = 4.0;
    assert!(!squadron::restore_pending(system.actor_combat.get_mut(&8).unwrap().health.squadron_mut().unwrap(), &captured));
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().members()[0].shield, 4.0);
}

#[test]
fn two_member_losses_keep_a_survivor_then_destroy_the_ball() {
    use crate::space::combat::squadron::{LossMember, MemberLossBatch};
    let member = |ordinal, incarnation| crate::space::fighters::tests::member(ordinal, incarnation, 1, 0, 100.0, 100.0, [1.0; 4]);
    let mut squadron = crate::space::fighters::tests::squadron(vec![member(0, 11), member(1, 12)]).unwrap();
    let first = squadron.plan_hit([100.0, 0.0, 0.0, 0.0], false).unwrap();
    assert!(squadron.apply_hit(&first) && first.killed);
    let second = squadron.plan_hit([100.0, 0.0, 0.0, 0.0], false).unwrap();
    assert!(squadron.apply_hit(&second) && second.killed);
    let loss = |ordinal, incarnation| MemberLossBatch {
        token: 9, squadron_id: 5, generation: 3, settled_at: 1, terminal: false, in_flight: true, preimage: None, pending_damage: None, completion: None,
        members: vec![LossMember { roster_generation: 1, ordinal, incarnation, checkpoint_revision: 0, shield: 100.0, quantity: 1, owner_id: 1, location_id: 1, type_id: 1, singleton: true }],
    };
    let mut system = System::default();
    system.insert(crate::space::fighters::tests::ball(5, None));
    system.actor_combat.insert(5, ActorCombatRecord {
        _ship_pin: None,
        health: Health::Squadron(squadron), fit: Fit::for_space_type(std::sync::Arc::new(infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT)), 1, Vec::new()),
        fit_key: Key::Ship, fit_revision: 0, membership_generation: 3, body_source_generation: None, source_sequence: 0, assembly: None, revision: 2, saved_revision: 1,
        character_timer: None, contributions: std::collections::HashMap::new(), phase: CombatPhase::Live, pending: None,
        member_loss: Some(loss(0, 11)), member_loss_queue: vec![loss(1, 12)], stack: 2, loaded: std::collections::HashMap::new(), spool_readouts: Vec::new(),
        modules: Default::default(),
        // This HP-only synthetic record has never loaded cold law inputs.
        law: crate::space::combat::law::LawSlot::unavailable(),
        reactive_armor: None,
    });
    let (settled, promoted) = crate::services::combat::fighter_loss::apply(&mut system, &loss(0, 11), LossProof::Committed { preimage: None }).unwrap();
    assert!(settled);
    assert!(system.ball(5).is_some());
    assert!(system.actor_combat[&5].health.squadron().unwrap().pending().contains(&1));
    let promoted = promoted.unwrap();
    assert_eq!((promoted.members[0].ordinal, promoted.members[0].incarnation, promoted.members[0].quantity), (1, 12, 1));
    let (settled, next) = crate::services::combat::fighter_loss::apply(&mut system, &promoted, LossProof::Committed { preimage: None }).unwrap();
    assert!(settled && next.is_none());
    assert!(system.ball(5).is_none() && system.actor_combat.get(&5).is_none());
}

fn assert_wire(value: &marshal::Value, shield: f64, tau: f64, armor: f64, hull: f64) {
    let marshal::Value::Tuple(layers) = value else { panic!("damage state must be a tuple") };
    let marshal::Value::Tuple(inner) = &layers[0] else { panic!("shield layer must be a tuple") };
    assert_eq!(inner[0], marshal::Value::Float(shield));
    assert_eq!(inner[1], marshal::Value::Float(tau));
    assert!(matches!(inner[2], marshal::Value::Int(_)), "the timestamp is the live filetime");
    assert_eq!(layers[1], marshal::Value::Float(armor));
    assert_eq!(layers[2], marshal::Value::Float(hull));
}

#[test]
fn ordinary_ship_wire_keeps_its_layers_and_the_shared_recharge_tau() {
    let mut system = System::default();
    let mut ship = crate::space::fighters::tests::ball(1, Some(3));
    ship.health = [0.5, 0.75, 1.0];
    system.insert(ship);
    assert_wire(&system.damage_state(1).unwrap(), 0.5, crate::space::DAMAGE_STATE_SHIELD_RECHARGE_TAU, 0.75, 1.0);
    assert!(system.damage_state(2).is_none(), "an unknown ball has no damage state");
}

#[test]
fn live_squadron_wire_is_the_front_fraction_without_recharge() {
    let (system, _capacity, _activation, _sequence) = scene(2);
    let front = system.actor_combat[&8].health.squadron().unwrap().front().unwrap().fraction();
    assert!(front > 0.0);
    assert_wire(&system.damage_state(8).unwrap(), front, 0.0, 1.0, 1.0);
}

#[test]
fn the_pending_last_member_still_reports_live_layers() {
    let (mut system, _capacity, activation, sequence) = scene(1);
    let opened = hit(&mut system, activation, &sequence, f64::MAX).unwrap();
    assert!(opened.member_loss.is_some() && system.ball(8).is_some());
    assert_wire(&system.damage_state(8).unwrap(), 0.0, 0.0, 1.0, 1.0);
}

#[test]
fn a_settled_squadron_reports_zero_layers_before_removal() {
    let (mut system, _capacity, activation, sequence) = scene(1);
    let opened = hit(&mut system, activation, &sequence, f64::MAX).unwrap();
    let own = opened.member_loss.unwrap();
    assert!(system.actor_combat[&8].health.squadron().unwrap().pending().contains(&0));
    assert_wire(&system.damage_state(8).unwrap(), 0.0, 0.0, 1.0, 1.0);
    // The real actor step settles the pending member; only the caller's publish removes
    // the ball, so the terminal wire is observable before removal.
    assert!(matches!(
        squadron::settle_member_loss(&mut system, 8, own.token, own.generation),
        squadron::LossStep::Settled { .. }
    ));
    assert!(system.ball(8).is_some());
    assert_wire(&system.damage_state(8).unwrap(), 0.0, 0.0, 0.0, 0.0);
}

#[cfg(feature = "tests-space")] #[test]
fn squadron_install_plans_one_member_and_keeps_a_single_ship() {
    let mut system = System::default();
    let ball = crate::space::Ball {
        id: 8, type_id: 1, owner_id: 1, corp_id: 1, alliance_id: -1, char_id: None,
        signature_radius: None, mode: crate::space::MODE_STOP, radius: 1.0, mass: 1.0,
        max_vel: 0.0, agility: 1.0, speed_fraction: 0.0, pos: [0.0; 3], vel: [0.0; 3],
        goto: [0.0; 3], follow_id: 0, old_pos: [0.0; 3], old_vel: [0.0; 3],
        segment_acceleration: None, follow_range: 0.0, free: true, global: false, massive: true,
        interactive: true, warp: crate::space::WarpState::default(), last_ms: 0,
        interpolation_anchor_ms: 0, effect_stamp: 0, cloak: 0, cloak_until: 0,
        health: [1.0; 3], launcher: 0, slim: Vec::new(),
    };
    let fit = || Fit::for_space_type(infinity_sde::testing::types::combat_fixture(infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT)), 1, Vec::new());
    let good = fit();
    let stats = ShipStats::from_fit(&good.dogma, Key::Ship);
    let empty = Fit::for_space_type(std::sync::Arc::new(infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT)), 1, Vec::new());
    let members = squadron(3).members().to_vec();
    assert!(crate::space::fighters::FittedSquadron::new(empty, Key::Ship).is_err());
    system.add_persistent_ship(ball.clone());
    assert!(system.admit_squadron(8, crate::space::fighters::SquadronPlacement::ExistingPersistent).is_ok());
    let mut duplicate = members.clone();
    duplicate[1].incarnation = duplicate[0].incarnation;
    assert!(crate::space::fighters::tests::squadron(duplicate).is_none());
    let admission = system.admit_squadron(8, crate::space::fighters::SquadronPlacement::ExistingPersistent).unwrap();
    system.install_squadron(admission, crate::space::fighters::tests::prepared(crate::space::fighters::tests::squadron(members).unwrap(), fit(), Key::Ship).unwrap());
    assert!(system.admit_squadron(8, crate::space::fighters::SquadronPlacement::ExistingPersistent).is_err());
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().members()[0].shield, stats.max[0]);
    assert_eq!(system.actor_combat[&8].fit_key, Key::Ship);
    let mut source_ball = ball.clone();
    source_ball.id = 3;
    system.add_persistent_ship(source_ball);
    system.install_condition(3, Condition { now: stats.max, stats: stats.clone(), shield_at: filetime_now() }, fit());
    let activation = crate::space::targeting::next_generation();
    let mut sequence = 0u64;
    let hit = |system: &mut System, sequence: &mut u64, target, raw: [f64; 4], flat| {
        *sequence += 1;
        let facts = system.prepare_combat_source(3, None, None, Some(4), infinity_service::facts::FactOrigin::Natural, activation, *sequence, 1, |_| true).unwrap();
        let source = DamageSource { facts: Some(facts), ..Default::default() };
        if flat { system.apply_flat_damage(target, raw[0], source) } else { system.apply_damage(target, raw, source, false) }
    };
    let first = hit(&mut system, &mut sequence, 8, [50.0, 0.0, 0.0, 0.0], false).unwrap().unwrap();
    assert_eq!(first.dealt, 50.0);
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().members()[1].shield, stats.max[0]);
    let killed = hit(&mut system, &mut sequence, 8, [stats.max[0], 0.0, 0.0, 0.0], false).unwrap().unwrap();
    assert_eq!(killed.dealt, stats.max[0] - 50.0);
    assert!(system.actor_combat[&8].health.squadron().unwrap().pending().contains(&0));
    assert_eq!(system.combat_phase(8), Some(CombatPhase::Live));
    let before_members = system.actor_combat[&8].health.squadron().unwrap().members().to_vec();
    let before_pending = system.actor_combat[&8].health.squadron().unwrap().pending().clone();
    let before_revision = system.actor_combat[&8].revision;
    sequence += 1;
    let forced_facts = system.prepare_combat_source(3, None, None, Some(4), infinity_service::facts::FactOrigin::Natural, activation, sequence, 1, |_| true).unwrap();
    let forced = DamageSource { facts: Some(forced_facts), force_origin: Some(infinity_service::facts::FactOrigin::Gm), ..Default::default() };
    assert!(system.apply_damage(8, [10.0, 0.0, 0.0, 0.0], forced, true).unwrap().is_none());
    let after = system.actor_combat[&8].health.squadron().unwrap();
    assert_eq!(system.combat_phase(8), Some(CombatPhase::Live));
    assert_eq!(system.actor_combat[&8].revision, before_revision);
    assert_eq!(after.pending(), &before_pending);
    assert_eq!(after.members(), before_members.as_slice());
    assert_eq!(hit(&mut system, &mut sequence, 8, [20.0, 0.0, 0.0, 0.0], false).unwrap().unwrap().dealt, 20.0);
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().front().unwrap().ordinal, 1);
    assert_eq!(hit(&mut system, &mut sequence, 8, [10.0, 0.0, 0.0, 0.0], true).unwrap().unwrap().dealt, 10.0);
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().members()[2].shield, stats.max[0]);
    hit(&mut system, &mut sequence, 8, [1e9, 0.0, 0.0, 0.0], false).unwrap().unwrap();
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().pending().len(), 2);
    assert_eq!(system.combat_phase(8), Some(CombatPhase::Live));
    let loss = system.actor_combat[&8].member_loss.clone().unwrap();
    assert_eq!(system.actor_combat[&8].member_loss_queue.len(), 1);
    assert!(squadron::release_member_loss(&mut system, 8, loss.token, loss.generation));
    assert_eq!(system.actor_combat[&8].member_loss.as_ref().map(|batch| batch.token), Some(loss.token));
    let mut ship = ball;
    ship.id = 9;
    system.add_persistent_ship(ship);
    system.install_condition(9, Condition { now: stats.max, stats: stats.clone(), shield_at: filetime_now() }, good);
    let ship_hit = hit(&mut system, &mut sequence, 9, [10.0, 0.0, 0.0, 0.0], false).unwrap().unwrap();
    assert!(ship_hit.new[0] < stats.max[0] && system.actor_combat[&9].health.single().is_some());
    sequence += 1;
    let facts = system.prepare_combat_source(3, None, None, Some(4), infinity_service::facts::FactOrigin::Natural, activation, sequence, 1, |_| true).unwrap();
    let at = system.combat_observed_time();
    let stale = system.plan_damage(8, [10.0, 0.0, 0.0, 0.0], DamageSource { facts: Some(facts), ..Default::default() }, false, at, Absorption::Fitted).unwrap();
    let revision = system.actor_combat[&8].revision;
    system.actor_combat.get_mut(&8).unwrap().revision = revision + 1;
    assert!(system.commit_damage_plan(stale, None).is_none());
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().members()[2].shield, stats.max[0]);
    sequence += 1;
    let roster_facts = system.prepare_combat_source(3, None, None, Some(4), infinity_service::facts::FactOrigin::Natural, activation, sequence, 1, |_| true).unwrap();
    let roster = system.plan_damage(8, [10.0, 0.0, 0.0, 0.0], DamageSource { facts: Some(roster_facts), ..Default::default() }, false, system.combat_observed_time(), Absorption::Fitted).unwrap();
    system.actor_combat.get_mut(&8).unwrap().health.squadron_mut().unwrap().members_mut()[2].roster_generation = 9;
    assert!(system.commit_damage_plan(roster, None).is_none());
    system.actor_combat.get_mut(&8).unwrap().health.squadron_mut().unwrap().members_mut()[2].roster_generation = 1;
    sequence += 1;
    let shield_facts = system.prepare_combat_source(3, None, None, Some(4), infinity_service::facts::FactOrigin::Natural, activation, sequence, 1, |_| true).unwrap();
    let shield = system.plan_damage(8, [10.0, 0.0, 0.0, 0.0], DamageSource { facts: Some(shield_facts), ..Default::default() }, false, system.combat_observed_time(), Absorption::Fitted).unwrap();
    system.actor_combat.get_mut(&8).unwrap().health.squadron_mut().unwrap().members_mut()[2].shield = 1.0;
    assert!(system.commit_damage_plan(shield, None).is_none());
    assert_eq!(system.actor_combat[&8].health.squadron().unwrap().members()[2].shield, 1.0);
    let revision = system.actor_combat[&8].revision;
    assert!(!system.refresh_fitted_stats(8) && system.actor_combat[&8].revision == revision);
}

#[test]
fn terminal_completion_requires_original_committed_take_and_never_replays() {
    use crate::services::combat::fighter_loss::{self, MemberLossDisposition, test_support};
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    for rollback in [true, false] {
        let (mut system, _, _, _) = scene(2);
        let fired = Arc::new(AtomicUsize::new(0));
        let observed = fired.clone();
        let completion = test_support::completion(move |system, disposition, _| {
            assert!(system.actor_combat[&8].member_loss.is_none());
            assert!(system.ball(8).is_some(), "continuation precedes original removal");
            if disposition == MemberLossDisposition::Committed {
                assert_eq!(system.actor_combat[&8].stack, 0);
                observed.fetch_add(1, Ordering::SeqCst);
            }
            Box::pin(async {})
        });
        let at = system.nativefact_clock;
        let batch = squadron::expend_cohort(&mut system, 8, at, Some(completion)).unwrap();
        if rollback {
            assert!(!system.try_defer(async {}), "standalone actor has no deferred worker");
        }
        let mut stale = batch.clone();
        stale.token += 1;
        assert_eq!(fighter_loss::apply(&mut system, &stale, LossProof::Committed { preimage: None }).unwrap().0, false);
        assert_eq!(fired.load(Ordering::SeqCst), 0);
        assert!(fighter_loss::apply(&mut system, &batch, LossProof::Unknown).is_err());
        assert_eq!(fired.load(Ordering::SeqCst), 0);
        assert!(system.actor_combat[&8].member_loss.as_ref().unwrap().completion.is_some());
        let claimed = squadron::claim_member_losses(&mut system);
        assert_eq!(claimed.len(), 1);
        let proof = if rollback { LossProof::RolledBack } else { LossProof::Committed { preimage: None } };
        assert!(fighter_loss::apply(&mut system, &claimed[0].1, proof.clone()).unwrap().0);
        assert_eq!(fired.load(Ordering::SeqCst), usize::from(!rollback));
        assert_eq!(system.ball(8).is_some(), rollback);
        assert!(!fighter_loss::apply(&mut system, &batch, proof).unwrap().0);
        assert_eq!(fired.load(Ordering::SeqCst), usize::from(!rollback));
    }
}
