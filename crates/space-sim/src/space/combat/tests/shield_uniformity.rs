//! Deterministic fitted shield seepage through the real damage planner and commit.
//! Synthetic in-memory fits keep this regression independent of database fixtures.
use super::*;
use infinity_core::consts::dogma::{ATTR_SHIELD_EM_DAMAGE_RESONANCE, ATTR_SHIELD_UNIFORMITY};
use std::cell::Cell;

fn fit() -> Fit {
    Fit::for_space_type(infinity_sde::testing::types::combat_fixture(infinity_sde::testing::empty(
        crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT)), 1, Vec::new())
}

fn scene(mut condition: Condition) -> (System, DamageSource, i64) {
    crate::tests::init_config();
    let mut system = System::default();
    let at = filetime_now();
    condition.shield_at = at;
    for (item, pilot) in [(8, None), (3, Some(3))] {
        system.add_persistent_ship(crate::space::fighters::tests::ball(item, pilot));
        system.install_condition(item, condition.clone(), fit());
    }
    let facts = system.prepare_combat_source(3, None, None, Some(4), infinity_service::facts::FactOrigin::Natural,
        crate::space::targeting::next_generation(), 1, 1, |_| true).unwrap();
    let at = system.combat_observed_time();
    // Freeze passive recharge at this hit's own time, without overriding the clock.
    system.actor_combat.get_mut(&8).unwrap().health.single_mut().unwrap().shield_at = at;
    (system, DamageSource { facts: Some(facts), source_ship_id: Some(3), ..Default::default() }, at)
}

fn low_shield(uniformity: f64) -> Condition {
    let mut c = condition([12.5, 200.0, 300.0]);
    c.stats.shield_uniformity = uniformity;
    c
}

#[test]
fn uniformity_cache_defaults_bounds_and_rebase() {
    crate::tests::init_config();
    let mut fitted = fit();
    let mut sde = infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT);
    sde.dogma = infinity_sde::testing::dogma::fighter_fixture(&[(ATTR_SHIELD_UNIFORMITY, Some(0.0))], &[]);
    let sde = infinity_sde::testing::types::attribute_fixture(sde, &[(2, None)],
        &[(2, vec![(ATTR_SHIELD_UNIFORMITY, 0.75)])]);
    let defaulted = Fit::for_space_type(sde.clone(), 1, Vec::new());
    assert_eq!(defaulted.dogma.value(Key::Ship, ATTR_SHIELD_UNIFORMITY), 0.0);
    assert!(!defaulted.dogma.attribute_explicitly_present(Key::Ship, ATTR_SHIELD_UNIFORMITY));
    let stats = ShipStats::from_fit(&defaulted.dogma, Key::Ship);
    assert_eq!(stats.shield_uniformity, 1.0);
    let (system, source, at) = scene(low_shield(stats.shield_uniformity));
    let no_seep = system.plan_damage_with_sample(8, [1.0; 4], source, false, at, Absorption::Fitted,
        || panic!("metadata default without an explicit source must not roll")).unwrap();
    assert_eq!(no_seep.layers, [4.0, 0.0, 0.0]);
    let typed = Fit::for_space_type(sde, 2, Vec::new());
    assert!(typed.dogma.attribute_explicitly_present(Key::Ship, ATTR_SHIELD_UNIFORMITY));
    assert_eq!(ShipStats::from_fit(&typed.dogma, Key::Ship).shield_uniformity, 0.75);
    assert!(!fitted.dogma.attribute_explicitly_present(Key::Ship, ATTR_SHIELD_UNIFORMITY));
    assert_eq!(ShipStats::from_fit(&fitted.dogma, Key::Ship).shield_uniformity, 1.0);
    assert!(!fitted.dogma.attribute_explicitly_present(Key::Drone(99), ATTR_SHIELD_UNIFORMITY));
    for (value, expected) in [(-0.5, 0.0), (0.75, 0.75), (1.5, 1.0), (f64::NAN, 1.0), (f64::INFINITY, 1.0)] {
        fitted.dogma.include_drone(7, 1, vec![(ATTR_SHIELD_UNIFORMITY, value)]);
        assert!(fitted.dogma.attribute_explicitly_present(Key::Drone(7), ATTR_SHIELD_UNIFORMITY));
        assert_eq!(ShipStats::from_fit(&fitted.dogma, Key::Drone(7)).shield_uniformity, expected);
    }
    let mut c = low_shield(0.75);
    let mut changed = c.stats.clone();
    changed.shield_uniformity = 1.0;
    let before = c.now;
    let at = c.shield_at;
    assert!(rebase_condition_at(&mut c, changed.clone(), at));
    assert_eq!(c.now, before);
    assert!(!rebase_condition_at(&mut c, changed, at));
    for invalid in [f64::NAN, -0.1, 1.1] {
        c.stats.shield_uniformity = invalid;
        assert!(!valid_condition(&c));
    }
}

