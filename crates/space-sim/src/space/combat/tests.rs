use crate::services::fit::Fit;
#[cfg(feature = "tests-space")]
use infinity_core::time::filetime_now;
use super::*;
#[cfg(feature = "tests-space")]
use super::absorption::{absorb_flat_preserving_overdamage, absorb_preserving_overdamage};

#[cfg(any(feature = "tests-ships", feature = "tests-slash"))]
pub(crate) fn cached_fitting(s: &System, ship: i64, module: i64, attr: i32) -> Option<(f64, Option<(bool, bool)>)> {
    let fit = &s.actor_combat.get(&ship)?.fit;
    Some((fit.dogma.value(Key::Ship, attr), fit.dogma.module_state(module)))
}

#[cfg(any(feature = "tests-ships", feature = "tests-slash"))]
pub(crate) fn cached_overloaded(s: &System, ship: i64, module: i64) -> Option<bool> {
    s.actor_combat.get(&ship)?.fit.dogma.nodes().get(&infinity_dogma::Key::Module(module)).map(|node| node.overloaded)
}

#[cfg(any(feature = "tests-ships", feature = "tests-effects"))]
pub(crate) fn cached_module_attribute(
    s: &System, ship: i64, module: i64, attr: i32,
) -> Option<(f64, Option<u64>)> {
    let fit = &s.actor_combat.get(&ship)?.fit;
    fit.dogma.module_state(module)?;
    Some((fit.dogma.value(Key::Module(module), attr), fit.projection_revision()))
}

impl System {
    #[cfg(any(feature = "tests-services", feature = "tests-space"))]
    pub(crate) fn dying_snapshot(&self, ship: i64) -> Option<Arc<FirstLethalSnapshot>> {
        match self.actor_combat.get(&ship)?.pending.as_ref()? {
            PendingCombat::Dying { snapshot, .. } => Some(Arc::clone(snapshot)),
            PendingCombat::Transition { .. } | PendingCombat::ArrivalAction { .. } => None,
        }
    }

    #[cfg(any(feature = "tests-space", feature = "tests-combat"))]
    pub(crate) fn pending_reconciliations(&self) -> Vec<(i64, u64, u64)> {
        self.actor_combat.iter().filter_map(|(&ship, record)| {
            record.pending.as_ref().map(|pending| (ship, record.membership_generation,
                match pending {
                    PendingCombat::Dying { token, .. } | PendingCombat::Transition { token, .. } | PendingCombat::ArrivalAction { token, .. } => *token,
                }))
        }).collect()
    }
}

#[cfg(feature = "tests-space")]
fn condition(now: [f64; 3]) -> Condition {
    Condition {
        stats: ShipStats { max: [100.0, 200.0, 300.0], resonance: [[1.0; 4]; 3], shield_tau_ms: 1e30, shield_uniformity: 1.0 },
        now,
        shield_at: filetime_now() + FILETIME_SECOND,
    }
}
#[cfg(feature = "tests-space")] #[test]
fn combat_clock_never_regresses_before_actor_tick() {
    let mut system = System::default();
    let future = filetime_now().saturating_add(FILETIME_SECOND);
    system.nativefact_clock = future;
    assert_eq!(system.combat_fact_time(), future);
    assert_eq!(system.combat_fact_time(), future);
    assert_eq!(system.now_ms(), 0);
}


#[cfg(feature = "tests-space")] #[test]
fn typed_damage_spills_once_and_preserves_existing_overdamage() {
    let mut c = condition([10.0, 20.0, 30.0]);
    let absorbed = absorb_preserving_overdamage(&mut c, [35.0, 0.0, 0.0, 0.0]);
    assert_eq!(absorbed.layers, [10.0, 20.0, 5.0]);
    assert_eq!(c.now, [0.0, 0.0, 25.0]);
    // Armor takes the whole 20 after resistance 1; shield and hull add nothing.
    assert_eq!(absorbed.armor, [20.0, 0.0, 0.0, 0.0]);
    let mut typed = condition([0.0, 10.0, 0.0]);
    typed.stats.resonance[1] = [0.5, 0.25, 0.0, 1.0];
    // Products 4, 2, 0, 8 sum to 14; 10 of 14 HP clips them to 20/7, 10/7, 0, 40/7.
    let clipped = absorb_preserving_overdamage(&mut typed, [8.0, 8.0, 8.0, 8.0]);
    assert_eq!(clipped.layers, [0.0, 10.0, 0.0]);
    assert!(clipped.armor.iter().zip([20.0 / 7.0, 10.0 / 7.0, 0.0, 40.0 / 7.0])
        .all(|(got, want)| (got - want).abs() < 1e-9));
    let mut shield = condition([50.0, 0.0, 100.0]);
    shield.stats.resonance[0][0] = 0.5;
    assert_eq!(absorb_preserving_overdamage(&mut shield, [20.0, 0.0, 0.0, 0.0]).armor, [0.0; 4]);
    let mut hull = condition([0.0, 0.0, 100.0]);
    hull.stats.resonance[2][3] = 0.5;
    assert_eq!(absorb_preserving_overdamage(&mut hull, [0.0, 0.0, 0.0, 20.0]).armor, [0.0; 4]);
    let mut c = condition([0.0, -30.0, 30.0]);
    assert_eq!(absorb_preserving_overdamage(&mut c, [5.0, 0.0, 0.0, 0.0]).layers, [0.0, 0.0, 5.0]);
    assert_eq!(c.now, [0.0, -30.0, 25.0]);
}

#[cfg(feature = "tests-space")] #[test]
fn flat_damage_ignores_resonance_and_spills_layers() {
    let mut c = condition([10.0, 20.0, 30.0]);
    c.stats.resonance = [[0.5; 4]; 3];
    // 40 flat is not halved by resonance: 10 shield, 20 armor, 10 hull spill.
    assert_eq!(absorb_flat_preserving_overdamage(&mut c, 40.0), [10.0, 20.0, 10.0]);
    assert_eq!(c.now, [0.0, 0.0, 20.0]);
    let mut c = condition([10.0, 0.0, 30.0]);
    c.stats.resonance = [[0.1; 4]; 3];
    assert_eq!(absorb_flat_preserving_overdamage(&mut c, 50.0), [10.0, 0.0, 30.0]);
    assert_eq!(c.now, [0.0, 0.0, 0.0]);
}

