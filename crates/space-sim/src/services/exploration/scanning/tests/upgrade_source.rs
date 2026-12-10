//! Actual scanner and capacitor consumers of a committed actor source package.
use super::*;
use crate::lua::content::sov_upgrades::{Effect as UpgradeEffect, SystemTarget};
use crate::space::upgrade_effects::{publish, testing::snapshot};
use infinity_core::consts::dogma::{ATTR_MAX_DIRECTIONAL_SCAN_RANGE, ATTR_CAPACITOR_CAPACITY, operations::OP_POST_PERCENT};

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn system_source_changes_real_cone_scan_and_capacitor_then_withdraws() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let system = crate::tests::shared_sde(&db).await.map.systems().find(|system| system.security.unwrap_or(0.0) <= 0.0).unwrap().solar_system_id;
    let owner = scan_ship(&db, system, true).await;
    let character = owner.character;
    let ship = owner.ship;
    let (mut client, _peer) = crate::services::tests::client(db.clone(), character).await;
    // The shared client factory binds only charid; scanner requests require
    // the same explicit space session as the existing scanning scenarios.
    client.session.apply(vec![("solarsystemid", Value::Int(system)), ("shipid", Value::Int(ship))]);
    let world = client.world.clone();
    actors::admit(&db, &world, system, actors::ball(ship, 621, character, Some(character), 0.0)).await;
    let base = world.with(system, move |actor| actor.with_combat_fit(ship, |fit, key, _|
        fit.dogma.value(key, ATTR_MAX_DIRECTIONAL_SCAN_RANGE))).await.flatten().unwrap();
    assert!(base.is_finite() && base > 0.0);
    let baseline = crate::services::combat::groups_health::capacitor_snapshot(&db, &world, system, ship).await.unwrap().unwrap();
    let target = character * 100 + 64;
    world.add_ship(system, actors::ball(target, 621, character, None, base * 1.1)).await.unwrap();
    let args = [Value::Float(360.0), Value::Float(base * 2.0), Value::Float(1.0), Value::Float(0.0), Value::Float(0.0)];
    let kwargs = Value::None;
    let call = Call { request: None, service: "scanMgr", method: "ConeScan", args: &args, kwargs: &kwargs, bound: true, bind_params: None };
    let contains = |value: Value| value.items().unwrap().iter().any(|row|
        infinity_service::values::value_field(row, "id").and_then(Value::as_int) == Some(target));
    assert!(!contains(cone_scan(&mut client, &call).await.unwrap()));
    let source = snapshot(system, -character, 1, 1, vec![
        UpgradeEffect::SystemModifier { attribute_id: Some(ATTR_MAX_DIRECTIONAL_SCAN_RANGE), operation: OP_POST_PERCENT, value: 25.0, target: SystemTarget::Ship },
        UpgradeEffect::SystemModifier { attribute_id: Some(ATTR_CAPACITOR_CAPACITY), operation: OP_POST_PERCENT, value: 10.0, target: SystemTarget::Ship },
    ]);
    publish(&world, source.clone()).await;
    assert!(contains(cone_scan(&mut client, &call).await.unwrap()), "actual scan must gain the newly in-cap target");
    let changed = crate::services::combat::groups_health::capacitor_snapshot(&db, &world, system, ship).await.unwrap().unwrap();
    assert!((changed.capacity - baseline.capacity * 1.1).abs() < 1e-6);
    let mut withdrawn = source;
    withdrawn.effects_revision += 1;
    withdrawn.online.clear();
    publish(&world, withdrawn).await;
    assert!(!contains(cone_scan(&mut client, &call).await.unwrap()));
    let restored = crate::services::combat::groups_health::capacitor_snapshot(&db, &world, system, ship).await.unwrap().unwrap();
    assert_eq!(restored.capacity, baseline.capacity);
    world.remove_ball(system, target).await;
    world.remove_ball(system, ship).await;
    fixture::cleanup_ship(&db, Some(&world), owner).await.unwrap();
}
