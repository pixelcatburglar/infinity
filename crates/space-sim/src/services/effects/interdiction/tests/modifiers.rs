//! Real static effect rows: scripted field isolation and fitted immunity removal.
use super::*;
use crate::services::fit::{Fit, attributes::tests::module_fit};
use infinity_core::consts::{FLAG_MED_SLOT_FIRST, FLAG_FITTING_FIRST, FLAG_RIG_FIRST,
    dogma::{ATTR_MASS, ATTR_MAX_VELOCITY, ATTR_SPEED_FACTOR, EFFECT_AFTERBURNER, EFFECT_ECM_BURST_JAMMER, EFFECT_INTERDICTION_NULLIFIER_BONUS},
    dogma::interdiction::{ATTR_SPEED_BOOST_FACTOR, ATTR_SPEED_BOOST_FACTOR_BONUS, ATTR_SPEED_FACTOR_BONUS, EFFECT_HIGGS_WARP_BUBBLE_IMMUNE_REMOVAL}};

/// Client inventorycommon/const.py: Focused Warp Scrambling Script.
const FOCUSED_SCRAM_SCRIPT: i32 = 45010;
/// SDE type: Higgs Anchor I.
const HIGGS_ANCHOR: i32 = 34266;
/// SDE dogma effect: subsystemBonusWarpBubbleImmune.
const EFFECT_SUBSYSTEM_BUBBLE_IMMUNE: i32 = 4369;

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn python_field_group_rows_and_scripts_keep_separate_modes() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let hull = sde.types.iter().find(|t| t.category_id == Some(CATEGORY_SHIP)
        && t.group_id == Some(GROUP_HEAVY_INTERDICTORS) && t.published == Some(true)).unwrap().type_id;
    let prop = sde.types.iter().find(|t| t.published == Some(true)
        && t.effects().iter().any(|e| e.effect_id == EFFECT_AFTERBURNER)).unwrap().type_id;
    let mut fit = module_fit(sde.clone(), hull, WDFG_I, true);
    let mass_bonus = sde.dogma.attributes_by_name("massBonusPercentage").next().unwrap().attribute_id;
    let velocity_bonus = sde.dogma.attributes_by_name("implantBonusVelocity").next().unwrap().attribute_id;
    fit.dogma.edit_node(&Key::Module(2), |node| {
        // Authored nonzero operands expose both group rows even when a retail
        // module currently carries zero. The modifier rows themselves are real.
        node.overrides = vec![(ATTR_SPEED_FACTOR_BONUS, -50.0), (ATTR_SPEED_BOOST_FACTOR_BONUS, -25.0),
            (mass_bonus, 25.0), (velocity_bonus, -25.0)];
        node.overrides.sort_unstable_by_key(|row| row.0);
    }).unwrap();
    let mut motor = module_fit(sde.clone(), hull, prop, true);
    fit.dogma.insert_node(Key::Module(3), motor.dogma.remove_node(&Key::Module(2)).unwrap());
    let before = [ATTR_SPEED_BOOST_FACTOR, ATTR_SPEED_FACTOR].map(|attr| fit.dogma.value(Key::Module(3), attr));
    let signature = fit.dogma.value(Key::Ship, ATTR_SIGNATURE_RADIUS);
    let hull_before = [ATTR_MASS, ATTR_MAX_VELOCITY].map(|attribute| fit.dogma.value(Key::Ship, attribute));
    fit.dogma.set_module_active(2, true);
    for (attr, base, multiplier) in [(ATTR_SPEED_BOOST_FACTOR, before[0], 0.75), (ATTR_SPEED_FACTOR, before[1], 0.5)] {
        assert!(base > 0.0);
        assert_eq!(fit.dogma.value(Key::Module(3), attr), base * multiplier);
    }
    assert!(fit.dogma.value(Key::Ship, ATTR_SIGNATURE_RADIUS) > signature);
    assert_eq!([ATTR_MASS, ATTR_MAX_VELOCITY].map(|attribute| fit.dogma.value(Key::Ship, attribute)),
        [hull_before[0] * 1.25, hull_before[1] * 0.75]);
    for script in [FOCUSED_DISRUPT_SCRIPT, FOCUSED_SCRAM_SCRIPT] {
        let mut loaded = module_fit(sde.clone(), hull, script, true);
        fit.dogma.insert_node(Key::Charge(2), loaded.dogma.remove_node(&Key::Module(2)).unwrap());
        assert_eq!(fit.dogma.value(Key::Ship, ATTR_SIGNATURE_RADIUS), signature);
        assert_eq!([ATTR_SPEED_BOOST_FACTOR, ATTR_SPEED_FACTOR].map(|attr| fit.dogma.value(Key::Module(3), attr)), before);
        assert_eq!([ATTR_MASS, ATTR_MAX_VELOCITY].map(|attribute| fit.dogma.value(Key::Ship, attribute)), hull_before);
        fit.dogma.remove_node(&Key::Charge(2));
    }
    fit.dogma.set_module_active(2, false);
    assert_eq!(fit.dogma.value(Key::Ship, ATTR_SIGNATURE_RADIUS), signature);
    assert_eq!([ATTR_SPEED_BOOST_FACTOR, ATTR_SPEED_FACTOR].map(|attr| fit.dogma.value(Key::Module(3), attr)), before);
    fit.dogma.set_module_active(2, true);
    fit.dogma.set_module_online(2, false);
    assert_eq!(fit.dogma.value(Key::Ship, ATTR_SIGNATURE_RADIUS), signature);
    assert_eq!([ATTR_MASS, ATTR_MAX_VELOCITY].map(|attribute| fit.dogma.value(Key::Ship, attribute)), hull_before);
    assert_eq!([ATTR_SPEED_BOOST_FACTOR, ATTR_SPEED_FACTOR].map(|attr| fit.dogma.value(Key::Module(3), attr)), before);
    fit.dogma.set_module_online(2, true);
    fit.dogma.set_module_active(2, true);
    fit.dogma.remove_node(&Key::Module(2));
    assert_eq!(fit.dogma.value(Key::Ship, ATTR_SIGNATURE_RADIUS), signature);
    assert_eq!([ATTR_MASS, ATTR_MAX_VELOCITY].map(|attribute| fit.dogma.value(Key::Ship, attribute)), hull_before);
    assert_eq!([ATTR_SPEED_BOOST_FACTOR, ATTR_SPEED_FACTOR].map(|attr| fit.dogma.value(Key::Module(3), attr)), before);
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn cold_offline_burst_and_higgs_override_active_nullifier_immunity() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let hull = sde.types.iter().find(|t| t.category_id == Some(CATEGORY_SHIP)
        && t.attribute(ATTR_WARP_BUBBLE_IMMUNE).is_some_and(|v| v > 0.0)).unwrap().type_id;
    let nullifier = sde.types.iter().find(|t| t.published == Some(true)
        && t.effects().iter().any(|e| e.effect_id == EFFECT_INTERDICTION_NULLIFIER_BONUS)).unwrap().type_id;
    let burst = sde.types.iter().find(|t| t.published == Some(true)
        && t.effects().iter().any(|e| e.effect_id == EFFECT_ECM_BURST_JAMMER)).unwrap().type_id;
    let subsystem = sde.types.iter().find(|t|
        t.effects().iter().any(|e| e.effect_id == EFFECT_SUBSYSTEM_BUBBLE_IMMUNE)).unwrap().type_id;
    let plain_hull = sde.types.iter().find(|t| t.category_id == Some(CATEGORY_SHIP)
        && t.group_id == Some(GROUP_HEAVY_INTERDICTORS) && t.published == Some(true)).unwrap().type_id;
    let mut immune_fit = module_fit(sde.clone(), plain_hull, nullifier, true);
    assert_eq!(immune_fit.dogma.value(Key::Ship, ATTR_WARP_BUBBLE_IMMUNE), 0.0);
    immune_fit.dogma.set_module_active(2, true);
    assert!(immune_fit.dogma.value(Key::Ship, ATTR_WARP_BUBBLE_IMMUNE) > 0.0, "real 8117 supplies the immunity");
    let stats = crate::services::combat::groups_health::ShipStats::from_fit(&immune_fit.dogma, Key::Ship);
    let condition = crate::services::combat::groups_health::Condition {
        now: stats.max, stats, shield_at: infinity_core::time::filetime_now(),
    };
    let mut immune_system = crate::space::System::new(1, Arc::default(), 0);
    immune_system.insert(fixture::ball(2, plain_hull, 2, Some(2), 0.0));
    immune_system.install_condition(2, condition, immune_fit);
    immune_system.insert(fixture::ball(1, plain_hull, 1, None, 1000.0));
    assert!(immune_system.begin_interdiction(1, 1, Arc::new(std::sync::atomic::AtomicBool::new(false)), 10_000.0));
    assert!(!immune_system.interdicted(2), "resident active 8117 passes the field");
    for (counter, online) in [(burst, false), (burst, true), (HIGGS_ANCHOR, false)] {
        assert!(sde.types.get(counter).unwrap().effects().iter().any(|e| e.effect_id == EFFECT_HIGGS_WARP_BUBBLE_IMMUNE_REMOVAL));
        let f = create_ship(&db, hull, ShipLocation::Docked { station: 1 }, &[
            ShipItemSpec { type_id: nullifier, flag_id: FLAG_FITTING_FIRST, quantity: 1, singleton: true, online: true, attributes: &[] },
            ShipItemSpec { type_id: counter, flag_id: if counter == HIGGS_ANCHOR { FLAG_RIG_FIRST } else { FLAG_MED_SLOT_FIRST }, quantity: 1, singleton: true, online, attributes: &[] },
        ]).await.unwrap();
        let result = crate::tests::catch_scenario(async {
            let mut fit = Fit::load(&db, sde.clone(), f.character, f.ship).await.unwrap();
            let mut subsystem_fit = module_fit(sde.clone(), hull, subsystem, false);
            fit.dogma.insert_node(Key::Module(3), subsystem_fit.dogma.remove_node(&Key::Module(2)).unwrap());
            assert!(fit.dogma.nodes().contains_key(&Key::Module(f.items[1])), "cold load keeps offline fitted sources");
            fit.dogma.set_module_active(f.items[0], true);
            assert_eq!(fit.dogma.value(Key::Ship, ATTR_WARP_BUBBLE_IMMUNE), 0.0);
            let removed = fit.dogma.remove_node(&Key::Module(f.items[1])).unwrap();
            assert!(fit.dogma.value(Key::Ship, ATTR_WARP_BUBBLE_IMMUNE) > 0.0);
            fit.dogma.insert_node(Key::Module(f.items[1]), removed);
            assert_eq!(fit.dogma.value(Key::Ship, ATTR_WARP_BUBBLE_IMMUNE), 0.0);
            let stats = crate::services::combat::groups_health::ShipStats::from_fit(&fit.dogma, Key::Ship);
            let condition = crate::services::combat::groups_health::Condition {
                now: stats.max, stats, shield_at: infinity_core::time::filetime_now(),
            };
            let mut system = crate::space::System::new(1, Arc::default(), 0);
            system.insert(fixture::ball(f.ship, hull, f.character, Some(f.character), 0.0));
            system.install_condition(f.ship, condition, fit);
            system.insert(fixture::ball(1, hull, f.character, None, 1000.0));
            assert!(system.begin_interdiction(1, 1, Arc::new(std::sync::atomic::AtomicBool::new(false)), 10_000.0));
            assert!(system.interdicted(f.ship), "post-assignment defeats active nullifier and passive subsystem in actor");
        }).await;
        cleanup_ship(&db, None, f).await.unwrap();
        result.unwrap();
    }
}