#[cfg(feature = "tests-space")] #[test]
fn rebase_retains_overdamage_and_unchanged_stats_do_not_reanchor() {
    let mut c = condition([80.0, 50.0, 70.0]);
    let original = c.stats.clone();
    let anchor = c.shield_at;
    assert!(!rebase_condition(&mut c, original.clone()));
    assert_eq!(c.shield_at, anchor);
    let mut smaller = original.clone();
    smaller.max = [60.0, 100.0, 100.0];
    assert!(rebase_condition(&mut c, smaller));
    assert_eq!(c.now, [60.0, -50.0, -130.0]);
    assert!(rebase_condition(&mut c, original));
    assert!((c.now[0] - 60.0).abs() < 1e-9);
    assert_eq!(&c.now[1..], &[50.0, 70.0]);
}

#[cfg(feature = "tests-space")] #[test]
fn rebase_samples_shield_at_old_rate_and_new_anchor() {
    let mut c = condition([25.0, 100.0, 200.0]);
    c.stats.shield_tau_ms = 10_000.0;
    c.shield_at = filetime_now() - FILETIME_SECOND;
    let old = c.clone();
    let mut stats = old.stats.clone();
    stats.shield_tau_ms = 100_000.0;
    let before = filetime_now();
    assert!(rebase_condition(&mut c, stats));
    let after = filetime_now();
    assert!((before..=after).contains(&c.shield_at));
    let elapsed = (c.shield_at - old.shield_at) as f64 / FILETIME_SECOND as f64;
    let expected = recharge(old.now[0], old.stats.max[0], old.stats.shield_tau_ms, elapsed);
    assert!((c.now[0] - expected).abs() < 1e-9);
    assert_eq!(&c.now[1..], &old.now[1..]);
}

#[cfg(feature = "tests-space")] #[test]
fn fitted_maxima_and_resistance_preserve_condition() {
    let mut c = condition([80.0, 150.0, 210.0]);
    let original = c.stats.clone();
    let mut changed = original.clone();
    changed.max = [60.0, 300.0, 400.0];
    changed.resonance[0][0] = 0.5;
    assert!(rebase_condition(&mut c, changed));
    assert_eq!(c.now, [60.0, 250.0, 310.0]);
    assert_eq!(absorb_preserving_overdamage(&mut c, [20.0, 0.0, 0.0, 0.0]).layers, [10.0, 0.0, 0.0]);
    assert_eq!(c.now[0], 50.0);
    assert!(rebase_condition(&mut c, original.clone()));
    assert!((c.now[0] - 50.0).abs() < 1e-9);
    assert_eq!(&c.now[1..], &[150.0, 210.0]);
    assert_eq!(absorb_preserving_overdamage(&mut c, [20.0, 0.0, 0.0, 0.0]).layers, [20.0, 0.0, 0.0]);
    let mut boundary = original;
    boundary.max = [20.0, 50.0, 90.0];
    assert!(rebase_condition(&mut c, boundary));
    assert_eq!(c.now, [20.0, 0.0, 0.0]);
}

#[cfg(feature = "tests-space")] #[test]
fn active_module_assistance_uses_resident_flags() {
    crate::tests::init_config();
    let install = |disallow: f64, active: bool| {
        let mut fit = crate::services::fit::attributes::tests::module_fit(
            infinity_sde::testing::types::combat_fixture(infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT)), 1, 1, true);
        assert!(fit.apply_committed_fitting(&crate::services::fit::attributes::CommittedFitting::overridden_attributes(
            vec![(Key::Module(2), ATTR_DISALLOW_ASSISTANCE, Some(disallow))])));
        fit.dogma.set_module_active(2, active);
        let mut system = System::default();
        system.install_condition(1, condition([100.0, 200.0, 300.0]), fit);
        system
    };
    let links = crate::space::sovereignty::links::assistance_blocked;
    let (inactive, zeroed, active) = (install(1.0, false), install(0.0, true), install(1.0, true));
    // An inactive or zeroed `disallowAssistance` answers by the Entosis rule
    // alone; the active module's positive value is what blocks on its own.
    assert_eq!(assistance_blocked(&inactive, 1), links(&inactive, 1));
    assert_eq!(assistance_blocked(&zeroed, 1), links(&zeroed, 1));
    assert!(assistance_blocked(&active, 1) && !links(&active, 1));
    assert!(!assistance_blocked(&System::default(), 9));
}
#[cfg(feature = "tests-space")] #[test]
fn floored_resonance_reaches_absorbed_damage_and_repair_stays_unscaled() {
    crate::tests::init_config();
    let floor = infinity_config::game().combat.resonance_floor;
    assert_eq!(floor, 0.05);
    // A drone node's overrides pin all twelve resonances below the floor;
    // ShipStats must carry the boundary value, not the raw base.
    use infinity_core::consts::dogma::{
        ATTR_ARMOR_EM_DAMAGE_RESONANCE, ATTR_ARMOR_EXPLOSIVE_DAMAGE_RESONANCE,
        ATTR_ARMOR_KINETIC_DAMAGE_RESONANCE, ATTR_ARMOR_THERMAL_DAMAGE_RESONANCE,
        ATTR_SHIELD_EM_DAMAGE_RESONANCE, ATTR_SHIELD_EXPLOSIVE_DAMAGE_RESONANCE,
        ATTR_SHIELD_KINETIC_DAMAGE_RESONANCE, ATTR_SHIELD_THERMAL_DAMAGE_RESONANCE,
        ATTR_STRUCTURE_EM_DAMAGE_RESONANCE, ATTR_STRUCTURE_EXPLOSIVE_DAMAGE_RESONANCE,
        ATTR_STRUCTURE_KINETIC_DAMAGE_RESONANCE, ATTR_STRUCTURE_THERMAL_DAMAGE_RESONANCE};
    let resonance = [
        ATTR_SHIELD_EM_DAMAGE_RESONANCE, ATTR_SHIELD_THERMAL_DAMAGE_RESONANCE,
        ATTR_SHIELD_KINETIC_DAMAGE_RESONANCE, ATTR_SHIELD_EXPLOSIVE_DAMAGE_RESONANCE,
        ATTR_ARMOR_EM_DAMAGE_RESONANCE, ATTR_ARMOR_THERMAL_DAMAGE_RESONANCE,
        ATTR_ARMOR_KINETIC_DAMAGE_RESONANCE, ATTR_ARMOR_EXPLOSIVE_DAMAGE_RESONANCE,
        ATTR_STRUCTURE_EM_DAMAGE_RESONANCE, ATTR_STRUCTURE_THERMAL_DAMAGE_RESONANCE,
        ATTR_STRUCTURE_KINETIC_DAMAGE_RESONANCE, ATTR_STRUCTURE_EXPLOSIVE_DAMAGE_RESONANCE,
    ].map(|attr| (attr, 0.01));
    let mut fit = Fit::for_space_type(infinity_sde::testing::types::combat_fixture(infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT)), 1, Vec::new());
    fit.dogma.include_drone(7, 1, resonance.to_vec());
    let stats = ShipStats::from_fit(&fit.dogma, Key::Drone(7));
    assert!(stats.resonance.iter().flatten().all(|value| *value == floor));
    // Every channel absorbs raw x floor, not raw x 0.01: 5% of the hit lands.
    for channel in 0..4 {
        let mut c = Condition { stats: stats.clone(), now: stats.max, shield_at: filetime_now() };
        let mut raw = [0.0; 4];
        raw[channel] = 20.0;
        let dealt = absorb_preserving_overdamage(&mut c, raw).layers;
        assert!((dealt[0] - 20.0 * floor).abs() < 1e-9, "channel {channel}: {dealt:?}");
        assert_eq!(&dealt[1..], &[0.0, 0.0]);
    }
    // Armor and hull absorb through their own floored resonance rows once the
    // layers above are gone.
    let mut c = Condition { stats: stats.clone(), now: [0.0, stats.max[1], stats.max[2]], shield_at: filetime_now() };
    let dealt = absorb_preserving_overdamage(&mut c, [0.0, 0.0, 20.0, 0.0]).layers;
    assert!((dealt[1] - 20.0 * floor).abs() < 1e-9);
    let mut c = Condition { stats: stats.clone(), now: [0.0, 0.0, stats.max[2]], shield_at: filetime_now() };
    let dealt = absorb_preserving_overdamage(&mut c, [0.0, 0.0, 0.0, 20.0]).layers;
    assert!((dealt[2] - 20.0 * floor).abs() < 1e-9);
    // Overflow re-applies the floored resonance at each layer on the way down.
    let mut c = Condition { stats: stats.clone(), now: stats.max, shield_at: filetime_now() };
    let dealt = absorb_preserving_overdamage(&mut c, [4000.0, 0.0, 0.0, 0.0]).layers;
    assert!((dealt[0] - 100.0).abs() < 1e-9);
    assert!((dealt[1] - 100.0).abs() < 1e-9);
    assert!(dealt[2] < 1e-9, "hull keeps nearly all its hitpoints: {dealt:?}");
    // Repair restores the raw amount; resonance never scales it.
    let mut system = System::default();
    system.install_condition_with_key(1, Condition {
        stats, now: [100.0, 50.0, 100.0], shield_at: filetime_now() }, fit, Key::Drone(7));
    assert_eq!(system.repair_condition(1, 1, 25.0, RepairSource::Local).unwrap(), RepairOutcome::Accepted { changed: true });
    assert_eq!(system.actor_combat.get(&1).unwrap().health.single().unwrap().now[1], 75.0);
}