#[test]
fn fitted_threshold_levels_and_single_bernoulli_full_hit() {
    for level in 0..=5 {
        let uniformity = 0.75 + f64::from(level) * 0.05;
        let threshold = 1.0 - uniformity;
        for (ratio, sample, bypass, samples) in [
            (threshold, 0.0, false, 0),
            ((threshold + 1.0) / 2.0, 0.0, false, 0),
            (threshold / 2.0, 0.0, level < 5, usize::from(level < 5)),
            (threshold / 2.0, 0.5, false, usize::from(level < 5)),
            (0.0, 0.0, false, 0),
        ] {
            let mut c = low_shield(uniformity);
            c.stats.max[0] = 1.0;
            c.now[0] = ratio;
            let (system, source, at) = scene(c);
            let calls = Cell::new(0);
            let plan = system.plan_damage_with_sample(8, [0.001; 4], source, false, at, Absorption::Fitted,
                || { calls.set(calls.get() + 1); sample }).unwrap();
            assert_eq!(calls.get(), samples, "level={level} ratio={ratio}");
            if bypass || ratio == 0.0 {
                assert_eq!(plan.layers, [0.0, 0.004, 0.0]);
                assert_eq!(plan.armor, [0.001; 4]);
            } else {
                assert_eq!(plan.layers, [0.004, 0.0, 0.0]);
            }
        }
    }
    // Positive shield capacity is required even when the target has armor.
    let mut c = low_shield(0.0);
    c.stats.max[0] = 0.0;
    c.now[0] = 0.0;
    let (system, source, at) = scene(c);
    let plan = system.plan_damage_with_sample(8, [1.0; 4], source, false, at, Absorption::Fitted,
        || panic!("no shield must not roll")).unwrap();
    assert_eq!(plan.layers, [0.0, 4.0, 0.0]);
}

