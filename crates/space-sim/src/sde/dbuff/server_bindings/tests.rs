//! Real startup binding and Fit-reader checks; private native-row invariants live in infinity-sde.
use infinity_core::consts::dogma::{operations::OP_POST_PERCENT, ATTR_DAMAGE_MULTIPLIER, ATTR_MAX_VELOCITY, ATTR_MISSILE_DAMAGE_MULTIPLIER};
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated initialized database"]
async fn loaded_bind_covers_every_category_group_and_preserves_native() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::sde::load(&db).await.unwrap();
    let mut groups = std::collections::BTreeSet::new();
    for ty in sde.types.iter() {
        if ty.category_id == Some(infinity_core::consts::CATEGORY_DRONE) { if let Some(group) = ty.group_id { if sde.types.group(group).and_then(|row| row.category_id) == Some(infinity_core::consts::CATEGORY_DRONE) { groups.insert(group); } } }
    }
    assert!(!groups.is_empty());
    let bound = sde.dbuffs.get(58).unwrap();
    assert_eq!(bound.modifiers.len(), groups.len() * 2);
    for group in &groups {
        assert_eq!(bound.modifiers.iter().filter(|row| row.modifier.group == Some(*group) && row.modifier.modified == ATTR_DAMAGE_MULTIPLIER).count(), 1);
        assert_eq!(bound.modifiers.iter().filter(|row| row.modifier.group == Some(*group) && row.modifier.modified == ATTR_MISSILE_DAMAGE_MULTIPLIER).count(), 1);
    }
    assert!(bound.modifiers.iter().all(|row| row.modifier.op == OP_POST_PERCENT && row.modifier.func == "LocationGroupModifier" && groups.contains(&row.modifier.group.unwrap())));
    assert_eq!(sde.dbuffs.get(3).unwrap().modifiers[0].modifier.modified, ATTR_MAX_VELOCITY);
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated initialized database"]
async fn anchored_fit_applies_percent_zero_and_both_drone_attributes() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let station = sde.map.stations().next().unwrap().station_id;
    let ship = sde.types.iter().find(|ty| ty.category_id == Some(infinity_core::consts::CATEGORY_SHIP) && ty.attribute(ATTR_MAX_VELOCITY).is_some()).unwrap().type_id;
    let drone = sde.types.iter().find(|ty| ty.category_id == Some(infinity_core::consts::CATEGORY_DRONE)).unwrap().type_id;
    let fixture = crate::services::tests::fixture::create_ship(&db, ship, crate::services::tests::fixture::ShipLocation::Docked { station }, &[]).await.unwrap();
    let result = crate::tests::catch_scenario(async {
        let mut fit = crate::services::fit::Fit::load(&db, sde.clone(), fixture.character, fixture.ship).await.unwrap();
        let base = fit.dogma.value(infinity_dogma::Key::Ship, ATTR_MAX_VELOCITY);
        assert!(base.is_finite() && base > 0.0);
        let source = infinity_dogma::runtime::RuntimeModifierSource { receiver: infinity_dogma::runtime::RuntimeReceiverKey::Ship(fixture.ship), collection_id: 3, source: infinity_dogma::runtime::RuntimeSourceKey { producer: infinity_dogma::runtime::PANIC_NAMESPACE, source_id: fixture.ship, incarnation: 1 }, value: -50.0 };
        assert!(fit.dogma.replace_runtime_modifier_source(source));
        assert!((fit.dogma.value(infinity_dogma::Key::Ship, ATTR_MAX_VELOCITY) - base * 0.5).abs() < 1e-6);
        assert!(fit.dogma.replace_runtime_modifier_source(infinity_dogma::runtime::RuntimeModifierSource { value: 20.0, ..source }));
        assert!((fit.dogma.value(infinity_dogma::Key::Ship, ATTR_MAX_VELOCITY) - base * 1.2).abs() < 1e-6);
        assert!(fit.dogma.replace_runtime_modifier_source(infinity_dogma::runtime::RuntimeModifierSource { value: -25.0, ..source }));
        assert!((fit.dogma.value(infinity_dogma::Key::Ship, ATTR_MAX_VELOCITY) - base * 0.75).abs() < 1e-6);
        assert!(fit.dogma.replace_runtime_modifier_source(infinity_dogma::runtime::RuntimeModifierSource { value: -100.0, ..source }));
        assert!(fit.dogma.value(infinity_dogma::Key::Ship, ATTR_MAX_VELOCITY).abs() < 1e-6);
        assert!(fit.dogma.remove_runtime_modifier_source(source.receiver, source.collection_id, source.source));
        assert!((fit.dogma.value(infinity_dogma::Key::Ship, ATTR_MAX_VELOCITY) - base).abs() < 1e-6);
        fit.dogma.include_drone(2, drone, vec![(ATTR_DAMAGE_MULTIPLIER, 1.0), (ATTR_MISSILE_DAMAGE_MULTIPLIER, 1.0)]);
        let damage = fit.dogma.value(infinity_dogma::Key::Drone(2), ATTR_DAMAGE_MULTIPLIER);
        let missile = fit.dogma.value(infinity_dogma::Key::Drone(2), ATTR_MISSILE_DAMAGE_MULTIPLIER);
        assert!(damage > 0.0);
        assert!(missile > 0.0);
        let drone_source = infinity_dogma::runtime::RuntimeModifierSource { collection_id: 58, value: -100.0, ..source };
        assert!(fit.dogma.replace_runtime_modifier_source(drone_source));
        assert!(fit.dogma.value(infinity_dogma::Key::Drone(2), ATTR_DAMAGE_MULTIPLIER).abs() < 1e-6);
        assert!(fit.dogma.value(infinity_dogma::Key::Drone(2), ATTR_MISSILE_DAMAGE_MULTIPLIER).abs() < 1e-6);
        assert!(fit.dogma.remove_runtime_modifier_source(drone_source.receiver, drone_source.collection_id, drone_source.source));
        assert!((fit.dogma.value(infinity_dogma::Key::Drone(2), ATTR_DAMAGE_MULTIPLIER) - damage).abs() < 1e-6);
        assert!((fit.dogma.value(infinity_dogma::Key::Drone(2), ATTR_MISSILE_DAMAGE_MULTIPLIER) - missile).abs() < 1e-6);
    }).await;
    let cleanup = crate::services::tests::fixture::cleanup_ship(&db, None, fixture).await;
    match (result, cleanup) {
        (Err(panic), Err(error)) => { eprintln!("cleanup failed: {error:?}"); std::panic::resume_unwind(panic); }
        (Err(panic), Ok(())) => std::panic::resume_unwind(panic),
        (Ok(()), Err(error)) => panic!("cleanup failed: {error:?}"),
        (Ok(()), Ok(())) => {}
    }
}