#[cfg(feature = "tests-space")] #[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn hub_damage_immunity_covers_single_and_area_native_paths() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let ty = sde.types.iter().find(|ty| {
        if ty.category_id != Some(infinity_core::consts::CATEGORY_SHIP) { return false; }
        let fit = Fit::for_space_type(sde.clone(), ty.type_id, Vec::new());
        let stats = ShipStats::from_fit(&fit.dogma, Key::Ship);
        stats.max.iter().all(|x| x.is_finite() && *x > 10.0)
            && stats.resonance.iter().all(|layer| layer[0].is_finite() && (0.0..=1.0).contains(&layer[0]) && layer[0] > 0.0)
    }).unwrap().type_id;
    let fit = Fit::for_space_type(sde.clone(), ty, Vec::new());
    let stats = ShipStats::from_fit(&fit.dogma, Key::Ship);
    let ball = crate::space::Ball {
        id: 1, type_id: ty, owner_id: 1, corp_id: 1, alliance_id: -1, char_id: Some(2),
        signature_radius: None, mode: crate::space::MODE_STOP, radius: 1.0, mass: 1.0,
        max_vel: 0.0, agility: 1.0, speed_fraction: 0.0, pos: [0.0; 3], vel: [0.0; 3],
        goto: [0.0; 3], follow_id: 0, old_pos: [0.0; 3], old_vel: [0.0; 3],
        segment_acceleration: None, follow_range: 0.0, free: true, global: false, massive: true,
        interactive: true, warp: crate::space::WarpState::default(), last_ms: 0,
        interpolation_anchor_ms: 0, effect_stamp: 0, cloak: 0, cloak_until: 0,
        health: [1.0; 3], launcher: 0, slim: Vec::new(),
    };
    let mut system = System::default();
    system.insert(ball.clone());
    system.install_condition(1, Condition { now: stats.max, stats: stats.clone(), shield_at: filetime_now() }, fit);
    let before_force = system.actor_combat[&1].health.single().unwrap().now;
    let force_revision = system.actor_combat[&1].revision;
    system.sovereignty.hub = Some(1);
    let force_source = DamageSource { force_origin: Some(infinity_service::facts::FactOrigin::Gm), ..Default::default() };
    assert!(system.apply_damage(1, [0.0; 4], force_source, true).unwrap().is_none());
    assert_eq!(system.actor_combat[&1].health.single().unwrap().now, before_force);
    assert_eq!(system.actor_combat[&1].revision, force_revision);
    assert_eq!(system.combat_phase(1), Some(CombatPhase::Live));
    assert!(system.combat_facts.is_none());
    system.sovereignty.hub = None;
    let mut source_ball = ball;
    source_ball.id = 3;
    source_ball.char_id = Some(3);
    system.insert(source_ball);
    system.install_condition(3, Condition { now: stats.max, stats, shield_at: filetime_now() },
        Fit::for_space_type(sde, ty, Vec::new()));
    let activation = crate::space::targeting::next_generation();
    let facts = system.prepare_combat_source(3, None, None, Some(4),
        infinity_service::facts::FactOrigin::Natural, activation, 1, 1, |_| true).unwrap();
    let source = DamageSource { attacker_id: Some(3), facts: Some(facts), ..Default::default() };
    system.observe_combat_utc().unwrap();
    let at = system.combat_observed_time();
    let raw = [1.0, 0.0, 0.0, 0.0];
    assert!(system.plan_damage(1, raw, source.clone(), false, at, Absorption::Fitted).is_some());
    assert!(system.plan_area_damage(1, raw, source.clone(), at).is_some());
    let before = system.actor_combat[&1].health.single().unwrap().now;
    let revision = system.actor_combat[&1].revision;
    assert!(!system.combat_facts.as_ref().unwrap().is_dirty());
    system.sovereignty.hub = Some(1);
    assert!(system.apply_damage(1, raw, source.clone(), false).unwrap().is_none());
    assert_eq!(system.actor_combat[&1].health.single().unwrap().now, before);
    assert_eq!(system.actor_combat[&1].revision, revision);
    assert_eq!(system.combat_phase(1), Some(CombatPhase::Live));
    assert!(!system.combat_facts.as_ref().unwrap().is_dirty());
    assert!(system.plan_area_damage(1, raw, source, system.combat_observed_time()).is_none());
}