#[test]
fn bypass_plan_freezes_typed_overflow_contributions_and_exemptions() {
    let mut c = low_shield(0.75);
    c.now[1] = 7.5;
    c.stats.resonance = [[0.1; 4], [0.5, 0.25, 1.0, 0.125], [0.25, 0.5, 1.0, 0.75]];
    let (mut system, source, at) = scene(c);
    let membership = system.combat_membership_generation(8).unwrap();
    let generation = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seed = [0.85; 4];
    let record = system.actor_combat.get_mut(&8).unwrap();
    let mut module = record.fit.dogma.nodes()[&Key::Ship].clone();
    module.online = true;
    module.active = true;
    record.fit.dogma.insert_node(Key::Module(2), module);
    assert!(system.begin_reactive_armor(8, membership, 2, 1, &generation, Some(seed)));
    let raw = [8.0; 4];
    let calls = Cell::new(0);
    let plan = system.plan_damage_with_sample(8, raw, source.clone(), false, at, Absorption::Fitted,
        || { calls.set(calls.get() + 1); 0.0 }).unwrap();
    // Armor products [4,2,8,1] total15; half is absorbed, half of every
    // ORIGINAL raw channel reaches hull: [4,4,4,4] dot hull resonance =10.
    assert_eq!(plan.layers, [0.0, 7.5, 10.0]);
    assert_eq!(plan.armor, [2.0, 1.0, 4.0, 0.5]);
    assert_eq!(plan.dealt, 17.5);
    assert_eq!(plan.condition.as_ref().unwrap().now, [12.5, 0.0, 290.0]);
    // A duplicate reservation is refused without rerolling the owned plan.
    // Commit the original reservation; releasing it would finish this sequence.
    assert_eq!(system.actor_combat[&8].health.single().unwrap().now, [12.5, 7.5, 300.0]);
    assert_eq!(calls.get(), 1);
    let facts = system.combat_facts.as_mut().unwrap();
    let mut retry = facts.reserve_damage(source.facts.unwrap(), &plan.victim, at).unwrap();
    assert!(facts.reserve_damage(source.facts.unwrap(), &plan.victim, at).is_err());
    assert_eq!(calls.get(), 1, "a refused duplicate reservation cannot reroll the owned plan");
    let pending = facts.commit_damage(&mut retry, &plan.victim, plan.layers, plan.lethal).unwrap();
    facts.release(retry);
    let outcome = system.commit_damage_plan(plan, pending).unwrap();
    assert_eq!((outcome.dealt, outcome.new), (17.5, [12.5, 0.0, 290.0]));
    assert_eq!(calls.get(), 1);
    let contribution = &system.actor_combat[&8].contributions[&3];
    assert_eq!(contribution.damage, outcome.dealt);
    let mut expected = infinity_core::binary_amount::ExactBinarySum::default();
    assert!(expected.try_add(7.5) && expected.try_add(10.0));
    assert_eq!(contribution.exact_damage, expected);
    assert!(system.finish_reactive_armor_cycle(8, membership, 2, &generation, 0.06));
    let expected_profile = infinity_dogma::reactive_armor::adapt(seed, [2.0, 1.0, 4.0, 0.5], 0.06);
    let profile = infinity_dogma::reactive_armor::ARMOR_RESONANCE.map(|attr|
        system.actor_combat[&8].fit.dogma.value(Key::Module(2), attr));
    assert_eq!(profile, expected_profile, "only the frozen post-resistance armor tally feeds adaptation");
    let mut overdamaged = low_shield(0.75);
    overdamaged.now[1] = -30.0;
    let (overdamage_system, source, at) = scene(overdamaged);
    let overflow = overdamage_system.plan_damage_with_sample(8, [4.0; 4], source, false, at, Absorption::Fitted, || 0.0).unwrap();
    assert_eq!(overflow.layers, [0.0, 0.0, 16.0]);
    assert_eq!(overflow.armor, [0.0; 4]);
    assert_eq!(overflow.condition.unwrap().now, [12.5, -30.0, 284.0]);

    // Failed Bernoulli uses the complete hit at shield, never probability-scaled.
    let (system, source, at) = scene(low_shield(0.75));
    let normal = system.plan_damage_with_sample(8, [5.0; 4], source.clone(), false, at, Absorption::Fitted, || 0.5).unwrap();
    assert_eq!(normal.layers, [12.5, 7.5, 0.0]);
    assert_eq!(normal.armor, [1.875; 4]);
    let flat = system.plan_damage_with_sample(8, [20.0, 0.0, 0.0, 0.0], source, false, at, Absorption::Flat,
        || panic!("flat damage must not roll")).unwrap();
    assert_eq!(flat.layers, normal.layers);
    assert_eq!(flat.armor, [0.0; 4]);
    let forced = system.plan_damage_with_sample(8, raw, DamageSource {
        force_origin: Some(infinity_service::facts::FactOrigin::Natural), ..Default::default()
    }, true, at, Absorption::Fitted, || panic!("force loss must not roll")).unwrap();
    assert!(forced.lethal);
    assert_eq!(forced.layers, [0.0; 3]);
    assert_eq!(forced.armor, [0.0; 4]);

    let (mut den_system, source, at) = scene(low_shield(0.75));
    let mut den = infinity_storage::dao::mercenary_dens::Row {
        item_id: 8, owner_id: 3, skyhook_id: 9, planet_id: 10, system_id: den_system.id, type_id: 1,
        enabled: true, orphaned: false, reinforced: false, patrol_triggered: false,
        activation_at: 0, reinforced_until: None, development: 0, anarchy: 0, anarchy_workforce_percent: 0,
        development_at: at, anarchy_at: at, development_remainder: 0, anarchy_remainder: 0,
        evolution_paused_at: None, production_at: at, production_remainder: 0, production_paused_at: None,
        production_seed: 1, production_ordinal: 0, infomorphs: 0, content_version: String::new(), revision: 0,
    };
    den_system.update_mercenary_den(den.clone());
    let protected = den_system.plan_damage_with_sample(8, [1.0; 4], source.clone(), false, at, Absorption::Fitted,
        || panic!("shield-gated reinforcement target must not roll")).unwrap();
    assert_eq!(protected.layers, [4.0, 0.0, 0.0]);
    assert_eq!(protected.armor, [0.0; 4]);
    assert_eq!(protected.condition.unwrap().now, [8.5, 200.0, 300.0]);
    den.reinforced = true;
    den_system.update_mercenary_den(den);
    let exposed = den_system.plan_damage_with_sample(8, [1.0; 4], source, false, at, Absorption::Fitted, || 0.0).unwrap();
    assert_eq!(exposed.layers, [0.0, 4.0, 0.0]);
    assert_eq!(exposed.armor, [1.0; 4]);
    assert_eq!(exposed.condition.unwrap().now, [12.5, 196.0, 300.0]);

    let (mut immune, source, at) = scene(low_shield(0.75));
    immune.sovereignty.hub = Some(8);
    assert!(immune.plan_damage_with_sample(8, raw, source, false, at, Absorption::Fitted,
        || panic!("immune target must not roll")).is_none());

    let (mut squadron_system, source, _) = scene(low_shield(0.75));
    squadron_system.actor_combat.remove(&8);
    let admission = squadron_system.admit_squadron(8, crate::space::fighters::SquadronPlacement::ExistingPersistent).unwrap();
    let mut squad = squadron(2);
    squad.members_mut()[0].shield = 12.0;
    let mut squad_fit = fit();
    squad_fit.dogma.include_drone(8, 1, vec![(ATTR_SHIELD_EM_DAMAGE_RESONANCE, 0.5), (ATTR_SHIELD_UNIFORMITY, 0.75)]);
    squadron_system.install_squadron(admission, crate::space::fighters::tests::prepared(squad, squad_fit, Key::Drone(8)).unwrap());
    let at = squadron_system.combat_observed_time();
    let plan = squadron_system.plan_damage_with_sample(8, [10.0, 0.0, 0.0, 0.0], source, false, at, Absorption::Fitted,
        || panic!("squadron must not roll")).unwrap();
    assert!(plan.member.is_some());
    assert_eq!(plan.layers, [5.0, 0.0, 0.0]);
    assert_eq!(plan.armor, [0.0; 4]);
}