#[cfg(feature = "tests-space")] #[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn actor_dirty_ack_and_lethal_rollback_fences() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let ty = sde.types.iter().find(|ty| {
        if ty.category_id != Some(infinity_core::consts::CATEGORY_SHIP) { return false; }
        let fit = Fit::for_space_type(sde.clone(), ty.type_id, Vec::new());
        let stats = ShipStats::from_fit(&fit.dogma, Key::Ship);
        stats.max.iter().all(|x| x.is_finite() && *x > 10.0)
            && stats.resonance.iter().all(|layer| layer[0].is_finite() && (0.0..=1.0).contains(&layer[0]) && layer[0] > 0.0)
    }).unwrap().type_id;
    let fit = Fit::for_space_type(sde.clone(), ty, Vec::new());
    let stats = ShipStats::from_fit(&fit.dogma, Key::Ship);
    let ball = crate::space::Ball {
        id: 1, type_id: ty, owner_id: 1, corp_id: 1, alliance_id: -1, char_id: Some(2),
        signature_radius: None, mode: crate::space::MODE_STOP, radius: 1.0, mass: 1.0,
        max_vel: 0.0, agility: 1.0, speed_fraction: 0.0, pos: [0.0; 3], vel: [0.0; 3],
        goto: [0.0; 3], follow_id: 0, old_pos: [0.0; 3], old_vel: [0.0; 3],
        segment_acceleration: None, follow_range: 0.0, free: true, global: false, massive: true,
        interactive: true, warp: crate::space::WarpState::default(), last_ms: 0,
        interpolation_anchor_ms: 0, effect_stamp: 0, cloak: 0, cloak_until: 0,
        health: [1.0; 3], launcher: 0, slim: Vec::new(),
    };
    let mut system = System::default();
    system.insert(ball.clone());
    system.install_condition(1, Condition { now: stats.max, stats: stats.clone(), shield_at: filetime_now() }, fit);
    assert!(system.install_pilot_npc_ignored(2, 1, true));
    for (id, character) in [(3, Some(3)), (4, None)] {
        let mut source_ball = ball.clone();
        source_ball.id = id;
        source_ball.char_id = character;
        system.insert(source_ball);
        system.install_condition(id, Condition { now: stats.max, stats: stats.clone(), shield_at: filetime_now() },
            Fit::for_space_type(sde.clone(), ty, Vec::new()));
    }
    let activation = crate::space::targeting::next_generation();
    assert!(system.capture_dirty_condition(1, true, system.combat_observed_time()).is_none());
    assert_eq!(system.repair_condition(1, 1, 0.0, RepairSource::Local).unwrap(), RepairOutcome::NotApplied);
    let make = |system: &mut System, item, sequence| system.prepare_combat_source(item, None, None, Some(4),
        infinity_service::facts::FactOrigin::Natural, activation, sequence, 1, |_| true).unwrap();
    let first = DamageSource { attacker_id: Some(3), illegal: true, facts: Some(make(&mut system, 3, 1)), ..Default::default() };
    assert_eq!(system.apply_damage(1, [0.0; 4], first.clone(), false).unwrap().unwrap().dealt, 0.0);
    assert!(system.capture_dirty_condition(1, true, system.combat_observed_time()).is_none());
    let first = DamageSource { facts: Some(make(&mut system, 3, 2)), ..first };
    let hit = system.apply_damage(1, [1.0, 0.0, 0.0, 0.0], first.clone(), false).unwrap().unwrap();
    let after_hit = system.actor_combat[&1].health.single().unwrap().now;
    assert!(matches!(system.apply_damage(1, [1.0, 0.0, 0.0, 0.0], first, false), Err(crate::space::combat_facts::Refusal::Replay)));
    assert_eq!(system.actor_combat[&1].health.single().unwrap().now, after_hit);
    assert!(hit.dealt > 0.0 && !hit.lethal);
    assert!(system.capture_dirty_condition(1, false, system.combat_observed_time()).is_none());
    let captured = system.capture_dirty_condition(1, true, system.combat_observed_time()).unwrap().single().unwrap().clone();
    let second = DamageSource { attacker_id: Some(3), weapon_type_id: Some(4), facts: Some(make(&mut system, 3, 3)), ..Default::default() };
    assert!(system.apply_damage(1, [1.0, 0.0, 0.0, 0.0], second.clone(), false).unwrap().unwrap().dealt > 0.0);
    assert!(!system.acknowledge_condition(1, captured.generation, captured.revision));
    let current = system.capture_dirty_condition(1, true, system.combat_observed_time()).unwrap().single().unwrap().clone();
    assert!(system.acknowledge_condition(1, current.generation, current.revision));
    assert!(system.capture_dirty_condition(1, true, system.combat_observed_time()).is_none());
    let mut expired = system.actor_combat[&1].contributions[&3].clone();
    expired.attacker_id = 5;
    expired.last_damage_at = 0;
    system.actor_combat.get_mut(&1).unwrap().contributions.insert(5, expired);
    system.wake_pending_combat();
    assert!(!system.actor_combat[&1].contributions.contains_key(&5));
    assert!(system.actor_combat[&1].contributions.contains_key(&3));
    assert!(system.mark_condition_dirty(1, current.generation));
    let second = DamageSource { facts: Some(make(&mut system, 3, 4)), ..second };
    let lethal = system.apply_damage(1, [1e30, 0.0, 0.0, 0.0], second, false).unwrap().unwrap();
    let snapshot = lethal.first_lethal.unwrap();
    assert!(snapshot.pending_damage.is_some());
    assert_eq!(snapshot.victim.item_id, 1);
    let before_death = system.capture_dirty_condition(1, true, system.combat_observed_time()).unwrap().single().unwrap().clone();
    assert_eq!(before_death.revision, snapshot.before_revision);
    assert_eq!(before_death.sampled_at, snapshot.lethal_at);
    assert_eq!(before_death.hull_damage, snapshot.condition.stats.max[2] - snapshot.condition.now[2]);
    assert!(!system.acknowledge_condition(1, before_death.generation, before_death.revision));
    assert!(lethal.lethal);
    assert_eq!(snapshot.source.weapon_type_id, Some(4));
    let stored = system.dying_snapshot(1).expect("stored first-lethal snapshot");
    assert!(Arc::ptr_eq(&snapshot, &stored));
    assert_eq!(stored.source.attacker_id, Some(3));
    assert_eq!(stored.source.weapon_type_id, Some(4));
    assert_eq!(system.pending_reconciliations(), vec![(1, snapshot.generation, snapshot.token)]);
    assert_eq!(snapshot.contributions.len(), 1);
    assert!(snapshot.contributions[0].illegal);
    let lethal_damage = snapshot.contributions[0].damage;
    system.actor_combat.get_mut(&1).unwrap().contributions.get_mut(&3).unwrap().last_damage_at = 0;
    system.wake_pending_combat();
    assert!(system.actor_combat[&1].contributions.is_empty());
    assert_eq!(snapshot.contributions.len(), 1);
    assert_eq!(snapshot.contributions[0].damage, lethal_damage);
    assert!(system.apply_damage(1, [1.0; 4], DamageSource::default(), false).unwrap().is_none());
    assert_eq!(system.repair_condition(1, 1, 1.0, RepairSource::Local).unwrap(), RepairOutcome::NotApplied);
    assert!(!system.restore_known_rollback(1, snapshot.token.wrapping_add(1), snapshot.generation));
    assert!(!system.finalize_dying(1, snapshot.token, snapshot.generation.wrapping_add(1)));
    assert!(system.restore_known_rollback(1, snapshot.token, snapshot.generation));
    assert_eq!(system.combat_phase(1), Some(CombatPhase::Live));
    let restored = system.combat_condition_snapshot(1).unwrap();
    assert_eq!(restored.contributions.len(), 1);
    assert_eq!(restored.contributions[0].damage, snapshot.undo_contributions[0].damage);
    assert!(restored.contributions[0].illegal);
    system.actor_combat.get_mut(&1).unwrap().contributions.get_mut(&3).unwrap().last_damage_at = 0;
    assert!(system.combat_condition_snapshot(1).unwrap().contributions.is_empty());
    assert!(system.actor_combat[&1].contributions.is_empty());
    assert!(system.capture_dirty_condition(1, true, system.combat_observed_time()).is_some());
    let (token, transition) = system.begin_combat_transition(1).unwrap();
    assert!(system.apply_damage(1, [1.0; 4], DamageSource::default(), false).unwrap().is_none());
    assert_eq!(system.repair_condition(1, 1, 1.0, RepairSource::Local).unwrap(), RepairOutcome::NotApplied);
    assert!(!system.cancel_combat_transition(1, token.wrapping_add(1), transition.generation));
    assert!(!system.commit_combat_transition(1, token.wrapping_add(1)));
    assert!(system.cancel_combat_transition(1, token, transition.generation));
    assert_eq!(system.combat_phase(1), Some(CombatPhase::Live));
    let old_capture = system.capture_dirty_condition(1, true, system.combat_observed_time()).unwrap().single().unwrap().clone();
    system.take(1).unwrap();
    system.insert(ball.clone());
    let fit = Fit::for_space_type(sde.clone(), ty, Vec::new());
    system.install_condition(1, Condition { now: stats.max, stats: stats.clone(), shield_at: filetime_now() }, fit);
    let generation = system.combat_membership_generation(1).unwrap();
    assert_ne!(generation, old_capture.generation);
    assert!(system.mark_condition_dirty(1, generation));
    assert!(!system.acknowledge_condition(1, old_capture.generation, old_capture.revision));
    assert!(system.capture_dirty_condition(1, true, system.combat_observed_time()).is_some());
    assert!(system.set_condition_fraction_mask(1, 0b010, 0.25));
    let original = system.actor_combat[&1].health.single().unwrap().stats.clone();
    let mut smaller = original.clone();
    smaller.max[1] *= 0.1;
    assert!(rebase_condition(system.actor_combat.get_mut(&1).unwrap().health.single_mut().unwrap(), smaller));
    let before = system.actor_combat[&1].health.single().unwrap().now[1];
    assert!(before < 0.0);
    let repair = original.max[1] * 0.1;
    assert_eq!(system.repair_condition(1, 1, repair, RepairSource::Local).unwrap(), RepairOutcome::Accepted { changed: true });
    let repaired = system.actor_combat[&1].health.single().unwrap().now[1];
    assert!(repaired < 0.0);
    assert!((repaired - (before + repair)).abs() < 1e-9);
    assert!(rebase_condition(system.actor_combat.get_mut(&1).unwrap().health.single_mut().unwrap(), original.clone()));
    assert!((system.actor_combat[&1].health.single().unwrap().now[1] - original.max[1] * 0.35).abs() < 1e-8);
    assert!(system.set_condition_fraction_mask(1, 0b100, 0.5));
    let remote = system.prepare_combat_source(3, Some(20), Some(30), None,
        infinity_service::facts::FactOrigin::Natural, activation, 5, 1, |_| true).unwrap();
    assert_eq!(system.repair_condition(1, 2, 1e30, RepairSource::Remote(remote)).unwrap(), RepairOutcome::Accepted { changed: true });
    assert_eq!(system.actor_combat[&1].health.single().unwrap().now[2], original.max[2]);
    assert!(matches!(system.repair_condition(1, 2, 1.0, RepairSource::Remote(remote)),
        Err(crate::space::combat_facts::Refusal::Replay)));
    assert_eq!(system.actor_combat[&1].health.single().unwrap().now[2], original.max[2]);
    let npc_activation = crate::space::targeting::next_generation();
    let npc = DamageSource { source_ship_type: Some(ty), weapon_type_id: Some(4),
        facts: Some(system.prepare_combat_source(4, None, None, Some(4),
            infinity_service::facts::FactOrigin::Natural, npc_activation, 1, 1, |_| true).unwrap()), ..Default::default() };
    let final_hit = system.apply_damage(1, [1e30, 0.0, 0.0, 0.0], npc, false).unwrap().unwrap();
    let death = final_hit.first_lethal.unwrap();
    assert!(death.contributions.is_empty());
    assert_eq!(death.source.attacker_id, None);
    assert_eq!(death.source.source_ship_type, Some(ty));
    assert_eq!(death.source.weapon_type_id, Some(4));
    assert!(!system.finalize_dying(1, death.token.wrapping_add(1), death.generation));
    assert!(system.finalize_dying(1, death.token, death.generation));
    assert!(system.combat_phase(1).is_none());
    system.combat_facts = Some(crate::space::combat_facts::CombatFacts::new(7, system.id, 2, 4));
    let generation = crate::space::targeting::next_generation();
    let source = system.prepare_combat_source(3, None, None, None,
        infinity_service::facts::FactOrigin::Natural, generation, 1, 1, |_| true).unwrap();
    let damage_source = DamageSource { facts: Some(source), ..Default::default() };
    system.observe_combat_utc().unwrap();
    let at = system.combat_observed_time();
    let before = [system.actor_combat[&3].health.single().unwrap().now, system.actor_combat[&4].health.single().unwrap().now];
    let mut targets = vec![
        system.plan_area_damage(3, [1.0, 0.0, 0.0, 0.0], damage_source.clone(), at).unwrap(),
        system.plan_area_damage(4, [1.0, 0.0, 0.0, 0.0], damage_source, at).unwrap(),
    ];
    assert!(matches!(system.apply_area_damage(source, &mut targets, at, |_| true), Err(crate::space::combat_facts::Refusal::Full)));
    assert_eq!([system.actor_combat[&3].health.single().unwrap().now, system.actor_combat[&4].health.single().unwrap().now], before);
    let source = system.prepare_combat_source(3, None, None, None,
        infinity_service::facts::FactOrigin::Natural, generation, 2, 1, |_| true).unwrap();
    assert!(matches!(system.apply_damage(4, [1.0, 0.0, 0.0, 0.0],
        DamageSource { facts: Some(source), ..Default::default() }, false), Err(crate::space::combat_facts::Refusal::Full)));
    assert_eq!(system.actor_combat[&4].health.single().unwrap().now, before[1]);
    system.combat_facts = Some(crate::space::combat_facts::CombatFacts::new(8, system.id, 6, 4));
    let generation = crate::space::targeting::next_generation();
    let source = system.prepare_combat_source(3, None, None, None,
        infinity_service::facts::FactOrigin::Natural, generation, 1, 1, |_| true).unwrap();
    let damage_source = DamageSource { facts: Some(source), ..Default::default() };
    system.observe_combat_utc().unwrap();
    let at = system.combat_observed_time();
    let mut targets = vec![
        system.plan_area_damage(3, [1.0, 0.0, 0.0, 0.0], damage_source.clone(), at).unwrap(),
        system.plan_area_damage(4, [1.0, 0.0, 0.0, 0.0], damage_source, at).unwrap(),
    ];
    assert!(system.apply_area_damage(source, &mut targets, at, |_| true).unwrap());
    assert!(targets.iter().all(|entry| entry.payload.outcome.as_ref().is_some_and(|outcome| outcome.dealt > 0.0)));
    system.actor_combat.get_mut(&3).unwrap().revision = u64::MAX - 1;
    assert_eq!(system.repair_condition(3, 0, 1e30, RepairSource::Local).unwrap(), RepairOutcome::Accepted { changed: true });
    assert_eq!(system.actor_combat[&3].revision, u64::MAX);
    assert_ne!(system.actor_combat[&3].saved_revision, u64::MAX);
    let before = system.actor_combat[&3].health.single().unwrap().now;
    assert!(!system.set_condition_fraction(3, 0.5));
    assert_eq!(system.repair_condition(3, 1, 1.0, RepairSource::Local).unwrap(), RepairOutcome::NotApplied);
    assert_eq!(system.actor_combat[&3].health.single().unwrap().now, before);
    system.actor_combat.get_mut(&4).unwrap().revision = u64::MAX - 1;
    let source = system.prepare_combat_source(3, None, None, None,
        infinity_service::facts::FactOrigin::Natural, generation, 2, 1, |_| true).unwrap();
    let lethal = system.apply_damage(4, [1e30, 0.0, 0.0, 0.0],
        DamageSource { facts: Some(source), ..Default::default() }, false).unwrap().unwrap().first_lethal.unwrap();
    assert_eq!(system.actor_combat[&4].revision, u64::MAX);
    assert!(!system.restore_known_rollback(4, lethal.token, lethal.generation));
    assert_eq!(system.combat_phase(4), Some(CombatPhase::Dying { token: lethal.token }));
    // A live remote-repair reservation prevents a day rollover; the refused
    // second repair must not inherit the target's still-live deadline.
    {
        use crate::services::crimewatch::control::{self, SafetyLevel, TimerChange, TimerKind};
        use crate::space::combat_facts::{CombatFacts, Refusal};
        use crate::lua::events::combat::HpLayer;
        let helper = crate::services::tests::fixture::create(&db).await.unwrap();
        let recipient = crate::services::tests::fixture::create(&db).await.unwrap();
        let world = crate::space::World::new(db.clone(), sde.clone(), 1);
        control::set_safety(&db, &world, helper.character, SafetyLevel::Full).await.unwrap();
        let deadline = control::set_timer(&db, &world, recipient.character,
            TimerChange { kind: TimerKind::Weapons, duration_ms: 172_800_000 }).await.unwrap().weapons;
        let effect = infinity_core::consts::dogma::EFFECT_REMOTE_ARMOR_REPAIRER;
        let row = sde.dogma.effect(effect).unwrap();
        assert!(row.is_assistance && !row.is_offensive);
        let mut busy = System::default();
        busy.projection_sde = Some(sde.clone());
        for (id, character) in [(11, helper.character), (12, recipient.character)] {
            let mut pilot = ball.clone();
            pilot.id = id; pilot.char_id = Some(character); pilot.owner_id = character;
            busy.insert(pilot);
            busy.install_condition(id, Condition { now: stats.max, stats: stats.clone(), shield_at: filetime_now() },
                Fit::for_space_type(sde.clone(), ty, Vec::new()));
        }
        busy.combat_facts = Some(CombatFacts::new(101, busy.id, 16, 4));
        let generation = crate::space::targeting::next_generation();
        let first = busy.prepare_combat_source(11, None, Some(i64::from(effect)), None,
            infinity_service::facts::FactOrigin::Natural, generation, 1, 1, |_| true).unwrap();
        let second = busy.prepare_combat_source(11, None, Some(i64::from(effect)), None,
            infinity_service::facts::FactOrigin::Natural, generation, 2, 1, |_| true).unwrap();
        let victim = busy.combat_entity(12).unwrap();
        let at = busy.combat_observed_time();
        let held = busy.combat_facts.as_mut().unwrap().reserve_remote_repair(first, &victim, HpLayer::Armor, at).unwrap();
        busy.nativefact_clock = at + infinity_core::consts::FILETIME_DAY;
        assert!(deadline.is_some_and(|until| until > busy.nativefact_clock));
        assert!(crate::services::crimewatch::assistance::prepare_in_actor(&busy, &second, 12, busy.nativefact_clock).unwrap().is_some());
        let before = busy.actor_combat[&12].health.single().expect("ordinary recipient").now;
        assert!(matches!(busy.repair_condition(12, 1, 1.0, RepairSource::Remote(second)), Err(Refusal::Busy)));
        assert_eq!(busy.actor_combat[&12].health.single().expect("ordinary recipient").now, before);
        assert_eq!(control::snapshot(&db, helper.character).await.unwrap().weapons, None);
        busy.combat_facts.as_mut().unwrap().release(held);
        busy.finish_combat_attempt(&first);
        control::clear(&db, &world, helper.character).await.unwrap();
        control::clear(&db, &world, recipient.character).await.unwrap();
        crate::services::tests::fixture::cleanup(&db, helper).await.unwrap();
        crate::services::tests::fixture::cleanup(&db, recipient).await.unwrap();
    }
    system.combat_facts = Some(crate::space::combat_facts::CombatFacts::new(9, system.id, 16, 4));
    let mut drone = ball.clone();
    drone.id = 5; drone.char_id = None; drone.owner_id = 3;
    system.insert(drone);
    let spec = crate::space::drone::DroneSpec { type_id: ty, bandwidth: 1.0, scan_resolution: 1.0,
        cruise_speed: 0.0, chase_distance: 0.0,
        control_range: 100.0, max_target_range: 100.0, optimal_range: 100.0,
        orbit_range: 1.0, duration_ms: 1000.0, effect_id: None };
    system.register_drone(5, spec, Arc::new(|_, _| Some(Box::pin(async {}))), Some(3), Some(3), false);
    system.install_condition(5, Condition { now: stats.max, stats: stats.clone(), shield_at: filetime_now() },
        Fit::for_space_type(sde.clone(), ty, Vec::new()));
    let mut victim = ball;
    victim.id = 6; victim.char_id = Some(6); victim.owner_id = 6;
    system.insert(victim);
    system.install_condition(6, Condition { now: stats.max, stats: stats.clone(), shield_at: filetime_now() },
        Fit::for_space_type(sde, ty, Vec::new()));
    assert!(system.install_pilot_npc_ignored(6, 6, true));
    let make_drone = |system: &mut System| system.prepare_body_combat_source(5, None, None, None,
        infinity_service::facts::FactOrigin::Natural, |_| true).unwrap();
    let source = make_drone(&mut system);
    assert_eq!(source.actual_actor_character, Some(3));
    assert_eq!(source.entity.character_id, None);
    let hit = DamageSource { attacker_id: Some(3), facts: Some(source), ..Default::default() };
    system.apply_damage(6, [1.0, 0.0, 0.0, 0.0], hit, false).unwrap().unwrap();
    let entry = &system.actor_combat[&6].contributions[&3];
    assert_eq!(entry.entity.item_id, 5);
    assert_eq!(entry.entity.character_id, None);
    assert_eq!(entry.context.ship_id, Some(3));
    let source = make_drone(&mut system);
    let hit = DamageSource { attacker_id: Some(3), facts: Some(source), ..Default::default() };
    let death = system.apply_damage(6, [1e30, 0.0, 0.0, 0.0], hit, false)
        .unwrap().unwrap().first_lethal.unwrap();
    assert_eq!(death.source.facts.unwrap().entity.item_id, 5);
    assert_eq!(death.source.facts.unwrap().entity.character_id, None);
    assert_eq!(death.contributions[0].entity.item_id, 5);
    assert_eq!(death.contributions[0].entity.character_id, None);
}

fn squadron(size: u8) -> crate::space::combat::squadron::Squadron {
    let members = (0..size).map(|ordinal| crate::space::fighters::tests::member(
        ordinal, 7 + i64::from(ordinal), 1, 0, 120.0, 120.0, [0.5, 1.0, 1.0, 1.0],
    )).collect();
    crate::space::fighters::tests::squadron(members).unwrap()
}

#[test]
fn squadron_damage_scales_by_resonance_and_never_spills() {
    let mut squadron = squadron(3);
    let hit = squadron.plan_hit([100.0, 0.0, 0.0, 0.0], false).unwrap();
    assert!(squadron.apply_hit(&hit));
    assert_eq!((hit.ordinal, hit.dealt, hit.killed), (0, 50.0, false));
    // Exactly enough to finish the front member: the excess is discarded.
    let hit = squadron.plan_hit([140.0, 0.0, 0.0, 0.0], false).unwrap();
    assert!(squadron.apply_hit(&hit));
    assert_eq!((hit.ordinal, hit.dealt, hit.killed), (0, 70.0, true));
    assert_eq!(squadron.live(), 2);
    assert_eq!(squadron.members()[1].fraction(), 1.0);
    assert_eq!(squadron.members()[2].fraction(), 1.0);
}

#[test]
fn squadron_pending_members_stop_firing_but_survivors_stay_damageable() {
    let mut squadron = squadron(3);
    let killed = squadron.plan_hit([1e9, 0.0, 0.0, 0.0], false).unwrap();
    assert!(squadron.apply_hit(&killed) && killed.killed);
    let hit = squadron.plan_hit([40.0, 0.0, 0.0, 0.0], false).unwrap();
    assert!(squadron.apply_hit(&hit));
    assert_eq!((hit.ordinal, hit.killed), (1, false));
    assert_eq!(squadron.members()[1].fraction(), (120.0 - 40.0 * 0.5) / 120.0);
    assert_eq!((squadron.pending().len(), squadron.front().unwrap().ordinal), (1, 1));
    let hit = squadron.plan_hit([1e9, 0.0, 0.0, 0.0], false).unwrap();
    assert!(squadron.apply_hit(&hit));
    assert_eq!((hit.ordinal, hit.killed), (1, true));
    assert_eq!(squadron.front().unwrap().ordinal, 2);
    assert_eq!(squadron.members()[2].fraction(), 1.0);
}


#[test]
fn squadron_wire_is_live_until_the_last_member_settles() {
    use marshal::Value;
    fn channels(value: Value) -> [Value; 3] {
        let Value::Tuple(fields) = value else { panic!("wire shape") };
        let [hit, armor, structure] = fields.as_slice() else { panic!("wire shape") };
        let Value::Tuple(hit) = hit else { panic!("hit shape") };
        [hit[0].clone(), armor.clone(), structure.clone()]
    }
    let mut squadron = squadron(2);
    assert_eq!(channels(crate::space::fighters::tests::encoded(&squadron)), [Value::Float(1.0), Value::Float(1.0), Value::Float(1.0)]);
    let hit = squadron.plan_hit([1e9, 0.0, 0.0, 0.0], false).unwrap();
    assert!(squadron.apply_hit(&hit));
    // One member pending still projects the next live member, never a fake kill.
    assert_eq!(channels(crate::space::fighters::tests::encoded(&squadron)), [Value::Float(1.0), Value::Float(1.0), Value::Float(1.0)]);
    let hit = squadron.plan_hit([1e9, 0.0, 0.0, 0.0], false).unwrap();
    assert!(squadron.apply_hit(&hit));
    assert_eq!(channels(crate::space::fighters::tests::encoded(&squadron)), [Value::Float(0.0), Value::Float(1.0), Value::Float(1.0)]);
    assert!(squadron.settle(0));
    assert_eq!(channels(crate::space::fighters::tests::encoded(&squadron)), [Value::Float(0.0), Value::Float(1.0), Value::Float(1.0)]);
    assert!(squadron.settle(1));
    assert_eq!(channels(crate::space::fighters::tests::encoded(&squadron)), [Value::Float(0.0), Value::Float(0.0), Value::Float(0.0)]);
}

#[test]
fn squadron_rejects_invalid_raw_damage_and_members() {
    let damaged = squadron(1);
    for raw in [[f64::NAN, 0.0, 0.0, 0.0], [-1.0, 0.0, 0.0, 0.0], [f64::INFINITY, 0.0, 0.0, 0.0]] {
        assert!(damaged.plan_hit(raw, false).is_none());
    }
    assert_eq!(damaged.members()[0].fraction(), 1.0);
    assert!(crate::space::fighters::tests::squadron(vec![crate::space::fighters::tests::member(0, 1, 1, 0, 0.0, 0.0, [1.0; 4])]).is_none());
    let mut immune = crate::space::fighters::tests::squadron(vec![crate::space::fighters::tests::member(0, 1, 1, 0, 10.0, 10.0, [0.0; 4])]).unwrap();
    let immune_hit = immune.plan_hit([5.0; 4], false).unwrap();
    assert_eq!(immune_hit.dealt, 0.0);
    assert!(immune.apply_hit(&immune_hit));
    assert!(immune.redefense(5.0, [0.0; 4]));
    assert_eq!(immune.members()[0].shield, 5.0);
    let half = squadron(1);
    assert_eq!(half.plan_hit([100.0, 0.0, 0.0, 0.0], false).unwrap().dealt, 50.0);
    assert_eq!(half.plan_hit([100.0, 0.0, 0.0, 0.0], true).unwrap().dealt, 100.0);
    let sample = squadron(1).members()[0].clone();
    assert!(crate::space::fighters::tests::squadron(vec![crate::space::combat::squadron::Member { shield: 0.0, ..sample.clone() }]).is_none());
    assert!(crate::space::fighters::tests::squadron(vec![crate::space::combat::squadron::Member { ordinal: 12, ..sample.clone() }]).is_none());
    assert!(crate::space::fighters::tests::squadron(vec![sample.clone(), crate::space::combat::squadron::Member { ordinal: 1, incarnation: 8, roster_generation: 2, ..sample }]).is_none());
}


#[test]
fn squadron_save_ack_keeps_a_newer_actor_revision_dirty() {
    let mut system = System::default();
    let members = (0..2).map(|ordinal| squadron::Member {
        ordinal, roster_generation: 1, incarnation: 10 + i64::from(ordinal), checkpoint_revision: 0,
        shield: 40.0, capacity: 100.0, resonance: [1.0; 4], slots: crate::space::fighters::tests::empty_slots(),
    }).collect();
    system.actor_combat.insert(5, ActorCombatRecord {
        _ship_pin: None,
        health: Health::Squadron(crate::space::fighters::tests::squadron(members).unwrap()),
        fit: Fit::for_space_type(std::sync::Arc::new(infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT)), 1, Vec::new()),
        fit_key: Key::Ship, fit_revision: 0, membership_generation: 3, body_source_generation: None, source_sequence: 0, assembly: None,
        revision: 2, saved_revision: 1, character_timer: None,
        contributions: std::collections::HashMap::new(), phase: CombatPhase::Live, pending: None, member_loss: None, member_loss_queue: Vec::new(), stack: 2,
        loaded: std::collections::HashMap::new(), spool_readouts: Vec::new(), reactive_armor: None, law: crate::space::combat::law::LawSlot::unavailable(),
        modules: Default::default(),
    });
    let saved = [squadron::SavedMember { roster_generation: 1, ordinal: 0, incarnation: 10, expected_revision: 0, revision: 1, shield: 0.4, slots: [None; 3] }];
    let wrong = [squadron::SavedMember { incarnation: 99, ..saved[0].clone() }];
    assert!(!system.acknowledge_squadron_save(5, 3, 2, &wrong, true));
    assert_eq!(system.actor_combat[&5].health.squadron().unwrap().members()[0].checkpoint_revision, 0);
    {
        let record = system.actor_combat.get_mut(&5).unwrap();
        record.revision = 3;
        record.health.squadron_mut().unwrap().members_mut()[0].shield = 25.0;
    }
    assert!(!system.acknowledge_squadron_save(5, 3, 2, &saved, true));
    let record = &system.actor_combat[&5];
    assert_eq!((record.health.squadron().unwrap().members()[0].checkpoint_revision, record.health.squadron().unwrap().members()[0].shield, record.saved_revision), (1, 25.0, 1));
    assert!(!system.acknowledge_squadron_save(5, 3, 2, &saved, true));
    assert_eq!(system.actor_combat[&5].health.squadron().unwrap().members()[0].checkpoint_revision, 1);
    let resource = crate::space::fighters::resources::MemberSlot { remaining: Some(2), cooldown: None };
    system.actor_combat.get_mut(&5).unwrap().health.squadron_mut().unwrap().members_mut()[0].slots[0] = Some(resource);
    let old = [squadron::SavedMember { expected_revision: 1, revision: 2, ..saved[0].clone() }];
    assert!(!system.acknowledge_squadron_save(5, 3, 3, &old, true));
    let record = &system.actor_combat[&5];
    assert_eq!(record.health.squadron().unwrap().members()[0].slots[0], Some(resource));
    assert_eq!(record.saved_revision, 1);
}

#[cfg(feature = "tests-space")]
mod member_loss;

#[cfg(feature = "tests-space")]
mod shield_uniformity;

#[cfg(all(feature = "tests-space", feature = "tests-effects", feature = "tests-ships"))]
pub(crate) mod capture;
